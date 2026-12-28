//! Gives files and pictures to other programs: clipboard, dragging, and the pages where clips are uploaded by hand.
use crate::carry::{Card, Carry};
use std::{
    io,
    os::windows::ffi::OsStrExt,
    path::{Path, PathBuf},
    thread::JoinHandle,
};
use windows::{
    core::{implement, w, Result, BOOL, HRESULT, HSTRING, PCWSTR},
    Win32::{
        Foundation::{GlobalFree, DRAGDROP_S_CANCEL, DRAGDROP_S_DROP, DRAGDROP_S_USEDEFAULTCURSORS, HANDLE, HGLOBAL, HWND, S_OK},
        Graphics::Gdi::{BITMAPINFOHEADER, BI_RGB},
        System::{
            Com::IDataObject,
            DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, RegisterClipboardFormatW, SetClipboardData},
            Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE},
            Ole::{DoDragDrop, IDropSource, IDropSource_Impl, CF_DIB, CF_HDROP, DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_NONE},
            SystemServices::{MK_LBUTTON, MK_RBUTTON, MODIFIERKEYS_FLAGS},
        },
        UI::{
            Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON, VK_RBUTTON},
            Shell::{BHID_DataObject, IShellItem, SHCreateItemFromParsingName, SHGetKnownFolderPath, ShellExecuteW, DROPFILES},
            WindowsAndMessaging::SW_SHOWNORMAL,
        },
    },
};

/// The clipboard while it is ours
struct Clipboard;

impl Clipboard {
    /// Takes the clipboard and empties it.
    fn take(owner: HWND) -> Result<Self> {
        // Another program may hold it for a moment.
        let mut tries = 0;
        // SAFETY: plain calls, closed again by the drop below.
        unsafe {
            while let Err(e) = OpenClipboard(Some(owner)) {
                tries += 1;
                if tries > 10 {
                    return Err(e);
                }
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            let c = Self;
            EmptyClipboard()?;
            Ok(c)
        }
    }

    fn put(&self, format: u32, parts: &[&[u8]]) -> Result<()> {
        let length = parts.iter().map(|p| p.len()).sum::<usize>();
        // SAFETY: the memory is as long as all parts together. Windows owns it once it is on the clipboard.
        unsafe {
            let h: HGLOBAL = GlobalAlloc(GMEM_MOVEABLE, length)?;
            let mut to = GlobalLock(h).cast::<u8>();
            if to.is_null() {
                let _ = GlobalFree(Some(h));
                return Err(windows::core::Error::from_thread());
            }
            for p in parts {
                to.copy_from_nonoverlapping(p.as_ptr(), p.len());
                to = to.add(p.len());
            }
            let _ = GlobalUnlock(h);
            SetClipboardData(format, Some(HANDLE(h.0))).inspect_err(|_| {
                let _ = GlobalFree(Some(h));
            })?;
        }
        Ok(())
    }
}

impl Drop for Clipboard {
    fn drop(&mut self) {
        // SAFETY: opened in `take`.
        let _ = unsafe { CloseClipboard() };
    }
}

fn bytes<T>(v: &T) -> &[u8] {
    // SAFETY: only used for the two plain structures of Windows below, which have no gaps.
    unsafe { std::slice::from_raw_parts((v as *const T).cast(), size_of::<T>()) }
}

/// Puts a file on the clipboard, like Explorer does.
pub fn copy_file(owner: HWND, path: &Path) -> Result<()> {
    let head = DROPFILES {
        pFiles: size_of::<DROPFILES>() as u32,
        fWide: true.into(),
        ..Default::default()
    };
    // The list ends with an empty name.
    let names: Vec<u8> = path.as_os_str().encode_wide().chain([0, 0]).flat_map(u16::to_le_bytes).collect();
    Clipboard::take(owner)?.put(CF_HDROP.0 as u32, &[bytes(&head), &names])
}

/// Puts a picture on the clipboard: as PNG, and as the kind that every program knows. `rows` are red, green, blue and alpha.
pub fn copy_picture(owner: HWND, png: &[u8], (w, h): (u32, u32), rows: &[u8]) -> Result<()> {
    let head = BITMAPINFOHEADER {
        biSize: size_of::<BITMAPINFOHEADER>() as u32,
        biWidth: w as i32,
        biHeight: h as i32,
        biPlanes: 1,
        biBitCount: 32,
        biCompression: BI_RGB.0,
        ..Default::default()
    };
    // From the lowest row up, blue first
    let turned: Vec<u8> = rows
        .chunks_exact(w as usize * 4)
        .rev()
        .flat_map(|r| r.as_chunks::<4>().0.iter().flat_map(|p| [p[2], p[1], p[0], 0]))
        .collect();
    let c = Clipboard::take(owner)?;
    // SAFETY: the name is a constant.
    c.put(unsafe { RegisterClipboardFormatW(w!("PNG")) }, &[png])?;
    c.put(CF_DIB.0 as u32, &[bytes(&head), &turned])
}

/// Tells Windows when a drag ends. The mouse pointer says whether a program takes the file.
#[implement(IDropSource)]
struct Hand;

impl IDropSource_Impl for Hand_Impl {
    fn QueryContinueDrag(&self, escape: BOOL, keys: MODIFIERKEYS_FLAGS) -> HRESULT {
        if escape.as_bool() {
            DRAGDROP_S_CANCEL
        } else if keys.0 & (MK_LBUTTON.0 | MK_RBUTTON.0) == 0 {
            DRAGDROP_S_DROP
        } else {
            S_OK
        }
    }

    fn GiveFeedback(&self, _: DROPEFFECT) -> HRESULT {
        DRAGDROP_S_USEDEFAULTCURSORS
    }
}

/// Lets the user drop a file on another program. Must run on the thread of the window while the mouse button is down, and comes
/// back when it is up. Answers whether somebody took the file, and what ends when the card is gone. `None` when no button is down.
pub fn drag(path: &Path, card: Card) -> Result<Option<(bool, JoinHandle<()>)>> {
    // SAFETY: plain shell calls on the thread of the window, where OLE is ready.
    unsafe {
        // Without a button it would be dropped at once on whatever is below the mouse.
        if [VK_LBUTTON, VK_RBUTTON].iter().all(|k| GetAsyncKeyState(k.0 as i32) >= 0) {
            return Ok(None);
        }
        let item: IShellItem = SHCreateItemFromParsingName(&HSTRING::from(path), None)?;
        let data: IDataObject = item.BindToHandler(None, &BHID_DataObject)?;
        let hand: IDropSource = Hand.into();
        let carry = Carry::start(card);
        let mut effect = DROPEFFECT_NONE;
        let taken = DoDragDrop(&data, &hand, DROPEFFECT_COPY, &mut effect) == DRAGDROP_S_DROP && effect != DROPEFFECT_NONE;
        Ok(Some((taken, carry.end(taken))))
    }
}

/// Where a clip is uploaded by hand
fn address(site: &str) -> Option<&'static str> {
    Some(match site {
        "youtube" => "https://www.youtube.com/upload",
        "reddit" => "https://www.reddit.com/submit",
        "x" => "https://x.com/compose/post",
        "facebook" => "https://www.facebook.com/",
        "gg" => "https://steelseries.com/gg",
        "rustysteel" => "https://github.com/finnwasabi/rustysteel",
        "news" => "https://github.com/finnwasabi/rustysteel/releases/latest",
        "issue" => "https://github.com/finnwasabi/rustysteel/issues/new/choose",
        "steam" => "https://store.steampowered.com/about/",
        "apps" => "ms-settings:appsfeatures",
        "startup" => "ms-settings:startupapps",
        "tiktok" => "https://www.tiktok.com/tiktokstudio/upload",
        _ => return None,
    })
}

/// Opens the page of a site in the browser of the user. Nothing is sent there.
pub fn open_site(site: &str) -> io::Result<()> {
    let url = address(site).ok_or_else(|| io::Error::other("unknown site"))?;
    open(&HSTRING::from(url))
}

/// Opens a file with the program that Windows has for it.
pub fn open(what: &HSTRING) -> io::Result<()> {
    // SAFETY: the texts live through the call.
    let r = unsafe { ShellExecuteW(None, w!("open"), what, PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL) };
    if r.0 as usize > 32 {
        Ok(())
    } else {
        Err(io::Error::other("Windows could not open it"))
    }
}

/// `Pictures\RustySteel`
pub fn pictures() -> io::Result<PathBuf> {
    use windows::Win32::{
        System::Com::CoTaskMemFree,
        UI::Shell::{FOLDERID_Pictures, KF_FLAG_DEFAULT},
    };
    // SAFETY: the text is copied before it is released.
    unsafe {
        let p = SHGetKnownFolderPath(&FOLDERID_Pictures, KF_FLAG_DEFAULT, None)?;
        let path = PathBuf::from(HSTRING::from_wide(p.as_wide()).to_os_string());
        CoTaskMemFree(Some(p.0.cast()));
        Ok(rustysteel_common::home(&path))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::{
        DataExchange::{GetClipboardData, IsClipboardFormatAvailable},
        Memory::GlobalSize,
        StationsAndDesktops::{CreateWindowStationW, GetProcessWindowStation, SetProcessWindowStation},
    };

    /// Runs with a clipboard of its own, so the one of the user stays as it is.
    #[test]
    fn files_and_pictures_on_the_clipboard() {
        // SAFETY: the station is only used by this process, and the memory is read while the clipboard is open.
        unsafe {
            let old = GetProcessWindowStation().unwrap();
            let own = CreateWindowStationW(PCWSTR::null(), 0, 0x37f, None).unwrap();
            SetProcessWindowStation(own).unwrap();
            let read = |format: u32| {
                OpenClipboard(None).unwrap();
                let h = HGLOBAL(GetClipboardData(format).unwrap().0);
                let data = std::slice::from_raw_parts(GlobalLock(h).cast::<u8>(), GlobalSize(h)).to_vec();
                let _ = GlobalUnlock(h);
                CloseClipboard().unwrap();
                data
            };
            let done = copy_file(HWND::default(), Path::new("C:\\a b\\ü.mp4"));
            let file = done.is_ok().then(|| read(CF_HDROP.0 as u32));
            let done2 = copy_picture(HWND::default(), b"png", (1, 2), &[1, 2, 3, 255, 4, 5, 6, 255]);
            let picture = done2.is_ok().then(|| read(CF_DIB.0 as u32));
            let left = IsClipboardFormatAvailable(CF_HDROP.0 as u32).is_ok();
            SetProcessWindowStation(old).unwrap();
            let file = file.expect("no file");
            let names: Vec<u16> = file[20..].as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).collect();
            assert!(String::from_utf16(&names).unwrap().starts_with("C:\\a b\\ü.mp4\0\0"));
            assert_eq!(picture.expect("no picture")[40..48], [6, 5, 4, 0, 3, 2, 1, 0]);
            assert!(!left, "the picture replaces the file");
        }
    }

    #[test]
    fn only_known_sites_are_opened() {
        assert!(open_site("https://example.com").is_err());
        assert!(address("youtube").is_some_and(|a| a.starts_with("https://")));
    }
}
