//! Named pipe protocol: one JSON object per line, the client asks and the main process answers.
use crate::{
    clips::{AutoFile, Mark},
    config::{AutoClip, Config},
    games::Game,
};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::{
    fs::File,
    io::{self, BufRead, BufReader, Read, Write},
    os::windows::io::{AsRawHandle, FromRawHandle},
    time::{Duration, Instant},
};
use windows::{
    core::{w, HSTRING},
    Win32::{
        Foundation::{LocalFree, ERROR_NO_DATA, ERROR_PIPE_BUSY, ERROR_PIPE_CONNECTED, HANDLE, HLOCAL},
        Security::{Authorization::ConvertStringSecurityDescriptorToSecurityDescriptorW, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES},
        Storage::FileSystem::{FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_DUPLEX},
        System::Pipes::{
            ConnectNamedPipe, CreateNamedPipeW, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
        },
        System::RemoteDesktop::ProcessIdToSessionId,
    },
};

/// Longest accepted line. Nothing in the protocol comes close.
const MAX_LINE: u64 = 1 << 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Capture,
    Ui,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
#[allow(clippy::large_enum_variant)] // a handful of messages a minute
pub enum Request {
    /// First message on a connection. The connection then marks that process as alive.
    Hello {
        role: Role,
        pid: u32,
    },
    /// Sent by the capture process to learn whether it should go on.
    Poll,
    Status,
    GetConfig,
    /// Read-only authoritative permission for one explicitly requested monitor preview.
    ScreenPreviewAllowed,
    /// Lets go of all hotkeys for two seconds, or takes them back, while the user presses a new one.
    FreeKeys {
        on: bool,
    },
    /// With the revision that they were made from, it is refused with `Old` when they have changed since.
    SetConfig {
        #[serde(default)]
        revision: Option<u64>,
        config: Config,
    },
    RestartCapture,
    /// Start or stop an in-memory, temporary recording of the selected screen.
    DesktopCapture {
        active: bool,
    },
    /// Start/Stop a full screen video (not the replay buffer).
    ScreenRecording {
        active: bool,
    },
    /// A recorder acknowledges that this exact session can begin.
    ScreenRecordingStarted {
        generation: u64,
    },
    ScreenRecordingProgress {
        generation: u64,
        seconds: u32,
    },
    ScreenRecordingFinished {
        generation: u64,
        result: ScreenRecordingResult,
    },
    /// The master pause; it also ends any temporary desktop capture.
    SetRecordingEnabled {
        enabled: bool,
    },
    SaveClip,
    /// Sent by the capture process: the game being recorded, if any.
    Recording {
        game: Option<String>,
    },
    /// Sent by the capture process once the first pictures of a game are there
    Started {
        game: String,
        pid: u32,
    },
    /// Sent by the capture process after a save.
    ClipSaved {
        result: Result<String, String>,
        /// What happened, for clips that were saved automatically
        #[serde(default)]
        title: Option<String>,
        /// A new automatic recording's witness, captured by its writer. Older capture processes may omit it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        auto_file: Option<AutoFile>,
        /// What happened in it, whoever asked for it
        #[serde(default)]
        marks: Vec<Mark>,
    },
    /// Sent by the capture process when the window of a game is gone
    GameOver {
        pid: u32,
    },
    /// The user has seen the clips of the last match.
    Reviewed,
    /// Sent by the capture process: a short message for the screen
    Tell {
        title: String,
        detail: String,
    },
    /// A semantic notification, translated by the main process at display time.
    TellLocalized {
        title: crate::locale::Message,
        detail: crate::locale::Message,
    },
    /// Clip mute shared by the picker and the capture hotkey. None reads it before the first sample.
    Microphone {
        #[serde(default)]
        off: Option<bool>,
    },
    /// Atomically toggle the shared clip mute state (the capture hotkey).
    ToggleMicrophone,
    /// The active recorder reports an opened or unavailable clip microphone; video continues either way.
    ClipMicrophoneAvailability {
        available: bool,
    },
    /// Volumes and meters for the mixer
    Mixer,
    /// Slider position from 0 to 1. `channel` is a number as in Sonar, 0 is Master.
    SetVolume {
        channel: u32,
        volume: f32,
    },
    SetMute {
        channel: u32,
        muted: bool,
    },
    /// Devices to play on
    Outputs,
    Presets {
        channel: u32,
    },
    GetPreset {
        id: String,
    },
    /// Stores new settings in a preset and uses them at once when it is in use.
    SavePreset {
        id: String,
        data: serde_json::Value,
    },
    /// Back to how the preset was when it came here
    ResetPreset {
        id: String,
    },
    /// Name and star. What is left out stays.
    EditPreset {
        id: String,
        name: Option<String>,
        favourite: Option<bool>,
    },
    CopyPreset {
        id: String,
        name: String,
    },
    /// A preset from a file
    AddPreset {
        name: String,
        channel: u32,
        data: serde_json::Value,
    },
    /// Only presets that the user made. Channels that use it are left without one.
    DeletePreset {
        id: String,
    },
    /// Programs that play sound, by channel
    Apps,
    /// Puts a program on a channel, by its file name, and keeps it there. 0 is the default device of Windows.
    RouteApp {
        exe: String,
        channel: u32,
    },
    /// Switches on a channel that Sonar has hidden, see `Outputs::hidden`.
    AddChannel {
        channel: u32,
    },
    /// Makes the channels the default devices of Windows, as Sonar does.
    SetDefaults,
    /// Makes our own channels, or installs the driver of Sonar's from the copy that the app keeps. Windows asks for an
    /// administrator.
    InstallChannels,
    /// Explicitly restore Sonar. Switching from Steam requires separate confirmation.
    RestoreSonar {
        replace_own: bool,
    },
    /// Takes our own channels away. Windows asks for an administrator.
    RemoveChannels,
    /// Plays a quiet test sound from one speaker after the other into a channel. `None` stops it.
    TestSpeakers {
        channel: Option<u32>,
    },
    /// Plays one round about the listener as the given head hears it, straight to the headphones. `None` stops it.
    Audition {
        head: Option<String>,
    },
    /// Copies Sonar's presets, and its choices for channels that have none here.
    ImportSonar,
    /// Games that SteelSeries GG knows and programs with a window, to pick a new profile from
    Games,
    /// Uses the preset of a game now, by its `exe`. Empty means the desktop.
    UseProfile {
        exe: String,
    },
    OpenUi,
    Quit,
    /// The user wants to wait for an export, so Quit does not count.
    Stay,
    /// Microphones to choose from
    Inputs,
    /// Snapshot of all active capture endpoints, including virtual microphones.
    ClipInputs,
    /// Microphone test
    Mic {
        action: MicAction,
    },
    /// Review a transient voice-tuning result; only Apply writes settings.
    TuneReview {
        generation: u64,
        action: TuneReviewAction,
    },
    /// Plays a sound of the soundboard, or stops it when it plays. `quiet` keeps it out of the microphone.
    PlaySound {
        id: String,
        quiet: bool,
    },
    /// Stops one sound of the soundboard, if it plays.
    StopSound {
        id: String,
    },
    StopSounds,
    /// Voices of the voice changer
    Voices,
    /// What the soundboard plays
    Board,
    /// Looks for a new version now, whatever the settings say. The answer comes with the status.
    CheckUpdate,
    /// Installs the version that was downloaded. This program ends and starts again.
    InstallUpdate {
        #[serde(default)]
        version: Option<String>,
    },
    /// Downloads SteelSeries GG from SteelSeries, checks who made it, and starts its installer. The driver of the channels comes with it.
    GetGg,
    /// Ends that download.
    StopGg,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MicAction {
    /// Records for up to 10 seconds, only in memory
    Record,
    Play,
    Stop,
    /// Hear yourself, until `Deafen`
    Listen,
    Deafen,
    /// Records the voice for up to 10 seconds, or until `Stop`, and finds the settings that suit it.
    Tune,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TuneReviewAction {
    Finish,
    Cancel,
    Leave,
    StopPreview,
    Before,
    After,
    Apply,
    Discard,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TuneCandidate {
    pub generation: u64,
    pub found: serde_json::Value,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
#[allow(clippy::large_enum_variant)] // as above
pub enum Response {
    Ok,
    ScreenPreviewAllowed {
        allowed: bool,
        /// Empty selects the current Windows primary display. Missing denies preview in the new UI.
        #[serde(default)]
        selected_screen: Option<String>,
    },
    Config {
        #[serde(default)]
        revision: u64,
        config: Config,
    },
    /// The settings have changed since that revision.
    Old,
    Status {
        status: Status,
    },
    Stop,
    /// Command for the current recorder only, bound to a generation.
    ScreenRecording {
        generation: u64,
        active: bool,
        /// Keep capturing after Stop only if the same rolling source was already permitted.
        keep_capture: bool,
    },
    /// Answer to `Poll`: write the clip now.
    SaveClip,
    Microphone {
        off: bool,
    },
    /// Answer to `Poll`: the hotkeys are to be let go, or to be taken again.
    Keys {
        free: bool,
    },
    /// Answer to `Poll`: settings that a running recording takes over without starting again
    Rules {
        auto: AutoClip,
        review: bool,
    },
    Mixer {
        /// Master first
        strips: Vec<Strip>,
    },
    Outputs {
        /// Device id and name
        outputs: Vec<(String, String)>,
        /// Measured heads for surround
        heads: Vec<String>,
        /// Channels that Sonar has but does not show
        hidden: Vec<u32>,
    },
    Presets {
        presets: Vec<PresetEntry>,
    },
    Preset {
        data: serde_json::Value,
        changed: bool,
        /// The settings that it came with, when they were changed
        #[serde(default)]
        original: Option<serde_json::Value>,
        /// Gain in dB of the whole equaliser at `CURVE` frequencies from 20 Hz to 20 kHz, evenly spaced to the ear
        curve: Vec<f64>,
    },
    Copied {
        id: String,
    },
    Apps {
        apps: Vec<AppEntry>,
    },
    Games {
        games: Vec<Game>,
    },
    Imported {
        presets: usize,
        /// Game profiles taken over from QuickSet
        profiles: usize,
        /// Presets that could not be read, and why
        skipped: Vec<String>,
    },
    /// Id and name of every voice of the voice changer
    Voices {
        voices: Vec<(String, String)>,
    },
    Board {
        /// Sounds that play, with how far they are from 0 to 1
        playing: Vec<(String, f32)>,
        /// A program records from the microphone, so somebody can hear the sounds.
        used: bool,
    },
    /// Id and name of every microphone
    Inputs {
        inputs: Vec<(String, String)>,
    },
    Error {
        message: String,
    },
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Status {
    pub version: String,
    pub uptime_seconds: u64,
    pub capture_pid: Option<u32>,
    pub capture_restarts: u32,
    #[serde(default)]
    pub capture_problem: Option<String>,
    /// A temporary capture is active independently of the saved source settings.
    #[serde(default)]
    pub manual_desktop_capture: bool,
    #[serde(default)]
    pub screen_recording: Option<ScreenRecordingStatus>,
    #[serde(default)]
    pub screen_recording_result: Option<ScreenRecordingResult>,
    /// Muting samples leaves the microphone track and the existing buffer intact.
    #[serde(default)]
    pub clip_mic_muted: bool,
    /// None while no clip microphone is open or being checked, false if unavailable.
    #[serde(default)]
    pub clip_mic_available: Option<bool>,
    pub game: Option<String>,
    pub last_clip: Option<Result<String, String>>,
    /// Clips of the match that has just ended, until they were looked at
    #[serde(default)]
    pub review: Vec<String>,
    /// `None` while the sound path is off
    pub sound: Option<Sound>,
    /// `exe` of the game whose profile is in use, `None` on the desktop
    pub profile: Option<String>,
    /// SteelSeries Sonar is running too
    pub sonar: bool,
    /// Why the settings file could not be used
    #[serde(default)]
    pub problem: Option<String>,
    #[serde(default)]
    pub source: Source,
    #[serde(default)]
    pub update: Update,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScreenRecordingPhase {
    Starting,
    Recording,
    Saving,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScreenRecordingStatus {
    pub generation: u64,
    pub phase: ScreenRecordingPhase,
    pub elapsed_seconds: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScreenRecordingResult {
    pub result: Result<String, String>,
    pub interrupted: Option<String>,
}

/// Which channels there are, and where they can come from
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Source {
    /// Windows has the channels, switched on or not.
    pub channels: bool,
    /// SteelSeries GG is installed.
    pub gg: bool,
    /// SteelSeries GG starts with Windows.
    #[serde(default)]
    pub gg_starts: bool,
    /// There are presets of Sonar to import. They outlive an uninstall of GG.
    pub presets: bool,
    /// This program has a copy of Sonar's driver.
    pub copy: bool,
    /// The drivers for our own channels are here. Steam brings them along.
    #[serde(default)]
    pub steam: bool,
    /// The channels are our own.
    #[serde(default)]
    pub own: bool,
    /// How much of the installer of GG is here, from 0 to 1
    pub fetching: Option<f32>,
    /// That installer runs, or has ended a moment ago.
    pub installing: bool,
    /// Why it could not be had
    pub problem: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Update {
    /// Empty when there is nothing new
    pub version: String,
    /// How much of it is here, from 0 to 1
    pub done: f32,
    pub ready: bool,
    /// Somebody looks for it now.
    pub looking: bool,
    /// The last look got an answer.
    pub looked: bool,
    pub problem: Option<String>,
}

pub const CURVE: usize = 200;
pub const SMALL_CURVE: usize = 40;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Strip {
    pub channel: u32,
    pub volume: f32,
    pub muted: bool,
    /// Loudest sample since the last look
    pub peak: f32,
    /// The same for the left and the right side alone
    #[serde(default)]
    pub sides: [f32; 2],
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AppEntry {
    /// 0 for a program on a real device, 9 when it is there to go past the mixer
    pub channel: u32,
    pub name: String,
    /// File name in small letters
    pub exe: String,
    /// Known to choose a device of its own, whatever Windows says
    pub stubborn: bool,
    /// Heard right now, not only connected
    pub active: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PresetEntry {
    pub id: String,
    pub name: String,
    pub favourite: bool,
    pub built_in: bool,
    /// Its settings are not the ones it came with
    pub changed: bool,
    /// The equaliser in dB, from 20 Hz to 20 kHz like `Preset::curve` but with `SMALL_CURVE` points
    pub curve: Vec<f32>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Sound {
    /// Device id, `None` when there is nothing to play on
    pub output: Option<String>,
    /// Device id of each channel that plays
    pub outputs: Vec<(u32, String)>,
    pub underruns: u32,
    /// What went wrong when Sonar's effect was taken off
    pub problem: Option<String>,
    /// Channels that should be a default device of Windows and are not, so that programs go past us: Game for all programs,
    /// Chat for calls and Mic for recording
    #[serde(default)]
    pub astray: Vec<u32>,
    pub mic: Mic,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Mic {
    /// Device id of the microphone in use. None while no app records.
    pub input: Option<String>,
    /// Why no app hears the microphone
    pub problem: Option<String>,
    #[serde(default)]
    pub echo_reference_failed: bool,
    pub recording: bool,
    pub playing: bool,
    pub listening: bool,
    /// Length of the test recording in seconds
    pub recorded: f32,
    /// That recording is for `MicAction::Tune`.
    #[serde(default)]
    pub tuning: bool,
    #[serde(default)]
    pub analysing: bool,
    /// Binds all test/review actions to their current session.
    #[serde(default)]
    pub tune_generation: Option<u64>,
    /// The saved correction in the current voice plan, not the other Studio effects.
    #[serde(default)]
    pub studio_active: bool,
    /// A proposed correction, never part of the saved settings until applied.
    #[serde(default)]
    pub candidate: Option<TuneCandidate>,
    /// Why the last tuning found nothing
    #[serde(default)]
    pub untuned: Option<String>,
}

pub fn pipe_name() -> String {
    // Pipes are shared by everybody who is signed in to this PC, and each of them can run the program.
    let mut session = 0;
    // SAFETY: the number lives through the call. Without it, one user at a time still works.
    let _ = unsafe { ProcessIdToSessionId(std::process::id(), &mut session) };
    format!(r"\\.\pipe\RustySteelGG{}-s{session}", crate::instance())
}

/// One end of a connection.
pub struct Conn(BufReader<File>);

impl Conn {
    pub fn send<T: Serialize>(&mut self, msg: &T) -> io::Result<()> {
        let mut line = serde_json::to_vec(msg)?;
        line.push(b'\n');
        self.0.get_mut().write_all(&line)
    }

    /// `None` when the other side has gone.
    pub fn receive<T: DeserializeOwned>(&mut self) -> io::Result<Option<T>> {
        let mut line = Vec::new();
        match (&mut self.0).take(MAX_LINE).read_until(b'\n', &mut line) {
            Ok(0) => return Ok(None),
            Err(e) if e.kind() == io::ErrorKind::BrokenPipe => return Ok(None),
            r => r?,
        };
        if line.last() != Some(&b'\n') {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "cut off or too long message"));
        }
        Ok(Some(serde_json::from_slice(&line)?))
    }

    pub fn ask(&mut self, req: &Request) -> io::Result<Response> {
        self.send(req)?;
        self.receive()?.ok_or_else(|| io::ErrorKind::BrokenPipe.into())
    }
}

/// Connects to the main process, waiting up to `wait` for it to be there.
pub fn connect(name: &str, wait: Duration) -> io::Result<Conn> {
    let start = Instant::now();
    loop {
        match File::options().read(true).write(true).open(name) {
            Ok(f) => return Ok(Conn(BufReader::new(f))),
            Err(e) if start.elapsed() < wait && (e.kind() == io::ErrorKind::NotFound || e.raw_os_error() == Some(ERROR_PIPE_BUSY.0 as i32)) => {
                std::thread::sleep(Duration::from_millis(30));
            }
            Err(e) => return Err(e),
        }
    }
}

pub struct Server {
    name: HSTRING,
    next: File,
}

impl Server {
    /// Fails when another process already owns the pipe name.
    pub fn bind(name: &str) -> io::Result<Self> {
        let name = HSTRING::from(name);
        Ok(Self {
            next: create(&name, true)?,
            name,
        })
    }

    /// Waits for the next client.
    pub fn accept(&mut self) -> io::Result<Conn> {
        loop {
            let h = HANDLE(self.next.as_raw_handle());
            // SAFETY: the handle is a pipe instance owned by `self.next`.
            let r = unsafe { ConnectNamedPipe(h, None) };
            // The new instance exists before the old one goes, so a client always finds the pipe.
            let conn = std::mem::replace(&mut self.next, create(&self.name, false)?);
            match r {
                Err(e) if e.code() == ERROR_NO_DATA.to_hresult() => continue, // came and left before we looked
                Err(e) if e.code() != ERROR_PIPE_CONNECTED.to_hresult() => return Err(e.into()),
                _ => return Ok(Conn(BufReader::new(conn))),
            }
        }
    }
}

fn create(name: &HSTRING, first: bool) -> io::Result<File> {
    let mut sd = PSECURITY_DESCRIPTOR::default();
    // SAFETY: `sd` receives a LocalAlloc block that is freed below, after the pipe has copied it.
    // The returned handle is valid and owned by nobody else, so File may take it.
    unsafe {
        // Full access for the owner and SYSTEM only.
        ConvertStringSecurityDescriptorToSecurityDescriptorW(w!("D:P(A;;GA;;;OW)(A;;GA;;;SY)"), 1, &mut sd, None)?;
        let sa = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: sd.0,
            bInheritHandle: false.into(),
        };
        let mode = if first {
            PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE
        } else {
            PIPE_ACCESS_DUPLEX
        };
        let h = CreateNamedPipeW(
            name,
            mode,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            PIPE_UNLIMITED_INSTANCES,
            65536,
            65536,
            0,
            Some(&sa),
        );
        let err = io::Error::last_os_error();
        LocalFree(Some(HLOCAL(sd.0)));
        if h.is_invalid() {
            return Err(err);
        }
        Ok(File::from_raw_handle(h.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn name(t: &str) -> String {
        format!(r"\\.\pipe\rustysteel-test-{t}-{}", std::process::id())
    }

    #[test]
    fn desktop_capture_and_master_pause_use_explicit_ipc_messages() {
        let start = Request::DesktopCapture { active: true };
        assert_eq!(
            serde_json::to_value(&start).unwrap(),
            serde_json::json!({"type": "desktop_capture", "active": true})
        );
        assert_eq!(
            serde_json::from_value::<Request>(serde_json::json!({"type": "desktop_capture", "active": false})).unwrap(),
            Request::DesktopCapture { active: false }
        );
        assert_eq!(
            serde_json::from_value::<Request>(serde_json::json!({"type": "set_recording_enabled", "enabled": false})).unwrap(),
            Request::SetRecordingEnabled { enabled: false }
        );
        let mut status = Status::default();
        assert!(!status.manual_desktop_capture);
        status.manual_desktop_capture = true;
        status.clip_mic_muted = true;
        let mut old = serde_json::to_value(&status).unwrap();
        assert_eq!(old["manual_desktop_capture"], true);
        assert_eq!(old.as_object_mut().unwrap().remove("clip_mic_muted"), Some(true.into()));
        old.as_object_mut().unwrap().remove("manual_desktop_capture");
        let previous = serde_json::from_value::<Status>(old).unwrap();
        assert!(!previous.manual_desktop_capture && !previous.clip_mic_muted);
    }

    #[test]
    fn clip_microphone_availability_round_trips_independently_of_mute() {
        assert_eq!(Status::default().clip_mic_available, None);
        for available in [None, Some(false), Some(true)] {
            for muted in [false, true] {
                let status = Status {
                    clip_mic_available: available,
                    clip_mic_muted: muted,
                    ..Status::default()
                };
                let text = serde_json::to_string(&status).unwrap();
                let read: Status = serde_json::from_str(&text).unwrap();
                assert_eq!(read.clip_mic_available, available);
                assert_eq!(read.clip_mic_muted, muted);
            }
        }
    }

    #[test]
    fn status_without_clip_microphone_availability_is_still_read() {
        for muted in [false, true] {
            let status = Status {
                clip_mic_available: Some(true),
                clip_mic_muted: muted,
                ..Status::default()
            };
            let mut old = serde_json::to_value(&status).unwrap();
            assert_eq!(old.as_object_mut().unwrap().remove("clip_mic_available"), Some(true.into()));
            let previous = serde_json::from_value::<Status>(old).unwrap();
            assert_eq!(previous.clip_mic_available, None);
            assert_eq!(previous.clip_mic_muted, muted);
        }
    }

    #[test]
    fn clip_saved_witness_is_optional_and_preserves_exact_windows_identity() {
        let old = Request::ClipSaved {
            result: Ok("synthetic.mp4".into()),
            title: Some("Ace".into()),
            auto_file: None,
            marks: vec![],
        };
        let mut json = serde_json::to_value(&old).unwrap();
        assert!(json.get("auto_file").is_none(), "old requests may omit the witness");
        assert_eq!(serde_json::from_value::<Request>(json.clone()).unwrap(), old);
        let stamp = serde_json::json!({"volume": 42, "index": u64::MAX - 7, "bytes": 1234, "modified_ticks": 134_000_000_000_000_000u64});
        json["auto_file"] = stamp.clone();
        let new = serde_json::from_value::<Request>(json).unwrap();
        assert!(matches!(new, Request::ClipSaved { auto_file: Some(_), .. }));
        assert_eq!(serde_json::to_value(new).unwrap()["auto_file"], stamp);
    }

    #[test]
    fn install_update_can_bind_to_the_confirmed_version_and_read_old_requests() {
        let old: Request = serde_json::from_str(r#"{"type":"install_update"}"#).unwrap();
        assert_eq!(old, Request::InstallUpdate { version: None });
        let chosen = Request::InstallUpdate {
            version: Some("1.2.3".into()),
        };
        let json = serde_json::to_string(&chosen).unwrap();
        assert_eq!(serde_json::from_str::<Request>(&json).unwrap(), chosen);
    }

    #[test]
    fn stop_sound_round_trips_by_id_separately_from_stop_sounds() {
        let one = Request::StopSound { id: "s1".into() };
        assert_eq!(serde_json::to_value(&one).unwrap(), serde_json::json!({"type": "stop_sound", "id": "s1"}));
        assert_eq!(
            serde_json::from_value::<Request>(serde_json::json!({"type": "stop_sound", "id": "s1"})).unwrap(),
            one
        );
        assert_eq!(
            serde_json::from_value::<Request>(serde_json::json!({"type": "stop_sounds"})).unwrap(),
            Request::StopSounds
        );
    }

    #[test]
    fn ask_and_answer_then_notice_the_client_leaving() {
        let n = name("ask");
        let mut s = Server::bind(&n).unwrap();
        let t = std::thread::spawn(move || {
            let mut c = s.accept().unwrap();
            assert_eq!(c.receive().unwrap(), Some(Request::Hello { role: Role::Ui, pid: 7 }));
            c.send(&Response::Ok).unwrap();
            assert_eq!(c.receive::<Request>().unwrap(), None);
        });
        let mut c = connect(&n, Duration::from_secs(2)).unwrap();
        assert_eq!(c.ask(&Request::Hello { role: Role::Ui, pid: 7 }).unwrap(), Response::Ok);
        drop(c);
        t.join().unwrap();
    }

    #[test]
    fn several_clients_and_one_owner() {
        let n = name("many");
        let mut s = Server::bind(&n).unwrap();
        assert!(Server::bind(&n).is_err());
        let t = std::thread::spawn(move || {
            let conns: Vec<Conn> = (0..5).map(|_| s.accept().unwrap()).collect();
            for mut c in conns {
                c.receive::<Request>().unwrap();
                c.send(&Response::Stop).unwrap();
            }
        });
        let conns: Vec<Conn> = (0..5).map(|_| connect(&n, Duration::from_secs(2)).unwrap()).collect();
        for mut c in conns {
            assert_eq!(c.ask(&Request::Poll).unwrap(), Response::Stop);
        }
        t.join().unwrap();
    }

    #[test]
    fn garbage_is_an_error_not_a_crash() {
        let n = name("bad");
        let mut s = Server::bind(&n).unwrap();
        let t = std::thread::spawn(move || s.accept().unwrap().receive::<Request>());
        let mut c = connect(&n, Duration::from_secs(2)).unwrap();
        c.0.get_mut().write_all(b"{nope\n").unwrap();
        assert!(t.join().unwrap().is_err());
    }

    #[test]
    fn a_client_that_leaves_at_once_does_not_hold_up_the_next() {
        let n = name("gone");
        let mut s = Server::bind(&n).unwrap();
        drop(connect(&n, Duration::from_secs(2)).unwrap());
        let t = std::thread::spawn(move || s.accept().unwrap().receive::<Request>().unwrap());
        let mut c = connect(&n, Duration::from_secs(2)).unwrap();
        c.send(&Request::Poll).unwrap();
        assert_eq!(t.join().unwrap(), Some(Request::Poll));
    }
}
