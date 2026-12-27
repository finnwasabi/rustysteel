//! Pictures and sound of clips: hardware encoding, MP4 files, and everything the clip editor does with them.
pub mod amf;
pub mod av1;
pub mod export;
pub mod gpu;
pub mod h264;
pub mod hevc;
pub mod live;
pub mod mf;
pub mod mp4;
pub mod paint;
pub mod picture;
pub mod sound;

/// Sets up Media Foundation for the process and COM for this thread. Neither is ever taken down.
pub fn start() -> windows::core::Result<()> {
    use windows::Win32::{
        Media::MediaFoundation::{MFStartup, MFSTARTUP_FULL, MF_VERSION},
        System::Com::{CoInitializeEx, COINIT_MULTITHREADED},
    };
    // SAFETY: no preconditions, and both can be called again.
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
        MFStartup(MF_VERSION, MFSTARTUP_FULL)
    }
}
