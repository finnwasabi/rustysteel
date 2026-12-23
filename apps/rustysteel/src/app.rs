//! State shared by the tray, the pipe and the capture supervisor.
use crate::{autostart, children::Job, sound::Sound, tray};
use rustysteel_common::{
    config::{self, Config},
    hotkey,
    ipc::{Conn, Request, Response, Role, Server, Status},
    log,
};
use std::{
    path::PathBuf,
    process::Child,
    sync::{
        atomic::{AtomicBool, AtomicU32, Ordering::SeqCst},
        Arc, Mutex, MutexGuard,
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};

const TICK: Duration = Duration::from_millis(100);
const MAX_DELAY: Duration = Duration::from_secs(30);

pub struct App {
    dir: PathBuf,
    config: Mutex<Config>,
    job: Option<Job>,
    ui: Mutex<Option<Child>>,
    started: Instant,
    stopping: AtomicBool,
    restart_capture: AtomicBool,
    capture_pid: AtomicU32,
    capture_restarts: AtomicU32,
    save_clip: AtomicBool,
    game: Mutex<Option<String>>,
    last_clip: Mutex<Option<Result<String, String>>>,
    sound: Mutex<Sound>,
    /// The master volume has changed since the last save
    unsaved: AtomicBool,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl App {
    pub fn new(dir: PathBuf, config: Config) -> Self {
        let job = Job::new().map_err(|e| log!("job object: {e}")).ok();
        Self {
            sound: Mutex::new(Sound::new(&dir)),
            unsaved: AtomicBool::new(false),
            dir,
            config: Mutex::new(config),
            job,
            ui: Mutex::new(None),
            started: Instant::now(),
            stopping: AtomicBool::new(false),
            restart_capture: AtomicBool::new(false),
            capture_pid: AtomicU32::new(0),
            capture_restarts: AtomicU32::new(0),
            save_clip: AtomicBool::new(false),
            game: Mutex::new(None),
            last_clip: Mutex::new(None),
        }
    }

    pub fn config(&self) -> Config {
        lock(&self.config).clone()
    }

    /// Saves first, so memory and disk never disagree.
    pub fn set_config(&self, new: Config) -> std::io::Result<()> {
        for key in [
            &new.capture.save_hotkey,
            &new.sound.master_up,
            &new.sound.master_down,
            &new.sound.master_mute,
        ] {
            if !key.is_empty() && hotkey::parse(key).is_none() {
                return Err(std::io::Error::other(format!("not a hotkey: {key}")));
            }
        }
        let mut cur = lock(&self.config);
        new.save(&self.dir)?;
        if new.general.start_with_windows != cur.general.start_with_windows {
            autostart::apply(new.general.start_with_windows)?;
        }
        if new.capture != cur.capture {
            self.restart_capture(); // it reads its settings once, at start
        }
        let sound = new.sound != cur.sound;
        *cur = new;
        drop(cur);
        if sound {
            self.apply_sound();
        }
        Ok(())
    }

    /// Reads the settings under the lock, so that the last change always wins.
    pub fn apply_sound(&self) {
        let mut sound = lock(&self.sound);
        let config = self.config().sound;
        sound.apply(&config);
    }

    pub fn stop_sound(&self) {
        lock(&self.sound).stop();
    }

    fn set_volume(&self, channel: u32, volume: f32) -> std::io::Result<()> {
        if channel != 0 {
            return lock(&self.sound).set_volume(channel, volume);
        }
        self.set_master(|s| s.master = volume)
    }

    fn set_mute(&self, channel: u32, muted: bool) -> std::io::Result<()> {
        if channel != 0 {
            return lock(&self.sound).set_mute(channel, muted);
        }
        self.set_master(|s| s.master_muted = muted)
    }

    /// Takes effect at once. The settings file follows later, because a knob sends many small steps.
    fn set_master(&self, edit: impl FnOnce(&mut config::Sound)) -> std::io::Result<()> {
        let mut config = lock(&self.config);
        edit(&mut config.sound);
        config.sound.master = config.sound.master.clamp(0.0, 1.0);
        let now = config.sound.clone();
        drop(config);
        self.unsaved.store(true, SeqCst);
        lock(&self.sound).set_master(&now);
        Ok(())
    }

    /// One step of the volume knob, up or down.
    pub fn turn_master(&self, up: bool) {
        let _ = self.set_master(|s| {
            s.master += if up { 0.02 } else { -0.02 };
            s.master_muted &= !up;
        });
    }

    pub fn toggle_master(&self) {
        let _ = self.set_master(|s| s.master_muted = !s.master_muted);
    }

    pub fn save_volume(&self) {
        if self.unsaved.swap(false, SeqCst) {
            if let Err(e) = lock(&self.config).save(&self.dir) {
                log!("volume not saved: {e}");
            }
        }
    }

    fn edit_preset(&self, id: &str, edit: impl FnOnce(&Sound) -> std::io::Result<()>) -> std::io::Result<Response> {
        edit(&lock(&self.sound))?;
        let s = self.config().sound;
        if [&s.game, &s.chat, &s.media, &s.aux].iter().any(|c| c.preset == id) {
            self.apply_sound();
        }
        lock(&self.sound).preset(id)
    }

    fn import_sonar(&self) -> std::io::Result<Response> {
        let found = crate::sound::import(&self.dir)?;
        let mut config = self.config();
        let s = &mut config.sound;
        for (number, id) in &found.selected {
            if let Some(c) = crate::sound::channel(s, *number).filter(|c| c.preset.is_empty()) {
                c.preset = id.clone();
            }
        }
        if s.outputs.is_empty() {
            s.outputs.extend(found.output);
        }
        self.set_config(config)?;
        Ok(Response::Imported {
            presets: found.new,
            skipped: found.skipped,
        })
    }

    pub fn restart_capture(&self) {
        self.restart_capture.store(true, SeqCst);
    }

    pub fn stop(&self) {
        self.stopping.store(true, SeqCst);
    }

    /// Starts the window. A second UI process brings the first one forward and leaves.
    pub fn open_ui(&self) -> std::io::Result<()> {
        let child = self.start("rustysteel-ui.exe")?;
        let mut ui = lock(&self.ui);
        // Keep the older child only while it runs, it is the one that owns the window.
        if ui.as_mut().is_none_or(|c| !matches!(c.try_wait(), Ok(None))) {
            *ui = Some(child);
        }
        Ok(())
    }

    fn start(&self, exe: &str) -> std::io::Result<Child> {
        let path = std::env::current_exe()?.with_file_name(exe);
        let child = std::process::Command::new(path).spawn()?;
        if let Some(job) = &self.job {
            if let Err(e) = job.add(&child) {
                log!("{exe} is not tied to this process: {e}");
            }
        }
        Ok(child)
    }

    fn status(&self) -> Status {
        Status {
            version: env!("CARGO_PKG_VERSION").into(),
            uptime_seconds: self.started.elapsed().as_secs(),
            capture_pid: Some(self.capture_pid.load(SeqCst)).filter(|p| *p != 0),
            capture_restarts: self.capture_restarts.load(SeqCst),
            game: lock(&self.game).clone(),
            last_clip: lock(&self.last_clip).clone(),
            sound: lock(&self.sound).status(),
        }
    }

    pub fn serve(self: &Arc<Self>, mut server: Server) {
        let app = self.clone();
        std::thread::spawn(move || loop {
            match server.accept() {
                Ok(conn) => {
                    let app = app.clone();
                    std::thread::spawn(move || app.talk(conn));
                }
                Err(e) => {
                    log!("pipe: {e}");
                    std::thread::sleep(Duration::from_secs(1));
                }
            }
        });
    }

    fn talk(&self, mut conn: Conn) {
        let mut role = None;
        loop {
            let req = match conn.receive() {
                Ok(Some(r)) => r,
                Ok(None) => break,
                Err(e) => {
                    log!("bad message from {role:?}: {e}");
                    let _ = conn.send(&Response::Error { message: e.to_string() });
                    break;
                }
            };
            let done = |r: std::io::Result<()>| r.map_or_else(|e| Response::Error { message: e.to_string() }, |()| Response::Ok);
            let tell = |r: std::io::Result<Response>| r.unwrap_or_else(|e| Response::Error { message: e.to_string() });
            let answer = match req {
                Request::Hello { role: r, pid } => {
                    log!("{r:?} connected, pid {pid}");
                    role = Some(r);
                    Response::Ok
                }
                Request::Poll if self.stopping.load(SeqCst) || self.capture_should_stop(role) => Response::Stop,
                Request::Poll if role == Some(Role::Capture) && self.save_clip.swap(false, SeqCst) => Response::SaveClip,
                Request::Poll => Response::Ok,
                Request::Status => Response::Status { status: self.status() },
                Request::GetConfig => Response::Config { config: self.config() },
                Request::SetConfig { config } => done(self.set_config(config)),
                Request::RestartCapture => {
                    self.restart_capture();
                    Response::Ok
                }
                Request::SaveClip if lock(&self.game).is_none() => Response::Error {
                    message: "no game is being recorded".into(),
                },
                Request::SaveClip => {
                    self.save_clip.store(true, SeqCst);
                    Response::Ok
                }
                Request::Recording { game } => {
                    log!("recording: {game:?}");
                    *lock(&self.game) = game;
                    Response::Ok
                }
                Request::ClipSaved { result } => {
                    log!("clip: {result:?}");
                    if self.config().capture.notify {
                        tray::tell_clip(&result);
                    }
                    *lock(&self.last_clip) = Some(result);
                    Response::Ok
                }
                Request::Mixer => {
                    let config = self.config().sound;
                    tell(lock(&self.sound).mixer(&config))
                }
                Request::SetVolume { channel, volume } => done(self.set_volume(channel, volume)),
                Request::SetMute { channel, muted } => done(self.set_mute(channel, muted)),
                Request::Outputs => tell(crate::sound::outputs()),
                Request::Presets { channel } => tell(lock(&self.sound).presets(channel)),
                Request::GetPreset { id } => tell(lock(&self.sound).preset(&id)),
                Request::SavePreset { id, data } => tell(self.edit_preset(&id, |s| s.save_preset(&id, data))),
                Request::ResetPreset { id } => tell(self.edit_preset(&id, |s| s.reset_preset(&id))),
                Request::ImportSonar => tell(self.import_sonar()),
                Request::OpenUi => done(self.open_ui()),
                Request::Quit => {
                    tray::quit();
                    Response::Ok
                }
            };
            if conn.send(&answer).is_err() {
                break;
            }
        }
    }

    fn capture_should_stop(&self, role: Option<Role>) -> bool {
        role == Some(Role::Capture) && (self.restart_capture.load(SeqCst) || !lock(&self.config).capture.enabled)
    }

    /// Keeps the capture process running while it is enabled. Repeated crashes wait longer each time.
    pub fn supervise_capture(self: Arc<Self>) -> JoinHandle<()> {
        std::thread::spawn(move || {
            let mut delay = Duration::from_millis(500);
            while !self.stopping.load(SeqCst) {
                if !self.config().capture.enabled {
                    std::thread::sleep(TICK);
                    continue;
                }
                self.restart_capture.store(false, SeqCst);
                let born = Instant::now();
                let result = self.start("rustysteel-capture.exe").map(|c| self.watch(c));
                self.capture_pid.store(0, SeqCst);
                *lock(&self.game) = None;
                self.save_clip.store(false, SeqCst);
                match result {
                    Ok(true) => {
                        delay = Duration::from_millis(500);
                        continue;
                    }
                    Ok(false) => log!("capture died"),
                    Err(e) => log!("capture did not start: {e}"),
                }
                self.capture_restarts.fetch_add(1, SeqCst);
                if born.elapsed() > Duration::from_secs(60) {
                    delay = Duration::from_millis(500);
                }
                let until = Instant::now() + delay;
                while Instant::now() < until && !self.stopping.load(SeqCst) {
                    std::thread::sleep(TICK);
                }
                delay = (delay * 2).min(MAX_DELAY);
            }
        })
    }

    /// Waits for the process to end. True when it ended because it was asked to.
    fn watch(&self, mut child: Child) -> bool {
        self.capture_pid.store(child.id(), SeqCst);
        log!("capture started, pid {}", child.id());
        let mut asked: Option<Instant> = None;
        loop {
            match child.try_wait() {
                Ok(None) => {}
                Ok(Some(s)) => return s.success(),
                Err(_) => return false,
            }
            let stop = self.stopping.load(SeqCst) || self.capture_should_stop(Some(Role::Capture));
            if stop && asked.get_or_insert_with(Instant::now).elapsed() > Duration::from_secs(3) {
                log!("capture did not stop in time");
                let _ = child.kill();
                let _ = child.wait();
                return true;
            }
            std::thread::sleep(TICK);
        }
    }
}
