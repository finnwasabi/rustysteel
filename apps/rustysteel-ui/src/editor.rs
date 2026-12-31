//! What the editor of clips needs besides the library: sound for the preview, stickers, and the process that exports.
use crate::{
    export_state::{verdict, Slot},
    library::{id, Library},
};
use rustysteel_common::{
    clips::{self, Prepared},
    data_dir,
};
use rustysteel_media::{
    export::{self, Done, Job, Said},
    mp4::Mp4,
    picture,
    sound::{self, Tape},
};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    hash::{Hash, Hasher},
    io::{self, BufRead, Write},
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Command, Stdio},
    sync::atomic::{AtomicU32, Ordering::Relaxed},
};
use windows::Win32::System::Threading::{BELOW_NORMAL_PRIORITY_CLASS, CREATE_NO_WINDOW};

/// Frames of sound in one piece for the page: two seconds
const PIECE: i64 = sound::RATE * 2;
/// Frames of sound in one bar of the picture of a track: 100 bars a second
const BAR: usize = sound::RATE as usize / 100;
/// Stickers the user may choose
const KINDS: [&str; 6] = ["png", "gif", "jpg", "jpeg", "bmp", "webp"];

#[derive(Debug, Serialize)]
pub struct Tracks {
    seconds: f64,
    width: u32,
    height: u32,
    /// Names, as the recorder wrote them
    sounds: Vec<String>,
}

pub fn tracks(path: &Path) -> io::Result<Tracks> {
    let clip = Mp4::open(path)?;
    let p = clip.picture()?;
    Ok(Tracks {
        seconds: p.length() as f64 / 1e7,
        width: p.size.0,
        height: p.size.1,
        sounds: clip.sounds().map(|t| t.name.clone()).collect(),
    })
}

/// The loudest value of every bar of a sound track, one byte each
pub fn peaks(path: &Path, track: usize) -> io::Result<Vec<u8>> {
    let _media = rustysteel_media::scope()?;
    let clip = Mp4::open(path)?;
    let track = clip.sounds().nth(track).ok_or_else(|| io::Error::other("no such track"))?;
    sound::peaks(&clip, track, BAR)
}

/// How loud each sound track is between two times in seconds, in LUFS. `to` 0 means the end.
pub fn loudness(path: &Path, from: f64, to: f64) -> io::Result<Vec<Option<f64>>> {
    let clip = Mp4::open(path)?;
    let frame = |s: f64| (s * sound::RATE as f64) as i64;
    let to = if to > 0.0 { frame(to) } else { i64::MAX };
    apart(|| clip.sounds().map(|t| sound::loudness(&clip, t, frame(from), to)).collect())
}

/// Two seconds of a sound track: left and right in turn, 16 bit
pub fn piece(path: &Path, track: usize, number: i64) -> io::Result<Vec<u8>> {
    let _media = rustysteel_media::scope()?;
    let clip = Mp4::open(path)?;
    let track = clip.sounds().nth(track).ok_or_else(|| io::Error::other("no such track"))?;
    let mut tape = Tape::new(track)?;
    let left = tape.length() - number * PIECE;
    let mut mix = vec![[0.0; 2]; left.clamp(0, PIECE) as usize];
    tape.add(&clip, number * PIECE, &mut mix, |_| 1.0)?;
    Ok(mix
        .iter()
        .flatten()
        .flat_map(|v| ((v.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes())
        .collect())
}

/// Runs something of Media Foundation or for pictures on a thread of its own. The threads of the window are used again by calls
/// to the shell, which need another kind of COM.
pub fn apart<T: Send>(work: impl FnOnce() -> io::Result<T> + Send) -> io::Result<T> {
    let run = || {
        let _media = rustysteel_media::scope()?;
        work()
    };
    std::thread::scope(|s| s.spawn(run).join()).unwrap_or_else(|_| Err(io::Error::other("the file could not be read")))
}

// Stickers

fn stickers() -> PathBuf {
    data_dir().join("stickers")
}

/// The file of a sticker. The page only knows names that were given out here.
pub fn sticker(name: &str) -> io::Result<PathBuf> {
    let fine = name
        .split_once('.')
        .is_some_and(|(n, e)| !n.is_empty() && n.bytes().all(|b| b.is_ascii_alphanumeric()) && KINDS.contains(&e));
    if fine {
        Ok(stickers().join(name))
    } else {
        Err(io::Error::other("unknown picture"))
    }
}

/// Keeps a copy of a picture, so it is still there when the clip is opened again.
pub fn add_sticker(kind: &str, data: &[u8]) -> io::Result<String> {
    keep(&stickers(), kind, data)
}

/// Several clips may bring the same picture at once, and saved edits may use it already. So a file that is there is never touched.
fn keep(dir: &Path, kind: &str, data: &[u8]) -> io::Result<String> {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let mut h = std::hash::DefaultHasher::new();
    data.hash(&mut h);
    let name = format!("{:016x}.{}", h.finish(), kind.to_ascii_lowercase());
    sticker(&name)?;
    let path = dir.join(&name);
    let there = || fs::read(&path).is_ok_and(|d| d == data);
    if there() {
        return Ok(name);
    }
    fs::create_dir_all(dir)?;
    let fresh = dir.join(format!("new-{}-{}-{name}", std::process::id(), NEXT.fetch_add(1, Relaxed)));
    let done = fs::write(&fresh, data).and_then(|()| {
        apart(|| picture::read(&fresh)).map_err(|e| io::Error::other(format!("Windows cannot read this picture: {e}")))?;
        // Another one may have been faster, and may be reading it by now.
        fs::rename(&fresh, &path).or_else(|e| if there() { Ok(()) } else { Err(e) })
    });
    let _ = fs::remove_file(&fresh);
    done.map(|()| name)
}

/// Removes pictures that no clip uses any more, such as texts that were drawn for an export. Young ones may still be needed.
pub fn tidy() {
    let done = tidy_with(&data_dir(), |path| {
        let _ = fs::remove_file(path);
    });
    if let Err(e) = done {
        rustysteel_common::log!("all stickers are kept: {e}");
    }
}

/// Without all of the notes a sticker may only look unused, so then none goes.
fn tidy_with(dir: &Path, mut remove: impl FnMut(&Path)) -> io::Result<()> {
    let files: Vec<_> = fs::read_dir(dir.join("stickers")).into_iter().flatten().flatten().collect();
    if files.is_empty() {
        return Ok(());
    }
    clips::with_all_notes(dir, |notes| {
        let used = serde_json::to_string(notes)?;
        for file in files {
            let age = file.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok());
            if age.is_some_and(|a| a.as_secs() > 86_400) && !used.contains(&*file.file_name().to_string_lossy()) {
                remove(&file.path());
            }
        }
        Ok(())
    })
}

// Exports

#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Purpose {
    /// A new clip in the library
    Trim,
    Montage,
    /// A file to give away, in a folder of its own
    Share,
    /// Where the user chose
    Export,
}

#[derive(Debug, Serialize)]
pub struct Made {
    /// Of the new clip in the library
    id: String,
    name: String,
    folder: String,
    #[serde(flatten)]
    done: Done,
}

/// The process of an export. It is never left behind: on any early way out it is ended and waited for, and its half file goes.
struct Running<'a> {
    child: Child,
    out: &'a Path,
    reaped: bool,
    sent: bool,
}

impl Running<'_> {
    fn wait(&mut self) -> io::Result<()> {
        let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            if self.child.try_wait()?.is_some() {
                self.reaped = true;
                return Ok(());
            }
            if std::time::Instant::now() >= until {
                return Err(io::Error::other("the export ended without closing its process"));
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }
}

impl Drop for Running<'_> {
    fn drop(&mut self) {
        if !self.reaped {
            let _ = self.child.kill();
            let _ = self.child.wait();
            if self.sent {
                let _ = fs::remove_file(export::unfinished(self.out));
            }
        }
    }
}

/// The export that is running. Without its input the process stops.
#[derive(Default)]
pub struct Exports(Slot<ChildStdin>);

impl Exports {
    /// Also true for a stopped export, until its process is gone.
    pub fn busy(&self) -> bool {
        self.0.busy()
    }

    pub fn stop(&self) {
        self.0.stop();
    }

    /// Runs a job in a process of its own, so that neither the window nor a game has to wait for it.
    pub fn run(&self, job: &Job, mut progress: impl FnMut(f64)) -> io::Result<Done> {
        // Declared before the process, so dropped after it: the place is only free when the process is gone.
        let place = self.0.reserve().ok_or_else(|| io::Error::other("another export is still running"))?;
        let part = export::unfinished(&job.out);
        if part.try_exists()? {
            return Err(io::Error::other(format!(
                "An unfinished file already exists: {}. Choose another name.",
                part.display()
            )));
        }
        let order = serde_json::to_string(job)?;
        let child = Command::new(std::env::current_exe()?)
            .arg("--export")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .creation_flags(BELOW_NORMAL_PRIORITY_CLASS.0 | CREATE_NO_WINDOW.0)
            .spawn()?;
        let mut running = Running {
            child,
            out: &job.out,
            reaped: false,
            sent: false,
        };
        let mut pipe = running.child.stdin.take().ok_or(io::ErrorKind::BrokenPipe)?;
        let output = running.child.stdout.take().ok_or(io::ErrorKind::BrokenPipe)?;
        writeln!(pipe, "{order}")?;
        running.sent = true;
        place.attach(pipe);
        let mut last = None;
        let mut heard = Ok(());
        for line in io::BufReader::new(output).lines() {
            match line.map(|l| serde_json::from_str::<Said>(&l)) {
                Ok(Ok(Said::Progress(p))) => progress(p),
                Ok(Ok(said)) => last = Some(said),
                Ok(Err(e)) => rustysteel_common::log!("export: {e}"),
                Err(e) => {
                    heard = Err(e);
                    break;
                }
            }
        }
        let stopped = place.close();
        // One that cannot be heard any more is not waited for, but ended.
        if heard.is_ok() {
            heard = running.wait();
        }
        drop(running);
        let said = match last {
            Some(Said::Done(d)) => Some(Ok(d)),
            Some(Said::Failed(e)) => Some(Err(io::Error::other(e))),
            _ => {
                // It fell over, so nobody cleaned up.
                let _ = fs::remove_file(export::unfinished(&job.out));
                heard.err().map(Err)
            }
        };
        verdict(said, stopped)
    }
}

/// Stands for a job, whatever its file is called
fn mark(job: &Job) -> io::Result<String> {
    let mut h = std::hash::DefaultHasher::new();
    let job = Job {
        out: PathBuf::new(),
        ..job.clone()
    };
    serde_json::to_string(&job)?.hash(&mut h);
    Ok(format!("{:016x}", h.finish()))
}

/// A file to give away that the same job made before, when it is still there
pub fn prepared(dir: &Path, job: &Job) -> io::Result<Option<Done>> {
    let [part] = job.parts.as_slice() else { return Ok(None) };
    let mark = mark(job)?;
    let note = clips::notes(dir).remove(&part.path.display().to_string()).unwrap_or_default();
    let found = note.prepared.into_iter().find(|p| p.job == mark && p.exists());
    Ok(found.map(|p| Done {
        path: p.path,
        bytes: p.bytes,
        seconds: p.seconds,
        ..Done::default()
    }))
}

/// Remembers a file that was made to give away.
pub fn remember(dir: &Path, job: &Job, done: &Done) -> io::Result<()> {
    let [part] = job.parts.as_slice() else { return Ok(()) };
    let job = mark(job)?;
    clips::edit(dir, &part.path, |note| {
        note.prepared.retain(|p| p.job != job && p.exists());
        note.prepared.push(Prepared {
            job,
            path: done.path.clone(),
            bytes: done.bytes,
            seconds: done.seconds,
        });
    })
}

/// `name.mp4`, or `name 2.mp4` when that is there already
pub fn free_name(folder: &Path, name: &str, ending: &str) -> PathBuf {
    let name: String = name
        .chars()
        .map(|c| if c.is_control() || "<>:\"/\\|?*".contains(c) { ' ' } else { c })
        .take(120)
        .collect();
    let name = name.trim().trim_end_matches('.');
    let name = if name.is_empty() { "Clip" } else { name };
    let mut names = std::iter::once(format!("{name}.{ending}")).chain((2..).map(|n| format!("{name} {n}.{ending}")));
    names
        .find_map(|n| Some(folder.join(n)).filter(|p| !p.exists() && (ending != "mp4" || !export::unfinished(p).exists())))
        .unwrap_or_default()
}

/// Turns the ids of clips and the names of stickers from the page into files.
pub fn resolve(library: &Library, job: &mut Job) -> io::Result<()> {
    for p in &mut job.parts {
        p.path = library.path(&p.path.to_string_lossy())?;
        for s in &mut p.stickers {
            s.path = sticker(&s.path.to_string_lossy())?;
        }
    }
    Ok(())
}

pub fn made(done: Done) -> Made {
    Made {
        id: id(&done.path),
        name: done.path.file_stem().unwrap_or_default().to_string_lossy().into_owned(),
        folder: done.path.parent().unwrap_or(Path::new("")).display().to_string(),
        done,
    }
}

/// Saves a picture of a video. `rows` are red, green, blue and alpha.
pub fn snapshot(folder: &Path, name: &str, size: (u32, u32), rows: &[u8]) -> io::Result<(PathBuf, Vec<u8>)> {
    let png = apart(|| picture::png(size, rows))?;
    fs::create_dir_all(folder)?;
    let path = free_name(folder, name, "png");
    fs::write(&path, &png)?;
    Ok((path, png))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_free_and_fit_for_windows() {
        let dir = std::env::temp_dir().join(format!("rustysteel-names-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        assert_eq!(free_name(&dir, "a: b?", "mp4"), dir.join("a  b.mp4"));
        assert_eq!(free_name(&dir, "...", "mp4"), dir.join("Clip.mp4"));
        fs::write(dir.join("clip.mp4"), "").unwrap();
        fs::write(dir.join("clip 2.mp4"), "").unwrap();
        assert_eq!(free_name(&dir, "clip", "mp4"), dir.join("clip 3.mp4"));
        let a = snapshot(&dir, "x", (1, 1), &[1, 2, 3, 255]).unwrap().0;
        let b = snapshot(&dir, "x", (1, 1), &[1, 2, 3, 255]).unwrap().0;
        assert_eq!((a, b), (dir.join("x.png"), dir.join("x 2.png")));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_prepared_file_is_found_again_for_the_same_job_only() {
        let dir = std::env::temp_dir().join(format!("rustysteel-prepared-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let mut job = Job {
            parts: vec![export::Part {
                path: dir.join("a.mp4"),
                to: 5.5,
                ..Default::default()
            }],
            ..Default::default()
        };
        assert!(prepared(&dir, &job).unwrap().is_none());
        let done = Done {
            path: dir.join("made.mp4"),
            bytes: 4,
            seconds: 5.5,
            ..Default::default()
        };
        fs::write(&done.path, "made").unwrap();
        job.out = done.path.clone();
        remember(&dir, &job, &done).unwrap();
        job.out = PathBuf::new();
        assert_eq!(prepared(&dir, &job).unwrap(), Some(done.clone()));
        let smaller = Job { max_bytes: 9, ..job.clone() };
        assert!(prepared(&dir, &smaller).unwrap().is_none());
        // Another file has taken its place.
        fs::write(&done.path, "other").unwrap();
        assert!(prepared(&dir, &job).unwrap().is_none());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn one_picture_can_be_added_many_times_at_once() {
        let dir = std::env::temp_dir().join(format!("rustysteel-stickers-{}", std::process::id()));
        let png = apart(|| picture::png((2, 1), &[1, 2, 3, 255, 4, 5, 6, 255])).unwrap();
        let names: Vec<_> = std::thread::scope(|s| {
            let all: Vec<_> = (0..12).map(|_| s.spawn(|| keep(&dir, "PNG", &png))).collect();
            all.into_iter().map(|t| t.join().unwrap().unwrap()).collect()
        });
        assert!(names.iter().all(|n| *n == names[0]));
        assert!(keep(&dir, "png", b"no picture").is_err());
        let left: Vec<_> = fs::read_dir(&dir).unwrap().map(|f| f.unwrap().file_name()).collect();
        assert_eq!(left, [names[0].as_str()], "nothing else stays");
        assert_eq!(fs::read(dir.join(&names[0])).unwrap(), png);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn stickers_go_only_when_the_notes_are_complete() {
        let dir = std::env::temp_dir().join(format!("rustysteel-tidy-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let pictures = dir.join("stickers");
        fs::create_dir_all(&pictures).unwrap();
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(2 * 86_400);
        for name in ["aa.png", "bb.png", "young.png"] {
            fs::write(pictures.join(name), "x").unwrap();
            if name != "young.png" {
                let f = fs::File::options().write(true).open(pictures.join(name)).unwrap();
                f.set_modified(old).unwrap();
            }
        }
        // Only says what would go.
        let unused = || {
            let mut all = vec![];
            tidy_with(&dir, |p| all.push(p.file_name().unwrap().to_owned())).map(|()| all)
        };
        let note = || {
            clips::edit(&dir, Path::new("a.mp4"), |n| {
                n.edit = serde_json::json!({ "stickers": [{ "path": "aa.png" }] });
            })
            .unwrap();
        };
        assert!(unused().is_err(), "there are no notes");
        note();
        assert_eq!(unused().unwrap(), ["bb.png"]);
        for other in ["clips.broken-1.json", "clips.part"] {
            fs::write(dir.join(other), "{ half").unwrap();
            assert!(unused().is_err(), "{other}");
            fs::remove_file(dir.join(other)).unwrap();
        }
        assert_eq!(unused().unwrap(), ["bb.png"]);
        fs::write(dir.join("clips.json"), "{ half").unwrap();
        assert!(unused().is_err(), "the notes are broken");
        note();
        assert!(clips::try_notes(&dir).is_ok());
        assert!(unused().is_err(), "the new notes do not know what the broken ones did");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn stickers_cannot_name_other_files() {
        for bad in ["../a.png", "a/b.png", "a.exe", ".png", "a.png.exe", "C:\\a.png"] {
            assert!(sticker(bad).is_err(), "{bad}");
        }
        assert!(sticker("0123abc.gif").is_ok());
    }
}
