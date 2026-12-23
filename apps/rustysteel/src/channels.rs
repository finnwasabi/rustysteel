//! Installs the driver of the virtual channels. That needs an administrator, so the app starts itself once more for it.
use rustysteel_audio::{device, driver, heirs};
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
/// Longest time for Windows to install the driver, and for the user to say yes
const PATIENCE: Duration = Duration::from_secs(120);

/// The part with the rights: `install` or `remove`. Returns the exit code.
pub fn run(what: &str, dir: PathBuf) -> i32 {
    let result = match what {
        "install" => driver::install(&dir).inspect(|_| {
            if let Err(e) = inherit(&dir) {
                log!("driver: effects of other programs: {e}");
            }
        }),
        "remove" => driver::remove().map_err(Into::into),
        _ => Err(io::Error::new(io::ErrorKind::InvalidInput, "install or remove")),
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

/// Installs the driver from the copy in `dir`, and waits until the channels are there.
pub fn install(dir: &Path) -> io::Result<()> {
    if !driver::kept(dir) {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "There is no copy of the channels on this computer. Install SteelSeries GG once, open RustySteel, and it keeps one.",
        ));
    }
    let exe = HSTRING::from(std::env::current_exe()?.as_os_str());
    let args = HSTRING::from(format!("{DRIVER} install \"{}\"", dir.display()));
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
    while !device::list()?.iter().any(device::Device::is_virtual) && device::hidden()?.is_empty() {
        if Instant::now() > end {
            return Err(io::Error::new(io::ErrorKind::TimedOut, "no channels yet"));
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    // They come one after the other.
    std::thread::sleep(Duration::from_millis(500));
    Ok(())
}

/// The channels are there, so what goes wrong here is no reason to say that the driver was not installed.
fn inherit(dir: &Path) -> io::Result<()> {
    let _com = device::Com::new()?;
    wait()?;
    heirs::effects(dir)?;
    Ok(())
}
