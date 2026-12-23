//! What a running program calls itself.
use std::{
    collections::HashMap,
    path::Path,
    sync::{Mutex, OnceLock},
};
use windows::{
    core::{HSTRING, PWSTR},
    Win32::{
        Foundation::CloseHandle,
        Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW},
        System::Threading::{OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION},
    },
};

/// `Google Chrome` for `chrome.exe`. The file is only read the first time.
pub fn name(pid: u32) -> Option<String> {
    static KNOWN: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();
    let path = path(pid)?;
    let mut known = KNOWN.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner());
    if let Some(n) = known.get(&path) {
        return Some(n.clone());
    }
    let stem = || Path::new(&path).file_stem().unwrap_or_default().to_string_lossy().into_owned();
    let name = description(&path).filter(|d| !d.is_empty()).unwrap_or_else(stem);
    known.insert(path, name.clone());
    Some(name)
}

pub fn path(pid: u32) -> Option<String> {
    let mut b = [0u16; 1024];
    let mut n = b.len() as u32;
    // SAFETY: the buffer and its length belong together, and the handle is closed here.
    unsafe {
        let p = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let r = QueryFullProcessImageNameW(p, PROCESS_NAME_WIN32, PWSTR(b.as_mut_ptr()), &mut n);
        let _ = CloseHandle(p);
        r.ok()?;
    }
    Some(String::from_utf16_lossy(&b[..n as usize]))
}

/// The file description, in the first language that the file has.
fn description(path: &str) -> Option<String> {
    let path = HSTRING::from(path);
    // SAFETY: Windows writes at most `size` bytes, and the pointers it returns stay inside `data`, which lives to the end.
    unsafe {
        let size = GetFileVersionInfoSizeW(&path, None);
        let mut data = vec![0u8; size as usize];
        GetFileVersionInfoW(&path, None, size, data.as_mut_ptr().cast()).ok()?;
        let query = |key: &str| {
            let (mut p, mut n) = (std::ptr::null_mut(), 0);
            let found = VerQueryValueW(data.as_ptr().cast(), &HSTRING::from(key), &mut p, &mut n).as_bool();
            (found && n > 0 && !p.is_null()).then_some((p.cast::<u16>(), n as usize))
        };
        let (l, n) = query(r"\VarFileInfo\Translation")?;
        if n < 4 {
            return None;
        }
        let (language, page) = (l.read_unaligned(), l.add(1).read_unaligned());
        let (text, n) = query(&format!(r"\StringFileInfo\{language:04x}{page:04x}\FileDescription"))?;
        let text = String::from_utf16_lossy(std::slice::from_raw_parts(text, n));
        Some(text.trim_end_matches('\0').trim().to_string())
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn names() {
        assert_eq!(super::description(r"C:\Windows\explorer.exe").as_deref(), Some("Windows Explorer"));
        assert_eq!(super::description(r"C:\Windows\nothing.exe"), None);
        assert!(super::name(std::process::id()).unwrap().starts_with("rustysteel"));
    }
}
