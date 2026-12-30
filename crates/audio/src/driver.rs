//! Drivers of virtual devices that are on this computer already. All of them are signed by Microsoft, and nothing of them is
//! part of this program.
//!
//! The one of Sonar: this module keeps a copy of the package, and puts it back when SteelSeries GG is gone. It comes from the
//! driver store. Sonar's effect is a package of its own, and is not needed.
//!
//! Those of Steam: they come with Steam for its streaming, and lie in a folder until somebody installs them. A device that is
//! ours has another place in the device tree than one that Steam has made, so each takes away only its own.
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
            SetupDiEnumDeviceInfo, SetupDiGetClassDevsW, SetupDiGetDeviceInstanceIdW, SetupDiGetDeviceRegistryPropertyW,
            SetupDiSetDeviceRegistryPropertyW, UpdateDriverForPlugAndPlayDevicesW, DICD_GENERATE_ID, DIF_REGISTERDEVICE, DIGCF_ALLCLASSES,
            DIGCF_PRESENT, GUID_DEVCLASS_MEDIA, HDEVINFO, INSTALLFLAG_FORCE, SETUP_DI_GET_CLASS_DEVS_FLAGS, SPDRP_HARDWAREID, SP_DEVINFO_DATA,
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
    FILES
        .iter()
        .all(|f| dir.join(FOLDER).join(f).metadata().is_ok_and(|m| m.is_file() && m.len() > 0))
}

/// Saves a complete driver package once from the driver store. Returns true for a new copy.
pub fn keep(dir: &Path) -> io::Result<bool> {
    // Several workers can discover GG at the same time. Keep the first complete
    // package intact even if GG is removed while another copy is in progress.
    static COPYING: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _copying = COPYING.lock().unwrap_or_else(|e| e.into_inner());
    if kept(dir) {
        return Ok(false);
    }
    let Some(from) = store()? else { return Ok(false) };
    let to = dir.join(FOLDER);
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

/// Every device with that hardware id, also those that are not started, and its place in the device tree
fn devices(hardware: &str) -> Result<(Set, Vec<(SP_DEVINFO_DATA, String)>)> {
    matching(hardware, false)
}

fn matching(hardware: &str, present_all_classes: bool) -> Result<(Set, Vec<(SP_DEVINFO_DATA, String)>)> {
    // SAFETY: every buffer is passed with its size and lives through the call.
    unsafe {
        // Uninstalling GG can leave a present root node with no media class.
        // Reuse it instead of creating a second Sonar device on the next install.
        let sonar = present_all_classes;
        let set = Set(SetupDiGetClassDevsW(
            (!sonar).then_some(&GUID_DEVCLASS_MEDIA as *const _),
            PCWSTR::null(),
            None,
            if sonar {
                DIGCF_ALLCLASSES | DIGCF_PRESENT
            } else {
                SETUP_DI_GET_CLASS_DEVS_FLAGS(0)
            },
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
                if text.split('\0').next().is_some_and(|s| s.eq_ignore_ascii_case(hardware)) {
                    let (mut place, mut n) = ([0; 256], 0);
                    SetupDiGetDeviceInstanceIdW(set.0, &d, Some(&mut place), Some(&mut n))?;
                    found.push((d, String::from_utf16_lossy(&place[..(n as usize).saturating_sub(1)])));
                }
            }
        }
        Ok((set, found))
    }
}

/// True when Windows knows the device, whoever installed it
pub fn installed() -> bool {
    devices(HARDWARE).is_ok_and(|(_, d)| !d.is_empty())
}

/// Creates the device when there is none, and gives it the driver from the copy in `dir`. Needs an administrator.
/// Returns true when Windows wants a restart.
pub fn install(dir: &Path) -> io::Result<bool> {
    if !kept(dir) {
        return Err(io::Error::new(io::ErrorKind::NotFound, "there is no copy of the driver"));
    }
    let missing = matching(HARDWARE, true)?.1.is_empty();
    add(HARDWARE, &dir.join(FOLDER).join(INF), "MEDIA", usize::from(missing))
}

/// Makes `count` devices, and gives every device with that hardware id the driver.
fn add(hardware: &str, inf: &Path, name: &str, count: usize) -> io::Result<bool> {
    let made = (0..count).try_for_each(|_| create(hardware, name));
    let inf = HSTRING::from(inf.as_os_str());
    let mut restart = Default::default();
    let done = made.and_then(|_| {
        // SAFETY: the strings live through the call.
        unsafe { UpdateDriverForPlugAndPlayDevicesW(None, &HSTRING::from(hardware), &inf, INSTALLFLAG_FORCE, Some(&mut restart)) }
    });
    if let Err(e) = done {
        // An empty device would only be in the way of the next try.
        if count > 0 {
            if let Err(e) = take_away(hardware, name) {
                log!("the empty device stays: {e}");
            }
        }
        return Err(e.into());
    }
    Ok(restart.as_bool())
}

fn create(hardware: &str, name: &str) -> Result<()> {
    // SAFETY: the set and the record belong together and live through the calls.
    unsafe {
        let set = Set(SetupDiCreateDeviceInfoList(Some(&GUID_DEVCLASS_MEDIA), None)?);
        let mut d = blank();
        SetupDiCreateDeviceInfoW(
            set.0,
            &HSTRING::from(name),
            &GUID_DEVCLASS_MEDIA,
            PCWSTR::null(),
            None,
            DICD_GENERATE_ID,
            Some(&mut d),
        )?;
        SetupDiSetDeviceRegistryPropertyW(set.0, &mut d, SPDRP_HARDWAREID, Some(&list_of(hardware)))?;
        SetupDiCallClassInstaller(DIF_REGISTERDEVICE, set.0, Some(&d))
    }
}

/// Takes the device away. The package stays in the driver store. Needs an administrator. Returns true when Windows wants a
/// restart.
pub fn remove() -> Result<bool> {
    take_away(HARDWARE, "")
}

fn take_away(hardware: &str, name: &str) -> Result<bool> {
    let (set, all) = devices(hardware)?;
    let mut any = false;
    for (d, id) in &all {
        if !under(id, name) {
            continue;
        }
        let mut restart = Default::default();
        // SAFETY: the record belongs to the set, which is still open.
        unsafe {
            DiUninstallDevice(HWND::default(), set.0, d, 0, Some(&mut restart))?;
        }
        any |= restart.as_bool();
    }
    Ok(any)
}

/// Whether a device was made with that name. An empty one stands for all.
fn under(id: &str, name: &str) -> bool {
    name.is_empty() || id.to_ascii_uppercase().starts_with(&format!(r"ROOT\{}\", name.to_ascii_uppercase()))
}

/// A driver that Steam brings along
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Steam {
    Speakers,
    Microphone,
}

impl Steam {
    /// Whether a device with this adapter is one of these. Windows puts a number in front of the second one of a kind.
    pub(crate) fn made(self, adapter: &str) -> bool {
        adapter.ends_with(match self {
            Self::Speakers => "Steam Streaming Speakers",
            Self::Microphone => "Steam Streaming Microphone",
        })
    }

    /// Our devices are under this name in the device tree.
    pub(crate) const OURS: &str = "RUSTYSTEEL";

    fn file(self) -> &'static str {
        match self {
            Self::Speakers => "SteamStreamingSpeakers",
            Self::Microphone => "SteamStreamingMicrophone",
        }
    }

    fn hardware(self) -> String {
        format!(r"ROOT\{}", self.file())
    }

    /// The package of this computer, when Steam has it here
    pub fn package(self) -> Option<PathBuf> {
        let root = PathBuf::from(std::env::var_os("CommonProgramFiles(x86)")?);
        let at = root.join(r"Steam\drivers\Windows10\x64");
        let whole = ["inf", "sys", "cat"].iter().all(|e| at.join(self.file()).with_extension(e).is_file());
        whole.then(|| at.join(self.file()).with_extension("inf"))
    }

    /// How many devices there are, and how many of them are ours
    pub fn installed(self) -> (usize, usize) {
        let all = devices(&self.hardware()).map(|(_, d)| d).unwrap_or_default();
        (all.len(), all.iter().filter(|(_, id)| under(id, Self::OURS)).count())
    }

    /// Makes as many devices as are missing until `count` are ours. Needs an administrator. Returns true when Windows wants a
    /// restart.
    pub fn install(self, count: usize) -> io::Result<bool> {
        let missing = || io::Error::new(io::ErrorKind::NotFound, "Steam and its drivers are not on this computer");
        let inf = self.package().ok_or_else(missing)?;
        match count.saturating_sub(self.installed().1) {
            // Windows would build all of them anew.
            0 => Ok(false),
            missing => add(&self.hardware(), &inf, Self::OURS, missing),
        }
    }

    /// Takes ours away. Needs an administrator.
    pub fn remove(self) -> Result<bool> {
        take_away(&self.hardware(), Self::OURS)
    }

    /// Takes away those that are not ours. The setup file of the driver asks Windows for one, also when nobody else wants it.
    pub(crate) fn remove_others(self) -> Result<bool> {
        take_away(&self.hardware(), self.file())
    }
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
        // A worker must leave this complete copy alone, even if GG disappeared.
        assert!(!keep(&dir).unwrap());
        assert!(FILES.iter().all(|f| fs::read(dir.join(FOLDER).join(f)).unwrap() == b"x"));
        fs::write(dir.join(FOLDER).join(INF), "").unwrap();
        assert!(!kept(&dir));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn only_our_devices_are_ours() {
        assert!(under(r"ROOT\RUSTYSTEEL\0001", Steam::OURS) && under(r"Root\RustySteel\0000", Steam::OURS));
        assert!(!under(r"ROOT\SteamStreamingSpeakers\0000", Steam::OURS) && !under(r"ROOT\MEDIA\0000", Steam::OURS));
        assert!(under(r"ROOT\MEDIA\0000", ""));
    }

    #[test]
    fn hardware_id_ends_twice() {
        assert_eq!(list_of("A"), [65, 0, 0, 0, 0, 0]);
    }
}
