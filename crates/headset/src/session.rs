//! Device session state machine over a small `Station` trait, so tests can run against a pretend
//! base station without Windows HID handles.
use crate::protocol::{self, DeviceEvent, SaveSchedule, CMD_SAVE, COMMAND_GAP, QUERY_FIRMWARE, QUERY_SCREEN, QUERY_STATUS, REPORT_CMD, REPORT_LEN};
use rustysteel_common::ipc::{Headset, HeadsetLink, HeadsetLock, HeadsetSetting, HeadsetValues};
use std::{
    io,
    time::{Duration, Instant},
};

const QUERY_TIMEOUT: Duration = Duration::from_millis(600);

/// Minimal transport to a base station. Real hardware uses overlapped Windows HID; tests use a fake.
pub trait Station {
    fn name(&self) -> String;
    /// Writes one 64-byte output report produced by `protocol::build_report`.
    fn write(&mut self, report: &[u8; REPORT_LEN]) -> io::Result<()>;
    /// Reads the next input report within `timeout`. `Ok(None)` means timeout; `Err` means disconnected.
    fn read(&mut self, timeout: Duration) -> io::Result<Option<Vec<u8>>>;
}

/// Clock and sleep hooks so unit tests can verify 50 ms pacing and 2.5 s / 30 s save timing without waiting.
pub trait Clock {
    fn now(&self) -> Instant;
    fn sleep(&mut self, duration: Duration);
}

#[derive(Debug, Default, Clone, Copy)]
pub struct RealClock;

impl Clock for RealClock {
    fn now(&self) -> Instant {
        Instant::now()
    }

    fn sleep(&mut self, duration: Duration) {
        if !duration.is_zero() {
            std::thread::sleep(duration);
        }
    }
}

/// Error kind used when SteelSeries GG is running and blocks all device I/O.
pub fn gg_error() -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, "Close SteelSeries GG to change headset settings")
}

pub struct Session<S: Station> {
    station: S,
    state: Headset,
    save: SaveSchedule,
    last_write: Option<Instant>,
    /// Spontaneous events read while waiting for a query reply.
    queued_events: Vec<DeviceEvent>,
}

impl<S: Station> Session<S> {
    pub fn new(station: S) -> Self {
        let name = station.name();
        Self {
            station,
            state: Headset {
                name,
                firmware: None,
                link: HeadsetLink::Offline,
                battery: None,
                spare: None,
                spare_known: false,
                locked: None,
                values: HeadsetValues::default(),
            },
            save: SaveSchedule::default(),
            last_write: None,
            queued_events: Vec::new(),
        }
    }

    pub fn state(&self) -> &Headset {
        &self.state
    }

    pub fn station(&self) -> &S {
        &self.station
    }

    pub fn station_mut(&mut self) -> &mut S {
        &mut self.station
    }

    pub fn save_due_in(&self, now: Instant) -> Option<Duration> {
        if self.state.locked.is_some() {
            return None;
        }
        self.save.due_in(now)
    }

    pub fn has_pending_save(&self) -> bool {
        self.save.is_pending()
    }

    /// Marks the session as locked by SteelSeries GG. No further bytes are sent while locked.
    pub fn lock_gg(&mut self) {
        self.state.locked = Some(HeadsetLock::Gg);
        self.save.forget();
    }

    /// The single path that sends bytes to the station: checks GG right before writing, checks the
    /// closed command list, paces writes 50 ms apart, and writes the 64-byte report.
    fn send(&mut self, payload: &[u8], gg_runs: &dyn Fn() -> bool, clock: &mut dyn Clock) -> io::Result<()> {
        if gg_runs() {
            self.lock_gg();
            return Err(gg_error());
        }
        let report = protocol::build_report(payload).map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
        if let Some(prev) = self.last_write {
            let elapsed = clock.now().saturating_duration_since(prev);
            if elapsed < COMMAND_GAP {
                clock.sleep(COMMAND_GAP - elapsed);
            }
        }
        // Check GG again after sleeping for pacing, right before bytes hit the wire.
        if gg_runs() {
            self.lock_gg();
            return Err(gg_error());
        }
        let res = self.station.write(&report);
        if res.as_ref().is_err_and(|e| e.kind() == io::ErrorKind::PermissionDenied) {
            self.lock_gg();
        }
        self.last_write = Some(clock.now());
        res
    }

    /// Sends one of the three queries and waits for its matching `0x06 <opcode>` reply.
    fn query(&mut self, opcode: u8, gg_runs: &dyn Fn() -> bool, clock: &mut dyn Clock) -> io::Result<Option<Vec<u8>>> {
        self.send(&[opcode], gg_runs, clock)?;
        let deadline = clock.now() + QUERY_TIMEOUT;
        loop {
            let now = clock.now();
            if now >= deadline {
                return Ok(None);
            }
            let Some(report) = self.station.read(deadline - now)? else {
                return Ok(None);
            };
            if report.len() >= 2 && report[0] == REPORT_CMD && report[1] == opcode {
                return Ok(Some(report));
            }
            if let Some(event) = protocol::parse_event(&report) {
                self.queued_events.push(event);
            }
        }
    }

    /// Reads status (`0xB0`), screen (`0x80`) and firmware (`0x10`). Retries once on a garbled reply;
    /// if the layout still looks unfamiliar, locks the session read-only.
    pub fn refresh(&mut self, gg_runs: &dyn Fn() -> bool, clock: &mut dyn Clock) -> io::Result<()> {
        if gg_runs() {
            self.lock_gg();
            return Ok(());
        }

        let mut status_raw = self.query(QUERY_STATUS, gg_runs, clock)?;
        let mut screen_raw = self.query(QUERY_SCREEN, gg_runs, clock)?;

        let mut status = status_raw.as_deref().map(protocol::parse_status);
        let mut screen = screen_raw.as_deref().map(protocol::parse_screen);

        let odd = |st: &Option<Result<protocol::StatusReply, _>>, sc: &Option<Result<protocol::ScreenReply, _>>| {
            st.as_ref().is_some_and(Result::is_err) || sc.as_ref().is_some_and(Result::is_err)
        };

        if odd(&status, &screen) {
            self.state.locked = Some(HeadsetLock::Unfamiliar);
            status_raw = self.query(QUERY_STATUS, gg_runs, clock)?;
            screen_raw = self.query(QUERY_SCREEN, gg_runs, clock)?;
            status = status_raw.as_deref().map(protocol::parse_status);
            screen = screen_raw.as_deref().map(protocol::parse_screen);
        }

        if odd(&status, &screen) {
            self.state.locked = Some(HeadsetLock::Unfamiliar);
            self.save.forget();
        } else if status.is_some() && screen.is_some() {
            self.state.locked = None;
        } else if self.state.locked.is_some() {
            self.save.forget();
        }

        if let Some(Ok(st)) = status {
            self.apply_status(st);
        }
        if let Some(Ok(sc)) = screen {
            protocol::apply_screen(&mut self.state.values, sc);
        }
        if self.state.firmware.is_none() {
            if let Some(fw) = self.query(QUERY_FIRMWARE, gg_runs, clock)? {
                self.state.firmware = protocol::parse_firmware(&fw);
            }
        }
        self.queued_events.retain(|event| *event != DeviceEvent::RefreshNeeded);
        self.drain_queued_events(gg_runs, clock)
    }

    fn apply_status(&mut self, st: protocol::StatusReply) {
        self.state.link = st.link;
        self.state.battery = st.battery;
        self.state.spare = st.spare;
        self.state.spare_known = true;
        protocol::apply_status(&mut self.state.values, &st);
    }

    fn read_status(&mut self, reply: &[u8]) {
        if let Ok(st) = protocol::parse_status(reply) {
            self.apply_status(st);
        } else {
            self.state.locked = Some(HeadsetLock::Unfamiliar);
            self.save.forget();
        }
    }

    /// Schedules a flash save only after the base station confirms the requested value.
    pub fn set_setting(&mut self, setting: HeadsetSetting, value: u8, gg_runs: &dyn Fn() -> bool, clock: &mut dyn Clock) -> io::Result<()> {
        if gg_runs() {
            self.lock_gg();
            return Err(gg_error());
        }
        match self.state.locked {
            Some(HeadsetLock::Gg) => return Err(gg_error()),
            Some(HeadsetLock::Unfamiliar) => {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "This base station uses an unfamiliar layout and is read-only",
                ));
            }
            None => {}
        }
        if !protocol::range(setting).contains(&value) {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "Value is out of range for this setting"));
        }
        if protocol::needs_headset(setting) && (self.state.link == HeadsetLink::Offline || self.state.values.auto_off.is_none()) {
            return Err(io::Error::other("Turn on the headset and wait for it to connect to change this setting"));
        }

        self.send(&[protocol::opcode(setting), value], gg_runs, clock)?;
        let written_at = clock.now();

        // Read back the section that holds this setting so the UI shows what the device accepted.
        let q = protocol::query_for(setting);
        if let Some(reply) = self.query(q, gg_runs, clock)? {
            match q {
                QUERY_STATUS => self.read_status(&reply),
                QUERY_SCREEN => match protocol::parse_screen(&reply) {
                    Ok(sc) => protocol::apply_screen(&mut self.state.values, sc),
                    Err(_) => {
                        self.state.locked = Some(HeadsetLock::Unfamiliar);
                        self.save.forget();
                    }
                },
                _ => {}
            }
        } else {
            self.drain_queued_events(gg_runs, clock)?;
            return Err(io::Error::other("The base station did not confirm the change"));
        }
        self.drain_queued_events(gg_runs, clock)?;
        if self.state.locked.is_some() || protocol::current_value(&self.state.values, setting) != Some(value) {
            return Err(io::Error::other("The base station did not confirm the change"));
        }
        self.save.changed(written_at);
        Ok(())
    }

    /// Flushes a pending flash save if it is due, or immediately when `force` is true (shutdown).
    pub fn flush_save(&mut self, force: bool, gg_runs: &dyn Fn() -> bool, clock: &mut dyn Clock) -> io::Result<bool> {
        if !self.save.is_pending() {
            return Ok(false);
        }
        if self.state.locked.is_some() {
            self.save.forget();
            return Ok(false);
        }
        let now = clock.now();
        if !force && self.save.due_in(now).is_none_or(|d| !d.is_zero()) {
            return Ok(false);
        }
        if let Err(e) = self.send(&[CMD_SAVE], gg_runs, clock) {
            // A timed-out write may still have reached flash. Space retries like successful saves.
            self.save.attempted(clock.now());
            return Err(e);
        }
        self.save.saved(clock.now());
        Ok(true)
    }

    /// Handles one incoming HID report from either collection. Returns `true` if state changed.
    pub fn handle_report(&mut self, report: &[u8], gg_runs: &dyn Fn() -> bool, clock: &mut dyn Clock) -> io::Result<bool> {
        let Some(event) = protocol::parse_event(report) else {
            return Ok(false);
        };
        let before = self.state.clone();
        self.queued_events.push(event);
        self.drain_queued_events(gg_runs, clock)?;
        Ok(self.state != before)
    }

    fn apply_queued_events(&mut self) -> Option<DeviceEvent> {
        let mut follow_up = None;
        for event in self.queued_events.drain(..) {
            match event {
                DeviceEvent::Battery { battery, spare } => {
                    if self.state.link != HeadsetLink::Offline {
                        self.state.battery = Some(battery);
                    }
                    self.state.spare = spare;
                    self.state.spare_known = true;
                }
                DeviceEvent::LinkChanged { online } => {
                    self.state.link = if online { HeadsetLink::Online } else { HeadsetLink::Offline };
                    if !online {
                        self.state.battery = None;
                        self.state.values.auto_off = None;
                        self.state.values.mic_light = None;
                        self.state.values.bluetooth_at_start = None;
                        self.state.values.call_sound = None;
                        self.state.values.wireless_mode = None;
                    }
                    follow_up.get_or_insert(event);
                }
                DeviceEvent::RefreshNeeded => follow_up = Some(event),
            }
        }
        follow_up
    }

    fn drain_queued_events(&mut self, gg_runs: &dyn Fn() -> bool, clock: &mut dyn Clock) -> io::Result<()> {
        // A query can itself trigger more events. Apply their data without querying recursively.
        let follow_up = self.apply_queued_events();
        if self.state.locked.is_some() || follow_up.is_none() || gg_runs() {
            return Ok(());
        }
        match follow_up {
            Some(DeviceEvent::RefreshNeeded) => self.refresh(gg_runs, clock)?,
            Some(DeviceEvent::LinkChanged { .. }) => {
                if let Some(reply) = self.query(QUERY_STATUS, gg_runs, clock)? {
                    self.read_status(&reply);
                }
                self.apply_queued_events();
            }
            _ => {}
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::*;
    use std::{
        cell::{Cell, RefCell},
        collections::VecDeque,
    };

    struct FakeClock {
        now: Cell<Instant>,
        slept: RefCell<Vec<Duration>>,
    }

    impl FakeClock {
        fn new() -> Self {
            Self {
                now: Cell::new(Instant::now()),
                slept: RefCell::new(Vec::new()),
            }
        }

        fn advance(&self, d: Duration) {
            self.now.set(self.now.get() + d);
        }
    }

    impl Clock for FakeClock {
        fn now(&self) -> Instant {
            self.now.get()
        }

        fn sleep(&mut self, duration: Duration) {
            self.slept.borrow_mut().push(duration);
            self.advance(duration);
        }
    }

    struct FakeStation {
        firmware: String,
        status: [u8; 64],
        screen: [u8; 64],
        writes: Vec<[u8; 64]>,
        incoming: VecDeque<Vec<u8>>,
        fail_writes: bool,
        fail_after_writes: Option<usize>,
    }

    impl FakeStation {
        fn online() -> Self {
            let mut status = [0u8; 64];
            status[0] = REPORT_CMD;
            status[1] = QUERY_STATUS;
            status[0x02] = 0; // bt at start
            status[0x03] = 1; // call sound -12 dB
            status[0x06] = 6; // 75%
            status[0x07] = 8; // 100%
            status[0x08] = 5; // transparency
            status[0x0B] = 4; // mic light
            status[0x0C] = 3; // auto off 10m
            status[0x0D] = 0; // speed
            status[0x0E] = 0x08;
            status[0x0F] = 0x08;

            let mut screen = [0u8; 64];
            screen[0] = REPORT_CMD;
            screen[1] = QUERY_SCREEN;
            screen[2] = 2; // dim 5m
            screen[3] = 7; // brightness 7
            screen[5] = 0; // detailed

            Self {
                firmware: "0000.003.082".into(),
                status,
                screen,
                writes: Vec::new(),
                incoming: VecDeque::new(),
                fail_writes: false,
                fail_after_writes: None,
            }
        }
    }

    impl Station for FakeStation {
        fn name(&self) -> String {
            "Arctis Nova Pro Wireless".into()
        }

        fn write(&mut self, report: &[u8; REPORT_LEN]) -> io::Result<()> {
            if self.fail_writes || self.fail_after_writes.is_some_and(|n| self.writes.len() >= n) {
                return Err(io::Error::new(io::ErrorKind::BrokenPipe, "device unplugged"));
            }
            self.writes.push(*report);
            match report[1] {
                QUERY_FIRMWARE => {
                    let mut r = [0u8; 64];
                    r[0] = REPORT_CMD;
                    r[1] = QUERY_FIRMWARE;
                    let bytes = self.firmware.as_bytes();
                    r[2..2 + bytes.len()].copy_from_slice(bytes);
                    self.incoming.push_back(r.to_vec());
                }
                QUERY_STATUS => self.incoming.push_back(self.status.to_vec()),
                QUERY_SCREEN => self.incoming.push_back(self.screen.to_vec()),
                OP_AUTO_OFF => self.status[0x0C] = report[2],
                OP_MIC_LIGHT => self.status[0x0B] = report[2],
                OP_BLUETOOTH_AT_START => self.status[0x02] = report[2],
                OP_CALL_SOUND => self.status[0x03] = report[2],
                OP_WIRELESS_MODE => self.status[0x0D] = report[2],
                OP_SCREEN_DIM => self.screen[2] = report[2],
                OP_SCREEN_BRIGHTNESS => self.screen[3] = report[2],
                OP_HOME_SCREEN => self.screen[5] = report[2],
                CMD_SAVE => {}
                _ => {}
            }
            Ok(())
        }

        fn read(&mut self, _timeout: Duration) -> io::Result<Option<Vec<u8>>> {
            if self.fail_writes {
                return Err(io::Error::new(io::ErrorKind::BrokenPipe, "device unplugged"));
            }
            Ok(self.incoming.pop_front())
        }
    }

    #[test]
    fn real_12e0_replies_match_gg() {
        let mut station = FakeStation::online();
        station.firmware = "0000.003.0820001.031.0000002.002.0010002.001.000".into();
        station.screen[..6].copy_from_slice(&[6, 0x80, 3, 10, 1, 0]);
        station.status[..16].copy_from_slice(&[6, 0xb0, 1, 1, 4, 1, 2, 8, 7, 0, 0, 6, 5, 0, 8, 8]);
        let mut session = Session::new(station);
        session.refresh(&|| false, &mut FakeClock::new()).unwrap();
        let h = session.state();
        assert_eq!(h.locked, None);
        assert_eq!(h.firmware.as_deref(), Some("0000.003.082 · 0001.031.000 · 0002.002.001 · 0002.001.000"));
        assert_eq!((h.link, h.battery, h.spare), (HeadsetLink::Online, Some(25), Some(100)));
        assert_eq!(
            h.values,
            HeadsetValues {
                auto_off: Some(5),
                mic_light: Some(6),
                bluetooth_at_start: Some(1),
                call_sound: Some(1),
                screen_brightness: Some(10),
                screen_dim: Some(3),
                home_screen: Some(0),
                wireless_mode: Some(0),
            }
        );
    }

    #[test]
    fn gg_lock_sends_nothing_and_refuses_changes() {
        let mut clock = FakeClock::new();
        let mut session = Session::new(FakeStation::online());
        let gg_on = || true;

        session.refresh(&gg_on, &mut clock).unwrap();
        assert_eq!(session.state().locked, Some(HeadsetLock::Gg));
        assert!(session.station().writes.is_empty(), "nothing may be sent while GG runs");
        assert_eq!(session.state().firmware, None);
        assert_eq!(session.state().battery, None);

        let err = session.set_setting(HeadsetSetting::ScreenBrightness, 5, &gg_on, &mut clock).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);
        assert!(session.station().writes.is_empty());
    }

    #[test]
    fn headset_off_blocks_b0_settings_but_allows_screen_settings() {
        let mut clock = FakeClock::new();
        let mut fake = FakeStation::online();
        fake.status[0x0F] = 0x01; // offline
        let mut session = Session::new(fake);
        let no_gg = || false;

        session.refresh(&no_gg, &mut clock).unwrap();
        assert_eq!(session.state().link, HeadsetLink::Offline);
        assert_eq!(session.state().battery, None);
        assert_eq!(session.state().spare, Some(100));

        // B0 setting refused while headset is offline.
        assert!(session.set_setting(HeadsetSetting::AutoOff, 5, &no_gg, &mut clock).is_err());
        // Screen setting (0x80) still works on the base station.
        session.set_setting(HeadsetSetting::ScreenBrightness, 9, &no_gg, &mut clock).unwrap();
        assert_eq!(session.state().values.screen_brightness, Some(9));
    }

    #[test]
    fn two_quick_changes_stay_in_order_pace_50ms_and_batch_save() {
        let mut clock = FakeClock::new();
        let mut session = Session::new(FakeStation::online());
        let no_gg = || false;

        session.refresh(&no_gg, &mut clock).unwrap();
        session.station_mut().writes.clear();
        clock.slept.borrow_mut().clear();

        session.set_setting(HeadsetSetting::AutoOff, 5, &no_gg, &mut clock).unwrap();
        session.set_setting(HeadsetSetting::MicLight, 9, &no_gg, &mut clock).unwrap();

        assert_eq!(session.state().values.auto_off, Some(5));
        assert_eq!(session.state().values.mic_light, Some(9));

        // Commands sent in order: C1 05, B0 (readback), BF 09, B0 (readback), and NO save yet.
        let ops: Vec<(u8, u8)> = session.station().writes.iter().map(|w| (w[1], w[2])).collect();
        assert_eq!(ops, vec![(OP_AUTO_OFF, 5), (QUERY_STATUS, 0), (OP_MIC_LIGHT, 9), (QUERY_STATUS, 0)]);
        assert!(!clock.slept.borrow().is_empty(), "writes must be paced by 50 ms");

        // Before 2.5 s quiet period, save is not flushed.
        clock.advance(Duration::from_secs(2));
        assert!(!session.flush_save(false, &no_gg, &mut clock).unwrap());

        // After 2.5 s quiet period, a single save goes out.
        clock.advance(Duration::from_millis(600));
        assert!(session.flush_save(false, &no_gg, &mut clock).unwrap());
        assert_eq!(session.station().writes.last().unwrap()[1], CMD_SAVE);

        // A third change right away waits for the 30 s min gap unless forced on shutdown.
        session.set_setting(HeadsetSetting::HomeScreen, 1, &no_gg, &mut clock).unwrap();
        clock.advance(Duration::from_secs(5));
        assert!(!session.flush_save(false, &no_gg, &mut clock).unwrap());
        assert!(session.flush_save(true, &no_gg, &mut clock).unwrap(), "shutdown forces pending save");
    }

    #[test]
    fn charging_requires_a_live_radio_and_reported_settings() {
        let mut clock = FakeClock::new();
        let mut s = Session::new(FakeStation::online());
        s.station_mut().status[15] = 2;
        s.refresh(&|| false, &mut clock).unwrap();
        s.set_setting(HeadsetSetting::AutoOff, 1, &|| false, &mut clock).unwrap();
        s.station_mut().status[14] = 4;
        s.refresh(&|| false, &mut clock).unwrap();
        assert!(s.set_setting(HeadsetSetting::AutoOff, 2, &|| false, &mut clock).is_err());
        assert!(s.state().spare_known);
    }

    #[test]
    fn readback_wins_over_the_value_we_sent() {
        let mut s = Session::new(FakeStation::online());
        let mut clock = FakeClock::new();
        s.refresh(&|| false, &mut clock).unwrap();
        let mut reply = s.station().screen;
        reply[3] = 4;
        s.station_mut().incoming.push_back(reply.to_vec());
        assert!(s.set_setting(HeadsetSetting::ScreenBrightness, 8, &|| false, &mut clock).is_err());
        assert_eq!(s.state().values.screen_brightness, Some(4));
        assert!(!s.has_pending_save());
    }

    #[test]
    fn station_events_during_readback_trigger_one_refresh() {
        let mut s = Session::new(FakeStation::online());
        let mut clock = FakeClock::new();
        s.refresh(&|| false, &mut clock).unwrap();
        s.station_mut().status[6] = 4;
        s.station_mut().incoming.extend([vec![7, OP_AUTO_OFF], vec![7, OP_AUTO_OFF]]);
        s.set_setting(HeadsetSetting::ScreenBrightness, 8, &|| false, &mut clock).unwrap();
        assert_eq!(s.state().battery, Some(50));
        assert_eq!(s.station().writes.len(), 7); // 3 initial queries, write, readback, status and screen
    }

    #[test]
    fn battery_event_during_link_query_is_applied_without_another_query() {
        let mut s = Session::new(FakeStation::online());
        let mut clock = FakeClock::new();
        s.station_mut().incoming.push_back(vec![7, EVENT_BATTERY, 4, 0]);
        s.handle_report(&[7, EVENT_HEADSET_LINK, 0, 0, 8], &|| false, &mut clock).unwrap();
        assert_eq!(s.state().battery, Some(50));
        assert_eq!(s.state().spare, None);
        assert_eq!(s.station().writes.len(), 1);
    }

    #[test]
    fn malformed_link_reply_stops_further_changes() {
        let mut clock = FakeClock::new();
        let mut s = Session::new(FakeStation::online());
        s.refresh(&|| false, &mut clock).unwrap();
        s.station_mut().status[6] = 255;
        s.handle_report(&[7, EVENT_HEADSET_LINK, 0, 0, 8], &|| false, &mut clock).unwrap();
        assert_eq!(s.state().locked, Some(HeadsetLock::Unfamiliar));
        assert!(s.set_setting(HeadsetSetting::HomeScreen, 1, &|| false, &mut clock).is_err());
    }

    #[test]
    fn failed_save_retries_only_after_the_flash_gap() {
        let mut clock = FakeClock::new();
        let mut s = Session::new(FakeStation::online());
        s.set_setting(HeadsetSetting::ScreenDim, 1, &|| false, &mut clock).unwrap();
        clock.advance(SaveSchedule::QUIET);
        s.station_mut().fail_writes = true;
        assert!(s.flush_save(false, &|| false, &mut clock).is_err());
        assert_eq!(s.save_due_in(clock.now()), Some(SaveSchedule::MIN_GAP));
        s.station_mut().fail_writes = false;
        clock.advance(SaveSchedule::MIN_GAP);
        assert!(s.flush_save(false, &|| false, &mut clock).unwrap());
        assert!(!s.has_pending_save());
    }

    #[test]
    fn out_of_range_values_are_refused_without_writing() {
        let mut clock = FakeClock::new();
        let mut session = Session::new(FakeStation::online());
        let no_gg = || false;
        session.refresh(&no_gg, &mut clock).unwrap();
        session.station_mut().writes.clear();

        assert!(session.set_setting(HeadsetSetting::AutoOff, 7, &no_gg, &mut clock).is_err());
        assert!(session.set_setting(HeadsetSetting::MicLight, 0, &no_gg, &mut clock).is_err());
        assert!(session.set_setting(HeadsetSetting::ScreenBrightness, 11, &no_gg, &mut clock).is_err());
        assert!(session.set_setting(HeadsetSetting::CallSound, 3, &no_gg, &mut clock).is_err());
        assert!(session.station().writes.is_empty());
    }

    #[test]
    fn unfamiliar_reply_locks_read_only() {
        let mut clock = FakeClock::new();
        let mut fake = FakeStation::online();
        fake.status[0x06] = 99; // impossible battery level
        let mut session = Session::new(fake);
        let no_gg = || false;

        session.refresh(&no_gg, &mut clock).unwrap();
        assert_eq!(session.state().locked, Some(HeadsetLock::Unfamiliar));
        assert!(session.set_setting(HeadsetSetting::ScreenBrightness, 5, &no_gg, &mut clock).is_err());
    }

    #[test]
    fn unplugging_in_the_middle_returns_an_error_cleanly() {
        let mut clock = FakeClock::new();
        let mut fake = FakeStation::online();
        fake.fail_after_writes = Some(3); // succeeds for initial refresh (3 queries), fails on next write
        let mut session = Session::new(fake);
        let no_gg = || false;

        session.refresh(&no_gg, &mut clock).unwrap();
        let err = session.set_setting(HeadsetSetting::AutoOff, 2, &no_gg, &mut clock).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::BrokenPipe);
    }

    #[test]
    fn gg_starting_mid_session_stops_pending_save() {
        let mut clock = FakeClock::new();
        let mut session = Session::new(FakeStation::online());
        let gg = Cell::new(false);
        let check = || gg.get();

        session.refresh(&check, &mut clock).unwrap();
        session.set_setting(HeadsetSetting::ScreenDim, 4, &check, &mut clock).unwrap();
        assert!(session.has_pending_save());

        gg.set(true);
        clock.advance(Duration::from_secs(5));
        let writes_before = session.station().writes.len();
        let err = session.flush_save(false, &check, &mut clock).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);
        assert_eq!(session.state().locked, Some(HeadsetLock::Gg));
        assert_eq!(session.station().writes.len(), writes_before, "save must not go out once GG starts");
    }
}
