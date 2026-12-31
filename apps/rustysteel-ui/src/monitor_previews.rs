//! Explicit, transient monitor snapshots. No recorder, file, timer or full-size buffer.
use rustysteel_common::ipc::{Request, Response};
use std::{
    mem::{size_of, size_of_val},
    sync::{
        atomic::{AtomicU64, Ordering::Relaxed},
        Mutex,
    },
};
use tauri::{State, WebviewWindow};
use windows::{
    core::BOOL,
    Win32::{
        Foundation::{HANDLE, LPARAM, RECT},
        Graphics::Gdi::{
            CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, EnumDisplayMonitors, GdiFlush, GetDC, GetMonitorInfoW, ReleaseDC,
            SelectObject, SetStretchBltMode, StretchBlt, BITMAPINFO, BITMAPINFOHEADER, CAPTUREBLT, COLORONCOLOR, DIB_RGB_COLORS, HDC, HMONITOR,
            MONITORINFOEXW, ROP_CODE, SRCCOPY,
        },
        System::StationsAndDesktops::{
            CloseDesktop, GetUserObjectInformationW, OpenInputDesktop, DESKTOP_CONTROL_FLAGS, DESKTOP_READOBJECTS, UOI_NAME,
        },
        UI::WindowsAndMessaging::{GetForegroundWindow, IsIconic, IsWindowVisible, MONITORINFOF_PRIMARY},
    },
};

const MAX_EDGE: i32 = 240;
static REQUEST: Mutex<()> = Mutex::new(());
static CANCELLED: AtomicU64 = AtomicU64::new(0);

fn thumbnail_size(width: i32, height: i32) -> Option<(i32, i32)> {
    if width <= 0 || height <= 0 {
        return None;
    }
    let edge = width.max(height);
    if edge <= MAX_EDGE {
        return Some((width, height));
    }
    let small = |n| (i64::from(n) * i64::from(MAX_EDGE) / i64::from(edge)).max(1) as i32;
    Some((small(width), small(height)))
}

#[derive(PartialEq)]
struct Display {
    id: String,
    rect: RECT,
    primary: bool,
}

fn monitors() -> Vec<Display> {
    extern "system" fn each(monitor: HMONITOR, _: HDC, _: *mut RECT, data: LPARAM) -> BOOL {
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        // SAFETY: the output is initialized and the vector is alive throughout synchronous enumeration.
        unsafe {
            if GetMonitorInfoW(monitor, (&raw mut info).cast()).as_bool() {
                let id = String::from_utf16_lossy(&info.szDevice).trim_end_matches('\0').to_owned();
                (*(data.0 as *mut Vec<Display>)).push(Display {
                    id,
                    rect: info.monitorInfo.rcMonitor,
                    primary: info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY != 0,
                });
            }
        }
        BOOL(1)
    }
    let mut displays: Vec<Display> = Vec::new();
    // SAFETY: the callback runs synchronously, only while displays is live.
    if unsafe { EnumDisplayMonitors(None, None, Some(each), LPARAM(&raw mut displays as isize)) }.as_bool() {
        displays.sort_by(|a, b| a.id.cmp(&b.id));
        displays
    } else {
        Vec::new()
    }
}

/// BMP uses opaque BGRX pixels. The header is formed explicitly, no codec or full-screen allocation.
fn bmp(width: i32, height: i32, pixels: &[u8]) -> Vec<u8> {
    let mut file = Vec::with_capacity(54 + pixels.len());
    file.extend_from_slice(b"BM");
    file.extend_from_slice(&(54 + pixels.len() as u32).to_le_bytes());
    file.extend_from_slice(&0u32.to_le_bytes());
    file.extend_from_slice(&54u32.to_le_bytes());
    file.extend_from_slice(&40u32.to_le_bytes());
    file.extend_from_slice(&width.to_le_bytes());
    file.extend_from_slice(&(-height).to_le_bytes());
    file.extend_from_slice(&1u16.to_le_bytes());
    file.extend_from_slice(&32u16.to_le_bytes());
    file.extend_from_slice(&0u32.to_le_bytes());
    file.extend_from_slice(&(pixels.len() as u32).to_le_bytes());
    file.extend_from_slice(&[0; 16]);
    file.extend_from_slice(pixels);
    file
}

fn thumbnail(rect: RECT) -> Option<Vec<u8>> {
    let (width, height) = (rect.right.checked_sub(rect.left)?, rect.bottom.checked_sub(rect.top)?);
    let (w, h) = thumbnail_size(width, height)?;
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h,
            biPlanes: 1,
            biBitCount: 32,
            ..Default::default()
        },
        ..Default::default()
    };
    // SAFETY: all handles are local and released on every path; the initialized DIB stays selected/alive until copying finishes.
    // Stretch directly to the bounded DIB, never allocate the full-size screen. GdiFlush synchronizes before reading.
    unsafe {
        let screen = GetDC(None);
        if screen.0.is_null() {
            return None;
        }
        let result = (|| {
            let dc = CreateCompatibleDC(Some(screen));
            if dc.0.is_null() {
                return None;
            }
            let out = (|| {
                let mut bits = std::ptr::null_mut();
                let bitmap = CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
                let previous = SelectObject(dc, bitmap.into());
                let saved = !previous.0.is_null() && previous.0 as isize != -1;
                let result = if saved
                    && !bits.is_null()
                    && SetStretchBltMode(dc, COLORONCOLOR) != 0
                    && StretchBlt(
                        dc,
                        0,
                        0,
                        w,
                        h,
                        Some(screen),
                        rect.left,
                        rect.top,
                        width,
                        height,
                        ROP_CODE(SRCCOPY.0 | CAPTUREBLT.0),
                    )
                    .as_bool()
                    && GdiFlush().as_bool()
                {
                    Some(bmp(w, h, std::slice::from_raw_parts(bits.cast::<u8>(), (w * h * 4) as usize)))
                } else {
                    None
                };
                if saved {
                    SelectObject(dc, previous);
                }
                let _ = DeleteObject(bitmap.into());
                result
            })();
            let _ = DeleteDC(dc);
            out
        })();
        ReleaseDC(None, screen);
        result
    }
}

/// Never capture the Windows lock/UAC/secure desktop, even in a focus race.
fn normal_desktop() -> bool {
    // SAFETY: the handle is local, the output buffer's byte size is correct, and it is closed on every path.
    unsafe {
        let Ok(desktop) = OpenInputDesktop(DESKTOP_CONTROL_FLAGS(0), false, DESKTOP_READOBJECTS) else {
            return false;
        };
        let mut name = [0u16; 128];
        let found = GetUserObjectInformationW(
            HANDLE(desktop.0),
            UOI_NAME,
            Some(name.as_mut_ptr().cast()),
            size_of_val(&name) as u32,
            None,
        )
        .is_ok();
        let _ = CloseDesktop(desktop);
        found && String::from_utf16_lossy(&name).trim_end_matches('\0').eq_ignore_ascii_case("Default")
    }
}
fn selected_monitor(ids: &[String], token: u64) -> Result<&str, String> {
    match ids {
        [id] if token != 0 && !id.is_empty() && id.len() <= 256 && !id.contains('\0') => Ok(id),
        _ => Err("Invalid selected monitor".into()),
    }
}

fn matches_selected(displays: &[Display], id: &str, configured: &str) -> bool {
    if configured.is_empty() {
        displays.iter().any(|d| d.primary && d.id == id)
    } else {
        configured == id
    }
}

fn permitted(window: &WebviewWindow, link: &State<super::Link>) -> Option<String> {
    let hwnd = window.hwnd().ok()?;
    // SAFETY: no preconditions. Do not start a snapshot on a locked/other desktop or after the UI loses focus.
    let focused = || unsafe { GetForegroundWindow() == hwnd && IsWindowVisible(hwnd).as_bool() && !IsIconic(hwnd).as_bool() };
    if !focused() || !normal_desktop() {
        return None;
    }
    // The main process checks config, manual recording phase and privacy
    // atomically under its state locks; this never starts a recording.
    let Ok(Response::ScreenPreviewAllowed {
        allowed: true,
        selected_screen: Some(configured),
    }) = super::ask(link.clone(), Request::ScreenPreviewAllowed)
    else {
        return None;
    };
    (focused() && normal_desktop()).then_some(configured)
}

/// One invocation, with permission, cancellation and topology rechecked before
/// returning. The same path accepts synthetic fixtures without touching a display.
fn snapshot(
    id: &str,
    displays: &[Display],
    mut permitted: impl FnMut() -> Option<String>,
    mut unchanged: impl FnMut() -> bool,
    mut cancelled: impl FnMut() -> bool,
    mut thumbnail: impl FnMut(RECT) -> Option<Vec<u8>>,
) -> Result<Vec<u8>, String> {
    let mut allowed = || {
        !cancelled() && permitted().is_some_and(|selected| matches_selected(displays, id, &selected)) && !cancelled() && unchanged() && !cancelled()
    };
    if !allowed() {
        return Err("Preview unavailable".into());
    }
    let bytes = displays.iter().find(|d| d.id == id).and_then(|d| thumbnail(d.rect)).unwrap_or_default();
    if !allowed() {
        return Err("Preview unavailable".into());
    }
    let mut result = Vec::with_capacity(4 + bytes.len());
    result.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
    result.extend_from_slice(&bytes);
    Ok(result)
}

/// Called once when the Capture dropdown opens or the committed display changes.
/// The existing wire format carries one length-prefixed BMP; zero length is unavailable.
#[tauri::command(async)]
pub fn monitor_previews(window: WebviewWindow, link: State<super::Link>, ids: Vec<String>, token: u64) -> Result<tauri::ipc::Response, String> {
    let _guard = REQUEST.try_lock().map_err(|_| "Preview already in progress")?;
    let id = selected_monitor(&ids, token)?;
    let displays = monitors();
    let bytes = snapshot(
        id,
        &displays,
        || permitted(&window, &link),
        || monitors() == displays,
        || CANCELLED.load(Relaxed) == token,
        thumbnail,
    )?;
    Ok(tauri::ipc::Response::new(bytes))
}

/// Cancel an in-flight snapshot; a GDI copy already in progress cannot be interrupted.
#[tauri::command]
pub fn cancel_monitor_previews(token: u64) {
    CANCELLED.store(token, Relaxed);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn request_accepts_only_one_exact_monitor() {
        let a = String::from("screen-a");
        assert_eq!(selected_monitor(std::slice::from_ref(&a), 1).unwrap(), "screen-a");
        assert!(selected_monitor(&[], 1).is_err());
        assert!(selected_monitor(&[a.clone(), a.clone()], 1).is_err());
        assert!(selected_monitor(&[a], 0).is_err());
        for id in [String::new(), "a\0b".into(), "a".repeat(257)] {
            assert!(selected_monitor(&[id], 1).is_err());
        }
    }

    fn display(id: &str, primary: bool, left: i32) -> Display {
        Display {
            id: id.into(),
            rect: RECT {
                left,
                top: 0,
                right: left + 1920,
                bottom: 1080,
            },
            primary,
        }
    }

    #[test]
    fn selection_matches_config_or_current_primary_without_fallback() {
        let displays = [display("screen-a", true, 0), display("screen-b", false, -1920)];
        assert!(matches_selected(&displays, "screen-b", "screen-b"));
        assert!(!matches_selected(&displays, "screen-a", "screen-b"));
        assert!(!matches_selected(&displays, "SCREEN-B", "screen-b"));
        assert!(matches_selected(&displays, "screen-a", ""));
        assert!(!matches_selected(&displays, "screen-b", ""));
        assert!(!matches_selected(&[], "screen-a", ""));
    }

    #[test]
    fn selected_snapshot_takes_one_small_image_only() {
        let displays = [display("a", true, 0), display("b", false, -1920)];
        let mut calls = 0;
        let result = snapshot(
            "b",
            &displays,
            || Some("b".into()),
            || true,
            || false,
            |rect| {
                assert_eq!(rect.left, -1920);
                calls += 1;
                Some(vec![7, 8, 9])
            },
        )
        .unwrap();
        assert_eq!(calls, 1);
        assert_eq!(result, [3, 0, 0, 0, 7, 8, 9]);
        assert_eq!(
            snapshot(
                "missing",
                &displays,
                || Some("missing".into()),
                || true,
                || false,
                |_| panic!("no fallback")
            )
            .unwrap(),
            [0; 4]
        );
        assert!(snapshot("a", &displays, || Some("b".into()), || true, || false, |_| panic!("not selected")).is_err());
        assert!(snapshot("a", &displays, || None, || true, || false, |_| panic!("not permitted")).is_err());
    }

    #[test]
    fn snapshot_discards_after_cancel_topology_or_selected_source_change() {
        use std::cell::Cell;
        let displays = [display("a", true, 0), display("b", false, 1920)];
        for change in 0..3 {
            let copied = Cell::new(false);
            let result = snapshot(
                "a",
                &displays,
                || Some(if change == 0 && copied.get() { "b" } else { "a" }.into()),
                || !(change == 1 && copied.get()),
                || change == 2 && copied.get(),
                |_| {
                    copied.set(true);
                    Some(vec![42])
                },
            );
            assert!(copied.get());
            assert!(result.is_err());
        }
    }

    #[test]
    fn thumbnail_size_fits_landscape() {
        assert_eq!(thumbnail_size(1920, 1080), Some((240, 135)));
    }

    #[test]
    fn thumbnail_size_fits_portrait() {
        assert_eq!(thumbnail_size(1080, 1920), Some((135, 240)));
    }

    #[test]
    fn thumbnail_size_fits_square() {
        assert_eq!(thumbnail_size(1000, 1000), Some((240, 240)));
        assert_eq!(thumbnail_size(241, 241), Some((240, 240)));
    }

    #[test]
    fn thumbnail_size_never_upscales() {
        for (width, height) in [(1, 1), (16, 16), (100, 50), (50, 100), (240, 135), (240, 240)] {
            assert_eq!(thumbnail_size(width, height), Some((width, height)), "{width}x{height}");
        }
    }

    #[test]
    fn thumbnail_size_handles_extreme_aspect_without_overflow() {
        assert_eq!(thumbnail_size(i32::MAX, 1), Some((240, 1)));
        assert_eq!(thumbnail_size(1, i32::MAX), Some((1, 240)));
        assert_eq!(thumbnail_size(i32::MAX, i32::MAX), Some((240, 240)));
    }

    #[test]
    fn thumbnail_size_rejects_invalid_dimensions() {
        for (width, height) in [
            (0, 0),
            (0, 1080),
            (1920, 0),
            (-1, 1080),
            (1920, -1),
            (-1920, -1080),
            (i32::MIN, 1),
            (1, i32::MIN),
            (i32::MIN, i32::MIN),
        ] {
            assert_eq!(thumbnail_size(width, height), None, "{width}x{height}");
        }
    }
    #[test]
    fn bitmap_header_matches_bounded_top_down_pixels() {
        let image = bmp(2, 1, &[1, 2, 3, 0, 4, 5, 6, 0]);
        assert_eq!(&image[..2], b"BM");
        assert_eq!(u32::from_le_bytes(image[2..6].try_into().unwrap()) as usize, image.len());
        assert_eq!(i32::from_le_bytes(image[22..26].try_into().unwrap()), -1);
        assert_eq!(&image[54..], &[1, 2, 3, 0, 4, 5, 6, 0]);
    }
}
