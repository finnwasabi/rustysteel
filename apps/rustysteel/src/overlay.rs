//! The small panel over everything else that shows a volume change or a saved clip. It takes no clicks and no focus,
//! and its window only exists while something is shown.
use rustysteel_common::{config::General, locale, log, named};
use std::{
    sync::{
        mpsc::{channel, Receiver, RecvTimeoutError, Sender},
        Mutex, OnceLock,
    },
    time::{Duration, Instant},
};
use windows::{
    core::{w, Result, HSTRING, PCWSTR},
    Win32::{
        Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM},
        Graphics::{
            Direct2D::{Common::*, *},
            DirectWrite::*,
            Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
            Gdi::*,
        },
        System::{LibraryLoader::GetModuleHandleW, Registry::*},
        UI::{HiDpi::*, WindowsAndMessaging::*},
    },
};
use windows_numerics::Vector2;

#[derive(Debug, Clone, PartialEq)]
pub enum Note {
    Volume { channel: u32, volume: f32, muted: bool },
    Clip { title: String, detail: String, good: bool },
}

const WIDTH: f32 = 320.0;
const HEIGHT: f32 = 76.0;
/// Room for the shadow
const EDGE: f32 = 20.0;
const FADE: Duration = Duration::from_millis(140);
const FRAME: Duration = Duration::from_millis(15);

struct Shown {
    note: Note,
    light: bool,
    place: String,
    language: &'static str,
}

/// Shows a note, in place of the one that is there.
pub fn show(note: Note, look: &General) {
    static LINE: OnceLock<Mutex<Sender<Shown>>> = OnceLock::new();
    let light = is_light(look);
    let line = LINE.get_or_init(|| {
        let (tx, rx) = channel();
        named("overlay", move || run(&rx));
        Mutex::new(tx)
    });
    let _ = line.lock().unwrap_or_else(|e| e.into_inner()).send(Shown {
        note,
        light,
        place: look.panel.clone(),
        language: locale::configured(look),
    });
}

/// The window and the overlay should agree even before the web page has loaded.
pub(crate) fn is_light(look: &General) -> bool {
    match look.theme.as_str() {
        "light" => return true,
        "dark" => return false,
        _ => {}
    }
    let mut value = 0u32;
    let mut size = 4u32;
    // SAFETY: the buffer and its size belong together.
    let r = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"),
            w!("AppsUseLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut value).cast()),
            Some(&mut size),
        )
    };
    r.is_ok() && value != 0
}

fn run(line: &Receiver<Shown>) {
    // SAFETY: only changes how this thread sees sizes.
    unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    while let Ok(first) = line.recv() {
        if let Err(e) = present(line, first) {
            log!("overlay: {e}");
        }
    }
}

/// From the first note until the last one has faded.
fn present(line: &Receiver<Shown>, first: Shown) -> Result<()> {
    let panel = Panel::new(&first.place)?;
    let mut now = first;
    panel.draw(&now)?;
    let mut born = Instant::now();
    let mut last = Instant::now();
    let mut alpha = -1.0;
    loop {
        let stay = Duration::from_millis(if matches!(now.note, Note::Clip { .. }) { 3200 } else { 1400 });
        let part = |d: Duration| (d.as_secs_f32() / FADE.as_secs_f32()).min(1.0);
        let out = last.elapsed().saturating_sub(stay);
        if part(out) >= 1.0 {
            return Ok(());
        }
        let want = part(born.elapsed()) * (1.0 - part(out));
        if want != alpha {
            alpha = want;
            panel.place(alpha)?;
        }
        // Nothing moves while it is fully there, so sleep until it has to go.
        let wait = if alpha < 1.0 {
            FRAME
        } else {
            stay.saturating_sub(last.elapsed()).max(FRAME).min(Duration::from_millis(100))
        };
        match line.recv_timeout(wait) {
            Ok(n) => {
                if !out.is_zero() {
                    born = Instant::now() - FADE.mul_f32(alpha);
                }
                last = Instant::now();
                if n.note != now.note || n.light != now.light {
                    now = n;
                    panel.draw(&now)?;
                    alpha = -1.0;
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return Ok(()),
        }
        panel.pump();
    }
}

struct Panel {
    window: HWND,
    memory: HDC,
    bitmap: HBITMAP,
    old: HGDIOBJ,
    size: SIZE,
    at: POINT,
    scale: f32,
    target: ID2D1DCRenderTarget,
    write: IDWriteFactory,
}

impl Drop for Panel {
    fn drop(&mut self) {
        // SAFETY: made in `new` on this thread and not used after this.
        unsafe {
            SelectObject(self.memory, self.old);
            let _ = DeleteObject(self.bitmap.into());
            let _ = DeleteDC(self.memory);
            let _ = DestroyWindow(self.window);
        }
    }
}

extern "system" fn proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    // SAFETY: forwards the untouched arguments.
    unsafe { DefWindowProcW(h, m, w, l) }
}

fn colour(rgb: u32, a: f32) -> D2D1_COLOR_F {
    let c = |s: u32| ((rgb >> s) & 255) as f32 / 255.0;
    D2D1_COLOR_F {
        r: c(16),
        g: c(8),
        b: c(0),
        a,
    }
}

impl Panel {
    fn new(place: &str) -> Result<Self> {
        // SAFETY: plain window, bitmap and Direct2D setup on this thread. Class name and procedure are static.
        unsafe {
            let inst: HINSTANCE = GetModuleHandleW(None)?.into();
            let class = WNDCLASSW {
                lpfnWndProc: Some(proc),
                hInstance: inst,
                lpszClassName: w!("RustySteelOverlay"),
                ..Default::default()
            };
            RegisterClassW(&class); // fails the second time, which is fine
            let mut monitor = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            // The screen that is looked at, not always the first one.
            let on = MonitorFromWindow(GetForegroundWindow(), MONITOR_DEFAULTTOPRIMARY);
            GetMonitorInfoW(on, &mut monitor).ok()?;
            let (mut dpi, mut same) = (96, 96);
            let _ = GetDpiForMonitor(on, MDT_EFFECTIVE_DPI, &mut dpi, &mut same);
            let scale = dpi as f32 / 96.0;
            let px = |v: f32| (v * scale).round() as i32;
            let size = SIZE {
                cx: px(WIDTH + 2.0 * EDGE),
                cy: px(HEIGHT + 2.0 * EDGE),
            };
            let r = monitor.rcWork;
            let gap = px(28.0);
            let at = POINT {
                x: match place {
                    p if p.ends_with("left") => r.left + gap,
                    p if p.ends_with("right") => r.right - size.cx - gap,
                    _ => (r.left + r.right - size.cx) / 2,
                },
                y: if place.starts_with("top") {
                    r.top + gap
                } else {
                    r.bottom - size.cy - gap
                },
            };
            let window = CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
                class.lpszClassName,
                PCWSTR::null(),
                WS_POPUP,
                at.x,
                at.y,
                size.cx,
                size.cy,
                None,
                None,
                Some(inst),
                None,
            )?;
            let memory = CreateCompatibleDC(None);
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: size.cx,
                    biHeight: -size.cy,
                    biPlanes: 1,
                    biBitCount: 32,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits = std::ptr::null_mut();
            let bitmap = CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0)?;
            let old = SelectObject(memory, bitmap.into());
            let d2d: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let target = d2d.CreateDCRenderTarget(&D2D1_RENDER_TARGET_PROPERTIES {
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: dpi as f32,
                dpiY: dpi as f32,
                ..Default::default()
            })?;
            Ok(Self {
                window,
                memory,
                bitmap,
                old,
                size,
                at,
                scale,
                target,
                write: DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?,
            })
        }
    }

    fn draw(&self, s: &Shown) -> Result<()> {
        let (ground, line, ink, dim, track) = if s.light {
            (0xffffff, 0xd9d9d9, 0x161616, 0x585858, 0xcccccc)
        } else {
            (0x282828, 0x3a3a3a, 0xf0f0f0, 0xb1b1b1, 0x454545)
        };
        let t = &self.target;
        let rect = |x: f32, y: f32, w: f32, h: f32| D2D_RECT_F {
            left: EDGE + x,
            top: EDGE + y,
            right: EDGE + x + w,
            bottom: EDGE + y + h,
        };
        let round = |r: D2D_RECT_F, radius: f32| D2D1_ROUNDED_RECT {
            rect: r,
            radiusX: radius,
            radiusY: radius,
        };
        // SAFETY: every object belongs to this thread, and drawing ends before the bitmap is used again.
        unsafe {
            let all = RECT {
                left: 0,
                top: 0,
                right: self.size.cx,
                bottom: self.size.cy,
            };
            t.BindDC(self.memory, &all)?;
            t.BeginDraw();
            t.Clear(None);
            t.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            let brush = |rgb: u32, a: f32| t.CreateSolidColorBrush(&colour(rgb, a), None);
            let shadow = brush(0, if s.light { 0.014 } else { 0.035 })?;
            for i in 1..=14 {
                let e = i as f32;
                t.FillRoundedRectangle(&round(rect(-e, 4.0 - e, WIDTH + 2.0 * e, HEIGHT + 2.0 * e), 12.0 + e), &shadow);
            }
            let panel = round(rect(0.5, 0.5, WIDTH - 1.0, HEIGHT - 1.0), 12.0);
            t.FillRoundedRectangle(&panel, &brush(ground, 1.0)?);
            t.DrawRoundedRectangle(&panel, &brush(line, 1.0)?, 1.0, None);
            let text = |s: &str, size: f32, bold: bool, right: bool, r: D2D_RECT_F, b: &ID2D1SolidColorBrush| -> Result<()> {
                let weight = if bold { DWRITE_FONT_WEIGHT_SEMI_BOLD } else { DWRITE_FONT_WEIGHT_NORMAL };
                let f = self.write.CreateTextFormat(
                    w!("Segoe UI Variable Text"),
                    None,
                    weight,
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    size,
                    w!("en-us"),
                )?;
                f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
                f.SetTextAlignment(if right {
                    DWRITE_TEXT_ALIGNMENT_TRAILING
                } else {
                    DWRITE_TEXT_ALIGNMENT_LEADING
                })?;
                f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
                let trim = DWRITE_TRIMMING {
                    granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                    ..Default::default()
                };
                f.SetTrimming(&trim, &self.write.CreateEllipsisTrimmingSign(&f)?)?;
                t.DrawText(&HSTRING::from(s), &f, &r, b, D2D1_DRAW_TEXT_OPTIONS_CLIP, DWRITE_MEASURING_MODE_NATURAL);
                Ok(())
            };
            let (ink, dim) = (brush(ink, 1.0)?, brush(dim, 1.0)?);
            match &s.note {
                Note::Volume { channel, volume, muted } => {
                    // The same names and colours as in the window
                    let (name, dark, light) = match channel {
                        1 => ("Game", 0x5bd295, 0x0e8050),
                        2 => ("Mic", 0xeea743, 0x965d14),
                        3 => ("Chat", 0x7dbdfe, 0x276cba),
                        4 => ("Media", 0xfc90bd, 0xb13572),
                        5 => ("Aux", 0xbea7fb, 0x7750c1),
                        _ => ("Master", 0xf0f0f0, 0x161616),
                    };
                    text(name, 14.0, true, false, rect(20.0, 12.0, 160.0, 24.0), &ink)?;
                    let value = if *muted {
                        locale::text(s.language, "native.volume.muted", "Muted", &[])
                    } else {
                        format!("{:.0}", volume * 100.0)
                    };
                    text(
                        &value,
                        14.0,
                        true,
                        true,
                        rect(180.0, 12.0, WIDTH - 200.0, 24.0),
                        if *muted { &dim } else { &ink },
                    )?;
                    let width = WIDTH - 40.0;
                    t.FillRoundedRectangle(&round(rect(20.0, 47.0, width, 6.0), 3.0), &brush(track, 1.0)?);
                    let fill = brush(if s.light { light } else { dark }, if *muted { 0.35 } else { 1.0 })?;
                    if *volume > 0.0 {
                        t.FillRoundedRectangle(&round(rect(20.0, 47.0, (width * volume).max(6.0), 6.0), 3.0), &fill);
                    }
                }
                Note::Clip { title, detail, good } => {
                    let c = Vector2::new(EDGE + 38.0, EDGE + HEIGHT / 2.0);
                    let disc = D2D1_ELLIPSE {
                        point: c,
                        radiusX: 18.0,
                        radiusY: 18.0,
                    };
                    t.FillEllipse(&disc, &ink);
                    let paper = brush(ground, 1.0)?;
                    let stroke = |a: (f32, f32), b: (f32, f32)| {
                        t.DrawLine(Vector2::new(c.X + a.0, c.Y + a.1), Vector2::new(c.X + b.0, c.Y + b.1), &paper, 2.2, None);
                    };
                    if *good {
                        stroke((-6.5, 0.5), (-1.9, 5.1));
                        stroke((-2.7, 5.1), (6.7, -4.9));
                    } else {
                        stroke((-5.0, -5.0), (5.0, 5.0));
                        stroke((-5.0, 5.0), (5.0, -5.0));
                    }
                    text(title, 14.0, true, false, rect(70.0, 15.0, WIDTH - 90.0, 24.0), &ink)?;
                    text(detail, 12.0, false, false, rect(70.0, 37.0, WIDTH - 90.0, 22.0), &dim)?;
                }
            }
            t.EndDraw(None, None)
        }
    }

    /// Puts the picture on screen. It comes up a little while it appears.
    fn place(&self, alpha: f32) -> Result<()> {
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            SourceConstantAlpha: (alpha * 255.0) as u8,
            AlphaFormat: AC_SRC_ALPHA as u8,
            ..Default::default()
        };
        let at = POINT {
            x: self.at.x,
            y: self.at.y + ((1.0 - alpha) * 8.0 * self.scale) as i32,
        };
        // SAFETY: the bitmap is not being drawn to, and all pointers live through the calls.
        unsafe {
            UpdateLayeredWindow(
                self.window,
                None,
                Some(&at),
                Some(&self.size),
                Some(self.memory),
                Some(&POINT::default()),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            )?;
            let _ = ShowWindow(self.window, SW_SHOWNOACTIVATE);
        }
        Ok(())
    }

    fn pump(&self) {
        let mut m = MSG::default();
        // SAFETY: plain message loop of the window made on this thread.
        unsafe {
            while PeekMessageW(&mut m, Some(self.window), 0, 0, PM_REMOVE).as_bool() {
                DispatchMessageW(&m);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "to look at, shows the panel for a moment"]
    fn look() {
        for (theme, panel) in [("dark", "top-left"), ("light", "bottom-right")] {
            for note in [
                Note::Volume {
                    channel: 0,
                    volume: 0.62,
                    muted: false,
                },
                Note::Volume {
                    channel: 1,
                    volume: 0.45,
                    muted: true,
                },
                Note::Clip {
                    title: "VALORANT".into(),
                    detail: "Valorant Pro Preset".into(),
                    good: true,
                },
            ] {
                show(
                    note,
                    &General {
                        theme: theme.into(),
                        panel: panel.into(),
                        ..General::default()
                    },
                );
                std::thread::sleep(Duration::from_millis(1100));
            }
        }
    }
}
