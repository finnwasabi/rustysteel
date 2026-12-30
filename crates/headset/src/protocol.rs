//! Protocol for the SteelSeries Arctis Nova Pro Wireless base station.
//! Pure Rust with no Windows calls, so every byte and edge case can be tested directly.
use rustysteel_common::ipc::{HeadsetLink, HeadsetSetting, HeadsetValues};
use std::{
    ops::RangeInclusive,
    time::{Duration, Instant},
};

pub const VID: u16 = 0x1038;
/// Supported base station product IDs. 0x12E1 is the bootloader and is never opened.
pub const PIDS: [u16; 3] = [0x12E0, 0x12E5, 0x225D];
pub const BOOTLOADER_PID: u16 = 0x12E1;
/// USB interface 4 carries both HID collections.
pub const INTERFACE_TAG: &str = "mi_04";
pub const USAGE_PAGE_CMD: u16 = 0xFFC0;
pub const USAGE_PAGE_EVENT: u16 = 0xFF00;

pub const REPORT_CMD: u8 = 0x06;
pub const REPORT_EVENT: u8 = 0x07;
pub const REPORT_LEN: usize = 64;

/// Minimum pause between two writes to the base station, matching SteelSeries GG.
pub const COMMAND_GAP: Duration = Duration::from_millis(50);

// Queries (replies carry report ID 0x06 and the same opcode at byte 1).
pub const QUERY_FIRMWARE: u8 = 0x10;
pub const QUERY_SCREEN: u8 = 0x80;
pub const QUERY_STATUS: u8 = 0xB0;

// Save current settings to the base station's flash.
pub const CMD_SAVE: u8 = 0x09;

// Setting opcodes.
pub const OP_AUTO_OFF: u8 = 0xC1;
pub const OP_MIC_LIGHT: u8 = 0xBF;
pub const OP_BLUETOOTH_AT_START: u8 = 0xB2;
pub const OP_CALL_SOUND: u8 = 0xB3;
pub const OP_SCREEN_BRIGHTNESS: u8 = 0x85;
pub const OP_SCREEN_DIM: u8 = 0x83;
pub const OP_HOME_SCREEN: u8 = 0x89;
pub const OP_WIRELESS_MODE: u8 = 0xC3;

// Spontaneous events from the base station.
pub const EVENT_HEADSET_LINK: u8 = 0xB5;
pub const EVENT_BATTERY: u8 = 0xB7;
// High-frequency or unrelated events we ignore without re-querying.
const EVENT_VOLUME: u8 = 0x25;
const EVENT_CHATMIX: u8 = 0x45;
const EVENT_TRANSPARENCY: u8 = 0xB9;
const EVENT_MIC_MUTE: u8 = 0xBB;
const EVENT_ANC: u8 = 0xBD;

/// True only for known base station VID/PIDs, never the bootloader.
pub fn is_supported_device(vid: u16, pid: u16) -> bool {
    vid == VID && pid != BOOTLOADER_PID && PIDS.contains(&pid)
}

pub fn opcode(setting: HeadsetSetting) -> u8 {
    match setting {
        HeadsetSetting::AutoOff => OP_AUTO_OFF,
        HeadsetSetting::MicLight => OP_MIC_LIGHT,
        HeadsetSetting::BluetoothAtStart => OP_BLUETOOTH_AT_START,
        HeadsetSetting::CallSound => OP_CALL_SOUND,
        HeadsetSetting::ScreenBrightness => OP_SCREEN_BRIGHTNESS,
        HeadsetSetting::ScreenDim => OP_SCREEN_DIM,
        HeadsetSetting::HomeScreen => OP_HOME_SCREEN,
        HeadsetSetting::WirelessMode => OP_WIRELESS_MODE,
    }
}

pub fn current_value(values: &HeadsetValues, setting: HeadsetSetting) -> Option<u8> {
    match setting {
        HeadsetSetting::AutoOff => values.auto_off,
        HeadsetSetting::MicLight => values.mic_light,
        HeadsetSetting::BluetoothAtStart => values.bluetooth_at_start,
        HeadsetSetting::CallSound => values.call_sound,
        HeadsetSetting::ScreenBrightness => values.screen_brightness,
        HeadsetSetting::ScreenDim => values.screen_dim,
        HeadsetSetting::HomeScreen => values.home_screen,
        HeadsetSetting::WirelessMode => values.wireless_mode,
    }
}

pub fn range(setting: HeadsetSetting) -> RangeInclusive<u8> {
    match setting {
        HeadsetSetting::AutoOff | HeadsetSetting::ScreenDim => 0..=6,
        HeadsetSetting::MicLight | HeadsetSetting::ScreenBrightness => 1..=10,
        HeadsetSetting::BluetoothAtStart | HeadsetSetting::HomeScreen | HeadsetSetting::WirelessMode => 0..=1,
        HeadsetSetting::CallSound => 0..=2,
    }
}

/// Settings that live in the `0xB0` status reply belong to the headset and can only be changed while it is on.
pub fn needs_headset(setting: HeadsetSetting) -> bool {
    query_for(setting) == QUERY_STATUS
}

/// Which query returns this setting.
pub fn query_for(setting: HeadsetSetting) -> u8 {
    match setting {
        HeadsetSetting::ScreenBrightness | HeadsetSetting::ScreenDim | HeadsetSetting::HomeScreen => QUERY_SCREEN,
        HeadsetSetting::AutoOff
        | HeadsetSetting::MicLight
        | HeadsetSetting::BluetoothAtStart
        | HeadsetSetting::CallSound
        | HeadsetSetting::WirelessMode => QUERY_STATUS,
    }
}

/// The single gatekeeper for all outgoing bytes. Only the three queries, save, and the eight
/// settings within their valid ranges are allowed; everything else is refused.
pub fn is_allowed(payload: &[u8]) -> bool {
    match payload {
        [QUERY_FIRMWARE] | [QUERY_SCREEN] | [QUERY_STATUS] | [CMD_SAVE] => true,
        [OP_AUTO_OFF, v] | [OP_SCREEN_DIM, v] => *v <= 6,
        [OP_MIC_LIGHT, v] | [OP_SCREEN_BRIGHTNESS, v] => (1..=10).contains(v),
        [OP_BLUETOOTH_AT_START, v] | [OP_HOME_SCREEN, v] | [OP_WIRELESS_MODE, v] => *v <= 1,
        [OP_CALL_SOUND, v] => *v <= 2,
        _ => false,
    }
}

/// Builds a 64-byte HID output report (report ID 0x06 + payload, zero-padded) if and only if
/// `payload` passes `is_allowed`.
pub fn build_report(payload: &[u8]) -> Result<[u8; REPORT_LEN], &'static str> {
    if !is_allowed(payload) {
        return Err("command is not allowed for this base station");
    }
    let mut buf = [0u8; REPORT_LEN];
    buf[0] = REPORT_CMD;
    buf[1..1 + payload.len()].copy_from_slice(payload);
    Ok(buf)
}

/// Converts a 0..=8 battery step to a rounded percentage (0..=100).
pub fn battery_percent(level: u8) -> u8 {
    let clamped = level.min(8) as u16;
    ((clamped * 100 + 4) / 8) as u8
}

/// Parses the `0x06 0x10` firmware reply. The base station stores up to four 12-byte ASCII parts.
pub fn parse_firmware(reply: &[u8]) -> Option<String> {
    if reply.len() <= 2 || reply[0] != REPORT_CMD || reply[1] != QUERY_FIRMWARE {
        return None;
    }
    let body = &reply[2..];
    let mut parts = Vec::new();
    for i in 0..4 {
        let start = i * 12;
        if start >= body.len() {
            break;
        }
        let end = (start + 12).min(body.len());
        let chunk = &body[start..end];
        let cut = chunk.iter().position(|&b| b == 0).unwrap_or(chunk.len());
        let trimmed = std::str::from_utf8(&chunk[..cut]).ok()?.trim();
        if !trimmed.is_empty() && trimmed.bytes().all(|b| (0x20..0x7F).contains(&b)) {
            parts.push(trimmed);
        }
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join(" · "))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScreenReply {
    pub screen_dim: u8,
    pub screen_brightness: u8,
    pub home_screen: u8,
}

/// Parses the `0x06 0x80` screen settings reply. Returns an error when the reply is short or out of range.
pub fn parse_screen(reply: &[u8]) -> Result<ScreenReply, &'static str> {
    if reply.len() < 6 || reply[0] != REPORT_CMD || reply[1] != QUERY_SCREEN {
        return Err("short or mismatched screen reply");
    }
    let screen_dim = reply[2];
    let screen_brightness = reply[3];
    let home_screen = reply[5];
    if screen_dim > 6 {
        return Err("screen dim out of range");
    }
    if !(1..=10).contains(&screen_brightness) {
        return Err("screen brightness out of range");
    }
    if home_screen > 1 {
        return Err("home screen mode out of range");
    }
    Ok(ScreenReply {
        screen_dim,
        screen_brightness,
        home_screen,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StatusReply {
    pub link: HeadsetLink,
    pub battery: Option<u8>,
    pub spare: Option<u8>,
    pub bluetooth_at_start: Option<u8>,
    pub call_sound: Option<u8>,
    pub mic_light: Option<u8>,
    pub auto_off: Option<u8>,
    pub wireless_mode: Option<u8>,
}

/// Parses the `0x06 0xB0` status reply. Returns an error when the reply is short or has values
/// outside the known layout.
pub fn parse_status(reply: &[u8]) -> Result<StatusReply, &'static str> {
    if reply.len() < 16 || reply[0] != REPORT_CMD || reply[1] != QUERY_STATUS {
        return Err("short or mismatched status reply");
    }
    let bt_start = reply[0x02];
    let call_sound = reply[0x03];
    let bat_raw = reply[0x06];
    let spare_raw = reply[0x07];
    let transparency = reply[0x08];
    let mic_light = reply[0x0B];
    let auto_off = reply[0x0C];
    let wireless = reply[0x0D];
    let radio = reply[0x0E];
    let power = reply[0x0F];

    if bat_raw > 8 || spare_raw > 8 {
        return Err("battery level out of range");
    }
    if transparency > 10 {
        return Err("transparency level out of range");
    }
    if mic_light > 10 {
        return Err("mic light level out of range");
    }
    if auto_off > 6 {
        return Err("auto-off value out of range");
    }
    if bt_start > 1 {
        return Err("bluetooth-at-start value out of range");
    }
    if call_sound > 2 {
        return Err("call sound value out of range");
    }
    if wireless > 1 {
        return Err("wireless mode out of range");
    }
    if !matches!(power, 0x01 | 0x02 | 0x04 | 0x08) {
        return Err("unknown headset power state");
    }

    let linked = !matches!(radio, 0x01 | 0x02 | 0x04);
    let link = match power {
        0x02 => HeadsetLink::Charging,
        0x04 | 0x08 if linked => HeadsetLink::Online,
        _ => HeadsetLink::Offline,
    };

    let battery = match link {
        HeadsetLink::Offline => None,
        HeadsetLink::Online | HeadsetLink::Charging => Some(battery_percent(bat_raw)),
    };
    let spare = (spare_raw > 0).then(|| battery_percent(spare_raw));

    // When the headset is offline or has not yet reported its settings (transparency == 0),
    // headset-side fields read as 0 and must not be mistaken for real settings.
    let online = link == HeadsetLink::Online || (link == HeadsetLink::Charging && radio == 0x08);
    let have_settings = online && transparency != 0;

    Ok(StatusReply {
        link,
        battery,
        spare,
        bluetooth_at_start: have_settings.then_some(bt_start),
        call_sound: have_settings.then_some(call_sound),
        mic_light: (have_settings && (1..=10).contains(&mic_light)).then_some(mic_light),
        auto_off: have_settings.then_some(auto_off),
        wireless_mode: have_settings.then_some(wireless),
    })
}

/// Applies parsed screen settings onto `values`.
pub fn apply_screen(values: &mut HeadsetValues, screen: ScreenReply) {
    values.screen_dim = Some(screen.screen_dim);
    values.screen_brightness = Some(screen.screen_brightness);
    values.home_screen = Some(screen.home_screen);
}

/// Applies parsed headset status settings onto `values`.
pub fn apply_status(values: &mut HeadsetValues, status: &StatusReply) {
    values.bluetooth_at_start = status.bluetooth_at_start;
    values.call_sound = status.call_sound;
    values.mic_light = status.mic_light;
    values.auto_off = status.auto_off;
    values.wireless_mode = status.wireless_mode;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceEvent {
    Battery { battery: u8, spare: Option<u8> },
    LinkChanged { online: bool },
    RefreshNeeded,
}

/// Parses a spontaneous input report from the event collection (0x07) or battery push (0xB7).
pub fn parse_event(report: &[u8]) -> Option<DeviceEvent> {
    if report.len() < 2 {
        return None;
    }
    let (rid, op) = (report[0], report[1]);
    if op == EVENT_BATTERY && report.len() >= 4 {
        let (bat, spare) = (report[2], report[3]);
        if bat <= 8 && spare <= 8 {
            return Some(DeviceEvent::Battery {
                battery: battery_percent(bat),
                spare: (spare > 0).then(|| battery_percent(spare)),
            });
        }
        return None;
    }
    if rid != REPORT_EVENT {
        return None;
    }
    match op {
        EVENT_HEADSET_LINK if report.len() >= 5 => Some(DeviceEvent::LinkChanged { online: report[4] == 0x08 }),
        EVENT_VOLUME | EVENT_CHATMIX | EVENT_TRANSPARENCY | EVENT_MIC_MUTE | EVENT_ANC => None,
        _ => Some(DeviceEvent::RefreshNeeded),
    }
}

/// Formats raw report bytes as space-separated hex for the diagnostic example.
pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02X}")).collect::<Vec<_>>().join(" ")
}

/// Tracks when to flush changes to the base station's flash, which wears with every write:
/// wait 2.5 s after the last change, and never save more often than every 30 s.
#[derive(Debug, Default)]
pub struct SaveSchedule {
    pending: bool,
    last_change: Option<Instant>,
    last_save: Option<Instant>,
}

impl SaveSchedule {
    pub const QUIET: Duration = Duration::from_millis(2500);
    pub const MIN_GAP: Duration = Duration::from_secs(30);

    pub fn changed(&mut self, now: Instant) {
        self.pending = true;
        self.last_change = Some(now);
    }

    pub fn is_pending(&self) -> bool {
        self.pending
    }

    /// Time left until the next flash save, or `None` when nothing is pending.
    pub fn due_in(&self, now: Instant) -> Option<Duration> {
        if !self.pending {
            return None;
        }
        let mut due = self.last_change.unwrap_or(now) + Self::QUIET;
        if let Some(last) = self.last_save {
            let earliest = last + Self::MIN_GAP;
            if earliest > due {
                due = earliest;
            }
        }
        Some(due.saturating_duration_since(now))
    }

    pub fn attempted(&mut self, now: Instant) {
        self.last_save = Some(now);
    }

    pub fn saved(&mut self, now: Instant) {
        self.pending = false;
        self.last_save = Some(now);
    }

    pub fn forget(&mut self) {
        self.pending = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closed_list_checks_all_256_opcodes() {
        let single_allowed = [QUERY_FIRMWARE, QUERY_SCREEN, QUERY_STATUS, CMD_SAVE];
        let setting_ops = [
            (OP_AUTO_OFF, 0u8..=6),
            (OP_MIC_LIGHT, 1..=10),
            (OP_BLUETOOTH_AT_START, 0..=1),
            (OP_CALL_SOUND, 0..=2),
            (OP_SCREEN_BRIGHTNESS, 1..=10),
            (OP_SCREEN_DIM, 0..=6),
            (OP_HOME_SCREEN, 0..=1),
            (OP_WIRELESS_MODE, 0..=1),
        ];

        assert!(!is_allowed(&[]));
        assert!(build_report(&[]).is_err());

        for op in 0u8..=255 {
            // 1-byte payloads
            let want_single = single_allowed.contains(&op);
            assert_eq!(is_allowed(&[op]), want_single, "1-byte op 0x{op:02X}");
            assert_eq!(build_report(&[op]).is_ok(), want_single);

            // 2-byte payloads
            let range = setting_ops.iter().find(|(o, _)| *o == op).map(|(_, r)| r.clone());
            for val in 0u8..=255 {
                let want = range.as_ref().is_some_and(|r| r.contains(&val));
                assert_eq!(is_allowed(&[op, val]), want, "2-byte op 0x{op:02X} val {val}");
            }

            // 3-byte payloads are never allowed
            assert!(!is_allowed(&[op, 0, 0]), "3-byte op 0x{op:02X}");
        }
    }

    #[test]
    fn bootloader_pid_is_never_supported() {
        assert!(!is_supported_device(VID, BOOTLOADER_PID));
        assert!(!is_supported_device(0x0000, 0x12E0));
        for pid in PIDS {
            assert!(is_supported_device(VID, pid));
        }
    }

    #[test]
    fn build_report_pads_to_64_bytes_with_report_id() {
        let r = build_report(&[OP_AUTO_OFF, 5]).unwrap();
        assert_eq!(r.len(), REPORT_LEN);
        assert_eq!(&r[..3], &[REPORT_CMD, OP_AUTO_OFF, 5]);
        assert!(r[3..].iter().all(|&b| b == 0));
    }

    #[test]
    fn screen_reply_parsing_rejects_short_empty_and_odd() {
        assert!(parse_screen(&[]).is_err());
        assert!(parse_screen(&[0x06, 0x80, 0, 5, 0]).is_err()); // too short
        assert!(parse_screen(&[0x06, 0x80, 0, 0, 0, 0]).is_err()); // brightness 0 (empty)
        assert!(parse_screen(&[0x06, 0x80, 7, 5, 0, 0]).is_err()); // dim > 6
        assert!(parse_screen(&[0x06, 0x80, 2, 11, 0, 0]).is_err()); // brightness > 10
        assert!(parse_screen(&[0x06, 0x80, 2, 5, 0, 2]).is_err()); // home > 1
        assert!(parse_screen(&[0x06, 0xB0, 2, 5, 0, 1]).is_err()); // wrong opcode

        let ok = parse_screen(&[0x06, 0x80, 3, 8, 0, 1]).unwrap();
        assert_eq!(
            ok,
            ScreenReply {
                screen_dim: 3,
                screen_brightness: 8,
                home_screen: 1,
            }
        );
    }

    #[test]
    fn status_reply_parsing_handles_online_charging_offline_and_odd() {
        assert!(parse_status(&[]).is_err());
        assert!(parse_status(&[0x06, 0xB0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]).is_err()); // 15 bytes, too short

        let mut raw = [0u8; 64];
        raw[0] = 0x06;
        raw[1] = 0xB0;
        raw[0x02] = 1; // bt at start
        raw[0x03] = 2; // call sound mute
        raw[0x06] = 6; // 75%
        raw[0x07] = 8; // 100%
        raw[0x08] = 5; // transparency
        raw[0x0B] = 7; // mic light
        raw[0x0C] = 4; // auto off 15m
        raw[0x0D] = 1; // range
        raw[0x0E] = 0x08; // linked
        raw[0x0F] = 0x08; // online
        let s = parse_status(&raw).unwrap();
        assert_eq!(s.link, HeadsetLink::Online);
        assert_eq!(s.battery, Some(75));
        assert_eq!(s.spare, Some(100));
        assert_eq!(s.bluetooth_at_start, Some(1));
        assert_eq!(s.call_sound, Some(2));
        assert_eq!(s.mic_light, Some(7));
        assert_eq!(s.auto_off, Some(4));
        assert_eq!(s.wireless_mode, Some(1));

        // Offline: battery and headset values stay None, spare stays known.
        let mut off = raw;
        off[0x0F] = 0x01;
        let s = parse_status(&off).unwrap();
        assert_eq!(s.link, HeadsetLink::Offline);
        assert_eq!(s.battery, None);
        assert_eq!(s.spare, Some(100));
        assert_eq!(s.auto_off, None);

        // Cable power and radio connectivity are independent.
        let mut chg = raw;
        chg[0x0F] = 0x02;
        chg[0x07] = 0; // no spare battery in slot
        let s = parse_status(&chg).unwrap();
        assert_eq!(s.link, HeadsetLink::Charging);
        assert_eq!(s.battery, Some(75));
        assert_eq!(s.spare, None);
        assert_eq!(s.auto_off, Some(4));
        chg[0x0E] = 0x04;
        assert_eq!(parse_status(&chg).unwrap().auto_off, None);

        // Odd values fail validation.
        let mut bad = raw;
        bad[0x06] = 9;
        assert!(parse_status(&bad).is_err());
        let mut bad = raw;
        bad[0x0F] = 0x99;
        assert!(parse_status(&bad).is_err());
        let mut bad = raw;
        bad[0x0C] = 7;
        assert!(parse_status(&bad).is_err());
    }

    #[test]
    fn firmware_parsing_handles_single_multi_and_garbage() {
        let mut r = [0u8; 64];
        r[0] = 0x06;
        r[1] = 0x10;
        r[2..14].copy_from_slice(b"0000.003.082");
        assert_eq!(parse_firmware(&r).as_deref(), Some("0000.003.082"));

        r[14..26].copy_from_slice(b"0001.002.003");
        assert_eq!(parse_firmware(&r).as_deref(), Some("0000.003.082 · 0001.002.003"));

        assert_eq!(parse_firmware(&[0x06, 0x10]), None);
        assert_eq!(parse_firmware(&[0x06, 0x10, 0, 0, 0]), None);
    }

    #[test]
    fn event_parsing_handles_battery_link_and_ignored_knob_events() {
        assert_eq!(
            parse_event(&[0x07, 0xB7, 4, 8]),
            Some(DeviceEvent::Battery {
                battery: 50,
                spare: Some(100),
            })
        );
        assert_eq!(parse_event(&[0x07, 0xB7, 4, 0]), Some(DeviceEvent::Battery { battery: 50, spare: None }));
        assert_eq!(parse_event(&[0x07, 0xB7, 9, 0]), None); // out of range
        assert_eq!(parse_event(&[0x07, 0xB5, 0, 0, 0x08]), Some(DeviceEvent::LinkChanged { online: true }));
        assert_eq!(parse_event(&[0x07, 0xB5, 0, 0, 0x01]), Some(DeviceEvent::LinkChanged { online: false }));
        assert_eq!(parse_event(&[0x07, 0x25, 10]), None); // volume knob ignored
        assert_eq!(parse_event(&[0x07, 0x45, 50, 50]), None); // ChatMix dial ignored
        assert_eq!(parse_event(&[0x07, 0x99, 1]), Some(DeviceEvent::RefreshNeeded));
        assert_eq!(parse_event(&[0x06, 0x99, 1]), None); // not an event report
    }

    #[test]
    fn save_schedule_respects_quiet_period_and_min_gap() {
        let t0 = Instant::now();
        let mut s = SaveSchedule::default();
        assert_eq!(s.due_in(t0), None);

        s.changed(t0);
        assert_eq!(s.due_in(t0), Some(SaveSchedule::QUIET));
        assert_eq!(s.due_in(t0 + Duration::from_secs(1)), Some(Duration::from_millis(1500)));

        // Another change pushes the quiet window out.
        let t1 = t0 + Duration::from_secs(2);
        s.changed(t1);
        assert_eq!(s.due_in(t1), Some(SaveSchedule::QUIET));

        // After quiet elapses, save is due now.
        let t2 = t1 + SaveSchedule::QUIET;
        assert_eq!(s.due_in(t2), Some(Duration::ZERO));
        s.saved(t2);
        assert_eq!(s.due_in(t2), None);

        // Next change right away must wait the full 30 s gap from t2.
        let t3 = t2 + Duration::from_secs(1);
        s.changed(t3);
        assert_eq!(s.due_in(t3), Some(Duration::from_secs(29)));
        assert_eq!(s.due_in(t2 + SaveSchedule::MIN_GAP), Some(Duration::ZERO));
    }
}
