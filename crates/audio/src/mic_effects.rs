//! The AI blocks run on the output thread, as before, unless they cannot keep up there. Then a worker takes them, and the
//! output thread never waits for one. They come back when the worker's times show that they would fit again.
use super::*;
use std::sync::mpsc::{sync_channel, Receiver, SyncSender, TryRecvError};
use std::thread::JoinHandle;

const FRAMES: usize = 4800;
/// Pieces shorter than this are not safe from an AI block on the audio thread: one took up to 4.3 ms.
const SHORT: Duration = Duration::from_millis(5);
/// What a wake-up should leave of its period, as in `run_session`
const MARGIN: Duration = Duration::from_micros(300);
/// One sign of slow blocks can be a moment in which another program had the CPU. So they go to the worker only at a
/// second sign, at least half a second of sound after the first and within 20 s of it, as main steps to longer pieces
/// only after three misses within 20 s.
const APART: u64 = RATE as u64 / 2;
const WITHIN: u64 = 20 * RATE as u64;
/// Handed over blocks come back to the output thread after this much sound in which nine in ten of the wake-ups would
/// have had half of their period to spare with the blocks there. When two signs hand them over again within `WITHIN` of
/// sound after that, the next test is twice as long. So a wrong decision either way costs a few seconds, and blocks that
/// are really too slow spend less and less time on the output thread.
const BACK: u64 = 2 * RATE as u64;

/// Sizes of the packets in a batch, so that the worker takes them through the chain one by one, as the audio thread would.
/// A batch of very small packets shares the last place.
#[derive(Clone, Copy)]
struct Packets {
    sizes: [u16; 64],
    count: usize,
}

impl Default for Packets {
    fn default() -> Self {
        Self { sizes: [0; 64], count: 0 }
    }
}

impl Packets {
    fn add(&mut self, frames: usize) {
        if self.count < self.sizes.len() {
            self.count += 1;
        }
        self.sizes[self.count - 1] += frames as u16;
    }
}

struct Job {
    chain: Chain,
    plan: Option<Plan>,
    input: Vec<[f32; 1]>,
    output: Vec<f32>,
    packets: Packets,
    /// The most that one packet made
    most: usize,
    /// The recording that `input` was collected for. Frames `old..end` of it came while it ran, and made `skip..cut` of
    /// the output.
    take: usize,
    old: usize,
    end: usize,
    skip: usize,
    cut: usize,
    /// How long the worker took for it
    spent: Duration,
}

impl Job {
    fn process(&mut self) {
        self.run(|chain, x, output| chain.process(x, |y| output.extend_from_slice(y.as_flattened())));
    }

    fn run(&mut self, mut each: impl FnMut(&mut Chain, &[[f32; 1]], &mut Vec<f32>)) {
        if let Some(plan) = self.plan.take() {
            self.chain.set(&plan);
        }
        self.output.clear();
        self.most = 0;
        let (mut at, mut skip, mut cut) = (0, None, None);
        for &size in &self.packets.sizes[..self.packets.count] {
            let next = at + size as usize;
            let (old, end) = (self.old.clamp(at, next), self.end.clamp(at, next));
            for part in [at..old, old..end, end..next] {
                if part.start == self.old && skip.is_none() {
                    skip = Some(self.output.len());
                }
                if part.start == self.end && cut.is_none() {
                    cut = Some(self.output.len());
                }
                if !part.is_empty() {
                    let before = self.output.len();
                    each(&mut self.chain, &self.input[part], &mut self.output);
                    self.most = self.most.max(self.output.len() - before);
                }
            }
            at = next;
        }
        self.skip = skip.unwrap_or(self.output.len());
        self.cut = cut.unwrap_or(self.output.len());
    }
}

/// What the worker frees when it is no longer needed, so that the audio thread does not have to
#[allow(dead_code, reason = "only dropped")]
struct Rest {
    buffers: [Vec<[f32; 1]>; 2],
    output: Vec<f32>,
    ready: Receiver<Box<Job>>,
    /// The blocks go back to the output thread, and not because AI noise cancelling is off
    back: bool,
}

enum Work {
    Job(Box<Job>),
    End(#[allow(dead_code, reason = "only dropped")] Rest),
}

struct Worker {
    send: SyncSender<Work>,
    ready: Receiver<Box<Job>>,
    thread: JoinHandle<()>,
}

impl Worker {
    /// `said` is why the blocks were handed over: how long they took, and of which period. This thread logs it, so that the
    /// audio thread does not write a file.
    fn start(said: Option<(Duration, Duration)>) -> Self {
        let (send, jobs) = sync_channel::<Work>(1);
        let (done, ready) = sync_channel(1);
        let thread = named("microphone effects", move || {
            if let Some((spent, period)) = said {
                log!(
                    "microphone: AI noise cancelling took {} ms of {} ms, moving it off the audio thread",
                    spent.as_millis(),
                    period.as_millis()
                );
            }
            let mut task = 0;
            // SAFETY: the task index lives through the call. Priority is optional.
            let _priority = unsafe { AvSetMmThreadCharacteristicsW(w!("Pro Audio"), &mut task) }.ok().map(Priority);
            loop {
                match jobs.recv() {
                    Ok(Work::Job(mut job)) => {
                        let clock = Instant::now();
                        job.process();
                        job.spent = clock.elapsed();
                        if done.send(job).is_err() {
                            break;
                        }
                    }
                    Ok(Work::End(rest)) => {
                        if rest.back {
                            log!("microphone: AI noise cancelling is fast enough again, back on the audio thread");
                        }
                        break;
                    }
                    Err(_) => break,
                }
            }
        });
        Self { send, ready, thread }
    }
}

/// One job owns the chain. While it runs we can collect up to one capture buffer.
pub(super) struct Effects {
    job: Option<Box<Job>>,
    worker: Option<Worker>,
    /// A worker that was told to end. Kept so that its channel is not freed here.
    #[allow(dead_code, reason = "only kept")]
    ended: Option<(SyncSender<Work>, JoinHandle<()>)>,
    waiting: Vec<[f32; 1]>,
    plan: Option<Plan>,
    /// The packets in `waiting`
    packets: Packets,
    /// The recording that `waiting` is collected for, how many of its frames came before that began, and where it
    /// stopped
    take: usize,
    old: usize,
    end: Option<usize>,
    /// Frames with the worker, or waiting for it, that go on the tape
    owed: usize,
    /// Fades over sound that did not fit into `waiting`
    splice: Splice,
    dropping: bool,
    /// AI blocks go to the worker. For the rest of the session when it opened with pieces shorter than `SHORT`.
    offload: bool,
    for_good: bool,
    /// The AI blocks on the audio thread since the last wake-up, and the period of the output
    wake: Wake,
    period: Duration,
    /// Why the blocks were handed over, for the log
    said: Option<(Duration, Duration)>,
    /// Frames that went through the AI blocks here, as the clock for the signs of slow blocks, and when the first came
    heard: u64,
    sign: Option<u64>,
    /// With the worker: the time and the frames of its last job, the sound of the test for `BACK` and how much of it came
    /// in wake-ups without half of their period to spare, how long the test is, and when the blocks came back last
    last: Option<(Duration, usize)>,
    calm: u64,
    tight: u64,
    wait: u64,
    back: Option<u64>,
}

/// The AI blocks on the audio thread in one wake-up: their time, and without stalls their time, the frames they took,
/// the largest packet and the time of the slowest packet
#[derive(Default)]
struct Wake {
    spent: Duration,
    blocks: Duration,
    frames: usize,
    largest: usize,
    slowest: Duration,
    /// The first packet that took two periods or more, as long as it is the only one, and whether another came
    stall: Option<(Duration, usize)>,
    stalls: bool,
}

impl Wake {
    fn count(&mut self, spent: Duration, frames: usize) {
        self.blocks += spent;
        self.frames += frames;
        self.largest = self.largest.max(frames);
        self.slowest = self.slowest.max(spent);
    }

    /// The time of the blocks for one period of sound and one packet, but at least that of the slowest packet, and
    /// whether more sound than that came: a catch-up.
    fn share(&self, period: Duration) -> (Duration, bool) {
        let normal = (period.as_secs_f64() * f64::from(RATE)) as usize + self.largest;
        let more = self.frames > normal;
        let share = if more {
            self.blocks.mul_f64(normal as f64 / self.frames as f64)
        } else {
            self.blocks
        };
        (share.max(self.slowest), more)
    }
}

impl Effects {
    /// The AI blocks run on the audio thread, as long as `opened` and `wrote` do not hand them over.
    pub(super) fn new(plan: &Plan) -> Self {
        Self {
            job: Some(Box::new(Job {
                chain: Chain::new(plan),
                plan: None,
                input: Vec::new(),
                output: Vec::new(),
                packets: Packets::default(),
                most: 0,
                take: 0,
                old: 0,
                end: 0,
                skip: 0,
                cut: 0,
                spent: Duration::ZERO,
            })),
            worker: None,
            ended: None,
            waiting: Vec::new(),
            plan: None,
            packets: Packets::default(),
            take: 0,
            old: 0,
            end: None,
            owed: 0,
            splice: Splice::default(),
            dropping: false,
            offload: false,
            for_good: false,
            wake: Wake::default(),
            period: Duration::ZERO,
            said: None,
            heard: 0,
            sign: None,
            last: None,
            calm: 0,
            tight: 0,
            wait: BACK,
            back: None,
        }
    }

    /// The output opened with pieces of `period`, at the start or after a step to longer pieces. A session that opened
    /// with pieces shorter than `SHORT` keeps the worker.
    pub(super) fn opened(&mut self, period: Duration) {
        (self.wake, self.period) = (Wake::default(), period);
        if period < SHORT {
            self.for_good = true;
            self.hand_over();
        }
    }

    /// AI blocks took `spent` for a packet of `frames` on the audio thread. A catch-up that is too slow for them is a sign
    /// at once, not at its end: new packets come in while it runs, so it can go on for seconds.
    fn ran(&mut self, spent: Duration, frames: usize) {
        self.heard += frames as u64;
        let wake = &mut self.wake;
        wake.spent += spent;
        // Before the output has opened there is no period to check against, as in some tests.
        if self.period.is_zero() {
            return;
        }
        if spent < 2 * self.period || wake.stalls {
            wake.count(spent, frames);
        } else if let Some((first, n)) = wake.stall.take() {
            // One packet that took two periods or more is a stall of the thread, see `wrote`. Two in one wake-up are the
            // blocks.
            wake.stalls = true;
            wake.count(first, n);
            wake.count(spent, frames);
        } else {
            wake.stall = Some((spent, frames));
        }
        let (share, more) = wake.share(self.period);
        if more && share + MARGIN > self.period {
            self.slow(self.wake.spent, self.period);
            // The next sign in the catch-up is only about the sound after this one.
            let spent = self.wake.spent;
            self.wake = Wake { spent, ..Wake::default() };
        }
    }

    /// A wake-up took `busy` of its `period`. When it was too slow only because of the AI blocks here, that is a sign of
    /// slow blocks, see `APART`. Only the blocks for one period of sound and one packet count: a wake-up after
    /// a stall of the thread catches up with many packets at once, and that says nothing about the blocks. But the
    /// slowest packet counts whole, as the chain takes it at once, also when the wake-up took more. A single packet whose
    /// blocks took two periods or more is a stall, which would make the worker just as late, so it does not count.
    /// Called after the write, so that a start of the worker does not delay it.
    pub(super) fn wrote(&mut self, busy: Duration, period: Duration) {
        let mut wake = std::mem::take(&mut self.wake);
        let away = self.offload && !self.for_good;
        if let Some((spent, frames)) = self.last.filter(|_| away) {
            // With the worker: the blocks for the sound of this wake-up, at the pace of its last job
            wake.blocks = spent.mul_f64(wake.frames as f64 / frames as f64);
        }
        let (share, _) = wake.share(period);
        let other = busy.saturating_sub(wake.spent);
        let slow = other + MARGIN <= period && other + share + MARGIN > period;
        if away {
            self.kept(other + share + MARGIN <= period / 2, wake.frames);
        } else if slow {
            self.slow(wake.spent, period);
        }
    }

    /// A sign of slow blocks, which took `spent` for the period. At the second one they go to the worker, see `APART`,
    /// until it has done them in time for a while, see `BACK`.
    fn slow(&mut self, spent: Duration, period: Duration) {
        let since = self.sign.map(|first| self.heard - first);
        if self.offload || since.is_some_and(|s| s < APART) {
            return;
        }
        if since.is_some_and(|s| s <= WITHIN) {
            // When the last time back did not hold, the next wait is longer.
            let again = self.back.is_some_and(|back| self.heard - back <= WITHIN);
            self.wait = if again { self.wait.saturating_mul(2) } else { BACK };
            self.said = Some((spent, period));
            self.hand_over();
        } else {
            self.sign = Some(self.heard);
        }
    }

    /// With the worker, a wake-up with `frames` of sound that would or would not have had half of its period to `spare`
    /// with the blocks on the output thread. See `BACK`.
    fn kept(&mut self, spare: bool, frames: usize) {
        if self.last.is_none() || frames == 0 {
            return;
        }
        self.calm += frames as u64;
        if !spare {
            self.tight += frames as u64;
        }
        if self.calm >= self.wait {
            if self.tight * 10 <= self.calm {
                self.come_back();
            }
            (self.calm, self.tight) = (0, 0);
        }
    }

    /// The next packet runs here once the last job is back and nothing waits, as when AI is off.
    fn come_back(&mut self) {
        (self.offload, self.sign, self.back) = (false, None, Some(self.heard));
    }

    fn hand_over(&mut self) {
        (self.offload, self.calm, self.tight, self.last) = (true, 0, 0, None);
        // Without a worker the job is here.
        let ai = self.plan.as_ref().is_some_and(offload) || self.job.as_ref().is_some_and(|job| job.chain.uses_ai());
        if ai && self.worker.is_none() {
            self.start();
        }
    }

    /// The next packet goes through the chain here: nothing waits for the worker, and the AI is not handed over or not on.
    fn here(&self) -> bool {
        self.waiting.is_empty()
            && self
                .job
                .as_ref()
                .is_some_and(|job| !self.offload || (self.plan.as_ref().is_none_or(|p| !offload(p)) && !job.chain.uses_ai()))
    }

    fn start(&mut self) {
        let job = self.job.as_mut().expect("no worker owns the chain yet");
        job.input.reserve(FRAMES);
        job.output.reserve(FRAMES + 480);
        self.waiting.reserve(FRAMES);
        self.ended = None;
        self.worker = Some(Worker::start(self.said.take()));
    }

    pub(super) fn set(&mut self, plan: &Plan) {
        if self.offload && offload(plan) && self.worker.is_none() {
            self.start();
        }
        self.plan = Some(plan.clone());
    }

    /// Takes one packet of the microphone. Only a gap that it makes changes it: the start of the sound after that is faded.
    pub(super) fn feed(&mut self, mono: &mut [[f32; 1]], health: &mut Health, out: &mut Out<'_>) -> Result<()> {
        if self.job.is_none() {
            match self.worker.as_ref().unwrap().ready.try_recv() {
                Ok(job) => {
                    out.batch(&job.output, job.most, job.take, job.skip..job.cut);
                    self.owed -= job.end - job.old;
                    out.shared.owed.store(self.owed, Release);
                    if job.chain.uses_ai() {
                        self.last = Some((job.spent, job.input.len()));
                    }
                    self.job = Some(job);
                }
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => return Err(AUDCLNT_E_DEVICE_INVALIDATED.into()),
            }
        }
        if self.waiting.is_empty() && mono.is_empty() {
            return Ok(());
        }
        // Counted before the look, so that a stop that the look does not see yet waits for this packet in `settle`. Both
        // sides write, then read, all in one order.
        out.shared.owed.store(self.owed + mono.len(), SeqCst);
        // One look for the whole packet: which recording runs, if one does
        let now = out.shared.take.load(SeqCst);
        let (take, recording) = (which(now), running(now));
        #[cfg(test)]
        tests::between();
        if self.here() {
            self.home();
            let job = self.job.as_mut().expect("the job is here");
            if let Some(plan) = self.plan.take() {
                job.chain.set(&plan);
            }
            self.splice.packet(mono, false, false);
            self.dropping = false;
            let clock = job.chain.uses_ai().then(Instant::now);
            out.packet(&mut job.chain, mono, recording.then_some(take));
            if let Some(clock) = clock {
                self.ran(clock.elapsed(), mono.len());
            }
            // It is on the tape.
            out.shared.owed.store(self.owed, Release);
            return Ok(());
        }
        if self.job.is_some() && !self.waiting.is_empty() && self.waiting.len() + mono.len() > FRAMES {
            self.send()?;
        }
        if take != self.take {
            // What waits belongs to no tape now.
            self.owed -= self.end.unwrap_or(self.waiting.len()) - self.old;
            (self.take, self.old, self.end) = (take, self.waiting.len(), None);
        }
        if self.end.is_none() && !recording {
            self.end = Some(self.waiting.len());
        }
        let n = mono.len().min(FRAMES - self.waiting.len());
        // What does not fit is a gap, like a packet that Windows dropped.
        let cut = n < mono.len();
        if cut && (n > 0 || !self.dropping) {
            health.discontinuities += 1;
        }
        if !mono.is_empty() {
            self.dropping = cut;
        }
        health.truncated_frames += (mono.len() - n) as u64;
        self.splice.packet(&mut mono[..n], false, cut);
        self.waiting.extend_from_slice(&mono[..n]);
        if n > 0 {
            self.packets.add(n);
            if self.offload {
                // For `wrote`: the sound of this wake-up
                self.wake.count(Duration::ZERO, n);
            }
            if self.end.is_none() {
                self.owed += n;
            }
        }
        // What goes on the tape later; the rest of the packet is not counted any more.
        out.shared.owed.store(self.owed, Release);
        if self.job.is_some() {
            self.send()?;
        }
        Ok(())
    }

    /// The chain runs here. A worker that had it has given the last job back, and nothing waits: it frees its buffers and
    /// ends.
    fn home(&mut self) {
        if let (Some(job), Some(worker)) = (self.job.as_mut(), self.worker.take()) {
            let rest = Rest {
                buffers: [std::mem::take(&mut job.input), std::mem::take(&mut self.waiting)],
                output: std::mem::take(&mut job.output),
                ready: worker.ready,
                back: !self.offload,
            };
            _ = worker.send.try_send(Work::End(rest));
            self.ended = Some((worker.send, worker.thread));
        }
    }

    fn send(&mut self) -> Result<()> {
        let mut job = self.job.take().expect("the job is here");
        job.plan = self.plan.take();
        std::mem::swap(&mut job.input, &mut self.waiting);
        self.waiting.clear();
        job.packets = std::mem::take(&mut self.packets);
        job.end = self.end.take().unwrap_or(job.input.len());
        (job.take, job.old) = (self.take, std::mem::take(&mut self.old));
        self.worker
            .as_ref()
            .unwrap()
            .send
            .try_send(Work::Job(job))
            .map_err(|_| AUDCLNT_E_DEVICE_INVALIDATED.into())
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::voice_plan;
    use super::*;
    use std::cell::RefCell;

    thread_local! {
        /// Runs in `Effects::feed` right after the look at the recording
        static BETWEEN: RefCell<Option<Box<dyn FnMut()>>> = const { RefCell::new(None) };
    }

    pub(super) fn between() {
        let hook = BETWEEN.with(|b| b.borrow_mut().take());
        if let Some(mut hook) = hook {
            hook();
        }
    }

    fn out<'a>(state: &'a Shared, input: &'a str) -> Out<'a> {
        Out {
            shared: state,
            input,
            line: Line::default(),
            monitor: None,
            new: 0,
        }
    }

    /// No effects, and AI noise cancelling that keeps all of the voice, so that it can be heard
    fn plans() -> (Plan, Plan) {
        let plain = voice_plan(0.0);
        let mut ai = plain.clone();
        ai.settings.clean = Some(1.0);
        (plain, ai)
    }

    fn begin(state: &Shared, one_input: bool, frames: usize) {
        state.record(one_input, frames);
    }

    /// The recording that sound on the audio thread belongs to now, as `Effects::feed` sees it
    fn now(state: &Shared) -> Option<usize> {
        let now = state.take.load(Relaxed);
        running(now).then_some(which(now))
    }

    /// Leaves the sound as it is, but goes through it like `Job::process`.
    fn copy(job: &mut Job) {
        job.run(|_, x, output| output.extend_from_slice(x.as_flattened()));
    }

    /// Changes slowly, so that a jump shows.
    fn wave(k: usize) -> f32 {
        (k as f32 * 0.002).sin() * 0.5
    }

    /// The worker, run by the test. It works at once, but gives the job back only when told to.
    struct Hand {
        jobs: Receiver<Work>,
        done: SyncSender<Box<Job>>,
        busy: Option<Box<Job>>,
        copy: bool,
        /// Workers that were replaced before they looked at their end
        old: Vec<Receiver<Work>>,
        /// Workers that were told to end, and the bytes of the buffers they got to free
        ends: usize,
        freed: usize,
    }

    impl Hand {
        fn new(copy: bool) -> (Self, Worker) {
            let (send, jobs) = sync_channel(1);
            let (done, ready) = sync_channel(1);
            let hand = Self {
                jobs,
                done,
                busy: None,
                copy,
                old: vec![],
                ends: 0,
                freed: 0,
            };
            (
                hand,
                Worker {
                    send,
                    ready,
                    thread: std::thread::spawn(|| ()),
                },
            )
        }

        /// A new worker. The last one may not have looked at its end yet.
        fn worker(&mut self) -> Worker {
            let (hand, worker) = Self::new(self.copy);
            self.old.push(std::mem::replace(&mut self.jobs, hand.jobs));
            self.done = hand.done;
            worker
        }

        fn pick(&mut self) -> bool {
            match self.jobs.try_recv() {
                Ok(Work::Job(mut job)) => {
                    assert!(self.busy.is_none(), "two jobs at once");
                    if self.copy {
                        copy(&mut job);
                    } else {
                        job.process();
                    }
                    self.busy = Some(job);
                    true
                }
                Ok(Work::End(rest)) => {
                    self.end(rest);
                    false
                }
                Err(_) => false,
            }
        }

        /// The old workers end now.
        fn pick_old(&mut self) {
            for old in std::mem::take(&mut self.old) {
                while let Ok(work) = old.try_recv() {
                    let Work::End(rest) = work else {
                        panic!("a job for a worker that was replaced")
                    };
                    self.end(rest);
                }
            }
        }

        fn end(&mut self, rest: Rest) {
            self.ends += 1;
            let [input, waiting] = &rest.buffers;
            self.freed += (input.capacity() + waiting.capacity() + rest.output.capacity()) * 4;
        }

        fn give(&mut self) {
            if let Some(job) = self.busy.take() {
                self.done.send(job).unwrap();
            }
        }
    }

    fn effects(plan: &Plan, copy: bool) -> (Effects, Hand) {
        let mut fx = Effects::new(plan);
        assert!(fx.worker.is_none());
        fx.offload = true;
        let (hand, worker) = Hand::new(copy);
        fx.worker = Some(worker);
        (fx, hand)
    }

    fn feed_wave(fx: &mut Effects, made: &mut usize, n: usize, health: &mut Health, out: &mut Out<'_>) -> Vec<[f32; 1]> {
        let mut mono: Vec<[f32; 1]> = (*made..*made + n).map(|k| [wave(k)]).collect();
        *made += n;
        fx.feed(&mut mono, health, out).unwrap();
        mono
    }

    /// Returns the frames that were kept.
    fn feed_kept(fx: &mut Effects, made: &mut usize, n: usize, health: &mut Health, out: &mut Out<'_>) -> std::ops::Range<usize> {
        let (start, before) = (*made, health.truncated_frames as usize);
        feed_wave(fx, made, n, health, out);
        start..start + n - (health.truncated_frames as usize - before)
    }

    /// A packet that the worker does at once. True when it went there.
    fn fast(fx: &mut Effects, hand: &mut Hand, mono: &mut [[f32; 1]], health: &mut Health, out: &mut Out<'_>) -> bool {
        fx.feed(mono, health, out).unwrap();
        let worked = hand.pick();
        hand.give();
        fx.feed(&mut [], health, out).unwrap();
        assert!(fx.job.is_some() && fx.waiting.is_empty());
        worked
    }

    /// How long one AI block of 10 ms took in a release build (Noisy room with Deep voice): most, p99, longest, in us
    const COSTS: [f64; 3] = [1236.0, 2654.0, 4274.0];

    struct Rng(u64);

    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }

        fn unit(&mut self) -> f64 {
            (self.next() >> 11) as f64 / (1u64 << 53) as f64
        }
    }

    #[derive(Clone, Copy, PartialEq, Debug)]
    enum Way {
        /// The blocks run on the output thread, as on main.
        Inline,
        /// All blocks go to the worker.
        Worker,
        /// As `Effects` decides
        Policy,
    }

    #[derive(Default)]
    struct Paired {
        late: u32,
        dry: u32,
        /// From capture to output, in ms, one for each written piece after the first two seconds
        delays: Vec<f64>,
        /// Steps to a longer piece
        steps: u32,
        /// `Effects` had handed the blocks to the worker by the end, and when it did: in a catch-up, or at the write
        over: bool,
        over_at: Option<f64>,
        /// The longest time from one write to the next, in us
        longest: f64,
        /// When each of `delays` was taken and when each gap came, in us
        times: Vec<f64>,
        gaps_at: Vec<f64>,
        /// Times the blocks went to the worker, and came back from it
        handovers: u32,
        returns: u32,
        /// When they did, in us
        moves: Vec<f64>,
    }

    /// One run: `packet` frames at a time, one stall of the output thread (when, how long), and `load` for the blocks from
    /// `slow_from` on. Before that they take the measured time.
    #[derive(Clone)]
    struct Case {
        way: Way,
        pace: usize,
        load: f64,
        seed: u64,
        seconds: usize,
        packet: usize,
        stall: Option<(f64, f64)>,
        slow_from: f64,
        held: Option<Held>,
        more: More,
    }

    /// Packets held up by another program: at each time, the next packet on the output thread or the next job of the
    /// worker takes longer by that much, in us. And blocks that are slow only for `slow_for` of every `slow_every` from
    /// `slow_from` on.
    #[derive(Clone)]
    struct More {
        hiccups: Vec<(f64, f64)>,
        slow_for: f64,
        slow_every: f64,
    }

    impl Default for More {
        fn default() -> Self {
            Self {
                hiccups: vec![],
                slow_for: f64::INFINITY,
                slow_every: f64::INFINITY,
            }
        }
    }

    /// Packets held up at the measured load, as when another program takes the CPU: from `at` on, `packets` packets take
    /// `extra` longer, the first one of each wake-up, or all in the first wake-up (`together`).
    #[derive(Clone, Copy)]
    struct Held {
        at: f64,
        packets: usize,
        extra: f64,
        together: bool,
    }

    /// AI blocks on the audio thread took `cost`, in us.
    fn charge(fx: &mut Effects, cost: f64, frames: usize) {
        fx.ran(us(cost), frames);
    }

    /// A frame of the test sound. It goes up slowly, so that every frame tells when it was captured.
    fn ramp(k: usize) -> f32 {
        (k % 65536) as f32 / 131_072.0
    }

    fn us(t: f64) -> Duration {
        Duration::from_nanos((t * 1000.0) as u64)
    }

    /// The microphone sends 480 frames every 10 ms on its own clock, a little late at times. The output takes a piece at
    /// each event of its own clock, exclusive at 3, 5 or 10 ms (`pace` 0 to 2), or the shared mixer at 10 ms (`pace` 3),
    /// written at once on wake. All ways get the same arrivals, the same block costs and the same wake-ups from `seed`,
    /// and on the exclusive path they step to a longer piece after three misses within 20 s, as main does.
    fn paired(way: Way, pace: usize, load: f64, seed: u64, seconds: usize) -> Paired {
        let case = Case {
            way,
            pace,
            load,
            seed,
            seconds,
            packet: 480,
            stall: None,
            slow_from: 0.0,
            held: None,
            more: More::default(),
        };
        run(case)
    }

    /// A worker run by `run`. It stands in for each one that `Effects` starts.
    struct Sim {
        jobs: Receiver<Work>,
        done: SyncSender<Box<Job>>,
        ours: bool,
    }

    impl Sim {
        fn swap(&mut self, fx: &mut Effects) {
            if fx.worker.is_some() && !self.ours {
                let (hand, worker) = Hand::new(true);
                (self.jobs, self.done) = (hand.jobs, hand.done);
                fx.worker = Some(worker);
            }
            self.ours = fx.worker.is_some();
        }
    }

    fn run(case: Case) -> Paired {
        let Case {
            way,
            mut pace,
            load,
            seed,
            seconds,
            packet: size,
            stall,
            slow_from,
            held,
            more,
        } = case;
        let mut rng = Rng(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
        let drift = (rng.unit() * 2.0 - 1.0) * 1e-4;
        let start = rng.unit() * 10_000.0;
        let frame = 1e6 / 48_000.0 * (1.0 + drift);
        let mut arrivals = vec![];
        let mut last = 0f64;
        for p in 1..=seconds * 48_000 / size {
            last = last.max(start + (p * size) as f64 * frame + rng.unit() * 1000.0);
            arrivals.push(last);
        }
        // One for each block of 480 frames
        let costs: Vec<f64> = (0..=seconds * 100)
            .map(|b| {
                let r = rng.unit();
                let t = b as f64 * 10_000.0 - slow_from;
                let load = if t >= 0.0 && t % more.slow_every < more.slow_for { load } else { 1.0 };
                let cost = load * COSTS[usize::from(r > 0.98) + usize::from(r > 0.99)];
                cost + if rng.unit() < 1.0 / 4000.0 { 20_000.0 } else { 0.0 }
            })
            .collect();
        let mut wakes = Rng(seed ^ 0x5bd1_e995);
        let state = Shared::default();
        let mut out = out(&state, "");
        let mut health = Health::default();
        let (plain, ai) = plans();
        let mut fx = Effects::new(&plain);
        let (hand, _) = Hand::new(true);
        // In place of each worker that `Effects` starts when it hands the blocks over
        let mut sim = Sim {
            jobs: hand.jobs,
            done: hand.done,
            ours: false,
        };
        let period = |pace: usize| [3000.0, 5000.0, 10_000.0, 10_000.0][pace];
        (fx.offload, fx.for_good) = (way == Way::Worker, way == Way::Worker);
        fx.set(&ai);
        fx.opened(us(period(pace)));
        sim.swap(&mut fx);
        let mut busy: Option<(Box<Job>, f64)> = None;
        let mut free = 0f64;
        let (mut packet, mut block, mut fed) = (0, 0, 0);
        // The blocks that `frames` more frames through the chain complete
        let mut blocks = |frames: usize| {
            let (first, n) = (block, (fed + frames) / 480 - fed / 480);
            (block, fed) = (block + n, fed + frames);
            costs[first..first + n].iter().sum::<f64>()
        };
        let mut result = Paired::default();
        let mut piece = [0.0; 480];
        let mut misses = (0f64, 0);
        let mut event = 20_000.0;
        let mut dry = 0;
        let mut stalled = stall.is_none();
        let mut held_left = held.map_or(0, |h| h.packets);
        // The next hiccup, and whether the blocks were with the worker
        let mut hiccup = 0;
        let mut hiccups = |at: f64| {
            let extra = more.hiccups.get(hiccup).filter(|h| h.0 <= at).map_or(0.0, |h| h.1);
            hiccup += usize::from(extra > 0.0);
            extra
        };
        let mut away = false;
        let mut moved = |fx: &Effects, result: &mut Paired, now: f64| {
            if way == Way::Policy && fx.offload != away {
                away = fx.offload;
                if away {
                    result.handovers += 1;
                    result.over_at.get_or_insert(now);
                } else {
                    result.returns += 1;
                }
                result.moves.push(now);
            }
        };
        let end = seconds as f64 * 1e6;
        while event < end {
            let p = period(pace);
            let jitter = wakes.unit() * if pace == 3 { 1000.0 } else { 200.0 };
            let short_stall = if wakes.unit() < 1.0 / 4000.0 { 6000.0 } else { 0.0 };
            let mut wake = (event + jitter + short_stall).max(free);
            if let Some((at, long)) = stall.filter(|(at, _)| !stalled && event >= *at) {
                // The output thread does not run for a while, and the microphone goes on.
                wake = wake.max(at + long);
                stalled = true;
            }
            // Events that came while the thread was busy are one wake-up, and their pieces are missing.
            let mut skipped = false;
            while wake >= event + p {
                event += p;
                skipped = true;
            }
            let mut now = wake + 30.0;
            let mut first = true;
            out.new = 0;
            if let Some((job, _)) = busy.take_if(|(_, done)| *done <= now) {
                sim.done.send(job).unwrap();
                if !fx.offload && fx.waiting.is_empty() {
                    // Coming back: taken now, so that the next packet is not done by the real chain in `feed`. Sound
                    // that waits goes with the next packet, as on the output thread, which looks only after packets.
                    fx.feed(&mut [], &mut health, &mut out).unwrap();
                }
            }
            while packet < arrivals.len() && arrivals[packet] <= now {
                let mut mono: Vec<[f32; 1]> = (packet * size..packet * size + size).map(|k| [ramp(k)]).collect();
                packet += 1;
                if way == Way::Inline || fx.here() {
                    // The chain here, which only copies in this test. A worker that had it ends, as in `feed`.
                    if way != Way::Inline {
                        fx.home();
                        sim.swap(&mut fx);
                    }
                    let extra = held
                        .filter(|h| held_left > 0 && wake >= h.at && (h.together || first))
                        .map_or(0.0, |h| h.extra);
                    held_left -= usize::from(extra > 0.0);
                    first = false;
                    let cost = blocks(size) + extra + hiccups(now);
                    now += cost;
                    charge(&mut fx, cost, size);
                    out.put(mono.as_flattened(), None);
                    out.note_arrival(size);
                    // Handed over in the middle of a catch-up
                    sim.swap(&mut fx);
                    moved(&fx, &mut result, now);
                } else {
                    let heard = fx.heard;
                    fx.feed(&mut mono, &mut health, &mut out).unwrap();
                    assert_eq!(fx.heard, heard, "a packet went through the real chain");
                    moved(&fx, &mut result, now);
                    if let Ok(Work::Job(mut job)) = sim.jobs.try_recv() {
                        copy(&mut job);
                        let begin = now.max(free_worker(&busy));
                        let cost = blocks(job.input.len()) + hiccups(begin);
                        job.spent = us(cost);
                        busy = Some((job, begin + cost));
                    }
                }
            }
            if way != Way::Inline {
                fx.feed(&mut [], &mut health, &mut out).unwrap();
                moved(&fx, &mut result, now);
            }
            let size = (p * 0.048) as usize;
            out.line.take(&mut piece[..size], out.new);
            let write = now + 20.0;
            let late = skipped || write > event + p;
            result.longest = result.longest.max(write - free);
            free = write;
            fx.wrote(us(write - wake), us(p));
            sim.swap(&mut fx);
            moved(&fx, &mut result, write);
            let missing = out.line.dry - dry;
            dry = out.line.dry;
            result.late += u32::from(late);
            result.dry += missing;
            for _ in 0..u32::from(late) + missing {
                result.gaps_at.push(wake);
            }
            let mid = size / 2;
            let step = piece[mid + 1] - piece[mid];
            if event > 2e6 && missing == 0 && (step * 131_072.0 - 1.0).abs() < 0.3 {
                let play = event + p + mid as f64 * frame;
                let newest = (play - start) / frame;
                let k = newest - (newest - piece[mid] as f64 * 131_072.0).rem_euclid(65536.0);
                result.delays.push((play - (start + (k + 1.0) * frame)) / 1000.0);
                result.times.push(event);
            }
            if pace < 3 && (late || missing > 0) {
                if wake - misses.0 > 20e6 {
                    misses = (wake, 0);
                }
                misses.1 += 1;
                if misses.1 >= 3 {
                    // A new stream with silence in it for the first piece
                    pace += 1;
                    result.steps += 1;
                    misses = (wake, 0);
                    event = write + period(pace);
                    fx.opened(us(period(pace)));
                    sim.swap(&mut fx);
                    moved(&fx, &mut result, write);
                    continue;
                }
            }
            event += p;
        }
        // A long stall can fill the buffer for the worker, and so can a long block at seven times the load.
        assert!(stall.is_some() || load >= 7.0 || health.truncated_frames == 0);
        result.over = result.over_at.is_some();
        result
    }

    /// After a stall of the output thread it catches up with many packets at once. That must not count as slow blocks, but
    /// blocks that are really too slow must still go to the worker, during the catch-up or soon after it. All slow loads
    /// here are still faster than real time: seven times the measured blocks is 8.65 ms for 10 ms of sound.
    #[test]
    fn a_backlog_is_not_a_slow_filter() {
        let loads = [2.0, 4.0, 5.5, 7.0];
        // For each load: when the blocks went to the worker at the latest, gaps and the longest silence on the audio thread
        // and as `Effects` decides
        let mut worst = [0f64; 4];
        let mut gaps = [(0, 0); 4];
        let mut silence = [(0f64, 0f64); 4];
        let mut cases = [0; 4];
        // At twice the load: gaps with the worker always, cases in which it prevents gaps, and cases handed over
        let mut twice = (0, 0, 0);
        for pace in 1..4 {
            for packet in [96, 144, 441, 480] {
                for long in [30e3, 80e3, 200e3, 500e3] {
                    for seed in 1..=2 {
                        let case = |load, slow_from| Case {
                            way: Way::Policy,
                            pace,
                            load,
                            seed,
                            seconds: 8,
                            packet,
                            stall: Some((2e6, long)),
                            slow_from,
                            held: None,
                            more: More::default(),
                        };
                        let name = format!("pace {pace}, packets of {packet}, stall of {} ms, run {seed}", long / 1000.0);
                        assert!(!run(case(1.0, 0.0)).over, "{name}: handed over for the catch-up alone");
                        for (i, load) in loads.into_iter().enumerate() {
                            // Slower from the stall on
                            let policy = run(case(load, 2e6));
                            let inline = run(Case {
                                way: Way::Inline,
                                ..case(load, 2e6)
                            });
                            gaps[i].0 += inline.late + inline.dry;
                            gaps[i].1 += policy.late + policy.dry;
                            silence[i].0 = silence[i].0.max(inline.longest);
                            silence[i].1 = silence[i].1.max(policy.longest);
                            if load == 2.0 {
                                // Here the blocks often fit, and the two signs can take longer than the run. Only reported.
                                let worker = run(Case {
                                    way: Way::Worker,
                                    ..case(load, 2e6)
                                });
                                twice.0 += worker.late + worker.dry;
                                twice.1 += usize::from(inline.late + inline.dry > worker.late + worker.dry);
                                twice.2 += usize::from(policy.over);
                                continue;
                            }
                            cases[i] += 1;
                            let at = policy.over_at.unwrap_or(f64::INFINITY) - (2e6 + long);
                            worst[i] = worst[i].max(at);
                            // 2 s for the first sign, and the half second after it that the second needs
                            assert!(
                                at < 2.5e6,
                                "{name}, load {load}: slow blocks still here {} ms after the stall",
                                at / 1000.0
                            );
                        }
                    }
                }
            }
        }
        for (i, load) in loads.into_iter().enumerate() {
            println!(
                "load {load}: in {} cases to the worker at most {:.0} ms after the stall; gaps {} on the audio thread, {} as decided; longest \
                 silence {:.0} and {:.0} ms",
                cases[i],
                worst[i] / 1000.0,
                gaps[i].0,
                gaps[i].1,
                silence[i].0 / 1000.0,
                silence[i].1 / 1000.0
            );
            assert!(gaps[i].1 * if load > 2.0 { 2 } else { 1 } < gaps[i].0, "load {load}");
        }
        println!(
            "load 2: the worker always has {} gaps; it prevents some in {} cases, and {} of all were handed over",
            twice.0, twice.1, twice.2
        );
    }

    /// At the measured load, packets held up for a moment, as when a game takes the CPU: one packet 5 to 25 ms late, and
    /// two to four late packets in one catch-up after a stall, or one in each of a few wake-ups in a row. None of it may
    /// hand the blocks over for the session.
    #[test]
    fn held_up_packets_do_not_hand_over() {
        let mut cases = vec![];
        for extra in [5e3, 8e3, 12e3, 18e3, 25e3] {
            cases.push((1, extra, false, None));
        }
        for packets in 2..=4 {
            for extra in [8e3, 25e3] {
                cases.push((packets, extra, false, None));
                for long in [30e3, 80e3, 500e3] {
                    cases.push((packets, extra, true, Some((3e6, long))));
                }
            }
        }
        let (mut runs, mut over) = (0, vec![]);
        for pace in 1..4 {
            for packet in [144, 480] {
                for seed in 1..=2 {
                    for &(packets, extra, together, stall) in &cases {
                        let r = run(Case {
                            way: Way::Policy,
                            pace,
                            load: 1.0,
                            seed,
                            seconds: 8,
                            packet,
                            stall,
                            slow_from: 0.0,
                            held: Some(Held {
                                at: 3e6,
                                packets,
                                extra,
                                together,
                            }),
                            more: More::default(),
                        });
                        runs += 1;
                        if r.over {
                            let way = if together { "in one catch-up" } else { "in wake-ups in a row" };
                            over.push(format!(
                                "pace {pace}, packets of {packet}, run {seed}: {packets} x {} ms {way}",
                                extra / 1000.0
                            ));
                        }
                    }
                }
            }
        }
        println!("{} of {runs} runs handed over", over.len());
        for o in &over {
            println!("  {o}");
        }
        assert!(over.is_empty());
    }

    /// Gaps in `runs`, and the delay mean and p99 in ms of the pieces written from `from` on, in us
    fn after(runs: &[Paired], from: f64) -> (u32, f64, f64) {
        let mut all: Vec<f64> = runs
            .iter()
            .flat_map(|r| r.times.iter().zip(&r.delays).filter(|(t, _)| **t >= from).map(|(_, d)| *d))
            .collect();
        all.sort_by(f64::total_cmp);
        let mean = all.iter().sum::<f64>() / all.len().max(1) as f64;
        let p99 = all.get(all.len() * 99 / 100).copied().unwrap_or(f64::NAN);
        (runs.iter().map(|r| r.late + r.dry).sum(), mean, p99)
    }

    /// The case from the review, at the measured load: 8.5 ms more for one packet at 3 s and one at 4 s, or for five
    /// packets in a row at each. That can hand the blocks over, but they must come back: no more gaps than main, and
    /// eight seconds after the last one the delay is that of main again. Not to the frame: a queue with another history
    /// can settle a little higher or lower, as it does on main when the hiccups are 1 ms longer. The period that the
    /// worker adds is 5 or 10 ms, well above what is allowed here.
    #[test]
    fn two_hiccups_do_not_keep_the_worker() {
        for pace in 1..4 {
            for packets in [1, 5] {
                let hiccups: Vec<(f64, f64)> = [3e6, 4e6]
                    .iter()
                    .flat_map(|&at| (0..packets).map(move |k| (at + k as f64 * 1e4, 8500.0)))
                    .collect();
                let [inline, policy] = [Way::Inline, Way::Policy].map(|way| {
                    (1..=4)
                        .map(|seed| {
                            run(Case {
                                way,
                                pace,
                                load: 1.0,
                                seed,
                                seconds: 20,
                                packet: 480,
                                stall: None,
                                slow_from: 0.0,
                                held: None,
                                more: More {
                                    hiccups: hiccups.clone(),
                                    ..More::default()
                                },
                            })
                        })
                        .collect::<Vec<_>>()
                });
                let (main, change) = (after(&inline, 5e6), after(&policy, 5e6));
                let (calm, back) = (after(&inline, 12e6), after(&policy, 12e6));
                let (over, returns) = policy.iter().fold((0, 0), |(o, r), p| (o + p.handovers, r + p.returns));
                println!(
                    "{:>9}, {packets} x 8.5 ms at 3 and 4 s: gaps {} / {}; delay from 5 s {:.2} / {:.2}, p99 {:.1} / {:.1}; from 12 s \
                     {:.2} / {:.2}, p99 {:.1} / {:.1}; handed over {over}, back {returns}",
                    ["3 ms", "5 ms", "10 ms", "shared 10"][pace],
                    main.0,
                    change.0,
                    main.1,
                    change.1,
                    main.2,
                    change.2,
                    calm.1,
                    back.1,
                    calm.2,
                    back.2
                );
                assert!(change.0 <= main.0, "pace {pace}, {packets} packets: gaps");
                assert!(back.1 <= calm.1 + 1.0 && back.2 <= calm.2 + 4.0, "pace {pace}, {packets} packets: delay");
                assert_eq!(over, returns, "pace {pace}, {packets} packets: still with the worker");
            }
        }
    }

    /// With the worker, a wake-up with `packets` of 480 frames, and a last job of the worker that took `t` for one packet
    fn kept(fx: &mut Effects, t: f64, packets: usize) {
        fx.last = Some((us(t), 480));
        for _ in 0..packets {
            fx.wake.count(Duration::ZERO, 480);
        }
        fx.wrote(us(100.0), fx.period);
    }

    /// The blocks come back after two seconds of sound in which nine in ten wake-ups would have had half of their period
    /// to spare on the output thread. When they have to go to the worker again soon after, the next test is twice as long.
    /// At 3 ms they stay.
    #[test]
    fn the_blocks_come_back_when_the_worker_keeps_up() {
        let period = Duration::from_millis(10);
        let mut fx = Effects::new(&plans().0);
        fx.opened(period);
        let normal = |fx: &mut Effects, packets: usize| {
            for _ in 0..packets {
                charge(fx, 1236.0, 480);
                fx.wrote(us(1300.0), period);
            }
        };
        let signs = |fx: &mut Effects| {
            fx.slow(us(9000.0), period);
            normal(fx, 60);
            fx.slow(us(9000.0), period);
            assert!(fx.offload);
        };
        signs(&mut fx);
        assert_eq!(fx.wait, BACK);
        // Before the worker has done a job there is nothing to go by.
        fx.wake.count(Duration::ZERO, 480);
        fx.wrote(us(100.0), period);
        assert_eq!(fx.calm, 0);
        // Two seconds with 21 wake-ups in 200 without half of the period to spare are not enough, with 20 they are.
        for k in 0..400 {
            match k % 200 {
                0..5 => kept(&mut fx, 9800.0, 1),
                5..20 => kept(&mut fx, 5000.0, 1),
                20 if k < 200 => kept(&mut fx, 5000.0, 1),
                _ => kept(&mut fx, 1236.0, 1),
            }
            assert_eq!(fx.offload, k < 399, "wake-up {k}");
        }
        // Two packets in one wake-up at a pace that fits one have none to spare.
        signs(&mut fx);
        assert_eq!(fx.wait, 2 * BACK);
        for _ in 0..400 {
            kept(&mut fx, 2500.0, 2);
        }
        assert!(fx.offload);
        // Still twice the test
        for k in 0..400 {
            kept(&mut fx, 1236.0, 1);
            assert_eq!(fx.offload, k < 399, "wake-up {k}");
        }
        // After more than 20 s on the output thread, the wait starts again.
        normal(&mut fx, 2100);
        signs(&mut fx);
        assert_eq!(fx.wait, BACK);
        // A catch-up after a stall counts as its share.
        for _ in 0..192 {
            kept(&mut fx, 1236.0, 1);
        }
        kept(&mut fx, 1236.0, 8);
        assert!(!fx.offload, "a catch-up in time");
        // A session that opened with pieces of 3 ms keeps the worker.
        let mut fx = Effects::new(&plans().0);
        fx.opened(Duration::from_millis(3));
        for _ in 0..1000 {
            kept(&mut fx, 300.0, 1);
        }
        assert!(fx.offload && fx.for_good);
    }

    /// Blocks slower than real time: nine times the measured ones are 11.1 ms for 10 ms of sound. On the audio thread a
    /// catch-up then does not end, as more sound comes in than it can take. The worker cannot keep up either, but the output
    /// goes on: what does not fit into the queue for the worker is left out, with a fade.
    #[test]
    fn slower_than_real_time() {
        for pace in 1..4 {
            for packet in [144, 480] {
                let case = Case {
                    way: Way::Policy,
                    pace,
                    load: 9.0,
                    seed: 1,
                    seconds: 8,
                    packet,
                    stall: Some((2e6, 80e3)),
                    slow_from: 2e6,
                    held: None,
                    more: More::default(),
                };
                let policy = run(case.clone());
                let inline = run(Case { way: Way::Inline, ..case });
                let at = policy.over_at.unwrap_or(f64::INFINITY) - 2.08e6;
                println!(
                    "pace {pace}, packets of {packet}: to the worker {:.0} ms after the stall; gaps {} on the audio thread, {} as \
                     decided; longest silence {:.0} and {:.0} ms",
                    at / 1000.0,
                    inline.late + inline.dry,
                    policy.late + policy.dry,
                    inline.longest / 1000.0,
                    policy.longest / 1000.0
                );
                assert!(at < 2e6, "pace {pace}, packets of {packet}");
                assert!(inline.longest > 3e6 && policy.longest < 1e6, "pace {pace}, packets of {packet}");
            }
        }
    }

    /// The numbers from the review: eight packets after an 80 ms stall, at 10 ms.
    #[test]
    fn eight_packets_after_a_stall() {
        let period = Duration::from_millis(10);
        let mut fx = Effects::new(&plans().0);
        fx.opened(period);
        for _ in 0..8 {
            charge(&mut fx, 1236.0, 480);
        }
        fx.wrote(us(10_200.0), period);
        assert!(fx.sign.is_none(), "normal blocks");
        for _ in 0..8 {
            charge(&mut fx, 6000.0, 480);
        }
        fx.wrote(us(48_300.0), period);
        assert!(fx.sign.is_some() && !fx.offload, "blocks of 6 ms for 10 ms of sound: a sign");
        // A second one within half a second of sound is the same moment, and one after it hands over.
        for _ in 0..30 {
            charge(&mut fx, 1236.0, 480);
            fx.wrote(us(1300.0), period);
        }
        for _ in 0..8 {
            charge(&mut fx, 6000.0, 480);
        }
        fx.wrote(us(48_300.0), period);
        assert!(!fx.offload, "too soon");
        for _ in 0..10 {
            charge(&mut fx, 1236.0, 480);
            fx.wrote(us(1300.0), period);
        }
        for _ in 0..8 {
            charge(&mut fx, 6000.0, 480);
        }
        fx.wrote(us(48_300.0), period);
        assert!(fx.offload, "the second sign");
    }

    /// In a catch-up at 5 ms, one packet whose blocks take longer than the period is too slow, however many came with it.
    /// One that takes two periods or more is a stall of the thread and does not count.
    #[test]
    fn the_slowest_packet_of_a_catch_up() {
        let period = Duration::from_millis(5);
        let cases: [(f64, &[f64], bool); 5] = [
            (1236.0, &[4274.0], false),
            (1236.0, &[21_236.0], false),
            (1236.0, &[4944.0], true),
            // The stall must not hide the slow packet.
            (1236.0, &[4944.0, 21_236.0], true),
            (4944.0, &[10_616.0], true),
        ];
        for (cost, odd, slow) in cases {
            let mut fx = Effects::new(&plans().0);
            fx.opened(period);
            let mut busy = 50.0;
            for k in 0..40 {
                let t = odd.get(k / 10).copied().filter(|_| k % 10 == 5).unwrap_or(cost);
                charge(&mut fx, t, 480);
                busy += t;
            }
            fx.wrote(us(busy), period);
            assert_eq!(fx.sign.is_some(), slow, "blocks of {cost} us and {odd:?}");
        }
        // A short catch-up with a stall in it: the stall does not count for the others either.
        let mut fx = Effects::new(&plans().0);
        fx.opened(period);
        for t in [1236.0, 21_236.0, 1236.0, 1236.0] {
            charge(&mut fx, t, 480);
        }
        fx.wrote(us(24_994.0), period);
        assert!(fx.sign.is_none(), "a stall and three normal packets");
    }

    /// When the worker is free again
    fn free_worker(busy: &Option<(Box<Job>, f64)>) -> f64 {
        busy.as_ref().map_or(0.0, |(_, done)| *done)
    }

    /// Gaps (late writes and an empty line), delay mean and p99 in ms, steps to longer pieces, runs handed over
    fn summary(runs: &[Paired]) -> (u32, f64, f64, u32, usize) {
        let gaps = runs.iter().map(|r| r.late + r.dry).sum();
        let mut all: Vec<f64> = runs.iter().flat_map(|r| r.delays.iter().copied()).collect();
        all.sort_by(f64::total_cmp);
        let mean = all.iter().sum::<f64>() / all.len().max(1) as f64;
        let p99 = all.get(all.len() * 99 / 100).copied().unwrap_or(f64::NAN);
        (
            gaps,
            mean,
            p99,
            runs.iter().map(|r| r.steps).sum(),
            runs.iter().filter(|r| r.over).count(),
        )
    }

    /// The same sound and the same clocks with the blocks on the output thread (main), with the worker, and as `Effects`
    /// decides. The choice must cost no delay where the worker prevents no gaps, and keep the worker where it does.
    #[test]
    fn the_worker_only_where_it_prevents_gaps() {
        let seeds: u64 = std::env::var("PAIRED_SEEDS").ok().and_then(|v| v.parse().ok()).unwrap_or(4);
        let seconds: usize = std::env::var("PAIRED_SECONDS").ok().and_then(|v| v.parse().ok()).unwrap_or(10);
        println!("{seeds} runs of {seconds} s: gaps (late writes + empty line), delay mean / p99 ms, steps to longer pieces, runs handed over");
        for pace in 0..4 {
            for load in [1.0, 1.5, 2.0, 4.0] {
                let [inline, worker, policy] = [Way::Inline, Way::Worker, Way::Policy].map(|way| {
                    let runs: Vec<Paired> = (0..seeds).map(|s| paired(way, pace, load, s + 1, seconds)).collect();
                    let row = summary(&runs);
                    println!(
                        "{:>9} load {load:>3} {:<7} gaps {:>5}, delay {:5.1} / {:5.1}, steps {:>2}, over {:>2}",
                        ["3 ms", "5 ms", "10 ms", "shared 10"][pace],
                        format!("{way:?}"),
                        row.0,
                        row.1,
                        row.2,
                        row.3,
                        row.4
                    );
                    row
                });
                if pace == 0 {
                    // Pieces shorter than a block: the worker from the start
                    assert_eq!(policy.0, worker.0, "3 ms, load {load}");
                } else if load == 1.0 {
                    // No more delay than main, where the worker would add some
                    assert!(policy.4 == 0 && policy.1 <= inline.1 + 0.2 && policy.2 <= inline.2 + 0.5, "pace {pace}");
                    assert!(policy.1 + 3.0 < worker.1, "pace {pace}");
                } else if load >= 2.0 {
                    // Slow blocks: mostly with the worker, from the second sign of them on
                    // Half a second of sound between the two signs, and the tests of the way back, cost some at twice
                    // the load in these short runs: at most three quarters of the gaps of main. In runs of 60 s it is a
                    // quarter to a third.
                    assert!(
                        if load < 4.0 {
                            policy.0 * 4 <= inline.0 * 3
                        } else {
                            policy.0 * 4 < inline.0
                        },
                        "pace {pace}, load {load}"
                    );
                    assert!(load < 4.0 || policy.4 as u64 == seeds, "pace {pace}");
                }
            }
        }
    }

    #[test]
    fn occasional_misses_do_not_change_the_period() {
        let start = Instant::now();
        let mut misses = Misses::new(start);
        for n in 1..=60 {
            assert_eq!(misses.missed(start + Duration::from_secs(11 * n), 0), None);
        }
    }

    #[test]
    fn the_chain_survives_a_round_trip_to_the_worker() {
        let state = Shared::default();
        begin(&state, false, 4800);
        let mut out = out(&state, "");
        let mut health = Health::default();
        let plain = voice_plan(0.0);
        let mut ai = plain.clone();
        ai.settings.clean = Some(0.004);
        let mut reference = Chain::new(&plain);
        let mut expected = vec![];
        let mut fx = Effects::new(&plain);
        fx.offload = true;
        let (hand, worker) = Hand::new(true);
        let mut worker = Some(worker);
        let (jobs, done) = (hand.jobs, hand.done);
        for i in 0..9 {
            if i == 1 || i == 5 {
                // In place of the worker that switching AI on starts
                fx.worker = fx.worker.take().or(worker.take());
                let plan = if i == 1 { &ai } else { &plain };
                reference.set(plan);
                fx.set(plan);
            }
            let mut input: [[f32; 1]; 480] = std::array::from_fn(|j| [((i * 480 + j) as f32 * 0.03).sin() * 0.25]);
            reference.process(&input, |x| expected.extend_from_slice(x.as_flattened()));
            fx.feed(&mut input, &mut health, &mut out).unwrap();
            if let Ok(Work::Job(mut job)) = jobs.try_recv() {
                assert!((1..=6).contains(&i));
                job.process();
                done.send(job).unwrap();
                fx.feed(&mut [], &mut health, &mut out).unwrap();
            } else {
                assert!(i == 0 || i >= 6);
            }
        }
        assert_eq!(lock(&state.tape).samples, expected);
    }

    /// One slow job lets `batch` packets of `size` pile up, later the line runs dry, and then packets come as usual: every
    /// 10 ms, or 7 ms for 336 frames. Returns after how many ms the line plays again. The same number of packets goes
    /// through before in every case, so that the cleaner is at the same place in its block.
    fn recovery_ms(size: usize, batch: usize, off: bool) -> usize {
        let state = Shared::default();
        let mut out = out(&state, "");
        let mut health = Health::default();
        let (plain, ai) = plans();
        let (mut fx, mut hand) = effects(&plain, false);
        fx.set(&ai);
        let mut made = 0;
        let mut next = || {
            let p: Vec<[f32; 1]> = (made..made + size).map(|k| [(k as f32 * 0.05).sin() * 0.25]).collect();
            made += size;
            p
        };
        for _ in 0..18 - batch {
            assert!(fast(&mut fx, &mut hand, &mut next(), &mut health, &mut out));
        }
        fx.feed(&mut next(), &mut health, &mut out).unwrap();
        assert!(hand.pick());
        for _ in 0..batch {
            fx.feed(&mut next(), &mut health, &mut out).unwrap();
            assert!(!hand.pick());
        }
        assert_eq!(fx.waiting.len(), batch * size);
        hand.give();
        fx.feed(&mut [], &mut health, &mut out).unwrap();
        assert!(hand.pick());
        hand.give();
        fx.feed(&mut [], &mut health, &mut out).unwrap();
        if off {
            fx.set(&plain);
        }
        for _ in 0..6 {
            fast(&mut fx, &mut hand, &mut next(), &mut health, &mut out);
        }
        assert_eq!(health.truncated_frames, 0);
        let mut piece = [0.0; 480];
        while out.line.dry == 0 {
            out.line.take(&mut piece, 0);
        }
        while piece.iter().any(|x| *x != 0.0) {
            out.line.take(&mut piece, 0);
        }
        assert_eq!(out.line.dry, 1);
        let every = if size == 336 { 7 } else { 10 };
        let mut due = every;
        for ms in (10..=300).step_by(10) {
            out.new = 0;
            while due <= ms {
                let worked = fast(&mut fx, &mut hand, &mut next(), &mut health, &mut out);
                assert_eq!(worked, !off);
                due += every;
            }
            out.line.take(&mut piece, out.new);
            if piece.iter().any(|x| x.abs() > 1e-3) {
                return ms;
            }
        }
        panic!("the line does not play again");
    }

    #[test]
    fn one_slow_batch_does_not_make_the_line_wait_longer_later() {
        for off in [false, true] {
            let ms = [1, 2, 4, 10].map(|batch| recovery_ms(480, batch, off));
            println!("480 frames, AI off afterwards {off}: {ms:?} ms");
            assert_eq!(ms, [30; 4], "480 frames, AI off afterwards {off}");
            let ms = [1, 2, 5, 14].map(|batch| recovery_ms(336, batch, off));
            println!("336 frames, AI off afterwards {off}: {ms:?} ms");
            assert!(ms.iter().all(|t| *t == ms[0] && *t <= 40), "336 frames, AI off afterwards {off}: {ms:?}");
        }
    }

    /// Checks the tape against the sound that went in at `kept`: each frame once and in order, but for the fade after
    /// each gap. Returns the largest step from one sample to the next.
    fn check_order(tape: &[f32], kept: &[usize]) -> f32 {
        assert_eq!(tape.len(), kept.len());
        let mut fade = 0;
        let mut step = 0f32;
        for i in 0..tape.len() {
            if i > 0 && kept[i] != kept[i - 1] + 1 {
                assert!(kept[i] > kept[i - 1]);
                fade = Splice::FRAMES;
            }
            if fade > 0 {
                fade -= 1;
            } else {
                assert!(
                    (tape[i] - wave(kept[i])).abs() < 1e-6,
                    "frame {} at {i}: {} instead of {}",
                    kept[i],
                    tape[i],
                    wave(kept[i])
                );
            }
            if i > 0 {
                step = step.max((tape[i] - tape[i - 1]).abs());
            }
        }
        step
    }

    #[test]
    fn sound_that_does_not_fit_is_a_faded_gap_counted_once() {
        // Frames of the first packet that waits, and whether AI noise cancelling is off for the packet after the gap
        for (first, off) in [(480, false), (480, true), (240, false), (240, true)] {
            let state = Shared::default();
            begin(&state, false, 1 << 16);
            let mut out = out(&state, "");
            let mut health = Health::default();
            let (plain, ai) = plans();
            let (mut fx, mut hand) = effects(&plain, true);
            fx.set(&ai);
            let (mut made, mut kept) = (0, vec![]);
            kept.extend(feed_kept(&mut fx, &mut made, 480, &mut health, &mut out));
            assert!(hand.pick());
            hand.give();
            fx.feed(&mut [], &mut health, &mut out).unwrap();
            // The worker takes long, `waiting` fills up and more than one packet is lost.
            kept.extend(feed_kept(&mut fx, &mut made, 480, &mut health, &mut out));
            assert!(hand.pick());
            kept.extend(feed_kept(&mut fx, &mut made, first, &mut health, &mut out));
            while health.truncated_frames < 700 {
                kept.extend(feed_kept(&mut fx, &mut made, 480, &mut health, &mut out));
                assert!(!hand.pick());
            }
            let lost = health.truncated_frames;
            assert_eq!(lost, if first == 480 { 960 } else { 720 });
            if off {
                fx.set(&plain);
            }
            hand.give();
            fx.feed(&mut [], &mut health, &mut out).unwrap();
            assert!(hand.pick());
            hand.give();
            fx.feed(&mut [], &mut health, &mut out).unwrap();
            for _ in 0..4 {
                kept.extend(feed_kept(&mut fx, &mut made, 480, &mut health, &mut out));
                assert_eq!(hand.pick(), !off);
                hand.give();
                fx.feed(&mut [], &mut health, &mut out).unwrap();
            }
            assert_eq!((health.discontinuities, health.truncated_frames), (1, lost));
            let tape = lock(&state.tape).samples.clone();
            let gap = kept.windows(2).position(|k| k[1] != k[0] + 1).unwrap() + 1;
            let jump = (wave(kept[gap]) - wave(kept[gap - 1])).abs();
            let step = check_order(&tape, &kept);
            println!("first {first}, off {off}: jump {jump}, largest step {step}");
            assert!(jump > 0.2);
            assert!(step < jump / Splice::FRAMES as f32 + 0.002, "a step of {step} at a gap of {jump}");
        }
    }

    #[test]
    fn a_full_buffer_goes_to_the_worker_before_the_next_packet() {
        // Frames waiting, and whether the worker is back when the next packet comes
        for (waiting, back) in [(FRAMES, true), (FRAMES - 240, true), (FRAMES, false), (FRAMES - 240, false)] {
            let state = Shared::default();
            begin(&state, false, 1 << 16);
            let mut out = out(&state, "");
            let mut health = Health::default();
            let (plain, ai) = plans();
            let (mut fx, mut hand) = effects(&plain, true);
            fx.set(&ai);
            let mut made = 0;
            feed_wave(&mut fx, &mut made, 480, &mut health, &mut out);
            assert!(hand.pick());
            while fx.waiting.len() < waiting {
                let n = (waiting - fx.waiting.len()).min(480);
                feed_wave(&mut fx, &mut made, n, &mut health, &mut out);
            }
            if back {
                hand.give();
            }
            feed_wave(&mut fx, &mut made, 480, &mut health, &mut out);
            let lost = if back { 0 } else { 480 - (FRAMES - waiting) };
            assert_eq!(health.truncated_frames as usize, lost, "{waiting} waiting, back {back}");
            assert_eq!(health.discontinuities, u64::from(lost > 0));
            if back {
                assert!(hand.pick());
                assert_eq!(fx.waiting.len(), 480);
            }
            loop {
                hand.give();
                fx.feed(&mut [], &mut health, &mut out).unwrap();
                if !hand.pick() {
                    break;
                }
            }
            // Only the end of the last packet can be missing.
            let kept: Vec<usize> = (0..made - lost).collect();
            check_order(&lock(&state.tape).samples, &kept);
        }
    }

    #[derive(Clone, Copy, Debug)]
    enum Step {
        Packet(usize),
        /// The audio thread looks without a packet.
        Poll,
        /// The worker gives its job back.
        Back,
        Record(bool, usize),
        Stop,
        Ai(bool),
        Take,
        /// The blocks stay on the audio thread, as on main. Only at the start.
        Inline,
        /// They go to the worker from now on, as after a write that they made late.
        Over,
        /// They come back to the audio thread, as after a calm test with the worker.
        Home,
    }

    struct Both {
        tapes: [Vec<f32>; 2],
        /// Recordings that were stopped while sound for them was still with the worker
        lost: u32,
        /// What the worker still owed the tape at the end, and how often it ended
        owed: usize,
        ends: usize,
        passed: [usize; 2],
        gaps: u64,
        discontinuities: u64,
        /// Packets that lost frames although the worker was back
        needless: u64,
        dropped: u64,
    }

    /// Takes the steps with the worker, and the same sound through a chain on the audio thread as before.
    fn both(steps: &[Step]) -> Both {
        let (a, b) = (Shared::default(), Shared::default());
        let (mut out, mut sync) = (out(&a, "mic"), out(&b, "mic"));
        let mut health = Health::default();
        let (plain, ai) = plans();
        let (mut fx, mut hand) = effects(&plain, false);
        let mut chain = Chain::new(&plain);
        let (mut made, mut passed, mut piece) = (0, [0; 2], [0.0; 480]);
        let (mut gaps, mut dropping, mut needless, mut lost) = (0, false, 0, 0);
        for step in steps {
            out.new = 0;
            sync.new = 0;
            match *step {
                Step::Packet(n) => {
                    let back = hand.busy.is_none();
                    let before = health.truncated_frames;
                    let mono = feed_wave(&mut fx, &mut made, n, &mut health, &mut out);
                    let dropped = (health.truncated_frames - before) as usize;
                    if dropped > 0 && (dropped < n || !dropping) {
                        gaps += 1;
                    }
                    dropping = dropped > 0;
                    needless += u64::from(back && dropped > 0);
                    if dropped < n {
                        sync.packet(&mut chain, &mono[..n - dropped], now(&b));
                    }
                    hand.pick();
                }
                Step::Poll => {
                    fx.feed(&mut [], &mut health, &mut out).unwrap();
                    hand.pick();
                }
                Step::Back => hand.give(),
                Step::Record(one_input, frames) => {
                    begin(&a, one_input, frames);
                    begin(&b, one_input, frames);
                }
                Step::Stop => {
                    lost += u32::from(fx.job.is_none() || !fx.waiting.is_empty());
                    a.stop_test();
                    b.stop_test();
                }
                Step::Ai(on) => {
                    // Settings that change while packets wait are used for those too, a little early.
                    if fx.waiting.is_empty() {
                        let plan = if on { &ai } else { &plain };
                        if on && fx.offload && fx.worker.is_none() {
                            fx.worker = Some(hand.worker());
                        }
                        fx.set(plan);
                        chain.set(plan);
                    }
                }
                Step::Take => {
                    out.line.take(&mut piece, out.new);
                    sync.line.take(&mut piece, sync.new);
                }
                Step::Inline => fx.offload = false,
                Step::Home => fx.come_back(),
                Step::Over => {
                    // As `hand_over` does, with the worker of the test
                    fx.offload = true;
                    if fx.worker.is_none() && (fx.plan.as_ref().is_some_and(offload) || fx.job.as_ref().unwrap().chain.uses_ai()) {
                        fx.worker = Some(hand.worker());
                    }
                }
            }
            passed[0] += out.new;
            passed[1] += sync.new;
            // Nothing is out: nothing is owed, whatever was counted and then given up.
            if fx.job.is_some() && fx.waiting.is_empty() {
                assert_eq!(a.owed.load(Relaxed), 0, "after {step:?}");
            }
        }
        loop {
            out.new = 0;
            hand.give();
            fx.feed(&mut [], &mut health, &mut out).unwrap();
            passed[0] += out.new;
            if !hand.pick() && fx.waiting.is_empty() {
                break;
            }
        }
        hand.pick_old();
        let tapes = [lock(&a.tape).samples.clone(), lock(&b.tape).samples.clone()];
        Both {
            tapes,
            lost,
            owed: a.owed.load(Relaxed),
            ends: hand.ends,
            passed,
            gaps,
            discontinuities: health.discontinuities,
            needless,
            dropped: health.truncated_frames,
        }
    }

    /// The tape of the worker is that of the audio thread, and it has all of it.
    fn same_tape(r: &Both) -> bool {
        r.tapes[0] == r.tapes[1] && r.owed == 0
    }

    #[test]
    fn a_recording_holds_only_what_came_after_it_began() {
        use Step::*;
        let p = Packet(480);
        let warm = [Ai(true), p, Back, Poll, p, Back, Poll];
        let orders: [&[Step]; 9] = [
            // While a job is with the worker
            &[p, Take, Record(false, 48_000), Back, Poll, Take, p, Back, Poll, Take, p],
            // While old frames wait, and the job is back but not taken yet
            &[p, p, p, Back, Record(false, 48_000), p, Back, Poll, p],
            // Both
            &[p, p, p, Record(false, 48_000), p, p, Back, Poll, Back, Poll, p],
            // Twice in a row
            &[p, p, Record(false, 48_000), p, Record(false, 48_000), p, Back, Poll, Back, Poll, p],
            // Stopped, and again
            &[
                Record(false, 48_000),
                p,
                Back,
                Poll,
                Stop,
                p,
                p,
                Record(false, 48_000),
                Back,
                Poll,
                p,
                Back,
                Poll,
            ],
            // The tape is full in the middle of a batch.
            &[p, p, Record(false, 700), p, p, Back, Poll, Back, Poll, p, Back, Poll],
            // AI noise cancelling goes off and on again.
            &[
                p,
                Record(false, 48_000),
                Back,
                Poll,
                Ai(false),
                p,
                Back,
                Poll,
                p,
                Back,
                Poll,
                p,
                p,
                Ai(true),
                p,
                Back,
                Poll,
                p,
                p,
            ],
            &[
                Ai(false),
                p,
                Back,
                Poll,
                p,
                Back,
                Poll,
                p,
                Back,
                Poll,
                p,
                Record(false, 48_000),
                p,
                Ai(true),
                p,
                Back,
                Poll,
                p,
                Back,
                Poll,
            ],
            // For tuning
            &[p, p, Record(true, 48_000), Back, Poll, p, Back, Poll, p],
        ];
        for (i, order) in orders.iter().enumerate() {
            let steps: Vec<Step> = warm.iter().chain(order.iter()).copied().collect();
            let r = both(&steps);
            let [worker, sync] = &r.tapes;
            println!(
                "order {i}: {} frames on tape, {} on the audio thread, worker ended {} times",
                worker.len(),
                sync.len(),
                r.ends
            );
            assert!(r.lost == 0 && !sync.is_empty(), "order {i}");
            assert!(same_tape(&r), "order {i}: {} frames instead of {}", worker.len(), sync.len());
            assert_eq!(r.passed[0], r.passed[1], "order {i}");
            assert_eq!((r.gaps, r.discontinuities, r.needless, r.dropped), (0, 0, 0, 0), "order {i}");
        }
    }

    #[test]
    fn stop_keeps_the_sound_that_was_already_captured() {
        use Step::*;
        let p = Packet(480);
        let warm = [Ai(true), p, Back, Poll, p, Back, Poll];
        let orders: [&[Step]; 5] = [
            // At a batch boundary: the first packet is back, the second with the worker
            &[Record(false, 48_000), p, p, Back, Poll, Stop, Back, Poll, p, Back, Poll],
            // One packet with the worker, one waiting
            &[Record(false, 48_000), p, p, Stop, Back, Poll, Back, Poll, p, Back, Poll],
            // In the middle of a batch: more comes after the stop, into the same batch
            &[Record(false, 48_000), p, p, Stop, p, p, Back, Poll, Back, Poll],
            // A new recording begins while the end of the old one is on its way.
            &[
                Record(false, 48_000),
                p,
                p,
                Stop,
                Record(false, 48_000),
                p,
                Back,
                Poll,
                Back,
                Poll,
                p,
                Back,
                Poll,
            ],
            // The tape is full in the end that comes late.
            &[Record(false, 700), p, p, Stop, Back, Poll, Back, Poll],
        ];
        let mut wrong = vec![];
        for (i, order) in orders.iter().enumerate() {
            let steps: Vec<Step> = warm.iter().chain(order.iter()).copied().collect();
            let r = both(&steps);
            let [worker, sync] = &r.tapes;
            println!(
                "stop {i}: {} frames on tape, {} on the audio thread, {} and {} passed, {} owed",
                worker.len(),
                sync.len(),
                r.passed[0],
                r.passed[1],
                r.owed
            );
            assert!(r.lost > 0 && !sync.is_empty(), "order {i}");
            if !same_tape(&r) || r.passed[0] != r.passed[1] {
                wrong.push(i);
            }
        }
        assert!(wrong.is_empty(), "orders {wrong:?}");
    }

    /// The blocks go from the audio thread to the worker while sound runs: nothing is lost, doubled or out of order.
    #[test]
    fn handing_over_keeps_the_sound_whole() {
        use Step::*;
        let p = Packet(480);
        let orders: [&[Step]; 8] = [
            &[
                Inline,
                Ai(true),
                Record(false, 48_000),
                p,
                p,
                Take,
                Over,
                p,
                Take,
                Back,
                Poll,
                p,
                Take,
                Back,
                Poll,
                p,
            ],
            // Right after a packet, with nothing in between
            &[Inline, Ai(true), Record(false, 48_000), p, Over, p, p, p, Back, Poll, Back, Poll, p],
            // While the AI fades out, and when it is off
            &[
                Inline,
                Ai(true),
                Record(false, 48_000),
                p,
                Ai(false),
                Over,
                p,
                p,
                Back,
                Poll,
                p,
                Back,
                Poll,
                p,
            ],
            &[
                Inline,
                Record(false, 48_000),
                p,
                Over,
                p,
                Ai(true),
                p,
                Back,
                Poll,
                p,
                Back,
                Poll,
                Ai(false),
                p,
                Back,
                Poll,
                p,
            ],
            // In the middle of a recording that stops
            &[Inline, Ai(true), Record(false, 48_000), p, p, Over, p, Stop, p, Back, Poll, Back, Poll, p],
            // Back to the audio thread with a job out and a packet waiting, and over again
            &[
                Inline,
                Ai(true),
                Record(false, 48_000),
                p,
                Over,
                p,
                p,
                Home,
                p,
                Back,
                Poll,
                p,
                Back,
                Poll,
                p,
                p,
                Over,
                p,
                Back,
                Poll,
                p,
            ],
            // Back and over again before the job came back, and back while the AI fades out
            &[
                Inline,
                Ai(true),
                Record(false, 48_000),
                p,
                Over,
                p,
                Home,
                Over,
                p,
                Back,
                Poll,
                Home,
                Ai(false),
                p,
                Back,
                Poll,
                p,
                p,
            ],
            // Back in the middle of a recording that stops, and a new one
            &[
                Inline,
                Ai(true),
                Record(false, 48_000),
                p,
                Over,
                p,
                p,
                Home,
                Stop,
                Back,
                Poll,
                Record(false, 48_000),
                p,
                Back,
                Poll,
                p,
            ],
        ];
        for (i, order) in orders.iter().enumerate() {
            let r = both(order);
            let [worker, sync] = &r.tapes;
            println!("over {i}: {} frames on tape, {} on the audio thread", worker.len(), sync.len());
            assert!(!sync.is_empty(), "order {i}");
            assert!(same_tape(&r), "order {i}: {} frames instead of {}", worker.len(), sync.len());
            assert_eq!(r.passed[0], r.passed[1], "order {i}");
            assert_eq!((r.gaps, r.discontinuities, r.needless, r.dropped), (0, 0, 0, 0), "order {i}");
        }
    }

    /// A packet is looked at while the recording runs, and then the audio thread stops for `pause`. In that time another
    /// thread stops the recording and reads the tape, for Play or for tuning. Returns what the reader got, and what the
    /// tape holds in the end.
    fn stop_in_between(worker: bool, tuning: bool, pause: Duration) -> (usize, usize) {
        let state = Arc::new(Shared::default());
        let mut out = out(&state, "mic");
        let mut health = Health::default();
        let (plain, ai) = plans();
        let (mut fx, mut hand) = effects(&plain, true);
        if worker {
            fx.set(&ai);
        }
        let mut made = 0;
        for _ in 0..3 {
            let mut mono: Vec<[f32; 1]> = (made..made + 480).map(|k| [wave(k)]).collect();
            made += 480;
            fast(&mut fx, &mut hand, &mut mono, &mut health, &mut out);
        }
        assert_eq!(fx.worker.is_some(), worker);
        begin(&state, tuning, 48_000);
        let (send, got) = sync_channel(1);
        let reader = state.clone();
        BETWEEN.with(|b| {
            *b.borrow_mut() = Some(Box::new(move || {
                let reader = reader.clone();
                // As `Mic::test` and `take_tuning_tape` do it
                let thread = std::thread::spawn(move || {
                    if tuning {
                        reader.tuned().samples.len()
                    } else {
                        reader.stop_test();
                        reader.played().len()
                    }
                });
                let until = Instant::now() + pause;
                while !thread.is_finished() && Instant::now() < until {
                    std::thread::sleep(Duration::from_millis(1));
                }
                send.send(thread).unwrap();
            }))
        });
        feed_wave(&mut fx, &mut made, 480, &mut health, &mut out);
        BETWEEN.with(|b| assert!(b.borrow().is_none(), "the audio thread did not look"));
        if worker {
            assert!(hand.pick());
            hand.give();
            fx.feed(&mut [], &mut health, &mut out).unwrap();
        }
        assert!(fx.job.is_some() && fx.waiting.is_empty());
        assert_eq!(state.owed.load(Relaxed), 0);
        let read = got.recv().unwrap().join().unwrap();
        let kept = lock(&state.tape).samples.len();
        (read, kept)
    }

    #[test]
    fn stop_between_the_look_and_the_count() {
        for worker in [false, true] {
            for tuning in [false, true] {
                // The reader waits for the packet that the recording took.
                let (read, kept) = stop_in_between(worker, tuning, Duration::from_millis(50));
                println!("worker {worker}, tuning {tuning}: {read} read, {kept} left on the tape");
                assert_eq!(read, 480, "worker {worker}, tuning {tuning}");
                assert_eq!(kept, if tuning { 0 } else { 480 }, "worker {worker}, tuning {tuning}");
                // It waits only so long. Then the packet comes too late, and it must not change a tape that was read.
                let (read, kept) = stop_in_between(worker, tuning, Duration::from_millis(400));
                println!("after the wait, worker {worker}, tuning {tuning}: {read} read, {kept} left on the tape");
                assert_eq!((read, kept), (0, 0), "worker {worker}, tuning {tuning}, too late");
            }
        }
    }

    /// Starts and stops that come between two looks of the audio thread. Each look sees one recording, whole.
    #[test]
    fn starts_and_stops_between_two_feeds() {
        use Step::*;
        let p = Packet(480);
        let warm = [Ai(true), p, Back, Poll, p, Back, Poll];
        let r = Record(false, 48_000);
        let orders: [(&[Step], usize); 6] = [
            // A start and a stop: nothing goes on the tape.
            (&[p, r, Stop, p, Back, Poll, p, Back, Poll], 0),
            // A stop and a start: only what comes after it
            (&[r, p, Back, Poll, p, Stop, r, p, Back, Poll, p, Back, Poll], 960),
            (&[r, p, p, Stop, r, p, Back, Poll, Back, Poll, p, Back, Poll], 960),
            // Two starts
            (&[p, r, r, p, Back, Poll, p, Back, Poll], 960),
            (&[r, p, p, r, r, p, Back, Poll, Back, Poll], 480),
            // Stop, stop, start, start
            (&[r, p, Stop, Stop, r, r, p, Back, Poll, Back, Poll], 480),
        ];
        for (i, (order, frames)) in orders.iter().enumerate() {
            let steps: Vec<Step> = warm.iter().chain(order.iter()).copied().collect();
            let r = both(&steps);
            let [worker, sync] = &r.tapes;
            println!("between {i}: {} frames on tape, {} on the audio thread", worker.len(), sync.len());
            assert!(same_tape(&r), "order {i}: {} frames instead of {}", worker.len(), sync.len());
            assert_eq!(worker.len(), *frames, "order {i}");
            assert_eq!(r.passed[0], r.passed[1], "order {i}");
        }
    }

    #[test]
    fn the_worker_ends_when_ai_is_off_and_comes_back() {
        let state = Shared::default();
        begin(&state, false, 1 << 16);
        let mut out = out(&state, "");
        let mut health = Health::default();
        let (plain, ai) = plans();
        let (mut fx, mut hand) = effects(&plain, true);
        fx.worker = None;
        let mut made = 0;
        for cycle in 0..5usize {
            assert!(fx.worker.is_none());
            // The buffers of a real start, and then the worker of the test. The last one has not looked at its end yet.
            fx.start();
            fx.worker = Some(hand.worker());
            fx.set(&ai);
            assert_eq!(hand.ends, cycle.saturating_sub(1));
            for _ in 0..4 {
                let mut mono: Vec<[f32; 1]> = (made..made + 480).map(|k| [wave(k)]).collect();
                made += 480;
                assert!(fast(&mut fx, &mut hand, &mut mono, &mut health, &mut out));
            }
            hand.pick_old();
            assert_eq!(hand.ends, cycle);
            fx.set(&plain);
            for packet in 0.. {
                assert!(packet < 50, "cycle {cycle}: the worker stays");
                feed_wave(&mut fx, &mut made, 480, &mut health, &mut out);
                if fx.worker.is_none() {
                    break;
                }
                assert!(hand.pick(), "cycle {cycle}: the worker stays with nothing to do");
                hand.give();
                fx.feed(&mut [], &mut health, &mut out).unwrap();
            }
            let job = fx.job.as_ref().unwrap();
            let kept = job.input.capacity() + job.output.capacity() + fx.waiting.capacity();
            println!("cycle {cycle}: {} bytes kept, {} freed by the workers so far", kept * 4, hand.freed);
            assert_eq!(kept, 0);
        }
        hand.pick();
        assert_eq!((hand.ends, hand.freed), (5, 5 * 59_520));
        let kept: Vec<usize> = (0..made).collect();
        check_order(&lock(&state.tape).samples, &kept);
    }

    /// Waits for the worker to give back what it has.
    fn home(fx: &mut Effects, health: &mut Health, out: &mut Out<'_>) {
        let until = Instant::now() + Duration::from_secs(5);
        while fx.job.is_none() || !fx.waiting.is_empty() {
            assert!(Instant::now() < until, "the worker does not answer");
            std::thread::sleep(Duration::from_millis(1));
            fx.feed(&mut [], health, out).unwrap();
        }
    }

    #[test]
    fn ai_on_again_while_the_worker_ends() {
        let (a, b) = (Shared::default(), Shared::default());
        begin(&a, false, 1 << 20);
        begin(&b, false, 1 << 20);
        let (mut out, mut sync) = (out(&a, ""), out(&b, ""));
        let mut health = Health::default();
        let (plain, ai) = plans();
        let mut fx = Effects::new(&plain);
        fx.offload = true;
        let mut chain = Chain::new(&plain);
        let (mut made, mut ended, mut alive) = (0, vec![], 0);
        for cycle in 0..5usize {
            if let Some((_, thread)) = fx.ended.take() {
                alive += usize::from(!thread.is_finished());
                ended.push(thread);
            }
            fx.set(&ai);
            chain.set(&ai);
            assert!(fx.worker.is_some());
            for _ in 0..3 {
                let mono = feed_wave(&mut fx, &mut made, 480, &mut health, &mut out);
                sync.packet(&mut chain, &mono, now(&b));
                home(&mut fx, &mut health, &mut out);
            }
            fx.set(&plain);
            chain.set(&plain);
            for packet in 0.. {
                if fx.worker.is_none() {
                    break;
                }
                assert!(packet < 50, "cycle {cycle}: the worker stays");
                let mono = feed_wave(&mut fx, &mut made, 480, &mut health, &mut out);
                sync.packet(&mut chain, &mono, now(&b));
                home(&mut fx, &mut health, &mut out);
            }
            println!("cycle {cycle}: the worker was told to end");
        }
        ended.extend(fx.ended.take().map(|(_, thread)| thread));
        let until = Instant::now() + Duration::from_secs(5);
        while ended.iter().any(|t| !t.is_finished()) {
            assert!(Instant::now() < until, "a worker does not end");
            std::thread::sleep(Duration::from_millis(1));
        }
        println!("{} workers ended, {alive} of them still ran when AI came back", ended.len());
        assert_eq!(ended.len(), 5);
        assert_eq!(lock(&a.tape).samples, lock(&b.tape).samples);
        assert_eq!(a.owed.load(Relaxed), 0);
    }

    #[test]
    fn play_waits_a_little_for_the_end_of_the_recording() {
        let s = Arc::new(Shared::default());
        let t = Instant::now();
        s.settle();
        assert!(t.elapsed() < Duration::from_millis(50));
        s.owed.store(480, Relaxed);
        let t = Instant::now();
        s.settle();
        let waited = t.elapsed();
        assert!(waited >= Duration::from_millis(250) && waited < Duration::from_secs(2), "{waited:?}");
        let other = s.clone();
        let worker = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(20));
            other.owed.store(0, Release);
        });
        let t = Instant::now();
        s.settle();
        println!("gave up after {waited:?}, got the end after {:?}", t.elapsed());
        assert!(t.elapsed() < Duration::from_millis(200));
        worker.join().unwrap();
    }
}
