//! Takes Sonar's effect off its virtual channels, so that only our sound path is heard, and puts it back.
//!
//! The property calls follow open-gg (MIT, see THIRD_PARTY_NOTICES.md). What was there before is written to a file
//! first. The file stays until everything is back, so a crash or a power cut in between can be repaired later.
use crate::device;
use rustysteel_common::log;
use serde::{Deserialize, Serialize};
use std::{ffi::c_void, fs, io, path::Path};
use windows::{
    core::{IUnknown, IUnknown_Vtbl, Interface, Result, GUID, HRESULT, HSTRING, PCWSTR},
    Win32::{
        Media::Audio::{eCommunications, eConsole, eMultimedia, eRender, ERole, IMMDeviceEnumerator, MMDeviceEnumerator},
        System::Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_ALL},
    },
};

pub const FILE: &str = "sonar-effects.json";
/// The same again, never deleted. For when the first one is damaged.
const COPY: &str = "sonar-effects.copy.json";
/// What Windows says about a device that it does not know (ERROR_NOT_FOUND)
const GONE: HRESULT = HRESULT(0x8007_0490_u32 as i32);
const NOTHING: &str = "{00000000-0000-0000-0000-000000000000}";
const ROLES: [ERole; 3] = [eConsole, eMultimedia, eCommunications];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Effect {
    device: String,
    class: String,
}

#[repr(C)]
struct Key {
    format: GUID,
    id: u32,
}

/// Class of the endpoint effect
const EFFECT: Key = Key {
    format: GUID::from_u128(0xd04e05a6_594b_4fb6_a80d_01af5eed7d1d),
    id: 7,
};

/// PROPVARIANT with a string in it
#[repr(C)]
struct Text {
    kind: u16,
    reserved: [u16; 3],
    text: *mut u16,
    rest: usize,
}
const STRING: u16 = 31;

/// Windows does not document this interface. Only the calls used here have names.
#[repr(C)]
struct PolicyVtbl {
    base: IUnknown_Vtbl,
    skip: [usize; 8],
    get: unsafe extern "system" fn(*mut c_void, PCWSTR, i32, *const Key, *mut Text) -> HRESULT,
    set: unsafe extern "system" fn(*mut c_void, PCWSTR, i32, *const Key, *const Text) -> HRESULT,
    set_default: unsafe extern "system" fn(*mut c_void, PCWSTR, ERole) -> HRESULT,
    show: unsafe extern "system" fn(*mut c_void, PCWSTR, i32) -> HRESULT,
}

struct Policy(IUnknown);

impl Policy {
    fn new() -> Result<Self> {
        // SAFETY: `query` hands over one reference, which `from_raw` takes.
        unsafe {
            let u: IUnknown = CoCreateInstance(&GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9), None, CLSCTX_ALL)?;
            let mut p = std::ptr::null_mut();
            u.query(&GUID::from_u128(0xf8679f50_850a_41cf_9c72_430f290290c8), &mut p).ok()?;
            Ok(Self(IUnknown::from_raw(p)))
        }
    }

    fn table(&self) -> &PolicyVtbl {
        // SAFETY: the interface was asked for by its id, and this is its layout.
        unsafe { &**(self.0.as_raw() as *const *const PolicyVtbl) }
    }

    fn effect(&self, device: &str) -> Result<Option<String>> {
        let id = HSTRING::from(device);
        let mut v = Text {
            kind: 0,
            reserved: [0; 3],
            text: std::ptr::null_mut(),
            rest: 0,
        };
        // SAFETY: on success a string value holds a terminated string that is ours to free.
        unsafe {
            (self.table().get)(self.0.as_raw(), PCWSTR(id.as_ptr()), 1, &EFFECT, &mut v).ok()?;
            if v.kind != STRING || v.text.is_null() {
                return Ok(None);
            }
            let s = String::from_utf16_lossy(PCWSTR(v.text).as_wide());
            CoTaskMemFree(Some(v.text.cast()));
            Ok(Some(s))
        }
    }

    /// Changes the effect. Windows only loads it anew when the device goes away and comes back.
    fn set_effect(&self, device: &str, class: &str) -> Result<()> {
        let (id, class) = (HSTRING::from(device), HSTRING::from(class));
        let v = Text {
            kind: STRING,
            reserved: [0; 3],
            text: class.as_ptr() as *mut u16,
            rest: 0,
        };
        // SAFETY: both strings live through the calls, which copy them.
        unsafe {
            let (t, me, id) = (self.table(), self.0.as_raw(), PCWSTR(id.as_ptr()));
            (t.set)(me, id, 1, &EFFECT, &v).ok()?;
            let hidden = (t.show)(me, id, 0).ok();
            (t.show)(me, id, 1).ok()?;
            hidden
        }
    }

    /// Puts a device back into the lists of Windows.
    fn show(&self, device: &str) -> Result<()> {
        let id = HSTRING::from(device);
        // SAFETY: the string lives through the call.
        unsafe { (self.table().show)(self.0.as_raw(), PCWSTR(id.as_ptr()), 1).ok() }
    }

    fn set_default(&self, device: &str, role: ERole) -> Result<()> {
        let id = HSTRING::from(device);
        // SAFETY: the string lives through the call.
        unsafe { (self.table().set_default)(self.0.as_raw(), PCWSTR(id.as_ptr()), role).ok() }
    }
}

fn defaults() -> Vec<(ERole, String)> {
    // SAFETY: plain COM calls. The id string is ours to free.
    unsafe {
        let Ok(en) = CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL) else {
            return vec![];
        };
        ROLES
            .iter()
            .filter_map(|r| {
                let p = en.GetDefaultAudioEndpoint(eRender, *r).ok()?.GetId().ok()?;
                let s = String::from_utf16_lossy(p.as_wide());
                CoTaskMemFree(Some(p.0.cast()));
                Some((*r, s))
            })
            .collect()
    }
}

/// Sets the effects and keeps the default devices as they were, because hiding a device makes Windows choose another.
fn change(policy: &Policy, wanted: &[Effect]) -> Result<()> {
    let before = defaults();
    let mut result = Ok(());
    for e in wanted {
        if let Err(x) = policy.set_effect(&e.device, &e.class) {
            log!("effect of {}: {x}", e.device);
            result = Err(x);
        }
    }
    result.and(restore(policy, &before))
}

/// Every role is tried, also after one has failed.
fn restore(policy: &Policy, before: &[(ERole, String)]) -> Result<()> {
    before.iter().map(|(role, id)| policy.set_default(id, *role)).fold(Ok(()), Result::and)
}

fn read(dir: &Path) -> io::Result<Vec<Effect>> {
    let load = |name: &str| rustysteel_common::patiently(|| fs::read(dir.join(name)));
    match load(FILE) {
        Ok(b) => serde_json::from_slice(&b).or_else(|e| {
            log!("{FILE}: {e}, so its copy is used");
            Ok(serde_json::from_slice(&load(COPY)?)?)
        }),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(vec![]),
        Err(e) => Err(e),
    }
}

/// Switches on a virtual channel that Sonar has hidden, as Sonar does for Aux. The default devices stay as they are.
/// COM must be ready on this thread.
pub fn add_channel(name: &str) -> io::Result<()> {
    let hidden = device::hidden()?.into_iter().find(|d| d.name == name);
    let d = hidden.ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, format!("{name} is not there to add")))?;
    let policy = Policy::new()?;
    let before = defaults();
    policy.show(&d.id)?;
    Ok(restore(&policy, &before)?)
}

/// True when Sonar's effect is off because of us.
pub fn taken(dir: &Path) -> bool {
    dir.join(FILE).exists()
}

/// Takes the effect off every virtual channel that has one. Returns how many had one. COM must be ready on this thread.
pub fn take(dir: &Path) -> io::Result<usize> {
    let policy = Policy::new()?;
    // When both files are lost there is nothing to give back anyway, and what is on now gets written down below.
    let mut saved = read(dir).unwrap_or_else(|e| {
        log!("{FILE}: {e}");
        vec![]
    });
    let mut now = vec![];
    for d in device::list()?.iter().filter(|d| d.is_virtual()) {
        if let Some(class) = policy.effect(&d.id)?.filter(|c| c != NOTHING) {
            saved.retain(|e| e.device != d.id);
            saved.push(Effect { device: d.id.clone(), class });
            now.push(Effect {
                device: d.id.clone(),
                class: NOTHING.into(),
            });
        }
    }
    if now.is_empty() {
        return Ok(0);
    }
    fs::create_dir_all(dir)?;
    let data = serde_json::to_vec_pretty(&saved)?;
    rustysteel_common::write(&dir.join(COPY), &data)?;
    rustysteel_common::write(&dir.join(FILE), &data)?;
    change(&policy, &now)?;
    Ok(now.len())
}

/// Puts back what `take` found. Does nothing when nothing was taken.
pub fn give_back(dir: &Path) -> io::Result<usize> {
    let mut saved = read(dir)?;
    if saved.is_empty() {
        return Ok(0);
    }
    // A new driver brings new devices, with their effects on.
    saved.retain(|e| {
        let gone = device::open(&e.device).is_err_and(|x| x.code() == GONE);
        if gone {
            log!("{} is not there any more", e.device);
        }
        !gone
    });
    let policy = Policy::new()?;
    change(&policy, &saved)?;
    for e in &saved {
        if policy.effect(&e.device)?.as_ref() != Some(&e.class) {
            return Err(io::Error::other(format!("the effect of {} did not come back", e.device)));
        }
    }
    fs::remove_file(dir.join(FILE))?;
    Ok(saved.len())
}
