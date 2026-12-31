//! Records one window or screen: scaling and encoding on the GPU. Frames never leave it.
use crate::{
    clock,
    eye::{Eye, Look},
    game::ScreenGuard,
    media,
    rhythm::Rhythm,
    ring::{Budget, PictureError, Ring},
    source::{Source, Target, Turned},
};
use rustysteel_common::{config::Capture, games::Game as Profile, log};
use rustysteel_media::{
    export::whole,
    gpu::{self, Codec, Encoding, Path, Rate, Scaler},
    live::Encoder,
    mf::Packet,
};
use std::{
    sync::{
        atomic::{AtomicBool, AtomicU32, Ordering::Relaxed},
        mpsc, Arc, Mutex,
    },
    time::Duration,
};
use windows::{
    core::{Error, Result},
    Win32::{
        Foundation::{E_FAIL, RECT},
        UI::WindowsAndMessaging::GetForegroundWindow,
    },
};

/// Textures given to the encoder in turn. It holds a few at a time.
const SURFACES: usize = 8;

/// Seconds between two reports of what was repeated
const TELL: i64 = 60;

/// A window that has had another size for this long keeps it.
const RESIZED: i64 = 2 * clock::SECOND;

/// Output size for a source: the wanted height, the source's shape, even numbers, never larger than the source or `widest`.
pub fn output_size(w: i32, h: i32, height: u32, widest: u32) -> (u32, u32) {
    let (w, h) = (w.max(2) as u32, h.max(2) as u32);
    let fits = (widest as u64 * h as u64 / w as u64) as u32;
    let oh = height.min(h).min(fits) & !1;
    let ow = ((w as u64 * oh as u64 + h as u64) / (2 * h as u64)) as u32 * 2; // nearest even
    (ow.max(2), oh.max(2))
}

/// Packets on their way from the encoder to the ring. Its memory is used again for every picture.
struct Batch {
    packets: Vec<Packet>,
    bytes: usize,
    /// Most packets and bytes
    most: (usize, usize),
    /// There were more, and they were left out. The recording has to end then.
    over: bool,
}

impl Batch {
    fn new(budget: &Budget) -> Self {
        Self {
            packets: vec![],
            bytes: 0,
            most: budget.batch(),
            over: false,
        }
    }

    fn take(&mut self, p: Packet) {
        let bytes = self.bytes.saturating_add(p.data.len());
        if self.over || self.packets.len() >= self.most.0 || bytes > self.most.1 {
            self.over = true;
            return;
        }
        self.bytes = bytes;
        self.packets.push(p);
    }
}

/// Report readiness only once a decodable keyframe is actually in the rolling ring.
fn buffer_packets(ring: &mut Ring, batch: &mut Batch, budget: &Budget, sent: bool) -> std::result::Result<bool, PictureError> {
    let ready = !sent && batch.packets.iter().any(|p| p.key);
    batch.bytes = 0;
    for p in batch.packets.drain(..) {
        ring.push_picture(&p, budget)?;
    }
    if batch.over {
        return Err(PictureError::OverBudget);
    }
    Ok(ready)
}

/// What to do when the graphics card refused a picture
#[derive(Debug, PartialEq, Eq)]
enum Refusal {
    /// The last good picture goes in once more.
    Repeat,
    /// There is no good picture yet, and an empty surface must not be encoded.
    Skip,
    /// It has gone on for too long.
    End,
}

/// `used` pictures were good so far, and the last `refused` ones were not.
fn refusal(used: usize, refused: u32, fps: u32) -> Refusal {
    if refused > 2 * fps {
        Refusal::End
    } else if used == 0 {
        Refusal::Skip
    } else {
        Refusal::Repeat
    }
}

/// Sizes that differ by less than one part in a hundred. Some games lose a line when another window comes to the front, and
/// that is no reason to start again and forget the last minute.
fn alike(a: (u32, u32), b: (u32, u32)) -> bool {
    let near = |a: u32, b: u32| a.abs_diff(b) * 100 <= b;
    near(a.0, b.0) && near(a.1, b.1)
}

/// An eligible foreground HWND and its focus session. Only mixed-mode HUD
/// reading needs this small shared state.
pub type HudScope = Arc<Mutex<Option<(isize, u32)>>>;

/// What a recording needs besides the picture
pub struct Job {
    pub target: Target,
    pub cfg: Capture,
    pub profiles: Vec<Profile>,
    pub ring: Arc<Mutex<Ring>>,
    pub stop: Arc<AtomicBool>,
    /// Changes as long as the recording goes on
    pub beat: Arc<AtomicU32>,
    /// Gets the encoder's output type once it is known.
    pub ready: mpsc::Sender<media::Type>,
    /// Gets the part of the picture that shows what happened, a few times a second, while the flag is set.
    pub look: Option<mpsc::SyncSender<Look>>,
    /// Mixed mode only: eligible fullscreen Valorant HWND and focus session.
    pub look_scope: Option<HudScope>,
    /// A blocked foreground program ends a screen buffer before encoding it.
    pub excluded: Arc<AtomicBool>,
}

/// Records until `stop` is set or the window closes. The result hears when Windows has ended the capture, which can take for ever.
pub fn record(job: &Job) -> Result<mpsc::Receiver<()>> {
    let (cfg, stop) = (&job.cfg, &job.stop);
    let continuous = cfg.games && cfg.desktop;
    let screen = matches!(job.target, Target::Screen(_));
    let mut screen_guard = ScreenGuard::new();
    let already_closed = || {
        let (tx, rx) = mpsc::channel();
        let _ = tx.send(());
        rx
    };
    if stop.load(Relaxed) {
        return Ok(already_closed());
    }
    // SAFETY: every object is created and used on this thread, except the frame pool, which is free threaded.
    unsafe {
        let (dev, ctx) = gpu::device()?;
        if stop.load(Relaxed) {
            return Ok(already_closed());
        }
        let mut source = Source::open(&dev, &job.target, cfg)?;
        if stop.load(Relaxed) {
            let closed = source.close();
            std::mem::forget((dev, ctx));
            return Ok(closed);
        }
        let (w, h) = source.size();
        // What the encoders can do at most
        let widest = if matches!(cfg.codec.as_str(), "hevc" | "av1") { 8192 } else { 4096 };
        let wanted = |w, h| match output_size(w, h, cfg.height, widest) {
            size if cfg.codec == "av1" => whole(size),
            size => size,
        };
        let out = wanted(w, h);
        log!("source {w}x{h}, recording {}x{} at {} fps, {}", out.0, out.1, cfg.fps, cfg.codec);

        let encoding = Encoding {
            codec: match cfg.codec.as_str() {
                "hevc" => Codec::Hevc,
                "av1" => Codec::Av1,
                _ => Codec::H264,
            },
            size: out,
            fps: (cfg.fps, 1),
            kbps: cfg.bitrate_kbps,
            key_every: cfg.fps, // a key frame every second, so clips start close to where they should
            rate: Rate::Live,
            high: true,
        };
        // For comparing the two, and for a driver with a bad day
        let plain = std::env::var_os("RUSTYSTEEL_ENCODER").is_some_and(|v| v == "windows");
        let mut enc = Encoder::new(&dev, &encoding, plain, |e| log!("{e}"))?;
        log!("the encoder of {}", enc.name());
        let scaler = Scaler::new(&dev, &ctx)?;
        let mut path: Option<(Path, RECT, Turned)> = None;
        let mut resized: Option<i64> = None;
        let mut eye = job.look.clone().map(|to| Eye::new(&dev, &ctx, to));
        let surfaces = (0..SURFACES).map(|_| gpu::surface(&dev, out)).collect::<Result<Vec<_>>>()?;

        let origin = clock::now();
        let due = |tick: i64| origin + tick * clock::SECOND / cfg.fps as i64;
        let mut refused = 0;
        let mut rhythm = Rhythm::new(cfg.fps);
        let budget = Budget::new(cfg.bitrate_kbps, cfg.fps);
        let mut batch = Batch::new(&budget);
        let mut failed: Option<PictureError> = None;
        let (mut tick, mut told, mut used, mut late, mut still, mut sent) = (0i64, 0i64, 0usize, 0i64, 0i64, false);
        while !stop.load(Relaxed) && !job.target.gone() {
            if screen && screen_guard.blocked(cfg, &job.profiles) {
                job.excluded.store(true, Relaxed);
                break;
            }
            job.beat.fetch_add(1, Relaxed);
            let ahead = due(tick) - clock::now();
            if ahead > 0 {
                std::thread::sleep(Duration::from_nanos(ahead as u64 * 100));
            } else {
                // Behind by more than a frame: leave the missed ones out rather than bunch them up.
                let missed = -ahead * cfg.fps as i64 / clock::SECOND;
                tick += missed;
                late += missed;
            }
            enc.collect(|p| batch.take(p))?;
            enc.below(SURFACES - 1, |p| batch.take(p))?;
            // The wait for the next picture or for the encoder can be long.
            if stop.load(Relaxed) {
                break;
            }
            let mut image = source.next()?;
            while image.is_none() && used == 0 && !stop.load(Relaxed) && !job.target.gone() {
                job.beat.fetch_add(1, Relaxed);
                std::thread::sleep(Duration::from_millis(5)); // a still window sends its first frame late
                if stop.load(Relaxed) {
                    break;
                }
                image = source.next()?;
                tick = tick.max((clock::now() - origin) * cfg.fps as i64 / clock::SECOND);
            }
            rhythm.step(image.as_ref().map(|i| i.gap));
            if tick - told >= TELL * cfg.fps as i64 {
                told = tick;
                if let Some(t) = rhythm.tell() {
                    log!("{t}");
                }
            }
            if screen && screen_guard.blocked(cfg, &job.profiles) {
                job.excluded.store(true, Relaxed);
                break;
            }
            if stop.load(Relaxed) {
                break;
            }
            if let Some(i) = &image {
                let size = ((i.part.right - i.part.left) as u32, (i.part.bottom - i.part.top) as u32);
                // The size in the file cannot change, so a new recording is needed.
                let same = alike(wanted(size.0 as i32, size.1 as i32), out);
                if same {
                    resized = None;
                } else if !continuous && clock::now() - *resized.get_or_insert_with(clock::now) > RESIZED {
                    log!("the picture is {}x{} now, so another recording has to start", size.0, size.1);
                    break;
                }
                if path.as_ref().is_none_or(|p| (p.1, p.2) != (i.part, i.turned)) {
                    // Filled when it nearly fits, because a black line at the edge would be seen.
                    let all = RECT {
                        left: 0,
                        top: 0,
                        right: out.0 as i32,
                        bottom: out.1 as i32,
                    };
                    let to = if same { all } else { gpu::fit(size, out) };
                    let way = |to| i.way(&scaler, &i.part, &to, (out, gpu::VIDEO), cfg.fps);
                    path = way(to).or_else(|_| way(gpu::fit(size, out))).map(|p| (p, i.part, i.turned)).map_or_else(
                        |e| {
                            log!("no way for {:?} at {}x{}: {e}", i.part, size.0, size.1);
                            None
                        },
                        Some,
                    );
                }
                // One picture that the graphics card refuses, as while a window changes, is no reason to lose the last minute.
                let mut skip = false;
                let next = (used + 1) % SURFACES;
                let done = path.as_ref().map(|(p, ..)| scaler.run(p, (&i.texture, 0), (&surfaces[next], 0)));
                match done {
                    Some(Ok(())) => {
                        (used, refused) = (used + 1, 0);
                        let hud_session = match &job.look_scope {
                            Some(scope) => scope
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .filter(|(window, _)| GetForegroundWindow().0 as isize == *window)
                                .map(|(_, session)| session),
                            None => Some(0),
                        };
                        if let Some(Err(e)) = eye.as_mut().zip(hud_session).map(|(e, session)| e.look(&scaler, i, session)) {
                            log!("the screen cannot be read: {e}");
                            eye = None;
                        }
                    }
                    other => {
                        if let (0, Some(Err(e))) = (refused, &other) {
                            log!("picture {:?} at {}x{} left out: {e}", i.part, size.0, size.1);
                        }
                        refused += 1;
                        path = None;
                        match refusal(used, refused, cfg.fps) {
                            Refusal::Repeat => still += 1,
                            Refusal::Skip => skip = true,
                            Refusal::End => break,
                        }
                    }
                }
                source.done();
                if skip {
                    tick += 1; // the next try comes when the next picture is due
                    continue;
                }
            } else if used == 0 {
                break;
            } else {
                still += 1; // nothing new, so the last picture goes in once more
            }
            if stop.load(Relaxed) {
                break;
            }
            enc.give(&surfaces[used % SURFACES], due(tick), |p| batch.take(p))?;
            tick += 1;
            let ready = buffer_packets(&mut job.ring.lock().unwrap_or_else(|e| e.into_inner()), &mut batch, &budget, sent);
            match ready {
                Ok(true) => {
                    sent = true;
                    let _ = job.ready.send(media::Type(enc.kind()?));
                }
                Ok(false) => {}
                Err(e) => {
                    failed = Some(e);
                    break;
                }
            }
        }
        // Pictures from before the stop that the encoder has already given back still belong to the clip.
        if failed.is_none() && !job.excluded.load(Relaxed) {
            failed = buffer_packets(&mut job.ring.lock().unwrap_or_else(|e| e.into_inner()), &mut batch, &budget, sent).err();
        }
        if let Some(t) = rhythm.tell() {
            log!("{t}");
        }
        log!("recorded {tick} frames, left out {late}, repeated {still}");
        // This process ends after each recording. Releasing these can hang in the driver when the window is gone,
        // so they are left for Windows to clean up. Only the capture is ended by hand, for the sake of Windows' own service.
        let closed = source.close();
        std::mem::forget((enc, scaler, path, eye, surfaces, dev, ctx));
        match failed {
            Some(e) => Err(Error::new(E_FAIL, e.to_string())),
            None => Ok(closed),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn readiness_waits_for_buffered_keyframe() {
        let packet = |time, key| Packet {
            data: Arc::from([1u8]),
            time,
            duration: 1,
            key,
        };
        let mut ring = Ring::new(60, 32);
        let budget = Budget::new(1_000, 15);
        let mut batch = Batch::new(&budget);
        let mut buffer = |p: Option<Packet>, sent| {
            p.into_iter().for_each(|p| batch.take(p));
            buffer_packets(&mut ring, &mut batch, &budget, sent).unwrap()
        };
        assert!(!buffer(None, false));
        assert!(!buffer(Some(packet(1, false)), false));
        assert!(!buffer(Some(packet(2, false)), false));
        assert!(buffer(Some(packet(3, true)), false));
        assert!(!buffer(Some(packet(4, true)), true));
        assert_eq!(ring.since(1)[0].time(), 3);
        assert!(ring.since(1)[0].key());
    }

    #[test]
    fn a_driver_that_never_stops_giving_is_cut_off() {
        let budget = Budget::new(1_000, 15);
        let mut batch = Batch::new(&budget);
        let most = budget.batch().0;
        for time in 0..2 * most as i64 {
            batch.take(Packet {
                data: Arc::from([1u8]),
                time,
                duration: 1,
                key: true,
            });
        }
        assert_eq!(batch.packets.len(), most);
        let mut ring = Ring::new(60 * clock::SECOND, 32);
        assert_eq!(buffer_packets(&mut ring, &mut batch, &budget, false), Err(PictureError::OverBudget));
        assert_eq!(ring.since(0).len(), most);
    }

    #[test]
    fn a_refused_picture_never_sends_an_empty_surface() {
        assert_eq!(refusal(0, 1, 60), Refusal::Skip);
        assert_eq!(refusal(0, 120, 60), Refusal::Skip);
        assert_eq!(refusal(0, 121, 60), Refusal::End);
        assert_eq!(refusal(1, 1, 60), Refusal::Repeat);
        assert_eq!(refusal(1, 121, 60), Refusal::End);
    }

    #[test]
    fn output_keeps_the_shape_and_never_enlarges() {
        let size = |w, h| output_size(w, h, 1080, 4096);
        assert_eq!(size(2560, 1440), (1920, 1080));
        assert_eq!(size(3440, 1440), (2580, 1080));
        assert_eq!(size(1280, 720), (1280, 720));
        assert_eq!(size(1281, 721), (1280, 720));
        assert_eq!(size(1440, 1080), (1440, 1080));
        assert_eq!(output_size(5120, 1440, 1440, 4096), (4096, 1152));
    }

    #[test]
    fn a_lost_line_is_not_another_size() {
        let size = |w, h| output_size(w, h, 1080, 4096);
        assert!(alike(size(2560, 1439), size(2560, 1440)));
        assert!(alike(size(1920, 1079), size(1920, 1080)));
        assert!(!alike(size(1920, 1200), size(2560, 1440)));
        assert!(!alike(size(1280, 720), size(1920, 1080)));
    }
}
