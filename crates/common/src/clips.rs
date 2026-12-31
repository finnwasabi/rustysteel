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
    core::{implement, Ref, HRESULT, PCWSTR},
    Win32::{
        Foundation::E_ABORT,
        System::Com::{CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_ALL, COINIT_APARTMENTTHREADED},
        UI::Shell::{
            FileOperation, IFileOperation, IFileOperationProgressSink, IFileOperationProgressSink_Impl, IShellItem, SHCreateItemFromParsingName,
            FOFX_RECYCLEONDELETE, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT, TSF_DELETE_RECYCLE_IF_POSSIBLE,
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
    /// What happened in it, oldest first
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub marks: Vec<Mark>,
    /// Where it was given to, newest last
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub shared: Vec<Share>,
    /// Files that were made of it to give away
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub prepared: Vec<Prepared>,
    /// What the editor changed: trim, sound, pictures. Only the page knows what is in it.
    #[serde(skip_serializing_if = "serde_json::Value::is_null")]
    pub edit: serde_json::Value,
}

/// Something that happened in the game
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Mark {
    /// Such as `headshot`. The page has a sign for each.
    pub kind: String,
    /// For the user, such as "3 kills"
    pub name: String,
    /// Seconds since the start of the file, whatever the editor trims
    pub time: f64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Share {
    pub site: String,
    /// Milliseconds since 1970
    pub time: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Prepared {
    /// Stands for everything that decides what is in the file: the edits and the size
    pub job: String,
    pub path: PathBuf,
    pub bytes: u64,
    pub seconds: f64,
}

impl Prepared {
    /// Whether the file is still there as it was made
    pub fn exists(&self) -> bool {
        fs::metadata(&self.path).is_ok_and(|m| m.is_file() && m.len() == self.bytes)
    }
}

fn file(dir: &Path) -> PathBuf {
    dir.join("clips.json")
}

/// Notes by the full path of the clip
pub fn notes(dir: &Path) -> HashMap<String, Note> {
    try_notes(dir).unwrap_or_else(|e| {
        crate::log!("clips.json: {e}");
        HashMap::new()
    })
}

/// The same, for whoever would do damage when there seem to be no notes.
pub fn try_notes(dir: &Path) -> io::Result<HashMap<String, Note>> {
    match crate::patiently(|| fs::read(file(dir))) {
        Ok(b) => Ok(serde_json::from_slice(&b)?),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(HashMap::new()),
        Err(e) => Err(e),
    }
}

pub fn edit(dir: &Path, clip: &Path, change: impl FnOnce(&mut Note)) -> io::Result<()> {
    let path = clip.display().to_string();
    edit_all(dir, |all| {
        let note = all.entry(path.clone()).or_default();
        change(note);
        if *note == Note::default() {
            all.remove(&path);
        }
    })
}

/// Adds notes for clips that have none yet. Says how many that were.
pub fn add(dir: &Path, new: HashMap<String, Note>) -> io::Result<usize> {
    let mut added = 0;
    edit_all(dir, |all| {
        for (path, note) in new {
            all.entry(path).or_insert_with(|| {
                added += 1;
                note
            });
        }
    })?;
    Ok(added)
}

fn edit_all(dir: &Path, change: impl FnOnce(&mut HashMap<String, Note>)) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    let lock = fs::File::create(dir.join("clips.lock"))?;
    lock.lock()?; // let go when it is closed
    let mut all = match try_notes(dir) {
        Err(e) if matches!(e.kind(), io::ErrorKind::InvalidData | io::ErrorKind::UnexpectedEof) => {
            let kept = crate::set_aside(&file(dir))?;
            crate::log!("clips.json is broken, kept as {}: {e}", kept.display());
            HashMap::new()
        }
        r => r?,
    };
    change(&mut all);
    crate::write(&file(dir), &serde_json::to_vec_pretty(&all)?)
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

/// Stops a deletion that would be for good. The flags alone do not: Windows deletes for good what the bin cannot take.
#[implement(IFileOperationProgressSink)]
struct OnlyToTheBin;

#[rustfmt::skip]
#[allow(non_snake_case)]
impl IFileOperationProgressSink_Impl for OnlyToTheBin_Impl {
    fn PreDeleteItem(&self, flags: u32, _: Ref<IShellItem>) -> windows::core::Result<()> {
        if flags & TSF_DELETE_RECYCLE_IF_POSSIBLE.0 as u32 != 0 { Ok(()) } else { Err(E_ABORT.into()) }
    }
    fn StartOperations(&self) -> windows::core::Result<()> { Ok(()) }
    fn FinishOperations(&self, _: HRESULT) -> windows::core::Result<()> { Ok(()) }
    fn PreRenameItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR) -> windows::core::Result<()> { Ok(()) }
    fn PostRenameItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR, _: HRESULT, _: Ref<IShellItem>) -> windows::core::Result<()> { Ok(()) }
    fn PreMoveItem(&self, _: u32, _: Ref<IShellItem>, _: Ref<IShellItem>, _: &PCWSTR) -> windows::core::Result<()> { Ok(()) }
    fn PostMoveItem(&self, _: u32, _: Ref<IShellItem>, _: Ref<IShellItem>, _: &PCWSTR, _: HRESULT, _: Ref<IShellItem>) -> windows::core::Result<()> { Ok(()) }
    fn PreCopyItem(&self, _: u32, _: Ref<IShellItem>, _: Ref<IShellItem>, _: &PCWSTR) -> windows::core::Result<()> { Ok(()) }
    fn PostCopyItem(&self, _: u32, _: Ref<IShellItem>, _: Ref<IShellItem>, _: &PCWSTR, _: HRESULT, _: Ref<IShellItem>) -> windows::core::Result<()> { Ok(()) }
    fn PostDeleteItem(&self, _: u32, _: Ref<IShellItem>, _: HRESULT, _: Ref<IShellItem>) -> windows::core::Result<()> { Ok(()) }
    fn PreNewItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR) -> windows::core::Result<()> { Ok(()) }
    fn PostNewItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR, _: &PCWSTR, _: u32, _: HRESULT, _: Ref<IShellItem>) -> windows::core::Result<()> { Ok(()) }
    fn UpdateProgress(&self, _: u32, _: u32) -> windows::core::Result<()> { Ok(()) }
    fn ResetTimer(&self) -> windows::core::Result<()> { Ok(()) }
    fn PauseTimer(&self) -> windows::core::Result<()> { Ok(()) }
    fn ResumeTimer(&self) -> windows::core::Result<()> { Ok(()) }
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
            op.DeleteItem(&item, &IFileOperationProgressSink::from(OnlyToTheBin))?;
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

/// Resolve the selected or Windows default clip directory, consistently for the recorder and startup recovery.
pub fn folder(cfg: &crate::config::Capture) -> PathBuf {
    if !cfg.clip_dir.is_empty() {
        // As the library does it, or its paths would not be the ones that titles are kept under.
        return PathBuf::from(cfg.clip_dir.replace('/', "\\"));
    }
    use windows::Win32::{
        System::Com::CoTaskMemFree,
        UI::Shell::{FOLDERID_Videos, SHGetKnownFolderPath, KF_FLAG_DEFAULT},
    };
    // SAFETY: the returned string is copied, then freed as documented.
    let videos = unsafe {
        SHGetKnownFolderPath(&FOLDERID_Videos, KF_FLAG_DEFAULT, None).ok().map(|p| {
            let s = p.to_string().unwrap_or_default();
            CoTaskMemFree(Some(p.0.cast()));
            s
        })
    };
    crate::home(Path::new(
        &videos.unwrap_or_else(|| std::env::var("USERPROFILE").unwrap_or_default() + r"\Videos"),
    ))
}

/// Exactly the names used by the full-screen recorder, not arbitrary MP4s.
pub fn manual_partial_base(name: &str) -> Option<&str> {
    let base = name.strip_suffix(".recording.part.mp4")?;
    let mut words = base.strip_prefix("Screen Recording ")?.split(' ');
    let (day, time) = (words.next()?, words.next()?);
    let like = |s: &str, form: &str| {
        s.len() == form.len()
            && s.bytes()
                .zip(form.bytes())
                .all(|(a, b)| if b == b'0' { a.is_ascii_digit() } else { a == b })
    };
    if !like(day, "0000-00-00") || !like(time, "00-00-00") {
        return None;
    }
    if let Some(number) = words.next() {
        if number.is_empty() || number.starts_with('0') || !number.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
    }
    words.next().is_none().then_some(base)
}

/// Startup uses only a directory listing, whether automatic recording is
/// enabled or not. This never opens media or initiates a capture source.
pub fn manual_recovery_folder(cfg: &crate::config::Capture) -> Option<PathBuf> {
    let folder = folder(cfg);
    std::fs::read_dir(&folder)
        .ok()?
        .flatten()
        .take(10_000)
        .any(|file| file.file_name().to_str().and_then(manual_partial_base).is_some() && file.file_type().is_ok_and(|kind| kind.is_file()))
        .then_some(folder)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disabled_capture_startup_can_find_owned_partial_without_enabling_any_source() {
        let folder = std::env::temp_dir().join(format!("rustysteel-recovery-startup-{}", std::process::id()));
        std::fs::create_dir(&folder).unwrap();
        let mut cfg = crate::config::Capture {
            clip_dir: folder.to_string_lossy().into_owned(),
            enabled: false,
            games: false,
            desktop: false,
            ..Default::default()
        };
        let unrelated = folder.join("Screen Recording notes 2026-12-31 01-02-03.recording.part.mp4");
        std::fs::write(&unrelated, b"unrelated").unwrap();
        assert!(manual_recovery_folder(&cfg).is_none());
        let owned = folder.join("Screen Recording 2026-12-31 01-02-03 2.recording.part.mp4");
        std::fs::write(&owned, b"synthetic").unwrap();
        assert_eq!(manual_recovery_folder(&cfg), Some(folder.clone()));
        assert!(!cfg.active());
        cfg.enabled = true; // Recovery does not depend upon recording policy.
        assert_eq!(manual_recovery_folder(&cfg), Some(folder.clone()));
        std::fs::remove_file(owned).unwrap();
        std::fs::remove_file(unrelated).unwrap();
        std::fs::remove_dir(folder).unwrap();
    }

    /// It leaves a tiny file in the recycle bin, so it only runs when asked for.
    #[test]
    #[ignore]
    fn a_clip_goes_to_the_bin() {
        let p = std::env::temp_dir().join(format!("rustysteel-bin-{}.mp4", std::process::id()));
        fs::write(&p, "x").unwrap();
        recycle(&p).unwrap();
        assert!(!p.exists() && recycle(&p).is_err());
    }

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

    #[test]
    fn marks_are_optional() {
        let mut n: Note = serde_json::from_str(r#"{"title":"Ace","auto":true}"#).unwrap();
        assert!(n.marks.is_empty());
        assert!(!serde_json::to_string(&n).unwrap().contains("marks"));
        n.marks.push(Mark {
            kind: "kills".into(),
            name: "3 kills".into(),
            time: 12.5,
        });
        let text = serde_json::to_string(&n).unwrap();
        assert_eq!(serde_json::from_str::<Note>(&text).unwrap(), n);
    }

    #[test]
    fn nothing_is_deleted_for_good() {
        let sink = IFileOperationProgressSink::from(OnlyToTheBin);
        // SAFETY: plain calls on our own object, which does not look at the item.
        unsafe {
            assert!(sink.PreDeleteItem(TSF_DELETE_RECYCLE_IF_POSSIBLE.0 as u32, None).is_ok());
            assert_eq!(sink.PreDeleteItem(0, None).unwrap_err().code(), E_ABORT);
        }
    }

    #[test]
    fn broken_notes_are_kept_and_not_overwritten() {
        let d = std::env::temp_dir().join(format!("rustysteel-notes-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        fs::write(file(&d), "{ half").unwrap();
        assert!(try_notes(&d).is_err());
        edit(&d, Path::new("a.mp4"), |n| n.starred = true).unwrap();
        assert!(notes(&d)["a.mp4"].starred);
        assert_eq!(fs::read_to_string(d.join("clips.broken-1.json")).unwrap(), "{ half");
        fs::remove_dir_all(d).unwrap();
    }
}
