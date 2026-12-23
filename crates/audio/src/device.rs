//! Render endpoints: Sonar's virtual channels, and the real devices to play on.
use windows::{
    core::{Interface, Result, HSTRING, PWSTR},
    Win32::{
        Devices::FunctionDiscovery::{PKEY_DeviceInterface_FriendlyName, PKEY_Device_DeviceDesc},
        Foundation::{CloseHandle, PROPERTYKEY},
        Media::Audio::{
            eCapture, eRender, AudioSessionStateActive, AudioSessionStateExpired, EDataFlow,
            Endpoints::{IAudioEndpointVolume, IAudioMeterInformation},
            IAudioSessionControl2, IAudioSessionManager2, IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator, DEVICE_STATE_ACTIVE,
        },
        System::Com::{CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_ALL, COINIT_MULTITHREADED, STGM_READ},
        System::Threading::{OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION},
    },
};

const VIRTUAL: &str = "SteelSeries Sonar Virtual Audio Device";

#[derive(Debug, Clone, PartialEq)]
pub struct Device {
    pub id: String,
    /// Name of the endpoint, for example `Speakers` or `SteelSeries Sonar - Gaming`
    pub name: String,
    /// Name of the hardware or driver behind it
    pub adapter: String,
}

impl Device {
    pub fn is_virtual(&self) -> bool {
        self.adapter == VIRTUAL
    }
}

/// COM for the current thread, for as long as this value lives.
pub struct Com;

impl Com {
    pub fn new() -> Result<Self> {
        // SAFETY: balanced by the drop below, on the same thread because this value is not sent anywhere.
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok()? };
        Ok(Self)
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        // SAFETY: matches the successful call in `new`.
        unsafe { CoUninitialize() }
    }
}

fn enumerator() -> Result<IMMDeviceEnumerator> {
    // SAFETY: plain COM activation. Fails cleanly when COM is not initialised.
    unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
}

pub(crate) fn open(id: &str) -> Result<IMMDevice> {
    // SAFETY: the string lives through the call.
    unsafe { enumerator()?.GetDevice(&HSTRING::from(id)) }
}

/// Copies a string that COM allocated for us, and frees it.
///
/// # Safety
/// `p` must be a valid string from `CoTaskMemAlloc`, not used again.
unsafe fn take(p: PWSTR) -> String {
    // SAFETY: promised by the caller.
    unsafe {
        let s = String::from_utf16_lossy(p.as_wide());
        CoTaskMemFree(Some(p.0.cast()));
        s
    }
}

/// Every active device that plays sound.
pub fn list() -> Result<Vec<Device>> {
    endpoints(eRender)
}

/// Every active device that records sound.
pub fn inputs() -> Result<Vec<Device>> {
    endpoints(eCapture)
}

fn endpoints(flow: EDataFlow) -> Result<Vec<Device>> {
    // SAFETY: plain COM calls on interfaces that live through this block.
    unsafe {
        let all = enumerator()?.EnumAudioEndpoints(flow, DEVICE_STATE_ACTIVE)?;
        let mut out = vec![];
        for i in 0..all.GetCount()? {
            let d = all.Item(i)?;
            let store = d.OpenPropertyStore(STGM_READ)?;
            let text = |k: &PROPERTYKEY| store.GetValue(k).map(|v| v.to_string()).unwrap_or_default();
            out.push(Device {
                id: take(d.GetId()?),
                name: text(&PKEY_Device_DeviceDesc),
                adapter: text(&PKEY_DeviceInterface_FriendlyName),
            });
        }
        Ok(out)
    }
}

/// Volume of a device: linear slider position, the same in dB, and whether it is muted.
pub fn volume(id: &str) -> Result<(f32, f32, bool)> {
    // SAFETY: plain COM calls on an interface that lives through this block.
    unsafe {
        let v: IAudioEndpointVolume = open(id)?.Activate(CLSCTX_ALL, None)?;
        Ok((v.GetMasterVolumeLevelScalar()?, v.GetMasterVolumeLevel()?, v.GetMute()?.as_bool()))
    }
}

pub fn set_volume(id: &str, scalar: f32) -> Result<()> {
    // SAFETY: as above.
    unsafe {
        let v: IAudioEndpointVolume = open(id)?.Activate(CLSCTX_ALL, None)?;
        v.SetMasterVolumeLevelScalar(scalar.clamp(0.0, 1.0), std::ptr::null())
    }
}

pub fn set_mute(id: &str, mute: bool) -> Result<()> {
    // SAFETY: as above.
    unsafe {
        let v: IAudioEndpointVolume = open(id)?.Activate(CLSCTX_ALL, None)?;
        v.SetMute(mute, std::ptr::null())
    }
}

/// Loudest sample that a device plays now, from 0 to 1
pub fn peak(id: &str) -> Result<f32> {
    // SAFETY: plain COM calls on an interface that lives through this block.
    unsafe { open(id)?.Activate::<IAudioMeterInformation>(CLSCTX_ALL, None)?.GetPeakValue() }
}

/// Process id of every program connected to a device, and whether it plays now.
pub fn sessions(id: &str) -> Result<Vec<(u32, bool)>> {
    // SAFETY: plain COM calls on interfaces that live through this block.
    unsafe {
        let all = open(id)?.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None)?.GetSessionEnumerator()?;
        let mut out = vec![];
        for i in 0..all.GetCount()? {
            let Ok(s) = all.GetSession(i).and_then(|s| s.cast::<IAudioSessionControl2>()) else {
                continue;
            };
            let state = s.GetState()?;
            // The pid is 0 for the system sounds.
            let pid = s.GetProcessId().unwrap_or_default();
            if pid != 0 && state != AudioSessionStateExpired {
                out.push((pid, state == AudioSessionStateActive));
            }
        }
        Ok(out)
    }
}

/// File name of a running program
pub fn program(pid: u32) -> Option<String> {
    // SAFETY: the handle is closed once, and the length belongs to the buffer.
    let path = unsafe {
        let p = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut b = [0u16; 1024];
        let mut n = b.len() as u32;
        let r = QueryFullProcessImageNameW(p, PROCESS_NAME_WIN32, PWSTR(b.as_mut_ptr()), &mut n);
        let _ = CloseHandle(p);
        r.ok()?;
        String::from_utf16_lossy(&b[..n as usize])
    };
    path.rsplit('\\').next().map(str::to_string)
}

/// The first wanted device that is there, else any real device. Never a virtual channel: that would feed back.
pub fn pick<'a>(all: &'a [Device], wanted: &[String]) -> Option<&'a Device> {
    let real = || all.iter().filter(|d| !d.is_virtual());
    wanted.iter().find_map(|w| real().find(|d| d.id == *w)).or_else(|| real().next())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_choice() {
        let d = |id: &str, adapter: &str| Device {
            id: id.into(),
            name: String::new(),
            adapter: adapter.into(),
        };
        let all = [d("v", VIRTUAL), d("a", "Realtek"), d("b", "Headset")];
        let id = |w: &[&str]| pick(&all, &w.iter().map(|s| s.to_string()).collect::<Vec<_>>()).map(|d| d.id.as_str());
        assert_eq!(id(&["b", "a"]), Some("b"));
        assert_eq!(id(&["gone", "b"]), Some("b"));
        assert_eq!(id(&["v"]), Some("a"));
        assert_eq!(id(&[]), Some("a"));
        assert_eq!(pick(&all[..1], &[]), None);
    }
}
