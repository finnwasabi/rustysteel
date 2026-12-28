//! Programs that play straight on the real device, past the virtual channels and the mixer. Nothing can change their sound
//! there, but Windows has a volume of its own for each program, and that is made to follow the slider of a channel.
use crate::{
    device::{self, Programs, Slider},
    engine::missing_gain,
};
use windows::{
    core::{w, Interface, Result, HSTRING, PCWSTR},
    Win32::{
        Media::Audio::{
            AudioSessionStateExpired, Endpoints::IAudioMeterInformation, IAudioSessionControl2, IAudioSessionManager2, ISimpleAudioVolume,
        },
        System::{
            Com::CLSCTX_ALL,
            Registry::{RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RRF_RT_REG_SZ},
        },
    },
};

struct Session {
    volume: ISimpleAudioVolume,
    meter: IAudioMeterInformation,
}

impl Session {
    fn turn(&self, gain: f32) -> Result<()> {
        // SAFETY: a plain call on an interface owned here.
        unsafe { self.volume.SetMasterVolume(gain.clamp(0.0, 1.0), std::ptr::null()) }
    }
}

/// Sessions of these programs on a device. COM must be ready.
fn find(device: &str, exes: &[String]) -> Result<Vec<Session>> {
    let mut found = vec![];
    // SAFETY: plain COM calls on interfaces that live through this block.
    unsafe {
        let all: IAudioSessionManager2 = device::open(device)?.Activate(CLSCTX_ALL, None)?;
        let all = all.GetSessionEnumerator()?;
        for i in 0..all.GetCount()? {
            let Ok(s) = all.GetSession(i).and_then(|s| s.cast::<IAudioSessionControl2>()) else {
                continue;
            };
            let program = s.GetProcessId().ok().and_then(device::program);
            if s.GetState()? != AudioSessionStateExpired && program.is_some_and(|p| exes.iter().any(|e| e.eq_ignore_ascii_case(&p))) {
                found.push(Session {
                    volume: s.cast()?,
                    meter: s.cast()?,
                });
            }
        }
    }
    Ok(found)
}

/// Whether effects of Windows are in the way that make everything on this device about 40 ms later: "Audio Home Theater Effects",
/// which it puts on many USB headsets by itself. RustySteel goes around them, but a program cannot.
pub fn slowed(device: &str) -> bool {
    const FOR_STREAMS: &str = "{C9453E73-8C5C-4463-9984-AF8BAB2F5447}";
    const FOR_MODES: &str = "{13AB3EBD-137E-4903-9D89-60BE8277FD17}";
    let Some(id) = device.rsplit('.').next() else { return false };
    let key = HSTRING::from(format!(
        r"SOFTWARE\Microsoft\Windows\CurrentVersion\MMDevices\Audio\Render\{id}\FxProperties"
    ));
    let is = |value: PCWSTR, wanted: &str| {
        let mut b = [0u16; 64];
        let mut size = size_of_val(&b) as u32;
        // SAFETY: Windows writes at most `size` bytes, and ends the text with a zero.
        let r = unsafe {
            RegGetValueW(
                HKEY_LOCAL_MACHINE,
                &key,
                value,
                RRF_RT_REG_SZ,
                None,
                Some(b.as_mut_ptr().cast()),
                Some(&mut size),
            )
        };
        r.is_ok() && String::from_utf16_lossy(&b).trim_end_matches('\0').eq_ignore_ascii_case(wanted)
    };
    let (mut off, mut size) = (0u32, 4);
    // "Audio enhancements: Off" in the settings of Windows. SAFETY: the number has the size that is given.
    let _ = unsafe {
        let value = w!("{1da5d803-d492-4edd-8c23-e0c0ffee7f0e},5");
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            &key,
            value,
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut off).cast()),
            Some(&mut size),
        )
    };
    off == 0 && (is(w!("{d04e05a6-594b-4fb6-a80d-01af5eed7d1d},5"), FOR_STREAMS) || is(w!("{d04e05a6-594b-4fb6-a80d-01af5eed7d1d},6"), FOR_MODES))
}

/// Windows remembers the volume of a program, so one that goes back to a channel gets it back in full.
pub fn restore(device: &str, exe: &str) -> Result<()> {
    find(device, &[exe.to_string()])?.iter().try_for_each(|s| s.turn(1.0))
}

/// The programs on one device. It belongs to one thread, which Windows wakes when a program comes or the slider moves.
pub struct Direct {
    pub device: String,
    pub exes: Vec<String>,
    programs: Programs,
    slider: Slider,
    sessions: Vec<Session>,
    gain: f32,
}

impl Direct {
    /// `channel` is the endpoint with the slider.
    pub fn new(device: &str, channel: &str, exes: Vec<String>) -> Result<Self> {
        let (mut programs, slider) = (Programs::watched(device)?, Slider::new(channel)?);
        programs.list()?;
        Ok(Self {
            sessions: find(device, &exes)?,
            device: device.into(),
            exes,
            programs,
            slider,
            gain: f32::NAN,
        })
    }

    /// Puts all of them on the volume of the slider times `gain`, and returns their loudest sample. `own_volume` as for the
    /// channels of the engine, so that a program is as loud here as there.
    pub fn look(&mut self, gain: f32, own_volume: bool) -> Result<f32> {
        if self.programs.rung() || !self.programs.wakes() {
            self.programs.list()?; // hangs the bell on new ones, too
            self.sessions = find(&self.device, &self.exes)?;
            self.gain = f32::NAN;
        }
        let (at, done) = self.slider.volume()?;
        let missing = if own_volume && done.is_finite() { missing_gain(at, done) } else { 1.0 };
        let gain = (10f32.powf(done / 20.0) * missing * gain).clamp(0.0, 1.0);
        if gain != self.gain {
            // One that has gone is off the list soon.
            for s in &self.sessions {
                let _ = s.turn(gain);
            }
            self.gain = gain;
        }
        // SAFETY: plain calls on interfaces owned here.
        let peak = |s: &Session| unsafe { s.meter.GetPeakValue() }.unwrap_or_default();
        Ok(self.sessions.iter().map(peak).fold(0.0, f32::max) * gain)
    }

    pub fn is_empty(&self) -> bool {
        self.sessions.is_empty()
    }
}
