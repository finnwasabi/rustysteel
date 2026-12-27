//! Our own channels, for a PC without SteelSeries GG.
//!
//! A channel needs a device that programs can play on, and that takes a driver which Microsoft has signed. Steam brings two
//! along for its streaming, virtual speakers and a virtual microphone, and puts them in a folder of this PC. Windows can make
//! any number of devices with them. We make our own, give them names and formats, and leave alone what Steam makes for itself.
//! Nothing of Steam is part of this program, and Steam does not have to run.
use crate::{
    device::{self, Com, Device, OURS},
    driver::Steam,
    engine,
    takeover::{defaults, Policy},
};
use rustysteel_common::log;
use std::{
    io,
    time::{Duration, Instant},
};
use windows::{
    core::{Result, GUID, HSTRING, PWSTR},
    Win32::{
        Devices::FunctionDiscovery::PKEY_Device_DeviceDesc,
        Foundation::PROPERTYKEY,
        Media::Audio::{eCapture, eRender, WAVEFORMATEXTENSIBLE, WAVEFORMATEXTENSIBLE_0, WAVE_FORMAT_PCM},
        System::{
            Com::{StructuredStorage::PROPVARIANT, STGM_READ, STGM_READWRITE},
            Variant::VT_LPWSTR,
        },
    },
};

/// The channels in the order of the devices, and the speakers of each. As with Sonar, only voices need no more than two.
const PARTS: [(&str, u16); 4] = [("Game", 8), ("Chat", 2), ("Media", 8), ("Aux", 8)];
const MICROPHONE: &str = "Microphone";
const RATE: u32 = 48_000;
/// Which device of the device tree is behind an endpoint, as `{1}.ROOT\RUSTYSTEEL\0000`
const BEHIND: PROPERTYKEY = PROPERTYKEY {
    fmtid: GUID::from_u128(0xb3f8fa53_0004_438e_9003_51a46e139bfc),
    pid: 2,
};
/// Windows builds the endpoints a moment after the driver has started.
const PATIENCE: Duration = Duration::from_secs(20);
const PAUSE: Duration = Duration::from_millis(250);
/// So many looks in a row without a change
const QUIET: u32 = 4;

/// The drivers are on this PC.
pub fn possible() -> bool {
    Steam::Speakers.package().is_some() && Steam::Microphone.package().is_some()
}

/// Our devices are there, switched on or not.
pub fn installed() -> bool {
    Steam::Speakers.installed().1 > 0
}

/// One end of a device of ours: the endpoint, and its place in the device tree
struct End {
    device: Device,
    behind: String,
}

fn ends(all: Vec<Device>) -> Vec<End> {
    let ours = format!(r"ROOT\{}\", Steam::OURS);
    let end = |device: Device| {
        // SAFETY: plain COM calls on interfaces that live through this block.
        let behind = unsafe { device::open(&device.id).and_then(|d| d.OpenPropertyStore(STGM_READ)?.GetValue(&BEHIND)) };
        let behind = behind.ok()?.to_string().to_ascii_uppercase();
        behind.contains(&ours).then_some(End { device, behind })
    };
    let mut all: Vec<_> = all.into_iter().filter_map(end).collect();
    all.sort_by(|a, b| a.behind.cmp(&b.behind));
    all
}

/// Everything of ours that plays and that records, also what is switched off
fn all() -> Result<(Vec<End>, Vec<End>)> {
    let (outputs, inputs) = device::everything()?;
    Ok((ends(outputs), ends(inputs)))
}

/// PCM as the driver takes it. Windows converts from the floating point numbers that it mixes.
fn pcm(channels: u16) -> WAVEFORMATEXTENSIBLE {
    const BITS: u16 = 16;
    let mut f = engine::format(channels);
    f.Format.wBitsPerSample = BITS;
    f.Format.nBlockAlign = channels * BITS / 8;
    f.Format.nAvgBytesPerSec = RATE * f.Format.nBlockAlign as u32;
    f.Samples = WAVEFORMATEXTENSIBLE_0 { wValidBitsPerSample: BITS };
    // KSDATAFORMAT_SUBTYPE_PCM
    f.SubFormat = GUID::from_u128((WAVE_FORMAT_PCM as u128) << 96 | 0x0000_0010_8000_00aa_0038_9b71);
    f
}

fn rename(id: &str, name: &str) -> Result<()> {
    let text = HSTRING::from(name);
    let mut value = PROPVARIANT::default();
    // SAFETY: the value borrows the text, which outlives it, and is never cleared because that would free the text.
    unsafe {
        let v = &mut *value.Anonymous.Anonymous;
        v.vt = VT_LPWSTR;
        v.Anonymous.pwszVal = PWSTR(text.as_ptr() as *mut u16);
        let value = std::mem::ManuallyDrop::new(value);
        let store = device::open(id)?.OpenPropertyStore(STGM_READWRITE)?;
        store.SetValue(&PKEY_Device_DeviceDesc, &*value)?;
        store.Commit()
    }
}

/// Makes the devices that are missing, and gives them their names. They are switched off after that, until somebody plays
/// them, and the default devices are what they were. Needs an administrator. Returns true when Windows wants a restart.
pub fn install() -> io::Result<bool> {
    const ALL: [(Steam, usize); 2] = [(Steam::Speakers, PARTS.len()), (Steam::Microphone, 1)];
    let _com = Com::new()?;
    let before = [defaults(eRender), defaults(eCapture)];
    let had = ALL.map(|(kind, _)| kind.installed());
    let made = || -> io::Result<bool> {
        let mut restart = false;
        for (kind, count) in ALL {
            restart |= kind.install(count)?;
        }
        // The setup files ask for one more device each, which comes a moment later, and then Windows builds the endpoints anew.
        // So this goes on until there is nothing left to do. That device stays when it was there before.
        let end = Instant::now() + PATIENCE;
        let mut quiet = 0;
        while quiet < QUIET {
            std::thread::sleep(PAUSE);
            let mut others = false;
            for ((kind, count), _) in ALL.iter().zip(had).filter(|(_, (all, ours))| all == ours) {
                if kind.installed().0 > *count {
                    restart |= kind.remove_others()?;
                    others = true;
                }
            }
            match dress() {
                Ok(false) if !others => quiet += 1,
                Ok(true) if Instant::now() > end => return Err(io::Error::new(io::ErrorKind::TimedOut, "Windows takes the names away again")),
                Ok(_) => quiet = 0,
                Err(e) if Instant::now() > end => return Err(e),
                Err(_) => quiet = 0,
            }
        }
        Ok(restart)
    };
    let done = made();
    if done.is_err() && had.iter().all(|h| h.1 == 0) {
        // Half a set of channels would look like a whole one.
        if let Err(e) = remove() {
            log!("the new devices stay: {e}");
        }
    }
    let policy = Policy::new()?;
    for (role, id) in before.iter().flatten() {
        if let Err(e) = policy.set_default(id, *role) {
            log!("default device {id}: {e}");
        }
    }
    done
}

/// Gives the endpoints their names and formats, and switches them off. Returns true when one of them needed that.
fn dress() -> io::Result<bool> {
    let (outputs, inputs) = all()?;
    // The speakers have an end to record from as well, which is switched off and stays so.
    let is = |kind: Steam| move |e: &End| kind.made(&e.device.adapter);
    let (speakers, wire): (Vec<_>, Vec<_>) = outputs.into_iter().partition(is(Steam::Speakers));
    let mut microphone: Vec<_> = inputs.into_iter().filter(is(Steam::Microphone)).collect();
    if speakers.len() < PARTS.len() || wire.is_empty() || microphone.is_empty() {
        return Err(io::Error::new(io::ErrorKind::TimedOut, "Windows did not make the devices"));
    }
    microphone.extend(wire);
    let policy = Policy::new()?;
    let microphone = microphone.iter().map(|e| (e, (MICROPHONE, 2)));
    let mut changed = false;
    for (e, (part, channels)) in speakers.iter().zip(PARTS).chain(microphone) {
        let name = format!("{OURS}{part}");
        if e.device.name == name {
            continue;
        }
        changed = true;
        // It works with the format that it has, too.
        if let Err(x) = policy.set_format(&e.device.id, &pcm(channels), &engine::format(channels)) {
            log!("{name}: {channels} channels: {x}");
        }
        policy.show(&e.device.id, false)?;
        // Last, because it says that the rest is done.
        rename(&e.device.id, &name)?;
    }
    Ok(changed)
}

/// Takes our devices away. Needs an administrator. Returns true when Windows wants a restart.
pub fn remove() -> io::Result<bool> {
    let speakers = Steam::Speakers.remove()?;
    let restart = Steam::Microphone.remove()? | speakers;
    // Windows lists them for a moment longer, and nobody should take that for channels.
    let _com = Com::new()?;
    let end = Instant::now() + Duration::from_secs(5);
    let there = |all: &[Device]| all.iter().any(|d| d.name.starts_with(OURS));
    while device::everything().is_ok_and(|(o, i)| there(&o) || there(&i)) && Instant::now() < end {
        std::thread::sleep(PAUSE);
    }
    Ok(restart)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats() {
        let f = pcm(8);
        let (block, bytes, bits) = (f.Format.nBlockAlign, f.Format.nAvgBytesPerSec, f.Format.wBitsPerSample);
        assert_eq!((block, bytes, bits), (16, 768_000, 16));
        let kind = f.SubFormat;
        assert_eq!(kind, GUID::from_u128(0x00000001_0000_0010_8000_00aa00389b71));
    }
}
