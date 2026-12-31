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
    core::{Result, HRESULT, HSTRING, PCWSTR},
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

/// What Windows says after the last device of a set (ERROR_NO_MORE_ITEMS)
const END: HRESULT = HRESULT(0x8007_0103_u32 as i32);
// Missing/invalid hardware-ID properties are normal for unrelated nodes in an all-class enumeration.
const NO_PROPERTY: HRESULT = HRESULT(0x8007_000d_u32 as i32);
const MORE_PROPERTY: HRESULT = HRESULT(0x8007_007a_u32 as i32);

/// Whether a step through a set found a device. Only the real end of the list is an end, anything else is a failure.
fn listed(step: Result<()>) -> Result<bool> {
    match step {
        Ok(()) => Ok(true),
        Err(e) if e.code() == END => Ok(false),
        Err(e) => Err(e),
    }
}

/// Read a hardware-ID property, retrying only a known larger buffer. An inaccessible device must
/// not be counted as absent, and failure must abort inventory before any new node is registered.
fn property(mut read: impl FnMut(&mut [u8], &mut u32) -> Result<()>) -> Result<Option<Vec<u8>>> {
    let mut data = vec![0; 512];
    let mut required = 0;
    match read(&mut data, &mut required) {
        Ok(()) => Ok(Some(data)),
        Err(e) if e.code() == NO_PROPERTY => Ok(None),
        Err(e) if e.code() == MORE_PROPERTY && required as usize > data.len() => {
            // A valid Windows hardware-ID list is small. Cap pathological size reports.
            if required > 1 << 20 {
                return Err(e);
            }
            data.resize(required as usize, 0);
            match read(&mut data, &mut required) {
                Ok(()) => Ok(Some(data)),
                Err(e) if e.code() == NO_PROPERTY => Ok(None),
                Err(e) => Err(e),
            }
        }
        Err(e) => Err(e),
    }
}
/// Place of a device in the device tree
fn place(set: &Set, d: &SP_DEVINFO_DATA) -> Result<String> {
    let (mut place, mut n) = ([0; 256], 0);
    // SAFETY: the record belongs to the set, and the buffer is passed with its length.
    unsafe { SetupDiGetDeviceInstanceIdW(set.0, d, Some(&mut place), Some(&mut n))? };
    Ok(String::from_utf16_lossy(&place[..(n as usize).saturating_sub(1)]))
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
            if !listed(SetupDiEnumDeviceInfo(set.0, i, &mut d))? {
                break;
            }
            if let Some(id) = property(|id, required| SetupDiGetDeviceRegistryPropertyW(set.0, &d, SPDRP_HARDWAREID, None, Some(id), Some(required)))?
            {
                let wide: Vec<u16> = id.as_chunks().0.iter().map(|b| u16::from_le_bytes(*b)).collect();
                let text = String::from_utf16_lossy(&wide);
                if text.split('\0').next().is_some_and(|s| s.eq_ignore_ascii_case(hardware)) {
                    let at = place(&set, &d)?;
                    found.push((d, at));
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
    let inf = HSTRING::from(inf.as_os_str());
    let restart = transact(
        count,
        |made| create(hardware, name, made),
        || {
            let mut restart = Default::default();
            // SAFETY: the strings live through the call.
            unsafe { UpdateDriverForPlugAndPlayDevicesW(None, &HSTRING::from(hardware), &inf, INSTALLFLAG_FORCE, Some(&mut restart))? };
            Ok(restart.as_bool())
        },
        |made| {
            // An empty device would only be in the way of the next try.
            if let Err(e) = roll_back(hardware, made) {
                log!("the empty device stays: {e}");
            }
        },
    )?;
    Ok(restart)
}

/// Creates `count` devices and then updates them. When any of that fails, `undo` gets the places of those made here, and of no
/// others.
fn transact<T>(
    count: usize,
    mut create: impl FnMut(&mut Vec<String>) -> Result<()>,
    update: impl FnOnce() -> Result<T>,
    undo: impl FnOnce(&[String]),
) -> Result<T> {
    let mut made = vec![];
    let done = (0..count).try_for_each(|_| create(&mut made)).and_then(|()| update());
    if done.is_err() && !made.is_empty() {
        undo(&made);
    }
    done
}

/// Whether the device at this place is one of `made`
fn is_made(id: &str, made: &[String]) -> bool {
    made.iter().any(|m| m.eq_ignore_ascii_case(id))
}

/// Takes away exactly the devices in `made`. Every one is tried, also after one has failed.
fn roll_back(hardware: &str, made: &[String]) -> Result<()> {
    let (set, all) = devices(hardware)?;
    let mut result = Ok(());
    for (d, _) in all.iter().filter(|(_, id)| is_made(id, made)) {
        let mut restart = Default::default();
        // SAFETY: the record belongs to the set, which is still open.
        if let Err(e) = unsafe { DiUninstallDevice(HWND::default(), set.0, d, 0, Some(&mut restart)) } {
            result = Err(e);
        }
    }
    result
}

/// Makes one device, and notes its place in `made` before Windows registers it.
fn create(hardware: &str, name: &str, made: &mut Vec<String>) -> Result<()> {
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
        // Without a known place nothing gets registered, and the unregistered device goes with the set. A registration that
        // fails halfway can still be found by its place.
        made.push(place(&set, &d)?);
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

/// How many devices to make until `count` are ours. When they could not be listed that is not known, and none may be made.
fn lacking(count: usize, inventory: Result<(usize, usize)>) -> Result<usize> {
    inventory.map(|(_, ours)| count.saturating_sub(ours))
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

    /// How many devices there are, and how many of them are ours. Zeros on failure are only for display.
    pub fn installed(self) -> (usize, usize) {
        self.inventory().unwrap_or_default()
    }

    /// The same, but says when the devices cannot be listed
    fn inventory(self) -> Result<(usize, usize)> {
        let all = devices(&self.hardware())?.1;
        Ok((all.len(), all.iter().filter(|(_, id)| under(id, Self::OURS)).count()))
    }

    /// Makes as many devices as are missing until `count` are ours. Needs an administrator. Returns true when Windows wants a
    /// restart.
    pub fn install(self, count: usize) -> io::Result<bool> {
        let missing = || io::Error::new(io::ErrorKind::NotFound, "Steam and its drivers are not on this computer");
        let inf = self.package().ok_or_else(missing)?;
        match lacking(count, self.inventory())? {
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

    fn failed(code: HRESULT) -> windows::core::Error {
        windows::core::Error::from_hresult(code)
    }

    #[test]
    fn a_partial_creation_undoes_only_what_it_made() {
        let mut undone = vec![];
        let done = transact(
            3,
            |made| {
                // The second one fails after its place is known.
                made.push(format!(r"Root\Media\000{}", made.len() + 1));
                if made.len() == 2 {
                    return Err(failed(HRESULT(-1)));
                }
                Ok(())
            },
            || -> Result<()> { panic!("nothing to update after a failed creation") },
            |made| undone = made.to_vec(),
        );
        assert!(done.is_err());
        assert_eq!(undone, [r"Root\Media\0001", r"Root\Media\0002"]);
        // Number 0 worked before, 3 and 10 belong to somebody else. All have the same name in the tree.
        let all = [
            r"ROOT\MEDIA\0000",
            r"ROOT\MEDIA\0001",
            r"ROOT\MEDIA\0002",
            r"ROOT\MEDIA\0003",
            r"ROOT\MEDIA\00010",
        ];
        let chosen: Vec<_> = all.into_iter().filter(|id| is_made(id, &undone)).collect();
        assert_eq!(chosen, [r"ROOT\MEDIA\0001", r"ROOT\MEDIA\0002"]);
    }

    #[test]
    fn a_failed_update_undoes_only_new_devices() {
        let run = |count: usize, works: bool| {
            let mut undone = None;
            let done = transact(
                count,
                |made| {
                    made.push("new".into());
                    Ok(())
                },
                || if works { Ok(7) } else { Err(failed(HRESULT(-1))) },
                |made| undone = Some(made.to_vec()),
            );
            (done.ok(), undone)
        };
        assert_eq!(run(1, false), (None, Some(vec!["new".to_string()])));
        assert_eq!(run(0, false), (None, None)); // an update of what was there already
        assert_eq!(run(1, true), (Some(7), None));
    }

    #[test]
    fn hardware_property_failure_is_not_an_empty_inventory() {
        let denied = HRESULT(0x8007_0005_u32 as i32);
        assert!(property(|_, _| Err(failed(NO_PROPERTY))).unwrap().is_none());
        assert_eq!(property(|_, _| Err(failed(denied))).unwrap_err().code(), denied);
        let mut calls = 0;
        let data = property(|buffer, n| {
            calls += 1;
            if calls == 1 {
                *n = 1024;
                return Err(failed(MORE_PROPERTY));
            }
            assert_eq!(buffer.len(), 1024);
            buffer[0] = 17;
            Ok(())
        })
        .unwrap()
        .unwrap();
        assert_eq!(calls, 2);
        assert_eq!(data[0], 17);
        assert_eq!(
            property(|_, n| {
                *n = 2 << 20;
                Err(failed(MORE_PROPERTY))
            })
            .unwrap_err()
            .code(),
            MORE_PROPERTY
        );
    }
    #[test]
    fn a_failed_listing_is_not_an_empty_one() {
        assert!(listed(Ok(())).unwrap());
        assert!(!listed(Err(failed(END))).unwrap());
        let denied = HRESULT(0x8007_0005_u32 as i32);
        assert_eq!(listed(Err(failed(denied))).unwrap_err().code(), denied);
        assert_eq!(lacking(3, Err(failed(denied))).unwrap_err().code(), denied);
        assert_eq!(lacking(3, Ok((5, 1))).unwrap(), 2);
        assert_eq!(lacking(1, Ok((5, 4))).unwrap(), 0);
    }
}
