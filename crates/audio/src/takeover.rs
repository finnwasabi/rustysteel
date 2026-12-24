//! Takes Sonar's effect off its virtual channels, so that only our sound path is heard, and puts it back.
//!
//! The property calls follow open-gg (MIT, see THIRD_PARTY_NOTICES.md). What was there before is written to a file
//! first. The file stays until everything is back, so a crash or a power cut in between can be repaired later.
use crate::device;
use rustysteel_common::log;
use serde::{Deserialize, Serialize};
use std::{
    ffi::c_void,
    fs, io,
    path::Path,
    sync::{Mutex, MutexGuard},
};
use windows::{
    core::{IUnknown, IUnknown_Vtbl, Interface, Result, GUID, HRESULT, HSTRING, PCWSTR},
    Win32::{
        Media::Audio::{eCapture, eCommunications, eConsole, eMultimedia, eRender, EDataFlow, ERole, IMMDeviceEnumerator, MMDeviceEnumerator},
        System::Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_ALL},
    },
};

pub const FILE: &str = "sonar-effects.json";
/// The same again, never deleted. For when the first one is damaged.
const COPY: &str = "sonar-effects.copy.json";
/// The channels that we play, and the default devices from before. Sonar hides its channels when GG is closed.
const SHOWN: &str = "sonar-channels.json";
/// The files and the effects change together, and more than one thread asks for that.
static TURN: Mutex<()> = Mutex::new(());
/// What Windows says about a device that it does not know (ERROR_NOT_FOUND)
const GONE: HRESULT = HRESULT(0x8007_0490_u32 as i32);
const NOTHING: &str = "{00000000-0000-0000-0000-000000000000}";
const ROLES: [ERole; 3] = [eConsole, eMultimedia, eCommunications];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Effect {
    device: String,
    class: String,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Shown {
    devices: Vec<String>,
    /// Flow, role and device id
    defaults: Vec<(i32, i32, String)>,
}

impl Shown {
    /// Notes the default devices of now, `all` being the devices of that flow. Only a real one is worth coming back to.
    fn remember(&mut self, flow: EDataFlow, all: &[device::Device], now: Vec<(ERole, String)>) {
        for (role, id) in now {
            if all.iter().any(|d| d.id == id && !d.is_virtual()) {
                self.defaults.retain(|(f, r, _)| (*f, *r) != (flow.0, role.0));
                self.defaults.push((flow.0, role.0, id));
            }
        }
    }

    fn write(&self, dir: &Path) -> io::Result<()> {
        fs::create_dir_all(dir)?;
        rustysteel_common::write(&dir.join(SHOWN), &serde_json::to_vec_pretty(self)?)
    }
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

    /// Puts a device back into the lists of Windows, or takes it out.
    fn show(&self, device: &str, on: bool) -> Result<()> {
        let id = HSTRING::from(device);
        // SAFETY: the string lives through the call.
        unsafe { (self.table().show)(self.0.as_raw(), PCWSTR(id.as_ptr()), on as i32).ok() }
    }

    fn set_default(&self, device: &str, role: ERole) -> Result<()> {
        let id = HSTRING::from(device);
        // SAFETY: the string lives through the call.
        unsafe { (self.table().set_default)(self.0.as_raw(), PCWSTR(id.as_ptr()), role).ok() }
    }
}

fn defaults(flow: EDataFlow) -> Vec<(ERole, String)> {
    // SAFETY: plain COM calls. The id string is ours to free.
    unsafe {
        let Ok(en) = CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL) else {
            return vec![];
        };
        ROLES
            .iter()
            .filter_map(|r| {
                let p = en.GetDefaultAudioEndpoint(flow, *r).ok()?.GetId().ok()?;
                let s = String::from_utf16_lossy(p.as_wide());
                CoTaskMemFree(Some(p.0.cast()));
                Some((*r, s))
            })
            .collect()
    }
}

/// Sets the effects and keeps the default devices as they were, because hiding a device makes Windows choose another.
fn change(policy: &Policy, wanted: &[Effect]) -> Result<()> {
    let before = defaults(eRender);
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
    let _turn = turn();
    let hidden = device::hidden()?.into_iter().find(|d| d.name == name);
    let d = hidden.ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, format!("{name} is not there to add")))?;
    let policy = Policy::new()?;
    let before = defaults(eRender);
    policy.show(&d.id, true)?;
    Ok(restore(&policy, &before)?)
}

fn turn() -> MutexGuard<'static, ()> {
    TURN.lock().unwrap_or_else(|e| e.into_inner())
}

/// True when there is something to give back.
pub fn taken(dir: &Path) -> bool {
    dir.join(FILE).exists() || dir.join(SHOWN).exists()
}

/// Channels of these names that are hidden now
fn missing(names: &[&str]) -> io::Result<Vec<device::Device>> {
    let mut all = device::hidden()?;
    all.retain(|d| names.contains(&d.name.as_str()));
    Ok(all)
}

/// Switches on the channels that are hidden, and makes them the default devices as Sonar does: `main` for programs, `chat`
/// for calls and `mic` for recording. Returns how many were hidden. COM must be ready on this thread.
pub fn show(dir: &Path, names: &[&str], main: &str, chat: &str, mic: &str) -> io::Result<usize> {
    let _turn = turn();
    let hidden = missing(names)?;
    if hidden.is_empty() && dir.join(SHOWN).exists() {
        return Ok(0);
    }
    let policy = Policy::new()?;
    let mut saved = shown(dir);
    let (outputs, inputs) = (device::list()?, device::inputs()?);
    saved.remember(eRender, &outputs, defaults(eRender));
    saved.remember(eCapture, &inputs, defaults(eCapture));
    // Also those that GG left on, because without anybody to play them they would be silent after us.
    let on = outputs
        .iter()
        .chain(&inputs)
        .filter(|d| d.is_virtual() && names.contains(&d.name.as_str()));
    for d in on.chain(&hidden) {
        if !saved.devices.contains(&d.id) {
            saved.devices.push(d.id.clone());
        }
    }
    // Written first: after a crash this is the only way back.
    saved.write(dir)?;
    if hidden.is_empty() {
        return Ok(0);
    }
    for d in &hidden {
        policy.show(&d.id, true)?;
    }
    make_default(&policy, main, chat, mic)?;
    Ok(hidden.len())
}

/// Makes the channels the default devices without showing any, when the user asks for it. What was there before is kept for
/// `hide`. COM must be ready on this thread.
pub fn set_defaults(dir: &Path, main: &str, chat: &str, mic: &str) -> io::Result<()> {
    let _turn = turn();
    let mut saved = shown(dir);
    saved.remember(eRender, &device::list()?, defaults(eRender));
    saved.remember(eCapture, &device::inputs()?, defaults(eCapture));
    saved.write(dir)?;
    Ok(make_default(&Policy::new()?, main, chat, mic)?)
}

fn make_default(policy: &Policy, main: &str, chat: &str, mic: &str) -> Result<()> {
    let find = |all: Vec<device::Device>, name: &str| all.into_iter().find(|d| d.is_virtual() && d.name == name).map(|d| d.id);
    for role in ROLES {
        if let Some(id) = find(device::list()?, if role == eCommunications { chat } else { main }) {
            policy.set_default(&id, role)?;
        }
        if let Some(id) = find(device::inputs()?, mic) {
            policy.set_default(&id, role)?;
        }
    }
    Ok(())
}

fn shown(dir: &Path) -> Shown {
    let read = rustysteel_common::patiently(|| fs::read(dir.join(SHOWN)));
    read.ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

/// Hides the channels that `show` knows, and brings back the default devices. When GG runs again the channels are its own, and
/// stay. COM must be ready on this thread.
pub fn hide(dir: &Path, gg: bool) -> io::Result<usize> {
    let _turn = turn();
    let file = dir.join(SHOWN);
    if !file.exists() {
        return Ok(0);
    }
    let saved = shown(dir);
    let mut n = 0;
    if !gg {
        let policy = Policy::new()?;
        // First the defaults, so that programs move once and not twice. A device that is gone leaves the choice to Windows.
        for (_, role, id) in &saved.defaults {
            if let Err(e) = policy.set_default(id, ERole(*role)) {
                log!("default device {id}: {e}");
            }
        }
        for id in &saved.devices {
            match policy.show(id, false) {
                Ok(()) => n += 1,
                Err(e) => log!("cannot hide {id}: {e}"),
            }
        }
    }
    fs::remove_file(file)?;
    Ok(n)
}

/// Takes the effect off every virtual channel that has one. Returns how many had one. COM must be ready on this thread.
pub fn take(dir: &Path) -> io::Result<usize> {
    let _turn = turn();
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
    let _turn = turn();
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
