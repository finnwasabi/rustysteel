//! Volumes and levels for the mixer page. They are sent to the page as they change, so that it never has to ask, and only while
//! somebody can see them.
use rustysteel_common::{
    ipc::{connect, pipe_name, Conn, Request, Response, Strip},
    named,
};
use std::{
    sync::atomic::{AtomicU32, Ordering::Relaxed},
    thread::sleep,
    time::Duration,
};
use tauri::{ipc::Channel, Manager, WebviewWindow};
use windows::Win32::{
    Foundation::{HWND, RECT},
    Graphics::{
        Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DWMWINDOWATTRIBUTE},
        Gdi::{GetWindowRgnBox, RGN_ERROR},
    },
    UI::WindowsAndMessaging::{GetWindow, GetWindowLongW, IsIconic, IsWindowVisible, GWL_EXSTYLE, GW_HWNDPREV, WS_EX_LAYERED},
};

/// From one message to the next while something is heard. The page draws the way in between on its own.
const LIVELY: Duration = Duration::from_millis(33);
/// The same in silence
const QUIET: Duration = Duration::from_millis(100);
/// How often to look whether the window can be seen
const LOOK: Duration = Duration::from_millis(400);
/// -60 dB, where the meters begin
const FAINT: f32 = 0.001;

/// Counts the calls of the two commands. Only the thread of the last one goes on.
#[derive(Default)]
pub struct Turn(AtomicU32);

/// Sends the strips to `to` whenever they change. A new call ends the one before.
#[tauri::command]
pub fn levels(window: WebviewWindow, turn: tauri::State<Turn>, to: Channel<Vec<Strip>>) {
    let mine = turn.0.fetch_add(1, Relaxed) + 1;
    named("levels", move || run(&window, &to, || window.state::<Turn>().0.load(Relaxed) == mine));
}

/// Nobody looks at the mixer any more.
#[tauri::command]
pub fn no_levels(turn: tauri::State<Turn>) {
    turn.0.fetch_add(1, Relaxed);
}

fn run(window: &WebviewWindow, to: &Channel<Vec<Strip>>, go_on: impl Fn() -> bool) {
    let Ok(handle) = window.hwnd() else { return };
    let mut link = None;
    let mut last = vec![];
    let mut seeded = false;
    let mut since = LOOK;
    while go_on() {
        if since >= LOOK {
            since = Duration::ZERO;
            // Seed the first frame while the window is still hidden. Keep the normal
            // visibility check for subsequent samples, including after minimising.
            if seeded && covered(handle) {
                sleep(LOOK);
                since = LOOK;
                continue;
            }
        }
        // Without an answer the page keeps what it has. It tells of a lost connection by itself.
        let Some(strips) = ask(&mut link) else {
            link = None;
            sleep(LOOK);
            continue;
        };
        // A valid empty mixer is also a successful initial sample. Check
        // visibility on the next iteration instead of sampling a hidden
        // window for another full LOOK interval.
        if !seeded {
            seeded = true;
            since = LOOK;
        }
        let wait = if strips.iter().any(|s| s.peak > FAINT) { LIVELY } else { QUIET };
        if strips != last {
            if to.send(strips.clone()).is_err() {
                return;
            }
            last = strips;
        }
        sleep(wait);
        since += wait;
    }
}

/// A connection of its own, so that a slow answer to something else does not stop the meters.
fn ask(link: &mut Option<Conn>) -> Option<Vec<Strip>> {
    if link.is_none() {
        *link = connect(&pipe_name(), Duration::from_millis(500)).ok();
    }
    match link.as_mut()?.ask(&Request::Mixer).ok()? {
        Response::Mixer { mut strips } => {
            // Three digits are more than anybody sees, and what is too faint to be drawn need not be sent.
            let short = |v: f32| if v > FAINT { (v * 1000.0).round() / 1000.0 } else { 0.0 };
            for s in &mut strips {
                s.peak = short(s.peak);
                s.sides = s.sides.map(short);
            }
            Some(strips)
        }
        _ => None,
    }
}

fn attribute<T: Default>(h: HWND, which: DWMWINDOWATTRIBUTE) -> T {
    let mut value = T::default();
    // SAFETY: the buffer is as large as said. When this fails, the value stays empty.
    let _ = unsafe { DwmGetWindowAttribute(h, which, (&raw mut value).cast(), size_of::<T>() as u32) };
    value
}

/// Whether nothing of a window can be seen: it is minimised, on another desktop, or behind one window that hides all of it.
fn covered(h: HWND) -> bool {
    // SAFETY: plain questions about windows. A handle that is stale by now only makes them fail.
    unsafe {
        let gone = |h| !IsWindowVisible(h).as_bool() || IsIconic(h).as_bool() || attribute::<u32>(h, DWMWA_CLOAKED) != 0;
        if gone(h) {
            return true;
        }
        let mine: RECT = attribute(h, DWMWA_EXTENDED_FRAME_BOUNDS);
        let mut above = GetWindow(h, GW_HWNDPREV);
        while let Ok(w) = above {
            // Layered windows can be seen through, and those with a region have holes.
            let solid = GetWindowLongW(w, GWL_EXSTYLE) as u32 & WS_EX_LAYERED.0 == 0;
            if solid && !gone(w) && GetWindowRgnBox(w, &mut RECT::default()) == RGN_ERROR {
                let r: RECT = attribute(w, DWMWA_EXTENDED_FRAME_BOUNDS);
                if r.left <= mine.left && r.top <= mine.top && r.right >= mine.right && r.bottom >= mine.bottom {
                    return true;
                }
            }
            above = GetWindow(w, GW_HWNDPREV);
        }
    }
    false
}
