//! The order the toolpaths of one Generate are made in, side by side: each starts as soon as the
//! ones it reads are made. They used to go in waves, each waiting for the whole one before it, so
//! a Drill of the second setup waited for a long 3D toolpath it doesn't read (George, 2026-12-24:
//! "waiting to generate ... where there is nothing to wait for").

use std::sync::{Condvar, Mutex, PoisonError};

use solidcraft_doc::manufacture::Manufacture;

use super::manufacture_toolpath::reads_toolpath;
use crate::Session;

/// What each of the operations asked for reads, and who goes ahead. Indexes into them throughout.
pub(super) struct Order {
    /// The others each one reads, directly.
    reads: Vec<Vec<usize>>,
    /// Who starts first of those that can: the operation asked for first with all it reads, then
    /// the others as they were asked for.
    line: Vec<usize>,
    /// How many at the front of `line` are made before any of the others starts, on every core
    /// (George, 2026-12-23: the toolpath he wanted waited with nothing to put it in front).
    ahead: usize,
}

/// How far a Generate has got.
#[derive(Clone, Debug)]
pub(super) struct Standing {
    pub(super) started: Vec<bool>,
    pub(super) done: Vec<bool>,
}

impl Standing {
    pub(super) fn new(count: usize) -> Self {
        Self { started: vec![false; count], done: vec![false; count] }
    }
}

impl Order {
    /// The order for `ops`; `first`, when it is one of them, goes before the others.
    pub(super) fn of(mfg: &Manufacture, ops: &[String], first: Option<&str>) -> Self {
        let place: Vec<Option<(usize, usize)>> = ops.iter().map(|o| mfg.find_operation(o)).collect();
        let reads: Vec<Vec<usize>> = place
            .iter()
            .map(|at| {
                let Some(at) = *at else { return Vec::new() };
                (0..ops.len()).filter(|&j| place.get(j).copied().flatten().is_some_and(|p| reads_toolpath(mfg, at, p))).collect()
            })
            .collect();
        let mut wanted = vec![false; ops.len()];
        let mut look: Vec<usize> = first.and_then(|f| ops.iter().position(|o| o == f)).into_iter().collect();
        while let Some(i) = look.pop() {
            let Some(seen) = wanted.get_mut(i) else { continue };
            if !std::mem::replace(seen, true) {
                look.extend(reads.get(i).into_iter().flatten().copied());
            }
        }
        let is = |i: &usize| wanted.get(*i).copied().unwrap_or(false);
        let mut line: Vec<usize> = (0..ops.len()).filter(is).collect();
        let ahead = line.len();
        line.extend((0..ops.len()).filter(|i| !is(i)));
        Self { reads, line, ahead }
    }

    /// Those that can start now, who goes ahead first.
    pub(super) fn ready(&self, now: &Standing) -> Vec<usize> {
        let done = |i: &usize| now.done.get(*i).copied().unwrap_or(true);
        let started = |i: &usize| now.started.get(*i).copied().unwrap_or(true);
        let front = self.line.get(..self.ahead).unwrap_or_default();
        let line = if front.iter().all(done) { &self.line[..] } else { front };
        line.iter().copied().filter(|i| !started(i) && self.reads.get(*i).is_none_or(|r| r.iter().all(done))).collect()
    }

    /// Runs `make(i, cores)` for every operation, several at a time on `cores` cores, each once
    /// those it reads are done. One whose `make` panics is left out and counts as done, so nothing
    /// waits for it for ever.
    pub(super) fn run(&self, cores: usize, make: &(dyn Fn(usize, usize) + Sync)) {
        struct Going {
            now: Standing,
            /// Cores the running ones may use.
            used: usize,
        }
        /// One operation's turn: over when dropped, also by a panic.
        struct Turn<'a> {
            going: &'a Mutex<Going>,
            changed: &'a Condvar,
            i: usize,
            share: usize,
        }
        impl Drop for Turn<'_> {
            fn drop(&mut self) {
                let mut g = self.going.lock().unwrap_or_else(PoisonError::into_inner);
                if let Some(d) = g.now.done.get_mut(self.i) {
                    *d = true;
                }
                g.used = g.used.saturating_sub(self.share);
                self.changed.notify_all();
            }
        }
        let cores = cores.max(1);
        let going = Mutex::new(Going { now: Standing::new(self.line.len()), used: 0 });
        let changed = Condvar::new();
        let lane = |_: &usize| {
            loop {
                let mut g = going.lock().unwrap_or_else(PoisonError::into_inner);
                let (i, share) = loop {
                    if g.now.started.iter().all(|s| *s) {
                        return;
                    }
                    // Each has its share of the cores, never every core again beside another: that
                    // ran cores times as many threads as cores and starved the view (George,
                    // 2026-12-09).
                    let free = cores.saturating_sub(g.used);
                    let ready = self.ready(&g.now);
                    if let Some(&i) = ready.first()
                        && free > 0
                    {
                        break (i, (free / ready.len()).max(1));
                    }
                    if g.used == 0 {
                        // Nothing runs and nothing can start: they read one another in a ring.
                        return;
                    }
                    g = changed.wait(g).unwrap_or_else(PoisonError::into_inner);
                };
                if let Some(s) = g.now.started.get_mut(i) {
                    *s = true;
                }
                g.used += share;
                drop(g);
                let _turn = Turn { going: &going, changed: &changed, i, share };
                make(i, share);
            }
        };
        // A lane a panic ends takes one operation with it: the others go on, here again if it was
        // the last lane.
        let lanes: Vec<usize> = (0..cores.min(self.line.len())).collect();
        for _ in 0..=self.line.len() {
            if going.lock().unwrap_or_else(PoisonError::into_inner).now.started.iter().all(|s| *s) {
                break;
            }
            solidcraft_kernel::map_on_threads(&lanes, lanes.len().max(1), lane);
        }
    }
}

/// The first operation `op` waits for among `left`, those of its Generate not made yet: the one
/// whose toolpath it reads. `None` when it reads none of them: it only waits for its turn.
pub fn waits_for(s: &Session, op: &str, left: &[String]) -> Option<String> {
    let mfg = &s.doc.manufacture;
    let at = mfg.find_operation(op)?;
    left.iter().find(|o| mfg.find_operation(o).is_some_and(|p| reads_toolpath(mfg, at, p))).cloned()
}
