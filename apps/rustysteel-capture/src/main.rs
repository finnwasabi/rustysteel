//! Capture process: waits for a game, keeps its last seconds in memory, and writes them out when asked.
//! It ends after each game and is started again by the main process, so nothing can pile up over days.
#![windows_subsystem = "windows"]
mod audio;
mod clock;
mod cover;
mod disk;
mod events;
mod eye;
mod game;
mod league;
mod manual;
mod media;
mod pack;
mod places;
mod rhythm;
mod ring;
mod save_key;
mod source;
mod unfinished;
mod valorant;
mod video;

use events::{Director, Plan, Recent, Title};
use ring::{Kept, Ring};
pub use rustysteel_common::named;
use rustysteel_common::{
    clips::{folder as clip_folder, manual_partial_base, AutoFile, Mark},
    config::{AutoClip, Capture},
    data_dir,
    games::Game as Profile,
    hotkey,
    ipc::{connect, pipe_name, Conn, Request, Response, Role, ScreenRecordingResult},
    locale::Message,
    log, logging,
};
use std::{
    io,
    path::{Path, PathBuf},
    process::ExitCode,
    sync::{
        atomic::{AtomicBool, AtomicI64, AtomicU32, Ordering::Relaxed},
        mpsc, Arc, Mutex,
    },
    time::{Duration, Instant, SystemTime},
};
use windows::Win32::{
    Foundation::HWND,
    Media::MediaFoundation::{MFStartup, MFSTARTUP_FULL, MF_VERSION},
    System::{
        Com::{CoInitializeEx, COINIT_MULTITHREADED},
        SystemInformation::GetLocalTime,
        Threading::{GetCurrentProcess, GetCurrentThread, SetThreadPriority, TerminateProcess, THREAD_PRIORITY_BELOW_NORMAL},
    },
    UI::{
        HiDpi::{SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2},
        Input::KeyboardAndMouse::{RegisterHotKey, UnregisterHotKey},
        WindowsAndMessaging::{MsgWaitForMultipleObjects, PeekMessageW, MSG, PM_REMOVE, QS_ALLINPUT, WM_HOTKEY},
    },
};

/// Between two questions to the main process. The hotkey does not wait for it.
const TICK: u32 = 200;
/// Questions without a sign of life of the recording, after which it is given up: 8 s
const STUCK: u32 = 40;
const SAVE: usize = 1;
const MIC: usize = 2;

/// A window that is gone and a recording without a sign of life for so many questions: 0.6 s
const STUCK_ALONE: u32 = 3;
/// Looks, one a second, that must find another game in front before that one is recorded
const SETTLED: u32 = 5;
/// Ignore short focus losses to overlays while following a game. A desktop
/// source, on the other hand, must stop as soon as a game takes focus.
const FOCUS_SETTLE: Duration = Duration::from_millis(400);
/// Whoever sees the game close and presses the hotkey then still gets a clip.
const LINGER: Duration = Duration::from_millis(500);
/// Longest time to write a clip, for as long as its events are kept
const LATE: i64 = 30 * clock::SECOND;
/// Clips that are written at the same time. Each holds a copy of its packets and has encoders at work, so more are refused.
const SAVES: usize = 2;
/// Longest wait for Windows to end what belongs to this process anyway
const PARTING: Duration = Duration::from_millis(300);

/// Seconds that are kept besides those of a clip. It starts up to one key frame interval early, and sound is copied a moment
/// after the request.
const PICTURE_MORE: i64 = 1;
const SOUND_MORE: i64 = 3;

/// What a clip is made of. Sound is encoded when it is saved.
#[derive(Clone)]
struct Tracks {
    kind: Arc<media::Type>,
    picture: Arc<Mutex<Ring>>,
    /// With the names that they get in the file
    sound: Vec<(&'static str, Arc<Mutex<Ring>>)>,
    desktop: bool,
}

fn main() -> ExitCode {
    // Recovery is intentionally a separate, short-lived invocation. It does
    // not connect to the recorder supervisor or initialize any capture API.
    let mut args = std::env::args_os().skip(1);
    if args.next().is_some_and(|flag| flag == "--recover-manual") {
        let Some(folder) = args.next() else { return ExitCode::FAILURE };
        let _ = logging::init(&data_dir(), "capture-recovery");
        recover_manual(Path::new(&folder), SystemTime::now());
        return ExitCode::SUCCESS;
    }
    let _ = logging::init(&data_dir(), "capture");
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            log!("stopped: {e}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> io::Result<()> {
    let mut main = connect(&pipe_name(), Duration::from_secs(5))?;
    main.ask(&Request::Hello {
        role: Role::Capture,
        pid: std::process::id(),
    })?;
    let (mut cfg, profiles) = match main.ask(&Request::GetConfig)? {
        Response::Config { config, .. } => (config.capture.checked(), config.sound.profiles.games),
        r => return Err(io::Error::other(format!("no settings: {r:?}"))),
    };
    // SAFETY: process wide setup, done once before anything else.
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
    }
    log!(
        "watching for games, {} profiles, {} added, {} ignored, desktop: {}",
        profiles.len(),
        cfg.extra_games.len(),
        cfg.ignored_games.len(),
        cfg.desktop
    );
    loop {
        match main.ask(&Request::Poll)? {
            Response::Stop => return Ok(()),
            Response::Rules { auto, review } => (cfg.auto, cfg.review) = (auto, review),
            _ => {}
        }
        match game::select(&cfg, &profiles) {
            game::Selection::Game(g) => return record(&mut main, &cfg, &profiles, Some(g)),
            game::Selection::Desktop | game::Selection::Continuous => return record(&mut main, &cfg, &profiles, None),
            game::Selection::Wait => {}
        }
        std::thread::sleep(Duration::from_millis(500));
    }
}

/// The program that is being played. A test run can say that its own window is a game, so that none has to run.
fn played(exe: &str) -> String {
    let test = !rustysteel_common::instance().is_empty();
    std::env::var("RUSTYSTEEL_PLAYS").ok().filter(|_| test).unwrap_or_else(|| exe.into())
}

/// Records a game or the screen until the selected source changes.
fn record(main: &mut Conn, cfg: &Capture, profiles: &[Profile], game: Option<game::Game>) -> io::Result<()> {
    let continuous = cfg.games && cfg.desktop && game.is_none();
    let name = game
        .as_ref()
        .map_or(if continuous { "Screen" } else { "Desktop" }, |g| &g.name)
        .to_string();
    log!("recording {name}, pid {}", game.as_ref().map_or(0, |g| g.pid));
    // SAFETY: called once, before any other Media Foundation call.
    unsafe { MFStartup(MF_VERSION, MFSTARTUP_FULL)? };
    let stop = Arc::new(AtomicBool::new(false));
    // The readers of the sound have their own, because the last sound of a game comes after its last picture.
    let readers = Arc::new(audio::Control::default());
    let keep = cfg.clip_seconds as i64 * clock::SECOND;
    let title = game.as_ref().and_then(|g| Title::of(&played(&g.exe)));
    // Both can change while this records. The game is watched anyway, because clips saved by key say what is in them too.
    let (mut auto, mut review) = (cfg.auto.clone(), cfg.review);
    // An automatic clip is written some time after its last picture, and can be longer than those saved by key.
    let longer = |auto: bool| {
        if auto && (title.is_some() || continuous) {
            events::WAIT + (events::LEAST - keep).max(0)
        } else {
            0
        }
    };
    let length = |auto: bool, extra: i64| keep + longer(auto) + extra * clock::SECOND;
    let new_ring = |extra, size| Arc::new(Mutex::new(Ring::new(length(cfg.auto.enabled, extra), size)));

    // Restore mute before starting the audio threads, including after a source change.
    if cfg.microphone {
        let Response::Microphone { off } = main.ask(&Request::Microphone { off: None })? else {
            return Err(io::Error::other("could not read clip microphone state"));
        };
        audio::MIC_OFF.store(off, Relaxed);
    }
    let mut sources = places::follow(cfg, game.as_ref().map(|g| g.pid), &stop);
    if cfg.microphone {
        sources.push(("Mic", audio::shared(audio::Source::Microphone(cfg.microphone_device.clone()))));
    }
    let mut sound = vec![];
    for (name, source) in sources {
        let ring = new_ring(SOUND_MORE, ring::SOUND);
        audio::start(name, source, ring.clone(), readers.clone());
        sound.push((name, ring));
    }

    let look_scope = continuous.then(|| Arc::new(Mutex::new(None)));
    let league_scope = Arc::new(AtomicU32::new(0));
    let mut look = None;
    let titles = if continuous {
        vec![Title::Valorant, Title::League]
    } else {
        title.into_iter().collect()
    };
    let mut watching = Vec::new();
    for title in titles {
        let (tell, happened) = mpsc::channel();
        match title {
            Title::Valorant => {
                let (to, looks) = mpsc::sync_channel(2);
                look = Some(to);
                named("look", move || eye::read(&looks, &tell));
            }
            Title::League => {
                let stop = stop.clone();
                let scope = league_scope.clone();
                named("events", move || {
                    if continuous {
                        league::watch_selected(&stop, &tell, Some(&scope));
                    } else {
                        league::watch(&stop, &tell);
                    }
                });
            }
        }
        watching.push(Watching {
            title,
            last_game: None,
            happened,
            director: Director::new(title, keep),
            recent: Recent::new(title, keep + longer(true) + LATE),
        });
    }

    let picture = new_ring(PICTURE_MORE, ring::PICTURE);
    let beat = Arc::new(AtomicU32::new(0));
    let (ready, got_type) = mpsc::channel();
    let target = match &game {
        Some(g) => source::Target::Window(g.window),
        None => source::Target::Screen(game::screen(&cfg.screen)),
    };
    let excluded = Arc::new(AtomicBool::new(false));
    let job = video::Job {
        target,
        cfg: cfg.clone(),
        profiles: if cfg.desktop && !cfg.games { profiles.to_vec() } else { vec![] },
        ring: picture.clone(),
        stop: stop.clone(),
        beat: beat.clone(),
        ready,
        look,
        look_scope: look_scope.clone(),
        excluded: excluded.clone(),
    };
    let video = named("picture", move || {
        // SAFETY: COM for this thread.
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        video::record(&job)
    });

    // Another program may hold a key, and may let go of it later.
    let all_keys = || vec![(SAVE, cfg.save_hotkey.clone()), (MIC, cfg.mic_hotkey.clone())];
    let mut keys_left = all_keys();
    register(&mut keys_left);
    // A message on the screen takes the place of the one before, so that of the start gives way to warnings.
    let mut save_key = save_key::SaveKey::new(&cfg.save_hotkey);
    let mut keys_free = false;
    save_key.registered(!keys_left.iter().any(|(id, _)| *id == SAVE));
    let mut warned = !keys_left.is_empty();
    // Told by the first tick, because a pipe that fails from here on must not skip the cleanup.
    let mut warnings = vec![];
    for (id, text) in &keys_left {
        log!("hotkey {text} is taken");
        warnings.push(Request::TellLocalized {
            title: Message::new("native.capture.hotkey", "{key} is taken", &[("key", text)]),
            detail: match *id {
                SAVE => Message::new("native.capture.clip_hotkey", "Another program holds the key that saves a clip", &[]),
                _ => Message::new("native.capture.mic_hotkey", "Another program holds the key of the microphone", &[]),
            },
        });
    }
    let folder = clip_folder(cfg);
    let old = folder.clone();
    // Recover only earlier partial files; a new recording can start while
    // this worker looks at the folder, so never recover one made after here.
    let before = SystemTime::now();
    named("tidy", move || {
        unfinished::tidy(&old);
        recover_manual(&old, before);
    });
    if let Some(free) = disk::free(&folder).filter(|f| *f < disk::LOW) {
        warned = true;
        warnings.push(Request::TellLocalized {
            title: Message::new("native.capture.disk_full", "The disk is nearly full", &[]),
            detail: Message::new(
                "native.capture.disk_free",
                "{gb} GB left for clips",
                &[("gb", &format!("{:.1}", free as f64 / 1e9))],
            ),
        });
    }

    let mut picture_type: Option<Arc<media::Type>> = None;
    let mut manual = None::<ManualStream>;
    let mut saves: Vec<Save> = vec![];
    let mut clipped: Vec<String> = vec![];
    let mut looked = Instant::now();
    let mut other = 0;
    let (mut last_beat, mut silent) = (0, 0);
    let mut ending = Ending::new(stop.clone(), readers.clone());
    let mut focus_loss = None;
    // Identity and events follow foreground game; the screen encoder/rings do not.
    let mut screen_game: Option<game::Game> = None;
    let mut screen_session = None;
    let mut session = 0u32;
    let mut seen_games = Vec::<(u32, source::Target)>::new();
    let mut announced = 0;
    let mut foreground_excluded = false;
    let mut reported_source = false;
    let mut source_dirty = true;
    let mut known_mic_available = None;
    // One turn of the control loop, and whether it was the last. Every error comes out here and goes on with the cleanup below, so
    // that clips and a manual recording that are being written are waited for.
    let mut tick = || -> io::Result<bool> {
        for warning in warnings.drain(..) {
            main.ask(&warning)?;
        }
        let window = game.as_ref().or(screen_game.as_ref()).filter(|_| !ending.began()).map(|g| g.window);
        let keys = wait_for_keys(if ending.began() { TICK / 10 } else { TICK }, &mut save_key, window);
        let mut plans: Vec<Option<Plan>> = vec![];
        // Asked before the keys count, so that none that was pressed too late changes anything. Once stopped there is nothing more
        // to ask: what the main process wants next is meant for the recorder that follows.
        let command = if ending.stopped { Response::Ok } else { main.ask(&Request::Poll)? };
        match command {
            Response::Stop => {
                // Privacy/disable takes effect before waiting for the disk.
                ending.stop(Instant::now());
                if let Some(stream) = &mut manual {
                    stream.stop(Some("Screen recording interrupted by a capture or session change"));
                }
                release();
                save_key.registered(false);
            }
            Response::ScreenRecording {
                generation, active: true, ..
            } => {
                if manual.is_none() {
                    let accepted = main.ask(&Request::ScreenRecordingStarted { generation })?;
                    let possible = continuous && game.is_none() && !ending.began();
                    if let (Response::Ok, Some(kind), true) = (accepted, picture_type.as_ref(), possible) {
                        let tracks = Tracks {
                            kind: kind.clone(),
                            picture: picture.clone(),
                            sound: sound.clone(),
                            desktop: true,
                        };
                        manual = Some(ManualStream::start(generation, tracks, folder.clone(), cfg.fps));
                    } else {
                        main.ask(&Request::ScreenRecordingFinished {
                            generation,
                            result: ScreenRecordingResult {
                                result: Err("Screen recording stopped before the screen was ready".into()),
                                interrupted: None,
                            },
                        })?;
                    }
                }
            }
            Response::ScreenRecording {
                generation,
                active: false,
                keep_capture,
            } => {
                if let Some(stream) = manual.as_mut().filter(|s| s.generation == generation) {
                    stream.stop(None);
                    // Saving the index is not permission to keep capturing
                    // the desktop. Keep the encoder only if the automatic
                    // or temporary replay source would be the same without us.
                    if !keep_capture {
                        ending.switch(Instant::now());
                    }
                }
            }
            Response::SaveClip => plans.push(None),
            Response::Microphone { off } => audio::MIC_OFF.store(off, Relaxed),
            Response::Rules { auto: a, review: r } => {
                log!("auto-clipping is {}", if a.enabled { "on" } else { "off" });
                (auto, review) = (a, r);
                let keep = |ring: &Mutex<Ring>, extra| lock(ring).keep(length(auto.enabled, extra));
                keep(&picture, PICTURE_MORE);
                sound.iter().for_each(|(_, ring)| keep(ring, SOUND_MORE));
            }
            Response::Keys { free } => {
                release();
                keys_free = free;
                keys_left = if free { vec![] } else { all_keys() };
                register(&mut keys_left);
                save_key.registered(!keys_free && !keys_left.iter().any(|(id, _)| *id == SAVE));
            }
            _ => {}
        }
        if keys.contains(&SAVE) {
            if ending.stopped {
                refuse(main, "the recording has been stopped", None)?;
            } else {
                plans.push(None);
            }
        }
        if keys.contains(&MIC) && cfg.microphone && !ending.stopped && !ending.switching {
            let Response::Microphone { off } = main.ask(&Request::ToggleMicrophone)? else {
                return Err(io::Error::other("could not toggle clip microphone state"));
            };
            audio::MIC_OFF.store(off, Relaxed);
            main.ask(&Request::TellLocalized {
                title: if off {
                    Message::new("native.capture.mic_off", "Clip microphone muted", &[])
                } else {
                    Message::new("native.capture.mic_on", "Clip microphone unmuted", &[])
                },
                detail: if off {
                    Message::new(
                        "native.capture.mic_off_detail",
                        "Mute applies on the next audio update; earlier buffered audio is kept.",
                        &[],
                    )
                } else {
                    Message::new("native.capture.mic_on_detail", "Microphone audio resumes on the next audio update.", &[])
                },
            })?;
        }
        // Keep video readiness independent from the clip microphone. Only
        // send an update if the existing microphone reader's availability changed.
        let mic_available = if cfg.microphone && !ending.stopped {
            audio::mic_available()
        } else {
            None
        };
        if let Some(available) = mic_available.filter(|a| Some(*a) != known_mic_available) {
            let response = main.ask(&Request::ClipMicrophoneAvailability { available })?;
            // A retiring child cannot publish stale availability. Retry on
            // the existing control loop if the new process is not registered yet.
            if response != Response::Old {
                known_mic_available = Some(available);
            }
        }
        if picture_type.is_none() && !ending.stopped {
            picture_type = got_type.try_recv().ok().map(Arc::new);
            if let (Some(_), Some(g), false) = (&picture_type, &game, warned) {
                main.ask(&Request::Started {
                    game: name.clone(),
                    pid: g.pid,
                })?;
            }
        }
        if continuous && !ending.switching && !ending.stopped {
            if let source::Target::Screen(monitor) = target {
                let (blocked, next) = game::screen_focus(cfg, profiles, monitor);
                foreground_excluded = blocked;
                let identity = |g: &game::Game| (g.pid, g.window);
                if next.as_ref().map(identity) != screen_game.as_ref().map(identity) {
                    source_dirty = true;
                    if let Some(g) = &next {
                        if !seen_games.iter().any(|(pid, _)| *pid == g.pid) {
                            seen_games.push((g.pid, source::Target::Window(g.window)));
                        }
                    }
                }
                screen_game = next;
                // Valorant's HUD must fill the selected monitor; League uses the
                // local game API and need only be visibly playing on that monitor.
                let scope = screen_game.as_ref().and_then(|g| {
                    let title = Title::of(&played(&g.exe))?;
                    eligible_screen_title(Some(title), true, title == Title::Valorant && game::fills_screen(g, monitor))
                        .map(|t| (g.pid, g.window.0 as isize, t))
                });
                if scope != screen_session {
                    session = session.wrapping_add(1).max(1);
                    screen_session = scope;
                    if let Some(look_scope) = &look_scope {
                        *look_scope.lock().unwrap_or_else(|e| e.into_inner()) = scope
                            .filter(|(_, _, title)| *title == Title::Valorant)
                            .map(|(_, window, _)| (window, session));
                    }
                    league_scope.store(
                        if scope.is_some_and(|(_, _, title)| title == Title::League) {
                            session
                        } else {
                            0
                        },
                        Relaxed,
                    );
                }
                if let Some(g) = screen_game.as_ref().filter(|g| picture_type.is_some() && !warned && g.pid != announced) {
                    announced = g.pid;
                    main.ask(&Request::Started {
                        game: g.name.clone(),
                        pid: g.pid,
                    })?;
                }
            }
        }
        // Counted and not timed, because the PC may have been asleep.
        let now = beat.load(Relaxed);
        silent = if now == last_beat { silent + 1 } else { 0 };
        last_beat = now;
        let stuck = silent >= STUCK || silent >= STUCK_ALONE && target.gone();
        let finished = video.is_finished();
        if !ending.began() && (stuck || finished) {
            if !finished {
                log!("the recording is stuck");
            }
            if may_drain(finished && !stuck, game.is_some(), excluded.load(Relaxed)) {
                // The thread of the picture has ended, so this is the last one.
                let last = lock(&picture).end();
                ending.drain(Instant::now(), clock::now(), last);
            } else {
                ending.begin(Instant::now());
            }
        }
        // A screen capture must not keep recording a game after it takes focus
        // when only desktop recording is selected, or keep accepting saves for
        // the previous source after Alt+Tab. Already queued saves can finish.
        if cfg.desktop && !ending.switching && !ending.stopped {
            if excluded.load(Relaxed)
                || if continuous {
                    foreground_excluded
                } else {
                    game::source_changed(cfg, game.as_ref(), profiles)
                }
            {
                if focus_has_settled(&mut focus_loss, Instant::now(), game.is_some(), true) {
                    log!("recording source changed with the foreground");
                    ending.switch(Instant::now());
                }
            } else {
                focus_has_settled(&mut focus_loss, Instant::now(), game.is_some(), false);
            }
        }
        if let Some(stream) = &mut manual {
            if ending.began() || excluded.load(Relaxed) {
                stream.stop(Some("Screen recording interrupted because its source ended"));
            }
            stream.report_progress(main)?;
        }
        if let Some(stream) = manual.take() {
            if stream.finished() {
                main.ask(&stream.outcome())?;
            } else {
                manual = Some(stream);
            }
        }
        if ending.began() && reported_source {
            main.ask(&Request::Recording { game: None })?;
            reported_source = false;
        }
        if source_dirty && picture_type.is_some() && !ending.began() && focus_loss.is_none() && !excluded.load(Relaxed) {
            let status = screen_game.as_ref().map_or_else(|| name.clone(), |g| format!("Screen ({})", g.name));
            main.ask(&Request::Recording { game: Some(status) })?;
            reported_source = true;
            source_dirty = false;
        }
        if (ending.switching || focus_loss.is_some()) && !plans.is_empty() {
            plans.clear();
            refuse(main, "the recording source is changing; wait for the new recording", None)?;
        }
        for watch in &mut watching {
            plans.extend(watch.hear(&auto, ending.stopped || ending.switching).into_iter().map(Some));
            if continuous {
                // Never join a new game process to an earlier game's open auto plan.
                if let Some((pid, _, _)) = screen_session.filter(|(_, _, title)| *title == watch.title) {
                    if watch.last_game.replace(pid).is_some_and(|old| old != pid) {
                        plans.extend(watch.director.ready(i64::MAX).map(Some));
                        watch.director = Director::new(watch.title, keep);
                    }
                }
            }
            // The end closes a plan that is open. After a stop none is opened any more, so that happens once.
            plans.extend(watch.director.ready(if ending.began() { i64::MAX } else { clock::now() }).map(Some));
        }
        // Before the new ones, which may need their place
        while let Some(i) = saves.iter().position(|s| s.thread.is_finished()) {
            main.ask(&saved(saves.swap_remove(i), &watching))?;
        }
        for plan in plans {
            let title = plan.as_ref().map(|p| p.title.clone());
            let kind = match place_to_save(picture_type.as_ref(), saves.len()) {
                Ok(kind) => kind.clone(),
                Err(why) => {
                    refuse(main, why, title)?;
                    continue;
                }
            };
            let tracks = Tracks {
                kind,
                picture: picture.clone(),
                sound: sound.clone(),
                desktop: game.is_none(),
            };
            let (folder, name) = (folder.clone(), name.clone());
            clipped.extend(title.clone());
            let span = plan.map(|p| (p.start, p.end));
            let thread = named("save", move || save_clip(&tracks, keep, span, &folder, &name));
            saves.push(Save { thread, title });
        }
        if ending.began() {
            return Ok(ending.over(Instant::now(), !saves.is_empty() || manual.is_some()));
        }
        if looked.elapsed() > Duration::from_secs(1) {
            looked = Instant::now();
            register(&mut keys_left);
            save_key.registered(!keys_free && !keys_left.iter().any(|(id, _)| *id == SAVE));
            // Closing an actual game can still offer its clips for review; only
            // Alt+Tab leaves its window alive and the screen buffer running.
            let mut i = 0;
            while i < seen_games.len() {
                if seen_games[i].1.gone() {
                    let (pid, _) = seen_games.swap_remove(i);
                    main.ask(&Request::GameOver { pid })?;
                } else {
                    i += 1;
                }
            }
            // Game-only recording retains the existing settled background-game behaviour.
            if let Some(g) = game.as_ref().filter(|_| !cfg.desktop) {
                let another = game::in_front(cfg, profiles).filter(|o| o.pid != g.pid);
                other = if another.is_some() { other + 1 } else { 0 };
                if let Some(o) = another.filter(|_| other >= SETTLED && saves.is_empty()) {
                    log!("{} is played now", o.name);
                    // What has just happened still gets its clip, but this is another source, so no sound is waited for.
                    ending.begin(Instant::now());
                }
            }
        }
        Ok(false)
    };
    let ended = loop {
        match tick() {
            Ok(false) => {}
            Ok(true) => break Ok(()),
            Err(e) => break Err(e),
        }
    };
    let gone = target.gone();
    stop.store(true, Relaxed);
    readers.stop();
    // Everything that is being written is waited for, whether or not somebody is there to hear of it.
    let mut link = Link::after(&ended);
    if let Some(mut stream) = manual {
        stream.stop(Some("Screen recording interrupted because the recorder ended"));
        let outcome = stream.outcome();
        link.tell(|| main.ask(&outcome));
    }
    for s in saves {
        let outcome = saved(s, &watching);
        link.tell(|| main.ask(&outcome));
    }
    if !clipped.is_empty() && !review {
        let summary = Request::TellLocalized {
            title: match clipped.len() {
                1 => Message::new("native.capture.moment_one", "1 moment clipped", &[]),
                n => Message::new("native.capture.moment_many", "{n} moments clipped", &[("n", &n.to_string())]),
            },
            detail: Message::new("", &clipped.join(", "), &[]),
        };
        link.tell(|| main.ask(&summary));
    }
    // Not for ever: a call into a driver or a service may never come back. This process ends soon, and they with it.
    let until = Instant::now() + PARTING;
    while Instant::now() < until && !video.is_finished() {
        std::thread::sleep(Duration::from_millis(5));
    }
    let mut hangs = true;
    let result = if video.is_finished() {
        match video.join() {
            Ok(Ok(closed)) => {
                hangs = closed.recv_timeout(until.saturating_duration_since(Instant::now())).is_err();
                Ok(())
            }
            Ok(Err(e)) => Err(e),
            Err(_) => Err(windows::Win32::Foundation::E_UNEXPECTED.into()),
        }
    } else if gone {
        Ok(()) // everything is saved, and there is nothing left to record
    } else {
        Err(windows::Win32::Foundation::E_ABORT.into())
    };
    link.tell(|| main.ask(&Request::Recording { game: None }));
    if let Some(g) = game.filter(|_| gone) {
        link.tell(|| main.ask(&Request::GameOver { pid: g.pid }));
    }
    let result = ended.and(result.map_err(Into::into));
    if hangs {
        log!("Windows still holds on to the capture, so this process is cut off: {result:?}");
        // SAFETY: nothing is left to write. An orderly end could wait for a thread that never comes back.
        let _ = unsafe { TerminateProcess(GetCurrentProcess(), result.is_err() as u32) };
    }
    result
}

/// Whether the last sound may still be read: only for a game whose recording has ended by itself. A screen, a program that must
/// not be recorded and a recording that hangs end at once.
fn may_drain(finished: bool, game: bool, excluded: bool) -> bool {
    finished && game && !excluded
}

/// How a recording ends. Nothing takes that back, and from its first moment on neither picture nor sound is recorded any more,
/// except for the sound of a drain, which is from before the end of the last picture. What is in memory already can still be saved.
struct Ending {
    /// The flag that the thread of the picture and those that look for events and places look at
    producers: Arc<AtomicBool>,
    readers: Arc<audio::Control>,
    since: Option<Instant>,
    /// The main process has said so. No key and no answer starts anything new.
    stopped: bool,
    /// Another source comes next, so nobody waits for a late key.
    switching: bool,
}

impl Ending {
    fn new(producers: Arc<AtomicBool>, readers: Arc<audio::Control>) -> Self {
        Self {
            producers,
            readers,
            since: None,
            stopped: false,
            switching: false,
        }
    }

    /// For picture and sound at once. It also ends a drain.
    fn begin(&mut self, now: Instant) {
        self.producers.store(true, Relaxed);
        self.readers.stop();
        self.since.get_or_insert(now);
    }

    /// By itself, as when the game was closed. The sound up to the end of the `last` picture may still come. `at` is `now` on the
    /// clock of the packets.
    fn drain(&mut self, now: Instant, at: i64, last: Option<i64>) {
        let Some(last) = last.filter(|_| !self.began()) else {
            return self.begin(now);
        };
        self.producers.store(true, Relaxed);
        self.readers.drain(last, at);
        self.since = Some(now);
    }

    fn stop(&mut self, now: Instant) {
        self.stopped = true;
        self.begin(now);
    }

    fn switch(&mut self, now: Instant) {
        self.switching = true;
        self.begin(now);
    }

    fn began(&self) -> bool {
        self.since.is_some()
    }

    /// Whether the control loop can end. `writing` is a clip or a manual recording that is not finished.
    fn over(&self, now: Instant, writing: bool) -> bool {
        let waited = |since| self.stopped || self.switching || now.saturating_duration_since(since) > LINGER;
        !writing && self.since.is_some_and(waited)
    }
}

/// The pipe while this process ends. After the first failure nothing more is sent.
struct Link {
    up: bool,
}

impl Link {
    /// Errors of our own, such as for an answer that makes no sense, are of the kind `Other`. All else is a pipe that failed.
    fn after(ended: &io::Result<()>) -> Self {
        Self {
            up: ended.as_ref().err().is_none_or(|e| e.kind() == io::ErrorKind::Other),
        }
    }

    fn tell(&mut self, ask: impl FnOnce() -> io::Result<Response>) {
        if self.up {
            if let Err(e) = ask() {
                log!("the main process cannot be told any more: {e}");
                self.up = false;
            }
        }
    }
}

/// What the clip is encoded as, or why none can be written now. Nothing waits in line, because it would hold on to its packets.
fn place_to_save<T>(kind: Option<&T>, running: usize) -> Result<&T, &'static str> {
    let kind = kind.ok_or("the recording has only just started")?;
    if running >= SAVES {
        return Err("other clips are still being saved; try again in a moment");
    }
    Ok(kind)
}

fn eligible_screen_title(title: Option<Title>, on_screen: bool, fills_screen: bool) -> Option<Title> {
    title.filter(|t| on_screen && (*t == Title::League || fills_screen))
}

fn focus_has_settled(loss: &mut Option<Instant>, now: Instant, recording_game: bool, changed: bool) -> bool {
    if !changed {
        *loss = None;
        return false;
    }
    let since = *loss.get_or_insert(now);
    !recording_game || now.saturating_duration_since(since) >= FOCUS_SETTLE
}

/// Takes the hotkeys that are free, and leaves the others in the list.
fn register(keys: &mut Vec<(usize, String)>) {
    keys.retain(|(id, text)| match hotkey::parse(text) {
        // SAFETY: registers for this thread, which reads the messages.
        Some((mods, key)) => unsafe { RegisterHotKey(None, *id as i32, mods, key) }.is_err(),
        None => {
            if !text.is_empty() {
                log!("cannot read the hotkey {text:?}");
            }
            false
        }
    });
}

/// Lets go of the hotkeys, so that the window can hear them.
fn release() {
    for id in [SAVE, MIC] {
        // SAFETY: it only fails when this thread does not have the key.
        let _ = unsafe { UnregisterHotKey(None, id as i32) };
    }
}

/// A single on-demand writer. Its input is the existing encoder's ring,
/// never a second display capture or encoder. On an early IPC error Drop
/// still asks it to finish; a hard termination leaves the last checkpoint.
struct ManualStream {
    generation: u64,
    stop_at: Arc<AtomicI64>,
    progress: Arc<AtomicU32>,
    sent: u32,
    thread: Option<std::thread::JoinHandle<Result<manual::Outcome, String>>>,
    interrupted: Option<String>,
}
impl ManualStream {
    fn start(generation: u64, tracks: Tracks, folder: PathBuf, fps: u32) -> Self {
        let start = clock::now();
        let stop_at = Arc::new(AtomicI64::new(i64::MAX));
        let progress = Arc::new(AtomicU32::new(0));
        let (end, done) = (stop_at.clone(), progress.clone());
        let thread = named("screen recording writer", move || {
            // SAFETY: this thread is only the disk writer; the game goes first.
            unsafe {
                let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
            }
            manual::run(tracks, folder, start, end, done, fps)
        });
        Self {
            generation,
            stop_at,
            progress,
            sent: 0,
            thread: Some(thread),
            interrupted: None,
        }
    }
    fn stop(&mut self, reason: Option<&str>) {
        // A normal Stop remains a normal Stop even if the replay source
        // changes while the writer is finishing.
        if self.stop_at.swap(self.stop_at.load(Relaxed).min(clock::now()), Relaxed) == i64::MAX {
            self.interrupted = reason.map(str::to_owned);
        }
    }
    fn report_progress(&mut self, main: &mut Conn) -> io::Result<()> {
        let progress = self.progress.load(Relaxed);
        if progress != 0 && progress != self.sent {
            main.ask(&Request::ScreenRecordingProgress {
                generation: self.generation,
                seconds: progress - 1,
            })?;
            self.sent = progress;
        }
        Ok(())
    }
    fn finished(&self) -> bool {
        self.thread.as_ref().is_some_and(|t| t.is_finished())
    }
    /// Waits for the writer, and makes the message about it.
    fn outcome(mut self) -> Request {
        let result = self
            .thread
            .take()
            .expect("one writer")
            .join()
            .unwrap_or_else(|_| Err("Screen recording writer failed".into()));
        let result = match result {
            Ok(outcome) => {
                log!("screen recording: {} seconds saved", outcome.seconds);
                ScreenRecordingResult {
                    result: Ok(outcome.path),
                    interrupted: outcome.interrupted.or_else(|| self.interrupted.take()),
                }
            }
            Err(message) => {
                log!("screen recording: {message}");
                ScreenRecordingResult {
                    result: Err(message),
                    interrupted: self.interrupted.take(),
                }
            }
        };
        Request::ScreenRecordingFinished {
            generation: self.generation,
            result,
        }
    }
}
impl Drop for ManualStream {
    fn drop(&mut self) {
        if let Some(thread) = self.thread.take() {
            self.stop(Some("Screen recording interrupted because its control connection ended"));
            if let Ok(result) = thread.join() {
                log!("screen recording on shutdown: {result:?}");
            }
        }
    }
}

/// Move without replacing an existing file, even if another process raced our
/// name reservation. The .part suffix is invisible in the library until here.
fn publish_recording(part: &Path, path: &Path) -> io::Result<()> {
    use windows::{
        core::HSTRING,
        Win32::Storage::FileSystem::{MoveFileExW, MOVEFILE_WRITE_THROUGH},
    };
    // SAFETY: both strings are owned, NUL-terminated names on the same disk.
    unsafe { MoveFileExW(&HSTRING::from(part), &HSTRING::from(path), MOVEFILE_WRITE_THROUGH) }.map_err(Into::into)
}

fn recover_manual(folder: &Path, before: SystemTime) {
    use rustysteel_media::mp4;
    let since = Instant::now();
    let mut examined = 0;
    for file in std::fs::read_dir(folder).into_iter().flatten().flatten().take(10_000) {
        if examined >= 32 || since.elapsed() > Duration::from_secs(10) {
            break;
        }
        let name = file.file_name();
        let Some(base) = name.to_str().and_then(manual_partial_base) else {
            continue;
        };
        if !file.file_type().is_ok_and(|kind| kind.is_file()) || !file.metadata().and_then(|m| m.modified()).is_ok_and(|modified| modified < before) {
            continue;
        }
        examined += 1;
        let path = folder.join(format!("{base} (Recovered).mp4"));
        if path.exists() || folder.join(format!("{base}.mp4")).exists() {
            continue;
        }
        let part = file.path();
        let recover = || -> io::Result<()> {
            mp4::recover_checkpoint(&part)?;
            publish_recording(&part, &path)
        };
        // Preserve an unreadable manual partial instead of silently deleting
        // footage. Its file name makes its incomplete state unambiguous.
        log!("recovery of {}: {:?}", part.display(), recover());
    }
}

/// A clip that is being written, and why when it was not asked for
struct Save {
    thread: std::thread::JoinHandle<Result<Saved, String>>,
    title: Option<String>,
}

/// Path, start and end, and the witness of a finalized automatic recording.
type Saved = (String, i64, i64, Option<AutoFile>);

/// Only now, and not when the clip was asked for, because what happens is read a moment after its picture.
struct Watching {
    title: Title,
    last_game: Option<u32>,
    happened: mpsc::Receiver<events::Event>,
    director: Director,
    recent: Recent,
}

impl Watching {
    /// Takes in what has happened, and gives the clips that are ready because of it. After a stop it only says what is in the clips
    /// that are being written, and neither starts a plan nor changes one.
    fn hear(&mut self, auto: &AutoClip, stopped: bool) -> Vec<Plan> {
        let mut plans = vec![];
        for e in self.happened.try_iter() {
            if !stopped {
                plans.extend(self.director.add(&e, auto));
            }
            self.recent.add(e);
        }
        plans
    }
}

/// Waits for a clip, and makes the message about it.
fn saved(save: Save, watching: &[Watching]) -> Request {
    let result = save.thread.join().unwrap_or_else(|_| Err("the save crashed, see the log".into()));
    let mut marks = match &result {
        Ok((_, start, end, _)) => watching.iter().flat_map(|w| w.recent.marks(*start, *end)).collect(),
        _ => vec![],
    };
    marks.sort_by(|a: &Mark, b| a.time.total_cmp(&b.time));
    let auto_file = result.as_ref().ok().and_then(|r| r.3.clone());
    report(result.map(|r| r.0), save.title, marks, auto_file)
}

fn report(result: Result<String, String>, title: Option<String>, marks: Vec<Mark>, auto_file: Option<AutoFile>) -> Request {
    log!("save: {result:?}, {title:?}, {} marks", marks.len());
    Request::ClipSaved {
        result,
        title,
        auto_file,
        marks,
    }
}

/// Says why a clip is not written.
fn refuse(main: &mut Conn, why: &str, title: Option<String>) -> io::Result<()> {
    main.ask(&report(Err(why.into()), title, vec![], None)).map(|_| ())
}

/// Waits for a hotkey, but no longer than this many milliseconds.
fn wait_for_keys(longest: u32, save: &mut save_key::SaveKey, game: Option<HWND>) -> Vec<usize> {
    let until = Instant::now() + Duration::from_millis(longest as u64);
    let mut m = MSG::default();
    let mut hit = vec![];
    loop {
        // SAFETY: reads this thread's own queue; no messages are sent to the game.
        unsafe {
            while PeekMessageW(&mut m, None, 0, 0, PM_REMOVE).as_bool() {
                if m.message == WM_HOTKEY && (m.wParam.0 != SAVE || save.message(m.time)) {
                    hit.push(m.wParam.0);
                }
            }
        }
        let checking = save.focused(game);
        if checking && save.sample() {
            hit.push(SAVE);
        }
        let remaining = until.saturating_duration_since(Instant::now());
        if !hit.is_empty() || remaining.is_zero() {
            return hit;
        }
        // Only a focused recording game needs short waits. Keep the existing
        // 200 ms IPC/recording tick: this loop does not increase that cadence.
        let ms = remaining.as_millis().max(1) as u32;
        let ms = if checking { ms.min(save_key::CHECK_MS) } else { ms };
        // SAFETY: waits for this thread's own message queue.
        unsafe { MsgWaitForMultipleObjects(None, false, ms, QS_ALLINPUT) };
    }
}

fn lock(r: &Mutex<Ring>) -> std::sync::MutexGuard<'_, Ring> {
    r.lock().unwrap_or_else(|e| e.into_inner())
}

/// Runs on its own thread. The rings are only locked while the packet list is copied. Without a `span` it is the last `keep`.
fn save_clip(tracks: &Tracks, keep: i64, span: Option<(i64, i64)>, folder: &Path, game: &str) -> Result<Saved, String> {
    let last = lock(&tracks.picture).end().ok_or("nothing recorded yet")?;
    let (start, end) = span.map_or((last - keep, last), |(a, b)| (a, b.min(last)));
    // Sound arrives after the picture. A drain that has begun before this is over by then.
    std::thread::sleep(audio::TAIL);
    let mut picture = lock(&tracks.picture).since(start);
    picture.retain(|p| p.time() < end);
    // The picture starts on a key frame, a little before the wanted time. The sound has to start there too.
    let start = picture.first().ok_or("nothing recorded yet")?.time();
    let around = audio::AROUND * audio::LENGTH;
    let sound: Vec<_> = tracks
        .sound
        .iter()
        .filter_map(|(name, ring)| {
            let mut blocks = lock(ring).since(start - around);
            blocks.retain(|p| p.time() < end + around);
            // Hardly anybody uses this channel, and an empty track would only be in the way. On the desktop it may have no source at all.
            if (*name == "Aux" || *name == "Media" && tracks.desktop) && blocks.iter().all(|p| p.data().is_empty()) {
                return None;
            }
            Some((*name, blocks))
        })
        .collect();
    let mut copies = vec![(tracks.kind.clone(), picture)];
    let mut names = vec![];
    for (name, blocks) in sound {
        // One after the other, because each encoder takes a lot of memory, and a clip can wait a moment.
        let t = named("sound", move || {
            // SAFETY: COM and the priority of this thread. The game goes first.
            unsafe {
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
                let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
            }
            audio::encode(&blocks)
        });
        // A clip without one of its sound tracks is better than no clip.
        match t.join() {
            Ok(Ok((ty, packets))) => {
                copies.push((Arc::new(ty), packets));
                names.push(name);
            }
            Ok(Err(e)) => log!("the track {name} is missing: {e}"),
            Err(_) => log!("the track {name} is missing"),
        }
    }
    std::fs::create_dir_all(folder).map_err(|e| format!("{}: {e}", folder.display()))?;
    let size: u64 = copies.iter().flat_map(|c| &c.1).map(|p: &Kept| p.data().len() as u64).sum();
    if disk::free(folder).is_some_and(|f| f < size + disk::RESERVE) {
        return Err("the disk is full".into());
    }
    let path = free_name(folder, game);
    // A half written clip never gets the final name.
    let part = path.with_extension("part.mp4");
    let seconds = media::write_mp4(&part, &copies, &names).map_err(|e| {
        let _ = std::fs::remove_file(&part);
        e.to_string()
    })?;
    // Obtain the identity of the finished automatic file while it still has our partial name, not from whatever might occupy
    // the final path later. A failed witness must never stop a successful save or authorize automatic deletion.
    let auto_file = span.and_then(|_| match AutoFile::of(&part) {
        Ok(witness) => Some(witness),
        Err(e) => {
            log!("automatic clip will be kept: {e}");
            None
        }
    });
    // Another program may still read it, as those that look for viruses do.
    let until = Instant::now() + Duration::from_secs(10);
    while let Err(e) = rustysteel_common::patiently(|| std::fs::rename(&part, &path)) {
        if Instant::now() > until {
            return Err(format!("the clip is still called {}: {e}", part.display()));
        }
    }
    // Publishing must preserve the witness. If the final name was changed in the meantime, report the successful save but
    // do not give automatic retention permission to recycle either file.
    let auto_file = auto_file.filter(|witness| match AutoFile::of(&path) {
        Ok(published) if &published == witness => true,
        _ => {
            log!("automatic clip will be kept: its published identity could not be confirmed");
            false
        }
    });
    log!("{seconds:.2} s written");
    Ok((path.display().to_string(), start, end, auto_file))
}

fn free_name(folder: &Path, game: &str) -> PathBuf {
    // SAFETY: no preconditions.
    let t = unsafe { GetLocalTime() };
    let game: String = game
        .chars()
        .map(|c| if r#"<>:"/\|?*"#.contains(c) || c.is_control() { '_' } else { c })
        .collect();
    let base = format!(
        "{game} {:04}-{:02}-{:02} {:02}-{:02}-{:02}",
        t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond
    );
    // Two clips can be written at the same time, and then neither file is there yet.
    static GIVEN: Mutex<Vec<PathBuf>> = Mutex::new(vec![]);
    let mut given = GIVEN.lock().unwrap_or_else(|e| e.into_inner());
    let taken =
        |p: &PathBuf| given.contains(p) || p.exists() || p.with_extension("part.mp4").exists() || p.with_extension("recording.part.mp4").exists();
    let path = std::iter::once(folder.join(format!("{base}.mp4")))
        .chain((2..).map(|n| folder.join(format!("{base} {n}.mp4"))))
        .find(|p| !taken(p))
        .expect("there is always another number");
    given.push(path.clone());
    path
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ending() -> (Ending, Arc<AtomicBool>) {
        let producers = Arc::new(AtomicBool::new(false));
        (Ending::new(producers.clone(), Arc::default()), producers)
    }

    #[test]
    fn only_a_game_that_ended_by_itself_is_drained() {
        assert!(may_drain(true, true, false));
        assert!(!may_drain(false, true, false), "the watchdog");
        assert!(!may_drain(true, false, false), "a screen");
        assert!(!may_drain(true, true, true), "a program that must not be recorded");
    }

    #[test]
    fn a_drain_ends_the_picture_at_once_and_a_hard_end_ends_the_drain() {
        let start = Instant::now();
        let (at, last) = (100 * clock::SECOND, 99 * clock::SECOND);
        let hard: [fn(&mut Ending, Instant); 3] = [Ending::begin, Ending::stop, Ending::switch];
        for end in hard {
            // On top of a drain
            let (mut e, producers) = ending();
            e.drain(start, at, Some(last));
            assert!(producers.load(Relaxed) && e.began() && !e.stopped && !e.switching);
            assert!(!e.readers.stopped());
            assert_eq!(e.readers.draining().map(|d| d.cutoff), Some(last));
            end(&mut e, start);
            assert!(e.readers.stopped() && e.since == Some(start));

            // Without one, and none comes after it.
            let (mut e, producers) = ending();
            end(&mut e, start);
            assert!(producers.load(Relaxed) && e.readers.stopped());
            e.drain(start, at, Some(last));
            assert!(e.readers.stopped() && e.readers.draining().is_none());
        }
        // Without a picture there is nothing that the sound could belong to.
        let (mut e, _) = ending();
        e.drain(start, at, None);
        assert!(e.began() && e.readers.stopped() && e.readers.draining().is_none());
    }

    #[test]
    fn a_drain_keeps_the_time_for_a_late_key_and_fits_into_it() {
        assert!(audio::TAIL < LINGER);
        let start = Instant::now();
        let (mut e, _) = ending();
        e.drain(start, clock::SECOND, Some(clock::SECOND));
        assert!(!e.over(start + LINGER, false));
        assert!(e.over(start + LINGER + Duration::from_millis(1), false));
        assert!(!e.over(start + LINGER * 9, true));
    }

    #[test]
    fn a_stop_ends_the_producers_at_once_and_is_never_taken_back() {
        let (mut e, producers) = ending();
        let start = Instant::now();
        assert!(!e.began() && !e.over(start + LINGER * 9, false) && !producers.load(Relaxed));
        e.stop(start);
        assert!(e.began() && e.stopped && producers.load(Relaxed));
        // Only what is being written is waited for.
        assert!(!e.over(start + LINGER * 9, true));
        assert!(e.over(start, false));
        e.begin(start + LINGER);
        assert!(e.stopped && e.since == Some(start));
    }

    #[test]
    fn a_game_that_ends_leaves_time_for_a_key_but_a_new_source_does_not() {
        let start = Instant::now();
        let (mut e, producers) = ending();
        e.begin(start);
        assert!(producers.load(Relaxed) && !e.stopped);
        assert!(!e.over(start + LINGER, false));
        assert!(e.over(start + LINGER + Duration::from_millis(1), false));
        // A stop in the meantime counts too.
        e.stop(start + LINGER / 2);
        assert!(e.over(start + LINGER / 2, false));

        let (mut e, producers) = ending();
        e.switch(start);
        assert!(producers.load(Relaxed) && !e.stopped);
        assert!(e.over(start, false) && !e.over(start, true));
    }

    #[test]
    fn after_a_stop_the_open_plan_comes_out_once_and_late_events_make_none() {
        let auto = AutoClip {
            enabled: true,
            rules: vec!["valorant_kill".into()],
            ..AutoClip::default()
        };
        let kill = |t: i64| events::Event::new(events::Kind::Kill, t * clock::SECOND);
        let (tell, happened) = mpsc::channel();
        let mut w = Watching {
            title: Title::Valorant,
            last_game: None,
            happened,
            director: Director::new(Title::Valorant, 60 * clock::SECOND),
            recent: Recent::new(Title::Valorant, 1000 * clock::SECOND),
        };
        tell.send(kill(100)).unwrap();
        assert!(w.hear(&auto, false).is_empty());
        tell.send(kill(103)).unwrap();
        assert!(w.hear(&auto, true).is_empty());
        assert_eq!(w.director.ready(i64::MAX).unwrap().end, 105 * clock::SECOND, "as it was before the stop");
        tell.send(kill(200)).unwrap();
        assert!(w.hear(&auto, true).is_empty());
        assert_eq!(w.director.ready(i64::MAX), None);
        // They are still marks in the clips.
        assert_eq!(w.recent.marks(0, 201 * clock::SECOND).len(), 3);
    }

    #[test]
    fn only_so_many_clips_are_written_at_once() {
        assert!(place_to_save(None::<&u8>, 0).unwrap_err().contains("just started"));
        for running in 0..SAVES {
            assert_eq!(place_to_save(Some(&7), running), Ok(&7));
        }
        assert!(place_to_save(Some(&7), SAVES).unwrap_err().contains("still being saved"));
    }

    #[test]
    fn nothing_is_sent_after_the_pipe_has_failed() {
        assert!(Link::after(&Ok(())).up);
        assert!(Link::after(&Err(io::Error::other("an answer that makes no sense"))).up);
        for kind in [io::ErrorKind::BrokenPipe, io::ErrorKind::InvalidData, io::ErrorKind::UnexpectedEof] {
            Link::after(&Err(kind.into())).tell(|| panic!("the pipe is gone"));
        }
        let mut asked = 0;
        let mut link = Link::after(&Ok(()));
        for answer in [Ok(Response::Ok), Err(io::ErrorKind::BrokenPipe.into()), Ok(Response::Ok)] {
            link.tell(|| {
                asked += 1;
                answer
            });
        }
        assert_eq!(asked, 2);
    }

    #[test]
    fn startup_recovery_only_publishes_old_owned_valid_checkpoints() {
        use rustysteel_media::mp4::{Kind, Mp4, NewTrack, Writer};
        let folder = std::env::temp_dir().join(format!("rustysteel-recover-{}-{}", std::process::id(), clock::now()));
        std::fs::create_dir(&folder).unwrap();
        let name = "Screen Recording 2026-12-31 01-02-03";
        let part = folder.join(format!("{name}.recording.part.mp4"));
        let final_path = folder.join(format!("{name} (Recovered).mp4"));
        let invalid = folder.join("Screen Recording 2026-12-31 01-02-04.recording.part.mp4");
        let other = folder.join("holiday.recording.part.mp4");
        std::fs::write(&invalid, b"broken").unwrap();
        std::fs::write(&other, b"untouched").unwrap();
        let mut w = Writer::create_new(
            &part,
            vec![NewTrack {
                kind: Kind::Picture,
                scale: 90_000,
                entry: {
                    let mut box_bytes = vec![0, 0, 0, 88, b't', b'e', b's', b't'];
                    box_bytes.resize(88, 0);
                    box_bytes
                },
                name: "Video".into(),
                size: (64, 64),
                skip: 0,
                length: None,
            }],
            100,
        )
        .unwrap();
        w.write(0, &[1, 2, 3], 9000, true).unwrap();
        w.checkpoint().unwrap();
        let after = SystemTime::now() + Duration::from_secs(1);
        recover_manual(&folder, after);
        assert!(part.exists(), "live writer must remain untouched");
        assert!(!final_path.exists());
        drop(w);
        recover_manual(&folder, after);
        assert!(!part.exists());
        assert_eq!(Mp4::open(&final_path).unwrap().picture().unwrap().packets.len(), 1);
        assert_eq!(std::fs::read(&invalid).unwrap(), b"broken");
        assert_eq!(std::fs::read(&other).unwrap(), b"untouched");
        for path in [final_path, invalid, other] {
            std::fs::remove_file(path).unwrap();
        }
        std::fs::remove_dir(folder).unwrap();
    }

    #[test]
    fn only_a_game_visible_on_the_recorded_screen_can_start_auto_clipping() {
        assert_eq!(eligible_screen_title(Some(Title::Valorant), true, true), Some(Title::Valorant));
        assert_eq!(eligible_screen_title(None, true, true), None);
        assert_eq!(eligible_screen_title(Some(Title::Valorant), true, false), None);
        assert_eq!(eligible_screen_title(Some(Title::League), true, false), Some(Title::League));
        assert_eq!(eligible_screen_title(Some(Title::League), false, true), None);
        assert_eq!(eligible_screen_title(Some(Title::Valorant), false, true), None);
    }

    #[test]
    fn transient_overlay_focus_does_not_restart_a_game_recording() {
        let mut loss = None;
        let start = Instant::now();
        let tick = Duration::from_millis(200);
        assert!(!focus_has_settled(&mut loss, start, true, true));
        assert!(!focus_has_settled(&mut loss, start + tick, true, false));
        assert!(loss.is_none());
        assert!(!focus_has_settled(&mut loss, start + tick * 2, true, true));
        assert!(!focus_has_settled(&mut loss, start + tick * 3, true, true));
        assert!(focus_has_settled(&mut loss, start + tick * 4, true, true));
        // A desktop recording must not keep going while a known game has focus.
        assert!(focus_has_settled(&mut None, start, false, true));
    }

    #[test]
    fn two_clips_of_the_same_second_get_two_names() {
        let folder = std::env::temp_dir().join("rustysteel-no-such-folder");
        let names: Vec<_> = (0..20).map(|_| free_name(&folder, "A:B")).collect();
        let mut one_of_each = names.clone();
        one_of_each.sort();
        one_of_each.dedup();
        assert_eq!(one_of_each.len(), names.len());
        assert!(names.iter().all(|n| n.file_name().unwrap().to_string_lossy().starts_with("A_B ")));
    }
}
