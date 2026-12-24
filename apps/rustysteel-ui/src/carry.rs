//! The clip in the hand while it is dragged: a small card that hangs from the mouse, swings when it is moved, and flies back to
//! where it was when nobody takes it. Windows can only show a stiff picture, so this is a window of its own, through which the
//! mouse still reaches the programs below. It has a thread of its own too, because the thread of the window is busy until the drop.
use rustysteel_common::{log, named};
use std::{
    sync::{
        atomic::{AtomicU8, Ordering::Relaxed},
        Arc,
    },
    thread::JoinHandle,
    time::Instant,
};
use windows::{
    core::{w, Result},
    Win32::{
        Foundation::{COLORREF, HWND, POINT, SIZE},
        Graphics::{
            Dwm::DwmFlush,
            Gdi::{
                CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, SelectObject, AC_SRC_ALPHA, AC_SRC_OVER, BITMAPINFO, BITMAPINFOHEADER,
                BLENDFUNCTION, DIB_RGB_COLORS, HBITMAP, HDC,
            },
        },
        UI::{
            HiDpi::{SetThreadDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2},
            WindowsAndMessaging::{
                CreateWindowExW, DestroyWindow, DispatchMessageW, GetCursorPos, PeekMessageW, ShowWindow, UpdateLayeredWindow, MSG, PM_REMOVE,
                SW_SHOWNOACTIVATE, ULW_ALPHA, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
            },
        },
    },
};

/// How it lies in the hand at rest, and the most that it swings, in radians
const REST: f32 = -0.05;
const SWING: f32 = 0.38;
/// Swing for each pixel a second
const PULL: f32 = 0.000_21;
/// Seconds that it takes to vanish at the place of the drop, and to fly back
const GONE: f32 = 0.18;
const BACK: f32 = 0.34;
/// A little of what is below stays visible.
const SOLID: f32 = 0.94;

/// A picture with the parts of its size at which it is held
pub struct Card {
    width: usize,
    height: usize,
    /// Blue, green, red and alpha, already multiplied by alpha
    pixels: Vec<[u8; 4]>,
    pub grab: (f32, f32),
    /// Left, top and width on the screen of the place that it comes from
    pub home: (f32, f32, f32),
    /// The user wants no motion.
    pub still: bool,
}

impl Card {
    /// `rows` are red, green, blue and alpha, as a page has them.
    pub fn new(width: usize, height: usize, rows: &[u8]) -> Option<Self> {
        let whole = width.checked_mul(height).filter(|n| (1..=4_000_000).contains(n))?;
        if rows.len() != whole * 4 {
            return None;
        }
        let pixels = rows.as_chunks::<4>().0.iter().map(|p| {
            let by = |v: u8| ((v as u32 * p[3] as u32 + 127) / 255) as u8;
            [by(p[2]), by(p[1]), by(p[0]), p[3]]
        });
        Some(Self {
            width,
            height,
            pixels: pixels.collect(),
            grab: (0.5, 0.5),
            home: (0.0, 0.0, width as f32),
            still: false,
        })
    }

    /// Side of a square that has room for it however it is turned
    fn room(&self, scale: f32) -> usize {
        ((self.width as f32).hypot(self.height as f32) * scale).ceil() as usize + 2
    }

    /// Paints it turned and scaled into the middle of a square.
    fn paint(&self, to: &mut [[u8; 4]], side: usize, turn: f32, scale: f32) {
        let (sin, cos) = (turn.sin() / scale, turn.cos() / scale);
        let half = side as f32 / 2.0;
        let (w, h) = (self.width as isize, self.height as isize);
        let at = |x: isize, y: isize| {
            if x < 0 || y < 0 || x >= w || y >= h {
                [0; 4]
            } else {
                self.pixels[(y * w + x) as usize]
            }
        };
        for (y, row) in to.chunks_exact_mut(side).enumerate() {
            let dy = y as f32 + 0.5 - half;
            let mut u = (0.5 - half) * cos + dy * sin + w as f32 / 2.0 - 0.5;
            let mut v = dy * cos - (0.5 - half) * sin + h as f32 / 2.0 - 0.5;
            for p in row {
                let (x, y) = (u.floor(), v.floor());
                let (fx, fy) = (u - x, v - y);
                let (x, y) = (x as isize, y as isize);
                *p = if x < -1 || y < -1 || x >= w || y >= h {
                    [0; 4]
                } else {
                    let (a, b, c, d) = (at(x, y), at(x + 1, y), at(x, y + 1), at(x + 1, y + 1));
                    std::array::from_fn(|i| {
                        let top = a[i] as f32 * (1.0 - fx) + b[i] as f32 * fx;
                        let low = c[i] as f32 * (1.0 - fx) + d[i] as f32 * fx;
                        (top * (1.0 - fy) + low * fy + 0.5) as u8
                    })
                };
                u += cos;
                v -= sin;
            }
        }
    }
}

/// Follows a goal like something on a spring.
struct Spring {
    at: f32,
    speed: f32,
    stiff: f32,
    damp: f32,
}

impl Spring {
    fn go(&mut self, goal: f32, time: f32) {
        // Small steps, or a late picture would make it fly off.
        let n = (time / 0.004).ceil().max(1.0);
        for _ in 0..n as u32 {
            self.speed += ((goal - self.at) * self.stiff - self.speed * self.damp) * time / n;
            self.at += self.speed * time / n;
        }
    }
}

const HELD: u8 = 0;
const TAKEN: u8 = 1;
const RETURNED: u8 = 2;

pub struct Carry {
    state: Arc<AtomicU8>,
    thread: Option<JoinHandle<()>>,
}

impl Carry {
    pub fn start(card: Card) -> Self {
        let state = Arc::new(AtomicU8::new(HELD));
        let s = state.clone();
        let thread = named("carry", move || {
            if let Err(e) = carry(&card, &s) {
                log!("the dragged clip is not shown: {e}");
            }
        });
        Self { state, thread: Some(thread) }
    }

    /// Lets go. The answer ends when the card is gone.
    pub fn end(mut self, taken: bool) -> JoinHandle<()> {
        self.state.store(if taken { TAKEN } else { RETURNED }, Relaxed);
        self.thread.take().expect("only taken here")
    }
}

/// The window, and the picture that is painted for it
struct Pane {
    window: HWND,
    dc: HDC,
    bitmap: HBITMAP,
    bits: *mut [u8; 4],
    /// Side of the picture
    most: usize,
}

impl Pane {
    fn new(most: usize) -> Result<Self> {
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: most as i32,
                biHeight: -(most as i32),
                biPlanes: 1,
                biBitCount: 32,
                ..Default::default()
            },
            ..Default::default()
        };
        // SAFETY: plain calls. Everything that was made is released by the drop, or here when a later part fails.
        unsafe {
            let dc = CreateCompatibleDC(None);
            let mut bits = std::ptr::null_mut();
            let bitmap = CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0).inspect_err(|_| {
                let _ = DeleteDC(dc);
            })?;
            SelectObject(dc, bitmap.into());
            let mut p = Self {
                window: HWND::default(),
                dc,
                bitmap,
                bits: bits.cast(),
                most,
            };
            let style = WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE;
            p.window = CreateWindowExW(style, w!("Static"), None, WS_POPUP, 0, 0, 0, 0, None, None, None, None)?;
            let _ = ShowWindow(p.window, SW_SHOWNOACTIVATE);
            Ok(p)
        }
    }

    /// Shows the card with its middle at a place of the screen.
    fn show(&mut self, card: &Card, buffer: &mut Vec<[u8; 4]>, (x, y): (f32, f32), turn: f32, scale: f32, alpha: f32) -> Result<()> {
        let side = card.room(scale).min(self.most);
        buffer.resize(side * side, [0; 4]);
        card.paint(buffer, side, turn, scale);
        for (i, row) in buffer.chunks_exact(side).enumerate() {
            // SAFETY: the picture is `most` wide and high, `side` is not more than that, and Windows does not read it now.
            unsafe { self.bits.add(i * self.most).copy_from_nonoverlapping(row.as_ptr(), side) };
        }
        let half = side as f32 / 2.0;
        let place = POINT {
            x: (x - half).round() as i32,
            y: (y - half).round() as i32,
        };
        let size = SIZE {
            cx: side as i32,
            cy: side as i32,
        };
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            SourceConstantAlpha: (alpha.clamp(0.0, 1.0) * 255.0) as u8,
            AlphaFormat: AC_SRC_ALPHA as u8,
            ..Default::default()
        };
        // SAFETY: all values live through the call. The queue is emptied, so that nobody waits for this window.
        unsafe {
            let mut m = MSG::default();
            while PeekMessageW(&mut m, None, 0, 0, PM_REMOVE).as_bool() {
                DispatchMessageW(&m);
            }
            UpdateLayeredWindow(
                self.window,
                None,
                Some(&place),
                Some(&size),
                Some(self.dc),
                Some(&POINT::default()),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            )
        }
    }
}

impl Drop for Pane {
    fn drop(&mut self) {
        // SAFETY: made in `new`, on this thread, and not used after this.
        unsafe {
            if !self.window.is_invalid() {
                let _ = DestroyWindow(self.window);
            }
            let _ = DeleteDC(self.dc);
            let _ = DeleteObject(self.bitmap.into());
        }
    }
}

fn mouse() -> (f32, f32) {
    let mut p = POINT::default();
    // SAFETY: the point lives through the call. Where it fails, for example on the lock screen, the card stays in the corner.
    let _ = unsafe { GetCursorPos(&mut p) };
    (p.x as f32, p.y as f32)
}

/// From where the mouse holds it to its middle
fn middle(card: &Card, (x, y): (f32, f32), turn: f32, scale: f32) -> (f32, f32) {
    let (dx, dy) = (
        (0.5 - card.grab.0) * card.width as f32 * scale,
        (0.5 - card.grab.1) * card.height as f32 * scale,
    );
    let (sin, cos) = turn.sin_cos();
    (x + dx * cos - dy * sin, y + dx * sin + dy * cos)
}

fn carry(card: &Card, state: &AtomicU8) -> Result<()> {
    // SAFETY: for this thread only.
    unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    let first = (card.home.2 / card.width as f32).clamp(0.2, 3.0);
    let mut pane = Pane::new(card.room(first.max(1.0) * 1.15))?;
    let mut buffer = vec![];
    let mut size = Spring {
        at: first,
        speed: 0.0,
        stiff: 340.0,
        damp: 25.0,
    };
    let mut turn = Spring {
        at: 0.0,
        speed: 0.0,
        stiff: 170.0,
        damp: 13.0,
    };
    let (mut last, mut then) = (mouse(), Instant::now());
    let mut pace = 0.0;
    let mut step = || {
        // SAFETY: waits for the next picture of the screen.
        if unsafe { DwmFlush() }.is_err() {
            std::thread::sleep(std::time::Duration::from_millis(8));
        }
        let time = then.elapsed().as_secs_f32().clamp(0.001, 0.05);
        then = Instant::now();
        time
    };
    while state.load(Relaxed) == HELD {
        let time = step();
        let now = mouse();
        // The mouse moves in jumps, and the hand does not.
        pace += ((now.0 - last.0) / time - pace) * (1.0 - (-time / 0.04).exp());
        last = now;
        if card.still {
            (size.at, turn.at) = (1.0, 0.0);
        } else {
            size.go(1.0, time);
            turn.go(REST + (pace * PULL).clamp(-SWING, SWING), time);
        }
        let place = middle(card, now, turn.at, size.at);
        pane.show(card, &mut buffer, place, turn.at, size.at, SOLID)?;
    }
    if card.still {
        return Ok(());
    }
    let from = middle(card, mouse(), turn.at, size.at);
    let taken = state.load(Relaxed) == TAKEN;
    let high = card.home.2 * card.height as f32 / card.width as f32;
    let home = (card.home.0 + card.home.2 / 2.0, card.home.1 + high / 2.0);
    let mut done = 0.0;
    while done < 1.0 {
        done = (done + step() / if taken { GONE } else { BACK }).min(1.0);
        if taken {
            // Into the place where it was dropped
            let scale = size.at * (1.0 - 0.4 * done * done);
            pane.show(card, &mut buffer, from, turn.at, scale, SOLID * (1.0 - done))?;
        } else {
            let e = 1.0 - (1.0 - done).powi(3);
            let mix = |a: f32, b: f32| a + (b - a) * e;
            let place = (mix(from.0, home.0), mix(from.1, home.1));
            pane.show(card, &mut buffer, place, turn.at * (1.0 - e), mix(size.at, first), 1.0)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn card() -> Card {
        let rows: Vec<u8> = (0..20 * 10).flat_map(|i| [i as u8, 100, 200, 255]).collect();
        Card::new(20, 10, &rows).unwrap()
    }

    #[test]
    fn a_card_that_does_not_move_is_the_picture() {
        let c = card();
        let mut to = vec![[9; 4]; 24 * 24];
        c.paint(&mut to, 24, 0.0, 1.0);
        assert_eq!(to[0], [0; 4]);
        for y in 0..10 {
            for x in 0..20 {
                assert_eq!(to[(y + 7) * 24 + x + 2], [200, 100, (y * 20 + x) as u8, 255]);
            }
        }
    }

    #[test]
    fn half_a_turn_puts_it_upside_down() {
        let c = card();
        let mut to = vec![[9; 4]; 24 * 24];
        c.paint(&mut to, 24, std::f32::consts::PI, 1.0);
        assert!(to[7 * 24 + 2][2].abs_diff(199) <= 1);
        assert!(to[16 * 24 + 21][2] <= 1);
    }

    #[test]
    fn bad_pictures_are_refused() {
        assert!(Card::new(20, 10, &[0; 4]).is_none());
        assert!(Card::new(0, 10, &[]).is_none());
        assert!(Card::new(usize::MAX, 2, &[]).is_none());
    }

    #[test]
    fn a_late_picture_does_not_throw_it_away() {
        let mut s = Spring {
            at: 0.0,
            speed: 0.0,
            stiff: 340.0,
            damp: 25.0,
        };
        for _ in 0..40 {
            s.go(1.0, 0.05);
            assert!(s.at.abs() < 1.3);
        }
        assert!((s.at - 1.0).abs() < 0.001);
    }

    /// Where the mouse holds it stays below the mouse, however it hangs.
    #[test]
    fn it_hangs_from_the_mouse() {
        let mut c = card();
        c.grab = (0.25, 0.0);
        assert_eq!(middle(&c, (100.0, 100.0), 0.0, 2.0), (110.0, 110.0));
        let (x, y) = middle(&c, (100.0, 100.0), std::f32::consts::FRAC_PI_2, 2.0);
        assert!((x - 90.0).abs() < 0.001 && (y - 110.0).abs() < 0.001);
    }
}
