//! Reads what apps play into the virtual channels, processes it, and plays the mix on a real device.
use crate::{
    device::{self, Com, Device},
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
            Threading::{AvRevertMmThreadCharacteristics, AvSetMmThreadCharacteristicsW, CreateEventW, WaitForSingleObject},
        },
    },
};

pub(crate) const RATE: u32 = 48_000;
/// How often to look for devices that came or went.
const LOOK: Duration = Duration::from_millis(500);
const SLOWEST: Duration = Duration::from_secs(10);
pub(crate) const CONVERT: u32 = AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;

/// One virtual channel: the name of its endpoint, and what to do with its sound.
#[derive(Clone)]
pub struct Channel {
    pub name: String,
    pub plan: Plan,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Stats {
    /// The device playing now
    pub output: Option<String>,
    pub underruns: u32,
    pub cuts: u32,
    /// Longest time spent on one buffer
    pub busiest: Duration,
}

#[derive(Default)]
struct Shared {
    stop: AtomicBool,
    /// Ends the current session only, to start another
    reopen: AtomicBool,
    channels: Mutex<Vec<Channel>>,
    /// Set after `channels` changed
    fresh: AtomicBool,
    outputs: Mutex<Vec<String>>,
    playing: Mutex<Option<String>>,
    underruns: AtomicU32,
    cuts: AtomicU32,
    busiest: AtomicU32,
    /// f32 bits. Positive floats sort like integers, so `fetch_max` works on them.
    peaks: Vec<AtomicU32>,
    peak: AtomicU32,
    /// Volume of each virtual channel in dB, f32 bits
    sliders: Vec<AtomicU32>,
    /// Linear gain of the whole mix, f32 bits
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
    /// `outputs` are device ids, best first.
    pub fn start(channels: Vec<Channel>, outputs: Vec<String>, master: f32) -> Self {
        let kept = channels.iter().filter_map(|c| c.plan.surround.clone()).collect();
        let shared = Arc::new(Shared {
            peaks: channels.iter().map(|_| AtomicU32::new(0)).collect(),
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

    /// New plans in the order given to `start`.
    pub fn set(&self, plans: Vec<Plan>) {
        let mut kept = lock(&self.kept);
        kept.retain(|f| Arc::strong_count(f) > 1);
        kept.extend(plans.iter().filter_map(|p| p.surround.clone()));
        for (c, p) in lock(&self.shared.channels).iter_mut().zip(plans) {
            c.plan = p;
        }
        self.shared.fresh.store(true, Relaxed);
    }

    pub fn set_outputs(&self, outputs: Vec<String>) {
        *lock(&self.shared.outputs) = outputs;
    }

    /// Linear gain of the whole mix
    pub fn set_master(&self, gain: f32) {
        self.shared.master.store(gain.to_bits(), Relaxed);
    }

    pub fn stats(&self) -> Stats {
        let s = &self.shared;
        Stats {
            output: lock(&s.playing).clone(),
            underruns: s.underruns.load(Relaxed),
            cuts: s.cuts.load(Relaxed),
            busiest: Duration::from_micros(s.busiest.load(Relaxed) as u64),
        }
    }

    /// Loudest sample since the last look: the mix, then what goes into each channel.
    pub fn peaks(&self) -> Vec<f32> {
        let s = &self.shared;
        std::iter::once(&s.peak)
            .chain(&s.peaks)
            .map(|p| f32::from_bits(p.swap(0, Relaxed)))
            .collect()
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.shared.stop.store(true, Relaxed);
        if let Some(t) = self.supervisor.take() {
            let _ = t.join();
        }
    }
}

/// Decides what to play on, and starts a new session whenever that changes or the old one failed.
fn supervise(shared: &Arc<Shared>) {
    let _com = match Com::new() {
        Ok(c) => c,
        Err(e) => return log!("sound: {e}"),
    };
    let mut session: Option<(Setup, JoinHandle<Result<()>>)> = None;
    let (mut born, mut again, mut delay) = (Instant::now(), Instant::now(), LOOK / 2);
    let mut said = String::new();
    let mut say = |s: String| {
        if s != said {
            log!("sound: {s}");
            said = s;
        }
    };
    while !shared.stop.load(Relaxed) {
        std::thread::sleep(LOOK);
        let wanted = match device::list() {
            Ok(all) => Setup::new(&all, &lock(&shared.outputs), &lock(&shared.channels)),
            Err(e) => {
                say(format!("cannot list devices: {e}"));
                continue;
            }
        };
        let ended = session.as_ref().is_some_and(|(_, t)| t.is_finished());
        for (i, id) in wanted.iter().flat_map(|w| &w.sources) {
            if let Ok((_, db, _)) = device::volume(id) {
                shared.sliders[*i].store(db.to_bits(), Relaxed);
            }
        }
        if !ended && session.is_none() && Instant::now() < again {
            continue;
        }
        if ended || session.as_ref().map(|(s, _)| s) != wanted.as_ref() {
            if let Some((_, t)) = session.take() {
                shared.reopen.store(true, Relaxed);
                let failed = match t.join() {
                    Ok(Ok(())) => None,
                    Ok(Err(e)) => Some(format!("playing stopped: {e}")),
                    Err(_) => Some("the audio thread crashed".into()),
                };
                *lock(&shared.playing) = None;
                if let Some(why) = failed {
                    say(why);
                    // A device that keeps failing is tried less and less often.
                    delay = if born.elapsed() > SLOWEST { LOOK } else { (delay * 2).min(SLOWEST) };
                    again = Instant::now() + delay;
                    continue;
                }
            }
            shared.reopen.store(false, Relaxed);
            match wanted {
                Some(setup) => {
                    say(format!(
                        "playing {} channels on {} ({})",
                        setup.sources.len(),
                        setup.output.name,
                        setup.output.adapter
                    ));
                    *lock(&shared.playing) = Some(setup.output.id.clone());
                    born = Instant::now();
                    let (s, now) = (shared.clone(), setup.clone());
                    session = Some((setup, std::thread::spawn(move || run(&s, &now))));
                }
                None => say("no device to play on, or no virtual channels".into()),
            }
        }
    }
    if let Some((_, t)) = session {
        shared.reopen.store(true, Relaxed);
        let _ = t.join();
    }
}

#[derive(Clone, PartialEq)]
struct Setup {
    output: Device,
    /// Index of the channel, and the endpoint id
    sources: Vec<(usize, String)>,
}

impl Setup {
    fn new(all: &[Device], outputs: &[String], channels: &[Channel]) -> Option<Self> {
        let find = |c: &Channel| all.iter().find(|d| d.is_virtual() && d.name == c.name).map(|d| d.id.clone());
        let sources: Vec<_> = channels.iter().enumerate().filter_map(|(i, c)| Some((i, find(c)?))).collect();
        Some(Self {
            output: device::pick(all, outputs)?.clone(),
            sources: Some(sources).filter(|s| !s.is_empty())?,
        })
    }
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
    fn new(index: usize, id: &str, plan: &Plan) -> Result<Self> {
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
                source: Source::new(plan),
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
    fn read(&mut self, peak: &AtomicU32) -> Result<()> {
        static QUIET: [[f32; CHANNELS]; PACKET] = [[0.0; CHANNELS]; PACKET];
        // SAFETY: the packet has `frames` frames in the format asked for in `new`, and is not used after its release.
        unsafe {
            while self.packets.GetNextPacketSize()? > 0 {
                let (mut data, mut frames, mut flags) = (std::ptr::null_mut(), 0, 0);
                self.packets.GetBuffer(&mut data, &mut frames, &mut flags, None, None)?;
                let mut left = frames as usize;
                if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 || data.is_null() {
                    while left > 0 {
                        let n = left.min(PACKET);
                        self.source.push(&QUIET[..n]);
                        left -= n;
                    }
                } else {
                    let x = std::slice::from_raw_parts(data as *const [f32; CHANNELS], left);
                    peak.fetch_max(loudest(x).to_bits(), Relaxed);
                    self.source.push(x);
                }
                self.packets.ReleaseBuffer(frames)?;
            }
        }
        Ok(())
    }
}

fn loudest<const N: usize>(x: &[[f32; N]]) -> f32 {
    x.iter().flatten().fold(0f32, |m, v| m.max(v.abs()))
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

/// One session, on its own thread. Ends without an error only when asked to.
fn run(shared: &Shared, setup: &Setup) -> Result<()> {
    let _com = Com::new()?;
    let mut task = 0;
    // SAFETY: `task` lives through the call. Without the priority sound still works, just less safely.
    let _priority = unsafe { AvSetMmThreadCharacteristicsW(w!("Pro Audio"), &mut task) }.ok().map(Priority);
    let mut inputs = {
        let channels = lock(&shared.channels);
        shared.fresh.store(false, Relaxed);
        let all: Result<Vec<_>> = setup.sources.iter().map(|(i, id)| Input::new(*i, id, &channels[*i].plan)).collect();
        all?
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
    let lead = LEAD.min(size as usize);
    let mut mix = vec![[0f32; 2]; lead];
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
        let (mut underruns, mut cuts) = (0, 0);
        while !shared.reopen.load(Relaxed) {
            // SAFETY: the event is open.
            if unsafe { WaitForSingleObject(event.0, 500) } != WAIT_OBJECT_0 {
                return Err(AUDCLNT_E_DEVICE_INVALIDATED.into());
            }
            let woke = Instant::now();
            let mut waited = Duration::ZERO;
            if shared.fresh.load(Relaxed) {
                // Not worth waiting for: the next round comes in some milliseconds.
                if let Ok(channels) = shared.channels.try_lock() {
                    shared.fresh.store(false, Relaxed);
                    for i in &mut inputs {
                        i.source.set(&channels[i.index].plan);
                    }
                }
            }
            for i in &inputs {
                i.keep_pace()?;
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
                i.source.set_slider(f32::from_bits(shared.sliders[i.index].load(Relaxed)) as f64);
                i.source.mix(mix);
            }
            let master = f32::from_bits(shared.master.load(Relaxed));
            for m in mix.iter_mut() {
                gain += (master - gain) * 0.004; // about 5 ms
                *m = m.map(|x| x * gain);
            }
            limiter.process(mix);
            shared.peak.fetch_max(loudest(mix).to_bits(), Relaxed);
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
            shared.underruns.fetch_add(u - underruns, Relaxed);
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
