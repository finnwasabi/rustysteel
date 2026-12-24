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
    fn take(&mut self, name: &str, key: String, sound: io::Result<Noise>) {
        match sound {
            Ok(n) => self.sounds.push(Noise { name: name.into(), key, ..n }),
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
        all.take(&stem(p), String::new(), bring(p));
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
    all.take(&stem(name), String::new(), sound);
    Ok(all)
}

/// The list of the program Soundpad, when it was ever used here
fn soundpad() -> Option<PathBuf> {
    let p = PathBuf::from(std::env::var_os("APPDATA")?).join(r"Leppsoft\soundlist.spl");
    p.is_file().then_some(p)
}

pub fn has_soundpad() -> bool {
    soundpad().is_some()
}

/// Its sounds, with the keys that they have there
pub fn from_soundpad() -> io::Result<Brought> {
    let list = fs::read_to_string(soundpad().ok_or_else(|| io::Error::other("Soundpad has no list here"))?)?;
    let mut all = Brought::default();
    for s in listed(&list) {
        all.take(&s.name, s.key, bring(&s.path));
    }
    Ok(all)
}

#[derive(Debug, PartialEq)]
struct Listed {
    path: PathBuf,
    name: String,
    key: String,
}

fn listed(list: &str) -> Vec<Listed> {
    let sounds = list.split("<Sound ").skip(1).filter_map(|s| s.split_once('>').map(|s| s.0));
    sounds
        .filter_map(|s| {
            let path = PathBuf::from(value(s, "url")?);
            let name = value(s, "title").filter(|t| !t.is_empty()).unwrap_or_else(|| stem(&path));
            let number = |name| value(s, name).and_then(|v| v.parse::<u32>().ok()).unwrap_or_default();
            let key = key(number("keyModifiers"), number("key"));
            Some(Listed { path, name, key })
        })
        .collect()
}

/// An attribute of an XML element
fn value(element: &str, name: &str) -> Option<String> {
    let at = element
        .find(&format!(" {name}=\""))
        .map(|i| i + 1)
        .or_else(|| element.starts_with(&format!("{name}=\"")).then_some(0))?;
    let text = element[at + name.len() + 2..].split('"').next()?;
    let mut out = text.to_string();
    for (from, to) in [
        ("&lt;", "<"),
        ("&gt;", ">"),
        ("&quot;", "\""),
        ("&apos;", "'"),
        ("&#39;", "'"),
        ("&amp;", "&"),
    ] {
        out = out.replace(from, to);
    }
    Some(out)
}

/// A key as Soundpad writes it, in our words. Empty when there is none, or one that we do not have.
fn key(mods: u32, code: u32) -> String {
    const NAMED: [&str; 23] = [
        "Insert",
        "Delete",
        "Home",
        "End",
        "PageUp",
        "PageDown",
        "Pause",
        "PrintScreen",
        "ArrowLeft",
        "ArrowUp",
        "ArrowRight",
        "ArrowDown",
        "Semicolon",
        "Equal",
        "Comma",
        "Minus",
        "Period",
        "Slash",
        "Backquote",
        "BracketLeft",
        "Backslash",
        "BracketRight",
        "Quote",
    ];
    let letters = ('0'..='9').chain('A'..='Z').map(String::from);
    let all = letters.chain((1..=24).map(|n| format!("F{n}"))).chain(NAMED.map(String::from));
    let mut names = all.filter(|n| rustysteel_common::hotkey::parse(n).is_some_and(|k| k.1 == code));
    let Some(name) = names.next() else { return String::new() };
    // Such a key would be lost for typing in every other program.
    let types = name.len() == 1 || NAMED[12..].contains(&name.as_str());
    if types && mods & (1 | 2 | 8) == 0 {
        return String::new();
    }
    let mods = [(2, "Ctrl+"), (1, "Alt+"), (4, "Shift+"), (8, "Win+")]
        .iter()
        .filter(|m| mods & m.0 != 0)
        .map(|m| m.1);
    mods.chain([name.as_str()]).collect()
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_list_of_soundpad() {
        let list = r#"<?xml version="1.0"?><Soundlist>
  <Sound hash="1" url="D:\a\ba dum tss.mp3" artist="" title="Tom &amp; &quot;J&quot;" duration="0:02" addedOn="x"/>
  <Sound hash="2" url="D:\b\loud.mp3" title="" keyModifiers="6" key="190"/>
  <Sound hash="3" url="D:\c.wav" title="c" keyModifiers="1" key="97"/>
  <Categories><Category name="My Sounds"><Sound id="0"/></Category></Categories></Soundlist>"#;
        let one = |path: &str, name: &str, key: &str| Listed {
            path: path.into(),
            name: name.into(),
            key: key.into(),
        };
        let want = [
            one(r"D:\a\ba dum tss.mp3", "Tom & \"J\"", ""),
            one(r"D:\b\loud.mp3", "loud", "Ctrl+Shift+Period"),
            // A key of the number pad, which we have no name for
            one(r"D:\c.wav", "c", ""),
        ];
        assert_eq!(listed(list), want);
    }

    #[test]
    fn a_key_for_typing_stays_one() {
        assert_eq!((key(0, 65), key(4, 49), key(0, 190)), Default::default());
        assert_eq!(
            (key(2, 65), key(4, 120), key(0, 45)),
            ("Ctrl+A".into(), "Shift+F9".into(), "Insert".into())
        );
    }
}
