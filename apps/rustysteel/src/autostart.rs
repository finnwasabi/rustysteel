//! "Start with Windows" through the current user's Run key.
use rustysteel_common::instance;
use windows::{
    core::{w, HSTRING, PCWSTR},
    Win32::{
        Foundation::ERROR_FILE_NOT_FOUND,
        System::Registry::{RegDeleteKeyValueW, RegSetKeyValueW, HKEY_CURRENT_USER, REG_SZ},
    },
};

const RUN: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");

pub fn apply(on: bool) -> std::io::Result<()> {
    let name = HSTRING::from(format!("RustySteelGG{}", instance()));
    let exe = std::env::current_exe()?;
    let data: Vec<u16> = format!("\"{}\"", exe.display()).encode_utf16().chain([0]).collect();
    // SAFETY: all strings are null terminated and outlive the calls, the size is in bytes.
    let r = unsafe {
        if on {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                RUN,
                &name,
                REG_SZ.0,
                Some(data.as_ptr().cast()),
                (data.len() * 2) as u32,
            )
        } else {
            RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN, &name)
        }
    };
    if !on && r == ERROR_FILE_NOT_FOUND {
        return Ok(());
    }
    Ok(r.ok()?)
}
