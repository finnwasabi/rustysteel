//! The output thread never waits for a neural network block.
use super::*;
use std::sync::mpsc::{sync_channel, Receiver, SyncSender, TryRecvError};
use std::thread::JoinHandle;

const FRAMES: usize = 4800;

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
    fn start() -> Self {
        let (send, jobs) = sync_channel::<Work>(1);
        let (done, ready) = sync_channel(1);
        let thread = named("microphone effects", move || {
            let mut task = 0;
            // SAFETY: the task index lives through the call. Priority is optional.
            let _priority = unsafe { AvSetMmThreadCharacteristicsW(w!("Pro Audio"), &mut task) }.ok().map(Priority);
            while let Ok(Work::Job(mut job)) = jobs.recv() {
                job.process();
                if done.send(job).is_err() {
                    break;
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
}

impl Effects {
    pub(super) fn new(plan: &Plan) -> Self {
        let mut effects = Self {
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
        };
        if offload(plan) {
            effects.start();
        }
        effects
    }

    fn start(&mut self) {
        let job = self.job.as_mut().expect("no worker owns the chain yet");
        job.input.reserve(FRAMES);
        job.output.reserve(FRAMES + 480);
        self.waiting.reserve(FRAMES);
        self.ended = None;
        self.worker = Some(Worker::start());
    }

    pub(super) fn set(&mut self, plan: &Plan) {
        if offload(plan) && self.worker.is_none() {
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
                    self.job = Some(job);
                }
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => return Err(AUDCLNT_E_DEVICE_INVALIDATED.into()),
            }
        }
        if self.waiting.is_empty() && mono.is_empty() {
            return Ok(());
        }
        if self.waiting.is_empty() && self.plan.as_ref().is_none_or(|p| !offload(p)) {
            if let Some(job) = self.job.as_mut().filter(|j| !j.chain.uses_ai()) {
                if let Some(plan) = self.plan.take() {
                    job.chain.set(&plan);
                }
                if let Some(worker) = self.worker.take() {
                    // The last job of the AI is back, and nothing waits. The worker frees its buffers and ends.
                    let rest = Rest {
                        buffers: [std::mem::take(&mut job.input), std::mem::take(&mut self.waiting)],
                        output: std::mem::take(&mut job.output),
                        ready: worker.ready,
                    };
                    _ = worker.send.try_send(Work::End(rest));
                    self.ended = Some((worker.send, worker.thread));
                }
                self.splice.packet(mono, false, false);
                self.dropping = false;
                out.packet(&mut job.chain, mono);
                return Ok(());
            }
        }
        if self.job.is_some() && !self.waiting.is_empty() && self.waiting.len() + mono.len() > FRAMES {
            self.send()?;
        }
        let take = out.shared.takes.load(Relaxed);
        if take != self.take {
            // What waits belongs to no tape now.
            self.owed -= self.end.unwrap_or(self.waiting.len()) - self.old;
            (self.take, self.old, self.end) = (take, self.waiting.len(), None);
        }
        if self.end.is_none() && !out.shared.recording.load(Relaxed) {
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
            if self.end.is_none() {
                self.owed += n;
                out.shared.owed.store(self.owed, Release);
            }
        }
        if self.job.is_some() {
            self.send()?;
        }
        Ok(())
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

    // Release measurements for Noisy room with Deep voice. In each second use
    // 98 median blocks, one p99 and one worst block. The shared mixer takes
    // 10 ms and is written on wake too, so the 10 ms row holds for it. No real
    // clock or audio device is involved.
    #[test]
    fn ai_blocks_do_not_hold_up_the_last_write() {
        for period in [3000, 5000, 10000] {
            // In halves of the measured load
            for load in [2, 3, 4, 8] {
                let dry = simulate(period, load);
                println!("{period} us, load {}: dry {dry}", load as f32 / 2.0);
                if load == 2 {
                    assert_eq!(dry, 0);
                }
            }
        }
    }

    fn simulate(period: usize, load: usize) -> u32 {
        let state = Shared::default();
        let mut out = out(&state, "");
        let mut health = Health::default();
        let mut fx = Effects::new(&voice_plan(0.0));
        assert!(fx.worker.is_none());
        let (hand, worker) = Hand::new(true);
        fx.worker = Some(worker);
        let (jobs, done) = (hand.jobs, hand.done);
        let mut plan = voice_plan(0.0);
        plan.settings.clean = Some(0.004);
        fx.set(&plan);
        let mut busy: Option<Box<Job>> = None;
        let (mut next, mut finished, mut blocks, mut received, mut overruns) = (7000, 0, 0, 0, 0);
        let mut piece = [0.; 480];
        let mut packet = [[0.1]; 480];
        for now in (0..2_000_000).step_by(period) {
            out.new = 0;
            if now >= finished {
                if let Some(job) = busy.take() {
                    done.send(job).unwrap();
                }
            }
            let input: &mut [[f32; 1]] = if now >= next {
                next += 10000;
                &mut packet
            } else {
                &mut []
            };
            fx.feed(input, &mut health, &mut out).unwrap();
            if blocks == 0 {
                assert_eq!(out.new, 0, "the wire processed the first packet itself");
            }
            received += out.new;
            if let Ok(Work::Job(mut job)) = jobs.try_recv() {
                assert!(busy.is_none());
                copy(&mut job);
                finished = now;
                for _ in job.input.as_chunks::<480>().0 {
                    let cost = match blocks % 100 {
                        40 => 2654,
                        80 => 4274,
                        _ => 1236,
                    };
                    finished += load * cost / 2;
                    blocks += 1;
                }
                overruns += usize::from(finished > now + period);
                busy = Some(job);
            }
            out.line.take(&mut piece[..period * 48 / 1000], out.new);
        }
        // A stalled worker owns its packet across writes. No more than the last
        // few packets may still be in flight when the virtual clock stops.
        assert!(blocks >= 198 && received >= 197 * 480);
        assert_eq!(health.truncated_frames, 0);
        if period == 3000 {
            assert!(overruns > 0);
        }
        out.line.dry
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
        state.recording.store(true, Relaxed);
        lock(&state.tape).samples = Vec::with_capacity(4800);
        let mut out = out(&state, "");
        let mut health = Health::default();
        let plain = voice_plan(0.0);
        let mut ai = plain.clone();
        ai.settings.clean = Some(0.004);
        let mut reference = Chain::new(&plain);
        let mut expected = vec![];
        let mut fx = Effects::new(&plain);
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
                        sync.packet(&mut chain, &mono[..n - dropped]);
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
                    a.recording.store(false, Relaxed);
                    b.recording.store(false, Relaxed);
                }
                Step::Ai(on) => {
                    // Settings that change while packets wait are used for those too, a little early.
                    if fx.waiting.is_empty() {
                        let plan = if on { &ai } else { &plain };
                        if on && fx.worker.is_none() {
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
            }
            passed[0] += out.new;
            passed[1] += sync.new;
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
                sync.packet(&mut chain, &mono);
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
                sync.packet(&mut chain, &mono);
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
