//! Audio tracks: one app (with its child processes), one virtual channel or the selected microphone. The samples are kept as they are, only packed, and encoded
//! for a clip, because most of them never get into one, and the encoder would cost more than the rest of the recording.
//! Every track is continuous. Time without sound, or without the app, is filled with silence.
use crate::{
    clock, media, pack,
    ring::{Kept, Ring},
};
use rustysteel_audio::device;
use rustysteel_common::{log, processes};
use rustysteel_media::{mf::Packet, sound::SteadyEncoder};
use std::{
    collections::VecDeque,
    mem::ManuallyDrop,
    sync::{
        atomic::{
            AtomicBool, AtomicU8,
            Ordering::{Acquire, Relaxed, Release},
        },
        mpsc, Arc, Mutex, OnceLock,
    },
    time::{Duration, Instant},
};
use windows::{
    core::{implement, Interface, Ref, Result, HRESULT, HSTRING},
    Win32::{
        Foundation::E_INVALIDARG,
        Media::Audio::{Endpoints::IAudioEndpointVolume, *},
        System::{
            Com::{StructuredStorage::*, *},
            Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_TIME_CRITICAL},
            Variant::VT_BLOB,
        },
    },
};

const RATE: i64 = 48_000;
pub const BLOCK: usize = 1024; // frames in one AAC packet
pub const KBPS: u32 = 192;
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
/// Sound arrives up to a third of a second after its picture. A clip waits this long for it, and a drain lasts no longer.
pub const TAIL: Duration = Duration::from_millis(350);

/// Tells the readers when to end. It only goes from recording to a drain to a stop, or straight to the stop.
#[derive(Default)]
pub struct Control {
    stopped: AtomicBool,
    drain: OnceLock<Drain>,
}

/// The last sound of a game that ended by itself: what its open readers still get, up to the end of the last picture
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Drain {
    /// No sound from this time on is kept.
    pub cutoff: i64,
    /// Nothing is read from this time on.
    deadline: i64,
}

impl Control {
    /// At once and for good. What was read but is not in a ring yet is forgotten.
    pub fn stop(&self) {
        self.stopped.store(true, Release);
    }

    /// Only the first one counts, and none does after a stop.
    pub fn drain(&self, cutoff: i64, now: i64) {
        if self.stopped() {
            return;
        }
        let deadline = now.saturating_add(TAIL.as_millis() as i64 * (clock::SECOND / 1000));
        let _ = self.drain.set(Drain {
            // Even a future timestamp from the encoder must not authorize new
            // sound after natural game end. Only the already-safe tail is read.
            cutoff: cutoff.min(now),
            deadline,
        });
    }

    pub fn stopped(&self) -> bool {
        self.stopped.load(Acquire)
    }

    pub fn draining(&self) -> Option<Drain> {
        self.drain.get().copied()
    }

    /// Sources are only opened, changed and asked for their devices while this is true.
    fn recording(&self) -> bool {
        !self.stopped() && self.draining().is_none()
    }
}

impl Drain {
    /// From here on, no sound from before the cutoff is waited for.
    fn due(&self) -> i64 {
        self.cutoff.saturating_add(LATENESS * clock::SECOND / RATE).min(self.deadline)
    }

    /// The usual pause of a reader, cut short so that it does not sleep past the end
    fn pause(&self, usual: Duration, now: i64) -> Duration {
        usual.min(Duration::from_nanos((self.due() - now).max(0) as u64 * 100))
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Source {
    Process(u32),
    /// The running process with one of these names, of several the one that is named first
    Named(Vec<String>),
    /// Empty means the Windows default, otherwise a stable capture endpoint ID.
    Microphone(String),
    /// Everything that is heard, without the first running process with one of these names
    Rest(Vec<String>),
    /// Everything on the virtual channel with this name
    Channel(&'static str),
    /// Its sound is on another track.
    Nothing,
}

/// The source of a track, which can become another one at any time
pub type Shared = Arc<Mutex<Source>>;

pub fn shared(s: Source) -> Shared {
    Arc::new(Mutex::new(s))
}

/// Most that a channel is turned up to undo its slider. Below that there is hardly any sound left to bring back.
const MOST_GAIN: f32 = 100.0;

/// Time after which all sound comes with the new place of a slider
const SETTLED: Duration = Duration::from_millis(300);

/// Records silence instead of the microphone.
pub static MIC_OFF: AtomicBool = AtomicBool::new(false);

/// 0 = not checked yet, 1 = unavailable, 2 = opened. The recorder reports
/// changes through its existing control loop; audio has no IPC or new timer.
static MIC_AVAILABLE: AtomicU8 = AtomicU8::new(0);

pub fn mic_available() -> Option<bool> {
    match MIC_AVAILABLE.load(Relaxed) {
        1 => Some(false),
        2 => Some(true),
        _ => None,
    }
}

fn mark_mic_available(available: bool) {
    MIC_AVAILABLE.store(u8::from(available) + 1, Relaxed);
}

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

/// The samples of a track on their way to the ring. Places are counted in frames since `origin`.
struct Line {
    origin: i64,
    /// Frames that are in the ring
    written: i64,
    pcm: Vec<[i16; 2]>,
}

impl Line {
    fn new(origin: i64) -> Self {
        Self {
            origin,
            written: 0,
            pcm: vec![],
        }
    }

    fn frames_at(&self, time: i64) -> i64 {
        (time - self.origin) * RATE / clock::SECOND
    }

    fn end(&self) -> i64 {
        self.written + self.pcm.len() as i64
    }

    /// After a sleep of the PC, what was missed is not made up for.
    fn wake(&mut self, now: i64) {
        if now - self.end() > ASLEEP {
            self.pcm.clear();
            self.written = (now - LATENESS) / BLOCK as i64 * BLOCK as i64;
        }
    }

    /// Adds silence up to a place.
    fn fill(&mut self, until: i64) {
        let missing = (until - self.end()).max(0) as usize;
        self.pcm.resize(self.pcm.len() + missing, [0; 2]);
    }

    /// Forgets what is at or after the limit and not in the ring yet. True when nothing more is needed.
    fn cut(&mut self, limit: i64) -> bool {
        let room = (limit - self.written).max(0);
        self.pcm.truncate(usize::try_from(room).unwrap_or(usize::MAX));
        self.end() >= limit
    }

    /// Adds a packet, silent without `samples`. Neither the place nor the time of a sample may be at or after the limit.
    /// True when the packet reaches the limit, so that none after it is needed.
    fn add(&mut self, samples: Option<&[[i16; 2]]>, frames: usize, time: i64, limit: i64) -> bool {
        let at = self.frames_at(time);
        let mut skip = 0;
        match place(self.end(), at) {
            Step::Fill(n) => self.fill(limit.min(self.end() + n)),
            Step::Skip(n) => skip = (n as usize).min(frames),
            Step::Go => {}
        }
        // Small steps of the clock are left alone, so the place alone does not say when a sample was heard.
        let room = limit.saturating_sub(self.end().max(at + skip as i64)).max(0);
        let take = room.min((frames - skip) as i64) as usize;
        match samples {
            Some(s) => self.pcm.extend_from_slice(&s[skip..skip + take]),
            None => self.pcm.resize(self.pcm.len() + take, [0; 2]),
        }
        self.end() >= limit || at + frames as i64 >= limit
    }

    /// Silence up to the limit, and to the end of the block that it is in
    fn finish(&mut self, limit: i64) {
        self.cut(limit);
        self.fill(limit);
        self.pcm.resize(self.pcm.len().next_multiple_of(BLOCK), [0; 2]);
    }

    /// Hands over the whole blocks, for as long as `go` allows it. It is asked with the ring in hand, right before each one.
    fn push(&mut self, ring: &Mutex<Ring>, go: impl Fn() -> bool) {
        let time = |n: i64| self.origin + n * clock::SECOND / RATE;
        let (mut written, mut taken) = (self.written, 0);
        for block in self.pcm.as_chunks::<BLOCK>().0 {
            let p = Packet {
                data: pack::pack(block).into(),
                time: time(written),
                duration: time(written + BLOCK as i64) - time(written),
                key: true,
            };
            let mut ring = ring.lock().unwrap_or_else(|e| e.into_inner());
            if !go() {
                break;
            }
            ring.push(&p);
            written += BLOCK as i64;
            taken += BLOCK;
        }
        self.written = written;
        self.pcm.drain(..taken);
    }
}

pub fn start(name: &'static str, source: Shared, ring: Arc<Mutex<Ring>>, control: Arc<Control>) {
    crate::named(name, move || {
        // SAFETY: COM is started for this thread and stays up until it ends.
        // It has little to do, but a busy game must not hold it up, or sound is lost.
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL);
        }
        run(name, &source, &ring, &control, Input::open);
    });
}

/// Encodes a stretch of a track for a clip.
pub fn encode(blocks: &[Kept]) -> Result<(media::Type, Vec<Kept>)> {
    let (mut enc, ty) = SteadyEncoder::new(KBPS)?;
    let mut out = Vec::with_capacity(blocks.len());
    let mut block = [[0; 2]; BLOCK];
    let end = blocks.last().map_or(0, Kept::time);
    for p in blocks {
        pack::unpack(p.data(), &mut block);
        enc.push(&block, p.time(), |p| out.push(p.into()))?;
    }
    // Pushes out what the encoder still holds.
    for i in 1..=AROUND {
        enc.push(&[[0; 2]; BLOCK], end + i * BLOCK as i64 * clock::SECOND / RATE, |p| out.push(p.into()))?;
    }
    Ok((media::Type(ty), out))
}

fn run(name: &str, wanted: &Mutex<Source>, ring: &Mutex<Ring>, control: &Control, mut open: impl FnMut(&Source) -> Result<Option<Input>>) {
    let mut line = Line::new(clock::now());
    let mut input: Option<Input> = None;
    let mut retry = Instant::now();
    let mut said = String::new();
    let mut source = Source::Nothing;
    while !control.stopped() {
        let drain = control.draining();
        // The first frame that must not be recorded any more
        let limit = drain.map_or(i64::MAX, |d| line.frames_at(d.cutoff).max(0));
        let wanted = wanted.lock().unwrap_or_else(|e| e.into_inner());
        if *wanted != source && control.recording() {
            source = wanted.clone();
            (input, retry) = (None, Instant::now());
        }
        drop(wanted);
        let mic = matches!(source, Source::Microphone(_));
        let now = clock::now();
        line.wake(line.frames_at(now).min(limit));
        if input.is_none() && Instant::now() >= retry && control.recording() {
            retry = Instant::now()
                + if matches!(source, Source::Channel(_)) {
                    LONG_PAUSE
                } else {
                    Duration::from_secs(2)
                };
            let opened = open(&source);
            // It can take long, and a source that only starts after the end has nothing to say.
            if !control.recording() {
                continue;
            }
            match opened {
                Ok(i) => {
                    if i.is_some() {
                        log!("{name} track has sound input");
                        said.clear();
                    }
                    if mic {
                        mark_mic_available(i.is_some());
                    }
                    input = i;
                }
                // Report each problem once, not every two seconds.
                Err(e) => {
                    if mic {
                        mark_mic_available(false);
                    }
                    if e.to_string() != said {
                        said = e.to_string();
                        log!("{name} track is silent: {said}");
                    }
                }
            }
        }
        // In a drain the program has mostly ended, but its last sound is still there to be read.
        let mut lost = control.recording() && input.as_mut().is_some_and(Input::gone);
        if control.draining().is_some() {
            lost = false;
        }
        let mut reached = line.cut(limit);
        while let (Some(i), false) = (&mut input, lost || reached) {
            if control.stopped() {
                return;
            }
            if control.draining() != drain || drain.is_some_and(|d| clock::now() >= d.deadline) {
                break;
            }
            let got = i.read(|samples, silent, frames, time| {
                if control.stopped() {
                    return;
                }
                let quiet = silent || (mic && MIC_OFF.load(Relaxed));
                // A stop/drain can arrive while the existing WASAPI read completes.
                // Bound the in-flight packet by its timestamp immediately; the next
                // loop applies the same limit to buffered samples before publishing.
                let packet_limit = control.draining().map_or(limit, |d| line.frames_at(d.cutoff).max(0));
                reached = line.add((!quiet).then_some(samples), frames, time, limit.min(packet_limit));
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
        if control.stopped() {
            return;
        }
        if control.draining() != drain {
            continue;
        }
        if lost {
            if mic {
                mark_mic_available(false);
            }
            input = None;
        }
        line.fill((line.frames_at(clock::now()) - LATENESS).min(limit));
        // Without a reader nothing more can come, because none is opened any more.
        let done = drain.is_some_and(|d| reached || input.is_none() || clock::now() >= d.due());
        if done {
            line.finish(limit);
        }
        // When a drain has begun since the limit was looked up, the rest waits for the next turn, which knows the cutoff.
        line.push(ring, || !control.stopped() && control.draining() == drain);
        if done {
            return;
        }
        let hurry = input.as_ref().is_some_and(|i| i.process.is_some());
        let pause = if hurry { SHORT_PAUSE } else { PAUSE };
        std::thread::sleep(control.draining().map_or(pause, |d| d.pause(pause, clock::now())));
    }
}

struct Input {
    client: IAudioClient,
    capture: IAudioCaptureClient,
    process: Option<u32>,
    /// The microphone, when it is one
    device: Option<MicInput>,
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
            Source::Named(names) => match processes::root(names) {
                Some(p) => Some(p),
                None => return Ok(None),
            },
            Source::Rest(names) => Some(processes::root(names).unwrap_or_else(std::process::id)),
            Source::Microphone(_) | Source::Channel(_) => None,
            Source::Nothing => return Ok(None),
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
                    let Source::Microphone(id) = source else {
                        return Ok(None);
                    };
                    let d = microphone(id)?;
                    let mic = if id.is_empty() {
                        MicInput::Default(name(&d)?)
                    } else {
                        MicInput::Selected(d.clone())
                    };
                    (d.Activate(CLSCTX_ALL, None)?, convert, Some(mic))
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
            || self.device.as_ref().is_some_and(MicInput::gone)
            || !self.left_out.is_empty() && processes::root(&self.left_out).is_some()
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

/// The device of a channel, when it is there and switched on
fn find_channel(part: &str) -> Result<Option<IMMDevice>> {
    let Some(d) = device::list()?.into_iter().find(|d| d.part() == Some(part)) else {
        return Ok(None);
    };
    // SAFETY: COM is up on this thread, and the string lives through the call.
    unsafe {
        let all: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        all.GetDevice(&HSTRING::from(d.id)).map(Some)
    }
}

/// Default inputs follow Windows; selected inputs keep their own endpoint handle.
/// If an explicit endpoint is disconnected, the same ID is retried rather than a default input.
enum MicInput {
    Default(String),
    Selected(IMMDevice),
}

impl MicInput {
    fn gone(&self) -> bool {
        match self {
            Self::Default(id) => microphone("").and_then(|d| name(&d)).is_ok_and(|now| now != *id),
            // SAFETY: plain COM call on the endpoint opened by this thread.
            Self::Selected(d) => !unsafe { d.GetState() }.is_ok_and(|state| state == DEVICE_STATE_ACTIVE),
        }
    }
}

fn choose_mic<T>(id: &str, default: impl FnOnce() -> Result<T>, selected: impl FnOnce(&str) -> Result<T>) -> Result<T> {
    if id.is_empty() {
        default()
    } else if id.contains('\0') {
        // GetDevice consumes a PCWSTR. Reject a malformed ID before Windows
        // could interpret the portion before an embedded NUL as another endpoint.
        Err(windows::core::Error::new(E_INVALIDARG, "Invalid clip microphone endpoint ID"))
    } else {
        selected(id)
    }
}

fn active_capture(flow: EDataFlow, state: DEVICE_STATE) -> bool {
    flow == eCapture && state == DEVICE_STATE_ACTIVE
}

fn microphone(id: &str) -> Result<IMMDevice> {
    // SAFETY: COM is up on this thread, and the endpoint ID lives through GetDevice.
    unsafe {
        let all: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        choose_mic(
            id,
            || all.GetDefaultAudioEndpoint(eCapture, eConsole),
            |id| {
                let d = all.GetDevice(&HSTRING::from(id))?;
                if name(&d)? != id || !active_capture(d.cast::<IMMEndpoint>()?.GetDataFlow()?, d.GetState()?) {
                    return Err(windows::core::Error::new(
                        E_INVALIDARG,
                        "The selected clip microphone is not an active input",
                    ));
                }
                Ok(d)
            },
        )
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
    fn selected_clip_microphone_never_falls_back_to_default() {
        assert_eq!(choose_mic("", || Ok("default"), |_| panic!("no explicit selection")).unwrap(), "default");
        assert_eq!(
            choose_mic(
                "selected",
                || panic!("must not open the default"),
                |id| {
                    assert_eq!(id, "selected");
                    Ok("explicit")
                }
            )
            .unwrap(),
            "explicit"
        );
        assert!(choose_mic::<()>("disconnected", || panic!("must not fall back"), |_| { Err(E_INVALIDARG.into()) }).is_err());
        assert!(choose_mic::<()>("a\0b", || panic!("must not fall back"), |_| panic!("invalid ID cannot be opened")).is_err());
        assert!(active_capture(eCapture, DEVICE_STATE_ACTIVE));
        assert!(!active_capture(eRender, DEVICE_STATE_ACTIVE));
        assert!(!active_capture(eCapture, DEVICE_STATE_DISABLED));
    }

    #[test]
    fn small_clock_steps_are_ignored_and_large_ones_corrected() {
        assert_eq!(place(1000, 1000 + TOLERANCE), Step::Go);
        assert_eq!(place(1000, 1000 - TOLERANCE), Step::Go);
        assert_eq!(place(0, 4800), Step::Fill(4800));
        assert_eq!(place(4800, 0), Step::Skip(4800));
    }

    /// Time of a frame on a line that starts at 0, rounded up so that it is not taken for the one before
    fn at(frame: i64) -> i64 {
        (frame * clock::SECOND + RATE - 1) / RATE
    }

    fn new_ring() -> Mutex<Ring> {
        Mutex::new(Ring::new(60 * clock::SECOND, crate::ring::SOUND))
    }

    fn heard(ring: &Mutex<Ring>) -> Vec<[i16; 2]> {
        let mut all = vec![];
        for p in ring.lock().unwrap().since(0) {
            let mut block = [[9; 2]; BLOCK];
            pack::unpack(p.data(), &mut block);
            all.extend_from_slice(&block);
        }
        all
    }

    #[test]
    fn a_drain_is_bounded_and_a_stop_ends_it() {
        let ms = |n: i64| n * clock::SECOND / 1000;
        let now = 100 * clock::SECOND;
        let c = Control::default();
        assert!(c.recording());
        c.drain(now - ms(50), now);
        let d = c.draining().unwrap();
        assert!(!c.recording() && !c.stopped());
        assert_eq!((d.cutoff, d.deadline, d.due()), (now - ms(50), now + ms(350), now + ms(150)));
        // Only the first one counts.
        c.drain(now + ms(100), now + ms(200));
        assert_eq!(c.draining(), Some(d));
        // The usual pauses, but never past the end
        assert_eq!(d.pause(PAUSE, now), PAUSE);
        assert_eq!(d.pause(SHORT_PAUSE, now), SHORT_PAUSE);
        assert_eq!(d.pause(PAUSE, now + ms(120)), Duration::from_millis(30));
        assert_eq!(d.pause(PAUSE, now + ms(500)), Duration::ZERO);
        c.stop();
        assert!(c.stopped() && !c.recording());

        // A picture with an odd length does not make it longer.
        let c = Control::default();
        c.drain(now + 4 * clock::SECOND, now);
        let d = c.draining().unwrap();
        assert_eq!((d.cutoff, d.due()), (now, now + ms(200)));
    }

    #[test]
    fn the_last_block_is_silent_after_the_cutoff_and_keeps_its_time() {
        let limit = BLOCK as i64 + 476;
        let mut line = Line::new(0);
        assert!(line.add(Some(&[[7; 2]; 2000]), 2000, 0, limit));
        assert_eq!(line.end(), limit);
        line.finish(limit);
        let ring = new_ring();
        line.push(&ring, || true);
        let all = heard(&ring);
        assert_eq!(all.len(), 2 * BLOCK);
        assert!(all[..limit as usize].iter().all(|s| *s == [7; 2]));
        assert!(all[limit as usize..].iter().all(|s| *s == [0; 2]));
        let blocks = ring.lock().unwrap().since(0);
        let time = |n: i64| n * BLOCK as i64 * clock::SECOND / RATE;
        assert_eq!(
            blocks.iter().map(|p| (p.time(), p.end())).collect::<Vec<_>>(),
            [(0, time(1)), (time(1), time(2))]
        );
    }

    #[test]
    fn late_packets_are_kept_up_to_the_cutoff_and_the_rest_is_silence() {
        let limit = 5000;
        let mut line = Line::new(0);
        assert!(!line.add(Some(&[[1; 2]; 480]), 480, 0, limit));
        // A hole before the cutoff is silent, and so is all from a packet that starts after it.
        assert!(!line.add(Some(&[[2; 2]; 480]), 480, at(4000), limit));
        assert!(line.add(Some(&[[3; 2]; 480]), 480, at(9000), limit));
        line.finish(limit);
        let ring = new_ring();
        line.push(&ring, || true);
        let all = heard(&ring);
        assert_eq!(all.len(), 5 * BLOCK);
        for (i, s) in all.iter().enumerate() {
            let wanted = match i {
                0..480 => 1,
                4000..4480 => 2,
                _ => 0,
            };
            assert_eq!(*s, [wanted; 2], "frame {i}");
        }
    }

    #[test]
    fn jitter_does_not_bring_later_sound_before_the_cutoff() {
        // 10 ms late is left alone, so the samples lie 480 frames before their time.
        let mut line = Line::new(0);
        assert!(line.add(Some(&[[5; 2]; 2000]), 2000, at(480), 1000));
        assert_eq!(line.end(), 520);
        line.finish(1000);
        assert!(line.pcm[520..].iter().all(|s| *s == [0; 2]));
        assert_eq!(line.pcm.len(), BLOCK);
    }

    #[test]
    fn what_is_past_the_cutoff_already_is_not_added_to() {
        let mut line = Line::new(0);
        line.written = 2 * BLOCK as i64;
        line.pcm = vec![[5; 2]; 100];
        assert!(line.cut(1500));
        line.finish(1500);
        assert!(line.pcm.is_empty());
        assert_eq!(line.written, 2 * BLOCK as i64);
        // While it records, nothing is cut.
        line.pcm = vec![[5; 2]; 100];
        assert!(!line.cut(i64::MAX));
        assert_eq!(line.pcm.len(), 100);
    }

    #[test]
    fn a_stop_is_seen_before_every_block() {
        let mut line = Line::new(0);
        line.pcm = vec![[5; 2]; 3 * BLOCK];
        let ring = new_ring();
        let asked = std::cell::Cell::new(0);
        line.push(&ring, || {
            asked.set(asked.get() + 1);
            asked.get() == 1
        });
        assert_eq!(heard(&ring).len(), BLOCK);
        assert_eq!((line.written, line.pcm.len()), (BLOCK as i64, 2 * BLOCK));
    }

    #[test]
    fn no_source_is_opened_or_changed_in_a_drain() {
        let ring = new_ring();
        let control = Control::default();
        let now = clock::now();
        let cutoff = now + clock::SECOND * 3 / 10;
        control.drain(cutoff, now);
        run("Test", &Mutex::new(Source::Process(1)), &ring, &control, |_| panic!("nothing is opened"));
        // The reader did not exist before the cutoff, and a future requested
        // timestamp cannot authorize samples after the natural end.
        assert!(ring.lock().unwrap().end().is_none());
    }

    #[test]
    fn a_source_that_was_being_opened_at_the_end_is_not_tried_again() {
        for hard in [false, true] {
            let ring = new_ring();
            let control = Control::default();
            let mut opened = 0;
            run("Test", &Mutex::new(Source::Nothing), &ring, &control, |_| {
                opened += 1;
                let now = clock::now();
                control.drain(now + clock::SECOND / 10, now);
                if hard {
                    control.stop();
                }
                Ok(None)
            });
            assert_eq!(opened, 1);
            if hard {
                assert!(ring.lock().unwrap().end().is_none());
            } else {
                assert!(heard(&ring).iter().all(|s| *s == [0; 2]));
            }
        }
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
                    pack::pack(&[[n as i16 * 50 + 9; 2]; BLOCK]).into()
                },
                time: time(n),
                duration: LENGTH,
                key: true,
            })
            .map(Kept::from)
            .collect();
        let (_, out) = encode(&blocks).unwrap();
        assert!(out.len() >= 100);
        for (n, p) in out.iter().enumerate() {
            assert!((p.time() - time(n as i64)).abs() <= 1, "packet {n}");
        }
    }
}
