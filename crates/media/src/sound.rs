//! Sound of clips: AAC in both directions, and reading any piece of a track without the rest.
use crate::{
    mf::{self, Packet},
    mp4::{self, Mp4, Track, SECOND},
};
use rustysteel_dsp::loudness::Listener;
use std::{io, mem::ManuallyDrop, path::Path, sync::Arc};
use windows::{
    core::{Result, GUID},
    Win32::{
        Media::MediaFoundation::*,
        System::Com::{CoCreateInstance, StructuredStorage::PROPVARIANT, CLSCTX_INPROC_SERVER},
    },
};

pub const RATE: i64 = 48_000;
/// Frames in one AAC packet
pub const BLOCK: usize = 1024;
/// Silence that `Aac` puts in front, because the first packet of the encoder of Windows comes out damaged
pub const RUN_IN: i64 = 1024;
const AAC_ENCODER: GUID = GUID::from_u128(0x93af0c51_2275_45d2_a35b_f2ba21caed00);
const AAC_DECODER: GUID = GUID::from_u128(0x32d186a7_218f_4c75_8876_dd77273a8999);

/// Left and right
pub type Frame = [f32; 2];

/// Runs a transform until it wants more input.
fn drain(mft: &IMFTransform, out: &IMFSample, buffer: &IMFMediaBuffer, mut f: impl FnMut() -> Result<()>) -> Result<()> {
    loop {
        // SAFETY: the output sample is used by one call at a time.
        unsafe {
            buffer.SetCurrentLength(0)?;
            let mut o = [MFT_OUTPUT_DATA_BUFFER {
                pSample: ManuallyDrop::new(Some(out.clone())),
                ..Default::default()
            }];
            let mut status = 0;
            let r = mft.ProcessOutput(0, &mut o, &mut status);
            ManuallyDrop::drop(&mut o[0].pSample);
            ManuallyDrop::drop(&mut o[0].pEvents);
            match r {
                Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => return Ok(()),
                r => r?,
            }
        }
        f()?;
    }
}

fn room(mft: &IMFTransform, least: u32) -> Result<(IMFSample, IMFMediaBuffer)> {
    // SAFETY: plain creation.
    unsafe {
        let buffer = MFCreateMemoryBuffer(mft.GetOutputStreamInfo(0)?.cbSize.max(least))?;
        let out = MFCreateSample()?;
        out.AddBuffer(&buffer)?;
        Ok((out, buffer))
    }
}

/// 48 kHz stereo to AAC, block by block
pub struct AacEncoder {
    mft: IMFTransform,
    out: IMFSample,
    buffer: IMFMediaBuffer,
}

impl AacEncoder {
    /// `kbps` is one of 96, 128, 160 and 192.
    pub fn new(kbps: u32) -> Result<(Self, IMFMediaType)> {
        // SAFETY: plain Media Foundation setup, all objects are owned here.
        unsafe {
            let mft: IMFTransform = CoCreateInstance(&AAC_ENCODER, None, CLSCTX_INPROC_SERVER)?;
            let ty = |sub: &GUID, bytes: u32| -> Result<IMFMediaType> {
                let t = MFCreateMediaType()?;
                t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
                t.SetGUID(&MF_MT_SUBTYPE, sub)?;
                t.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
                t.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, RATE as u32)?;
                t.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, 2)?;
                t.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, bytes)?;
                Ok(t)
            };
            let input = ty(&MFAudioFormat_PCM, RATE as u32 * 4)?;
            input.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, 4)?;
            mft.SetInputType(0, &input, 0)?;
            mft.SetOutputType(0, &ty(&MFAudioFormat_AAC, kbps * 125)?, 0)?;
            let full = mft.GetOutputCurrentType(0)?;
            mft.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
            let (out, buffer) = room(&mft, 8192)?;
            Ok((Self { mft, out, buffer }, full))
        }
    }

    pub fn encode(&mut self, block: &[[i16; 2]], time: i64, f: impl FnMut(Packet)) -> Result<()> {
        // SAFETY: the byte view covers exactly the samples.
        unsafe {
            let bytes = std::slice::from_raw_parts(block.as_ptr().cast::<u8>(), size_of_val(block));
            let s = mf::sample(bytes, time, block.len() as i64 * SECOND / RATE)?;
            self.mft.ProcessInput(0, &s, 0)?;
        }
        self.take(f)
    }

    /// Hands over what is still inside. The encoder cannot be used after that.
    pub fn finish(&mut self, f: impl FnMut(Packet)) -> Result<()> {
        // SAFETY: plain message.
        unsafe { self.mft.ProcessMessage(MFT_MESSAGE_COMMAND_DRAIN, 0)? };
        self.take(f)
    }

    fn take(&mut self, mut f: impl FnMut(Packet)) -> Result<()> {
        drain(&self.mft, &self.out, &self.buffer, || {
            // SAFETY: the sample was just filled.
            let (time, duration) = unsafe { (self.out.GetSampleTime()?, self.out.GetSampleDuration()?) };
            f(Packet {
                data: mf::bytes(&self.buffer)?,
                time,
                duration,
                key: true,
            });
            Ok(())
        })
    }
}

/// Silent blocks after which the encoder has nothing left of what came before
const SETTLED: u32 = 8;

/// An encoder that rests while nothing is heard. Silent packets are all alike, so the last one is used again.
pub struct SteadyEncoder {
    enc: AacEncoder,
    last: Option<Packet>,
    quiet: u32,
    first: i64,
    count: i64,
}

impl SteadyEncoder {
    /// As for `AacEncoder`
    pub fn new(kbps: u32) -> Result<(Self, IMFMediaType)> {
        let (enc, ty) = AacEncoder::new(kbps)?;
        let steady = Self {
            enc,
            last: None,
            quiet: 0,
            first: 0,
            count: 0,
        };
        Ok((steady, ty))
    }

    pub fn push(&mut self, block: &[[i16; 2]], time: i64, mut f: impl FnMut(Packet)) -> Result<()> {
        let still = block.iter().all(|s| *s == [0; 2]);
        self.quiet = if still { self.quiet + 1 } else { 0 };
        let again = self.last.clone().filter(|_| self.quiet > SETTLED);
        let (last, first, count) = (&mut self.last, &mut self.first, &mut self.count);
        let mut send = |mut p: Packet| {
            if *count == 0 {
                *first = p.time;
            }
            // Counted, because the encoder does not know about the packets that went past it.
            p.time = *first + *count * BLOCK as i64 * SECOND / RATE;
            *count += 1;
            *last = Some(p.clone());
            f(p);
        };
        match again {
            Some(p) => send(p),
            None => self.enc.encode(block, time, send)?,
        }
        Ok(())
    }
}

/// The format box of an AAC track of an MP4 file: 48 kHz, stereo, Low Complexity
pub fn aac_entry(kbps: u32) -> Vec<u8> {
    let config = [0x11, 0x90];
    let rate = (kbps * 1000).to_be_bytes();
    let mut b = vec![0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 2, 0, 16, 0, 0, 0, 0, 0xbb, 0x80, 0, 0];
    b.extend(mp4::make(b"esds", |b| {
        b.extend([0, 0, 0, 0, 3, 25, 0, 0, 0, 4, 17, 0x40, 0x15, 0, 6, 0]);
        b.extend(rate);
        b.extend(rate);
        b.extend([5, 2]);
        b.extend(config);
        b.extend([6, 1, 2]);
    }));
    mp4::make(b"mp4a", |out| out.extend(b))
}

/// What the decoder has to know, from the format box of a track
fn aac_config(entry: &[u8]) -> Option<&[u8]> {
    let at = entry.windows(4).position(|w| w == b"esds")?;
    let mut d = entry.get(at + 8..)?;
    loop {
        let (tag, rest) = d.split_first()?;
        let mut size = 0usize;
        let mut used = 0;
        for b in rest.iter().take(4) {
            size = size << 7 | (b & 127) as usize;
            used += 1;
            if b & 128 == 0 {
                break;
            }
        }
        let body = &rest[used..];
        d = match tag {
            3 => body.get(3..)?,
            4 => body.get(13..)?,
            5 => return body.get(..size),
            _ => return None,
        };
    }
}

/// Reads any part of a sound track. The next part after the last one costs least.
pub struct Tape {
    track: Track,
    mft: IMFTransform,
    out: IMFSample,
    buffer: IMFMediaBuffer,
    /// Decoded frames, the first one belongs to the packet `from`
    ready: Vec<Frame>,
    from: usize,
    next: usize,
    /// Stretches without a gap: the first packet, and how many frames later than counted it is heard
    stretches: Vec<(usize, i64)>,
}

/// Recorders differ from the even beat of the packets by some milliseconds, which means nothing. More than this is a gap.
const GAP: i64 = 2 * BLOCK as i64;

fn stretches(track: &Track) -> Vec<(usize, i64)> {
    let mut all = vec![(0, 0)];
    let mut late = 0;
    for (i, p) in track.packets.iter().enumerate() {
        let now = p.time - (i * BLOCK) as i64;
        if now > late + GAP {
            late = now;
            all.push((i, late));
        }
    }
    all
}

/// Whether the packets follow each other without a gap, so that counting them tells the time
pub fn even(track: &Track) -> bool {
    stretches(track).len() == 1
}

// SAFETY: the decoder is free threaded, and only one thread has the tape at a time.
unsafe impl Send for Tape {}

impl Tape {
    /// Only what recorders make: AAC, 48 kHz, stereo.
    pub fn new(track: &Track) -> io::Result<Self> {
        let config = aac_config(&track.entry).filter(|c| {
            // Low Complexity, 48 kHz, two channels
            &track.codec() == b"mp4a"
                && track.scale as i64 == RATE
                && c.len() >= 2
                && c[0] >> 3 == 2
                && (c[0] & 7) << 1 | c[1] >> 7 == 3
                && c[1] >> 3 & 15 == 2
        });
        let config = config.ok_or_else(|| io::Error::other("this kind of sound cannot be read"))?;
        // SAFETY: plain Media Foundation setup, all objects are owned here.
        unsafe {
            let mft: IMFTransform = CoCreateInstance(&AAC_DECODER, None, CLSCTX_INPROC_SERVER)?;
            let ty = |sub: &GUID| -> Result<IMFMediaType> {
                let t = MFCreateMediaType()?;
                t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
                t.SetGUID(&MF_MT_SUBTYPE, sub)?;
                t.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, RATE as u32)?;
                t.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, 2)?;
                Ok(t)
            };
            let input = ty(&MFAudioFormat_AAC)?;
            input.SetUINT32(&MF_MT_AAC_PAYLOAD_TYPE, 0)?;
            let mut data = vec![0; 12];
            data.extend(config);
            input.SetBlob(&MF_MT_USER_DATA, &data)?;
            mft.SetInputType(0, &input, 0)?;
            let mut offers = (0..).map_while(|i| mft.GetOutputAvailableType(0, i).ok());
            let output = offers.find(|t| {
                t.GetGUID(&MF_MT_SUBTYPE).is_ok_and(|s| s == MFAudioFormat_Float) && t.GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS).is_ok_and(|n| n == 2)
            });
            let output = output.ok_or_else(|| io::Error::other("the decoder of Windows does not give stereo"))?;
            mft.SetOutputType(0, &output, 0)?;
            let (out, buffer) = room(&mft, 16384)?;
            Ok(Self {
                stretches: stretches(track),
                track: track.clone(),
                mft,
                out,
                buffer,
                ready: vec![],
                from: 0,
                next: 0,
            })
        }
    }

    /// Frames in the track
    pub fn length(&self) -> i64 {
        let late = self.stretches.last().map_or(0, |s| s.1);
        self.track.packets.len() as i64 * BLOCK as i64 + late - self.track.start
    }

    /// Adds the sound from frame `at` on to `mix`. What lies outside of the track, or in a gap, is silent.
    pub fn add(&mut self, clip: &Mp4, at: i64, mix: &mut [Frame], gain: impl Fn(usize) -> f32) -> io::Result<()> {
        let at = at + self.track.start;
        let block = BLOCK as i64;
        for i in 0..self.stretches.len() {
            let (first, late) = self.stretches[i];
            let end = self.stretches.get(i + 1).map_or(self.track.packets.len(), |s| s.0);
            let from = (first as i64 * block + late).max(at);
            let to = (end as i64 * block + late).min(at + mix.len() as i64);
            if from < to {
                let skip = (from - at) as usize;
                self.stretch(clip, from - late, &mut mix[skip..(to - at) as usize], |i| gain(skip + i))?;
            }
        }
        Ok(())
    }

    /// The same for packets that follow each other, `at` counted in packets.
    fn stretch(&mut self, clip: &Mp4, at: i64, mix: &mut [Frame], gain: impl Fn(usize) -> f32) -> io::Result<()> {
        let (first, last) = (at.max(0), (at + mix.len() as i64).min(self.track.packets.len() as i64 * BLOCK as i64));
        if first >= last {
            return Ok(());
        }
        let (a, b) = (first as usize / BLOCK, (last as usize).div_ceil(BLOCK));
        if a < self.from || a > self.next {
            // A packet sounds right only after the ones before it.
            // SAFETY: plain message.
            unsafe { self.mft.ProcessMessage(MFT_MESSAGE_COMMAND_FLUSH, 0)? };
            self.ready.clear();
            self.next = a.saturating_sub(2);
            self.from = self.next;
        }
        let old = (a - self.from).min(self.ready.len() / BLOCK);
        self.ready.drain(..old * BLOCK);
        self.from += old;
        while self.ready.len() < (b - self.from) * BLOCK {
            // The decoder is one packet behind, so the last one is pushed out by another.
            let last = self.track.packets.len() - 1;
            if self.next > last + 1 {
                break;
            }
            let data = clip.bytes(&self.track.packets[self.next.min(last)])?;
            self.next += 1;
            let time = self.next as i64 * BLOCK as i64 * SECOND / RATE;
            // SAFETY: the sample lives through the call.
            unsafe { self.mft.ProcessInput(0, &mf::sample(&data, time, 0)?, 0)? };
            self.take()?;
        }
        let skip = first as usize - self.from * BLOCK;
        let to = (first - at) as usize;
        for (i, s) in self.ready.iter().skip(skip).take((last - first) as usize).enumerate() {
            let g = gain(to + i);
            mix[to + i][0] += s[0] * g;
            mix[to + i][1] += s[1] * g;
        }
        Ok(())
    }

    fn take(&mut self) -> Result<()> {
        let ready = &mut self.ready;
        drain(&self.mft, &self.out, &self.buffer, || floats(&self.buffer, ready))
    }
}

fn floats(b: &IMFMediaBuffer, to: &mut Vec<Frame>) -> Result<()> {
    let (mut p, mut n) = (std::ptr::null_mut(), 0);
    // SAFETY: the buffer stays locked while it is copied, and holds pairs of floats as asked for.
    unsafe {
        b.Lock(&mut p, None, Some(&mut n))?;
        to.extend_from_slice(std::slice::from_raw_parts(p.cast::<Frame>(), n as usize / 8));
        b.Unlock()
    }
}

/// Any sound file that Windows can play, read from front to back
pub struct Music {
    reader: IMFSourceReader,
    ready: Vec<Frame>,
    ended: bool,
}

const FIRST_SOUND: u32 = MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32;

impl Music {
    pub fn open(path: &Path) -> Result<Self> {
        // SAFETY: plain Media Foundation setup, all objects are owned here.
        unsafe {
            let reader = mf::reader(path, None)?;
            reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)?;
            reader.SetStreamSelection(FIRST_SOUND, true)?;
            let t = MFCreateMediaType()?;
            t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
            t.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_Float)?;
            t.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 32)?;
            t.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, RATE as u32)?;
            t.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, 2)?;
            t.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, 8)?;
            t.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, RATE as u32 * 8)?;
            reader.SetCurrentMediaType(FIRST_SOUND, None, &t)?;
            Ok(Self {
                reader,
                ready: vec![],
                ended: false,
            })
        }
    }

    /// The whole of it, up to `most` frames
    pub fn all(mut self, most: usize) -> Result<Vec<Frame>> {
        while !self.ended && self.ready.len() < most {
            self.next()?;
        }
        self.ready.truncate(most);
        Ok(self.ready)
    }

    /// Reads one more piece. False when there was none.
    fn next(&mut self) -> Result<bool> {
        let (mut flags, mut s) = (0, None);
        // SAFETY: the results live through the call.
        unsafe { self.reader.ReadSample(FIRST_SOUND, 0, None, Some(&mut flags), None, Some(&mut s))? };
        self.ended = flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0;
        let Some(s) = s else { return Ok(false) };
        // SAFETY: plain call.
        floats(&unsafe { s.ConvertToContiguousBuffer()? }, &mut self.ready)?;
        Ok(true)
    }

    /// Adds the next frames to `mix`. A song that is too short starts again.
    pub fn add(&mut self, mix: &mut [Frame], gain: impl Fn(usize) -> f32) -> Result<()> {
        let mut again = 0;
        while self.ready.len() < mix.len() && again < 2 {
            if self.ended {
                // SAFETY: a position in 100 ns units.
                unsafe { self.reader.SetCurrentPosition(&GUID::zeroed(), &PROPVARIANT::from(0i64))? };
                self.ended = false;
                again += 1;
            }
            if self.next()? {
                again = 0;
            }
        }
        for (i, (m, s)) in mix.iter_mut().zip(&self.ready).enumerate() {
            let g = gain(i);
            m[0] += s[0] * g;
            m[1] += s[1] * g;
        }
        self.ready.drain(..mix.len().min(self.ready.len()));
        Ok(())
    }
}

/// Several tracks together can be louder than a file can hold. Peaks are rounded off instead of cut off.
pub fn soften(v: f32) -> f32 {
    const KNEE: f32 = 0.8;
    let a = v.abs();
    if a <= KNEE {
        v
    } else {
        (KNEE + (1.0 - KNEE) * ((a - KNEE) / (1.0 - KNEE)).tanh()).copysign(v)
    }
}

pub fn to_file(f: &Frame) -> [i16; 2] {
    f.map(|v| (soften(v) * 32767.0).round() as i16)
}

/// Loudest value of each stretch of `step` frames, from 0 to 255
pub fn peaks(clip: &Mp4, track: &Track, step: usize) -> io::Result<Vec<u8>> {
    let mut tape = Tape::new(track)?;
    let mut out = vec![];
    let mut mix = vec![[0.0; 2]; step * 128];
    let length = tape.length();
    let mut at = 0;
    while at < length {
        mix.fill([0.0; 2]);
        tape.add(clip, at, &mut mix, |_| 1.0)?;
        out.extend(mix.chunks(step).map(|c| {
            let top = c.iter().flatten().fold(0f32, |a, v| a.max(v.abs()));
            (top.min(1.0) * 255.0).round() as u8
        }));
        at += mix.len() as i64;
    }
    out.truncate((length as usize).div_ceil(step));
    Ok(out)
}

/// Loudness of a part of a track in LUFS, all of its pauses left out. `None` when nothing is heard.
pub fn loudness(clip: &Mp4, track: &Track, from: i64, to: i64) -> io::Result<Option<f64>> {
    let mut tape = Tape::new(track)?;
    let mut heard = Listener::default();
    let mut mix = vec![[0.0; 2]; BLOCK * 64];
    let (mut at, to) = (from.max(0), to.min(tape.length()));
    while at < to {
        let n = (to - at).min(mix.len() as i64) as usize;
        mix.fill([0.0; 2]);
        tape.add(clip, at, &mut mix[..n], |_| 1.0)?;
        heard.add(&mix[..n]);
        at += n as i64;
    }
    Ok(heard.loudness())
}

/// Samples a second that speech recognition wants
pub const SPEECH: u32 = 16_000;

/// A whole sound track as one channel with `SPEECH` samples a second, every third frame of a low pass
pub fn speech(clip: &Mp4, track: &Track) -> io::Result<Vec<f32>> {
    const HALF: usize = 48;
    let low: Vec<f32> = (0..=2 * HALF)
        .map(|i| {
            let x = i as f64 - HALF as f64;
            let turn = std::f64::consts::PI * x;
            // 7.2 kHz, so that nothing over 8 kHz comes back as a tone
            let wave = if x == 0.0 { 0.3 } else { (turn * 0.3).sin() / turn };
            (wave * (0.54 + 0.46 * (turn / HALF as f64).cos())) as f32
        })
        .collect();
    let mut tape = Tape::new(track)?;
    let length = tape.length().max(0);
    let mut out = Vec::with_capacity(length as usize / 3 + 1);
    let mut mix = vec![[0.0; 2]; BLOCK * 48];
    // The filter needs what lies around each frame. Before the start is silence.
    let mut heard = vec![0f32; HALF];
    let mut at = 0;
    while at < length + HALF as i64 {
        mix.fill([0.0; 2]);
        tape.add(clip, at, &mut mix, |_| 1.0)?;
        at += mix.len() as i64;
        heard.extend(mix.iter().map(|f| (f[0] + f[1]) * 0.5));
        let mut from = 0;
        while from + low.len() <= heard.len() {
            out.push(heard[from..from + low.len()].iter().zip(&low).map(|(a, b)| a * b).sum());
            from += 3;
        }
        heard.drain(..from);
    }
    out.truncate((length as usize).div_ceil(3));
    Ok(out)
}

/// The data of the encoder's packets with their number of frames, for a file
pub struct Aac {
    enc: AacEncoder,
    waiting: Vec<[i16; 2]>,
    fed: i64,
}

impl Aac {
    pub fn new(kbps: u32) -> Result<Self> {
        Ok(Self {
            enc: AacEncoder::new(kbps)?.0,
            waiting: vec![[0; 2]; RUN_IN as usize],
            fed: 0,
        })
    }

    pub fn write(&mut self, frames: impl Iterator<Item = [i16; 2]>, out: &mut Vec<Arc<[u8]>>) -> Result<()> {
        self.waiting.extend(frames);
        let whole = self.waiting.len() / BLOCK * BLOCK;
        for block in self.waiting[..whole].chunks(BLOCK) {
            self.enc.encode(block, self.fed * SECOND / RATE, |p| out.push(p.data))?;
            self.fed += BLOCK as i64;
        }
        self.waiting.drain(..whole);
        Ok(())
    }

    pub fn finish(mut self, out: &mut Vec<Arc<[u8]>>) -> Result<()> {
        // Silence fills the last block, and one more pushes out what overlaps.
        let more = BLOCK - self.waiting.len() + BLOCK;
        self.write(std::iter::repeat_n([0; 2], more), out)?;
        self.enc.finish(|p| out.push(p.data))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_is_found_in_the_format() {
        assert_eq!(aac_config(&aac_entry(192)), Some([0x11, 0x90].as_slice()));
        assert_eq!(aac_config(&aac_entry(192)[..60]), None);
        assert_eq!(aac_config(b"nothing"), None);
    }

    #[test]
    fn loud_sound_stays_inside_and_quiet_sound_is_untouched() {
        assert_eq!((soften(0.5), soften(-0.8)), (0.5, -0.8));
        let mut last = 0.0;
        for i in 0..400 {
            let v = soften(i as f32 / 100.0);
            assert!(v >= last && v <= 1.0);
            last = v;
        }
        assert_eq!(to_file(&[9.0, -9.0]), [32767, -32767]);
    }

    #[test]
    fn sound_comes_back_at_the_same_place() {
        crate::start().unwrap();
        // Noise that changes all the time, so that only one place fits
        let mut seed = 1u32;
        let mut held = 0.0;
        let sound: Vec<Frame> = (0..RATE as usize)
            .map(|_| {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                held += ((seed >> 16) as f32 / 65536.0 - 0.5 - held) * 0.2;
                [held, -held * 0.5]
            })
            .collect();
        let mut packets = vec![];
        let mut aac = Aac::new(192).unwrap();
        aac.write(sound.iter().map(to_file), &mut packets).unwrap();
        aac.finish(&mut packets).unwrap();
        let path = std::env::temp_dir().join(format!("rustysteel-sound-{}.mp4", std::process::id()));
        let track = mp4::NewTrack {
            kind: mp4::Kind::Sound,
            scale: RATE as u32,
            entry: aac_entry(192),
            name: "Game".into(),
            size: (0, 0),
            skip: RUN_IN,
            length: Some(RATE),
        };
        let mut w = mp4::Writer::create(&path, vec![track], 100).unwrap();
        for p in &packets {
            w.write(0, p, BLOCK as u32, true).unwrap();
        }
        w.finish().unwrap();
        // Windows reads it too, and it is stricter than most players.
        let mut heard = vec![[0.0; 2]; 24_000];
        Music::open(&path).unwrap().add(&mut heard, |_| 1.0).unwrap();
        assert!(heard.iter().any(|f| f[0].abs() > 0.05));
        let clip = Mp4::open(&path).unwrap();
        let mut tape = Tape::new(&clip.tracks[0]).unwrap();
        // In an order that needs going back, on, and beyond both ends
        for (at, n) in [(0, 1000), (1000, 5000), (30_000, 3000), (31_000, 100), (47_000, 1000), (0, 48_000)] {
            let mut mix = vec![[0.0; 2]; n];
            tape.add(&clip, at as i64, &mut mix, |_| 1.0).unwrap();
            let (mut wrong, mut all) = (0.0, 0.0);
            for (m, s) in mix.iter().zip(&sound[at..]) {
                wrong += (m[0] - s[0]).powi(2);
                all += s[0].powi(2);
            }
            assert!(wrong < all * 0.05, "{at}: {wrong} of {all}");
        }
        let mut mix = vec![[0.0; 2]; 200];
        tape.add(&clip, -1300, &mut mix, |_| 1.0).unwrap();
        tape.add(&clip, 60_000, &mut mix, |_| 1.0).unwrap();
        assert!(mix.iter().all(|f| *f == [0.0; 2]));
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn sound_after_a_gap_comes_when_it_should() {
        crate::start().unwrap();
        // One loud second, a gap of two seconds, and another loud second
        let tone = |i: usize| [(i as f32 * 0.06).sin() * 0.3; 2];
        let mut packets = vec![];
        let mut aac = Aac::new(192).unwrap();
        aac.write((0..96_000).map(tone).map(|f| to_file(&f)), &mut packets).unwrap();
        aac.finish(&mut packets).unwrap();
        let path = std::env::temp_dir().join(format!("rustysteel-gap-{}.mp4", std::process::id()));
        let track = mp4::NewTrack {
            kind: mp4::Kind::Sound,
            scale: RATE as u32,
            entry: aac_entry(192),
            name: "Game".into(),
            size: (0, 0),
            skip: 0,
            length: None,
        };
        let mut w = mp4::Writer::create(&path, vec![track], 200).unwrap();
        for (i, p) in packets.iter().enumerate() {
            // A little uneven all the time, as some recorders write it
            let uneven = if i % 2 == 0 { 1000 } else { 1048 };
            w.write(0, p, if i == 46 { 1000 + 96_000 } else { uneven }, true).unwrap();
        }
        w.finish().unwrap();
        let clip = Mp4::open(&path).unwrap();
        let track = &clip.tracks[0];
        assert!(!even(track));
        assert_eq!(stretches(track).len(), 2);
        let mut tape = Tape::new(track).unwrap();
        let gap = 47 * BLOCK;
        let mut whole = vec![[0.0; 2]; tape.length() as usize];
        tape.add(&clip, 0, &mut whole, |_| 1.0).unwrap();
        let top = |part: &[Frame]| part.iter().fold(0f32, |a, f| a.max(f[0].abs()));
        assert!(top(&whole[gap - 5000..gap - 100]) > 0.25);
        assert_eq!(top(&whole[gap..gap + 95_900]), 0.0);
        assert!(top(&whole[gap + 96_100..gap + 100_000]) > 0.25);
        // Pieces, also ones that lie across both ends of the gap, are the same as the whole. The strength counts from their start.
        let mut tape = Tape::new(track).unwrap();
        for at in (0..whole.len() - 30_000).step_by(29_000) {
            let mut piece = vec![[0.0; 2]; 30_000];
            tape.add(&clip, at as i64, &mut piece, |i| if i < 15_000 { 1.0 } else { 0.5 }).unwrap();
            for (i, p) in piece.iter().enumerate() {
                let should = whole[at + i][0] * if i < 15_000 { 1.0 } else { 0.5 };
                assert!((p[0] - should).abs() < 0.01, "{at} + {i}: {} and not {should}", p[0]);
            }
        }
        assert_eq!(peaks(&clip, track, 480).unwrap()[gap / 480 + 100], 0);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn a_resting_encoder_leaves_no_gap() {
        crate::start().unwrap();
        let block = |n: usize| -> Vec<[i16; 2]> {
            let loud = !(20..80).contains(&n);
            let at = |i: usize| ((((n * BLOCK + i) as f32) * 0.06).sin() * 9000.0) as i16;
            (0..BLOCK).map(|i| if loud { [at(i); 2] } else { [0; 2] }).collect()
        };
        let (mut plain, mut steady) = (AacEncoder::new(192).unwrap().0, SteadyEncoder::new(192).unwrap().0);
        let (mut a, mut b) = (vec![], vec![]);
        for n in 0..100 {
            let time = n as i64 * BLOCK as i64 * SECOND / RATE;
            plain.encode(&block(n), time, |p| a.push(p)).unwrap();
            steady.push(&block(n), time, |p| b.push(p)).unwrap();
        }
        assert_eq!(a.len(), b.len());
        for (n, (a, b)) in a.iter().zip(&b).enumerate() {
            assert!((a.time - b.time).abs() < 100, "packet {n} at {} and {}", a.time, b.time);
            // Silent packets only differ in what fills them up to the bit rate.
            assert!(a.data.len().abs_diff(b.data.len()) < 32 || n > 80, "packet {n}");
        }
    }
}
