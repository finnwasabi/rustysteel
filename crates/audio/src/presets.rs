//! Presets on disk, one JSON file each, with the settings in Sonar's own format. The first ones come from Sonar's database.
use rusqlite::{Connection, OpenFlags};
use rustysteel_dsp::preset::Preset;
use serde::{Deserialize, Serialize};
use std::{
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
}

pub fn sonar_database() -> PathBuf {
    PathBuf::from(std::env::var_os("ProgramData").unwrap_or_default()).join(r"SteelSeries\GG\apps\sonar\db\database.db")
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
    let part = path.with_extension("part");
    fs::write(&part, serde_json::to_vec_pretty(stored)?)?;
    fs::rename(part, path)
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

/// Stores changed settings, after checking that they can be used.
pub fn save(dir: &Path, id: &str, data: serde_json::Value) -> io::Result<()> {
    Preset::deserialize(&data)?;
    let mut stored = read(dir, id)?;
    let old = std::mem::replace(&mut stored.data, data);
    stored.original.get_or_insert(old);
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
        match serde_json::from_str::<serde_json::Value>(&data).and_then(|d| Preset::deserialize(&d).map(|_| d)) {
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
    // Nice to have only, so a missing table or entry is fine.
    let output = "select value from key_value where key = 'LAST_SELECTED_GAME'";
    out.output = db.query_row(output, [], |r| r.get(0)).ok();
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn import_keeps_what_is_here_and_reports_what_it_cannot_read() {
        let d = folder("import");
        let (database, dir) = (d.join("sonar.db"), d.join("presets"));
        let db = Connection::open(&database).unwrap();
        db.execute_batch(
            "create table configs (id text, name text, vad integer, data text, is_preset integer, is_favorite bool);
             create table selected_config (vad integer, config_id text);
             insert into selected_config values (3, 'aa-1');",
        )
        .unwrap();
        let add = |id: &str, name: &str, data: &str| {
            db.execute("insert into configs values (?1, ?2, 3, ?3, 0, 1)", [id, name, data]).unwrap();
        };
        add("aa-1", "Mine", &voice(2.0));
        add("bb-2", "Broken", "{}");
        let first = import(&database, &dir).unwrap();
        assert_eq!((first.new, first.skipped.len(), first.selected), (1, 1, vec![(3, "aa-1".into())]));
        assert_eq!(load(&dir, "aa-1").unwrap().equalizer().bands()[0].gain, 2.0);
        assert!(fs::read_to_string(dir.join("aa-1.json")).unwrap().contains("future"));

        db.execute("update configs set data = ?1 where id = 'aa-1'", [voice(5.0)]).unwrap();
        assert_eq!(import(&database, &dir).unwrap().new, 0);
        assert_eq!(load(&dir, "aa-1").unwrap().equalizer().bands()[0].gain, 2.0);
        drop(db);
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
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn ids_cannot_leave_the_folder() {
        for id in ["", "../config", r"..\config", "a/b", "c:x"] {
            assert_eq!(load(Path::new("."), id).unwrap_err().kind(), io::ErrorKind::InvalidInput);
        }
    }
}
