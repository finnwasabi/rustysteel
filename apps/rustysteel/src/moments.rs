//! Takes over what the user did with clips in SteelSeries Moments: trims, stars and names, and where the clips are. Its database is copied first, so it is
//! never opened itself.
use rusqlite::Connection;
use rustysteel_common::clips::{self, Note};
use std::{
    collections::HashMap,
    fs, io,
    path::{Path, PathBuf},
    time::SystemTime,
};

/// The number that Moments gives to its star among the tags
const STAR: u64 = 2;

pub fn database() -> PathBuf {
    PathBuf::from(std::env::var_os("ProgramData").unwrap_or_default()).join(r"SteelSeries\GG\apps\moments\db\database.db")
}

/// Writes notes for clips that have none here. Says how many, and the folder of the clips if the user has chosen one.
pub fn bring(dir: &Path, database: &Path) -> io::Result<(usize, Option<String>)> {
    let copies = dir.join("moments-copy");
    let found = copy(database, &copies).and_then(|copy| Ok((read(&copy).map_err(io::Error::other)?, folder(&copy))));
    let _ = fs::remove_dir_all(&copies);
    let (notes, folder) = found?;
    let new: HashMap<_, _> = notes.into_iter().filter(|(path, _)| Path::new(path).exists()).collect();
    if new.is_empty() {
        return Ok((0, folder));
    }
    Ok((clips::add(dir, new)?, folder))
}

/// Older versions have no such setting.
fn folder(copy: &Path) -> Option<String> {
    let find = "select value from moments_settings where key = 'captureDir' and value <> ''";
    Connection::open(copy).ok()?.query_row(find, [], |r| r.get(0)).ok()
}

/// The database and the changes that are not in it yet, which lie beside it
fn copy(database: &Path, to: &Path) -> io::Result<PathBuf> {
    let beside = |p: &Path| PathBuf::from(format!("{}-wal", p.display()));
    let state = |p: &Path| -> Option<(u64, SystemTime)> { fs::metadata(p).ok().and_then(|m| Some((m.len(), m.modified().ok()?))) };
    let now = || (state(database), state(&beside(database)));
    fs::create_dir_all(to)?;
    let copy = to.join("database.db");
    let before = now();
    fs::copy(database, &copy)?;
    match fs::copy(beside(database), beside(&copy)) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    if now() != before {
        return Err(io::Error::other(
            "the database was written meanwhile, so this is tried again at the next start",
        ));
    }
    Ok(copy)
}

fn read(copy: &Path) -> rusqlite::Result<Vec<(String, Note)>> {
    let db = Connection::open(copy)?;
    let mut q = db.prepare("select path, name, tags, clip_start_point, clip_end_point, full_length from moments_clips where is_deleted = 0")?;
    let all = q.query_map([], |r| {
        let (path, name, tags): (String, String, Option<String>) = (r.get(0)?, r.get(1)?, r.get(2)?);
        Ok((path, note(&name, &tags.unwrap_or_default(), r.get(3)?, r.get(4)?, r.get(5)?)))
    })?;
    all.filter(|n| !matches!(n, Ok((_, n)) if *n == Note::default())).collect()
}

fn note(name: &str, tags: &str, start: f64, end: f64, length: f64) -> Note {
    // The names that Moments gives say no more than the date.
    let given = ["Moments clip from ", "Moments Desktop clip from "].iter().any(|n| name.starts_with(n));
    let tags: Vec<serde_json::Value> = serde_json::from_str(tags).unwrap_or_default();
    let from = if start > 0.05 { start } else { 0.0 };
    let to = if end > 0.0 && end < length - 0.05 { end } else { 0.0 };
    let trimmed = (from > 0.0 || to > 0.0) && from + 0.1 < if to > 0.0 { to } else { length };
    Note {
        title: if given { String::new() } else { name.trim().into() },
        starred: tags.iter().any(|t| t["type"] == STAR),
        edit: if trimmed {
            serde_json::json!({ "from": from, "to": to })
        } else {
            serde_json::Value::Null
        },
        ..Note::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trims_stars_and_names_come_along_but_replace_nothing() {
        let dir = std::env::temp_dir().join(format!("rustysteel-moments-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let clip = |n: &str| dir.join(format!("{n}.mp4")).display().to_string();
        let database = dir.join("source.db");
        let db = Connection::open(&database).unwrap();
        // As Moments does it: the newest changes are only in the file beside the database while it runs.
        db.execute_batch(
            "pragma journal_mode = wal; pragma wal_autocheckpoint = 0;
             create table moments_clips(path text, name text, tags text, clip_start_point real, clip_end_point real, full_length real, is_deleted integer);",
        )
        .unwrap();
        let star = r#"[{"type":2,"label":""}]"#;
        let rows = [
            ("trimmed", "Moments clip from Dec 1, 2026", "[]", 10.5, 60.0, 60.0, 0),
            ("middle", "Moments Desktop clip from Dec 1, 2026", "null", 10.0, 20.0, 60.0, 0),
            ("named", "My ace", star, 0.0, 60.0, 60.0, 0),
            ("mine", "Theirs", star, 1.0, 60.0, 60.0, 0),
            ("plain", "Moments clip from Dec 1, 2026", "[]", 0.0, 60.0, 60.0, 0),
            ("deleted", "Gone", star, 0.0, 60.0, 60.0, 1),
            ("missing", "No file", star, 0.0, 60.0, 60.0, 0),
        ];
        for r in rows {
            if r.0 != "missing" {
                fs::write(clip(r.0), "x").unwrap();
            }
            db.execute(
                "insert into moments_clips values (?,?,?,?,?,?,?)",
                (clip(r.0), r.1, r.2, r.3, r.4, r.5, r.6),
            )
            .unwrap();
        }
        clips::edit(&dir, Path::new(&clip("mine")), |n| n.title = "Mine".into()).unwrap();
        let before = fs::read(&database).unwrap();

        assert_eq!(bring(&dir, &database).unwrap(), (3, None));
        let all = clips::notes(&dir);
        assert_eq!(all.len(), 4, "{all:?}");
        assert_eq!(all[&clip("trimmed")].edit, serde_json::json!({ "from": 10.5, "to": 0.0 }));
        assert_eq!(all[&clip("middle")].edit, serde_json::json!({ "from": 10.0, "to": 20.0 }));
        assert_eq!((all[&clip("named")].title.as_str(), all[&clip("named")].starred), ("My ace", true));
        assert_eq!((all[&clip("mine")].title.as_str(), all[&clip("mine")].starred), ("Mine", false));
        assert_eq!(bring(&dir, &database).unwrap(), (0, None));

        assert!(fs::read(&database).unwrap() == before && !dir.join("moments-copy").exists());
        db.execute_batch(
            "create table moments_settings(key text, value text);
             insert into moments_settings values ('micMute', 'false'), ('captureDir', 'D:\\Clips');",
        )
        .unwrap();
        assert_eq!(bring(&dir, &database).unwrap(), (0, Some(r"D:\Clips".into())));
        drop(db);
        fs::remove_dir_all(dir).unwrap();
    }

    /// Prints how much there is to take over on this PC. Reads a copy, and writes only to a temporary folder.
    #[test]
    #[ignore]
    fn what_is_here() {
        let dir = std::env::temp_dir().join(format!("rustysteel-here-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let began = std::time::Instant::now();
        let n = bring(&dir, &database());
        println!("{n:?} in {:?}", began.elapsed());
        let all = clips::notes(&dir);
        let count = |f: fn(&Note) -> bool| all.values().filter(|n| f(n)).count();
        println!(
            "{} trims, {} stars, {} names",
            count(|n| !n.edit.is_null()),
            count(|n| n.starred),
            count(|n| !n.title.is_empty())
        );
        fs::remove_dir_all(dir).unwrap();
    }
}
