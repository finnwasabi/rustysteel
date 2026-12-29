//! Which device Windows gives to a program, the same setting as in the volume mixer of Windows.
//!
//! Windows does not document this interface. EarTrumpet and SoundSwitch use it too, and the layout below is the same on
//! Windows 10 and later. Older Windows uses another id for it. Windows keeps the choice for the program file, also
//! after a restart. It refuses programs that have not used sound yet.
use std::ffi::c_void;
use windows::{
    core::{h, IInspectable_Vtbl, IUnknown, Interface, Result, GUID, HRESULT, HSTRING},
    Win32::{
        Foundation::E_NOINTERFACE,
        Media::Audio::{eConsole, eMultimedia, eRender, EDataFlow, ERole},
        System::WinRT::{IActivationFactory, RoGetActivationFactory},
    },
};

const CONFIG: GUID = GUID::from_u128(0xab3d4648_e242_459f_b02f_541c70306324);
/// Windows builds before 21390, including every Windows 10, use this id.
const CONFIG_OLD: GUID = GUID::from_u128(0x2a59116d_6c4f_45e0_a74f_707e3fef9258);
/// Around a device id, for devices that play
const PREFIX: &str = r"\\?\SWD#MMDEVAPI#";
const SUFFIX: &str = "#{e6327cad-dcec-4949-ae8a-991e976a79d2}";
/// Calls keep the device of Windows, whatever is chosen here.
const ROLES: [ERole; 2] = [eConsole, eMultimedia];

#[repr(C)]
struct ConfigVtbl {
    base: IInspectable_Vtbl,
    skip: [usize; 19],
    set: unsafe extern "system" fn(*mut c_void, u32, EDataFlow, ERole, *mut c_void) -> HRESULT,
    get: unsafe extern "system" fn(*mut c_void, u32, EDataFlow, ERole, *mut *mut c_void) -> HRESULT,
}

pub struct Router(IUnknown);

impl Router {
    /// COM must be ready on this thread.
    pub fn new() -> Result<Self> {
        // SAFETY: `query` hands over one reference for either id, which `from_raw` takes.
        unsafe {
            let f: IActivationFactory = RoGetActivationFactory(h!("Windows.Media.Internal.AudioPolicyConfig"))?;
            let mut p = std::ptr::null_mut();
            let hr = f.query(&CONFIG, &mut p);
            if hr == E_NOINTERFACE {
                f.query(&CONFIG_OLD, &mut p).ok()?;
            } else {
                hr.ok()?;
            }
            Ok(Self(IUnknown::from_raw(p)))
        }
    }

    fn table(&self) -> &ConfigVtbl {
        // SAFETY: the interface was asked for by one of its two ids, and both have this layout.
        unsafe { &**(self.0.as_raw() as *const *const ConfigVtbl) }
    }

    /// Id of the device that a program was given, or `None` when it uses the default of Windows.
    pub fn device(&self, pid: u32) -> Result<Option<String>> {
        let mut text = HSTRING::new();
        // SAFETY: on success the string is ours, and `text` frees it. An empty string is a null pointer.
        unsafe { (self.table().get)(self.0.as_raw(), pid, eRender, eMultimedia, (&raw mut text).cast()).ok()? };
        let text = text.to_string_lossy();
        let id = text.strip_prefix(PREFIX).and_then(|t| t.strip_suffix(SUFFIX));
        Ok(id.map(Into::into))
    }

    /// Gives a program a device, or with `None` the default of Windows. Most programs follow at once.
    pub fn set(&self, pid: u32, device: Option<&str>) -> Result<()> {
        let id = device.map(|d| HSTRING::from(format!("{PREFIX}{d}{SUFFIX}"))).unwrap_or_default();
        for role in ROLES {
            // SAFETY: the string lives through the call, which copies it. An `HSTRING` is one pointer.
            unsafe { (self.table().set)(self.0.as_raw(), pid, eRender, role, std::mem::transmute_copy(&id)).ok()? };
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::device::{self, Com};

    /// Only this test program is moved, and its setting is taken back.
    #[test]
    fn a_program_goes_to_a_device_and_back() {
        let _com = Com::new().unwrap();
        // A machine without a sound card, as in CI, has nothing to try this with.
        let Some(d) = device::list().ok().and_then(|all| all.into_iter().next()) else {
            return;
        };
        device::sessions(&d.id).unwrap(); // makes Windows know this program as one with sound
        let (r, me) = (Router::new().unwrap(), std::process::id());
        let before = r.device(me);
        let set = r.set(me, Some(&d.id));
        let during = r.device(me);
        let cleared = r.set(me, None);
        let after = r.device(me);
        assert_eq!(before.unwrap(), None);
        set.unwrap();
        assert_eq!(during.unwrap(), Some(d.id));
        cleared.unwrap();
        assert_eq!(after.unwrap(), None);
    }
}
