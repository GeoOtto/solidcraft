//! A file of the shop's on the shared drive, read on a thread of its own so the window never waits
//! for the drive (Bill, 2026-12-23: a look at K: held the window over a second). The forms are
//! served the last read meanwhile.

use std::sync::{Arc, OnceLock};
use std::time::Duration;

use solidcraft_engine::Session;
use web_time::Instant;

/// How long a read serves before the file is looked at again.
pub(crate) const FRESH: Duration = Duration::from_secs(60);

/// What is kept of one file: the last read, and the read under way beside the window.
pub(crate) struct Kept<T> {
    /// The folder, when it was read, and what it gave.
    read: Option<(String, Instant, T)>,
    /// The folder being read, and where its answer comes in (`None`: the folder didn't answer).
    reading: Option<(String, Arc<OnceLock<Option<T>>>)>,
}

impl<T> Default for Kept<T> {
    fn default() -> Self {
        Self { read: None, reading: None }
    }
}

impl<T: Clone + Default + Send + Sync + 'static> Kept<T> {
    /// Each frame the file may be needed soon: starts a read beside the window when the last one
    /// is old or another folder's. One read at a time, however long the drive takes. `read`
    /// answers `None` when the folder doesn't answer; it is given an empty session.
    pub(crate) fn refresh(&mut self, folder: &str, read: impl FnOnce(&mut Session, &str) -> Option<T> + Send + 'static) {
        self.take_answer();
        let fresh = self.read.as_ref().is_some_and(|(f, at, _)| f == folder && at.elapsed() < FRESH);
        if folder.is_empty() || fresh || self.reading.is_some() || cfg!(target_arch = "wasm32") {
            return;
        }
        let slot = Arc::new(OnceLock::new());
        let (put, from) = (Arc::clone(&slot), folder.to_string());
        let started = std::thread::Builder::new().name("shop file".into()).spawn(move || {
            // A panic is a folder that didn't answer, rather than a read that never ends.
            let answer = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| read(&mut Session::default(), &from)));
            let _ = put.set(answer.unwrap_or(None));
        });
        if started.is_ok() {
            self.reading = Some((folder.to_string(), slot));
        }
    }

    /// What was last read from `folder`, `None` when nothing was yet.
    pub(crate) fn last(&mut self, folder: &str) -> Option<T> {
        self.take_answer();
        self.read.as_ref().filter(|(f, ..)| f == folder).map(|(.., v)| v.clone())
    }

    /// Keeps `value`, read by the caller. A read under way is dropped.
    pub(crate) fn put(&mut self, folder: &str, value: T) {
        *self = Self { read: Some((folder.to_string(), Instant::now(), value)), reading: None };
    }

    /// Takes in an answer that came. A folder that didn't answer leaves what was read before, so a
    /// drive that drops out for a moment never swaps the shop's numbers for the built-ins.
    fn take_answer(&mut self) {
        let Some(answer) = self.reading.as_ref().and_then(|(_, slot)| slot.get().cloned()) else { return };
        let Some((folder, _)) = self.reading.take() else { return };
        let before = self.read.take().filter(|(f, ..)| *f == folder).map(|(.., v)| v);
        self.read = Some((folder, Instant::now(), answer.or(before).unwrap_or_default()));
    }
}

#[cfg(test)]
impl<T> Kept<T> {
    /// Whether a read came in and none is under way.
    pub(crate) fn settled(&self) -> bool {
        self.read.is_some() && self.reading.is_none()
    }

    /// As if the last read were `by` older.
    pub(crate) fn age(&mut self, by: Duration) {
        if let Some((_, at, _)) = &mut self.read {
            *at = at.checked_sub(by).unwrap_or(*at);
        }
    }

    /// When the last read came in.
    pub(crate) fn read_at(&self) -> Option<Instant> {
        self.read.as_ref().map(|(_, at, _)| *at)
    }
}
