//! State of one manual, explicitly requested screen recording.
//!
//! This is pure bookkeeping: the app starts and stops a session, and the capture
//! child claims it, reports progress and finishes it. A session ends exactly once
//! and is never restarted without another call to [`ScreenRecord::start`].

use std::io;
use std::time::{Duration, Instant};

use rustysteel_common::ipc::{ScreenRecordingPhase, ScreenRecordingResult, ScreenRecordingStatus};

/// How long a session may wait for a capture child to claim it.
const CLAIM_TIMEOUT: Duration = Duration::from_secs(10);

const NOT_BEGUN: &str = "Screen recording was stopped before any recording had begun";
const LAUNCH_FAILED: &str = "Screen recording could not start because the recorder failed to launch";
const ENDED_BEFORE_START: &str = "The recorder ended before screen recording had begun";
const ENDED_BEFORE_SAVE: &str = "The recorder ended before the screen recording was saved";
const UNAVAILABLE: &str = "Screen recording is unavailable because no recorder became ready in time";

#[derive(Debug)]
struct Session {
    generation: u64,
    phase: ScreenRecordingPhase,
    /// The child that claimed this session.
    owner: Option<u32>,
    /// The child being replaced for this session, which must never claim it.
    retiring: Option<u32>,
    started: Instant,
    elapsed_seconds: u32,
}

impl Session {
    fn is_owned_by(&self, pid: u32, generation: u64) -> bool {
        self.owner == Some(pid) && self.generation == generation
    }
}

#[derive(Debug, Default)]
pub struct ScreenRecord {
    generation: u64,
    session: Option<Session>,
    last: Option<ScreenRecordingResult>,
}

impl ScreenRecord {
    pub fn active(&self) -> bool {
        self.session.is_some()
    }

    /// Begins a session. `retiring` is the pid of the child that was running
    /// before the switch to manual recording, if there was one.
    pub fn start(&mut self, retiring: Option<u32>) -> io::Result<()> {
        if self.active() {
            return Err(io::Error::new(io::ErrorKind::AlreadyExists, "a screen recording is already in progress"));
        }
        let generation = self
            .generation
            .checked_add(1)
            .ok_or_else(|| io::Error::other("screen recording generations are exhausted"))?;
        self.generation = generation;
        self.last = None;
        self.session = Some(Session {
            generation,
            phase: ScreenRecordingPhase::Starting,
            owner: None,
            // Pid 0 stands for a failed launch, so it can never be retiring.
            retiring: retiring.filter(|pid| *pid != 0),
            started: Instant::now(),
            elapsed_seconds: 0,
        });
        Ok(())
    }

    /// Requests a stop and returns whether anything changed. A claimed session
    /// stays active until its owner reports a result or ends.
    pub fn stop(&mut self) -> bool {
        let Some(session) = self.session.as_mut() else {
            return false;
        };
        if session.owner.is_none() {
            self.fail(NOT_BEGUN);
            return true;
        }
        if session.phase == ScreenRecordingPhase::Saving {
            return false;
        }
        session.phase = ScreenRecordingPhase::Saving;
        true
    }

    pub fn status(&self) -> Option<ScreenRecordingStatus> {
        self.session.as_ref().map(|session| ScreenRecordingStatus {
            generation: session.generation,
            phase: session.phase,
            elapsed_seconds: session.elapsed_seconds,
        })
    }

    pub fn last(&self) -> Option<ScreenRecordingResult> {
        self.last.clone()
    }

    /// Returns the `(generation, active)` command `pid` should apply, or `None`
    /// if it has nothing new to do. A ready child claims an unowned session here;
    /// the caller must already have verified that `pid` is the current child.
    pub fn command(&mut self, pid: u32, ready: bool, known: Option<(u64, bool)>) -> Option<(u64, bool)> {
        let session = self.session.as_mut()?;
        match session.owner {
            Some(owner) if owner != pid => return None,
            Some(_) => {}
            None => {
                if !ready || pid == 0 || session.retiring == Some(pid) {
                    return None;
                }
                session.owner = Some(pid);
                session.retiring = None;
            }
        }
        let active = session.phase != ScreenRecordingPhase::Saving;
        // A stop must reach the owner even if it is no longer ready.
        if active && !ready {
            return None;
        }
        let wanted = (session.generation, active);
        (known != Some(wanted)).then_some(wanted)
    }

    /// Whether a start report from `pid` is current. The phase only changes once
    /// progress arrives.
    pub fn started(&self, pid: u32, generation: u64) -> bool {
        self.session
            .as_ref()
            .is_some_and(|session| session.is_owned_by(pid, generation) && session.phase == ScreenRecordingPhase::Starting)
    }

    pub fn progress(&mut self, pid: u32, generation: u64, seconds: u32) -> bool {
        let Some(session) = self.session.as_mut() else {
            return false;
        };
        if !session.is_owned_by(pid, generation) {
            return false;
        }
        // Progress sent before the owner saw a stop must not undo Saving.
        if session.phase == ScreenRecordingPhase::Starting {
            session.phase = ScreenRecordingPhase::Recording;
        }
        session.elapsed_seconds = session.elapsed_seconds.max(seconds);
        true
    }

    pub fn finish(&mut self, pid: u32, generation: u64, result: ScreenRecordingResult) -> bool {
        let owned = self.session.as_ref().is_some_and(|session| session.is_owned_by(pid, generation));
        if owned {
            self.session = None;
            self.last = Some(result);
        }
        owned
    }

    /// Records that a child ended and returns whether that ended the session.
    /// Pid 0 means that a child could not be launched at all.
    pub fn child_ended(&mut self, pid: u32) -> bool {
        let Some(session) = self.session.as_mut() else {
            return false;
        };
        if session.retiring == Some(pid) {
            session.retiring = None;
            return false;
        }
        let message = match session.owner {
            Some(owner) if owner != pid => return false,
            Some(_) if session.phase == ScreenRecordingPhase::Starting => ENDED_BEFORE_START,
            Some(_) => ENDED_BEFORE_SAVE,
            None if pid == 0 => LAUNCH_FAILED,
            None if session.retiring.is_none() => ENDED_BEFORE_START,
            None => return false,
        };
        self.fail(message);
        true
    }

    /// Fails a session that no child has claimed in time. It is not retried.
    pub fn expire(&mut self, now: Instant) -> bool {
        let expired = self.session.as_ref().is_some_and(|session| {
            session.phase == ScreenRecordingPhase::Starting
                && session.owner.is_none()
                && now.saturating_duration_since(session.started) >= CLAIM_TIMEOUT
        });
        if expired {
            self.fail(UNAVAILABLE);
        }
        expired
    }

    fn fail(&mut self, message: &str) {
        self.session = None;
        self.last = Some(ScreenRecordingResult {
            result: Err(message.to_owned()),
            interrupted: None,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OLD: u32 = 10;
    const CHILD: u32 = 20;
    const OTHER: u32 = 30;

    fn saved(path: &str) -> ScreenRecordingResult {
        ScreenRecordingResult {
            result: Ok(path.to_owned()),
            interrupted: None,
        }
    }

    /// A session claimed by `CHILD`, with its generation.
    fn claimed() -> (ScreenRecord, u64) {
        let mut record = ScreenRecord::default();
        record.start(None).unwrap();
        let (generation, active) = record.command(CHILD, true, None).unwrap();
        assert!(active);
        (record, generation)
    }

    fn phase(record: &ScreenRecord) -> ScreenRecordingPhase {
        record.status().unwrap().phase
    }

    fn assert_failed(record: &ScreenRecord, message: &str) {
        assert!(!record.active());
        assert_eq!(record.status(), None);
        assert_eq!(record.last().unwrap().result, Err(message.to_owned()));
    }

    #[test]
    fn idle_state_ignores_everything() {
        let mut record = ScreenRecord::default();
        assert!(!record.active());
        assert!(!record.stop());
        assert_eq!(record.status(), None);
        assert_eq!(record.last(), None);
        assert_eq!(record.command(CHILD, true, None), None);
        assert!(!record.started(CHILD, 0));
        assert!(!record.progress(CHILD, 0, 1));
        assert!(!record.finish(CHILD, 0, saved("a.mp4")));
        assert!(!record.child_ended(CHILD));
        assert!(!record.child_ended(0));
        assert!(!record.expire(Instant::now()));
        assert_eq!(record.last(), None);
    }

    #[test]
    fn start_rejects_an_active_session() {
        let (mut record, generation) = claimed();
        let error = record.start(None).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(record.status().unwrap().generation, generation);
    }

    #[test]
    fn records_and_completes() {
        let (mut record, generation) = claimed();
        assert_ne!(generation, 0);
        assert!(record.started(CHILD, generation));
        assert_eq!(phase(&record), ScreenRecordingPhase::Starting);

        assert!(record.progress(CHILD, generation, 3));
        assert_eq!(phase(&record), ScreenRecordingPhase::Recording);
        assert!(!record.started(CHILD, generation));

        assert!(record.stop());
        assert!(!record.stop());
        assert!(record.active());
        assert_eq!(record.command(CHILD, true, Some((generation, true))), Some((generation, false)));

        assert!(record.finish(CHILD, generation, saved("a.mp4")));
        assert!(!record.active());
        assert_eq!(record.last(), Some(saved("a.mp4")));
        assert!(!record.finish(CHILD, generation, saved("b.mp4")));
        assert_eq!(record.last(), Some(saved("a.mp4")));
    }

    #[test]
    fn command_is_only_sent_when_it_differs() {
        let (mut record, generation) = claimed();
        assert_eq!(record.command(CHILD, true, Some((generation, true))), None);
        assert_eq!(record.command(CHILD, true, None), Some((generation, true)));
        assert!(record.stop());
        assert_eq!(record.command(CHILD, true, Some((generation, false))), None);
    }

    #[test]
    fn only_a_ready_child_claims_but_a_stop_always_reaches_the_owner() {
        let mut record = ScreenRecord::default();
        record.start(None).unwrap();
        assert_eq!(record.command(CHILD, false, None), None);
        assert_eq!(record.command(0, true, None), None);
        let (generation, _) = record.command(CHILD, true, None).unwrap();
        assert_eq!(record.command(OTHER, true, None), None);

        assert_eq!(record.command(CHILD, false, None), None);
        assert!(record.stop());
        assert_eq!(record.command(CHILD, false, Some((generation, true))), Some((generation, false)));
        assert_eq!(record.command(OTHER, true, None), None);
    }

    #[test]
    fn stop_before_claim_ends_without_recording() {
        let mut record = ScreenRecord::default();
        record.start(Some(OLD)).unwrap();
        assert!(record.stop());
        assert_failed(&record, NOT_BEGUN);
        assert!(!record.stop());
        assert_eq!(record.command(CHILD, true, None), None);
        assert!(!record.child_ended(OLD));
        assert_failed(&record, NOT_BEGUN);
    }

    #[test]
    fn stale_generation_is_ignored() {
        let (mut record, first) = claimed();
        assert!(record.finish(CHILD, first, saved("a.mp4")));

        record.start(None).unwrap();
        assert_eq!(record.last(), None);
        let (second, _) = record.command(CHILD, true, Some((first, true))).unwrap();
        assert!(second > first);

        assert!(!record.started(CHILD, first));
        assert!(!record.progress(CHILD, first, 9));
        assert!(!record.finish(CHILD, first, saved("stale.mp4")));
        assert!(record.started(CHILD, second));
        assert_eq!(record.status().unwrap().elapsed_seconds, 0);
        assert_eq!(record.last(), None);
    }

    #[test]
    fn stale_pid_is_ignored() {
        let (mut record, generation) = claimed();
        assert!(!record.started(OTHER, generation));
        assert!(!record.progress(OTHER, generation, 9));
        assert!(!record.finish(OTHER, generation, saved("stale.mp4")));
        assert!(!record.child_ended(OTHER));
        assert!(!record.child_ended(0));
        assert!(record.started(CHILD, generation));
        assert_eq!(record.last(), None);
    }

    #[test]
    fn retiring_child_hands_over_to_its_replacement() {
        let mut record = ScreenRecord::default();
        record.start(Some(OLD)).unwrap();
        assert_eq!(record.command(OLD, true, None), None);
        assert!(!record.child_ended(OLD));
        assert_eq!(phase(&record), ScreenRecordingPhase::Starting);
        assert_eq!(record.last(), None);

        let (generation, active) = record.command(CHILD, true, None).unwrap();
        assert!(active);
        assert!(!record.child_ended(OLD));
        assert!(record.started(CHILD, generation));
    }

    #[test]
    fn late_end_of_the_retiring_child_keeps_a_claimed_session() {
        let mut record = ScreenRecord::default();
        record.start(Some(OLD)).unwrap();
        let (generation, _) = record.command(CHILD, true, None).unwrap();
        assert!(!record.child_ended(OLD));
        assert!(record.started(CHILD, generation));
    }

    #[test]
    fn replacement_ending_before_claim_fails_the_session() {
        let mut record = ScreenRecord::default();
        record.start(Some(OLD)).unwrap();
        assert!(!record.child_ended(OTHER));
        assert!(!record.child_ended(OLD));
        assert!(record.child_ended(CHILD));
        assert_failed(&record, ENDED_BEFORE_START);
    }

    #[test]
    fn launch_failure_fails_a_pending_session() {
        for retiring in [None, Some(0), Some(OLD)] {
            let mut record = ScreenRecord::default();
            record.start(retiring).unwrap();
            assert!(record.child_ended(0));
            assert_failed(&record, LAUNCH_FAILED);
        }
    }

    #[test]
    fn owner_ending_fails_without_an_implicit_restart() {
        let (mut record, generation) = claimed();
        assert!(record.progress(CHILD, generation, 5));
        assert!(record.child_ended(CHILD));
        assert_failed(&record, ENDED_BEFORE_SAVE);

        assert_eq!(record.command(OTHER, true, None), None);
        assert!(!record.child_ended(CHILD));
        assert_failed(&record, ENDED_BEFORE_SAVE);
    }

    #[test]
    fn owner_ending_before_progress_or_while_saving_is_reported() {
        let (mut record, _) = claimed();
        assert!(record.child_ended(CHILD));
        assert_failed(&record, ENDED_BEFORE_START);

        let (mut record, _) = claimed();
        assert!(record.stop());
        assert!(record.child_ended(CHILD));
        assert_failed(&record, ENDED_BEFORE_SAVE);
    }

    #[test]
    fn progress_is_monotonic_and_does_not_undo_a_stop() {
        let (mut record, generation) = claimed();
        assert!(record.progress(CHILD, generation, 7));
        assert!(record.progress(CHILD, generation, 4));
        assert_eq!(record.status().unwrap().elapsed_seconds, 7);

        assert!(record.stop());
        assert!(record.progress(CHILD, generation, 8));
        let status = record.status().unwrap();
        assert_eq!(status.phase, ScreenRecordingPhase::Saving);
        assert_eq!(status.elapsed_seconds, 8);
    }

    #[test]
    fn unclaimed_session_expires_once_and_is_not_retried() {
        let mut record = ScreenRecord::default();
        record.start(None).unwrap();
        let started = record.session.as_ref().unwrap().started;
        assert!(!record.expire(started + CLAIM_TIMEOUT - Duration::from_millis(1)));
        assert!(record.active());
        assert!(record.expire(started + CLAIM_TIMEOUT));
        assert_failed(&record, UNAVAILABLE);
        assert!(!record.expire(started + CLAIM_TIMEOUT * 2));
        assert_eq!(record.command(CHILD, true, None), None);
    }

    #[test]
    fn claimed_session_does_not_expire() {
        let (mut record, generation) = claimed();
        let late = Instant::now() + CLAIM_TIMEOUT * 2;
        assert!(!record.expire(late));
        assert!(record.progress(CHILD, generation, 1));
        assert!(!record.expire(late));
        assert!(record.stop());
        assert!(!record.expire(late));
        assert!(record.active());
    }
}
