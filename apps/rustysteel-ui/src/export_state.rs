//! Who may export, and whether the user wants it to stop. These are two things: a stopped export keeps its place until its process is
//! gone.
use std::{
    io,
    sync::{Mutex, MutexGuard},
};

struct Held<I> {
    /// What keeps the process going
    input: Option<I>,
    stopped: bool,
}

/// Room for one export
pub struct Slot<I>(Mutex<Option<Held<I>>>);

impl<I> Default for Slot<I> {
    fn default() -> Self {
        Self(Mutex::new(None))
    }
}

impl<I> Slot<I> {
    fn held(&self) -> MutexGuard<'_, Option<Held<I>>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Takes the place, or nothing when somebody has it.
    pub fn reserve(&self) -> Option<Place<'_, I>> {
        let mut held = self.held();
        if held.is_some() {
            return None;
        }
        *held = Some(Held { input: None, stopped: false });
        Some(Place(self))
    }

    pub fn busy(&self) -> bool {
        self.held().is_some()
    }

    /// Closes the input of the export that has the place. The place stays taken.
    pub fn stop(&self) {
        let mut held = self.held();
        let input = held.as_mut().and_then(|h| {
            h.stopped = true;
            h.input.take()
        });
        drop(held);
        drop(input);
    }
}

/// The place of one export, free again when this is dropped. Nobody else can have it before, so it never frees another's.
#[must_use]
pub struct Place<'a, I>(&'a Slot<I>);

impl<I> Place<'_, I> {
    /// Hands over the input, so that `stop` can close it. It is closed at once when the stop came first.
    pub fn attach(&self, input: I) {
        let mut held = self.0.held();
        let late = match held.as_mut() {
            Some(h) if !h.stopped => h.input.replace(input),
            _ => Some(input),
        };
        drop(held);
        drop(late);
    }

    /// Closes the input, and tells whether the user had stopped the export.
    pub fn close(&self) -> bool {
        let mut held = self.0.held();
        let (input, stopped) = held.as_mut().map(|h| (h.input.take(), h.stopped)).unwrap_or_default();
        drop(held);
        drop(input);
        stopped
    }
}

impl<I> Drop for Place<'_, I> {
    fn drop(&mut self) {
        let held = self.0.held().take();
        drop(held);
    }
}

/// How an export ended, from the last thing it said. A finished file counts, also when the stop came a moment too late.
pub fn verdict<D>(said: Option<io::Result<D>>, stopped: bool) -> io::Result<D> {
    match said {
        Some(Ok(done)) => Ok(done),
        _ if stopped => Err(io::Error::other("stopped")),
        Some(Err(e)) => Err(e),
        None => Err(io::Error::other("the export ended all at once")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        panic::{catch_unwind, AssertUnwindSafe},
        sync::Arc,
    };

    #[test]
    fn a_stopped_export_keeps_its_place() {
        let slot = Slot::default();
        let input = Arc::new(());
        let place = slot.reserve().unwrap();
        place.attach(input.clone());
        assert_eq!(Arc::strong_count(&input), 2);
        slot.stop();
        assert_eq!(Arc::strong_count(&input), 1);
        assert!(slot.busy() && slot.reserve().is_none());
        assert!(place.close());
        assert!(slot.busy());
        drop(place);
        assert!(!slot.busy());
    }

    #[test]
    fn a_stop_before_the_input_counts() {
        let slot = Slot::default();
        let input = Arc::new(());
        let place = slot.reserve().unwrap();
        slot.stop();
        place.attach(input.clone());
        assert_eq!(Arc::strong_count(&input), 1);
        assert!(place.close());
    }

    #[test]
    fn a_stop_does_not_reach_the_next_export() {
        let slot = Slot::default();
        drop(slot.reserve());
        slot.stop();
        assert!(!slot.busy());
        let input = Arc::new(());
        let place = slot.reserve().unwrap();
        place.attach(input.clone());
        assert_eq!(Arc::strong_count(&input), 2);
        assert!(!place.close());
        assert_eq!(Arc::strong_count(&input), 1);
    }

    #[test]
    fn a_panic_frees_the_place() {
        let slot = Slot::default();
        let input = Arc::new(());
        let r = catch_unwind(AssertUnwindSafe(|| {
            let place = slot.reserve().unwrap();
            place.attach(input.clone());
            panic!("on purpose");
        }));
        assert!(r.is_err() && !slot.busy());
        assert_eq!(Arc::strong_count(&input), 1);
        assert!(slot.reserve().is_some());
    }

    #[test]
    fn a_finished_file_wins() {
        let failed = || Some(Err::<i32, _>(io::Error::other("bad")));
        assert_eq!(verdict(Some(Ok(1)), true).unwrap(), 1);
        assert_eq!(verdict(Some(Ok(1)), false).unwrap(), 1);
        assert_eq!(verdict(failed(), true).unwrap_err().to_string(), "stopped");
        assert_eq!(verdict(failed(), false).unwrap_err().to_string(), "bad");
        assert_eq!(verdict::<i32>(None, true).unwrap_err().to_string(), "stopped");
        assert!(verdict::<i32>(None, false).is_err());
    }
}
