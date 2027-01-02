//! Tray icon and its menu, on a hidden window. Runs the main thread's message loop.
use crate::{
    app::App,
    chime,
    overlay::{self, Note},
    update,
};
use rustysteel_common::{
    config::{Config, General},
    hotkey, locale, log, named,
};
use std::{
    cell::RefCell,
    collections::HashMap,
    sync::{
        atomic::{AtomicBool, AtomicIsize, Ordering::SeqCst},
        mpsc::{sync_channel, Receiver, SyncSender},
        Arc, OnceLock,
    },
};
use windows::{
    core::{w, Result, HSTRING, PCWSTR},
    Win32::{
        Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, WPARAM},
        System::{
            LibraryLoader::GetModuleHandleW,
            RemoteDesktop::{WTSRegisterSessionNotification, NOTIFY_FOR_THIS_SESSION},
        },
        UI::{
            Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK},
            Input::KeyboardAndMouse::{RegisterHotKey, UnregisterHotKey, HOT_KEY_MODIFIERS},
            Shell::{
                Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NIM_SETVERSION, NIN_SELECT,
                NOTIFYICONDATAW, NOTIFYICONDATAW_0, NOTIFYICON_VERSION_4,
            },
            WindowsAndMessaging::*,
        },
    },
};

const ICON_EVENT: u32 = WM_APP + 1;
const OPEN: usize = 1;
const RESTART: usize = 2;
const AUTOSTART: usize = 3;
const QUIT: usize = 4;
const UPDATE: usize = 5;
const STOP_SCREEN: usize = 6;

/// Hotkey numbers are the channel times 3, plus one of these.
const UP: usize = 0;
const DOWN: usize = 1;
const MUTE: usize = 2;
/// The channel times 2 on top of this: its next device, and then its previous one
const DEVICES: usize = 60;
/// Numbers of their own
const NEXT_OUTPUT: usize = 90;
const PREVIOUS_OUTPUT: usize = 91;
/// Recording as a whole, and recording the desktop
const RECORD: usize = 92;
const DESKTOP: usize = 95;
/// The voice changer
const VOICE: usize = 96;
/// From here on, the desktop and then each game profile
const PROFILES: usize = 100;
/// From here on, the key that stops all sounds and then each sound of the soundboard
const SOUNDS: usize = 10_000;
/// Asks this window to look at the hotkeys
const KEYS: u32 = WM_APP + 2;
/// Milliseconds between two looks at the hotkeys and the unsaved volume
const CHORES: u32 = 1000;
/// Looks after which a key counts as taken. The recorder may only be about to let go of it.
const TAKEN: u32 = 5;

static WINDOW: AtomicIsize = AtomicIsize::new(0);
static GAMES: OnceLock<SyncSender<()>> = OnceLock::new();

pub fn foreground_changes() -> Option<Receiver<()>> {
    // One pending wake is enough. The worker looks at the current window.
    let (send, receive) = sync_channel(1);
    GAMES.set(send).ok()?;
    Some(receive)
}

extern "system" fn foreground(_: HWINEVENTHOOK, _: u32, _: HWND, _: i32, _: i32, _: u32, _: u32) {
    if let Some(games) = GAMES.get() {
        let _ = games.try_send(());
    }
}

/// Somebody asked to quit, maybe before there was a window
static QUITTING: AtomicBool = AtomicBool::new(false);

struct State {
    app: Arc<App>,
    icon: NOTIFYICONDATAW,
    taskbar_created: u32,
    /// The icon is there.
    shown: bool,
    /// Text of the hotkeys that are registered now, by number
    keys: HashMap<usize, String>,
    /// Hotkeys that Windows refuses, and how often it has
    refused: HashMap<usize, (String, u32)>,
}

thread_local!(static STATE: RefCell<Option<State>> = const { RefCell::new(None) });

/// Ends the message loop. Safe to call from any thread.
pub fn quit() {
    QUITTING.store(true, SeqCst);
    if WINDOW.load(SeqCst) == 0 {
        return; // `run` looks at the flag
    }
    // SAFETY: posting to a window that is already gone only fails.
    unsafe {
        let _ = PostMessageW(Some(HWND(WINDOW.load(SeqCst) as *mut _)), WM_CLOSE, WPARAM(0), LPARAM(0));
    }
}

/// Somebody asked to quit.
pub fn quits() -> bool {
    QUITTING.load(SeqCst)
}

/// Registers the hotkeys anew without waiting for the next look. Safe to call from any thread.
pub fn look_at_keys() {
    let window = WINDOW.load(SeqCst);
    if window != 0 {
        // SAFETY: as in `quit`.
        let _ = unsafe { PostMessageW(Some(HWND(window as *mut _)), KEYS, WPARAM(0), LPARAM(0)) };
    }
}

/// Asks the window of this process to close, as its own button does, and lets it come to the front for a question.
pub fn close_window(process: u32) -> Option<isize> {
    let mut window = None;
    loop {
        // SAFETY: plain window calls, a stale handle only makes them fail.
        unsafe {
            let next = FindWindowExW(None, window, w!("Tauri Window"), w!("RustySteel")).ok()?;
            let mut owner = 0;
            GetWindowThreadProcessId(next, Some(&mut owner));
            if owner == process {
                let _ = AllowSetForegroundWindow(process);
                PostMessageW(Some(next), WM_CLOSE, WPARAM(0), LPARAM(0)).ok()?;
                return Some(next.0 as isize);
            }
            window = Some(next);
        }
    }
}

pub fn hangs(window: isize) -> bool {
    // SAFETY: a stale handle only makes this answer no.
    unsafe { IsHungAppWindow(HWND(window as *mut _)).as_bool() }
}

/// Says that a clip was saved, or why not. Safe to call from any thread.
pub fn tell_clip(result: &std::result::Result<String, String>, look: &General, volume: f32) {
    let note = match result {
        Ok(path) => Note::Clip {
            title: locale::message(look, "native.clip.saved", "Clip saved", &[]),
            detail: std::path::Path::new(path).file_stem().unwrap_or_default().to_string_lossy().into_owned(),
            good: true,
        },
        Err(e) => Note::Clip {
            title: locale::message(look, "native.clip.not_saved", "Clip not saved", &[]),
            detail: e.clone(),
            good: false,
        },
    };
    overlay::show(note, look);
    // Heard in exclusive full screen too, where no other window can be seen.
    chime::play(result.is_ok(), volume);
}

pub fn tell_screen_recording(result: &rustysteel_common::ipc::ScreenRecordingResult, look: &General, volume: f32) {
    let note = match (&result.result, &result.interrupted) {
        (Ok(_), Some(why)) => Note::Clip {
            title: locale::message(look, "native.screen_recording.partial", "Partial video saved", &[]),
            detail: why.clone(),
            good: false,
        },
        (Ok(path), None) => Note::Clip {
            title: locale::message(look, "native.screen_recording.saved", "Screen recording saved", &[]),
            detail: std::path::Path::new(path).file_stem().unwrap_or_default().to_string_lossy().into_owned(),
            good: true,
        },
        (Err(e), _) => Note::Clip {
            title: locale::message(look, "native.screen_recording.not_saved", "Screen recording not saved", &[]),
            detail: e.clone(),
            good: false,
        },
    };
    overlay::show(note, look);
    chime::play(result.result.is_ok() && result.interrupted.is_none(), volume);
}

pub fn run(app: &Arc<App>) -> Result<()> {
    // SAFETY: plain window setup on this thread. The class name and the window procedure are static.
    unsafe {
        let inst: HINSTANCE = GetModuleHandleW(None)?.into();
        let class = WNDCLASSW {
            lpfnWndProc: Some(proc),
            hInstance: inst,
            lpszClassName: w!("RustySteelTray"),
            ..Default::default()
        };
        RegisterClassW(&class);
        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW, // never a button on the taskbar
            class.lpszClassName,
            // Not the name of the app: whoever looks for its window by name must not find this one.
            w!("RustySteel tray"),
            Default::default(),
            0,
            0,
            0,
            0,
            None,
            None,
            Some(inst),
            None,
        )?;
        let mut icon = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: 1,
            uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP | NIF_SHOWTIP,
            uCallbackMessage: ICON_EVENT,
            // winresource stores the icon under id 1
            hIcon: LoadIconW(Some(inst), PCWSTR(std::ptr::without_provenance(1)))?,
            Anonymous: NOTIFYICONDATAW_0 {
                uVersion: NOTIFYICON_VERSION_4,
            },
            ..Default::default()
        };
        for (d, s) in icon.szTip.iter_mut().zip("RustySteel".encode_utf16()) {
            *d = s;
        }
        let shown = add(&icon);
        if !shown {
            log!("no taskbar yet");
        }
        STATE.set(Some(State {
            app: app.clone(),
            icon,
            taskbar_created: RegisterWindowMessageW(w!("TaskbarCreated")),
            shown,
            keys: Default::default(),
            refused: Default::default(),
        }));
        WINDOW.store(hwnd.0 as isize, SeqCst);
        if QUITTING.load(SeqCst) {
            quit();
        }
        if let Err(e) = WTSRegisterSessionNotification(hwnd, NOTIFY_FOR_THIS_SESSION) {
            log!("cannot tell when another user comes: {e}");
        }
        SetTimer(Some(hwnd), 1, CHORES, None);
        hotkeys(hwnd);
        // SAFETY: Windows calls this static function on this message thread. We remove the hook on the same thread.
        let event = EVENT_SYSTEM_FOREGROUND;
        let hook = SetWinEventHook(event, event, None, Some(foreground), 0, 0, WINEVENT_OUTOFCONTEXT);
        if hook.is_invalid() {
            log!("cannot watch the foreground window, checking once a second");
        }
        let mut m = MSG::default();
        while GetMessageW(&mut m, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&m);
            DispatchMessageW(&m);
        }
        if !hook.is_invalid() {
            let _ = UnhookWinEvent(hook);
        }
        let _ = Shell_NotifyIconW(NIM_DELETE, &icon);
    }
    Ok(())
}

/// At sign-in the taskbar may not exist yet, or be too busy to answer. The timer and the TaskbarCreated message bring us back
/// here. A busy taskbar can have added the icon after all, and then only a change of it works.
fn add(icon: &NOTIFYICONDATAW) -> bool {
    // SAFETY: `icon` is fully initialised with its size.
    unsafe {
        let there = Shell_NotifyIconW(NIM_ADD, icon).as_bool() || Shell_NotifyIconW(NIM_MODIFY, icon).as_bool();
        if there {
            let _ = Shell_NotifyIconW(NIM_SETVERSION, icon);
        }
        there
    }
}

/// Adds the icon when `when` says so. The state is free meanwhile, because Windows can call us while the taskbar thinks.
fn put_icon(when: impl Fn(&State) -> bool) {
    let icon = STATE.with_borrow(|s| s.as_ref().filter(|s| when(s)).map(|s| s.icon));
    let Some(shown) = icon.map(|i| add(&i)) else { return };
    STATE.with_borrow_mut(|s| {
        if let Some(s) = s {
            s.shown = shown;
        }
    });
}

/// Reuse the existing tray timer; do not start a background scheduler.
fn screen_tip() {
    use rustysteel_common::ipc::ScreenRecordingPhase;
    STATE.with_borrow_mut(|state| {
        let Some(state) = state else { return };
        let title = if let Some(session) = state.app.screen_recording_status() {
            let general = state.app.config().general;
            match session.phase {
                ScreenRecordingPhase::Starting => locale::message(&general, "native.screen_recording.starting", "Starting screen recording", &[]),
                ScreenRecordingPhase::Recording => {
                    let time = format!("{:02}:{:02}", session.elapsed_seconds / 60, session.elapsed_seconds % 60);
                    locale::message(
                        &general,
                        "native.screen_recording.active",
                        "Recording screen · {time}",
                        &[("time", &time)],
                    )
                }
                ScreenRecordingPhase::Saving => locale::message(&general, "native.screen_recording.saving", "Saving screen recording", &[]),
            }
        } else {
            "RustySteel".to_owned()
        };
        let mut tip = [0u16; 128];
        for (to, from) in tip[..127].iter_mut().zip(title.encode_utf16()) {
            *to = from;
        }
        if state.icon.szTip != tip {
            state.icon.szTip = tip;
            // SAFETY: the tray icon is owned by the message thread.
            let _ = unsafe { Shell_NotifyIconW(NIM_MODIFY, &state.icon) };
        }
    });
}

extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let find = |f: &dyn Fn(&State) -> Option<Arc<App>>| STATE.with_borrow(|s| s.as_ref().and_then(f));
    match msg {
        ICON_EVENT => {
            let Some(app) = find(&|s| Some(s.app.clone())) else { return LRESULT(0) };
            match lp.0 as u32 & 0xffff {
                NIN_SELECT => open(&app),
                WM_CONTEXTMENU => menu(hwnd, &app),
                _ => {}
            }
            LRESULT(0)
        }
        WM_HOTKEY => {
            if let Some(app) = find(&|s| Some(s.app.clone())) {
                let channel = wp.0 as u32 / 3;
                match wp.0 % 3 {
                    _ if wp.0 == RECORD || wp.0 == DESKTOP => app.flip_recording(wp.0 == DESKTOP),
                    _ if wp.0 == VOICE => app.flip_voice(),
                    // By its text, because the sounds may have changed places a moment ago.
                    _ if wp.0 >= SOUNDS => {
                        if let Some(key) = STATE.with_borrow(|s| s.as_ref()?.keys.get(&wp.0).cloned()) {
                            app.sound_key(key);
                        }
                    }
                    _ if wp.0 >= PROFILES => profile(app, wp.0 - PROFILES),
                    // Away from the message loop: looking for devices can take a moment.
                    _ if wp.0 >= NEXT_OUTPUT => drop(named("next output", move || app.next_output(0, wp.0 == NEXT_OUTPUT))),
                    _ if wp.0 >= DEVICES => {
                        let at = wp.0 - DEVICES;
                        drop(named("next output", move || app.next_output(at as u32 / 2, at.is_multiple_of(2))))
                    }
                    MUTE => app.toggle(channel),
                    n => app.turn(channel, n == UP),
                }
            }
            LRESULT(0)
        }
        KEYS => {
            hotkeys(hwnd);
            LRESULT(0)
        }
        WM_TIMER => {
            hotkeys(hwnd);
            screen_tip();
            put_icon(|s| !s.shown);
            if let Some(app) = find(&|s| Some(s.app.clone())) {
                app.save_volume(false);
                app.rescue();
                app.tidy();
            }
            LRESULT(0)
        }
        // Fast user switching
        WM_WTSSESSION_CHANGE if matches!(wp.0 as u32, WTS_CONSOLE_CONNECT | WTS_CONSOLE_DISCONNECT) => {
            if let Some(app) = find(&|s| Some(s.app.clone())) {
                let away = wp.0 as u32 == WTS_CONSOLE_DISCONNECT;
                log!("{}", if away { "another user is at the PC" } else { "back at the PC" });
                app.set_away(away);
            }
            LRESULT(0)
        }
        // Locking the desktop is an explicit privacy boundary for a full recording.
        WM_WTSSESSION_CHANGE if wp.0 as u32 == WTS_SESSION_LOCK => {
            if let Some(app) = find(&|s| Some(s.app.clone())) {
                app.cancel_screen_recording();
            }
            LRESULT(0)
        }
        // Sleep is a privacy boundary, even for a short suspend that would not
        // otherwise create a noticeable gap in encoded packet timestamps.
        WM_POWERBROADCAST if wp.0 as u32 == PBT_APMSUSPEND => {
            if let Some(app) = find(&|s| Some(s.app.clone())) {
                app.cancel_screen_recording();
            }
            LRESULT(1)
        }
        // Signing out or shutting down: the process ends as soon as this returns. The effect must not stay off, because the
        // next start of Windows may be without this program.
        WM_ENDSESSION if wp.0 != 0 => {
            if let Some(app) = find(&|s| Some(s.app.clone())) {
                log!("Windows is shutting down");
                app.stop();
                // On another thread, because this one is not ready for the calls in there.
                let _ = named("farewell", move || {
                    app.stop_sound();
                    app.save_volume(true);
                })
                .join();
                // The installer of another program can ask for this too, when it needs a file that we use. Then Windows does not
                // end the process, and without this it would stay as an icon that does nothing.
                // SAFETY: called on the thread that runs the loop.
                unsafe { PostQuitMessage(0) };
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            // SAFETY: called on the thread that runs the loop.
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        _ => {
            put_icon(|s| s.taskbar_created == msg);
            // SAFETY: forwards the untouched arguments.
            unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
        }
    }
}

/// Registers the volume keys. Another program may hold them, so this is tried again until it works, and the user hears of it.
fn hotkeys(hwnd: HWND) {
    STATE.with_borrow_mut(|s| {
        let Some(s) = s else { return };
        let Config {
            general,
            capture,
            sound: c,
            board,
        } = s.app.config();
        let all = [
            (0, c.master_up, c.master_down, c.master_mute),
            (1, c.game.up.clone(), c.game.down.clone(), c.game.mute.clone()),
            (2, c.mic.up.clone(), c.mic.down.clone(), c.mic.mute.clone()),
            (3, c.chat.up.clone(), c.chat.down.clone(), c.chat.mute.clone()),
            (4, c.media.up.clone(), c.media.down.clone(), c.media.mute.clone()),
            (5, c.aux.up.clone(), c.aux.down.clone(), c.aux.mute.clone()),
        ];
        let all = all
            .into_iter()
            .flat_map(|(n, up, down, mute)| [(n * 3 + UP, up), (n * 3 + DOWN, down), (n * 3 + MUTE, mute)]);
        let games = c.profiles.games.into_iter().map(|g| g.key);
        let profiles = std::iter::once(c.profiles.desktop_key).chain(games).enumerate();
        let devices = [(1, &c.game), (2, &c.mic), (3, &c.chat), (4, &c.media), (5, &c.aux)]
            .map(|(n, c)| [(DEVICES + n * 2, c.next_output.clone()), (DEVICES + n * 2 + 1, c.previous_output.clone())]);
        let all = all.chain(devices.into_iter().flatten()).chain([
            (NEXT_OUTPUT, c.next_output),
            (PREVIOUS_OUTPUT, c.previous_output),
            (VOICE, c.voice.key),
        ]);
        let mut all: Vec<_> = all.chain(profiles.map(|(n, key)| (PROFILES + n, key))).collect();
        all.extend([(RECORD, capture.hotkey), (DESKTOP, capture.desktop_hotkey)]);
        let sounds = board.sounds.into_iter().map(|n| n.key);
        all.extend(
            std::iter::once(board.stop_key)
                .chain(sounds)
                .enumerate()
                .map(|(n, key)| (SOUNDS + n, key)),
        );
        // Profiles that are gone leave their key behind.
        let gone = s.keys.keys().filter(|k| all.iter().all(|(id, _)| id != *k));
        all.extend(gone.map(|k| (*k, String::new())).collect::<Vec<_>>());
        let (mut wanted, free) = (vec![], s.app.keys_are_free());
        for (id, text) in all {
            let text = if free {
                String::new()
            } else if c.enabled || id == RECORD || id == DESKTOP || id >= SOUNDS {
                text
            } else {
                String::new()
            };
            if s.keys.get(&id).map_or("", |k| k) == text {
                continue;
            }
            // SAFETY: called on the thread that owns the window.
            unsafe {
                let _ = UnregisterHotKey(Some(hwnd), id as i32);
            }
            s.keys.remove(&id);
            wanted.push((id, text));
        }
        // Only now, because a key may have moved from one of them to another.
        let mut taken = vec![];
        for (id, text) in wanted {
            let Some((mods, key)) = hotkey::parse(&text) else {
                s.refused.remove(&id);
                continue;
            };
            // SAFETY: as above.
            unsafe {
                // Holding the key, or turning a knob, must repeat.
                let mods = if id >= DEVICES || id % 3 == MUTE {
                    mods
                } else {
                    HOT_KEY_MODIFIERS(mods.0 & !0x4000)
                };
                if RegisterHotKey(Some(hwnd), id as i32, mods, key).is_ok() {
                    s.keys.insert(id, text);
                    s.refused.remove(&id);
                } else if refuse(&mut s.refused, id, &text) {
                    taken.push(text);
                }
            }
        }
        if !taken.is_empty() {
            taken.dedup();
            let keys = taken.join(", ");
            log!("hotkeys that are taken: {keys}");
            let note = Note::Clip {
                title: if taken.len() == 1 {
                    locale::message(&general, "native.hotkey.taken_one", "{keys} is taken", &[("keys", &keys)])
                } else {
                    locale::message(&general, "native.hotkey.taken_many", "{keys} are taken", &[("keys", &keys)])
                },
                detail: locale::message(&general, "native.hotkey.other", "Another program holds the key", &[]),
                good: false,
            };
            overlay::show(note, &general);
        }
    });
}

/// Counts one more refusal. True once for each key, when it is time to tell the user.
fn refuse(refused: &mut HashMap<usize, (String, u32)>, id: usize, text: &str) -> bool {
    let r = refused.entry(id).or_default();
    if r.0 != text {
        *r = (text.into(), 0);
    }
    r.1 = r.1.saturating_add(1);
    r.1 == TAKEN
}

/// Away from the message loop: a new preset can take a moment.
fn profile(app: Arc<App>, number: usize) {
    let games = app.config().sound.profiles.games;
    let exe = match number {
        0 => String::new(),
        n => match games.get(n - 1) {
            Some(g) => g.exe.clone(),
            None => return,
        },
    };
    named("profile", move || {
        if let Err(e) = app.use_profile(&exe, true) {
            log!("profile: {e}");
        }
    });
}

fn open(app: &App) {
    if let Err(e) = app.open_ui() {
        log!("cannot open the window: {e}");
    }
}

fn menu(hwnd: HWND, app: &Arc<App>) {
    let general = app.config().general;
    let auto = general.start_with_windows;
    let offered = app.new_version();
    // SAFETY: the menu is created, shown and destroyed here, on the window's own thread.
    // Each HSTRING stays alive for the AppendMenuW call, which copies its text.
    let picked = unsafe {
        let Ok(m) = CreatePopupMenu() else { return };
        let _ = AppendMenuW(
            m,
            MF_STRING,
            OPEN,
            &HSTRING::from(locale::message(&general, "native.tray.open", "Open RustySteel", &[])),
        );
        let _ = SetMenuDefaultItem(m, OPEN as u32, 0);
        if let Some(session) = app.screen_recording_status() {
            let saving = session.phase == rustysteel_common::ipc::ScreenRecordingPhase::Saving;
            let (flags, label) = if saving {
                (
                    MF_STRING | MF_GRAYED,
                    locale::message(&general, "native.screen_recording.saving", "Saving screen recording", &[]),
                )
            } else {
                (
                    MF_STRING,
                    locale::message(&general, "native.screen_recording.stop_save", "Stop & Save screen recording", &[]),
                )
            };
            let _ = AppendMenuW(m, flags, STOP_SCREEN, &HSTRING::from(label));
        }
        if let Some(v) = &offered {
            let _ = AppendMenuW(
                m,
                MF_STRING,
                UPDATE,
                &HSTRING::from(locale::message(
                    &general,
                    "native.tray.install",
                    "Install RustySteel {version}",
                    &[("version", v)],
                )),
            );
        }
        let _ = AppendMenuW(m, MF_SEPARATOR, 0, None);
        let _ = AppendMenuW(
            m,
            if auto { MF_CHECKED } else { MF_UNCHECKED },
            AUTOSTART,
            &HSTRING::from(locale::message(&general, "native.tray.autostart", "Start with Windows", &[])),
        );
        let _ = AppendMenuW(
            m,
            MF_STRING,
            RESTART,
            &HSTRING::from(locale::message(&general, "native.tray.restart", "Restart capture", &[])),
        );
        let _ = AppendMenuW(m, MF_SEPARATOR, 0, None);
        let _ = AppendMenuW(
            m,
            MF_STRING,
            QUIT,
            &HSTRING::from(locale::message(&general, "native.tray.quit", "Quit", &[])),
        );
        let mut p = POINT::default();
        let _ = GetCursorPos(&mut p);
        // Without this the menu stays open when the user clicks elsewhere.
        let _ = SetForegroundWindow(hwnd);
        let r = TrackPopupMenu(m, TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON, p.x, p.y, None, hwnd, None);
        let _ = DestroyMenu(m);
        r.0 as usize
    };
    match picked {
        OPEN => open(app),
        RESTART => app.retry_capture_now(),
        UPDATE => {
            // Away from the message loop: the whole file is read once more.
            let app = app.clone();
            named("install", move || {
                if let Err(e) = app.install_update(offered.as_deref(), update::Origin::Tray) {
                    log!("update: {e}");
                }
            });
        }
        AUTOSTART => {
            if let Err(e) = app.update(|c| {
                c.general.start_with_windows = !auto;
                Ok(())
            }) {
                log!("settings not saved: {e}");
            }
        }
        STOP_SCREEN => {
            if let Err(e) = app.set_screen_recording(false) {
                log!("could not stop screen recording: {e}");
            }
        }
        QUIT => app.quit(true),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_taken_key_is_told_once() {
        let mut r = HashMap::new();
        let told = |r: &mut _, text| (0..20).filter(|_| refuse(r, 1, text)).count();
        assert_eq!(told(&mut r, "Alt+S"), 1);
        assert_eq!(told(&mut r, "Alt+S"), 0);
        assert_eq!(told(&mut r, "F9"), 1, "another key");
        assert!(!refuse(&mut r, 2, "F9"), "not at once, somebody may only be about to let go");
    }
}
