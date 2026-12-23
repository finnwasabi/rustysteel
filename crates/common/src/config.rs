//! User settings, stored as TOML. A missing key falls back to its default, a broken file is set aside, never overwritten.
use crate::games::Game;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, fs, io, path::Path};

pub const FILE: &str = "config.toml";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Config {
    pub general: General,
    pub capture: Capture,
    pub sound: Sound,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct General {
    pub start_with_windows: bool,
    /// `light`, `dark`, or anything else to follow Windows
    pub theme: String,
    /// Where the small panel shows up: `top` or `bottom`, or a corner such as `top-left`. Anything else is `bottom`.
    pub panel: String,
    /// The first run guide was seen
    pub welcomed: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Capture {
    pub enabled: bool,
    pub clip_seconds: u32,
    pub height: u32,
    pub fps: u32,
    pub bitrate_kbps: u32,
    /// Saves the last `clip_seconds`, for example `Alt+F9`.
    pub save_hotkey: String,
    /// Empty means `Videos\RustySteelGG`.
    pub clip_dir: String,
    pub microphone: bool,
    /// Sound and message when a clip is saved
    pub notify: bool,
    /// Show the clips of SteelSeries Moments in the library too. They are never changed, only sent to the bin on request.
    pub show_gg_clips: bool,
    /// Apps recorded on the chat track.
    pub chat_apps: Vec<String>,
    /// Executables to record besides the games that are recognised by their folder.
    pub extra_games: Vec<String>,
    pub ignored_games: Vec<String>,
    /// `h264`, `hevc` or `av1`
    pub codec: String,
    /// Show the mouse pointer in clips
    pub cursor: bool,
    /// Record the screen while no game runs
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
    /// Slider position from 0 to 1, on the same curve as Windows volume
    pub master: f32,
    pub master_muted: bool,
    /// dB on top of everything. The default is as loud as Sonar with the same sliders.
    pub boost: f64,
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
    /// Play on the next device when the chosen one is gone. Otherwise the sound waits for it.
    pub fallback: bool,
    /// Hotkeys that change the first of `outputs`
    pub next_output: String,
    pub previous_output: String,
    /// The sliders of all channels move together.
    pub linked: bool,
    /// Measured head for virtual surround
    pub head: String,
    pub game: Channel,
    pub chat: Channel,
    pub media: Channel,
    pub aux: Channel,
    pub mic: Channel,
    /// Microphones by device id, best first, like `outputs`
    pub inputs: Vec<String>,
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
}

impl Default for Profiles {
    fn default() -> Self {
        Self {
            enabled: true,
            desktop: String::new(),
            desktop_key: String::new(),
            games: vec![],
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
            boost: 4.5,
            chat_mix: 0.0,
            overlay: true,
            master_up: "Ctrl+F13".into(),
            master_down: "Ctrl+F14".into(),
            master_mute: String::new(),
            outputs: vec![],
            excluded: vec![],
            fallback: true,
            next_output: String::new(),
            previous_output: String::new(),
            linked: false,
            head: "D1".into(),
            game: Channel::default(),
            chat: Channel::default(),
            media: Channel::default(),
            aux: Channel::default(),
            mic: Channel::default(),
            inputs: vec![],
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
}

impl Capture {
    /// Values the encoder can work with, whatever the file says.
    pub fn checked(mut self) -> Self {
        self.clip_seconds = self.clip_seconds.clamp(5, 600);
        self.height = self.height.clamp(360, 2160) & !1;
        self.fps = self.fps.clamp(15, 240);
        self.bitrate_kbps = self.bitrate_kbps.clamp(1_000, 150_000);
        self
    }
}

impl Default for Capture {
    fn default() -> Self {
        Self {
            enabled: true,
            clip_seconds: 60,
            height: 1080,
            fps: 60,
            bitrate_kbps: 20_000,
            save_hotkey: "Alt+F9".into(),
            clip_dir: String::new(),
            microphone: true,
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
            auto: AutoClip::default(),
        }
    }
}

impl Config {
    /// Returns the settings, plus a warning when the file could not be used.
    pub fn load(dir: &Path) -> (Self, Option<String>) {
        let path = dir.join(FILE);
        let text = match fs::read_to_string(&path) {
            Ok(t) => t,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return (Self::default(), None),
            Err(e) => return (Self::default(), Some(format!("cannot read {}: {e}", path.display()))),
        };
        match toml::from_str(&text) {
            Ok(c) => (c, None),
            Err(e) => {
                let kept = (1..).map(|n| dir.join(format!("config.broken-{n}.toml"))).find(|p| !p.exists()).unwrap();
                let note = match fs::rename(&path, &kept) {
                    Ok(()) => format!("kept as {}", kept.display()),
                    Err(e) => format!("and could not be set aside: {e}"),
                };
                (Self::default(), Some(format!("settings file is broken, {note}: {e}")))
            }
        }
    }

    /// Writes to a temporary file first, so a crash cannot leave half a settings file.
    pub fn save(&self, dir: &Path) -> io::Result<()> {
        fs::create_dir_all(dir)?;
        let tmp = dir.join("config.toml.tmp");
        fs::write(&tmp, toml::to_string_pretty(self).map_err(io::Error::other)?)?;
        fs::rename(tmp, dir.join(FILE))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("rustysteel-config-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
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
    fn missing_keys_use_defaults() {
        let d = dir("partial");
        fs::write(d.join(FILE), "[capture]\nfps = 30\n").unwrap();
        let (c, w) = Config::load(&d);
        assert_eq!((c.capture.fps, c.capture.clip_seconds, w), (30, 60, None));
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
}
