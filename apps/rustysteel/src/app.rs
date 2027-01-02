//! State shared by the tray, the pipe and the capture supervisor.
use crate::{
    autostart::{self, Rescue},
    children::Job,
    gg, keys, moments,
    overlay::{self, Note},
    routes,
    screen_record::ScreenRecord,
    sound::{Gauges, Sound},
    switcher::{self, Seen},
    tray, update,
};
use rustysteel_audio::{
    cables,
    device::{self, Com},
    direct::{self, Direct},
    driver, presets, takeover,
};
use rustysteel_common::{
    clips,
    config::{self, Config},
    ipc::{Conn, MicAction, Request, Response, Role, ScreenRecordingResult, Server, Source, Status, TuneReviewAction, Update},
    locale, log, named, processes,
};
use std::{
    io,
    path::{Path, PathBuf},
    process::Child,
    sync::{
        atomic::{
            AtomicBool, AtomicU32, AtomicU64, AtomicU8,
            Ordering::{Relaxed, SeqCst},
        },
        mpsc::{Receiver, RecvTimeoutError},
        Arc, Mutex, MutexGuard, OnceLock,
    },
    thread::{JoinHandle, Thread},
    time::{Duration, Instant},
};

const TICK: Duration = Duration::from_millis(100);
/// Time for the capture process to end. It may still have a clip to write, and a long one takes longer.
fn time_to_stop(c: &config::Capture) -> Duration {
    Duration::from_secs(8 + c.clip_seconds as u64 / 20)
}
/// A long video is already on disk, but finalizing its sample tables and syncing a large file needs a bounded extra wait.
const FINALIZE: Duration = Duration::from_secs(45);
/// Time for a capture process that was asked to end. Feeding the result back in means that it never gets shorter.
fn drain_time(wait: Duration, video: bool) -> Duration {
    if video {
        wait.max(FINALIZE)
    } else {
        wait
    }
}
const MAX_DELAY: Duration = Duration::from_secs(30);

/// Windows can report a security block once and only a missing file on later
/// attempts. Keep that first diagnosis until the user requests a restart.
fn capture_failure(error: &std::io::Error) -> (String, bool) {
    match error.raw_os_error() {
        Some(code @ (225 | 226)) => (format!("Windows blocked rustysteel-capture.exe (error {code}). Check Protection history in Windows Security or your antivirus report. Keep protection on."), true),
        Some(2 | 3) => ("rustysteel-capture.exe is missing. Check your antivirus history and verify the installation before retrying.".into(), true),
        _ => (format!("Could not start the recorder. {error}"), false),
    }
}
/// Before a volume that could not be saved is tried again
const AGAIN: Duration = Duration::from_secs(60);
/// Between two looks for a new version, and after one that failed or was put off
const DAY: Duration = Duration::from_secs(24 * 3600);
const LATER: Duration = Duration::from_secs(1800);
/// Reopening the window is not a reason to ask GitHub again right after a look.
const UPDATE_OPEN_COOLDOWN: Duration = Duration::from_secs(60);
/// Time for the installer of GG, which the user goes through
const SETUP: Duration = Duration::from_secs(3600);
/// Time for the window to save what was changed, when nobody can be asked. It takes at most 1.5 s.
const FAREWELL: Duration = Duration::from_millis(2500);

pub struct App {
    dir: PathBuf,
    config: Mutex<Config>,
    job: Option<Job>,
    ui: Mutex<Option<Child>>,
    started: Instant,
    stopping: AtomicBool,
    /// The thread of `follow_direct`, and the loudest sample that it saw, as f32 bits
    direct: OnceLock<Thread>,
    direct_peak: AtomicU32,
    restart_capture: AtomicBool,
    /// Explicit temporary screen capture. Only changed under the config lock; never saved.
    manual_desktop: AtomicBool,
    /// Explicit video session; no preference or permission persists.
    screen_record: Mutex<ScreenRecord>,
    capture_pid: AtomicU32,
    capture_restarts: AtomicU32,
    capture_problem: Mutex<Option<String>>,
    /// The user asked for a restart. Set under the config lock, and used up by the next launch.
    retry_capture: AtomicBool,
    save_clip: AtomicBool,
    /// Goes up with every change of the settings, under their lock. The volume of everything does not count.
    revision: AtomicU64,
    /// Until when the hotkeys are let go
    free_keys: Mutex<Option<Instant>>,
    game: Mutex<Option<String>>,
    /// Process id of the game that was last said to be recorded
    announced: AtomicU32,
    /// The microphone is switched off in clips, until this program ends
    mic_off: AtomicBool,
    /// 0 = not reported, 1 = unavailable, 2 = opened. Cleared on child restart.
    clip_mic_available: AtomicU8,
    last_clip: Mutex<Option<Result<String, String>>>,
    /// Clips since the last game ended
    fresh: Mutex<Vec<String>>,
    /// Clips of the last match that the user has not looked at yet
    review: Mutex<Vec<String>>,
    sound: Mutex<Sound>,
    // Serializes user-initiated tuning transitions across IPC connections, especially save vs cancel.
    tune_operations: Mutex<()>,
    /// The game whose preset is in use
    playing: Mutex<Option<Seen>>,
    /// The master volume has changed since the last save
    unsaved: AtomicBool,
    /// Why it could not be saved, and when to try again
    trouble: Mutex<Option<(String, Instant)>>,
    /// Another user is at the PC now.
    away: AtomicBool,
    /// Ends the speaker test that runs
    testing: Mutex<Arc<AtomicBool>>,
    /// Why the settings file could not be used
    problem: Option<String>,
    rescue: Mutex<Rescue>,
    /// Quit was chosen, and the window is still there
    leaving: AtomicBool,
    /// How far SteelSeries GG has come, see `get_gg`
    source: Mutex<Source>,
    /// Held while the channels change, see `setup`
    changing_channels: Mutex<()>,
    stop_gg: AtomicBool,
    update: Mutex<Update>,
    ready: Mutex<Option<update::Ready>>,
    installer: Mutex<update::Installer>,
    /// The user wants to know now whether there is a new version.
    look_now: AtomicBool,
    /// The window was opened, without overriding the automatic update preference.
    look_on_open: AtomicBool,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Release driver setup exclusion before refreshing sound from the latest
/// config, even if switching routes or writing their settings failed.
fn finish_channel_setup<T>(setup: MutexGuard<'_, ()>, result: io::Result<T>, reapply: impl FnOnce()) -> io::Result<T> {
    drop(setup);
    reapply();
    result
}

/// The child alone sees the effective source settings. The temporary permission
/// covers the selected screen, not automatic game saves the user had turned off.
fn effective_capture(c: &config::Capture, manual: bool) -> config::Capture {
    let mut c = c.clone();
    if manual {
        if !(c.enabled && c.games) {
            c.auto.enabled = false;
        }
        (c.enabled, c.games, c.desktop) = (true, true, true);
    }
    c
}

/// A pure desktop recorder may finish its last clip after readiness was
/// cleared. Keep the connection's source separate from the global UI label.
/// Continuous Screen and Screen (game) preserve their previous review behavior.
fn review_source(role: Option<Role>, last: Option<&str>, current: Option<&str>) -> bool {
    let source = if role == Some(Role::Capture) { last.or(current) } else { current };
    source != Some("Desktop")
}

fn next_master_recording(enabled: bool, manual: bool) -> bool {
    !(enabled || manual)
}

fn capture_source_changed(old: &config::Capture, new: &config::Capture) -> bool {
    (old.enabled, old.games, old.desktop, &old.screen) != (new.enabled, new.games, new.desktop, &new.screen)
}

/// The settings without those that the capture process never reads or is told of while it records, see `news`. Starting it
/// again would cost the last minute.
fn recording(c: &config::Capture) -> config::Capture {
    let mut c = c.clone();
    (c.notify, c.notify_volume, c.show_gg_clips) = (false, 0.0, false);
    (c.hotkey, c.desktop_hotkey, c.auto, c.review, c.gg_notes, c.gg_clip_dir) = Default::default();
    // Changing the preferred mic while its track is disabled does not alter this recording.
    if !c.microphone {
        c.microphone_device.clear();
    }
    c
}

/// What a running recording has to hear about, when it is not what it was `told` last
fn news(c: &config::Capture, told: &mut Option<(config::AutoClip, bool)>) -> Option<Response> {
    let (auto, review) = told.as_ref()?;
    if (auto, review) == (&c.auto, &c.review) {
        return None;
    }
    *told = Some((c.auto.clone(), c.review));
    Some(Response::Rules {
        auto: c.auto.clone(),
        review: c.review,
    })
}

/// How to save a clip, for the message that a recording has started
fn how_to_save(c: &config::Capture, general: &config::General) -> String {
    let last = match c.clip_seconds {
        60 => locale::message(general, "native.record.minute", "minute", &[]),
        s if s % 60 == 0 => locale::message(general, "native.record.minutes", "{n} minutes", &[("n", &(s / 60).to_string())]),
        s => locale::message(general, "native.record.seconds", "{n} seconds", &[("n", &s.to_string())]),
    };
    match c.save_hotkey.as_str() {
        "" => locale::message(general, "native.record.no_key", "No key saves clips. Choose one in the settings", &[]),
        key => locale::message(
            general,
            "native.record.save_key",
            "{key} saves the last {last}",
            &[("key", key), ("last", &last)],
        ),
    }
}

/// Takes a preset out of everything that names it.
fn forget_preset(s: &mut config::Sound, id: &str) {
    for c in [&mut s.game, &mut s.mic, &mut s.chat, &mut s.media, &mut s.aux] {
        if c.preset == id {
            c.preset.clear();
        }
    }
    for p in s.profiles.games.iter_mut().map(|g| &mut g.preset).chain([&mut s.profiles.desktop]) {
        if p == id {
            p.clear();
        }
    }
    // Empty and not `None`, or the preset of the game would stay on after the game.
    if s.profiles.before.as_deref() == Some(id) {
        s.profiles.before = Some(String::new());
    }
}

/// Watches for Sonar next to our own sound, and says so once each time.
#[derive(Default)]
struct Both {
    looked: Option<Instant>,
    told: bool,
}

impl Both {
    /// Going through all processes is worth it only now and then.
    fn due(&self, now: Instant) -> bool {
        self.looked.is_none_or(|t| now.saturating_duration_since(t) > Duration::from_secs(30))
    }

    fn news(&mut self, twice: bool) -> bool {
        self.looked = Some(Instant::now());
        let before = std::mem::replace(&mut self.told, twice);
        twice && !before
    }
}

// Let short visits to other windows during Alt+Tab pass before choosing a game.
const SETTLE: Duration = Duration::from_millis(50);

#[derive(Debug, PartialEq)]
enum GameCheck {
    Wait(Duration),
    Foreground,
    Poll,
    Search,
}

fn foreground_changed(changes: &Receiver<()>, delay: Duration, settling: bool) -> bool {
    // During a burst, leave one wake queued instead of waking for every window.
    if settling {
        std::thread::sleep(delay);
        return changes.try_recv().is_ok();
    }
    match changes.recv_timeout(delay) {
        Ok(()) => true,
        Err(RecvTimeoutError::Timeout) => false,
        Err(RecvTimeoutError::Disconnected) => {
            std::thread::sleep(delay);
            false
        }
    }
}

fn game_check(now: Instant, poll: Instant, settled: Option<Instant>, round: u32) -> GameCheck {
    // Even a steady stream of events can delay a poll by at most one settling time.
    let due = settled.map_or(poll, |t| t.min(poll + SETTLE));
    if now < due {
        GameCheck::Wait(due - now)
    } else if now < poll {
        GameCheck::Foreground
    } else if round == 0 {
        GameCheck::Search
    } else {
        GameCheck::Poll
    }
}

/// One schedule for daily, on-open and explicit update requests.
struct UpdateSchedule {
    next: Instant,
    last: Option<Instant>,
    pending_open: bool,
}

impl UpdateSchedule {
    fn new(now: Instant) -> Self {
        // Signing in is busy enough. An explicit opening need not wait.
        Self {
            next: now + Duration::from_secs(90),
            last: None,
            pending_open: false,
        }
    }

    fn due(&mut self, now: Instant, asked: bool, opened: bool, automatic: bool, plays: impl FnOnce() -> bool) -> bool {
        if !automatic {
            self.pending_open = false;
        } else if opened && self.last.is_none_or(|t| now.saturating_duration_since(t) >= UPDATE_OPEN_COOLDOWN) {
            self.pending_open = true;
        }
        if asked {
            self.pending_open = false;
            return true;
        }
        if !automatic || (!self.pending_open && now < self.next) {
            return false;
        }
        if plays() {
            // Keep a request from opening the window until the game ends. Daily
            // background checks still back off when somebody plays.
            if !self.pending_open {
                self.next = now + LATER;
            }
            return false;
        }
        self.pending_open = false;
        true
    }

    fn finished(&mut self, now: Instant, known: bool) {
        self.last = Some(now);
        self.next = now + if known { DAY } else { LATER };
    }
}

impl App {
    pub fn new(dir: PathBuf, config: Config, problem: Option<String>) -> Self {
        let job = Job::new().map_err(|e| log!("job object: {e}")).ok();
        Self {
            sound: Mutex::new(Sound::new(&dir)),
            tune_operations: Mutex::new(()),
            playing: Mutex::new(None),
            unsaved: AtomicBool::new(false),
            trouble: Mutex::default(),
            away: AtomicBool::new(false),
            testing: Mutex::default(),
            problem,
            rescue: Mutex::default(),
            leaving: AtomicBool::new(false),
            source: Mutex::default(),
            changing_channels: Mutex::default(),
            stop_gg: AtomicBool::new(false),
            update: Mutex::default(),
            ready: Mutex::default(),
            installer: Mutex::default(),
            look_now: AtomicBool::new(false),
            look_on_open: AtomicBool::new(false),
            dir,
            config: Mutex::new(config),
            job,
            ui: Mutex::new(None),
            started: Instant::now(),
            stopping: AtomicBool::new(false),
            direct: OnceLock::new(),
            direct_peak: AtomicU32::new(0),
            restart_capture: AtomicBool::new(false),
            manual_desktop: AtomicBool::new(false),
            screen_record: Mutex::new(ScreenRecord::default()),
            capture_pid: AtomicU32::new(0),
            capture_restarts: AtomicU32::new(0),
            capture_problem: Mutex::default(),
            retry_capture: AtomicBool::new(false),
            save_clip: AtomicBool::new(false),
            revision: AtomicU64::new(1),
            free_keys: Mutex::default(),
            game: Mutex::new(None),
            announced: AtomicU32::new(0),
            mic_off: AtomicBool::new(false),
            clip_mic_available: AtomicU8::new(0),
            last_clip: Mutex::new(None),
            fresh: Mutex::default(),
            review: Mutex::default(),
        }
    }

    /// Whether the hotkeys are let go now, so that the window can hear one of them
    pub fn keys_are_free(&self) -> bool {
        lock(&self.free_keys).is_some_and(|t| Instant::now() < t)
    }

    pub fn config(&self) -> Config {
        lock(&self.config).clone()
    }

    /// Settings from the window. The volume of everything has a request of its own, so the one in here can only be old.
    /// False when they have changed since `revision`, which is the one that the new ones were made from.
    pub fn set_config(&self, new: Config, revision: Option<u64>) -> std::io::Result<bool> {
        self.update(|c| {
            if revision.is_some_and(|r| r != self.revision.load(SeqCst)) {
                return Ok(false);
            }
            let now = (c.sound.master, c.sound.master_muted, c.capture.gg_notes);
            *c = new;
            (c.sound.master, c.sound.master_muted, c.capture.gg_notes) = now;
            Ok(true)
        })
    }

    /// Changes the settings as they are now, so that two changes at the same time are both kept. `edit` must be quick and
    /// must not touch the settings or the sound in any other way.
    pub fn update<T>(&self, edit: impl FnOnce(&mut Config) -> std::io::Result<T>) -> std::io::Result<T> {
        self.update_recording(false, |c, _| edit(c))
    }

    /// Changing the saved source switches ends a temporary desktop session.
    /// The master pause can also end it without changing already-paused settings.
    fn update_recording<T>(&self, end_manual: bool, edit: impl FnOnce(&mut Config, bool) -> std::io::Result<T>) -> std::io::Result<T> {
        let mut cur = lock(&self.config);
        let mut new = cur.clone();
        let desktop = self.manual_desktop.load(SeqCst);
        let video = lock(&self.screen_record).active();
        let result = edit(&mut new, desktop || video)?;
        new.capture.check_memory(&cur.capture, config::memory_for_clips())?;
        let source_changed = capture_source_changed(&cur.capture, &new.capture);
        let keep_manual = desktop && !end_manual && !source_changed;
        let interrupt_video = video && (end_manual || source_changed || recording(&cur.capture) != recording(&new.capture));
        if new == *cur {
            if interrupt_video {
                lock(&self.screen_record).stop();
                self.restart_capture_raw();
            }
            self.set_capture_source(&cur.capture, &new.capture, keep_manual);
            return Ok(result);
        }
        keys::check(&cur, &new)?;
        // Commit the whole config only after an explicit startup change can be applied. A failure leaves the old
        // settings in memory and on disk, with any attempted registry changes restored where possible.
        autostart::save_config(cur.general.start_with_windows, new.general.start_with_windows, || new.save(&self.dir))?;
        let exes = |c: &Config| c.sound.profiles.games.iter().map(|g| g.exe.clone()).collect::<Vec<_>>();
        if interrupt_video {
            // Only after the saved config change succeeded. In particular
            // master pause/exclusions must end the video, not regrant capture.
            lock(&self.screen_record).stop();
            self.restart_capture_raw();
        }
        self.set_capture_source(&cur.capture, &new.capture, keep_manual);
        if exes(&new) != exes(&cur) {
            self.restart_capture(); // it reads its settings once, at start
        }
        let removed: Vec<String> = cur
            .board
            .sounds
            .iter()
            .filter(|old| !new.board.sounds.iter().any(|kept| kept.id == old.id))
            .map(|old| old.id.clone())
            .collect();
        let (sound, board) = (new.sound != cur.sound, new.board != cur.board);
        *cur = new;
        self.revision.fetch_add(1, SeqCst);
        drop(cur);
        crate::tray::look_at_keys();
        if !removed.is_empty() {
            let s = lock(&self.sound);
            for id in &removed {
                s.stop_sound(id);
            }
        }
        if sound {
            self.apply_sound();
        } else if board {
            lock(&self.sound).set_board(&self.config());
        }
        Ok(result)
    }

    /// The right to change the channels. It is only tried for, and only while the sound is locked:
    /// nobody waits for it, and a mere look at it never makes it seem taken to somebody else.
    fn setup(&self, _sound: &Sound) -> std::io::Result<MutexGuard<'_, ()>> {
        match self.changing_channels.try_lock() {
            Ok(setup) => Ok(setup),
            Err(std::sync::TryLockError::Poisoned(e)) => Ok(e.into_inner()),
            Err(std::sync::TryLockError::WouldBlock) => Err(std::io::Error::other("Sound setup is already running")),
        }
    }

    /// Reads the settings under the lock, so that the last change always wins.
    pub fn apply_sound(&self) {
        let mut sound = lock(&self.sound);
        if self.stopping.load(SeqCst) {
            return; // the channels go back to Sonar now, or are there already
        }
        if self.setup(&sound).is_err() {
            return; // `other_channels` does this as soon as the channels are there
        }
        if self.away.load(SeqCst) {
            return sound.stop();
        }
        let config = self.config();
        sound.apply(&config.sound);
        sound.set_board(&config);
        // Its uninstaller takes the driver along, so do not wait for the next look.
        if config.sound.enabled && !driver::kept(&self.dir) && std::env::var_os("RUSTYSTEEL_INSTANCE").is_none() {
            let _ = driver::keep(&self.dir).map_err(|e| log!("no copy of the driver: {e}"));
        }
    }

    /// Plays a sound of the soundboard, or stops it when it plays.
    fn play_sound(&self, id: &str, quiet: bool) -> std::io::Result<()> {
        self.play_sound_with(id, quiet, || {})
    }

    fn play_sound_with(&self, id: &str, quiet: bool, after_load: impl FnOnce()) -> std::io::Result<()> {
        // Lock order across App is always `sound` before `config`.
        let sound = lock(&self.sound);
        if !lock(&self.config).board.sounds.iter().any(|n| n.id == id) {
            return Err(std::io::Error::other("this sound is not on the soundboard"));
        }
        if sound.stop_if_playing(id) {
            return Ok(());
        }
        // Read the file without holding `self.config`, then re-check and start under `sound` -> `config`.
        let samples = sound.load(id)?;
        after_load();
        let config = lock(&self.config);
        let Some(noise) = config.board.sounds.iter().find(|n| n.id == id) else {
            return Err(std::io::Error::other("this sound is not on the soundboard"));
        };
        sound.start(noise, &config.board, samples, quiet);
        Ok(())
    }

    /// For a key of the soundboard, as it is written in the settings
    pub fn sound_key(self: &Arc<Self>, key: String) {
        let app = self.clone();
        // Away from the message loop: the disk may have to wake up.
        rustysteel_common::named("chore", move || {
            let board = lock(&app.config).board.clone();
            if board.stop_key == key {
                return lock(&app.sound).stop_sounds();
            }
            let id = board.sounds.iter().find(|n| n.key == key).map(|n| n.id.clone());
            if let Some(Err(e)) = id.map(|id| app.play_sound(&id, false)) {
                log!("soundboard: {e}");
            }
        });
    }

    /// Frees sounds that have ended.
    pub fn tidy(&self) {
        if let Ok(s) = self.sound.try_lock() {
            s.tidy();
        }
    }

    /// The channels belong to the whole PC, so they go back while another user is at it, who may run this program too.
    pub fn set_away(self: &Arc<Self>, away: bool) {
        self.away.store(away, SeqCst);
        if away {
            self.cancel_screen_recording();
        }
        let app = self.clone();
        // Away from the message loop, because it takes a moment.
        named("user switch", move || app.apply_sound());
    }

    pub fn stop_sound(&self) {
        lock(&self.sound).stop();
        self.rescue();
        // An update replaces our files as soon as this process is gone, so nobody may hold on to them.
        lock(&self.rescue).dismiss();
    }

    /// Sees to it that a PC that loses its power now does not come back silent.
    pub fn rescue(&self) {
        let starts = lock(&self.config).general.start_with_windows;
        lock(&self.rescue).keep(takeover::taken(&self.dir), starts);
    }

    fn set_volume(&self, channel: u32, volume: f32) -> std::io::Result<()> {
        let sound = lock(&self.sound);
        if channel == presets::MIC {
            return sound.set_volume(channel, volume);
        }
        let (master, take_over) = {
            let c = lock(&self.config);
            (c.sound.master.clamp(0.0, 1.0), c.sound.take_over)
        };
        let volume = volume.clamp(0.0, 1.0);
        let next = if channel == 0 {
            sound.follow_master(master, volume, take_over)?;
            volume
        } else {
            sound.set_playback(channel, volume, master, take_over)?
        };
        if next != master {
            let mut c = lock(&self.config);
            c.sound.master = next;
            sound.set_master(&c.sound);
            self.unsaved.store(true, SeqCst);
        }
        Ok(())
    }

    fn set_mute(&self, channel: u32, muted: bool) -> std::io::Result<()> {
        if channel != 0 {
            return lock(&self.sound).set_mute(channel, muted);
        }
        let sound = lock(&self.sound);
        let mut config = lock(&self.config);
        config.sound.master_muted = muted;
        sound.set_master(&config.sound);
        self.unsaved.store(true, SeqCst);
        Ok(())
    }

    /// One step of the volume knob, up or down.
    pub fn turn(&self, channel: u32, up: bool) {
        let (volume, muted) = self.volume(channel);
        let step = if up { 0.02 } else { -0.02 };
        let result = self.set_volume(channel, (volume + step).clamp(0.0, 1.0));
        let result = if muted && up {
            result.and_then(|()| self.set_mute(channel, false))
        } else {
            result
        };
        self.show_volume(channel, result);
    }

    pub fn toggle(&self, channel: u32) {
        let (_, muted) = self.volume(channel);
        self.show_volume(channel, self.set_mute(channel, !muted));
    }

    fn volume(&self, channel: u32) -> (f32, bool) {
        if channel != 0 {
            return lock(&self.sound).volume(channel).unwrap_or_default();
        }
        let s = &lock(&self.config).sound;
        (s.master, s.master_muted)
    }

    fn show_volume(&self, channel: u32, result: std::io::Result<()>) {
        if let Err(e) = result {
            return log!("volume of channel {channel}: {e}");
        }
        let config = self.config();
        if config.sound.overlay {
            let (volume, muted) = self.volume(channel);
            overlay::show(Note::Volume { channel, volume, muted }, &config.general);
        }
    }

    /// Plays on the next or previous device, for the hotkeys.
    pub fn next_output(&self, channel: u32, next: bool) {
        if let Err(e) = self.try_next_output(channel, next) {
            log!("next device: {e}");
        }
    }

    fn try_next_output(&self, channel: u32, next: bool) -> std::io::Result<()> {
        let mic = channel == presets::MIC;
        let outputs = match if mic { crate::sound::inputs()? } else { crate::sound::outputs()? } {
            Response::Outputs { outputs, .. } => outputs,
            Response::Inputs { inputs } => inputs,
            _ => return Ok(()),
        };
        let playing = lock(&self.sound).status().and_then(|s| match channel {
            0 => s.output,
            presets::MIC => s.mic.input,
            _ => s.outputs.iter().find(|o| o.0 == channel).map(|o| o.1.clone()),
        });
        let changed = self.update(|config| {
            let s = &mut config.sound;
            let out = if mic { &s.excluded_inputs } else { &s.excluded };
            let all: Vec<_> = outputs.iter().map(|o| o.0.clone()).filter(|d| !out.contains(d)).collect();
            let Some(new) = crate::sound::step(
                &all,
                &s.outputs,
                playing.as_ref().or(if mic { s.inputs.first() } else { s.outputs.first() }),
                next,
            ) else {
                return Ok(None);
            };
            let name = outputs.iter().find(|o| o.0 == new[0]).map(|o| o.1.clone()).unwrap_or_default();
            match crate::sound::channel(s, channel) {
                _ if mic => {
                    let first = new[0].clone();
                    s.inputs.retain(|i| *i != first);
                    s.inputs.insert(0, first);
                }
                Some(c) => c.output = new[0].clone(),
                None => s.outputs = new,
            }
            Ok(Some((name, s.overlay, config.general.clone())))
        })?;
        if let Some((name, true, general)) = changed {
            let note = Note::Clip {
                title: match channel {
                    0 => locale::message(&general, "native.output.playing_on", "Playing on", &[]),
                    presets::MIC => locale::message(&general, "native.output.microphone", "Microphone", &[]),
                    presets::GAME => locale::message(&general, "native.output.game_plays", "Game plays on", &[]),
                    presets::CHAT => locale::message(&general, "native.output.chat_plays", "Chat plays on", &[]),
                    presets::MEDIA => locale::message(&general, "native.output.media_plays", "Media plays on", &[]),
                    _ => locale::message(&general, "native.output.aux_plays", "Aux plays on", &[]),
                },
                detail: name,
                good: true,
            };
            overlay::show(note, &general);
        }
        Ok(())
    }

    fn route(&self, exe: &str, channel: u32) -> std::io::Result<()> {
        if exe.is_empty() {
            return Err(std::io::Error::other("a program needs a name"));
        }
        let exe = exe.to_lowercase();
        let was = self.config().sound.routes.get(&exe) == Some(&routes::DIRECT);
        let forget = |c: &mut Config| {
            c.sound.routes.remove(&exe);
            Ok(())
        };
        if channel == 0 {
            // Forgotten first, or it could be put back at once.
            self.update(forget)?;
            if was {
                self.leave_direct(&exe);
            }
            return routes::route(&exe, 0, None);
        }
        let output = lock(&self.sound).game_output();
        if channel == routes::DIRECT && output.as_deref().is_some_and(direct::slowed) {
            return Err(std::io::Error::other(
                "Effects of Windows add about 40 ms on this device, so the game is faster through RustySteel. To change that, open the sound settings of Windows, choose the device, and switch Audio enhancements off.",
            ));
        }
        routes::route(&exe, channel, output.as_deref())?;
        if was && channel != routes::DIRECT {
            self.leave_direct(&exe);
        }
        self.update(|c| {
            c.sound.routes.insert(exe, channel);
            Ok(())
        })?;
        self.wake_direct();
        Ok(())
    }

    /// Gives a program its full volume back, because the slider of its channel counts again.
    fn leave_direct(&self, exe: &str) {
        self.wake_direct();
        let Some(output) = lock(&self.sound).game_output() else { return };
        if let Err(e) = Com::new().and_then(|_com| direct::restore(&output, exe)) {
            log!("{exe}: volume not restored: {e}");
        }
    }

    /// Where `routes::DIRECT` leads now. On a device that is slower without RustySteel that is the Game channel after all.
    fn direct_device(&self) -> Option<String> {
        let output = lock(&self.sound).game_output()?;
        if direct::slowed(&output) {
            return Com::new().ok().and_then(|_com| crate::sound::endpoint(presets::GAME).ok());
        }
        Some(output)
    }

    fn wake_direct(&self) {
        if let Some(t) = self.direct.get() {
            t.unpark();
        }
    }

    /// Keeps the programs that go past the mixer on the right device, and as loud as the Game slider says.
    pub fn follow_direct(self: Arc<Self>) {
        named("direct", move || {
            let _ = self.direct.set(std::thread::current());
            let com = Com::new();
            let (mut now, mut said) = (None::<Direct>, String::new());
            while com.is_ok() && !self.stopping.load(SeqCst) {
                let config = self.config().sound;
                let exes: Vec<_> = config.routes.iter().filter(|r| *r.1 == routes::DIRECT).map(|r| r.0.clone()).collect();
                let output = if exes.is_empty() { None } else { lock(&self.sound).game_output() };
                let Some(output) = output else {
                    now = None;
                    self.direct_peak.store(0, Relaxed);
                    std::thread::park_timeout(Duration::from_secs(5));
                    continue;
                };
                let looked = (|| -> std::io::Result<bool> {
                    let old = now.as_ref().map(|d| d.device.clone());
                    if now.as_ref().is_none_or(|d| d.device != output || d.exes != exes) {
                        if old.is_some_and(|o| o != output) {
                            let to = self.direct_device();
                            for exe in &exes {
                                let _ = routes::route(exe, routes::DIRECT, to.as_deref());
                            }
                        }
                        now = Some(Direct::new(&output, &crate::sound::endpoint(presets::GAME)?, exes.clone())?);
                    }
                    let d = now.as_mut().expect("just made");
                    let gain = crate::sound::master(&config) * crate::sound::chat_mix(config.chat_mix, presets::GAME) as f32;
                    self.direct_peak.store(d.look(gain, config.take_over)?.to_bits(), Relaxed);
                    Ok(!d.is_empty())
                })();
                let here = looked.unwrap_or_else(|e| {
                    now = None;
                    if e.to_string() != said {
                        said = e.to_string();
                        log!("programs past the mixer: {said}");
                    }
                    false
                });
                // Windows wakes this thread for everything but the meter.
                std::thread::park_timeout(Duration::from_millis(if here { 50 } else { 2000 }));
            }
        });
    }

    fn add_channel(&self, channel: u32) -> std::io::Result<()> {
        let done = {
            let sound = lock(&self.sound); // nobody else may touch the effects now
            if self.stopping.load(SeqCst) {
                return Err(std::io::Error::other("RustySteel is closing"));
            }
            let _changing = self.setup(&sound)?; // let go before the sound, so no `apply_sound` is skipped
            crate::sound::add_channel(&self.dir, channel)
        };
        let done = done.and_then(|()| {
            self.update(|c| {
                c.sound.with_aux |= channel == rustysteel_audio::presets::AUX;
                Ok(())
            })
        });
        if done.is_err() {
            // A partially completed channel addition must not leave the
            // previous sound graph stranded, even when the config save failed.
            self.apply_sound();
        }
        done
    }

    /// Makes our own channels, also when Sonar's are there, or puts Sonar's back.
    fn install_channels(&self) -> std::io::Result<()> {
        self.other_channels(crate::channels::install)
    }

    /// The channels change while nobody plays them, so that everything of the old ones is given back first.
    fn other_channels(&self, change: fn(&Path) -> std::io::Result<()>) -> std::io::Result<()> {
        let (changing, levels) = {
            let mut sound = lock(&self.sound);
            if self.stopping.load(SeqCst) {
                return Err(std::io::Error::other("RustySteel is closing"));
            }
            let changing = self.setup(&sound)?;
            let levels = sound.levels();
            sound.stop();
            (changing, levels)
        };
        let mut done = if self.stopping.load(SeqCst) {
            Err(io::Error::other("RustySteel is closing"))
        } else {
            change(&self.dir)
        };
        if done.is_ok() {
            crate::sound::settle();
            let sound = self.config().sound;
            if sound.enabled {
                let sounds = lock(&self.sound);
                // Checked under the lock, so that `stop_sound` can only come after the volumes.
                if !self.stopping.load(SeqCst) && !self.away.load(SeqCst) {
                    // New channels are switched off, and stand at full volume.
                    if let Err(e) = sounds.level(sound.master, sound.with_aux) {
                        log!("volumes of the new channels: {e}");
                    }
                    for (channel, volume, muted) in levels {
                        // One that is not there any more needs none.
                        let volume = if channel == presets::MIC { volume } else { volume.min(sound.master) };
                        let _ = sounds.set_volume(channel, volume).and_then(|_| sounds.set_mute(channel, muted));
                    }
                }
            }
            // Windows still knows programs by the old channels. From here on the app sends them to the new ones.
            let old = rustysteel_audio::heirs::routes(&self.dir).unwrap_or_else(|e| {
                log!("programs may have to be put on their channels again: {e}");
                vec![]
            });
            done = self.update(|c| {
                for (file, channel) in old {
                    crate::routes::adopt(&mut c.sound.routes, &file, &channel);
                }
                Ok(())
            });
        }
        // Every `apply_sound` was put off until here. This one makes up for them, whatever came of the change.
        finish_channel_setup(changing, done, || self.apply_sound())
    }

    fn test_speakers(&self, channel: Option<u32>) -> std::io::Result<()> {
        let stop = Arc::new(AtomicBool::new(false));
        std::mem::replace(&mut *lock(&self.testing), stop.clone()).store(true, SeqCst);
        channel.map_or(Ok(()), |c| crate::sound::test_speakers(c, stop))
    }

    fn audition(&self, head: Option<&str>) -> std::io::Result<()> {
        // Before the lock, because it takes some milliseconds.
        let sound = head.map(|h| rustysteel_audio::tones::around(h).ok_or_else(|| std::io::Error::other("there is no such head")));
        lock(&self.sound).audition(sound.transpose()?);
        Ok(())
    }

    /// The file goes last, so that settings which cannot be saved never name a preset that is gone.
    fn delete_preset(&self, id: &str) -> std::io::Result<()> {
        lock(&self.sound).check_delete(id)?;
        self.update(|config| {
            forget_preset(&mut config.sound, id);
            Ok(())
        })?;
        lock(&self.sound).delete(id)
    }

    /// Looks for games for as long as this process runs.
    pub fn follow_games(self: Arc<Self>) {
        let Some(changes) = tray::foreground_changes() else {
            return; // already following games
        };
        named("games", move || {
            // Starting up counts as coming back to the desktop: the last run may have ended during a game.
            let mut first = true;
            let com = Com::new();
            let mut keeper = routes::Keeper::default();
            let mut round = 0;
            let mut poll = Instant::now();
            let mut settled = None;
            while !self.stopping.load(SeqCst) {
                let now = Instant::now();
                let check = game_check(now, poll, settled, round);
                if let GameCheck::Wait(delay) = check {
                    if foreground_changed(&changes, delay, settled.is_some()) {
                        settled = Some(Instant::now() + SETTLE);
                    }
                    continue;
                }
                settled = None;
                // Windows keeps the choice too, this is only for programs that an update has moved. So there is no hurry.
                let rarely = check == GameCheck::Search;
                if com.is_ok() && rarely {
                    let routes = lock(&self.config).sound.routes.clone();
                    let output = if routes.values().any(|c| *c == routes::DIRECT) {
                        self.direct_device()
                    } else {
                        None
                    };
                    keeper.look(&routes, output);
                }
                let p = {
                    let config = lock(&self.config);
                    let profiles = &config.sound.profiles;
                    if check == GameCheck::Foreground && (!profiles.enabled || profiles.games.is_empty()) {
                        continue;
                    }
                    profiles.clone()
                };
                if p.enabled {
                    let before = lock(&self.playing).clone();
                    let now = switcher::look(&p.games, before.as_ref(), rarely);
                    // A new window may not have a readable process yet. Leave desktop changes to the poll.
                    if check == GameCheck::Foreground && now.is_none() {
                        continue;
                    }
                    let game = |s: &Option<Seen>| s.as_ref().map(|s| s.game.clone());
                    let new = game(&now) != game(&before);
                    *lock(&self.playing) = now.clone();
                    if new || (first && !p.games.is_empty()) {
                        log!("playing: {:?}", game(&now));
                        if let Err(e) = self.use_profile(&game(&now).unwrap_or_default(), new) {
                            log!("profile: {e}");
                        }
                    }
                    first = false;
                } else {
                    *lock(&self.playing) = None;
                    first = true; // the game may be over when this is switched on again, and its preset still be in use
                }
                if check != GameCheck::Foreground {
                    poll = Instant::now() + Duration::from_secs(1);
                    round = (round + 1) % 5;
                }
            }
        });
    }

    /// Puts the preset of a game on the Game channel. An empty `exe` means the desktop.
    pub fn use_profile(&self, exe: &str, tell: bool) -> std::io::Result<()> {
        let changed = self.update(|config| {
            let s = &mut config.sound;
            let (name, preset) = if exe.is_empty() {
                let before = s.profiles.before.take();
                let desktop = Some(s.profiles.desktop.clone()).filter(|d| !d.is_empty());
                ("Desktop".to_string(), desktop.or(before))
            } else {
                let g = s.profiles.games.iter().find(|g| g.exe == exe);
                let g = g.ok_or_else(|| std::io::Error::other("this game has no profile"))?;
                let found = (g.name.clone(), Some(g.preset.clone()).filter(|p| !p.is_empty()));
                s.profiles.before.get_or_insert_with(|| s.game.preset.clone());
                found
            };
            let Some(preset) = preset.filter(|p| *p != s.game.preset) else {
                return Ok(None);
            };
            s.game.preset = preset.clone();
            Ok(Some((name, preset, tell && s.overlay && s.enabled, config.general.clone())))
        })?;
        if let Some((name, preset, true, general)) = changed {
            let detail = lock(&self.sound).name(&preset);
            overlay::show(
                Note::Clip {
                    title: name,
                    detail,
                    good: true,
                },
                &general,
            );
        }
        Ok(())
    }

    /// Saves the volume when it has changed. After a failure it waits, because this runs on the message loop, unless it is the
    /// `last` chance.
    pub fn save_volume(&self, last: bool) {
        let mut trouble = lock(&self.trouble);
        if !last && trouble.as_ref().is_some_and(|t| Instant::now() < t.1) || !self.unsaved.swap(false, SeqCst) {
            return;
        }
        let Err(e) = lock(&self.config).save(&self.dir).map_err(|e| e.to_string()) else {
            *trouble = None;
            return;
        };
        self.unsaved.store(true, SeqCst);
        if trouble.as_ref().is_none_or(|t| t.0 != e) {
            log!("volume not saved: {e}");
        }
        *trouble = Some((e, Instant::now() + AGAIN));
    }

    fn edit_preset(&self, id: &str, edit: impl FnOnce(&Sound) -> std::io::Result<()>) -> std::io::Result<Response> {
        edit(&lock(&self.sound))?;
        let s = self.config().sound;
        if [&s.game, &s.mic, &s.chat, &s.media, &s.aux].iter().any(|c| c.preset == id) {
            self.apply_sound();
        }
        lock(&self.sound).preset(id)
    }

    fn import_sonar(&self) -> std::io::Result<Response> {
        let found = crate::sound::import(&self.dir)?;
        let games = crate::sound::quickset(&self.dir).map_err(|e| log!("QuickSet: {e}")).ok();
        let keys = crate::sound::hotkeys().map_err(|e| log!("hotkeys: {e}")).unwrap_or_default();
        let exclusions = crate::sound::exclusions();
        let mut profiles = 0;
        self.update(|config| {
            let old = config.clone();
            let s = &mut config.sound;
            for (number, id) in &found.selected {
                if let Some(c) = crate::sound::channel(s, *number).filter(|c| c.preset.is_empty()) {
                    c.preset = id.clone();
                }
            }
            crate::sound::take_hotkeys(s, &keys);
            if s.outputs.is_empty() {
                s.outputs.extend(found.output);
            }
            if s.inputs.is_empty() {
                s.inputs.extend(found.input);
            }
            if let Some(e) = exclusions {
                crate::sound::take_exclusions(s, e);
            }
            if let (true, Some((games, desktop))) = (s.profiles.games.is_empty(), games) {
                profiles = games.len();
                s.profiles.games = games;
                if s.profiles.desktop.is_empty() {
                    s.profiles.desktop = desktop;
                }
            }
            keys::settle(&old, config);
            Ok(())
        })?;
        Ok(Response::Imported {
            profiles,
            presets: found.new,
            skipped: found.skipped,
        })
    }

    /// For people who imported from Sonar before its excluded devices came along
    pub fn take_exclusions(&self) {
        if self.config().sound.exclusions_taken || !presets::imported(&self.dir.join("presets")) {
            return;
        }
        let Some(found) = crate::sound::exclusions() else { return };
        let taken = self.update(|c| {
            crate::sound::take_exclusions(&mut c.sound, found);
            Ok(())
        });
        if let Err(e) = taken {
            log!("Sonar's excluded devices: {e}");
        }
    }

    /// Set the master pause from the window, including while a temporary capture
    /// runs over a saved paused state.
    fn set_recording_enabled(&self, enabled: bool) -> std::io::Result<()> {
        self.update_recording(true, |c, _| {
            c.capture.enabled = enabled;
            Ok(())
        })
    }

    /// Turns the recording on or off, or that of the desktop, and says so on the screen.
    pub fn flip_recording(&self, desktop: bool) {
        let flipped = self.update_recording(!desktop, |c, manual| {
            let on = if desktop { &mut c.capture.desktop } else { &mut c.capture.enabled };
            *on = if desktop { !*on } else { next_master_recording(*on, manual) };
            let title = match (desktop, *on) {
                (true, true) => locale::message(&c.general, "native.record.desktop_on", "Automatic desktop capture enabled", &[]),
                (true, false) => locale::message(&c.general, "native.record.desktop_off", "Automatic desktop capture disabled", &[]),
                (false, true) => locale::message(&c.general, "native.record.on", "Recording is on", &[]),
                (false, false) => locale::message(&c.general, "native.record.off", "Recording is off", &[]),
            };
            Ok((title, c.general.clone()))
        });
        match flipped {
            Ok((title, look)) => overlay::show(
                Note::Clip {
                    title,
                    detail: locale::message(&look, "native.record.clips", "Clips", &[]),
                    good: true,
                },
                &look,
            ),
            Err(e) => log!("settings not saved: {e}"),
        }
    }

    /// The key of the voice changer
    pub fn flip_voice(&self) {
        let flipped = self.update(|c| {
            let v = &mut c.sound.voice;
            v.on = !v.on;
            Ok((v.on, crate::sound::voice_name(&v.kind), c.general.clone()))
        });
        match flipped {
            Ok((on, name, look)) => overlay::show(
                Note::Clip {
                    title: if on {
                        locale::message(&look, "native.voice.name", "Voice: {name}", &[("name", &name)])
                    } else {
                        locale::message(&look, "native.voice.own", "Your own voice", &[])
                    },
                    detail: locale::message(&look, "native.voice.changer", "Voice changer", &[]),
                    good: true,
                },
                &look,
            ),
            Err(e) => log!("settings not saved: {e}"),
        }
    }

    /// Records the voice as the microphone hears it, and finds the settings that suit it.
    fn tune(self: &Arc<Self>) -> std::io::Result<()> {
        let _operation = lock(&self.tune_operations);
        let generation = lock(&self.sound).tune(&self.config().sound)?;
        let app = self.clone();
        rustysteel_common::named("chore", move || {
            let begun = Instant::now();
            // Longer than the recording, because the microphone may have to start first.
            while begun.elapsed() < Duration::from_secs(16) && lock(&app.sound).tuning(generation) {
                std::thread::sleep(Duration::from_millis(100));
            }
            let sample = lock(&app.sound).tuned(generation);
            let Some(sample) = sample else { return };
            // The sampling plan was temporary. Restore the saved voice before the slower analysis.
            app.apply_sound();
            let result = sample.and_then(|(input, tape)| {
                let found = crate::sound::analyse(&tape)?;
                Ok((input, tape, found))
            });
            lock(&app.sound).complete_tune(generation, result);
        });
        Ok(())
    }

    fn cancel_tune(&self) {
        let _operation = lock(&self.tune_operations);
        let restore = lock(&self.sound).cancel_tune();
        if restore {
            self.apply_sound();
        }
    }

    fn review_tune(&self, generation: u64, action: TuneReviewAction) -> std::io::Result<()> {
        let _operation = lock(&self.tune_operations);
        match action {
            TuneReviewAction::Finish => lock(&self.sound).finish_tune_sample(generation),
            TuneReviewAction::StopPreview => lock(&self.sound).stop_preview(generation),
            TuneReviewAction::Cancel | TuneReviewAction::Leave => {
                let restore = lock(&self.sound).leave_tune(generation, action == TuneReviewAction::Cancel);
                if restore {
                    self.apply_sound();
                }
                Ok(())
            }
            TuneReviewAction::Before | TuneReviewAction::After => {
                lock(&self.sound).preview_tune(generation, &self.config().sound, action == TuneReviewAction::After)
            }
            TuneReviewAction::Discard => lock(&self.sound).discard_tune(generation),
            TuneReviewAction::Apply => {
                let result = lock(&self.sound).take_review(generation, &self.config().sound)?;
                let saved = self.update(|c| result.apply(&mut c.sound));
                if saved.is_err() {
                    lock(&self.sound).restore_review(result, &self.config().sound);
                }
                saved
            }
        }
    }

    /// While holding the config lock, switch the child to the effective source.
    /// If both automatic sources already selected the screen, keep its ring.
    fn set_capture_source(&self, old: &config::Capture, new: &config::Capture, manual: bool) {
        let before = self.manual_desktop.swap(manual, SeqCst);
        let video = lock(&self.screen_record).active();
        if recording(&effective_capture(old, before || video)) != recording(&effective_capture(new, manual || video)) {
            self.restart_capture();
        }
    }

    fn desktop_capture(&self, active: bool) -> std::io::Result<()> {
        let cfg = lock(&self.config);
        if active && self.stopping.load(SeqCst) {
            return Err(std::io::Error::other("RustySteel is closing"));
        }
        if lock(&self.screen_record).active() {
            return Err(std::io::Error::other("Stop and save the screen recording first"));
        }
        self.set_capture_source(&cfg.capture, &cfg.capture, active);
        Ok(())
    }

    fn manual_capture(&self) -> bool {
        self.manual_desktop.load(SeqCst) || lock(&self.screen_record).active()
    }

    fn capture_active(&self) -> bool {
        let cfg = lock(&self.config);
        self.manual_capture() || cfg.capture.active()
    }

    pub(crate) fn set_screen_recording(&self, active: bool) -> std::io::Result<()> {
        let cfg = lock(&self.config);
        let mut session = lock(&self.screen_record);
        let desktop = self.manual_desktop.load(SeqCst);
        let was = desktop || session.active();
        if active {
            if self.stopping.load(SeqCst) || self.away.load(SeqCst) {
                return Err(std::io::Error::other(
                    "Screen recording is unavailable while the session is away or closing",
                ));
            }
            let switch = recording(&effective_capture(&cfg.capture, was)) != recording(&effective_capture(&cfg.capture, true));
            let retiring = self.capture_pid.load(SeqCst);
            let retiring = (retiring != 0 && (switch || self.restart_capture.load(SeqCst))).then_some(retiring);
            session.start(retiring)?;
            drop(session);
            if switch {
                self.restart_capture_raw();
            }
        } else {
            session.stop();
            let now = desktop || session.active();
            drop(session);
            if recording(&effective_capture(&cfg.capture, was)) != recording(&effective_capture(&cfg.capture, now)) {
                self.restart_capture_raw();
            }
        }
        Ok(())
    }

    /// Privacy/session boundary: stop the source immediately and never let a
    /// pending manual request start again with the next child.
    pub fn cancel_screen_recording(&self) {
        let _cfg = lock(&self.config);
        let mut session = lock(&self.screen_record);
        if session.active() {
            session.stop();
            drop(session);
            self.restart_capture_raw();
        }
    }

    pub(crate) fn screen_recording_status(&self) -> Option<rustysteel_common::ipc::ScreenRecordingStatus> {
        lock(&self.screen_record).status()
    }

    /// Return the selected display under the same locks as preview permission.
    /// Full-video sessions never take a preview, even while starting or saving.
    fn preview_screen(&self, role: Option<Role>) -> Option<String> {
        if role != Some(Role::Ui) || self.away.load(SeqCst) || self.stopping.load(SeqCst) {
            return None;
        }
        let cfg = lock(&self.config);
        if lock(&self.screen_record).active() || !(cfg.capture.enabled || self.manual_desktop.load(SeqCst)) {
            return None;
        }
        Some(cfg.capture.screen.clone())
    }

    fn screen_command(&self, role: Option<Role>, pid: u32, known: &mut Option<(u64, bool)>) -> Option<Response> {
        if role != Some(Role::Capture) || pid == 0 || pid != self.capture_pid.load(SeqCst) {
            return None;
        }
        let cfg = lock(&self.config);
        let ready = lock(&self.game)
            .as_ref()
            .is_some_and(|g| g == "Desktop" || g == "Screen" || g.starts_with("Screen ("));
        let mut session = lock(&self.screen_record);
        if session.expire(Instant::now()) {
            drop(session);
            self.restart_capture_raw();
            return Some(Response::Stop);
        }
        let (generation, active) = session.command(pid, ready, *known)?;
        *known = Some((generation, active));
        let keep_capture = active
            || recording(&effective_capture(&cfg.capture, true)) == recording(&effective_capture(&cfg.capture, self.manual_desktop.load(SeqCst)));
        Some(Response::ScreenRecording {
            generation,
            active,
            keep_capture,
        })
    }

    fn screen_finished(&self, role: Option<Role>, pid: u32, generation: u64, result: ScreenRecordingResult) -> Response {
        if role != Some(Role::Capture) || pid == 0 || pid != self.capture_pid.load(SeqCst) {
            return Response::Old;
        }
        let cfg = lock(&self.config);
        if !lock(&self.screen_record).finish(pid, generation, result.clone()) {
            return Response::Old;
        }
        if recording(&effective_capture(&cfg.capture, true)) != recording(&effective_capture(&cfg.capture, self.manual_desktop.load(SeqCst))) {
            self.restart_capture_raw();
        }
        let notify = cfg.capture.notify;
        let general = cfg.general.clone();
        let volume = cfg.capture.notify_volume;
        drop(cfg);
        log!("screen recording: {result:?}");
        if let Ok(path) = &result.result {
            // The saved file is discovered by the usual Moments library scan.
            *lock(&self.last_clip) = Some(Ok(path.clone()));
        }
        if notify {
            tray::tell_screen_recording(&result, &general, volume);
        }
        Response::Ok
    }

    // Config then readiness lock, the same order as source changes. A restart
    // either clears a request already queued or prevents a new one.
    fn save_request(&self, enqueue: bool) -> bool {
        if !enqueue && !self.save_clip.load(SeqCst) {
            return false;
        }
        let cfg = lock(&self.config);
        let active = self.manual_capture() || cfg.capture.active();
        let game = lock(&self.game);
        let ready = active && !self.stopping.load(SeqCst) && !self.restart_capture.load(SeqCst) && game.is_some();
        if !ready {
            self.save_clip.store(false, SeqCst);
            return false;
        }
        if enqueue {
            self.save_clip.store(true, SeqCst);
            true
        } else {
            self.save_clip.swap(false, SeqCst)
        }
    }

    /// A GetConfig answer is always the saved settings, except to the recorder.
    fn config_for(&self, role: Option<Role>) -> (Config, u64) {
        let cur = lock(&self.config);
        let mut config = cur.clone();
        if role == Some(Role::Capture) {
            config.capture = effective_capture(&config.capture, self.manual_capture());
        }
        (config, self.revision.load(SeqCst))
    }

    pub fn restart_capture(&self) {
        lock(&self.screen_record).stop();
        self.restart_capture_raw();
    }

    /// A restart that the user asked for, from the tray or the window. Only this one
    /// tries a missing or blocked recorder again, and ends the wait after a crash.
    pub fn retry_capture_now(&self) {
        let _cfg = lock(&self.config); // a launch takes both flags or none
        self.restart_capture();
        self.retry_capture.store(true, SeqCst);
    }

    fn restart_capture_raw(&self) {
        // Serialize with worker readiness so an old child cannot advertise a
        // ready buffer after a restart (including the tray or profile edits).
        let mut game = lock(&self.game);
        self.restart_capture.store(true, SeqCst);
        self.clip_mic_available.store(0, SeqCst);
        self.save_clip.store(false, SeqCst);
        *game = None;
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
        // The tray and a second Start menu launch both come through here, even
        // when the UI is already running and the second child only restores it.
        self.look_on_open.store(true, SeqCst);
        Ok(())
    }

    /// Ends the app once the window has saved what was changed. When `ask` is set and an export runs, the window asks about it
    /// first, and a no keeps everything as it is. Choosing Quit again does not wait any more.
    pub fn quit(self: &Arc<Self>, ask: bool) {
        let again = self.leaving.swap(true, SeqCst);
        let app = self.clone();
        named("quit", move || {
            if again || app.close_ui(ask) {
                tray::quit();
            }
        });
    }

    /// True when the window is gone, or cannot be waited for.
    fn close_ui(&self, ask: bool) -> bool {
        let runs = || {
            let mut ui = lock(&self.ui);
            ui.as_mut().and_then(|c| matches!(c.try_wait(), Ok(None)).then(|| c.id()))
        };
        let Some(window) = runs().and_then(tray::close_window) else {
            return true;
        };
        let since = Instant::now();
        while runs().is_some() {
            if !self.leaving.load(SeqCst) {
                return false;
            }
            if (!ask && since.elapsed() > FAREWELL) || tray::hangs(window) {
                return true;
            }
            std::thread::sleep(TICK);
        }
        true
    }

    /// One bounded, asynchronous name-only scan on startup. The recovery-only
    /// companion is launched only if a manual partial exists, not for normal
    /// startup, and cannot start a capture source.
    pub fn recover_screen_recordings(self: Arc<Self>) {
        let capture = lock(&self.config).capture.clone();
        named("screen recovery", move || {
            let Some(folder) = clips::manual_recovery_folder(&capture) else { return };
            if self.stopping.load(SeqCst) {
                return;
            }
            let run = || -> io::Result<()> {
                let exe = std::env::current_exe()?.with_file_name("rustysteel-capture.exe");
                let mut child = std::process::Command::new(exe).arg("--recover-manual").arg(folder).spawn()?;
                if let Some(job) = &self.job {
                    if let Err(e) = job.add(&child) {
                        log!("recovery is not tied to this process: {e}");
                    }
                }
                let status = child.wait()?;
                if !status.success() {
                    return Err(io::Error::other(format!("screen recovery: {status}")));
                }
                Ok(())
            };
            if let Err(e) = run() {
                log!("screen recovery: {e}");
            }
        });
    }

    fn start(&self, exe: &str) -> std::io::Result<Child> {
        let path = std::env::current_exe()?.with_file_name(exe);
        let mut command = std::process::Command::new(path);
        if exe == "rustysteel-ui.exe" {
            let config = lock(&self.config);
            let light = overlay::is_light(&config.general);
            let preference = match config.general.theme.as_str() {
                "light" => "light",
                "dark" => "dark",
                _ => "",
            };
            command
                .env("RUSTYSTEEL_UI_THEME", if light { "light" } else { "dark" })
                .env("RUSTYSTEEL_UI_THEME_PREFERENCE", preference);
        }
        let child = command.spawn()?;
        if let Some(job) = &self.job {
            if let Err(e) = job.add(&child) {
                log!("{exe} is not tied to this process: {e}");
            }
        }
        Ok(child)
    }

    fn status(&self) -> Status {
        let sound = lock(&self.sound).status();
        let (screen_recording, screen_recording_result) = {
            let session = lock(&self.screen_record);
            (session.status(), session.last())
        };
        Status {
            version: env!("CARGO_PKG_VERSION").into(),
            uptime_seconds: self.started.elapsed().as_secs(),
            capture_pid: Some(self.capture_pid.load(SeqCst)).filter(|p| *p != 0),
            capture_restarts: self.capture_restarts.load(SeqCst),
            capture_problem: lock(&self.capture_problem).clone(),
            manual_desktop_capture: self.manual_desktop.load(SeqCst),
            screen_recording,
            screen_recording_result,
            clip_mic_muted: self.mic_off.load(SeqCst),
            clip_mic_available: match self.clip_mic_available.load(SeqCst) {
                1 => Some(false),
                2 => Some(true),
                _ => None,
            },
            game: lock(&self.game).clone(),
            last_clip: lock(&self.last_clip).clone(),
            review: lock(&self.review).clone(),
            sound,
            sonar: switcher::sonar_runs(),
            profile: lock(&self.playing).as_ref().map(|s| s.game.clone()),
            problem: self.problem.clone(),
            source: Source {
                channels: crate::sound::channels(),
                gg: gg::installed(),
                gg_starts: gg::starts(),
                presets: presets::sonar_database().is_file(),
                copy: driver::kept(&self.dir),
                steam: cables::possible(),
                own: device::own(),
                ..lock(&self.source).clone()
            },
            update: lock(&self.update).clone(),
        }
    }

    /// Downloads SteelSeries GG and starts its installer. Then it waits for the driver of the channels, and keeps a copy.
    fn get_gg(self: &Arc<Self>) -> std::io::Result<()> {
        {
            let mut s = lock(&self.source);
            if s.installing {
                return gg::start(); // the user has closed it, and wants it back
            }
            if s.fetching.is_some() {
                return Err(std::io::Error::other("SteelSeries GG is already on its way"));
            }
            *s = Source {
                fetching: Some(0.0),
                ..Default::default()
            };
        }
        self.stop_gg.store(false, SeqCst);
        let app = self.clone();
        named("get GG", move || {
            let got = gg::get(|done, all| {
                lock(&app.source).fetching = Some(if all > 0 { done as f32 / all as f32 } else { 0.0 });
                !app.stop_gg.load(SeqCst) && !app.stopping.load(SeqCst)
            });
            let stopped = got.as_ref().is_err_and(|e| e.kind() == std::io::ErrorKind::Interrupted);
            if let Err(e) = &got {
                log!("SteelSeries GG: {e}");
            }
            *lock(&app.source) = Source {
                installing: got.is_ok(),
                problem: got.as_ref().err().filter(|_| !stopped).map(|e| e.to_string()),
                ..Default::default()
            };
            let since = Instant::now();
            while got.is_ok() && since.elapsed() < SETUP && !app.stopping.load(SeqCst) && !app.stop_gg.load(SeqCst) {
                std::thread::sleep(Duration::from_secs(3));
                // It comes in pieces, so a copy that fails is tried again.
                let _ = driver::keep(&app.dir);
                if driver::kept(&app.dir) {
                    log!("the driver of the channels is here");
                    break;
                }
            }
            lock(&app.source).installing = false;
        });
        Ok(())
    }

    /// Nothing is downloaded while somebody plays.
    fn plays(&self) -> bool {
        lock(&self.playing).is_some() || lock(&self.game).as_deref().is_some_and(|g| g != "Desktop")
    }

    /// Looks for a new version daily, when opening the window, and when the user asks.
    pub fn follow_updates(self: Arc<Self>) {
        let test = !rustysteel_common::instance().is_empty() && std::env::var_os("RUSTYSTEEL_FEED").is_none();
        named("updates", move || {
            gg::tidy();
            let mut copied = Instant::now();
            let mut both = Both::default();
            let mut schedule = UpdateSchedule::new(Instant::now());
            while !self.stopping.load(SeqCst) {
                std::thread::sleep(Duration::from_millis(500));
                // Somebody can install GG at any time without us.
                if !test && copied.elapsed() > Duration::from_secs(60) {
                    copied = Instant::now();
                    if gg::installed() && !driver::kept(&self.dir) && driver::keep(&self.dir).unwrap_or(false) {
                        log!("kept a copy of the driver of the channels");
                    }
                }
                if !test && both.due(Instant::now()) && !self.plays() {
                    let twice = self.config().sound.enabled && switcher::sonar_runs();
                    if both.news(twice) {
                        let general = self.config().general;
                        let (title, detail) = (
                            locale::message(&general, "native.gg.running", "SteelSeries GG is running, too", &[]),
                            locale::message(&general, "native.gg.quit_one", "Quit one of them, or both handle your sound", &[]),
                        );
                        overlay::show(Note::Clip { title, detail, good: false }, &general);
                    }
                }
                let automatic = !test && lock(&self.config).general.updates;
                let plays = self.plays();
                let (asked, due) = {
                    // Serialize queuing a check with starting one and with installation.
                    let mut status = lock(&self.update);
                    let asked = self.look_now.swap(false, SeqCst);
                    let opened = self.look_on_open.swap(false, SeqCst);
                    let due = schedule.due(Instant::now(), asked, opened, automatic, || plays);
                    if due {
                        status.looking = true;
                        status.problem = None;
                    }
                    (asked, due)
                };
                if due {
                    let known = self.look_for_update(asked);
                    schedule.finished(Instant::now(), known);
                }
            }
        });
    }

    /// Explicit checks ignore the automatic cooldown, but not an already queued or active check.
    fn request_update_check(&self) {
        let mut status = lock(&self.update);
        if !status.looking {
            self.look_now.store(true, SeqCst);
            status.looking = true;
            status.problem = None;
        }
    }

    /// True when it is known whether there is something new, and that is here.
    fn look_for_update(&self, asked: bool) -> bool {
        let before = lock(&self.ready).clone();
        // A newer signed release can replace a prepared update. An older or identical
        // release cannot displace it, including if the feed temporarily goes backwards.
        let baseline = before.as_ref().map(|r| r.version.as_str());
        let go_on = || !self.stopping.load(SeqCst) && (asked || !self.plays());
        let found = update::look(&self.dir, env!("CARGO_PKG_VERSION"), baseline, go_on, |u| {
            *lock(&self.update) = Update { looking: true, ..u };
        });
        let (now, known) = match found {
            Ok(Some(r)) => {
                let now = update::ready_status(Some(&r), None, true);
                if before.as_ref() != Some(&r) {
                    log!("version {} is ready", r.version);
                    let general = self.config().general;
                    let title = locale::message(
                        &general,
                        "native.update.ready",
                        "RustySteel {version} is ready",
                        &[("version", &r.version)],
                    );
                    let detail = locale::message(&general, "native.update.open", "Open RustySteel to install it", &[]);
                    overlay::show(Note::Clip { title, detail, good: true }, &general);
                }
                *lock(&self.ready) = Some(r);
                (now, true)
            }
            Ok(None) => (update::ready_status(before.as_ref(), None, true), true),
            Err(e) => {
                let stopped = e.kind() == std::io::ErrorKind::Interrupted;
                log!("looking for a new version: {e}");
                let problem = (!stopped).then(|| e.to_string());
                // One that is here already can still be installed.
                (update::ready_status(before.as_ref(), problem, false), false)
            }
        };
        *lock(&self.update) = now;
        known
    }

    pub fn install_update(&self, version: Option<&str>, origin: update::Origin) -> std::io::Result<()> {
        // Keep the status guard until the verified installer starts; the worker cannot
        // replace the prepared file while it is being opened. Reject an outdated dialog.
        let status = lock(&self.update);
        if status.looking {
            return Err(std::io::Error::other("An update check is in progress"));
        }
        let ready = lock(&self.ready).clone();
        let ready = ready.ok_or_else(|| std::io::Error::other("there is no update to install"))?;
        if version.is_some_and(|v| v != ready.version) {
            return Err(std::io::Error::other("The ready version has changed. Review the new update first."));
        }
        lock(&self.installer).start(&self.dir, &ready, origin)
    }

    /// The version that can be installed now
    pub fn new_version(&self) -> Option<String> {
        let status = lock(&self.update);
        if status.looking {
            return None;
        }
        lock(&self.ready).as_ref().map(|r| r.version.clone())
    }

    /// After an update that the user started here
    pub fn tell_updated(&self, window: bool) {
        let title = format!("RustySteel {}", env!("CARGO_PKG_VERSION"));
        let general = self.config().general;
        let detail = locale::message(&general, "native.update.installed", "The update is installed", &[]);
        overlay::show(Note::Clip { title, detail, good: true }, &general);
        if window {
            if let Err(e) = self.open_ui() {
                log!("window not opened: {e}");
            }
        }
    }

    pub fn serve(self: &Arc<Self>, mut server: Server) {
        let app = self.clone();
        named("pipe", move || loop {
            match server.accept() {
                Ok(conn) => {
                    let app = app.clone();
                    named("client", move || app.talk(conn));
                }
                Err(e) => {
                    log!("pipe: {e}");
                    std::thread::sleep(Duration::from_secs(1));
                }
            }
        });
    }

    // Only a recorder with a microphone track subscribes, by reading mute before starting audio.
    fn mute_change(&self, known: &mut Option<bool>) -> Option<Response> {
        let last = known.as_mut()?;
        let off = self.mic_off.load(SeqCst);
        if *last == off {
            return None;
        }
        *last = off;
        Some(Response::Microphone { off })
    }

    fn poll_command(&self, role: Option<Role>, known_mute: &mut Option<bool>, let_go: &mut bool) -> Option<Response> {
        if self.stopping.load(SeqCst) || self.capture_should_stop(role) {
            return Some(Response::Stop);
        }
        if role != Some(Role::Capture) {
            return None;
        }
        // The recorder must apply a known mute change before handling a save
        // or changing hotkeys. No extra poll or audio-thread work.
        if let Some(answer) = self.mute_change(known_mute) {
            return Some(answer);
        }
        if self.save_request(false) {
            return Some(Response::SaveClip);
        }
        if self.keys_are_free() != *let_go {
            *let_go = !*let_go;
            return Some(Response::Keys { free: *let_go });
        }
        None
    }

    fn record_clip_mic_availability(&self, role: Option<Role>, pid: u32, available: bool) -> Response {
        let cfg = lock(&self.config);
        let active = self.manual_capture() || cfg.capture.active();
        let _game = lock(&self.game); // serialize with restart and source changes
        if role == Some(Role::Capture)
            && pid != 0
            && pid == self.capture_pid.load(SeqCst)
            && active
            && cfg.capture.microphone
            && !self.restart_capture.load(SeqCst)
        {
            self.clip_mic_available.store(u8::from(available) + 1, SeqCst);
            Response::Ok
        } else {
            Response::Old
        }
    }

    fn talk(self: &Arc<Self>, mut conn: Conn) {
        let mut role = None;
        let mut role_pid = 0;
        let mut gauges = Gauges::default();
        let mut told = None;
        let mut let_go = false;
        let mut known_mute = None;
        let mut known_screen = None;
        let mut last_source = None::<String>;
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
                    role_pid = pid;
                    last_source = None;
                    known_screen = None;
                    Response::Ok
                }
                Request::Poll => {
                    if let Some(answer) = self.poll_command(role, &mut known_mute, &mut let_go) {
                        answer
                    } else if let Some(answer) = self.screen_command(role, role_pid, &mut known_screen) {
                        answer
                    } else {
                        let cfg = lock(&self.config);
                        // Normal recording keeps the existing allocation-free poll.
                        let manual = self.manual_capture();
                        if manual && cfg.capture.auto.enabled && !(cfg.capture.enabled && cfg.capture.games) {
                            let capture = effective_capture(&cfg.capture, true);
                            news(&capture, &mut told).unwrap_or(Response::Ok)
                        } else {
                            news(&cfg.capture, &mut told).unwrap_or(Response::Ok)
                        }
                    }
                }
                Request::Status => Response::Status { status: self.status() },
                Request::GetConfig => {
                    let (config, revision) = self.config_for(role);
                    if role == Some(Role::Capture) {
                        told = Some((config.capture.auto.clone(), config.capture.review));
                    }
                    Response::Config { config, revision }
                }
                Request::SetConfig { config, revision } => {
                    tell(self.set_config(config, revision).map(|ok| if ok { Response::Ok } else { Response::Old }))
                }
                Request::FreeKeys { on } => {
                    *lock(&self.free_keys) = on.then(|| Instant::now() + Duration::from_secs(2));
                    crate::tray::look_at_keys();
                    Response::Ok
                }
                Request::RestartCapture => {
                    self.retry_capture_now();
                    Response::Ok
                }
                Request::ScreenPreviewAllowed => {
                    let selected_screen = self.preview_screen(role);
                    Response::ScreenPreviewAllowed {
                        allowed: selected_screen.is_some(),
                        selected_screen,
                    }
                }
                Request::DesktopCapture { active } => done(self.desktop_capture(active)),
                Request::ScreenRecording { active } => done(self.set_screen_recording(active)),
                Request::ScreenRecordingStarted { generation } => {
                    if role == Some(Role::Capture)
                        && role_pid != 0
                        && role_pid == self.capture_pid.load(SeqCst)
                        && !self.stopping.load(SeqCst)
                        && !self.restart_capture.load(SeqCst)
                        && lock(&self.screen_record).started(role_pid, generation)
                    {
                        Response::Ok
                    } else {
                        Response::Old
                    }
                }
                Request::ScreenRecordingProgress { generation, seconds } => {
                    if role == Some(Role::Capture)
                        && role_pid != 0
                        && role_pid == self.capture_pid.load(SeqCst)
                        && lock(&self.screen_record).progress(role_pid, generation, seconds)
                    {
                        Response::Ok
                    } else {
                        Response::Old
                    }
                }
                Request::ScreenRecordingFinished { generation, result } => self.screen_finished(role, role_pid, generation, result),
                Request::SetRecordingEnabled { enabled } => done(self.set_recording_enabled(enabled)),
                Request::SaveClip => {
                    if self.save_request(true) {
                        Response::Ok
                    } else {
                        Response::Error {
                            message: "no game is being recorded".into(),
                        }
                    }
                }
                Request::Recording { game } => {
                    let cfg = lock(&self.config);
                    // A child that belongs to the old screen may still report
                    // a frame after Stop. Serialize this with source changes.
                    let active = self.manual_capture() || cfg.capture.active();
                    let mut current = lock(&self.game);
                    if role != Some(Role::Capture) || active && !self.restart_capture.load(SeqCst) {
                        log!("recording: {game:?}");
                        if role == Some(Role::Capture) {
                            if let Some(source) = &game {
                                last_source = Some(source.clone());
                            } else {
                                // The recorder can still report an in-flight save after clearing readiness.
                                self.save_clip.store(false, SeqCst);
                            }
                        }
                        *current = game;
                    }
                    Response::Ok
                }
                Request::Started { game, pid } => {
                    let config = self.config();
                    // The recording starts again when the window changes, and that is no news.
                    if self.announced.swap(pid, SeqCst) != pid && config.capture.notify {
                        let (title, detail) = (
                            locale::message(&config.general, "native.record.started", "Recording {game}", &[("game", &game)]),
                            how_to_save(&config.capture, &config.general),
                        );
                        overlay::show(Note::Clip { title, detail, good: true }, &config.general);
                    }
                    Response::Ok
                }
                Request::ClipSaved {
                    result,
                    title,
                    auto_file,
                    marks,
                } => {
                    log!("clip: {result:?}");
                    let config = self.config();
                    if config.capture.notify {
                        tray::tell_clip(&result, &config.general, config.capture.notify_volume);
                    }
                    if let Ok(path) = &result {
                        self.note_clip(path, title, auto_file, marks, config.capture.auto.keep);
                    }
                    if let Ok(path) = &result {
                        let for_review = review_source(role, last_source.as_deref(), lock(&self.game).as_deref());
                        if for_review {
                            lock(&self.fresh).push(path.clone());
                        }
                    }
                    *lock(&self.last_clip) = Some(result);
                    Response::Ok
                }
                Request::ClipMicrophoneAvailability { available } => self.record_clip_mic_availability(role, role_pid, available),
                Request::ToggleMicrophone => {
                    let off = !self.mic_off.fetch_xor(true, SeqCst);
                    if role == Some(Role::Capture) {
                        known_mute = Some(off);
                    }
                    Response::Microphone { off }
                }
                Request::Microphone { off } => {
                    if let Some(off) = off {
                        self.mic_off.store(off, SeqCst);
                    }
                    let off = self.mic_off.load(SeqCst);
                    if role == Some(Role::Capture) {
                        known_mute = Some(off);
                    }
                    Response::Microphone { off }
                }
                Request::GameOver { pid } => {
                    let app = self.clone();
                    named("game over", move || app.game_over(pid));
                    Response::Ok
                }
                Request::CheckUpdate => {
                    self.request_update_check();
                    Response::Ok
                }
                Request::InstallUpdate { version } => done(self.install_update(version.as_deref(), update::Origin::Window)),
                Request::GetGg => done(self.get_gg()),
                Request::StopGg => {
                    self.stop_gg.store(true, SeqCst);
                    Response::Ok
                }
                Request::Reviewed => {
                    lock(&self.review).clear();
                    Response::Ok
                }
                Request::Tell { title, detail } => {
                    overlay::show(Note::Clip { title, detail, good: true }, &self.config().general);
                    Response::Ok
                }
                Request::TellLocalized { title, detail } => {
                    let general = self.config().general;
                    overlay::show(
                        Note::Clip {
                            title: title.render(&general),
                            detail: detail.render(&general),
                            good: true,
                        },
                        &general,
                    );
                    Response::Ok
                }
                Request::Mixer => {
                    let sound = lock(&self.sound);
                    let config = self.config().sound;
                    tell(sound.mixer(&config, &mut gauges, f32::from_bits(self.direct_peak.load(Relaxed))))
                }
                Request::SetVolume { channel, volume } => done(self.set_volume(channel, volume)),
                Request::SetMute { channel, muted } => done(self.set_mute(channel, muted)),
                Request::Inputs => tell(crate::sound::inputs()),
                Request::ClipInputs => tell(crate::sound::clip_inputs()),
                Request::Mic { action: MicAction::Tune } => done(self.tune()),
                Request::TuneReview { generation, action } => done(self.review_tune(generation, action)),
                Request::Voices => Response::Voices {
                    voices: crate::sound::voices(),
                },
                Request::Mic { action } => done(lock(&self.sound).mic(action)),
                Request::PlaySound { id, quiet } => done(self.play_sound(&id, quiet)),
                Request::StopSound { id } => {
                    lock(&self.sound).stop_sound(&id);
                    Response::Ok
                }
                Request::StopSounds => {
                    lock(&self.sound).stop_sounds();
                    Response::Ok
                }
                Request::Board => lock(&self.sound).board(),
                Request::Outputs => tell(crate::sound::outputs()),
                Request::Presets { channel } => {
                    let dir = lock(&self.sound).preset_dir();
                    tell(Sound::presets(&dir, channel))
                }
                Request::GetPreset { id } => tell(lock(&self.sound).preset(&id)),
                Request::SavePreset { id, data } => tell(self.edit_preset(&id, |s| s.save_preset(&id, data))),
                Request::ResetPreset { id } => tell(self.edit_preset(&id, |s| s.reset_preset(&id))),
                Request::EditPreset { id, name, favourite } => done(lock(&self.sound).edit(&id, name, favourite)),
                Request::CopyPreset { id, name } => tell(lock(&self.sound).copy(&id, &name)),
                Request::AddPreset { name, channel, data } => tell(lock(&self.sound).add(&name, channel, data)),
                Request::DeletePreset { id } => done(self.delete_preset(&id)),
                Request::Apps => tell(routes::apps(&self.config().sound.routes)),
                Request::RouteApp { exe, channel } => done(self.route(&exe, channel)),
                Request::AddChannel { channel } => done(self.add_channel(channel)),
                Request::SetDefaults => done(lock(&self.sound).set_defaults()),
                Request::InstallChannels => done(self.install_channels()),
                Request::RestoreSonar { .. } if !driver::kept(&self.dir) => done(Err(crate::channels::missing_backup())),
                Request::RestoreSonar { replace_own } => done(self.other_channels(if replace_own {
                    crate::channels::switch_to_sonar
                } else {
                    crate::channels::restore
                })),
                Request::RemoveChannels => done(self.other_channels(crate::channels::remove)),
                Request::TestSpeakers { channel } => done(self.test_speakers(channel)),
                Request::Audition { head } => done(self.audition(head.as_deref())),
                Request::ImportSonar => tell(self.import_sonar()),
                Request::Games => crate::sound::games(),
                Request::UseProfile { exe } => done(self.use_profile(&exe, false)),
                // Whoever starts the program now has to wait until this one is gone. A window of ours would go with us.
                Request::OpenUi if self.stopping.load(SeqCst) || tray::quits() => Response::Error {
                    message: "RustySteel is closing".into(),
                },
                Request::OpenUi => done(self.open_ui()),
                Request::Quit => {
                    self.quit(false); // the installer cannot wait for an answer
                    Response::Ok
                }
                Request::Stay => {
                    self.leaving.store(false, SeqCst);
                    Response::Ok
                }
            };
            if conn.send(&answer).is_err() {
                break;
            }
        }
        if role == Some(Role::Ui) {
            // The switch for this is in the window that has just closed.
            let _ = lock(&self.sound).mic(MicAction::Deafen);
            self.cancel_tune();
        }
    }

    /// Shows the clips of a match. Some games close their window and open another one, so this waits until the game itself is gone.
    fn game_over(&self, pid: u32) {
        let until = Instant::now() + MAX_DELAY;
        while processes::exists(pid) {
            if Instant::now() > until || self.stopping.load(SeqCst) {
                return;
            }
            std::thread::sleep(Duration::from_secs(1));
        }
        let mut clips = std::mem::take(&mut *lock(&self.fresh));
        clips.retain(|c| Path::new(c).exists());
        if clips.is_empty() || !self.config().capture.review {
            return;
        }
        *lock(&self.review) = clips;
        if let Err(e) = self.open_ui() {
            log!("window not opened: {e}");
        }
    }

    /// Writes down what happened in a clip and why it was made. An automatic one, which has a `title`, sends the oldest of them away
    /// when there are more than `keep`.
    fn note_clip(self: &Arc<Self>, path: &str, title: Option<String>, auto_file: Option<clips::AutoFile>, marks: Vec<clips::Mark>, keep: u32) {
        let auto = title.is_some();
        if !auto && marks.is_empty() {
            return;
        }
        let noted = clips::edit(&self.dir, Path::new(path), |n| {
            if let Some(title) = title {
                (n.title, n.auto, n.auto_file) = (title, true, auto_file);
            }
            n.marks = marks;
        });
        if let Err(e) = noted {
            return log!("note of the clip not saved: {e}");
        }
        if !auto || keep == 0 {
            return;
        }
        let app = self.clone();
        // On its own thread, because the shell can take its time. Until a clip has its turn the user may star it, or want more kept.
        named("old clips", move || {
            let keep = || lock(&app.config).capture.auto.keep;
            let done = clips::prune(&app.dir, keep, |clip| match clips::recycle(clip) {
                Ok(()) => log!("old automatic clip moved to the recycle bin: {}", clip.display()),
                Err(e) => log!("{}: {e}", clip.display()),
            });
            if let Err(e) = done {
                log!("old automatic clips stay: {e}");
            }
        });
    }

    fn capture_should_stop(&self, role: Option<Role>) -> bool {
        role == Some(Role::Capture) && (self.restart_capture.load(SeqCst) || !self.capture_active())
    }

    /// Takes over trims, stars, names and the clip folder from SteelSeries Moments, once. Without it on this PC nothing happens.
    pub fn bring_moments(self: Arc<Self>) {
        let database = moments::database();
        // A test run must not see the clips of the user.
        if lock(&self.config).capture.gg_notes || !rustysteel_common::instance().is_empty() || !database.exists() {
            return;
        }
        named("moments", move || {
            let done = moments::bring(&self.dir, &database).and_then(|(n, folder)| {
                log!("notes of {n} clips taken over from SteelSeries Moments");
                self.update(|c| {
                    c.capture.gg_notes = true;
                    if let (true, Some(folder)) = (c.capture.gg_clip_dir.is_empty(), folder) {
                        c.capture.gg_clip_dir = folder;
                    }
                    Ok(())
                })
            });
            if let Err(e) = done {
                log!("nothing taken over from SteelSeries Moments: {e}");
            }
        });
    }

    /// The time to end for the next capture process, and whether the user asked for it. None while nothing is to be captured.
    /// A restart or retry from here on is not lost: it is meant for the process after this one.
    fn prepare_launch(&self) -> Option<(Duration, bool)> {
        let cfg = lock(&self.config);
        if self.stopping.load(SeqCst) || !self.manual_capture() && !cfg.capture.active() {
            return None;
        }
        let _game = lock(&self.game); // serialize with restarts and worker readiness
        self.restart_capture.store(false, SeqCst);
        Some((time_to_stop(&cfg.capture), self.retry_capture.swap(false, SeqCst)))
    }

    /// A blocked or missing executable cannot claim a manual Start. Expire it
    /// here too (normally the capture child's Poll expires it), without
    /// granting a retry or quietly keeping a pending recording alive.
    fn expire_unclaimed_recording(&self, now: Instant) {
        let _cfg = lock(&self.config);
        if lock(&self.screen_record).expire(now) {
            self.restart_capture_raw();
        }
    }

    /// Keeps the capture process running while it is enabled. Repeated crashes wait longer each time.
    pub fn supervise_capture(self: Arc<Self>) -> JoinHandle<()> {
        named("capture watch", move || {
            let mut delay = Duration::from_millis(500);
            let mut blocked = false;
            while !self.stopping.load(SeqCst) {
                if blocked && !self.retry_capture.load(SeqCst) {
                    self.expire_unclaimed_recording(Instant::now());
                    std::thread::sleep(TICK * 4);
                    continue;
                }
                let Some((wait, retried)) = self.prepare_launch() else {
                    std::thread::sleep(TICK * 4);
                    continue;
                };
                if retried {
                    blocked = false;
                    delay = Duration::from_millis(500);
                }
                let born = Instant::now();
                let result = self.start("rustysteel-capture.exe").map(|c| {
                    *lock(&self.capture_problem) = None;
                    self.watch(c, wait)
                });
                // An interrupted manual session is never restarted; only the
                // old child explicitly retiring for Start may hand over.
                {
                    let _cfg = lock(&self.config);
                    let ended = self.capture_pid.swap(0, SeqCst);
                    lock(&self.screen_record).child_ended(ended);
                }
                {
                    let mut game = lock(&self.game);
                    *game = None;
                    self.clip_mic_available.store(0, SeqCst);
                    self.save_clip.store(false, SeqCst);
                }
                match result {
                    Ok(true) => {
                        delay = Duration::from_millis(500);
                        continue;
                    }
                    Ok(false) => log!("capture died"),
                    Err(e) => {
                        log!("capture did not start: {e}");
                        let (message, pause) = capture_failure(&e);
                        *lock(&self.capture_problem) = Some(message);
                        if pause {
                            // Do not retry a security block just because a
                            // config or temporary permission changed.
                            blocked = true;
                            continue;
                        }
                    }
                }
                self.capture_restarts.fetch_add(1, SeqCst);
                if born.elapsed() > Duration::from_secs(60) {
                    delay = Duration::from_millis(500);
                }
                let until = Instant::now() + delay;
                while Instant::now() < until && !self.stopping.load(SeqCst) && !self.retry_capture.load(SeqCst) {
                    std::thread::sleep(TICK);
                }
                delay = (delay * 2).min(MAX_DELAY);
            }
        })
    }

    /// Waits for the process to end. True when it ended because it was asked to.
    /// `wait` comes from the settings it was started with, because its clip is as long as those say.
    fn watch(&self, mut child: Child, mut wait: Duration) -> bool {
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
            if stop || asked.is_some() {
                // Kept when the video is done, the process may still have a clip to write.
                wait = drain_time(wait, lock(&self.screen_record).active());
            }
            if (stop || asked.is_some()) && asked.get_or_insert_with(Instant::now).elapsed() > wait {
                log!("capture did not stop in time");
                let _ = child.kill();
                let _ = child.wait();
                return true;
            }
            std::thread::sleep(TICK);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use config::Capture;

    #[test]
    fn a_change_queued_during_a_lookup_or_while_settling_is_seen_once() {
        let (send, changes) = std::sync::mpsc::sync_channel(1);
        for settling in [false, true] {
            send.try_send(()).unwrap();
            assert!(foreground_changed(&changes, Duration::ZERO, settling));
            assert!(!foreground_changed(&changes, Duration::ZERO, settling));
        }
        drop(send);
        let start = Instant::now();
        assert!(!foreground_changed(&changes, SETTLE, false));
        assert!(start.elapsed() >= SETTLE);
    }

    #[test]
    fn foreground_changes_do_not_count_as_polls() {
        let start = Instant::now();
        let second = Duration::from_secs(1);
        assert_eq!(game_check(start, start, None, 0), GameCheck::Search);
        for round in 1..=5 {
            let poll = start + second * round;
            let event = poll - second / 2;
            let settled = Some(event + SETTLE);
            assert_eq!(game_check(event, poll, settled, round % 5), GameCheck::Wait(SETTLE));
            assert_eq!(game_check(event + SETTLE, poll, settled, round % 5), GameCheck::Foreground);
            assert_eq!(
                game_check(poll, poll, None, round % 5),
                if round == 5 { GameCheck::Search } else { GameCheck::Poll }
            );
        }
    }

    #[test]
    fn monitor_preview_permission_matches_capture_privacy_and_full_recording_state() {
        let mut config = Config::default();
        config.capture.enabled = false;
        let dir = std::env::temp_dir().join(format!("rustysteel-preview-permission-{}", std::process::id()));
        let app = App::new(dir, config, None);
        assert_eq!(app.preview_screen(Some(Role::Ui)), None);
        assert_eq!(app.preview_screen(Some(Role::Capture)), None);
        lock(&app.config).capture.enabled = true;
        assert_eq!(app.preview_screen(Some(Role::Ui)), Some(String::new()));
        lock(&app.config).capture.screen = "selected display".into();
        assert_eq!(app.preview_screen(Some(Role::Ui)).as_deref(), Some("selected display"));
        lock(&app.screen_record).start(None).unwrap();
        assert_eq!(app.preview_screen(Some(Role::Ui)), None); // Pending before child claims request
        let generation = {
            let mut session = lock(&app.screen_record);
            let (generation, active) = session.command(123, true, None).unwrap();
            assert!(active);
            assert!(session.started(123, generation));
            generation
        };
        assert_eq!(app.preview_screen(Some(Role::Ui)), None); // Starting, even with automatic replay enabled
        assert!(lock(&app.screen_record).progress(123, generation, 0));
        assert_eq!(app.preview_screen(Some(Role::Ui)), None); // Recording
        assert_eq!(app.preview_screen(Some(Role::Capture)), None);
        lock(&app.screen_record).stop();
        assert_eq!(app.preview_screen(Some(Role::Ui)), None); // Saving
        lock(&app.screen_record).child_ended(123);
        assert_eq!(app.preview_screen(Some(Role::Ui)).as_deref(), Some("selected display"));
        lock(&app.config).capture.enabled = false;
        app.manual_desktop.store(true, SeqCst); // Legacy temporary replay permission, not a full video
        assert_eq!(app.preview_screen(Some(Role::Ui)).as_deref(), Some("selected display"));
        app.away.store(true, SeqCst);
        assert_eq!(app.preview_screen(Some(Role::Ui)), None);
    }

    #[test]
    fn manual_screen_stop_keeps_only_an_independently_permitted_screen_source() {
        for automatic in [false, true] {
            let mut config = Config::default();
            (config.capture.enabled, config.capture.games, config.capture.desktop) = (automatic, automatic, automatic);
            config.capture.notify = false;
            config.capture.screen = "chosen screen".into();
            config.capture.microphone = false;
            let dir = std::env::temp_dir().join(format!("rustysteel-screen-video-{}-{automatic}", std::process::id()));
            config.save(&dir).unwrap();
            let before = std::fs::read(dir.join("config.toml")).unwrap();
            let app = App::new(dir, config.clone(), None);
            app.set_screen_recording(true).unwrap();
            assert!(app.capture_active());
            let (effective, _) = app.config_for(Some(Role::Capture));
            assert!(effective.capture.enabled && effective.capture.games && effective.capture.desktop);
            assert_eq!(effective.capture.screen, config.capture.screen);
            assert_eq!(effective.capture.microphone, config.capture.microphone);
            assert!(!app.manual_desktop.load(SeqCst));

            // Synthetic child readiness; no capture process is started.
            app.capture_pid.store(123, SeqCst);
            app.restart_capture.store(false, SeqCst);
            *lock(&app.game) = Some("Screen".into());
            let mut known = None;
            let Some(Response::ScreenRecording {
                generation, active: true, ..
            }) = app.screen_command(Some(Role::Capture), 123, &mut known)
            else {
                panic!("no start")
            };
            assert_eq!(app.screen_command(Some(Role::Capture), 123, &mut known), None);
            assert!(lock(&app.screen_record).started(123, generation));
            assert!(lock(&app.screen_record).progress(123, generation, 2));

            app.set_screen_recording(false).unwrap();
            assert!(app.screen_recording_status().is_some(), "saving stays active");
            assert_eq!(
                app.screen_command(Some(Role::Capture), 123, &mut known),
                Some(Response::ScreenRecording {
                    generation,
                    active: false,
                    keep_capture: automatic
                })
            );
            let result = ScreenRecordingResult {
                result: Ok("synthetic.mp4".into()),
                interrupted: None,
            };
            assert_eq!(app.screen_finished(Some(Role::Capture), 124, generation, result.clone()), Response::Old);
            assert_eq!(app.screen_finished(Some(Role::Capture), 123, generation, result), Response::Ok);
            assert!(app.screen_recording_status().is_none());
            assert_eq!(app.capture_active(), config.capture.active());
            assert_eq!(app.config_for(Some(Role::Ui)).0, config);
            assert_eq!(std::fs::read(app.dir.join("config.toml")).unwrap(), before);
        }
    }

    #[test]
    fn pending_screen_recording_never_restarts_after_privacy_cancel() {
        let cfg = Config::default();
        let app = App::new(
            std::env::temp_dir().join(format!("rustysteel-screen-cancel-{}", std::process::id())),
            cfg,
            None,
        );
        app.set_screen_recording(true).unwrap();
        app.cancel_screen_recording();
        assert!(app.screen_recording_status().is_none());
        assert!(app.restart_capture.load(SeqCst));
        assert!(lock(&app.screen_record).last().unwrap().result.is_err());
    }

    #[test]
    fn desktop_capture_is_temporary_for_every_automatic_source_choice() {
        for enabled in [false, true] {
            for games in [false, true] {
                for desktop in [false, true] {
                    let mut cfg = Config::default();
                    (cfg.capture.enabled, cfg.capture.games, cfg.capture.desktop) = (enabled, games, desktop);
                    cfg.capture.auto.enabled = true;
                    cfg.capture.screen = "chosen screen".into();
                    cfg.capture.ignored_games.push("Private.exe".into());
                    cfg.capture.microphone = false;
                    let dir = std::env::temp_dir().join(format!("rustysteel-manual-{}-{enabled}-{games}-{desktop}", std::process::id()));
                    cfg.save(&dir).unwrap();
                    let file = dir.join("config.toml");
                    let before = std::fs::read(&file).unwrap();
                    let app = App::new(dir.clone(), cfg.clone(), None);
                    let rev = app.revision.load(SeqCst);

                    assert_eq!(app.capture_active(), cfg.capture.active());
                    app.desktop_capture(true).unwrap();
                    assert!(app.capture_active());
                    assert!(app.manual_desktop.load(SeqCst));
                    assert_eq!(app.config_for(Some(Role::Ui)), (cfg.clone(), rev));
                    let mut effective = app.config_for(Some(Role::Capture)).0.capture;
                    assert!(effective.enabled && effective.games && effective.desktop);
                    assert_eq!(effective.auto.enabled, enabled && games);
                    // All other details, including privacy settings and the
                    // selected screen, are unchanged.
                    (effective.enabled, effective.games, effective.desktop, effective.auto.enabled) =
                        (enabled, games, desktop, cfg.capture.auto.enabled);
                    assert_eq!(effective, cfg.capture);
                    assert_eq!(std::fs::read(&file).unwrap(), before);
                    assert_eq!(app.restart_capture.load(SeqCst), !(enabled && games && desktop));
                    app.restart_capture.store(false, SeqCst); // the new child is ready
                    app.desktop_capture(true).unwrap(); // repeated Start keeps the existing ring
                    assert!(!app.restart_capture.load(SeqCst));

                    // The temporary permission survives recorder restarts but not main-process restarts.
                    app.restart_capture();
                    assert!(app.capture_should_stop(Some(Role::Capture)));
                    assert!(app.manual_desktop.load(SeqCst));
                    app.restart_capture.store(false, SeqCst);
                    assert!(!app.capture_should_stop(Some(Role::Capture)));
                    app.desktop_capture(false).unwrap();
                    assert!(!app.manual_desktop.load(SeqCst));
                    assert_eq!(app.capture_active(), cfg.capture.active());
                    assert_eq!(app.config_for(Some(Role::Capture)), (cfg.clone(), rev));
                    assert_eq!(app.restart_capture.load(SeqCst), !(enabled && games && desktop));
                    assert_eq!(std::fs::read(&file).unwrap(), before);

                    app.desktop_capture(true).unwrap();
                    let (saved, warning) = Config::load(&dir);
                    assert!(warning.is_none());
                    let reopened = App::new(dir.clone(), saved, None);
                    assert!(!reopened.manual_desktop.load(SeqCst));
                    assert_eq!(reopened.capture_active(), cfg.capture.active());
                    drop((app, reopened));
                    std::fs::remove_dir_all(dir).unwrap();
                }
            }
        }
    }

    #[test]
    fn clip_mic_selection_restarts_only_an_enabled_track_and_keeps_temporary_capture() {
        let dir = std::env::temp_dir().join(format!("rustysteel-clip-mic-selection-{}", std::process::id()));
        let mut cfg = Config::default();
        (cfg.capture.enabled, cfg.capture.games, cfg.capture.desktop) = (false, false, false);
        let app = App::new(dir.clone(), cfg, None);
        app.desktop_capture(true).unwrap();
        app.restart_capture.store(false, SeqCst);
        app.update(|c| {
            c.capture.microphone_device = "explicit input".into();
            Ok(())
        })
        .unwrap();
        assert!(app.restart_capture.load(SeqCst));
        assert!(app.manual_desktop.load(SeqCst));
        assert_eq!(app.config_for(Some(Role::Capture)).0.capture.microphone_device, "explicit input");
        app.update(|c| {
            c.capture.microphone = false;
            Ok(())
        })
        .unwrap();
        app.restart_capture.store(false, SeqCst);
        app.update(|c| {
            c.capture.microphone_device = "other input".into();
            Ok(())
        })
        .unwrap();
        assert!(
            !app.restart_capture.load(SeqCst),
            "a dormant input choice must not discard the video buffer"
        );
        assert!(app.manual_desktop.load(SeqCst));
        app.update(|c| {
            c.capture.microphone = true;
            Ok(())
        })
        .unwrap();
        assert!(app.restart_capture.load(SeqCst));
        assert!(app.manual_desktop.load(SeqCst));
        assert_eq!(app.config_for(Some(Role::Capture)).0.capture.microphone_device, "other input");
        drop(app);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn clip_mic_availability_accepts_only_the_current_active_recorder() {
        let dir = std::env::temp_dir().join(format!("rustysteel-clip-mic-status-{}", std::process::id()));
        let app = App::new(dir, Config::default(), None);
        app.capture_pid.store(100, SeqCst);
        assert_eq!(app.record_clip_mic_availability(Some(Role::Ui), 100, true), Response::Old);
        assert_eq!(app.record_clip_mic_availability(Some(Role::Capture), 99, true), Response::Old);
        assert_eq!(app.record_clip_mic_availability(Some(Role::Capture), 100, false), Response::Ok);
        assert_eq!(app.clip_mic_available.load(SeqCst), 1);
        assert_eq!(app.record_clip_mic_availability(Some(Role::Capture), 100, true), Response::Ok);
        assert_eq!(app.clip_mic_available.load(SeqCst), 2);
        app.restart_capture();
        assert_eq!(app.clip_mic_available.load(SeqCst), 0);
        assert_eq!(app.record_clip_mic_availability(Some(Role::Capture), 100, true), Response::Old);
        app.capture_pid.store(101, SeqCst);
        app.restart_capture.store(false, SeqCst);
        assert_eq!(app.record_clip_mic_availability(Some(Role::Capture), 100, true), Response::Old);
        assert_eq!(app.record_clip_mic_availability(Some(Role::Capture), 101, false), Response::Ok);
        assert_eq!(app.clip_mic_available.load(SeqCst), 1);
    }

    #[test]
    fn master_pause_and_source_changes_end_the_temporary_permission() {
        let dir = std::env::temp_dir().join(format!("rustysteel-manual-sources-{}", std::process::id()));
        let mut cfg = Config::default();
        (cfg.capture.enabled, cfg.capture.games, cfg.capture.desktop) = (false, false, false);
        let app = App::new(dir.clone(), cfg, None);
        assert!(next_master_recording(false, false));
        assert!(!next_master_recording(false, true));
        assert!(!next_master_recording(true, true));
        assert!(!next_master_recording(true, false));

        app.desktop_capture(true).unwrap();
        app.restart_capture.store(false, SeqCst);
        app.set_recording_enabled(false).unwrap(); // already paused on disk
        assert!(!app.manual_desktop.load(SeqCst));
        assert!(!app.capture_active());
        assert!(app.capture_should_stop(Some(Role::Capture)));
        assert!(!dir.exists(), "no setting had to change");

        app.desktop_capture(true).unwrap();
        app.update(|c| {
            c.capture.microphone = false;
            c.capture.auto.enabled = true;
            Ok(())
        })
        .unwrap();
        assert!(app.manual_desktop.load(SeqCst), "mic and auto-clip choices apply, not source permission");
        assert!(!app.config_for(Some(Role::Capture)).0.capture.auto.enabled);
        app.restart_capture.store(false, SeqCst);
        app.update(|c| {
            c.capture.screen = "other monitor".into();
            Ok(())
        })
        .unwrap();
        assert!(!app.manual_desktop.load(SeqCst), "switching screens requires new explicit permission");
        assert!(!app.capture_active());
        assert!(app.capture_should_stop(Some(Role::Capture)));

        app.desktop_capture(true).unwrap();
        app.update(|c| {
            c.capture.games = true;
            c.capture.enabled = true;
            Ok(())
        })
        .unwrap();
        assert!(!app.manual_desktop.load(SeqCst), "changing an automatic source ends the override");
        assert!(app.capture_active());
        let c = app.config_for(Some(Role::Capture)).0.capture;
        assert!(c.games && c.enabled && !c.desktop);
        assert_eq!(c, Config::load(&dir).0.capture);
        drop(app);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn same_effective_screen_keeps_ready_buffer_but_reconfiguration_clears_it() {
        let dir = std::env::temp_dir().join(format!("rustysteel-ready-buffer-{}", std::process::id()));
        let mut cfg = Config::default();
        (cfg.capture.enabled, cfg.capture.games, cfg.capture.desktop) = (true, true, true);
        let app = App::new(dir.clone(), cfg.clone(), None);
        *lock(&app.game) = Some("Screen".into());
        app.save_clip.store(true, SeqCst);
        app.desktop_capture(true).unwrap();
        assert!(!app.restart_capture.load(SeqCst));
        assert_eq!(lock(&app.game).as_deref(), Some("Screen"));
        assert!(app.save_clip.load(SeqCst));
        app.desktop_capture(false).unwrap();
        assert_eq!(lock(&app.game).as_deref(), Some("Screen"));

        let mut changed = cfg.capture.clone();
        changed.microphone = !changed.microphone;
        app.set_capture_source(&cfg.capture, &changed, false);
        assert!(app.restart_capture.load(SeqCst));
        assert!(lock(&app.game).is_none());
        assert!(!app.save_clip.load(SeqCst));
        assert!(!dir.exists());
    }

    #[test]
    fn an_in_flight_desktop_clip_does_not_become_a_game_clip_after_readiness_clears() {
        for current in [None, Some("Another game"), Some("Screen")] {
            assert!(!review_source(Some(Role::Capture), Some("Desktop"), current));
            assert!(review_source(Some(Role::Capture), Some("Screen"), current));
            assert!(review_source(Some(Role::Capture), Some("Screen (Valorant)"), current));
            assert!(review_source(Some(Role::Capture), Some("Valorant"), current));
            // An unknown/legacy peer keeps the existing fallback behavior.
            assert_eq!(review_source(None, Some("Desktop"), current), current != Some("Desktop"));
        }
        assert!(!review_source(Some(Role::Capture), None, Some("Desktop")));
        assert!(review_source(Some(Role::Capture), None, None));
    }

    #[test]
    fn save_requests_are_bound_to_a_ready_buffer_and_mute_precedes_save() {
        let dir = std::env::temp_dir().join(format!("rustysteel-save-status-{}", std::process::id()));
        let mut cfg = Config::default();
        cfg.capture.enabled = true;
        cfg.capture.games = true;
        let app = App::new(dir.clone(), cfg, None);
        assert!(!app.save_request(true));
        *lock(&app.game) = Some("Screen".into());
        assert!(app.save_request(true));
        let mut known = Some(false);
        let mut keys = false;
        *lock(&app.free_keys) = Some(Instant::now() + Duration::from_secs(60));
        app.mic_off.store(true, SeqCst);
        assert_eq!(
            app.poll_command(Some(Role::Capture), &mut known, &mut keys),
            Some(Response::Microphone { off: true })
        );
        assert!(app.save_clip.load(SeqCst));
        assert_eq!(app.poll_command(Some(Role::Capture), &mut known, &mut keys), Some(Response::SaveClip));
        assert!(!app.save_clip.load(SeqCst));
        assert_eq!(
            app.poll_command(Some(Role::Capture), &mut known, &mut keys),
            Some(Response::Keys { free: true })
        );

        assert!(app.save_request(true));
        app.restart_capture();
        assert!(!app.save_request(true));
        assert!(!app.save_request(false));
        app.mic_off.store(false, SeqCst);
        assert_eq!(app.poll_command(Some(Role::Capture), &mut known, &mut keys), Some(Response::Stop));
        assert_eq!(known, Some(true)); // Stop must not consume the pending mute.
        app.restart_capture.store(false, SeqCst);
        *lock(&app.game) = Some("new buffer".into());
        assert!(!app.save_request(false), "a new buffer must not receive the old queued save");
        assert!(!dir.exists());
    }

    #[test]
    fn a_save_racing_restart_cannot_leak_to_the_next_buffer() {
        let dir = std::env::temp_dir().join(format!("rustysteel-save-race-{}", std::process::id()));
        let mut cfg = Config::default();
        cfg.capture.enabled = true;
        cfg.capture.games = true;
        let app = App::new(dir.clone(), cfg, None);
        for _ in 0..24 {
            app.restart_capture.store(false, SeqCst);
            *lock(&app.game) = Some("Desktop".into());
            let barrier = std::sync::Barrier::new(2);
            std::thread::scope(|scope| {
                scope.spawn(|| {
                    barrier.wait();
                    app.save_request(true);
                });
                barrier.wait();
                app.restart_capture();
            });
            assert!(!app.save_clip.load(SeqCst));
            assert!(lock(&app.game).is_none());
            app.restart_capture.store(false, SeqCst);
            *lock(&app.game) = Some("another buffer".into());
            assert!(!app.save_request(false));
        }
        assert!(!dir.exists());
    }

    #[test]
    fn a_retry_is_used_by_one_launch_and_other_restarts_grant_none() {
        let dir = std::env::temp_dir().join(format!("rustysteel-retry-{}", std::process::id()));
        let mut cfg = Config::default();
        cfg.capture.enabled = true;
        cfg.capture.games = true;
        let wait = time_to_stop(&cfg.capture);
        let app = App::new(dir.clone(), cfg, None);

        app.restart_capture();
        assert!(!app.retry_capture.load(SeqCst), "a blocked recorder must stay paused");
        assert_eq!(app.prepare_launch(), Some((wait, false)));
        assert!(!app.restart_capture.load(SeqCst));

        app.retry_capture_now();
        assert!(app.restart_capture.load(SeqCst));
        assert_eq!(app.prepare_launch(), Some((wait, true)));
        assert_eq!(app.prepare_launch(), Some((wait, false)));

        // One that comes while the process is being started is for the next launch.
        app.retry_capture_now();
        assert!(app.retry_capture.load(SeqCst));
        assert!(app.capture_should_stop(Some(Role::Capture)));

        // Without anything to capture there is no launch, so nothing is used up.
        lock(&app.config).capture.enabled = false;
        assert_eq!(app.prepare_launch(), None);
        lock(&app.config).capture.enabled = true;
        assert_eq!(app.prepare_launch(), Some((wait, true)));
        assert!(!dir.exists());
    }

    #[test]
    fn a_blocked_recorder_cannot_leave_an_unclaimed_manual_start_pending() {
        let mut cfg = Config::default();
        cfg.capture.enabled = false;
        let app = App::new(
            std::env::temp_dir().join(format!("rustysteel-blocked-start-{}", std::process::id())),
            cfg,
            None,
        );
        *lock(&app.capture_problem) = Some("security block".into());
        app.set_screen_recording(true).unwrap();
        assert!(app.screen_recording_status().is_some());
        app.expire_unclaimed_recording(Instant::now() + Duration::from_secs(11));
        assert!(app.screen_recording_status().is_none());
        assert!(!app.retry_capture.load(SeqCst));
        assert_eq!(lock(&app.capture_problem).as_deref(), Some("security block"));
    }

    #[test]
    fn the_time_to_end_is_that_of_the_launch_and_never_shrinks() {
        let dir = std::env::temp_dir().join(format!("rustysteel-drain-{}", std::process::id()));
        let mut cfg = Config::default();
        cfg.capture.enabled = true;
        cfg.capture.games = true;
        cfg.capture.clip_seconds = 600;
        let app = App::new(dir.clone(), cfg, None);
        let (wait, _) = app.prepare_launch().unwrap();
        lock(&app.config).capture.clip_seconds = 20;
        assert_eq!(wait, Duration::from_secs(38));
        assert!(app.prepare_launch().unwrap().0 < wait);

        let short = Duration::from_secs(9);
        assert_eq!(drain_time(short, false), short);
        let video = drain_time(short, true);
        assert_eq!(video, FINALIZE);
        assert_eq!(drain_time(video, false), FINALIZE); // the video is done, the process is not
        assert_eq!(drain_time(FINALIZE * 2, true), FINALIZE * 2);
        assert!(!dir.exists());
    }

    #[test]
    fn failed_channel_setup_reapplies_only_after_releasing_exclusion() {
        let setup = Mutex::new(());
        let mut refreshed = 0;
        for done in [Ok(()), Err(io::Error::other("route save failed"))] {
            let failed = done.is_err();
            let result = finish_channel_setup(lock(&setup), done, || {
                assert!(setup.try_lock().is_ok());
                refreshed += 1;
            });
            assert_eq!(result.is_err(), failed);
        }
        assert_eq!(refreshed, 2);
    }

    #[test]
    fn channel_setup_is_exclusive_and_does_not_start_while_closing() {
        fn never(_: &Path) -> std::io::Result<()> {
            panic!("driver work was started")
        }
        let dir = std::env::temp_dir().join(format!("rustysteel-setup-{}", std::process::id()));
        let app = App::new(dir.clone(), Config::default(), None);

        let setup = app.setup(&lock(&app.sound)).unwrap();
        assert!(app.setup(&lock(&app.sound)).is_err());
        assert!(app.other_channels(never).is_err());
        assert!(app.add_channel(presets::AUX).is_err());
        drop(setup);
        assert!(app.setup(&lock(&app.sound)).is_ok());

        // A setup that panicked must not keep the sound off for good.
        let broken = std::thread::scope(|scope| {
            scope
                .spawn(|| {
                    let _setup = app.setup(&lock(&app.sound)).unwrap();
                    panic!("broken setup");
                })
                .join()
        });
        assert!(broken.is_err());
        assert!(app.setup(&lock(&app.sound)).is_ok());

        app.stop();
        assert!(app.other_channels(never).is_err());
        assert!(app.add_channel(presets::AUX).is_err());
        assert!(app.setup(&lock(&app.sound)).is_ok());
        assert!(!dir.exists());
    }

    #[test]
    fn runtime_mic_mute_is_shared_without_restarting_capture() {
        let dir = std::env::temp_dir().join(format!("rustysteel-mic-state-{}", std::process::id()));
        let app = App::new(dir.clone(), Config::default(), None);
        let mut subscriber = Some(false);
        let mut unregistered = None;
        assert!(app.mute_change(&mut subscriber).is_none());
        app.mic_off.store(true, SeqCst);
        assert_eq!(app.mute_change(&mut subscriber), Some(Response::Microphone { off: true }));
        assert!(app.mute_change(&mut subscriber).is_none());
        assert!(app.mute_change(&mut unregistered).is_none());
        app.mic_off.store(false, SeqCst);
        assert_eq!(app.mute_change(&mut subscriber), Some(Response::Microphone { off: false }));
        assert!(!app.restart_capture.load(SeqCst));
        assert!(!dir.exists());
    }

    #[test]
    fn manual_capture_rules_never_turn_on_unpermitted_game_autosaves() {
        for allowed in [false, true] {
            let mut c = Capture {
                games: allowed,
                ..Default::default()
            };
            c.auto.enabled = false;
            let first = effective_capture(&c, true);
            let mut told = Some((first.auto.clone(), first.review));
            c.auto.enabled = true;
            let change = news(&effective_capture(&c, true), &mut told);
            // The same Rules path used during a recording must filter a
            // newly enabled auto-clip setting when games had been turned off.
            assert_eq!(change.is_some(), allowed);
            let last = news(&effective_capture(&c, true), &mut told);
            assert!(last.is_none());
            assert_eq!(told.unwrap().0.enabled, allowed);
        }
    }

    #[test]
    fn explicit_update_checks_coalesce_and_block_install_until_finished() {
        let app = App::new(std::env::temp_dir(), Config::default(), None);
        app.request_update_check();
        assert!(app.look_now.swap(false, SeqCst));
        // The worker took the queued request but is still looking.
        app.request_update_check();
        assert!(!app.look_now.load(SeqCst));
        assert!(app
            .install_update(None, update::Origin::Window)
            .unwrap_err()
            .to_string()
            .contains("in progress"));
        // A new intentional request can bypass the automatic cooldown when done.
        lock(&app.update).looking = false;
        app.request_update_check();
        assert!(app.look_now.load(SeqCst));
    }

    #[test]
    fn opening_the_window_checks_between_daily_looks_but_not_repeatedly() {
        let start = Instant::now();
        let mut s = UpdateSchedule::new(start);
        assert!(!s.due(start, false, false, true, || false)); // background startup
        assert!(s.due(start, false, true, true, || false)); // first opening
        s.finished(start, true);
        assert!(!s.due(start + Duration::from_secs(1), false, true, true, || false));
        assert!(!s.due(start + UPDATE_OPEN_COOLDOWN, false, false, true, || false));
        assert!(s.due(start + UPDATE_OPEN_COOLDOWN, false, true, true, || false));
        s.finished(start + UPDATE_OPEN_COOLDOWN, true);
        assert!(!s.due(start + Duration::from_secs(90), false, false, true, || false));
        assert!(s.due(start + UPDATE_OPEN_COOLDOWN + DAY, false, false, true, || false));
    }

    #[test]
    fn opening_while_playing_waits_until_idle_without_forcing_a_download() {
        let start = Instant::now();
        let mut s = UpdateSchedule::new(start);
        assert!(!s.due(start, false, true, true, || true));
        assert!(!s.due(start + Duration::from_secs(5), false, false, true, || true));
        assert!(s.due(start + Duration::from_secs(6), false, false, true, || false));
        s.finished(start + Duration::from_secs(7), true);
        assert!(!s.due(start + Duration::from_secs(8), false, true, true, || false));

        // A regular background check still backs off when a game is running.
        let daily = start + Duration::from_secs(7) + DAY;
        assert!(!s.due(daily, false, false, true, || true));
        assert!(!s.due(daily + Duration::from_secs(1), false, false, true, || false));
        assert!(s.due(daily + LATER, false, false, true, || false));
    }

    #[test]
    fn auto_update_preference_and_manual_check_still_work_on_open() {
        let start = Instant::now();
        let mut s = UpdateSchedule::new(start);
        assert!(!s.due(start, false, true, false, || panic!("disabled")));
        assert!(!s.due(start, false, false, true, || false)); // discarded, not pending
        assert!(!s.due(start, false, true, true, || true)); // pending while playing
        assert!(!s.due(start, false, false, false, || panic!("disabled")));
        assert!(!s.due(start, false, false, true, || false));
        assert!(s.due(start, true, false, false, || panic!("manual checks may download while playing")));
        s.finished(start, false);
        assert!(!s.due(start, false, true, true, || false)); // failure also gets a cooldown
        assert!(s.due(start, true, false, false, || panic!("manual ignores the cooldown")));
        s.finished(start, false);
        assert!(s.due(start + LATER, false, false, true, || false));
    }

    #[test]
    fn blocked_or_missing_recorder_waits_for_manual_restart() {
        for code in [225, 226, 2, 3, 32] {
            let (message, pause) = capture_failure(&std::io::Error::from_raw_os_error(code));
            assert_eq!(pause, code != 32);
            assert_eq!(message.contains("Windows blocked"), matches!(code, 225 | 226));
            assert_eq!(message.contains("missing"), matches!(code, 2 | 3));
        }
    }

    #[test]
    fn a_burst_across_a_poll_settles_once_without_starving_the_search() {
        let poll = Instant::now();
        let settled = Some(poll + SETTLE / 2);
        assert_eq!(game_check(poll, poll, settled, 0), GameCheck::Wait(SETTLE / 2));
        assert_eq!(game_check(poll + SETTLE, poll, Some(poll + SETTLE * 2), 0), GameCheck::Search);
    }

    #[test]
    fn two_programs_are_news_only_once() {
        let mut b = Both::default();
        assert!(b.due(Instant::now()));
        assert!(!b.news(false));
        assert!(b.news(true) && !b.news(true));
        assert!(!b.due(Instant::now()));
        assert!(!b.news(false) && b.news(true), "GG was closed, and is back");
    }

    #[test]
    fn what_happened_is_noted_for_every_clip() {
        let dir = std::env::temp_dir().join(format!("rustysteel-marks-{}", std::process::id()));
        let app = Arc::new(App::new(dir.clone(), Config::default(), None));
        let marks = vec![clips::Mark {
            kind: "kill".into(),
            name: "Kill".into(),
            time: 3.5,
        }];
        app.note_clip("nothing.mp4", None, None, vec![], 0);
        assert!(clips::notes(&dir).is_empty());
        app.note_clip("key.mp4", None, None, marks.clone(), 0);
        let auto = dir.join("auto.mp4");
        std::fs::write(&auto, "synthetic auto clip").unwrap();
        let witness = clips::AutoFile::of(&auto).unwrap();
        let auto = auto.display().to_string();
        app.note_clip(&auto, Some("Ace".into()), Some(witness.clone()), marks.clone(), 0);
        let notes = clips::notes(&dir);
        assert!(!notes["key.mp4"].auto && notes["key.mp4"].marks == marks, "it must never be cleared away");
        assert!(notes[&auto].auto && notes[&auto].title == "Ace" && notes[&auto].marks == marks);
        assert_eq!(notes[&auto].auto_file, Some(witness));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_deleted_preset_is_named_nowhere() {
        let mut s = config::Sound::default();
        for c in [&mut s.game, &mut s.mic, &mut s.aux] {
            c.preset = "own-1".into();
        }
        s.chat.preset = "own-2".into();
        s.profiles.desktop = "own-1".into();
        s.profiles.before = Some("own-1".into());
        forget_preset(&mut s, "own-1");
        let mut want = config::Sound::default();
        want.chat.preset = "own-2".into();
        want.profiles.before = Some(String::new());
        assert_eq!(s, want);
        forget_preset(&mut s, "own-1");
        assert_eq!(s, want);
    }

    #[test]
    fn a_preset_stays_when_the_settings_cannot_let_go_of_it() {
        let dir = std::env::temp_dir().join(format!("rustysteel-delete-preset-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        // Settings cannot be saved while a folder has the name of the new file.
        std::fs::create_dir_all(dir.join("config.part")).unwrap();
        std::fs::create_dir_all(dir.join("presets")).unwrap();
        for (id, built_in) in [("own-1", false), ("sonar-1", true)] {
            let text = format!(r#"{{"name":"Synthetic","channel":1,"favourite":false,"built_in":{built_in},"data":{{}}}}"#);
            let file = dir.join("presets").join(format!("{id}.json"));
            std::fs::write(&file, &text).unwrap();
            let mut config = Config::default();
            config.sound.game.preset = id.into();
            config.sound.profiles.before = Some(id.into());
            let app = App::new(dir.clone(), config.clone(), None);
            let e = app.delete_preset(id).unwrap_err().to_string();
            assert_eq!(e.contains("cannot be deleted"), built_in, "{e}");
            assert_eq!(std::fs::read_to_string(&file).unwrap(), text);
            assert_eq!(app.config(), config);
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_volume_that_cannot_be_saved_is_not_tried_all_the_time() {
        let dir = std::env::temp_dir().join(format!("rustysteel-volume-{}", std::process::id()));
        std::fs::write(&dir, "a file where the folder should be").unwrap();
        let app = App::new(dir.clone(), Config::default(), None);
        app.save_volume(false);
        assert!(lock(&app.trouble).is_none(), "nothing has changed");
        app.unsaved.store(true, SeqCst);
        app.save_volume(false);
        let next = lock(&app.trouble).clone().unwrap().1;
        app.save_volume(false);
        assert_eq!(lock(&app.trouble).as_ref().unwrap().1, next);
        std::fs::remove_file(&dir).unwrap();
        app.save_volume(false);
        assert!(app.unsaved.load(SeqCst), "it is not time yet");
        app.save_volume(true);
        assert!(!app.unsaved.load(SeqCst) && lock(&app.trouble).is_none());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn new_rules_are_told_once_and_cost_no_recording() {
        let old = Capture::default();
        let mut new = old.clone();
        new.auto.enabled = true;
        new.auto.rules.clear();
        new.review = false;
        assert_eq!(recording(&old), recording(&new));
        let other = Capture {
            microphone: false,
            ..old.clone()
        };
        assert_ne!(recording(&old), recording(&other));

        // Whoever never asked for the settings is not recording.
        assert_eq!(news(&new, &mut None), None);
        let mut told = Some((old.auto.clone(), old.review));
        assert_eq!(news(&old, &mut told), None);
        let rules = Response::Rules {
            auto: new.auto.clone(),
            review: false,
        };
        assert_eq!(news(&new, &mut told), Some(rules));
        assert_eq!(news(&new, &mut told), None);
    }

    #[test]
    fn the_start_message_names_the_key_and_the_length() {
        let of = |clip_seconds, key: &str| {
            how_to_save(
                &Capture {
                    clip_seconds,
                    save_hotkey: key.into(),
                    ..Capture::default()
                },
                &config::General {
                    language: "en".into(),
                    ..Default::default()
                },
            )
        };
        assert_eq!(of(60, "Alt+S"), "Alt+S saves the last minute");
        assert_eq!(of(1200, "F9"), "F9 saves the last 20 minutes");
        assert_eq!(of(45, "F9"), "F9 saves the last 45 seconds");
        assert!(of(45, "").starts_with("No key"));
    }

    #[test]
    fn stop_sound_ipc_succeeds_for_idle_and_missing_sounds() {
        let dir = std::env::temp_dir().join(format!("rustysteel-stop-sound-{}", std::process::id()));
        let app = Arc::new(App::new(dir, Config::default(), None));
        let pipe = format!(r"\\.\pipe\rustysteel-stop-sound-test-{}", std::process::id());
        let mut server = Server::bind(&pipe).unwrap();
        let served = app.clone();
        let handle = std::thread::spawn(move || {
            let conn = server.accept().unwrap();
            served.talk(conn);
        });
        let mut client = rustysteel_common::ipc::connect(&pipe, Duration::from_secs(2)).unwrap();
        assert_eq!(client.ask(&Request::StopSound { id: "missing".into() }).unwrap(), Response::Ok);
        assert_eq!(client.ask(&Request::StopSound { id: "missing".into() }).unwrap(), Response::Ok);
        assert!(matches!(
            client.ask(&Request::PlaySound {
                id: "missing".into(),
                quiet: false,
            }),
            Ok(Response::Error { .. })
        ));
        assert_eq!(
            client.ask(&Request::Board).unwrap(),
            Response::Board {
                playing: vec![],
                used: false
            }
        );
        drop(client);
        handle.join().unwrap();
    }

    fn soundboard_test_app(name: &str, ids: &[&str]) -> (PathBuf, Arc<App>) {
        let dir = std::env::temp_dir().join(format!("rustysteel-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut config = Config::default();
        config.sound.enabled = false;
        config.sound.master = 1.0;
        config.sound.master_muted = false;
        config.board.own = 1.0;
        config.board.mic = 1.0;
        config.board.even = false;
        config.board.overlap = true;
        for (i, id) in ids.iter().enumerate() {
            let file = rustysteel_common::board::path(&dir, id).unwrap();
            rustysteel_common::board::write(&file, &vec![[16384, 16384]; 9000]).unwrap();
            config.board.sounds.push(config::Noise {
                id: (*id).into(),
                name: format!("Sound {i}"),
                volume: 1.0,
                even: 1.0,
                seconds: 0.2,
                key: String::new(),
            });
        }
        let app = Arc::new(App::new(dir.clone(), config, None));
        lock(&app.sound).with_test_board();
        (dir, app)
    }

    fn playing_ids(app: &App) -> Vec<String> {
        let Response::Board { playing, .. } = lock(&app.sound).board() else {
            panic!("expected Board response");
        };
        playing.into_iter().map(|(id, _)| id).collect()
    }

    fn drain_fade(app: &App) {
        let sound = lock(&app.sound);
        for _ in 0..4 {
            sound.own_queue().mix(&mut [[0.0; 2]; 240]);
            sound.mic_queue().unwrap().mix(&mut [[0.0; 1]; 240]);
        }
        sound.tidy();
    }

    #[test]
    fn soundboard_removal_in_settings_stops_only_removed_ids_in_both_queues() {
        let (dir, app) = soundboard_test_app("board-remove-both", &["0001", "0002"]);
        app.play_sound("0001", false).unwrap();
        app.play_sound("0002", false).unwrap();
        assert_eq!(playing_ids(&app), ["0001", "0002"]);

        let mut next = app.config();
        next.board.sounds.retain(|n| n.id != "0001");
        assert!(app.set_config(next, None).unwrap());

        assert_eq!(playing_ids(&app), ["0002"]);
        drain_fade(&app);
        {
            let sound = lock(&app.sound);
            let mut own = [[0.0; 2]; 16];
            let mut mic = [[0.0; 1]; 16];
            assert!(sound.own_queue().mix(&mut own));
            assert!(sound.mic_queue().unwrap().mix(&mut mic));
            assert_eq!(own[0], [0.5, 0.5], "only kept sound 0002 should remain in own queue");
            assert!((mic[0][0] - 0.5).abs() < 1e-6, "only kept sound 0002 should remain in mic queue");
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn soundboard_stop_then_hotkey_then_set_config_removal_ends_silent() {
        let (dir, app) = soundboard_test_app("board-hotkey-race", &["0001"]);
        let original = app.config();
        app.play_sound("0001", false).unwrap();
        lock(&app.sound).stop_sound("0001");
        assert!(playing_ids(&app).is_empty());

        // Simulated global hotkey restarts the sound while config still has its ID.
        app.play_sound("0001", false).unwrap();
        assert_eq!(playing_ids(&app), ["0001"]);

        // set_config removes the last sound from the board.
        let mut empty = original.clone();
        empty.board.sounds.clear();
        assert!(app.set_config(empty, None).unwrap());

        assert!(app.config().board.sounds.is_empty());
        assert!(playing_ids(&app).is_empty());
        drain_fade(&app);
        {
            let sound = lock(&app.sound);
            assert!(!sound.own_queue().busy(), "own queue must be silent after removal");
            assert!(!sound.mic_queue().unwrap().busy(), "mic queue must be silent after removal");
        }

        // Undo brings the sound back and lets it play again.
        assert!(app.set_config(original, None).unwrap());
        app.play_sound("0001", false).unwrap();
        assert_eq!(playing_ids(&app), ["0001"]);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn soundboard_play_racing_with_removal_never_starts_removed_sound() {
        let (dir, app) = soundboard_test_app("board-load-race", &["0001"]);
        let rev_before = app.revision.load(SeqCst);
        let (loaded_tx, loaded_rx) = std::sync::mpsc::channel();

        let player_app = app.clone();
        let player = std::thread::spawn(move || {
            player_app.play_sound_with("0001", false, || {
                loaded_tx.send(()).unwrap();
                while player_app.revision.load(SeqCst) == rev_before {
                    std::thread::yield_now();
                }
            })
        });

        loaded_rx.recv().unwrap();
        let mut empty = app.config();
        empty.board.sounds.clear();
        let remover_app = app.clone();
        let remover = std::thread::spawn(move || remover_app.set_config(empty, None));

        let play_result = player.join().unwrap();
        assert!(remover.join().unwrap().unwrap());
        assert!(play_result.is_err(), "a sound removed during load must not start");
        assert!(playing_ids(&app).is_empty());
        let sound = lock(&app.sound);
        assert!(!sound.own_queue().busy());
        assert!(!sound.mic_queue().unwrap().busy());
        drop(sound);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn soundboard_metadata_and_order_edits_keep_sound_playing() {
        let (dir, app) = soundboard_test_app("board-edit-keeps", &["0001", "0002"]);
        app.play_sound("0001", false).unwrap();
        app.play_sound("0002", false).unwrap();

        let mut edited = app.config();
        edited.board.sounds[0].name = "Renamed".into();
        edited.board.sounds[0].volume = 0.7;
        edited.board.sounds[0].key = "Ctrl+F9".into();
        edited.board.sounds.swap(0, 1);
        assert!(app.set_config(edited, None).unwrap());

        assert_eq!(playing_ids(&app), ["0001", "0002"]);
        drain_fade(&app);
        {
            let sound = lock(&app.sound);
            let mut own = [[0.0; 2]; 16];
            let mut mic = [[0.0; 1]; 16];
            assert!(sound.own_queue().mix(&mut own));
            assert!(sound.mic_queue().unwrap().mix(&mut mic));
            assert_eq!(own[0], [1.0, 1.0]);
            assert!((mic[0][0] - 1.0).abs() < 1e-6);
        }
        std::fs::remove_dir_all(dir).unwrap();
    }
}
