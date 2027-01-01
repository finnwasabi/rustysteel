//! Reads what apps play into the virtual channels, processes it, and plays the mix on real devices.
//!
//! There is one session for each device in use, with a thread of its own that follows the clock of that device. A channel
//! plays on one device, so nothing has to pass between two clocks, and with a single device there is a single session.
use crate::{
    device::{self, Choice, Com, Device, Programs, Slider},
    mix::{Source, LEAD, PACKET, SPARE},
};
use rustysteel_common::{log, named};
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
            AudioCategory_Other, AudioClientProperties, IAudioCaptureClient, IAudioClient, IAudioClient2, IAudioClient3, IAudioRenderClient,
            AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR, AUDCLNT_E_DEVICE_INVALIDATED, AUDCLNT_SHAREMODE_EXCLUSIVE,
            AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM, AUDCLNT_STREAMFLAGS_EVENTCALLBACK, AUDCLNT_STREAMFLAGS_LOOPBACK,
            AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, AUDCLNT_STREAMOPTIONS_RAW, WAVEFORMATEX, WAVEFORMATEXTENSIBLE,
        },
        System::{
            Com::{CoTaskMemFree, CLSCTX_ALL},
            Performance::{QueryPerformanceCounter, QueryPerformanceFrequency},
            Threading::{
                AvRevertMmThreadCharacteristics, AvSetMmThreadCharacteristicsW, AvSetMmThreadPriority, CreateEventW, CreateWaitableTimerExW,
                GetCurrentThread, SetThreadInformation, SetWaitableTimer, ThreadPowerThrottling, WaitForMultipleObjects, WaitForSingleObject,
                AVRT_PRIORITY_HIGH, CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, THREAD_POWER_THROTTLING_CURRENT_VERSION,
                THREAD_POWER_THROTTLING_EXECUTION_SPEED, THREAD_POWER_THROTTLING_STATE, TIMER_ALL_ACCESS,
            },
        },
    },
};

pub(crate) const RATE: u32 = 48_000;
/// How often to look whether there is something to do. That alone costs nothing.
const LOOK: Duration = Duration::from_millis(500);
/// How often to go through everything although nothing seems to have changed
const ROUND: Duration = Duration::from_secs(2);
/// Rounds after the start in which a device still finds its pace, about a second
const LOOSE: u32 = 100;
/// Silence before a channel may rest, and the device with the last of them. Windows never sleeps while a stream runs, and headsets stay awake too.
const REST: Duration = Duration::from_secs(30);
/// How often to look around while nothing plays anywhere
const NAP: u32 = 100;
const SLOWEST: Duration = Duration::from_secs(10);
pub(crate) const CONVERT: u32 = AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;

/// One virtual channel: the name of its endpoint, and what to do with its sound.
#[derive(Clone, Default)]
pub struct Channel {
    pub name: String,
    pub plan: Plan,
    /// Device id. Empty means the same as everything else.
    pub output: String,
    /// The slider of the endpoint is ours, because Sonar's effect is off. It is made to sound as it does in Sonar.
    pub own_volume: bool,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Stats {
    /// The active session on the preferred output, or the first active session if that output is not in use.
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
    /// There is something in the two for the supervisor.
    asked: AtomicBool,
    playing: Mutex<Stats>,
    underruns: AtomicU32,
    cuts: AtomicU32,
    busiest: AtomicU32,
    /// Left and right, f32 bits. Positive floats sort like integers, so `fetch_max` works on them.
    peaks: Vec<[AtomicU32; 2]>,
    peak: [AtomicU32; 2],
    /// Volume of each virtual channel, f32 bits: what Windows did in dB, and the linear gain on top
    sliders: Vec<[AtomicU32; 2]>,
    /// Linear gain of everything, f32 bits
    master: AtomicU32,
    /// Playback endpoint limit. Only the supervisor touches this, never the render thread.
    ceiling: Mutex<Option<f32>>,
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
            sliders: channels.iter().map(|_| [AtomicU32::new(0), AtomicU32::new(1f32.to_bits())]).collect(),
            master: AtomicU32::new(master.to_bits()),
            channels: Mutex::new(channels),
            outputs: Mutex::new(outputs),
            ..Shared::default()
        });
        let s = shared.clone();
        Self {
            shared,
            supervisor: Some(named("sound", move || supervise(&s))),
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
        let route = |c: &[Channel]| c.iter().map(|c| (c.output.clone(), c.own_volume)).collect::<Vec<_>>();
        // One lock at a time, here and in `supervise`, so that the two can never wait for each other.
        let before = std::mem::replace(&mut *lock(&self.shared.outputs), outputs.clone());
        let mut now = lock(&self.shared.channels);
        let moved = route(&now) != route(&channels) || before != outputs;
        *now = channels;
        drop(now);
        self.shared.version.fetch_add(1, Relaxed);
        if let (true, Some(t)) = (moved, &self.supervisor) {
            self.shared.asked.store(true, Relaxed);
            t.thread().unpark();
        }
    }

    /// Linear gain of everything
    pub fn set_master(&self, gain: f32) {
        self.shared.master.store(gain.to_bits(), Relaxed);
    }

    pub fn set_ceiling(&self, ceiling: f32) {
        *lock(&self.shared.ceiling) = Some(ceiling.clamp(0.0, 1.0));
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
    /// Frames that it keeps queued, 0 before the start, and what the log says about it
    queue: Arc<AtomicU32>,
    logged: u32,
}

impl Session {
    fn start(shared: &Arc<Shared>, setup: Setup) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let missing = Arc::new(Mutex::new(vec![]));
        let (s, now, end, out) = (shared.clone(), setup.clone(), stop.clone(), missing.clone());
        let queue = Arc::new(AtomicU32::new(0));
        let q = queue.clone();
        Self {
            setup,
            missing,
            again: Instant::now() + SLOWEST,
            stop,
            thread: named("sound output", move || run(&s, &now, &end, &out, &q)),
            born: Instant::now(),
            queue,
            logged: LEAD as u32,
        }
    }

    /// Writes down when the queue has changed. Not on the audio thread, which cannot wait for the disk.
    fn note(&mut self) {
        let now = self.queue.load(Relaxed);
        if now != 0 && now != self.logged {
            let ms = |frames: u32| frames as f32 * 1000.0 / RATE as f32;
            log!(
                "sound: {} has {} ms queued now, before {}",
                self.setup.output.name,
                ms(now),
                ms(self.logged)
            );
            self.logged = now;
        }
    }

    /// True once a channel that was missing can be opened again, for example after a program let go of it.
    fn incomplete(&mut self, channels: &[Channel]) -> bool {
        if Instant::now() < self.again {
            return false;
        }
        self.again = Instant::now() + SLOWEST;
        let Ok(event) = Event::new() else { return false };
        lock(&self.missing)
            .iter()
            .any(|(i, id)| Input::new(*i, id, &channels[*i], &event).is_ok())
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

/// When to ask Windows about a channel. The volume tells when it changes. The pace of the mixer does not, but only a program
/// that has just come can change it.
#[derive(Default)]
struct Pulse {
    volume: Option<Instant>,
    pace: Option<Instant>,
    came: Option<Instant>,
}

impl Pulse {
    const VOLUME: Duration = Duration::from_secs(5);
    const PACE: Duration = Duration::from_secs(2);

    /// Whether to read the volume, and the pace. Never the volume alone: when it got stuck in the meantime, the new one would
    /// pass for the one that stays, see `Stuck`.
    fn due(&mut self, turned: bool, came: bool, now: Instant) -> (bool, bool) {
        if came {
            self.came = Some(now);
        }
        let over = |since: Option<Instant>, limit| since.is_none_or(|t| now - t >= limit);
        let volume = turned || over(self.volume, Self::VOLUME);
        // A program that has come may still be about to begin.
        let pace = volume || over(self.pace, Self::PACE) || !over(self.came, Self::PACE);
        if volume {
            self.volume = Some(now);
        }
        if pace {
            self.pace = Some(now);
        }
        (volume, pace)
    }
}

/// The slider of one channel
struct End {
    index: usize,
    id: String,
    slider: Slider,
    /// Those who play there. Without them the pace is looked at more often.
    programs: Option<Programs>,
    pulse: Pulse,
    /// Position, volume in dB, and pace, as they were last read
    seen: Option<(f32, f32, u32)>,
}

impl End {
    fn new(index: usize, id: &str) -> Result<Self> {
        let programs = Programs::watched(id).and_then(|mut p| p.list().map(|_| p));
        Ok(Self {
            index,
            id: id.into(),
            slider: Slider::new(id)?,
            programs: programs.ok(),
            pulse: Pulse::default(),
            seen: None,
        })
    }

    fn look(&mut self, now: Instant, ceiling: &Mutex<Option<f32>>) -> Option<(f32, f32, u32)> {
        let mut came = true;
        if let Some(p) = &mut self.programs {
            came = p.rung();
            if came {
                let _ = p.list(); // new ones get the bell
            }
            came |= !p.wakes();
        }
        if self.seen.is_none() {
            self.pulse = Pulse::default();
        }
        let (volume, pace) = self.pulse.due(self.slider.turned(), came, now);
        let before = self.seen.take();
        let (at, live) = match before {
            Some((at, live, _)) if !volume => (at, live),
            _ => self.slider.volume_under(lock(ceiling).unwrap_or(1.0)).ok()?,
        };
        let round = match before {
            Some((.., round)) if !pace => round,
            _ => self.slider.round().ok()?,
        };
        self.seen = Some((at, live, round));
        self.seen
    }
}

/// Decides what to play on, and starts a new session whenever that changes or the old one failed.
fn supervise(shared: &Arc<Shared>) {
    let _com = match Com::new() {
        Ok(c) => c,
        Err(e) => return log!("sound: {e}"),
    };
    let mut sessions: Vec<Session> = vec![];
    let mut waits: Vec<Wait> = vec![];
    let Some(mut watch) = device::Watch::patient(|| shared.stop.load(Relaxed)) else {
        return;
    };
    let mut all = vec![];
    let mut channels = vec![];
    let (mut wanted, mut main) = (vec![], None);
    let mut published_main = None;
    let mut last: Option<Instant> = None;
    let mut ends: Vec<End> = vec![];
    let mut stuck: Vec<(String, Stuck)> = vec![];
    let mut said = String::new();
    let mut say = |s: String| {
        if s != said {
            log!("sound: {s}");
            said = s;
        }
    };
    while !shared.stop.load(Relaxed) {
        sessions.iter_mut().for_each(Session::note);
        let now = Instant::now();
        let whole = shared.asked.swap(false, Relaxed)
            || watch.rung()
            || last.is_none_or(|t| now - t >= ROUND || waits.iter().any(|w| w.until > t && w.until <= now))
            || sessions.iter().any(|s| s.thread.is_finished());
        if whole {
            last = Some(now);
            let outputs = lock(&shared.outputs).clone();
            channels = lock(&shared.channels).clone();
            let changed = watch.changed();
            if changed {
                match device::list() {
                    Ok(a) => all = a,
                    Err(e) => {
                        say(format!("cannot list devices: {e}"));
                        watch.doubt();
                        last = None;
                        std::thread::park_timeout(LOOK);
                        continue;
                    }
                }
            }
            (wanted, main) = (setups(&all, &channels, &outputs), device::pick(&all, &outputs).map(|d| d.id.clone()));
            // Also when only our own choice of devices changed: a channel without its slider plays at full volume.
            let sources = || wanted.iter().flat_map(|w| &w.sources);
            if changed || !sources().map(|(i, id)| (i, id)).eq(ends.iter().map(|e| (&e.index, &e.id))) {
                ends = sources().filter_map(|(i, id)| End::new(*i, id).ok()).collect();
            }
        }
        for end in &mut ends {
            let (i, id) = (end.index, end.id.clone());
            if !stuck.iter().any(|(d, _)| *d == id) {
                end.seen = None; // to begin with what is true now
            }
            let Some((at, live, round)) = end.look(now, &shared.ceiling) else {
                continue;
            };
            let n = stuck.iter().position(|(d, _)| *d == id).unwrap_or_else(|| {
                stuck.push((id.clone(), Stuck::new(round, live)));
                stuck.len() - 1
            });
            if stuck[n].1.look(round, live) {
                log!(
                    "sound: another program changed the pace of {}, its volume is made here now",
                    channels[i].name
                );
            }
            let done = stuck[n].1.at.unwrap_or(live);
            let gain = if channels[i].own_volume { missing_gain(at, done) } else { 1.0 };
            for (to, v) in shared.sliders[i].iter().zip([done, gain]) {
                to.store(v.to_bits(), Relaxed);
            }
        }
        if !whole {
            std::thread::park_timeout(LOOK);
            continue;
        }
        let before = sessions.len();
        let (keep, gone) = sessions.into_iter().partition(|s| !s.thread.is_finished() && wanted.contains(&s.setup));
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
            // With nobody on a channel Windows sets up its mixer anew, and the volume works again.
            stuck.retain(|(id, _)| w.sources.iter().all(|(_, s)| s != id) || device::sessions(id).is_ok_and(|s| s.iter().any(|s| s.1)));
            sessions.push(Session::start(shared, w.clone()));
            changed = true;
        }
        publish_routes(&shared.playing, sessions.iter().map(|s| &s.setup), &main, &mut published_main, changed);
        std::thread::park_timeout(LOOK);
    }
    sessions.iter().for_each(|s| s.stop.store(true, Relaxed));
    for s in sessions {
        s.end();
    }
}

/// Every channel can have its own output: switching the preferred one may leave all sessions intact. Publish the actual
/// primary in that case, without touching the routes or restarting sessions, and only with existing supervisor updates.
fn publish_routes<'a>(
    playing: &Mutex<Stats>,
    setups: impl Iterator<Item = &'a Setup> + Clone,
    main: &Option<String>,
    published_main: &mut Option<String>,
    changed: bool,
) {
    if !changed && *published_main == *main {
        return;
    }
    // The primary must be one of the actual sessions even if the preferred device is unavailable or not playing.
    let primary = setups
        .clone()
        .find(|s| Some(s.output.id.as_str()) == main.as_deref())
        .or_else(|| setups.clone().next())
        .map(|s| s.output.id.as_str());
    let mut stats = lock(playing);
    if changed {
        *stats = Stats {
            output: primary.map(str::to_owned),
            outputs: setups
                .flat_map(|s| s.sources.iter().map(move |(i, _)| (*i, s.output.id.clone())))
                .collect(),
            ..Stats::default()
        };
    } else if stats.output.as_deref() != primary {
        stats.output = primary.map(str::to_owned);
    }
    published_main.clone_from(main);
}

/// Windows stops changing the volume of a virtual channel once the pace of its mixer has changed while something played there.
/// From then on the volume of that moment stays, until nothing uses the channel any more.
struct Stuck {
    round: u32,
    live: f32,
    /// The volume in dB that stays
    at: Option<f32>,
}

impl Stuck {
    fn new(round: u32, live: f32) -> Self {
        Self { round, live, at: None }
    }

    /// True when it got stuck just now. `live` is where the slider is.
    fn look(&mut self, round: u32, live: f32) -> bool {
        let changed = round != self.round;
        if changed {
            self.at = Some(self.live);
        }
        (self.round, self.live) = (round, live);
        changed
    }
}

/// What is missing after Windows made `done` dB out of the slider at `at`. For Sonar half the way is half the signal.
pub(crate) fn missing_gain(at: f32, done: f32) -> f32 {
    if at <= 0.0 {
        return 0.0;
    }
    at * 10f32.powf(-done.max(-60.0) / 20.0)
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
        let Some(source) = all.iter().find(|d| d.part().is_some() && d.name == c.name) else {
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

/// A client that `start` has initialised, which may take two calls. With `raw` it goes past the effects that came with the
/// device, if it can: they would work on top of ours, and those of some headsets take more than 40 ms. Not for a virtual
/// device, whose effect may be what makes its slider work.
pub(crate) fn started<T>(id: &str, raw: bool, start: impl Fn(&IAudioClient) -> Result<T>) -> Result<(IAudioClient, T)> {
    let c = client(id)?;
    if !raw {
        let done = start(&c)?;
        return Ok((c, done));
    }
    let past = AudioClientProperties {
        cbSize: size_of::<AudioClientProperties>() as u32,
        eCategory: AudioCategory_Other,
        Options: AUDCLNT_STREAMOPTIONS_RAW,
        ..Default::default()
    };
    // SAFETY: the properties live through the call and have the size given.
    let asked = c.cast::<IAudioClient2>().and_then(|c| unsafe { c.SetClientProperties(&past) });
    if let Ok(done) = asked.and_then(|()| start(&c)) {
        return Ok((c, done));
    }
    let c = client(id)?;
    let done = start(&c)?;
    Ok((c, done))
}

/// The quick path reads and writes native f32 frames. A 32-bit PCM container is not float.
fn float_mix(f: &WAVEFORMATEX, extension: Option<WAVEFORMATEXTENSIBLE>) -> bool {
    f.nChannels > 0
        && f.nSamplesPerSec == RATE
        && f.wBitsPerSample == 32
        && u32::from(f.nBlockAlign) == u32::from(f.nChannels) * 4
        && (f.wFormatTag == 3
            || (f.wFormatTag == 0xFFFE
                && f.cbSize >= 22
                && extension.is_some_and(|e| {
                    let sub = e.SubFormat;
                    sub == GUID::from_u128(0x00000003_0000_0010_8000_00aa00389b71)
                // SAFETY: this union contains the valid bits in a float WAVEFORMATEXTENSIBLE.
                && unsafe { e.Samples.wValidBitsPerSample } == 32
                })))
}

#[test]
fn quick_mic_requires_native_float_frames() {
    let mut f = format(2);
    let mut header = f.Format;
    assert!(float_mix(&header, Some(f)));
    f.SubFormat = GUID::from_u128(0x00000001_0000_0010_8000_00aa00389b71);
    assert!(!float_mix(&header, Some(f)));
    assert!(!float_mix(&header, None));
    header.wFormatTag = 3;
    header.cbSize = 0;
    assert!(float_mix(&header, None));
    header.wFormatTag = 1;
    assert!(!float_mix(&header, None));
    header.wFormatTag = 3;
    header.nBlockAlign = 4;
    assert!(!float_mix(&header, None));
    header.nChannels = 0;
    header.nBlockAlign = 0;
    assert!(!float_mix(&header, None));
}
/// A shared stream with the shortest period the device offers. Returns its channel count. Only for a device that nobody else
/// uses: see `Stuck` for what it does to the others.
pub(crate) fn quick(client: &IAudioClient, flags: u32, usable: impl Fn(&WAVEFORMATEX) -> bool) -> Result<Option<usize>> {
    let c: IAudioClient3 = client.cast()?;
    // SAFETY: `f` is a format allocated by the call, freed once and not used after that.
    unsafe {
        let f = c.GetMixFormat()?;
        let channels = (*f).nChannels as usize;
        let result = if float_mix(
            &*f,
            if (*f).wFormatTag == 0xFFFE && (*f).cbSize >= 22 {
                Some(std::ptr::read_unaligned(f.cast::<WAVEFORMATEXTENSIBLE>()))
            } else {
                None
            },
        ) && usable(&*f)
        {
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

/// A stream that has the device to itself, past the mixer of Windows, with 24 bits and two channels. Only for a device that
/// no app plays on: nobody else is heard there. Returns the frames that it takes each time.
pub(crate) fn alone(id: &str, period: Duration) -> Result<(IAudioClient, usize)> {
    let mut f = format(2);
    f.Format.wBitsPerSample = 24;
    f.Format.nBlockAlign = 6;
    f.Format.nAvgBytesPerSec = RATE * 6;
    f.Samples.wValidBitsPerSample = 24;
    f.SubFormat = GUID::from_u128(0x00000001_0000_0010_8000_00aa00389b71); // whole numbers
    let time = period.as_nanos() as i64 / 100;
    let c = client(id)?;
    // SAFETY: the format lives through the call, and the client is new.
    unsafe {
        c.Initialize(
            AUDCLNT_SHAREMODE_EXCLUSIVE,
            AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
            time,
            time,
            &f.Format,
            None,
        )?;
        let size = c.GetBufferSize()? as usize;
        Ok((c, size))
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
    /// Something other than silence came in since this was last set to false.
    loud: bool,
    /// When that was last so
    since: Instant,
    /// Silent for so long that its mixer may stop
    resting: bool,
    /// When the newest packet came, in units of 100 ns, 0 if unknown
    newest: u64,
}

impl Input {
    /// `arrival` is set for every packet.
    fn new(index: usize, id: &str, channel: &Channel, arrival: &Event) -> Result<Self> {
        let capture = client(id)?;
        let f = format(CHANNELS as u16);
        let pace = client(id)?;
        // SAFETY: formats and clients live through the calls, each client is initialised once.
        unsafe {
            capture.Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                CONVERT | AUDCLNT_STREAMFLAGS_LOOPBACK | AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
                1_000_000,
                0,
                &f.Format,
                None,
            )?;
            capture.SetEventHandle(arrival.0)?;
            // Never with a shorter period: that takes 6 ms longer on the way, and the volume gets stuck, see `Stuck`.
            pace.Initialize(AUDCLNT_SHAREMODE_SHARED, CONVERT, 0, 0, &f.Format, None)?;
            Ok(Self {
                index,
                packets: capture.GetService()?,
                capture,
                silence: pace.GetService()?,
                size: pace.GetBufferSize()?,
                pace,
                source: Source::new(&channel.plan),
                loud: false,
                since: Instant::now(),
                resting: false,
                newest: 0,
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

    /// Takes in every packet that has arrived. The first sound ends a rest, and the silence before it is left out.
    fn read(&mut self, peak: &[AtomicU32; 2]) -> Result<()> {
        self.take(peak)?;
        if self.resting && self.loud {
            self.resting = false;
            self.keep_pace()?;
            // SAFETY: the client is initialised.
            unsafe { self.pace.Start()? };
        }
        Ok(())
    }

    /// Frames that could have been played since the newest packet came, 0 if unknown
    fn age(&self, now: u64) -> usize {
        if self.newest == 0 {
            return 0;
        }
        (now.saturating_sub(self.newest) * RATE as u64 / 10_000_000) as usize
    }

    /// Lets the channel rest when it is time for that.
    fn tire(&mut self, now: Instant) -> Result<()> {
        if std::mem::take(&mut self.loud) {
            self.since = now;
        } else if !self.resting && now - self.since > REST {
            // SAFETY: the client is initialised.
            unsafe { self.pace.Stop()? };
            self.source.rest();
            self.resting = true;
        }
        Ok(())
    }

    fn take(&mut self, peak: &[AtomicU32; 2]) -> Result<()> {
        static QUIET: [[f32; CHANNELS]; PACKET] = [[0.0; CHANNELS]; PACKET];
        // SAFETY: the packet has `frames` frames in the format asked for in `new`, and is not used after its release.
        unsafe {
            while self.packets.GetNextPacketSize()? > 0 {
                let (mut data, mut frames, mut flags) = (std::ptr::null_mut(), 0, 0);
                let mut at = 0u64;
                self.packets.GetBuffer(&mut data, &mut frames, &mut flags, None, Some(&mut at))?;
                self.newest = if flags & AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR.0 as u32 == 0 {
                    at
                } else {
                    0
                };
                let mut left = frames as usize;
                let x = if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 || data.is_null() {
                    None
                } else {
                    // One broken sample from a program would stay in the filters for good.
                    Some(std::slice::from_raw_parts(data as *const [f32; CHANNELS], left)).filter(|x| sane(x))
                };
                if let Some(x) = x {
                    self.loud |= note(peak, x) > 0.0;
                    if self.loud || !self.resting {
                        self.source.push(x);
                    }
                } else if self.loud || !self.resting {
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

/// The clock that packets are stamped with, in units of 100 ns
fn now() -> u64 {
    let (mut count, mut rate) = (0, 0);
    // SAFETY: both only write the number. They cannot fail since Windows XP.
    unsafe {
        let _ = QueryPerformanceCounter(&mut count);
        let _ = QueryPerformanceFrequency(&mut rate);
    }
    (count as u128 * 10_000_000 / rate.max(1) as u128) as u64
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

impl Event {
    fn new() -> Result<Self> {
        // SAFETY: plain call.
        unsafe { Ok(Self(CreateEventW(None, false, false, None)?)) }
    }
}

impl Drop for Event {
    fn drop(&mut self) {
        // SAFETY: owned by this value.
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

/// Waits for an event, but only for a moment. The limit of a usual wait is rounded up to the next tick of Windows, 15.6 ms.
struct Nap(HANDLE);

impl Nap {
    /// Windows makes about 1 ms of it, and the sound that is queued has to last that long, see `SPARE`.
    const LIMIT: Duration = Duration::from_micros(500);

    fn new() -> Result<Self> {
        // SAFETY: plain call.
        unsafe {
            Ok(Self(CreateWaitableTimerExW(
                None,
                None,
                CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
                TIMER_ALL_ACCESS.0,
            )?))
        }
    }

    fn until(&self, event: &Event) {
        // Negative means from now on.
        let due = -(Self::LIMIT.as_nanos() as i64 / 100);
        // SAFETY: both handles are open, and the time lives through the call.
        unsafe {
            if SetWaitableTimer(self.0, &due, 0, None, None, false).is_ok() {
                WaitForMultipleObjects(&[event.0, self.0], false, 100);
            } else {
                std::thread::sleep(Self::LIMIT);
            }
        }
    }
}

impl Drop for Nap {
    fn drop(&mut self) {
        // SAFETY: owned by this value.
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

/// When the device runs dry. It takes a period at each pass, which sets off the wake of the thread, and its padding only falls
/// then: it runs dry at the first pass that finds less than a period, not before. The period is how far the padding falls
/// between two looks, because Windows may change it while the stream runs, when another program asks for a shorter one. Then
/// the period that it tells is wrong. The smaller of the last two falls counts, in case the thread slept through a pass, unless
/// a fall came too quickly to hold two passes.
///
/// A wake may come long after its pass, so it only tells that the pass was not later. `low` is never later than the last pass:
/// passes come at least a period apart, and the last one came less than a period before the look. The wakes of the last
/// passes, each moved on by the periods since, are not earlier than it either, but the earliest of them is late only by the
/// shortest delay of those wakes. Until there are a few since the stream started, `low` counts.
struct Passes {
    level: usize,
    falls: [usize; 2],
    /// When the last pass came, or a little later: see above
    last: Option<Instant>,
    low: Option<Instant>,
    wakes: [Instant; Self::WAKES],
    known: usize,
    looked: Instant,
}

impl Passes {
    const WAKES: usize = 8;
    /// Wakes since the start before they count
    const FEW: usize = 3;
    /// For periods of 479 to 481 frames
    const MARGIN: Duration = Duration::from_micros(50);

    /// `period` is what Windows tells, until the padding has fallen once.
    fn new(period: usize, now: Instant) -> Self {
        Self {
            level: 0,
            falls: [period; 2],
            last: None,
            low: None,
            wakes: [now; Self::WAKES],
            known: 0,
            looked: now,
        }
    }

    /// For a stream that starts with `queued` frames: nothing is known of its passes yet.
    fn start(&mut self, queued: usize) {
        self.level = queued;
        (self.last, self.low, self.known) = (None, None, 0);
    }

    /// The padding at a look, at `now`. A pass since the last look came after that look, and it set off the wake, which may
    /// have come much later.
    fn saw(&mut self, queued: usize, woke: Instant, now: Instant) {
        if queued < self.level {
            let fall = self.level - queued;
            let before = self.period();
            // Two passes in it would take at least half of it in time.
            let one = now.saturating_duration_since(self.looked).as_secs_f64() * 2.0 * (RATE as f64) < fall as f64;
            self.falls = if one { [fall; 2] } else { [self.falls[1], fall] };
            let time = |frames: usize| Duration::from_secs_f64(frames as f64 / RATE as f64);
            // How long the passes took at least: one or more of the longest period, each as far apart as the shortest one,
            // less a little, for a device clock that is faster than the one of the PC.
            let most = self.falls[0].max(self.falls[1]);
            let step = time(((fall + most / 2) / most).max(1) * before.min(self.period())).mul_f64(0.999);
            // Unless the device ran dry: then less fell than the passes took.
            let earliest = match now.checked_sub(time(fall) + Self::MARGIN) {
                Some(t) if queued > 0 => t.max(self.looked),
                _ => self.looked,
            };
            let latest = if woke > self.looked { woke.min(now) } else { now };
            let low = self.low.map_or(earliest, |low| (low + step).max(earliest));
            for w in &mut self.wakes[..self.known] {
                *w += step;
            }
            self.wakes.rotate_right(1);
            self.wakes[0] = latest;
            self.known = (self.known + 1).min(Self::WAKES);
            let near = if self.known < Self::FEW {
                low
            } else {
                self.wakes[..self.known].iter().min().map_or(low, |w| low.max(*w))
            };
            (self.low, self.last) = (Some(low), Some(near.min(latest)));
        }
        self.level = queued;
        self.looked = now;
    }

    /// The padding after a write
    fn wrote(&mut self, queued: usize) {
        self.level = queued;
    }

    fn period(&self) -> usize {
        self.falls[0].min(self.falls[1]).max(1)
    }

    /// Frames of time, at most, until the device runs dry. Either of the last two falls may be the period.
    fn left(&self, queued: usize, now: Instant) -> usize {
        let after = |last: bool| {
            self.falls
                .map(|p| (queued / p.max(1) + last as usize) * p.max(1))
                .into_iter()
                .min()
                .unwrap_or(0)
        };
        // A pass may come at once.
        let Some(last) = self.last else { return after(false) };
        let gone = (now.saturating_duration_since(last).as_secs_f64() * RATE as f64) as usize;
        after(true).saturating_sub(gone)
    }

    /// No more waiting for a late packet: the device runs dry soon, or it has almost nothing left, whatever the time.
    fn time_up(&self, queued: usize, now: Instant) -> bool {
        queued <= SPARE || self.left(queued, now) <= SPARE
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

/// Frames to keep queued in the output device. More of them after this thread came too late, and fewer again when all is calm.
struct Lead {
    now: usize,
    least: usize,
    most: usize,
    since: Instant,
    /// How long it has to be calm
    patience: Duration,
    lowered: Option<Instant>,
}

impl Lead {
    const STEP: usize = LEAD / 4;
    const CALM: Duration = Duration::from_secs(60);
    const LONGEST: Duration = Duration::from_secs(3600);

    /// `size` is what the device has room for.
    fn new(size: usize, now: Instant) -> Self {
        let least = LEAD.min(size);
        Self {
            now: least,
            least,
            most: size,
            since: now,
            patience: Self::CALM,
            lowered: None,
        }
    }

    fn look(&mut self, late: bool, now: Instant) {
        if late {
            if let Some(t) = self.lowered.take() {
                // It was needed after all. Without more patience there would be a gap every minute.
                let soon = now - t < self.patience;
                self.patience = if soon { (self.patience * 2).min(Self::LONGEST) } else { Self::CALM };
            }
            self.now = (self.now + Self::STEP).min(self.most);
            self.since = now;
        } else if self.now > self.least && now - self.since >= self.patience {
            self.now = self.now.saturating_sub(Self::STEP).max(self.least);
            self.since = now;
            self.lowered = Some(now);
        }
    }

    /// For when the device starts anew
    fn rest(&mut self, now: Instant) {
        // A PC that needed more a short time ago, or again and again, would only have a gap after every pause.
        if self.now > self.least && self.patience == Self::CALM && now - self.since >= Self::CALM {
            self.now = self.least;
            self.since = now;
            self.lowered = Some(now);
        }
    }
}

/// One session, on its own thread. Ends without an error only when asked to. `queue` is told how much is queued.
fn run(shared: &Shared, setup: &Setup, stop: &AtomicBool, missing: &Mutex<Vec<(usize, String)>>, queue: &AtomicU32) -> Result<()> {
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
    // Lives longer than the streams that use it
    let arrival = Event::new()?;
    let nap = Nap::new()?;
    let mut inputs = {
        let channels = lock(&shared.channels);
        let (mut inputs, mut failed) = (vec![], None);
        for (i, id) in &setup.sources {
            match Input::new(*i, id, &channels[*i], &arrival) {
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

    // With the usual period: a shorter one takes just as long on the whole way, and costs more. Windows converts if it has to.
    let flags = CONVERT | AUDCLNT_STREAMFLAGS_EVENTCALLBACK;
    // SAFETY: the format lives through the call.
    let start = |c: &IAudioClient| unsafe { c.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 0, 0, &format(2).Format, None) };
    let (out, ()) = started(&setup.output.id, true, start)?;
    // SAFETY: the event outlives the client's use of it, because `out` is stopped before both go.
    let (event, speaker, size, period) = unsafe {
        let event = Event::new()?;
        out.SetEventHandle(event.0)?;
        let mut period = 0;
        out.GetDevicePeriod(Some(&mut period), None)?;
        (event, out.GetService::<IAudioRenderClient>()?, out.GetBufferSize()?, period)
    };
    // In frames. The period is in 100 ns.
    let period = (period as u64 * RATE as u64 / 10_000_000).max(1) as usize;
    let mut passes = Passes::new(period, Instant::now());
    let mut lead = Lead::new(size as usize, Instant::now());
    let mut mix = vec![[0f32; 2]; size as usize];
    let mut limiter = Limiter::default();
    let mut gain = f32::from_bits(shared.master.load(Relaxed));
    for i in &inputs {
        i.start()?;
    }
    let begin = |lead: usize| -> Result<()> {
        // SAFETY: the buffer is released untouched and marked as silence.
        unsafe {
            speaker.GetBuffer(lead as u32)?;
            speaker.ReleaseBuffer(lead as u32, AUDCLNT_BUFFERFLAGS_SILENT.0 as u32)?;
            out.Start()
        }
    };
    begin(lead.now)?;
    passes.start(lead.now);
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
                    }
                }
            }
            for i in inputs.iter().filter(|i| !i.resting) {
                i.keep_pace()?;
            }
            let loose = rounds <= LOOSE;
            rounds = rounds.saturating_add(1);
            let queued = loop {
                for i in &mut inputs {
                    i.read(&shared.peaks[i.index])?;
                }
                let now = Instant::now();
                // SAFETY: the client is running.
                let queued = unsafe { out.GetCurrentPadding()? } as usize;
                passes.saw(queued, woke, now);
                let free = lead.now.saturating_sub(queued);
                // A packet and our wake can land at the same moment, so a packet is sometimes just late.
                if passes.time_up(queued, now) || !inputs.iter().any(|i| i.source.short(free)) {
                    break queued;
                }
                let since = Instant::now();
                nap.until(&arrival);
                waited += since.elapsed();
            };
            // The device had nothing left to play: this thread came too late, or took too long once awake. A little more in the
            // queue helps from now on.
            let late = !loose && queued == 0;
            lead.look(late, woke);
            queue.store(lead.now as u32, Relaxed);
            let free = lead.now.saturating_sub(queued);
            if free == 0 {
                continue;
            }
            let mix = &mut mix[..free];
            mix.fill([0.0; 2]);
            let clock = now();
            for i in &mut inputs {
                let [done, gain] = shared.sliders[i.index].each_ref().map(|v| f32::from_bits(v.load(Relaxed)));
                i.source.set_volume(done, gain);
                i.source.mix(mix, i.age(clock));
            }
            let master = f32::from_bits(shared.master.load(Relaxed));
            for m in mix.iter_mut() {
                gain += (master - gain) * 0.004; // about 5 ms
                *m = m.map(|x| x * gain);
            }
            limiter.process(mix);
            let missed = late && last > 0.0;
            last = note(&shared.peak, mix);
            // SAFETY: the buffer has `free` frames in the format asked for above and is not used after its release.
            unsafe {
                let b = speaker.GetBuffer(free as u32)?;
                std::slice::from_raw_parts_mut(b as *mut [f32; 2], free).copy_from_slice(mix);
                speaker.ReleaseBuffer(free as u32, 0)?;
            }
            passes.wrote(queued + free);
            let sum = |f: fn(&Source) -> u32| inputs.iter().map(|i| f(&i.source)).sum::<u32>();
            let (u, c) = (sum(|s| s.underruns), sum(|s| s.cuts));
            shared.underruns.fetch_add((missed || u > underruns) as u32, Relaxed);
            shared.cuts.fetch_add(c - cuts, Relaxed);
            (underruns, cuts) = (u, c);
            shared.busiest.fetch_max((woke.elapsed() - waited).as_micros() as u32, Relaxed);
            for i in &mut inputs {
                i.tire(woke)?;
            }
            if last == 0.0 && inputs.iter().all(|i| i.resting) {
                // SAFETY: the stream is running, and nothing but silence is left in it.
                unsafe {
                    out.Stop()?;
                    out.Reset()?;
                }
                while !stop.load(Relaxed) && inputs.iter().all(|i| i.resting) {
                    // SAFETY: the event is open. Without a packet there is none from any program.
                    unsafe { WaitForSingleObject(arrival.0, NAP) };
                    for i in &mut inputs {
                        i.read(&shared.peaks[i.index])?;
                    }
                }
                if stop.load(Relaxed) {
                    break;
                }
                lead.rest(Instant::now());
                begin(lead.now)?;
                passes.start(lead.now);
                rounds = 0;
            }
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
    use windows::Win32::System::Threading::SetEvent;

    #[test]
    fn broken_samples() {
        let with = |v: f32| sane(&[[0.0, 0.5], [v, -1.5]]);
        assert!(with(0.0) && with(-9.0));
        assert!(!with(f32::NAN) && !with(f32::INFINITY) && !with(f32::NEG_INFINITY) && !with(1e30));
    }

    #[test]
    fn a_slider_sounds_as_in_sonar() {
        // Measured: Windows makes -12.10 dB of 0.45, Sonar -6.94 dB.
        for (at, done) in [(0.45, -12.104), (0.45, 0.0), (0.2, -24.4), (1.0, 0.0), (1.0, -12.104)] {
            let all = done + 20.0 * missing_gain(at, done).log10();
            assert!((all - 20.0 * at.log10()).abs() < 0.001, "{at} after {done}: {all}");
        }
        assert_eq!(missing_gain(0.0, f32::NEG_INFINITY), 0.0);
        // Stuck while it was silent: loud is out of reach, but nothing breaks.
        assert!(missing_gain(1.0, f32::NEG_INFINITY).is_finite());
    }

    #[test]
    fn a_new_pace_makes_the_volume_stay() {
        let mut s = Stuck::new(480, -12.0);
        assert!(!s.look(480, -6.0) && s.at.is_none());
        assert!(s.look(128, -3.0));
        assert_eq!(s.at, Some(-6.0));
        assert!(!s.look(128, 0.0) && s.at == Some(-6.0));
    }

    #[test]
    fn the_queue_grows_when_it_ran_dry_and_shrinks_when_all_is_calm() {
        let start = Instant::now();
        let at = |s| start + Duration::from_secs(s);
        let mut q = Lead::new(4800, start);
        q.look(false, at(100));
        assert_eq!(q.now, LEAD);
        q.look(true, at(100));
        q.look(true, at(101));
        assert_eq!(q.now, LEAD + 2 * Lead::STEP);
        q.look(false, at(160));
        assert_eq!(q.now, LEAD + 2 * Lead::STEP);
        q.look(false, at(161));
        q.look(false, at(162));
        assert_eq!(q.now, LEAD + Lead::STEP);
        // It was needed: twice the patience, also when it runs dry again right after.
        q.look(true, at(170));
        q.look(true, at(171));
        q.look(false, at(290));
        assert_eq!(q.now, LEAD + 3 * Lead::STEP);
        q.look(false, at(291));
        assert_eq!(q.now, LEAD + 2 * Lead::STEP);
        // A long time later that has nothing to do with it.
        q.look(true, at(420));
        q.look(false, at(480));
        assert_eq!(q.now, LEAD + 2 * Lead::STEP);
        // A pause does not make it forget what was needed a moment ago, only what was long ago.
        q.rest(at(490));
        assert_eq!(q.now, LEAD + 2 * Lead::STEP);
        q.rest(at(600));
        assert_eq!(q.now, LEAD);
        // Too early after all, so the next pause changes nothing.
        q.look(true, at(610));
        q.rest(at(700));
        assert_eq!(q.now, LEAD + Lead::STEP);
    }

    #[test]
    fn the_queue_stays_within_the_device() {
        let start = Instant::now();
        let mut q = Lead::new(1000, start);
        (0..5).for_each(|_| q.look(true, start));
        assert_eq!(q.now, 1000);
        (1..5).for_each(|m| q.look(false, start + Lead::CALM * m));
        assert_eq!(q.now, LEAD);
        let mut small = Lead::new(500, start);
        small.look(true, start);
        assert_eq!(small.now, 500);
    }

    #[test]
    fn a_nap_ends_with_the_event_or_very_soon() {
        let (nap, event) = (Nap::new().unwrap(), Event::new().unwrap());
        let mut times: Vec<Duration> = (0..50)
            .map(|_| {
                let t = Instant::now();
                nap.until(&event);
                t.elapsed()
            })
            .collect();
        times.sort();
        assert!(times[25] >= Nap::LIMIT && times[25] < Duration::from_millis(3), "{:?}", times[25]);
        // SAFETY: the event is open.
        unsafe { SetEvent(event.0).unwrap() };
        nap.until(&event);
        // SAFETY: as above. The nap has used the event up.
        assert_ne!(unsafe { WaitForSingleObject(event.0, 0) }, WAIT_OBJECT_0);
    }

    #[test]
    fn asks_about_a_channel_when_something_happened() {
        let (mut p, start) = (Pulse::default(), Instant::now());
        let mut due = |turned, came, ms| p.due(turned, came, start + Duration::from_millis(ms));
        assert_eq!(due(false, false, 0), (true, true));
        assert_eq!(due(false, false, 1500), (false, false));
        assert_eq!(due(false, false, 2000), (false, true));
        // Never the volume alone
        assert_eq!(due(true, false, 2100), (true, true));
        assert_eq!(due(false, false, 2600), (false, false));
        // A program came, and gets a closer look for a while.
        assert_eq!(due(false, true, 2700), (false, true));
        assert_eq!(due(false, false, 3200), (false, true));
        assert_eq!(due(false, false, 4600), (false, true));
        assert_eq!(due(false, false, 5100), (false, false));
        // In case Windows forgot to tell
        assert_eq!(due(false, false, 7100), (true, true));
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

    /// What came out of `simulate`
    #[derive(Debug, Default)]
    struct Heard {
        /// The device had less than a period: a gap for every channel
        dry: u32,
        underruns: u32,
        cuts: u32,
        /// Steepest step in what was played, against the steepest of the tone
        jump: f32,
        /// Frames between a frame coming in and going out, most and mean after the first seconds
        most: f64,
        mean: f64,
        lead: usize,
        naps: u64,
        /// Rounds that knew they came too late
        noticed: u32,
    }

    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> f64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 >> 11) as f64 / (1u64 << 53) as f64
        }
    }

    /// The device in `simulate`: it takes a period at each pass, which sets the event, and its padding only changes then.
    struct Pass {
        fifo: std::collections::VecDeque<([f32; 2], usize)>,
        next: f64,
        pass: usize,
        period: Vec<usize>,
        signaled: bool,
        last: f32,
        drift: f64,
        steepest: f32,
        heard: Heard,
        sum: f64,
        count: usize,
        rounds: u32,
        switch: Option<(f64, f64, Vec<usize>)>,
    }

    impl Pass {
        fn run_to(&mut self, t: f64) {
            while self.next <= t {
                let now = self.next;
                let period = match &self.switch {
                    Some((from, until, other)) if (*from..*until).contains(&now) => other,
                    _ => &self.period,
                };
                let p = period[self.pass % period.len()];
                self.pass += 1;
                self.next += p as f64 / RATE as f64;
                self.signaled = true;
                if self.fifo.len() < p && now > 1.0 && self.rounds > LOOSE {
                    self.heard.dry += 1;
                }
                for i in 0..p {
                    let (v, k) = self.fifo.pop_front().unwrap_or(([0.0; 2], usize::MAX));
                    if now > 3.0 {
                        self.heard.jump = self.heard.jump.max((v[0] - self.last).abs() / self.steepest);
                        if k != usize::MAX {
                            // `k` is the frame of the tone that it plays: how long ago was it made?
                            let delay = (now + i as f64 / RATE as f64) * RATE as f64 * (1.0 + self.drift) - k as f64;
                            self.heard.most = self.heard.most.max(delay);
                            self.sum += delay;
                            self.count += 1;
                        }
                    }
                    self.last = v[0];
                }
            }
        }
    }

    /// What happens in `simulate`
    #[derive(Clone, Default)]
    struct Case {
        drift: f64,
        /// Of the packets that come in, and what the device takes at each pass
        sizes: Vec<usize>,
        period: Vec<usize>,
        /// Chance for a packet to be held back for up to `burst` seconds, and those after it come together with it
        held: f64,
        burst: f64,
        /// Chance that the thread wakes up to `slow` seconds after the pass
        late: f64,
        slow: f64,
        /// Chance that the thread, once awake, is kept from running for `stall` seconds, and seconds of work for each frame
        /// that comes in
        busy: f64,
        stall: f64,
        cost: f64,
        /// Every ten seconds one packet comes this many seconds late
        lag: f64,
        /// The period that Windows tells, when it is not the real one
        reported: Option<usize>,
        /// From `.0` to `.1` seconds the device takes periods of `.2` instead, because another program asked for them
        switch: Option<(f64, f64, Vec<usize>)>,
        seconds: f64,
    }

    /// The loop of `run` in virtual time, with one channel that plays a tone.
    fn simulate(c: &Case) -> Heard {
        let Case {
            drift,
            ref sizes,
            ref period,
            held,
            burst,
            late,
            slow,
            busy,
            stall,
            cost,
            lag,
            reported,
            ref switch,
            seconds,
        } = *c;
        let seed = 7;
        const HZ: f64 = 997.0;
        let rate = RATE as f64;
        let mut rng = Rng(seed);
        let t0 = Instant::now();
        let at = |t: f64| t0 + Duration::from_secs_f64(t);
        let mut source = Source::new(&Plan::default());
        let mut lead = Lead::new(1056, at(0.0));
        let mut dev = Pass {
            fifo: Default::default(),
            next: 0.0,
            pass: 0,
            period: period.to_vec(),
            signaled: false,
            last: 0.0,
            drift,
            steepest: (0.5 * std::f64::consts::TAU * HZ / rate) as f32,
            heard: Heard::default(),
            sum: 0.0,
            count: 0,
            rounds: 0,
            switch: switch.clone(),
        };
        // Packets: when made and when delivered, first frame, size
        let mut packets = std::collections::VecDeque::<(f64, f64, usize, usize)>::new();
        let (mut made, mut made_at, mut hold_until, mut last_delivery, mut size_at) = (0usize, 0.0f64, 0.0f64, 0.0f64, 0usize);
        let (mut newest, mut t, mut index, mut naps, mut heard_late) = (0.0f64, 0.0f64, 0usize, 0u64, 0u32);
        let mut lag_at = 10.0;
        let mut buf = vec![[0f32; 2]; 1056];
        let mut passes = Passes::new(reported.unwrap_or(period.iter().sum::<usize>() / period.len()), at(0.0));
        let tone = |k: usize| (std::f64::consts::TAU * HZ * k as f64 / rate).sin() as f32 * 0.5;
        loop {
            let mut wake = t;
            if !dev.signaled {
                if dev.next >= seconds {
                    break;
                }
                let p = dev.next;
                dev.run_to(p);
                wake = p + if rng.next() < late { rng.next() * slow } else { rng.next() * 0.0005 };
            }
            t = wake.max(t);
            dev.run_to(t);
            dev.signaled = false;
            let woke = t;
            if rng.next() < busy {
                t += stall;
            }
            let loose = dev.rounds <= LOOSE;
            dev.rounds = dev.rounds.saturating_add(1);
            let queued = loop {
                while made_at <= t + 1.0 {
                    let n = sizes[size_at % sizes.len()];
                    size_at += 1;
                    made_at += n as f64 / (rate * (1.0 + drift));
                    if rng.next() < held {
                        hold_until = made_at + rng.next() * burst;
                    }
                    let mut delivery = made_at + rng.next() * 0.0003;
                    if lag > 0.0 && made_at >= lag_at {
                        lag_at += 10.0;
                        delivery += lag;
                    }
                    let delivery = delivery.max(hold_until).max(last_delivery);
                    last_delivery = delivery;
                    packets.push_back((made_at, delivery, made, n));
                    made += n;
                }
                while packets.front().is_some_and(|p| p.1 <= t) {
                    let (when, _, first, n) = packets.pop_front().unwrap();
                    let x: Vec<[f32; CHANNELS]> = (first..first + n)
                        .map(|k| {
                            let mut f = [0.0; CHANNELS];
                            f[0] = tone(k);
                            f
                        })
                        .collect();
                    source.push(&x);
                    t += n as f64 * cost;
                    index += n;
                    newest = when;
                }
                dev.run_to(t);
                let queued = dev.fifo.len();
                passes.saw(queued, at(woke), at(t));
                let free = lead.now.saturating_sub(queued);
                if passes.time_up(queued, at(t)) || !source.short(free) {
                    break queued;
                }
                // The nap: until the next packet, or about a millisecond.
                let arrival = packets.front().map_or(f64::MAX, |p| p.1);
                t = (t + 0.001).min(arrival.max(t));
                naps += 1;
            };
            let late_now = !loose && queued == 0;
            lead.look(late_now, at(woke));
            heard_late += late_now as u32;
            let free = lead.now.saturating_sub(queued);
            if free == 0 {
                continue;
            }
            let out = &mut buf[..free];
            out.fill([0.0; 2]);
            let age = ((t - newest).max(0.0) * rate) as usize;
            source.mix(out, age);
            // The frame of the tone in the middle of the window, from the end of what is queued
            let k = index.saturating_sub(source.ready() + 17);
            for (j, v) in out.iter().enumerate() {
                dev.fifo.push_back((*v, (k + j).saturating_sub(free)));
            }
            passes.wrote(dev.fifo.len());
        }
        let mut heard = dev.heard;
        heard.underruns = source.underruns;
        heard.cuts = source.cuts;
        heard.mean = dev.sum / dev.count.max(1) as f64;
        heard.lead = lead.now;
        heard.naps = naps;
        heard.noticed = heard_late;
        heard
    }

    #[test]
    fn a_late_packet_never_leaves_the_device_without_sound() {
        // Over many minutes the packets come later and later against the wakes of the thread, until one is a whole period late.
        for (sizes, held) in [(vec![480], 0.0), (vec![441], 0.0), (vec![480], 0.002), (vec![128], 0.002)] {
            for drift in [-0.0003, 0.0003] {
                let case = Case {
                    drift,
                    sizes: sizes.clone(),
                    period: vec![480],
                    held,
                    burst: 0.03,
                    seconds: 300.0,
                    ..Case::default()
                };
                let h = simulate(&case);
                assert_eq!(h.dry, 0, "packets of {sizes:?}, drift {drift}, held {held}: {h:?}");
            }
        }
    }

    #[test]
    fn a_round_that_takes_too_long_makes_the_queue_longer() {
        // A game keeps the thread from running for 12 ms now and then, or makes the work take four times as long.
        for (busy, cost) in [(0.0002, 0.0), (0.0, 1e-5)] {
            for drift in [-0.0003, 0.0003] {
                let case = Case {
                    drift,
                    sizes: vec![480],
                    period: vec![480],
                    busy,
                    stall: 0.012,
                    cost,
                    seconds: 300.0,
                    ..Case::default()
                };
                let h = simulate(&case);
                assert!(h.noticed > 0 && h.lead > LEAD, "{h:?}");
                assert!(h.dry <= 2 * h.noticed, "{h:?}");
            }
        }
    }

    #[test]
    fn a_packet_that_comes_a_little_late_is_waited_for() {
        // Up to a little before the device takes its next period: a packet that comes in time costs no gap and no delay.
        let periods = [vec![480], vec![479, 480, 481, 480, 479, 481], vec![160], vec![144], vec![128]];
        for period in &periods {
            for lag in [0.003, 0.005, 0.008, 0.012] {
                let case = Case {
                    sizes: vec![480],
                    period: period.clone(),
                    lag,
                    seconds: 300.0,
                    ..Case::default()
                };
                let h = simulate(&case);
                let ms = h.mean / 48.0;
                let what = format!("period {period:?}, {} ms late: {h:?}", lag * 1000.0);
                // Later than that, only the late channel has a short gap, not every channel.
                assert_eq!(h.dry, 0, "{what}");
                if lag > 0.005 {
                    assert!(h.underruns <= 5 && ms < 37.0, "{what}");
                } else if period[0] >= 479 {
                    assert!(h.underruns == 0 && ms < 31.0, "{what}");
                } else {
                    // With short periods a packet of 480 frames lasts several rounds, and this was so before as well.
                    assert!(h.underruns <= 2 && ms < 26.0, "{what}");
                }
            }
        }
    }

    #[test]
    fn a_drifting_clock_never_runs_the_device_dry_and_keeps_gaps_and_delay_small() {
        // Most gaps of the late channel, and most delay in ms. A slower channel slips a whole period every half minute at
        // 300 ppm: its packet is then late for a moment.
        let cases = [(-0.0003, 3, 32.0), (-0.0001, 1, 29.0), (0.0001, 0, 32.0), (0.0003, 0, 32.0)];
        for period in [vec![480], vec![479, 480, 481, 480, 479, 481], vec![128]] {
            for (drift, gaps, delay) in cases {
                let case = Case {
                    drift,
                    sizes: vec![480],
                    period: period.clone(),
                    seconds: 120.0,
                    ..Case::default()
                };
                let h = simulate(&case);
                let what = format!("period {period:?}, drift {drift}: {h:?}");
                assert_eq!(h.dry, 0, "{what}");
                assert!(h.underruns <= gaps && h.mean / 48.0 < delay, "{what}");
            }
        }
    }

    #[test]
    fn a_period_other_than_the_one_windows_tells_is_found_in_the_padding() {
        // Another program may have asked for a shorter period, or Windows tells one that is too short: what the padding shows
        // counts, so it is as if Windows told the real one.
        for (real, told) in [(128, 480), (144, 480), (160, 480), (480, 128), (480, 160)] {
            for lag in [0.005, 0.008, 0.012] {
                let case = |reported| Case {
                    sizes: vec![480],
                    period: vec![real],
                    reported: Some(reported),
                    lag,
                    seconds: 120.0,
                    ..Case::default()
                };
                let (h, right) = (simulate(&case(told)), simulate(&case(real)));
                let what = format!("period {real}, told {told}, {} ms late: {h:?}, told right: {right:?}", lag * 1000.0);
                assert_eq!(h.dry, 0, "{what}");
                assert!(h.underruns == right.underruns && (h.mean - right.mean).abs() < 1.0, "{what}");
            }
        }
    }

    #[test]
    fn a_period_that_changes_while_sound_plays() {
        // Another program asks for a shorter period from 5 to 60 s, or the period is longer for that time.
        for (real, other) in [(480, 128), (480, 144), (480, 160), (128, 480), (160, 480)] {
            for lag in [0.0, 0.005, 0.012] {
                let case = Case {
                    sizes: vec![480],
                    period: vec![real],
                    reported: Some(real),
                    switch: Some((5.0, 60.0, vec![other])),
                    lag,
                    seconds: 120.0,
                    ..Case::default()
                };
                let h = simulate(&case);
                let what = format!("period {real}, {other} for a while, {} ms late: {h:?}", lag * 1000.0);
                assert_eq!(h.dry, 0, "{what}");
                let (gaps, delay) = if lag > 0.005 { (4, 36.0) } else { (2, 32.5) };
                assert!(h.underruns <= gaps && h.mean / 48.0 < delay, "{what}");
            }
        }
    }

    /// `Passes` after a few seconds of passes of `period` frames, each seen at once and the queue filled to `lead` after it.
    /// The last of them came at the returned time.
    fn steady(period: usize, lead: usize) -> (Passes, Instant) {
        let t0 = Instant::now();
        let mut passes = Passes::new(480, t0);
        passes.start(lead);
        let mut t = t0;
        for _ in 0..2000 {
            t += Duration::from_secs_f64(period as f64 / RATE as f64);
            passes.saw(lead - period, t, t);
            passes.wrote(lead);
        }
        (passes, t)
    }

    #[test]
    fn a_late_wake_is_not_taken_for_a_pass() {
        // The cases of the review: 720 frames at 0, passes of 160 or 128 frames that are seen at once, no packet, and then a wake
        // long after a pass. And one at 480 with more than SPARE left, and one where the thread also missed the passes before.
        // Frames a pass, passes before the wake, how many of them were seen at once, and when the wake and the dry pass come, in ms
        let cases = [
            (160, 4, 3, 15.833, 16.667),
            (128, 5, 4, 15.6, 16.0),
            (480, 1, 0, 14.0, 20.0),
            (160, 4, 0, 15.833, 16.667),
        ];
        for (period, count, seen, woke, dry) in cases {
            let (mut passes, t0) = steady(period, 720);
            let ms = |t: f64| t0 + Duration::from_secs_f64(t / 1000.0);
            let pass = period as f64 / 48.0;
            for k in 1..=seen {
                passes.saw(720 - k * period, ms(k as f64 * pass), ms(k as f64 * pass));
            }
            let (left, last) = (720 - count * period, count as f64 * pass);
            assert!(last < woke && woke < dry && dry - last < pass + 0.01);
            // Naps of up to a millisecond, until the packet comes: it never does.
            let mut now = woke;
            passes.saw(left, ms(woke), ms(now));
            while !passes.time_up(left, ms(now)) {
                assert!(now + 1.0 < dry, "period {period}: waits at {now} ms, runs dry at {dry} ms");
                now += 0.25;
                passes.saw(left, ms(woke), ms(now));
            }
        }
        // But a wake on time waits about as long as before: at 480, 8 ms for 240 frames.
        let (mut passes, t0) = steady(480, 720);
        let ms = |t: f64| t0 + Duration::from_secs_f64(t / 1000.0);
        passes.saw(240, ms(10.0), ms(10.0));
        assert!(!passes.time_up(240, ms(17.8)) && passes.time_up(240, ms(18.1)));
    }

    #[test]
    fn a_wait_never_lasts_past_the_pass_that_runs_the_device_dry() {
        // `Passes` alone, with periods that Windows tells wrong, that change, or that go from 479 to 481, a clock a little
        // off, wakes that come late, even through passes, looks at other times, restarts, and a source that is often short.
        let nap = 0.001;
        let spare = SPARE as f64 / RATE as f64;
        let (mut naps, mut stops, mut early, mut unseen) = (0u32, 0u32, 0u32, 0u32);
        for seed in 1..=300u64 {
            let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15));
            let mut pick = |v: &[usize]| v[(rng.next() * v.len() as f64) as usize % v.len()];
            let kinds: [&[usize]; 5] = [&[480], &[479, 480, 481, 480], &[128], &[144], &[160]];
            let base = kinds[pick(&[0, 1, 2, 3, 4])];
            let other = kinds[pick(&[0, 1, 2, 3, 4])];
            let (lead, told) = (pick(&[720, 900, 1056]), pick(&[128, 160, 480]));
            let drift = (rng.next() - 0.5) * 0.0006;
            let (from, until) = (rng.next() * 5.0, rng.next() * 5.0 + 2.0);
            let t0 = Instant::now();
            let at = |t: f64| t0 + Duration::from_secs_f64(t);
            let size = |t: f64, k: usize| {
                let p = if (from..until).contains(&t) { other } else { base };
                p[k % p.len()]
            };
            let step = |p: usize| p as f64 / RATE as f64 * (1.0 + drift);
            // The device: when its next pass comes, which pass that is, what is queued, and what the last pass took
            let mut dev = (rng.next() * 0.01, 0usize, lead, 0usize);
            let run_to = |t: f64, dev: &mut (f64, usize, usize, usize)| {
                while dev.0 <= t {
                    let p = size(dev.0, dev.1);
                    *dev = (dev.0 + step(p), dev.1 + 1, dev.2.saturating_sub(p), p);
                }
            };
            // When the device runs dry, if nothing more is written, and whether a period longer than the one before comes
            // first: nobody can see that coming.
            let dry = |&(next, k, queued, last): &(f64, usize, usize, usize)| {
                let (mut n, mut k, mut q, mut before, mut longer) = (next, k, queued, last, false);
                loop {
                    let p = size(n, k);
                    longer |= before > 0 && p > before;
                    if q < p {
                        return (n, longer);
                    }
                    (q, n, k, before) = (q - p, n + step(p), k + 1, p);
                }
            };
            let mut passes = Passes::new(told, at(0.0));
            passes.start(lead);
            let mut streak = 0;
            let mut late = |rng: &mut Rng| {
                if streak == 0 && rng.next() < 0.05 {
                    streak = 1 + (rng.next() * 4.0) as usize;
                }
                if streak > 0 {
                    streak -= 1;
                    rng.next() * 0.003
                } else {
                    rng.next() * 0.0002
                }
            };
            let mut t = 0.0;
            while t < 5.0 {
                if rng.next() < 0.002 {
                    // A rest: the stream starts anew, at another time in the passes.
                    t += 0.05 + rng.next() * 0.3;
                    dev = (t + rng.next() * 0.01, dev.1, lead, 0);
                    passes.start(lead);
                }
                let woke = dev.0 + late(&mut rng);
                t = woke + if rng.next() < 0.05 { rng.next() * 0.002 } else { 0.0 };
                run_to(t, &mut dev);
                passes.saw(dev.2, at(woke), at(t));
                let mut short = rng.next() < 0.5;
                while short && !passes.time_up(dev.2, at(t)) {
                    naps += 1;
                    let (end, longer) = dry(&dev);
                    assert!(t + nap < end || longer, "seed {seed}: waits at {t:.5} s, runs dry at {end:.5} s");
                    unseen += (t + nap >= end) as u32;
                    short = rng.next() > 0.1;
                    // Until the event, or a nap: the thread may come late from either.
                    let pass = dev.0 + late(&mut rng);
                    t = pass.min(t + (0.5 + rng.next() * 0.5) * nap).max(t);
                    run_to(t, &mut dev);
                    passes.saw(dev.2, at(woke), at(t));
                }
                if short {
                    stops += 1;
                    early += (dry(&dev).0 - t > spare + 2.0 * nap) as u32;
                }
                dev.2 = dev.2.max(lead);
                passes.wrote(dev.2);
            }
        }
        println!("{naps} naps, {stops} stops, {early} of them early, {unseen} naps into a longer period");
        assert!(naps > 100_000 && stops > 10_000, "{naps} naps, {stops} stops");
        assert!(early * 5 < stops, "{early} of {stops} stops early");
    }

    #[test]
    fn a_late_wake_and_a_late_packet_together() {
        // The thread wakes up late, up to nearly the pass that would run the device dry, and one packet every ten seconds is
        // late as well: the chance of a late wake, how late at most, and how late the packet is.
        let cases = [
            (128, 0.5, 0.0125, 0.012),
            (128, 0.2, 0.013, 0.008),
            (160, 0.3, 0.012, 0.012),
            (160, 0.02, 0.012, 0.008),
            (480, 0.3, 0.009, 0.012),
            (480, 0.3, 0.0095, 0.012),
        ];
        for (period, late, slow, lag) in cases {
            let case = Case {
                sizes: vec![480],
                period: vec![period],
                late,
                slow,
                lag,
                seconds: 300.0,
                ..Case::default()
            };
            let h = simulate(&case);
            assert_eq!(
                h.dry,
                0,
                "period {period}, late wakes {late} up to {slow} s, {} ms late: {h:?}",
                lag * 1000.0
            );
        }
    }

    /// Prints what happens with every kind of packet and period that devices have.
    #[test]
    #[ignore = "minutes"]
    fn clocks_packets_and_bursts_of_a_wireless_headset() {
        let base = Case {
            sizes: vec![480],
            period: vec![480],
            seconds: 600.0,
            ..Case::default()
        };
        let src = vec![479, 480, 481, 480, 479, 481];
        let with = |name: &'static str, f: &dyn Fn(&mut Case)| {
            let mut c = base.clone();
            f(&mut c);
            (name, c)
        };
        // Seconds of work for each frame that comes in: four channels with everything on take about 1.2 ms for 10 ms.
        let work = 2.5e-6;
        let cases = [
            with("480", &|_| ()),
            with("128", &|c| c.sizes = vec![128]),
            with("144", &|c| c.sizes = vec![144]),
            with("160", &|c| c.sizes = vec![160]),
            with("441", &|c| c.sizes = vec![441]),
            with("480 src out", &|c| c.period = src.clone()),
            with("1056", &|c| c.sizes = vec![1056]),
            with("mixed", &|c| c.sizes = vec![128, 480, 144, 1056, 160, 441]),
            with("480 bursts", &|c| (c.held, c.burst) = (0.002, 0.03)),
            with("128 bursts", &|c| (c.sizes, c.held, c.burst) = (vec![128], 0.002, 0.03)),
            with("480 late thread", &|c| (c.late, c.slow) = (0.002, 0.009)),
            with("480 on 128", &|c| c.period = vec![128]),
            with("480 on 144", &|c| c.period = vec![144]),
            with("160 on 160", &|c| (c.sizes, c.period) = (vec![160], vec![160])),
            with("1056 on 128", &|c| (c.sizes, c.period) = (vec![1056], vec![128])),
            with("work 1x", &|c| c.cost = work),
            with("work 2x", &|c| c.cost = 2.0 * work),
            with("work 4x", &|c| c.cost = 4.0 * work),
            with("work 4x 128", &|c| (c.cost, c.period) = (4.0 * work, vec![128])),
            with("stall 12 ms", &|c| (c.busy, c.stall) = (0.0002, 0.012)),
            with("stall 12 ms 4x", &|c| (c.busy, c.stall, c.cost) = (0.0002, 0.012, 4.0 * work)),
        ];
        for (name, case) in &cases {
            for drift in [-0.0003, 0.0, 0.0003] {
                let h = simulate(&Case { drift, ..case.clone() });
                println!("{name:>16} {drift:+.4}: {h:?}");
            }
        }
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
            d("g", "SteelSeries Sonar - Gaming", v),
            d("c", "SteelSeries Sonar - Chat", v),
        ]
    }

    /// Device and channels of every session
    fn plan(channels: [(&str, &str); 2], wanted: &str, strict: bool) -> Vec<(String, Vec<usize>)> {
        let channels = channels.map(|(name, output)| Channel {
            name: format!("SteelSeries Sonar - {name}"),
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
            sliders: vec![Default::default()],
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
    fn channels_on_one_output_keep_independent_source_ids() {
        let channels = ["Gaming", "Chat"].map(|part| Channel {
            name: format!("SteelSeries Sonar - {part}"),
            ..Channel::default()
        });
        let choice = Choice {
            wanted: vec!["b".into()],
            ..Choice::default()
        };
        let setup = setups(&devices(), &channels, &choice);
        assert_eq!(setup.len(), 1);
        assert_eq!(setup[0].output.id, "b");
        assert_eq!(setup[0].sources, [(0, "g".into()), (1, "c".into())]);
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
    #[test]
    fn changing_the_preferred_active_output_keeps_explicit_sessions() {
        let all = devices();
        let channels = [("Gaming", "a"), ("Chat", "b")].map(|(name, output)| Channel {
            name: format!("SteelSeries Sonar - {name}"),
            output: output.into(),
            ..Channel::default()
        });
        let choose = |id: &str| Choice {
            wanted: vec![id.into()],
            ..Choice::default()
        };
        let before = setups(&all, &channels, &choose("a"));
        let after = setups(&all, &channels, &choose("b"));
        assert_eq!(before, after, "must not restart the explicit routes");
        let playing = Mutex::new(Stats::default());
        let mut published = None;
        let primary = |id| device::pick(&all, &choose(id)).map(|d| d.id.clone());
        publish_routes(&playing, before.iter(), &primary("a"), &mut published, true);
        assert_eq!(lock(&playing).output.as_deref(), Some("a"));
        lock(&playing).underruns = 7;
        let routes = lock(&playing).outputs.clone();
        publish_routes(&playing, after.iter(), &primary("b"), &mut published, false);
        assert_eq!(lock(&playing).output.as_deref(), Some("b"));
        assert_eq!(lock(&playing).outputs, routes);
        assert_eq!(lock(&playing).underruns, 7);
        // A preference that is absent or a virtual/hidden channel never becomes an active route.
        for missing in [Some("gone"), Some("g"), None] {
            publish_routes(&playing, after.iter(), &missing.map(str::to_owned), &mut published, false);
            assert_eq!(lock(&playing).output.as_deref(), Some("a"));
            assert_eq!(lock(&playing).outputs, routes);
        }
        let excluded = Choice {
            wanted: vec!["a".into()],
            excluded: vec!["a".into()],
            ..Choice::default()
        };
        let only_b = setups(&all, &channels, &excluded);
        assert_eq!(only_b.len(), 1);
        let next = device::pick(&all, &excluded).map(|d| d.id.clone());
        publish_routes(&playing, only_b.iter(), &next, &mut published, true);
        assert_eq!(lock(&playing).output.as_deref(), Some("b"));
        assert_eq!(lock(&playing).outputs, [(0, "b".into()), (1, "b".into())]);
        // Even when a physical preference exists, none of the sessions may have opened.
        publish_routes(&playing, [].iter(), &Some("b".into()), &mut published, true);
        let s = lock(&playing);
        assert_eq!((s.output.as_ref(), s.outputs.is_empty()), (None, true));
    }
}
