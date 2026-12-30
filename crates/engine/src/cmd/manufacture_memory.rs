//! Making toolpaths on a computer nearly out of memory (George, 2026-12-23: his 8 GB laptop, with
//! a lot else open, locked up while a 3D Adaptive was made). While any toolpath is being made,
//! the memory left is looked at twice a second. Low, what is kept only to be quicker next time is
//! let go and the work goes on with fewer pieces in hand; slower, but the window stays alive.
//! The toolpaths are the same either way.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

/// Below this much memory left, bytes: half the cores work, and only each design's newest stock
/// stays kept, the one a form open on a toolpath reads again for every value tried.
const LOW: u64 = 1 << 30;
/// Below this, one core works and no stock stays kept.
#[cfg(not(target_arch = "wasm32"))]
const VERY_LOW: u64 = 1 << 29;
/// How often the memory left is looked at.
#[cfg(not(target_arch = "wasm32"))]
const LOOK: std::time::Duration = std::time::Duration::from_millis(500);

/// The generates running now, and whether a thread watches the memory for them.
struct State {
    running: usize,
    #[cfg(not(target_arch = "wasm32"))]
    watching: bool,
}

/// Whether the generates running now are held to fewer cores.
static HELD: AtomicBool = AtomicBool::new(false);

static STATE: Mutex<State> = Mutex::new(State {
    running: 0,
    #[cfg(not(target_arch = "wasm32"))]
    watching: false,
});

fn state() -> std::sync::MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// How short of memory the computer is.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Short {
    No,
    Low,
    VeryLow,
}

#[cfg(not(target_arch = "wasm32"))]
impl Short {
    /// With `left` bytes of memory left, when it was `self` the look before: shorter at once, less
    /// short only once there is room to spare.
    fn next(self, left: Option<u64>) -> Short {
        match left {
            Some(b) if b < VERY_LOW => Short::VeryLow,
            Some(b) if b < LOW => self.max(Short::Low),
            Some(b) if b < LOW + LOW / 2 => self,
            _ => Short::No,
        }
    }

    /// How many of `cores` may work at once.
    fn cores(self, cores: usize) -> usize {
        match self {
            Short::VeryLow => 1,
            Short::Low => (cores / 2).max(1),
            Short::No => usize::MAX,
        }
    }
}

/// Whether the computer is low on memory now.
pub fn low() -> bool {
    solidcraft_kernel::available_memory_bytes().is_some_and(|b| b < LOW)
}

/// Whether work that takes `bytes` of memory leaves the computer over that low mark. Where the memory
/// left can't be told, yes.
pub fn room_for(bytes: u64) -> bool {
    solidcraft_kernel::available_memory_bytes().is_none_or(|left| leaves_enough(left, bytes))
}

fn leaves_enough(left: u64, bytes: u64) -> bool {
    left >= LOW.saturating_add(bytes)
}

/// Whether the toolpaths being made now go slower because the computer is low on memory. Cheap:
/// asked every frame.
pub fn slowed() -> bool {
    HELD.load(Ordering::Relaxed)
}

/// Holds the work to `n` cores at once (`usize::MAX`: all of them).
fn hold(n: usize) {
    HELD.store(n != usize::MAX, Ordering::Relaxed);
    solidcraft_cam_par::hold_to(n);
}

/// A generate running, its computer's memory watched, until dropped.
pub(crate) struct Watch(());

impl Drop for Watch {
    fn drop(&mut self) {
        let mut st = state();
        st.running = st.running.saturating_sub(1);
        if st.running == 0 {
            hold(usize::MAX);
        }
    }
}

/// Watches the memory left while a generate runs; several at once share one watch.
pub(crate) fn watch() -> Watch {
    let mut st = state();
    st.running += 1;
    // The browser has no second thread to look from, and works on one core.
    #[cfg(not(target_arch = "wasm32"))]
    if !st.watching {
        st.watching = std::thread::Builder::new().name("cam-memory".into()).spawn(look).is_ok();
    }
    Watch(())
}

/// Looks at the memory left until no generate runs.
#[cfg(not(target_arch = "wasm32"))]
fn look() {
    let cores = std::thread::available_parallelism().map_or(1, usize::from);
    let mut short = Short::No;
    loop {
        let left = solidcraft_kernel::available_memory_bytes();
        let now = short.next(left);
        if now > short {
            super::manufacture_toolpath::let_go_of_kept(None, now == Short::VeryLow);
        }
        {
            // Under the lock, so the last generate to end is never followed by a late hold.
            let mut st = state();
            if st.running == 0 {
                st.watching = false;
                return;
            }
            hold(now.cores(cores));
        }
        if now != short {
            let cores = if now == Short::No { "every core again".to_string() } else { format!("{} at once", now.cores(cores)) };
            log::info!("generate: {} MB of memory left, {cores}", left.unwrap_or(0) >> 20);
        }
        short = now;
        std::thread::sleep(LOOK);
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;

    #[test]
    fn fewer_cores_work_the_less_memory_is_left_and_all_again_only_with_room_to_spare() {
        let mb = |n: u64| Some(n << 20);
        assert_eq!(Short::No.next(None), Short::No);
        assert_eq!([4096, 1200, 900, 300].map(|n| Short::No.next(mb(n))), [Short::No, Short::No, Short::Low, Short::VeryLow]);
        assert_eq!([300, 900, 1200, 2000].map(|n| Short::VeryLow.next(mb(n))), [Short::VeryLow, Short::VeryLow, Short::VeryLow, Short::No]);
        assert_eq!([Short::No, Short::Low, Short::VeryLow].map(|s| s.cores(8)), [usize::MAX, 4, 1]);
        assert_eq!(Short::Low.cores(1), 1);
    }

    #[test]
    fn work_has_room_only_over_what_stays_free() {
        let gb = |n: f64| (n * LOW as f64) as u64;
        assert!(leaves_enough(gb(2.5), gb(1.5)) && !leaves_enough(gb(2.4), gb(1.5)));
        assert!(!leaves_enough(gb(3.0), u64::MAX));
    }
}
