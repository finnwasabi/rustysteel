//! A screen recording that the user starts and stops. It follows the rings of the recorder and copies their packets to the disk as
//! they come, so the pictures are never encoded again and the memory stays small however long it takes.
use crate::{
    audio::{self, AROUND, BLOCK, KBPS, LENGTH},
    clock::{self, SECOND},
    disk,
    media::Head,
    pack,
    ring::{Cursor, Kept, Ring},
};
use rustysteel_common::log;
use rustysteel_media::{
    av1,
    gpu::Codec,
    h264, hevc,
    mf::Packet,
    mp4::{Kind, NewTrack, Writer},
    sound::{aac_entry, SteadyEncoder},
};
use std::{
    collections::VecDeque,
    io,
    path::{Path, PathBuf},
    sync::{
        atomic::{
            AtomicI64, AtomicU32,
            Ordering::{Acquire, Relaxed},
        },
        Arc, Mutex,
    },
    time::{Duration, Instant},
};
use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};

/// Ticks of a second for pictures
const TICKS: i64 = 90_000;
/// Samples of a second of sound
const RATE: i64 = 48_000;
/// The longest recording
const MAX_SECONDS: i64 = 60 * 60;
/// AAC packets of a second, rounded up
const SOUNDS: usize = 47;
/// Bytes that the index needs for a packet
const INDEX: u64 = 14;
/// More missing than this and the PC was asleep, or the source is gone. The rings forget everything at the same point.
const GAP: i64 = 5 * SECOND;
/// Most that is taken out of a ring at once
const PACKETS: usize = 64;
const BYTES: usize = 8 << 20;
/// Between two looks into rings that had nothing new
const PAUSE: Duration = Duration::from_millis(20);
/// For the first picture that a file can start with
const FIRST: Duration = Duration::from_secs(5);
/// After the stop, for what is captured but not in the rings yet
const GRACE: Duration = Duration::from_millis(400);
/// Between two looks at the free space
const CHECK: Duration = Duration::from_secs(1);
/// Between two points from which a file can be recovered
const CHECKPOINT: Duration = Duration::from_secs(30);

const TOO_SHORT: &str = "The recording was stopped before the first picture.";
const LONGEST: &str = "The recording reached the limit of 60 minutes.";
const DISK: &str = "The disk is almost full.";
const NO_PICTURE: &str = "The picture stopped, or the PC was asleep.";
const NO_SOUND: &str = "The sound stopped, or the PC was asleep.";

#[derive(Debug)]
pub struct Outcome {
    pub path: String,
    pub seconds: u32,
    /// Why it ended before the user wanted it to
    pub interrupted: Option<String>,
}

/// Where the recording ends. It only ever moves to an earlier time.
struct Limit {
    /// What the user asked for
    stop: i64,
    /// What is possible
    limit: i64,
    why: Option<String>,
}

impl Limit {
    fn new(origin: i64) -> Self {
        Self {
            stop: i64::MAX,
            limit: origin + MAX_SECONDS * SECOND,
            why: None,
        }
    }

    fn stop(&mut self, at: i64) {
        self.stop = self.stop.min(at);
    }

    /// The first reason is the one that is told.
    fn fail(&mut self, at: i64, why: impl Into<String>) {
        self.limit = self.limit.min(at);
        self.why.get_or_insert_with(|| why.into());
    }

    fn cutoff(&self) -> i64 {
        self.stop.min(self.limit)
    }

    fn reason(self) -> Option<String> {
        let longest = self.limit < self.stop;
        self.why.or_else(|| longest.then(|| LONGEST.into()))
    }
}

fn ticks(time: i64, origin: i64, scale: i64) -> i64 {
    ((time - origin) as i128 * scale as i128 / SECOND as i128) as i64
}

/// Both ends are rounded on the same timeline, so that the errors do not add up.
fn length(time: i64, until: i64, origin: i64, scale: i64) -> u32 {
    (ticks(until, origin, scale) - ticks(time, origin, scale)).max(1) as u32
}

/// Silences the part of a block that is after the cutoff.
fn hush(block: &mut [[i16; 2]], time: i64, cutoff: i64) {
    let heard = cutoff.saturating_sub(time).max(0) as i128 * RATE as i128 / SECOND as i128;
    let heard = heard.min(block.len() as i128) as usize;
    block[heard..].fill([0; 2]);
}

/// Most packets that the longest recording can have
fn most_packets(fps: u32, sounds: usize) -> usize {
    MAX_SECONDS as usize * (fps.clamp(1, 240) as usize + SOUNDS * sounds)
}

fn part_of(path: &Path) -> PathBuf {
    path.with_extension("recording.part.mp4")
}

/// The file while it grows and its name after that. What an earlier recording left behind is never written over.
fn places(folder: &Path) -> Option<(PathBuf, PathBuf)> {
    let path = crate::free_name(folder, "Screen Recording");
    let part = part_of(&path);
    (!part.exists() && !path.exists()).then_some((part, path))
}

/// The ring is only locked while one bounded batch is copied. A packet is held here until the next one comes, and in the ring's own
/// memory that would close its last piece each time and use up the budget of the pictures.
fn read(ring: &Mutex<Ring>, cursor: &mut Cursor) -> Result<Vec<Kept>, String> {
    let packets = crate::lock(ring).after_owned(cursor, PACKETS, BYTES);
    packets.map_err(|e| e.to_string())
}

/// The picture that the file starts with, and what was read together with it
struct First {
    head: Head,
    picture: Kept,
    rest: Vec<Kept>,
    cursor: Cursor,
}

fn first_key(tracks: &crate::Tracks, start: i64, stop_at: &AtomicI64) -> Result<First, String> {
    let since = Instant::now();
    let mut cursor: Option<Cursor> = None;
    let mut why = String::from("no picture arrived");
    loop {
        if cursor.is_none() {
            let opened = crate::lock(&tracks.picture).cursor(start, true);
            match opened {
                Ok(c) => cursor = Some(c),
                Err(e) => why = e.to_string(),
            }
        }
        let mut packets = vec![];
        if let Some(c) = &mut cursor {
            match read(&tracks.picture, c) {
                Ok(p) => packets = p,
                Err(e) => {
                    why = e;
                    cursor = None;
                }
            }
        }
        let stop = stop_at.load(Acquire);
        let nothing = packets.is_empty();
        let mut packets = packets.into_iter();
        while let Some(p) = packets.next() {
            if p.time() >= stop {
                return Err(TOO_SHORT.into());
            }
            if !p.key() || p.time() < start {
                continue;
            }
            let Some(head) = Head::of(&tracks.kind, p.data()) else {
                why = "the video encoder gave no usable header".into();
                continue;
            };
            if let Some(cursor) = cursor.take() {
                return Ok(First {
                    head,
                    picture: p,
                    rest: packets.collect(),
                    cursor,
                });
            }
        }
        if clock::now().saturating_sub(stop) >= GRACE.as_millis() as i64 * (SECOND / 1000) {
            return Err(TOO_SHORT.into());
        }
        if since.elapsed() >= FIRST {
            return Err(format!("The recording could not start: {why}."));
        }
        if nothing {
            std::thread::sleep(PAUSE);
        }
    }
}

struct Picture {
    ring: Arc<Mutex<Ring>>,
    cursor: Cursor,
    codec: Codec,
    origin: i64,
    /// Its length is only known when the next one is there.
    pending: Option<Kept>,
    /// Up to here it is known what was on the screen.
    reached: i64,
    written: bool,
    /// Nothing more can come.
    over: bool,
}

impl Picture {
    fn new(ring: Arc<Mutex<Ring>>, cursor: Cursor, codec: Codec, origin: i64) -> Self {
        Self {
            ring,
            cursor,
            codec,
            origin,
            pending: None,
            reached: origin,
            written: false,
            over: false,
        }
    }

    fn done(&self, cutoff: i64) -> bool {
        self.over || self.reached >= cutoff
    }

    fn fail(&mut self, limit: &mut Limit, why: impl Into<String>) {
        self.over = true;
        limit.fail(self.reached, why);
    }

    /// Whether there was something new
    fn step(&mut self, w: &mut Writer, limit: &mut Limit, stop_at: &AtomicI64) -> io::Result<bool> {
        let packets = match read(&self.ring, &mut self.cursor) {
            Ok(p) => p,
            Err(e) => {
                self.fail(limit, format!("Pictures are missing: {e}."));
                return Ok(false);
            }
        };
        // After the read, so that nothing from after a stop goes unnoticed.
        limit.stop(stop_at.load(Acquire));
        if packets.is_empty() {
            if clock::now() - self.reached > GAP {
                self.fail(limit, NO_PICTURE);
            }
            return Ok(false);
        }
        self.take(packets, w, limit)?;
        Ok(true)
    }

    fn take(&mut self, packets: impl IntoIterator<Item = Kept>, w: &mut Writer, limit: &mut Limit) -> io::Result<()> {
        for p in packets {
            let time = p.time();
            if time - self.reached > GAP {
                self.fail(limit, NO_PICTURE);
                return Ok(());
            }
            if time >= limit.cutoff() {
                // The picture before it was there until the end.
                self.reached = self.reached.max(time);
                return Ok(());
            }
            self.reached = self.reached.max(p.end());
            if let Some(before) = self.pending.replace(p) {
                self.put(&before, time, w, limit)?;
                if self.over {
                    return Ok(());
                }
            }
        }
        Ok(())
    }

    /// An error is one of the file. A packet that makes no sense only ends the recording.
    fn put(&mut self, p: &Kept, until: i64, w: &mut Writer, limit: &mut Limit) -> io::Result<()> {
        let long = length(p.time(), until, self.origin, TICKS);
        let (data, key) = (p.data(), p.key());
        let put = match self.codec {
            Codec::Av1 => av1::to_mp4(data).map(|d| w.write(0, &d, long, key)),
            Codec::Hevc => hevc::to_mp4(data).map(|d| w.write(0, &d, long, key)),
            Codec::H264 => h264::to_mp4(data).map(|d| w.write(0, &d, long, key)),
        };
        match put {
            Ok(written) => {
                written?;
                self.written = true;
            }
            Err(e) => {
                self.pending = None;
                self.reached = p.time();
                self.fail(limit, format!("A picture could not be read: {e}."));
            }
        }
        Ok(())
    }

    /// Returns where the recording ends.
    fn finish(&mut self, w: &mut Writer, limit: &mut Limit) -> io::Result<i64> {
        let end = self.reached.min(limit.cutoff());
        if let Some(p) = self.pending.take().filter(|p| p.time() < end) {
            self.put(&p, end, w, limit)?;
        }
        Ok(self.reached.min(limit.cutoff()))
    }
}

struct Sound {
    /// Its place in the file
    track: usize,
    name: &'static str,
    ring: Arc<Mutex<Ring>>,
    cursor: Option<Cursor>,
    /// One bounded batch that may arrive ahead of safe video. The next batch
    /// is not read until this one is consumed.
    waiting: VecDeque<Kept>,
    origin: i64,
    /// Nothing after it failed
    enc: Option<SteadyEncoder>,
    /// Time of the first block, and how many the encoder got
    first: Option<i64>,
    count: i64,
    pending: Option<Packet>,
    /// Samples in front of the first picture. Less than none is a wait.
    skip: i64,
    started: bool,
    reached: i64,
    over: bool,
}

impl Sound {
    fn new(track: usize, name: &'static str, ring: Arc<Mutex<Ring>>, enc: SteadyEncoder, origin: i64) -> Self {
        Self {
            track,
            name,
            ring,
            cursor: None,
            waiting: VecDeque::new(),
            origin,
            enc: Some(enc),
            first: None,
            count: 0,
            pending: None,
            skip: 0,
            started: false,
            reached: origin,
            over: false,
        }
    }

    fn done(&self, cutoff: i64) -> bool {
        self.over || self.reached >= cutoff
    }

    /// The pictures go on until now, so that none are lost because of the sound.
    fn fail(&mut self, limit: &mut Limit, why: impl Into<String>) {
        let why = why.into();
        log!("recording, sound of {}: {why}", self.name);
        self.over = true;
        limit.fail(clock::now(), why);
    }

    /// The actual recorded audio never starts before the selected video key.
    /// Encoder run-in uses synthetic silence, not any earlier microphone data.
    fn read(&mut self) -> Result<Vec<Kept>, String> {
        let Some(cursor) = &mut self.cursor else {
            let ring = crate::lock(&self.ring);
            self.cursor = Some(ring.cursor(self.origin, false).map_err(|e| e.to_string())?);
            return Ok(vec![]);
        };
        read(&self.ring, cursor)
    }

    fn due(&self) -> Option<i64> {
        self.first.map(|f| f + self.count * BLOCK as i64 * SECOND / RATE)
    }

    // A silence-only run-in hides AAC priming without retaining pre-Start speech.
    fn prime(&mut self, first: i64, w: &mut Writer, limit: &mut Limit) -> io::Result<()> {
        let anchor = first - AROUND * BLOCK as i64 * SECOND / RATE;
        for i in 0..AROUND {
            let time = anchor + i * BLOCK as i64 * SECOND / RATE;
            match self.encode(&[[0; 2]; BLOCK], time) {
                Ok(packets) => {
                    for packet in packets {
                        self.put(packet, w)?;
                    }
                }
                Err(e) => {
                    self.fail(limit, e);
                    break;
                }
            }
        }
        Ok(())
    }

    /// Consume first only up to video we know is safe. No post-exclusion,
    /// post-stop or pre-start microphone samples are encoded, even in hidden
    /// edits. The one pending batch is bounded by PACKETS and BYTES.
    fn step(&mut self, w: &mut Writer, limit: &mut Limit, stop_at: &AtomicI64, video_end: i64) -> io::Result<bool> {
        if self.waiting.is_empty() {
            match self.read() {
                Ok(b) => self.waiting.extend(b),
                Err(e) => {
                    self.fail(limit, format!("Sound is missing: {e}."));
                    return Ok(false);
                }
            }
        }
        if self.waiting.is_empty() {
            if clock::now() - self.reached > GAP {
                self.fail(limit, NO_SOUND);
            }
            return Ok(false);
        }
        let mut moved = false;
        while let Some(b) = self.waiting.front() {
            limit.stop(stop_at.load(Acquire));
            let cutoff = limit.cutoff();
            let allowed = video_end.min(cutoff);
            if b.time() >= cutoff {
                self.reached = self.reached.max(cutoff);
                self.waiting.clear();
                return Ok(true);
            }
            if b.end() > allowed && allowed < cutoff {
                // Wait for the next video packet; never encode unknown time.
                break;
            }
            if b.time() >= allowed {
                break;
            }
            let b = self.waiting.pop_front().expect("front was there");
            let time = b.time();
            if time - self.reached > GAP {
                self.fail(limit, NO_SOUND);
                break;
            }
            if self.first.is_none() {
                self.prime(time, w, limit)?;
                if self.over {
                    break;
                }
            }
            // SteadyEncoder counts blocks, so fill missing whole blocks with
            // silence rather than shifting every later packet earlier.
            let due_wait = self.due().unwrap_or(time);
            if time - due_wait > GAP {
                self.fail(limit, NO_SOUND);
                break;
            }
            while self.due().is_some_and(|due| time - due > LENGTH / 2) {
                let due = self.due().expect("there is a clock");
                if due >= allowed {
                    break;
                }
                match self.encode(&[[0; 2]; BLOCK], due) {
                    Ok(packets) => {
                        for packet in packets {
                            self.put(packet, w)?;
                        }
                    }
                    Err(e) => {
                        self.fail(limit, e);
                        break;
                    }
                }
            }
            if self.over {
                break;
            }
            let due = self.due().unwrap_or(time);
            if due - time > LENGTH / 2 {
                // Duplicate/overlapping block; its samples were already represented.
                moved = true;
                continue;
            }
            let mut block = [[0; 2]; BLOCK];
            pack::unpack(b.data(), &mut block);
            hush(&mut block, time.max(due), allowed);
            match self.encode(&block, due) {
                Ok(packets) => {
                    self.reached = self.reached.max(b.end().min(allowed));
                    for p in packets {
                        self.put(p, w)?;
                    }
                }
                Err(e) => {
                    self.fail(limit, e);
                    break;
                }
            }
            moved = true;
        }
        Ok(moved)
    }

    fn encode(&mut self, block: &[[i16; 2]], time: i64) -> Result<Vec<Packet>, String> {
        let mut out = vec![];
        let Some(enc) = &mut self.enc else { return Ok(out) };
        if let Err(e) = enc.push(block, time, |p| out.push(p)) {
            self.enc = None;
            return Err(format!("The sound could not be encoded: {e}"));
        }
        self.first.get_or_insert(time);
        self.count += 1;
        Ok(out)
    }

    fn put(&mut self, p: Packet, w: &mut Writer) -> io::Result<()> {
        if !self.started {
            if p.end() <= self.origin {
                return Ok(());
            }
            self.started = true;
            self.skip = -ticks(p.time, self.origin, RATE);
        }
        let until = p.time;
        if let Some(before) = self.pending.replace(p) {
            w.write(self.track, &before.data, length(before.time, until, self.origin, RATE), true)?;
        }
        Ok(())
    }

    /// Pushes out what the encoder still holds, up to the end of the pictures.
    fn finish(&mut self, end: i64, w: &mut Writer, limit: &mut Limit) -> io::Result<()> {
        if self.enc.is_some() && self.first.is_none() {
            // A very short recording can end before the first real block.
            self.prime(self.origin, w, limit)?;
        }
        // A stopped input may have a short tail still in flight. Silence is
        // safe; a long missing track is explicitly reported as interrupted.
        if let Some(due) = self.due().filter(|_| self.enc.is_some()) {
            if end - due > GAP {
                self.fail(limit, NO_SOUND);
            } else {
                while self.due().is_some_and(|due| due < end) {
                    let due = self.due().expect("there is a clock");
                    match self.encode(&[[0; 2]; BLOCK], due) {
                        Ok(packets) => {
                            for p in packets {
                                self.put(p, w)?;
                            }
                        }
                        Err(e) => {
                            self.fail(limit, e);
                            break;
                        }
                    }
                }
            }
        }
        for _ in 0..AROUND {
            let Some(due) = self.due().filter(|_| self.enc.is_some()) else { break };
            match self.encode(&[[0; 2]; BLOCK], due) {
                Ok(packets) => {
                    for p in packets.into_iter().filter(|p| p.time < end) {
                        self.put(p, w)?;
                    }
                }
                Err(e) => self.fail(limit, e),
            }
        }
        if let Some(p) = self.pending.take().filter(|p| p.time < end) {
            w.write(self.track, &p.data, length(p.time, p.end(), self.origin, RATE), true)?;
        }
        Ok(())
    }
}

/// Every track is shown from the first picture to `end`.
fn set_edits(w: &mut Writer, sounds: &[Sound], origin: i64, end: i64) {
    w.set_edit(0, 0, Some(ticks(end, origin, TICKS)));
    for s in sounds {
        w.set_edit(s.track, s.skip, Some(ticks(end, origin, RATE)));
    }
}

/// Follows the rings until the end and returns the time of it. An error is one of the file.
fn follow(
    w: &mut Writer,
    picture: &mut Picture,
    sounds: &mut [Sound],
    limit: &mut Limit,
    stop_at: &AtomicI64,
    progress: &AtomicU32,
    folder: &Path,
) -> io::Result<i64> {
    let origin = picture.origin;
    let mut stopping: Option<Instant> = None;
    let (mut checked, mut saved) = (Instant::now(), Instant::now());
    let mut checkpointed = false;
    loop {
        let mut moved = false;
        if !picture.done(limit.cutoff()) {
            moved |= picture.step(w, limit, stop_at)?;
        }
        for s in sounds.iter_mut() {
            if !s.done(limit.cutoff()) {
                moved |= s.step(w, limit, stop_at, picture.reached)?;
            }
        }
        limit.stop(stop_at.load(Acquire));
        let cutoff = limit.cutoff();
        let elapsed = (picture.reached.min(cutoff) - origin).max(0) / SECOND;
        progress.store(elapsed as u32 + 1, Relaxed);

        if picture.done(cutoff) && sounds.iter().all(|s| s.done(cutoff)) {
            break;
        }
        if clock::now() >= cutoff {
            // What is in the rings is always read. Only what is not there yet has to hurry.
            let since = *stopping.get_or_insert_with(Instant::now);
            if !moved && since.elapsed() >= GRACE {
                break;
            }
        } else {
            if checked.elapsed() >= CHECK {
                checked = Instant::now();
                if disk::free(folder).is_none_or(|n| n < disk::RESERVE + (64 << 20)) {
                    limit.fail(clock::now(), DISK);
                }
            }
            if saved.elapsed() >= if checkpointed { CHECKPOINT } else { Duration::from_secs(2) } {
                // The pending picture is not in the file yet.
                if let Some(end) = picture.pending.as_ref().map(Kept::time).filter(|_| picture.written) {
                    set_edits(w, sounds, origin, end);
                    w.checkpoint()?;
                    checkpointed = true;
                    saved = Instant::now();
                }
            }
        }
        if !moved {
            std::thread::sleep(PAUSE);
        }
    }
    let end = picture.finish(w, limit)?;
    for s in sounds.iter_mut() {
        s.finish(end, w, limit)?;
    }
    set_edits(w, sounds, origin, end);
    Ok(end)
}

/// Records from the first key picture at or after `start` until the time in `stop_at`. `progress` is 0 until there is a picture,
/// and then one more than the seconds that are recorded.
pub fn run(
    tracks: crate::Tracks,
    folder: PathBuf,
    start: i64,
    stop_at: Arc<AtomicI64>,
    progress: Arc<AtomicU32>,
    fps: u32,
) -> Result<Outcome, String> {
    // SAFETY: COM is started for this thread, for the sound encoders, and stays up until it ends.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    progress.store(0, Relaxed);

    let packets = most_packets(fps, tracks.sound.len());
    let free = disk::free(&folder).ok_or("The free space of the disk could not be read.")?;
    if free < disk::RESERVE + packets as u64 * INDEX + (64 << 20) {
        return Err(DISK.into());
    }
    // Before there is a file, so that a recording never starts without its sound.
    let mut encoders = vec![];
    for _ in &tracks.sound {
        let (enc, _) = SteadyEncoder::new(KBPS).map_err(|e| format!("The sound could not be encoded: {e}"))?;
        encoders.push(enc);
    }

    let First {
        head,
        picture: first,
        rest,
        cursor,
    } = first_key(&tracks, start, &stop_at)?;
    let origin = first.time();

    let mut heads = vec![NewTrack {
        kind: Kind::Picture,
        scale: TICKS as u32,
        entry: head.entry,
        name: "Video".into(),
        size: head.size,
        skip: 0,
        length: None,
    }];
    let mut sounds = vec![];
    for ((name, ring), enc) in tracks.sound.iter().zip(encoders) {
        sounds.push(Sound::new(heads.len(), name, ring.clone(), enc, origin));
        heads.push(NewTrack {
            kind: Kind::Sound,
            scale: RATE as u32,
            entry: aac_entry(audio::KBPS),
            name: name.to_string(),
            size: (0, 0),
            skip: 0,
            length: None,
        });
    }

    std::fs::create_dir_all(&folder).map_err(|e| format!("The folder for recordings could not be made: {e}"))?;
    let (part, path) = places(&folder).ok_or("There is no free name for the recording.")?;
    let mut w = Writer::create_new(&part, heads, packets).map_err(|e| format!("The recording could not be created: {e}"))?;
    progress.store(1, Relaxed);

    let broken = |e: io::Error| {
        let part = part.display();
        format!("The recording could not be written: {e}. What could be saved is in {part}")
    };
    let mut limit = Limit::new(origin);
    let mut picture = Picture::new(tracks.picture.clone(), cursor, head.codec, origin);
    limit.stop(stop_at.load(Acquire));
    picture.take(std::iter::once(first).chain(rest), &mut w, &mut limit).map_err(broken)?;
    let end = follow(&mut w, &mut picture, &mut sounds, &mut limit, &stop_at, &progress, &folder).map_err(broken)?;

    if !picture.written || end <= origin {
        // Not one picture is in it, so there is nothing to recover.
        drop(w);
        if let Err(e) = std::fs::remove_file(&part) {
            log!("an empty recording is left: {e}");
        }
        return Err(limit.reason().unwrap_or_else(|| TOO_SHORT.into()));
    }
    w.finish().map_err(broken)?;
    crate::publish_recording(&part, &path).map_err(|e| {
        let part = part.display();
        format!("The recording is complete but could not get its name: {e}. It is in {part}")
    })?;
    Ok(Outcome {
        path: path.to_string_lossy().into_owned(),
        seconds: ((end - origin + SECOND / 2) / SECOND) as u32,
        interrupted: limit.reason(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ring::{tests::realistic, Budget, PICTURE, SOUND};

    const FRAME: i64 = SECOND / 50;

    fn frame(time: i64, key: bool) -> Packet {
        Packet {
            data: [0, 0, 0, 1, if key { 0x65 } else { 0x41 }, 0x88, 0x84, 0x21].into(),
            time,
            duration: FRAME,
            key,
        }
    }

    /// A picture track that starts at 0, and a file for it
    fn picture(name: &str) -> (Picture, Writer, PathBuf) {
        let mut ring = Ring::new(60 * SECOND, 64);
        ring.push(&frame(0, true));
        let cursor = ring.cursor(0, true).ok().unwrap();
        let path = std::env::temp_dir().join(format!("rustysteel-manual-{name}-{}.mp4", std::process::id()));
        let head = NewTrack {
            kind: Kind::Picture,
            scale: TICKS as u32,
            entry: vec![],
            name: "Video".into(),
            size: (64, 64),
            skip: 0,
            length: None,
        };
        let w = Writer::create(&path, vec![head], 100).unwrap();
        (Picture::new(Arc::new(Mutex::new(ring)), cursor, Codec::H264, 0), w, path)
    }

    fn frames(times: impl IntoIterator<Item = i64>) -> Vec<Kept> {
        times.into_iter().map(|t| frame(t, t == 0).into()).collect()
    }

    #[test]
    fn actual_worker_streams_more_than_the_replay_ring() {
        use rustysteel_media::mp4::Mp4;
        use std::sync::atomic::Ordering::Release;
        let folder = std::env::temp_dir().join(format!("rustysteel-manual-stream-{}-{}", std::process::id(), clock::now()));
        std::fs::create_dir(&folder).unwrap();
        // 20 Mbps and 60 pictures a second, through the same checks as those of a real encoder. The budget has room for some 55
        // pieces, so this fails if the worker makes the ring start a new one for each picture.
        const FPS: i64 = 60;
        const KBPS: usize = 20_000;
        const FRAMES: i64 = 3 * FPS;
        let budget = Budget::new(KBPS as u32, FPS as u32);
        let start = clock::now();
        let at = move |n: i64| start + n * SECOND / FPS;
        let real = move |n: i64, key: bool| {
            let mut data = vec![0x21; realistic(KBPS, FPS as usize, if key { 0 } else { 1 })];
            data[..8].copy_from_slice(&[0, 0, 0, 1, if key { 0x65 } else { 0x41 }, 0x88, 0x84, n as u8]);
            Packet {
                data: data.into(),
                time: at(n),
                duration: at(n + 1) - at(n),
                key,
            }
        };
        let ring = Arc::new(Mutex::new(Ring::new(SECOND, PICTURE)));
        crate::lock(&ring).push_picture(&real(-1, true), &budget).unwrap();
        let stop = Arc::new(AtomicI64::new(i64::MAX));
        let progress = Arc::new(AtomicU32::new(0));
        let tracks = crate::Tracks {
            kind: Arc::new(crate::media::Type(crate::media::tests::kind())),
            picture: ring.clone(),
            sound: vec![],
            desktop: true,
        };
        let writer_ring = ring.clone();
        let writer_stop = stop.clone();
        let producer = std::thread::spawn(move || {
            let (mut bytes, mut peak) = (0, 0);
            for n in 0..FRAMES {
                while clock::now() < at(n) {
                    std::thread::sleep(Duration::from_millis(2));
                }
                let p = real(n, n % FPS == 0);
                bytes += p.data.len() as u64;
                let mut ring = crate::lock(&writer_ring);
                ring.push_picture(&p, &budget).unwrap();
                peak = peak.max(ring.allocated());
            }
            writer_stop.store(at(FRAMES), Release);
            (bytes, peak)
        });
        let result = run(tracks, folder.clone(), start, stop, progress, FPS as u32);
        let (bytes, peak) = producer.join().unwrap();
        // The ring never has more than two seconds, which are 5 MB.
        assert!(peak < 16 << 20, "{peak}");
        let result = result.unwrap();
        assert!(result.interrupted.is_none(), "{result:?}");
        let path = PathBuf::from(&result.path);
        // Every start code becomes a length of the same size, so all of the payload is in the file.
        assert!(std::fs::metadata(&path).unwrap().len() > bytes);
        let clip = Mp4::open(&path).unwrap();
        let video = clip.picture().unwrap();
        assert_eq!(video.packets.len(), FRAMES as usize);
        assert!(video.packets.first().unwrap().key);
        assert_eq!(video.packets.iter().map(|p| p.duration as u64).sum::<u64>(), 270_000);
        drop(clip);
        std::fs::remove_file(path).unwrap();
        std::fs::remove_dir(folder).unwrap();
    }

    // Explicit local fixture; ffmpeg is not a dependency or a requirement for
    // every CI runner. No real display or audio input is ever accessed.
    #[test]
    #[ignore = "needs ffmpeg and ffprobe on PATH"]
    fn playable_synthetic_screen_and_audio_beyond_replay() {
        use std::{process::Command, sync::atomic::Ordering::Release};
        use windows::Win32::Media::MediaFoundation::{MF_MT_FRAME_RATE, MF_MT_FRAME_SIZE};
        let folder = std::env::temp_dir().join(format!("rustysteel-playable-{}-{}", std::process::id(), clock::now()));
        std::fs::create_dir(&folder).unwrap();
        let h264 = folder.join("synthetic.h264");
        let generated = Command::new("ffmpeg")
            .args([
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=320x180:rate=25",
                "-t",
                "3.0",
                "-an",
                "-c:v",
                "libx264",
                "-preset",
                "ultrafast",
                "-x264-params",
                "aud=1:repeat-headers=1:keyint=25:min-keyint=25:scenecut=0:bframes=0",
                "-f",
                "h264",
            ])
            .arg(&h264)
            .output()
            .unwrap();
        assert!(generated.status.success(), "{:?}", String::from_utf8_lossy(&generated.stderr));
        let bytes = std::fs::read(&h264).unwrap();
        let mut offsets: Vec<_> = bytes
            .windows(5)
            .enumerate()
            .filter(|(_, s)| *s == [0, 0, 0, 1, 9])
            .map(|(i, _)| i)
            .collect();
        assert_eq!(offsets.len(), 75);
        offsets.push(bytes.len());
        let frames: Vec<Vec<u8>> = offsets.windows(2).map(|pair| bytes[pair[0]..pair[1]].to_vec()).collect();
        let kind = crate::media::tests::kind();
        // SAFETY: this is a synthetic, private media type not yet shared.
        unsafe {
            kind.SetUINT64(&MF_MT_FRAME_SIZE, 320 << 32 | 180).unwrap();
            kind.SetUINT64(&MF_MT_FRAME_RATE, 25 << 32 | 1).unwrap();
        }

        // The sizes of the recorder, and a budget with room for 13 pieces, which is far fewer than there are pictures
        let budget = Budget::new(4_000, 25);
        let ring = Arc::new(Mutex::new(Ring::new(SECOND, PICTURE)));
        let sound = Arc::new(Mutex::new(Ring::new(SECOND, SOUND)));
        let tracks = crate::Tracks {
            kind: Arc::new(crate::media::Type(kind)),
            picture: ring.clone(),
            sound: vec![("Game", sound.clone())],
            desktop: true,
        };
        let start = clock::now() + SECOND / 5;
        let stop = Arc::new(AtomicI64::new(i64::MAX));
        let progress = Arc::new(AtomicU32::new(0));
        let cutoff = start + SECOND * 12 / 5;
        let noisy = pack::pack(&[[20_000; 2]; BLOCK]);
        let silent = pack::pack(&[[0; 2]; BLOCK]);
        let before = Packet {
            data: frames[0].clone().into(),
            time: start - SECOND / 25,
            duration: SECOND / 25,
            key: true,
        };
        crate::lock(&ring).push_picture(&before, &budget).unwrap();
        crate::lock(&sound).push(&Packet {
            data: noisy.clone().into(),
            time: start - LENGTH,
            duration: LENGTH,
            key: true,
        });
        let producer_stop = stop.clone();
        let producer = std::thread::spawn(move || {
            let mut vid = 0usize;
            let mut audio = 0i64;
            let mut stopped = false;
            loop {
                let v = start + vid as i64 * SECOND / 25;
                let a = start + audio * BLOCK as i64 * SECOND / RATE;
                let now = clock::now();
                if !stopped && now >= cutoff {
                    producer_stop.store(cutoff, Release);
                    stopped = true;
                }
                if vid < frames.len() && now >= v {
                    let p = Packet {
                        data: frames[vid].clone().into(),
                        time: v,
                        duration: SECOND / 25,
                        key: vid.is_multiple_of(25),
                    };
                    crate::lock(&ring).push_picture(&p, &budget).unwrap();
                    vid += 1;
                }
                if a < start + 3 * SECOND && now >= a {
                    crate::lock(&sound).push(&Packet {
                        data: if a < cutoff { silent.clone().into() } else { noisy.clone().into() },
                        time: a,
                        duration: LENGTH,
                        key: true,
                    });
                    audio += 1;
                }
                if now >= start + 3 * SECOND {
                    break;
                }
                std::thread::sleep(Duration::from_millis(2));
            }
        });
        let result = run(tracks, folder.clone(), start, stop, progress, 25);
        producer.join().unwrap();
        let result = result.unwrap();
        assert!(result.interrupted.is_none(), "{result:?}");
        let path = PathBuf::from(&result.path);
        let metadata = Command::new("ffprobe")
            .args(["-v", "error", "-show_streams", "-show_format", "-of", "json"])
            .arg(&path)
            .output()
            .unwrap();
        assert!(metadata.status.success());
        let data: serde_json::Value = serde_json::from_slice(&metadata.stdout).unwrap();
        let streams = data["streams"].as_array().unwrap();
        assert_eq!(streams.len(), 2);
        assert_eq!(streams[0]["codec_name"], "h264");
        assert_eq!(streams[0]["nb_frames"], "60");
        assert_eq!(streams[1]["codec_name"], "aac");
        for stream in streams {
            let duration: f64 = stream["duration"].as_str().unwrap().parse().unwrap();
            assert!((duration - 2.4).abs() < 0.05, "{data}");
        }
        let video = Command::new("ffmpeg")
            .args(["-v", "error", "-xerror", "-i"])
            .arg(&path)
            .args(["-map", "0:v", "-f", "null", "-"])
            .output()
            .unwrap();
        assert!(video.status.success(), "{}", String::from_utf8_lossy(&video.stderr));
        let audio = Command::new("ffmpeg")
            .args(["-v", "error", "-xerror", "-i"])
            .arg(&path)
            .args(["-map", "0:a", "-f", "s16le", "-"])
            .output()
            .unwrap();
        assert!(audio.status.success(), "{}", String::from_utf8_lossy(&audio.stderr));
        assert!(!audio.stdout.is_empty());
        let peak = audio
            .stdout
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| i16::from_le_bytes(*b).unsigned_abs())
            .max()
            .unwrap();
        assert!(peak < 100, "unexpected pre-/post-recording audio peak {peak}");
        println!("synthetic H264 frames 60/60; AAC decoded; duration 2.4s (ring 1s); decoded peak {peak}");
        std::fs::remove_file(path).unwrap();
        std::fs::remove_file(h264).unwrap();
        std::fs::remove_dir(folder).unwrap();
    }

    #[test]
    fn rounding_does_not_add_up() {
        let origin = 123_456_789;
        let at = |n: i64| origin + n * SECOND / 144;
        let all: i64 = (0..144 * 600).map(|n| length(at(n), at(n + 1), origin, TICKS) as i64).sum();
        assert_eq!(all, 600 * TICKS);
        // Sound that starts before the pictures is skipped, and later sound waits.
        assert_eq!(-ticks(origin - SECOND / 100, origin, RATE), 480);
        assert_eq!(-ticks(origin + SECOND / 100, origin, RATE), -480);
    }

    #[test]
    fn nothing_is_heard_after_the_cutoff() {
        let heard = |cutoff: i64| {
            let mut block = [[1; 2]; BLOCK];
            hush(&mut block, SECOND, cutoff);
            let n = block.iter().filter(|s| **s == [1; 2]).count();
            assert!(block[n..].iter().all(|s| *s == [0; 2]));
            n
        };
        assert_eq!(heard(0), 0);
        assert_eq!(heard(SECOND), 0);
        assert_eq!(heard(SECOND + SECOND / 100), 480);
        assert_eq!(heard(2 * SECOND), BLOCK);
        assert_eq!(heard(i64::MAX), BLOCK);
    }

    #[test]
    fn the_end_only_moves_forward_in_time_and_the_first_reason_stays() {
        let mut l = Limit::new(0);
        assert_eq!(l.cutoff(), MAX_SECONDS * SECOND);
        l.fail(50, "first");
        l.fail(70, "second");
        l.stop(60);
        l.stop(i64::MAX);
        assert_eq!(l.cutoff(), 50);
        assert_eq!(l.reason().as_deref(), Some("first"));
    }

    #[test]
    fn a_stop_is_no_interruption_but_the_longest_length_is() {
        let mut l = Limit::new(0);
        l.stop(5 * SECOND);
        assert_eq!(l.cutoff(), 5 * SECOND);
        assert_eq!(l.reason(), None);
        assert_eq!(Limit::new(0).reason().as_deref(), Some(LONGEST));
    }

    #[test]
    fn the_room_for_the_index_is_bounded() {
        assert_eq!(most_packets(60, 2), 3600 * (60 + 94));
        assert_eq!(most_packets(0, 0), 3600);
        assert_eq!(most_packets(u32::MAX, 0), 3600 * 240);
    }

    #[test]
    fn the_growing_file_keeps_the_dots_of_its_name() {
        let part = part_of(Path::new("Screen Recording 10.22.33.mp4"));
        assert_eq!(part, Path::new("Screen Recording 10.22.33.recording.part.mp4"));
    }

    #[test]
    fn pictures_after_the_cutoff_are_left_out_and_the_last_one_stays_until_then() {
        let (mut p, mut w, path) = picture("cutoff");
        let mut limit = Limit::new(0);
        let stop = 10 * FRAME + FRAME / 2;
        limit.stop(stop);
        p.take(frames((0..20).map(|n| n * FRAME)), &mut w, &mut limit).unwrap();
        assert_eq!(p.pending.as_ref().map(Kept::time), Some(10 * FRAME));
        assert!(p.done(limit.cutoff()));
        assert_eq!(p.finish(&mut w, &mut limit).unwrap(), stop);
        assert!(p.written);
        assert_eq!(limit.reason(), None);
        drop(w);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn sleep_ends_the_recording_where_the_pictures_ended() {
        let (mut p, mut w, path) = picture("sleep");
        let mut limit = Limit::new(0);
        p.take(frames([0, FRAME, 100 * SECOND]), &mut w, &mut limit).unwrap();
        assert!(p.over);
        assert_eq!(p.finish(&mut w, &mut limit).unwrap(), 2 * FRAME);
        assert_eq!(limit.reason().as_deref(), Some(NO_PICTURE));
        drop(w);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn a_short_hiccup_only_makes_a_picture_longer() {
        let (mut p, mut w, path) = picture("hiccup");
        let mut limit = Limit::new(0);
        p.take(frames([0, 3 * SECOND]), &mut w, &mut limit).unwrap();
        assert!(!p.over);
        assert_eq!(p.finish(&mut w, &mut limit).unwrap(), 3 * SECOND + FRAME);
        assert!(limit.why.is_none());
        drop(w);
        let _ = std::fs::remove_file(path);
    }
}
