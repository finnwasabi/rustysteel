//! Plays the soundboard: into the microphone while a program records from it, and to the user. Both have a clock of their own, so
//! each reads the sound at its own place.
use crate::{
    device::{self, Choice, Com},
    engine::{client, format, lock, CONVERT, RATE},
};
use rustysteel_common::log;
use std::{
    sync::{
        atomic::{AtomicBool, AtomicU32, Ordering::Relaxed},
        Arc, Mutex,
    },
    time::Duration,
};
use windows::{
    core::Result,
    Win32::Media::Audio::{IAudioRenderClient, AUDCLNT_SHAREMODE_SHARED},
};

pub type Sound = Arc<Vec<[i16; 2]>>;

/// Frames that a sound takes to go when it is stopped: 15 ms
const FADE: usize = 720;
/// Frames queued for the user
const LEAD: usize = 1920;
/// Sounds at the same time. More is only noise.
const MOST: usize = 16;

struct Playing {
    id: Arc<str>,
    sound: Sound,
    at: usize,
    gain: f32,
    /// Frames that are left of the fade, when it is stopped
    end: Option<usize>,
}

impl Playing {
    fn over(&self) -> bool {
        self.at >= self.sound.len() || self.end == Some(0)
    }
}

/// What one listener hears.
#[derive(Default)]
pub struct Queue {
    list: Mutex<Vec<Playing>>,
    /// Something is in the list. Spares the lock.
    busy: AtomicBool,
    /// f32 bits
    gain: AtomicU32,
}

impl Queue {
    pub fn set_gain(&self, gain: f32) {
        self.gain.store(gain.to_bits(), Relaxed);
    }

    fn add(&self, id: &str, sound: Sound, gain: f32) {
        let new = Playing {
            id: id.into(),
            sound,
            at: 0,
            gain,
            end: None,
        };
        let mut gone = Vec::with_capacity(MOST);
        let mut list = lock(&self.list);
        gone.extend(list.extract_if(.., |p| p.over()));
        if list.len() == MOST {
            gone.push(list.remove(0));
        }
        list.push(new);
        self.busy.store(true, Relaxed);
        drop(list); // before `gone` is freed, which takes long
    }

    /// Lets a sound go, or all of them.
    fn stop(&self, id: Option<&str>) {
        for p in lock(&self.list).iter_mut().filter(|p| id.is_none_or(|id| *p.id == *id)) {
            p.end.get_or_insert(FADE);
        }
    }

    /// Frees what has ended. The sound threads leave that to others.
    pub fn tidy(&self) {
        let mut gone = Vec::with_capacity(MOST);
        gone.extend(lock(&self.list).extract_if(.., |p| p.over()));
    }

    pub fn busy(&self) -> bool {
        self.busy.load(Relaxed)
    }

    /// Forgets everything at once, for a listener that begins.
    pub fn clear(&self) {
        let mut list = lock(&self.list);
        let gone = std::mem::take(&mut *list);
        self.busy.store(false, Relaxed);
        drop(list);
        drop(gone);
    }

    /// What plays, with how far it is from 0 to 1
    fn now(&self) -> Vec<(String, f32)> {
        let mut all: Vec<(Arc<str>, f32)> = Vec::with_capacity(MOST);
        let list = lock(&self.list);
        let playing = list.iter().filter(|p| !p.over() && p.end.is_none());
        all.extend(playing.map(|p| (p.id.clone(), p.at as f32 / p.sound.len() as f32)));
        drop(list);
        all.into_iter().map(|(id, at)| (id.to_string(), at)).collect()
    }

    /// Adds the next frames to `out`, for one channel or two. True when there was something. Never waits and never frees memory, so it
    /// is fit for a sound thread.
    pub fn mix<const N: usize>(&self, out: &mut [[f32; N]]) -> bool {
        if !self.busy.load(Relaxed) {
            return false;
        }
        // Held only for a moment: nobody frees memory under this lock.
        let Ok(mut list) = self.list.try_lock() else { return true };
        let all = f32::from_bits(self.gain.load(Relaxed)) / 32768.0;
        let mut left = false;
        for p in list.iter_mut().filter(|p| !p.over()) {
            let gain = p.gain * all;
            for (o, x) in out.iter_mut().zip(&p.sound[p.at..]) {
                let fade = match &mut p.end {
                    Some(0) => break,
                    Some(n) => {
                        *n -= 1;
                        *n as f32 / FADE as f32
                    }
                    None => 1.0,
                };
                let x = x.map(|v| v as f32 * gain * fade);
                match N {
                    1 => o[0] += (x[0] + x[1]) * 0.5,
                    _ => {
                        o[0] += x[0];
                        o[1] += x[1];
                    }
                }
            }
            p.at += out.len();
            left |= !p.over();
        }
        self.busy.store(left, Relaxed);
        true
    }
}

/// Holds the peaks of a voice and sounds together without a click. What is quiet enough stays as it is.
pub fn soften(v: f32) -> f32 {
    const KNEE: f32 = 0.8;
    if v.abs() <= KNEE {
        return v;
    }
    let most = 0.98 - KNEE;
    (KNEE + most * ((v.abs() - KNEE) / most).tanh()).copysign(v)
}

#[derive(Default)]
struct Shared {
    /// What the user hears
    own: Queue,
    outputs: Mutex<Choice>,
    /// They have changed, so another device may be right now.
    moved: AtomicBool,
    /// The thread for `own` is there. Only changed under the lock.
    runs: Mutex<bool>,
    stop: AtomicBool,
}

#[derive(Default)]
pub struct Board {
    shared: Arc<Shared>,
}

impl Board {
    /// A board whose `own` queue is not driven by an audio output thread, for deterministic tests.
    pub fn silent() -> Self {
        let board = Self::default();
        *lock(&board.shared.runs) = true;
        board
    }

    pub fn own(&self) -> &Queue {
        &self.shared.own
    }

    pub fn set(&self, outputs: Choice, gain: f32) {
        let before = std::mem::replace(&mut *lock(&self.shared.outputs), outputs.clone());
        if before != outputs {
            self.shared.moved.store(true, Relaxed);
        }
        self.shared.own.set_gain(gain);
    }

    pub fn set_gain(&self, gain: f32) {
        self.shared.own.set_gain(gain);
    }

    /// `mic` is the microphone when a program records from it. `heard` is false when the user hears that anyway.
    pub fn play(&self, id: &str, sound: Vec<[i16; 2]>, gain: f32, mic: Option<&Queue>, heard: bool) {
        let sound = Arc::new(sound);
        if let Some(q) = mic {
            q.add(id, sound.clone(), gain);
        }
        if !heard {
            return;
        }
        let mut runs = lock(&self.shared.runs);
        self.shared.own.add(id, sound, gain);
        if !std::mem::replace(&mut *runs, true) {
            let s = self.shared.clone();
            rustysteel_common::named("soundboard", move || {
                if let Err(e) = listen(&s) {
                    log!("soundboard: {e}");
                    let mut runs = lock(&s.runs);
                    s.own.clear();
                    *runs = false;
                }
            });
        }
    }

    pub fn stop(&self, id: Option<&str>, mic: Option<&Queue>) {
        self.shared.own.stop(id);
        if let Some(q) = mic {
            q.stop(id);
        }
    }

    pub fn tidy(&self) {
        self.shared.own.tidy();
    }

    /// What plays, with how far it is from 0 to 1
    pub fn now(&self, mic: Option<&Queue>) -> Vec<(String, f32)> {
        let mut all = self.shared.own.now();
        for p in mic.map(Queue::now).unwrap_or_default() {
            if !all.iter().any(|a| a.0 == p.0) {
                all.push(p);
            }
        }
        all
    }
}

impl Drop for Board {
    fn drop(&mut self) {
        self.shared.stop.store(true, Relaxed);
    }
}

/// Devices in a row that may fail before the sounds end
const TRIES: u32 = 10;

/// Plays to the user until nothing is left, always on the device that is the right one then.
fn listen(shared: &Shared) -> Result<()> {
    let _com = Com::new()?;
    let mut watch = device::Watch::new()?;
    let pick = || -> Result<Option<String>> { Ok(device::pick(&device::list()?, &lock(&shared.outputs)).map(|d| d.id.clone())) };
    let mut failed = 0;
    loop {
        shared.moved.store(false, Relaxed);
        watch.changed();
        let Some(id) = pick()? else { break };
        let done = listen_on(shared, &id, || {
            // The device plays on when Windows has no answer. Without a device at all the next round ends this.
            shared.moved.swap(false, Relaxed) | watch.changed() && pick().is_ok_and(|next| next.as_ref() != Some(&id))
        });
        match done {
            Ok(true) => return Ok(()),
            Ok(false) => failed = 0,
            // A device that was unplugged, or one that is not ready yet
            Err(e) if failed == TRIES => return Err(e),
            Err(_) => {
                failed += 1;
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    }
    let mut runs = lock(&shared.runs);
    shared.own.clear();
    *runs = false;
    Ok(())
}

/// The same on one device. False when `moved` said that it has to be another one from now on.
fn listen_on(shared: &Shared, id: &str, mut moved: impl FnMut() -> bool) -> Result<bool> {
    let c = client(id)?;
    // SAFETY: the format lives through the call, the client is initialised once, and each buffer has as many frames as asked for and
    // is not used after its release.
    unsafe {
        c.Initialize(AUDCLNT_SHAREMODE_SHARED, CONVERT, 1_000_000, 0, &format(2).Format, None)?;
        let buffer: IAudioRenderClient = c.GetService()?;
        let size = LEAD.min(c.GetBufferSize()? as usize);
        let mut started = false;
        loop {
            let queued = c.GetCurrentPadding()? as usize;
            let free = size.saturating_sub(queued);
            let mut more = false;
            if free > 0 {
                let b = buffer.GetBuffer(free as u32)?;
                let b = std::slice::from_raw_parts_mut(b as *mut [f32; 2], free);
                b.fill([0.0; 2]);
                more = shared.own.mix(b);
                b.iter_mut().for_each(|x| *x = x.map(soften));
                buffer.ReleaseBuffer(free as u32, 0)?;
            }
            if !started {
                c.Start()?;
                started = true;
            }
            if free > 0 && !more {
                let mut runs = lock(&shared.runs);
                // Nothing came in the meantime, so the next one starts a new thread.
                if !shared.own.busy.load(Relaxed) {
                    *runs = false;
                    break;
                }
            }
            if shared.stop.load(Relaxed) {
                break;
            }
            if moved() {
                let _ = c.Stop();
                return Ok(false);
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        // The last of it is still on its way.
        std::thread::sleep(Duration::from_millis(LEAD as u64 * 1000 / RATE as u64));
        // Another thread may play by now, so an error must not end anything.
        let _ = c.Stop();
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn queue(sounds: &[(&str, usize)]) -> Queue {
        let q = Queue::default();
        q.set_gain(1.0);
        for (id, n) in sounds {
            q.add(id, Arc::new(vec![[16384, -16384]; *n]), 1.0);
        }
        q
    }

    #[test]
    fn a_sound_plays_once_and_ends() {
        let q = queue(&[("a", 1000)]);
        let mut out = [[0.0; 2]; 480];
        assert!(q.mix(&mut out));
        assert_eq!((out[0], out[479]), ([0.5, -0.5], [0.5, -0.5]));
        assert!((q.now()[0].1 - 0.48).abs() < 1e-6);
        q.mix(&mut out);
        let mut out = [[0.0; 2]; 480];
        assert!(q.mix(&mut out));
        assert_eq!((out[39], out[40]), ([0.5, -0.5], [0.0; 2]));
        assert!(q.now().is_empty() && !q.mix(&mut out));
    }

    #[test]
    fn a_microphone_gets_both_sides() {
        let q = queue(&[]);
        q.set_gain(0.5);
        q.add("a", Arc::new(vec![[16384, 0]; 9]), 2.0);
        let mut out = [[0.1; 1]; 4];
        q.mix(&mut out);
        assert!((out[0][0] - 0.35).abs() < 1e-6);
    }

    #[test]
    fn a_stopped_sound_goes_without_a_click() {
        let q = queue(&[("a", 9000), ("b", 9000)]);
        q.stop(Some("a"));
        assert_eq!(q.now().iter().map(|p| p.0.as_str()).collect::<Vec<_>>(), ["b"]);
        let mut last = 1.0;
        for _ in 0..4 {
            let mut out = [[0.0; 2]; 240];
            q.mix(&mut out);
            for o in out {
                assert!((last - o[0]).abs() < 0.002, "{last} {}", o[0]);
                last = o[0];
            }
        }
        assert_eq!(last, 0.5);
        q.stop(None);
        for _ in 0..4 {
            q.mix(&mut [[0.0; 2]; 240]);
        }
        assert!(!q.busy.load(Relaxed));
    }

    #[test]
    fn what_is_added_after_a_clear_plays() {
        let q = queue(&[("a", 9000)]);
        q.clear();
        assert!(!q.mix(&mut [[0.0; 2]; 4]));
        q.add("b", Arc::new(vec![[1, 1]; 9]), 1.0);
        assert!(q.mix(&mut [[0.0; 2]; 4]));
        q.mix(&mut [[0.0; 2]; 9]);
        q.tidy();
        assert!(lock(&q.list).is_empty());
    }

    #[test]
    fn it_never_gets_too_loud() {
        assert_eq!((soften(0.5), soften(-0.8)), (0.5, -0.8));
        let mut last = 0.0;
        for i in 0..400 {
            let v = soften(i as f32 / 100.0);
            assert!(v >= last && v <= 0.98);
            last = v;
        }
        let q = queue(&[("a", 10); 40]);
        assert_eq!(q.now().len(), MOST);
    }

    #[test]
    fn stop_by_id_is_idempotent_and_stops_only_that_sound_in_both_queues() {
        let board = Board::default();
        board.set_gain(1.0);
        let mic = Queue::default();
        mic.set_gain(1.0);

        board.stop(Some("missing"), Some(&mic));
        board.stop(Some("missing"), None);
        assert!(board.now(Some(&mic)).is_empty());
        assert!(!board.shared.own.busy() && !mic.busy());

        for id in ["a", "b"] {
            let samples = Arc::new(vec![[16384, 16384]; 9000]);
            board.shared.own.add(id, samples.clone(), 1.0);
            mic.add(id, samples, 1.0);
        }
        assert_eq!(board.now(Some(&mic)).len(), 2);

        board.stop(Some("a"), Some(&mic));
        assert_eq!(board.now(Some(&mic)).iter().map(|p| p.0.as_str()).collect::<Vec<_>>(), ["b"]);
        assert_eq!(board.shared.own.now().iter().map(|p| p.0.as_str()).collect::<Vec<_>>(), ["b"]);
        assert_eq!(mic.now().iter().map(|p| p.0.as_str()).collect::<Vec<_>>(), ["b"]);

        let mut own_out = [[0.0; 2]; 240];
        let mut mic_out = [[0.0; 1]; 240];
        assert!(board.shared.own.mix(&mut own_out));
        assert!(mic.mix(&mut mic_out));

        let end_before = (
            lock(&board.shared.own.list).iter().find(|p| &*p.id == "a").unwrap().end,
            lock(&mic.list).iter().find(|p| &*p.id == "a").unwrap().end,
        );
        board.stop(Some("a"), Some(&mic));
        board.stop(Some("missing"), Some(&mic));
        assert_eq!(
            (
                lock(&board.shared.own.list).iter().find(|p| &*p.id == "a").unwrap().end,
                lock(&mic.list).iter().find(|p| &*p.id == "a").unwrap().end,
            ),
            end_before
        );

        for _ in 0..3 {
            board.shared.own.mix(&mut [[0.0; 2]; 240]);
            mic.mix(&mut [[0.0; 1]; 240]);
        }
        board.tidy();
        mic.tidy();
        assert_eq!(lock(&board.shared.own.list).iter().map(|p| &*p.id).collect::<Vec<_>>(), ["b"]);
        assert_eq!(lock(&mic.list).iter().map(|p| &*p.id).collect::<Vec<_>>(), ["b"]);

        let mut own_after = [[0.0; 2]; 16];
        let mut mic_after = [[0.0; 1]; 16];
        assert!(board.shared.own.mix(&mut own_after));
        assert!(mic.mix(&mut mic_after));
        assert_eq!(own_after[0], [0.5, 0.5]);
        assert!((mic_after[0][0] - 0.5).abs() < 1e-6);

        board.stop(Some("a"), Some(&mic));
        assert_eq!(board.now(Some(&mic)).iter().map(|p| p.0.as_str()).collect::<Vec<_>>(), ["b"]);
    }

    #[test]
    fn stop_by_id_handles_own_only_and_mic_only_sounds() {
        let board = Board::default();
        board.set_gain(1.0);
        let mic = Queue::default();
        mic.set_gain(1.0);

        board.shared.own.add("private", Arc::new(vec![[16384, 16384]; 4000]), 1.0);
        board.stop(Some("private"), Some(&mic));
        board.stop(Some("private"), Some(&mic));
        assert!(board.now(Some(&mic)).is_empty());
        assert!(!mic.busy() && !mic.mix(&mut [[0.0; 1]; 16]));

        board.play("mic_only", vec![[16384, 16384]; 4000], 1.0, Some(&mic), false);
        assert_eq!(board.now(Some(&mic)).iter().map(|p| p.0.as_str()).collect::<Vec<_>>(), ["mic_only"]);
        board.stop(Some("mic_only"), Some(&mic));
        assert!(board.now(Some(&mic)).is_empty());
        for _ in 0..4 {
            mic.mix(&mut [[0.0; 1]; 240]);
        }
        assert!(!mic.busy());
    }
}
