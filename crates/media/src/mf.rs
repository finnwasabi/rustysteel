//! Small helpers around Media Foundation
use std::sync::Arc;
use windows::{core::Result, Win32::Media::MediaFoundation::*};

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
