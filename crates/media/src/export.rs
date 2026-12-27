//! Makes new files out of clips. The clips themselves are only read.
//!
//! One clip that is only cut is copied: the packets stay as they are, and just the pictures between the cut and the next key
//! frame are encoded anew. Everything else goes through the card once: decode, scale, paint, encode.
use crate::{
    av1::{self, Sequence},
    gpu::{self, Decoder, Encoder, Encoding, Path as Way, Rate, Scaler, Size, Surface},
    h264::{self, Sets},
    live, mf,
    mp4::{self, Kind, Mp4, NewTrack, Track, Writer, SECOND},
    paint::{Painter, Seen, Sticker},
    sound::{self, aac_entry, Aac, Frame, Music, Tape, BLOCK, RATE, RUN_IN},
};
use rustysteel_dsp::loudness::{Gain, Listener};
use serde::{Deserialize, Serialize};
use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering::Relaxed},
        Arc,
    },
};
use windows::Win32::{
    Foundation::RECT,
    Graphics::Direct3D11::{ID3D11Device, ID3D11Texture2D},
    Media::MediaFoundation::IMFDXGIDeviceManager,
};

/// Two times closer than this are the same, 100 ns units. Less than half a frame at 240 per second.
const NEAR: i64 = 15_000;
/// Clock of the pictures that are encoded here
const TICKS: i64 = 90_000;
const MIX_KBPS: u32 = 192;
/// Pictures that AMD's encoder is given in turn
const SURFACES: usize = 8;

/// A clip with everything the editor changed on it
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Part {
    pub path: PathBuf,
    /// Seconds in the clip. `to` 0 means its end.
    pub from: f64,
    pub to: f64,
    /// Loudness of each sound track, 1 when it is missing
    pub gains: Vec<f32>,
    /// Where a tall picture is cut out of a wide one, from 0, left, to 1, right
    pub crop: Option<f32>,
    pub stickers: Vec<Sticker>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Join {
    #[default]
    Cut,
    /// One clip turns into the next
    Blend,
    /// Through black
    Fade,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Format {
    /// H.264, which everything plays
    #[default]
    Everywhere,
    /// AV1, which looks as good with about half the bits. Cards that cannot make it get the other one.
    Sharper,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Job {
    pub parts: Vec<Part>,
    pub out: PathBuf,
    /// Shorter side of the picture, 0 for that of the first clip
    pub height: u32,
    /// Frames per second, 0 for those of the first clip
    pub fps: u32,
    /// 9:16 instead of the shape of the first clip
    pub tall: bool,
    pub join: Join,
    pub music: Option<PathBuf>,
    pub music_gain: f32,
    /// Largest size of the file, 0 for none
    pub max_bytes: u64,
    /// Keep the sound tracks apart. Only for a single clip.
    pub separate: bool,
    /// Only for pictures that have to be encoded
    pub format: Format,
    /// Make the sound as loud as that of other videos. Not for tracks that stay apart.
    pub even: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Done {
    pub path: PathBuf,
    pub bytes: u64,
    pub seconds: f64,
    pub size: Size,
    /// Pictures that had to be encoded, and how many there are
    pub encoded: u32,
    pub frames: u32,
}

/// Hears how far the work is, from 0 to 1.
pub struct Watch<'a> {
    pub progress: &'a mut dyn FnMut(f64),
    pub stop: &'a AtomicBool,
}

impl Watch<'_> {
    fn at(&mut self, done: f64) -> io::Result<()> {
        if self.stop.load(Relaxed) {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "stopped"));
        }
        (self.progress)(done);
        Ok(())
    }
}

/// While a file is written it has this name, which the library does not show.
pub fn unfinished(out: &Path) -> PathBuf {
    out.with_extension("part.mp4")
}

/// `crate::start` must have been called on this thread. A file that is not finished never has the final name.
pub fn run(job: &Job, watch: &mut Watch) -> io::Result<Done> {
    let part = unfinished(&job.out);
    if let Some(dir) = job.out.parent() {
        fs::create_dir_all(dir)?;
    }
    let r = make(job, &part, watch).and_then(|d| {
        if job.out.exists() {
            return Err(io::Error::new(io::ErrorKind::AlreadyExists, "there is a file with this name already"));
        }
        fs::rename(&part, &job.out)?;
        let path = job.out.clone();
        Ok(Done { path, ..d })
    });
    if r.is_err() {
        let _ = fs::remove_file(&part);
    }
    r
}

/// What the process that exports says, one line of JSON each
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Said {
    Progress(f64),
    Done(Done),
    Failed(String),
}

/// Exports in this process, which does nothing else: the job comes as the first line, and the work stops when the input
/// ends. So nothing goes on when the window is gone, and a driver that falls over does not take the window with it.
pub fn serve(input: impl io::Read + Send + 'static, out: impl io::Write) {
    let out = std::cell::RefCell::new(out);
    let say = |s: Said| {
        let mut out = out.borrow_mut();
        let _ = writeln!(out, "{}", serde_json::to_string(&s).unwrap_or_default()).and_then(|()| out.flush());
    };
    let stop = Arc::new(AtomicBool::new(false));
    let work = || -> io::Result<Done> {
        let mut input = io::BufReader::new(input);
        let mut line = String::new();
        io::BufRead::read_line(&mut input, &mut line)?;
        let job: Job = serde_json::from_str(&line)?;
        let ended = stop.clone();
        std::thread::Builder::new().name("export stop".into()).spawn(move || {
            let _ = io::copy(&mut input, &mut io::sink());
            ended.store(true, Relaxed);
        })?;
        crate::start()?;
        let mut last = std::time::Instant::now();
        run(
            &job,
            &mut Watch {
                progress: &mut |d| {
                    if last.elapsed().as_millis() >= 100 {
                        last = std::time::Instant::now();
                        say(Said::Progress(d));
                    }
                },
                stop: &stop,
            },
        )
    };
    say(match work() {
        Ok(d) => Said::Done(d),
        Err(e) => Said::Failed(e.to_string()),
    });
}

/// A part of a clip in the finished video. Times in 100 ns units.
struct Piece {
    part: Part,
    clip: Arc<Mp4>,
    /// Where it starts in the clip and in the video, and how long it is
    from: i64,
    start: i64,
    length: i64,
}

impl Piece {
    fn end(&self) -> i64 {
        self.start + self.length
    }

    fn gain(&self, track: usize) -> f32 {
        self.part.gains.get(track).copied().unwrap_or(1.0).clamp(0.0, 4.0)
    }
}

/// The picture that is shown at `from`, and the first one that is not shown any more
fn cut(track: &Track, from: i64, to: i64) -> (usize, usize) {
    let a = track.packets.partition_point(|p| track.shown(p) <= from + NEAR).max(1) - 1;
    let b = track.packets.partition_point(|p| track.shown(p) < to - NEAR);
    (a, b.clamp(a + 1, track.packets.len()))
}

fn time(seconds: f64) -> i64 {
    (seconds.clamp(0.0, 1e6) * SECOND as f64).round() as i64
}

fn piece(p: &Part) -> io::Result<Piece> {
    let clip = Mp4::open(&p.path)?;
    let picture = clip.picture()?;
    let from = time(p.from);
    let to = if p.to > 0.0 { time(p.to) } else { i64::MAX / 4 };
    // The cuts lie between pictures of the clip.
    let (from, end) = if picture.reordered() {
        (from, picture.length().min(to))
    } else {
        let (a, b) = cut(picture, from, to);
        let end = picture.packets.get(b).map_or(picture.length(), |p| picture.shown(p));
        (picture.shown(&picture.packets[a]), end)
    };
    if end <= from {
        return Err(io::Error::other("nothing is left of a clip"));
    }
    Ok(Piece {
        part: p.clone(),
        clip: Arc::new(clip),
        from,
        start: 0,
        length: end - from,
    })
}

fn make(job: &Job, out: &Path, watch: &mut Watch) -> io::Result<Done> {
    let mut pieces = job.parts.iter().map(piece).collect::<io::Result<Vec<_>>>()?;
    let [first, ..] = pieces.as_slice() else {
        return Err(io::Error::other("no clips"));
    };
    let untouched = pieces.len() == 1 && first.part.stickers.is_empty() && job.music.is_none() && !job.tall;
    join(&mut pieces, job.join);
    let first = &pieces[0];
    let even = if job.even && !job.separate { loudness(job, &pieces)? } else { None };
    if untouched && job.height == 0 && job.fps == 0 {
        // Pictures in front of the first key frame can take more room than they did, so the size is looked at again.
        if let Some(done) = copy(job, first, &even, out, watch)?.filter(|d| job.max_bytes == 0 || d.bytes <= job.max_bytes) {
            return Ok(done);
        }
    }
    let seconds = pieces.last().map_or(0, Piece::end) as f64 / SECOND as f64;

    if job.format == Format::Sharper {
        match create(job, &pieces, gpu::Codec::Av1, seconds, &even, out, watch) {
            Err(e) if e.kind() != io::ErrorKind::Interrupted => {} // most likely there is no such encoder
            done => return done,
        }
    }
    create(job, &pieces, gpu::Codec::H264, seconds, &even, out, watch)
}

/// The gain that makes the sound of the whole video as loud as that of others
fn loudness(job: &Job, pieces: &[Piece]) -> io::Result<Option<Gain>> {
    let mut mixer = mixer(job, pieces)?;
    let mut heard = Listener::default();
    let mut mix = vec![[0.0; 2]; BLOCK * 8];
    let mut at = 0;
    while at < mixer.length {
        let n = (mixer.length - at).min(mix.len() as i64) as usize;
        mixer.fill(at, &mut mix[..n])?;
        heard.add(&mix[..n]);
        at += n as i64;
    }
    Ok(heard.even())
}

/// Encodes the whole video, and again until it has the wanted size.
fn create(job: &Job, pieces: &[Piece], codec: gpu::Codec, seconds: f64, even: &Option<Gain>, out: &Path, watch: &mut Watch) -> io::Result<Done> {
    let mut plan = Plan::new(job, pieces, codec, seconds)?;
    if job.max_bytes == 0 {
        return encode(job, pieces, &plan, even, out, &mut |d| watch.at(d));
    }
    let (first, most) = (plan.kbps, plan.most);
    fit(job.max_bytes, first, most, out, |kbps, base| {
        plan.kbps = kbps;
        encode(job, pieces, &plan, even, out, &mut |d| watch.at(base + d * (1.0 - base) * 0.9))
    })
}

/// Writes `out` until it is not larger than `room`. The encoder decides itself where the bits go, so the size is only known at the
/// end. Then it is done once more. `write` gets the bitrate and how far the work is.
fn fit(room: u64, mut kbps: u32, most: u32, out: &Path, mut write: impl FnMut(u32, f64) -> io::Result<Done>) -> io::Result<Done> {
    /// The first try, when it was small enough but could be better. It is only left to be used.
    struct Kept(PathBuf);
    impl Drop for Kept {
        fn drop(&mut self) {
            let _ = fs::remove_file(&self.0);
        }
    }
    let mut kept = None;
    let mut tries = 0;
    loop {
        let d = write(kbps, 1.0 - 0.5f64.powi(tries))?;
        let share = d.bytes as f64 / room as f64;
        let small = share < 0.85 && tries == 0 && kbps < most;
        if share <= 1.0 && !small {
            return Ok(d);
        }
        if small {
            let aside = Kept(out.with_extension("small.part.mp4"));
            fs::rename(out, &aside.0)?;
            kept = Some((aside, d));
        }
        tries += 1;
        if tries > 4 {
            let (file, d) = kept.ok_or_else(|| io::Error::other("the video does not get small enough. Make it shorter."))?;
            fs::remove_file(out)?;
            fs::rename(&file.0, out)?;
            return Ok(d);
        }
        kbps = ((kbps as f64 * (0.95 / share).min(1.6)) as u32).min(most).max(100);
    }
}

/// Puts the pieces one after the other. Clips that blend lie over each other for a moment.
fn join(pieces: &mut [Piece], how: Join) {
    let shortest = pieces.iter().map(|p| p.length).min().unwrap_or(0);
    let over = if how == Join::Blend { (SECOND / 2).min(shortest / 3) } else { 0 };
    let mut at = 0;
    for p in pieces {
        p.start = at;
        at = p.end() - over;
    }
}

/// Strength of a piece in the picture at a time of the video at which it is seen
fn strength(pieces: &[Piece], i: usize, at: i64, how: Join) -> f32 {
    let p = &pieces[i];
    match how {
        Join::Cut => 1.0,
        // The one below stays full, or the picture would get darker in between.
        Join::Blend if i == 0 || pieces[i - 1].end() <= at => 1.0,
        Join::Blend => (at - p.start) as f32 / (pieces[i - 1].end() - p.start).max(1) as f32,
        Join::Fade => {
            let long = (SECOND * 3 / 10).min(p.length / 3).max(1) as f32;
            let up = if i == 0 { 1.0 } else { (at - p.start) as f32 / long };
            let down = if i + 1 == pieces.len() { 1.0 } else { (p.end() - at) as f32 / long };
            up.min(down).min(1.0)
        }
    }
}

/// How the video is encoded
#[derive(Debug, Clone, PartialEq)]
struct Plan {
    codec: gpu::Codec,
    size: Size,
    fps: (u32, u32),
    kbps: u32,
    /// More than this is not visible.
    most: u32,
    sound_kbps: u32,
}

/// Frames per second of a clip as a fraction. Most of its pictures are that long.
pub(crate) fn pace(t: &Track) -> (u32, u32) {
    let mut all: Vec<u32> = t.packets.iter().map(|p| p.duration.max(1)).collect();
    let middle = all.len() / 2;
    let one = *all.select_nth_unstable(middle).1;
    let whole = (t.scale as f64 / one as f64).round().clamp(1.0, 240.0) as u32;
    // Clocks that cannot count such a frame exactly
    if t.scale.abs_diff(whole.saturating_mul(one)) <= whole {
        return (whole, 1);
    }
    let (mut a, mut b) = (t.scale, one);
    while b != 0 {
        (a, b) = (b, a % b);
    }
    (t.scale / a, one / a)
}

/// Bitrate that looks as good as the clip, from the pixels per second
fn good(size: Size, fps: (u32, u32)) -> u32 {
    let pixels = size.0 as f64 * size.1 as f64 * fps.0 as f64 / fps.1 as f64;
    (20_000.0 * (pixels / (1920.0 * 1080.0 * 60.0)).powf(0.75)) as u32
}

/// Kilobits per second of the pictures of a clip
fn rate(t: &Track) -> f64 {
    t.packets.iter().map(|p| p.size as u64).sum::<u64>() as f64 * 8e4 / t.length().max(1) as f64
}

/// The nearest size that every card stores in AV1 as it is: AMD's makes 1082 rows of 1080, the last two black. The shape
/// changes by less than anybody sees.
pub fn whole((w, h): Size) -> Size {
    let shape = h as f64 / w as f64;
    let size = |wide: u32| (wide * 64, ((wide * 64) as f64 * shape / 16.0).round().max(1.0) as u32 * 16);
    let off = |(a, b): Size| 4.0 * (b as f64 / a as f64 / shape).ln().abs() + (a as f64 / w as f64).ln().abs();
    let sizes = (w / 64).saturating_sub(3).max(1)..=(w / 64 + 3).min(64);
    sizes
        .map(size)
        .filter(|s| s.1 <= 4096)
        .min_by(|a, b| off(*a).total_cmp(&off(*b)))
        .unwrap_or((w, h))
}

impl Plan {
    fn new(job: &Job, pieces: &[Piece], codec: gpu::Codec, seconds: f64) -> io::Result<Self> {
        let first = pieces[0].clip.picture()?;
        let (w, h) = first.size;
        if w < 16 || h < 16 {
            return Err(io::Error::other("the clip has no size"));
        }
        let shape = |short: u32| -> Size {
            let short = short.clamp(144, 2160) & !1;
            let even = |v: f64| ((v / 2.0).round() as u32 * 2).min(4096);
            let size = if job.tall {
                (short, even(short as f64 * 16.0 / 9.0))
            } else if w >= h {
                (even(w as f64 * short as f64 / h as f64), short)
            } else {
                (short, even(h as f64 * short as f64 / w as f64))
            };
            if codec == gpu::Codec::Av1 {
                whole(size)
            } else {
                size
            }
        };
        let mut fps = if job.fps > 0 { (job.fps.clamp(10, 120), 1) } else { pace(first) };
        let least = if job.tall { 1080 } else { 0 };
        let mut short = if job.height > 0 { job.height } else { w.min(h).max(least) };
        let (mut size, mut kbps, mut sound_kbps) = (shape(short), 0, MIX_KBPS);
        if job.max_bytes > 0 {
            let all = job.max_bytes as f64 * 8.0 / 1000.0 / seconds.max(0.1);
            sound_kbps = match all as u32 {
                0..1200 => 96,
                1200..3000 => 128,
                _ => MIX_KBPS,
            };
            // The index takes about 14 bytes for each packet.
            let index = (fps.0 as f64 / fps.1 as f64 + 47.0) * 14.0 * 8.0 / 1000.0;
            let left = all * 0.96 - sound_kbps as f64 - index;
            if left < 150.0 {
                return Err(io::Error::other("the video is too long for this size. Make it shorter."));
            }
            // Smaller and slower until every pixel gets enough
            let (least, steps) = match codec {
                // Measured with VMAF: less detail in all of the picture looks worse than a few blocks in fast moments.
                gpu::Codec::Av1 => (0.1, [(1300.0, 1080, 60), (800.0, 720, 60), (450.0, 720, 30), (250.0, 480, 30)]),
                _ => (0.5, [(5000.0, 1080, 60), (2800.0, 720, 60), (1800.0, 720, 30), (900.0, 480, 30)]),
            };
            if left < good(size, fps) as f64 * least {
                let step = steps.iter().find(|s| left >= s.0).unwrap_or(&(0.0, 360, 30));
                short = short.min(step.1);
                if fps.0 > fps.1 * step.2 {
                    fps = (step.2, 1);
                }
                size = shape(short);
            }
            kbps = left as u32;
        }
        // Pictures do not get better than they were.
        let source = pieces.iter().filter_map(|p| p.clip.picture().ok()).map(rate).fold(0.0, f64::max);
        let most = (good(size, fps) as f64).max(source.min(80_000.0) * 1.1 * size.1 as f64 / h.max(size.1) as f64) as u32;
        Ok(Self {
            codec,
            size,
            fps,
            kbps: if kbps == 0 { most } else { kbps.min(most) },
            most,
            sound_kbps,
        })
    }
}

/// Sound of the whole video, mixed as it is asked for
struct Mixer {
    pieces: Vec<PieceSound>,
    music: Option<(Music, f32)>,
    /// Frames
    length: i64,
}

struct PieceSound {
    clip: Arc<Mp4>,
    tapes: Vec<(Tape, f32)>,
    /// In frames: in the clip, in the video, length, and how long it takes to come and go
    from: i64,
    start: i64,
    length: i64,
    fades: (i64, i64),
}

fn frames(time: i64) -> i64 {
    (time as i128 * RATE as i128 + SECOND as i128 / 2).div_euclid(SECOND as i128) as i64
}

impl Mixer {
    /// `only` leaves out all tracks but one.
    fn new(pieces: &[Piece], how: Join, music: Option<(&Path, f32)>, only: Option<usize>) -> io::Result<Self> {
        let mut all = vec![];
        for (i, p) in pieces.iter().enumerate() {
            let mut tapes = vec![];
            for (n, t) in p.clip.sounds().enumerate() {
                let gain = p.gain(n);
                if gain > 0.0 && only.is_none_or(|o| o == n) && !t.packets.is_empty() {
                    tapes.push((Tape::new(t)?, gain));
                }
            }
            // Sound that starts or stops all at once clicks, so even a cut takes a few milliseconds.
            let least = SECOND / 200;
            let fade = |over: i64| match how {
                Join::Cut => least,
                Join::Blend => over.max(least),
                Join::Fade => (SECOND * 3 / 10).min(p.length / 3).max(least),
            };
            let before = i.checked_sub(1).map_or(0, |b| fade(pieces[b].end() - p.start));
            let after = pieces.get(i + 1).map_or(0, |n| fade(p.end() - n.start));
            all.push(PieceSound {
                clip: p.clip.clone(),
                tapes,
                from: frames(p.from),
                start: frames(p.start),
                length: frames(p.end()) - frames(p.start),
                fades: (frames(before), frames(after)),
            });
        }
        let music = match music {
            Some((path, gain)) => Some((Music::open(path)?, gain)),
            None => None,
        };
        Ok(Self {
            pieces: all,
            music,
            length: pieces.last().map_or(0, |p| frames(p.end())),
        })
    }

    fn fill(&mut self, at: i64, mix: &mut [Frame]) -> io::Result<()> {
        mix.fill([0.0; 2]);
        for p in &mut self.pieces {
            let (a, b) = (at.max(p.start), (at + mix.len() as i64).min(p.start + p.length));
            if a >= b {
                continue;
            }
            let (inside, length, fades) = (a - p.start, p.length, p.fades);
            let fade = |i: usize| {
                let at = inside + i as i64;
                let up = if fades.0 > 0 { at as f32 / fades.0 as f32 } else { 1.0 };
                let down = if fades.1 > 0 { (length - at) as f32 / fades.1 as f32 } else { 1.0 };
                up.min(down).min(1.0)
            };
            let mix = &mut mix[(a - at) as usize..(b - at) as usize];
            for (tape, gain) in &mut p.tapes {
                tape.add(&p.clip, p.from + inside, mix, |i| fade(i) * *gain)?;
            }
        }
        if let Some((music, gain)) = &mut self.music {
            let out = (RATE * 2).min(self.length / 4).max(1) as f32;
            let left = self.length - at;
            music.add(mix, |i| *gain * ((left - i as i64) as f32 / out).clamp(0.0, 1.0))?;
        }
        Ok(())
    }
}

/// A sound track on its way into the file
enum Voice<'a> {
    /// Packets of a clip as they are, from the first number to before the second. The third is where it started.
    Copy(Arc<Mp4>, Track, usize, usize, usize),
    /// The mixer with its gain, the encoder until it has ended, and the frames that are done
    Mix(Box<Mixer>, &'a Option<Gain>, Option<Aac>, i64),
}

impl<'a> Voice<'a> {
    fn copy(clip: &Arc<Mp4>, track: &Track, from: i64, length: i64) -> (Self, NewTrack) {
        let (from, length) = (frames(from) + track.start, frames(length));
        // One packet more in front, because each one also needs the one before.
        let a = (from.max(0) as usize / BLOCK).saturating_sub(1).min(track.packets.len());
        let b = ((from + length).max(0) as usize).div_ceil(BLOCK).clamp(a, track.packets.len());
        let new = NewTrack {
            kind: Kind::Sound,
            scale: track.scale,
            entry: track.entry.clone(),
            name: track.name.clone(),
            size: (0, 0),
            skip: (from - (a * BLOCK) as i64).max(0),
            length: Some(length),
        };
        (Self::Copy(clip.clone(), track.clone(), a, b, a), new)
    }

    fn mix(mixer: Mixer, even: &'a Option<Gain>, kbps: u32, name: &str) -> io::Result<(Self, NewTrack)> {
        let new = NewTrack {
            kind: Kind::Sound,
            scale: RATE as u32,
            entry: aac_entry(kbps),
            name: name.into(),
            size: (0, 0),
            skip: RUN_IN,
            length: Some(mixer.length),
        };
        Ok((Self::Mix(Box::new(mixer), even, Some(Aac::new(kbps)?), 0), new))
    }

    /// Writes the sound up to this frame, or all that is left.
    fn go(&mut self, until: Option<i64>, w: &mut Writer, track: usize) -> io::Result<()> {
        let until = until.unwrap_or(i64::MAX);
        match self {
            Self::Copy(clip, t, at, end, first) => {
                while *at < *end && ((*at - *first) * BLOCK) as i64 <= until {
                    w.write(track, &clip.bytes(&t.packets[*at])?, BLOCK as u32, true)?;
                    *at += 1;
                }
            }
            Self::Mix(mixer, even, aac, at) => {
                let mut packets = vec![];
                let mut mix = vec![[0.0; 2]; BLOCK * 8];
                while let (Some(a), true) = (aac.as_mut(), *at < until) {
                    let n = (mixer.length - *at).min(mix.len() as i64) as usize;
                    mixer.fill(*at, &mut mix[..n])?;
                    if let Some(gain) = even {
                        gain.apply(*at as usize, &mut mix[..n]);
                    }
                    a.write(mix[..n].iter().map(sound::to_file), &mut packets)?;
                    *at += n as i64;
                    if *at >= mixer.length {
                        if let Some(a) = aac.take() {
                            a.finish(&mut packets)?;
                        }
                    }
                }
                for p in packets {
                    w.write(track, &p, BLOCK as u32, true)?;
                }
            }
        }
        Ok(())
    }
}

/// The sound tracks of a video: one mix, or the tracks of a single clip as they are
fn voices<'a>(job: &Job, pieces: &[Piece], even: &'a Option<Gain>, kbps: u32) -> io::Result<Vec<(Voice<'a>, NewTrack)>> {
    if let ([p], None) = (pieces, &job.music) {
        let heard: Vec<_> = p
            .clip
            .sounds()
            .enumerate()
            .filter(|(n, t)| p.gain(*n) > 0.0 && !t.packets.is_empty())
            .collect();
        if job.separate || heard.len() <= 1 {
            let voice = |(n, t): (usize, &Track)| {
                // Packets cannot be copied to a place before their first one, so the mixer adds silence there.
                let begun = frames(p.from) + t.start >= 0;
                if begun && even.is_none() && p.gain(n) == 1.0 && kbps == MIX_KBPS && t.scale as i64 == RATE && sound::even(t) {
                    Ok(Voice::copy(&p.clip, t, p.from, p.length))
                } else {
                    Voice::mix(Mixer::new(pieces, job.join, None, Some(n))?, even, kbps, &t.name)
                }
            };
            return heard.into_iter().map(voice).collect();
        }
    }
    Ok(vec![Voice::mix(mixer(job, pieces)?, even, kbps, "Sound")?])
}

/// Everything that is heard in the video
fn mixer(job: &Job, pieces: &[Piece]) -> io::Result<Mixer> {
    let music = job.music.as_deref().map(|m| (m, job.music_gain.clamp(0.0, 4.0)));
    Mixer::new(pieces, job.join, music, None)
}

struct Card {
    dev: ID3D11Device,
    manager: IMFDXGIDeviceManager,
    scaler: Scaler,
}

impl Card {
    fn new() -> io::Result<Self> {
        let (dev, ctx) = gpu::device()?;
        Ok(Self {
            manager: gpu::manager(&dev)?,
            scaler: Scaler::new(&dev, &ctx)?,
            dev,
        })
    }

    /// For `part` of the pictures of a clip, to the encoder or to the painter
    fn way(&self, from: Size, part: RECT, to: Size, paint: bool, fps: (u32, u32)) -> io::Result<Way> {
        let space = if paint { gpu::RGB } else { gpu::VIDEO };
        let way = self.scaler.path((from, gpu::VIDEO), (to, space), fps.0 / fps.1, true)?;
        let shape = ((part.right - part.left) as u32, (part.bottom - part.top) as u32);
        // Sizes for AV1 have a slightly other shape, and thin bars would look like a mistake.
        let same = (shape.0 as f64 * to.1 as f64 / (shape.1 as f64 * to.0 as f64) - 1.0).abs() < 0.03;
        self.scaler.place(&way, Some(&part), &if same { all(to) } else { gpu::fit(shape, to) });
        Ok(way)
    }
}

/// Decoders round the height up to whole blocks, so the size of the clip has to be asked for.
fn all((w, h): Size) -> RECT {
    RECT {
        left: 0,
        top: 0,
        right: w as i32,
        bottom: h as i32,
    }
}

/// Copies one clip from cut to cut. `None` when that is not possible.
fn copy(job: &Job, piece: &Piece, even: &Option<Gain>, out: &Path, watch: &mut Watch) -> io::Result<Option<Done>> {
    let picture = piece.clip.picture()?;
    if picture.reordered() {
        return Ok(None);
    }
    let (a, b) = cut(picture, piece.from, piece.from + piece.length);
    let packets = &picture.packets[a..b];
    if job.max_bytes > 0 {
        let sound: u64 = piece.clip.sounds().flat_map(|t| &t.packets).map(|p| p.size as u64).sum();
        let share = piece.length as f64 / picture.length().max(1) as f64;
        let bytes = packets.iter().map(|p| p.size as u64).sum::<u64>() as f64 + sound as f64 * share * 1.1 + 200_000.0;
        if bytes > job.max_bytes as f64 {
            return Ok(None);
        }
    }
    watch.at(0.0)?;
    let new = packets.iter().position(|p| p.key).unwrap_or(packets.len());
    let mut head = vec![];
    if new > 0 {
        let Some(h) = encode_head(piece, picture, &packets[..new])? else {
            return Ok(None);
        };
        head = h;
    }

    let track = NewTrack {
        kind: Kind::Picture,
        scale: picture.scale,
        entry: picture.entry.clone(),
        name: picture.name.clone(),
        size: picture.size,
        skip: 0,
        length: None,
    };
    let (mut voices, new_tracks): (Vec<_>, Vec<_>) = voices(job, std::slice::from_ref(piece), even, MIX_KBPS)?.into_iter().unzip();
    let guess = packets.len() + voices.len() * (frames(piece.length) as usize / BLOCK + 8);
    let mut w = Writer::create(out, [vec![track], new_tracks].concat(), guess)?;
    for (i, p) in packets.iter().enumerate() {
        match head.get(i) {
            Some(data) => w.write(0, data, p.duration, i == 0)?,
            None => w.write(0, &piece.clip.bytes(p)?, p.duration, p.key)?,
        }
        if i % 30 == 29 {
            let until = frames(picture.shown(p) - piece.from);
            for (n, v) in voices.iter_mut().enumerate() {
                v.go(Some(until), &mut w, n + 1)?;
            }
            watch.at(i as f64 / packets.len() as f64)?;
        }
    }
    for (n, v) in voices.iter_mut().enumerate() {
        v.go(None, &mut w, n + 1)?;
    }
    Ok(Some(Done {
        path: PathBuf::new(),
        bytes: w.finish()?,
        seconds: piece.length as f64 / SECOND as f64,
        size: picture.size,
        encoded: new as u32,
        frames: packets.len() as u32,
    }))
}

/// The recorder writes with AMD's own encoder where it can, and the pictures in front have to come from the same one: that of
/// Media Foundation counts its pictures in another way, which the rest of the clip does not go with.
enum HeadEncoder {
    /// With pictures to draw into, taken in turn
    Amd(live::Encoder, Vec<ID3D11Texture2D>, usize),
    Windows(Encoder),
}

impl HeadEncoder {
    fn new(card: &Card, e: &Encoding, sets: &Sets) -> io::Result<Self> {
        let amd = live::Encoder::amd(&card.dev, e).ok();
        let suits = |enc: &live::Encoder| enc.kind().ok().and_then(|k| Sets::of_kind(&k)).is_some_and(|s| s.suit(sets));
        Ok(match amd.filter(suits) {
            Some(enc) => {
                let surfaces = (0..SURFACES).map(|_| gpu::surface(&card.dev, e.size)).collect::<Result<_, _>>()?;
                Self::Amd(enc, surfaces, 0)
            }
            None => Self::Windows(Encoder::new(&card.manager, e)?),
        })
    }

    fn encode(&mut self, card: &Card, way: &Way, from: &Surface, time: i64, duration: i64, out: &mut Vec<mf::Packet>) -> io::Result<()> {
        match self {
            Self::Amd(enc, surfaces, n) => {
                enc.below(SURFACES - 1, |p| out.push(p))?;
                *n += 1;
                let to = &surfaces[*n % SURFACES];
                card.scaler.run(way, from.get(), (to, 0))?;
                enc.give(to, time, |p| out.push(p))?;
            }
            Self::Windows(enc) => {
                let to = enc.surface(out)?;
                card.scaler.run(way, from.get(), to.get())?;
                enc.encode(to, time, duration, out)?;
            }
        }
        Ok(())
    }

    fn finish(self, out: &mut Vec<mf::Packet>) -> io::Result<()> {
        match self {
            // It holds nothing back, so waiting is enough.
            Self::Amd(mut enc, ..) => enc.below(1, |p| out.push(p))?,
            Self::Windows(enc) => enc.finish(out)?,
        }
        Ok(())
    }
}

/// Pictures from the cut to the next key frame, for a decoder that is set up for the rest of the clip
fn encode_head(piece: &Piece, track: &Track, packets: &[mp4::Packet]) -> io::Result<Option<Vec<Vec<u8>>>> {
    let Some(sets) = Sets::of_entry(&track.entry) else {
        return Ok(None);
    };
    let card = Card::new()?;
    let fps = pace(track);
    let e = Encoding {
        codec: gpu::Codec::H264,
        size: track.size,
        fps,
        // Twice as much as the clip has, so that nobody sees where it starts
        kbps: (rate(track) * 2.0).clamp(4_000.0, 100_000.0) as u32,
        key_every: packets.len() as u32 + 1,
        rate: Rate::Variable,
        high: sets.sps[1] == 100,
    };
    let mut enc = HeadEncoder::new(&card, &e, &sets)?;
    let way = card.way(track.size, all(track.size), track.size, false, fps)?;
    let mut decoder = Decoder::open(&piece.part.path, &card.manager)?;
    let first = track.shown(&packets[0]);
    decoder.seek(first)?;
    let mut out = vec![];
    let mut wanted = packets.iter().peekable();
    while let Some(p) = wanted.peek() {
        let Some((s, time)) = decoder.picture()? else { return Ok(None) };
        let at = track.shown(p);
        if time < at - NEAR {
            continue; // on the way from the key frame before
        }
        if time > at + NEAR {
            return Ok(None);
        }
        enc.encode(&card, &way, &s, at - first, track.to_time(p.duration as i64), &mut out)?;
        wanted.next();
    }
    enc.finish(&mut out)?;
    let suits = out.first().and_then(|p| Sets::of_stream(&p.data)).is_some_and(|s| s.suit(&sets));
    if !suits || out.len() != packets.len() || out.iter().skip(1).any(|p| p.key) {
        return Ok(None);
    }
    out.iter().map(|p| h264::to_mp4(&p.data)).collect::<io::Result<_>>().map(Some)
}

/// Pictures of one piece while it is on the screen
struct Reel {
    decoder: Decoder,
    /// Straight to the encoder, and to the painter
    ways: (Way, Way),
    now: Option<Surface>,
    next: Option<(Surface, i64)>,
}

impl Reel {
    fn open(card: &Card, piece: &Piece, plan: &Plan, tall: bool) -> io::Result<Self> {
        let (w, h) = piece.clip.picture()?.size;
        let mut part = all((w, h));
        if tall && w * plan.size.1 > h * plan.size.0 {
            // The whole height, and as much of the width as fits the shape
            let wide = ((h * plan.size.0 / plan.size.1) & !1) as i32;
            part.left = ((w as i32 - wide) as f32 * piece.part.crop.unwrap_or(0.5).clamp(0.0, 1.0)) as i32 & !1;
            part.right = part.left + wide;
        }
        let mut decoder = Decoder::open(&piece.part.path, &card.manager)?;
        decoder.seek(piece.from)?;
        Ok(Self {
            next: decoder.picture()?,
            decoder,
            ways: (
                card.way((w, h), part, plan.size, false, plan.fps)?,
                card.way((w, h), part, plan.size, true, plan.fps)?,
            ),
            now: None,
        })
    }

    /// Goes on to the picture that is shown at this time of the clip.
    fn go(&mut self, time: i64) -> io::Result<()> {
        while let Some((s, _)) = self.next.take_if(|n| n.1 <= time + NEAR) {
            self.now = Some(s);
            self.next = self.decoder.picture()?;
        }
        if self.now.is_none() {
            self.now = self.next.take().map(|n| n.0);
        }
        Ok(())
    }
}

/// Puts packets of the encoder into the file, together with the sound of the same time.
struct Mux<'a> {
    out: &'a Path,
    plan: &'a Plan,
    count: i64,
    voices: Vec<Voice<'a>>,
    /// Until the first packet brings the format of the pictures
    tracks: Vec<NewTrack>,
    writer: Option<Writer>,
    written: i64,
}

impl Mux<'_> {
    fn write(&mut self, packets: &mut Vec<mf::Packet>) -> io::Result<()> {
        let (num, den) = (self.plan.fps.0 as i64, self.plan.fps.1 as i64);
        for p in packets.drain(..) {
            if self.writer.is_none() {
                let entry = match self.plan.codec {
                    gpu::Codec::Av1 => Sequence::of_stream(&p.data).filter(|s| s.size == self.plan.size).map(|s| s.entry()),
                    _ => Sets::of_stream(&p.data).map(|s| s.entry(self.plan.size)),
                };
                let picture = NewTrack {
                    kind: Kind::Picture,
                    scale: TICKS as u32,
                    entry: entry.ok_or_else(|| io::Error::other("the encoder gave no parameters"))?,
                    name: "Video".into(),
                    size: self.plan.size,
                    skip: 0,
                    length: None,
                };
                let sound = (self.count * den * RATE / num) as usize / BLOCK + 8;
                let guess = self.count as usize + self.voices.len() * sound;
                self.writer = Some(Writer::create(self.out, [vec![picture], self.tracks.clone()].concat(), guess)?);
            }
            let Some(w) = &mut self.writer else { continue };
            let tick = |n: i64| n * TICKS * den / num;
            let data = match self.plan.codec {
                gpu::Codec::Av1 => av1::to_mp4(&p.data)?,
                _ => h264::to_mp4(&p.data)?,
            };
            w.write(0, &data, (tick(self.written + 1) - tick(self.written)) as u32, p.key)?;
            self.written += 1;
            if self.written % 30 == 0 {
                for (n, v) in self.voices.iter_mut().enumerate() {
                    v.go(Some(self.written * RATE * den / num), w, n + 1)?;
                }
            }
        }
        Ok(())
    }

    fn finish(mut self) -> io::Result<u64> {
        let mut w = self.writer.take().ok_or_else(|| io::Error::other("the encoder gave no pictures"))?;
        for (n, v) in self.voices.iter_mut().enumerate() {
            v.go(None, &mut w, n + 1)?;
        }
        if self.written != self.count {
            return Err(io::Error::other(format!("the encoder gave {} pictures of {}", self.written, self.count)));
        }
        w.finish()
    }
}

fn encode(
    job: &Job,
    pieces: &[Piece],
    plan: &Plan,
    even: &Option<Gain>,
    out: &Path,
    progress: &mut dyn FnMut(f64) -> io::Result<()>,
) -> io::Result<Done> {
    let card = Card::new()?;
    let (num, den) = (plan.fps.0 as i64, plan.fps.1 as i64);
    let length = pieces.last().map_or(0, Piece::end);
    let time = |n: i64| (n as i128 * (SECOND * den) as i128 / num as i128) as i64;
    let count = ((length as i128 * num as i128 + (SECOND * den / 2) as i128) / (SECOND * den) as i128).max(1) as i64;
    let e = Encoding {
        codec: plan.codec,
        size: plan.size,
        fps: plan.fps,
        kbps: plan.kbps,
        key_every: (2 * num / den).max(1) as u32,
        rate: Rate::Variable,
        high: true,
    };
    let mut enc = Encoder::new(&card.manager, &e)?;
    let stickers = || pieces.iter().enumerate().flat_map(|(i, p)| p.part.stickers.iter().map(move |s| (i, s)));
    let painter = if job.join != Join::Cut && pieces.len() > 1 || stickers().next().is_some() {
        Some(Painter::new(&card.dev, &card.scaler, plan.size, plan.fps.0 / plan.fps.1, stickers())?)
    } else {
        None
    };
    let (voices, tracks) = voices(job, pieces, even, plan.sound_kbps)?.into_iter().unzip();
    let mut mux = Mux {
        out,
        plan,
        count,
        voices,
        tracks,
        writer: None,
        written: 0,
    };
    let mut reels: Vec<Option<Reel>> = pieces.iter().map(|_| None).collect();
    let mut packets = vec![];

    for n in 0..count {
        // The last picture may start a moment after the last piece has ended.
        let at = time(n).min(length - 1);
        let mut seen: Vec<Seen> = vec![];
        for (i, p) in pieces.iter().enumerate() {
            if at >= p.end() {
                reels[i] = None;
            } else if at >= p.start && seen.len() < 2 {
                let inside = p.from + at - p.start;
                seen.push((i, strength(pieces, i, at, job.join), inside as f64 / SECOND as f64));
                let reel = match &mut reels[i] {
                    Some(r) => r,
                    none => none.insert(Reel::open(&card, p, plan, job.tall)?),
                };
                reel.go(inside)?;
            }
        }
        let to = enc.surface(&mut packets)?;
        let paint = painter
            .as_ref()
            .filter(|p| seen.len() > 1 || seen.iter().any(|s| s.1 < 1.0 || p.paints(s)));
        for (layer, s) in seen.iter().enumerate() {
            let Some((reel, picture)) = reels[s.0].as_ref().and_then(|r| Some((r, r.now.as_ref()?))) else {
                return Err(io::Error::other("a clip has no picture where it should be shown"));
            };
            match paint {
                Some(p) => card.scaler.run(&reel.ways.1, picture.get(), (p.layer(layer), 0))?,
                None => card.scaler.run(&reel.ways.0, picture.get(), to.get())?,
            }
        }
        if let Some(p) = paint {
            p.paint(&card.scaler, &seen, to.get())?;
        }
        enc.encode(to, time(n), time(n + 1) - time(n), &mut packets)?;
        mux.write(&mut packets)?;
        if n % 15 == 0 {
            progress(n as f64 / count as f64)?;
        }
    }
    enc.finish(&mut packets)?;
    mux.write(&mut packets)?;
    Ok(Done {
        path: PathBuf::new(),
        bytes: mux.finish()?,
        seconds: length as f64 / SECOND as f64,
        size: plan.size,
        encoded: count as u32,
        frames: count as u32,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Graphics::{Direct3D11::*, Dxgi::Common::*};

    fn file(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("rustysteel-export-{name}-{}.mp4", std::process::id()))
    }

    const FPS: u32 = 60;
    const COUNT: u32 = 180;

    /// Every picture has a grey of its own.
    fn grey(n: u32) -> f32 {
        0.2 + 0.6 * n as f32 / COUNT as f32
    }

    /// Three seconds as the recorder makes them, with a key frame each second
    fn clip(path: &Path, plain: bool) -> Option<()> {
        let (dev, ctx) = gpu::device().ok()?;
        let size = (640, 360);
        let e = Encoding {
            codec: gpu::Codec::H264,
            size,
            fps: (FPS, 1),
            kbps: 8000,
            key_every: FPS,
            rate: Rate::Live,
            high: true,
        };
        let scaler = Scaler::new(&dev, &ctx).ok()?; // a PC without a real graphics card has none
        let way = scaler.path((size, gpu::RGB), (size, gpu::VIDEO), FPS, false).unwrap();
        scaler.place(&way, None, &all(size));
        let screen = gpu::texture(&dev, size, DXGI_FORMAT_B8G8R8A8_UNORM, D3D11_USAGE_DEFAULT, D3D11_BIND_RENDER_TARGET.0, 0).unwrap();
        let mut view = None;
        // SAFETY: the texture can be drawn to.
        unsafe { dev.CreateRenderTargetView(&screen, None, Some(&mut view)).unwrap() };
        let draw = |n: u32, to: &ID3D11Texture2D| {
            // SAFETY: plain call.
            unsafe { ctx.ClearRenderTargetView(view.as_ref().unwrap(), &[grey(n), grey(n), grey(n), 1.0]) };
            scaler.run(&way, (&screen, 0), (to, 0)).unwrap();
        };
        let mut out = vec![];
        if plain {
            let mut enc = Encoder::new(&gpu::manager(&dev).unwrap(), &e).ok()?;
            for n in 0..COUNT {
                let s = enc.surface(&mut out).unwrap();
                draw(n, &s.texture);
                enc.encode(s, n as i64 * SECOND / 60, SECOND / 60, &mut out).unwrap();
            }
            enc.finish(&mut out).unwrap();
        } else {
            let mut enc = live::Encoder::amd(&dev, &e).ok()?;
            let surfaces: Vec<_> = (0..SURFACES).map(|_| gpu::surface(&dev, size).unwrap()).collect();
            for n in 0..COUNT {
                enc.below(SURFACES - 1, |p| out.push(p)).unwrap();
                let s = &surfaces[n as usize % SURFACES];
                draw(n, s);
                enc.give(s, n as i64 * SECOND / 60, |p| out.push(p)).unwrap();
            }
            enc.below(1, |p| out.push(p)).unwrap();
        }
        let track = NewTrack {
            kind: Kind::Picture,
            scale: TICKS as u32,
            entry: Sets::of_stream(&out[0].data).unwrap().entry(size),
            name: "Video".into(),
            size,
            skip: 0,
            length: None,
        };
        let mut w = Writer::create(path, vec![track], out.len()).unwrap();
        for p in &out {
            w.write(0, &h264::to_mp4(&p.data).unwrap(), TICKS as u32 / FPS, p.key).unwrap();
        }
        w.finish().unwrap();
        Some(())
    }

    /// Brightness in the middle of every picture, as the decoder of Windows gives it, from 0 to 1
    fn greys(path: &Path) -> Vec<f32> {
        let (dev, ctx) = gpu::device().unwrap();
        let mut decoder = Decoder::open(path, &gpu::manager(&dev).unwrap()).unwrap();
        let mut found = vec![];
        while let Some((s, _)) = decoder.picture().unwrap() {
            let mut d = D3D11_TEXTURE2D_DESC::default();
            // SAFETY: the copy has the size and format of the picture and can be read. Only the first plane is.
            unsafe {
                s.texture.GetDesc(&mut d);
                let copy = gpu::texture(&dev, (d.Width, d.Height), d.Format, D3D11_USAGE_STAGING, 0, D3D11_CPU_ACCESS_READ.0).unwrap();
                ctx.CopySubresourceRegion(&copy, 0, 0, 0, 0, &s.texture, s.slice, None);
                let mut m = D3D11_MAPPED_SUBRESOURCE::default();
                ctx.Map(&copy, 0, D3D11_MAP_READ, 0, Some(&mut m)).unwrap();
                let y = *m.pData.cast::<u8>().add(180 * m.RowPitch as usize + 320);
                ctx.Unmap(&copy, 0);
                found.push((y as f32 - 16.0) / 219.0);
            }
        }
        found
    }

    /// Only what lies before the first key frame is made anew, whichever encoder the clip came from, and nobody sees the seam.
    #[test]
    fn a_trim_copies_all_it_can() {
        crate::start().unwrap();
        for plain in [false, true] {
            let (from, out) = (file(&format!("from-{plain}")), file(&format!("trim-{plain}")));
            if clip(&from, plain).is_none() {
                continue; // there is no such encoder on this PC
            }
            // The last start leaves one picture before the key frame, so that two key frames follow each other.
            for (first, anew) in [(30, 30), (59, 1), (60, 0)] {
                let _ = fs::remove_file(&out);
                let job = Job {
                    parts: vec![Part {
                        path: from.clone(),
                        from: first as f64 / 60.0,
                        to: 2.5,
                        ..Part::default()
                    }],
                    out: out.clone(),
                    ..Job::default()
                };
                let done = run(
                    &job,
                    &mut Watch {
                        progress: &mut |_| {},
                        stop: &AtomicBool::new(false),
                    },
                )
                .unwrap();
                assert_eq!((done.encoded, done.frames), (anew, 150 - first), "plain: {plain}");
                let found = greys(&out);
                assert_eq!(found.len(), done.frames as usize);
                for (n, g) in (first..).zip(&found) {
                    assert!((g - grey(n)).abs() < 0.012, "plain: {plain}, picture {n}: {g} and not {}", grey(n));
                }
            }
            fs::remove_file(from).unwrap();
            fs::remove_file(out).unwrap();
        }
    }

    /// The sizes that an encoder makes of the tries, and what is left at the end
    #[test]
    fn a_try_that_fitted_is_not_lost() {
        let out = file("fit");
        let go = |sizes: &[u64]| {
            let mut n = 0;
            let r = fit(1000, 500, 5000, &out, |_, _| {
                let bytes = sizes[n];
                n += 1;
                fs::write(&out, vec![0; bytes as usize])?;
                Ok(Done { bytes, ..Done::default() })
            });
            let left = fs::metadata(&out).map(|m| m.len()).ok();
            assert!(!out.with_extension("small.part.mp4").exists());
            (r.ok().map(|d| d.bytes), left, n)
        };
        assert_eq!(go(&[900]), (Some(900), Some(900), 1));
        assert_eq!(go(&[500, 940]), (Some(940), Some(940), 2));
        assert_eq!(go(&[500, 1100, 1050, 1001, 1001]), (Some(500), Some(500), 5));
        assert_eq!(go(&[1100, 1100, 1100, 1100, 1100]).0, None);
        fs::remove_file(out).unwrap();
    }

    #[test]
    fn sizes_for_av1_are_whole_blocks_of_nearly_the_same_shape() {
        assert_eq!(whole((1920, 1080)), (1920, 1088));
        assert_eq!(whole((1080, 1920)), (1088, 1936));
        assert_eq!(whole((1280, 720)), (1280, 720));
        assert_eq!(whole((2560, 1440)), (2560, 1440));
        for (w, h) in [
            (1366, 768),
            (854, 480),
            (480, 854),
            (640, 360),
            (3440, 1440),
            (4096, 1714),
            (1440, 1080),
            (256, 144),
        ] {
            let (a, b) = whole((w, h));
            assert_eq!((a % 64, b % 16), (0, 0));
            assert!(a <= 4096 && b <= 4096);
            let shape = (a * h) as f64 / (b * w) as f64;
            assert!((shape - 1.0).abs() < 0.03, "{w}x{h} becomes {a}x{b}");
            assert!((0.85..1.15).contains(&(a as f64 / w as f64)), "{w}x{h} becomes {a}x{b}");
        }
    }

    /// With AV1 where the card can do it. Either way the pictures are the same, and in time.
    #[test]
    fn a_sharper_file_has_the_same_pictures() {
        crate::start().unwrap();
        let (from, out) = (file("sharper-from"), file("sharper"));
        if clip(&from, true).is_none() {
            return; // there is no encoder on this PC
        }
        let _ = fs::remove_file(&out);
        let part = Part {
            path: from.clone(),
            ..Part::default()
        };
        let job = Job {
            parts: vec![part],
            out: out.clone(),
            height: 288,
            max_bytes: 1_000_000,
            format: Format::Sharper,
            even: true,
            ..Job::default()
        };
        let stop = AtomicBool::new(false);
        let done = run(
            &job,
            &mut Watch {
                progress: &mut |_| {},
                stop: &stop,
            },
        )
        .unwrap();
        assert_eq!((done.size, done.frames), ((512, 288), COUNT));
        let found = greys(&out);
        assert_eq!(found.len(), COUNT as usize);
        for (n, g) in (0..).zip(&found) {
            assert!((g - grey(n)).abs() < 0.02, "picture {n}: {g} and not {}", grey(n));
        }
        fs::remove_file(from).unwrap();
        fs::remove_file(out).unwrap();
    }
}
