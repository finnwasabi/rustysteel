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

pub fn load(dir: &Path, id: &str) -> io::Result<Preset> {
    let stored: Stored = serde_json::from_slice(&fs::read(file(dir, id)?)?)?;
    Ok(serde_json::from_value(stored.data)?)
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
                };
                let part = path.with_extension("part");
                fs::write(&part, serde_json::to_vec_pretty(&stored)?)?;
                fs::rename(part, path)?;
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
    fn ids_cannot_leave_the_folder() {
        for id in ["", "../config", r"..\config", "a/b", "c:x"] {
            assert_eq!(load(Path::new("."), id).unwrap_err().kind(), io::ErrorKind::InvalidInput);
        }
    }
}
