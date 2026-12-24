//! After the driver was installed anew, Windows gives every channel a new id. This hands the settings of the old ones over:
//! which programs play there, and effects that other programs have put on them, such as Soundpad on the microphone.
use crate::device::{self, Device};
use rustysteel_common::log;
use serde::{Deserialize, Serialize};
use std::{fs, io, path::Path};
use windows::{
    core::{HSTRING, PWSTR},
    Win32::{
        Foundation::ERROR_NO_MORE_ITEMS,
        System::Registry::{
            RegCloseKey, RegEnumKeyExW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW, HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE,
            KEY_ENUMERATE_SUB_KEYS, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_MULTI_SZ, REG_SAM_FLAGS, REG_SZ, REG_VALUE_TYPE,
        },
    },
};

const FILE: &str = "channels.json";
const ROUTES: &str = r"Software\Microsoft\Multimedia\Audio\DefaultEndpoint";
/// Device for sound that a program plays
const PLAYS: &str = "000_000";
const ENDPOINTS: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\MMDevices\Audio";
/// Class of the endpoint effect, and the modes that it takes part in
const EFFECT: &str = "{d04e05a6-594b-4fb6-a80d-01af5eed7d1d},7";
const MODES: &str = "{d3993a3f-99c2-4402-b5ec-a92a0367664b},7";
/// Sonar's own effects, which nobody needs any more, and no effect at all
const LEFT_BEHIND: [&str; 3] = ["{4b7758e3-", "{4b7758d2-", "{00000000-"];

struct Key(HKEY);

impl Drop for Key {
    fn drop(&mut self) {
        // SAFETY: the key is ours and not used again.
        let _ = unsafe { RegCloseKey(self.0) };
    }
}

impl Key {
    fn open(root: HKEY, path: &str, rights: REG_SAM_FLAGS) -> io::Result<Self> {
        let mut key = HKEY::default();
        // SAFETY: the string lives through the call.
        unsafe { RegOpenKeyExW(root, &HSTRING::from(path), None, rights, &mut key).ok()? };
        Ok(Self(key))
    }

    fn keys(&self) -> io::Result<Vec<String>> {
        let mut all = vec![];
        loop {
            let mut name = [0; 256];
            let mut len = name.len() as u32;
            // SAFETY: the buffer and its length belong together.
            match unsafe { RegEnumKeyExW(self.0, all.len() as u32, Some(PWSTR(name.as_mut_ptr())), &mut len, None, None, None, None) } {
                ERROR_NO_MORE_ITEMS => return Ok(all),
                e => e.ok()?,
            }
            all.push(String::from_utf16_lossy(&name[..len as usize]));
        }
    }

    fn get(&self, name: &str) -> io::Result<(REG_VALUE_TYPE, Vec<u8>)> {
        let (mut kind, mut data) = (REG_VALUE_TYPE::default(), vec![0; 4096]);
        let mut len = data.len() as u32;
        // SAFETY: the buffer is passed with its length.
        unsafe {
            RegQueryValueExW(
                self.0,
                &HSTRING::from(name),
                None,
                Some(&mut kind),
                Some(data.as_mut_ptr()),
                Some(&mut len),
            )
            .ok()?
        };
        data.truncate(len as usize);
        Ok((kind, data))
    }

    fn set(&self, name: &str, kind: REG_VALUE_TYPE, data: &[u8]) -> io::Result<()> {
        // SAFETY: the data is passed with its length.
        unsafe { RegSetValueExW(self.0, &HSTRING::from(name), None, kind, Some(data)).ok()? };
        Ok(())
    }
}

fn text(data: &[u8]) -> String {
    let wide: Vec<u16> = data.as_chunks().0.iter().map(|b| u16::from_le_bytes(*b)).collect();
    String::from_utf16_lossy(&wide).trim_end_matches('\0').into()
}

fn bytes(s: &str) -> Vec<u8> {
    s.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect()
}

/// What the channels were like. Windows forgets a device soon after its driver is gone, so the app keeps this itself.
#[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
struct Known {
    channels: Vec<Channel>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Channel {
    name: String,
    records: bool,
    /// Every id that it has had, the last one at the end
    ids: Vec<String>,
    effect: Option<Effect>,
    /// The effect was on the last id. Until then it still waits to be put back there.
    #[serde(default)]
    there: bool,
}

/// Effect of another program, for example Soundpad
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Effect {
    class: String,
    modes: Vec<u8>,
}

impl Known {
    fn read(dir: &Path) -> Self {
        let file = fs::read(dir.join(FILE)).ok();
        file.and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    /// Takes in a channel as it is now. An effect that has gone from a device that had it was taken off on purpose. A new
    /// device never had one, so there the old one stays known, however often this looks.
    fn learn(&mut self, d: &Device, effect: Option<Effect>) {
        let records = records(&d.id);
        match self.channels.iter_mut().find(|c| c.name == d.name && c.records == records) {
            Some(c) => {
                let same = c.ids.last() == Some(&d.id);
                if effect.is_some() || same && c.there {
                    c.there = effect.is_some();
                    c.effect = effect;
                } else if !same {
                    c.there = false;
                }
                c.ids.retain(|i| *i != d.id);
                c.ids.push(d.id.clone());
            }
            None => self.channels.push(Channel {
                name: d.name.clone(),
                records,
                ids: vec![d.id.clone()],
                there: effect.is_some(),
                effect,
            }),
        }
    }

    /// Name of the channel that had the id in this text
    fn channel(&self, text: &str) -> Option<&str> {
        let c = self.channels.iter().find(|c| c.ids.iter().any(|i| text.contains(i.as_str())));
        c.map(|c| c.name.as_str())
    }
}

/// An id looks like {0.0.1.00000000}.{guid}, with 1 for a device that records.
fn records(id: &str) -> bool {
    id.starts_with("{0.0.1")
}

fn effects_of(id: &str, rights: REG_SAM_FLAGS) -> io::Result<Key> {
    let guid = id.split_once("}.").map_or(id, |(_, guid)| guid);
    let flow = if records(id) { "Capture" } else { "Render" };
    Key::open(HKEY_LOCAL_MACHINE, &format!(r"{ENDPOINTS}\{flow}\{guid}\FxProperties"), rights)
}

/// Effect of another program on this device
fn foreign(id: &str) -> Option<Effect> {
    let key = effects_of(id, KEY_QUERY_VALUE).ok()?;
    let class = text(&key.get(EFFECT).ok()?.1);
    let name = class.to_ascii_lowercase();
    if name.is_empty() || LEFT_BEHIND.iter().any(|l| name.starts_with(l)) {
        return None;
    }
    let modes = key.get(MODES).map(|(_, m)| m).unwrap_or_default();
    Some(Effect { class, modes })
}

fn channels() -> io::Result<Vec<Device>> {
    let mut all = device::hidden()?;
    all.extend(device::list()?.into_iter().chain(device::inputs()?).filter(Device::is_virtual));
    Ok(all)
}

/// Writes down what the channels are like now. COM must be ready on this thread.
pub fn remember(dir: &Path) -> io::Result<()> {
    let before = Known::read(dir);
    let mut now = Known {
        channels: before.channels.clone(),
    };
    for d in channels()? {
        now.learn(&d, foreign(&d.id));
    }
    if now != before {
        fs::create_dir_all(dir)?;
        rustysteel_common::write(&dir.join(FILE), &serde_json::to_vec_pretty(&now)?)?;
    }
    Ok(())
}

/// Programs that Windows still sends to an old channel, with the name of that channel
pub fn routes(dir: &Path) -> io::Result<Vec<(String, String)>> {
    let known = Known::read(dir);
    let mut all = vec![];
    for program in Key::open(HKEY_CURRENT_USER, ROUTES, KEY_ENUMERATE_SUB_KEYS)?.keys()? {
        let key = Key::open(HKEY_CURRENT_USER, &format!(r"{ROUTES}\{program}"), KEY_QUERY_VALUE)?;
        let Ok((_, file)) = key.get("") else { continue };
        let Ok((_, device)) = key.get(PLAYS) else { continue };
        let device = text(&device);
        if let Some(name) = known.channel(&device).filter(|_| !device.contains("{0.0.1.")) {
            all.push((text(&file), name.to_string()));
        }
    }
    Ok(all)
}

/// Puts effects of other programs back on new channels. Windows loads them when the channel is switched on. Needs an
/// administrator. COM must be ready on this thread.
pub fn effects(dir: &Path) -> io::Result<usize> {
    let known = Known::read(dir);
    let mut n = 0;
    for d in channels()? {
        let old = known.channels.iter().find(|c| c.name == d.name && c.records == records(&d.id));
        let Some(effect) = old.and_then(|c| c.effect.as_ref()) else { continue };
        // The program may have been removed since.
        if Key::open(HKEY_LOCAL_MACHINE, &format!(r"SOFTWARE\Classes\CLSID\{}", effect.class), KEY_QUERY_VALUE).is_err() {
            continue;
        }
        let key = effects_of(&d.id, KEY_QUERY_VALUE | KEY_SET_VALUE)?;
        if key.get(EFFECT).is_ok() {
            continue;
        }
        if !effect.modes.is_empty() {
            key.set(MODES, REG_MULTI_SZ, &effect.modes)?;
        }
        key.set(EFFECT, REG_SZ, &bytes(&effect.class))?;
        log!("effect {} is back on {}", effect.class, d.name);
        n += 1;
    }
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device(id: &str) -> Device {
        Device {
            id: id.into(),
            name: "Mic".into(),
            adapter: String::new(),
        }
    }

    #[test]
    fn a_channel_stays_known_under_a_new_id() {
        let effect = || {
            Some(Effect {
                class: "{x}".into(),
                modes: vec![1],
            })
        };
        let mut k = Known::default();
        k.learn(&device("{0.0.0.0}.{a}"), None);
        k.learn(&device("{0.0.1.0}.{b}"), effect());
        assert_eq!(k.channels.len(), 2);
        // A new driver, without the effect
        for _ in 0..3 {
            k.learn(&device("{0.0.1.0}.{c}"), None);
            assert_eq!(k.channels[1].effect, effect(), "it was never there, so nobody took it off");
        }
        assert_eq!(k.channel(r"\\?\X#{0.0.1.0}.{b}#{z}"), Some("Mic"));
        assert_eq!(k.channel(r"\\?\X#{0.0.1.0}.{d}#{z}"), None);
        // Put back, and later taken off by its program
        k.learn(&device("{0.0.1.0}.{c}"), effect());
        k.learn(&device("{0.0.1.0}.{c}"), None);
        assert_eq!(k.channels[1].effect, None);
        assert_eq!(k.channels[1].ids.len(), 2);
    }

    #[test]
    fn text_survives() {
        assert_eq!(text(&bytes("{x}")), "{x}");
    }
}
