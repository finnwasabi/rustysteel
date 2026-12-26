//! Hardware encoding and scaling. Pictures stay in the memory of the graphics card.
use crate::mf::{self, Packet};
use std::{cell::RefCell, mem::ManuallyDrop};
use windows::{
    core::{Error, Interface, Result, BOOL, GUID},
    Win32::{
        Foundation::{E_FAIL, HMODULE, RECT},
        Graphics::{
            Direct3D::D3D_DRIVER_TYPE_HARDWARE,
            Direct3D11::*,
            Dxgi::{Common::*, IDXGIDevice},
        },
        Media::MediaFoundation::*,
        System::{
            Com::{CoTaskMemFree, StructuredStorage::PROPVARIANT},
            Variant::VARIANT,
        },
    },
};

pub type Size = (u32, u32);

/// The graphics card, with less weight than the programs of the user
pub fn device() -> Result<(ID3D11Device, ID3D11DeviceContext)> {
    // SAFETY: plain creation, the results are checked.
    unsafe {
        let (mut dev, mut ctx) = (None, None);
        D3D11CreateDevice(
            None,
            D3D_DRIVER_TYPE_HARDWARE,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
            None,
            D3D11_SDK_VERSION,
            Some(&mut dev),
            None,
            Some(&mut ctx),
        )?;
        let (dev, ctx) = (dev.ok_or(E_FAIL)?, ctx.ok_or(E_FAIL)?);
        let _ = dev.cast::<ID3D11Multithread>()?.SetMultithreadProtected(true);
        let _ = dev.cast::<IDXGIDevice>()?.SetGPUThreadPriority(-3); // the game goes first
        Ok((dev, ctx))
    }
}

/// Lets Media Foundation work with this device.
pub fn manager(dev: &ID3D11Device) -> Result<IMFDXGIDeviceManager> {
    let (mut token, mut manager) = (0, None);
    // SAFETY: plain calls, the token comes from the first one.
    unsafe {
        MFCreateDXGIDeviceManager(&mut token, &mut manager)?;
        let manager = manager.ok_or(E_FAIL)?;
        manager.ResetDevice(dev, token)?;
        Ok(manager)
    }
}

/// Where a source of another shape goes: centred, with black bars.
pub fn fit((sw, sh): Size, (ow, oh): Size) -> RECT {
    let scale = f64::min(ow as f64 / sw as f64, oh as f64 / sh as f64);
    let (w, h) = ((sw as f64 * scale).round() as i32, (sh as f64 * scale).round() as i32);
    let (x, y) = ((ow as i32 - w) / 2, (oh as i32 - h) / 2);
    RECT {
        left: x,
        top: y,
        right: x + w,
        bottom: y + h,
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Rate {
    /// While recording: every picture comes out at once
    Live,
    /// For files, where the encoder may look ahead
    Variable,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Codec {
    H264,
    Hevc,
    Av1,
}

#[derive(Debug, Clone, Copy)]
pub struct Encoding {
    pub codec: Codec,
    pub size: Size,
    /// Frames per second, as a fraction
    pub fps: (u32, u32),
    pub kbps: u32,
    /// Frames from one key frame to the next
    pub key_every: u32,
    pub rate: Rate,
    /// High profile of H.264, or Main
    pub high: bool,
}

impl Encoding {
    /// Little enough for any encoder to take more care: 1080p at 60 frames per second
    pub(crate) fn easy(&self) -> bool {
        self.size.0 as u64 * self.size.1 as u64 * self.fps.0 as u64 <= 1920 * 1088 * 60 * self.fps.1 as u64
    }
}

impl Codec {
    pub(crate) fn id(self) -> GUID {
        match self {
            Self::H264 => MFVideoFormat_H264,
            Self::Hevc => MFVideoFormat_HEVC,
            Self::Av1 => MFVideoFormat_AV1,
        }
    }
}

/// The hardware encoder for a codec. `refused` hears of options that it does not know.
pub fn encoder(manager: &IMFDXGIDeviceManager, e: &Encoding, refused: impl Fn(String)) -> Result<IMFTransform> {
    // SAFETY: plain Media Foundation calls. The list is freed as documented, and its members are owned here.
    unsafe {
        let codec = e.codec.id();
        let wanted = MFT_REGISTER_TYPE_INFO {
            guidMajorType: MFMediaType_Video,
            guidSubtype: codec,
        };
        let (mut list, mut n) = (std::ptr::null_mut(), 0);
        MFTEnumEx(
            MFT_CATEGORY_VIDEO_ENCODER,
            MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_SORTANDFILTER,
            None,
            Some(&wanted),
            &mut list,
            &mut n,
        )?;
        if list.is_null() || n == 0 {
            return Err(Error::new(MF_E_NOT_FOUND, format!("no hardware encoder for {:?}", e.codec)));
        }
        let found: Vec<IMFActivate> = std::slice::from_raw_parts_mut(list, n as usize)
            .iter_mut()
            .filter_map(Option::take)
            .collect();
        CoTaskMemFree(Some(list.cast()));
        // With two graphics chips in the PC there are encoders of both, and only those of our device can take its pictures.
        let mut result = Err(Error::from(MF_E_NOT_FOUND));
        for f in found {
            result = f
                .ActivateObject::<IMFTransform>()
                .and_then(|enc| set_up(&enc, manager, e, &refused).map(|()| enc));
            match &result {
                Ok(_) => break,
                Err(e) => refused(format!("an encoder cannot be used: {e}")),
            }
        }
        result
    }
}

/// What Media Foundation calls pictures of this size, rate and format, with the colours of HD video
pub(crate) fn kind(format: &GUID, e: &Encoding) -> Result<IMFMediaType> {
    let (w, h) = e.size;
    // SAFETY: plain calls on an object that is made here.
    unsafe {
        let t = MFCreateMediaType()?;
        t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        t.SetGUID(&MF_MT_SUBTYPE, format)?;
        t.SetUINT64(&MF_MT_FRAME_SIZE, (w as u64) << 32 | h as u64)?;
        t.SetUINT64(&MF_MT_FRAME_RATE, (e.fps.0 as u64) << 32 | e.fps.1 as u64)?;
        t.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, 1 << 32 | 1)?;
        t.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
        t.SetUINT32(&MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709.0 as u32)?;
        t.SetUINT32(&MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_709.0 as u32)?;
        t.SetUINT32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0 as u32)?;
        t.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32)?;
        Ok(t)
    }
}

/// # Safety
/// `enc` must be new, and used on this thread.
unsafe fn set_up(enc: &IMFTransform, manager: &IMFDXGIDeviceManager, e: &Encoding, refused: &impl Fn(String)) -> Result<()> {
    let codec = e.codec.id();
    let attr = enc.GetAttributes()?;
    attr.SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1)?;
    if e.rate == Rate::Live {
        let _ = attr.SetUINT32(&MF_LOW_LATENCY, 1);
    }
    enc.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, manager.as_raw() as usize)?;
    let bitrate = e.kbps * 1000;
    let mut options = vec![
        // Constant would cap key frames too, and on a still screen that blurs one picture every second.
        (
            CODECAPI_AVEncCommonRateControlMode,
            eAVEncCommonRateControlMode_PeakConstrainedVBR.0 as u32,
        ),
        (CODECAPI_AVEncCommonMeanBitRate, bitrate),
        (CODECAPI_AVEncCommonMaxBitRate, bitrate / 2 * 3),
        (CODECAPI_AVEncMPVDefaultBPictureCount, 0),
    ];
    options.push((CODECAPI_AVEncMPVGOPSize, e.key_every));
    let api: ICodecAPI = enc.cast()?;
    for (key, v) in options {
        if let Err(e) = api.SetValue(&key, &VARIANT::from(v)) {
            refused(format!("encoder option {key:?} refused: {e}"));
        }
    }
    let output = kind(&codec, e)?;
    output.SetUINT32(&MF_MT_AVG_BITRATE, bitrate)?;
    if e.codec == Codec::H264 {
        let profile = if e.high { eAVEncH264VProfile_High } else { eAVEncH264VProfile_Main };
        output.SetUINT32(&MF_MT_MPEG2_PROFILE, profile.0 as u32)?;
    }
    enc.SetOutputType(0, &output, 0)?;
    enc.SetInputType(0, &kind(&MFVideoFormat_NV12, e)?, 0)?;
    Ok(())
}

/// One finished packet, or `None` when the encoder only announced its output type.
/// # Safety
/// `enc` must have just reported that it has output.
pub unsafe fn output(enc: &IMFTransform) -> Result<Option<Packet>> {
    let mut o = [MFT_OUTPUT_DATA_BUFFER::default()];
    let mut status = 0;
    let r = enc.ProcessOutput(0, &mut o, &mut status);
    let s = ManuallyDrop::take(&mut o[0].pSample);
    ManuallyDrop::drop(&mut o[0].pEvents);
    match r {
        Err(e) if e.code() == MF_E_TRANSFORM_STREAM_CHANGE => {
            enc.SetOutputType(0, &enc.GetOutputAvailableType(0, 0)?, 0)?;
            return Ok(None);
        }
        r => r?,
    }
    let s = s.ok_or(E_FAIL)?;
    Ok(Some(Packet {
        data: mf::bytes(&s.ConvertToContiguousBuffer()?)?,
        time: s.GetSampleTime()?,
        duration: s.GetSampleDuration()?,
        key: s.GetUINT32(&MFSampleExtension_CleanPoint).unwrap_or(0) == 1,
    }))
}

/// An encoder with its queue: pictures go in, packets come out in the same order.
pub struct Encoder {
    enc: IMFTransform,
    events: IMFMediaEventGenerator,
    surfaces: IMFVideoSampleAllocatorEx,
    wanted: usize,
    ended: bool,
}

/// A picture on the card, and its number when it is one of a stack
pub struct Surface {
    pub sample: IMFSample,
    pub texture: ID3D11Texture2D,
    pub slice: u32,
}

impl Surface {
    pub fn of(sample: IMFSample) -> Result<Self> {
        // SAFETY: plain calls, the texture is asked for with its own id.
        unsafe {
            let b: IMFDXGIBuffer = sample.GetBufferByIndex(0)?.cast()?;
            let mut texture = None;
            b.GetResource(&ID3D11Texture2D::IID, (&raw mut texture).cast())?;
            Ok(Self {
                sample,
                texture: texture.ok_or(E_FAIL)?,
                slice: b.GetSubresourceIndex()?,
            })
        }
    }

    pub fn get(&self) -> (&ID3D11Texture2D, u32) {
        (&self.texture, self.slice)
    }
}

impl Encoder {
    pub fn new(manager: &IMFDXGIDeviceManager, e: &Encoding) -> Result<Self> {
        let enc = encoder(manager, e, |_| {})?;
        // SAFETY: plain Media Foundation setup, all objects are owned here.
        unsafe {
            let mut surfaces = None;
            MFCreateVideoSampleAllocatorEx(&IMFVideoSampleAllocatorEx::IID, (&raw mut surfaces).cast())?;
            let surfaces: IMFVideoSampleAllocatorEx = surfaces.ok_or(E_FAIL)?;
            surfaces.SetDirectXManager(manager)?;
            let mut attr = None;
            MFCreateAttributes(&mut attr, 1)?;
            let attr = attr.ok_or(E_FAIL)?;
            attr.SetUINT32(&MF_SA_D3D11_BINDFLAGS, (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_VIDEO_ENCODER.0) as u32)?;
            surfaces.InitializeSampleAllocatorEx(4, 24, &attr, &enc.GetInputCurrentType(0)?)?;
            enc.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
            enc.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;
            Ok(Self {
                events: enc.cast()?,
                enc,
                surfaces,
                wanted: 0,
                ended: false,
            })
        }
    }

    /// Waits for the encoder to say something.
    #[allow(non_upper_case_globals)] // Windows names in the match below
    fn listen(&mut self, out: &mut Vec<Packet>) -> Result<()> {
        // SAFETY: output is only taken after the encoder announced it.
        unsafe {
            let event = self.events.GetEvent(MF_EVENT_FLAG_NONE)?;
            event.GetStatus()?.ok()?;
            match MF_EVENT_TYPE(event.GetType()? as i32) {
                METransformNeedInput => self.wanted += 1,
                METransformHaveOutput => out.extend(output(&self.enc)?),
                METransformDrainComplete => self.ended = true,
                _ => {}
            }
        }
        Ok(())
    }

    /// A free picture to draw into
    pub fn surface(&mut self, out: &mut Vec<Packet>) -> Result<Surface> {
        loop {
            // SAFETY: plain call. A picture comes back to the pool when the encoder has let go of it.
            match unsafe { self.surfaces.AllocateSample() } {
                Err(e) if e.code() == MF_E_SAMPLEALLOCATOR_EMPTY => self.listen(out)?,
                r => return Surface::of(r?),
            }
        }
    }

    pub fn encode(&mut self, s: Surface, time: i64, duration: i64, out: &mut Vec<Packet>) -> Result<()> {
        while self.wanted == 0 {
            self.listen(out)?;
        }
        self.wanted -= 1;
        // SAFETY: the encoder asked for input.
        unsafe {
            let b = s.sample.GetBufferByIndex(0)?;
            b.SetCurrentLength(b.cast::<IMF2DBuffer>()?.GetContiguousLength()?)?;
            s.sample.SetSampleTime(time)?;
            s.sample.SetSampleDuration(duration)?;
            self.enc.ProcessInput(0, &s.sample, 0)
        }
    }

    pub fn finish(mut self, out: &mut Vec<Packet>) -> Result<()> {
        // SAFETY: plain messages.
        unsafe {
            self.enc.ProcessMessage(MFT_MESSAGE_NOTIFY_END_OF_STREAM, 0)?;
            self.enc.ProcessMessage(MFT_MESSAGE_COMMAND_DRAIN, 0)?;
        }
        while !self.ended {
            self.listen(out)?;
        }
        Ok(())
    }
}

/// Pictures of a clip in the order they are shown, decoded by the card
pub struct Decoder {
    reader: IMFSourceReader,
}

const PICTURE: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;

impl Decoder {
    pub fn open(path: &std::path::Path, manager: &IMFDXGIDeviceManager) -> Result<Self> {
        // SAFETY: plain Media Foundation setup, all objects are owned here.
        unsafe {
            let mut attr = None;
            MFCreateAttributes(&mut attr, 2)?;
            let attr = attr.ok_or(E_FAIL)?;
            attr.SetUnknown(&MF_SOURCE_READER_D3D_MANAGER, manager)?;
            attr.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 1)?;
            let reader = mf::reader(path, Some(&attr))?;
            reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)?;
            reader.SetStreamSelection(PICTURE, true)?;
            let t = MFCreateMediaType()?;
            t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            t.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12)?;
            reader.SetCurrentMediaType(PICTURE, None, &t)?;
            Ok(Self { reader })
        }
    }

    /// The next picture comes from the key frame at or before `time`.
    pub fn seek(&mut self, time: i64) -> Result<()> {
        // SAFETY: a position in 100 ns units.
        unsafe { self.reader.SetCurrentPosition(&GUID::zeroed(), &PROPVARIANT::from(time)) }
    }

    /// The next picture and when it is shown, or `None` at the end
    pub fn picture(&mut self) -> Result<Option<(Surface, i64)>> {
        loop {
            let (mut flags, mut time, mut s) = (0, 0, None);
            // SAFETY: the results live through the call.
            unsafe {
                self.reader
                    .ReadSample(PICTURE, 0, None, Some(&mut flags), Some(&mut time), Some(&mut s))?
            };
            if let Some(s) = s {
                return Ok(Some((Surface::of(s)?, time)));
            }
            if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                return Ok(None);
            }
        }
    }
}

pub fn texture(dev: &ID3D11Device, (w, h): Size, format: DXGI_FORMAT, usage: D3D11_USAGE, bind: i32, read: i32) -> Result<ID3D11Texture2D> {
    let d = D3D11_TEXTURE2D_DESC {
        Width: w,
        Height: h,
        MipLevels: 1,
        ArraySize: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: usage,
        BindFlags: bind as u32,
        CPUAccessFlags: read as u32,
        // Nobody shares it, but the driver of AMD keeps a copy of the same size in memory for every texture without this.
        MiscFlags: if usage == D3D11_USAGE_DEFAULT {
            D3D11_RESOURCE_MISC_SHARED.0 as u32
        } else {
            0
        },
    };
    let mut t = None;
    // SAFETY: the description lives through the call.
    unsafe { dev.CreateTexture2D(&d, None, Some(&mut t))? };
    t.ok_or_else(|| E_FAIL.into())
}

/// A texture that the encoder reads
pub fn surface(dev: &ID3D11Device, size: Size) -> Result<ID3D11Texture2D> {
    let bind = D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_VIDEO_ENCODER.0;
    texture(dev, size, DXGI_FORMAT_NV12, D3D11_USAGE_DEFAULT, bind, 0)
}

/// Colours on a screen
pub const RGB: DXGI_COLOR_SPACE_TYPE = DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709;
/// Colours in a video file
pub const VIDEO: DXGI_COLOR_SPACE_TYPE = DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709;

/// Scales pictures and changes their colour format with the video processor of the card.
pub struct Scaler {
    pub dev: ID3D11VideoDevice,
    pub ctx: ID3D11VideoContext1,
}

/// The way from one size and format to another
pub struct Path(ID3D11VideoProcessorEnumerator, ID3D11VideoProcessor, RefCell<Views>);

/// Made once for each texture, because a recording uses the same few for hours
#[derive(Default)]
struct Views {
    from: Vec<(ID3D11Texture2D, u32, ID3D11VideoProcessorInputView)>,
    to: Vec<(ID3D11Texture2D, u32, ID3D11VideoProcessorOutputView)>,
}

/// How many are kept. The encoder's pool has at most 24 textures.
const VIEWS: usize = 24;

impl Scaler {
    pub fn new(dev: &ID3D11Device, ctx: &ID3D11DeviceContext) -> Result<Self> {
        Ok(Self {
            dev: dev.cast()?,
            ctx: ctx.cast()?,
        })
    }

    /// `from` and `to` are a size and a colour space. `fine` takes more time for a better picture.
    pub fn path(&self, from: (Size, DXGI_COLOR_SPACE_TYPE), to: (Size, DXGI_COLOR_SPACE_TYPE), fps: u32, fine: bool) -> Result<Path> {
        let rate = DXGI_RATIONAL {
            Numerator: fps,
            Denominator: 1,
        };
        let d = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
            InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            InputFrameRate: rate,
            InputWidth: from.0 .0,
            InputHeight: from.0 .1,
            OutputFrameRate: rate,
            OutputWidth: to.0 .0,
            OutputHeight: to.0 .1,
            Usage: if fine {
                D3D11_VIDEO_USAGE_OPTIMAL_QUALITY
            } else {
                D3D11_VIDEO_USAGE_OPTIMAL_SPEED
            },
        };
        // SAFETY: every object belongs to the same device.
        unsafe {
            let e = self.dev.CreateVideoProcessorEnumerator(&d)?;
            let p = self.dev.CreateVideoProcessor(&e, 0)?;
            let c = &self.ctx;
            c.VideoProcessorSetStreamColorSpace1(&p, 0, from.1);
            c.VideoProcessorSetOutputColorSpace1(&p, to.1);
            c.VideoProcessorSetStreamAutoProcessingMode(&p, 0, false); // no driver "enhancements"
            Ok(Path(e, p, RefCell::default()))
        }
    }

    /// Which part of the source is taken, and where it goes. The rest of the target is black.
    pub fn place(&self, path: &Path, part: Option<&RECT>, to: &RECT) {
        // SAFETY: the rectangles live through the calls.
        unsafe {
            let c = &self.ctx;
            c.VideoProcessorSetStreamSourceRect(&path.1, 0, part.is_some(), part.map(std::ptr::from_ref));
            c.VideoProcessorSetStreamDestRect(&path.1, 0, true, Some(to));
        }
    }

    /// For pictures of a screen that stands on its side: turned clockwise by `quarters`. The part that is taken is counted before that.
    pub fn turn(&self, path: &Path, quarters: i32) {
        // SAFETY: plain call.
        unsafe {
            self.ctx
                .VideoProcessorSetStreamRotation(&path.1, 0, quarters > 0, D3D11_VIDEO_PROCESSOR_ROTATION(quarters))
        };
    }

    /// Textures of a decoder come as a stack, so each one has a number in it.
    pub fn run(&self, path: &Path, from: (&ID3D11Texture2D, u32), to: (&ID3D11Texture2D, u32)) -> Result<()> {
        let mut views = path.2.borrow_mut();
        let id = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
            ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0 {
                Texture2D: D3D11_TEX2D_VPIV {
                    MipSlice: 0,
                    ArraySlice: from.1,
                },
            },
            ..Default::default()
        };
        let mut od = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
            ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
            ..Default::default()
        };
        if to.1 > 0 {
            od.ViewDimension = D3D11_VPOV_DIMENSION_TEXTURE2DARRAY;
            od.Anonymous.Texture2DArray = D3D11_TEX2D_ARRAY_VPOV {
                MipSlice: 0,
                FirstArraySlice: to.1,
                ArraySize: 1,
            };
        }
        // SAFETY: the views belong to the device of the processor.
        unsafe {
            let known = views.from.iter().find(|v| (&v.0, v.1) == from).map(|v| v.2.clone());
            let iv = match known {
                Some(v) => v,
                None => {
                    let mut v = None;
                    self.dev.CreateVideoProcessorInputView(from.0, &path.0, &id, Some(&mut v))?;
                    let v = v.ok_or(E_FAIL)?;
                    views.from.truncate(VIEWS - 1);
                    views.from.insert(0, (from.0.clone(), from.1, v.clone()));
                    v
                }
            };
            let known = views.to.iter().find(|v| (&v.0, v.1) == to).map(|v| v.2.clone());
            let ov = match known {
                Some(v) => v,
                None => {
                    let mut v = None;
                    self.dev.CreateVideoProcessorOutputView(to.0, &path.0, &od, Some(&mut v))?;
                    let v = v.ok_or(E_FAIL)?;
                    views.to.truncate(VIEWS - 1);
                    views.to.insert(0, (to.0.clone(), to.1, v.clone()));
                    v
                }
            };
            let mut s = D3D11_VIDEO_PROCESSOR_STREAM {
                Enable: BOOL(1),
                pInputSurface: ManuallyDrop::new(Some(iv)),
                ..Default::default()
            };
            let r = self.ctx.VideoProcessorBlt(&path.1, &ov, 0, std::slice::from_ref(&s));
            ManuallyDrop::drop(&mut s.pInputSurface);
            r
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn another_shape_is_centred() {
        let r = fit((1440, 1080), (1920, 1080));
        assert_eq!((r.left, r.top, r.right, r.bottom), (240, 0, 1680, 1080));
    }

    /// The recorder encodes like this. Without an encoder on the card there is nothing to test.
    #[test]
    fn a_recording_has_every_picture_and_its_key_frames() {
        crate::start().unwrap();
        let Ok((dev, _)) = device() else { return };
        let e = Encoding {
            codec: Codec::H264,
            size: (640, 360),
            fps: (60, 1),
            kbps: 4000,
            key_every: 30,
            rate: Rate::Live,
            high: true,
        };
        let Ok(mut enc) = Encoder::new(&manager(&dev).unwrap(), &e) else {
            return;
        };
        let mut out = vec![];
        for i in 0..75 {
            let s = enc.surface(&mut out).unwrap();
            enc.encode(s, i * 166_667, 166_667, &mut out).unwrap();
        }
        enc.finish(&mut out).unwrap();
        let keys: Vec<_> = out.iter().enumerate().filter(|p| p.1.key).map(|p| p.0).collect();
        assert_eq!((out.len(), keys), (75, vec![0, 30, 60]));
        assert_eq!(crate::h264::Sets::of_stream(&out[0].data).unwrap().sps[1], 100);
    }
}
