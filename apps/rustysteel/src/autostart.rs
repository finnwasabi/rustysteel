//! "Start with Windows" through the current user's Run key, and the way back to sound when this program ends without a goodbye.
use rustysteel_audio::takeover;
use rustysteel_common::{instance, log, single::Single};
use std::{
    path::Path,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};
use windows::{
    core::{w, HSTRING, PCWSTR},
    Win32::{
        Foundation::{CloseHandle, ERROR_FILE_NOT_FOUND, STATUS_CONTROL_C_EXIT},
        System::{
            Recovery::{RegisterApplicationRestart, RESTART_NO_HANG, RESTART_NO_PATCH, RESTART_NO_REBOOT},
            Registry::{RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW, HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_BINARY},
            Threading::{GetExitCodeProcess, OpenProcess, WaitForSingleObject, INFINITE, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE},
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
pub fn switched_off(data: &[u8]) -> bool {
    data.first().is_some_and(|b| b % 2 == 1)
}

/// Whether Windows has to give the channels back at the next sign-in, should this program not get to it.
fn needed(taken: bool, starts: bool, refused: impl FnOnce() -> bool) -> bool {
    taken && (!starts || refused())
}

/// Without this program the channels are silent. After a power cut nobody would play them, unless it starts with Windows. After
/// a crash or the end from Task Manager, `guard` does what is needed.
#[derive(Default)]
pub struct Rescue {
    /// What was last written
    now: Option<bool>,
    /// The channels were ours at the last look.
    taken: bool,
    guard: Option<Child>,
}

/// Waits next to the app, with its process id behind this.
pub const GUARD: &str = "--guard";
/// Time for whoever starts the program again by himself, and Windows does that after some crashes
const OTHERS: Duration = Duration::from_secs(3);
/// A program that crashes again within this time is not started again.
const CALM: Duration = Duration::from_secs(10 * 60);
/// Its date is when the program was last started after a crash.
const STARTED: &str = "restarted";

/// How the end of the app has to be answered
pub enum Duty {
    Nothing,
    Repair,
    Restart,
}

/// Waits for the app to end, and says what to do then. Almost always it has given the channels back itself.
pub fn guard(pid: u32, name: &str, dir: &Path) -> Duty {
    let code = wait(pid);
    let since = Instant::now();
    while takeover::taken(dir) {
        if let Ok(None) = Single::acquire(name) {
            break; // somebody runs, and sees to it
        }
        if since.elapsed() < OTHERS {
            std::thread::sleep(Duration::from_millis(100));
        } else if code.is_some_and(crashed) && calm(dir) {
            return Duty::Restart;
        } else {
            return Duty::Repair;
        }
    }
    Duty::Nothing
}

/// The exit code of a process, once it has ended
fn wait(pid: u32) -> Option<u32> {
    // SAFETY: the handle is ours, and closed once.
    unsafe {
        let p = OpenProcess(PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut code = 0;
        WaitForSingleObject(p, INFINITE);
        let r = GetExitCodeProcess(p, &mut code);
        let _ = CloseHandle(p);
        r.ok().map(|()| code)
    }
}

/// A panic of Rust, or an exception. Task Manager leaves a 1.
fn crashed(code: u32) -> bool {
    code == 101 || code >= 0xC000_0000 && code != STATUS_CONTROL_C_EXIT.0 as u32
}

/// The last start after a crash was long ago. Notes that there is one now.
fn calm(dir: &Path) -> bool {
    let file = dir.join(STARTED);
    let last = std::fs::metadata(&file).and_then(|m| m.modified());
    // A date in the future comes from a clock that was wrong.
    if last.is_ok_and(|t| t.elapsed().is_ok_and(|e| e < CALM)) {
        return false;
    }
    std::fs::write(&file, "").is_ok()
}

/// Starts the app the way that Windows does after a crash.
pub fn start_again() -> std::io::Result<()> {
    launch(&["--again"]).map(drop)
}

/// Nothing of ours is handed on, because it would stay open for as long as the other one runs.
fn launch(args: &[&str]) -> std::io::Result<Child> {
    let mut c = Command::new(std::env::current_exe()?);
    c.args(args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()
}

impl Rescue {
    /// Cheap to call again and again. `starts` is the setting. Copies for tests leave the registry alone.
    pub fn keep(&mut self, taken: bool, starts: bool) {
        if taken != self.taken {
            self.dismiss();
            self.taken = taken;
            if taken {
                // Not in the job of our other processes, which ends together with us.
                let guard = launch(&[GUARD, &std::process::id().to_string()]);
                self.guard = guard.map_err(|e| log!("nobody gives the channels back after a crash: {e}")).ok();
            }
        }
        self.write(taken, starts);
    }

    /// Ends the guard.
    pub fn dismiss(&mut self) {
        if let Some(mut g) = self.guard.take() {
            let _ = g.kill();
            let _ = g.wait();
        }
    }

    /// The part of `keep` that is for the next start of Windows
    pub fn write(&mut self, taken: bool, starts: bool) {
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
    fn only_a_crash_is_followed_by_a_start() {
        assert!(crashed(101) && crashed(0xC000_0005) && crashed(0xC000_0409));
        assert!(!crashed(0) && !crashed(1), "Task Manager");
        let dir = std::env::temp_dir().join(format!("rustysteel-calm-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert!(calm(&dir));
        assert!(!calm(&dir), "only once in a while");
        let f = std::fs::File::options().write(true).open(dir.join(STARTED)).unwrap();
        f.set_modified(std::time::SystemTime::now() - CALM).unwrap();
        assert!(calm(&dir));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_guard_sees_how_a_process_ends() {
        let mut c = Command::new("cmd").args(["/c", "ping -n 2 127.0.0.1 >nul & exit 7"]).spawn().unwrap();
        assert_eq!(wait(c.id()), Some(7));
        c.wait().unwrap();
        assert_eq!(wait(u32::MAX), None);
    }

    #[test]
    fn task_manager_switch() {
        assert!(switched_off(&[3, 0, 0, 0, 1, 2, 3, 4, 5, 6, 7, 8]));
        assert!(!switched_off(&[2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]));
        assert!(!switched_off(&[6]) && switched_off(&[7]) && !switched_off(&[]));
    }
}
