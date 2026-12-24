//! Reads what apps play into the virtual channels, processes it, and plays the mix on real devices.
//!
//! There is one session for each device in use, with a thread of its own that follows the clock of that device. A channel
//! plays on one device, so nothing has to pass between two clocks, and with a single device there is a single session.
use crate::{
    device::{self, Choice, Com, Device, Slider},
    mix::{Source, LEAD, PACKET, SPARE},
};
use rustysteel_common::log;
use rustysteel_dsp::{
    chain::Plan,
    level::Limiter,
    surround::{Filters, CHANNELS},
};
use std::{
    sync::{
        atomic::{AtomicBool, AtomicU32, Ordering::Relaxed},
        Arc, Mutex, MutexGuard,
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};
use windows::{
    core::{w, Interface, Result, GUID},
    Win32::{
        Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0},
        Media::Audio::{
            IAudioCaptureClient, IAudioClient, IAudioClient3, IAudioRenderClient, AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_E_DEVICE_INVALIDATED,
            AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM, AUDCLNT_STREAMFLAGS_EVENTCALLBACK, AUDCLNT_STREAMFLAGS_LOOPBACK,
            AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, WAVEFORMATEX, WAVEFORMATEXTENSIBLE,
        },
        System::{
            Com::{CoTaskMemFree, CLSCTX_ALL},
            Threading::{
                AvRevertMmThreadCharacteristics, AvSetMmThreadCharacteristicsW, AvSetMmThreadPriority, CreateEventW, GetCurrentThread,
                SetThreadInformation, ThreadPowerThrottling, WaitForSingleObject, AVRT_PRIORITY_HIGH, THREAD_POWER_THROTTLING_CURRENT_VERSION,
                THREAD_POWER_THROTTLING_EXECUTION_SPEED, THREAD_POWER_THROTTLING_STATE,
            },
        },
    },
};

pub(crate) const RATE: u32 = 48_000;
/// How often to look for devices that came or went.
const LOOK: Duration = Duration::from_millis(500);
/// Rounds after the start in which a device still finds its pace, about a second
const LOOSE: u32 = 100;
const SLOWEST: Duration = Duration::from_secs(10);
pub(crate) const CONVERT: u32 = AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;

/// One virtual channel: the name of its endpoint, and what to do with its sound.
#[derive(Clone, Default)]
pub struct Channel {
    pub name: String,
    pub plan: Plan,
    /// Device id. Empty means the same as everything else.
    pub output: String,
    /// Apply the volume of the endpoint here. Windows leaves it to Sonar's effect, so without that nobody else does.
    pub own_volume: bool,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Stats {
    /// The device that channels without a choice of their own play on
    pub output: Option<String>,
    /// Index of each channel, and the device it plays on
    pub outputs: Vec<(usize, String)>,
    /// Times that sound was missing in the middle of sound, on any number of channels at once. The first second on a device
    /// does not count, and neither does silence.
    pub underruns: u32,
    pub cuts: u32,
    /// Longest time spent on one buffer
    pub busiest: Duration,
}

#[derive(Default)]
struct Shared {
    stop: AtomicBool,
    channels: Mutex<Vec<Channel>>,
    /// Counts changes to `channels`
    version: AtomicU32,
    outputs: Mutex<Choice>,
    playing: Mutex<Stats>,
    underruns: AtomicU32,
    cuts: AtomicU32,
    busiest: AtomicU32,
    /// Left and right, f32 bits. Positive floats sort like integers, so `fetch_max` works on them.
    peaks: Vec<[AtomicU32; 2]>,
    peak: [AtomicU32; 2],
    /// Volume of each virtual channel in dB, f32 bits
    sliders: Vec<AtomicU32>,
    /// Linear gain of everything, f32 bits
    master: AtomicU32,
}

pub(crate) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Runs until dropped. Follows devices that come and go.
pub struct Engine {
    shared: Arc<Shared>,
    supervisor: Option<JoinHandle<()>>,
    /// Filters the audio thread may still use. Kept here, so that it never has to free memory.
    kept: Mutex<Vec<Arc<Filters>>>,
}

impl Engine {
    /// `master` is linear.
    pub fn start(channels: Vec<Channel>, outputs: Choice, master: f32) -> Self {
        let mut kept: Vec<Arc<Filters>> = vec![];
        for f in channels.iter().filter_map(|c| c.plan.surround.as_ref()) {
            if !kept.iter().any(|k| Arc::ptr_eq(k, f)) {
                kept.push(f.clone());
            }
        }
        let shared = Arc::new(Shared {
            peaks: channels.iter().map(|_| Default::default()).collect(),
            sliders: channels.iter().map(|_| AtomicU32::new(0)).collect(),
            master: AtomicU32::new(master.to_bits()),
            channels: Mutex::new(channels),
            outputs: Mutex::new(outputs),
            ..Shared::default()
        });
        let s = shared.clone();
        Self {
            shared,
            supervisor: Some(std::thread::spawn(move || supervise(&s))),
            kept: Mutex::new(kept),
        }
    }

    /// New settings. The channels are the ones given to `start`, in the same order.
    pub fn set(&self, channels: Vec<Channel>, outputs: Choice) {
        let mut kept = lock(&self.kept);
        kept.retain(|f| Arc::strong_count(f) > 1);
        for f in channels.iter().filter_map(|c| c.plan.surround.as_ref()) {
            // Twice in the list, and the count above would never fall to one.
            if !kept.iter().any(|k| Arc::ptr_eq(k, f)) {
                kept.push(f.clone());
            }
        }
        let route = |c: &[Channel]| c.iter().map(|c| c.output.clone()).collect::<Vec<_>>();
        // One lock at a time, here and in `supervise`, so that the two can never wait for each other.
        let before = std::mem::replace(&mut *lock(&self.shared.outputs), outputs.clone());
        let mut now = lock(&self.shared.channels);
        let moved = route(&now) != route(&channels) || before != outputs;
        *now = channels;
        drop(now);
        self.shared.version.fetch_add(1, Relaxed);
        if let (true, Some(t)) = (moved, &self.supervisor) {
            t.thread().unpark();
        }
    }

    /// Linear gain of everything
    pub fn set_master(&self, gain: f32) {
        self.shared.master.store(gain.to_bits(), Relaxed);
    }

    pub fn stats(&self) -> Stats {
        let s = &self.shared;
        Stats {
            underruns: s.underruns.load(Relaxed),
            cuts: s.cuts.load(Relaxed),
            busiest: Duration::from_micros(s.busiest.load(Relaxed) as u64),
            ..lock(&s.playing).clone()
        }
    }

    /// Loudest sample on the left and on the right since the last look: the mix, then what goes into each channel.
    pub fn peaks(&self) -> Vec<[f32; 2]> {
        let s = &self.shared;
        std::iter::once(&s.peak)
            .chain(&s.peaks)
            .map(|p| p.each_ref().map(|p| f32::from_bits(p.swap(0, Relaxed))))
            .collect()
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.shared.stop.store(true, Relaxed);
        if let Some(t) = self.supervisor.take() {
            t.thread().unpark();
            let _ = t.join();
        }
    }
}

struct Session {
    setup: Setup,
    /// Channels that could not be opened. The others play without them.
    missing: Arc<Mutex<Vec<(usize, String)>>>,
    /// When to try those again
    again: Instant,
    stop: Arc<AtomicBool>,
    thread: JoinHandle<Result<()>>,
    born: Instant,
}

impl Session {
    fn start(shared: &Arc<Shared>, setup: Setup) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let missing = Arc::new(Mutex::new(vec![]));
        let (s, now, end, out) = (shared.clone(), setup.clone(), stop.clone(), missing.clone());
        Self {
            setup,
            missing,
            again: Instant::now() + SLOWEST,
            stop,
            thread: std::thread::spawn(move || run(&s, &now, &end, &out)),
            born: Instant::now(),
        }
    }

    /// True once a channel that was missing can be opened again, for example after a program let go of it.
    fn incomplete(&mut self, channels: &[Channel]) -> bool {
        if Instant::now() < self.again {
            return false;
        }
        self.again = Instant::now() + SLOWEST;
        lock(&self.missing).iter().any(|(i, id)| Input::new(*i, id, &channels[*i]).is_ok())
    }

    /// Why it failed, if it did.
    fn end(self) -> Option<String> {
        self.stop.store(true, Relaxed);
        match self.thread.join() {
            Ok(Ok(())) => None,
            Ok(Err(e)) => Some(format!("playing stopped: {e}")),
            Err(_) => Some("the audio thread crashed".into()),
        }
    }
}

/// A device that failed: when to try again, and how long the wait was.
struct Wait {
    device: String,
    until: Instant,
    delay: Duration,
}

/// Decides what to play on, and starts a new session whenever that changes or the old one failed.
fn supervise(shared: &Arc<Shared>) {
    let _com = match Com::new() {
        Ok(c) => c,
        Err(e) => return log!("sound: {e}"),
    };
    let mut sessions: Vec<Session> = vec![];
    let mut waits: Vec<Wait> = vec![];
    let mut watch = match device::Watch::new() {
        Ok(w) => w,
        Err(e) => return log!("sound: {e}"),
    };
    let mut all = vec![];
    let mut sliders: Vec<(usize, String, Slider)> = vec![];
    let mut said = String::new();
    let mut say = |s: String| {
        if s != said {
            log!("sound: {s}");
            said = s;
        }
    };
    while !shared.stop.load(Relaxed) {
        let outputs = lock(&shared.outputs).clone();
        let channels = lock(&shared.channels).clone();
        let changed = watch.changed();
        if changed {
            match device::list() {
                Ok(a) => all = a,
                Err(e) => {
                    say(format!("cannot list devices: {e}"));
                    watch.doubt();
                    std::thread::park_timeout(LOOK);
                    continue;
                }
            }
        }
        let (wanted, main) = (setups(&all, &channels, &outputs), device::pick(&all, &outputs).map(|d| d.id.clone()));
        // Also when only our own choice of devices changed: a channel without its slider plays at full volume.
        let sources = || wanted.iter().flat_map(|w| &w.sources);
        if changed || !sources().map(|(i, id)| (i, id)).eq(sliders.iter().map(|(i, id, _)| (i, id))) {
            sliders = sources().filter_map(|(i, id)| Some((*i, id.clone(), Slider::new(id).ok()?))).collect();
        }
        for (i, _, slider) in &sliders {
            if let Ok(db) = slider.decibels() {
                shared.sliders[*i].store(db.to_bits(), Relaxed);
            }
        }
        let before = sessions.len();
        let (keep, gone) = sessions
            .into_iter()
            .partition(|s| !s.thread.is_finished() && wanted.contains(&s.setup));
        sessions = keep;
        let mut gone: Vec<Session> = gone;
        gone.extend(sessions.extract_if(.., |s| s.incomplete(&channels)));
        let mut changed = sessions.len() != before;
        gone.iter().for_each(|s| s.stop.store(true, Relaxed)); // all at once, so that nobody waits for another
        for s in gone {
            let (device, long) = (s.setup.output.id.clone(), s.born.elapsed() > SLOWEST);
            let old = waits.iter().position(|w| w.device == device).map(|i| waits.swap_remove(i).delay);
            if let Some(why) = s.end() {
                say(why);
                watch.doubt();
                // A device that keeps failing is tried less and less often.
                let delay = if long { LOOK } else { (old.unwrap_or(LOOK / 2) * 2).min(SLOWEST) };
                waits.push(Wait {
                    device,
                    until: Instant::now() + delay,
                    delay,
                });
            }
        }
        if wanted.is_empty() {
            say("no device to play on, or no virtual channels".into());
        }
        for w in &wanted {
            let waiting = waits.iter().any(|x| x.device == w.output.id && x.until > Instant::now());
            if waiting || sessions.iter().any(|s| s.setup == *w) {
                continue;
            }
            say(format!(
                "playing {} channels on {} ({})",
                w.sources.len(),
                w.output.name,
                w.output.adapter
            ));
            sessions.push(Session::start(shared, w.clone()));
            changed = true;
        }
        if changed {
            let id = |s: &Session| s.setup.output.id.clone();
            *lock(&shared.playing) = Stats {
                output: sessions
                    .iter()
                    .map(id)
                    .find(|d| Some(d) == main.as_ref())
                    .or_else(|| sessions.first().map(id)),
                outputs: sessions
                    .iter()
                    .flat_map(|s| s.setup.sources.iter().map(move |(i, _)| (*i, id(s))))
                    .collect(),
                ..Stats::default()
            };
        }
        std::thread::park_timeout(LOOK);
    }
    sessions.iter().for_each(|s| s.stop.store(true, Relaxed));
    for s in sessions {
        s.end();
    }
}

/// What one session does.
#[derive(Debug, Clone, PartialEq)]
struct Setup {
    output: Device,
    /// Index of the channel, and the endpoint id
    sources: Vec<(usize, String)>,
}

/// One for each device that is needed.
fn setups(all: &[Device], channels: &[Channel], outputs: &Choice) -> Vec<Setup> {
    let mut found: Vec<Setup> = vec![];
    for (i, c) in channels.iter().enumerate() {
        let Some(source) = all.iter().find(|d| d.is_virtual() && d.name == c.name) else {
            continue;
        };
        let mut choice = outputs.clone();
        if !c.output.is_empty() {
            choice.wanted.insert(0, c.output.clone());
        }
        let Some(output) = device::pick(all, &choice) else { continue };
        let source = (i, source.id.clone());
        match found.iter_mut().find(|s| s.output.id == output.id) {
            Some(s) => s.sources.push(source),
            None => found.push(Setup {
                output: output.clone(),
                sources: vec![source],
            }),
        }
    }
    found
}

pub(crate) fn format(channels: u16) -> WAVEFORMATEXTENSIBLE {
    let mut f = WAVEFORMATEXTENSIBLE {
        Format: WAVEFORMATEX {
            wFormatTag: 0xFFFE,
            nChannels: channels,
            nSamplesPerSec: RATE,
            nAvgBytesPerSec: RATE * channels as u32 * 4,
            nBlockAlign: channels * 4,
            wBitsPerSample: 32,
            cbSize: 22,
        },
        dwChannelMask: if channels == 8 { 0x63F } else { 3 },
        SubFormat: GUID::from_u128(0x00000003_0000_0010_8000_00aa00389b71), // float
        ..Default::default()
    };
    f.Samples.wValidBitsPerSample = 32;
    f
}

pub(crate) fn client(id: &str) -> Result<IAudioClient> {
    // SAFETY: plain COM activation.
    unsafe { device::open(id)?.Activate(CLSCTX_ALL, None) }
}

/// A shared stream with the shortest period the device offers. Returns its channel count.
pub(crate) fn quick(client: &IAudioClient, flags: u32, usable: impl Fn(&WAVEFORMATEX) -> bool) -> Result<Option<usize>> {
    let c: IAudioClient3 = client.cast()?;
    // SAFETY: `f` is a format allocated by the call, freed once and not used after that.
    unsafe {
        let f = c.GetMixFormat()?;
        let channels = (*f).nChannels as usize;
        let result = if usable(&*f) {
            let (mut usual, mut unit, mut least, mut most) = (0, 0, 0, 0);
            c.GetSharedModeEnginePeriod(f, &mut usual, &mut unit, &mut least, &mut most)
                .and_then(|()| c.InitializeSharedAudioStream(flags, least, f, None))
                .map(|()| Some(channels))
        } else {
            Ok(None)
        };
        CoTaskMemFree(Some(f.cast()));
        result
    }
}

/// Loopback of one virtual channel.
struct Input {
    index: usize,
    capture: IAudioClient,
    packets: IAudioCaptureClient,
    /// Silence played into the channel, so that packets keep coming while no app plays anything
    pace: IAudioClient,
    silence: IAudioRenderClient,
    size: u32,
    source: Source,
}

impl Input {
    fn new(index: usize, id: &str, channel: &Channel) -> Result<Self> {
        let capture = client(id)?;
        let f = format(CHANNELS as u16);
        let mut pace = client(id)?;
        // SAFETY: formats and clients live through the calls, each client is initialised once.
        unsafe {
            capture.Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                CONVERT | AUDCLNT_STREAMFLAGS_LOOPBACK,
                1_000_000,
                0,
                &f.Format,
                None,
            )?;
            if !matches!(quick(&pace, 0, |_| true), Ok(Some(_))) {
                pace = client(id)?;
                pace.Initialize(AUDCLNT_SHAREMODE_SHARED, CONVERT, 0, 0, &f.Format, None)?;
            }
            Ok(Self {
                index,
                packets: capture.GetService()?,
                capture,
                silence: pace.GetService()?,
                size: pace.GetBufferSize()?,
                pace,
                source: Source::new(&channel.plan, channel.own_volume),
            })
        }
    }

    fn start(&self) -> Result<()> {
        self.keep_pace()?;
        // SAFETY: both clients are initialised.
        unsafe {
            self.pace.Start()?;
            self.capture.Start()
        }
    }

    fn keep_pace(&self) -> Result<()> {
        // SAFETY: the buffer is released untouched and marked as silence.
        unsafe {
            let free = self.size - self.pace.GetCurrentPadding()?;
            if free > 0 {
                self.silence.GetBuffer(free)?;
                self.silence.ReleaseBuffer(free, AUDCLNT_BUFFERFLAGS_SILENT.0 as u32)?;
            }
        }
        Ok(())
    }

    /// Takes in every packet that has arrived.
    fn read(&mut self, peak: &[AtomicU32; 2]) -> Result<()> {
        static QUIET: [[f32; CHANNELS]; PACKET] = [[0.0; CHANNELS]; PACKET];
        // SAFETY: the packet has `frames` frames in the format asked for in `new`, and is not used after its release.
        unsafe {
            while self.packets.GetNextPacketSize()? > 0 {
                let (mut data, mut frames, mut flags) = (std::ptr::null_mut(), 0, 0);
                self.packets.GetBuffer(&mut data, &mut frames, &mut flags, None, None)?;
                let mut left = frames as usize;
                let x = if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 || data.is_null() {
                    None
                } else {
                    // One broken sample from a program would stay in the filters for good.
                    Some(std::slice::from_raw_parts(data as *const [f32; CHANNELS], left)).filter(|x| sane(x))
                };
                if let Some(x) = x {
                    note(peak, x);
                    self.source.push(x);
                } else {
                    while left > 0 {
                        let n = left.min(PACKET);
                        self.source.push(&QUIET[..n]);
                        left -= n;
                    }
                }
                self.packets.ReleaseBuffer(frames)?;
            }
        }
        Ok(())
    }
}

/// False for sound with numbers that no program means to play: not a number, infinite, or far too loud.
pub(crate) fn sane<const N: usize>(x: &[[f32; N]]) -> bool {
    x.iter().flatten().fold(true, |all, v| all & (v.abs() < 1000.0))
}

/// Keeps the loudest sample of each side, and returns the louder one. The order is the one of Windows: left and right in turn,
/// except for the centre and the bass, which count for both.
fn note<const N: usize>(peak: &[AtomicU32; 2], x: &[[f32; N]]) -> f32 {
    // Without the care of `max` for broken numbers, so that it becomes vector code
    let louder = |m: f32, v: f32| if v.abs() > m { v.abs() } else { m };
    let top = x.iter().fold([0f32; N], |m, v| std::array::from_fn(|i| louder(m[i], v[i])));
    let middle = top.iter().skip(2).take(2).fold(0f32, |m, v| m.max(*v));
    let sides = [0, 1].map(|side| top.iter().skip(side).step_by(2).fold(middle, |m, v| m.max(*v)));
    for (peak, own) in peak.iter().zip(sides) {
        peak.fetch_max(own.to_bits(), Relaxed);
    }
    sides[0].max(sides[1])
}

pub(crate) struct Event(pub HANDLE);

impl Drop for Event {
    fn drop(&mut self) {
        // SAFETY: owned by this value.
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

/// Real time priority for the current thread.
pub(crate) struct Priority(pub HANDLE);

impl Drop for Priority {
    fn drop(&mut self) {
        // SAFETY: the handle came from the matching call on this thread.
        unsafe {
            let _ = AvRevertMmThreadCharacteristics(self.0);
        }
    }
}

/// Windows may slow down programs without a window to save power. Not this thread.
fn full_speed() {
    let state = THREAD_POWER_THROTTLING_STATE {
        Version: THREAD_POWER_THROTTLING_CURRENT_VERSION,
        ControlMask: THREAD_POWER_THROTTLING_EXECUTION_SPEED,
        StateMask: 0,
    };
    // SAFETY: the state lives through the call and has the size given. Older Windows says no, which changes nothing.
    let _ = unsafe {
        SetThreadInformation(
            GetCurrentThread(),
            ThreadPowerThrottling,
            (&raw const state).cast(),
            size_of_val(&state) as u32,
        )
    };
}

/// One session, on its own thread. Ends without an error only when asked to.
fn run(shared: &Shared, setup: &Setup, stop: &AtomicBool, missing: &Mutex<Vec<(usize, String)>>) -> Result<()> {
    let _com = Com::new()?;
    let mut task = 0;
    // SAFETY: `task` lives through the call. Without the priority sound still works, just less safely.
    let priority = unsafe { AvSetMmThreadCharacteristicsW(w!("Pro Audio"), &mut task) }.ok().map(Priority);
    if let Some(p) = &priority {
        // SAFETY: the handle is open. Ahead of other sound programs, because all of them play through this thread.
        let _ = unsafe { AvSetMmThreadPriority(p.0, AVRT_PRIORITY_HIGH) };
    }
    full_speed();
    let mut seen = shared.version.load(Relaxed);
    let mut inputs = {
        let channels = lock(&shared.channels);
        let (mut inputs, mut failed) = (vec![], None);
        for (i, id) in &setup.sources {
            match Input::new(*i, id, &channels[*i]) {
                Ok(input) => inputs.push(input),
                // A program may keep one channel to itself. That is no reason to silence the others.
                Err(e) => {
                    log!("sound: cannot open {}: {e}", channels[*i].name);
                    lock(missing).push((*i, id.clone()));
                    failed = Some(e);
                }
            }
        }
        match failed {
            Some(e) if inputs.is_empty() => return Err(e),
            _ => inputs,
        }
    };

    let mut out = client(&setup.output.id)?;
    let fits = |f: &WAVEFORMATEX| f.nSamplesPerSec == RATE && f.wBitsPerSample == 32 && f.nChannels >= 2;
    let width = match quick(&out, AUDCLNT_STREAMFLAGS_EVENTCALLBACK, fits) {
        Ok(Some(n)) => n,
        _ => {
            // Another sample rate, or a driver without short periods: let Windows convert.
            out = client(&setup.output.id)?;
            let flags = CONVERT | AUDCLNT_STREAMFLAGS_EVENTCALLBACK;
            // SAFETY: the format lives through the call.
            unsafe { out.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 0, 0, &format(2).Format, None)? };
            2
        }
    };
    // SAFETY: the event outlives the client's use of it, because `out` is stopped before both go.
    let (event, speaker, size) = unsafe {
        let event = Event(CreateEventW(None, false, false, None)?);
        out.SetEventHandle(event.0)?;
        (event, out.GetService::<IAudioRenderClient>()?, out.GetBufferSize()?)
    };
    let mut lead = LEAD.min(size as usize);
    let mut mix = vec![[0f32; 2]; size as usize];
    let mut limiter = Limiter::default();
    let mut gain = f32::from_bits(shared.master.load(Relaxed));
    for i in &inputs {
        i.start()?;
    }
    // SAFETY: the buffer is released untouched and marked as silence.
    unsafe {
        speaker.GetBuffer(lead as u32)?;
        speaker.ReleaseBuffer(lead as u32, AUDCLNT_BUFFERFLAGS_SILENT.0 as u32)?;
        out.Start()?;
    }
    let result = (|| {
        let (mut underruns, mut cuts, mut rounds, mut last) = (0, 0, 0u32, 0f32);
        while !stop.load(Relaxed) {
            // SAFETY: the event is open.
            if unsafe { WaitForSingleObject(event.0, 500) } != WAIT_OBJECT_0 {
                return Err(AUDCLNT_E_DEVICE_INVALIDATED.into());
            }
            let woke = Instant::now();
            let mut waited = Duration::ZERO;
            let version = shared.version.load(Relaxed);
            if version != seen {
                // Not worth waiting for: the next round comes in some milliseconds.
                if let Ok(channels) = shared.channels.try_lock() {
                    seen = version;
                    for i in &mut inputs {
                        i.source.set(&channels[i.index].plan);
                        i.source.own_volume = channels[i.index].own_volume;
                    }
                }
            }
            for i in &inputs {
                i.keep_pace()?;
            }
            // The device had nothing left to play: this thread came too late. A little more in the queue helps from now on.
            // SAFETY: the client is running.
            let late = rounds > LOOSE && unsafe { out.GetCurrentPadding()? } == 0;
            rounds = rounds.saturating_add(1);
            if late {
                lead = (lead + LEAD / 4).min(size as usize);
            }
            let free = loop {
                for i in &mut inputs {
                    i.read(&shared.peaks[i.index])?;
                }
                // SAFETY: the client is running.
                let queued = unsafe { out.GetCurrentPadding()? } as usize;
                let free = lead.saturating_sub(queued);
                // A packet and our wake can land at the same moment, so a packet is sometimes just late.
                if queued <= SPARE || !inputs.iter().any(|i| i.source.short(free)) {
                    break free;
                }
                let nap = Instant::now();
                std::thread::sleep(Duration::from_micros(300));
                waited += nap.elapsed();
            };
            if free == 0 {
                continue;
            }
            let mix = &mut mix[..free];
            mix.fill([0.0; 2]);
            for i in &mut inputs {
                i.source.set_slider(f32::from_bits(shared.sliders[i.index].load(Relaxed)));
                i.source.mix(mix);
            }
            let master = f32::from_bits(shared.master.load(Relaxed));
            for m in mix.iter_mut() {
                gain += (master - gain) * 0.004; // about 5 ms
                *m = m.map(|x| x * gain);
            }
            limiter.process(mix);
            let missed = late && last > 0.0;
            last = note(&shared.peak, mix);
            // SAFETY: the buffer has `free` frames of `width` floats and is not used after its release.
            unsafe {
                let b = speaker.GetBuffer(free as u32)?;
                for (o, m) in std::slice::from_raw_parts_mut(b as *mut f32, free * width)
                    .chunks_exact_mut(width)
                    .zip(&*mix)
                {
                    o.fill(0.0);
                    o[..2].copy_from_slice(m);
                }
                speaker.ReleaseBuffer(free as u32, 0)?;
            }
            let sum = |f: fn(&Source) -> u32| inputs.iter().map(|i| f(&i.source)).sum::<u32>();
            let (u, c) = (sum(|s| s.underruns), sum(|s| s.cuts));
            shared.underruns.fetch_add((missed || u > underruns) as u32, Relaxed);
            shared.cuts.fetch_add(c - cuts, Relaxed);
            (underruns, cuts) = (u, c);
            shared.busiest.fetch_max((woke.elapsed() - waited).as_micros() as u32, Relaxed);
        }
        Ok(())
    })();
    // SAFETY: stopping is allowed in any state.
    unsafe {
        let _ = out.Stop();
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn broken_samples() {
        let with = |v: f32| sane(&[[0.0, 0.5], [v, -1.5]]);
        assert!(with(0.0) && with(-9.0));
        assert!(!with(f32::NAN) && !with(f32::INFINITY) && !with(f32::NEG_INFINITY) && !with(1e30));
    }

    #[test]
    fn each_side_has_its_own_level() {
        let heard = |x: &[[f32; CHANNELS]]| {
            let peak = <[AtomicU32; 2]>::default();
            note(&peak, x);
            peak.map(|p| f32::from_bits(p.into_inner()))
        };
        let from = |speaker: usize, v: f32| {
            let mut frame = [0.0; CHANNELS];
            frame[speaker] = v;
            frame
        };
        assert_eq!(heard(&[from(0, 0.5), from(0, -0.7), from(1, 0.2)]), [0.7, 0.2]);
        assert_eq!(heard(&[from(2, 0.4), from(6, 0.6)]), [0.6, 0.4]);
        assert_eq!(heard(&[from(7, -0.3)]), [0.0, 0.3]);
    }

    fn devices() -> Vec<Device> {
        let d = |id: &str, name: &str, adapter: &str| Device {
            id: id.into(),
            name: name.into(),
            adapter: adapter.into(),
        };
        let v = "SteelSeries Sonar Virtual Audio Device";
        vec![
            d("a", "Speakers", "Realtek"),
            d("b", "Headset", "USB"),
            d("g", "Gaming", v),
            d("c", "Chat", v),
        ]
    }

    /// Device and channels of every session
    fn plan(channels: [(&str, &str); 2], wanted: &str, strict: bool) -> Vec<(String, Vec<usize>)> {
        let channels = channels.map(|(name, output)| Channel {
            name: name.into(),
            output: output.into(),
            ..Channel::default()
        });
        let choice = Choice {
            wanted: vec![wanted.into()],
            strict,
            ..Choice::default()
        };
        setups(&devices(), &channels, &choice)
            .into_iter()
            .map(|s| (s.output.id, s.sources.iter().map(|s| s.0).collect()))
            .collect()
    }

    /// Sonar's Media channel runs at 96 kHz with eight speakers, so it stands in for such a device. Only silence goes there.
    #[test]
    #[ignore = "needs Sonar on this machine"]
    fn a_device_at_96_khz_gets_a_steady_stream() {
        let _com = Com::new().unwrap();
        let all = device::list().unwrap();
        let find = |n: &str| all.iter().find(|d| d.is_virtual() && d.name.ends_with(n)).unwrap().clone();
        let setup = Setup {
            output: find("Media"),
            sources: vec![(0, find("Chat").id)],
        };
        assert_eq!(device::format(&setup.output.id).unwrap(), (96_000, 8));
        let shared = Arc::new(Shared {
            channels: Mutex::new(vec![Channel::default()]),
            peaks: vec![Default::default()],
            sliders: vec![AtomicU32::new(0)],
            ..Shared::default() // the master is at zero
        });
        let session = Session::start(&shared, setup);
        std::thread::sleep(Duration::from_secs(20));
        assert!(!session.thread.is_finished());
        assert_eq!(session.end(), None);
        assert_eq!((shared.underruns.load(Relaxed), shared.cuts.load(Relaxed)), (0, 0));
        assert!(shared.busiest.load(Relaxed) > 0, "nothing was played");
    }

    #[test]
    fn channels_share_a_session_when_they_share_a_device() {
        let id = |s: &str| s.to_string();
        assert_eq!(plan([("Gaming", ""), ("Chat", "")], "b", false), [(id("b"), vec![0, 1])]);
        // Naming the same device is no reason for a second session.
        assert_eq!(plan([("Gaming", "b"), ("Chat", "")], "b", false), [(id("b"), vec![0, 1])]);
        assert_eq!(
            plan([("Gaming", "a"), ("Chat", "")], "b", false),
            [(id("a"), vec![0]), (id("b"), vec![1])]
        );
        // Its own device is gone, so it goes where the others are, unless that is not wanted.
        assert_eq!(plan([("Gaming", "gone"), ("Chat", "")], "b", false), [(id("b"), vec![0, 1])]);
        assert_eq!(plan([("Gaming", "gone"), ("Chat", "")], "b", true), [(id("b"), vec![1])]);
        // A virtual channel is never played into.
        assert_eq!(plan([("Gaming", "c"), ("Chat", "g")], "b", false), [(id("b"), vec![0, 1])]);
    }
}
