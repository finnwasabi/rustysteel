//! Brings sound files onto the soundboard. The page puts them into the settings, and the main process plays them.
use crate::editor;
use rustysteel_common::{board, config::Noise, data_dir, log};
use rustysteel_media::sound::{Music, RATE};
use std::{
    fs,
    hash::{Hash, Hasher},
    io,
    path::{Path, PathBuf},
};

/// What came of some files
#[derive(serde::Serialize, Default)]
pub struct Brought {
    sounds: Vec<Noise>,
    /// Files that could not be read, and why
    failed: Vec<(String, String)>,
}

impl Brought {
    fn take(&mut self, name: &str, sound: io::Result<Noise>) {
        match sound {
            Ok(n) => self.sounds.push(Noise { name: name.into(), ..n }),
            Err(e) => self.failed.push((name.into(), e.to_string())),
        }
    }
}

/// Reads any sound or video file that Windows can play, and keeps a copy.
fn bring(path: &Path) -> io::Result<Noise> {
    let most = board::LONGEST * RATE as usize;
    let sound = editor::apart(|| Ok(Music::open(path)?.all(most + 1)?)).map_err(|e| {
        log!("{}: {e}", path.display());
        io::Error::other("Windows cannot play this file")
    })?;
    if sound.is_empty() {
        return Err(io::Error::other("there is no sound in it"));
    }
    if sound.len() > most {
        return Err(io::Error::other(format!("it is longer than {} minutes", board::LONGEST / 60)));
    }
    let sound: Vec<[i16; 2]> = sound.into_iter().map(|f| f.map(|v| (v * 32767.0) as i16)).collect();
    let mut h = std::hash::DefaultHasher::new();
    sound.hash(&mut h);
    let id = format!("{:016x}", h.finish());
    let to = board::path(&data_dir(), &id).ok_or_else(|| io::Error::other("no place for the sound"))?;
    board::write(&to, &sound)?;
    Ok(Noise {
        even: board::even(&sound),
        seconds: sound.len() as f32 / RATE as f32,
        id,
        ..Noise::default()
    })
}

fn stem(path: &Path) -> String {
    path.file_stem().unwrap_or_default().to_string_lossy().into_owned()
}

pub fn files(paths: &[PathBuf]) -> Brought {
    let mut all = Brought::default();
    for p in paths {
        all.take(&stem(p), bring(p));
    }
    all
}

/// A file that was dropped on the page, which only knows its name and what is in it
pub fn dropped(name: &str, data: &[u8]) -> io::Result<Brought> {
    let name = Path::new(Path::new(name).file_name().unwrap_or_default());
    let kind: String = name
        .extension()
        .unwrap_or_default()
        .to_string_lossy()
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .collect();
    let mut h = std::hash::DefaultHasher::new();
    data.hash(&mut h);
    let file = std::env::temp_dir().join(format!("rustysteel-sound-{:016x}.{kind}", h.finish()));
    fs::write(&file, data)?;
    let sound = bring(&file);
    let _ = fs::remove_file(&file);
    let mut all = Brought::default();
    all.take(&stem(name), sound);
    Ok(all)
}

/// Removes the copies of sounds that are not on the board any more. Young ones may still come back.
pub fn tidy() {
    let (config, problem) = rustysteel_common::config::Config::load(&data_dir());
    // Without the settings every sound would look unused. The same goes for new ones that took the place of a broken file,
    // so a sound that is named in any file of settings stays.
    if problem.is_some() || !data_dir().join("config.toml").exists() {
        return;
    }
    let all = fs::read_dir(data_dir()).into_iter().flatten().flatten().map(|f| f.path());
    let kept: Vec<String> = all
        .filter(|p| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("config.")))
        .filter_map(|p| fs::read(p).ok())
        .map(|d| String::from_utf8_lossy(&d).into_owned())
        .collect();
    for file in fs::read_dir(data_dir().join("sounds")).into_iter().flatten().flatten() {
        let path = file.path();
        let id = stem(&path);
        let used = config.board.sounds.iter().any(|n| n.id == id) || kept.iter().any(|t| t.contains(&id));
        let age = file.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok());
        if !used && age.is_some_and(|a| a.as_secs() > 86_400) {
            let _ = fs::remove_file(path);
        }
    }
}
