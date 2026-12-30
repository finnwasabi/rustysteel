//! Background monitor for the SteelSeries Arctis Nova Pro Wireless base station.
//! Waits for HID notifications when disconnected, polling only if registration or discovery
//! fails. While connected it waits on overlapped HID reads.
pub mod protocol;
pub mod session;
pub mod win;

use crate::{
    session::{gg_error, RealClock, Session},
    win::{DeviceWatcher, HidStation, OwnedHandle, StationInfo},
};
use rustysteel_common::{
    ipc::{Headset, HeadsetLink, HeadsetLock, HeadsetSetting, HeadsetValues},
    log, named,
};
use std::{
    collections::VecDeque,
    io,
    sync::{
        atomic::{AtomicBool, Ordering::SeqCst},
        mpsc, Arc, Mutex,
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};

/// Bounded wait for a pipe request to complete, so a stuck device never blocks RustySteel.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(3);
/// Fallback wait when SteelSeries GG runs elevated and `OpenProcess(SYNCHRONIZE)` is denied.
const ELEVATED_GG_WAIT: Duration = Duration::from_secs(5);

fn request_timeout() -> io::Error {
    io::Error::new(io::ErrorKind::TimedOut, "The base station did not answer in time")
}

struct SetRequest {
    deadline: Instant,
    setting: HeadsetSetting,
    value: u8,
    reply: mpsc::SyncSender<io::Result<()>>,
}

struct Shared {
    state: Mutex<Option<Headset>>,
    requests: Mutex<VecDeque<SetRequest>>,
    stopping: AtomicBool,
    stop_event: OwnedHandle,
    wake_event: OwnedHandle,
    device_event: Arc<OwnedHandle>,
}

impl Shared {
    fn set_state(&self, next: Option<Headset>) {
        *self.state.lock().unwrap_or_else(|e| e.into_inner()) = next;
    }

    fn drain_requests(&self, err: impl Fn() -> io::Error) {
        let mut q = self.requests.lock().unwrap_or_else(|e| e.into_inner());
        while let Some(req) = q.pop_front() {
            let _ = req.reply.send(Err(err()));
        }
    }
}

pub struct Monitor {
    shared: Arc<Shared>,
    thread: Mutex<Option<JoinHandle<()>>>,
}

impl Monitor {
    /// Starts the background headset monitor thread.
    pub fn start() -> Self {
        let shared = Arc::new(Shared {
            state: Mutex::new(None),
            requests: Mutex::new(VecDeque::new()),
            stopping: AtomicBool::new(false),
            stop_event: OwnedHandle::event(true).expect("create stop event"),
            wake_event: OwnedHandle::event(false).expect("create wake event"),
            device_event: Arc::new(OwnedHandle::event(false).expect("create device event")),
        });
        let worker_shared = shared.clone();
        let thread = named("headset", move || run(worker_shared));
        Self {
            shared,
            thread: Mutex::new(Some(thread)),
        }
    }

    /// Returns a copy of the latest known base station state without ever waiting on the device.
    pub fn status(&self) -> Option<Headset> {
        self.shared.state.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Wakes the worker to check whether SteelSeries GG has started while the UI is open.
    pub fn check_gg(&self) {
        self.shared.wake_event.set();
    }

    /// Requests a setting change on the base station. Waits at most `REQUEST_TIMEOUT` so a hung
    /// USB port never stalls the pipe server.
    pub fn set(&self, setting: HeadsetSetting, value: u8) -> io::Result<()> {
        if self.shared.stopping.load(SeqCst) {
            return Err(io::Error::other("RustySteel is closing"));
        }
        let deadline = Instant::now() + REQUEST_TIMEOUT;
        match self.status() {
            None => return Err(io::Error::other("No base station is connected")),
            Some(h) if h.locked == Some(HeadsetLock::Gg) => return Err(gg_error()),
            _ => {}
        }
        let (tx, rx) = mpsc::sync_channel(1);
        {
            let mut q = self.shared.requests.lock().unwrap_or_else(|e| e.into_inner());
            q.retain(|req| req.deadline > Instant::now());
            q.push_back(SetRequest {
                deadline,
                setting,
                value,
                reply: tx,
            });
        }
        self.shared.wake_event.set();
        rx.recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .unwrap_or_else(|_| Err(request_timeout()))
    }

    /// Signals the worker to flush any pending flash save and exit. Bounded so shutdown never hangs.
    pub fn stop(&self) {
        self.shared.stopping.store(true, SeqCst);
        self.shared.stop_event.set();
        let worker = self.thread.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(handle) = worker {
            // A driver may never complete cancelled I/O. Leave the worker owning its buffers in that case.
            let deadline = Instant::now() + Duration::from_millis(1500);
            while !handle.is_finished() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(10));
            }
            // Dropping the handle also avoids waiting on thread-local destructors.
        }
    }
}

impl Drop for Monitor {
    fn drop(&mut self) {
        self.stop();
    }
}

fn gg_locked_state(info: &StationInfo) -> Headset {
    Headset {
        name: info.name.clone(),
        firmware: None,
        link: HeadsetLink::Offline,
        battery: None,
        spare: None,
        spare_known: false,
        locked: Some(HeadsetLock::Gg),
        values: HeadsetValues::default(),
    }
}

fn run(shared: Arc<Shared>) {
    let watcher = match DeviceWatcher::register(shared.device_event.clone()) {
        Ok(w) => Some(w),
        Err(e) => {
            log!("headset device watch: {e}");
            None
        }
    };
    let mut clock = RealClock;

    while !shared.stopping.load(SeqCst) {
        let station_info = match win::find_station() {
            Ok(Some(info)) => info,
            Ok(None) => {
                shared.set_state(None);
                shared.drain_requests(|| io::Error::other("No base station is connected"));
                // No base station: sleep until Windows notifies of a HID device arrival or app stops.
                let handles = [shared.stop_event.0, shared.device_event.0, shared.wake_event.0];
                let _ = win::wait_any(&handles, watcher.is_none().then_some(Duration::from_secs(5)));
                continue;
            }
            Err(e) => {
                log!("headset search: {e}");
                shared.set_state(None);
                let handles = [shared.stop_event.0, shared.device_event.0];
                let _ = win::wait_any(&handles, Some(Duration::from_secs(5)));
                continue;
            }
        };

        // If SteelSeries GG or Engine is running, send NOTHING to the device and wait on its process handle(s).
        let gg = win::gg_pids();
        if !gg.is_empty() {
            shared.set_state(Some(gg_locked_state(&station_info)));
            shared.drain_requests(gg_error);
            wait_for_gg_exit(&shared, &gg);
            continue;
        }

        let hid = match HidStation::open(&station_info) {
            Ok(h) => h,
            Err(e) => {
                log!("headset open: {e}");
                shared.set_state(None);
                shared.drain_requests(|| io::Error::other("Could not open the base station"));
                let handles = [shared.stop_event.0, shared.device_event.0];
                let _ = win::wait_any(&handles, Some(Duration::from_secs(3)));
                continue;
            }
        };

        let mut session = Session::new(hid);
        if let Err(e) = session.refresh(&win::gg_running, &mut clock) {
            if e.kind() != io::ErrorKind::PermissionDenied {
                log!("headset refresh: {e}");
                shared.set_state(None);
            }
            if session.state().locked == Some(HeadsetLock::Gg) {
                shared.set_state(Some(session.state().clone()));
            }
            let _ = win::wait_any(&[shared.stop_event.0, shared.device_event.0], Some(Duration::from_secs(3)));
            continue;
        }
        shared.set_state(Some(session.state().clone()));

        // Connected loop: wait on overlapped HID reads, setting requests, device removal, save timer, and stop.
        connected_loop(&shared, &mut session, &mut clock);

        // Flush any pending flash save on shutdown (never if GG is running or device is unfamiliar).
        if shared.stopping.load(SeqCst) && session.has_pending_save() && !win::gg_running() {
            let _ = session.flush_save(true, &win::gg_running, &mut clock);
        }
    }
    shared.drain_requests(|| io::Error::other("RustySteel is closing"));
}

fn connected_loop(shared: &Arc<Shared>, session: &mut Session<HidStation>, clock: &mut RealClock) {
    while !shared.stopping.load(SeqCst) {
        // Process any queued setting changes first.
        while !shared.stopping.load(SeqCst) {
            let next = shared.requests.lock().unwrap_or_else(|e| e.into_inner()).pop_front();
            let Some(req) = next else { break };
            if req.deadline <= Instant::now() {
                let _ = req.reply.send(Err(request_timeout()));
                continue;
            }
            session.station_mut().deadline = Some(req.deadline);
            let res = session.set_setting(req.setting, req.value, &win::gg_running, clock);
            session.station_mut().deadline = None;
            shared.set_state(Some(session.state().clone()));
            let disconnected = res.as_ref().is_err_and(|e| {
                !matches!(
                    e.kind(),
                    io::ErrorKind::PermissionDenied | io::ErrorKind::InvalidInput | io::ErrorKind::Other
                )
            });
            let gg_locked = session.state().locked == Some(HeadsetLock::Gg);
            let _ = req.reply.send(res);
            if gg_locked || disconnected {
                return;
            }
        }

        // Flush pending flash save if due.
        if let Err(e) = session.flush_save(false, &win::gg_running, clock) {
            log!("headset save: {e}");
            shared.set_state(Some(session.state().clone()));
            if session.state().locked.is_some() {
                return;
            }
        }

        if win::gg_running() {
            session.lock_gg();
            shared.set_state(Some(session.state().clone()));
            return;
        }

        let mut handles = vec![shared.stop_event.0, shared.wake_event.0, shared.device_event.0];
        let read_events = session.station().read_events();
        handles.extend_from_slice(&read_events);

        let timeout = session.save_due_in(Instant::now());
        let signaled = win::wait_any(&handles, timeout);

        match signaled {
            Some(0) => return,   // stop_event
            Some(1) => continue, // wake_event (request or GG check)
            Some(2) => {
                // Device arrival/removal: check if our base station is still there.
                if !matches!(win::find_station(), Ok(Some(_))) {
                    shared.set_state(None);
                    shared.drain_requests(|| io::Error::other("Base station was unplugged"));
                    return;
                }
            }
            Some(_) => {
                // One of the overlapped HID reads completed.
                while !shared.stopping.load(SeqCst) {
                    match session.station_mut().try_take_any() {
                        Ok(Some(report)) => {
                            if win::gg_running() {
                                session.lock_gg();
                                shared.set_state(Some(session.state().clone()));
                                return;
                            }
                            match session.handle_report(&report, &win::gg_running, clock) {
                                Ok(true) => shared.set_state(Some(session.state().clone())),
                                Ok(false) => {}
                                Err(_) => return,
                            }
                        }
                        Ok(None) => break,
                        Err(_) => {
                            // Unplugged or stale handle.
                            shared.set_state(None);
                            shared.drain_requests(|| io::Error::other("Base station was unplugged"));
                            return;
                        }
                    }
                }
            }
            None => {} // save timer due; handled at top of loop
        }
    }
}

/// Waits with zero polling for a running GG/Engine process to exit using `OpenProcess(SYNCHRONIZE)`.
/// Falls back to a 5 s wait only if GG runs elevated and Windows refuses `SYNCHRONIZE`.
fn wait_for_gg_exit(shared: &Arc<Shared>, pids: &[u32]) {
    let procs: Vec<OwnedHandle> = pids.iter().take(8).filter_map(|&p| OwnedHandle::open_process_sync(p)).collect();
    let mut handles = vec![shared.stop_event.0, shared.device_event.0, shared.wake_event.0];
    for p in &procs {
        handles.push(p.0);
    }
    let timeout = if procs.is_empty() { Some(ELEVATED_GG_WAIT) } else { None };
    let _ = win::wait_any(&handles, timeout);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn monitor_starts_and_stops_cleanly_without_hardware() {
        let m = Monitor::start();
        let _ = m.status();
        let t0 = Instant::now();
        m.stop();
        assert!(t0.elapsed() < Duration::from_secs(2), "stop must not block");
    }
}
