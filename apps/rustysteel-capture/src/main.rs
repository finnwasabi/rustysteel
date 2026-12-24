//! Capture process: waits for a game, keeps its last seconds in memory, and writes them out when asked.
//! It ends after each game and is started again by the main process, so nothing can pile up over days.
#![windows_subsystem = "windows"]
mod audio;
mod clock;
mod disk;
mod events;
mod eye;
mod game;
mod league;
mod media;
mod ring;
mod source;
mod valorant;
mod video;

use events::{Director, Plan, Recent, Title};
use ring::Ring;
pub use rustysteel_common::named;
use rustysteel_common::{
    clips::Mark,
    config::Capture,
    data_dir,
    games::Game as Profile,
    hotkey,
    ipc::{connect, pipe_name, Conn, Request, Response, Role},
    log, logging,
};
use std::{
    io,
    path::{Path, PathBuf},
    process::ExitCode,
    sync::{
        atomic::{AtomicBool, AtomicU32, Ordering::Relaxed},
        mpsc, Arc, Mutex,
    },
    time::{Duration, Instant},
};
use windows::Win32::{
    Media::MediaFoundation::{MFStartup, MFSTARTUP_FULL, MF_VERSION},
    System::{
        Com::{CoInitializeEx, CoTaskMemFree, COINIT_MULTITHREADED},
        SystemInformation::GetLocalTime,
        Threading::{GetCurrentProcess, GetCurrentThread, SetThreadPriority, TerminateProcess, THREAD_PRIORITY_BELOW_NORMAL},
    },
    UI::{
        HiDpi::{SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2},
        Input::KeyboardAndMouse::RegisterHotKey,
        Shell::{FOLDERID_Videos, SHGetKnownFolderPath, KF_FLAG_DEFAULT},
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
/// Whoever sees the game close and presses the hotkey then still gets a clip.
const LINGER: Duration = Duration::from_millis(500);
/// Longest time to write a clip, for as long as its events are kept
const LATE: i64 = 30 * clock::SECOND;
/// Longest wait for Windows to end what belongs to this process anyway
const PARTING: Duration = Duration::from_millis(300);

/// What a clip is made of. Sound is encoded when it is saved.
#[derive(Clone)]
struct Tracks {
    kind: Arc<media::Type>,
    picture: Arc<Mutex<Ring>>,
    /// With the names that they get in the file
    sound: Vec<(&'static str, Arc<Mutex<Ring>>)>,
}

fn main() -> ExitCode {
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
    let (mut cfg, profiles, heard) = match main.ask(&Request::GetConfig)? {
        Response::Config { config, .. } => {
            let heard = Heard {
                routes: config.sound.routes,
                enabled: config.sound.enabled,
            };
            (config.capture.checked(), config.sound.profiles.games, heard)
        }
        r => return Err(io::Error::other(format!("no settings: {r:?}"))),
    };
    // SAFETY: process wide setup, done once before anything else.
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
    }
    loop {
        match main.ask(&Request::Poll)? {
            Response::Stop => return Ok(()),
            Response::Rules { auto, review } => (cfg.auto, cfg.review) = (auto, review),
            _ => {}
        }
        if let Some(g) = game::find(&cfg, &profiles) {
            return record(&mut main, &cfg, &profiles, &heard, Some(g));
        }
        if cfg.desktop {
            return record(&mut main, &cfg, &profiles, &heard, None);
        }
        std::thread::sleep(Duration::from_millis(500));
    }
}

/// The program that is being played. A test run can say that its own window is a game, so that none has to run.
fn played(exe: &str) -> String {
    let test = !rustysteel_common::instance().is_empty();
    std::env::var("RUSTYSTEEL_PLAYS").ok().filter(|_| test).unwrap_or_else(|| exe.into())
}

/// How sound gets to the user, which decides what has to be recorded so that nothing is in a clip twice.
struct Heard {
    /// Channel by file name in small letters
    routes: std::collections::BTreeMap<String, u32>,
    /// All of it goes through RustySteel.
    enabled: bool,
}

const MEDIA: u32 = 4;
const AUX: u32 = 5;
/// Number, name and device of the channels
const CHANNELS: [(u32, &str, &str); 4] = [
    (1, "Game", "SteelSeries Sonar - Gaming"),
    (3, "Chat", "SteelSeries Sonar - Chat"),
    (MEDIA, "Media", "SteelSeries Sonar - Media"),
    (AUX, "Aux", "SteelSeries Sonar - Aux"),
];
const SONAR: &str = "SteelSeriesSonar.exe";

impl Heard {
    fn on(&self, exe: &str) -> Option<u32> {
        let file = exe.rsplit('\\').next().unwrap_or_default();
        self.routes.get(&file.to_lowercase()).copied()
    }

    /// The tracks of a clip beside the microphone. `game` is the number and the file of the program that is played.
    fn tracks(&self, cfg: &Capture, game: Option<(u32, &str)>, sonar: bool) -> Vec<(&'static str, audio::Source)> {
        let Some((pid, exe)) = game else {
            // The programs play into the channels, and the mixer plays that again. All of what is heard would have both.
            return if self.enabled || sonar {
                CHANNELS.map(|(_, name, device)| (name, audio::Source::Channel(device))).into()
            } else {
                vec![
                    ("Game", audio::Source::Rest(cfg.chat_apps.clone())),
                    ("Chat", audio::Source::Named(cfg.chat_apps.clone())),
                ]
            };
        };
        // A chat program on one of the other two channels is recorded there. A game is not, so then its channel is left out.
        let other = |exe: &str| self.on(exe).filter(|c| cfg.media && [MEDIA, AUX].contains(c));
        let chat = cfg.chat_apps.iter().filter(|c| other(c).is_none()).cloned().collect();
        let mut all = vec![("Game", audio::Source::Process(pid)), ("Chat", audio::Source::Named(chat))];
        if cfg.media {
            let free = CHANNELS[2..].iter().filter(|c| other(exe) != Some(c.0));
            all.extend(free.map(|(_, name, device)| (*name, audio::Source::Channel(device))));
        }
        all
    }
}

/// Records a game, or the screen until a game starts.
fn record(main: &mut Conn, cfg: &Capture, profiles: &[Profile], heard: &Heard, game: Option<game::Game>) -> io::Result<()> {
    let name = game.as_ref().map_or("Desktop", |g| &g.name).to_string();
    log!("recording {name}, pid {}", game.as_ref().map_or(0, |g| g.pid));
    // SAFETY: called once, before any other Media Foundation call.
    unsafe { MFStartup(MF_VERSION, MFSTARTUP_FULL)? };
    let stop = Arc::new(AtomicBool::new(false));
    let keep = cfg.clip_seconds as i64 * clock::SECOND;
    let title = game.as_ref().and_then(|g| Title::of(&played(&g.exe)));
    // Both can change while this records. The game is watched anyway, because clips saved by key say what is in them too.
    let (mut auto, mut review) = (cfg.auto.clone(), cfg.review);
    // An automatic clip is written some time after its last picture.
    let longer = if title.is_some() { events::WAIT } else { 0 };
    // Sound is kept longer: a clip starts up to one key frame interval early, and is copied a moment after the request.
    let new_ring = |extra: i64| Arc::new(Mutex::new(Ring::new(keep + longer + extra * clock::SECOND)));

    let sonar = rustysteel_common::processes::root(&[SONAR.into()]).is_some();
    let mut sources = heard.tracks(cfg, game.as_ref().map(|g| (g.pid, g.exe.as_str())), sonar);
    if cfg.microphone {
        sources.push(("Mic", audio::Source::Microphone));
    }
    let mut sound = vec![];
    for (name, source) in sources {
        let ring = new_ring(3);
        audio::start(name, source, ring.clone(), stop.clone());
        sound.push((name, ring));
    }

    let (tell, happened) = mpsc::channel();
    let mut look = None;
    match title {
        Some(Title::Valorant) => {
            let (to, looks) = mpsc::sync_channel(2);
            look = Some(to);
            named("look", move || eye::read(&looks, &tell));
        }
        Some(Title::League) => {
            let stop = stop.clone();
            named("events", move || league::watch(&stop, &tell));
        }
        None => {}
    }
    let mut watching = title.map(|t| (Director::new(t, keep), Recent::new(t, keep + longer + LATE)));

    let picture = new_ring(1);
    let beat = Arc::new(AtomicU32::new(0));
    let (ready, got_type) = mpsc::channel();
    let target = match &game {
        Some(g) => source::Target::Window(g.window),
        None => source::Target::Screen(game::screen(&cfg.screen)),
    };
    let job = video::Job {
        target,
        cfg: cfg.clone(),
        ring: picture.clone(),
        stop: stop.clone(),
        beat: beat.clone(),
        ready,
        look,
    };
    let video = named("picture", move || {
        // SAFETY: COM for this thread.
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        video::record(&job)
    });

    // Another program may hold a key, and may let go of it later.
    let mut keys_left = vec![(SAVE, cfg.save_hotkey.clone()), (MIC, cfg.mic_hotkey.clone())];
    register(&mut keys_left);
    // A message on the screen takes the place of the one before, so that of the start gives way to warnings.
    let mut warned = !keys_left.is_empty();
    main.ask(&Request::Recording { game: Some(name.clone()) })?;
    for (id, text) in &keys_left {
        log!("hotkey {text} is taken");
        main.ask(&Request::Tell {
            title: format!("{text} is taken"),
            detail: match *id {
                SAVE => "Another program holds the key that saves a clip",
                _ => "Another program holds the key of the microphone",
            }
            .into(),
        })?;
    }
    let folder = clip_folder(cfg);
    if let Some(free) = disk::free(&folder).filter(|f| *f < disk::LOW) {
        warned = true;
        main.ask(&Request::Tell {
            title: "The disk is nearly full".into(),
            detail: format!("{:.1} GB left for clips", free as f64 / 1e9),
        })?;
    }

    let mut picture_type = None;
    let mut saves: Vec<Save> = vec![];
    let mut clipped: Vec<String> = vec![];
    let mut looked = Instant::now();
    let mut other = 0;
    let (mut last_beat, mut silent) = (0, 0);
    let mut over: Option<Instant> = None;
    let ended = loop {
        let keys = wait_for_keys(if over.is_some() { TICK / 10 } else { TICK });
        let mut stopped = false;
        let mut plans: Vec<Option<Plan>> = vec![];
        if keys.contains(&SAVE) {
            plans.push(None);
        }
        if keys.contains(&MIC) && cfg.microphone {
            let off = !audio::MIC_OFF.fetch_xor(true, Relaxed);
            main.ask(&Request::Tell {
                title: if off { "Microphone not recorded" } else { "Microphone recorded" }.into(),
                detail: if off {
                    "Clips go on without your voice"
                } else {
                    "Your voice is in the clips again"
                }
                .into(),
            })?;
        }
        match main.ask(&Request::Poll) {
            Ok(Response::Stop) => stopped = true, // after what is still to be saved
            Ok(Response::SaveClip) => plans.push(None),
            Ok(Response::Rules { auto: a, review: r }) => {
                log!("auto-clipping is {}", if a.enabled { "on" } else { "off" });
                (auto, review) = (a, r);
            }
            Ok(_) => {}
            Err(e) => break Err(e),
        }
        if picture_type.is_none() {
            picture_type = got_type.try_recv().ok().map(Arc::new);
            if let (Some(_), Some(g), false) = (&picture_type, &game, warned) {
                main.ask(&Request::Started {
                    game: name.clone(),
                    pid: g.pid,
                })?;
            }
        }
        // Counted and not timed, because the PC may have been asleep.
        let now = beat.load(Relaxed);
        silent = if now == last_beat { silent + 1 } else { 0 };
        last_beat = now;
        let stuck = silent >= STUCK || silent >= STUCK_ALONE && target.gone();
        if over.is_none() && (stopped || stuck || video.is_finished()) {
            if stuck && !video.is_finished() {
                log!("the recording is stuck");
            }
            over = Some(Instant::now());
        }
        if let Some((d, recent)) = &mut watching {
            for e in happened.try_iter() {
                plans.extend(d.add(&e, &auto).map(Some));
                recent.add(e);
            }
            plans.extend(d.ready(if over.is_some() { i64::MAX } else { clock::now() }).map(Some));
        }
        for plan in plans {
            match &picture_type {
                Some(ty) => {
                    let tracks = Tracks {
                        kind: ty.clone(),
                        picture: picture.clone(),
                        sound: sound.clone(),
                    };
                    let (folder, name) = (folder.clone(), name.clone());
                    let title = plan.as_ref().map(|p| p.title.clone());
                    clipped.extend(title.clone());
                    let span = plan.map(|p| (p.start, p.end));
                    let thread = named("save", move || save_clip(&tracks, keep, span, &folder, &name));
                    saves.push(Save { thread, title });
                }
                None => report(main, Err("the recording has only just started".into()), None, vec![])?,
            }
        }
        while let Some(i) = saves.iter().position(|s| s.thread.is_finished()) {
            finish(main, saves.swap_remove(i), &watching)?;
        }
        if let Some(since) = over {
            if saves.is_empty() && (stopped || since.elapsed() > LINGER) {
                break Ok(());
            }
            continue;
        }
        if looked.elapsed() > Duration::from_secs(1) {
            looked = Instant::now();
            register(&mut keys_left);
            match &game {
                None if game::find(cfg, profiles).is_some() => {
                    log!("a game has started");
                    break Ok(());
                }
                None => {}
                // The first one may only be hidden, or still be open behind this one. Its window alone would never tell.
                Some(g) => {
                    let another = game::in_front(cfg, profiles).filter(|o| o.pid != g.pid);
                    other = if another.is_some() { other + 1 } else { 0 };
                    if let Some(o) = another.filter(|_| other >= SETTLED && saves.is_empty()) {
                        log!("{} is played now", o.name);
                        break Ok(());
                    }
                }
            }
        }
    };
    let gone = target.gone();
    stop.store(true, Relaxed);
    for s in saves {
        let _ = finish(main, s, &watching);
    }
    if !clipped.is_empty() && !review {
        let _ = main.ask(&Request::Tell {
            title: match clipped.len() {
                1 => "1 moment clipped".into(),
                n => format!("{n} moments clipped"),
            },
            detail: clipped.join(", "),
        });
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
    let _ = main.ask(&Request::Recording { game: None });
    if let Some(g) = game.filter(|_| gone) {
        let _ = main.ask(&Request::GameOver { pid: g.pid });
    }
    let result = ended.and(result.map_err(Into::into));
    if hangs {
        log!("Windows still holds on to the capture, so this process is cut off: {result:?}");
        // SAFETY: nothing is left to write. An orderly end could wait for a thread that never comes back.
        let _ = unsafe { TerminateProcess(GetCurrentProcess(), result.is_err() as u32) };
    }
    result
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

/// A clip that is being written, and why when it was not asked for
struct Save {
    thread: std::thread::JoinHandle<Result<Saved, String>>,
    title: Option<String>,
}

/// Path, start and end
type Saved = (String, i64, i64);

/// Only now, and not when the clip was asked for, because what happens is read a moment after its picture.
fn finish(main: &mut Conn, save: Save, watching: &Option<(Director, Recent)>) -> io::Result<()> {
    let result = save.thread.join().unwrap_or_else(|_| Err("the save crashed, see the log".into()));
    let marks = match (&result, watching) {
        (Ok((_, start, end)), Some((_, recent))) => recent.marks(*start, *end),
        _ => vec![],
    };
    report(main, result.map(|r| r.0), save.title, marks)
}

fn report(main: &mut Conn, result: Result<String, String>, title: Option<String>, marks: Vec<Mark>) -> io::Result<()> {
    log!("save: {result:?}, {title:?}, {} marks", marks.len());
    main.ask(&Request::ClipSaved { result, title, marks }).map(|_| ())
}

/// Waits for a hotkey, but no longer than this many milliseconds.
fn wait_for_keys(longest: u32) -> Vec<usize> {
    let mut m = MSG::default();
    let mut hit = vec![];
    // SAFETY: waits for and reads this thread's own queue.
    unsafe {
        MsgWaitForMultipleObjects(None, false, longest, QS_ALLINPUT);
        while PeekMessageW(&mut m, None, 0, 0, PM_REMOVE).as_bool() {
            if m.message == WM_HOTKEY {
                hit.push(m.wParam.0);
            }
        }
    }
    hit
}

/// Runs on its own thread. The rings are only locked while the packet list is copied. Without a `span` it is the last `keep`.
fn save_clip(tracks: &Tracks, keep: i64, span: Option<(i64, i64)>, folder: &Path, game: &str) -> Result<Saved, String> {
    let lock = |r: &Mutex<Ring>, start: i64| r.lock().unwrap_or_else(|e| e.into_inner()).since(start);
    let last = tracks
        .picture
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .end()
        .ok_or("nothing recorded yet")?;
    let (start, end) = span.map_or((last - keep, last), |(a, b)| (a, b.min(last)));
    // Sound arrives up to a third of a second after the picture.
    std::thread::sleep(Duration::from_millis(350));
    let mut picture = lock(&tracks.picture, start);
    picture.retain(|p| p.time < end);
    // The picture starts on a key frame, a little before the wanted time. The sound has to start there too.
    let start = picture.first().ok_or("nothing recorded yet")?.time;
    let around = audio::AROUND * audio::LENGTH;
    let sound: Vec<_> = tracks
        .sound
        .iter()
        .filter_map(|(name, ring)| {
            let mut blocks = lock(ring, start - around);
            blocks.retain(|p| p.time < end + around);
            // Hardly anybody uses this channel, and an empty track would only be in the way.
            if *name == "Aux" && blocks.iter().all(|p| p.data.is_empty()) {
                return None;
            }
            let encoder = named("sound", move || {
                // SAFETY: COM and the priority of this thread. The game goes first.
                unsafe {
                    let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
                    let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
                }
                audio::encode(&blocks)
            });
            Some((*name, encoder))
        })
        .collect();
    let mut copies = vec![(tracks.kind.clone(), picture)];
    let mut names = vec![];
    for (name, t) in sound {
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
    let size: u64 = copies.iter().flat_map(|c| &c.1).map(|p| p.data.len() as u64).sum();
    if disk::free(folder).is_some_and(|f| f < size + disk::RESERVE) {
        return Err("the disk is full".into());
    }
    let path = free_name(folder, game);
    // A half written clip never gets the final name.
    let part = path.with_extension("part.mp4");
    let seconds = media::write_mp4(&part, &copies).map_err(|e| {
        let _ = std::fs::remove_file(&part);
        e.to_string()
    })?;
    // The editor tells the tracks apart by these. The clip is fine without them.
    if let Err(e) = rustysteel_media::mp4::name_sounds(&part, &names) {
        log!("the sound tracks have no names: {e}");
    }
    rustysteel_common::patiently(|| std::fs::rename(&part, &path)).map_err(|e| e.to_string())?;
    log!("{seconds:.2} s written");
    Ok((path.display().to_string(), start, end))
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
    let taken = |p: &PathBuf| given.contains(p) || p.exists() || p.with_extension("part.mp4").exists();
    let path = std::iter::once(folder.join(format!("{base}.mp4")))
        .chain((2..).map(|n| folder.join(format!("{base} {n}.mp4"))))
        .find(|p| !taken(p))
        .expect("there is always another number");
    given.push(path.clone());
    path
}

fn clip_folder(cfg: &Capture) -> PathBuf {
    if !cfg.clip_dir.is_empty() {
        // As the library does it, or its paths would not be the ones that titles are kept under.
        return PathBuf::from(cfg.clip_dir.replace('/', "\\"));
    }
    // SAFETY: the returned string is copied, then freed as documented.
    let videos = unsafe {
        SHGetKnownFolderPath(&FOLDERID_Videos, KF_FLAG_DEFAULT, None).ok().map(|p| {
            let s = p.to_string().unwrap_or_default();
            CoTaskMemFree(Some(p.0.cast()));
            s
        })
    };
    PathBuf::from(videos.unwrap_or_else(|| std::env::var("USERPROFILE").unwrap_or_default() + r"\Videos")).join("RustySteelGG")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_sound_is_on_two_tracks() {
        use audio::Source::{Named, Process};
        let cfg = Capture {
            chat_apps: vec!["Discord.exe".into(), "ts3.exe".into()],
            media: true,
            ..Capture::default()
        };
        let heard = |routes: &[(&str, u32)], enabled| Heard {
            routes: routes.iter().map(|(exe, n)| (exe.to_string(), *n)).collect(),
            enabled,
        };
        let names = |t: &[(&'static str, audio::Source)]| t.iter().map(|t| t.0).collect::<Vec<_>>();
        let game = Some((7, r"C:\Games\My Game.exe"));
        let all = heard(&[("discord.exe", 3)], true).tracks(&cfg, game, false);
        assert_eq!(names(&all), ["Game", "Chat", "Media", "Aux"]);
        assert_eq!((&all[0].1, &all[1].1), (&Process(7), &Named(cfg.chat_apps.clone())));
        let moved = heard(&[("discord.exe", AUX), ("my game.exe", MEDIA)], true).tracks(&cfg, game, false);
        assert_eq!(names(&moved), ["Game", "Chat", "Aux"]);
        assert_eq!(moved[1].1, Named(vec!["ts3.exe".into()]));
        // The desktop
        for all in [heard(&[], true).tracks(&cfg, None, false), heard(&[], false).tracks(&cfg, None, true)] {
            assert_eq!(names(&all), ["Game", "Chat", "Media", "Aux"]);
            assert_eq!(all[0].1, audio::Source::Channel("SteelSeries Sonar - Gaming"));
        }
        assert_eq!(names(&heard(&[], false).tracks(&cfg, None, false)), ["Game", "Chat"]);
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
