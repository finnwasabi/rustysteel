//! What is known about the clips besides their files: titles, stars, and which ones were made automatically.
//! Kept in `clips.json` beside the settings. The window and the main process both write it, so each change takes a lock.
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    fs, io,
    os::windows::ffi::OsStrExt,
    path::{Path, PathBuf},
};
use windows::{
    core::PCWSTR,
    Win32::{
        System::Com::{CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_ALL, COINIT_APARTMENTTHREADED},
        UI::Shell::{
            FileOperation, IFileOperation, IShellItem, SHCreateItemFromParsingName, FOFX_RECYCLEONDELETE, FOF_ALLOWUNDO, FOF_NOCONFIRMATION,
            FOF_NOERRORUI, FOF_SILENT,
        },
    },
};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Note {
    #[serde(skip_serializing_if = "String::is_empty")]
    pub title: String,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub starred: bool,
    /// Made by auto clipping
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub auto: bool,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub description: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    /// Made by saving a trim
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub trimmed: bool,
    /// Where it was given to, newest last
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub shared: Vec<Share>,
    /// What the editor changed: trim, sound, pictures. Only the page knows what is in it.
    #[serde(skip_serializing_if = "serde_json::Value::is_null")]
    pub edit: serde_json::Value,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Share {
    pub site: String,
    /// Milliseconds since 1970
    pub time: u64,
}

fn file(dir: &Path) -> PathBuf {
    dir.join("clips.json")
}

/// Notes by the full path of the clip
pub fn notes(dir: &Path) -> HashMap<String, Note> {
    match fs::read(file(dir)) {
        Ok(b) => serde_json::from_slice(&b).unwrap_or_else(|e| {
            crate::log!("clips.json: {e}");
            HashMap::new()
        }),
        Err(_) => HashMap::new(),
    }
}

pub fn edit(dir: &Path, clip: &Path, change: impl FnOnce(&mut Note)) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    let lock = fs::File::create(dir.join("clips.lock"))?;
    lock.lock()?; // let go when it is closed
    let path = clip.display().to_string();
    let mut all = notes(dir);
    let note = all.entry(path.clone()).or_default();
    change(note);
    if *note == Note::default() {
        all.remove(&path);
    }
    // Another file first, so a crash cannot leave half of it.
    let part = file(dir).with_extension("part");
    fs::write(&part, serde_json::to_vec_pretty(&all)?)?;
    fs::rename(part, file(dir))
}

/// Automatic clips without a star that are more than `keep`, the oldest ones. Clips that are gone do not count.
pub fn too_many(dir: &Path, keep: usize) -> Vec<PathBuf> {
    let mut all: Vec<_> = notes(dir)
        .into_iter()
        .filter(|(_, n)| n.auto && !n.starred)
        .filter_map(|(p, _)| Some((fs::metadata(&p).ok()?.modified().ok()?, PathBuf::from(p))))
        .collect();
    all.sort();
    all.truncate(all.len().saturating_sub(keep));
    all.into_iter().map(|(_, p)| p).collect()
}

/// Moves a file to the recycle bin. Fails, instead of deleting for good, where there is no bin.
pub fn recycle(path: &Path) -> io::Result<()> {
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: COM is started and ended on this thread around objects that do not leave the block, and the path ends with a zero.
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let r = (|| {
            let op: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL)?;
            op.SetOperationFlags(FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_NOERRORUI | FOF_SILENT | FOFX_RECYCLEONDELETE)?;
            let item: IShellItem = SHCreateItemFromParsingName(PCWSTR(wide.as_ptr()), None)?;
            op.DeleteItem(&item, None)?;
            op.PerformOperations()?;
            op.GetAnyOperationsAborted()
        })();
        CoUninitialize();
        if r?.as_bool() || path.exists() {
            return Err(io::Error::other("Windows did not move the clip to the recycle bin"));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_old_automatic_clips_without_a_star_are_too_many() {
        let d = std::env::temp_dir().join(format!("rustysteel-clips-{}", std::process::id()));
        fs::create_dir_all(&d).unwrap();
        let clip = |n: u64, note: Note| {
            let p = d.join(format!("{n}.mp4"));
            fs::write(&p, "x").unwrap();
            let when = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000 + n);
            fs::File::options().write(true).open(&p).unwrap().set_modified(when).unwrap();
            edit(&d, &p, |x| *x = note).unwrap();
            p
        };
        let auto = Note {
            title: "Ace".into(),
            auto: true,
            ..Note::default()
        };
        let old = clip(1, auto.clone());
        clip(
            2,
            Note {
                starred: true,
                ..auto.clone()
            },
        );
        clip(3, Note { auto: false, ..auto.clone() });
        let gone = clip(4, auto.clone());
        fs::remove_file(gone).unwrap();
        clip(5, auto.clone());
        clip(6, auto);
        assert_eq!(too_many(&d, 2), [old]);
        assert!(too_many(&d, 3).is_empty());
        edit(&d, &d.join("5.mp4"), |n| *n = Note::default()).unwrap();
        assert_eq!(notes(&d).len(), 5);
        fs::remove_dir_all(d).unwrap();
    }
}
