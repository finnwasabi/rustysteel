//! Reads and writes MP4 files packet by packet. Nothing is decoded here, so copying a clip costs no more than reading it.
use std::{
    fs::File,
    io::{self, BufWriter, Read, Seek, SeekFrom, Write},
    path::Path,
};

/// 100 ns units, as in Media Foundation
pub const SECOND: i64 = 10_000_000;
/// Clock of the whole file, for the lengths in its header
const MOVIE: u32 = 90_000;
/// Packets of one track are written in runs of this many seconds, so the player does not seek for each one.
const RUN: f64 = 0.5;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Picture,
    Sound,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Packet {
    pub offset: u64,
    pub size: u32,
    /// When it is decoded and for how long it is shown, on the clock of the track
    pub time: i64,
    pub duration: u32,
    /// From decoding to showing, for pictures that are stored out of order
    pub shift: i32,
    pub key: bool,
}

#[derive(Debug, Clone)]
pub struct Track {
    pub kind: Kind,
    /// Ticks per second
    pub scale: u32,
    /// The box that tells a decoder what the packets are, copied as it is
    pub entry: Vec<u8>,
    pub name: String,
    pub size: (u32, u32),
    /// Tick that is shown first. Earlier ones are only decoded.
    pub start: i64,
    pub packets: Vec<Packet>,
}

pub struct Mp4 {
    pub file: File,
    pub tracks: Vec<Track>,
}

fn bad(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, format!("not a clip that can be edited: {what}"))
}

/// Big endian numbers from the front of a slice, with an error instead of a panic at its end
struct Cursor<'a>(&'a [u8]);

impl<'a> Cursor<'a> {
    fn take(&mut self, n: usize) -> io::Result<&'a [u8]> {
        let (a, b) = self.0.split_at_checked(n).ok_or_else(|| bad("a box is too short"))?;
        self.0 = b;
        Ok(a)
    }
    fn u32(&mut self) -> io::Result<u32> {
        Ok(u32::from_be_bytes(self.take(4)?.try_into().unwrap()))
    }
    fn u64(&mut self) -> io::Result<u64> {
        Ok(u64::from_be_bytes(self.take(8)?.try_into().unwrap()))
    }
    /// 32 bits in version 0 of a box, 64 in version 1
    fn long(&mut self, version: u8) -> io::Result<u64> {
        if version == 1 {
            self.u64()
        } else {
            self.u32().map(u64::from)
        }
    }
    fn version(&mut self) -> io::Result<u8> {
        Ok(self.take(4)?[0])
    }
    /// The number of entries, refused when the box is too small for them
    fn count(&mut self, bytes: usize) -> io::Result<usize> {
        let n = self.u32()? as usize;
        if n > self.0.len() / bytes {
            return Err(bad("a table is too short"));
        }
        Ok(n)
    }
}

pub(crate) fn boxes(mut data: &[u8]) -> impl Iterator<Item = ([u8; 4], &[u8])> {
    std::iter::from_fn(move || {
        let size = u32::from_be_bytes(data.get(..4)?.try_into().ok()?) as usize;
        let name = data.get(4..8)?.try_into().ok()?;
        let (from, size) = match size {
            0 => (8, data.len()),
            1 => (16, u64::from_be_bytes(data.get(8..16)?.try_into().ok()?) as usize),
            n => (8, n),
        };
        let body = data.get(from..size)?;
        data = &data[size..];
        Some((name, body))
    })
}

fn find<'a>(data: &'a [u8], path: &[&[u8; 4]]) -> io::Result<&'a [u8]> {
    path.iter().try_fold(data, |d, name| {
        boxes(d)
            .find(|b| b.0 == **name)
            .map(|b| b.1)
            .ok_or_else(|| bad(&format!("no {} box", String::from_utf8_lossy(*name))))
    })
}

impl Track {
    pub fn codec(&self) -> [u8; 4] {
        self.entry[4..8].try_into().unwrap()
    }

    /// When a packet is shown, in 100 ns units from the start of the clip
    pub fn shown(&self, p: &Packet) -> i64 {
        self.to_time(p.time + p.shift as i64 - self.start)
    }

    pub fn to_time(&self, ticks: i64) -> i64 {
        (ticks as i128 * SECOND as i128 / self.scale as i128) as i64
    }

    /// Length in 100 ns units
    pub fn length(&self) -> i64 {
        self.packets.last().map_or(0, |p| self.shown(p) + self.to_time(p.duration as i64))
    }

    /// Whether pictures are stored in another order than they are shown
    pub fn reordered(&self) -> bool {
        self.packets.iter().any(|p| p.shift != 0)
    }

    fn read(trak: &[u8], movie: u32) -> io::Result<Option<Self>> {
        let mdia = find(trak, &[b"mdia"])?;
        let hdlr = find(mdia, &[b"hdlr"])?;
        let kind = match hdlr.get(8..12) {
            Some(b"vide") => Kind::Picture,
            Some(b"soun") => Kind::Sound,
            _ => return Ok(None),
        };
        let name = hdlr.get(24..).unwrap_or_default();
        let name = name.split(|b| *b == 0).next().unwrap_or_default();
        let mut c = Cursor(find(mdia, &[b"mdhd"])?);
        let v = c.version()?;
        c.take(if v == 1 { 16 } else { 8 })?;
        let scale = c.u32()?;
        if scale == 0 {
            return Err(bad("a track without a clock"));
        }
        let table = find(mdia, &[b"minf", b"stbl"])?;
        let mut c = Cursor(find(table, &[b"stsd"])?);
        c.take(4)?;
        if c.u32()? != 1 {
            return Err(bad("a track that changes its format"));
        }
        let size = Cursor(c.0).u32()? as usize;
        let entry = c.take(size)?.to_vec();
        if entry.len() < 36 {
            return Err(bad("a track without a format"));
        }
        let size = match kind {
            Kind::Picture => (
                u16::from_be_bytes([entry[32], entry[33]]) as u32,
                u16::from_be_bytes([entry[34], entry[35]]) as u32,
            ),
            Kind::Sound => (0, 0),
        };
        // An empty edit makes a track start later, the next one says where it starts.
        let mut start = 0;
        if let Ok(list) = find(trak, &[b"edts", b"elst"]) {
            let mut c = Cursor(list);
            let v = c.version()?;
            for _ in 0..c.count(if v == 1 { 20 } else { 12 })? {
                let length = c.long(v)? as i64;
                let from = if v == 1 { c.u64()? as i64 } else { c.u32()? as i32 as i64 };
                c.take(4)?;
                if from >= 0 {
                    start += from;
                    break;
                }
                start -= (length as i128 * scale as i128 / movie.max(1) as i128) as i64;
            }
        }
        Ok(Some(Self {
            kind,
            scale,
            entry,
            name: String::from_utf8_lossy(name).into_owned(),
            size,
            start,
            packets: packets(table)?,
        }))
    }
}

fn packets(table: &[u8]) -> io::Result<Vec<Packet>> {
    let mut c = Cursor(find(table, &[b"stsz"])?);
    c.take(4)?;
    let same = c.u32()?;
    let n = if same == 0 { c.count(4)? } else { c.u32()? as usize };
    if n > 5_000_000 {
        return Err(bad("too many packets"));
    }
    let mut all = Vec::with_capacity(n);
    for _ in 0..n {
        all.push(Packet {
            offset: 0,
            size: if same == 0 { c.u32()? } else { same },
            time: 0,
            duration: 0,
            shift: 0,
            key: false,
        });
    }

    let mut c = Cursor(find(table, &[b"stts"])?);
    c.take(4)?;
    let (mut i, mut time) = (0, 0);
    for _ in 0..c.count(8)? {
        let (many, duration) = (c.u32()? as usize, c.u32()?);
        for p in all.iter_mut().skip(i).take(many) {
            (p.time, p.duration) = (time, duration);
            time += duration as i64;
        }
        i += many;
    }
    if i < n {
        return Err(bad("packets without a time"));
    }

    if let Ok(t) = find(table, &[b"ctts"]) {
        let mut c = Cursor(t);
        c.take(4)?;
        let mut i = 0;
        for _ in 0..c.count(8)? {
            let (many, shift) = (c.u32()? as usize, c.u32()? as i32);
            all.iter_mut().skip(i).take(many).for_each(|p| p.shift = shift);
            i += many;
        }
    }

    match find(table, &[b"stss"]) {
        Ok(t) => {
            let mut c = Cursor(t);
            c.take(4)?;
            for _ in 0..c.count(4)? {
                if let Some(p) = all.get_mut((c.u32()? as usize).wrapping_sub(1)) {
                    p.key = true;
                }
            }
        }
        // Without the list every packet stands alone.
        Err(_) => all.iter_mut().for_each(|p| p.key = true),
    }

    let (chunks, wide) = match find(table, &[b"stco"]) {
        Ok(t) => (t, false),
        Err(_) => (find(table, &[b"co64"])?, true),
    };
    let mut chunks = Cursor(chunks);
    chunks.take(4)?;
    let count = chunks.count(if wide { 8 } else { 4 })?;
    let mut runs = Cursor(find(table, &[b"stsc"])?);
    runs.take(4)?;
    let runs = (0..runs.count(12)?)
        .map(|_| Ok((runs.u32()?, runs.u32()?, runs.u32()?)))
        .collect::<io::Result<Vec<_>>>()?;
    let (mut run, mut left) = (0, all.iter_mut());
    for chunk in 1..=count as u32 {
        let mut at = if wide { chunks.u64()? } else { chunks.u32()? as u64 };
        while runs.get(run + 1).is_some_and(|r| r.0 <= chunk) {
            run += 1;
        }
        let many = runs.get(run).ok_or_else(|| bad("no packet runs"))?.1;
        for p in left.by_ref().take(many as usize) {
            p.offset = at;
            at += p.size as u64;
        }
    }
    if left.next().is_some() {
        return Err(bad("packets without a place"));
    }
    Ok(all)
}

/// The body of the index of a file, and where it lies
fn index(file: &mut File, end: u64) -> io::Result<(Vec<u8>, u64)> {
    let mut at = 0;
    loop {
        if at + 8 > end {
            return Err(bad("it has no index"));
        }
        file.seek(SeekFrom::Start(at))?;
        let mut head = [0; 16];
        let n = file.read(&mut head)?;
        let (mut size, mut from) = (u32::from_be_bytes(head[..4].try_into().unwrap()) as u64, 8);
        if size == 1 && n == 16 {
            (size, from) = (u64::from_be_bytes(head[8..].try_into().unwrap()), 16);
        } else if size == 0 {
            size = end - at;
        }
        if size < from || size > end - at {
            return Err(bad("it is cut off"));
        }
        if &head[4..8] == b"moov" {
            if size > 256 << 20 {
                return Err(bad("its index is too large"));
            }
            let mut moov = vec![0; (size - from) as usize];
            file.seek(SeekFrom::Start(at + from))?;
            file.read_exact(&mut moov)?;
            return Ok((moov, at + from));
        }
        at += size;
    }
}

/// Writes names over those of the sound tracks, in their order. Nothing in the file moves, so each has to fit where the old one is.
pub fn name_sounds(path: &Path, names: &[&str]) -> io::Result<()> {
    let mut file = File::options().read(true).write(true).open(path)?;
    let end = file.metadata()?.len();
    let (moov, at) = index(&mut file, end)?;
    let mut names = names.iter();
    for (_, body) in boxes(&moov).filter(|b| &b.0 == b"trak") {
        let hdlr = find(body, &[b"mdia", b"hdlr"])?;
        if hdlr.get(8..12) != Some(b"soun") {
            continue;
        }
        let (Some(name), Some(old)) = (names.next(), hdlr.get(24..)) else {
            continue;
        };
        if name.len() >= old.len() {
            return Err(bad("no room for the name of a track"));
        }
        let mut new = name.as_bytes().to_vec();
        new.resize(old.len(), 0);
        let place = old.as_ptr() as usize - moov.as_ptr() as usize;
        file.seek(SeekFrom::Start(at + place as u64))?;
        file.write_all(&new)?;
    }
    Ok(())
}

impl Mp4 {
    pub fn open(path: &Path) -> io::Result<Self> {
        Self::parse_file(File::open(path)?)
    }

    fn parse_file(mut file: File) -> io::Result<Self> {
        let end = file.metadata()?.len();
        let (moov, _) = index(&mut file, end)?;
        let mut c = Cursor(find(&moov, &[b"mvhd"])?);
        let v = c.version()?;
        c.take(if v == 1 { 16 } else { 8 })?;
        let movie = c.u32()?;
        let mut tracks = vec![];
        for (name, body) in boxes(&moov) {
            if &name == b"trak" {
                tracks.extend(Track::read(body, movie)?);
            }
        }
        for p in tracks.iter().flat_map(|t| &t.packets) {
            if p.offset.checked_add(p.size as u64).is_none_or(|offset| offset > end) {
                return Err(bad("a packet lies outside of the file"));
            }
        }
        Ok(Self { file, tracks })
    }

    pub fn picture(&self) -> io::Result<&Track> {
        self.tracks
            .iter()
            .find(|t| t.kind == Kind::Picture && !t.packets.is_empty())
            .ok_or_else(|| bad("no picture"))
    }

    pub fn sounds(&self) -> impl Iterator<Item = &Track> {
        self.tracks.iter().filter(|t| t.kind == Kind::Sound)
    }

    pub fn bytes(&self, p: &Packet) -> io::Result<Vec<u8>> {
        use std::os::windows::fs::FileExt;
        let mut data = vec![0; p.size as usize];
        let mut done = 0;
        while done < data.len() {
            match self.file.seek_read(&mut data[done..], p.offset + done as u64)? {
                0 => return Err(io::ErrorKind::UnexpectedEof.into()),
                n => done += n,
            }
        }
        Ok(data)
    }
}

/// A track that is going to be written
#[derive(Debug, Clone)]
pub struct NewTrack {
    pub kind: Kind,
    pub scale: u32,
    pub entry: Vec<u8>,
    pub name: String,
    pub size: (u32, u32),
    /// Ticks at the start that are decoded but not shown, such as the run-in of a sound encoder. Less than none is a wait
    /// before the first packet.
    pub skip: i64,
    /// Ticks that are shown, or everything
    pub length: Option<i64>,
}

struct Writing {
    track: NewTrack,
    /// Size, length and whether it is a key packet
    packets: Vec<(u32, u32, bool)>,
    /// Place of each run and how many packets it has
    runs: Vec<(u64, u32)>,
    waiting: Vec<u8>,
    waiting_packets: u32,
    waiting_ticks: u64,
}

/// Writes the index in front when it fits into the room kept for it, so that a player on the web can start at once.
pub struct Writer {
    file: BufWriter<File>,
    at: u64,
    /// Bytes kept free for the index
    room: usize,
    tracks: Vec<Writing>,
    checkpointed: bool,
}

impl Writer {
    /// `packets` is a guess of how many packets there will be, for the room of the index.
    pub fn create(path: &Path, tracks: Vec<NewTrack>, packets: usize) -> io::Result<Self> {
        Self::from_file(File::create(path)?, tracks, packets)
    }

    /// A manual recording must never truncate a name another process owns.
    pub fn create_new(path: &Path, tracks: Vec<NewTrack>, packets: usize) -> io::Result<Self> {
        let mut options = File::options();
        options.write(true).create_new(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            options.share_mode(1); // FILE_SHARE_READ, never concurrent write/rename
        }
        Self::from_file(options.open(path)?, tracks, packets)
    }

    fn from_file(file: File, tracks: Vec<NewTrack>, packets: usize) -> io::Result<Self> {
        let mut file = BufWriter::with_capacity(1 << 20, file);
        let ftyp = make(b"ftyp", |b| b.extend(b"isom\0\0\x02\0isomiso2avc1mp41"));
        file.write_all(&ftyp)?;
        let room = 1024 + packets * 14 + tracks.len() * 512;
        file.write_all(&make(b"free", |b| b.resize(room, 0)))?;
        // The size of the packets follows at the end.
        file.write_all(&[0, 0, 0, 1])?;
        file.write_all(b"mdat")?;
        file.write_all(&[0; 8])?;
        Ok(Self {
            file,
            at: (ftyp.len() + room + 16) as u64,
            room,
            checkpointed: false,
            tracks: tracks
                .into_iter()
                .map(|track| Writing {
                    track,
                    packets: vec![],
                    runs: vec![],
                    waiting: vec![],
                    waiting_packets: 0,
                    waiting_ticks: 0,
                })
                .collect(),
        })
    }

    /// Adds a packet that is shown for `duration` ticks of its track, right after the one before.
    pub fn write(&mut self, track: usize, data: &[u8], duration: u32, key: bool) -> io::Result<()> {
        let t = &mut self.tracks[track];
        t.packets.push((data.len() as u32, duration, key));
        t.waiting.extend_from_slice(data);
        t.waiting_packets += 1;
        t.waiting_ticks += duration as u64;
        if t.waiting_ticks as f64 >= RUN * t.track.scale as f64 {
            self.flush(track)?;
        }
        Ok(())
    }

    /// Bytes so far, without the index at the end
    pub fn written(&self) -> u64 {
        self.at + self.tracks.iter().map(|t| t.waiting.len() as u64).sum::<u64>()
    }

    fn flush(&mut self, track: usize) -> io::Result<()> {
        let t = &mut self.tracks[track];
        if t.waiting_packets > 0 {
            self.file.write_all(&t.waiting)?;
            t.runs.push((self.at, t.waiting_packets));
            self.at += t.waiting.len() as u64;
            t.waiting.clear();
            (t.waiting_packets, t.waiting_ticks) = (0, 0);
        }
        Ok(())
    }

    /// Change the visible edit for a running recording. The audio clock
    /// can start later than video and its encoder can run past the stop.
    pub fn set_edit(&mut self, track: usize, skip: i64, length: Option<i64>) {
        self.tracks[track].track.skip = skip;
        self.tracks[track].track.length = length;
    }

    /// Commit a playable index without closing a long recording. All packets
    /// flushed so far remain on disk. A later append is outside the old mdat
    /// until the next checkpoint, so recovery can trim it to the committed end.
    /// An index that does not fit the initial reservation is not overwritten.
    pub fn checkpoint(&mut self) -> io::Result<()> {
        for t in 0..self.tracks.len() {
            self.flush(t)?;
        }
        let moov = self.index();
        if moov.len() != self.room && moov.len() + 8 > self.room {
            return Err(io::Error::other("recording index no longer fits its reservation"));
        }
        self.file.flush()?;
        let start = (FTYP + self.room) as u64;
        let f = self.file.get_mut();
        f.seek(SeekFrom::Start(start + 8))?;
        f.write_all(&(self.at - start).to_be_bytes())?;
        f.seek(SeekFrom::Start(FTYP as u64))?;
        f.write_all(&moov)?;
        if self.room > moov.len() {
            f.write_all(&((self.room - moov.len()) as u32).to_be_bytes())?;
            f.write_all(b"free")?;
        }
        f.sync_data()?;
        f.seek(SeekFrom::Start(self.at))?;
        self.checkpointed = true;
        Ok(())
    }

    /// Returns the size of the file.
    pub fn finish(mut self) -> io::Result<u64> {
        for t in 0..self.tracks.len() {
            self.flush(t)?;
        }
        let moov = self.index();
        // Either it fills the room, or what stays free is a box of its own.
        let fits = moov.len() == self.room || moov.len() + 8 <= self.room;
        if !fits {
            self.file.write_all(&moov)?;
        }
        self.file.flush()?;
        let f = self.file.get_mut();
        let start = (FTYP + self.room) as u64;
        f.seek(SeekFrom::Start(start + 8))?;
        f.write_all(&(self.at - start).to_be_bytes())?;
        if !fits && self.checkpointed {
            // The final index follows mdat; otherwise the earlier front
            // checkpoint would still be the first moov found by readers.
            f.seek(SeekFrom::Start(FTYP as u64))?;
            f.write_all(&(self.room as u32).to_be_bytes())?;
            f.write_all(b"free")?;
        }
        if fits {
            f.seek(SeekFrom::Start(FTYP as u64))?;
            f.write_all(&moov)?;
            if self.room > moov.len() {
                f.write_all(&((self.room - moov.len()) as u32).to_be_bytes())?;
                f.write_all(b"free")?;
            }
        }
        f.sync_data()?;
        f.metadata().map(|m| m.len())
    }

    fn index(&self) -> Vec<u8> {
        let lengths: Vec<u64> = self
            .tracks
            .iter()
            .map(|t| {
                let all = t.packets.iter().map(|p| p.1 as i64).sum::<i64>() - t.track.skip;
                t.track.length.map_or(all, |l| l.min(all)).max(0) as u64
            })
            .collect();
        let movie = |i: usize| (lengths[i] as u128 * MOVIE as u128 / self.tracks[i].track.scale as u128) as u32;
        let longest = (0..self.tracks.len()).map(movie).max().unwrap_or(0);
        make(b"moov", |b| {
            b.extend(make(b"mvhd", |b| {
                put(b, &[0, 0, 0, MOVIE, longest, 0x10000]);
                b.extend([1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
                put(b, &MATRIX);
                put(b, &[0, 0, 0, 0, 0, 0, self.tracks.len() as u32 + 1]);
            }));
            let mut heard = false;
            for (i, t) in self.tracks.iter().enumerate() {
                // Players play one sound track by themselves: the first.
                let second = t.track.kind == Kind::Sound && std::mem::replace(&mut heard, true);
                b.extend(t.index(i as u32 + 1, movie(i), !second || t.track.kind == Kind::Picture));
            }
        })
    }
}

/// Trims any bytes appended after a committed front checkpoint. Does not
/// modify a normal completed file whose moov is after mdat. The caller first
/// checks the indexed picture/packet bounds; only its own manual partials use this.
pub fn recover_checkpoint(path: &Path) -> io::Result<()> {
    let mut options = File::options();
    options.read(true).write(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.share_mode(0).custom_flags(0x0020_0000); // Exclusive, FILE_FLAG_OPEN_REPARSE_POINT.
    }
    let file = options.open(path)?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // Never follow a swapped symlink/reparse point, even after a folder
        // entry was already checked by the recovery scanner.
        if file.metadata()?.file_attributes() & 0x400 != 0 {
            return Err(bad("recording checkpoint is a reparse point"));
        }
    }
    let clip = Mp4::parse_file(file)?;
    if clip.picture()?.packets.first().is_none_or(|p| !p.key) {
        return Err(bad("recording checkpoint has no key picture"));
    }
    let packets = clip.tracks.into_iter().flat_map(|t| t.packets).collect::<Vec<_>>();
    let mut file = clip.file;
    let end = file.metadata()?.len();
    let mut at = 0u64;
    let mut indexed = false;
    while at + 8 <= end {
        file.seek(SeekFrom::Start(at))?;
        let mut header = [0u8; 8];
        file.read_exact(&mut header)?;
        let mut size = u32::from_be_bytes(header[..4].try_into().unwrap()) as u64;
        let mut head = 8;
        if size == 1 {
            let mut extended = [0u8; 8];
            file.read_exact(&mut extended)?;
            size = u64::from_be_bytes(extended);
            head = 16;
        }
        if size < head || size > end - at {
            return Err(bad("invalid recording checkpoint"));
        }
        match &header[4..8] {
            b"moov" => indexed = true,
            b"mdat" if indexed => {
                // The crash may have happened after the header grew but
                // before the front moov was replaced. Its actual committed
                // index, not the newer length field, defines the safe end.
                let first = at + head;
                let mut committed = first;
                for packet in &packets {
                    let last = packet
                        .offset
                        .checked_add(packet.size as u64)
                        .ok_or_else(|| bad("recording packet offset overflow"))?;
                    if packet.offset < first || last > at + size {
                        return Err(bad("recording packet outside committed media"));
                    }
                    committed = committed.max(last);
                }
                let new_size = committed - at;
                if head == 16 {
                    file.seek(SeekFrom::Start(at + 8))?;
                    file.write_all(&new_size.to_be_bytes())?;
                } else {
                    let new_size = u32::try_from(new_size).map_err(|_| bad("recording media length overflow"))?;
                    file.seek(SeekFrom::Start(at))?;
                    file.write_all(&new_size.to_be_bytes())?;
                }
                if committed < end {
                    file.set_len(committed)?;
                }
                file.sync_data()?;
                return Ok(());
            }
            b"mdat" => return Ok(()),
            _ => {}
        }
        at += size;
    }
    Err(bad("recording checkpoint has no media"))
}

#[cfg(test)]
#[path = "mp4_checkpoint_tests.rs"]
mod checkpoint_tests;

const MATRIX: [u32; 9] = [0x10000, 0, 0, 0, 0x10000, 0, 0, 0, 0x4000_0000];
const FTYP: usize = 32;

impl Writing {
    fn index(&self, id: u32, length: u32, on: bool) -> Vec<u8> {
        let t = &self.track;
        let sound = t.kind == Kind::Sound;
        let ticks: u64 = self.packets.iter().map(|p| p.1 as u64).sum();
        make(b"trak", |b| {
            b.extend(make(b"tkhd", |b| {
                put(b, &[if on { 3 } else { 2 }, 0, 0, id, 0, length, 0, 0]);
                b.extend([0, 0, 0, sound as u8, sound as u8, 0, 0, 0]);
                put(b, &MATRIX);
                put(b, &[t.size.0 << 16, t.size.1 << 16]);
            }));
            b.extend(make(b"edts", |b| {
                let wait = ((-t.skip).max(0) as u64 * MOVIE as u64 / t.scale as u64) as u32;
                b.extend(make(b"elst", |b| match wait {
                    0 => put(b, &[0, 1, length, t.skip.max(0) as u32, 0x10000]),
                    _ => put(b, &[0, 2, wait, u32::MAX, 0x10000, length.saturating_sub(wait), 0, 0x10000]),
                }));
            }));
            b.extend(make(b"mdia", |b| {
                b.extend(make(b"mdhd", |b| {
                    put(b, &[1 << 24]);
                    for n in [0, 0] {
                        b.extend(u64::to_be_bytes(n));
                    }
                    put(b, &[t.scale]);
                    b.extend(ticks.to_be_bytes());
                    put(b, &[0x55c4_0000]); // no language
                }));
                b.extend(make(b"hdlr", |b| {
                    put(b, &[0, 0]);
                    b.extend(if sound { b"soun" } else { b"vide" });
                    put(b, &[0, 0, 0]);
                    b.extend(t.name.as_bytes());
                    b.push(0);
                }));
                b.extend(make(b"minf", |b| {
                    b.extend(if sound {
                        make(b"smhd", |b| put(b, &[0, 0]))
                    } else {
                        make(b"vmhd", |b| put(b, &[1, 0, 0]))
                    });
                    b.extend(make(b"dinf", |b| {
                        b.extend(make(b"dref", |b| {
                            put(b, &[0, 1]);
                            b.extend(make(b"url ", |b| put(b, &[1])));
                        }));
                    }));
                    b.extend(make(b"stbl", |b| self.table(b)));
                }));
            }));
        })
    }

    fn table(&self, b: &mut Vec<u8>) {
        b.extend(make(b"stsd", |b| {
            put(b, &[0, 1]);
            b.extend(&self.track.entry);
        }));
        let mut times: Vec<(u32, u32)> = vec![];
        for p in &self.packets {
            match times.last_mut() {
                Some(t) if t.1 == p.1 => t.0 += 1,
                _ => times.push((1, p.1)),
            }
        }
        b.extend(make(b"stts", |b| {
            put(b, &[0, times.len() as u32]);
            times.iter().for_each(|t| put(b, &[t.0, t.1]));
        }));
        if self.packets.iter().any(|p| !p.2) {
            let keys: Vec<u32> = (1..).zip(&self.packets).filter(|(_, p)| p.2).map(|(i, _)| i).collect();
            b.extend(make(b"stss", |b| {
                put(b, &[0, keys.len() as u32]);
                put(b, &keys);
            }));
        }
        let mut runs: Vec<(u32, u32)> = vec![];
        for (i, r) in (1..).zip(&self.runs) {
            if runs.last().is_none_or(|l| l.1 != r.1) {
                runs.push((i, r.1));
            }
        }
        b.extend(make(b"stsc", |b| {
            put(b, &[0, runs.len() as u32]);
            runs.iter().for_each(|r| put(b, &[r.0, r.1, 1]));
        }));
        b.extend(make(b"stsz", |b| {
            put(b, &[0, 0, self.packets.len() as u32]);
            self.packets.iter().for_each(|p| put(b, &[p.0]));
        }));
        if self.runs.last().is_some_and(|r| r.0 > u32::MAX as u64) {
            b.extend(make(b"co64", |b| {
                put(b, &[0, self.runs.len() as u32]);
                self.runs.iter().for_each(|r| b.extend(r.0.to_be_bytes()));
            }));
        } else {
            b.extend(make(b"stco", |b| {
                put(b, &[0, self.runs.len() as u32]);
                self.runs.iter().for_each(|r| put(b, &[r.0 as u32]));
            }));
        }
    }
}

pub(crate) fn make(name: &[u8; 4], fill: impl FnOnce(&mut Vec<u8>)) -> Vec<u8> {
    let mut b = vec![0; 4];
    b.extend(name);
    fill(&mut b);
    let size = b.len() as u32;
    b[..4].copy_from_slice(&size.to_be_bytes());
    b
}

fn put(b: &mut Vec<u8>, numbers: &[u32]) {
    numbers.iter().for_each(|n| b.extend(n.to_be_bytes()));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(name: &str, guess: usize) -> (std::path::PathBuf, Mp4) {
        let path = std::env::temp_dir().join(format!("rustysteel-mp4-{name}-{}.mp4", std::process::id()));
        let entry = |n: usize| make(b"test", |b| b.resize(n, 7));
        let track = |kind, scale, skip, length, name: &str| NewTrack {
            kind,
            scale,
            entry: entry(80),
            name: name.into(),
            size: (0, 0),
            skip,
            length,
        };
        let tracks = vec![
            track(Kind::Picture, 90_000, 0, None, "Video"),
            track(Kind::Sound, 48_000, 1024, Some(48_000), "Game"),
            track(Kind::Sound, 48_000, 0, None, "Chat"),
        ];
        let mut w = Writer::create(&path, tracks, guess).unwrap();
        for i in 0..90u32 {
            // The 41st picture stays for longer, as in a clip with missing frames.
            w.write(0, &vec![i as u8; 100 + i as usize], if i == 40 { 4500 } else { 1500 }, i % 30 == 0)
                .unwrap();
            for t in [1, 2] {
                w.write(t, &[t as u8; 9], 1024, true).unwrap();
            }
        }
        assert_eq!(w.finish().unwrap(), std::fs::metadata(&path).unwrap().len());
        let m = Mp4::open(&path).unwrap();
        (path, m)
    }

    #[test]
    fn what_was_written_is_read_back() {
        for (name, guess) in [("front", 270), ("end", 0)] {
            let (path, m) = write(name, guess);
            let v = m.picture().unwrap();
            assert_eq!((v.packets.len(), v.scale, v.name.as_str(), &v.codec()), (90, 90_000, "Video", b"test"));
            assert_eq!(v.length(), SECOND * 92 / 60 - 1); // rounded down
            assert_eq!(v.shown(&v.packets[41]), SECOND * 43 / 60);
            for (i, p) in v.packets.iter().enumerate() {
                assert_eq!(p.key, i % 30 == 0);
                assert_eq!(m.bytes(p).unwrap(), vec![i as u8; 100 + i]);
            }
            let s: Vec<_> = m.sounds().collect();
            assert_eq!((s[0].name.as_str(), s[0].start, s[1].start), ("Game", 1024, 0));
            assert_eq!(m.bytes(&s[1].packets[89]).unwrap(), [2; 9]);
            let bytes = std::fs::read(&path).unwrap();
            assert_eq!(&bytes[36..40] == b"moov", guess > 0);
            std::fs::remove_file(path).unwrap();
        }
    }

    #[test]
    fn sounds_get_names_in_place() {
        for guess in [270, 0] {
            let (path, _) = write(&format!("names{guess}"), guess);
            let size = std::fs::metadata(&path).unwrap().len();
            name_sounds(&path, &["Mic", "Aux"]).unwrap();
            assert!(name_sounds(&path, &["Much longer"]).is_err());
            let m = Mp4::open(&path).unwrap();
            assert_eq!(m.sounds().map(|t| t.name.as_str()).collect::<Vec<_>>(), ["Mic", "Aux"]);
            assert_eq!(m.picture().unwrap().name, "Video");
            drop(m);
            assert_eq!(std::fs::metadata(&path).unwrap().len(), size);
            std::fs::remove_file(path).unwrap();
        }
    }

    #[test]
    fn broken_files_are_errors() {
        let (path, _) = write("broken", 270);
        let whole = std::fs::read(&path).unwrap();
        let open = |data: &[u8]| {
            std::fs::write(&path, data).unwrap();
            Mp4::open(&path)
        };
        for cut in [0, 7, 40, 500, whole.len() - 1] {
            assert!(open(&whole[..cut]).is_err(), "cut at {cut}");
        }
        // Any one byte of the index can be wrong: an error or another clip, never a crash.
        for i in (36..2000).step_by(5) {
            let mut data = whole.clone();
            data[i] ^= 0xff;
            let _ = open(&data);
        }
        std::fs::remove_file(path).unwrap();
    }
}
