//! "Start with Windows" through the current user's Run key, and the way back to sound when this program ends without a goodbye.
use rustysteel_common::{instance, log};
use windows::{
    core::{w, HSTRING, PCWSTR},
    Win32::{
        Foundation::ERROR_FILE_NOT_FOUND,
        System::{
            Recovery::{RegisterApplicationRestart, RESTART_NO_HANG, RESTART_NO_PATCH, RESTART_NO_REBOOT},
            Registry::{RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW, HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_BINARY},
        },
    },
};

const RUN: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");
/// Runs once at the next sign-in. Windows removes the value itself.
const ONCE: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\RunOnce");
/// What the user has switched off in Task Manager
const APPROVED: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run");
/// Gives the channels back when nobody plays them. Unlike `--quit` it leaves a program alone that runs.
pub const REPAIR: &str = "--repair";

fn name() -> HSTRING {
    HSTRING::from(format!("RustySteelGG{}", instance()))
}

/// Writes a value, or removes it.
fn set(key: PCWSTR, command: Option<String>) -> std::io::Result<()> {
    let name = name();
    // SAFETY: all strings are null terminated and outlive the calls, the size is in bytes.
    let r = unsafe {
        match &command {
            Some(c) => {
                let data: Vec<u16> = c.encode_utf16().chain([0]).collect();
                let size = (data.len() * 2) as u32;
                RegSetKeyValueW(HKEY_CURRENT_USER, key, &name, REG_SZ.0, Some(data.as_ptr().cast()), size)
            }
            None => RegDeleteKeyValueW(HKEY_CURRENT_USER, key, &name),
        }
    };
    if command.is_none() && r == ERROR_FILE_NOT_FOUND {
        return Ok(());
    }
    Ok(r.ok()?)
}

pub fn apply(on: bool) -> std::io::Result<()> {
    let exe = std::env::current_exe()?;
    set(RUN, on.then(|| format!("\"{}\"", exe.display())))
}

/// For the moment when the user switches it on. Task Manager has a switch of its own, which would win.
pub fn allow() -> std::io::Result<()> {
    set(APPROVED, None)
}

/// Whether Windows skips the program at sign-in, because of Task Manager
fn refused() -> bool {
    let mut data = [0u8; 12];
    let mut size = data.len() as u32;
    // SAFETY: the buffer and its size belong together, and the name lives through the call.
    let r = unsafe {
        let to = Some(data.as_mut_ptr().cast());
        RegGetValueW(HKEY_CURRENT_USER, APPROVED, &name(), RRF_RT_REG_BINARY, None, to, Some(&mut size))
    };
    r.is_ok() && switched_off(&data[..size as usize])
}

/// Windows does not document this value. The first byte is odd when the program is off, and a date follows.
fn switched_off(data: &[u8]) -> bool {
    data.first().is_some_and(|b| b % 2 == 1)
}

/// Whether Windows has to give the channels back at the next sign-in, should this program not get to it.
fn needed(taken: bool, starts: bool, refused: impl FnOnce() -> bool) -> bool {
    taken && (!starts || refused())
}

/// Without this program the channels are silent. After a power cut nobody would play them, unless it starts with Windows.
#[derive(Default)]
pub struct Rescue {
    /// What was last written
    now: Option<bool>,
}

impl Rescue {
    /// Cheap to call again and again. `starts` is the setting. Copies for tests leave the registry alone.
    pub fn keep(&mut self, taken: bool, starts: bool) {
        if !instance().is_empty() {
            return;
        }
        let on = needed(taken, starts, refused);
        if self.now == Some(on) {
            return;
        }
        self.now = Some(on);
        let done = std::env::current_exe().and_then(|exe| set(ONCE, on.then(|| format!("\"{}\" {REPAIR}", exe.display()))));
        if let Err(e) = done {
            log!("way back after a power cut: {e}");
        }
    }
}

/// Asks Windows to start the program again after a crash. It does so only after a minute of running, and may ask the user.
/// An ordinary end does not count, and neither does an update or a restart of the PC: those have their own ways.
pub fn after_a_crash() {
    if !instance().is_empty() {
        return;
    }
    // SAFETY: the string is static.
    if let Err(e) = unsafe { RegisterApplicationRestart(w!("--again"), RESTART_NO_HANG | RESTART_NO_PATCH | RESTART_NO_REBOOT) } {
        log!("no new start after a crash: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_repairs_only_what_nobody_else_would() {
        assert!(needed(true, false, || false));
        assert!(!needed(true, true, || false), "the program starts and does it");
        assert!(needed(true, true, || true), "Task Manager keeps it from starting");
        assert!(!needed(false, false, || true), "nothing is taken");
    }

    #[test]
    fn task_manager_switch() {
        assert!(switched_off(&[3, 0, 0, 0, 1, 2, 3, 4, 5, 6, 7, 8]));
        assert!(!switched_off(&[2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]));
        assert!(!switched_off(&[6]) && switched_off(&[7]) && !switched_off(&[]));
    }
}
