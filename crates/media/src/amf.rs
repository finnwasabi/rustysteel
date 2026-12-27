//! H.264 and HEVC on AMD cards without Media Foundation in between. Media Foundation's encoder keeps a thread of its own that
//! costs as much as the encoding, and this has none. The interfaces are those of AMD's Advanced Media Framework, which comes with
//! the driver: every object starts with a table of functions, and the numbers below are places in that table.
use crate::{
    gpu::{self, Codec, Encoding, Size},
    mf::Packet,
};
use std::{
    ffi::c_void,
    ptr::{null_mut, NonNull},
};
use windows::{
    core::{s, w, Error, Interface, Result, PCWSTR},
    Win32::{
        Foundation::E_FAIL,
        Graphics::Direct3D11::{ID3D11Device, ID3D11Texture2D},
        Media::MediaFoundation::*,
        System::LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32},
    },
};

/// The version of the interfaces that is asked for. Newer drivers still know older ones.
const VERSION: u64 = 1 << 48 | 4 << 32 | 30 << 16;
const DX11: i32 = 110;
const NV12: i32 = 1;
/// No packet is ready.
const REPEAT: i32 = 24;
const INPUT_FULL: i32 = 25;

const BALANCED: u64 = 0;
const QUALITY: u64 = 2;

// Places in the tables
const RELEASE: usize = 1;
const SET_PROPERTY: usize = 3;
const GET_PROPERTY: usize = 4;
const CONTEXT_INIT_DX11: usize = 18;
const CONTEXT_WRAP_DX11: usize = 49;
const ENCODER_INIT: usize = 17;
const ENCODER_SUBMIT: usize = 22;
const ENCODER_QUERY: usize = 23;
const DATA_SET_PTS: usize = 19;
const DATA_GET_PTS: usize = 20;
const DATA_SET_DURATION: usize = 21;
const BUFFER_SIZE: usize = 24;
const BUFFER_NATIVE: usize = 25;

const BOOL: u32 = 1;
const INT: u32 = 2;
const SIZE: u32 = 5;
const RATE: u32 = 7;
const INTERFACE: u32 = 12;

/// A value of any kind, as AMF passes them around
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Variant {
    kind: u32,
    value: [u64; 2],
}

type Raw = *mut c_void;

/// An object of AMF, released at the end
struct Object(NonNull<c_void>);

// SAFETY: the objects are free threaded, as the documentation of AMF says.
unsafe impl Send for Object {}
// SAFETY: the name in it is a constant of the program.
unsafe impl Send for Encoder {}

impl Drop for Object {
    fn drop(&mut self) {
        // SAFETY: this holds one reference.
        unsafe { self.function::<extern "system" fn(Raw) -> i32>(RELEASE)(self.raw()) };
    }
}

fn check(what: &str, r: i32) -> Result<()> {
    match r {
        0 => Ok(()),
        r => Err(Error::new(E_FAIL, format!("AMF says {r} to {what}"))),
    }
}

/// # Safety
/// `F` must be the type of the function at this place in the table of the object.
unsafe fn function<F: Copy>(object: Raw, place: usize) -> F {
    let table = *object.cast::<*const F>();
    *table.add(place)
}

impl Object {
    fn raw(&self) -> Raw {
        self.0.as_ptr()
    }

    /// # Safety
    /// As for `function`
    unsafe fn function<F: Copy>(&self, place: usize) -> F {
        function(self.raw(), place)
    }

    /// Hands over what a function has made.
    unsafe fn made(what: &str, make: impl FnOnce(*mut Raw) -> i32) -> Result<Self> {
        let mut p = null_mut();
        check(what, make(&mut p))?;
        NonNull::new(p).map(Self).ok_or_else(|| E_FAIL.into())
    }

    fn set(&self, name: PCWSTR, kind: u32, value: u64) -> Result<()> {
        // SAFETY: the name ends with a zero, and the table is that of a property storage.
        let r = unsafe {
            let f: extern "system" fn(Raw, PCWSTR, Variant) -> i32 = self.function(SET_PROPERTY);
            f(self.raw(), name, Variant { kind, value: [value, 0] })
        };
        // SAFETY: as above.
        check(&unsafe { name.to_string() }.unwrap_or_default(), r)
    }

    fn get(&self, name: PCWSTR) -> Result<Variant> {
        let mut v = Variant::default();
        // SAFETY: as in `set`, and the result lives through the call.
        unsafe {
            let f: extern "system" fn(Raw, PCWSTR, *mut Variant) -> i32 = self.function(GET_PROPERTY);
            check(&name.to_string().unwrap_or_default(), f(self.raw(), name, &mut v))?;
        }
        Ok(v)
    }

    /// # Safety
    /// Only for a buffer in the memory of the processor
    unsafe fn bytes(&self) -> &[u8] {
        let size: extern "system" fn(Raw) -> usize = self.function(BUFFER_SIZE);
        let native: extern "system" fn(Raw) -> *const u8 = self.function(BUFFER_NATIVE);
        let (p, n) = (native(self.raw()), size(self.raw()));
        if p.is_null() || n == 0 {
            return &[];
        }
        std::slice::from_raw_parts(p, n)
    }
}

pub struct Encoder {
    // Released in this order
    encoder: Object,
    context: Object,
    /// The property that tells key frames from others
    kind: PCWSTR,
    /// Every picture is shown this long.
    duration: i64,
    /// Pictures that have gone in, and packets that have come out
    given: u64,
    taken: u64,
}

impl Encoder {
    /// Also returns what a file has to know. Fails when the card is not from AMD, or for another codec than H.264 and HEVC.
    pub fn new(dev: &ID3D11Device, e: &Encoding) -> Result<(Self, IMFMediaType)> {
        let id = match e.codec {
            Codec::H264 => w!("AMFVideoEncoderVCE_AVC"),
            Codec::Hevc => w!("AMFVideoEncoderHW_HEVC"),
            Codec::Av1 => return Err(Error::new(MF_E_UNSUPPORTED_FORMAT, "only for H.264 and HEVC")),
        };
        type Init = extern "C" fn(u64, *mut Raw) -> i32;
        // SAFETY: the library is only taken from the folder of Windows, and is never let go. Every function has the type that
        // the headers of AMF give it, and every pointer lives through its call.
        unsafe {
            let library = LoadLibraryExW(w!("amfrt64.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32)?;
            let init: Init = std::mem::transmute(GetProcAddress(library, s!("AMFInit")).ok_or(E_FAIL)?);
            let mut factory = null_mut();
            check("AMFInit", init(VERSION, &mut factory))?;
            if factory.is_null() {
                return Err(E_FAIL.into());
            }
            // The factory is one for the whole process, and is not counted.
            let make: extern "system" fn(Raw, *mut Raw) -> i32 = function(factory, 0);
            let context = Object::made("a context", |p| make(factory, p))?;
            let start: extern "system" fn(Raw, Raw, i32) -> i32 = context.function(CONTEXT_INIT_DX11);
            check("the graphics card", start(context.raw(), dev.as_raw(), DX11))?;
            let make: extern "system" fn(Raw, Raw, PCWSTR, *mut Raw) -> i32 = function(factory, 1);
            let encoder = Object::made("an encoder", |p| make(factory, context.raw(), id, p))?;

            let hevc = e.codec == Codec::Hevc;
            let profile = if hevc {
                1
            } else if e.high {
                100
            } else {
                77
            };
            let pair = |(a, b): Size| a as u64 | (b as u64) << 32;
            let bitrate = e.kbps as u64 * 1000;
            let quality = match (hevc, e.easy()) {
                (true, true) => 0,
                (true, false) => 5,
                (false, true) => QUALITY,
                (false, false) => BALANCED,
            };
            // Transcoding, which means nothing is given up for speed
            encoder.set(if hevc { w!("HevcUsage") } else { w!("Usage") }, INT, 0)?;
            // HEVC has names of its own for the same things.
            for (name, name_hevc, kind, value) in [
                (w!("Profile"), w!("HevcProfile"), INT, profile),
                (w!("FrameSize"), w!("HevcFrameSize"), SIZE, pair(e.size)),
                (w!("FrameRate"), w!("HevcFrameRate"), RATE, pair(e.fps)),
                // Peak constrained, as with Media Foundation
                (w!("RateControlMethod"), w!("HevcRateControlMethod"), INT, 2),
                (w!("TargetBitrate"), w!("HevcTargetBitrate"), INT, bitrate),
                (w!("PeakBitrate"), w!("HevcPeakBitrate"), INT, bitrate / 2 * 3),
                (w!("VBVBufferSize"), w!("HevcVBVBufferSize"), INT, bitrate / 2 * 3),
                (w!("IDRPeriod"), w!("HevcGOPSize"), INT, e.key_every as u64),
                // Parameters in front of every key frame
                (
                    w!("HeaderInsertionSpacing"),
                    w!("HevcHeaderInsertionMode"),
                    INT,
                    if hevc { 2 } else { e.key_every as u64 },
                ),
            ] {
                encoder.set(if hevc { name_hevc } else { name }, kind, value)?;
            }
            if hevc {
                let _ = encoder.set(w!("HevcProfileLevel"), INT, level_hevc(e));
            } else {
                encoder.set(w!("BPicturesPattern"), INT, 0)?;
                let _ = encoder.set(w!("MaxConsecutiveBPictures"), INT, 0);
                let _ = encoder.set(w!("ProfileLevel"), INT, level(e));
            }
            for (name, name_hevc, kind, value) in [
                (w!("LowLatencyInternal"), w!("LowLatencyInternal"), BOOL, 1),
                (w!("QualityPreset"), w!("HevcQualityPreset"), INT, quality),
                // BT.709 in the range of video, as the scaler makes it
                (w!("FullRangeColor"), w!("HevcNominalRange"), if hevc { INT } else { BOOL }, 0),
                (w!("OutColorProfile"), w!("HevcOutColorProfile"), INT, 1),
                (w!("OutColorTransferChar"), w!("HevcOutColorTransferChar"), INT, 1),
                (w!("OutColorPrimaries"), w!("HevcOutColorPrimaries"), INT, 1),
            ] {
                let _ = encoder.set(if hevc { name_hevc } else { name }, kind, value);
                // the picture is fine without them
            }
            let start: extern "system" fn(Raw, i32, i32, i32) -> i32 = encoder.function(ENCODER_INIT);
            check("the size", start(encoder.raw(), NV12, e.size.0 as i32, e.size.1 as i32))?;

            let extra = encoder.get(if hevc { w!("HevcExtraData") } else { w!("ExtraData") })?;
            let head = NonNull::new(extra.value[0] as Raw).filter(|_| extra.kind == INTERFACE).ok_or(E_FAIL)?;
            let head = Object(head).bytes().to_vec();
            let ty = gpu::kind(&e.codec.id(), e)?;
            ty.SetUINT32(&MF_MT_AVG_BITRATE, e.kbps * 1000)?;
            ty.SetUINT32(&MF_MT_MPEG2_PROFILE, profile as u32)?;
            ty.SetBlob(&MF_MT_MPEG_SEQUENCE_HEADER, &head)?;
            let new = Self {
                encoder,
                context,
                kind: if hevc { w!("HevcOutputDataType") } else { w!("OutputDataType") },
                duration: 10_000_000 * e.fps.1 as i64 / e.fps.0 as i64,
                given: 0,
                taken: 0,
            };
            Ok((new, ty))
        }
    }

    /// Gives a picture to the encoder, which reads it later. False when it has no room yet.
    pub fn give(&mut self, picture: &ID3D11Texture2D, time: i64) -> Result<bool> {
        // A new object each time, because the time is kept in it, and a still picture goes in again while the encoder has it.
        // SAFETY: the texture lives through the call, and the object holds on to it after that.
        let p = unsafe {
            let wrap: extern "system" fn(Raw, Raw, *mut Raw, Raw) -> i32 = self.context.function(CONTEXT_WRAP_DX11);
            Object::made("a picture", |p| wrap(self.context.raw(), picture.as_raw(), p, null_mut()))?
        };
        // SAFETY: the functions of a picture and of the encoder, with the types that the headers give them.
        let r = unsafe {
            let set: extern "system" fn(Raw, i64) = p.function(DATA_SET_PTS);
            set(p.raw(), time);
            let set: extern "system" fn(Raw, i64) = p.function(DATA_SET_DURATION);
            set(p.raw(), self.duration);
            let give: extern "system" fn(Raw, Raw) -> i32 = self.encoder.function(ENCODER_SUBMIT);
            give(self.encoder.raw(), p.raw())
        };
        if r == INPUT_FULL {
            return Ok(false);
        }
        check("a new picture", r)?;
        self.given += 1;
        Ok(true)
    }

    /// Pictures that are still inside
    pub fn inside(&self) -> u64 {
        self.given - self.taken
    }

    /// The next packet, when it is ready
    pub fn take(&mut self) -> Result<Option<Packet>> {
        if self.inside() == 0 {
            return Ok(None);
        }
        // SAFETY: as above. What comes out of an encoder is a buffer in the memory of the processor.
        unsafe {
            let ask: extern "system" fn(Raw, *mut Raw) -> i32 = self.encoder.function(ENCODER_QUERY);
            let mut p = null_mut();
            let r = ask(self.encoder.raw(), &mut p);
            let Some(b) = NonNull::new(p).map(Object) else {
                return if r == 0 || r == REPEAT {
                    Ok(None)
                } else {
                    check("a finished picture", r).map(|()| None)
                };
            };
            self.taken += 1;
            let time: extern "system" fn(Raw) -> i64 = b.function(DATA_GET_PTS);
            Ok(Some(Packet {
                data: b.bytes().into(),
                time: time(b.raw()),
                duration: self.duration,
                key: b.get(self.kind)?.value[0] == 0,
            }))
        }
    }
}

/// The lowest H.264 level that has room for this many blocks a second and in a picture
fn level(e: &Encoding) -> u64 {
    let blocks = e.size.0.div_ceil(16) as u64 * e.size.1.div_ceil(16) as u64;
    let speed = blocks * e.fps.0 as u64 / e.fps.1 as u64;
    [
        (40, 8_192, 245_760),
        (42, 8_704, 522_240),
        (50, 22_080, 589_824),
        (51, 36_864, 983_040),
        (52, 36_864, 2_073_600),
        (60, 139_264, 4_177_920),
        (61, 139_264, 8_355_840),
    ]
    .iter()
    .find(|l| blocks <= l.1 && speed <= l.2)
    .map_or(62, |l| l.0)
}

/// The same for HEVC, where 30 stands for level 1. The bitrate counts too, because many phones only play the lower levels.
fn level_hevc(e: &Encoding) -> u64 {
    let dots = e.size.0 as u64 * e.size.1 as u64;
    let speed = dots * e.fps.0 as u64 / e.fps.1 as u64;
    [
        (120, 2_228_224, 66_846_720, 12_000),
        (123, 2_228_224, 133_693_440, 20_000),
        (150, 8_912_896, 267_386_880, 25_000),
        (153, 8_912_896, 534_773_760, 40_000),
        (156, 8_912_896, 1_069_547_520, 60_000),
        (183, 35_651_584, 2_139_095_040, 120_000),
    ]
    .iter()
    .find(|l| dots <= l.1 && speed <= l.2 && e.kbps / 2 * 3 <= l.3)
    .map_or(186, |l| l.0)
}
