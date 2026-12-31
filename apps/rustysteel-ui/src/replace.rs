//! Puts a finished file in the place of an older one. Whatever goes wrong, both are still there and the error tells where.
use rustysteel_common::log;
use std::{
    fmt::Display,
    fs, io,
    path::{Path, PathBuf},
    process,
    sync::atomic::{AtomicU32, Ordering::Relaxed},
    time::{SystemTime, UNIX_EPOCH},
};
use windows::{
    core::HSTRING,
    Win32::Storage::FileSystem::{MoveFileExW, ReplaceFileW, MOVEFILE_WRITE_THROUGH, REPLACE_FILE_FLAGS},
};

fn wide(path: &Path) -> HSTRING {
    HSTRING::from(path.as_os_str())
}

/// An exclusively created sibling directory. The backup never overwrites a
/// coincidentally named file, and the original file name stays recognizable.
/// Remove the directory only when empty; an unrecycled original stays there.
struct Backup {
    dir: PathBuf,
    path: PathBuf,
}
impl Drop for Backup {
    fn drop(&mut self) {
        let _ = fs::remove_dir(&self.dir);
    }
}

fn aside(old: &Path) -> io::Result<Backup> {
    static COUNT: AtomicU32 = AtomicU32::new(0);
    let name = old.file_name().ok_or_else(|| io::Error::other("no file name"))?;
    let parent = old.parent().ok_or_else(|| io::Error::other("no parent folder"))?;
    for _ in 0..32 {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos();
        let dir = parent.join(format!(".rustysteel-replaced-{}-{now:x}-{}", process::id(), COUNT.fetch_add(1, Relaxed)));
        match fs::create_dir(&dir) {
            Ok(()) => return Ok(Backup { path: dir.join(name), dir }),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::other("could not create a unique backup folder"))
}

/// Renames a file, but never over another one.
fn put(from: &Path, to: &Path) -> windows::core::Result<()> {
    // SAFETY: both names live until the call is over.
    unsafe { MoveFileExW(&wide(from), &wide(to), MOVEFILE_WRITE_THROUGH) }
}

/// Where the old file is after a replacement that failed, or nothing when it is gone. Windows may have moved it away already
/// (ERROR_UNABLE_TO_MOVE_REPLACEMENT_2), then it gets its name back unless something else has that by now.
fn settle(old: &Path, backup: &Path) -> Option<PathBuf> {
    match backup.try_exists() {
        Ok(false) => return (!matches!(old.try_exists(), Ok(false))).then(|| old.into()),
        Err(e) => {
            log!("could not check backup {}: {e}", backup.display());
            return Some(backup.into());
        }
        Ok(true) => {}
    }
    match put(backup, old) {
        Ok(()) => Some(old.into()),
        Err(e) => {
            log!("{} did not get its name back: {e}", backup.display());
            Some(backup.into())
        }
    }
}

/// Gives `fresh` the name `old`, and what had that name to `recycle`. When that does not take it, it stays next to the new file.
pub fn file<E: Display>(fresh: &Path, old: &Path, recycle: impl FnOnce(&Path) -> Result<(), E>) -> io::Result<()> {
    let backup = aside(old).map_err(|e| {
        io::Error::other(format!(
            "{} could not be replaced: {e}. The new file is finished: {}. The old file was not changed.",
            old.display(),
            fresh.display()
        ))
    })?;
    // SAFETY: the names live until the call is over.
    let swapped = unsafe { ReplaceFileW(&wide(old), &wide(fresh), &wide(&backup.path), REPLACE_FILE_FLAGS(0), None, None) };
    let Err(e) = swapped else {
        if let Err(e) = recycle(&backup.path) {
            log!("the replaced file stays as {}: {e}", backup.path.display());
        }
        return Ok(());
    };
    let left = match settle(old, &backup.path) {
        Some(kept) => format!("The old file is {}", kept.display()),
        // Somebody deleted it during the export, so the name is free.
        None if put(fresh, old).is_ok() => return Ok(()),
        None => "The old file was already gone".into(),
    };
    Err(io::Error::other(format!(
        "{} could not be replaced: {e}. The new file is finished: {}. {left}.",
        old.display(),
        fresh.display()
    )))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::windows::fs::OpenOptionsExt;

    /// A folder of its own for each test, gone afterwards
    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Self {
            let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
            let path = std::env::temp_dir().join(format!("rustysteel-replace-{}-{name}-{now:x}", process::id()));
            fs::create_dir(&path).unwrap();
            Self(path)
        }

        fn file(&self, name: &str, text: &str) -> PathBuf {
            let path = self.0.join(name);
            fs::write(&path, text).unwrap();
            path
        }

        fn count(&self) -> usize {
            fs::read_dir(&self.0).unwrap().count()
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn read(path: &Path) -> String {
        fs::read_to_string(path).unwrap()
    }

    #[test]
    fn the_old_file_goes_to_the_bin() {
        let folder = Folder::new("good");
        let (fresh, old) = (folder.file("clip 2.mp4", "new"), folder.file("clip.mp4", "old"));
        file(&fresh, &old, |p: &Path| -> io::Result<()> {
            assert_eq!(p.parent().and_then(Path::parent), old.parent());
            assert_eq!(read(p), "old");
            fs::remove_file(p)
        })
        .unwrap();
        assert_eq!(read(&old), "new");
        assert_eq!(folder.count(), 1);
    }

    #[test]
    fn a_full_bin_keeps_the_old_file() {
        let folder = Folder::new("bin");
        let (fresh, old) = (folder.file("clip 2.mp4", "new"), folder.file("clip.mp4", "old"));
        let mut kept = PathBuf::new();
        file(&fresh, &old, |p: &Path| -> io::Result<()> {
            kept = p.into();
            Err(io::Error::other("no bin"))
        })
        .unwrap();
        assert_eq!((read(&old), read(&kept)), ("new".into(), "old".into()));
        assert!(!fresh.exists());
    }

    #[test]
    fn a_locked_file_loses_nothing() {
        let folder = Folder::new("locked");
        let (fresh, old) = (folder.file("clip 2.mp4", "new"), folder.file("clip.mp4", "old"));
        let lock = fs::OpenOptions::new().read(true).share_mode(0).open(&old).unwrap();
        let mut recycled = false;
        let e = file(&fresh, &old, |_: &Path| -> io::Result<()> {
            recycled = true;
            Ok(())
        })
        .unwrap_err()
        .to_string();
        drop(lock);
        assert!(!recycled);
        assert!(e.contains(&fresh.display().to_string()) && e.contains(&old.display().to_string()), "{e}");
        assert_eq!((read(&fresh), read(&old)), ("new".into(), "old".into()));
        assert_eq!(folder.count(), 2);
    }

    #[test]
    fn a_file_that_was_moved_away_comes_back() {
        let folder = Folder::new("back");
        let (old, backup) = (folder.0.join("clip.mp4"), folder.file("backup.mp4", "old"));
        assert_eq!(settle(&old, &backup), Some(old.clone()));
        assert_eq!(read(&old), "old");
        assert!(!backup.exists());
    }

    #[test]
    fn a_stranger_is_never_overwritten() {
        let folder = Folder::new("stranger");
        let (old, backup) = (folder.file("clip.mp4", "stranger"), folder.file("backup.mp4", "old"));
        assert_eq!(settle(&old, &backup), Some(backup.clone()));
        assert_eq!((read(&old), read(&backup)), ("stranger".into(), "old".into()));
    }

    #[test]
    fn a_deleted_file_leaves_its_name() {
        let folder = Folder::new("deleted");
        let (fresh, old) = (folder.file("clip 2.mp4", "new"), folder.0.join("clip.mp4"));
        file(&fresh, &old, |_: &Path| -> io::Result<()> { panic!("nothing to recycle") }).unwrap();
        assert_eq!(read(&old), "new");
        assert_eq!(folder.count(), 1);
    }
}
