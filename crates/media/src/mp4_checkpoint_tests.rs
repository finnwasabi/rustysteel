// Crash recovery of a running recording: synthetic payloads only, nothing here is decoded.
use super::*;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};

/// A name of its own for each test, removed at the end. Declare it before any handle to the file, so that it drops last.
struct Temp(PathBuf);

impl Temp {
    fn new(name: &str) -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("rustysteel-checkpoint-{name}-{}-{n}.mp4", std::process::id()));
        let _ = std::fs::remove_file(&path);
        Self(path)
    }

    fn read(&self) -> Vec<u8> {
        std::fs::read(&self.0).unwrap()
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

struct Sample {
    bytes: Vec<u8>,
    duration: u32,
    key: bool,
}

/// A writer and everything it was given: pictures first, then sound
struct Take {
    writer: Writer,
    seen: [Vec<Sample>; 2],
}

fn new_tracks() -> Vec<NewTrack> {
    let track = |kind, scale, name: &str| NewTrack {
        kind,
        scale,
        entry: make(b"test", |b| b.resize(80, 7)),
        name: name.into(),
        size: (0, 0),
        skip: 0,
        length: None,
    };
    vec![track(Kind::Picture, 90_000, "Video"), track(Kind::Sound, 48_000, "Game")]
}

impl Take {
    fn new(path: &Path, estimated: usize) -> Self {
        Self {
            writer: Writer::create_new(path, new_tracks(), estimated).unwrap(),
            seen: [vec![], vec![]],
        }
    }

    fn write(&mut self, track: usize, size: usize, duration: u32, key: bool) {
        let index = self.seen[track].len();
        let bytes: Vec<u8> = (0..size).map(|n| (n * 31 + index * 7 + (index >> 8) * 13 + track * 101) as u8).collect();
        self.writer.write(track, &bytes, duration, key).unwrap();
        self.seen[track].push(Sample { bytes, duration, key });
    }

    /// Adds `count` packets to both tracks.
    fn record(&mut self, count: usize) {
        for _ in 0..count {
            let i = self.seen[0].len();
            self.write(0, 100 + i % 37, 1500, i.is_multiple_of(30));
            self.write(1, 9 + i % 5, 1024, true);
        }
    }

    /// Adds `count` packets to both tracks whose sizes and durations make for a large index.
    fn record_varied(&mut self, count: usize) {
        for _ in 0..count {
            let i = self.seen[0].len();
            self.write(0, 1 + i * 37 % 211, 1000 + (i * 13 % 701) as u32, i.is_multiple_of(25));
            self.write(1, 1 + i * 17 % 53, 900 + (i % 200) as u32, true);
        }
    }

    fn finish(self, path: &Path) -> [Vec<Sample>; 2] {
        let size = self.writer.finish().unwrap();
        assert_eq!(size, std::fs::metadata(path).unwrap().len());
        self.seen
    }
}

/// Place of a box, apart from the reader under test
struct Part {
    name: [u8; 4],
    start: usize,
    body: usize,
    end: usize,
}

fn be32(data: &[u8], at: usize) -> u32 {
    u32::from_be_bytes(data[at..at + 4].try_into().unwrap())
}

fn be64(data: &[u8], at: usize) -> u64 {
    u64::from_be_bytes(data[at..at + 8].try_into().unwrap())
}

/// The boxes from `from` to `to`, which they have to fill exactly
fn parts(data: &[u8], from: usize, to: usize) -> Vec<Part> {
    let mut found = vec![];
    let mut at = from;
    while at < to {
        assert!(at + 8 <= to, "stray bytes at {at}");
        let (size, head) = match be32(data, at) {
            1 => (be64(data, at + 8) as usize, 16),
            size => (size as usize, 8),
        };
        assert!(size >= head && size <= to - at, "box at {at} has a bad size of {size}");
        found.push(Part {
            name: data[at + 4..at + 8].try_into().unwrap(),
            start: at,
            body: at + head,
            end: at + size,
        });
        at += size;
    }
    found
}

/// The only box of that name at the top
fn top(data: &[u8], name: &[u8; 4]) -> Part {
    let mut found: Vec<Part> = parts(data, 0, data.len()).into_iter().filter(|p| &p.name == name).collect();
    assert_eq!(found.len(), 1, "boxes named {}", String::from_utf8_lossy(name));
    found.remove(0)
}

/// Names of the boxes at the top, without free room
fn order(data: &[u8]) -> Vec<[u8; 4]> {
    parts(data, 0, data.len()).iter().map(|p| p.name).filter(|name| name != b"free").collect()
}

const FRONT: [[u8; 4]; 3] = [*b"ftyp", *b"moov", *b"mdat"];
const BEHIND: [[u8; 4]; 3] = [*b"ftyp", *b"mdat", *b"moov"];

/// Content of a box inside of a track
fn table<'a>(data: &'a [u8], track: usize, path: &[&[u8; 4]]) -> &'a [u8] {
    let moov = top(data, b"moov");
    let mut part = parts(data, moov.body, moov.end)
        .into_iter()
        .filter(|p| &p.name == b"trak")
        .nth(track)
        .unwrap();
    for name in path {
        part = parts(data, part.body, part.end)
            .into_iter()
            .find(|p| &p.name == *name)
            .unwrap_or_else(|| panic!("no {}", String::from_utf8_lossy(*name)));
    }
    &data[part.body..part.end]
}

fn durations(data: &[u8], track: usize) -> Vec<u32> {
    let stts = table(data, track, &[b"mdia", b"minf", b"stbl", b"stts"]);
    let mut all = vec![];
    for n in 0..be32(stts, 4) as usize {
        let count = be32(stts, 8 + n * 8) as usize;
        all.resize(all.len() + count, be32(stts, 12 + n * 8));
    }
    all
}

/// Length in the scale of the movie and first tick of the last edit
fn edit(data: &[u8], track: usize) -> (u64, i64) {
    let elst = table(data, track, &[b"edts", b"elst"]);
    let last = (be32(elst, 4) as usize).checked_sub(1).expect("an edit");
    if elst[0] == 1 {
        let at = 8 + last * 20;
        (be64(elst, at), i64::from_be_bytes(elst[at + 8..at + 16].try_into().unwrap()))
    } else {
        let at = 8 + last * 12;
        let first = i32::from_be_bytes(elst[at + 4..at + 8].try_into().unwrap());
        (u64::from(be32(elst, at)), i64::from(first))
    }
}

/// The file has exactly these packets, and they fill mdat without a gap or an overlap.
fn check(path: &Path, seen: &[Vec<Sample>; 2]) -> Mp4 {
    let data = std::fs::read(path).unwrap();
    let m = Mp4::open(path).unwrap();
    assert_eq!(m.sounds().count(), 1);
    let mut places: Vec<(u64, u64)> = vec![];
    for (i, track) in [m.picture().unwrap(), m.sounds().next().unwrap()].into_iter().enumerate() {
        assert_eq!(track.packets.len(), seen[i].len(), "packets of track {i}");
        for (n, (p, sample)) in track.packets.iter().zip(&seen[i]).enumerate() {
            assert_eq!(p.key, sample.key, "key of packet {n} in track {i}");
            assert_eq!(m.bytes(p).unwrap(), sample.bytes, "bytes of packet {n} in track {i}");
            places.push((p.offset, p.size as u64));
        }
        let expected: Vec<u32> = seen[i].iter().map(|s| s.duration).collect();
        assert_eq!(durations(&data, i), expected, "durations of track {i}");
    }
    places.sort_unstable();
    let mdat = top(&data, b"mdat");
    let mut at = mdat.body as u64;
    for (offset, size) in places {
        assert_eq!(offset, at, "packets have a gap or overlap");
        at += size;
    }
    assert_eq!(at, mdat.end as u64, "mdat has bytes that are not indexed");
    m
}

#[test]
fn create_new_keeps_a_file_that_exists() {
    let temp = Temp::new("exists");
    let original = b"belongs to someone else";
    std::fs::write(&temp.0, original).unwrap();
    let Err(e) = Writer::create_new(&temp.0, new_tracks(), 100) else {
        panic!("an existing file was opened for writing");
    };
    assert_eq!(e.kind(), std::io::ErrorKind::AlreadyExists);
    assert_eq!(temp.read(), original);
}

#[test]
fn recovery_trims_packets_after_the_checkpoint() {
    let temp = Temp::new("tail");
    let mut take = Take::new(&temp.0, 400);
    take.writer.set_edit(1, 1024, Some(48_000));
    take.record(60);
    take.writer.checkpoint().unwrap();
    let committed = take.writer.written();
    let snapshot = temp.read();
    assert_eq!(snapshot.len() as u64, committed);
    assert_eq!(order(&snapshot), FRONT);

    // More than the buffer of the writer holds, and long enough that each packet is a run of its own.
    let lost = vec![0xEE; 1 << 16];
    for _ in 0..48 {
        take.writer.write(0, &lost, 360_000, true).unwrap();
    }
    assert!(std::fs::metadata(&temp.0).unwrap().len() > committed, "nothing reached the file");
    let Take { writer, seen } = take;
    drop(writer);
    assert!(std::fs::metadata(&temp.0).unwrap().len() > committed);

    // The second time there is nothing left to do.
    for _ in 0..2 {
        recover_checkpoint(&temp.0).unwrap();
        assert_eq!(std::fs::metadata(&temp.0).unwrap().len(), committed);
        assert!(temp.read() == snapshot, "recovery changed committed bytes");
    }
    let m = check(&temp.0, &seen);
    assert_eq!(m.sounds().next().unwrap().start, 1024);
    assert_eq!(edit(&snapshot, 1), (u64::from(MOVIE), 1024));
}

#[test]
fn checkpoints_then_finish_keep_every_packet() {
    let temp = Temp::new("repeated");
    let mut take = Take::new(&temp.0, 600);

    take.writer.set_edit(1, 512, Some(24_000));
    take.record(40);
    take.writer.checkpoint().unwrap();
    let m = check(&temp.0, &take.seen);
    assert_eq!(m.sounds().next().unwrap().start, 512);
    drop(m);
    assert_eq!(edit(&temp.read(), 1), (u64::from(MOVIE) / 2, 512));

    for _ in 0..2 {
        take.record(40);
        take.writer.checkpoint().unwrap();
        drop(check(&temp.0, &take.seen));
    }
    // Nothing new since the last one
    take.writer.checkpoint().unwrap();
    drop(check(&temp.0, &take.seen));

    take.record(25);
    take.writer.set_edit(1, 1024, Some(48_000));
    let seen = take.finish(&temp.0);
    assert_eq!((seen[0].len(), seen[1].len()), (145, 145));
    let data = temp.read();
    assert_eq!(order(&data), FRONT);
    assert_eq!(edit(&data, 1), (u64::from(MOVIE), 1024));
    let m = check(&temp.0, &seen);
    assert_eq!(m.sounds().next().unwrap().start, 1024);
}

#[test]
fn an_index_that_outgrows_its_room_replaces_the_checkpoint() {
    let temp = Temp::new("outgrown");
    let mut take = Take::new(&temp.0, 0);
    take.record_varied(1);
    take.writer.checkpoint().unwrap();
    assert_eq!(order(&temp.read()), FRONT);
    drop(check(&temp.0, &take.seen));

    take.record_varied(700);
    let seen = take.finish(&temp.0);
    assert_eq!((seen[0].len(), seen[1].len()), (701, 701));
    // The one in front is gone, so no reader can find it first.
    assert_eq!(order(&temp.read()), BEHIND);
    drop(check(&temp.0, &seen));
}

#[test]
fn recovery_leaves_a_finished_file_alone() {
    for checkpointed in [false, true] {
        let temp = Temp::new("finished");
        let mut take = Take::new(&temp.0, 0);
        take.record_varied(1);
        if checkpointed {
            take.writer.checkpoint().unwrap();
        }
        take.record_varied(700);
        let seen = take.finish(&temp.0);
        let before = temp.read();
        assert_eq!(order(&before), BEHIND);

        recover_checkpoint(&temp.0).unwrap();
        assert!(temp.read() == before, "a finished file was changed, checkpointed: {checkpointed}");
        drop(check(&temp.0, &seen));
    }
}

#[test]
fn recovery_does_not_trust_a_length_without_its_index() {
    let temp = Temp::new("torn");
    let mut take = Take::new(&temp.0, 400);
    take.writer.set_edit(1, 1024, Some(48_000));
    take.record(60);
    take.writer.checkpoint().unwrap();
    let Take { writer, seen } = take;
    drop(writer);
    let snapshot = temp.read();

    // The next checkpoint got as far as the length of mdat, but the index is still the one before.
    let mut torn = snapshot.clone();
    torn.resize(snapshot.len() + 12_345, 0xEE);
    let mdat = top(&snapshot, b"mdat");
    assert_eq!(be32(&snapshot, mdat.start), 1, "mdat has no extended length");
    let length = (torn.len() - mdat.start) as u64;
    torn[mdat.start + 8..mdat.start + 16].copy_from_slice(&length.to_be_bytes());
    assert_eq!(top(&torn, b"mdat").end, torn.len());
    std::fs::write(&temp.0, &torn).unwrap();

    recover_checkpoint(&temp.0).unwrap();
    let recovered = temp.read();
    assert_eq!(recovered.len(), snapshot.len(), "bytes without an index were kept");
    assert_eq!(top(&recovered, b"mdat").end, recovered.len());
    assert!(recovered == snapshot, "recovery changed committed bytes");
    let m = check(&temp.0, &seen);
    assert_eq!(m.sounds().next().unwrap().start, 1024);
}

#[test]
fn active_writer_cannot_be_recovered_or_truncated() {
    let file = Temp::new("active-writer");
    let mut take = Take::new(&file.0, 400);
    take.record(60);
    take.writer.checkpoint().unwrap();
    let before = file.read();
    assert!(recover_checkpoint(&file.0).is_err());
    assert_eq!(file.read(), before);
    drop(take);
    recover_checkpoint(&file.0).unwrap();
}
