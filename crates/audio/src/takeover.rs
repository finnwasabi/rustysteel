//! Takes Sonar's effect off its virtual channels, so that only our sound path is heard, and puts it back.
//!
//! The property calls follow open-gg (MIT, see THIRD_PARTY_NOTICES.md). What was there before is written to a file
//! first. The file stays until everything is back, so a crash or a power cut in between can be repaired later.
use crate::device;
use rustysteel_common::log;
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::{
    ffi::c_void,
    fs, io,
    path::Path,
    sync::{Mutex, MutexGuard},
};
use windows::{
    core::{IUnknown, IUnknown_Vtbl, Interface, Result, GUID, HRESULT, HSTRING, PCWSTR},
    Win32::{
        Media::Audio::{
            eCapture, eCommunications, eConsole, eMultimedia, eRender, EDataFlow, ERole, IMMDeviceEnumerator, MMDeviceEnumerator, WAVEFORMATEX,
            WAVEFORMATEXTENSIBLE,
        },
        System::{
            Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_ALL},
            Registry::{RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ},
        },
    },
};

pub const FILE: &str = "sonar-effects.json";
/// The same again, never deleted. For when the first one is damaged.
const COPY: &str = "sonar-effects.copy.json";
/// The channels that we play, and the default devices from before. Sonar hides its channels when GG is closed.
const SHOWN: &str = "sonar-channels.json";
/// Which defaults the user has given to a real device. Stays when the channels go, so that the next start leaves them alone.
const OWN: &str = "own-defaults.json";
/// The files and the effects change together, and more than one thread asks for that.
static TURN: Mutex<()> = Mutex::new(());
/// What Windows says about a device that it does not know (ERROR_NOT_FOUND)
const GONE: HRESULT = HRESULT(0x8007_0490_u32 as i32);
const NOTHING: &str = "{00000000-0000-0000-0000-000000000000}";
/// The effects that Sonar's driver gives its channels, by the names in its setup file
const FOR_SOUND: &str = "{4B7758E3-9361-4F88-83E9-44D8F05184EF}";
const FOR_CHAT: &str = "{4B7758D2-9361-4F88-83E9-44D8F05184EF}";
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
    /// Flow and role of the defaults that the user has given to a real device while the channels were on
    #[serde(default)]
    own: Vec<(i32, i32)>,
}

impl Shown {
    /// Whether the default device `id` is the choice of the user. `all` is the list of its flow. Windows may leave a device out
    /// of the list, or not tell its name, for a moment, or not give the list at all. Such a device is one of the channels only
    /// when we show it.
    fn chosen(&self, id: &str, all: &[device::Device]) -> bool {
        match all.iter().find(|d| d.id == id) {
            Some(d) if !d.is_unknown() => d.is_real(),
            _ => !self.devices.iter().any(|d| d == id),
        }
    }

    /// Include channels that GG left on. They would be silent after us.
    fn track<'a>(&mut self, unchanged: bool, on: impl Iterator<Item = &'a device::Device>, hidden: &'a [device::Device]) -> bool {
        let before = self.devices.len();
        for d in on.chain(hidden) {
            if !self.devices.contains(&d.id) {
                self.devices.push(d.id.clone());
            }
        }
        !unchanged || !hidden.is_empty() || self.devices.len() != before
    }

    /// Takes in one default device. With `all_on` the channels were there to choose, so a real device is the choice of the
    /// user. Otherwise Windows may have picked it because a channel had gone, and that does not replace what is known.
    fn learn(&mut self, flow: i32, role: i32, id: &str, real: bool, all_on: bool) {
        if all_on {
            self.own.retain(|o| *o != (flow, role));
            if real {
                self.own.push((flow, role));
            }
        }
        let known = self.defaults.iter().any(|(f, r, _)| (*f, *r) == (flow, role));
        // Only a real device is worth coming back to.
        if real && (all_on || !known) {
            self.defaults.retain(|(f, r, _)| (*f, *r) != (flow, role));
            self.defaults.push((flow, role, id.into()));
        }
    }

    /// Defaults to bring back: those that are on a channel now, or on nothing. `now` has flow, role, and if that device is real.
    fn back<'a>(&'a self, now: &'a [(i32, i32, bool)]) -> impl Iterator<Item = &'a (i32, i32, String)> {
        self.defaults.iter().filter(|(f, r, _)| !now.contains(&(*f, *r, true)))
    }

    /// For each role of `flow` that has a default now, whether the user chose it. A role without one is left out, so it goes back.
    fn now(&self, flow: EDataFlow, all: &[device::Device], defaults: Vec<(ERole, String)>) -> Vec<(i32, i32, bool)> {
        defaults.into_iter().map(|(role, id)| (flow.0, role.0, self.chosen(&id, all))).collect()
    }

    /// Default devices from before the channels, the one for programs first
    fn usual(&self, flow: EDataFlow) -> Vec<String> {
        let of = |r: ERole| self.defaults.iter().find(|d| (d.0, d.1) == (flow.0, r.0));
        [eMultimedia, eConsole, eCommunications]
            .into_iter()
            .filter_map(of)
            .map(|d| d.2.clone())
            .collect()
    }

    /// Notes the default devices of now, `all` being the devices of that flow. Only a real one is worth coming back to.
    fn remember(&mut self, flow: EDataFlow, all: &[device::Device], now: Vec<(ERole, String)>) {
        for (role, id) in now {
            if self.chosen(&id, all) {
                self.defaults.retain(|(f, r, _)| (*f, *r) != (flow.0, role.0));
                self.defaults.push((flow.0, role.0, id));
            }
        }
    }

    fn write(&self, dir: &Path) -> io::Result<()> {
        fs::create_dir_all(dir)?;
        rustysteel_common::write(&dir.join(SHOWN), &serde_json::to_vec_pretty(self)?)
    }

    /// Lets go of the channels, but not of what the user chose, and not of the channels in `left`: those are still on.
    fn let_go(self, dir: &Path, left: Vec<String>) -> io::Result<()> {
        if !self.own.is_empty() || dir.join(OWN).exists() {
            rustysteel_common::write(&dir.join(OWN), &serde_json::to_vec(&self.own)?)?;
        }
        if left.is_empty() {
            return fs::remove_file(dir.join(SHOWN));
        }
        Self { devices: left, ..self }.write(dir)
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
    skip: [usize; 3],
    set_format: unsafe extern "system" fn(*mut c_void, PCWSTR, *const WAVEFORMATEX, *const WAVEFORMATEX) -> HRESULT,
    skip_too: [usize; 4],
    get: unsafe extern "system" fn(*mut c_void, PCWSTR, i32, *const Key, *mut Text) -> HRESULT,
    set: unsafe extern "system" fn(*mut c_void, PCWSTR, i32, *const Key, *const Text) -> HRESULT,
    set_default: unsafe extern "system" fn(*mut c_void, PCWSTR, ERole) -> HRESULT,
    show: unsafe extern "system" fn(*mut c_void, PCWSTR, i32) -> HRESULT,
}

pub(crate) struct Policy(IUnknown);

impl Policy {
    pub fn new() -> Result<Self> {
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
    pub fn show(&self, device: &str, on: bool) -> Result<()> {
        let id = HSTRING::from(device);
        // SAFETY: the string lives through the call.
        unsafe { (self.table().show)(self.0.as_raw(), PCWSTR(id.as_ptr()), on as i32).ok() }
    }

    /// What Windows sends to a device, and what it mixes in for that
    pub fn set_format(&self, device: &str, device_format: &WAVEFORMATEXTENSIBLE, mix: &WAVEFORMATEXTENSIBLE) -> Result<()> {
        let id = HSTRING::from(device);
        // SAFETY: the string and the formats live through the call.
        unsafe {
            (self.table().set_format)(
                self.0.as_raw(),
                PCWSTR(id.as_ptr()),
                (&raw const *device_format).cast(),
                (&raw const *mix).cast(),
            )
            .ok()
        }
    }

    pub fn set_default(&self, device: &str, role: ERole) -> Result<()> {
        let id = HSTRING::from(device);
        // SAFETY: the string lives through the call.
        unsafe { (self.table().set_default)(self.0.as_raw(), PCWSTR(id.as_ptr()), role).ok() }
    }
}

/// The default devices of Windows: for programs, for calls and for recording. COM must be ready on this thread.
pub fn chosen() -> [Vec<String>; 3] {
    let (calls, programs): (Vec<_>, Vec<_>) = defaults(eRender).into_iter().partition(|d| d.0 == eCommunications);
    [programs, calls, defaults(eCapture)].map(|all| all.into_iter().map(|d| d.1).collect())
}

pub(crate) fn defaults(flow: EDataFlow) -> Vec<(ERole, String)> {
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
    let hidden = device::hidden()?.into_iter().find(|d| d.part().is_some() && d.name == name);
    let d = hidden.ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, format!("{name} is not there to add")))?;
    let policy = Policy::new()?;
    let before = defaults(eRender);
    policy.show(&d.id, true)?;
    Ok(restore(&policy, &before)?)
}

/// Windows does not know this device any more.
fn gone(device: &str) -> bool {
    device::open(device).is_err_and(|e| e.code() == GONE)
}

/// The real default outputs and microphones, best first: those from before the channels, or else those of now. COM must be
/// ready on this thread.
pub fn before(dir: &Path) -> (Vec<String>, Vec<String>) {
    // Nothing is written here, so the defaults of now will do when the file cannot be read.
    let saved = shown(dir).unwrap_or_else(|e| {
        log!("the default devices of now are used: {e}");
        Shown::default()
    });
    let of = |flow| match saved.usual(flow) {
        ids if ids.is_empty() => defaults(flow).into_iter().map(|d| d.1).collect(),
        ids => ids,
    };
    (of(eRender), of(eCapture))
}

/// The next `show` takes all defaults, whatever the user had chosen before.
pub fn forget_own(dir: &Path) {
    let _ = fs::remove_file(dir.join(OWN));
}

fn turn() -> MutexGuard<'static, ()> {
    TURN.lock().unwrap_or_else(|e| e.into_inner())
}

/// True when there is something to give back.
pub fn taken(dir: &Path) -> bool {
    dir.join(FILE).exists() || dir.join(SHOWN).exists()
}

/// Like `taken`, but destructive cleanup must not mistake an I/O error for a missing recovery file.
pub fn recovery_pending(dir: &Path) -> io::Result<bool> {
    Ok(dir.join(FILE).try_exists()? || dir.join(SHOWN).try_exists()?)
}

/// Channels of these names that are hidden now
fn missing(names: &[&str]) -> io::Result<Vec<device::Device>> {
    let mut all = device::hidden()?;
    all.retain(|d| d.part().is_some() && names.contains(&d.name.as_str()));
    Ok(all)
}

/// Switches on the channels that are hidden, and makes them the default devices as Sonar does: `main` for programs, `chat`
/// for calls and `mic` for recording, except where the user has chosen a real device since. Returns how many were hidden. COM
/// must be ready on this thread.
pub fn show(dir: &Path, names: &[&str], main: &str, chat: &str, mic: &str) -> io::Result<usize> {
    let _turn = turn();
    let hidden = missing(names)?;
    let again = dir.join(SHOWN).try_exists()?;
    // A file that cannot be read stays as it is, and so do the channels.
    let mut saved = shown(dir)?;
    let before = (saved.defaults.clone(), saved.own.clone());
    let (outputs, inputs) = (device::list()?, device::inputs()?);
    let find = |all: &[device::Device], name: &str| all.iter().find(|d| d.part().is_some() && d.name == name).map(|d| d.id.clone());
    let wanted = |flow: EDataFlow, role: ERole| match () {
        _ if flow == eCapture => mic,
        _ if role == eCommunications => chat,
        _ => main,
    };
    for (flow, all) in [(eRender, &outputs), (eCapture, &inputs)] {
        for (role, id) in defaults(flow) {
            let real = saved.chosen(&id, all);
            // The first time, the defaults are from before the channels, whatever is on.
            let all_on = again && hidden.is_empty() && find(all, wanted(flow, role)).is_some();
            saved.learn(flow.0, role.0, &id, real, all_on);
        }
    }
    let unchanged = again && before == (saved.defaults.clone(), saved.own.clone());
    let on = outputs
        .iter()
        .chain(&inputs)
        .filter(|d| d.part().is_some() && names.contains(&d.name.as_str()));
    if !saved.track(unchanged, on, &hidden) {
        return Ok(0);
    }
    // Written first: after a crash this is the only way back.
    saved.write(dir)?;
    if hidden.is_empty() {
        return Ok(0);
    }
    let policy = Policy::new()?;
    for d in &hidden {
        policy.show(&d.id, true)?;
    }
    make_default(&policy, &saved.own, main, chat, mic)?;
    Ok(hidden.len())
}

/// Makes the channels the default devices without showing any, when the user asks for it. What was there before is kept for
/// `hide`. COM must be ready on this thread.
pub fn set_defaults(dir: &Path, main: &str, chat: &str, mic: &str) -> io::Result<()> {
    let _turn = turn();
    let mut saved = shown(dir)?;
    saved.remember(eRender, &device::list()?, defaults(eRender));
    saved.remember(eCapture, &device::inputs()?, defaults(eCapture));
    // The user wants the channels for all of them again.
    saved.own.clear();
    saved.write(dir)?;
    Ok(make_default(&Policy::new()?, &saved.own, main, chat, mic)?)
}

/// Leaves alone the flows and roles in `own`.
fn make_default(policy: &Policy, own: &[(i32, i32)], main: &str, chat: &str, mic: &str) -> Result<()> {
    let find = |all: Vec<device::Device>, name: &str| all.into_iter().find(|d| d.part().is_some() && d.name == name).map(|d| d.id);
    for role in ROLES {
        if !own.contains(&(eRender.0, role.0)) {
            if let Some(id) = find(device::list()?, if role == eCommunications { chat } else { main }) {
                policy.set_default(&id, role)?;
            }
        }
        if !own.contains(&(eCapture.0, role.0)) {
            if let Some(id) = find(device::inputs()?, mic) {
                policy.set_default(&id, role)?;
            }
        }
    }
    Ok(())
}

/// `None` only when there is no such file. One that is damaged or cannot be read is an error, so that nobody writes over it.
fn load<T: DeserializeOwned>(file: &Path) -> io::Result<Option<T>> {
    let named = |e: io::Error| io::Error::new(e.kind(), format!("{}: {e}", file.display()));
    match rustysteel_common::patiently(|| fs::read(file)) {
        Ok(b) => serde_json::from_slice(&b).map(Some).map_err(|e| named(e.into())),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(named(e)),
    }
}

fn shown(dir: &Path) -> io::Result<Shown> {
    if let Some(saved) = load(&dir.join(SHOWN))? {
        return Ok(saved);
    }
    Ok(Shown {
        own: load(&dir.join(OWN))?.unwrap_or_default(),
        ..Shown::default()
    })
}

/// Hides devices one by one. Returns how many went, and those that did not though they are still there.
fn hide_all(devices: &[String], hide: impl Fn(&str) -> Result<()>, gone: impl Fn(&str) -> bool) -> (usize, Vec<String>) {
    let (mut n, mut left) = (0, vec![]);
    for id in devices {
        match hide(id) {
            Ok(()) => n += 1,
            Err(e) => {
                log!("cannot hide {id}: {e}");
                if !gone(id) {
                    left.push(id.clone());
                }
            }
        }
    }
    (n, left)
}

/// Hides the channels that `show` knows, and brings back the default devices, except where the user has chosen a real one since.
/// When GG runs again the channels are its own, and stay. COM must be ready on this thread.
pub fn hide(dir: &Path, gg: bool) -> io::Result<usize> {
    let _turn = turn();
    if !dir.join(SHOWN).try_exists()? {
        return Ok(0);
    }
    // Without knowing what is in it, nothing is hidden and the file stays.
    let saved = shown(dir)?;
    let (mut n, mut left) = (0, vec![]);
    if !gg {
        let policy = Policy::new()?;
        let mut now = vec![];
        for (flow, all) in [(eRender, device::list()), (eCapture, device::inputs())] {
            // When the devices cannot be listed, the channels we show still go back, and the devices of the user stay.
            let all = all.unwrap_or_else(|e| {
                log!("devices: {e}");
                vec![]
            });
            now.extend(saved.now(flow, &all, defaults(flow)));
        }
        // First the defaults, so that programs move once and not twice. A device that is gone leaves the choice to Windows.
        for (_, role, id) in saved.back(&now) {
            if let Err(e) = policy.set_default(id, ERole(*role)) {
                log!("default device {id}: {e}");
            }
        }
        (n, left) = hide_all(&saved.devices, |id| policy.show(id, false), gone);
    }
    // While some are left, the file stays, so that a repair tries again.
    saved.let_go(dir, left)?;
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
    for d in device::list()?.iter().filter(|d| d.part().is_some()) {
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

/// The effect without which Sonar plays nothing on a channel
fn usual(name: &str) -> Option<&'static str> {
    match name.strip_prefix("SteelSeries Sonar - ")? {
        "Gaming" | "Media" | "Aux" => Some(FOR_SOUND),
        "Chat" => Some(FOR_CHAT),
        _ => None,
    }
}

/// The effect is on this PC, so Windows can load it.
fn installed(class: &str) -> bool {
    let path = HSTRING::from(format!(r"SOFTWARE\Classes\CLSID\{class}\InprocServer32"));
    // SAFETY: the string lives through the call, which only says if the value is there.
    unsafe { RegGetValueW(HKEY_LOCAL_MACHINE, &path, None, RRF_RT_REG_SZ, None, None, None).is_ok() }
}

/// Puts back what `take` found. A driver that was installed anew while we had the channels has none of its effects, and nobody
/// wrote that down, so such channels get the usual ones. Otherwise Sonar would be silent.
pub fn give_back(dir: &Path) -> io::Result<usize> {
    let _turn = turn();
    let mut saved = read(dir)?;
    // A new driver brings new devices, with their effects on.
    saved.retain(|e| {
        let gone = gone(&e.device);
        if gone {
            log!("{} is not there any more", e.device);
        }
        !gone
    });
    let policy = Policy::new()?;
    for d in device::list()?.into_iter().filter(|d| d.is_virtual()) {
        let Some(class) = usual(&d.name).filter(|c| installed(c)) else {
            continue;
        };
        if saved.iter().all(|e| e.device != d.id) && policy.effect(&d.id)?.is_none_or(|c| c == NOTHING) {
            saved.push(Effect {
                device: d.id,
                class: class.into(),
            });
        }
    }
    if !saved.is_empty() {
        change(&policy, &saved)?;
    }
    for e in &saved {
        if policy.effect(&e.device)?.as_ref() != Some(&e.class) {
            return Err(io::Error::other(format!("the effect of {} did not come back", e.device)));
        }
    }
    match fs::remove_file(dir.join(FILE)) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(saved.len()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_channel_that_sonar_plays_has_an_effect() {
        let of = |n: &str| usual(&format!("SteelSeries Sonar - {n}"));
        assert_eq!(
            [of("Gaming"), of("Media"), of("Aux"), of("Chat")],
            [FOR_SOUND, FOR_SOUND, FOR_SOUND, FOR_CHAT].map(Some)
        );
        assert_eq!([of("Microphone"), of("Stream"), usual("Speakers")], [None; 3]);
        assert!(!installed("{00000000-0000-0000-0000-000000000001}"));
    }

    #[test]
    fn a_default_that_the_user_chose_stays() {
        let mut s = Shown::default();
        s.learn(0, 0, "speakers", true, false); // before the channels
        s.learn(0, 1, "speakers", true, false);
        s.learn(0, 0, "game", false, true);
        s.learn(0, 1, "headset", true, true);
        assert_eq!(s.own, [(0, 1)]);
        // Windows picks something when a channel goes. That is nobody's choice.
        s.learn(0, 0, "monitor", true, false);
        assert_eq!(s.own, [(0, 1)]);
        assert_eq!(s.defaults, [(0, 0, "speakers".into()), (0, 1, "headset".into())]);
        // Back on the channel by hand
        s.learn(0, 1, "game", false, true);
        assert!(s.own.is_empty());
    }

    #[test]
    fn only_defaults_on_a_channel_go_back() {
        let s = Shown {
            defaults: vec![(0, 0, "a".into()), (0, 1, "b".into()), (1, 0, "c".into())],
            ..Shown::default()
        };
        let back = |now: &[_]| s.back(now).map(|d| d.2.clone()).collect::<Vec<_>>();
        assert_eq!(back(&[(0, 0, false), (0, 1, true), (1, 0, false)]), ["a", "c"]);
        assert_eq!(back(&[]), ["a", "b", "c"]); // on nothing at all
    }

    fn folder(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("rustysteel-takeover-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn checked_recovery_waits_for_both_journals() {
        let dir = folder("checked");
        assert!(!recovery_pending(&dir).unwrap());
        fs::write(dir.join(FILE), b"damaged").unwrap();
        assert!(recovery_pending(&dir).unwrap());
        fs::create_dir(dir.join(SHOWN)).unwrap();
        fs::remove_file(dir.join(FILE)).unwrap();
        // Even a damaged journal or one replaced with a directory is not clean.
        assert!(recovery_pending(&dir).unwrap());
        fs::remove_dir(dir.join(SHOWN)).unwrap();
        assert!(!recovery_pending(&dir).unwrap());
        fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn what_the_user_chose_outlives_the_channels() {
        let d = folder("own");
        let with = |own| Shown { own, ..Shown::default() };
        with(vec![(0, 1)]).write(&d).unwrap();
        shown(&d).unwrap().let_go(&d, vec![]).unwrap();
        assert!(!taken(&d));
        assert_eq!(shown(&d).unwrap().own, [(0, 1)]);
        forget_own(&d);
        assert!(shown(&d).unwrap().own.is_empty());
        // Back on the channels by hand, and then a quit
        with(vec![]).write(&d).unwrap();
        assert!(shown(&d).unwrap().own.is_empty());
        shown(&d).unwrap().let_go(&d, vec![]).unwrap();
        assert!(shown(&d).unwrap().own.is_empty());
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn an_active_replacement_is_saved_even_if_the_defaults_stay_put() {
        let mut saved = Shown::default();
        let mut channel = device::Device {
            id: "old".into(),
            name: "SteelSeries Sonar - Microphone".into(),
            adapter: "SteelSeries Sonar Virtual Audio Device".into(),
        };
        assert!(saved.track(false, std::iter::once(&channel), &[]));
        channel.id = "new".into();
        assert!(saved.track(true, std::iter::once(&channel), &[]));
        assert_eq!(saved.devices, ["old", "new"]);
        assert!(!saved.track(true, std::iter::once(&channel), &[]));
    }

    fn unclear(id: &str) -> device::Device {
        device::Device {
            id: id.into(),
            name: String::new(),
            adapter: String::new(),
        }
    }

    fn speakers() -> device::Device {
        device::Device {
            id: "speakers".into(),
            name: "Speakers".into(),
            adapter: "Realtek Audio".into(),
        }
    }

    /// RustySteel knew the speakers, the user chose the headset, and on the way out Windows cannot tell its name for a moment,
    /// or leaves it out of the list.
    #[test]
    fn hide_keeps_a_device_of_the_user_whose_name_cannot_be_read() {
        let mut saved = Shown::default();
        saved.learn(eRender.0, eConsole.0, "speakers", true, false);
        for all in [vec![speakers(), unclear("headset")], vec![speakers()]] {
            let now = [(eRender.0, eConsole.0, saved.chosen("headset", &all))];
            assert_eq!(saved.back(&now).count(), 0, "the speakers must not come back over the headset");
        }
    }

    #[test]
    fn show_keeps_the_own_choice_when_its_name_cannot_be_read() {
        for all in [vec![speakers(), unclear("headset")], vec![speakers()]] {
            let mut saved = Shown::default();
            saved.learn(eRender.0, eCommunications.0, "headset", true, true);
            saved.learn(eRender.0, eCommunications.0, "headset", saved.chosen("headset", &all), true);
            assert_eq!(saved.own, [(eRender.0, eCommunications.0)]);
            assert_eq!(saved.usual(eRender), ["headset"]);
        }
    }

    #[test]
    fn set_defaults_remembers_a_device_of_the_user_that_is_not_listed() {
        let mut saved = Shown::default();
        saved.remember(
            eRender,
            &[speakers()],
            vec![(eConsole, "headset".into()), (eMultimedia, "speakers".into())],
        );
        assert_eq!(saved.usual(eRender), ["speakers", "headset"]);
    }

    #[test]
    fn one_of_our_channels_stays_a_channel_while_its_name_cannot_be_read() {
        let mut saved = Shown::default();
        saved.learn(eRender.0, eConsole.0, "speakers", true, false);
        saved.devices.push("channel".into());
        for all in [vec![speakers(), unclear("channel")], vec![speakers()]] {
            let now = [(eRender.0, eConsole.0, saved.chosen("channel", &all))];
            assert_eq!(saved.back(&now).map(|d| d.2.as_str()).collect::<Vec<_>>(), ["speakers"]);
        }
    }

    /// RustySteel knew the speakers and showed a channel. On the way out the list of devices cannot be read.
    fn without_a_list() -> Shown {
        let mut saved = Shown::default();
        for role in [eConsole, eMultimedia, eCommunications] {
            saved.learn(eRender.0, role.0, "speakers", true, false);
        }
        saved.learn(eCapture.0, eConsole.0, "mic", true, false);
        saved.devices.push("channel".into());
        saved
    }

    fn gone_back(saved: &Shown, now: &[(i32, i32, bool)]) -> Vec<(i32, i32)> {
        saved.back(now).map(|d| (d.0, d.1)).collect()
    }

    #[test]
    fn without_a_list_a_headset_of_the_user_stays() {
        let saved = without_a_list();
        let now = saved.now(eRender, &[], vec![(eConsole, "headset".into())]);
        assert!(
            !gone_back(&saved, &now).contains(&(eRender.0, eConsole.0)),
            "the speakers must not come back over the headset"
        );
    }

    #[test]
    fn without_a_list_our_channel_goes_back() {
        let saved = without_a_list();
        let now = saved.now(eRender, &[], vec![(eConsole, "channel".into())]);
        assert!(gone_back(&saved, &now).contains(&(eRender.0, eConsole.0)));
    }

    #[test]
    fn without_a_list_or_a_default_the_old_one_goes_back() {
        let saved = without_a_list();
        assert_eq!(saved.now(eRender, &[], vec![]), []);
        assert_eq!(gone_back(&saved, &[]).len(), 4);
    }

    #[test]
    fn without_a_list_each_role_is_decided_alone() {
        let saved = without_a_list();
        let now = saved.now(eRender, &[], vec![(eConsole, "headset".into()), (eMultimedia, "channel".into())]);
        assert_eq!(
            gone_back(&saved, &now),
            [(eRender.0, eMultimedia.0), (eRender.0, eCommunications.0), (eCapture.0, eConsole.0)]
        );
    }

    /// Only the outputs cannot be listed. The microphones are decided by their list as always.
    #[test]
    fn a_list_that_fails_in_one_flow_leaves_the_other_alone() {
        let saved = without_a_list();
        let mic = device::Device {
            id: "mic".into(),
            name: "Microphone".into(),
            adapter: "USB Audio".into(),
        };
        let mut now = saved.now(eRender, &[], vec![(eConsole, "headset".into())]);
        now.extend(saved.now(eCapture, &[mic], vec![(eConsole, "mic".into())]));
        assert_eq!(gone_back(&saved, &now), [(eRender.0, eMultimedia.0), (eRender.0, eCommunications.0)]);
        let now = saved.now(eCapture, &[], vec![(eConsole, "channel".into())]);
        assert!(gone_back(&saved, &now).contains(&(eCapture.0, eConsole.0)));
    }

    #[test]
    fn a_channel_that_stays_on_is_not_forgotten() {
        let failed = || Err(windows::core::Error::from_hresult(HRESULT(-1)));
        let all = ["fine", "busy", "gone"].map(String::from);
        let (n, left) = hide_all(&all, |id| if id == "fine" { Ok(()) } else { failed() }, |id| id == "gone");
        assert_eq!((n, &left[..]), (1, &all[1..2]));

        let d = folder("left");
        let s = Shown {
            devices: all.into(),
            defaults: vec![(0, 0, "speakers".into())],
            ..Shown::default()
        };
        s.write(&d).unwrap();
        s.let_go(&d, left).unwrap();
        let now = shown(&d).unwrap();
        assert!(taken(&d) && now.devices == ["busy"] && now.defaults.len() == 1);
        now.let_go(&d, vec![]).unwrap();
        assert!(!taken(&d));
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn the_device_from_before_the_channels() {
        let s = Shown {
            defaults: vec![(0, 2, "headset".into()), (1, 1, "mic".into()), (0, 1, "speakers".into())],
            ..Shown::default()
        };
        assert_eq!(s.usual(eRender), ["speakers", "headset"]);
        assert_eq!(s.usual(eCapture), ["mic"]);
    }

    #[test]
    fn recovery_keeps_each_role_across_a_sonar_restart() {
        let dir = folder("roles");
        let mut saved = Shown::default();
        for flow in [eRender, eCapture] {
            for role in ROLES {
                saved.learn(flow.0, role.0, &format!("{}-{}", flow.0, role.0), true, false);
            }
        }
        saved.write(&dir).unwrap();
        let mut resumed = shown(&dir).unwrap();
        for flow in [eRender, eCapture] {
            for role in ROLES {
                resumed.learn(flow.0, role.0, "temporary", true, false);
            }
        }
        resumed.learn(eCapture.0, eCommunications.0, "new mic", true, true);
        resumed.write(&dir).unwrap();
        let recovered = shown(&dir).unwrap();
        assert_eq!(recovered.usual(eRender), ["0-1", "0-0", "0-2"]);
        assert_eq!(recovered.usual(eCapture), ["1-1", "1-0", "new mic"]);
        let now = [(eCapture.0, eCommunications.0, true)];
        assert_eq!(recovered.back(&now).count(), 5);
        hide(&dir, true).unwrap();
        assert!(!taken(&dir));
        assert_eq!(shown(&dir).unwrap().own, [(eCapture.0, eCommunications.0)]);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn only_a_missing_file_starts_afresh() {
        let d = folder("missing");
        let s = shown(&d).unwrap();
        assert!(s.devices.is_empty() && s.defaults.is_empty() && s.own.is_empty());
        assert!(!d.join(SHOWN).exists() && !d.join(OWN).exists());
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn a_damaged_file_is_left_alone() {
        let d = folder("damaged");
        for bad in ["", r#"{"devices":["x"],"#, "[]garbage"] {
            fs::write(d.join(SHOWN), bad).unwrap();
            assert!(shown(&d).is_err());
            // As when GG runs, so no device is asked for
            assert!(hide(&d, true).is_err());
            assert_eq!(fs::read(d.join(SHOWN)).unwrap(), bad.as_bytes());
            assert!(!d.join(OWN).exists());
        }
        // The choices of the user count just as much.
        fs::remove_file(d.join(SHOWN)).unwrap();
        fs::write(d.join(OWN), "[[0,").unwrap();
        assert!(shown(&d).is_err());
        assert_eq!(fs::read(d.join(OWN)).unwrap(), b"[[0,");
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn an_unreadable_file_is_left_alone() {
        let d = folder("unreadable");
        // A folder is there, but cannot be read as a file.
        fs::create_dir(d.join(SHOWN)).unwrap();
        assert!(shown(&d).is_err());
        assert!(hide(&d, true).is_err());
        assert!(d.join(SHOWN).is_dir() && !d.join(OWN).exists());
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn a_file_from_before_still_counts() {
        let s: Shown = serde_json::from_str(r#"{"devices":["x"],"defaults":[[0,1,"y"]]}"#).unwrap();
        assert_eq!((s.defaults.len(), s.own.len()), (1, 0));
    }
}
