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

/// A balanced Media Foundation and MTA scope for reusable worker threads.
/// It cannot be sent to another thread, and existing whole-process capture
/// startup remains unchanged.
pub struct ScopedMedia(std::marker::PhantomData<std::rc::Rc<()>>);

pub fn scope() -> windows::core::Result<ScopedMedia> {
    use windows::Win32::{
        Media::MediaFoundation::{MFStartup, MFSTARTUP_FULL, MF_VERSION},
        System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED},
    };
    // SAFETY: successful COM startup is balanced on this thread, including
    // when Media Foundation startup fails.
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
        if let Err(e) = MFStartup(MF_VERSION, MFSTARTUP_FULL) {
            CoUninitialize();
            return Err(e);
        }
    }
    Ok(ScopedMedia(std::marker::PhantomData))
}

impl Drop for ScopedMedia {
    fn drop(&mut self) {
        use windows::Win32::{Media::MediaFoundation::MFShutdown, System::Com::CoUninitialize};
        // SAFETY: balances the successful calls in scope(), on their own
        // ordinary worker thread, not a Media Foundation work-queue callback.
        unsafe {
            let _ = MFShutdown();
            CoUninitialize();
        }
    }
}
