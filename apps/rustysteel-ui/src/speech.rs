//! Subtitles: what is said in a clip, written down by whisper.cpp in a process of its own (`tools/speech`). It all happens on this PC, and only
//! the model has to be downloaded once.
use rustysteel_common::log;
use rustysteel_media::{mp4::Mp4, sound};
use serde::Serialize;
use std::{
    fs::{self, File},
    io::{self, BufRead, Read, Write},
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering::Relaxed},
        Mutex, MutexGuard,
    },
};
use windows::{
    core::{w, Owned, HSTRING, PCWSTR},
    Win32::{
        Networking::WinHttp::*,
        Security::Cryptography::*,
        System::Threading::{BELOW_NORMAL_PRIORITY_CLASS, CREATE_NO_WINDOW},
    },
};

/// What a model is, so that a broken or changed file is never used
struct Model {
    name: &'static str,
    host: &'static str,
    path: &'static str,
    bytes: u64,
    sha256: &'static str,
}

/// PhoWhisper of VinAI, which has learnt far more Vietnamese. The usual model makes up whole sentences for a loud game in that language.
const VIETNAMESE: Model = Model {
    name: "ggml-PhoWhisper-medium.bin",
    host: "huggingface.co",
    path: "/dongxiat/ggml-PhoWhisper-medium/resolve/main/ggml-PhoWhisper-medium.bin",
    bytes: 1_533_763_076,
    sha256: "24433822f81ab63826f35b4f6b6202c3724b0b43473700125c54029339ffee63",
};
const ENGLISH: Model = Model {
    name: "ggml-large-v3-turbo-q5_0.bin",
    host: "huggingface.co",
    path: "/ggerganov/whisper.cpp/resolve/main/ggml-large-v3-turbo-q5_0.bin",
    bytes: 574_041_195,
    sha256: "394221709cd5ad1f40c46e6031ca61bce88931e6e088c188294c6d5a55ffa7e2",
};

/// The model for a language, and what whisper calls that
fn model(language: &str) -> (&'static Model, &'static str) {
    if language == "en" {
        (&ENGLISH, "en")
    } else {
        (&VIETNAMESE, "vi")
    }
}

/// Finds the parts with a voice. Without it, whisper makes up words for silence.
const VOICES: &[u8] = include_bytes!("../../../assets/voice/silero-vad.bin");
/// A track that is never louder than this has nobody on it.
const SILENT: f32 = 0.004;
/// How sure the model has to be of a line. Below that it is noise that sounded like a voice.
const SURE: f32 = 0.45;

#[derive(Debug, Serialize)]
pub struct Ready {
    ready: bool,
    folder: String,
    bytes: u64,
}

#[derive(Debug, Serialize, PartialEq)]
pub struct Line {
    pub track: usize,
    pub from: f64,
    pub to: f64,
    pub text: String,
}

/// The one thing that runs: a download or the recognition
#[derive(Default)]
pub struct Speech {
    busy: Mutex<()>,
    child: Mutex<Option<Child>>,
    stop: AtomicBool,
}

fn stopped() -> io::Error {
    io::Error::other("stopped")
}

/// Beside the clips, because it is large and the user has chosen a drive for such files.
fn home(clips: &Path) -> PathBuf {
    clips.join("Subtitles")
}

pub fn ready(clips: &Path, language: &str) -> Ready {
    let model = model(language).0;
    let folder = home(clips);
    Ready {
        ready: fs::metadata(folder.join(model.name)).is_ok_and(|m| m.len() == model.bytes),
        folder: folder.display().to_string(),
        bytes: model.bytes,
    }
}

impl Speech {
    fn begin(&self) -> io::Result<MutexGuard<'_, ()>> {
        let turn = self.busy.try_lock().map_err(|_| io::Error::other("subtitles are being made already"))?;
        self.stop.store(false, Relaxed);
        Ok(turn)
    }

    fn child(&self) -> MutexGuard<'_, Option<Child>> {
        self.child.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn stop(&self) {
        self.stop.store(true, Relaxed);
        if let Some(c) = &mut *self.child() {
            let _ = c.kill();
        }
    }

    /// Gets the model. What was downloaded before it was stopped is used again.
    pub fn fetch(&self, clips: &Path, language: &str, progress: impl Fn(f64)) -> io::Result<()> {
        let model = model(language).0;
        let _turn = self.begin()?;
        let folder = home(clips);
        fs::create_dir_all(&folder)?;
        let part = folder.join(format!("{}.part", model.name));
        let have = fs::metadata(&part).map_or(0, |m| m.len());
        if have != model.bytes {
            let have = if have > model.bytes { 0 } else { have };
            download(model, &part, have, |n| {
                progress(n as f64 / model.bytes as f64);
                !self.stop.load(Relaxed)
            })?;
        }
        if sha256(&part)? != model.sha256 {
            let _ = fs::remove_file(&part);
            return Err(io::Error::other("the file came out damaged. Try again"));
        }
        fs::rename(&part, folder.join(model.name))
    }

    /// What is said on some sound tracks of a clip, in the order of time. `language` is `vi` or `en`.
    pub fn write_down(&self, clips: &Path, clip: &Path, tracks: &[usize], language: &str, progress: impl Fn(f64)) -> io::Result<Vec<Line>> {
        let _turn = self.begin()?;
        let dir = std::env::temp_dir().join(format!("rustysteel-speech-{}", std::process::id()));
        fs::create_dir_all(&dir)?;
        let done = self.recognise(&home(clips), clip, tracks, language, &dir, progress);
        let _ = fs::remove_dir_all(&dir);
        done
    }

    fn recognise(&self, models: &Path, clip: &Path, tracks: &[usize], language: &str, dir: &Path, progress: impl Fn(f64)) -> io::Result<Vec<Line>> {
        let clip = Mp4::open(clip)?;
        let mut heard = vec![];
        for (i, track) in clip.sounds().enumerate().filter(|(i, _)| tracks.contains(i)) {
            let sound = crate::editor::apart(|| sound::speech(&clip, track))?;
            if sound.iter().any(|v| v.abs() > SILENT) {
                fs::write(dir.join(format!("{i}.wav")), wav(&sound))?;
                heard.push(i);
            }
            if self.stop.load(Relaxed) {
                return Err(stopped());
            }
        }
        if heard.is_empty() {
            return Ok(vec![]);
        }
        fs::write(dir.join("voices.bin"), VOICES)?;
        let (model, language) = model(language);
        let model = models.join(model.name);
        let run = |graphics: bool| self.run(&model, dir, &heard, language, graphics, &progress);
        // An old driver may not know what is needed. The processor always does, but takes longer.
        let mut lines = run(true).or_else(|e| {
            if self.stop.load(Relaxed) {
                return Err(e);
            }
            log!("subtitles without the graphics card: {e}");
            run(false)
        })?;
        tidy(&mut lines);
        lines.sort_by(|a, b| a.from.total_cmp(&b.from));
        Ok(lines)
    }

    fn run(&self, model: &Path, dir: &Path, tracks: &[usize], language: &str, graphics: bool, progress: impl Fn(f64)) -> io::Result<Vec<Line>> {
        let mut c = Command::new(std::env::current_exe()?.with_file_name("rustysteel-speech.exe"));
        c.current_dir(dir).arg(model).arg("voices.bin");
        c.args([language, if graphics { "gpu" } else { "cpu" }]);
        c.args(tracks.iter().map(|i| format!("{i}.wav")));
        c.creation_flags(BELOW_NORMAL_PRIORITY_CLASS.0 | CREATE_NO_WINDOW.0);
        let mut child = c
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(File::create(dir.join("errors.txt"))?)
            .spawn()?;
        let said = child.stdout.take();
        *self.child() = Some(child);
        if self.stop.load(Relaxed) {
            self.stop(); // asked for before there was a process
        }
        let mut lines = vec![];
        for line in said.into_iter().flat_map(|s| io::BufReader::new(s).split(b'\n')) {
            match hear(&String::from_utf8_lossy(&line?), tracks) {
                Some(Heard::Part(p)) => progress(p),
                Some(Heard::Line(l)) => lines.push(l),
                None => {}
            }
        }
        let child = self.child().take();
        let done = child.map_or(Err(stopped()), |mut c| c.wait())?;
        if self.stop.load(Relaxed) {
            Err(stopped())
        } else if done.success() {
            Ok(lines)
        } else {
            let why = fs::read(dir.join("errors.txt")).unwrap_or_default();
            let why = String::from_utf8_lossy(&why)
                .lines()
                .last()
                .unwrap_or("no reason given")
                .trim()
                .to_owned();
            Err(io::Error::other(format!("the voices could not be read ({done}): {why}")))
        }
    }
}

/// One channel of 16 bit
fn wav(sound: &[f32]) -> Vec<u8> {
    let (bytes, rate) = (sound.len() as u32 * 2, sound::SPEECH);
    let mut b = Vec::with_capacity(bytes as usize + 44);
    b.extend(b"RIFF");
    b.extend((bytes + 36).to_le_bytes());
    b.extend(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
    b.extend(rate.to_le_bytes());
    b.extend((rate * 2).to_le_bytes());
    b.extend(b"\x02\0\x10\0data");
    b.extend(bytes.to_le_bytes());
    b.extend(sound.iter().flat_map(|v| ((v.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes()));
    b
}

enum Heard {
    Part(f64),
    Line(Line),
}

/// One line of the output of the process. Nothing for one that is not worth a subtitle.
fn hear(line: &str, tracks: &[usize]) -> Option<Heard> {
    let mut f = line.trim_end().splitn(6, '\t');
    match f.next()? {
        "P" => f.next()?.parse().ok().map(Heard::Part),
        "L" => {
            let track = *tracks.get(f.next()?.parse::<usize>().ok()?)?;
            let mut time = || Some(f.next()?.parse::<f64>().ok()? / 1e3);
            let (from, to) = (time()?, time()?);
            let sure: f32 = f.next()?.parse().ok()?;
            let text = f.next()?.split_whitespace().collect::<Vec<_>>().join(" ");
            let line = Line { track, from, to, text };
            (sure >= SURE && spoken(&line.text)).then_some(Heard::Line(line))
        }
        _ => None,
    }
}

/// Capitals and no full stops, as subtitles are written. The lines are in the order in which they were read, and one that goes on where
/// the one before has ended belongs to the same sentence.
fn tidy(lines: &mut [Line]) {
    let mut before: Option<(usize, f64, bool)> = None;
    for l in lines {
        let ended = l.text.ends_with(['.', '?', '!']);
        if before.is_none_or(|(track, to, ended)| ended || track != l.track || to != l.from) {
            let mut rest = l.text.chars();
            l.text = rest.next().map_or(String::new(), |c| c.to_uppercase().chain(rest).collect());
        }
        if l.text.ends_with('.') && !l.text.ends_with("..") {
            l.text.pop();
        }
        before = Some((l.track, l.to, ended));
    }
}

/// False for notes such as [Music], and for what whisper has learnt from the ends of videos and makes up when it hears nothing.
fn spoken(text: &str) -> bool {
    const MADE_UP: [&str; 8] = [
        "ghiền mì gõ",
        "subscribe cho kênh",
        "đăng ký kênh",
        "cảm ơn các bạn đã theo dõi",
        "hẹn gặp lại các bạn",
        "video hấp dẫn",
        "thanks for watching",
        "subtitles by",
    ];
    let low = text.to_lowercase();
    let note = |a, b| low.starts_with(a) && low.ends_with(b);
    low.chars().any(char::is_alphanumeric) && !note('[', ']') && !note('(', ')') && !MADE_UP.iter().any(|m| low.contains(m))
}

fn sha256(path: &Path) -> io::Result<String> {
    let mut f = File::open(path)?;
    let mut block = vec![0; 1 << 20];
    // SAFETY: the handle is closed by its owner, and the slices live through the calls.
    unsafe {
        let mut h = Owned::new(BCRYPT_HASH_HANDLE::default());
        BCryptCreateHash(BCRYPT_SHA256_ALG_HANDLE, &mut *h, None, None, 0).ok()?;
        loop {
            let n = f.read(&mut block)?;
            if n == 0 {
                break;
            }
            BCryptHashData(*h, &block[..n], 0).ok()?;
        }
        let mut sum = [0u8; 32];
        BCryptFinishHash(*h, &mut sum, 0).ok()?;
        Ok(sum.iter().map(|b| format!("{b:02x}")).collect())
    }
}

/// A handle of WinHTTP that closes itself
struct Web(*mut std::ffi::c_void);

impl Web {
    fn new(h: *mut std::ffi::c_void) -> io::Result<Self> {
        if h.is_null() {
            Err(web_error(windows::core::Error::from_thread()))
        } else {
            Ok(Self(h))
        }
    }
}

impl Drop for Web {
    fn drop(&mut self) {
        // SAFETY: owned by this value.
        unsafe {
            let _ = WinHttpCloseHandle(self.0);
        }
    }
}

fn web_error(e: windows::core::Error) -> io::Error {
    let code = e.code().0 as u32 & 0xffff;
    io::Error::other(match code {
        c if c == ERROR_WINHTTP_NAME_NOT_RESOLVED => {
            "The server of Hugging Face was not found. Check the internet connection, or whether a filter against advertisements blocks hf.co.".into()
        }
        c if c == ERROR_WINHTTP_TIMEOUT || c == ERROR_WINHTTP_CANNOT_CONNECT || c == ERROR_WINHTTP_CONNECTION_ERROR => {
            "The connection was lost. Try again, and it goes on where it stopped.".into()
        }
        _ => format!("The download failed: {e}"),
    })
}

/// Downloads into `to`, from the byte `have` on. `go` hears how much is there, and stops it with false.
fn download(m: &Model, to: &Path, have: u64, go: impl Fn(u64) -> bool) -> io::Result<()> {
    // SAFETY: the handles are closed by their owners in the right order, and all buffers live through the calls.
    unsafe {
        let session = Web::new(WinHttpOpen(
            w!("RustySteelGG"),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        ))?;
        let server = Web::new(WinHttpConnect(session.0, &HSTRING::from(m.host), INTERNET_DEFAULT_HTTPS_PORT, 0))?;
        let ask = Web::new(WinHttpOpenRequest(
            server.0,
            w!("GET"),
            &HSTRING::from(m.path),
            PCWSTR::null(),
            PCWSTR::null(),
            std::ptr::null(),
            WINHTTP_FLAG_SECURE,
        ))?;
        let range: Vec<u16> = format!("Range: bytes={have}-").encode_utf16().collect();
        WinHttpSendRequest(ask.0, Some(&range), None, 0, 0, 0).map_err(web_error)?;
        WinHttpReceiveResponse(ask.0, std::ptr::null_mut()).map_err(web_error)?;
        let (mut status, mut size) = (0u32, 4u32);
        let what = WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER;
        WinHttpQueryHeaders(
            ask.0,
            what,
            PCWSTR::null(),
            Some((&raw mut status).cast()),
            &mut size,
            std::ptr::null_mut(),
        )
        .map_err(web_error)?;
        let mut file = match status {
            206 => fs::OpenOptions::new().append(true).create(true).open(to)?,
            // It does not know how to go on, so from the start.
            200 => File::create(to)?,
            _ => {
                return Err(io::Error::other(format!(
                    "The server of Hugging Face answered with {status}. Try again later."
                )))
            }
        };
        let mut have = if status == 206 { have } else { 0 };
        let mut block = vec![0u8; 1 << 18];
        while have < m.bytes {
            if !go(have) {
                return Err(stopped());
            }
            let mut n = 0;
            WinHttpReadData(ask.0, block.as_mut_ptr().cast(), block.len() as u32, &mut n).map_err(web_error)?;
            if n == 0 {
                return Err(io::Error::other("The connection was lost. Try again, and it goes on where it stopped."));
            }
            file.write_all(&block[..n as usize])?;
            have += n as u64;
        }
        file.sync_all()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_said_and_what_is_made_up() {
        for good in ["Ngon!", "ê nó ở A kìa", "one left, one left", "(cười) vãi"] {
            assert!(spoken(good), "{good}");
        }
        for bad in [
            "",
            "...",
            "[Music]",
            "(tiếng súng)",
            "Hãy subscribe cho kênh Ghiền Mì Gõ Để không bỏ lỡ",
            "Thanks for watching!",
        ] {
            assert!(!spoken(bad), "{bad}");
        }
    }

    #[test]
    fn lines_have_their_times() {
        let Some(Heard::Line(l)) = hear("L\t1\t1230\t2500\t0.9\t  nó   ở A \r", &[0, 2]) else {
            panic!()
        };
        let wanted = Line {
            track: 2,
            from: 1.23,
            to: 2.5,
            text: "nó ở A".into(),
        };
        assert_eq!(l, wanted);
        assert!(matches!(hear("P\t0.5", &[]), Some(Heard::Part(p)) if p == 0.5));
        // Not sure enough, a note, a track that nobody asked for, and nonsense
        for bad in [
            "L\t0\t1\t2\t0.2\tx",
            "L\t0\t1\t2\t0.9\t[Nhạc]",
            "L\t9\t1\t2\t0.9\tx",
            "L\t0",
            "",
            "ggml: hello",
        ] {
            assert!(hear(bad, &[0, 2]).is_none(), "{bad}");
        }
    }

    #[test]
    fn lines_look_like_subtitles() {
        let line = |track, from, to, text: &str| Line {
            track,
            from,
            to,
            text: text.into(),
        };
        let mut all = [
            line(0, 0.0, 1.0, "đi ăn"),
            line(0, 1.0, 2.0, "không mày."),
            line(0, 2.0, 3.0, "ừ"),
            line(1, 3.0, 4.0, "gì..."),
            line(1, 9.0, 9.5, "?"),
        ];
        tidy(&mut all);
        assert_eq!(all.map(|l| l.text), ["Đi ăn", "không mày", "Ừ", "Gì...", "?"]);
    }

    #[test]
    fn a_file_is_known_by_its_sum() {
        let path = std::env::temp_dir().join(format!("rustysteel-sum-{}", std::process::id()));
        fs::write(&path, "abc").unwrap();
        assert_eq!(sha256(&path).unwrap(), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        fs::remove_file(path).unwrap();
    }

    /// Two parts of a small file of the same place, joined. `cargo test -p rustysteel-ui downloads -- --ignored`
    #[test]
    #[ignore = "needs the internet"]
    fn downloads_go_on_where_they_stopped() {
        let small = Model {
            name: "",
            host: "raw.githubusercontent.com",
            path: "/ggml-org/whisper.cpp/v1.9.6/LICENSE",
            bytes: 1078,
            sha256: "",
        };
        let path = std::env::temp_dir().join(format!("rustysteel-load-{}", std::process::id()));
        download(&small, &path, 0, |_| true).unwrap();
        let whole = fs::read(&path).unwrap();
        fs::write(&path, &whole[..500]).unwrap();
        download(&small, &path, 500, |_| true).unwrap();
        assert_eq!(fs::read(&path).unwrap(), whole);
        let none = Model {
            host: "nobody.invalid",
            ..small
        };
        assert!(download(&none, &path, 0, |_| true).unwrap_err().to_string().contains("not found"));
        fs::remove_file(path).unwrap();
    }
}
