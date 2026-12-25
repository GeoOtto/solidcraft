//! Work the Manufacture window started on a worker thread (Generate, Simulate, Post, the
//! background check), followed to its real end. A Stop frees the window at once, but the worker
//! may be in a step that doesn't hear it for a while: until it ends the panel says so ([`still`]),
//! and the app's log has when Stop was pressed, when the work ended and what started by itself
//! (George's own run of 2026-12-23 couldn't be read: nothing said when he pressed Stop).

#![cfg_attr(target_arch = "wasm32", allow(dead_code))]

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use web_time::Instant;

/// The work let go of while its worker was still at it.
static LET_GO: Mutex<Vec<Arc<Work>>> = Mutex::new(Vec::new());

/// How long let-go work goes on before the panel says so, s: most ends well within it.
const SAY_AFTER_S: f64 = 1.0;

/// One piece of work, shared by the window and its worker.
#[derive(Debug)]
pub(crate) struct Work {
    /// What it is, for the log: "Generate", with the toolpaths' names.
    what: String,
    began: Instant,
    state: Mutex<State>,
    /// It hasn't begun: it waits for work stopped before it to end.
    held: AtomicBool,
}

#[derive(Debug, Default)]
struct State {
    /// When it was first asked to stop.
    asked: Option<Instant>,
    /// A worker has it ([`Ends`]), and hasn't ended.
    at_work: bool,
    ended: bool,
}

impl Work {
    pub(crate) fn new(what: String) -> Arc<Work> {
        Arc::new(Work { what, began: Instant::now(), state: Mutex::default(), held: AtomicBool::default() })
    }

    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Asked to stop: `by` a person's Stop, or for the reason given. Only the first counts.
    pub(crate) fn asked(&self, by: &str) {
        let mut state = self.state();
        if state.asked.is_none() && !state.ended {
            state.asked = Some(Instant::now());
            log::info!("{by}: {}, {:.1} s in", self.what, self.began.elapsed().as_secs_f64());
        }
    }

    /// Seconds since it was first asked to stop.
    pub(crate) fn since_asked(&self) -> Option<f64> {
        self.state().asked.map(|t| t.elapsed().as_secs_f64())
    }

    /// Says whether it waits for work stopped before it to end.
    pub(crate) fn hold(&self, held: bool) {
        if self.held.swap(held, Ordering::Relaxed) != held {
            log::info!("{} {}", if held { "waiting for stopped work to end:" } else { "done waiting for stopped work:" }, self.what);
        }
    }

    pub(crate) fn held(&self) -> bool {
        self.held.load(Ordering::Relaxed)
    }

    /// The window is done with it. Still at work, it is followed until it ends. Whether it was.
    pub(crate) fn let_go(self: &Arc<Self>) -> bool {
        // Its state is held over the list's change, so its end can't fall between the two.
        let state = self.state();
        if !state.at_work {
            return false;
        }
        let mut list = LET_GO.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if !list.iter().any(|w| Arc::ptr_eq(w, self)) {
            let since = state.asked.map_or(0.0, |t| t.elapsed().as_secs_f64());
            log::info!("let go, still working {since:.1} s after it was stopped: {}", self.what);
            list.push(self.clone());
        }
        true
    }

    fn ended(self: &Arc<Self>) {
        let mut state = self.state();
        (state.at_work, state.ended) = (false, true);
        match state.asked {
            Some(t) => log::info!("ended {:.1} s after it was stopped: {}", t.elapsed().as_secs_f64(), self.what),
            None => log::info!("ended after {:.1} s: {}", self.began.elapsed().as_secs_f64(), self.what),
        }
        LET_GO.lock().unwrap_or_else(std::sync::PoisonError::into_inner).retain(|w| !Arc::ptr_eq(w, self));
    }
}

/// Held by the worker: the work has ended when it is dropped, a panic included.
pub(crate) struct Ends(Arc<Work>);

impl Ends {
    pub(crate) fn of(work: &Arc<Work>) -> Ends {
        work.state().at_work = true;
        Ends(work.clone())
    }
}

impl Drop for Ends {
    fn drop(&mut self) {
        self.0.ended();
    }
}

/// How long, s, the oldest work let go of has gone on since its stop, once that is worth saying.
pub(crate) fn still() -> Option<f64> {
    let list = LET_GO.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone();
    list.iter().filter_map(|w| w.since_asked()).filter(|s| *s >= SAY_AFTER_S).max_by(f64::total_cmp)
}

/// Whether any work let go of is still going on.
pub(crate) fn any() -> bool {
    !LET_GO.lock().unwrap_or_else(std::sync::PoisonError::into_inner).is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn work_let_go_of_is_followed_until_its_worker_ends() {
        let work = Work::new("a test's work".into());
        let mine = |w: &Arc<Work>| LET_GO.lock().unwrap().iter().any(|o| Arc::ptr_eq(o, w));
        assert!(!work.let_go(), "no worker has it");
        let worker = Ends::of(&work);
        assert!(work.since_asked().is_none());
        work.asked("Stop pressed");
        assert!(work.let_go() && work.let_go() && mine(&work) && any());
        assert_eq!(LET_GO.lock().unwrap().iter().filter(|o| Arc::ptr_eq(o, &work)).count(), 1, "once");
        drop(worker);
        assert!(!mine(&work), "ended: nothing more to say");
        assert!(!work.let_go() && !mine(&work), "let go after its end: nothing to follow");
    }
}
