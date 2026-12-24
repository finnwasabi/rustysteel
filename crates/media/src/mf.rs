//! Small helpers around Media Foundation
use std::{
    path::{Component, Path, Prefix},
    sync::Arc,
};
use windows::{
    core::{Result, HSTRING},
    Win32::Media::MediaFoundation::*,
};

/// Media Foundation refuses paths of 260 characters, whatever the settings of Windows say, but not when they are written like
/// this. A short path stays as it is.
pub fn address(path: &Path) -> HSTRING {
    let whole = std::path::absolute(path).unwrap_or_else(|_| path.into());
    let text = whole.display().to_string();
    let prefix = match whole.components().next() {
        _ if text.encode_utf16().count() < 240 => return HSTRING::from(path),
        Some(Component::Prefix(p)) => p.kind(),
        _ => return HSTRING::from(path),
    };
    match prefix {
        Prefix::Disk(_) => format!(r"\\?\{text}").into(),
        Prefix::UNC(..) => format!(r"\\?\UNC\{}", &text[2..]).into(),
        _ => HSTRING::from(path),
    }
}

/// Opens a file for reading. Its way by name does not take a long path on every PC, even when it is written like that.
pub fn reader(path: &Path, attributes: Option<&IMFAttributes>) -> Result<IMFSourceReader> {
    let name = address(path);
    // SAFETY: plain Media Foundation calls, and the reader keeps the file open.
    unsafe {
        if !name.to_string_lossy().starts_with(r"\\?\") {
            return MFCreateSourceReaderFromURL(&name, attributes);
        }
        let file = MFCreateFile(MF_ACCESSMODE_READ, MF_OPENMODE_FAIL_IF_NOT_EXIST, MF_FILEFLAGS_NONE, &name)?;
        MFCreateSourceReaderFromByteStream(&file, attributes)
    }
}

/// An encoded picture or piece of sound, times in 100 ns units
#[derive(Clone)]
pub struct Packet {
    pub data: Arc<[u8]>,
    pub time: i64,
    pub duration: i64,
    pub key: bool,
}

impl Packet {
    pub fn end(&self) -> i64 {
        self.time + self.duration
    }
}

pub fn sample(data: &[u8], time: i64, duration: i64) -> Result<IMFSample> {
    // SAFETY: the buffer is created with the length that is copied into it.
    unsafe {
        let b = MFCreateMemoryBuffer(data.len() as u32)?;
        let mut p = std::ptr::null_mut();
        b.Lock(&mut p, None, None)?;
        std::ptr::copy_nonoverlapping(data.as_ptr(), p, data.len());
        b.Unlock()?;
        b.SetCurrentLength(data.len() as u32)?;
        let s = MFCreateSample()?;
        s.AddBuffer(&b)?;
        s.SetSampleTime(time)?;
        s.SetSampleDuration(duration)?;
        Ok(s)
    }
}

pub fn bytes(b: &IMFMediaBuffer) -> Result<Arc<[u8]>> {
    let (mut p, mut n) = (std::ptr::null_mut(), 0);
    // SAFETY: the buffer stays locked while it is copied.
    unsafe {
        b.Lock(&mut p, None, Some(&mut n))?;
        let data = std::slice::from_raw_parts(p, n as usize).into();
        b.Unlock()?;
        Ok(data)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_long_paths_are_written_in_another_way() {
        let long = "x".repeat(250);
        assert_eq!(address(Path::new(r"C:\a\b.mp4")), r"C:\a\b.mp4");
        assert_eq!(address(Path::new(&format!("C:/a/{long}"))), format!(r"\\?\C:\a\{long}"));
        assert_eq!(address(Path::new(&format!(r"\\pc\clips\{long}"))), format!(r"\\?\UNC\pc\clips\{long}"));
        let already = format!(r"\\?\C:\{long}");
        assert_eq!(address(Path::new(&already)), already);
    }
}
