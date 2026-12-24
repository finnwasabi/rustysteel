//! Desktop duplication shows the whole screen, and with it messages that come up over the game without taking its place in front.
//! They are nobody's business, so the picture stands still for them. Most of what lies over a game is harmless, though: when it is
//! not clear what a window is, the recording goes on.
use crate::{
    clock::{self, SECOND},
    game,
    source::{cut, inside},
};
use rustysteel_common::log;
use windows::Win32::{
    Foundation::{COLORREF, HWND, RECT},
    Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS},
    UI::{
        Shell::{SHQueryUserNotificationState, QUNS_RUNNING_D3D_FULL_SCREEN},
        WindowsAndMessaging::*,
    },
};

/// Messages are gone after a few seconds. What stays longer is part of the desk of the user.
const LONGEST: i64 = 10 * SECOND;
/// The picture may still show a window that has just gone.
const AFTER: i64 = SECOND / 10;

#[derive(Default)]
pub struct Cover {
    /// Windows over the game now, and when they came
    seen: Vec<(isize, i64)>,
    looked: bool,
    until: i64,
}

impl Cover {
    /// Whether something lies over the game that should not be recorded
    pub fn hides(&mut self, w: HWND) -> bool {
        let before = self.seen.len();
        // SAFETY: stale handles only make the calls in there fail.
        let now = unsafe { above(w) };
        let hides = self.look(&now, clock::now());
        if before == 0 && !self.seen.is_empty() && hides {
            log!("a message lies over the game, the picture stands still");
        }
        hides
    }

    fn look(&mut self, now: &[isize], time: i64) -> bool {
        // Nobody knows how long the first ones have been there.
        let since = if self.looked { time } else { time - LONGEST };
        self.looked = true;
        self.seen.retain(|s| now.contains(&s.0));
        for w in now {
            if !self.seen.iter().any(|s| s.0 == *w) {
                self.seen.push((*w, since));
            }
        }
        if self.seen.iter().any(|s| time - s.1 < LONGEST) {
            self.until = time + AFTER;
        }
        time < self.until
    }
}

/// Windows like messages over the inside of this one
unsafe fn above(game: HWND) -> Vec<isize> {
    let Ok(area) = inside(game) else { return vec![] };
    let mut all = vec![];
    let (mut w, mut passed) = (HWND::default(), false);
    // The other ways to list windows leave out those of Windows itself, and with them its notifications. This one starts with all
    // that is always on top. The order can change meanwhile, so there is an end to it.
    for _ in 0..2000 {
        w = match FindWindowExW(None, Some(w), None, None) {
            Ok(w) if !w.is_invalid() => w,
            _ => break,
        };
        if w == game {
            passed = true;
        } else if GetWindowLongPtrW(w, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST.0 == 0 {
            break;
        } else if IsWindowVisible(w).as_bool() && message(w, game, area) && !(passed && below(w, game)) {
            all.push(w.0 as isize);
        }
    }
    // Nothing is seen over a game that has the screen for itself.
    if !all.is_empty() && SHQueryUserNotificationState().is_ok_and(|s| s == QUNS_RUNNING_D3D_FULL_SCREEN) {
        all.clear();
    }
    all
}

/// Whether a game that is always on top itself lies over this window. Those of Windows are over it and are not found here.
unsafe fn below(w: HWND, game: HWND) -> bool {
    let next = |w: &HWND| GetWindow(*w, GW_HWNDNEXT).ok().filter(|n| !n.is_invalid());
    std::iter::successors(next(&game), next).take(2000).any(|n| n == w)
}

/// Overlays let the mouse through or are as large as the game, and those of the game and of this program are welcome.
unsafe fn message(w: HWND, game: HWND, area: RECT) -> bool {
    let style = WINDOW_EX_STYLE(GetWindowLongPtrW(w, GWL_EXSTYLE) as u32);
    if style.contains(WS_EX_TRANSPARENT) || IsIconic(w).as_bool() {
        return false;
    }
    let (mut alpha, mut flags) = (255, LAYERED_WINDOW_ATTRIBUTES_FLAGS::default());
    if style.contains(WS_EX_LAYERED)
        && GetLayeredWindowAttributes(w, None::<*mut COLORREF>, Some(&mut alpha), Some(&mut flags)).is_ok()
        && flags.contains(LWA_ALPHA)
        && alpha < 8
    {
        return false;
    }
    let mut cloaked = 0u32;
    let _ = DwmGetWindowAttribute(w, DWMWA_CLOAKED, (&raw mut cloaked).cast(), size_of::<u32>() as u32);
    let mut place = RECT::default();
    let known = DwmGetWindowAttribute(w, DWMWA_EXTENDED_FRAME_BOUNDS, (&raw mut place).cast(), size_of::<RECT>() as u32);
    if cloaked != 0 || known.is_err() || !fits(place, area) {
        return false;
    }
    let mut name = [0u16; 64];
    let n = GetClassNameW(w, &mut name) as usize;
    let class = String::from_utf16_lossy(&name[..n]).to_lowercase();
    if ["ime", "msctfime ui", "tooltips_class32"].contains(&class.as_str()) || class.contains("candidate") {
        return false;
    }
    let owner = |w| {
        let mut pid = 0;
        GetWindowThreadProcessId(w, Some(&mut pid));
        pid
    };
    let pid = owner(w);
    let ours = |path: String| path.rsplit('\\').next().unwrap_or_default().to_lowercase().starts_with("rustysteel");
    pid != owner(game) && !game::process_path(pid).is_none_or(ours)
}

/// Large enough to read, and not as large as the game
fn fits(w: RECT, game: RECT) -> bool {
    let over = cut(w, game);
    let (wide, high) = (over.right - over.left, over.bottom - over.top);
    let half = (game.right - game.left) as i64 * (game.bottom - game.top) as i64 / 2;
    wide >= 60 && high >= 30 && wide as i64 * (high as i64) < half
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_picture_stands_still_for_messages_only() {
        let at = |ms: i64| 5 * SECOND + ms * SECOND / 1000;
        let mut c = Cover::default();
        assert!(!c.look(&[], at(0)));
        assert!(c.look(&[1], at(100)) && c.look(&[1], at(4000)));
        // It is gone, but maybe not from the picture.
        assert!(c.look(&[], at(4050)) && !c.look(&[], at(4200)));
        // What stays is no message, but a new one beside it is.
        assert!(c.look(&[2], at(5000)) && !c.look(&[2], at(15_200)));
        assert!(c.look(&[2, 1], at(15_300)));
        // Windows shows its messages in the same window again and again.
        assert!(!c.look(&[], at(16_000)) && c.look(&[2], at(17_000)));
    }

    #[test]
    fn what_was_there_before_is_no_message() {
        let mut c = Cover::default();
        assert!(!c.look(&[1], SECOND) && !c.look(&[1], 2 * SECOND));
        assert!(c.look(&[1, 2], 3 * SECOND));
    }

    /// `GAME=<window title> cargo test --release -p rustysteel-capture lies_over -- --ignored --nocapture`
    #[test]
    #[ignore = "looks at a window of this PC for ten seconds"]
    fn what_lies_over_a_window() {
        let title = windows::core::HSTRING::from(std::env::var("GAME").unwrap());
        let mut last = None;
        let start = std::time::Instant::now();
        while start.elapsed().as_secs() < 10 {
            // SAFETY: plain calls.
            let (now, took) = unsafe {
                let game = FindWindowW(None, &title).unwrap();
                let t = std::time::Instant::now();
                (above(game), t.elapsed())
            };
            if last.as_ref() != Some(&now) {
                println!("{:?}: {now:x?}, asked in {took:?}", start.elapsed());
                last = Some(now);
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    }

    #[test]
    fn sizes_of_messages() {
        let r = |left, top, right, bottom| RECT { left, top, right, bottom };
        let game = r(0, 0, 2560, 1440);
        assert!(fits(r(2150, 1200, 2540, 1390), game));
        assert!(!fits(game, game), "an overlay");
        assert!(!fits(r(2560, 0, 3000, 400), game), "on another screen");
        assert!(!fits(r(0, 0, 10, 10), game));
    }
}
