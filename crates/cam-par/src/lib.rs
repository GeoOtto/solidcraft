//! SolidCraft CAM: independent pieces of a long calculation spread over the machine's cores.
//!
//! Every function here gives **the answer one core gives**: results come back in item order, an
//! error is the error of the lowest failing item (every item before it has run), and a panic in
//! an item is raised again on the calling thread. Which thread ran which item is never visible,
//! so a toolpath, a simulation or a check that uses these is the same on any machine.
//!
//! Plain scoped threads, no worker pool and no dependency: the pieces the CAM crates hand over are
//! large (a pass over the part, a cutting level, a strip of the stock), so starting a thread per
//! core per call costs nothing next to them. Don't use it for a loop whose whole run is under a
//! millisecond.
//!
//! - The browser build (`wasm32`) has no threads: everything runs on the calling thread.
//! - A piece that itself calls in here runs its own pieces on its thread (no threads squared).
//! - One core is left for the window (George, 2026-12-09: the view crawled while toolpaths were
//!   made on every core): the work takes all the others, and a one- or two-core machine all.
//! - `SOLIDCRAFT_CAM_THREADS=n` limits the cores used (read once); [`with_threads`] limits them
//!   for one call, which is how tests compare one core with several.
//! - Stopping is the caller's: a piece checks its stop flag and returns the error, and
//!   [`try_map`] then hands out nothing past the failing item.
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]
#![forbid(unsafe_code)]

use std::cell::{Cell, RefCell};
use std::convert::Infallible;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

/// The stack of a worker thread: a native main thread's, since the searches the workers run were
/// written for it.
#[cfg(not(target_arch = "wasm32"))]
const STACK: usize = 8 << 20;

thread_local! {
    /// This thread's limit on threads: set by [`with_threads`], and to one inside a worker.
    static LIMIT: Cell<Option<usize>> = const { Cell::new(None) };
    /// The jobs this thread's own shares the cores with ([`Crew`]), where no limit is set.
    static CREW: RefCell<Option<Arc<Crew>>> = const { RefCell::new(None) };
}

/// Jobs that run side by side and share the cores their caller had evenly: as jobs end, the ones still at
/// work get theirs. One of them often takes far longer than the rest together.
pub struct Crew {
    cores: usize,
    lanes: usize,
    left: AtomicUsize,
}

impl Crew {
    /// For `jobs` jobs, up to `lanes` of them at the same time.
    #[must_use]
    pub fn new(jobs: usize, lanes: usize) -> Arc<Crew> {
        Arc::new(Crew { cores: threads(), lanes: lanes.max(1), left: AtomicUsize::new(jobs) })
    }

    /// The cores one job has now.
    fn share(&self) -> usize {
        (self.cores / self.left.load(Ordering::Relaxed).clamp(1, self.lanes)).max(1)
    }

    /// Runs one of the jobs: the calls it makes on this thread take its share of the cores as it is
    /// when each begins.
    pub fn run<R>(self: &Arc<Self>, job: impl FnOnce() -> R) -> R {
        struct Done<'a>(&'a Crew, Option<Arc<Crew>>, Option<usize>);
        impl Drop for Done<'_> {
            fn drop(&mut self) {
                let _ = self.0.left.try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_sub(1));
                CREW.with(|c| c.replace(self.1.take()));
                LIMIT.with(|l| l.set(self.2));
            }
        }
        let _done = Done(self, CREW.with(|c| c.replace(Some(Arc::clone(self)))), LIMIT.with(|l| l.replace(None)));
        job()
    }
}

/// How many threads a call made now, on this thread, would use at most.
#[must_use]
pub fn threads() -> usize {
    let shared = || CREW.with(|c| c.borrow().as_ref().map_or_else(machine, |crew| crew.share()));
    LIMIT.with(Cell::get).map_or_else(shared, |n| n.max(1)).min(at_most())
}

/// The most threads any call in this process may use now ([`hold_to`]).
static AT_MOST: AtomicUsize = AtomicUsize::new(usize::MAX);

fn at_most() -> usize {
    AT_MOST.load(Ordering::Relaxed).max(1)
}

/// Holds every call in this process, those already running too, to `n` threads (at least one)
/// until told otherwise; `usize::MAX` lets them go. For a computer nearly out of memory: each
/// piece in hand holds its own, so fewer at once hold less, and the answer is the same. A call
/// already running lets a thread go once its piece is done; one of [`map_chunks_mut`] goes on as it
/// started.
pub fn hold_to(n: usize) {
    AT_MOST.store(n, Ordering::Relaxed);
}

/// Whether one of the `running` threads of a call should end now, taking no more pieces
/// ([`hold_to`]); it is counted out when so. The last one never is.
fn lets_go(running: &AtomicUsize) -> bool {
    running.try_update(Ordering::Relaxed, Ordering::Relaxed, |r| (r > at_most()).then(|| r - 1)).is_ok()
}

#[cfg(not(target_arch = "wasm32"))]
fn machine() -> usize {
    static N: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *N.get_or_init(|| {
        let cores = std::thread::available_parallelism().map_or(1, usize::from);
        match std::env::var("SOLIDCRAFT_CAM_THREADS").ok().and_then(|v| v.trim().parse::<usize>().ok()) {
            Some(n) if n >= 1 => n.min(cores),
            _ => for_work(cores),
        }
    })
}

/// The cores CAM work takes on a machine with `cores`: all but one, which the window keeps for
/// drawing the view; all of them when there are only one or two.
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
fn for_work(cores: usize) -> usize {
    if cores > 2 { cores - 1 } else { cores.max(1) }
}

#[cfg(target_arch = "wasm32")]
fn machine() -> usize {
    1
}

/// Runs `f` with at most `n` threads for the calls it makes on this thread (`1`: everything on
/// this thread). The limit before is put back afterwards, also when `f` panics.
pub fn with_threads<R>(n: usize, f: impl FnOnce() -> R) -> R {
    struct Back(Option<usize>);
    impl Drop for Back {
        fn drop(&mut self) {
            LIMIT.with(|l| l.set(self.0));
        }
    }
    let _back = Back(LIMIT.with(|l| l.replace(Some(n.max(1)))));
    f()
}

/// `f(0), f(1), .. f(n - 1)`, in that order, worked out on several cores.
pub fn map<R: Send>(n: usize, f: impl Fn(usize) -> R + Sync) -> Vec<R> {
    match try_map(n, |i| Ok::<R, Infallible>(f(i))) {
        Ok(v) => v,
        Err(e) => match e {},
    }
}

/// As [`map`] for an `f` that can fail: the error of the lowest failing index, exactly as a loop
/// that stops at the first error. Indexes below it have all run; indexes above it may or may not
/// have (they are not started once the failure is known), so `f` must not be relied on for side
/// effects.
///
/// # Errors
/// The lowest failing index's error.
pub fn try_map<R: Send, E: Send>(n: usize, f: impl Fn(usize) -> Result<R, E> + Sync) -> Result<Vec<R>, E> {
    try_map_watched(n, f, &mut |_| {})
}

/// [`try_map`], telling `watch` on the calling thread how many items have been started so far,
/// now and then (once per item the calling thread itself takes, and it always takes at least
/// one, claimed before the other threads start): for a progress bar,
/// which need not be shareable between threads. What `watch` is told depends on timing; the
/// result does not.
///
/// # Errors
/// The lowest failing index's error.
pub fn try_map_watched<R: Send, E: Send>(n: usize, f: impl Fn(usize) -> Result<R, E> + Sync, watch: &mut dyn FnMut(usize)) -> Result<Vec<R>, E> {
    let threads = threads().min(n);
    if threads <= 1 {
        let mut out = Vec::with_capacity(n);
        for i in 0..n {
            watch(i);
            out.push(f(i)?);
        }
        return Ok(out);
    }
    let next = AtomicUsize::new(0);
    let failed = AtomicUsize::new(usize::MAX);
    let take = || {
        let i = next.fetch_add(1, Ordering::Relaxed);
        // Indexes are handed out rising, so everything from here on is past the failure too.
        (i < n && i <= failed.load(Ordering::Relaxed)).then_some(i)
    };
    let one = |i: usize, done: &mut Vec<(usize, Result<R, E>)>| {
        let r = f(i);
        if r.is_err() {
            failed.fetch_min(i, Ordering::Relaxed);
        }
        done.push((i, r));
    };
    let running = AtomicUsize::new(threads);
    let work = || {
        let mut done = Vec::new();
        while !lets_go(&running)
            && let Some(i) = take()
        {
            one(i, &mut done);
        }
        done
    };
    // The calling thread claims its first item before any worker is started: with quick items
    // the workers could otherwise take every index, and the watcher would hear nothing.
    let first = take();
    let mine = || {
        let mut done = Vec::new();
        if let Some(i) = first {
            watch(i);
            one(i, &mut done);
        }
        while let Some(i) = take() {
            watch(i);
            one(i, &mut done);
        }
        done
    };
    let mut slots: Vec<Option<Result<R, E>>> = (0..n).map(|_| None).collect();
    for (i, r) in spread(threads, &work, mine).into_iter().flatten() {
        if let Some(s) = slots.get_mut(i) {
            *s = Some(r);
        }
    }
    let mut out = Vec::with_capacity(n);
    for (i, s) in slots.into_iter().enumerate() {
        // A slot is empty only past a failure, which returns before reaching it; were one empty
        // anyway, it is worked out here rather than lost.
        out.push(s.unwrap_or_else(|| f(i))?);
    }
    Ok(out)
}

/// As [`try_map`], with the calling thread keeping watch instead of taking items: it calls
/// `poll` about every [`POLL_EVERY`] until every item is done (on one thread, and in the browser,
/// before each item instead). For a stop that a caller can only ask on its own thread and that the
/// items read through a shared flag `poll` sets: they hear it within a poll, however long one
/// item runs. The result is [`try_map`]'s.
///
/// # Errors
/// The lowest failing index's error.
pub fn try_map_polled<R: Send, E: Send>(n: usize, f: impl Fn(usize) -> Result<R, E> + Sync, poll: &mut dyn FnMut()) -> Result<Vec<R>, E> {
    let threads = threads().min(n);
    if threads <= 1 {
        let mut out = Vec::with_capacity(n);
        for i in 0..n {
            poll();
            out.push(f(i)?);
        }
        return Ok(out);
    }
    let next = AtomicUsize::new(0);
    let failed = AtomicUsize::new(usize::MAX);
    let running = AtomicUsize::new(threads);
    let work = || {
        let mut done = Vec::new();
        while !lets_go(&running) {
            let i = next.fetch_add(1, Ordering::Relaxed);
            if i >= n || i > failed.load(Ordering::Relaxed) {
                break;
            }
            let r = f(i);
            if r.is_err() {
                failed.fetch_min(i, Ordering::Relaxed);
            }
            done.push((i, r));
        }
        done
    };
    let mut slots: Vec<Option<Result<R, E>>> = (0..n).map(|_| None).collect();
    for (i, r) in watched(threads, &work, poll).into_iter().flatten() {
        if let Some(s) = slots.get_mut(i) {
            *s = Some(r);
        }
    }
    let mut out = Vec::with_capacity(n);
    for (i, s) in slots.into_iter().enumerate() {
        out.push(match s {
            Some(r) => r,
            // No thread took it: fewer started than were asked for, and those were let go.
            None => {
                poll();
                f(i)
            }
        }?);
    }
    Ok(out)
}

/// How often [`try_map_polled`]'s calling thread calls its `poll`.
pub const POLL_EVERY: std::time::Duration = std::time::Duration::from_millis(20);

/// `work` on `threads` worker threads while this one calls `poll` every [`POLL_EVERY`] until they
/// are all done; `work` runs here instead when no worker can be started.
#[cfg(not(target_arch = "wasm32"))]
fn watched<D: Send>(threads: usize, work: &(impl Fn() -> D + Sync), poll: &mut dyn FnMut()) -> Vec<D> {
    /// Counts its worker as done however it ends: one that panicked was waited for forever, with
    /// every stop asked and none heard.
    struct Done<'a>(&'a AtomicUsize, std::thread::Thread);
    impl Drop for Done<'_> {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::Release);
            self.1.unpark();
        }
    }
    let finished = AtomicUsize::new(0);
    std::thread::scope(|scope| {
        let me = std::thread::current();
        let started: Vec<_> = (0..threads)
            .filter_map(|k| {
                let (finished, me) = (&finished, me.clone());
                std::thread::Builder::new()
                    .name(format!("cam-worker-{k}"))
                    .stack_size(STACK)
                    .spawn_scoped(scope, move || {
                        let _done = Done(finished, me);
                        with_threads(1, work)
                    })
                    .ok()
            })
            .collect();
        let mut out = Vec::new();
        if started.is_empty() {
            poll();
            out.push(with_threads(1, work));
        }
        while finished.load(Ordering::Acquire) < started.len() {
            poll();
            std::thread::park_timeout(POLL_EVERY);
        }
        let mut panic = None;
        for h in started {
            match h.join() {
                Ok(d) => out.push(d),
                Err(p) => panic = Some(p),
            }
        }
        if let Some(p) = panic {
            std::panic::resume_unwind(p);
        }
        out
    })
}

#[cfg(target_arch = "wasm32")]
fn watched<D: Send>(_threads: usize, work: &(impl Fn() -> D + Sync), poll: &mut dyn FnMut()) -> Vec<D> {
    poll();
    vec![with_threads(1, work)]
}

/// `f(k, chunk)` for each `size`-long chunk of `data` (the last may be shorter), results in chunk
/// order: for work that changes its own stretch of one long array, as the strips of a stock. The
/// calling thread keeps watch with `poll` as in [`try_map_polled`], on one core too: a chunk can be
/// seconds of work. In the browser `poll` is called before each chunk instead.
pub fn map_chunks_mut<T: Send, R: Send>(data: &mut [T], size: usize, poll: &mut dyn FnMut(), f: impl Fn(usize, &mut [T]) -> R + Sync) -> Vec<R> {
    let size = size.max(1);
    let n = data.len().div_ceil(size);
    if n == 0 {
        return Vec::new();
    }
    if cfg!(target_arch = "wasm32") {
        let one = |(k, c)| {
            poll();
            f(k, c)
        };
        return data.chunks_mut(size).enumerate().map(one).collect();
    }
    let chunks = Mutex::new(data.chunks_mut(size).enumerate());
    let work = || {
        let mut done: Vec<(usize, R)> = Vec::new();
        // A poisoned lock means another worker panicked while taking a chunk: stop here, the panic
        // is raised again once the threads are joined.
        while let Some((k, chunk)) = chunks.lock().ok().and_then(|mut it| it.next()) {
            done.push((k, f(k, chunk)));
        }
        done
    };
    let mut got: Vec<(usize, R)> = watched(threads().min(n), &work, poll).into_iter().flatten().collect();
    got.sort_by_key(|(k, _)| *k);
    got.into_iter().map(|(_, r)| r).collect()
}

/// Runs `work` on `threads - 1` new threads and `mine` on this one, each as a worker (its own
/// calls into this crate stay on its thread); what each returned. A thread that cannot be started is done
/// without; a worker's panic is raised again here once all have ended.
#[cfg(not(target_arch = "wasm32"))]
fn spread<D: Send>(threads: usize, work: &(impl Fn() -> D + Sync), mine: impl FnOnce() -> D) -> Vec<D> {
    std::thread::scope(|scope| {
        let started: Vec<_> = (1..threads)
            .filter_map(|k| {
                std::thread::Builder::new().name(format!("cam-worker-{k}")).stack_size(STACK).spawn_scoped(scope, || with_threads(1, work)).ok()
            })
            .collect();
        let mut out = vec![with_threads(1, mine)];
        let mut panic = None;
        for h in started {
            match h.join() {
                Ok(d) => out.push(d),
                Err(p) => panic = Some(p),
            }
        }
        if let Some(p) = panic {
            std::panic::resume_unwind(p);
        }
        out
    })
}

#[cfg(target_arch = "wasm32")]
fn spread<D: Send>(_threads: usize, _work: &(impl Fn() -> D + Sync), mine: impl FnOnce() -> D) -> Vec<D> {
    vec![with_threads(1, mine)]
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicBool;

    /// For the tests that hold every call in the process, and those that count its threads.
    static HOLDING: Mutex<()> = Mutex::new(());

    /// Jobs side by side share the cores, and the last one gets them all; the thread is as it was after.
    #[test]
    fn the_last_job_of_a_crew_gets_the_cores_of_the_others() {
        let _alone = HOLDING.lock().unwrap();
        with_threads(8, || {
            // Eight cores aren't there on every machine: a crew counts what its caller was given.
            let crew = Crew::new(3, 2);
            assert_eq!(crew.run(threads), 4);
            assert_eq!(crew.run(|| (threads(), with_threads(1, threads), threads())), (4, 1, 4));
            assert_eq!(crew.run(threads), 8);
            assert_eq!(threads(), 8);
        });
    }

    /// Held to one thread part way, a call gives the same answer and stops running pieces side
    /// by side.
    #[test]
    fn a_call_held_to_fewer_threads_gives_the_same_answer() {
        let _alone = HOLDING.lock().unwrap();
        let (now, late) = (AtomicUsize::new(0), AtomicUsize::new(0));
        let f = |i: usize| {
            let beside = now.fetch_add(1, Ordering::SeqCst);
            if i == 4 {
                hold_to(1);
            }
            // Well past the pieces that were in hand when the hold came.
            if i >= 40 {
                late.fetch_max(beside, Ordering::SeqCst);
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
            now.fetch_sub(1, Ordering::SeqCst);
            i * 3
        };
        let out = with_threads(4, || map(80, f));
        let held = threads();
        hold_to(usize::MAX);
        assert_eq!(out, (0..80).map(|i| i * 3).collect::<Vec<_>>());
        assert_eq!(held, 1);
        assert_eq!(late.load(Ordering::SeqCst), 0, "one piece at a time");
    }

    #[test]
    fn a_polled_map_gives_the_same_answer_and_its_poll_is_heard_while_an_item_runs() {
        // Held to one thread, the calling thread runs the long item itself and polls nothing.
        let _alone = HOLDING.lock().unwrap();
        let one = with_threads(1, || map(300, |i| i * 3));
        for t in [1, 2, 5] {
            let mut polls = 0;
            let r = with_threads(t, || try_map_polled(300, |i| Ok::<usize, ()>(i * 3), &mut || polls += 1));
            assert_eq!(r, Ok(one.clone()), "{t} threads");
            assert!(polls >= 1, "{t} threads");
            assert_eq!(with_threads(t, || try_map_polled(300, |i| if i == 77 { Err(i) } else { Ok(i) }, &mut || {})), Err(77));
        }
        // One long item that waits for the flag only the poll sets: it ends because the calling
        // thread keeps polling while it runs.
        let flag = AtomicBool::new(false);
        let mut asked = 0;
        let r = with_threads(3, || {
            try_map_polled(
                2,
                |i| {
                    while i == 0 && !flag.load(Ordering::Relaxed) {
                        std::thread::sleep(std::time::Duration::from_millis(1));
                    }
                    Ok::<usize, ()>(i)
                },
                &mut || {
                    asked += 1;
                    if asked >= 3 {
                        flag.store(true, Ordering::Relaxed);
                    }
                },
            )
        });
        assert_eq!(r, Ok(vec![0, 1]));
        assert!(asked >= 3);
    }

    #[test]
    fn a_stop_is_heard_inside_one_chunk_on_any_core_count() {
        for t in [1, 2, 4] {
            // One chunk that runs until it hears the stop the calling thread asks for.
            let (stop, mut asked) = (std::sync::atomic::AtomicBool::new(false), 0);
            let mut ask = || {
                asked += 1;
                stop.store(asked >= 3, Ordering::Relaxed);
            };
            let mut one = [0_u8; 3];
            let heard = with_threads(t, || {
                map_chunks_mut(&mut one, 3, &mut ask, |_, _| {
                    let begun = std::time::Instant::now();
                    while !stop.load(Ordering::Relaxed) && begun.elapsed().as_secs() < 20 {
                        std::thread::yield_now();
                    }
                    stop.load(Ordering::Relaxed)
                })
            });
            assert_eq!(heard, [true], "{t} threads");
        }
    }

    #[test]
    fn one_core_is_left_for_the_window() {
        assert_eq!([1, 2, 3, 4, 16].map(for_work), [1, 2, 2, 3, 15]);
        assert_eq!(for_work(0), 1);
    }

    #[test]
    fn map_keeps_the_order_on_any_number_of_threads() {
        let one = with_threads(1, || map(1000, |i| i * i));
        for t in [2, 3, 8] {
            assert_eq!(with_threads(t, || map(1000, |i| i * i)), one);
        }
        assert!(map(0, |i| i).is_empty());
    }

    #[test]
    fn the_error_is_the_lowest_failing_items_and_everything_before_it_ran() {
        for t in [1, 2, 8] {
            let ran: Vec<AtomicBool> = (0..500).map(|_| AtomicBool::new(false)).collect();
            let r = with_threads(t, || {
                try_map(500, |i| {
                    ran[i].store(true, Ordering::Relaxed);
                    if i == 137 || i == 300 || i == 499 { Err(i) } else { Ok(i) }
                })
            });
            assert_eq!(r, Err(137), "{t} threads");
            assert!(ran[..137].iter().all(|b| b.load(Ordering::Relaxed)), "{t} threads");
        }
    }

    #[test]
    fn the_watcher_hears_on_the_calling_thread_and_the_answer_is_the_same() {
        for t in [1, 4] {
            let here = std::thread::current().id();
            let mut heard = 0usize;
            let r: Result<Vec<usize>, ()> = with_threads(t, || {
                try_map_watched(200, Ok, &mut |_| {
                    assert_eq!(std::thread::current().id(), here);
                    heard += 1;
                })
            });
            assert_eq!(r, Ok((0..200).collect()));
            assert!(heard >= 1);
        }
    }

    #[test]
    fn the_watcher_hears_even_when_the_other_threads_could_take_every_item() {
        // Items that cost nothing: before the calling thread claimed one first, the workers
        // often took them all and the watcher heard nothing.
        for round in 0..300 {
            let mut heard = 0usize;
            let r: Result<Vec<usize>, ()> = with_threads(4, || try_map_watched(4, Ok, &mut |_| heard += 1));
            assert_eq!(r, Ok((0..4).collect()), "round {round}");
            assert!(heard >= 1, "round {round}");
        }
    }

    #[test]
    fn chunks_are_each_changed_once_and_answered_in_order() {
        for t in [1, 2, 8] {
            let mut data: Vec<u32> = (0..1003).collect();
            let sums = with_threads(t, || {
                map_chunks_mut(&mut data, 100, &mut || {}, |k, c| {
                    c.iter_mut().for_each(|v| *v += 1);
                    (k, c.len())
                })
            });
            assert_eq!(sums.len(), 11);
            assert!(sums.iter().enumerate().all(|(k, s)| s.0 == k));
            assert_eq!(sums.last(), Some(&(10, 3)));
            assert!(data.iter().enumerate().all(|(i, v)| *v == i as u32 + 1));
        }
    }

    #[test]
    fn a_piece_that_calls_in_again_stays_on_its_thread() {
        let _alone = HOLDING.lock().unwrap();
        let inner = with_threads(4, || map(4, |_| threads()));
        assert_eq!(inner, vec![1; 4]);
        // and the caller's limit is back afterwards
        assert_eq!(with_threads(4, threads), 4);
    }

    #[test]
    fn a_panic_in_a_piece_reaches_the_caller() {
        let r = std::panic::catch_unwind(|| with_threads(4, || map(64, |i| assert!(i != 40, "piece 40"))));
        assert!(r.is_err());
    }

    /// The thread that only watches is told of it too: it waited for the worker forever, asking
    /// for a stop nobody was left to hear.
    #[test]
    fn a_panic_in_a_polled_piece_reaches_the_caller() {
        let r = std::panic::catch_unwind(|| {
            with_threads(4, || try_map_polled(64, |i| if i == 40 { panic!("piece 40") } else { Ok::<_, ()>(i) }, &mut || {}))
        });
        assert!(r.is_err());
    }
}
