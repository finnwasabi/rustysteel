//! Capture process: waits for a game, keeps its last seconds in memory, and writes them out when asked.
//! It ends after each game and is started again by the main process, so nothing can pile up over days.
#![windows_subsystem = "windows"]
mod audio;
mod clock;
mod game;
mod media;
mod ring;
mod video;

use ring::Ring;
use rustysteel_common::{
    config::Capture,
    data_dir, hotkey,
    ipc::{connect, pipe_name, Conn, Request, Response, Role},
    log, logging,
};
use std::{
    io,
    path::{Path, PathBuf},
    process::ExitCode,
    sync::{
        atomic::{AtomicBool, Ordering::Relaxed},
        mpsc, Arc, Mutex,
    },
    time::Duration,
};
use windows::Win32::{
    Foundation::HWND,
    Media::MediaFoundation::{MFStartup, MFSTARTUP_FULL, MF_VERSION},
    System::{
        Com::{CoInitializeEx, CoTaskMemFree, COINIT_MULTITHREADED},
        SystemInformation::GetLocalTime,
    },
    UI::{
        HiDpi::{SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2},
        Input::KeyboardAndMouse::RegisterHotKey,
        Shell::{FOLDERID_Videos, SHGetKnownFolderPath, KF_FLAG_DEFAULT},
        WindowsAndMessaging::{PeekMessageW, MSG, PM_REMOVE, WM_HOTKEY},
    },
};

const TICK: Duration = Duration::from_millis(50);

type Track = (Arc<media::Type>, Arc<Mutex<Ring>>);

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
    let (cfg, profiles) = match main.ask(&Request::GetConfig)? {
        Response::Config { config } => (config.capture.checked(), config.sound.profiles.games),
        r => return Err(io::Error::other(format!("no settings: {r:?}"))),
    };
    // SAFETY: process wide setup, done once before anything else.
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
    }
    loop {
        if main.ask(&Request::Poll)? == Response::Stop {
            return Ok(());
        }
        if let Some(g) = game::find(&cfg, &profiles) {
            return record(&mut main, &cfg, g);
        }
        std::thread::sleep(Duration::from_millis(500));
    }
}

fn record(main: &mut Conn, cfg: &Capture, game: game::Game) -> io::Result<()> {
    log!("game {}, pid {}", game.name, game.pid);
    // SAFETY: called once, before any other Media Foundation call.
    unsafe { MFStartup(MF_VERSION, MFSTARTUP_FULL)? };
    let stop = Arc::new(AtomicBool::new(false));
    let keep = cfg.clip_seconds as i64 * clock::SECOND;
    // Sound is kept longer: a clip starts up to one key frame interval early, and is copied a moment after the request.
    let new_ring = |extra: i64| Arc::new(Mutex::new(Ring::new(keep + extra * clock::SECOND)));

    let mut sources = vec![
        ("game", audio::Source::Process(game.pid)),
        ("chat", audio::Source::Named(cfg.chat_apps.clone())),
    ];
    if cfg.microphone {
        sources.push(("microphone", audio::Source::Microphone));
    }
    let mut sound: Vec<Track> = vec![];
    let mut threads = vec![];
    for (name, source) in sources {
        let ring = new_ring(3);
        // A clip without one of its sound tracks is better than no clip.
        match audio::start(name, source, ring.clone(), stop.clone()) {
            Ok((ty, thread)) => {
                sound.push((Arc::new(ty), ring));
                threads.push(thread);
            }
            Err(e) => log!("no {name} track: {e}"),
        }
    }
    let picture = new_ring(1);
    let (ready, got_type) = mpsc::channel();
    let video = std::thread::spawn({
        let (ring, stop, cfg, window) = (picture.clone(), stop.clone(), cfg.clone(), game.window.0 as isize);
        move || {
            // SAFETY: COM for this thread.
            let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
            video::record(HWND(window as *mut _), &cfg, &ring, &stop, &ready)
        }
    });

    match hotkey::parse(&cfg.save_hotkey) {
        Some((mods, key)) => {
            // SAFETY: registers for this thread, which reads the messages below.
            if let Err(e) = unsafe { RegisterHotKey(None, 1, mods, key) } {
                log!("hotkey {} is taken: {e}", cfg.save_hotkey);
            }
        }
        None => log!("cannot read the hotkey {:?}", cfg.save_hotkey),
    }
    main.ask(&Request::Recording {
        game: Some(game.name.clone()),
    })?;

    let folder = clip_folder(cfg);
    let mut picture_type = None;
    let mut saves: Vec<std::thread::JoinHandle<Result<String, String>>> = vec![];
    let ended = loop {
        std::thread::sleep(TICK);
        let mut save = hotkey_pressed();
        let answer = main.ask(&Request::Poll);
        match answer {
            Ok(Response::Stop) => break Ok(()),
            Ok(Response::SaveClip) => save = true,
            Ok(_) => {}
            Err(e) => break Err(e),
        }
        if picture_type.is_none() {
            picture_type = got_type.try_recv().ok().map(Arc::new);
        }
        if save {
            match &picture_type {
                Some(ty) => {
                    let tracks = std::iter::once((ty.clone(), picture.clone())).chain(sound.iter().cloned()).collect();
                    let (folder, name) = (folder.clone(), game.name.clone());
                    saves.push(std::thread::spawn(move || save_clip(tracks, keep, &folder, &name)));
                }
                None => report(main, Err("the recording has only just started".into()))?,
            }
        }
        while let Some(i) = saves.iter().position(|s| s.is_finished()) {
            finish(main, saves.swap_remove(i))?;
        }
        if video.is_finished() {
            break Ok(());
        }
    };
    stop.store(true, Relaxed);
    for s in saves {
        let _ = finish(main, s);
    }
    for t in threads {
        let _ = t.join();
    }
    let result = video.join().unwrap_or_else(|_| Err(windows::Win32::Foundation::E_UNEXPECTED.into()));
    let _ = main.ask(&Request::Recording { game: None });
    ended.and(result.map_err(Into::into))
}

fn finish(main: &mut Conn, save: std::thread::JoinHandle<Result<String, String>>) -> io::Result<()> {
    report(main, save.join().unwrap_or_else(|_| Err("the save crashed, see the log".into())))
}

fn report(main: &mut Conn, result: Result<String, String>) -> io::Result<()> {
    log!("save: {result:?}");
    main.ask(&Request::ClipSaved { result }).map(|_| ())
}

fn hotkey_pressed() -> bool {
    let mut m = MSG::default();
    let mut hit = false;
    // SAFETY: reads this thread's own queue.
    while unsafe { PeekMessageW(&mut m, None, WM_HOTKEY, WM_HOTKEY, PM_REMOVE) }.as_bool() {
        hit = true;
    }
    hit
}

/// Runs on its own thread. The rings are only locked while the packet list is copied.
fn save_clip(tracks: Vec<Track>, keep: i64, folder: &Path, game: &str) -> Result<String, String> {
    let lock = |r: &Arc<Mutex<Ring>>, start: i64| r.lock().unwrap_or_else(|e| e.into_inner()).since(start);
    let end = tracks[0]
        .1
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .end()
        .ok_or("nothing recorded yet")?;
    // Sound arrives up to a quarter of a second after the picture.
    std::thread::sleep(Duration::from_millis(350));
    // The picture starts on a key frame, a little before the wanted time. The sound has to start there too.
    let mut start = end - keep;
    let mut copies = vec![];
    for (ty, ring) in &tracks {
        let mut p = lock(ring, start);
        p.retain(|p| p.time < end);
        if copies.is_empty() {
            start = p.first().ok_or("nothing recorded yet")?.time;
        }
        copies.push((ty.clone(), p));
    }
    std::fs::create_dir_all(folder).map_err(|e| format!("{}: {e}", folder.display()))?;
    let path = free_name(folder, game);
    // A half written clip never gets the final name.
    let part = path.with_extension("part.mp4");
    let seconds = media::write_mp4(&part, &copies).map_err(|e| {
        let _ = std::fs::remove_file(&part);
        e.to_string()
    })?;
    std::fs::rename(&part, &path).map_err(|e| e.to_string())?;
    log!("{seconds:.2} s written");
    Ok(path.display().to_string())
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
    let taken = |p: &PathBuf| p.exists() || p.with_extension("part.mp4").exists();
    std::iter::once(folder.join(format!("{base}.mp4")))
        .chain((2..).map(|n| folder.join(format!("{base} {n}.mp4"))))
        .find(|p| !taken(p))
        .unwrap()
}

fn clip_folder(cfg: &Capture) -> PathBuf {
    if !cfg.clip_dir.is_empty() {
        return PathBuf::from(&cfg.clip_dir);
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
