//! Audio tracks: one app (with its child processes) or the default microphone, encoded to AAC as it comes in.
//! Every track is continuous. Time without sound, or without the app, is filled with silence.
use crate::{
    clock, media,
    ring::{Packet, Ring},
};
use rustysteel_common::log;
use std::{
    mem::ManuallyDrop,
    sync::{
        atomic::{AtomicBool, Ordering::Relaxed},
        mpsc, Arc, Mutex,
    },
    time::{Duration, Instant},
};
use windows::{
    core::{implement, Interface, Ref, Result, GUID, HRESULT},
    Win32::{
        Foundation::CloseHandle,
        Media::{Audio::*, MediaFoundation::*},
        System::{
            Com::{StructuredStorage::*, *},
            Diagnostics::ToolHelp::*,
            Variant::VT_BLOB,
        },
    },
};

const RATE: i64 = 48_000;
const BLOCK: usize = 1024; // frames in one AAC packet
const AAC_ENCODER: GUID = GUID::from_u128(0x93af0c51_2275_45d2_a35b_f2ba21caed00);
/// Clock steps smaller than this are jitter and are left alone.
const TOLERANCE: i64 = RATE * 30 / 1000;
/// Packets may arrive this late, so silence is only added for time older than this.
const LATENESS: i64 = RATE * 200 / 1000;

/// Silent blocks after which the encoder has nothing left of what came before
const SETTLED: u32 = 8;
/// Between two looks for new sound. Windows keeps 200 ms, and waking up more often only costs power.
const PAUSE: Duration = Duration::from_millis(40);

#[derive(Clone)]
pub enum Source {
    Process(u32),
    /// The first running process with one of these names.
    Named(Vec<String>),
    Microphone,
    /// Everything that is heard, without the first running process with one of these names
    Rest(Vec<String>),
}

/// Records silence instead of the microphone.
pub static MIC_OFF: AtomicBool = AtomicBool::new(false);

/// Lines samples up with the clock: `Fill` adds silence, `Skip` drops samples that overlap.
#[derive(Debug, PartialEq)]
enum Step {
    Fill(i64),
    Skip(i64),
    Go,
}

fn place(written: i64, at: i64) -> Step {
    match at - written {
        d if d > TOLERANCE => Step::Fill(d),
        d if d < -TOLERANCE => Step::Skip(-d),
        _ => Step::Go,
    }
}

pub fn start(
    name: &'static str,
    source: Source,
    ring: Arc<Mutex<Ring>>,
    stop: Arc<AtomicBool>,
) -> Result<(media::Type, std::thread::JoinHandle<()>)> {
    let (tx, rx) = mpsc::channel();
    let thread = crate::named(name, move || {
        // SAFETY: COM is started for this thread and stays up until it ends.
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        let mut enc = match Aac::new() {
            Ok((e, t)) => {
                let _ = tx.send(Ok(t));
                Steady::new(e)
            }
            Err(e) => {
                let _ = tx.send(Err(e));
                return;
            }
        };
        if let Err(e) = run(name, source, &mut enc, &ring, &stop) {
            log!("{name} track stopped: {e}");
        }
    });
    let ty = rx
        .recv()
        .unwrap_or_else(|_| Err(windows::core::Error::from(windows::Win32::Foundation::E_UNEXPECTED)))?;
    Ok((ty, thread))
}

fn run(name: &str, source: Source, enc: &mut Steady, ring: &Mutex<Ring>, stop: &AtomicBool) -> Result<()> {
    let origin = clock::now();
    let frames_at = |t: i64| (t - origin) * RATE / clock::SECOND;
    let mut written = 0i64;
    let mut pcm: Vec<[i16; 2]> = Vec::new();
    let mut input: Option<Input> = None;
    let mut retry = Instant::now();
    let mut said = String::new();
    let mic = matches!(source, Source::Microphone);
    while !stop.load(Relaxed) {
        if input.is_none() && Instant::now() >= retry {
            retry = Instant::now() + Duration::from_secs(2);
            match Input::open(&source) {
                Ok(i) => {
                    if i.is_some() {
                        log!("{name} track has sound input");
                        said.clear();
                    }
                    input = i;
                }
                // Report each problem once, not every two seconds.
                Err(e) if e.to_string() != said => {
                    said = e.to_string();
                    log!("{name} track is silent: {said}");
                }
                Err(_) => {}
            }
        }
        let mut lost = input.as_ref().is_some_and(|i| i.gone());
        while let (Some(i), false) = (&input, lost) {
            let got = i.read(|samples, silent, frames, time| {
                let at = frames_at(time);
                let mut skip = 0;
                match place(written + pcm.len() as i64, at) {
                    Step::Fill(n) => pcm.resize(pcm.len() + n as usize, [0; 2]),
                    Step::Skip(n) => skip = (n as usize).min(frames),
                    Step::Go => {}
                }
                if silent || (mic && MIC_OFF.load(Relaxed)) {
                    pcm.resize(pcm.len() + frames - skip, [0; 2]);
                } else {
                    pcm.extend_from_slice(&samples[skip..]);
                }
            });
            match got {
                Ok(true) => {}
                Ok(false) => break,
                Err(e) => {
                    log!("{name} track lost its input: {e}");
                    lost = true;
                }
            }
        }
        if lost {
            input = None;
        }
        let behind = frames_at(clock::now()) - LATENESS - written - pcm.len() as i64;
        if behind > LATENESS / 2 {
            pcm.resize(pcm.len() + behind as usize, [0; 2]);
        }
        let whole = pcm.len() / BLOCK * BLOCK;
        for block in pcm[..whole].as_chunks::<BLOCK>().0 {
            let time = origin + written * clock::SECOND / RATE;
            enc.push(block, time, |p| ring.lock().unwrap_or_else(|e| e.into_inner()).push(p))?;
            written += BLOCK as i64;
        }
        pcm.drain(..whole);
        std::thread::sleep(PAUSE);
    }
    Ok(())
}

struct Input {
    client: IAudioClient,
    capture: IAudioCaptureClient,
    process: Option<u32>,
}

impl Input {
    /// `None` when the app is not running.
    fn open(source: &Source) -> Result<Option<Self>> {
        let process = match source {
            // Opening a process that has ended works, but stays silent.
            Source::Process(p) if crate::game::process_path(*p).is_none() => return Ok(None),
            Source::Process(p) => Some(*p),
            Source::Named(names) => match root_process(names)? {
                Some(p) => Some(p),
                None => return Ok(None),
            },
            Source::Rest(names) => Some(root_process(names)?.unwrap_or_else(std::process::id)),
            Source::Microphone => None,
        };
        let mode = if matches!(source, Source::Rest(_)) {
            PROCESS_LOOPBACK_MODE_EXCLUDE_TARGET_PROCESS_TREE
        } else {
            PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE
        };
        // SAFETY: COM is up on this thread and the format outlives Initialize.
        unsafe {
            let format = WAVEFORMATEX {
                wFormatTag: 1, // PCM
                nChannels: 2,
                nSamplesPerSec: RATE as u32,
                nAvgBytesPerSec: RATE as u32 * 4,
                nBlockAlign: 4,
                wBitsPerSample: 16,
                cbSize: 0,
            };
            let convert = AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
            let (client, flags) = match process {
                Some(p) => (process_client(p, mode)?, AUDCLNT_STREAMFLAGS_LOOPBACK | convert),
                None => {
                    let all: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
                    (all.GetDefaultAudioEndpoint(eCapture, eConsole)?.Activate(CLSCTX_ALL, None)?, convert)
                }
            };
            client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 200 * 10_000, 0, &format, None)?;
            let capture = client.GetService()?;
            client.Start()?;
            Ok(Some(Self { client, capture, process }))
        }
    }

    /// Process capture goes quiet without an error when the app ends.
    fn gone(&self) -> bool {
        self.process.is_some_and(|p| crate::game::process_path(p).is_none())
    }

    /// Hands over one packet: samples, silent flag, frame count, time of the first frame. False when there is none.
    fn read(&self, f: impl FnOnce(&[[i16; 2]], bool, usize, i64)) -> Result<bool> {
        // SAFETY: the buffer holds `n` frames of the format asked for in `open`, until ReleaseBuffer.
        unsafe {
            if self.capture.GetNextPacketSize()? == 0 {
                return Ok(false);
            }
            let (mut data, mut n, mut flags, mut time) = (std::ptr::null_mut(), 0, 0, 0u64);
            self.capture.GetBuffer(&mut data, &mut n, &mut flags, None, Some(&mut time))?;
            if n > 0 {
                let bad_time = flags & AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR.0 as u32 != 0 || time == 0;
                let time = if bad_time {
                    clock::now() - n as i64 * clock::SECOND / RATE
                } else {
                    time as i64
                };
                let silent = flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 || data.is_null();
                let samples = if silent {
                    &[]
                } else {
                    std::slice::from_raw_parts(data as *const [i16; 2], n as usize)
                };
                f(samples, silent, n as usize, time);
            }
            self.capture.ReleaseBuffer(n)?;
            Ok(true)
        }
    }
}

impl Drop for Input {
    fn drop(&mut self) {
        // SAFETY: stopping an already dead client only fails.
        unsafe {
            let _ = self.client.Stop();
        }
    }
}

/// The oldest ancestor that still has one of the names, because apps like Discord run many processes.
fn root_process(names: &[String]) -> Result<Option<u32>> {
    let mut found = vec![];
    // SAFETY: dwSize is set as required, and the snapshot is closed here.
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0)?;
        let mut e = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut more = Process32FirstW(snap, &mut e).is_ok();
        while more {
            let len = e.szExeFile.iter().position(|c| *c == 0).unwrap_or(e.szExeFile.len());
            let exe = String::from_utf16_lossy(&e.szExeFile[..len]);
            if names.iter().any(|n| n.eq_ignore_ascii_case(&exe)) {
                found.push((e.th32ProcessID, e.th32ParentProcessID));
            }
            more = Process32NextW(snap, &mut e).is_ok();
        }
        let _ = CloseHandle(snap);
    }
    Ok(found
        .iter()
        .find(|(_, parent)| !found.iter().any(|(id, _)| id == parent))
        .map(|(id, _)| *id))
}

#[implement(IActivateAudioInterfaceCompletionHandler)]
struct Done(mpsc::Sender<()>);

impl IActivateAudioInterfaceCompletionHandler_Impl for Done_Impl {
    fn ActivateCompleted(&self, _: Ref<IActivateAudioInterfaceAsyncOperation>) -> Result<()> {
        let _ = self.0.send(());
        Ok(())
    }
}

/// The sound of one process with its children, or with `EXCLUDE` that of all others
fn process_client(pid: u32, mode: PROCESS_LOOPBACK_MODE) -> Result<IAudioClient> {
    let mut params = AUDIOCLIENT_ACTIVATION_PARAMS {
        ActivationType: AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
        Anonymous: AUDIOCLIENT_ACTIVATION_PARAMS_0 {
            ProcessLoopbackParams: AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS {
                TargetProcessId: pid,
                ProcessLoopbackMode: mode,
            },
        },
    };
    let mut value = PROPVARIANT::default();
    // SAFETY: the blob points at `params`, which outlives the activation. ManuallyDrop keeps PropVariantClear from freeing it.
    unsafe {
        let v = &mut *value.Anonymous.Anonymous;
        v.vt = VT_BLOB;
        v.Anonymous.blob = BLOB {
            cbSize: size_of_val(&params) as u32,
            pBlobData: (&raw mut params).cast(),
        };
        let value = ManuallyDrop::new(value);
        let (tx, rx) = mpsc::channel();
        let handler: IActivateAudioInterfaceCompletionHandler = Done(tx).into();
        let op = ActivateAudioInterfaceAsync(VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK, &IAudioClient::IID, Some(&*value), &handler)?;
        let _ = rx.recv();
        let (mut hr, mut client) = (HRESULT(0), None);
        op.GetActivateResult(&mut hr, &mut client)?;
        hr.ok()?;
        client.ok_or_else(windows::core::Error::empty)?.cast()
    }
}

/// An encoder that rests while nothing is heard. Silent packets are all alike, so the last one is used again.
struct Steady {
    enc: Aac,
    last: Option<Packet>,
    quiet: u32,
    first: i64,
    count: i64,
}

impl Steady {
    fn new(enc: Aac) -> Self {
        Self {
            enc,
            last: None,
            quiet: 0,
            first: 0,
            count: 0,
        }
    }

    fn push(&mut self, block: &[[i16; 2]], time: i64, mut f: impl FnMut(Packet)) -> Result<()> {
        let still = block.iter().all(|s| *s == [0; 2]);
        self.quiet = if still { self.quiet + 1 } else { 0 };
        let again = self.last.clone().filter(|_| self.quiet > SETTLED);
        let (last, first, count) = (&mut self.last, &mut self.first, &mut self.count);
        let mut send = |mut p: Packet| {
            if *count == 0 {
                *first = p.time;
            }
            // Counted, because the encoder does not know about the packets that went past it.
            p.time = *first + *count * BLOCK as i64 * clock::SECOND / RATE;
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

struct Aac {
    mft: IMFTransform,
    out: IMFSample,
    buffer: IMFMediaBuffer,
}

impl Aac {
    fn new() -> Result<(Self, media::Type)> {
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
            mft.SetOutputType(0, &ty(&MFAudioFormat_AAC, 24_000)?, 0)?; // 192 kbit/s
            let full = mft.GetOutputCurrentType(0)?;
            mft.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
            let buffer = MFCreateMemoryBuffer(mft.GetOutputStreamInfo(0)?.cbSize.max(8192))?;
            let out = MFCreateSample()?;
            out.AddBuffer(&buffer)?;
            Ok((Self { mft, out, buffer }, media::Type(full)))
        }
    }

    fn encode(&mut self, block: &[[i16; 2]], time: i64, mut f: impl FnMut(Packet)) -> Result<()> {
        // SAFETY: the byte view covers exactly the samples, and the output sample is used by one call at a time.
        unsafe {
            let bytes = std::slice::from_raw_parts(block.as_ptr().cast::<u8>(), size_of_val(block));
            let s = media::sample(bytes, time, block.len() as i64 * clock::SECOND / RATE)?;
            self.mft.ProcessInput(0, &s, 0)?;
            loop {
                self.buffer.SetCurrentLength(0)?;
                let mut o = [MFT_OUTPUT_DATA_BUFFER {
                    pSample: ManuallyDrop::new(Some(self.out.clone())),
                    ..Default::default()
                }];
                let mut status = 0;
                let r = self.mft.ProcessOutput(0, &mut o, &mut status);
                ManuallyDrop::drop(&mut o[0].pSample);
                ManuallyDrop::drop(&mut o[0].pEvents);
                match r {
                    Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => return Ok(()),
                    r => r?,
                }
                f(Packet {
                    data: media::bytes(&self.buffer)?,
                    time: self.out.GetSampleTime()?,
                    duration: self.out.GetSampleDuration()?,
                    key: true,
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_clock_steps_are_ignored_and_large_ones_corrected() {
        assert_eq!(place(1000, 1000 + TOLERANCE), Step::Go);
        assert_eq!(place(1000, 1000 - TOLERANCE), Step::Go);
        assert_eq!(place(0, 4800), Step::Fill(4800));
        assert_eq!(place(4800, 0), Step::Skip(4800));
    }

    #[test]
    fn a_resting_encoder_leaves_no_gap() {
        // SAFETY: COM and Media Foundation for this thread.
        unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED).ok().unwrap();
            MFStartup(MF_VERSION, MFSTARTUP_FULL).unwrap();
        }
        let block = |n: usize| -> Vec<[i16; 2]> {
            let loud = !(20..80).contains(&n);
            let at = |i: usize| ((((n * BLOCK + i) as f32) * 0.06).sin() * 9000.0) as i16;
            (0..BLOCK).map(|i| if loud { [at(i); 2] } else { [0; 2] }).collect()
        };
        let (mut plain, mut steady) = (Aac::new().unwrap().0, Steady::new(Aac::new().unwrap().0));
        let (mut a, mut b) = (vec![], vec![]);
        for n in 0..100 {
            let time = n as i64 * BLOCK as i64 * clock::SECOND / RATE;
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
