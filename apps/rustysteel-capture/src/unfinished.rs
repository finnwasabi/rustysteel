//! A clip that is being written has another ending, and the library does not show it. When the PC or this program stops in the
//! middle, nobody would ever find what is left.
use rustysteel_common::log;
use rustysteel_media::mp4::Mp4;
use std::{
    fs::File,
    io,
    os::windows::{
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
    },
    path::Path,
    time::Duration,
};
use windows::Win32::{
    Foundation::{GENERIC_READ, HANDLE},
    Storage::FileSystem::{
        FileDispositionInfo, SetFileInformationByHandle, DELETE, FILE_ATTRIBUTE_REPARSE_POINT, FILE_DISPOSITION_INFO, FILE_FLAG_OPEN_REPARSE_POINT,
        FILE_SHARE_READ,
    },
};

pub const ENDING: &str = "part.mp4";
/// Nothing is written for that long.
const OLD: Duration = Duration::from_secs(24 * 3600);

/// Whether this is a name that `free_name` gives, such as `VALORANT 2026-12-24 00-01-30 2.part.mp4`
pub(crate) fn ours(name: &str) -> bool {
    let Some(name) = name.strip_suffix(ENDING).and_then(|n| n.strip_suffix('.')) else {
        return false;
    };
    let like = |s: &str, form: &str| {
        s.len() == form.len()
            && s.bytes()
                .zip(form.bytes())
                .all(|(a, b)| if b == b'0' { a.is_ascii_digit() } else { a == b })
    };
    let mut words: Vec<&str> = name.split(' ').collect();
    let number = |w: &&str| !w.starts_with('0') && w.bytes().all(|b| b.is_ascii_digit());
    if words.last().is_some_and(|w| !w.is_empty() && number(w)) {
        words.pop();
    }
    matches!(words[..], [_, .., day, time] if like(day, "0000-00-00") && like(time, "00-00-00")) && !name.starts_with(' ')
}

/// What is known of a file that was left behind
#[derive(Debug)]
enum Left {
    Whole,
    /// It was read, and it is no clip.
    Broken,
    /// It could not be read now, which says nothing about what is in it.
    Unknown(io::Error),
}

/// Only the reader's own verdict counts as broken: it checks every length against the size of the file, so one that was cut off
/// is `InvalidData` too. Whatever Windows says, such as that another program holds the file, may pass.
fn judge(read: io::Result<()>) -> Left {
    match read {
        Ok(()) => Left::Whole,
        Err(e) if e.kind() == io::ErrorKind::InvalidData && e.raw_os_error().is_none() => Left::Broken,
        Err(e) => Left::Unknown(e),
    }
}

/// Delete the same verified damaged file by its handle, not a path that might
/// now refer to something else. The handle prevents a writer or rename racing us.
fn remove_broken(file: &File) -> io::Result<()> {
    let disposition = FILE_DISPOSITION_INFO { DeleteFile: true };
    // SAFETY: the live file handle has DELETE access, and the initialized descriptor lives through the call.
    unsafe {
        SetFileInformationByHandle(
            HANDLE(file.as_raw_handle()),
            FileDispositionInfo,
            (&raw const disposition).cast(),
            size_of::<FILE_DISPOSITION_INFO>() as u32,
        )
    }
    .map_err(Into::into)
}

fn old_regular(m: std::fs::Metadata) -> bool {
    m.is_file() && m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 == 0 && m.modified().is_ok_and(|t| t.elapsed().is_ok_and(|e| e > OLD))
}

/// Takes away what is left of clips that were never finished. One that is whole only lacks its name, and gets it. One that cannot
/// be read now stays for the next time.
pub fn tidy(folder: &Path) {
    for file in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        let name = file.file_name();
        if !name.to_str().is_some_and(ours) || !file.metadata().is_ok_and(old_regular) {
            continue;
        }
        let path = file.path();
        let clip = path.with_extension("").with_extension("mp4");
        // Deny writers and renames during validation. A reparse point is opened
        // as itself, never followed, and is rejected by the second metadata check.
        let Ok(guard) = File::options()
            .read(true)
            .access_mode(GENERIC_READ.0 | DELETE.0)
            .share_mode(FILE_SHARE_READ.0)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
            .open(&path)
        else {
            continue;
        };
        if !guard.metadata().is_ok_and(old_regular) {
            continue;
        }
        let (done, r) = match judge(Mp4::open(&path).and_then(|m| m.picture().map(|_| ()))) {
            Left::Whole if clip.exists() => continue,
            Left::Whole => {
                drop(guard);
                ("finished", crate::publish_recording(&path, &clip))
            }
            Left::Broken => ("removed", remove_broken(&guard)),
            Left::Unknown(e) => {
                log!("{} was left behind and cannot be read now, so it stays: {e}", path.display());
                continue;
            }
        };
        log!("{done} {}, which was left behind: {r:?}", path.display());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_the_recorder_names() {
        for yes in [
            "VALORANT 2026-12-24 00-01-30.part.mp4",
            "My. Game 2 2026-12-24 00-01-30 12.part.mp4",
            "Desktop 2026-12-24 18-34-07.part.mp4",
        ] {
            assert!(ours(yes), "{yes}");
        }
        for no in [
            "VALORANT 2026-12-24 00-01-30.mp4",
            "VALORANT 2026-12-24 00-01-30x.part.mp4",
            "2026-12-24 00-01-30.part.mp4",
            "holiday.part.mp4",
            "VALORANT 2026-12-24 00-01-30 best.part.mp4",
            "VALORANT 2026-12-24 00-01-30 02.part.mp4",
            "VALORANT 2026-12-24 00-01-30 2.small.part.mp4",
            // Those of manual recordings have a recovery of their own, which never deletes.
            "Screen Recording 2026-12-24 00-01-30.recording.part.mp4",
            "Screen Recording 2026-12-24 00-01-30 2.recording.part.mp4",
            ".part.mp4",
            "part.mp4",
        ] {
            assert!(!ours(no), "{no}");
        }
    }

    #[test]
    fn only_content_that_was_read_can_be_broken() {
        assert!(matches!(judge(Ok(())), Left::Whole));
        assert!(matches!(
            judge(Err(io::Error::new(io::ErrorKind::InvalidData, "it is cut off"))),
            Left::Broken
        ));
        // Not found, access denied, sharing violation, lock violation, bad sector, network gone
        for code in [2, 5, 32, 33, 23, 64] {
            assert!(matches!(judge(Err(io::Error::from_raw_os_error(code))), Left::Unknown(_)), "{code}");
        }
        for kind in [
            io::ErrorKind::PermissionDenied,
            io::ErrorKind::Interrupted,
            io::ErrorKind::UnexpectedEof,
            io::ErrorKind::Other,
        ] {
            assert!(matches!(judge(Err(kind.into())), Left::Unknown(_)), "{kind:?}");
        }
    }

    #[test]
    fn a_file_that_cannot_be_read_now_stays_until_it_can() {
        use std::os::windows::fs::OpenOptionsExt;
        let folder = std::env::temp_dir().join(format!("rustysteel-tidy-held-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join("A 2026-12-24 00-01-30.part.mp4");
        let f = std::fs::File::create(&path).unwrap();
        f.set_modified(std::time::SystemTime::now() - 2 * OLD).unwrap();
        drop(f);
        // FILE_SHARE_DELETE alone: nobody else can read it, but deleting it would work.
        let held = std::fs::File::options().read(true).share_mode(4).open(&path).unwrap();
        tidy(&folder);
        assert!(path.exists());
        drop(held);
        tidy(&folder);
        assert!(!path.exists());
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn old_halves_go_and_the_rest_stays() {
        let folder = std::env::temp_dir().join(format!("rustysteel-tidy-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let write = |name: &str, hours: u64| {
            let f = std::fs::File::create(folder.join(name)).unwrap();
            f.set_modified(std::time::SystemTime::now() - Duration::from_secs(hours * 3600)).unwrap();
        };
        let (old, new) = ("A 2026-12-24 00-01-30.part.mp4", "A 2026-12-24 00-01-31.part.mp4");
        write(old, 25);
        write(new, 23);
        write("mine.part.mp4", 25);
        write("A 2026-12-24 00-01-30.mp4", 25);
        tidy(&folder);
        let mut left: Vec<_> = std::fs::read_dir(&folder)
            .unwrap()
            .map(|f| f.unwrap().file_name().into_string().unwrap())
            .collect();
        left.sort();
        assert_eq!(left, ["A 2026-12-24 00-01-30.mp4", new, "mine.part.mp4"]);
        std::fs::remove_dir_all(folder).unwrap();
    }
}
