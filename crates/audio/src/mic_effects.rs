//! The output thread never waits for a neural network block.
use super::*;
use std::sync::mpsc::{sync_channel, Receiver, SyncSender, TryRecvError};

const FRAMES: usize = 4800;

struct Job {
    chain: Chain,
    plan: Option<Plan>,
    input: Vec<[f32; 1]>,
    output: Vec<f32>,
}

impl Job {
    fn process(&mut self) {
        if let Some(plan) = self.plan.take() {
            self.chain.set(&plan);
        }
        self.output.clear();
        self.chain.process(&self.input, |x| self.output.extend_from_slice(x.as_flattened()));
    }
}

struct Worker {
    send: SyncSender<Box<Job>>,
    ready: Receiver<Box<Job>>,
}

impl Worker {
    fn start() -> Self {
        let (send, jobs) = sync_channel::<Box<Job>>(1);
        let (done, ready) = sync_channel(1);
        named("microphone effects", move || {
            let mut task = 0;
            // SAFETY: the task index lives through the call. Priority is optional.
            let _priority = unsafe { AvSetMmThreadCharacteristicsW(w!("Pro Audio"), &mut task) }.ok().map(Priority);
            while let Ok(mut job) = jobs.recv() {
                job.process();
                if done.send(job).is_err() {
                    break;
                }
            }
        });
        Self { send, ready }
    }
}

/// One job owns the chain. While it runs we can collect up to one capture buffer.
pub(super) struct Effects {
    job: Option<Box<Job>>,
    worker: Option<Worker>,
    waiting: Vec<[f32; 1]>,
    plan: Option<Plan>,
}

impl Effects {
    pub(super) fn new(plan: &Plan) -> Self {
        let mut effects = Self {
            job: Some(Box::new(Job {
                chain: Chain::new(plan),
                plan: None,
                input: Vec::new(),
                output: Vec::new(),
            })),
            worker: None,
            waiting: Vec::new(),
            plan: None,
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
        self.worker = Some(Worker::start());
    }

    pub(super) fn set(&mut self, plan: &Plan) {
        if offload(plan) && self.worker.is_none() {
            self.start();
        }
        self.plan = Some(plan.clone());
    }

    pub(super) fn feed(&mut self, mono: &[[f32; 1]], health: &mut Health, out: &mut Out<'_>) -> Result<()> {
        if self.job.is_none() {
            match self.worker.as_ref().unwrap().ready.try_recv() {
                Ok(job) => {
                    if !job.output.is_empty() {
                        out.put(&job.output);
                        out.note_arrival(job.output.len());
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
        if self.waiting.is_empty() && self.plan.as_ref().is_none_or(|p| !offload(p)) {
            if let Some(job) = self.job.as_mut().filter(|j| !j.chain.uses_ai()) {
                if let Some(plan) = self.plan.take() {
                    job.chain.set(&plan);
                }
                out.packet(&mut job.chain, mono);
                return Ok(());
            }
        }
        let n = mono.len().min(FRAMES - self.waiting.len());
        self.waiting.extend_from_slice(&mono[..n]);
        health.truncated_frames += (mono.len() - n) as u64;
        if let Some(mut job) = self.job.take() {
            job.plan = self.plan.take();
            std::mem::swap(&mut job.input, &mut self.waiting);
            self.waiting.clear();
            self.worker
                .as_ref()
                .unwrap()
                .send
                .try_send(job)
                .map_err(|_| AUDCLNT_E_DEVICE_INVALIDATED)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::voice_plan;
    use super::*;

    // Release measurements for Noisy room with Deep voice. In each second use
    // 98 median blocks, one p99 and one worst block. The last shared read is
    // 2.5 ms before the write. No real clock or audio device is involved.
    #[test]
    fn ai_blocks_do_not_hold_up_the_last_write() {
        for period in [3000, 5000, 10000] {
            for shared in [false, true] {
                if shared && period != 10000 {
                    continue;
                }
                for load in [1, 2, 4] {
                    simulate(period, shared, load);
                }
            }
        }
    }

    fn simulate(period: usize, shared: bool, load: usize) {
        let state = Shared::default();
        let mut out = Out {
            shared: &state,
            input: "",
            line: Line::default(),
            monitor: None,
            new: 0,
        };
        let mut health = Health::default();
        let mut fx = Effects::new(&voice_plan(0.0));
        assert!(fx.worker.is_none());
        let (send, jobs) = sync_channel(1);
        let (done, ready) = sync_channel(1);
        fx.worker = Some(Worker { send, ready });
        let mut plan = voice_plan(0.0);
        plan.settings.clean = Some(0.004);
        fx.set(&plan);
        let mut busy: Option<Box<Job>> = None;
        let (mut next, mut finished, mut blocks, mut received, mut overruns) = (7000, 0, 0, 0, 0);
        let mut piece = [0.; 480];
        for wake in (0..2_000_000).step_by(period) {
            let reads = if shared { &[0, 5500, 7500][..] } else { &[0][..] };
            for offset in reads {
                let now = wake + offset;
                out.new = 0;
                if now >= finished {
                    if let Some(job) = busy.take() {
                        done.send(job).unwrap();
                    }
                }
                let input = if now >= next {
                    next += 10000;
                    &[[0.1]; 480][..]
                } else {
                    &[][..]
                };
                fx.feed(input, &mut health, &mut out).unwrap();
                if blocks == 0 {
                    assert_eq!(out.new, 0, "the wire processed the first packet itself");
                }
                received += out.new;
                if let Ok(mut job) = jobs.try_recv() {
                    assert!(busy.is_none());
                    if let Some(plan) = job.plan.take() {
                        job.chain.set(&plan);
                    }
                    job.output.clear();
                    job.output.extend_from_slice(job.input.as_flattened());
                    finished = now;
                    for _ in job.input.as_chunks::<480>().0 {
                        let cost = match blocks % 100 {
                            40 => 2654,
                            80 => 4274,
                            _ => 1236,
                        };
                        finished += load * cost;
                        blocks += 1;
                    }
                    overruns += usize::from(finished > wake + period);
                    busy = Some(job);
                }
            }
            out.line.take(&mut piece[..period * 48 / 1000], out.new);
        }
        // A stalled worker owns its packet across writes. No more than the last
        // few packets may still be in flight when the virtual clock stops.
        assert!(blocks >= 198 && received >= 197 * 480);
        assert_eq!(health.truncated_frames, 0);
        if load == 1 {
            assert_eq!(out.line.dry, 0);
        }
        if shared || period == 3000 {
            assert!(overruns > 0);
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
        state.recording.store(true, Relaxed);
        lock(&state.tape).samples = Vec::with_capacity(4800);
        let mut out = Out {
            shared: &state,
            input: "",
            line: Line::default(),
            monitor: None,
            new: 0,
        };
        let mut health = Health::default();
        let plain = voice_plan(0.0);
        let mut ai = plain.clone();
        ai.settings.clean = Some(0.004);
        let mut reference = Chain::new(&plain);
        let mut expected = vec![];
        let mut fx = Effects::new(&plain);
        let (send, jobs) = sync_channel(1);
        let (done, ready) = sync_channel(1);
        fx.worker = Some(Worker { send, ready });
        for i in 0..9 {
            if i == 1 || i == 5 {
                let plan = if i == 1 { &ai } else { &plain };
                reference.set(plan);
                fx.set(plan);
            }
            let input: [[f32; 1]; 480] = std::array::from_fn(|j| [((i * 480 + j) as f32 * 0.03).sin() * 0.25]);
            reference.process(&input, |x| expected.extend_from_slice(x.as_flattened()));
            fx.feed(&input, &mut health, &mut out).unwrap();
            if let Ok(mut job) = jobs.try_recv() {
                assert!((1..=6).contains(&i));
                job.process();
                done.send(job).unwrap();
                fx.feed(&[], &mut health, &mut out).unwrap();
            } else {
                assert!(i == 0 || i >= 6);
            }
        }
        assert_eq!(lock(&state.tape).samples, expected);
    }
}
