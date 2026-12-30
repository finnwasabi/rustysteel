//! Makes the virtual channels, and takes them away. That needs an administrator, so the app starts itself once more for it.
use rustysteel_audio::{cables, device, driver, heirs};
use rustysteel_common::log;
use std::{
    io,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use windows::{
    core::{w, HSTRING, PCWSTR},
    Win32::{
        Foundation::CloseHandle,
        System::Threading::{GetExitCodeProcess, WaitForSingleObject},
        UI::{
            Shell::{ShellExecuteExW, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW},
            WindowsAndMessaging::SW_HIDE,
        },
    },
};

pub const DRIVER: &str = "--driver";
/// Our own channels, see `rustysteel_audio::cables`. The uninstaller uses the second one, too.
const MAKE: &str = "make";
const UNMAKE: &str = "unmake";
/// Sonar's driver, from the copy that this program keeps
const INSTALL: &str = "install";
const SWITCH: &str = "switch-sonar";
/// Asks whether Sonar's channels are here without SteelSeries GG, so that nobody else would take them away. Needs no rights.
const ORPHANS: &str = "orphans";
/// Longest time for Windows to install the driver, and for the user to say yes
const PATIENCE: Duration = Duration::from_secs(120);

/// The part with the rights. Returns the exit code.
pub fn run(what: &str, dir: PathBuf) -> i32 {
    let result = match what {
        MAKE => cables::install(),
        UNMAKE => cables::remove(),
        INSTALL | SWITCH => restore_driver(&dir, what == SWITCH),
        ORPHANS if driver::installed() && !crate::gg::installed() => return 0,
        ORPHANS => return 1,
        "remove" => driver::remove().map_err(Into::into),
        _ => Err(io::Error::new(io::ErrorKind::InvalidInput, "nothing that this does")),
    };
    match result {
        Ok(restart) => {
            log!("driver: {what} done{}", if restart { ", Windows wants a restart" } else { "" });
            0
        }
        Err(e) => {
            log!("driver: {what}: {e}");
            e.raw_os_error().filter(|c| *c != 0).unwrap_or(1)
        }
    }
}

/// Makes our own channels when the drivers for that are here, or else puts those of Sonar back.
pub fn install(dir: &Path) -> io::Result<()> {
    if cables::possible() {
        return run_as_administrator(MAKE, dir);
    }
    restore(dir)
}

pub fn missing_backup() -> io::Error {
    io::Error::new(
        io::ErrorKind::NotFound,
        "The saved Sonar driver is missing. Reinstall SteelSeries GG, enable Sonar and wait for RustySteel to save its driver.",
    )
}

pub fn restore(dir: &Path) -> io::Result<()> {
    if !driver::kept(dir) {
        return Err(missing_backup());
    }
    run_as_administrator(INSTALL, dir)
}

pub fn switch_to_sonar(dir: &Path) -> io::Result<()> {
    if !driver::kept(dir) {
        return Err(missing_backup());
    }
    run_as_administrator(SWITCH, dir)
}

/// Takes our own channels away.
pub fn remove(dir: &Path) -> io::Result<()> {
    run_as_administrator(UNMAKE, dir)
}

fn run_as_administrator(what: &str, dir: &Path) -> io::Result<()> {
    let exe = HSTRING::from(std::env::current_exe()?.as_os_str());
    let args = HSTRING::from(format!("{DRIVER} {what} \"{}\"", dir.display()));
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS,
        lpVerb: w!("runas"),
        lpFile: PCWSTR(exe.as_ptr()),
        lpParameters: PCWSTR(args.as_ptr()),
        nShow: SW_HIDE.0,
        ..Default::default()
    };
    let mut code = 0;
    // SAFETY: the strings live through the call, and the process handle is closed once.
    unsafe {
        ShellExecuteExW(&mut info)?;
        WaitForSingleObject(info.hProcess, PATIENCE.as_millis() as u32);
        let read = GetExitCodeProcess(info.hProcess, &mut code);
        let _ = CloseHandle(info.hProcess);
        read?;
    }
    if code != 0 {
        return Err(io::Error::from_raw_os_error(code as i32));
    }
    Ok(())
}

/// Windows builds the sound devices a moment after the driver has started.
fn wait() -> io::Result<()> {
    let end = Instant::now() + Duration::from_secs(10);
    while !device::sonar_ready()? {
        if Instant::now() > end {
            return Err(io::Error::new(io::ErrorKind::TimedOut, "Sonar channels are not ready"));
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    // They come one after the other.
    std::thread::sleep(Duration::from_millis(500));
    Ok(())
}

/// A failed or incomplete install must leave the working Steam channels in place.
fn restore_driver(dir: &Path, replace_own: bool) -> io::Result<bool> {
    let _com = device::Com::new()?;
    let mut restart = false;
    if !device::sonar_ready()? {
        restart = driver::install(dir)?;
    }
    wait()?;
    if let Err(e) = heirs::effects(dir) {
        log!("driver: effects of other programs: {e}");
    }
    if replace_own {
        restart |= cables::remove()?;
    }
    Ok(restart)
}
