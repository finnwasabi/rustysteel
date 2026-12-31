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
        UI::WindowsAndMessaging::{GetForegroundWindow, IsIconic, IsWindowVisible},
    },
};

const MAX_EDGE: i32 = 240;
const MAX_MONITORS: usize = 16;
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

fn monitors() -> Vec<(String, RECT)> {
    extern "system" fn each(monitor: HMONITOR, _: HDC, _: *mut RECT, data: LPARAM) -> BOOL {
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        // SAFETY: the output is initialized and the vector is alive throughout synchronous enumeration.
        unsafe {
            if GetMonitorInfoW(monitor, (&raw mut info).cast()).as_bool() {
                let id = String::from_utf16_lossy(&info.szDevice).trim_end_matches('\0').to_owned();
                (*(data.0 as *mut Vec<(String, RECT)>)).push((id, info.monitorInfo.rcMonitor));
            }
        }
        BOOL(1)
    }
    let mut displays: Vec<(String, RECT)> = Vec::new();
    // SAFETY: the callback runs synchronously, only while displays is live.
    if unsafe { EnumDisplayMonitors(None, None, Some(each), LPARAM(&raw mut displays as isize)) }.as_bool() {
        displays.sort_by(|a, b| a.0.cmp(&b.0));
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
fn permitted(window: &WebviewWindow, link: &State<super::Link>) -> bool {
    let Ok(hwnd) = window.hwnd() else {
        return false;
    };
    // SAFETY: no preconditions. Do not start a snapshot on a locked/other desktop or after the UI loses focus.
    let focused = || unsafe { GetForegroundWindow() == hwnd && IsWindowVisible(hwnd).as_bool() && !IsIconic(hwnd).as_bool() };
    if !focused() || !normal_desktop() {
        return false;
    }
    // Query authoritative config and ephemeral manual mode, not a stale browser cache.
    let enabled = match super::ask(link.clone(), Request::GetConfig) {
        Ok(Response::Config { config, .. }) if config.capture.enabled => true,
        Ok(Response::Config { .. }) => {
            matches!(super::ask(link.clone(), Request::Status), Ok(Response::Status { status }) if status.manual_desktop_capture)
        }
        _ => false,
    };
    enabled && focused() && normal_desktop()
}

/// Only called by the explicit Preview button. One response contains length-prefixed BMPs in requested order;
/// zero length means disconnected or inaccessible. Never substitute another monitor for an exact ID.
#[tauri::command(async)]
pub fn monitor_previews(window: WebviewWindow, link: State<super::Link>, ids: Vec<String>, token: u64) -> Result<tauri::ipc::Response, String> {
    let _guard = REQUEST.try_lock().map_err(|_| "Preview already in progress")?;
    if token == 0 || ids.is_empty() || ids.len() > MAX_MONITORS || ids.iter().any(|id| id.is_empty() || id.len() > 256) {
        return Err("Invalid monitor list".into());
    }
    let allowed = || CANCELLED.load(Relaxed) != token && permitted(&window, &link);
    if !allowed() {
        return Err("Preview unavailable".into());
    }
    let displays = monitors();
    let mut result = Vec::new();
    for id in ids {
        if !allowed() || monitors() != displays {
            return Err("Preview unavailable".into());
        }
        let bytes = displays
            .iter()
            .find(|(name, _)| name == &id)
            .and_then(|(_, rect)| thumbnail(*rect))
            .unwrap_or_default();
        result.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
        result.extend_from_slice(&bytes);
    }
    if !allowed() || monitors() != displays {
        return Err("Preview unavailable".into());
    }
    Ok(tauri::ipc::Response::new(result))
}

/// Stop a pending batch before its next screen; a completed GDI copy cannot be interrupted.
#[tauri::command]
pub fn cancel_monitor_previews(token: u64) {
    CANCELLED.store(token, Relaxed);
}

#[cfg(test)]
mod tests {
    use super::*;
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
