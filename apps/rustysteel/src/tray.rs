//! Tray icon and its menu, on a hidden window. Runs the main thread's message loop.
use crate::app::App;
use rustysteel_common::{hotkey, log};
use std::{
    cell::RefCell,
    sync::{
        atomic::{AtomicIsize, Ordering::SeqCst},
        Arc,
    },
};
use windows::{
    core::{w, Result, PCWSTR},
    Win32::{
        Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, WPARAM},
        Media::Audio::{PlaySoundW, SND_ALIAS, SND_ASYNC, SND_NODEFAULT},
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            Input::KeyboardAndMouse::{RegisterHotKey, UnregisterHotKey, HOT_KEY_MODIFIERS},
            Shell::{
                Shell_NotifyIconW, NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIIF_NOSOUND, NIM_ADD, NIM_DELETE, NIM_MODIFY,
                NIM_SETVERSION, NIN_SELECT, NOTIFYICONDATAW, NOTIFYICONDATAW_0, NOTIFYICON_VERSION_4,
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

const UP: usize = 1;
const DOWN: usize = 2;
const MUTE: usize = 3;
/// Milliseconds between two looks at the hotkeys and the unsaved volume
const CHORES: u32 = 1000;

static WINDOW: AtomicIsize = AtomicIsize::new(0);

struct State {
    app: Arc<App>,
    icon: NOTIFYICONDATAW,
    taskbar_created: u32,
    /// Text of the hotkeys that are registered now, by number
    keys: [String; 4],
}

thread_local!(static STATE: RefCell<Option<State>> = const { RefCell::new(None) });

/// Ends the message loop. Safe to call from any thread.
pub fn quit() {
    // SAFETY: posting to a window that is already gone only fails.
    unsafe {
        let _ = PostMessageW(Some(HWND(WINDOW.load(SeqCst) as *mut _)), WM_CLOSE, WPARAM(0), LPARAM(0));
    }
}

/// Says that a clip was saved, or why not. Safe to call from any thread.
pub fn tell_clip(result: &std::result::Result<String, String>) {
    let (title, text) = match result {
        Ok(path) => (
            "Clip saved",
            std::path::Path::new(path).file_name().unwrap_or_default().to_string_lossy().into_owned(),
        ),
        Err(e) => ("Clip not saved", e.clone()),
    };
    let mut note = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: HWND(WINDOW.load(SeqCst) as *mut _),
        uID: 1,
        uFlags: NIF_INFO,
        // The sound below is heard in full screen games too, where Windows holds the message back.
        dwInfoFlags: NIIF_NOSOUND,
        ..Default::default()
    };
    let fill = |to: &mut [u16], from: &str| {
        let room = to.len() - 1;
        to.iter_mut().take(room).zip(from.encode_utf16()).for_each(|(t, f)| *t = f);
    };
    fill(&mut note.szInfoTitle, title);
    fill(&mut note.szInfo, &text);
    let sound = if result.is_ok() { w!("SystemAsterisk") } else { w!("SystemHand") };
    // SAFETY: `note` is initialised with its size, and the sound name is static.
    unsafe {
        let _ = Shell_NotifyIconW(NIM_MODIFY, &note);
        let _ = PlaySoundW(sound, None, SND_ALIAS | SND_ASYNC | SND_NODEFAULT);
    }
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
            Default::default(),
            class.lpszClassName,
            w!("RustySteel GG"),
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
        for (d, s) in icon.szTip.iter_mut().zip("RustySteel GG".encode_utf16()) {
            *d = s;
        }
        add(&icon);
        STATE.set(Some(State {
            app: app.clone(),
            icon,
            taskbar_created: RegisterWindowMessageW(w!("TaskbarCreated")),
            keys: Default::default(),
        }));
        WINDOW.store(hwnd.0 as isize, SeqCst);
        SetTimer(Some(hwnd), 1, CHORES, None);
        hotkeys(hwnd);
        let mut m = MSG::default();
        while GetMessageW(&mut m, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&m);
            DispatchMessageW(&m);
        }
        let _ = Shell_NotifyIconW(NIM_DELETE, &icon);
    }
    Ok(())
}

/// At sign-in the taskbar may not exist yet. The TaskbarCreated message brings us back here.
fn add(icon: &NOTIFYICONDATAW) {
    // SAFETY: `icon` is fully initialised with its size.
    unsafe {
        if Shell_NotifyIconW(NIM_ADD, icon).as_bool() {
            let _ = Shell_NotifyIconW(NIM_SETVERSION, icon);
        } else {
            log!("no taskbar yet");
        }
    }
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
                match wp.0 {
                    MUTE => app.toggle_master(),
                    n => app.turn_master(n == UP),
                }
            }
            LRESULT(0)
        }
        WM_TIMER => {
            hotkeys(hwnd);
            if let Some(app) = find(&|s| Some(s.app.clone())) {
                app.save_volume();
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            // SAFETY: called on the thread that runs the loop.
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        _ => {
            STATE.with_borrow(|s| {
                if let Some(s) = s.as_ref().filter(|s| s.taskbar_created == msg) {
                    add(&s.icon);
                }
            });
            // SAFETY: forwards the untouched arguments.
            unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
        }
    }
}

/// Registers the volume keys. Another program may hold them, so this is tried again until it works.
fn hotkeys(hwnd: HWND) {
    STATE.with_borrow_mut(|s| {
        let Some(s) = s else { return };
        let c = s.app.config().sound;
        for (id, text) in [(UP, c.master_up), (DOWN, c.master_down), (MUTE, c.master_mute)] {
            let text = if c.enabled { text } else { String::new() };
            if s.keys[id] == text {
                continue;
            }
            // SAFETY: called on the thread that owns the window.
            unsafe {
                let _ = UnregisterHotKey(Some(hwnd), id as i32);
                s.keys[id].clear();
                let Some((mods, key)) = hotkey::parse(&text) else { continue };
                // Holding the key, or turning a knob, must repeat.
                let mods = if id == MUTE { mods } else { HOT_KEY_MODIFIERS(mods.0 & !0x4000) };
                if RegisterHotKey(Some(hwnd), id as i32, mods, key).is_ok() {
                    s.keys[id] = text;
                }
            }
        }
    });
}

fn open(app: &App) {
    if let Err(e) = app.open_ui() {
        log!("cannot open the window: {e}");
    }
}

fn menu(hwnd: HWND, app: &App) {
    let auto = app.config().general.start_with_windows;
    // SAFETY: the menu is created, shown and destroyed here, on the window's own thread.
    let picked = unsafe {
        let Ok(m) = CreatePopupMenu() else { return };
        let _ = AppendMenuW(m, MF_STRING, OPEN, w!("Open RustySteel GG"));
        let _ = SetMenuDefaultItem(m, OPEN as u32, 0);
        let _ = AppendMenuW(m, MF_SEPARATOR, 0, None);
        let _ = AppendMenuW(m, if auto { MF_CHECKED } else { MF_UNCHECKED }, AUTOSTART, w!("Start with Windows"));
        let _ = AppendMenuW(m, MF_STRING, RESTART, w!("Restart capture"));
        let _ = AppendMenuW(m, MF_SEPARATOR, 0, None);
        let _ = AppendMenuW(m, MF_STRING, QUIT, w!("Quit"));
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
        RESTART => app.restart_capture(),
        AUTOSTART => {
            let mut c = app.config();
            c.general.start_with_windows = !auto;
            if let Err(e) = app.set_config(c) {
                log!("settings not saved: {e}");
            }
        }
        QUIT => quit(),
        _ => {}
    }
}
