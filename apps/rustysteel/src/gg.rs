//! Gets SteelSeries GG for people who never had it, because the driver of the channels comes with it. The installer is the one of
//! SteelSeries, from their own site, and the user goes through it. Nothing of it is part of this program.
use crate::{autostart, web};
use rustysteel_common::log;
use std::{
    fs, io,
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    path::{Path, PathBuf},
};
use windows::{
    core::{w, HSTRING, PCWSTR},
    Win32::{
        Foundation::{HANDLE, HWND},
        Security::{
            Cryptography::{CertGetNameStringW, CERT_NAME_SIMPLE_DISPLAY_TYPE},
            WinTrust::{
                WTHelperGetProvSignerFromChain, WTHelperProvDataFromStateData, WinVerifyTrust, WINTRUST_ACTION_GENERIC_VERIFY_V2, WINTRUST_DATA,
                WINTRUST_DATA_0, WINTRUST_FILE_INFO, WTD_CHOICE_FILE, WTD_REVOKE_NONE, WTD_STATEACTION_CLOSE, WTD_STATEACTION_VERIFY, WTD_UI_NONE,
            },
        },
        Storage::FileSystem::FILE_SHARE_READ,
        System::Registry::{RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_BINARY, RRF_RT_REG_SZ},
        UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL},
    },
};

const INSTALLER: &str = "https://steelseries.com/gg/downloads/gg/latest/windows";
/// The official redirect target verified for this release. Some networks refuse the
/// redirector. Keep the installer on the publisher's CDN and verify either download.
const CDN: &str = "https://engine.steelseriescdn.com/SteelSeriesGG126.0.0Setup.exe";
/// SteelSeries belongs to GN, and signs with that name today.
const MAKERS: [&str; 2] = ["GN Hearing A/S", "SteelSeries ApS"];
/// It has 422 MB now.
const LARGEST: u64 = 2 << 30;

pub fn installed() -> bool {
    let programs = PathBuf::from(std::env::var_os("ProgramFiles").unwrap_or_default());
    programs.join(r"SteelSeries\GG\SteelSeriesGG.exe").is_file()
}

/// Whether GG starts with Windows. Its own switch removes the value, and Task Manager leaves a note next to it.
pub fn starts() -> bool {
    let name = w!("SteelSeriesGG");
    let mut note = [0u8; 12];
    let mut size = note.len() as u32;
    // SAFETY: the buffer and its size belong together, and the names are static.
    unsafe {
        let run = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");
        if RegGetValueW(HKEY_LOCAL_MACHINE, run, name, RRF_RT_REG_SZ, None, None, None).is_err() {
            return false;
        }
        let approved = w!(r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run");
        let to = Some(note.as_mut_ptr().cast());
        let r = RegGetValueW(HKEY_LOCAL_MACHINE, approved, name, RRF_RT_REG_BINARY, None, to, Some(&mut size));
        r.is_err() || !autostart::switched_off(&note[..size as usize])
    }
}

/// Who has signed a program, when Windows trusts the signature. `file` is open, so that nobody can swap it meanwhile.
fn signer(path: &Path, file: &fs::File) -> io::Result<String> {
    let name = HSTRING::from(path.as_os_str());
    let mut info = WINTRUST_FILE_INFO {
        cbStruct: size_of::<WINTRUST_FILE_INFO>() as u32,
        pcwszFilePath: PCWSTR(name.as_ptr()),
        hFile: HANDLE(file.as_raw_handle()),
        ..Default::default()
    };
    let mut data = WINTRUST_DATA {
        cbStruct: size_of::<WINTRUST_DATA>() as u32,
        dwUIChoice: WTD_UI_NONE,
        fdwRevocationChecks: WTD_REVOKE_NONE,
        dwUnionChoice: WTD_CHOICE_FILE,
        Anonymous: WINTRUST_DATA_0 { pFile: &mut info },
        dwStateAction: WTD_STATEACTION_VERIFY,
        ..Default::default()
    };
    let mut action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
    // SAFETY: the structures live until the state is closed at the end, and nothing that hangs on the state is used after that.
    unsafe {
        let nobody = HWND(std::ptr::without_provenance_mut(usize::MAX)); // INVALID_HANDLE_VALUE: nobody is there to be asked
        let trust = WinVerifyTrust(nobody, &mut action, (&raw mut data).cast());
        let mut who = String::new();
        if trust == 0 {
            let all = WTHelperProvDataFromStateData(data.hWVTStateData);
            let first = if all.is_null() {
                std::ptr::null_mut()
            } else {
                WTHelperGetProvSignerFromChain(all, 0, false, 0)
            };
            if let Some(cert) = first.as_ref().filter(|s| s.csCertChain > 0).and_then(|s| s.pasCertChain.as_ref()) {
                let mut text = [0; 256];
                let n = CertGetNameStringW(cert.pCert, CERT_NAME_SIMPLE_DISPLAY_TYPE, 0, None, Some(&mut text)) as usize;
                who = String::from_utf16_lossy(&text[..n.saturating_sub(1)]);
            }
        }
        data.dwStateAction = WTD_STATEACTION_CLOSE;
        WinVerifyTrust(nobody, &mut action, (&raw mut data).cast());
        if trust != 0 {
            return Err(io::Error::from_raw_os_error(trust));
        }
        Ok(who)
    }
}

/// Opens a file that nobody can change until it is closed.
pub fn hold(path: &Path) -> io::Result<fs::File> {
    fs::OpenOptions::new().read(true).share_mode(FILE_SHARE_READ.0).open(path)
}

/// Where the installer lies while it is needed
fn place() -> PathBuf {
    std::env::temp_dir().join("RustySteel").join("SteelSeriesGG-setup.exe")
}

/// Downloads the installer and starts it. One that is here already, because the user has said no to Windows, is used again.
pub fn get(mut progress: impl FnMut(u64, u64) -> bool) -> io::Result<()> {
    let to = place();
    if !to.is_file() {
        fs::create_dir_all(to.parent().unwrap_or(&to))?;
        download([INSTALLER, CDN], &to, &mut progress)?;
    }
    start()
}

fn download(urls: [&str; 2], to: &Path, progress: &mut impl FnMut(u64, u64) -> bool) -> io::Result<()> {
    let [latest, direct] = urls;
    match web::save(latest, to, LARGEST, &mut *progress) {
        Ok(()) => return Ok(()),
        Err(e) if e.kind() == io::ErrorKind::Interrupted => return Err(e),
        Err(e) => log!("GG download: {e}. Trying the SteelSeries CDN"),
    }
    if !progress(0, 0) {
        return Err(io::Error::new(io::ErrorKind::Interrupted, "stopped"));
    }
    web::save(direct, to, LARGEST, progress)
}

/// Looks who made the installer, and starts it. Windows asks the user for the rights that it needs.
pub fn start() -> io::Result<()> {
    let to = place();
    let file = hold(&to)?;
    let who = signer(&to, &file).unwrap_or_else(|e| {
        log!("signature of the installer: {e}");
        String::new()
    });
    if !MAKERS.contains(&who.as_str()) {
        drop(file);
        tidy();
        log!("the installer is from {who:?}");
        return Err(io::Error::other("The file was not signed by SteelSeries, so it was deleted"));
    }
    log!("starting the installer of SteelSeries GG");
    if run(&to) {
        Ok(())
    } else {
        Err(io::Error::other("Windows was not allowed to start the installer"))
    }
}

fn run(what: &Path) -> bool {
    // SAFETY: the strings live through the call.
    let r = unsafe { ShellExecuteW(None, w!("open"), &HSTRING::from(what.as_os_str()), None, None, SW_SHOWNORMAL) };
    r.0 as usize > 32
}

/// Removes the installer. It fails while that still runs, and is tried again later.
pub fn tidy() {
    let _ = fs::remove_file(place());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_signature_says_who_made_a_program() {
        let own = std::env::current_exe().unwrap();
        assert!(signer(&own, &hold(&own).unwrap()).is_err(), "nobody signed this test");
        // Always there, and signed by itself instead of by a catalogue
        let edge = PathBuf::from(std::env::var_os("ProgramFiles(x86)").unwrap()).join(r"Microsoft\Edge\Application\msedge.exe");
        if edge.exists() {
            assert_eq!(signer(&edge, &hold(&edge).unwrap()).unwrap(), "Microsoft Corporation");
        }
    }

    #[test]
    fn a_held_file_cannot_be_changed() {
        let p = std::env::temp_dir().join(format!("rustysteel-hold-{}", std::process::id()));
        fs::write(&p, "a").unwrap();
        let held = hold(&p).unwrap();
        assert!(fs::write(&p, "b").is_err() && fs::remove_file(&p).is_err());
        drop(held);
        fs::remove_file(p).unwrap();
    }

    /// Reads the whole installer from the site of SteelSeries, and starts nothing.
    #[test]
    #[ignore]
    fn the_real_installer_is_accepted() {
        let to = std::env::temp_dir().join(format!("rustysteel-gg-{}.exe", std::process::id()));
        web::save(INSTALLER, &to, LARGEST, |_, _| true).unwrap();
        let who = signer(&to, &hold(&to).unwrap()).unwrap();
        fs::remove_file(to).unwrap();
        assert!(MAKERS.contains(&who.as_str()), "{who}");
    }

    #[test]
    fn a_refused_download_retries_once_and_stop_cancels_it() {
        let at = web::tests::serve(vec![("/cdn", vec![7; 1024])], 4);
        let urls = [format!("{at}/refused"), format!("{at}/cdn")];
        let urls = urls.each_ref().map(String::as_str);
        let to = std::env::temp_dir().join(format!("rustysteel-retry-{}", std::process::id()));
        let mut calls = vec![];
        download(urls, &to, &mut |done, all| {
            calls.push((done, all));
            true
        })
        .unwrap();
        assert_eq!(calls.first(), Some(&(0, 0)));
        assert_eq!(calls.last(), Some(&(1024, 1024)));
        assert_eq!(fs::read(&to).unwrap(), vec![7; 1024]);
        assert!(signer(&to, &hold(&to).unwrap()).is_err());
        fs::remove_file(&to).unwrap();
        for pair in [urls, [urls[1], urls[0]]] {
            let err = download(pair, &to, &mut |_, _| false).unwrap_err();
            assert_eq!(err.kind(), io::ErrorKind::Interrupted);
            assert!(!to.exists());
        }
    }

    /// Exercise the actual CDN with a refused first request. Never run the installer.
    #[test]
    #[ignore]
    fn the_real_cdn_installer_is_accepted_after_a_403() {
        let at = web::tests::serve(vec![], 1);
        let to = std::env::temp_dir().join(format!("rustysteel-cdn-{}.exe", std::process::id()));
        let mut reset = false;
        download([&format!("{at}/refused"), CDN], &to, &mut |done, _| {
            reset |= done == 0;
            true
        })
        .unwrap();
        assert!(reset);
        let who = signer(&to, &hold(&to).unwrap()).unwrap();
        println!("Verified {} bytes from {who}", fs::metadata(&to).unwrap().len());
        fs::remove_file(to).unwrap();
        assert!(MAKERS.contains(&who.as_str()), "{who}");
    }
}
