//! User settings, stored as TOML. A missing key falls back to its default, a broken file is copied before anything replaces it.
use crate::games::Game;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs, io,
    path::Path,
    sync::atomic::{AtomicBool, Ordering::Relaxed},
};
use toml::{Table, Value};
use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};

pub const FILE: &str = "config.toml";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Config {
    pub general: General,
    pub capture: Capture,
    pub sound: Sound,
    pub board: Board,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct General {
    pub start_with_windows: bool,
    /// `light`, `dark`, or anything else to follow Windows
    pub theme: String,
    /// Where the small panel shows up: `top` or `bottom`, or a corner such as `top-left`. Anything else is `bottom`.
    pub panel: String,
    /// The first run guide was seen
    pub welcomed: bool,
    /// Explicit UI language; empty on first install until the user selects one.
    pub language: String,
    /// The user does not want to hear that Windows plays on another device than our channels
    pub own_default: bool,
    /// The user wants SteelSeries GG to start with Windows, too
    pub gg_may_start: bool,
    /// Look for new versions once a day, and download them while no game runs
    pub updates: bool,
}

impl Default for General {
    fn default() -> Self {
        Self {
            start_with_windows: false,
            theme: String::new(),
            panel: String::new(),
            welcomed: false,
            language: String::new(),
            own_default: false,
            gg_may_start: false,
            updates: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Capture {
    /// Master pause for every recording source, including the recording hotkey.
    pub enabled: bool,
    /// Record recognised games. Independent of the desktop source.
    pub games: bool,
    pub clip_seconds: u32,
    pub height: u32,
    pub fps: u32,
    pub bitrate_kbps: u32,
    /// Saves the last `clip_seconds`, for example `Alt+S`.
    pub save_hotkey: String,
    /// Empty means `Videos\RustySteel`.
    pub clip_dir: String,
    pub microphone: bool,
    /// Empty follows the Windows default input; otherwise use only this capture endpoint.
    pub microphone_device: String,
    /// Record what plays on the Media and Aux channels, each on a track of its own
    pub media: bool,
    /// Sound and message when a clip is saved
    pub notify: bool,
    /// Show the clips of SteelSeries Moments in the library too. They are never changed, only sent to the bin on request.
    pub show_gg_clips: bool,
    /// Where they are. Empty means `Videos\SteelSeries Moments`.
    pub gg_clip_dir: String,
    /// Apps recorded on the chat track.
    pub chat_apps: Vec<String>,
    /// Executables to record besides the games that are recognised by their folder.
    pub extra_games: Vec<String>,
    pub ignored_games: Vec<String>,
    /// `h264`, `hevc` or `av1`
    pub codec: String,
    /// Show the mouse pointer in clips
    pub cursor: bool,
    /// Record the screen outside recognised games, or continuously when games is on too
    pub desktop: bool,
    /// Turns `desktop` on and off
    pub desktop_hotkey: String,
    /// Windows' name of the screen for `desktop`, empty for the main one
    pub screen: String,
    /// Turns the recording as a whole on and off
    pub hotkey: String,
    /// Turns the microphone in the recording on and off
    pub mic_hotkey: String,
    /// Loudness of the sound for a saved clip, from 0 to 1
    pub notify_volume: f32,
    /// Open the window with the new clips when a game has ended
    pub review: bool,
    /// Trims, stars, names and the folder of the clips were taken over from SteelSeries Moments
    pub gg_notes: bool,
    pub auto: AutoClip,
}

/// Clips that are saved when something happens in a game
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AutoClip {
    pub enabled: bool,
    /// Names of the rules that are on, see `events.rs` of the capture process
    pub rules: Vec<String>,
    /// Automatic clips without a star that are kept. Older ones go to the recycle bin. 0 keeps them all.
    pub keep: u32,
}

/// The voice changer
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Voice {
    pub on: bool,
    /// Id of a voice, or `custom`
    pub kind: String,
    /// From 0 to 1
    pub strength: f32,
    /// Semitones of the custom voice
    pub pitch: f32,
    pub formant: f32,
    /// Switches it on and off.
    pub key: String,
}

impl Default for Voice {
    fn default() -> Self {
        Self {
            on: false,
            kind: "deep".into(),
            strength: 1.0,
            pitch: 0.0,
            formant: 0.0,
            key: String::new(),
        }
    }
}

/// What makes the user's own voice sound better, whatever preset is on
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Studio {
    /// Uses `found`
    pub on: bool,
    /// Softens sharp s sounds.
    pub sharp: bool,
    /// Tames the pops of p and b.
    pub plosive: bool,
    /// Keeps the voice at one loudness.
    pub level: bool,
    /// The equaliser that was found for this voice, as the sound engine writes it
    pub found: Option<serde_json::Value>,
}

/// The soundboard
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Board {
    /// How loud the sounds are in the microphone and for the user, from 0 to 1
    pub mic: f32,
    pub own: f32,
    /// Makes all sounds as loud as each other.
    pub even: bool,
    /// Several sounds may play at once. Otherwise a new one ends the last.
    pub overlap: bool,
    pub stop_key: String,
    pub sounds: Vec<Noise>,
}

impl Default for Board {
    fn default() -> Self {
        Self {
            mic: 0.8,
            own: 0.5,
            even: true,
            overlap: false,
            stop_key: String::new(),
            sounds: vec![],
        }
    }
}

/// One sound of the soundboard, see `board`
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Noise {
    /// Name of its file
    pub id: String,
    pub name: String,
    pub key: String,
    /// The user's choice, 1 leaves it as it is
    pub volume: f32,
    /// Gain that makes it as loud as the others
    pub even: f32,
    pub seconds: f32,
}

impl Default for Noise {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            key: String::new(),
            volume: 1.0,
            even: 1.0,
            seconds: 0.0,
        }
    }
}

impl Default for AutoClip {
    fn default() -> Self {
        let rules = [
            "valorant_ace",
            "valorant_clutch",
            "valorant_three_kills",
            "valorant_headshot",
            "league_multikill",
            "league_steal",
            "league_low_health",
        ];
        Self {
            enabled: false,
            rules: rules.map(String::from).into(),
            keep: 0,
        }
    }
}

/// The sound path. Off by default: while Sonar runs, everything would be heard twice.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Sound {
    pub enabled: bool,
    /// Take Sonar's own effect off the channels while the sound path runs. Without this everything is heard twice.
    pub take_over: bool,
    /// Reference level for proportional playback adjustments, from 0 to 1.
    pub master: f32,
    pub master_muted: bool,
    /// dB on top of everything. The default is as loud as Sonar with the same sliders.
    pub extra: f64,
    /// From -1, only Game, to 1, only Chat
    pub chat_mix: f32,
    /// Show the volume on screen when a key or knob changes it
    pub overlay: bool,
    /// Such as `Ctrl+F13`. Empty means none.
    pub master_up: String,
    pub master_down: String,
    pub master_mute: String,
    /// Device ids, best first. When none of them is there, any real device is used.
    pub outputs: Vec<String>,
    /// Devices that are never used
    pub excluded: Vec<String>,
    /// Use the next device or microphone when the chosen one is gone. Otherwise the sound waits for it.
    pub fallback: bool,
    /// Hotkeys that change the first of `outputs`
    pub next_output: String,
    pub previous_output: String,
    /// Measured head for virtual surround
    pub head: String,
    pub game: Channel,
    pub chat: Channel,
    pub media: Channel,
    pub aux: Channel,
    /// The Aux channel was added.
    pub with_aux: bool,
    pub mic: Channel,
    /// dB that the microphone is louder than Windows and its own knob make it, from 0 to 30
    pub mic_boost: f64,
    /// Go past the effects that Windows and the maker put on the microphone
    pub mic_raw: bool,
    /// Always use the shared Windows mixer for the virtual microphone.
    pub mic_compatibility: bool,
    pub voice: Voice,
    pub studio: Studio,
    /// Microphones by device id, best first, like `outputs`
    pub inputs: Vec<String>,
    /// Microphones that are never used
    pub excluded_inputs: Vec<String>,
    /// Sonar's lists of devices that it never uses were taken over. That happens once, so that the user can empty ours.
    pub exclusions_taken: bool,
    pub profiles: Profiles,
    /// Channel number of each program that has one, by its file name in small letters
    pub routes: BTreeMap<String, u32>,
}

/// Presets for the Game channel that follow the game being played
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Profiles {
    pub enabled: bool,
    /// Used while no game runs. Empty means the preset from before the game.
    pub desktop: String,
    pub desktop_key: String,
    pub games: Vec<Game>,
    /// The preset from before the game that runs now. Saved, because this program can end during a game.
    pub before: Option<String>,
}

impl Default for Profiles {
    fn default() -> Self {
        Self {
            enabled: true,
            desktop: String::new(),
            desktop_key: String::new(),
            games: vec![],
            before: None,
        }
    }
}

impl Default for Sound {
    fn default() -> Self {
        Self {
            enabled: false,
            take_over: true,
            master: 1.0,
            master_muted: false,
            extra: 0.0,
            chat_mix: 0.0,
            overlay: true,
            master_up: String::new(),
            master_down: String::new(),
            master_mute: String::new(),
            outputs: vec![],
            excluded: vec![],
            fallback: true,
            next_output: String::new(),
            previous_output: String::new(),
            head: "D1".into(),
            game: Channel::default(),
            chat: Channel::default(),
            media: Channel::default(),
            aux: Channel::default(),
            with_aux: false,
            mic: Channel::default(),
            mic_boost: 0.0,
            mic_raw: false,
            mic_compatibility: false,
            voice: Voice::default(),
            studio: Studio::default(),
            inputs: vec![],
            excluded_inputs: vec![],
            exclusions_taken: false,
            profiles: Profiles::default(),
            routes: BTreeMap::new(),
        }
    }
}

/// Volume is not here: it is the Windows volume of the virtual device, so that everything shows the same slider.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Channel {
    /// Id of a preset in the `presets` folder. Empty leaves the sound as it is.
    pub preset: String,
    /// Id of a device for this channel alone. Empty means the same as Master.
    pub output: String,
    /// Hotkeys, empty means none
    pub up: String,
    pub down: String,
    pub mute: String,
    /// Hotkeys that change `output`, or for Mic the first of `inputs`
    pub next_output: String,
    pub previous_output: String,
}

impl Capture {
    pub fn active(&self) -> bool {
        self.enabled && (self.games || self.desktop)
    }

    /// Values the encoder can work with, whatever the file says.
    pub fn checked(mut self) -> Self {
        self.height = self.height.clamp(360, 2160) & !1;
        self.fps = self.fps.clamp(15, 240);
        self.bitrate_kbps = self.bitrate_kbps.clamp(1_000, 150_000);
        let fits = (memory_for_clips() / self.memory_per_second()).min(LONGEST as u64) as u32;
        self.clip_seconds = self.clip_seconds.clamp(5, fits.max(5));
        self
    }

    /// Bytes that the recording keeps in memory for each second: the picture, and up to five tracks of sound that is not encoded yet
    fn memory_per_second(&self) -> u64 {
        self.bitrate_kbps as u64 * 125 + 5 * 48_000 * 4
    }

    pub fn memory(&self) -> u64 {
        self.memory_per_second() * self.clip_seconds as u64
    }

    /// Refuses a change that would take the memory away from the game. Steps in the right direction are always fine.
    pub fn check_memory(&self, before: &Self, room: u64) -> io::Result<()> {
        if self.memory() <= room.max(before.memory()) {
            return Ok(());
        }
        Err(io::Error::other(format!(
            "clips of this length and quality need {:.1} GB of memory, and {:.1} GB is the most this PC should give. \
             Choose shorter clips or a lower quality",
            self.memory() as f64 / 1e9,
            room as f64 / 1e9
        )))
    }
}

/// Longest clip in seconds
const LONGEST: u32 = 1200;

/// The part of the memory of this PC that a recording may take, in bytes: a quarter
pub fn memory_for_clips() -> u64 {
    let mut m = MEMORYSTATUSEX {
        dwLength: size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    // SAFETY: the size is set as required, and the struct lives through the call.
    match unsafe { GlobalMemoryStatusEx(&mut m) } {
        Ok(()) => m.ullTotalPhys / 4,
        Err(_) => 2 << 30,
    }
}

impl Default for Capture {
    fn default() -> Self {
        Self {
            enabled: true,
            games: true,
            clip_seconds: 60,
            height: 1080,
            fps: 60,
            bitrate_kbps: 20_000,
            save_hotkey: "Alt+S".into(),
            clip_dir: String::new(),
            microphone: true,
            microphone_device: String::new(),
            media: true,
            notify: true,
            show_gg_clips: true,
            chat_apps: vec!["Discord.exe".into()],
            extra_games: vec![],
            ignored_games: vec!["wallpaper32.exe".into(), "wallpaper64.exe".into()],
            codec: "h264".into(),
            cursor: true,
            desktop: false,
            desktop_hotkey: String::new(),
            screen: String::new(),
            hotkey: String::new(),
            mic_hotkey: String::new(),
            notify_volume: 1.0,
            review: true,
            gg_notes: false,
            gg_clip_dir: String::new(),
            auto: AutoClip::default(),
        }
    }
}

impl Config {
    /// Returns the settings, plus a warning when the file could not be used.
    pub fn load(dir: &Path) -> (Self, Option<String>) {
        let path = dir.join(FILE);
        let data = match crate::patiently(|| fs::read(&path)) {
            Ok(t) => t,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return (Self::default(), None),
            Err(e) => {
                // It may be fine, so nothing may write over it.
                KEEP.store(true, Relaxed);
                return (Self::default(), Some(format!("cannot read {}: {e}", path.display())));
            }
        };
        let found = str::from_utf8(&data).map_err(|e| e.to_string());
        let error = match found.and_then(|t| toml::from_str(t).map_err(|e| e.to_string())) {
            Ok(c) => return (c, None),
            Err(e) => e,
        };
        // Only a copy goes aside. The file itself stays until a good one takes its place, so a failure here loses nothing.
        let note = match crate::keep_copy(&path, &data) {
            Ok(kept) => format!("kept as {}", kept.display()),
            Err(e) => {
                KEEP.store(true, Relaxed);
                format!("and could not be copied: {e}")
            }
        };
        let Some((c, dropped)) = str::from_utf8(&data).ok().and_then(salvage) else {
            return (Self::default(), Some(format!("settings file is broken, {note}: {error}")));
        };
        let mut said = format!("settings file is broken, {note}. All of it is used but {}", dropped.join(", "));
        // When this fails the broken file is still there, and the next start finds the same good part in it.
        if let (false, Err(e)) = (KEEP.load(Relaxed), c.save(dir)) {
            said += &format!(". The rest could not be saved: {e}");
        }
        (c, Some(said))
    }

    pub fn save(&self, dir: &Path) -> io::Result<()> {
        if KEEP.load(Relaxed) {
            return Err(io::Error::other(
                "the settings file could not be read, so it is left alone. Restart RustySteel to try again",
            ));
        }
        fs::create_dir_all(dir)?;
        crate::write(&dir.join(FILE), toml::to_string_pretty(self).map_err(io::Error::other)?.as_bytes())
    }
}

/// Everything that can be used in a file with a value of a wrong kind in it, and the names of what cannot. `None` when it is no
/// TOML at all.
fn salvage(text: &str) -> Option<(Config, Vec<String>)> {
    let mut dropped = vec![];
    let fits = |v: &Value| Config::deserialize(v.clone()).is_ok();
    let good = mend(Value::Table(toml::from_str(text).ok()?), "", &fits, &mut dropped)?;
    Some((Config::deserialize(good).ok()?, dropped))
}

/// Takes out of a value what does not fit, down to the last table and list.
fn mend(value: Value, name: &str, fits: &dyn Fn(&Value) -> bool, dropped: &mut Vec<String>) -> Option<Value> {
    if fits(&value) {
        return Some(value);
    }
    match value {
        Value::Table(all) if fits(&Table::new().into()) => {
            let mut good = Table::new();
            for (key, value) in all {
                let with = |v: &Value| {
                    let mut t = good.clone();
                    t.insert(key.clone(), v.clone());
                    fits(&t.into())
                };
                let name = if name.is_empty() { key.clone() } else { format!("{name}.{key}") };
                if let Some(v) = mend(value, &name, &with, dropped) {
                    good.insert(key, v);
                }
            }
            Some(good.into())
        }
        Value::Array(all) if fits(&Value::Array(vec![])) => {
            let mut good = vec![];
            for (n, value) in all.into_iter().enumerate() {
                let with = |v: &Value| fits(&Value::Array(good.iter().chain([v]).cloned().collect()));
                if let Some(v) = mend(value, &format!("{name} {}", n + 1), &with, dropped) {
                    good.push(v);
                }
            }
            Some(good.into())
        }
        _ => {
            dropped.push(name.into());
            None
        }
    }
}

/// The settings on disk could be neither read nor copied.
static KEEP: AtomicBool = AtomicBool::new(false);

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder that goes when the test is over.
    struct Dir(std::path::PathBuf);
    impl std::ops::Deref for Dir {
        type Target = Path;
        fn deref(&self) -> &Path {
            &self.0
        }
    }
    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn dir(name: &str) -> Dir {
        let d = std::env::temp_dir().join(format!("rustysteel-config-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        Dir(d)
    }

    #[test]
    fn round_trip() {
        let d = dir("round");
        let mut c = Config::default();
        c.capture.clip_seconds = 45;
        c.sound.routes.insert("my game.exe".into(), 4);
        c.save(&d).unwrap();
        assert_eq!(Config::load(&d), (c, None));
    }

    #[test]
    fn legacy_capture_without_microphone_device_uses_the_windows_default() {
        let d = dir("legacy-clip-mic-device");
        for microphone in [false, true] {
            fs::write(
                d.join(FILE),
                format!("[capture]\nfps = 30\nclip_seconds = 45\ndesktop = true\ngames = false\nmicrophone = {microphone}\n"),
            )
            .unwrap();
            let (c, w) = Config::load(&d);
            assert_eq!(w, None);
            assert_eq!(c.capture.microphone, microphone);
            assert_eq!(c.capture.microphone_device, "");
            assert_eq!((c.capture.fps, c.capture.clip_seconds), (30, 45));
            assert!(c.capture.desktop);
            assert!(!c.capture.games);
        }
    }

    #[test]
    fn explicit_microphone_device_round_trips_even_when_the_track_is_off() {
        let d = dir("explicit-clip-mic-device");
        let id = r"Synthetic\Mic#{Opaque-Id}.01";
        for microphone in [false, true] {
            let mut c = Config::default();
            c.capture.microphone = microphone;
            c.capture.microphone_device = id.into();
            c.capture.fps = 30;
            c.capture.clip_seconds = 45;
            c.sound.excluded = vec!["synthetic-excluded-device".into()];
            c.sound.mic_boost = 6.0;
            c.sound.mic_compatibility = true;
            c.save(&d).unwrap();

            let (loaded, w) = Config::load(&d);
            assert_eq!(w, None);
            assert_eq!(loaded.capture.microphone, microphone);
            assert_eq!(loaded.capture.microphone_device, id);
            // Covers the global microphone, the outputs and every other capture setting.
            assert_eq!(loaded.sound, c.sound);
            assert_eq!(loaded, c);
        }
    }

    #[test]
    fn master_keyboard_bindings_are_opt_in() {
        let sound = Sound::default();
        assert!([
            sound.master_up,
            sound.master_down,
            sound.master_mute,
            sound.next_output,
            sound.previous_output
        ]
        .iter()
        .all(String::is_empty));
    }

    #[test]
    fn legacy_linked_playback_is_ignored_without_losing_other_settings() {
        let d = dir("legacy-link");
        let mut c = Config::default();
        c.sound.master = 0.42;
        c.sound.game.preset = "game-custom".into();
        c.sound.routes.insert("music.exe".into(), 4);
        c.capture.clip_seconds = 45;
        let mut legacy: toml::Value = toml::from_str(&toml::to_string(&c).unwrap()).unwrap();
        legacy["sound"]
            .as_table_mut()
            .unwrap()
            .insert("capped".into(), toml::Value::try_from([0.8, 0.0, 0.6, 1.0]).unwrap());
        legacy["sound"]
            .as_table_mut()
            .unwrap()
            .insert("linked".into(), toml::Value::Boolean(true));
        fs::write(d.join(FILE), toml::to_string(&legacy).unwrap()).unwrap();
        let (back, warning) = Config::load(&d);
        assert_eq!(warning, None);
        assert_eq!(back, c);
        back.save(&d).unwrap();
        let saved: toml::Value = toml::from_str(&fs::read_to_string(d.join(FILE)).unwrap()).unwrap();
        assert!(saved["sound"].get("linked").is_none());
        assert!(saved["sound"].get("capped").is_none());
    }

    #[test]
    fn missing_keys_use_defaults() {
        let d = dir("partial");
        fs::write(d.join(FILE), "[capture]\nfps = 30\n").unwrap();
        let (c, w) = Config::load(&d);
        assert_eq!((c.capture.fps, c.capture.clip_seconds, w), (30, 60, None));
    }

    #[test]
    fn recording_sources_keep_the_old_master_pause_on_upgrade() {
        let d = dir("capture-sources");
        for (enabled, desktop) in [(false, false), (false, true), (true, false), (true, true)] {
            fs::write(d.join(FILE), format!("[capture]\nenabled = {enabled}\ndesktop = {desktop}\n")).unwrap();
            let (c, w) = Config::load(&d);
            assert_eq!(w, None);
            assert!(c.capture.games);
            assert_eq!(c.capture.desktop, desktop);
            assert_eq!(c.capture.active(), enabled);
        }
        let c = Capture {
            games: false,
            desktop: true,
            ..Default::default()
        };
        assert!(c.active());
        assert!(!Capture { desktop: false, ..c }.active());
    }

    #[test]
    fn long_clips_only_where_the_memory_is_enough() {
        let c = |clip_seconds, bitrate_kbps| Capture {
            clip_seconds,
            bitrate_kbps,
            ..Capture::default()
        };
        let room = 8 << 30;
        assert!(c(1200, 40_000).check_memory(&c(60, 40_000), room).is_ok());
        assert!(c(1200, 80_000).check_memory(&c(1200, 40_000), room).is_err());
        assert!(c(1200, 80_000).check_memory(&c(60, 80_000), room).is_err());
        // A file from elsewhere may ask for too much, and has to be changeable.
        assert!(c(900, 150_000).check_memory(&c(1200, 150_000), room).is_ok());
        let most = c(9999, 150_000).checked();
        assert!(most.clip_seconds <= LONGEST && most.memory() <= memory_for_clips().max(5 * most.memory_per_second()));
    }

    #[test]
    fn broken_file_is_kept() {
        let d = dir("broken");
        fs::write(d.join(FILE), "not toml [").unwrap();
        let (c, w) = Config::load(&d);
        assert_eq!(c, Config::default());
        assert!(w.is_some());
        assert_eq!(fs::read_to_string(d.join("config.broken-1.toml")).unwrap(), "not toml [");
    }

    #[test]
    fn one_wrong_value_costs_only_itself() {
        let d = dir("salvage");
        let text = r#"
            [general]
            theme = "dark"
            own_default = "yes"
            [capture]
            fps = -30
            clip_seconds = 45
            chat_apps = ["a.exe", 5, "b.exe"]
            [sound]
            mic = "none"
            enabled = true
            routes = { "x.exe" = 4, "y.exe" = "Chat" }
            [sound.game]
            preset = "mine"
            up = 7
            [[sound.profiles.games]]
            name = "One"
            key = 1
            [[sound.profiles.games]]
            name = "Two"
            [board]
            sounds = 3
        "#;
        fs::write(d.join(FILE), text).unwrap();
        let (c, w) = Config::load(&d);
        let mut want = Config::default();
        want.general.theme = "dark".into();
        want.capture.clip_seconds = 45;
        want.capture.chat_apps = vec!["a.exe".into(), "b.exe".into()];
        want.sound.enabled = true;
        want.sound.game.preset = "mine".into();
        want.sound.routes.insert("x.exe".into(), 4);
        want.sound.profiles.games = ["One", "Two"]
            .map(|name| Game {
                name: name.into(),
                ..Game::default()
            })
            .into();
        assert_eq!(c, want);
        let w = w.unwrap();
        let mut dropped: Vec<_> = w.split(" but ").nth(1).unwrap().split(", ").collect();
        dropped.sort();
        let all = [
            "board.sounds",
            "capture.chat_apps 2",
            "capture.fps",
            "general.own_default",
            "sound.game.up",
            "sound.mic",
            "sound.profiles.games 1.key",
            "sound.routes.y.exe",
        ];
        assert_eq!(dropped, all);
        assert_eq!(w.lines().count(), 1, "the window shows the first line");
        // The old file is kept, and the next start finds the good part.
        assert_eq!(fs::read_to_string(d.join("config.broken-1.toml")).unwrap(), text);
        assert_eq!(Config::load(&d), (want, None));
    }

    #[test]
    fn a_rescue_that_cannot_be_saved_leaves_the_file_alone() {
        let d = dir("obstructed");
        let text = "[general]\ntheme = \"dark\"\n[capture]\nfps = -30\n";
        fs::write(d.join(FILE), text).unwrap();
        // Nothing can be written while a folder has the name of the new file.
        fs::create_dir(d.join("config.part")).unwrap();
        for _ in 0..2 {
            let (c, w) = Config::load(&d);
            assert_eq!(c.general.theme, "dark");
            assert!(w.unwrap().contains("could not be saved"));
            assert_eq!(fs::read_to_string(d.join(FILE)).unwrap(), text);
            assert_eq!(fs::read_to_string(d.join("config.broken-1.toml")).unwrap(), text);
        }
        assert!(!d.join("config.broken-2.toml").exists(), "one copy is enough");
        fs::remove_dir(d.join("config.part")).unwrap();
        assert!(Config::load(&d).1.is_some());
        let (c, w) = Config::load(&d);
        assert_eq!((c.general.theme.as_str(), w), ("dark", None));
    }

    #[test]
    fn another_broken_file_does_not_replace_the_first_copy() {
        let d = dir("copies");
        for text in ["one [", "two ["] {
            fs::write(d.join(FILE), text).unwrap();
            assert!(Config::load(&d).1.is_some());
            assert_eq!(fs::read_to_string(d.join(FILE)).unwrap(), text, "it stays until something is saved");
        }
        assert_eq!(fs::read_to_string(d.join("config.broken-1.toml")).unwrap(), "one [");
        assert_eq!(fs::read_to_string(d.join("config.broken-2.toml")).unwrap(), "two [");
    }

    #[test]
    fn broken_letters_are_kept_too() {
        let d = dir("letters");
        fs::write(d.join(FILE), b"[general]\ntheme = \"\xff\"\n").unwrap();
        let (c, w) = Config::load(&d);
        assert_eq!(c, Config::default());
        assert!(w.is_some());
        assert!(d.join("config.broken-1.toml").exists());
        c.save(&d).unwrap();
        assert_eq!(Config::load(&d).1, None);
    }
}
