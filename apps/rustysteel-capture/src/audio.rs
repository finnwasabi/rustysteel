//! Audio tracks: one app (with its child processes), one virtual channel or the default microphone. The samples are kept as they are and only encoded
//! for a clip, because most of them never get into one, and the encoder would cost more than the rest of the recording.
//! Every track is continuous. Time without sound, or without the app, is filled with silence.
use crate::{
    clock, media,
    ring::{Packet, Ring},
};
use rustysteel_common::log;
use rustysteel_media::sound::SteadyEncoder;
use std::{
    collections::VecDeque,
    mem::ManuallyDrop,
    sync::{
        atomic::{AtomicBool, Ordering::Relaxed},
        mpsc, Arc, Mutex,
    },
    time::{Duration, Instant},
};
use windows::{
    core::{implement, Interface, Ref, Result, HRESULT},
    Win32::{
        Devices::FunctionDiscovery::{PKEY_DeviceInterface_FriendlyName, PKEY_Device_DeviceDesc},
        Foundation::CloseHandle,
        Media::Audio::{Endpoints::IAudioEndpointVolume, *},
        System::{
            Com::{StructuredStorage::*, *},
            Diagnostics::ToolHelp::*,
            Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_TIME_CRITICAL},
            Variant::VT_BLOB,
        },
    },
};

const RATE: i64 = 48_000;
const BLOCK: usize = 1024; // frames in one AAC packet
const KBPS: u32 = 192;
/// Behind by more than this, the PC was asleep.
const ASLEEP: i64 = RATE * 5;
/// Clock steps smaller than this are jitter and are left alone.
const TOLERANCE: i64 = RATE * 30 / 1000;
/// Packets may arrive this late, so silence is only added for time older than this.
const LATENESS: i64 = RATE * 200 / 1000;

/// Between two looks for new sound from a microphone, or for a program that is not running
const PAUSE: Duration = Duration::from_millis(100);
/// The same for a channel. Most PCs do not have all of them.
const LONG_PAUSE: Duration = Duration::from_secs(10);
/// The same for the sound of a program. Whatever is asked for, Windows only keeps three packets of 10 ms of it, and the rest is lost.
const SHORT_PAUSE: Duration = Duration::from_millis(10);
/// What Windows keeps of a microphone, in 100 ns units
const KEPT: i64 = clock::SECOND;
/// Blocks that are encoded before a clip, because the first ones of an encoder come out damaged, and after it, because it holds some back
pub const AROUND: i64 = 8;
/// Length of a block in 100 ns units, rounded up
pub const LENGTH: i64 = BLOCK as i64 * clock::SECOND / RATE + 1;

#[derive(Clone)]
pub enum Source {
    Process(u32),
    /// The running process with one of these names, of several the one that is named first
    Named(Vec<String>),
    Microphone,
    /// Everything that is heard, without the first running process with one of these names
    Rest(Vec<String>),
    /// Everything on the virtual channel with this name
    Channel(&'static str),
}

/// Adapter of the virtual channels
const VIRTUAL: &str = "SteelSeries Sonar Virtual Audio Device";
/// Most that a channel is turned up to undo its slider. Below that there is hardly any sound left to bring back.
const MOST_GAIN: f32 = 100.0;

/// Time after which all sound comes with the new place of a slider
const SETTLED: Duration = Duration::from_millis(300);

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

pub fn start(name: &'static str, source: Source, ring: Arc<Mutex<Ring>>, stop: Arc<AtomicBool>) {
    crate::named(name, move || {
        // SAFETY: COM is started for this thread and stays up until it ends.
        // It has little to do, but a busy game must not hold it up, or sound is lost.
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL);
        }
        run(name, source, &ring, &stop);
    });
}

/// Frames as bytes, or nothing at all when they are silent
fn pack(block: &[[i16; 2]]) -> Arc<[u8]> {
    if block.iter().all(|s| *s == [0; 2]) {
        return Arc::default();
    }
    // SAFETY: the view covers exactly the samples, and every byte of them can be read.
    unsafe { std::slice::from_raw_parts(block.as_ptr().cast::<u8>(), size_of_val(block)) }.into()
}

fn unpack(data: &[u8], block: &mut [[i16; 2]; BLOCK]) {
    block.fill([0; 2]);
    for (to, b) in block.iter_mut().zip(data.as_chunks::<4>().0) {
        *to = [i16::from_ne_bytes([b[0], b[1]]), i16::from_ne_bytes([b[2], b[3]])];
    }
}

/// Encodes a stretch of a track for a clip.
pub fn encode(blocks: &[Packet]) -> Result<(media::Type, Vec<Packet>)> {
    let (mut enc, ty) = SteadyEncoder::new(KBPS)?;
    let mut out = Vec::with_capacity(blocks.len());
    let mut block = [[0; 2]; BLOCK];
    let end = blocks.last().map_or(0, |p| p.time);
    for p in blocks {
        unpack(&p.data, &mut block);
        enc.push(&block, p.time, |p| out.push(p))?;
    }
    // Pushes out what the encoder still holds.
    for i in 1..=AROUND {
        enc.push(&[[0; 2]; BLOCK], end + i * BLOCK as i64 * clock::SECOND / RATE, |p| out.push(p))?;
    }
    Ok((media::Type(ty), out))
}

fn run(name: &str, source: Source, ring: &Mutex<Ring>, stop: &AtomicBool) {
    let origin = clock::now();
    let frames_at = |t: i64| (t - origin) * RATE / clock::SECOND;
    let mut written = 0i64;
    let mut pcm: Vec<[i16; 2]> = Vec::new();
    let mut input: Option<Input> = None;
    let mut retry = Instant::now();
    let mut said = String::new();
    let mic = matches!(source, Source::Microphone);
    while !stop.load(Relaxed) {
        // After a sleep of the PC, what was missed is not made up for.
        let now = frames_at(clock::now());
        if now - written - pcm.len() as i64 > ASLEEP {
            pcm.clear();
            written = (now - LATENESS) / BLOCK as i64 * BLOCK as i64;
        }
        if input.is_none() && Instant::now() >= retry {
            retry = Instant::now()
                + if matches!(source, Source::Channel(_)) {
                    LONG_PAUSE
                } else {
                    Duration::from_secs(2)
                };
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
        let mut lost = input.as_mut().is_some_and(Input::gone);
        while let (Some(i), false) = (&mut input, lost) {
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
        if behind > 0 {
            pcm.resize(pcm.len() + behind as usize, [0; 2]);
        }
        let whole = pcm.len() / BLOCK * BLOCK;
        for block in pcm[..whole].chunks(BLOCK) {
            let time = |n: i64| origin + n * clock::SECOND / RATE;
            let p = Packet {
                data: pack(block),
                time: time(written),
                duration: time(written + BLOCK as i64) - time(written),
                key: true,
            };
            ring.lock().unwrap_or_else(|e| e.into_inner()).push(p);
            written += BLOCK as i64;
        }
        pcm.drain(..whole);
        let hurry = input.as_ref().is_some_and(|i| i.process.is_some());
        std::thread::sleep(if hurry { SHORT_PAUSE } else { PAUSE });
    }
}

struct Input {
    client: IAudioClient,
    capture: IAudioCaptureClient,
    process: Option<u32>,
    /// The microphone, when it is one
    device: Option<String>,
    channel: Option<Slider>,
    /// Programs that are to be left out as soon as one of them runs
    left_out: Vec<String>,
    asked: Instant,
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
            Source::Microphone | Source::Channel(_) => None,
        };
        let left_out = match source {
            Source::Rest(names) if process == Some(std::process::id()) => names.clone(),
            _ => vec![],
        };
        let mode = if matches!(source, Source::Rest(_)) {
            PROCESS_LOOPBACK_MODE_EXCLUDE_TARGET_PROCESS_TREE
        } else {
            PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE
        };
        // SAFETY: COM is up on this thread and the format outlives Initialize.
        unsafe {
            let channel = match source {
                Source::Channel(name) => match find_channel(name)? {
                    Some(d) => Some(d),
                    None => return Ok(None),
                },
                _ => None,
            };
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
            let (client, flags, device): (IAudioClient, _, _) = match (process, &channel) {
                (Some(p), _) => (process_client(p, mode)?, AUDCLNT_STREAMFLAGS_LOOPBACK | convert, None),
                (_, Some(d)) => (d.Activate(CLSCTX_ALL, None)?, AUDCLNT_STREAMFLAGS_LOOPBACK | convert, None),
                _ => {
                    let d = microphone()?;
                    (d.Activate(CLSCTX_ALL, None)?, convert, Some(name(&d)?))
                }
            };
            let mut slider = channel.map(|d| Slider::new(&d)).transpose()?;
            match &mut slider {
                Some(s) => {
                    // All of its speakers, because Windows makes the sound quieter when it mixes them down. The mix is always float.
                    let own = client.GetMixFormat()?;
                    (*own).nSamplesPerSec = RATE as u32;
                    (*own).nAvgBytesPerSec = RATE as u32 * (*own).nBlockAlign as u32;
                    s.speakers = (*own).nChannels as usize;
                    let done = client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, KEPT, 0, own, None);
                    CoTaskMemFree(Some(own.cast()));
                    done?;
                }
                None => client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, KEPT, 0, &format, None)?,
            }
            let capture = client.GetService()?;
            client.Start()?;
            Ok(Some(Self {
                client,
                capture,
                process,
                device,
                channel: slider,
                left_out,
                asked: Instant::now(),
            }))
        }
    }

    /// Process capture goes quiet without an error when the app ends. The user may also choose another microphone.
    fn gone(&mut self) -> bool {
        if self.asked.elapsed() < Duration::from_secs(1) {
            return false;
        }
        self.asked = Instant::now();
        self.process.is_some_and(|p| crate::game::process_path(p).is_none())
            || self.device.is_some() && microphone().and_then(|d| name(&d)).is_ok_and(|now| Some(now) != self.device)
            || !self.left_out.is_empty() && matches!(root_process(&self.left_out), Ok(Some(_)))
    }

    /// Hands over one packet: samples, silent flag, frame count, time of the first frame. False when there is none.
    fn read(&mut self, f: impl FnOnce(&[[i16; 2]], bool, usize, i64)) -> Result<bool> {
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
                match &mut self.channel {
                    _ if silent => f(&[], true, n as usize, time),
                    Some(c) => {
                        let loud = c.undo(std::slice::from_raw_parts(data as *const f32, n as usize * c.speakers));
                        f(loud, false, n as usize, time);
                    }
                    None => f(std::slice::from_raw_parts(data as *const [i16; 2], n as usize), false, n as usize, time),
                }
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

/// The slider of a channel. Windows has already turned the sound down by it, and the tracks of programs are as they came.
struct Slider {
    volume: IAudioEndpointVolume,
    /// Gains that Windows applied, and when they were seen last
    seen: VecDeque<(Instant, f32)>,
    /// When that was, and the gain that came of it
    asked: Option<Instant>,
    known: f32,
    speakers: usize,
    out: Vec<[i16; 2]>,
}

impl Slider {
    fn new(d: &IMMDevice) -> Result<Self> {
        // SAFETY: plain COM activation.
        let volume = unsafe { d.Activate(CLSCTX_ALL, None)? };
        let mut s = Self {
            volume,
            seen: VecDeque::new(),
            asked: None,
            known: 1.0,
            speakers: 2,
            out: vec![],
        };
        s.gain();
        Ok(s)
    }

    fn now(&self) -> f32 {
        // SAFETY: plain calls on an interface that lives.
        let (muted, level) = unsafe { (self.volume.GetMute(), self.volume.GetMasterVolumeLevel()) };
        match (muted, level) {
            (Ok(m), _) if m.as_bool() => 1.0, // there is no sound to turn up
            (_, Ok(db)) => 10f32.powf(db / 20.0),
            _ => self.seen.back().map_or(1.0, |s| s.1),
        }
    }

    /// The sound comes a while after the slider moved. While that lasts, the loudest place counts, so nothing gets too loud.
    fn gain(&mut self) -> f32 {
        // Packets come many at a time, and asking Windows costs more than the rest of the work on them.
        if self.asked.is_some_and(|t| t.elapsed() < PAUSE / 2) {
            return self.known;
        }
        self.asked = Some(Instant::now());
        let now = self.now();
        match self.seen.back_mut() {
            Some(s) if s.1 == now => s.0 = Instant::now(),
            _ => self.seen.push_back((Instant::now(), now)),
        }
        while self.seen.front().is_some_and(|s| s.0.elapsed() > SETTLED) {
            self.seen.pop_front();
        }
        self.known = undoing(self.seen.iter().fold(now, |m, s| m.max(s.1)));
        self.known
    }

    /// The sound as it was before the slider, in two channels
    fn undo(&mut self, x: &[f32]) -> &[[i16; 2]] {
        let gain = self.gain() * 32768.0;
        self.out.clear();
        self.out
            .extend(x.chunks_exact(self.speakers).map(|f| mixed(f).map(|v| (v * gain).round() as i16)));
        &self.out
    }
}

fn undoing(gain: f32) -> f32 {
    (1.0 / gain.max(f32::MIN_POSITIVE)).min(MOST_GAIN)
}

/// All speakers in two. The front ones stay as loud as they are, because hardly anything uses the others.
fn mixed(f: &[f32]) -> [f32; 2] {
    match *f {
        [l, r, c, _, ref around @ ..] => std::array::from_fn(|i| {
            let sides: f32 = around.iter().skip(i).step_by(2).sum();
            [l, r][i] + (c + sides) * std::f32::consts::FRAC_1_SQRT_2
        }),
        [l, r, ..] => [l, r],
        [one] => [one; 2],
        [] => [0.0; 2],
    }
}

/// The virtual channel with this name, when it is there and switched on
fn find_channel(wanted: &str) -> Result<Option<IMMDevice>> {
    // SAFETY: COM is up on this thread, and all interfaces live through the block.
    unsafe {
        let all: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let all = all.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
        for i in 0..all.GetCount()? {
            // A device can go while it is being looked at.
            let Ok(d) = all.Item(i) else { continue };
            let Ok(store) = d.OpenPropertyStore(STGM_READ) else { continue };
            let is = |key, text: &str| store.GetValue(key).is_ok_and(|v| v.to_string() == text);
            if is(&PKEY_Device_DeviceDesc, wanted) && is(&PKEY_DeviceInterface_FriendlyName, VIRTUAL) {
                return Ok(Some(d));
            }
        }
    }
    Ok(None)
}

/// The microphone that Windows gives to programs
fn microphone() -> Result<IMMDevice> {
    // SAFETY: COM is up on this thread.
    unsafe {
        let all: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        all.GetDefaultAudioEndpoint(eCapture, eConsole)
    }
}

fn name(d: &IMMDevice) -> Result<String> {
    // SAFETY: the text is copied, then freed once.
    unsafe {
        let p = d.GetId()?;
        let id = p.to_string().unwrap_or_default();
        CoTaskMemFree(Some(p.0.cast()));
        Ok(id)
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
            if let Some(rank) = names.iter().position(|n| n.eq_ignore_ascii_case(&exe)) {
                found.push((e.th32ProcessID, e.th32ParentProcessID, rank));
            }
            more = Process32NextW(snap, &mut e).is_ok();
        }
        let _ = CloseHandle(snap);
    }
    Ok(found
        .iter()
        .filter(|(_, parent, _)| !found.iter().any(|(id, ..)| id == parent))
        .min_by_key(|(.., rank)| *rank)
        .map(|(id, ..)| *id))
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
    fn a_slider_is_undone_up_to_a_limit() {
        assert_eq!((undoing(1.0), undoing(0.25), undoing(0.0)), (1.0, 4.0, MOST_GAIN));
    }

    #[test]
    fn the_front_speakers_stay_as_loud_as_they_are() {
        assert_eq!(mixed(&[0.5, -0.25]), [0.5, -0.25]);
        assert_eq!(mixed(&[0.5, -0.25, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]), [0.5, -0.25]);
        // The bass is left out, and a side stays on its side.
        assert_eq!(mixed(&[0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0]), [0.0, 0.0]);
        let [l, r] = mixed(&[0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 1.0, 0.0]);
        assert!((l - 2f32.sqrt()).abs() < 1e-6 && r == 0.0);
    }

    #[test]
    fn a_block_comes_back_as_it_was() {
        let mut block = [[0i16; 2]; BLOCK];
        assert!(pack(&block).is_empty());
        for (i, s) in block.iter_mut().enumerate() {
            *s = [i as i16 * 31 - 16_000, -(i as i16) - 1];
        }
        let mut back = [[7; 2]; BLOCK];
        unpack(&pack(&block), &mut back);
        assert!(back == block);
        unpack(&[], &mut back);
        assert!(back == [[0; 2]; BLOCK]);
    }

    /// The packets have to cover what went in without a hole, at the times of the blocks.
    #[test]
    fn an_encoded_stretch_has_no_holes() {
        rustysteel_media::start().unwrap();
        let time = |n: i64| 777 + n * BLOCK as i64 * clock::SECOND / RATE;
        let blocks: Vec<_> = (0..100)
            .map(|n| Packet {
                // Sound, silence, and sound again
                data: if (30..70).contains(&n) {
                    Arc::default()
                } else {
                    pack(&[[n as i16 * 50 + 9; 2]; BLOCK])
                },
                time: time(n),
                duration: LENGTH,
                key: true,
            })
            .collect();
        let (_, out) = encode(&blocks).unwrap();
        assert!(out.len() >= 100);
        for (n, p) in out.iter().enumerate() {
            assert!((p.time - time(n as i64)).abs() <= 1, "packet {n}");
        }
    }
}
