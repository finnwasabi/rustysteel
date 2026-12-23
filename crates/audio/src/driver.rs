//! The driver of the virtual channels: keeps a copy of the package, and puts it back when SteelSeries GG is gone.
//!
//! The package is signed by Microsoft and stands on its own. Nothing of it is part of this program: the copy comes from the
//! driver store of this computer. Sonar's effect is a package of its own, and is not needed.
use rustysteel_common::log;
use std::{
    fs, io,
    path::{Path, PathBuf},
};
use windows::{
    core::{Result, HSTRING, PCWSTR},
    Win32::{
        Devices::DeviceAndDriverInstallation::{
            DiUninstallDevice, SetupDiCallClassInstaller, SetupDiCreateDeviceInfoList, SetupDiCreateDeviceInfoW, SetupDiDestroyDeviceInfoList,
            SetupDiEnumDeviceInfo, SetupDiGetClassDevsW, SetupDiGetDeviceRegistryPropertyW, SetupDiSetDeviceRegistryPropertyW,
            UpdateDriverForPlugAndPlayDevicesW, DICD_GENERATE_ID, DIF_REGISTERDEVICE, GUID_DEVCLASS_MEDIA, HDEVINFO, INSTALLFLAG_FORCE,
            SETUP_DI_GET_CLASS_DEVS_FLAGS, SPDRP_HARDWAREID, SP_DEVINFO_DATA,
        },
        Foundation::HWND,
        System::SystemInformation::GetSystemDirectoryW,
    },
};

/// Folder of the copy, inside the data folder of the app
pub const FOLDER: &str = "driver";
const HARDWARE: &str = r"ROOT\VEN_SSGG&DEV_0001";
const PACKAGE: &str = "steelseries-sonar-vad.inf_amd64_";
const INF: &str = "SteelSeries-Sonar-VAD.inf";
const FILES: [&str; 3] = [INF, "SteelSeries-Sonar-VAD.sys", "SteelSeries-Sonar-VAD.cat"];

/// True when the folder holds the whole package
pub fn kept(dir: &Path) -> bool {
    FILES.iter().all(|f| dir.join(FOLDER).join(f).is_file())
}

/// Copies the package out of the driver store when it is there and differs from the copy. Returns true for a new copy.
pub fn keep(dir: &Path) -> io::Result<bool> {
    let Some(from) = store()? else { return Ok(false) };
    let to = dir.join(FOLDER);
    let same = |f: &&str| fs::read(from.join(f)).ok().is_some_and(|b| fs::read(to.join(f)).ok() == Some(b));
    if FILES.iter().all(same) {
        return Ok(false);
    }
    // Finished under another name first, so that a half written copy never takes the place of a good one.
    let fresh = dir.join("driver.new");
    let _ = fs::remove_dir_all(&fresh);
    fs::create_dir_all(&fresh)?;
    for f in FILES {
        fs::copy(from.join(f), fresh.join(f))?;
    }
    if to.exists() {
        fs::remove_dir_all(&to)?;
    }
    fs::rename(&fresh, &to)?;
    Ok(true)
}

/// The newest package in the driver store
fn store() -> io::Result<Option<PathBuf>> {
    let mut path = [0; 260];
    // SAFETY: the buffer is passed with its length.
    let n = unsafe { GetSystemDirectoryW(Some(&mut path)) } as usize;
    let all = PathBuf::from(String::from_utf16_lossy(&path[..n.min(path.len())])).join(r"DriverStore\FileRepository");
    let mut found: Vec<_> = fs::read_dir(all)?
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().to_ascii_lowercase().starts_with(PACKAGE))
        .map(|e| e.path())
        .filter(|p| FILES.iter().all(|f| p.join(f).is_file()))
        .collect();
    found.sort_by_key(|p| p.join(INF).metadata().and_then(|m| m.modified()).ok());
    Ok(found.pop())
}

/// Devices of a set, closed with this value
struct Set(HDEVINFO);

impl Drop for Set {
    fn drop(&mut self) {
        // SAFETY: the set is ours and not used again.
        let _ = unsafe { SetupDiDestroyDeviceInfoList(self.0) };
    }
}

fn blank() -> SP_DEVINFO_DATA {
    SP_DEVINFO_DATA {
        cbSize: size_of::<SP_DEVINFO_DATA>() as u32,
        ..Default::default()
    }
}

/// Hardware id as Windows stores it: a list with one entry
fn list_of(s: &str) -> Vec<u8> {
    s.encode_utf16().chain([0, 0]).flat_map(u16::to_le_bytes).collect()
}

/// Every device of our driver, also those that are not started
fn devices() -> Result<(Set, Vec<SP_DEVINFO_DATA>)> {
    // SAFETY: every buffer is passed with its size and lives through the call.
    unsafe {
        let set = Set(SetupDiGetClassDevsW(
            Some(&GUID_DEVCLASS_MEDIA),
            PCWSTR::null(),
            None,
            SETUP_DI_GET_CLASS_DEVS_FLAGS(0),
        )?);
        let mut found = vec![];
        for i in 0.. {
            let mut d = blank();
            if SetupDiEnumDeviceInfo(set.0, i, &mut d).is_err() {
                break;
            }
            let mut id = [0; 512];
            if SetupDiGetDeviceRegistryPropertyW(set.0, &d, SPDRP_HARDWAREID, None, Some(&mut id), None).is_ok() {
                let wide: Vec<u16> = id.as_chunks().0.iter().map(|b| u16::from_le_bytes(*b)).collect();
                let text = String::from_utf16_lossy(&wide);
                if text.split('\0').next().is_some_and(|s| s.eq_ignore_ascii_case(HARDWARE)) {
                    found.push(d);
                }
            }
        }
        Ok((set, found))
    }
}

/// True when Windows knows the device, whoever installed it
pub fn installed() -> bool {
    devices().is_ok_and(|(_, d)| !d.is_empty())
}

/// Creates the device when there is none, and gives it the driver from the copy in `dir`. Needs an administrator.
/// Returns true when Windows wants a restart.
pub fn install(dir: &Path) -> io::Result<bool> {
    if !kept(dir) {
        return Err(io::Error::new(io::ErrorKind::NotFound, "there is no copy of the driver"));
    }
    let new = !installed();
    if new {
        create()?;
    }
    let inf = HSTRING::from(dir.join(FOLDER).join(INF).as_os_str());
    let mut restart = Default::default();
    // SAFETY: the strings live through the call.
    let done = unsafe { UpdateDriverForPlugAndPlayDevicesW(None, &HSTRING::from(HARDWARE), &inf, INSTALLFLAG_FORCE, Some(&mut restart)) };
    if let Err(e) = done {
        // An empty device would only be in the way of the next try.
        if new {
            if let Err(e) = remove() {
                log!("the empty device stays: {e}");
            }
        }
        return Err(e.into());
    }
    Ok(restart.as_bool())
}

fn create() -> Result<()> {
    // SAFETY: the set and the record belong together and live through the calls.
    unsafe {
        let set = Set(SetupDiCreateDeviceInfoList(Some(&GUID_DEVCLASS_MEDIA), None)?);
        let mut d = blank();
        SetupDiCreateDeviceInfoW(
            set.0,
            &HSTRING::from("MEDIA"),
            &GUID_DEVCLASS_MEDIA,
            PCWSTR::null(),
            None,
            DICD_GENERATE_ID,
            Some(&mut d),
        )?;
        SetupDiSetDeviceRegistryPropertyW(set.0, &mut d, SPDRP_HARDWAREID, Some(&list_of(HARDWARE)))?;
        SetupDiCallClassInstaller(DIF_REGISTERDEVICE, set.0, Some(&d))
    }
}

/// Takes the device away. The package stays in the driver store. Needs an administrator. Returns true when Windows wants a
/// restart.
pub fn remove() -> Result<bool> {
    let (set, all) = devices()?;
    let mut any = false;
    for d in &all {
        let mut restart = Default::default();
        // SAFETY: the record belongs to the set, which is still open.
        unsafe {
            DiUninstallDevice(HWND::default(), set.0, d, 0, Some(&mut restart))?;
        }
        any |= restart.as_bool();
    }
    Ok(any)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_half_copy_does_not_count() {
        let dir = std::env::temp_dir().join(format!("rustysteel-driver-{}", std::process::id()));
        fs::create_dir_all(dir.join(FOLDER)).unwrap();
        for f in FILES {
            assert!(!kept(&dir));
            fs::write(dir.join(FOLDER).join(f), "x").unwrap();
        }
        assert!(kept(&dir));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn hardware_id_ends_twice() {
        assert_eq!(list_of("A"), [65, 0, 0, 0, 0, 0]);
    }
}
