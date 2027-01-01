//! Turns the sound settings into plans for the engine.
use crate::switcher;
use rustysteel_audio::{
    board::{Board, Queue},
    device::{self, Choice, Com, Dial, Watch},
    engine::{Channel, Engine},
    heirs,
    mic::{self, Mic, Test},
    presets, takeover, tones,
};
use rustysteel_common::{
    board, config,
    games::Game,
    ipc::{self, MicAction, PresetEntry, Response, Strip, CURVE, SMALL_CURVE},
    locale::Message,
    log, processes,
};
use rustysteel_dsp::{
    chain::{surround_settings, Plan},
    changer, db, eq, head, polish,
    preset::Preset,
    studio::{self, Studio},
    surround::{Filters, Settings},
    voice,
};
use serde::Deserialize;
use std::{
    collections::BTreeMap,
    io,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering::SeqCst},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};

/// The channels in the order that the engine gets them, by the last part of the name of their device. The microphone goes its
/// own way.
const PARTS: [(&str, u32); 4] = [
    ("Game", presets::GAME),
    ("Chat", presets::CHAT),
    ("Media", presets::MEDIA),
    ("Aux", presets::AUX),
];

/// Name of the device of a channel, or nothing for a number that is none
fn name(channel: u32) -> String {
    match PARTS.iter().find(|p| p.1 == channel) {
        _ if channel == presets::MIC => mic::name(),
        Some((part, _)) => device::channel(part),
        None => String::new(),
    }
}

pub fn channel(s: &mut config::Sound, number: u32) -> Option<&mut config::Channel> {
    match number {
        presets::GAME => Some(&mut s.game),
        presets::MIC => Some(&mut s.mic),
        presets::CHAT => Some(&mut s.chat),
        presets::MEDIA => Some(&mut s.media),
        presets::AUX => Some(&mut s.aux),
        _ => None,
    }
}

/// Hotkeys set in SteelSeries GG, by its numbers
pub fn hotkeys() -> io::Result<BTreeMap<u32, String>> {
    presets::hotkeys(&presets::hotkey_database())
}

/// Fills in the hotkeys that are not set yet. Many people give all channels the same key for the next device, which is what
/// ours for all of them does.
pub fn take_hotkeys(s: &mut config::Sound, keys: &BTreeMap<u32, String>) {
    let take = |to: &mut String, n: u32| {
        if let (true, Some(k)) = (to.is_empty(), keys.get(&n)) {
            to.clone_from(k);
        }
    };
    for (to, n) in [(&mut s.master_up, 4), (&mut s.master_down, 5), (&mut s.master_mute, 6)] {
        take(to, n);
    }
    let same = |n: u32| [61, 63].iter().all(|m| keys.get(&(m + n)) == keys.get(&(59 + n)));
    let (previous, next) = (same(0), same(1));
    if previous {
        take(&mut s.previous_output, 59);
    }
    if next {
        take(&mut s.next_output, 60);
    }
    // Volume keys start at the first number, those for devices at the second.
    for (number, volume, device) in [
        (presets::MIC, 7, 67),
        (presets::CHAT, 10, 61),
        (presets::MEDIA, 13, 63),
        (presets::GAME, 16, 59),
        (presets::AUX, 19, 65),
    ] {
        let Some(c) = channel(s, number) else { continue };
        for (to, n) in [(&mut c.up, volume), (&mut c.down, volume + 1), (&mut c.mute, volume + 2)] {
            take(to, n);
        }
        let mic = number == presets::MIC;
        if mic || !previous {
            take(&mut c.previous_output, device);
        }
        if mic || !next {
            take(&mut c.next_output, device + 1);
        }
    }
}

/// Leaves out what no preset is here for.
pub fn quickset(dir: &Path) -> io::Result<(Vec<Game>, String)> {
    let (mut games, desktop, _) = presets::quickset(&presets::quickset_database())?;
    let dir = dir.join("presets");
    let there = |id: &str| presets::read(&dir, id).is_ok();
    games.retain(|g| there(&g.preset));
    Ok((games, desktop.filter(|d| there(d)).unwrap_or_default()))
}

/// Installed games that GG found, then programs with a window
pub fn games() -> Response {
    let mut games = presets::quickset(&presets::quickset_database()).map(|q| q.2).unwrap_or_default();
    for g in switcher::candidates() {
        if !games.iter().any(|k| k.owns(&g.exe)) {
            games.push(g);
        }
    }
    Response::Games { games }
}

/// Takes over the devices that Sonar never uses, once. A list that has something in it stays, and nobody loses the device that
/// they chose here.
pub fn take_exclusions(s: &mut config::Sound, (mut outputs, mut inputs): (Vec<String>, Vec<String>)) {
    if std::mem::replace(&mut s.exclusions_taken, true) {
        return;
    }
    let channels = [&s.game, &s.chat, &s.media, &s.aux];
    outputs.retain(|d| s.outputs.first() != Some(d) && channels.iter().all(|c| c.output != *d));
    inputs.retain(|d| s.inputs.first() != Some(d));
    if s.excluded.is_empty() {
        s.excluded = outputs;
    }
    if s.excluded_inputs.is_empty() {
        s.excluded_inputs = inputs;
    }
}

/// Outputs and microphones that Sonar never uses. Nothing when that is not known.
pub fn exclusions() -> Option<(Vec<String>, Vec<String>)> {
    let database = presets::sonar_database();
    database
        .exists()
        .then(|| presets::excluded(&database))?
        .map_err(|e| log!("Sonar's excluded devices: {e}"))
        .ok()
}

pub fn import(dir: &Path) -> std::io::Result<presets::Imported> {
    presets::import(&presets::sonar_database(), &dir.join("presets"))
}

/// Linear gain of everything. The master slider is not in here, because it moves the channels.
pub fn master(s: &config::Sound) -> f32 {
    if s.master_muted {
        return 0.0;
    }
    db(s.extra.clamp(-20.0, 20.0)) as f32
}

/// Id and name of every voice
pub fn voices() -> Vec<(String, String)> {
    changer::ALL.iter().map(|(id, name)| (id.to_string(), name.to_string())).collect()
}

pub fn voice_name(kind: &str) -> String {
    let known = changer::ALL.iter().find(|v| v.0 == kind);
    known.map_or("Custom", |v| v.1).into()
}

/// The voice that the user has chosen, `None` for the real one
fn changed(v: &config::Voice) -> Option<changer::Settings> {
    let part = |x: f32, most: f32| if x.is_finite() { x.clamp(-most, most) } else { 0.0 };
    let kind = changer::Kind::from_id(&v.kind).unwrap_or(changer::Kind::Custom {
        pitch: part(v.pitch, 12.0),
        formant: part(v.formant, 8.0),
    });
    v.on.then_some(changer::Settings {
        kind,
        strength: part(v.strength, 1.0).max(0.0),
    })
}

/// False for numbers that only a settings file edited by hand has. They would break the filters.
fn sound_of(s: &Studio) -> bool {
    let fine = |v: f64, from: f64, to: f64| (from..=to).contains(&v);
    fine(s.highpass, 20.0, 300.0)
        && fine(s.gain, 0.0, 30.0)
        && s.bands
            .iter()
            .all(|b| fine(b.hz, 20.0, 20_000.0) && fine(b.db, -20.0, 20.0) && fine(b.q, 0.1, 20.0))
}

/// A gain from the settings, where somebody may have written anything
fn within(gain: f32, most: f32) -> f32 {
    if gain.is_finite() {
        gain.clamp(0.0, most)
    } else {
        0.0
    }
}

/// What suits the voice in this recording
pub fn analyse(tape: &[f32]) -> io::Result<serde_json::Value> {
    let found = studio::analyse(tape).map_err(|p| io::Error::other(p.to_string()))?;
    Ok(serde_json::to_value(found)?)
}

/// A recording belongs to the input selection and signal path that made it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct TuneRoute {
    inputs: Vec<String>,
    excluded: Vec<String>,
    fallback: bool,
    raw: bool,
    compatibility: bool,
    preset: String,
}

impl TuneRoute {
    fn new(config: &config::Sound) -> Self {
        Self {
            inputs: config.inputs.clone(),
            excluded: config.excluded_inputs.clone(),
            fallback: config.fallback,
            raw: config.mic_raw,
            compatibility: config.mic_compatibility,
            preset: config.mic.preset.clone(),
        }
    }
}

pub struct TuneReview {
    generation: u64,
    route: TuneRoute,
    input: String,
    tape: Vec<f32>,
    found: serde_json::Value,
}

impl TuneReview {
    /// Applying a correction never changes the base preset or its other controls.
    pub fn apply(&self, sound: &mut config::Sound) -> io::Result<()> {
        if !sound.enabled || self.route != TuneRoute::new(sound) {
            return Err(io::Error::other("The microphone settings changed. Please tune again."));
        }
        sound.studio.found = Some(self.found.clone());
        sound.studio.on = true;
        Ok(())
    }
}

/// Preview only the correction on the existing tune sample. It already went
/// through the voice preset's dynamics during analysis; don't apply those twice.
fn correction_preview(tape: &[f32], found: &serde_json::Value) -> io::Result<Vec<f32>> {
    let studio = Studio::deserialize(found).map_err(io::Error::other)?;
    if !sound_of(&studio) {
        return Err(io::Error::other("Invalid voice tuning"));
    }
    let plan = voice::Plan {
        settings: voice::Settings::OFF,
        bands: Plan::default().bands,
        gain: 1.0,
        echo: false,
        changer: None,
        polish: polish::Settings::OFF,
        studio: Some(studio),
    };
    let mut dsp = voice::Mic::new(&plan);
    let mut result = Vec::with_capacity(tape.len());
    let mut frames = [[0.0; 1]; 480];
    for chunk in tape.chunks(frames.len()) {
        let frames = &mut frames[..chunk.len()];
        frames.as_flattened_mut().copy_from_slice(chunk);
        dsp.process(frames, |out| result.extend_from_slice(out.as_flattened()));
    }
    Ok(result)
}

/// Linear gain of a sound that is in no channel, so that the master slider moves it too
fn heard(s: &config::Sound) -> f32 {
    master(s) * s.master.clamp(0.0, 1.0)
}

/// Gain in dB of the whole equaliser, at `points` frequencies from 20 Hz to 20 kHz
fn curve(data: &serde_json::Value, points: usize) -> io::Result<Vec<f64>> {
    let bands = Plan::new(&Preset::deserialize(data)?, None, 1.0).bands;
    let at = |i: usize| 20.0 * 1000f64.powf(i as f64 / (points - 1) as f64);
    Ok((0..points).map(|i| eq::response(&bands, at(i), 48_000.0)).collect())
}

/// Linear gain of a channel: moving the slider to one side turns the other one down.
pub fn chat_mix(mix: f32, channel: u32) -> f64 {
    let away = match channel {
        presets::GAME => mix,
        presets::CHAT => -mix,
        _ => 0.0,
    };
    (1.0 - away.clamp(0.0, 1.0) as f64).powf(1.745)
}

/// Channel number of a virtual device, 0 for any other
pub fn number(d: &device::Device) -> u32 {
    PARTS.iter().find(|p| Some(p.0) == d.part()).map_or(0, |p| p.1)
}

/// Looks which channels this PC has, see `device::settle`.
pub fn settle() {
    if let Err(e) = Com::new().and_then(|_com| device::settle()) {
        log!("which channels are there: {e}");
    }
}

/// Number of the channel with this name in Windows, whichever driver it was
pub fn named(name: &str) -> Option<u32> {
    let part = name.rsplit(" - ").next()?;
    let part = if part == "Gaming" { "Game" } else { part };
    PARTS.iter().find(|n| n.0 == part).map(|n| n.1)
}

/// Switches a channel on that Sonar has hidden, and takes Sonar's effect off it when the others have none either.
pub fn add_channel(dir: &Path, channel: u32) -> io::Result<()> {
    let _com = Com::new()?;
    device::settle()?;
    let name = name(channel);
    takeover::add_channel(&name)?;
    log!("added {name}");
    if takeover::taken(dir) {
        takeover::take(dir)?;
    }
    Ok(())
}

/// GG closes its channels when it is closed, also while we play them. This brings them back and takes Sonar's effect off.
fn claim(dir: &Path, aux: bool) -> io::Result<()> {
    device::settle()?;
    let [game, chat, media, aux_name, mic] = [presets::GAME, presets::CHAT, presets::MEDIA, presets::AUX, presets::MIC].map(name);
    let mut names = vec![&*game, &chat, &media, &mic];
    if aux {
        names.push(&aux_name);
    }
    match takeover::show(dir, &names, &game, &chat, &mic)? {
        0 => {}
        n => log!("switched on {n} channels"),
    }
    match takeover::take(dir)? {
        0 => {}
        n => log!("took Sonar's effect off {n} channels"),
    }
    heirs::remember(dir)
}

/// Channels that Windows should use by default and does not, though they are there. For sound any channel will do. `chosen` is
/// what `takeover::chosen` says. Without any default device there is nothing to tell.
fn astray(outputs: &[device::Device], inputs: &[device::Device], chosen: &[Vec<String>; 3]) -> Vec<u32> {
    let mic = mic::name();
    let past = |all: &[device::Device], is: &dyn Fn(&device::Device) -> u32, channel, chosen: &[String]| {
        let ours = |id: &String| all.iter().any(|d| d.id == *id && is(d) != 0);
        all.iter().any(|d| is(d) == channel) && !chosen.iter().all(ours)
    };
    let input = |d: &device::Device| if d.name == mic { presets::MIC } else { 0 };
    let [programs, calls, recording] = chosen;
    [
        (presets::GAME, past(outputs, &number, presets::GAME, programs)),
        (presets::CHAT, past(outputs, &number, presets::CHAT, calls)),
        (presets::MIC, past(inputs, &input, presets::MIC, recording)),
    ]
    .into_iter()
    .filter_map(|(channel, past)| past.then_some(channel))
    .collect()
}

/// Gives everything back: Sonar's effect, and the channels as they were. COM must be ready on this thread.
pub fn give_back(dir: &Path) {
    settle();
    match takeover::give_back(dir) {
        Ok(n) => log!("Sonar's effect is back on {n} channels"),
        Err(e) => log!("Sonar's effect did not come back: {e}"),
    }
    processes::doubt(); // rare, and a wrong answer hides channels that are in use
    match takeover::hide(dir, switcher::sonar_runs() && !device::own()) {
        Ok(n) => log!("hid {n} channels again"),
        Err(e) => log!("cannot hide the channels again: {e}"),
    }
}

/// When to look after the channels: once it has been calm for a moment, or when it does not get calm. Monitors that switch on
/// or off can ring for many seconds.
#[derive(Default)]
struct Due(Option<(Instant, Instant)>);

impl Due {
    /// GG hides its channels one after the other, so wait until it is done.
    const CALM: Duration = Duration::from_secs(1);
    const MOST: Duration = Duration::from_secs(2);

    fn ring(&mut self, now: Instant) {
        self.0 = Some((self.0.map_or(now, |(first, _)| first), now));
    }

    fn come(&mut self, now: Instant) -> bool {
        self.0
            .take_if(|(first, last)| now - *last >= Self::CALM || now - *first >= Self::MOST)
            .is_some()
    }
}

/// Notices when the channels stay away, as after an uninstall of GG, which takes their driver along.
#[derive(Default)]
struct Absence {
    seen: bool,
    since: Option<Instant>,
}

impl Absence {
    /// An update of GG takes the driver out and puts a new one in.
    const LONG: Duration = Duration::from_secs(15);

    fn over(&self, now: Instant) -> bool {
        self.since.is_some_and(|s| now - s >= Self::LONG)
    }

    /// True once for each time that they went, when that is long enough ago.
    fn look(&mut self, there: bool, now: Instant) -> bool {
        if there {
            (self.seen, self.since) = (true, None);
        } else if self.seen {
            self.since.get_or_insert(now);
        }
        let tell = self.over(now);
        if tell {
            (self.seen, self.since) = (false, None);
        }
        tell
    }
}

/// Whether Windows has any of the channels, switched on or not
fn exist() -> io::Result<bool> {
    Ok(device::list()?.iter().any(device::Device::is_virtual) || !device::hidden()?.is_empty())
}

/// The same, for a thread that has no COM yet
pub fn channels() -> bool {
    Com::new().is_ok_and(|_com| device::channels_ready().unwrap_or(false))
}

/// Watches that nobody closes the channels. Ends when it goes.
struct Keeper {
    stop: Arc<AtomicBool>,
    aux: Arc<AtomicBool>,
    /// See `astray`, as it was at the last look
    astray: Arc<Mutex<Vec<u32>>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Keeper {
    fn start(dir: &Path, aux: bool, problem: Arc<Mutex<Option<String>>>) -> Self {
        let (stop, aux) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(aux)));
        let astray = Arc::<Mutex<Vec<u32>>>::default();
        let (dir, s, a, e) = (dir.to_path_buf(), stop.clone(), aux.clone(), astray.clone());
        let thread = rustysteel_common::named("channels", move || {
            if let Err(e) = Com::new().and_then(|_com| Self::watch(&dir, &s, &a, &problem, &e)) {
                log!("channels: {e}");
            }
        });
        Self {
            stop,
            aux,
            astray,
            thread: Some(thread),
        }
    }

    fn watch(dir: &Path, stop: &AtomicBool, aux: &AtomicBool, problem: &Mutex<Option<String>>, away: &Mutex<Vec<u32>>) -> windows::core::Result<()> {
        let Some(mut watch) = Watch::patient(|| stop.load(SeqCst)) else {
            return Ok(());
        };
        let mut due = Due::default();
        let mut absence = Absence::default();
        let mut said = String::new();
        while !stop.load(SeqCst) {
            if watch.changed() {
                due.ring(Instant::now());
            }
            let come = due.come(Instant::now());
            if come {
                let e = claim(dir, aux.load(SeqCst)).err().map(|e| e.to_string()).unwrap_or_default();
                if e != said && !e.is_empty() {
                    log!("cannot bring the channels back: {e}");
                }
                if e.is_empty() {
                    *problem.lock().unwrap_or_else(|e| e.into_inner()) = None;
                }
                said = e;
                let now = device::list().and_then(|outputs| Ok(self::astray(&outputs, &device::inputs()?, &takeover::chosen())));
                *away.lock().unwrap_or_else(|e| e.into_inner()) = now.unwrap_or_default();
            }
            let look = come || absence.over(Instant::now());
            if look && exist().is_ok_and(|there| absence.look(there, Instant::now())) {
                log!("the channels are gone");
                let told = ipc::connect(&ipc::pipe_name(), Duration::from_secs(1)).and_then(|mut main| {
                    main.ask(&ipc::Request::TellLocalized {
                        title: Message::new("native.audio.channels_gone", "The sound channels are gone", &[]),
                        detail: Message::new("native.audio.restore_channels", "Open RustySteel, and one button brings them back", &[]),
                    })
                });
                if let Err(e) = told {
                    log!("cannot say so: {e}");
                }
            }
            std::thread::park_timeout(Duration::from_millis(500));
        }
        Ok(())
    }
}

impl Drop for Keeper {
    fn drop(&mut self) {
        self.stop.store(true, SeqCst);
        if let Some(t) = self.thread.take() {
            t.thread().unpark();
            let _ = t.join();
        }
    }
}

/// Plays the test sounds of the speakers, on a thread of its own. The test ends when `stop` is set.
pub fn test_speakers(channel: u32, stop: Arc<AtomicBool>) -> io::Result<()> {
    let id = {
        let _com = Com::new()?;
        endpoint(channel)?
    };
    rustysteel_common::named("speaker test", move || {
        let played = Com::new().and_then(|_com| tones::play(&id, tones::QUIET, &stop));
        if let Err(e) = played {
            log!("speaker test: {e}");
        }
    });
    Ok(())
}

pub fn inputs() -> io::Result<Response> {
    input_list(true)
}

/// Clip sources include virtual processed microphones as well as physical ones.
pub fn clip_inputs() -> io::Result<Response> {
    input_list(false)
}

fn input_list(real_only: bool) -> io::Result<Response> {
    let _com = Com::new()?;
    let devices = device::inputs()?.into_iter().filter(|d| !real_only || d.is_real());
    Ok(Response::Inputs {
        inputs: devices.map(|d| (d.id, format!("{} ({})", d.name, d.adapter))).collect(),
    })
}

pub fn outputs() -> io::Result<Response> {
    let _com = Com::new()?;
    let real = device::list()?.into_iter().filter(|d| d.is_real());
    Ok(Response::Outputs {
        outputs: real.map(|d| (d.id, format!("{} ({})", d.name, d.adapter))).collect(),
        heads: head::names(),
        hidden: device::hidden()?.iter().map(number).filter(|n| *n != 0).collect(),
    })
}

/// Endpoint id of a channel. COM must be ready on this thread.
pub fn endpoint(channel: u32) -> io::Result<String> {
    // For the microphone this is the end that we play into, so its volume works like that of the others.
    let name = name(channel);
    let found = device::list()?.into_iter().find(|d| d.part().is_some() && d.name == name);
    found
        .map(|d| d.id)
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, format!("channel {channel} is not there")))
}

/// The virtual channels as the mixer last found them. Finding them costs far more than reading them, so that happens only
/// when Windows says that a device came, went or changed. Belongs to one thread.
#[derive(Default)]
pub struct Gauges {
    // Before `com`, because the first field goes first.
    open: Vec<(usize, u32, Dial)>,
    watch: Option<Watch>,
    com: Option<Com>,
}

impl Gauges {
    fn look(&mut self) -> io::Result<()> {
        if self.com.is_none() {
            self.com = Some(Com::new()?);
        }
        let watch = match &mut self.watch {
            Some(w) => w,
            None => self.watch.insert(Watch::new()?),
        };
        if !watch.changed() {
            return Ok(());
        }
        let found = self.find();
        if let (Err(_), Some(w)) = (&found, &mut self.watch) {
            w.doubt();
        }
        found
    }

    fn find(&mut self) -> io::Result<()> {
        self.open.clear();
        let all = device::list()?;
        for (i, channel) in PARTS.iter().map(|p| p.1).chain([presets::MIC]).enumerate() {
            let name = name(channel);
            if let Some(d) = all.iter().find(|d| d.part().is_some() && d.name == name) {
                self.open.push((i, channel, Dial::new(&d.id)?));
            }
        }
        Ok(())
    }
}

pub struct Sound {
    dir: PathBuf,
    /// Why the channels are not ours. The keeper clears it when it gets them after all.
    problem: Arc<Mutex<Option<String>>>,
    presets: PathBuf,
    engine: Option<Engine>,
    mic: Option<Mic>,
    keeper: Option<Keeper>,
    /// Filters in use. The same settings give the same filters, so an equaliser change does not touch surround.
    filters: Vec<(Settings, Arc<Filters>)>,
    board: Board,
    #[cfg(test)]
    test_mic: Option<Queue>,
    /// Plays what `audition` gets, whatever the soundboard is set to
    fitting: Board,
    /// The microphone is recorded as it is, to find what suits the voice.
    tuning: bool,
    analysing: bool,
    tune_generation: u64,
    tune_route: Option<TuneRoute>,
    candidate: Option<TuneReview>,
    studio_active: bool,
    /// Why that found nothing
    untuned: Option<String>,
    /// How loud the user wants the soundboard, before Master
    own: f32,
    /// Outputs and microphones that Windows used before the channels
    usual: (Vec<String>, Vec<String>),
}

impl Sound {
    pub fn new(dir: &Path) -> Self {
        Self {
            dir: dir.into(),
            problem: Arc::default(),
            presets: dir.join("presets"),
            engine: None,
            mic: None,
            keeper: None,
            filters: vec![],
            board: Board::default(),
            #[cfg(test)]
            test_mic: None,
            fitting: Board::default(),
            tuning: false,
            analysing: false,
            tune_generation: 0,
            tune_route: None,
            candidate: None,
            studio_active: false,
            untuned: None,
            own: 0.0,
            usual: Default::default(),
        }
    }

    /// A copy for tests that plays nothing must not move the volumes of this PC either.
    fn hands_off(&self) -> bool {
        self.engine.is_none() && !rustysteel_common::instance().is_empty()
    }

    fn mic_board(&self) -> Option<&Queue> {
        #[cfg(test)]
        if let Some(q) = &self.test_mic {
            return Some(q);
        }
        self.mic.as_ref().map(Mic::board)
    }

    fn mic_used(&self) -> bool {
        #[cfg(test)]
        if self.test_mic.is_some() {
            return true;
        }
        self.mic.as_ref().is_some_and(Mic::used)
    }

    fn mic_listening(&self) -> bool {
        #[cfg(test)]
        if self.test_mic.is_some() {
            return false;
        }
        self.mic.as_ref().is_some_and(Mic::listening)
    }

    #[cfg(test)]
    pub fn with_test_board(&mut self) {
        self.board = Board::silent();
        self.board.set_gain(1.0);
        let mic = Queue::default();
        mic.set_gain(1.0);
        self.test_mic = Some(mic);
    }

    #[cfg(test)]
    pub fn own_queue(&self) -> &Queue {
        self.board.own()
    }

    #[cfg(test)]
    pub fn mic_queue(&self) -> Option<&Queue> {
        self.mic_board()
    }

    pub fn set_board(&mut self, config: &config::Config) {
        self.own = within(config.board.own, 1.0);
        let s = &config.sound;
        let outputs = Choice {
            usual: self.usual.0.clone(),
            wanted: s.outputs.clone(),
            excluded: s.excluded.clone(),
            strict: !s.fallback,
        };
        self.fitting.set(outputs.clone(), heard(s));
        self.board.set(outputs, self.own * heard(s));
        if let Some(m) = self.mic_board() {
            m.set_gain(within(config.board.mic, 1.0));
        }
    }

    /// Stops one sound if it already plays.
    pub fn stop_if_playing(&self, id: &str) -> bool {
        self.tidy();
        let mic = self.mic_board();
        if self.board.now(mic).iter().any(|p| p.0 == id) {
            self.board.stop(Some(id), mic);
            return true;
        }
        false
    }

    pub fn load(&self, id: &str) -> io::Result<Vec<[i16; 2]>> {
        let path = board::path(&self.dir, id).ok_or_else(|| io::Error::other("this sound has no file"))?;
        board::read(&path)
    }

    /// Starts a loaded sound. `quiet` keeps it out of the microphone.
    pub fn start(&self, noise: &config::Noise, board: &config::Board, sound: Vec<[i16; 2]>, quiet: bool) {
        if !board.overlap {
            self.stop_sounds();
        }
        let gain = within(noise.volume, 4.0) * if board.even { within(noise.even, 16.0) } else { 1.0 };
        let into = self.mic_board().filter(|_| !quiet && self.mic_used());
        // Who hears the own voice hears the sound in it.
        let heard = into.is_none_or(|_| !self.mic_listening());
        self.board.play(&noise.id, sound, gain, into, heard);
    }

    /// Plays only to the user, and only one at a time.
    pub fn audition(&self, sound: Option<Vec<[i16; 2]>>) {
        self.fitting.stop(None, None);
        if let Some(s) = sound {
            self.fitting.play("fitting", s, 1.0, None, true);
        }
    }

    /// Stops one sound of the soundboard, if it plays.
    pub fn stop_sound(&self, id: &str) {
        self.board.stop(Some(id), self.mic_board());
    }

    pub fn stop_sounds(&self) {
        self.board.stop(None, self.mic_board());
    }

    pub fn board(&self) -> Response {
        Response::Board {
            playing: self.board.now(self.mic_board()),
            used: self.mic_used(),
        }
    }

    /// Device that the Game channel plays on, while we play the channels
    pub fn game_output(&self) -> Option<String> {
        let s = self.engine.as_ref()?.stats();
        let game = PARTS.iter().position(|p| p.1 == presets::GAME)?;
        s.outputs.into_iter().find(|(i, _)| *i == game).map(|(_, id)| id).or(s.output)
    }

    /// Frees sounds that have ended.
    pub fn tidy(&self) {
        self.board.tidy();
        self.fitting.tidy();
        if let Some(m) = self.mic_board() {
            if self.mic_used() {
                m.tidy();
            } else {
                // Nobody reads it any more, so what is in there would seem to play for ever.
                m.clear();
            }
        }
    }

    pub fn apply(&mut self, config: &config::Sound) {
        if !config.enabled {
            return self.stop();
        }
        if self.tune_route.as_ref().is_some_and(|r| *r != TuneRoute::new(config)) {
            self.cancel_tune();
            self.untuned = Some("The microphone settings changed. Please tune again.".into());
        }
        let mut config = config.clone();
        let mut used = vec![];
        // Before any name of a device is needed
        settle();
        let channels: Vec<Channel> = PARTS
            .iter()
            .map(|(part, number)| {
                let c = channel(&mut config, *number).cloned().unwrap_or_default();
                Channel {
                    name: device::channel(part),
                    plan: self.plan(part, &c.preset, &config.head, chat_mix(config.chat_mix, *number), &mut used),
                    output: c.output,
                    own_volume: config.take_over,
                }
            })
            .collect();
        self.filters = used;
        if let Some(k) = &self.keeper {
            k.aux.store(config.with_aux, SeqCst);
        } else if config.take_over {
            // Before the engine and the microphone, which look for the channels at once.
            let problem = Com::new()
                .map_err(io::Error::from)
                .and_then(|_com| claim(&self.dir, config.with_aux))
                .err()
                .map(|e| e.to_string());
            if let Some(e) = &problem {
                log!("Sonar's effect is still on: {e}");
            }
            self.problem = Arc::new(Mutex::new(problem));
            self.keeper = Some(Keeper::start(&self.dir, config.with_aux, self.problem.clone()));
        }
        // Now it is written down what was there before the channels.
        if let Ok(_com) = Com::new() {
            self.usual = takeover::before(&self.dir);
        }
        let outputs = Choice {
            wanted: config.outputs.clone(),
            excluded: config.excluded.clone(),
            usual: self.usual.0.clone(),
            strict: !config.fallback,
        };
        let inputs = Choice {
            wanted: config.inputs.clone(),
            excluded: config.excluded_inputs.clone(),
            usual: self.usual.1.clone(),
            strict: !config.fallback,
        };
        let voice = self.own_voice(&config);
        self.studio_active = voice.studio.is_some();
        match &self.mic {
            Some(m) => {
                m.compatibility(config.mic_compatibility);
                m.set_devices(inputs, outputs.clone());
                m.set(voice);
            }
            None => self.mic = Some(Mic::start_with_mode(voice, inputs, outputs.clone(), config.mic_compatibility)),
        }
        if let Some(m) = &self.mic {
            m.raw(config.mic_raw);
        }
        match &self.engine {
            Some(e) => {
                e.set(channels, outputs);
                e.set_master(master(&config));
            }
            None => {
                self.engine = Some(Engine::start(channels, outputs, master(&config)));
            }
        }
        if let Some(e) = &self.engine {
            e.set_ceiling(if config.take_over { config.master } else { 1.0 });
        }
    }

    /// A preset that cannot be read leaves the sound as it is: better plain than silent.
    fn plan(&self, name: &str, id: &str, head: &str, gain: f64, used: &mut Vec<(Settings, Arc<Filters>)>) -> Plan {
        let plain = Plan { gain, ..Plan::default() };
        if id.is_empty() {
            return plain;
        }
        let preset = match presets::load(&self.presets, id) {
            Ok(p) => p,
            Err(e) => {
                log!("{name}: preset {id}: {e}");
                return plain;
            }
        };
        let base = Settings {
            head: head.into(),
            ..Settings::default()
        };
        let filters = surround_settings(&preset, &base).and_then(|s| {
            let known = used.iter().chain(&self.filters).find(|(k, _)| *k == s).map(|(_, f)| f.clone());
            let f = known.or_else(|| Filters::new(&s).map(Arc::new));
            match &f {
                Some(f) => used.push((s, f.clone())),
                None => log!("{name}: no head called {head}"),
            }
            f
        });
        Plan::new(&preset, filters, gain)
    }

    /// What to do with the microphone. As with the other channels, plain is better than silent.
    fn voice(&self, id: &str) -> voice::Plan {
        let plain = voice::Plan {
            settings: voice::Settings::OFF,
            bands: Plan::default().bands,
            gain: 1.0,
            echo: false,
            changer: None,
            polish: polish::Settings::OFF,
            studio: None,
        };
        if id.is_empty() {
            return plain;
        }
        presets::load(&self.presets, id).map_or_else(
            |e| {
                log!("microphone: preset {id}: {e}");
                plain
            },
            |p| voice::Plan::new(&p, 1.0),
        )
    }

    /// The microphone with everything that the user has chosen for it
    fn own_voice(&self, config: &config::Sound) -> voice::Plan {
        let plan = self.voice(&config.mic.preset);
        if self.tuning {
            // The microphone itself, so that the taste of the preset does not count as a fault of it
            return voice::Plan {
                bands: Plan::default().bands,
                ..plan
            };
        }
        let s = &config.studio;
        let boost = Some(config.mic_boost).filter(|b| b.is_finite()).unwrap_or_default();
        voice::Plan {
            gain: db(boost.clamp(0.0, 30.0)) as f32,
            changer: changed(&config.voice),
            polish: polish::Settings {
                sharp: s.sharp,
                plosive: s.plosive,
                level: s.level,
            },
            studio: s
                .found
                .as_ref()
                .filter(|_| s.on)
                .and_then(|f| Studio::deserialize(f).ok())
                .filter(sound_of),
            ..plan
        }
    }

    /// Starts to record for `analyse`.
    pub fn tune(&mut self, config: &config::Sound) -> io::Result<u64> {
        let m = self
            .mic
            .as_ref()
            .ok_or_else(|| io::Error::other("the sound does not go through RustySteel"))?;
        if self.tuning || self.analysing || self.candidate.is_some() || m.stats().test != Test::Idle {
            return Err(io::Error::other("Finish the current voice test first."));
        }
        self.tune_generation = self.tune_generation.wrapping_add(1);
        self.tune_route = Some(TuneRoute::new(config));
        (self.tuning, self.untuned) = (true, None);
        self.studio_active = false;
        let plan = self.own_voice(config);
        if let Some(m) = &self.mic {
            m.set(plan);
            m.record_tuning();
        }
        Ok(self.tune_generation)
    }

    /// The recording for this generation still goes on.
    pub fn tuning(&self, generation: u64) -> bool {
        generation == self.tune_generation && self.tuning && self.mic.as_ref().is_some_and(|m| m.stats().test == Test::Recording)
    }

    /// End recording, restore the live plan before analysis, and hand off the sample.
    pub fn tuned(&mut self, generation: u64) -> Option<io::Result<(String, Vec<f32>)>> {
        if self.tune_generation != generation || !self.tuning {
            return None;
        }
        self.tuning = false;
        self.analysing = true;
        Some((|| {
            let m = self.mic.as_ref().ok_or_else(|| io::Error::other("the sound was switched off"))?;
            m.test(Test::Idle);
            let problem = m.stats().problem;
            let clipped = m.cut_off();
            let tape = m.take_tuning_tape();
            match problem {
                Some(p) => Err(io::Error::other(p)),
                None if clipped => Err(io::Error::other(studio::Problem::Clipped.to_string())),
                None => tape,
            }
        })())
    }

    pub fn complete_tune(&mut self, generation: u64, result: io::Result<(String, Vec<f32>, serde_json::Value)>) {
        // A cancelled, superseded, or disconnected test can never publish a stale result.
        if self.tune_generation != generation || !self.analysing {
            return;
        }
        self.analysing = false;
        match (result, self.tune_route.clone()) {
            (Ok((input, tape, found)), Some(route)) => {
                self.candidate = Some(TuneReview {
                    generation,
                    route,
                    input,
                    tape,
                    found,
                });
                self.untuned = None;
            }
            (Err(e), _) => {
                self.tune_route = None;
                self.untuned = Some(e.to_string());
            }
            _ => self.tune_route = None,
        }
    }

    /// Stop/forget an unfinished or unapplied tune; returns true if the live plan needs restoring.
    pub fn cancel_tune(&mut self) -> bool {
        let restore = self.tuning;
        if restore || self.analysing || self.candidate.is_some() {
            self.tune_generation = self.tune_generation.wrapping_add(1);
            self.tuning = false;
            self.analysing = false;
            self.tune_route = None;
            self.candidate = None;
            self.untuned = None;
            if let Some(m) = &self.mic {
                m.test(Test::Idle);
                if restore {
                    let _ = m.take_tuning_tape();
                }
            }
        }
        restore
    }

    pub fn finish_tune_sample(&self, generation: u64) -> io::Result<()> {
        if self.tune_generation != generation {
            return Err(io::Error::other("This voice tuning is no longer available."));
        }
        if self.tuning {
            if let Some(m) = &self.mic {
                m.test(Test::Idle);
            }
        }
        Ok(())
    }

    /// Leaving the panel cancels unfinished sampling, but preserves a finished correction for review.
    pub fn leave_tune(&mut self, generation: u64, discard: bool) -> bool {
        if self.tune_generation != generation {
            return false;
        }
        if discard || self.tuning || self.analysing {
            return self.cancel_tune();
        }
        if self.candidate.is_some() {
            if let Some(m) = &self.mic {
                m.test(Test::Idle);
            }
        }
        false
    }

    pub fn stop_preview(&self, generation: u64) -> io::Result<()> {
        if self.candidate.as_ref().is_none_or(|r| r.generation != generation) {
            return Err(io::Error::other("This voice tuning is no longer available."));
        }
        if let Some(m) = &self.mic {
            m.test(Test::Idle);
        }
        Ok(())
    }

    fn review(&self, generation: u64, config: &config::Sound) -> io::Result<&TuneReview> {
        let r = self
            .candidate
            .as_ref()
            .filter(|r| r.generation == generation)
            .ok_or_else(|| io::Error::other("This voice tuning is no longer available."))?;
        if !config.enabled || r.route != TuneRoute::new(config) {
            return Err(io::Error::other("The microphone settings changed. Please tune again."));
        }
        let _com = Com::new()?;
        let available = device::inputs()?;
        let choice = Choice {
            wanted: config.inputs.clone(),
            excluded: config.excluded_inputs.clone(),
            usual: self.usual.1.clone(),
            strict: !config.fallback,
        };
        if device::pick(&available, &choice).is_none_or(|d| d.id != r.input) {
            return Err(io::Error::other("The microphone changed. Please tune again."));
        }
        Ok(r)
    }

    pub fn preview_tune(&self, generation: u64, config: &config::Sound, after: bool) -> io::Result<()> {
        let r = self.review(generation, config)?;
        let m = self.mic.as_ref().ok_or_else(|| io::Error::other("the sound was switched off"))?;
        if m.stats().test != Test::Idle {
            return Err(io::Error::other("Finish the current voice test first."));
        }
        if m.listening() {
            return Err(io::Error::other("Turn off Hear yourself before comparing the sample."));
        }
        // Both choices use the same local test sample. Retuning compares the saved correction
        // with the candidate, not a second application of the preset's dynamics.
        let saved = &config.studio;
        let current = saved
            .found
            .as_ref()
            .filter(|f| saved.on && Studio::deserialize(*f).ok().as_ref().is_some_and(sound_of));
        let found = if after { Some(&r.found) } else { current };
        let samples = match found {
            Some(f) => correction_preview(&r.tape, f)?,
            None => r.tape.clone(),
        };
        m.play_sample(samples);
        Ok(())
    }

    pub fn discard_tune(&mut self, generation: u64) -> io::Result<()> {
        if self.candidate.as_ref().is_none_or(|r| r.generation != generation) {
            return Err(io::Error::other("This voice tuning is no longer available."));
        }
        self.cancel_tune();
        Ok(())
    }

    pub fn take_review(&mut self, generation: u64, config: &config::Sound) -> io::Result<TuneReview> {
        self.review(generation, config)?;
        if let Some(m) = &self.mic {
            m.test(Test::Idle);
        }
        self.tune_route = None;
        Ok(self.candidate.take().expect("verified review"))
    }

    pub fn restore_review(&mut self, r: TuneReview, config: &config::Sound) {
        if self.tune_generation == r.generation && self.candidate.is_none() && r.route == TuneRoute::new(config) {
            self.tune_route = Some(r.route.clone());
            self.candidate = Some(r);
        }
    }

    pub fn mic(&self, action: MicAction) -> io::Result<()> {
        let m = self
            .mic
            .as_ref()
            .ok_or_else(|| io::Error::other("the sound does not go through RustySteel"))?;
        if matches!(action, MicAction::Record | MicAction::Play | MicAction::Stop) && (self.tuning || self.analysing || self.candidate.is_some()) {
            return Err(io::Error::other("Finish the voice tuning first."));
        }
        if action == MicAction::Listen && self.candidate.is_some() && m.stats().test == Test::Playing {
            return Err(io::Error::other("Finish the tuning sample preview first."));
        }
        match action {
            MicAction::Record => m.test(Test::Recording),
            MicAction::Play => m.test(Test::Playing),
            MicAction::Stop => m.test(Test::Idle),
            MicAction::Listen => m.listen(true),
            MicAction::Deafen => m.listen(false),
            MicAction::Tune => {} // needs the settings, see `App::tune`
        }
        Ok(())
    }

    /// Makes the channels the default devices of Windows. Only when the user asks for it.
    pub fn set_defaults(&self) -> io::Result<()> {
        let k = self.keeper.as_ref();
        let k = k.ok_or_else(|| io::Error::other("the sound does not go through RustySteel"))?;
        let _com = Com::new()?;
        takeover::set_defaults(&self.dir, &name(presets::GAME), &name(presets::CHAT), &mic::name())?;
        k.astray.lock().unwrap_or_else(|e| e.into_inner()).clear(); // the next look comes a second later
        Ok(())
    }

    pub fn stop(&mut self) {
        self.cancel_tune();
        self.studio_active = false;
        self.keeper = None;
        self.engine = None;
        self.mic = None;
        self.filters.clear();
        self.problem = Arc::default();
        if takeover::taken(&self.dir) {
            match Com::new() {
                Ok(_com) => give_back(&self.dir),
                Err(e) => log!("Sonar's effect did not come back: {e}"),
            }
        }
    }

    pub fn set_master(&self, config: &config::Sound) {
        self.fitting.set_gain(heard(config));
        self.board.set_gain(self.own * heard(config));
        if let Some(e) = &self.engine {
            e.set_master(master(config));
            e.set_ceiling(if config.take_over { config.master } else { 1.0 });
        }
    }

    pub fn set_volume(&self, channel: u32, volume: f32) -> io::Result<()> {
        if self.hands_off() {
            return Ok(());
        }
        let _com = Com::new()?;
        Ok(device::set_volume(&endpoint(channel)?, volume)?)
    }

    /// Scale each current playback level once. The input channel has its own control.
    pub fn follow_master(&self, from: f32, to: f32, take_over: bool) -> io::Result<()> {
        if self.hands_off() {
            return Ok(());
        }
        let _com = Com::new()?;
        let devices = device::list()?;
        // Read the whole set before changing any level. A device going away
        // during the read must not leave Master and the other strips out of sync.
        let levels = PARTS
            .iter()
            .filter_map(|&(_, channel)| devices.iter().find(|d| number(d) == channel))
            .map(|d| device::volume(&d.id).map(|(volume, _, _)| (d.id.as_str(), volume)))
            .collect::<windows::core::Result<Vec<_>>>()?;
        scale_playback(
            &levels,
            from,
            to,
            |limit| {
                if let Some(e) = self.engine.as_ref().filter(|_| take_over) {
                    e.set_ceiling(limit);
                }
            },
            |id, v| Ok(device::set_volume(id, v)?),
        )
    }

    /// Switches the channels on, and puts all but the microphone on one volume.
    pub fn level(&self, volume: f32, aux: bool) -> io::Result<()> {
        if self.hands_off() {
            return Ok(());
        }
        let _com = Com::new()?;
        claim(&self.dir, aux)?;
        for d in device::list()?.iter().filter(|d| number(d) != 0) {
            device::set_volume(&d.id, volume)?;
        }
        Ok(())
    }

    /// Number, volume and mute of every channel that is on
    pub fn levels(&self) -> Vec<(u32, f32, bool)> {
        let _com = Com::new();
        let of = |channel| {
            let (volume, _, muted) = device::volume(&endpoint(channel).ok()?).ok()?;
            Some((channel, volume, muted))
        };
        PARTS.iter().map(|p| p.1).chain([presets::MIC]).filter_map(of).collect()
    }

    /// Let a single channel raise Master without scaling its peers.
    pub fn set_playback(&self, channel: u32, volume: f32, master: f32, take_over: bool) -> io::Result<f32> {
        if self.hands_off() {
            return Ok(master);
        }
        individual_playback(
            channel,
            volume,
            master,
            |limit| {
                if let Some(engine) = self.engine.as_ref().filter(|_| take_over) {
                    engine.set_ceiling(limit);
                }
            },
            |n, v| self.set_volume(n, v),
        )
    }

    /// Volume and mute of a channel, as on its slider
    pub fn volume(&self, channel: u32) -> io::Result<(f32, bool)> {
        let _com = Com::new()?;
        let (volume, _, muted) = device::volume(&endpoint(channel)?)?;
        Ok((volume, muted))
    }

    pub fn set_mute(&self, channel: u32, muted: bool) -> io::Result<()> {
        if self.hands_off() {
            return Ok(());
        }
        let _com = Com::new()?;
        Ok(device::set_mute(&endpoint(channel)?, muted)?)
    }

    /// `direct` is the loudest sample of the programs that go past the mixer.
    pub fn mixer(&self, config: &config::Sound, gauges: &mut Gauges, direct: f32) -> io::Result<Response> {
        gauges.look()?;
        let peaks = self.engine.as_ref().map(Engine::peaks).unwrap_or_default();
        let peak = |i: usize| peaks.get(i).copied().unwrap_or_default();
        let loudest = |sides: [f32; 2]| sides[0].max(sides[1]);
        let mut strips = vec![Strip {
            channel: 0,
            volume: config.master,
            muted: config.master_muted,
            peak: loudest(peak(0)),
            sides: peak(0),
        }];
        for (i, channel, gauge) in &gauges.open {
            let Ok((volume, muted)) = gauge.volume() else {
                // It has just gone. The next look sorts that out.
                if let Some(w) = &mut gauges.watch {
                    w.doubt();
                }
                continue;
            };
            // While Sonar does the work, Windows' own meter still shows what comes in.
            let sides = if let Some(m) = self.mic.as_ref().filter(|_| *channel == presets::MIC) {
                [m.peak(); 2]
            } else if self.engine.is_some() {
                let direct = if *channel == presets::GAME { direct } else { 0.0 };
                peak(i + 1).map(|p| p.max(direct))
            } else {
                [gauge.peak().unwrap_or_default(); 2]
            };
            strips.push(Strip {
                channel: *channel,
                volume,
                muted,
                peak: loudest(sides),
                sides,
            });
        }
        Ok(Response::Mixer { strips })
    }

    pub fn preset_dir(&self) -> PathBuf {
        self.presets.clone()
    }

    pub fn presets(dir: &Path, channel: u32) -> io::Result<Response> {
        let entry = |(id, s): (String, presets::Stored)| PresetEntry {
            id,
            name: s.name,
            favourite: s.favourite,
            built_in: s.built_in,
            changed: s.original.is_some(),
            // Tenths of a dB are plenty for a small picture.
            curve: curve(&s.data, SMALL_CURVE)
                .unwrap_or_default()
                .iter()
                .map(|g| (g * 10.0).round() as f32 / 10.0)
                .collect(),
        };
        Ok(Response::Presets {
            presets: presets::list(dir, channel)?.into_iter().map(entry).collect(),
        })
    }

    pub fn preset(&self, id: &str) -> io::Result<Response> {
        let stored = presets::read(&self.presets, id)?;
        Ok(Response::Preset {
            curve: curve(&stored.data, CURVE)?,
            changed: stored.original.is_some(),
            original: stored.original,
            data: stored.data,
        })
    }

    pub fn name(&self, id: &str) -> String {
        presets::read(&self.presets, id).map(|s| s.name).unwrap_or_default()
    }

    pub fn save_preset(&self, id: &str, data: serde_json::Value) -> io::Result<()> {
        presets::save(&self.presets, id, data)
    }

    pub fn edit(&self, id: &str, name: Option<String>, favourite: Option<bool>) -> io::Result<()> {
        presets::edit(&self.presets, id, name, favourite)
    }

    pub fn copy(&self, id: &str, name: &str) -> io::Result<Response> {
        Ok(Response::Copied {
            id: presets::copy(&self.presets, id, name)?,
        })
    }

    pub fn add(&self, name: &str, channel: u32, data: serde_json::Value) -> io::Result<Response> {
        Ok(Response::Copied {
            id: presets::add(&self.presets, name, channel, data)?,
        })
    }

    pub fn check_delete(&self, id: &str) -> io::Result<()> {
        presets::check_delete(&self.presets, id)
    }

    pub fn delete(&self, id: &str) -> io::Result<()> {
        presets::delete(&self.presets, id)
    }

    pub fn reset_preset(&self, id: &str) -> io::Result<()> {
        presets::reset(&self.presets, id)
    }

    pub fn status(&self) -> Option<ipc::Sound> {
        self.engine.as_ref().map(|e| {
            let s = e.stats();
            let mic = self.mic.as_ref().map(|m| {
                let s = m.stats();
                ipc::Mic {
                    input: s.input,
                    problem: s.problem,
                    echo_reference_failed: s.echo_reference_failed,
                    recording: s.test == Test::Recording,
                    playing: s.test == Test::Playing,
                    listening: m.listening(),
                    recorded: s.recorded,
                    tuning: self.tuning,
                    analysing: self.analysing,
                    tune_generation: (self.tuning || self.analysing || self.candidate.is_some()).then_some(self.tune_generation),
                    studio_active: self.studio_active,
                    candidate: self.candidate.as_ref().map(|r| ipc::TuneCandidate {
                        generation: r.generation,
                        found: r.found.clone(),
                    }),
                    untuned: self.untuned.clone(),
                }
            });
            ipc::Sound {
                mic: mic.unwrap_or_default(),
                output: s.output,
                outputs: s.outputs.into_iter().map(|(i, id)| (PARTS[i].1, id)).collect(),
                underruns: s.underruns,
                problem: self.problem.lock().unwrap_or_else(|e| e.into_inner()).clone(),
                astray: self
                    .keeper
                    .as_ref()
                    .map(|k| k.astray.lock().unwrap_or_else(|e| e.into_inner()).clone())
                    .unwrap_or_default(),
            }
        })
    }
}

/// Returning from zero starts all playback channels together.
fn scaled_level(now: f32, from: f32, to: f32) -> f32 {
    if from <= 0.0 {
        to
    } else {
        (now * to / from).clamp(0.0, 1.0)
    }
}

/// Change Master as a transaction: preserve the values before the first
/// endpoint write, and make a best-effort rollback if Windows rejects any.
fn scale_playback(
    levels: &[(&str, f32)],
    from: f32,
    to: f32,
    mut ceiling: impl FnMut(f32),
    mut write: impl FnMut(&str, f32) -> io::Result<()>,
) -> io::Result<()> {
    // The supervisor must not cap a newly raised endpoint before the
    // authoritative Master update. On a lower value it still has the old limit.
    if to > from {
        ceiling(to);
    }
    let mut changed = Vec::new();
    for &(id, previous) in levels {
        let next = scaled_level(previous, from, to);
        if next == previous {
            continue;
        }
        changed.push((id, previous));
        if let Err(e) = write(id, next) {
            for &(id, previous) in changed.iter().rev() {
                if let Err(rollback) = write(id, previous) {
                    log!("restoring playback endpoint level: {rollback}");
                }
            }
            if to > from {
                ceiling(from);
            }
            return Err(e);
        }
    }
    Ok(())
}

fn individual_playback(
    channel: u32,
    volume: f32,
    master: f32,
    mut ceiling: impl FnMut(f32),
    write: impl FnOnce(u32, f32) -> io::Result<()>,
) -> io::Result<f32> {
    // Relax the supervisor before the endpoint write. Roll back on failure.
    if volume > master {
        ceiling(volume);
    }
    if let Err(e) = write(channel, volume) {
        if volume > master {
            ceiling(master);
        }
        return Err(e);
    }
    Ok(master.max(volume))
}

/// Outputs with the next or previous device in front, or nothing when there is no other. `all` are the devices that may be used.
pub fn step(all: &[String], outputs: &[String], now: Option<&String>, next: bool) -> Option<Vec<String>> {
    let at = all.iter().position(|d| Some(d) == now);
    let to = match (at, next) {
        (Some(i), true) => (i + 1) % all.len(),
        (Some(i), false) => (i + all.len() - 1) % all.len(),
        (None, _) => 0,
    };
    let first = all.get(to).filter(|_| at != Some(to))?;
    Some(std::iter::once(first).chain(outputs.iter().filter(|o| *o != first)).cloned().collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn correction() -> serde_json::Value {
        serde_json::to_value(Studio {
            bands: [studio::Peak {
                hz: 1000.0,
                db: -2.0,
                q: 1.0,
            }; studio::BANDS],
            highpass: 80.0,
            gain: 8.7,
        })
        .unwrap()
    }

    #[test]
    fn tuning_review_applies_only_the_correction_and_requires_same_route() {
        let mut config = config::Sound {
            enabled: true,
            inputs: vec!["my mic".into()],
            mic: config::Channel {
                preset: "preset".into(),
                ..Default::default()
            },
            studio: config::Studio {
                on: false,
                found: Some(serde_json::json!({"old":true})),
                level: true,
                ..Default::default()
            },
            ..Default::default()
        };
        let before = config.clone();
        let r = TuneReview {
            generation: 1,
            route: TuneRoute::new(&config),
            input: "my mic".into(),
            tape: vec![0.0; 32],
            found: correction(),
        };
        let mut wrong = config.clone();
        wrong.inputs = vec!["another mic".into()];
        let wrong_before = wrong.clone();
        assert!(r.apply(&mut wrong).is_err());
        assert_eq!(wrong, wrong_before);
        r.apply(&mut config).unwrap();
        assert_eq!(config.studio.found, Some(correction()));
        assert!(config.studio.on);
        config.studio.found = before.studio.found.clone();
        config.studio.on = before.studio.on;
        assert_eq!(config, before);
    }

    #[test]
    fn discard_and_stale_workers_cannot_replace_saved_tuning() {
        let config = config::Sound {
            enabled: true,
            studio: config::Studio {
                on: true,
                found: Some(correction()),
                ..Default::default()
            },
            ..Default::default()
        };
        let before = config.clone();
        let mut sound = Sound::new(Path::new("unused"));
        let complete = || Ok(("mic".into(), vec![0.01; 20], correction()));
        sound.tune_generation = 1;
        sound.tune_route = Some(TuneRoute::new(&config));
        sound.analysing = true;
        sound.complete_tune(1, complete());
        assert!(sound.candidate.is_some());
        assert!(!sound.leave_tune(2, true)); // Stale request must not discard the new generation.
        assert!(!sound.leave_tune(1, false)); // Leaving review preserves the result.
        assert!(sound.candidate.is_some());
        assert!(sound.discard_tune(2).is_err());
        assert!(sound.candidate.is_some());
        sound.discard_tune(1).unwrap();
        assert!(sound.candidate.is_none());
        sound.complete_tune(1, complete());
        assert!(sound.candidate.is_none());
        assert_eq!(config, before);
        // Failure retains the original saved profile, and leaves no review.
        sound.tune_generation = 3;
        sound.tune_route = Some(TuneRoute::new(&config));
        sound.analysing = true;
        sound.complete_tune(3, Err(io::Error::other("analysis failed")));
        assert!(sound.candidate.is_none());
        assert_eq!(sound.untuned.as_deref(), Some("analysis failed"));
        assert_eq!(config, before);
        assert!(!sound.analysing);
    }

    #[test]
    fn candidate_preview_uses_same_sample_count_and_bounds_peaks() {
        let tape = (0..48_137).map(|n| ((n as f32) * 0.053).sin() * 0.45).collect::<Vec<_>>();
        let original = tape.clone();
        let preview = correction_preview(&tape, &correction()).unwrap();
        assert_eq!(tape, original);
        assert_eq!(preview.len(), tape.len());
        assert!(preview.iter().all(|v| v.is_finite() && v.abs() <= 1.0));
        assert_ne!(preview, tape);
        assert!(correction_preview(&tape, &serde_json::json!({"gain":100})).is_err());
    }

    #[test]
    fn a_failed_save_can_restore_only_the_current_candidate() {
        let config = config::Sound::default();
        let mut sound = Sound::new(Path::new("unused"));
        sound.tune_generation = 2;
        let review = |generation| TuneReview {
            generation,
            route: TuneRoute::new(&config),
            input: "mic".into(),
            tape: vec![],
            found: correction(),
        };
        sound.restore_review(review(1), &config);
        assert!(sound.candidate.is_none());
        sound.restore_review(review(2), &config);
        assert_eq!(sound.candidate.as_ref().unwrap().generation, 2);
        let mut changed = config.clone();
        changed.inputs.push("other".into());
        sound.cancel_tune();
        sound.restore_review(review(3), &changed);
        assert!(sound.candidate.is_none());
    }

    #[test]
    fn chat_mix_only_turns_down() {
        let both = |m| (chat_mix(m, presets::GAME), chat_mix(m, presets::CHAT), chat_mix(m, presets::MEDIA));
        assert_eq!(both(0.0), (1.0, 1.0, 1.0));
        assert_eq!(both(1.0), (0.0, 1.0, 1.0));
        assert_eq!(both(-1.0), (1.0, 0.0, 1.0));
        assert!((0.2..0.4).contains(&both(0.5).0));
    }

    #[test]
    fn one_key_for_all_channels_becomes_ours() {
        let mut keys: BTreeMap<u32, String> = [59, 61, 63, 65].map(|n| (n, "Alt+BracketLeft".to_string())).into();
        keys.insert(12, "F9".into());
        let mut s = config::Sound::default();
        take_hotkeys(&mut s, &keys);
        assert_eq!(
            (s.previous_output.as_str(), s.game.previous_output.as_str(), s.chat.mute.as_str()),
            ("Alt+BracketLeft", "", "F9")
        );
        keys.insert(61, "F8".into());
        let mut s = config::Sound::default();
        take_hotkeys(&mut s, &keys);
        assert_eq!((s.previous_output.as_str(), s.chat.previous_output.as_str()), ("", "F8"));
    }

    #[test]
    fn exclusions_come_once_and_never_take_a_chosen_device() {
        let ids = |all: &[&str]| all.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let mut s = config::Sound {
            outputs: ids(&["headset", "pad"]),
            ..Default::default()
        };
        s.chat.output = "tv".into();
        take_exclusions(&mut s, (ids(&["headset", "pad", "tv"]), ids(&["pad mic"])));
        assert_eq!((&s.excluded, &s.excluded_inputs), (&ids(&["pad"]), &ids(&["pad mic"])));
        s.excluded.clear();
        take_exclusions(&mut s, (ids(&["pad"]), vec![]));
        assert_eq!(s.excluded, ids(&[]));
        let mut s = config::Sound {
            excluded: ids(&["mine"]),
            ..Default::default()
        };
        take_exclusions(&mut s, (ids(&["pad"]), vec![]));
        assert_eq!(s.excluded, ids(&["mine"]));
    }

    #[test]
    fn default_devices_beside_the_channels_are_astray() {
        let d = |id: &str, name: &str, adapter: &str| device::Device {
            id: id.into(),
            name: name.into(),
            adapter: adapter.into(),
        };
        let all = [
            d("game", "SteelSeries Sonar - Gaming", "SteelSeries Sonar Virtual Audio Device"),
            d("chat", "SteelSeries Sonar - Chat", "SteelSeries Sonar Virtual Audio Device"),
            d("real", "Speakers", "Realtek"),
        ];
        assert!(all[0].is_virtual());
        let mics = [
            d("mic", "SteelSeries Sonar - Microphone", "SteelSeries Sonar Virtual Audio Device"),
            d("hand", "Microphone", "USB"),
        ];
        let look = |programs: &[&str], calls: &[&str], recording: &[&str]| {
            let ids = |all: &[&str]| all.iter().map(|id| id.to_string()).collect();
            astray(&all, &mics, &[ids(programs), ids(calls), ids(recording)])
        };
        assert!(look(&["game", "game"], &["chat"], &["mic", "mic", "mic"]).is_empty());
        assert!(look(&["chat", "game"], &["game"], &["mic"]).is_empty()); // any channel will do
        assert_eq!(look(&["real", "game"], &["chat"], &["mic"]), [presets::GAME]);
        assert_eq!(look(&["game"], &["real"], &["mic", "hand"]), [presets::CHAT, presets::MIC]);
        assert!(look(&[], &[], &[]).is_empty()); // no device at all
        let real = [vec!["real".into()], vec!["real".into()], vec!["hand".into()]];
        assert!(astray(&all[2..], &mics[1..], &real).is_empty()); // no channels to switch to
    }

    #[test]
    fn channels_come_back_while_monitors_ring() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut due = Due::default();
        assert!(!due.come(at(0)));
        due.ring(at(0));
        due.ring(at(500));
        assert!(!due.come(at(1400)));
        assert!(due.come(at(1500)) && !due.come(at(5000)));
        // It never gets calm
        let first = (0..100).map(|i| 6000 + i * 500).find(|ms| {
            due.ring(at(*ms));
            due.come(at(*ms))
        });
        assert_eq!(first, Some(8000));
    }

    #[test]
    fn lost_channels_are_told_once() {
        let start = Instant::now();
        let at = |s| start + Duration::from_secs(s);
        let mut a = Absence::default();
        assert!(!a.look(false, at(0)) && !a.look(false, at(60))); // there were none
        a.look(true, at(100));
        assert!(!a.look(false, at(110)) && !a.over(at(124)));
        assert!(a.over(at(125)) && a.look(false, at(125)));
        assert!(!a.look(false, at(126)) && !a.over(at(900)) && !a.look(false, at(900)));
        // Back in time, and then gone again
        a.look(true, at(1000));
        assert!(!a.look(false, at(1001)) && !a.look(true, at(1010)) && !a.look(false, at(1020)));
        assert!(!a.look(false, at(1030)) && a.look(false, at(1035)));
    }

    #[test]
    fn proportional_master_scales_playback_even_above_the_loudest_strip() {
        assert_eq!(PARTS.map(|p| p.1), [presets::GAME, presets::CHAT, presets::MEDIA, presets::AUX]);
        let mut levels = [0.8, 0.4, 0.2, 0.0];
        let mut from = 1.0;
        for (to, expected) in [
            (0.9, [0.72, 0.36, 0.18, 0.0]),
            (0.5, [0.40, 0.20, 0.10, 0.0]),
            (1.0, [0.80, 0.40, 0.20, 0.0]),
            (0.0, [0.0; 4]),
            (0.35, [0.35; 4]),
            (1.0, [1.0; 4]),
        ] {
            levels = levels.map(|v| scaled_level(v, from, to));
            for (v, want) in levels.into_iter().zip(expected) {
                assert!((v - want).abs() < 1e-6);
            }
            from = to;
        }
        assert_eq!(scaled_level(0.25, 0.5, 0.8), 0.4);
        // Allow for a level that Windows changed outside the app before the
        // supervisor caught up; apply the same ratio, then clamp to 100%.
        assert!((scaled_level(0.8, 0.5, 0.4) - 0.64).abs() < 1e-6);
        assert_eq!(scaled_level(0.9, 0.5, 1.0), 1.0);
    }

    #[test]
    fn master_endpoint_failure_rolls_back_all_attempted_writes() {
        let mut written = vec![];
        let mut ceilings = vec![];
        let mut levels = [("game", 0.5), ("chat", 0.3), ("media", 0.1)];
        let original = levels;
        let result = scale_playback(
            &original,
            0.5,
            0.8,
            |limit| ceilings.push(limit),
            |id, v| {
                written.push((id.to_string(), v));
                levels.iter_mut().find(|x| x.0 == id).unwrap().1 = v;
                if id == "chat" && v != 0.3 {
                    // Even a write that alters the endpoint before returning
                    // an error must be attempted during rollback.
                    return Err(io::Error::other("endpoint unavailable"));
                }
                Ok(())
            },
        );
        assert!(result.is_err());
        assert_eq!(levels, original);
        assert_eq!(ceilings, [0.8, 0.5]);
        assert_eq!(written.len(), 4);
        assert_eq!(written.iter().map(|x| x.0.as_str()).collect::<Vec<_>>(), ["game", "chat", "chat", "game"]);
    }

    #[test]
    fn proportional_master_tracks_edits_and_rolls_back_a_failed_raise() {
        let mut limits = vec![];
        let mut writes = vec![];
        let master = individual_playback(
            presets::AUX,
            0.8,
            0.5,
            |limit| limits.push(limit),
            |n, v| {
                writes.push((n, v));
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(writes, [(presets::AUX, 0.8)]);
        assert_eq!(master, 0.8);
        assert!((scaled_level(0.2, master, 0.4) - 0.1).abs() < 1e-6);
        assert!(individual_playback(
            presets::GAME,
            0.95,
            master,
            |v| limits.push(v),
            |_, _| Err(io::Error::other("unavailable"))
        )
        .is_err());
        assert_eq!(limits, [0.8, 0.95, 0.8]);
    }

    #[test]
    fn devices_go_round() {
        let ids = |t: &str| t.split_whitespace().map(String::from).collect::<Vec<_>>();
        let all = ids("a b c");
        let now = |s: &str| s.to_string();
        assert_eq!(step(&all, &ids("a gone"), Some(&now("a")), true), Some(ids("b a gone")));
        assert_eq!(step(&all, &ids("a b"), Some(&now("a")), false), Some(ids("c a b")));
        assert_eq!(step(&all, &ids("c a"), Some(&now("c")), true), Some(ids("a c")));
        assert_eq!(step(&all, &ids("gone"), None, true), Some(ids("a gone")));
        assert_eq!(step(&ids("a"), &ids("a"), Some(&now("a")), true), None);
        assert_eq!(step(&[], &[], None, true), None);
    }

    #[test]
    fn individual_playback_writes_only_the_selected_endpoint() {
        let mut levels = [
            (presets::GAME, 0.5),
            (presets::CHAT, 0.5),
            (presets::MEDIA, 0.5),
            (presets::AUX, 0.8),
            (presets::MIC, 0.81),
        ];
        for (channel, target) in [(presets::GAME, 0.29), (presets::CHAT, 0.83), (presets::MEDIA, 0.27), (presets::AUX, 0.48)] {
            let before = levels;
            let mut writes = 0;
            let master = individual_playback(
                channel,
                target,
                1.0,
                |_| panic!("unexpected change"),
                |n, v| {
                    writes += 1;
                    levels.iter_mut().find(|x| x.0 == n).unwrap().1 = v;
                    Ok(())
                },
            )
            .unwrap();
            assert_eq!(master, 1.0);
            assert_eq!(writes, 1);
            for (actual, original) in levels.iter().zip(before) {
                assert_eq!(actual.1, if actual.0 == channel { target } else { original.1 });
            }
        }
    }

    #[test]
    fn stop_sound_is_idempotent_when_idle() {
        let sound = Sound::new(Path::new("."));
        sound.stop_sound("missing");
        sound.stop_sound("missing");
        assert_eq!(
            sound.board(),
            Response::Board {
                playing: vec![],
                used: false
            }
        );
    }
}
