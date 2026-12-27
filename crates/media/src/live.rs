//! The encoder of a recording: AMD's own way in when the card has one, else the one of Windows.
use crate::{
    amf,
    gpu::{self, Encoding},
    mf::Packet,
};
use std::time::{Duration, Instant};
use windows::{
    core::{Error, Interface, Result},
    Win32::{
        Foundation::{E_FAIL, E_NOTIMPL},
        Graphics::{
            Direct3D11::{ID3D11Device, ID3D11Texture2D},
            Dxgi::IDXGIDevice,
        },
        Media::MediaFoundation::*,
    },
};

const AMD: u32 = 0x1002;
/// An encoder that has no room for this long has died. Windows itself waits two seconds for a busy card before it starts the
/// driver again, and a game that loads can keep it busy for nearly as long. Twice this is still less than the recorder waits
/// for a sign of life.
const PATIENCE: Duration = Duration::from_secs(3);
/// The same for the first picture. There is nothing to lose yet, and another encoder to try.
const TRIAL: Duration = Duration::from_secs(1);

enum Way {
    Amd(amf::Encoder, IMFMediaType),
    Windows {
        enc: IMFTransform,
        events: IMFMediaEventGenerator,
        /// Pictures that it has asked for
        wanted: u32,
    },
}

pub struct Encoder {
    way: Way,
    duration: i64,
}

impl Encoder {
    /// `say` hears what does not work. `plain` leaves out the way of AMD.
    pub fn new(dev: &ID3D11Device, e: &Encoding, plain: bool, say: impl Fn(String)) -> Result<Self> {
        let amd = if plain { Err(E_NOTIMPL.into()) } else { amd(dev, e) };
        let way = match amd {
            Ok((enc, ty)) => Way::Amd(enc, ty),
            Err(problem) => {
                if problem.code() != E_NOTIMPL {
                    say(format!("AMD's encoder cannot be used: {problem}"));
                }
                let enc = gpu::encoder(&gpu::manager(dev)?, e, say)?;
                // SAFETY: plain messages to a new encoder.
                unsafe {
                    enc.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
                    enc.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;
                }
                Way::Windows {
                    events: enc.cast()?,
                    enc,
                    wanted: 0,
                }
            }
        };
        Ok(Self {
            way,
            duration: 10_000_000 * e.fps.1 as i64 / e.fps.0 as i64,
        })
    }

    /// AMD's encoder without a trial, for a few pictures that something else can make too
    pub(crate) fn amd(dev: &ID3D11Device, e: &Encoding) -> Result<Self> {
        let (enc, ty) = amf::Encoder::new(dev, e)?;
        Ok(Self {
            way: Way::Amd(enc, ty),
            duration: 10_000_000 * e.fps.1 as i64 / e.fps.0 as i64,
        })
    }

    pub fn name(&self) -> &'static str {
        match self.way {
            Way::Amd(..) => "AMD",
            Way::Windows { .. } => "Windows",
        }
    }

    /// What a file has to know. Only complete after the first packet.
    pub fn kind(&self) -> Result<IMFMediaType> {
        match &self.way {
            Way::Amd(_, ty) => Ok(ty.clone()),
            // SAFETY: plain call.
            Way::Windows { enc, .. } => unsafe { enc.GetOutputCurrentType(0) },
        }
    }

    /// Hands over the packets that are ready, and waits until there is room for a picture.
    #[allow(non_upper_case_globals)] // Windows names in the match below
    pub fn collect(&mut self, mut f: impl FnMut(Packet)) -> Result<()> {
        match &mut self.way {
            Way::Amd(enc, _) => {
                while let Some(p) = enc.take()? {
                    f(p);
                }
            }
            Way::Windows { enc, events, wanted } => {
                while *wanted == 0 {
                    // SAFETY: output is only taken after the encoder announced it.
                    unsafe {
                        let event = events.GetEvent(MF_EVENT_FLAG_NONE)?;
                        event.GetStatus()?.ok()?;
                        match MF_EVENT_TYPE(event.GetType()? as i32) {
                            METransformNeedInput => *wanted += 1,
                            METransformHaveOutput => gpu::output(enc)?.into_iter().for_each(&mut f),
                            _ => {}
                        }
                    }
                }
            }
        }
        Ok(())
    }

    /// Waits until the encoder holds fewer pictures than this, so that one it has not read yet is not painted over.
    pub fn below(&mut self, most: usize, mut f: impl FnMut(Packet)) -> Result<()> {
        // The one of Windows holds on to the textures by itself, and asks for a picture when it wants one.
        let Way::Amd(enc, _) = &mut self.way else { return Ok(()) };
        let start = Instant::now();
        while enc.inside() >= most as u64 {
            match enc.take()? {
                Some(p) => f(p),
                None if start.elapsed() > PATIENCE => return Err(Error::new(E_FAIL, "AMD's encoder has stopped")),
                None => std::thread::sleep(Duration::from_millis(1)),
            }
        }
        Ok(())
    }

    /// Gives a picture to the encoder, which reads it later. Only after `collect`.
    pub fn give(&mut self, picture: &ID3D11Texture2D, time: i64, f: impl FnMut(Packet)) -> Result<()> {
        match &mut self.way {
            Way::Amd(enc, _) => amd_give(enc, picture, time, PATIENCE, f),
            Way::Windows { enc, wanted, .. } => {
                *wanted -= 1;
                // SAFETY: the encoder asked for input, and the sample holds on to the texture.
                unsafe {
                    let b = MFCreateDXGISurfaceBuffer(&ID3D11Texture2D::IID, picture, 0, false)?;
                    b.SetCurrentLength(b.cast::<IMF2DBuffer>()?.GetContiguousLength()?)?;
                    let s = MFCreateSample()?;
                    s.AddBuffer(&b)?;
                    s.SetSampleTime(time)?;
                    s.SetSampleDuration(self.duration)?;
                    enc.ProcessInput(0, &s, 0)
                }
            }
        }
    }
}

fn amd_give(enc: &mut amf::Encoder, picture: &ID3D11Texture2D, time: i64, most: Duration, mut f: impl FnMut(Packet)) -> Result<()> {
    let start = Instant::now();
    while !enc.give(picture, time)? {
        match enc.take()? {
            Some(p) => f(p),
            None if start.elapsed() > most => return Err(Error::new(E_FAIL, "AMD's encoder has stopped")),
            None => std::thread::sleep(Duration::from_millis(1)),
        }
    }
    Ok(())
}

/// AMD's encoder, once it has shown with one picture that it works on this PC
fn amd(dev: &ID3D11Device, e: &Encoding) -> Result<(amf::Encoder, IMFMediaType)> {
    // SAFETY: plain calls.
    let card = unsafe { dev.cast::<IDXGIDevice>()?.GetAdapter()?.GetDesc()?.VendorId };
    if card != AMD || e.codec == gpu::Codec::Av1 {
        return Err(E_NOTIMPL.into());
    }
    let (mut trial, _) = amf::Encoder::new(dev, e)?;
    amd_give(&mut trial, &gpu::surface(dev, e.size)?, 0, TRIAL, |_| {})?;
    let start = Instant::now();
    loop {
        match trial.take()? {
            Some(p) if p.key && !p.data.is_empty() => break,
            Some(_) => return Err(Error::new(E_FAIL, "the first picture is no key frame")),
            None if start.elapsed() > TRIAL => return Err(Error::new(E_FAIL, "nothing comes out")),
            None => std::thread::sleep(Duration::from_millis(1)),
        }
    }
    drop(trial);
    amf::Encoder::new(dev, e)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gpu::{Codec, Rate};

    /// Both ways give a packet for every picture, with its time, and a key frame each second. Without a card there is nothing to test.
    #[test]
    fn every_picture_comes_out_with_its_time() {
        crate::start().unwrap();
        let Ok((dev, _)) = gpu::device() else { return };
        let e = Encoding {
            codec: Codec::H264,
            size: (640, 360),
            fps: (60, 1),
            kbps: 4000,
            key_every: 30,
            rate: Rate::Live,
            high: true,
        };
        for (plain, codec) in [(true, Codec::H264), (false, Codec::H264), (false, Codec::Hevc)] {
            let e = Encoding { codec, ..e };
            let Ok(mut enc) = Encoder::new(&dev, &e, plain, |_| {}) else { return };
            let surface = gpu::surface(&dev, e.size).unwrap();
            let mut out = vec![];
            for i in 0..75 {
                enc.collect(|p| out.push(p)).unwrap();
                // The same picture again and again, as from a still game
                enc.give(&surface, 5_000 + i * 166_667, |p| out.push(p)).unwrap();
                std::thread::sleep(Duration::from_millis(8));
            }
            enc.collect(|p| out.push(p)).unwrap();
            let name = enc.name();
            assert!(out.len() >= 73, "{name}: {}", out.len());
            for (i, p) in out.iter().enumerate() {
                assert_eq!((p.time, p.key), (5_000 + i as i64 * 166_667, i % 30 == 0), "{name}, packet {i}");
            }
            match codec {
                Codec::H264 => assert_eq!(crate::h264::Sets::of_stream(&out[0].data).unwrap().sps[1], 100),
                _ => assert!(crate::hevc::Sets::of_stream(&out[0].data).is_some() || enc.name() != "AMD"),
            }
            // SAFETY: plain call.
            let head = unsafe { enc.kind().unwrap().GetBlobSize(&MF_MT_MPEG_SEQUENCE_HEADER) };
            assert!(head.is_ok_and(|n| n > 8), "{name}");
        }
    }
}
