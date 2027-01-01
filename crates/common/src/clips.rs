//! What is known about the clips besides their files: titles, stars, and which ones were made automatically.
//! Kept in `clips.json` beside the settings. The window and the main process both write it, so each change takes a lock.
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    fs, io,
    os::windows::{ffi::OsStrExt, io::AsRawHandle},
    path::{Path, PathBuf},
    time::SystemTime,
};
use windows::{
    core::{implement, Ref, HRESULT, PCWSTR},
    Win32::{
        Foundation::{E_ABORT, HANDLE},
        Storage::FileSystem::{GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION},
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
    /// The actual finalized recording that was marked automatic. Old notes without a witness must not authorize deletion.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auto_file: Option<AutoFile>,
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

/// Keeps every other writer of the notes out, also in other processes, until the file is closed. Not to be taken twice.
fn hold(dir: &Path) -> io::Result<fs::File> {
    fs::create_dir_all(dir)?;
    let lock = fs::File::create(dir.join("clips.lock"))?;
    lock.lock()?;
    Ok(lock)
}

/// Works with the notes while nobody can change them, for whoever throws away what they do not name. Fails when there are none,
/// when they are broken, and when a broken or unfinished file beside them may know more.
pub fn with_all_notes<T>(dir: &Path, work: impl FnOnce(&HashMap<String, Note>) -> io::Result<T>) -> io::Result<T> {
    let _lock = hold(dir)?;
    for f in fs::read_dir(dir)? {
        let name = f?.file_name().to_string_lossy().to_lowercase();
        if name.starts_with("clips.broken-") || name == "clips.part" {
            return Err(io::Error::other(format!("{name} may know more than clips.json")));
        }
    }
    let all: HashMap<String, Note> = serde_json::from_slice(&crate::patiently(|| fs::read(file(dir)))?)?;
    work(&all)
}

fn edit_all(dir: &Path, change: impl FnOnce(&mut HashMap<String, Note>)) -> io::Result<()> {
    let _lock = hold(dir)?;
    let mut all = match try_notes(dir) {
        Err(e) if matches!(e.kind(), io::ErrorKind::InvalidData | io::ErrorKind::UnexpectedEof) => {
            // The broken file stays until the new one replaces it, so it never looks as if there were no notes.
            let data = crate::patiently(|| fs::read(file(dir)))?;
            let kept = crate::keep_copy(&file(dir), &data)?;
            crate::log!("clips.json is broken, kept as {}: {e}", kept.display());
            HashMap::new()
        }
        r => r?,
    };
    change(&mut all);
    crate::write(&file(dir), &serde_json::to_vec_pretty(&all)?)
}

/// A deletion witness captured by the recorder after writing an automatic clip, before publishing its final name.
/// A path alone cannot prove that its current contents are still that recording. The witness excludes the path so aliases
/// can be compared, and includes size and modification time to conservatively detect changes in place.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AutoFile {
    volume: u32,
    index: u64,
    bytes: u64,
    modified_ticks: u64,
}

impl AutoFile {
    pub fn of(path: &Path) -> io::Result<Self> {
        Ok(Identity::of(path)?.witness())
    }
}

/// Which file a path leads to, however the path is written, and what the file is like
#[derive(Debug, PartialEq)]
struct Identity {
    /// As it is on disk, so that capital letters count only where they do for Windows
    path: PathBuf,
    /// Volume and number of the file; unknown identity cannot be recycled safely.
    id: (u32, u64),
    bytes: u64,
    modified: SystemTime,
    modified_ticks: u64,
}

impl Identity {
    fn witness(&self) -> AutoFile {
        AutoFile {
            volume: self.id.0,
            index: self.id.1,
            bytes: self.bytes,
            modified_ticks: self.modified_ticks,
        }
    }

    fn of(path: &Path) -> io::Result<Self> {
        let f = fs::File::open(path)?;
        let about = f.metadata()?;
        if !about.is_file() {
            return Err(io::Error::other("the clip is not a file"));
        }
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        // SAFETY: the file is open and the struct lives through the call.
        unsafe { GetFileInformationByHandle(HANDLE(f.as_raw_handle()), &mut info) }?;
        let index = (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow);
        if index == 0 {
            return Err(io::Error::other("the file has no known identity"));
        }
        Ok(Self {
            path: fs::canonicalize(path)?,
            id: (info.dwVolumeSerialNumber, index),
            bytes: about.len(),
            modified: about.modified()?,
            modified_ticks: (u64::from(info.ftLastWriteTime.dwHighDateTime) << 32) | u64::from(info.ftLastWriteTime.dwLowDateTime),
        })
    }
}

/// An automatic clip that may go, as it was when it was found
#[derive(Debug, PartialEq)]
struct Old {
    path: PathBuf,
    file: Identity,
    note: Note,
}

/// See `too_many`. A file that has several notes, under other spellings of its path, is safe when one of them says so.
fn surplus(notes: &HashMap<String, Note>, keep: usize) -> io::Result<Vec<Old>> {
    let mut all = vec![];
    let (mut paths, mut ids) = (HashSet::new(), HashSet::new());
    for (path, note) in notes {
        let may_go = note.auto && !note.starred && note.auto_file.is_some();
        match Identity::of(Path::new(path)) {
            Ok(file) if may_go && note.auto_file.as_ref() == Some(&file.witness()) => all.push(Old {
                path: path.into(),
                file,
                note: note.clone(),
            }),
            Ok(file) => {
                paths.insert(file.path);
                ids.insert(file.id);
            }
            Err(e) if may_go || e.kind() == io::ErrorKind::NotFound => {}
            // It is to be kept, and could be any of the others.
            Err(e) => return Err(io::Error::new(e.kind(), format!("{path}: {e}"))),
        }
    }
    all.sort_by(|a, b| (a.file.modified, &a.path).cmp(&(b.file.modified, &b.path)));
    // Keep conflicting alias notes rather than choosing which is authoritative. Identical duplicates count once.
    let mut first = HashMap::new();
    for o in &all {
        if let Some(other) = first.insert(o.file.id, &o.note) {
            if *other != o.note {
                ids.insert(o.file.id);
            }
        }
    }
    all.retain(|o| {
        let path = paths.insert(o.file.path.clone());
        let id = ids.insert(o.file.id);
        path && id
    });
    all.truncate(all.len().saturating_sub(keep));
    Ok(all)
}

/// Verified automatic clips without a star that are more than `keep`, the oldest ones. Clips that are gone, have a
/// mismatched identity or metadata, or have no recorded witness are never eligible and do not count toward the quota.
pub fn too_many(dir: &Path, keep: usize) -> Vec<PathBuf> {
    let old = with_all_notes(dir, |n| surplus(n, keep)).unwrap_or_else(|e| {
        crate::log!("old automatic clips: {e}");
        vec![]
    });
    old.into_iter().map(|o| o.path).collect()
}

/// Hands the clips that are too many to `discard`, one by one. Right before each, and while nobody can change the notes, it looks
/// again: the clip must be the same file with the same note, and still be one too many. `discard` must not change notes.
/// `keep` is asked each time, and 0 keeps them all.
pub fn prune(dir: &Path, keep: impl Fn() -> u32, mut discard: impl FnMut(&Path)) -> io::Result<()> {
    let old = |notes: &HashMap<String, Note>| -> io::Result<Vec<Old>> {
        match keep() {
            0 => Ok(vec![]),
            n => surplus(notes, n as usize),
        }
    };
    for clip in with_all_notes(dir, old)? {
        // Only for one clip at a time, because the shell can be slow and the window may want to save a note.
        with_all_notes(dir, |notes| {
            if old(notes)?.contains(&clip) && Identity::of(&clip.path).is_ok_and(|current| current == clip.file) {
                // The surplus scan may have inspected many files. Check our candidate again immediately before handing it to the shell.
                discard(&clip.path);
            }
            Ok(())
        })?;
    }
    Ok(())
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
            let mut note = note;
            if note.auto {
                note.auto_file = Some(AutoFile::of(&p).unwrap());
            }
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
    fn a_clip_that_changes_before_its_turn_stays() {
        fn key(p: &Path) -> String {
            p.display().to_string()
        }
        type Change = fn(&Path, &mut HashMap<String, Note>);
        let changes: [(&str, Change); 5] = [
            ("star", |p, all| all.get_mut(&key(p)).unwrap().starred = true),
            ("title", |p, all| all.get_mut(&key(p)).unwrap().title = "Mine".into()),
            ("marks", |p, all| all.get_mut(&key(p)).unwrap().marks.push(Mark::default())),
            ("alias", |p, all| {
                let other = p.parent().unwrap().join(".").join(p.file_name().unwrap());
                let note = Note {
                    starred: true,
                    ..Note::default()
                };
                all.insert(key(&other), note);
            }),
            ("replaced", |p, _| fs::write(p, "another").unwrap()),
        ];
        for (name, change) in changes {
            let d = automatic(name);
            let mut gone = vec![];
            // Nothing is deleted here. The lock is held, so the notes are written past it.
            prune(
                &d,
                || 1,
                |p| {
                    gone.push(p.to_path_buf());
                    let mut all = notes(&d);
                    change(&d.join("2.mp4"), &mut all);
                    crate::write(&file(&d), &serde_json::to_vec(&all).unwrap()).unwrap();
                },
            )
            .unwrap();
            assert_eq!(gone, [d.join("1.mp4")], "{name}");
            fs::remove_dir_all(d).unwrap();
        }
    }

    #[test]
    fn the_number_to_keep_is_asked_each_time() {
        let d = automatic("keep");
        let mut gone = vec![];
        prune(&d, || 1, |p| gone.push(p.to_path_buf())).unwrap();
        assert_eq!(gone, [d.join("1.mp4"), d.join("2.mp4")]);
        let keep = std::cell::Cell::new(1);
        let mut gone = 0;
        prune(
            &d,
            || keep.get(),
            |_| {
                gone += 1;
                keep.set(0);
            },
        )
        .unwrap();
        assert_eq!(gone, 1, "0 keeps them all");
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn one_file_under_two_paths_counts_once_and_is_safe_with_one_star() {
        let d = automatic("twice");
        let alias = d.join(".").join("1.mp4");
        let witness = AutoFile::of(&alias).unwrap();
        edit(&d, &alias, |n| {
            n.auto = true;
            n.auto_file = Some(witness);
            n.title = "Ace".into();
        })
        .unwrap();
        assert_eq!(too_many(&d, 2).len(), 1);
        assert!(too_many(&d, 3).is_empty());
        edit(&d, &alias, |n| n.title = "Mine".into()).unwrap();
        assert_eq!(too_many(&d, 1), [d.join("2.mp4")]);
        edit(&d, &alias, |n| n.starred = true).unwrap();
        assert_eq!(too_many(&d, 1), [d.join("2.mp4")]);
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn nothing_goes_while_something_is_unclear() {
        let d = automatic("unclear");
        // A folder cannot be opened as a file, like a clip that Windows does not let us see.
        let closed = d.join("closed.mp4");
        fs::create_dir(&closed).unwrap();
        edit(&d, &closed, |n| n.starred = true).unwrap();
        assert!(prune(&d, || 1, |_| panic!("a clip went")).is_err());
        fs::write(file(&d), "{ half").unwrap();
        assert!(prune(&d, || 1, |_| panic!("a clip went")).is_err());
        fs::remove_dir_all(d).unwrap();
    }

    /// A folder with three automatic clips and their notes. `1.mp4` is the oldest.
    fn automatic(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("rustysteel-prune-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        for n in 1..=3 {
            let p = d.join(format!("{n}.mp4"));
            fs::write(&p, "x").unwrap();
            let when = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000 + n);
            fs::File::options().write(true).open(&p).unwrap().set_modified(when).unwrap();
            let witness = AutoFile::of(&p).unwrap();
            edit(&d, &p, |x| {
                x.title = "Ace".into();
                x.auto = true;
                x.auto_file = Some(witness);
            })
            .unwrap();
        }
        d
    }

    #[test]
    fn legacy_automatic_notes_and_changed_files_are_kept_without_rebinding() {
        let d = automatic("legacy-witness");
        let legacy = d.join("1.mp4");
        // Simulate a note from the old schema without recording identity. Do not stamp the file now.
        edit(&d, &legacy, |n| n.auto_file = None).unwrap();
        let mut proposed = Vec::new();
        prune(&d, || 1, |p| proposed.push(p.to_path_buf())).unwrap();
        assert_eq!(proposed, [d.join("2.mp4")], "only the verified clips count toward the limit");
        assert!(notes(&d)[&legacy.display().to_string()].auto_file.is_none());
        // A changed file keeps its original identity witness, which no longer matches its mtime.
        let changed = d.join("2.mp4");
        let old_witness = AutoFile::of(&changed).unwrap();
        let stamp = std::time::UNIX_EPOCH + std::time::Duration::from_secs(500_000);
        fs::File::options().write(true).open(&changed).unwrap().set_modified(stamp).unwrap();
        let changed_witness = AutoFile::of(&changed).unwrap();
        assert_eq!(old_witness.index, changed_witness.index);
        assert_eq!(old_witness.bytes, changed_witness.bytes);
        assert_ne!(old_witness, changed_witness);
        assert!(too_many(&d, 1).is_empty());
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn a_hard_link_with_an_unverified_note_protects_the_verified_alias() {
        let d = automatic("legacy-hard-link");
        let old = d.join("1.mp4");
        let alias = d.join("alias.mp4");
        fs::hard_link(&old, &alias).unwrap();
        assert_eq!(AutoFile::of(&old).unwrap(), AutoFile::of(&alias).unwrap());
        edit(&d, &alias, |n| n.auto = true).unwrap();
        assert_eq!(
            too_many(&d, 1),
            [d.join("2.mp4")],
            "a legacy alias must protect the file and not be counted twice"
        );
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn a_finished_partial_witness_survives_rename_but_not_a_same_size_and_time_replacement() {
        let d = automatic("rename-witness");
        let partial = d.join("new.part.mp4");
        let final_clip = d.join("new.mp4");
        let incoming = d.join("incoming.mp4");
        let time = std::time::UNIX_EPOCH + std::time::Duration::from_secs(400_000);
        fs::write(&partial, "old").unwrap();
        fs::File::options().write(true).open(&partial).unwrap().set_modified(time).unwrap();
        let witness = AutoFile::of(&partial).unwrap();
        fs::rename(&partial, &final_clip).unwrap();
        assert_eq!(AutoFile::of(&final_clip).unwrap(), witness);
        edit(&d, &final_clip, |note| {
            note.auto = true;
            note.auto_file = Some(witness.clone());
        })
        .unwrap();
        assert_eq!(too_many(&d, 3).as_slice(), std::slice::from_ref(&final_clip));
        fs::write(&incoming, "new").unwrap();
        fs::File::options().write(true).open(&incoming).unwrap().set_modified(time).unwrap();
        fs::remove_file(&final_clip).unwrap();
        fs::rename(&incoming, &final_clip).unwrap();
        let new = AutoFile::of(&final_clip).unwrap();
        assert_eq!(
            (witness.volume, witness.bytes, witness.modified_ticks),
            (new.volume, new.bytes, new.modified_ticks)
        );
        assert_ne!(witness.index, new.index);
        assert!(too_many(&d, 3).is_empty());
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn marks_are_optional() {
        let mut n: Note = serde_json::from_str(r#"{"title":"Ace","auto":true}"#).unwrap();
        assert!(n.marks.is_empty());
        assert!(n.auto_file.is_none(), "old notes remain readable but unverified");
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
    fn broken_notes_stay_when_new_ones_cannot_be_written() {
        let d = std::env::temp_dir().join(format!("rustysteel-notes-obstructed-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(d.join("clips.part")).unwrap();
        fs::write(file(&d), "{ half").unwrap();
        assert!(edit(&d, Path::new("a.mp4"), |n| n.starred = true).is_err());
        assert_eq!(fs::read_to_string(file(&d)).unwrap(), "{ half");
        assert!(try_notes(&d).is_err(), "it must not look as if there were no notes");
        fs::remove_dir_all(d).unwrap();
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

#[cfg(test)]
mod independent_replacement_regression {
    use super::*;
    #[test]
    fn independent_preexisting_automatic_note_must_not_select_replacement() {
        let root = std::env::temp_dir().join(format!(
            "rustysteel-prune-replacement-independent-{}-{}",
            std::process::id(),
            SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
        ));
        fs::create_dir(&root).unwrap();
        let when = |n: u64| std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000 + n);
        let clip = |name: &str, n| {
            let p = root.join(name);
            fs::write(&p, b"synthetic auto").unwrap();
            fs::File::options().write(true).open(&p).unwrap().set_modified(when(n)).unwrap();
            let witness = AutoFile::of(&p).unwrap();
            edit(&root, &p, |note| {
                note.auto = true;
                note.auto_file = Some(witness);
            })
            .unwrap();
            p
        };
        let stale = clip("1.mp4", 1);
        let second = clip("2.mp4", 2);
        let third = clip("3.mp4", 3);
        let old = Identity::of(&stale).unwrap();
        // Simulate Explorer replacing a path with another physical file *before* the retention pass.
        let incoming = root.join("manual-source.mp4");
        fs::write(&incoming, b"different manually saved recording").unwrap();
        fs::File::options().write(true).open(&incoming).unwrap().set_modified(when(0)).unwrap();
        fs::remove_file(&stale).unwrap();
        fs::rename(&incoming, &stale).unwrap();
        let replacement = Identity::of(&stale).unwrap();
        assert_ne!(old.id, replacement.id);
        assert_ne!(old.bytes, replacement.bytes);
        assert_ne!(old.modified, replacement.modified);
        assert!(
            notes(&root).get(&stale.display().to_string()).unwrap().auto,
            "old path-based automatic note survives externally replacing the file"
        );
        let selected = too_many(&root, 1);
        let mut callbacks = Vec::new();
        // No delete/recycle: collect the paths passed to the production prune callback.
        prune(&root, || 1, |p| callbacks.push(p.to_path_buf())).unwrap();
        assert!(stale.exists(), "the test callback must never recycle a file");
        for p in [&stale, &second, &third, &file(&root), &root.join("clips.lock")] {
            fs::remove_file(p).unwrap();
        }
        fs::remove_dir(&root).unwrap();
        assert_eq!(callbacks, vec![second], "only the genuine oldest verified recording may be recycled");
        assert!(
            !selected.contains(&stale),
            "a different recording occupying a stale automatic path is kept"
        );
    }
}
