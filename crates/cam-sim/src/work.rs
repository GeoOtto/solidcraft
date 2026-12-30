//! How much work a check does for its answers, counted and never timed, so that a check that gives
//! up does it at the same place on any computer, however many cores it has.
//!
//! A cell searched counts one. A solid that needs far more for an answer than for the rest says so
//! ([`add`]).

use std::cell::Cell;

thread_local! {
    static DONE: Cell<u64> = const { Cell::new(0) };
}

/// Counts `cells` cells' worth of work for the check asking on this thread: a solid calls this on
/// the thread it was asked on, not on ones it spreads the work over.
pub fn add(cells: u64) {
    DONE.set(DONE.get().wrapping_add(cells));
}

/// What has been counted on this thread.
pub(crate) fn done() -> u64 {
    DONE.get()
}
