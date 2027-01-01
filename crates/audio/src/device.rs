//! Render endpoints: the virtual channels, and the real devices to play on.
use rustysteel_common::log;
use windows::{
    core::{implement, Interface, Ref, Result, BOOL, GUID, HSTRING, PCWSTR, PWSTR},
    Win32::{
        Devices::FunctionDiscovery::{PKEY_DeviceInterface_FriendlyName, PKEY_Device_DeviceDesc},
        Foundation::{CloseHandle, PROPERTYKEY},
        Media::Audio::{
            eCapture, eMultimedia, eRender, AudioSessionDisconnectReason, AudioSessionState, AudioSessionStateActive, AudioSessionStateExpired,
            EDataFlow, ERole,
            Endpoints::{IAudioEndpointVolume, IAudioEndpointVolumeCallback, IAudioEndpointVolumeCallback_Impl, IAudioMeterInformation},
            IAudioClient, IAudioClient3, IAudioSessionControl, IAudioSessionControl2, IAudioSessionEvents, IAudioSessionEvents_Impl,
            IAudioSessionManager2, IAudioSessionNotification, IAudioSessionNotification_Impl, IMMDevice, IMMDeviceEnumerator, IMMNotificationClient,
            IMMNotificationClient_Impl, MMDeviceEnumerator, AUDIO_VOLUME_NOTIFICATION_DATA, DEVICE_STATE, DEVICE_STATE_ACTIVE, DEVICE_STATE_DISABLED,
        },
        System::Com::{CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_ALL, COINIT_MULTITHREADED, STGM_READ},
        System::SystemInformation::GetTickCount64,
        System::Threading::{OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION},
        System::WindowsProgramming::QueryUnbiasedInterruptTime,
    },
};

use std::{
    cell::Cell,
    sync::{
        atomic::{AtomicBool, AtomicU32, Ordering::Relaxed},
        Arc,
    },
    time::{Duration, Instant},
};

const SONAR: &str = "SteelSeries Sonar Virtual Audio Device";
/// What the names of Sonar's channels begin with
const SONAR_CHANNEL: &str = "SteelSeries Sonar - ";
/// What the names of our own channels begin with. They are devices of a driver of Steam, see `cables`.
pub const OURS: &str = "RustySteel - ";
/// Devices without anything behind them. Windows puts a number in front of the second one of a kind.
const HOLLOW: [&str; 3] = ["Steam Streaming Speakers", "Steam Streaming Microphone", "VB-Audio Virtual Cable"];
/// Our own channels are on this PC, see `settle`.
static OWN: AtomicBool = AtomicBool::new(false);
static SONAR_NUMBER: AtomicU32 = AtomicU32::new(0);

fn sonar_number(adapter: &str) -> Option<u32> {
    if adapter == SONAR {
        return Some(0);
    }
    let (number, name) = adapter.split_once("- ")?;
    if name != SONAR || !number.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    number.parse().ok().filter(|n| *n > 0)
}

/// Pick a single pair, including disabled endpoints, before showing any channels.
/// Otherwise Windows can connect the player and recorder to different drivers.
fn sonar_pair(outputs: &[Device], inputs: &[Device]) -> Option<u32> {
    let mic = "SteelSeries Sonar - Microphone";
    outputs
        .iter()
        .filter(|d| d.name == mic)
        .filter_map(|d| sonar_number(&d.adapter))
        .filter(|n| inputs.iter().any(|d| d.name == mic && sonar_number(&d.adapter) == Some(*n)))
        .min_by_key(|n| (!has_outputs(outputs, *n), *n))
}

fn has_outputs(outputs: &[Device], number: u32) -> bool {
    ["SteelSeries Sonar - Gaming", "SteelSeries Sonar - Chat", "SteelSeries Sonar - Media"]
        .iter()
        .all(|name| outputs.iter().any(|d| d.name == *name && sonar_number(&d.adapter) == Some(number)))
}

/// Confirm that one adapter has both microphone ends and all three mixer outputs.
pub fn sonar_ready() -> Result<bool> {
    let (outputs, inputs) = everything()?;
    Ok(sonar_pair(&outputs, &inputs).is_some_and(|n| has_outputs(&outputs, n)))
}

/// A physical output or incomplete Sonar adapter is not a working mixer layout.
pub fn channels_ready() -> Result<bool> {
    let (outputs, inputs) = everything()?;
    Ok(layout_ready(&outputs, &inputs))
}

fn layout_ready(outputs: &[Device], inputs: &[Device]) -> bool {
    let own = |d: &Device| d.is_virtual() && d.name.starts_with(OURS);
    if outputs.iter().chain(inputs).any(own) {
        return ["Game", "Chat", "Media"]
            .iter()
            .all(|part| outputs.iter().any(|d| own(d) && d.name == format!("{OURS}{part}")))
            && inputs.iter().any(|d| own(d) && d.name == format!("{OURS}Microphone"));
    }
    sonar_pair(outputs, inputs).is_some_and(|n| has_outputs(outputs, n))
}

/// Looks which channels this PC has. Our own ones go before those of Sonar, because the user has asked for them. Returns true
/// when it is another kind than before.
pub fn settle() -> Result<bool> {
    let ours = |d: &Device| d.is_virtual() && d.name.starts_with(OURS);
    let (outputs, inputs) = everything()?;
    let own = outputs.iter().chain(&inputs).any(ours);
    let number = sonar_pair(&outputs, &inputs)
        .or_else(|| outputs.iter().filter_map(|d| sonar_number(&d.adapter)).min())
        .unwrap_or_default();
    let changed = SONAR_NUMBER.swap(number, Relaxed) != number;
    Ok(OWN.swap(own, Relaxed) != own || changed)
}

/// Whether the channels are our own and not those of Sonar
pub fn own() -> bool {
    OWN.load(Relaxed)
}

/// The devices of a channel, by the last part of its name: `Game`, `Chat`, `Media`, `Aux` or `Microphone`
pub fn channel(part: &str) -> String {
    match part {
        _ if own() => format!("{OURS}{part}"),
        "Game" => "SteelSeries Sonar - Gaming".into(),
        _ => format!("SteelSeries Sonar - {part}"),
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Device {
    pub id: String,
    /// Name of the endpoint, for example `Speakers` or `SteelSeries Sonar - Gaming`
    pub name: String,
    /// Name of the hardware or driver behind it
    pub adapter: String,
}

impl Device {
    pub fn is_sonar(&self) -> bool {
        sonar_number(&self.adapter).is_some()
    }

    /// A channel, ours or Sonar's. Windows still lists one of ours for a moment after its driver has gone, without an adapter.
    pub fn is_virtual(&self) -> bool {
        self.is_sonar() || self.name.starts_with(OURS) && !self.adapter.is_empty()
    }

    /// Something to hear with, or to speak into. A channel of Sonar whose driver has just gone has no adapter any more, but a
    /// real device may have been given such a name.
    pub fn is_real(&self) -> bool {
        let left_over = self.adapter.is_empty() && self.name.starts_with(SONAR_CHANNEL);
        !left_over && !self.is_sonar() && !self.name.starts_with(OURS) && !HOLLOW.iter().any(|h| self.adapter.ends_with(h))
    }

    /// Windows could not tell its name nor its adapter, for example for a moment while a driver goes. It may be a channel.
    pub fn is_unknown(&self) -> bool {
        self.name.is_empty() && self.adapter.is_empty()
    }

    /// The last part of the name of a channel, see `channel`. `None` for a device that is none, or of the kind that is not in use.
    pub fn part(&self) -> Option<&str> {
        let part = if own() {
            self.name.strip_prefix(OURS)
        } else if sonar_number(&self.adapter) == Some(SONAR_NUMBER.load(Relaxed)) {
            self.name.strip_prefix("SteelSeries Sonar - ")
        } else {
            None
        }?;
        Some(if part == "Gaming" { "Game" } else { part })
    }
}

/// COM for the current thread, for as long as this value lives.
pub struct Com;

impl Com {
    pub fn new() -> Result<Self> {
        // SAFETY: balanced by the drop below, on the same thread because this value is not sent anywhere.
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok()? };
        Ok(Self)
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        // SAFETY: matches the successful call in `new`.
        unsafe { CoUninitialize() }
    }
}

fn enumerator() -> Result<IMMDeviceEnumerator> {
    // SAFETY: plain COM activation. Fails cleanly when COM is not initialised.
    unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
}

pub(crate) fn open(id: &str) -> Result<IMMDevice> {
    // SAFETY: the string lives through the call.
    unsafe { enumerator()?.GetDevice(&HSTRING::from(id)) }
}

/// Copies a string that COM allocated for us, and frees it.
///
/// # Safety
/// `p` must be a valid string from `CoTaskMemAlloc`, not used again.
unsafe fn take(p: PWSTR) -> String {
    // SAFETY: promised by the caller.
    unsafe {
        let s = String::from_utf16_lossy(p.as_wide());
        CoTaskMemFree(Some(p.0.cast()));
        s
    }
}

/// Every active device that plays sound.
pub fn list() -> Result<Vec<Device>> {
    find(eRender, DEVICE_STATE_ACTIVE)
}

/// Every active device that records sound
pub fn inputs() -> Result<Vec<Device>> {
    find(eCapture, DEVICE_STATE_ACTIVE)
}

/// Virtual channels that are switched off, and the virtual microphone when that is off too
pub fn hidden() -> Result<Vec<Device>> {
    let mut all = find(eRender, DEVICE_STATE_DISABLED)?;
    all.extend(find(eCapture, DEVICE_STATE_DISABLED)?);
    all.retain(Device::is_virtual);
    Ok(all)
}

/// Everything that plays and everything that records, also what is switched off
pub(crate) fn everything() -> Result<(Vec<Device>, Vec<Device>)> {
    let state = DEVICE_STATE(DEVICE_STATE_ACTIVE.0 | DEVICE_STATE_DISABLED.0);
    Ok((find(eRender, state)?, find(eCapture, state)?))
}

/// Id of the device that Windows gives to programs without a choice of their own
pub fn default() -> Result<String> {
    // SAFETY: plain COM calls, and the id is freed once.
    unsafe { Ok(take(enumerator()?.GetDefaultAudioEndpoint(eRender, eMultimedia)?.GetId()?)) }
}

fn find(flow: EDataFlow, state: DEVICE_STATE) -> Result<Vec<Device>> {
    // SAFETY: plain COM calls on interfaces that live through this block.
    unsafe {
        let all = enumerator()?.EnumAudioEndpoints(flow, state)?;
        let mut out = vec![];
        for i in 0..all.GetCount()? {
            // A device can go while it is being listed. The others are still there.
            let Ok(d) = all.Item(i) else { continue };
            let Ok(store) = d.OpenPropertyStore(STGM_READ) else { continue };
            // Last, because from here on the id is ours to free.
            let Ok(id) = d.GetId() else { continue };
            let text = |k: &PROPERTYKEY| store.GetValue(k).map(|v| v.to_string()).unwrap_or_default();
            out.push(Device {
                id: take(id),
                name: text(&PKEY_Device_DeviceDesc),
                adapter: text(&PKEY_DeviceInterface_FriendlyName),
            });
        }
        Ok(out)
    }
}

#[implement(IMMNotificationClient)]
struct Bell(Arc<AtomicBool>);

impl Bell_Impl {
    fn ring(&self) -> Result<()> {
        self.0.store(true, Relaxed);
        Ok(())
    }
}

impl IMMNotificationClient_Impl for Bell_Impl {
    fn OnDeviceStateChanged(&self, _: &PCWSTR, _: DEVICE_STATE) -> Result<()> {
        self.ring()
    }
    fn OnDeviceAdded(&self, _: &PCWSTR) -> Result<()> {
        self.ring()
    }
    fn OnDeviceRemoved(&self, _: &PCWSTR) -> Result<()> {
        self.ring()
    }
    fn OnDefaultDeviceChanged(&self, _: EDataFlow, _: ERole, _: &PCWSTR) -> Result<()> {
        self.ring()
    }
    fn OnPropertyValueChanged(&self, _: &PCWSTR, _: &PROPERTYKEY) -> Result<()> {
        self.ring()
    }
}

/// When to look again although Windows said nothing, in case it forgot to.
#[derive(Default)]
struct Sweep {
    looked: Option<Instant>,
    /// Time that the PC has slept since it started
    slept: Duration,
    woke: Option<Instant>,
}

impl Sweep {
    const SURE: Duration = Duration::from_secs(60);
    /// The same for a minute after a sleep, when devices come back one after the other
    const WAKING: Duration = Duration::from_secs(10);

    fn due(&mut self, rung: bool, slept: Duration, now: Instant) -> bool {
        // The two clocks behind `slept` tick at different moments.
        let woke = slept > self.slept + Duration::from_secs(1);
        if woke {
            self.woke = self.looked.map(|_| now);
        }
        self.slept = slept;
        let waking = self.woke.is_some_and(|w| now - w < Self::SURE);
        let sure = if waking { Self::WAKING } else { Self::SURE };
        let due = rung || woke || self.looked.is_none_or(|t| now - t > sure);
        if due {
            self.looked = Some(now);
        }
        due
    }
}

/// Time that the PC has spent asleep since it started, give or take a tick
fn slept() -> Duration {
    let mut awake = 0;
    // SAFETY: plain calls, the first one writes the number.
    let all = unsafe {
        let _ = QueryUnbiasedInterruptTime(&mut awake);
        GetTickCount64()
    };
    Duration::from_millis(all).saturating_sub(Duration::from_micros(awake / 10))
}

/// Says when devices came, went or changed, or the default one did, because listing them takes long. Windows tells about it.
pub struct Watch {
    all: IMMDeviceEnumerator,
    bell: IMMNotificationClient,
    rung: Arc<AtomicBool>,
    sweep: Sweep,
}

impl Watch {
    pub fn new() -> Result<Self> {
        let rung = Arc::new(AtomicBool::new(false));
        let (all, bell) = (enumerator()?, Bell(rung.clone()).into());
        // SAFETY: `bell` is taken back when this value goes.
        unsafe { all.RegisterEndpointNotificationCallback(&bell)? };
        Ok(Self {
            all,
            bell,
            rung,
            sweep: Sweep::default(),
        })
    }

    /// The same, but right after signing in the sound of Windows may not be ready, so this tries until it is. `None` when `stop`
    /// says so first.
    pub fn patient(stop: impl Fn() -> bool) -> Option<Self> {
        insist(Self::new, stop, Duration::from_secs(1))
    }

    /// True when it is time to list the devices again.
    pub fn changed(&mut self) -> bool {
        let rung = self.rung.swap(false, Relaxed);
        self.sweep.due(rung, slept(), Instant::now())
    }

    /// Whether Windows has told of something since the last `changed`
    pub fn rung(&self) -> bool {
        self.rung.load(Relaxed)
    }

    /// Makes the next `changed` say yes.
    pub fn doubt(&mut self) {
        self.sweep.looked = None;
    }
}

/// Tries until it works, or until `stop` says so. Waking the thread ends a `pause`.
fn insist<T>(mut what: impl FnMut() -> Result<T>, stop: impl Fn() -> bool, pause: Duration) -> Option<T> {
    let mut said = false;
    while !stop() {
        match what() {
            Ok(t) => return Some(t),
            Err(e) if !said => log!("the sound of Windows is not ready yet: {e}"),
            Err(_) => {}
        }
        said = true;
        std::thread::park_timeout(pause);
    }
    None
}

impl Drop for Watch {
    fn drop(&mut self) {
        // SAFETY: registered in `new`.
        unsafe {
            let _ = self.all.UnregisterEndpointNotificationCallback(&self.bell);
        }
    }
}

/// Volume of a device: linear slider position, the same in dB, and whether it is muted.
pub fn volume(id: &str) -> Result<(f32, f32, bool)> {
    // SAFETY: plain COM calls on an interface that lives through this block.
    unsafe {
        let v: IAudioEndpointVolume = open(id)?.Activate(CLSCTX_ALL, None)?;
        Ok((v.GetMasterVolumeLevelScalar()?, v.GetMasterVolumeLevel()?, v.GetMute()?.as_bool()))
    }
}

pub fn set_volume(id: &str, scalar: f32) -> Result<()> {
    // SAFETY: as above.
    unsafe {
        let v: IAudioEndpointVolume = open(id)?.Activate(CLSCTX_ALL, None)?;
        v.SetMasterVolumeLevelScalar(scalar.clamp(0.0, 1.0), std::ptr::null())
    }
}

pub fn set_mute(id: &str, mute: bool) -> Result<()> {
    // SAFETY: as above.
    unsafe {
        let v: IAudioEndpointVolume = open(id)?.Activate(CLSCTX_ALL, None)?;
        v.SetMute(mute, std::ptr::null())
    }
}

/// Samples per second and channels that Windows mixes for a device
pub fn format(id: &str) -> Result<(u32, u16)> {
    // SAFETY: the format is allocated by the call, read once and freed.
    unsafe {
        let f = open(id)?.Activate::<IAudioClient>(CLSCTX_ALL, None)?.GetMixFormat()?;
        let found = ((*f).nSamplesPerSec, (*f).nChannels);
        CoTaskMemFree(Some(f.cast()));
        Ok(found)
    }
}

/// Volume and level of one device, kept open for whoever asks many times a second
pub struct Gauge {
    volume: IAudioEndpointVolume,
    meter: IAudioMeterInformation,
}

impl Gauge {
    pub fn new(id: &str) -> Result<Self> {
        // SAFETY: plain COM calls on an interface that lives through this block.
        unsafe {
            let d = open(id)?;
            Ok(Self {
                volume: d.Activate(CLSCTX_ALL, None)?,
                meter: d.Activate(CLSCTX_ALL, None)?,
            })
        }
    }

    /// Linear slider position, and whether it is muted
    pub fn volume(&self) -> Result<(f32, bool)> {
        // SAFETY: plain calls on an interface owned here.
        unsafe { Ok((self.volume.GetMasterVolumeLevelScalar()?, self.volume.GetMute()?.as_bool())) }
    }

    /// Volume in dB
    pub fn decibels(&self) -> Result<f32> {
        // SAFETY: as above.
        unsafe { self.volume.GetMasterVolumeLevel() }
    }

    pub fn peak(&self) -> Result<f32> {
        // SAFETY: as above.
        unsafe { self.meter.GetPeakValue() }
    }
}

/// Wakes a thread, and notes why.
#[derive(Clone)]
struct Waker {
    thread: std::thread::Thread,
    rung: Arc<AtomicBool>,
}

impl Waker {
    /// For the current thread
    fn new() -> Self {
        Self {
            thread: std::thread::current(),
            rung: Arc::default(),
        }
    }

    fn ring(&self) -> Result<()> {
        self.rung.store(true, Relaxed);
        self.thread.unpark();
        Ok(())
    }
}

#[implement(IAudioEndpointVolumeCallback)]
struct Turned(Waker);

impl IAudioEndpointVolumeCallback_Impl for Turned_Impl {
    fn OnNotify(&self, _: *mut AUDIO_VOLUME_NOTIFICATION_DATA) -> Result<()> {
        self.0.ring()
    }
}

/// Wakes the thread that made it whenever somebody changes the volume of a device.
pub struct Slider {
    gauge: Gauge,
    bell: IAudioEndpointVolumeCallback,
    turned: Arc<AtomicBool>,
    engine: IAudioClient3,
}

impl Slider {
    pub fn new(id: &str) -> Result<Self> {
        let waker = Waker::new();
        let turned = waker.rung.clone();
        let (gauge, bell) = (Gauge::new(id)?, Turned(waker).into());
        // SAFETY: plain COM activation.
        let engine = unsafe { open(id)?.Activate(CLSCTX_ALL, None)? };
        // SAFETY: `bell` is taken back when this value goes.
        unsafe { gauge.volume.RegisterControlChangeNotify(&bell)? };
        Ok(Self { gauge, bell, turned, engine })
    }

    /// Whether the volume was changed since the last time that this was asked
    pub fn turned(&self) -> bool {
        self.turned.swap(false, Relaxed)
    }

    /// Frames in one round of the Windows mixer on this device. A program can ask for shorter rounds.
    /// This takes milliseconds.
    pub fn round(&self) -> Result<u32> {
        let (mut format, mut frames) = (std::ptr::null_mut(), 0);
        // SAFETY: on success the format is ours to free.
        unsafe {
            self.engine.GetCurrentSharedModeEnginePeriod(&mut format, &mut frames)?;
            CoTaskMemFree(Some(format.cast()));
        }
        Ok(frames)
    }

    /// Position from 0 to 1, and the volume in dB that Windows makes of it. Zero and minus infinity for silence.
    pub fn volume(&self) -> Result<(f32, f32)> {
        self.volume_under(1.0)
    }

    /// Apply the playback ceiling to a reconnected endpoint or a slider moved in Windows.
    pub(crate) fn volume_under(&self, ceiling: f32) -> Result<(f32, f32)> {
        let (mut at, muted) = self.gauge.volume()?;
        if at > ceiling + 0.005 || (ceiling == 0.0 && at > 0.0) {
            // SAFETY: the gauge owns this interface on the supervisor thread.
            unsafe { self.gauge.volume.SetMasterVolumeLevelScalar(ceiling, std::ptr::null())? };
            at = self.gauge.volume()?.0;
        }
        if muted || at <= 0.0 {
            Ok((0.0, f32::NEG_INFINITY))
        } else {
            Ok((at, self.gauge.decibels()?))
        }
    }
}

impl Drop for Slider {
    fn drop(&mut self) {
        // SAFETY: registered in `new`.
        unsafe {
            let _ = self.gauge.volume.UnregisterControlChangeNotify(&self.bell);
        }
    }
}

#[implement(IAudioEndpointVolumeCallback)]
struct Moved(Arc<AtomicBool>);

impl IAudioEndpointVolumeCallback_Impl for Moved_Impl {
    fn OnNotify(&self, _: *mut AUDIO_VOLUME_NOTIFICATION_DATA) -> Result<()> {
        self.0.store(true, Relaxed);
        Ok(())
    }
}

/// A `Gauge` for whoever draws it many times a second: Windows says when the volume changes, so it is read only then.
pub struct Dial {
    gauge: Gauge,
    bell: IAudioEndpointVolumeCallback,
    moved: Arc<AtomicBool>,
    last: Cell<Option<((f32, bool), Instant)>>,
}

impl Dial {
    /// Read again after this time anyway, which also finds out when the device has gone.
    const SURE: Duration = Duration::from_secs(1);

    pub fn new(id: &str) -> Result<Self> {
        let moved = Arc::new(AtomicBool::new(false));
        let (gauge, bell) = (Gauge::new(id)?, Moved(moved.clone()).into());
        // SAFETY: `bell` is taken back when this value goes.
        unsafe { gauge.volume.RegisterControlChangeNotify(&bell)? };
        Ok(Self {
            gauge,
            bell,
            moved,
            last: Cell::new(None),
        })
    }

    /// Linear slider position, and whether it is muted
    pub fn volume(&self) -> Result<(f32, bool)> {
        let moved = self.moved.swap(false, Relaxed);
        if let Some((volume, _)) = self.last.get().filter(|(_, t)| !moved && t.elapsed() < Self::SURE) {
            return Ok(volume);
        }
        self.last.set(None);
        let volume = self.gauge.volume()?;
        self.last.set(Some((volume, Instant::now())));
        Ok(volume)
    }

    pub fn peak(&self) -> Result<f32> {
        self.gauge.peak()
    }
}

impl Drop for Dial {
    fn drop(&mut self) {
        // SAFETY: registered in `new`.
        unsafe {
            let _ = self.gauge.volume.UnregisterControlChangeNotify(&self.bell);
        }
    }
}

/// Process id of every program connected to a device, and whether it plays now.
pub fn sessions(id: &str) -> Result<Vec<(u32, bool)>> {
    Programs::new(id)?.list()
}

#[implement(IAudioSessionNotification, IAudioSessionEvents)]
struct Came(Waker);

impl IAudioSessionNotification_Impl for Came_Impl {
    fn OnSessionCreated(&self, _: Ref<IAudioSessionControl>) -> Result<()> {
        self.0.ring()
    }
}

/// Windows allows next to nothing in here, but waking a thread is fine.
impl IAudioSessionEvents_Impl for Came_Impl {
    fn OnStateChanged(&self, _: AudioSessionState) -> Result<()> {
        self.0.ring()
    }
    fn OnSessionDisconnected(&self, _: AudioSessionDisconnectReason) -> Result<()> {
        self.0.ring()
    }
    fn OnDisplayNameChanged(&self, _: &PCWSTR, _: *const GUID) -> Result<()> {
        Ok(())
    }
    fn OnIconPathChanged(&self, _: &PCWSTR, _: *const GUID) -> Result<()> {
        Ok(())
    }
    fn OnSimpleVolumeChanged(&self, _: f32, _: BOOL, _: *const GUID) -> Result<()> {
        Ok(())
    }
    fn OnChannelVolumeChanged(&self, _: u32, _: *const f32, _: u32, _: *const GUID) -> Result<()> {
        Ok(())
    }
    fn OnGroupingParamChanged(&self, _: *const GUID, _: *const GUID) -> Result<()> {
        Ok(())
    }
}

/// The programs of one device, kept open for whoever asks again and again
pub struct Programs {
    all: IAudioSessionManager2,
    bell: Option<(IAudioSessionNotification, IAudioSessionEvents)>,
    /// Sessions that ring the bell when they start or stop, by the name that Windows gives each of them
    heard: Vec<(String, IAudioSessionControl2)>,
    /// One of them would not take the bell.
    deaf: bool,
    rung: Arc<AtomicBool>,
}

impl Programs {
    pub fn new(id: &str) -> Result<Self> {
        // SAFETY: plain COM calls on an interface that lives through this block.
        let all = unsafe { open(id)?.Activate(CLSCTX_ALL, None)? };
        Ok(Self {
            all,
            bell: None,
            heard: vec![],
            deaf: false,
            rung: Arc::default(),
        })
    }

    /// Also wakes the thread that made it whenever a program comes, starts, stops or goes. That works from the first `list` on.
    pub fn watched(id: &str) -> Result<Self> {
        let mut this = Self::new(id)?;
        let waker = Waker::new();
        this.rung = waker.rung.clone();
        let bell: IAudioSessionNotification = Came(waker).into();
        // SAFETY: `bell` is taken back when this value goes.
        if unsafe { this.all.RegisterSessionNotification(&bell) }.is_ok() {
            let events = bell.cast()?;
            this.bell = Some((bell, events));
        }
        Ok(this)
    }

    /// Whether the thread is woken. Otherwise it has to look by itself.
    pub fn wakes(&self) -> bool {
        self.bell.is_some() && !self.deaf
    }

    /// Whether something has happened since the last time that this was asked. `list` has to follow, for the new ones.
    pub fn rung(&self) -> bool {
        self.rung.swap(false, Relaxed)
    }

    /// See `sessions`.
    pub fn list(&mut self) -> Result<Vec<(u32, bool)>> {
        self.deaf = false;
        let mut here = vec![];
        // SAFETY: plain COM calls on interfaces that live through this block.
        unsafe {
            let all = self.all.GetSessionEnumerator()?;
            let mut out = vec![];
            for i in 0..all.GetCount()? {
                let Ok(s) = all.GetSession(i).and_then(|s| s.cast::<IAudioSessionControl2>()) else {
                    continue;
                };
                // Before the state is read, so that no change is missed in between.
                if self.bell.is_some() {
                    here.extend(self.hear(&s));
                }
                let state = s.GetState()?;
                // The pid is 0 for the system sounds.
                let pid = s.GetProcessId().unwrap_or_default();
                if pid != 0 && state != AudioSessionStateExpired {
                    out.push((pid, state == AudioSessionStateActive));
                }
            }
            if let Some((_, events)) = &self.bell {
                self.heard.retain(|(name, s)| {
                    let stays = here.contains(name) && s.GetState().is_ok_and(|s| s != AudioSessionStateExpired);
                    if !stays {
                        let _ = s.UnregisterAudioSessionNotification(events);
                    }
                    stays
                });
            }
            Ok(out)
        }
    }

    /// Hangs the bell on a session that has none yet, and returns its name.
    fn hear(&mut self, s: &IAudioSessionControl2) -> Option<String> {
        let (_, events) = self.bell.as_ref()?;
        // SAFETY: the name is ours to free, and the bell is taken back before the session goes.
        let hung = unsafe {
            s.GetSessionInstanceIdentifier().map(|n| take(n)).and_then(|name| {
                if !self.heard.iter().any(|(n, _)| *n == name) {
                    s.RegisterAudioSessionNotification(events)?;
                    self.heard.push((name.clone(), s.clone()));
                }
                Ok(name)
            })
        };
        self.deaf |= hung.is_err();
        hung.ok()
    }
}

impl Drop for Programs {
    fn drop(&mut self) {
        let Some((bell, events)) = &self.bell else { return };
        // SAFETY: all of them were registered here.
        unsafe {
            for (_, s) in &self.heard {
                let _ = s.UnregisterAudioSessionNotification(events);
            }
            let _ = self.all.UnregisterSessionNotification(bell);
        }
    }
}

/// File name of a running program
pub fn program(pid: u32) -> Option<String> {
    // SAFETY: the handle is closed once, and the length belongs to the buffer.
    let path = unsafe {
        let p = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut b = [0u16; 1024];
        let mut n = b.len() as u32;
        let r = QueryFullProcessImageNameW(p, PROCESS_NAME_WIN32, PWSTR(b.as_mut_ptr()), &mut n);
        let _ = CloseHandle(p);
        r.ok()?;
        String::from_utf16_lossy(&b[..n as usize])
    };
    path.rsplit('\\').next().map(str::to_string)
}

/// Which real devices may be used, and in what order.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Choice {
    /// Device ids, best first
    pub wanted: Vec<String>,
    /// Never used, not even when nothing else is there
    pub excluded: Vec<String>,
    /// What Windows used before our channels, best first. For when none of the wanted ones is there.
    pub usual: Vec<String>,
    /// Only the first wanted device will do. Without it the sound waits instead of moving to another device.
    pub strict: bool,
}

/// The first wanted device that is there, else the usual one, else any real device. Never a virtual channel, nor one that may be
/// one: that would feed back.
pub fn pick<'a>(all: &'a [Device], choice: &Choice) -> Option<&'a Device> {
    let real = || all.iter().filter(|d| d.is_real() && !d.is_unknown() && !choice.excluded.contains(&d.id));
    let wanted = choice.wanted.iter().filter(|w| !choice.excluded.contains(w));
    if let (true, Some(only)) = (choice.strict, wanted.clone().next()) {
        return real().find(|d| d.id == *only);
    }
    let mut best = wanted.chain(&choice.usual);
    best.find_map(|w| real().find(|d| d.id == *w)).or_else(|| real().next())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn looks_again_now_and_then_and_after_a_sleep() {
        let (mut s, start) = (Sweep::default(), Instant::now());
        let slept = Duration::from_secs(7000); // before this program started
        let mut due = |rung, slept, at| s.due(rung, slept, start + Duration::from_secs(at));
        assert!(due(false, slept, 0));
        assert!(!due(false, slept, 59) && due(false, slept, 61));
        assert!(due(true, slept, 62) && !due(false, slept, 63));
        // The clocks do not tick together.
        assert!(!due(false, slept + Duration::from_millis(30), 64) && !due(false, slept, 65));
        let slept = slept + Duration::from_secs(300);
        assert!(due(false, slept, 400));
        assert!(!due(false, slept, 409) && due(false, slept, 411));
        assert!(due(false, slept, 455) && !due(false, slept, 480) && due(false, slept, 516));
    }

    #[test]
    fn the_time_asleep_stands_still_while_awake() {
        let before = slept();
        std::thread::sleep(Duration::from_millis(300));
        assert!(slept().abs_diff(before) < Duration::from_millis(100));
    }

    #[test]
    fn a_start_that_comes_too_early_is_tried_again() {
        let tries = Cell::new(0);
        let what = || {
            tries.set(tries.get() + 1);
            if tries.get() < 3 {
                return Err(windows::core::Error::from_hresult(windows::core::HRESULT(-1)));
            }
            Ok("ready")
        };
        assert_eq!(insist(what, || false, Duration::ZERO), Some("ready"));
        tries.set(-100);
        assert_eq!(insist(what, || tries.get() >= -98, Duration::ZERO), None);
    }

    #[test]
    fn numbered_adapters_stay_virtual_and_both_ends_match() {
        let mic = |adapter: &str| Device {
            id: String::new(),
            name: "SteelSeries Sonar - Microphone".into(),
            adapter: adapter.into(),
        };
        let pair = [mic(&format!("2- {SONAR}")), mic(SONAR)];
        assert!(pair[0].is_virtual() && !pair[0].is_real());
        assert_eq!(sonar_pair(&pair, &pair), Some(0));
        assert_eq!(sonar_pair(&pair, &pair[..1]), Some(2));
        assert_eq!(sonar_pair(&pair[1..], &pair[..1]), None);
        let mut all = pair.to_vec();
        for part in ["Gaming", "Chat", "Media"] {
            all.push(Device {
                name: format!("SteelSeries Sonar - {part}"),
                ..pair[0].clone()
            });
        }
        assert_eq!(sonar_pair(&all, &pair), Some(2));
        assert!(!has_outputs(&all, 0));
        assert!(sonar_number(&format!("Virtual- {SONAR}")).is_none());
        assert!(sonar_number(&format!("2- {SONAR} extra")).is_none());
    }

    #[test]
    fn removed_or_partial_sonar_is_not_a_ready_layout() {
        let d = |name: &str, adapter: &str| Device {
            id: String::new(),
            name: name.into(),
            adapter: adapter.into(),
        };
        let speaker = d("Speakers", "Realtek");
        let mic = d("SteelSeries Sonar - Microphone", SONAR);
        let mut outputs = vec![
            speaker,
            mic.clone(),
            d("SteelSeries Sonar - Gaming", SONAR),
            d("SteelSeries Sonar - Chat", SONAR),
        ];
        assert!(!layout_ready(&outputs, std::slice::from_ref(&mic)));
        outputs.push(d("SteelSeries Sonar - Media", SONAR));
        assert!(!layout_ready(&outputs[..1], &[]));
        assert!(!layout_ready(&outputs, &[]));
        assert!(layout_ready(&outputs, std::slice::from_ref(&mic)));
        outputs.push(d("RustySteel - Game", "Steam Streaming Speakers"));
        assert!(!layout_ready(&outputs, std::slice::from_ref(&mic)));
        outputs.push(d("RustySteel - Chat", "Steam Streaming Speakers"));
        outputs.push(d("RustySteel - Media", "Steam Streaming Speakers"));
        assert!(layout_ready(&outputs, &[d("RustySteel - Microphone", "Steam Streaming Microphone")]));
    }

    #[test]
    fn channels_have_two_names() {
        let d = |name: &str, adapter: &str| Device {
            id: String::new(),
            name: name.into(),
            adapter: adapter.into(),
        };
        let (sonar, ours) = (
            d("SteelSeries Sonar - Gaming", SONAR),
            d("RustySteel - Game", "3- Steam Streaming Speakers"),
        );
        let (steams, speakers) = (d("Speakers", "Steam Streaming Speakers"), d("Speakers", "Realtek(R) Audio"));
        let kinds = |d: &Device| (d.is_virtual(), d.is_real());
        assert_eq!(
            [&sonar, &ours, &steams, &speakers].map(kinds),
            [(true, false), (true, false), (false, false), (false, true)]
        );
        assert_eq!((sonar.part(), ours.part(), speakers.part()), (Some("Game"), None, None));
        assert_eq!(
            (channel("Game"), channel("Chat")),
            (sonar.name.clone(), "SteelSeries Sonar - Chat".into())
        );
        assert!(d("SteelSeries Sonar - Gaming", "Realtek").part().is_none());
        assert_eq!(kinds(&d("RustySteel - Game", "")), (false, false));
        // The same for a channel of Sonar, but not for real devices with such a name, or without an adapter
        assert_eq!(kinds(&d("SteelSeries Sonar - Gaming", "")), (false, false));
        assert_eq!(kinds(&d("SteelSeries Sonar - Gaming", "Realtek")), (false, true));
        assert_eq!(kinds(&d("Speakers", "")), (false, true));
    }

    #[test]
    fn a_microphone_with_unreadable_properties_cannot_feed_back() {
        let mut mic = Device {
            id: "wire".into(),
            name: "SteelSeries Sonar - Microphone".into(),
            adapter: SONAR.into(),
        };
        let choice = Choice {
            wanted: vec![mic.id.clone()],
            ..Choice::default()
        };
        for _ in 0..2 {
            assert!(pick(std::slice::from_ref(&mic), &choice).is_none());
            assert!(pick(std::slice::from_ref(&mic), &Choice::default()).is_none(), "not even as the only one");
            mic.name.clear();
            mic.adapter.clear();
        }
    }

    #[test]
    fn reconnect_uses_the_saved_id_and_never_guesses_from_a_name() {
        let mut choice = Choice {
            wanted: vec!["headset".into()],
            strict: true,
            ..Choice::default()
        };
        let device = |id: &str| Device {
            id: id.into(),
            name: "Microphone".into(),
            adapter: "USB".into(),
        };
        let all = [device("desk"), device("headset")];
        let replacement = [device("desk"), device("new")];
        for _ in 0..100 {
            assert_eq!(pick(&all, &choice), Some(&all[1]));
            assert_eq!(pick(&all[..1], &choice), None);
            assert_eq!(pick(&replacement, &choice), None);
        }
        choice.strict = false;
        assert_eq!(pick(&replacement, &choice), Some(&replacement[0]));
        assert_eq!(pick(&all, &choice), Some(&all[1]));
    }

    #[test]
    fn output_choice() {
        let d = |id: &str, adapter: &str| Device {
            id: id.into(),
            name: String::new(),
            adapter: adapter.into(),
        };
        let all = [d("v", SONAR), d("s", "2- Steam Streaming Speakers"), d("a", "Realtek"), d("b", "Headset")];
        let ids = |w: &[&str]| w.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let id = |wanted: &[&str], excluded: &[&str], strict| {
            let choice = Choice {
                wanted: ids(wanted),
                excluded: ids(excluded),
                strict,
                ..Choice::default()
            };
            pick(&all, &choice).map(|d| d.id.as_str())
        };
        assert_eq!(id(&["b", "a"], &[], false), Some("b"));
        assert_eq!(id(&["gone", "b"], &[], false), Some("b"));
        assert_eq!(id(&["v"], &[], false), Some("a"));
        assert_eq!(id(&[], &[], false), Some("a"));
        assert_eq!(pick(&all[..2], &Choice::default()), None);
        let usual = Choice {
            wanted: ids(&["gone"]),
            usual: ids(&["v", "b"]),
            ..Choice::default()
        };
        assert_eq!(pick(&all, &usual).map(|d| d.id.as_str()), Some("b"), "what Windows used, but no channel");
        // Left out for good
        assert_eq!(id(&["a", "b"], &["a"], false), Some("b"));
        assert_eq!(id(&[], &["a", "b"], false), None);
        // Without a stand-in
        assert_eq!(id(&["gone", "b"], &[], true), None);
        assert_eq!(id(&["b", "a"], &[], true), Some("b"));
        assert_eq!(id(&[], &[], true), Some("a"));
    }
}
