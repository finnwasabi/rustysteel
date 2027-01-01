//! Presets on disk, one JSON file each, with the settings in Sonar's own format. The first ones come from Sonar's database.
use rusqlite::{Connection, OpenFlags};
use rustysteel_common::games::{plain, Game};
use rustysteel_dsp::preset::Preset;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs, io,
    path::{Path, PathBuf},
};

/// Sonar's own channel numbers.
pub const GAME: u32 = 1;
pub const MIC: u32 = 2;
pub const CHAT: u32 = 3;
pub const MEDIA: u32 = 4;
pub const AUX: u32 = 5;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Stored {
    pub name: String,
    pub channel: u32,
    pub favourite: bool,
    /// Came with Sonar, not made by the user
    pub built_in: bool,
    /// Kept as it is, so that nothing gets lost that this version does not know.
    pub data: serde_json::Value,
    /// The settings as they came, once `data` has been changed
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub original: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Imported {
    /// Presets written now. Those already here are never overwritten.
    pub new: usize,
    pub skipped: Vec<String>,
    /// Channel number and preset id, as chosen in Sonar
    pub selected: Vec<(u32, String)>,
    /// Device id that Sonar plays games on
    pub output: Option<String>,
    /// Device id of the microphone that Sonar uses
    pub input: Option<String>,
}

fn gg(path: &str) -> PathBuf {
    PathBuf::from(std::env::var_os("ProgramData").unwrap_or_default())
        .join(r"SteelSeries\GG")
        .join(path)
}

/// The hotkeys that were set in SteelSeries GG, by its own numbers, written as in our settings.
pub fn hotkeys(database: &Path) -> io::Result<BTreeMap<u32, String>> {
    let read = || -> rusqlite::Result<Vec<(u32, String)>> {
        let db = Connection::open_with_flags(database, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX)?;
        let mut q = db.prepare("select id, trigger_data from keyboard_shortcuts")?;
        let all = q.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect();
        all
    };
    let all = read().map_err(|e| io::Error::other(format!("{}: {e}", database.display())))?;
    Ok(all.into_iter().filter_map(|(id, data)| Some((id, hotkey(&data)?))).collect())
}

/// `Alt+BracketLeft` for `{"hidCode":47,"modifiers":4}`. The numbers are those of USB keyboards.
fn hotkey(data: &str) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(data).ok()?;
    let code = v["hidCode"].as_u64()? as u8;
    let key = match code {
        4..=29 => ((b'A' + code - 4) as char).to_string(),
        30..=38 => ((b'1' + code - 30) as char).to_string(),
        39 => "0".into(),
        58..=69 => format!("F{}", code - 57),
        104..=115 => format!("F{}", code - 91),
        _ => [
            (45, "Minus"),
            (46, "Equal"),
            (47, "BracketLeft"),
            (48, "BracketRight"),
            (49, "Backslash"),
            (51, "Semicolon"),
            (52, "Quote"),
            (53, "Backquote"),
            (54, "Comma"),
            (55, "Period"),
            (56, "Slash"),
            (70, "PrintScreen"),
            (72, "Pause"),
            (73, "Insert"),
            (74, "Home"),
            (75, "PageUp"),
            (76, "Delete"),
            (77, "End"),
            (78, "PageDown"),
            (79, "ArrowRight"),
            (80, "ArrowLeft"),
            (81, "ArrowDown"),
            (82, "ArrowUp"),
        ]
        .iter()
        .find(|k| k.0 == code)?
        .1
        .into(),
    };
    let held = v["modifiers"].as_u64().unwrap_or(0);
    let mut out = String::new();
    for (bit, name) in [(1, "Ctrl+"), (4, "Alt+"), (2, "Shift+"), (8, "Win+")] {
        if held & bit != 0 {
            out += name;
        }
    }
    Some(out + &key)
}

pub fn hotkey_database() -> PathBuf {
    gg(r"db\database.db")
}

pub fn sonar_database() -> PathBuf {
    gg(r"apps\sonar\db\database.db")
}

pub fn quickset_database() -> PathBuf {
    gg(r"db\database.db")
}

fn file(dir: &Path, id: &str) -> io::Result<PathBuf> {
    // Ids become file names, and they come from files and from the pipe.
    if id.is_empty() || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, format!("not a preset id: {id:?}")));
    }
    Ok(dir.join(format!("{id}.json")))
}

pub fn read(dir: &Path, id: &str) -> io::Result<Stored> {
    Ok(serde_json::from_slice(&fs::read(file(dir, id)?)?)?)
}

pub fn load(dir: &Path, id: &str) -> io::Result<Preset> {
    Ok(serde_json::from_value(read(dir, id)?.data)?)
}

/// Writes to another file first, so a crash cannot leave half a preset.
fn write(dir: &Path, id: &str, stored: &Stored) -> io::Result<()> {
    let path = file(dir, id)?;
    rustysteel_common::write(&path, &serde_json::to_vec_pretty(stored)?)
}

/// Id and content of every preset of a channel, favourites first, then by name.
pub fn list(dir: &Path, channel: u32) -> io::Result<Vec<(String, Stored)>> {
    let files = match fs::read_dir(dir) {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(vec![]),
        Err(e) => return Err(e),
    };
    let mut all = vec![];
    for f in files {
        let path = f?.path();
        if path.extension().is_none_or(|e| e != "json") {
            continue;
        }
        let Some(id) = path.file_stem().and_then(|s| s.to_str()) else { continue };
        // One broken file must not hide the others.
        if let Ok(s) = read(dir, id) {
            if s.channel == channel {
                all.push((id.to_string(), s));
            }
        }
    }
    all.sort_by_key(|(id, s)| (!s.favourite, s.name.to_lowercase(), id.clone()));
    Ok(all)
}

/// The same settings? The window writes `0` where Sonar has `0.0`.
fn same(a: &serde_json::Value, b: &serde_json::Value) -> bool {
    use serde_json::Value::{Array, Number, Object};
    match (a, b) {
        (Number(a), Number(b)) => a.as_f64() == b.as_f64(),
        (Array(a), Array(b)) => a.len() == b.len() && a.iter().zip(b).all(|(a, b)| same(a, b)),
        (Object(a), Object(b)) => a.len() == b.len() && a.iter().all(|(k, a)| b.get(k).is_some_and(|b| same(a, b))),
        _ => a == b,
    }
}

/// Stores changed settings, after checking that they can be used.
pub fn save(dir: &Path, id: &str, data: serde_json::Value) -> io::Result<()> {
    Preset::deserialize(&data)?;
    let mut stored = read(dir, id)?;
    let old = std::mem::replace(&mut stored.data, data);
    // Changed back by hand is not changed.
    stored.original = Some(stored.original.unwrap_or(old)).filter(|o| !same(o, &stored.data));
    write(dir, id, &stored)
}

pub fn reset(dir: &Path, id: &str) -> io::Result<()> {
    let mut stored = read(dir, id)?;
    if let Some(d) = stored.original.take() {
        stored.data = d;
        write(dir, id, &stored)?;
    }
    Ok(())
}

/// Changes the name or the star. What is `None` stays.
pub fn edit(dir: &Path, id: &str, name: Option<String>, favourite: Option<bool>) -> io::Result<()> {
    let mut stored = read(dir, id)?;
    if let Some(n) = name {
        let n = n.trim();
        if n.is_empty() || stored.built_in {
            return Err(io::Error::other(if n.is_empty() {
                "a preset needs a name"
            } else {
                "presets from SteelSeries keep their name"
            }));
        }
        stored.name = n.into();
    }
    stored.favourite = favourite.unwrap_or(stored.favourite);
    write(dir, id, &stored)
}

/// A preset of the user's own, with the settings that another one has now. Returns its id.
pub fn copy(dir: &Path, id: &str, name: &str) -> io::Result<String> {
    let from = read(dir, id)?;
    add(dir, name, from.channel, from.data)
}

/// A new preset of the user's own. Returns its id.
pub fn add(dir: &Path, name: &str, channel: u32, data: serde_json::Value) -> io::Result<String> {
    let name = name.trim();
    if name.is_empty() {
        return Err(io::Error::other("a preset needs a name"));
    }
    if !(GAME..=AUX).contains(&channel) {
        return Err(io::Error::other(format!("there is no channel {channel}")));
    }
    Preset::deserialize(&data)?;
    let stored = Stored {
        name: name.into(),
        channel,
        favourite: false,
        built_in: false,
        data,
        original: None,
    };
    fs::create_dir_all(dir)?;
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    let new = (0..)
        .map(|n| format!("own-{:x}-{n}", now.as_millis()))
        .find(|i| !dir.join(format!("{i}.json")).exists())
        .expect("endless");
    write(dir, &new, &stored)?;
    Ok(new)
}

/// Says why a preset cannot be deleted, before anything lets go of it.
pub fn check_delete(dir: &Path, id: &str) -> io::Result<()> {
    if read(dir, id)?.built_in {
        return Err(io::Error::other("presets from SteelSeries cannot be deleted"));
    }
    Ok(())
}

pub fn delete(dir: &Path, id: &str) -> io::Result<()> {
    check_delete(dir, id)?;
    fs::remove_file(file(dir, id)?)
}

/// What QuickSet has: the game profiles, the preset of the desktop, and every installed game. The database is only read.
pub fn quickset(database: &Path) -> io::Result<(Vec<Game>, Option<String>, Vec<Game>)> {
    let read = || -> rusqlite::Result<_> {
        let db = Connection::open_with_flags(database, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX)?;
        let game = |r: &rusqlite::Row| -> rusqlite::Result<Game> {
            Ok(Game {
                name: r.get(0)?,
                exe: on_disk(&r.get::<_, String>(1)?),
                folder: on_disk(&r.get::<_, String>(2)?),
                launchers: serde_json::from_str(&r.get::<_, String>(3)?).unwrap_or_default(),
                preset: r.get(4)?,
                key: String::new(),
            })
        };
        let profiles = db
            .prepare(
                "select l.name, s.exe_path, s.directory, coalesce(s.launcher_executables, ''), c.config_id
                 from loadouts l
                 join loadouts_bindings b on b.loadout_id = l.id and b.binding_type = 'game'
                 join library_scan s on s.unique_identifier = b.binding_value
                 join loadouts_configs c on c.loadout_id = l.id and c.config_type = 'sonar'
                 where s.exe_path != '' order by l.name",
            )?
            .query_map([], game)?
            .collect::<rusqlite::Result<_>>()?;
        let desktop = db
            .query_row(
                "select c.config_id from loadouts l join loadouts_configs c on c.loadout_id = l.id and c.config_type = 'sonar'
                 where l.id not in (select loadout_id from loadouts_bindings) limit 1",
                [],
                |r| r.get(0),
            )
            .ok();
        let installed = db
            .prepare(
                "select name, exe_path, directory, coalesce(launcher_executables, ''), '' from library_scan
                 where uninstalled = 0 and exe_path != '' order by name",
            )?
            .query_map([], game)?
            .collect::<rusqlite::Result<_>>()?;
        Ok((profiles, desktop, installed))
    };
    read().map_err(|e| io::Error::other(format!("{}: {e}", database.display())))
}

/// The path as it is written on disk, where there is such a file. GG drops the spaces.
fn on_disk(path: &str) -> String {
    let mut parts = path.split(['/', '\\']).filter(|p| !p.is_empty());
    let Some(drive) = parts.next() else { return String::new() };
    let mut out = PathBuf::from(drive.to_uppercase() + "\\");
    for part in parts {
        let names = fs::read_dir(&out).into_iter().flatten().flatten().map(|f| f.file_name());
        let found = names.into_iter().find(|n| plain(&n.to_string_lossy()) == plain(part));
        match found {
            Some(n) => out.push(n),
            None => return path.replace('/', "\\"),
        }
    }
    out.display().to_string()
}

/// GG brings its older presets into shape only when Sonar is switched on for the first time. Until then some of them have names
/// without quotes and a comma too much, which JSON does not allow.
fn tidy(text: &str) -> String {
    let (mut out, mut rest) = (String::with_capacity(text.len() + 64), text);
    while let Some(c) = rest.chars().next() {
        let mut n = c.len_utf8();
        if c == '"' {
            let mut escaped = false;
            let end = rest[1..].find(|c| {
                let ends = c == '"' && !escaped;
                escaped = c == '\\' && !escaped;
                ends
            });
            n = end.map_or(rest.len(), |e| e + 2);
        } else if c.is_ascii_alphabetic() {
            n = rest.find(|c: char| !c.is_ascii_alphanumeric()).unwrap_or(rest.len());
            if rest[n..].trim_start().starts_with(':') {
                out += &format!("\"{}\"", &rest[..n]);
                rest = &rest[n..];
                continue;
            }
        }
        if c != ',' || !rest[1..].trim_start().starts_with(['}', ']']) {
            out += &rest[..n];
        }
        rest = &rest[n..];
    }
    out
}

/// Adds what older presets do not have yet, with the values that GG gives them.
#[allow(clippy::approx_constant)] // GG writes the same digits
fn grow(data: &mut serde_json::Value) {
    use serde_json::json;
    let old = data.get("equalizer").cloned();
    let Some(all) = data.as_object_mut() else { return };
    let mut add = |name: &str, value| {
        all.entry(name).or_insert(value);
    };
    if let Some(old) = old {
        let mut bands = json!({ "enabled": old["enabled"] });
        for (i, hz) in [31, 62, 125, 250, 500, 1000, 2000, 4000, 8000, 16000].into_iter().enumerate() {
            let kind = ["lowShelving", "peakingEQ", "highShelving"][(i > 0) as usize + (i == 9) as usize];
            bands[format!("filter{}", i + 1)] =
                json!({ "enabled": true, "frequency": f64::from(hz), "gain": old[format!("{hz}Hz")], "qFactor": 0.7071, "type": kind });
        }
        add("parametricEQ", bands);
        add("noiseCancelingState", json!({ "enabled": true, "value": 0.9 }));
        add("acousticEchoCancelingState", json!(false));
    } else {
        let at = |position: f64| json!({ "position": position, "gain": 0.0 });
        add("formFactor", json!("headphones"));
        add("reverbGainDB", json!(-6.0));
        add(
            "virtualSurroundChannels",
            json!({ "frontLeft": at(30.0), "frontRight": at(-30.0), "center": at(0.0), "subWoofer": at(0.0),
                "rearLeft": at(150.0), "rearRight": at(-150.0), "sideLeft": at(90.0), "sideRight": at(-90.0) }),
        );
    }
}

/// The settings of a preset as GG has them, also when it has not brought them into shape yet
fn shape(text: &str) -> serde_json::Result<serde_json::Value> {
    let mut data: serde_json::Value = serde_json::from_str(text).or_else(|e| serde_json::from_str(&tidy(text)).map_err(|_| e))?;
    if Preset::deserialize(&data).is_err() {
        grow(&mut data);
        Preset::deserialize(&data)?;
    }
    Ok(data)
}

/// Copies every preset out of Sonar's database, which is only read.
pub fn import(database: &Path, dir: &Path) -> io::Result<Imported> {
    let failed = |e: rusqlite::Error| io::Error::other(format!("{}: {e}", database.display()));
    let db = Connection::open_with_flags(database, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX).map_err(failed)?;
    fs::create_dir_all(dir)?;
    let mut out = Imported::default();
    let mut rows = db
        .prepare("select id, name, vad, is_favorite, is_preset, data from configs")
        .map_err(failed)?;
    let all = rows
        .query_map([], |r| {
            Ok((r.get::<_, String>(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get::<_, String>(5)?))
        })
        .map_err(failed)?;
    for row in all {
        let (id, name, channel, favourite, built_in, data) = row.map_err(failed)?;
        let path = file(dir, &id)?;
        if path.exists() {
            continue;
        }
        match shape(&data) {
            Ok(data) => {
                let stored = Stored {
                    name,
                    channel,
                    favourite,
                    built_in,
                    data,
                    original: None,
                };
                write(dir, &id, &stored)?;
                out.new += 1;
            }
            Err(e) => out.skipped.push(format!("{name}: {e}")),
        }
    }
    out.selected = db
        .prepare("select vad, config_id from selected_config order by vad")
        .and_then(|mut q| q.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect())
        .map_err(failed)?;
    // A skipped preset must not occupy the selection and block a later import.
    out.selected
        .retain(|(channel, id)| read(dir, id).is_ok_and(|stored| stored.channel == *channel && Preset::deserialize(&stored.data).is_ok()));
    // Nice to have only, so a missing table or entry is fine.
    let device = |key: &str| db.query_row("select value from key_value where key = ?1", [key], |r| r.get(0)).ok();
    out.output = device("LAST_SELECTED_GAME");
    out.input = device("LAST_SELECTED_CHAT_CAPTURE");
    Ok(out)
}

/// Outputs and microphones that Sonar was told never to use by itself. It keeps a list for each channel and we have one for all,
/// so only what is on all of them counts. Aux is left out, because most people never add it.
pub fn excluded(database: &Path) -> io::Result<(Vec<String>, Vec<String>)> {
    #[derive(Deserialize)]
    struct List {
        devices: Vec<String>,
    }
    let read = || -> rusqlite::Result<_> {
        let db = Connection::open_with_flags(database, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX)?;
        let mut q = db.prepare("select value from key_value where key = ?1")?;
        let mut list = |channel: &str| -> rusqlite::Result<Vec<String>> {
            let mut rows = q.query([format!("{channel}_FALLBACK_EXCLUDED_DEVICES")])?;
            let text: Option<String> = rows.next()?.map(|r| r.get(0)).transpose()?;
            Ok(text.and_then(|t| serde_json::from_str::<List>(&t).ok()).map_or(vec![], |l| l.devices))
        };
        let (mut outputs, chat, media) = (list("GAME")?, list("CHAT_RENDER")?, list("MEDIA")?);
        outputs.retain(|d| chat.contains(d) && media.contains(d));
        Ok((outputs, list("CHAT_CAPTURE")?))
    };
    read().map_err(|e| io::Error::other(format!("{}: {e}", database.display())))
}

/// Kind, frequency, width and gain of a band
type Shape = (&'static str, f64, f64, f64);

/// A few presets of our own, for people who bring none. Each is the name, the channel, the equaliser, and then what else
/// it switches on.
#[rustfmt::skip]
fn starters() -> Vec<(&'static str, u32, Vec<Shape>, &'static [&'static str])> {
    let (peak, low, high, cut) = ("peakingEQ", "lowShelving", "highShelving", "highPass");
    let music = || vec![(low, 90.0, 0.7, 3.0), (peak, 350.0, 1.0, -1.5), (high, 9000.0, 0.7, 2.5)];
    let speech = || vec![(cut, 90.0, 0.7, 0.0), (peak, 280.0, 1.0, -2.0), (peak, 2800.0, 0.8, 3.5)];
    vec![
        ("Flat", GAME, vec![], &[]),
        ("Footsteps", GAME, vec![(low, 110.0, 0.7, -5.0), (peak, 260.0, 1.0, 1.5), (peak, 2600.0, 0.9, 4.5), (peak, 5200.0, 1.2, 3.0), (high, 10500.0, 0.7, -2.0)], &[]),
        ("Open world", GAME, vec![(low, 80.0, 0.7, 3.5), (peak, 450.0, 1.0, -1.5), (high, 8000.0, 0.7, 2.0)], &["surround"]),
        ("Late night", GAME, vec![(low, 100.0, 0.7, -4.0), (peak, 2200.0, 0.9, 2.0)], &["smart"]),
        ("Clear voices", CHAT, speech(), &[]),
        ("Music", MEDIA, music(), &[]),
        ("Podcast", MEDIA, speech(), &["smart"]),
        ("Music", AUX, music(), &[]),
        ("Natural voice", MIC, vec![(cut, 80.0, 0.7, 0.0), (peak, 300.0, 1.0, -1.5), (high, 9000.0, 0.7, 1.5)], &["noiseReductionState"]),
        ("Noisy room", MIC, vec![(cut, 100.0, 0.7, 0.0), (peak, 350.0, 1.0, -2.5), (peak, 3200.0, 0.8, 3.0)], &["noiseCancelingState", "volumeStabilizerState"]),
    ]
}

/// Settings in Sonar's format
fn settings(channel: u32, bands: &[Shape], with: &[&str]) -> serde_json::Value {
    use serde_json::json;
    let has = |what: &str| with.contains(&what);
    let amount = |what: &str, value: f64| json!({ "enabled": has(what), "value": if has(what) { value } else { 0.0 } });
    let mut eq = json!({ "enabled": true });
    let usual = [31.0, 62.0, 125.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0, 8000.0, 16000.0];
    for (i, f) in usual.into_iter().enumerate() {
        let (kind, frequency, q, gain) = bands.get(i).copied().unwrap_or(("peakingEQ", f, 0.707, 0.0));
        eq[format!("filter{}", i + 1)] = json!({ "enabled": true, "frequency": frequency, "gain": gain, "qFactor": q, "type": kind });
    }
    if channel == MIC {
        return json!({
            "noiseReductionState": amount("noiseReductionState", 0.5), "impactNoiseReductionState": amount("", 0.0),
            "noiseCancelingState": amount("noiseCancelingState", 0.8), "noiseGateState": amount("", 0.0),
            "automaticNoiseGateState": amount("", 0.0), "volumeStabilizerState": amount("volumeStabilizerState", 0.4),
            "acousticEchoCancelingState": false, "parametricEQ": eq, "globalEnableState": true
        });
    }
    let at = |position: f64| json!({ "position": position, "gain": 0.0 });
    json!({
        "bassBoostState": amount("", 0.0), "trebleBoostState": amount("", 0.0), "voiceClarityState": amount("", 0.0),
        "smartVolume": { "enabled": has("smart"), "volumeLevel": if has("smart") { 0.5 } else { 0.0 }, "loudness": "balanced" },
        "generalGain": 0.0, "parametricEQ": eq, "virtualSurroundState": has("surround"),
        "virtualSurroundChannels": {
            "frontLeft": at(30.0), "frontRight": at(-30.0), "center": at(0.0), "subWoofer": at(0.0),
            "rearLeft": at(150.0), "rearRight": at(-150.0), "sideLeft": at(90.0), "sideRight": at(-90.0)
        },
        "reverbGainDB": -6.0, "formFactor": "headphones", "globalEnableState": true
    })
}

/// Puts our own presets into an empty folder. A user who deletes them all has the folder left, and gets no new ones.
pub fn start(dir: &Path) -> io::Result<()> {
    if dir.exists() {
        return Ok(());
    }
    for (name, channel, bands, with) in starters() {
        let id = add(dir, name, channel, settings(channel, &bands, with))?;
        edit(dir, &id, None, Some(true))?;
    }
    Ok(())
}

/// True when presets were copied from Sonar before
pub fn imported(dir: &Path) -> bool {
    let own = |f: fs::DirEntry| f.file_name().to_string_lossy().starts_with("own-");
    fs::read_dir(dir).is_ok_and(|all| all.flatten().any(|f| !own(f)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_folder_gets_presets_once() {
        let d = folder("start");
        fs::remove_dir_all(&d).unwrap();
        start(&d).unwrap();
        for (channel, n) in [(GAME, 4), (CHAT, 1), (MEDIA, 2), (AUX, 1), (MIC, 2)] {
            let all = list(&d, channel).unwrap();
            assert_eq!(all.len(), n, "channel {channel}");
            for (id, s) in all {
                assert!(matches!(
                    (channel, load(&d, &id).unwrap()),
                    (MIC, Preset::Voice(_)) | (GAME | CHAT | MEDIA | AUX, Preset::Listening(_))
                ));
                assert!(s.favourite && !s.built_in);
                delete(&d, &id).unwrap();
            }
        }
        assert!(!imported(&d));
        start(&d).unwrap();
        assert_eq!(fs::read_dir(&d).unwrap().count(), 0);
        fs::remove_dir_all(d).unwrap();
    }

    fn folder(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("rustysteel-presets-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    fn voice(gain: f64) -> String {
        let band = |g: f64| format!(r#"{{"enabled":true,"qFactor":0.7,"frequency":100,"gain":{g},"type":"peakingEQ"}}"#);
        let bands: Vec<_> = (1..=10).map(|i| format!(r#""filter{i}":{}"#, band(gain))).collect();
        let amounts = [
            "noiseReduction",
            "impactNoiseReduction",
            "noiseCanceling",
            "noiseGate",
            "automaticNoiseGate",
            "volumeStabilizer",
        ]
        .map(|n| format!(r#""{n}State":{{"enabled":false,"value":0}}"#));
        format!(
            r#"{{"parametricEQ":{{"enabled":true,{}}},{},"acousticEchoCancelingState":false,"globalEnableState":true,"future":7}}"#,
            bands.join(","),
            amounts.join(",")
        )
    }

    #[test]
    fn hotkeys_are_read_as_gg_writes_them() {
        let key = |code: u32, held: u32| hotkey(&format!(r#"{{"hidCode":{code},"page":1,"type":2,"direction":1,"modifiers":{held}}}"#));
        assert_eq!(key(47, 4).unwrap(), "Alt+BracketLeft");
        assert_eq!(key(104, 1).unwrap(), "Ctrl+F13");
        assert_eq!(key(22, 4).unwrap(), "Alt+S");
        assert_eq!(hotkey(r#"{"page":1,"type":2,"direction":1}"#), None);
    }

    #[test]
    fn import_keeps_what_is_here_and_reports_what_it_cannot_read() {
        let d = folder("import");
        let (database, dir) = (d.join("sonar.db"), d.join("presets"));
        let db = Connection::open(&database).unwrap();
        db.execute_batch(
            "create table configs (id text, name text, vad integer, data text, is_preset integer, is_favorite bool);
             create table selected_config (vad integer, config_id text);
             insert into selected_config values (3, 'aa-1'), (2, 'broken-mic');",
        )
        .unwrap();
        let add = |id: &str, name: &str, data: &str| {
            db.execute("insert into configs values (?1, ?2, 3, ?3, 0, 1)", [id, name, data]).unwrap();
        };
        add("aa-1", "Mine", &voice(2.0));
        add("bb-2", "Broken", "{}");
        db.execute(
            "insert into configs values ('broken-mic', 'Mic', 2, ?1, 0, 1)",
            [voice(1.0).replace("peakingEQ", "unknown")],
        )
        .unwrap();
        let first = import(&database, &dir).unwrap();
        assert_eq!((first.new, first.skipped.len(), first.selected), (1, 2, vec![(3, "aa-1".into())]));
        assert_eq!(load(&dir, "aa-1").unwrap().equalizer().bands()[0].gain, 2.0);
        assert!(fs::read_to_string(dir.join("aa-1.json")).unwrap().contains("future"));

        db.execute("update configs set data = ?1 where id = 'aa-1'", [voice(5.0)]).unwrap();
        assert_eq!(import(&database, &dir).unwrap().new, 0);
        assert_eq!(load(&dir, "aa-1").unwrap().equalizer().bands()[0].gain, 2.0);
        drop(db);
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn a_selected_built_in_preset_stays_selected() {
        let d = folder("built-in");
        let (database, dir) = (d.join("sonar.db"), d.join("presets"));
        let db = Connection::open(&database).unwrap();
        db.execute_batch(
            "create table configs (id text, name text, vad integer, data text, is_preset integer, is_favorite bool);
             create table selected_config (vad integer, config_id text);
             insert into selected_config values (2, 'gg-mic');",
        )
        .unwrap();
        db.execute("insert into configs values ('gg-mic', 'Built in', 2, ?1, 1, 0)", [voice(0.0)])
            .unwrap();
        for new in [1, 0] {
            let found = import(&database, &dir).unwrap();
            assert_eq!((found.new, found.selected), (new, vec![(MIC, "gg-mic".into())]));
            assert!(read(&dir, "gg-mic").unwrap().built_in);
        }
        drop(db);
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn voice_controls_survive_import() {
        use rustysteel_dsp::voice::{Gate, Settings};
        use serde_json::json;
        let mut raw: serde_json::Value = serde_json::from_str(&voice(-3.5)).unwrap();
        for (name, value) in [
            ("noiseReduction", 0.25),
            ("impactNoiseReduction", 0.75),
            ("noiseCanceling", 0.5),
            ("noiseGate", -46.0),
            ("automaticNoiseGate", 0.0),
            ("volumeStabilizer", 0.4),
        ] {
            raw[format!("{name}State")] = json!({"enabled": true, "value": value});
        }
        raw["acousticEchoCancelingState"] = json!(true);
        for (i, kind) in ["lowShelving", "highShelving", "lowPass", "highPass", "notchFilter", "peakingEQ"]
            .iter()
            .enumerate()
        {
            raw["parametricEQ"][format!("filter{}", i + 1)]["type"] = json!(kind);
        }
        raw["parametricEQ"]["filter2"]["enabled"] = json!(false);
        let read = |raw: &serde_json::Value| {
            let data = shape(&raw.to_string()).unwrap();
            assert_eq!(&data, raw);
            let Preset::Voice(p) = Preset::deserialize(data).unwrap() else {
                panic!()
            };
            assert!(p.acoustic_echo_canceling_state && p.equalizer.enabled);
            assert!(!p.equalizer.bands()[1].enabled);
            assert_eq!(p.equalizer.bands()[9].gain, -3.5);
            Settings::new(&p)
        };
        let settings = read(&raw);
        assert_eq!(settings.gate, Gate::Auto);
        assert_eq!(settings.clean, Some(rustysteel_dsp::db(-30.0) as f32));
        raw["automaticNoiseGateState"]["enabled"] = json!(false);
        raw["noiseCancelingState"]["enabled"] = json!(false);
        let settings = read(&raw);
        assert_eq!(settings.gate, Gate::At(-46.0));
        assert_eq!(
            (settings.clean, settings.steady, settings.knock, settings.stabilise),
            (None, 0.25, 0.75, 0.4)
        );
        raw["globalEnableState"] = json!(false);
        assert_eq!(read(&raw), Settings::OFF);
    }

    /// GG does the same when Sonar starts for the first time.
    #[test]
    fn older_presets_are_brought_into_shape() {
        let text = r#"{ a: 1, "b, }": [1, 2, ], c1 : { "d": "x: \", }", }, }"#;
        let tidied: serde_json::Value = serde_json::from_str(&tidy(text)).unwrap();
        assert_eq!(tidied, serde_json::json!({"a": 1, "b, }": [1, 2], "c1": {"d": "x: \", }"}}));

        let mut old: serde_json::Value = serde_json::from_str(&voice(2.0)).unwrap();
        let all = old.as_object_mut().unwrap();
        for name in ["parametricEQ", "noiseCancelingState", "acousticEchoCancelingState"] {
            all.remove(name).unwrap();
        }
        all.insert(
            "equalizer".into(),
            serde_json::json!({"enabled": true, "31Hz": 1.0, "62Hz": 0.0, "125Hz": 0.0, "250Hz": 0.0, "500Hz": 0.0,
                "1000Hz": 0.0, "2000Hz": 0.0, "4000Hz": 0.0, "8000Hz": 0.0, "16000Hz": -3.0}),
        );
        let new = Preset::deserialize(shape(&old.to_string()).unwrap()).unwrap();
        let bands = new.equalizer().bands();
        assert_eq!(
            (bands[0].gain, bands[0].frequency, bands[9].gain, bands[9].frequency),
            (1.0, 31.0, -3.0, 16000.0)
        );
        assert!(shape("{}").is_err() && shape("nothing").is_err() && shape("{ \"").is_err());
    }

    #[test]
    fn only_devices_that_no_channel_uses_are_excluded() {
        let d = folder("excluded");
        let database = d.join("sonar.db");
        assert!(excluded(&database).is_err() && !database.exists());
        let db = Connection::open(&database).unwrap();
        db.execute_batch(
            r#"create table key_value (key text, value text);
               insert into key_value values ('GAME_FALLBACK_EXCLUDED_DEVICES', '{"devices":["pad","tv"]}'),
                                            ('CHAT_RENDER_FALLBACK_EXCLUDED_DEVICES', '{"devices":["pad"]}'),
                                            ('MEDIA_FALLBACK_EXCLUDED_DEVICES', '{"devices":["tv","pad"]}'),
                                            ('CHAT_CAPTURE_FALLBACK_EXCLUDED_DEVICES', '{"devices":["pad mic"]}');"#,
        )
        .unwrap();
        assert_eq!(excluded(&database).unwrap(), (vec!["pad".into()], vec!["pad mic".into()]));
        db.execute("delete from key_value where key like 'MEDIA%' or key like '%CAPTURE%'", [])
            .unwrap();
        assert_eq!(excluded(&database).unwrap(), (vec![], vec![]));
        drop(db);
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn a_preset_that_was_changed_back_is_not_changed() {
        let d = folder("back");
        let value = |g: &str| serde_json::from_str::<serde_json::Value>(&voice(1.5).replace("1.5", g)).unwrap();
        assert!(!imported(&d));
        let id = add(&d, "Mine", MIC, value("0.0")).unwrap();
        assert!(!imported(&d));
        save(&d, &id, value("2.5")).unwrap();
        assert!(read(&d, &id).unwrap().original.is_some());
        save(&d, &id, value("0")).unwrap();
        assert_eq!(read(&d, &id).unwrap().original, None);
        write(&d, "aa-1", &read(&d, &id).unwrap()).unwrap();
        assert!(imported(&d));
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn changes_are_checked_and_can_be_undone() {
        let d = folder("save");
        let value = |g| serde_json::from_str::<serde_json::Value>(&voice(g)).unwrap();
        let first = Stored {
            name: "One".into(),
            channel: MIC,
            favourite: false,
            built_in: true,
            data: value(1.0),
            original: None,
        };
        write(&d, "one", &first).unwrap();
        assert!(save(&d, "one", serde_json::json!({})).is_err());
        assert_eq!(read(&d, "one").unwrap(), first);
        save(&d, "one", value(2.0)).unwrap();
        save(&d, "one", value(3.0)).unwrap();
        let gain = || load(&d, "one").unwrap().equalizer().bands()[0].gain;
        assert_eq!(gain(), 3.0);
        fs::write(d.join("broken.json"), "{").unwrap();
        assert_eq!((list(&d, MIC).unwrap().len(), list(&d, GAME).unwrap().len()), (1, 0));
        reset(&d, "one").unwrap();
        assert_eq!(gain(), 1.0);
        assert_eq!(read(&d, "one").unwrap(), first);
        assert!(edit(&d, "one", Some("Other".into()), None).is_err() && delete(&d, "one").is_err());
        edit(&d, "one", None, Some(true)).unwrap();
        let mine = copy(&d, "one", " Mine ").unwrap();
        let mine2 = copy(&d, "one", "Mine").unwrap();
        assert_ne!(mine, mine2);
        edit(&d, &mine, Some("Yours".into()), None).unwrap();
        let m = read(&d, &mine).unwrap();
        assert_eq!((m.name.as_str(), m.favourite, m.built_in, m.channel), ("Yours", false, false, MIC));
        assert!(read(&d, "one").unwrap().favourite && copy(&d, "one", " ").is_err());
        delete(&d, &mine).unwrap();
        assert!(add(&d, "Bad", MIC, serde_json::json!({})).is_err() && add(&d, "Bad", 9, value(1.0)).is_err());
        let new = add(&d.join("new"), "New", MIC, value(4.0)).unwrap();
        assert_eq!(load(&d.join("new"), &new).unwrap().equalizer().bands()[0].gain, 4.0);
        assert!(read(&d, &mine).is_err());
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn quickset_profiles_come_with_their_presets() {
        let d = folder("quickset");
        fs::create_dir_all(d.join("Riot Games")).unwrap();
        fs::write(d.join(r"Riot Games\My Game.exe"), "").unwrap();
        // GG writes long names, and the folder for temporary files can come with a short one.
        let long = d.canonicalize().unwrap().display().to_string();
        let squeezed = plain(long.trim_start_matches(r"\\?\")).replace('\\', "/");
        let db = Connection::open(d.join("gg.db")).unwrap();
        db.execute_batch(&format!(
            "create table loadouts (id text, name text);
             create table loadouts_bindings (loadout_id text, binding_type text, binding_value text);
             create table loadouts_configs (loadout_id text, config_type text, config_id text);
             create table library_scan (unique_identifier text, name text, exe_path text, directory text, launcher_executables text, uninstalled int);
             insert into loadouts values ('a', 'My Game'), ('b', 'Desktop');
             insert into loadouts_bindings values ('a', 'game', '7_my');
             insert into loadouts_configs values ('a', 'sonar', 'p-1'), ('a', 'engine', 'x'), ('b', 'sonar', 'p-2');
             insert into library_scan values ('7_my', 'My Game', '{squeezed}/riotgames/mygame.exe', '{squeezed}/riotgames/', '[\"L.exe\"]', 0),
                                             ('1_x', 'Gone', 'z:/gone/gone.exe', 'z:/gone/', '[]', 1);"
        ))
        .unwrap();
        drop(db);
        let (profiles, desktop, installed) = quickset(&d.join("gg.db")).unwrap();
        assert_eq!((profiles.len(), desktop.as_deref(), installed.len()), (1, Some("p-2"), 1));
        assert_eq!(
            (profiles[0].preset.as_str(), &profiles[0].launchers[..]),
            ("p-1", &["L.exe".to_string()][..])
        );
        assert!(profiles[0].exe.ends_with(r"\Riot Games\My Game.exe"), "{}", profiles[0].exe);
        assert_eq!(on_disk("z:/gone/gone.exe"), r"z:\gone\gone.exe");
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn ids_cannot_leave_the_folder() {
        for id in ["", "../config", r"..\config", "a/b", "c:x"] {
            assert_eq!(load(Path::new("."), id).unwrap_err().kind(), io::ErrorKind::InvalidInput);
        }
    }
}
