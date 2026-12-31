//! A clip that is being written has another ending, and the library does not show it. When the PC or this program stops in the
//! middle, nobody would ever find what is left.
use rustysteel_common::log;
use rustysteel_media::mp4::Mp4;
use std::{path::Path, time::Duration};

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

/// Takes away what is left of clips that were never finished. One that is whole only lacks its name, and gets it.
pub fn tidy(folder: &Path) {
    for file in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        let name = file.file_name();
        let old = |m: std::fs::Metadata| m.is_file() && m.modified().is_ok_and(|t| t.elapsed().is_ok_and(|e| e > OLD));
        if !name.to_str().is_some_and(ours) || !file.metadata().is_ok_and(old) {
            continue;
        }
        let path = file.path();
        let clip = path.with_extension("").with_extension("mp4");
        let whole = Mp4::open(&path).is_ok_and(|m| m.picture().is_ok());
        let r = match whole {
            true if clip.exists() => continue,
            true => std::fs::rename(&path, &clip),
            false => std::fs::remove_file(&path),
        };
        let done = if whole { "finished" } else { "removed" };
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
            ".part.mp4",
            "part.mp4",
        ] {
            assert!(!ours(no), "{no}");
        }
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
