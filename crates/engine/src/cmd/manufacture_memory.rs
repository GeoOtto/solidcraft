//! Making toolpaths on a computer nearly out of memory (George, 2026-12-23: his 8 GB laptop, with
//! a lot else open, locked up while a 3D Adaptive was made). While any toolpath is being made,
//! the memory left is looked at twice a second. Low, what is kept only to be quicker next time is
//! let go and the work goes on with fewer pieces in hand; slower, but the window stays alive.
//! The toolpaths are the same either way.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

/// Below this much memory left, bytes: kept stocks are let go and half the cores work.
const LOW: u64 = 1 << 30;
/// Below this, one core works.
const VERY_LOW: u64 = 1 << 29;
/// How often the memory left is looked at.
#[cfg(not(target_arch = "wasm32"))]
const LOOK: std::time::Duration = std::time::Duration::from_millis(500);

/// The generates running now, and whether a thread watches the memory for them.
struct State {
    running: usize,
    watching: bool,
}

/// Whether the generates running now are held to fewer cores.
static HELD: AtomicBool = AtomicBool::new(false);

static STATE: Mutex<State> = Mutex::new(State { running: 0, watching: false });

fn state() -> std::sync::MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// How many cores may work with `left` bytes of memory left, of `cores`.
fn cores_for(left: Option<u64>, cores: usize) -> usize {
    match left {
        Some(b) if b < VERY_LOW => 1,
        Some(b) if b < LOW => (cores / 2).max(1),
        _ => usize::MAX,
    }
}

/// Whether the computer is low on memory now.
pub fn low() -> bool {
    solidcraft_kernel::available_memory_bytes().is_some_and(|b| b < LOW)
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
    let mut held = usize::MAX;
    loop {
        let left = solidcraft_kernel::available_memory_bytes();
        let mut now = cores_for(left, cores);
        // Slower at once, faster again only once there is room to spare.
        if now > held && left.is_some_and(|b| b < LOW + LOW / 2) {
            now = held;
        }
        if now < held {
            super::manufacture_toolpath::let_go_of_kept();
        }
        {
            // Under the lock, so the last generate to end is never followed by a late hold.
            let mut st = state();
            if st.running == 0 {
                st.watching = false;
                return;
            }
            hold(now);
        }
        if now != held {
            let cores = if now == usize::MAX { "every core again".to_string() } else { format!("{now} at once") };
            log::info!("generate: {} MB of memory left, {cores}", left.unwrap_or(0) >> 20);
        }
        held = now;
        std::thread::sleep(LOOK);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fewer_cores_work_the_less_memory_is_left() {
        assert_eq!(cores_for(None, 8), usize::MAX);
        assert_eq!(cores_for(Some(4 << 30), 8), usize::MAX);
        assert_eq!(cores_for(Some(900 << 20), 8), 4);
        assert_eq!(cores_for(Some(900 << 20), 1), 1);
        assert_eq!(cores_for(Some(300 << 20), 8), 1);
    }

    #[test]
    fn it_says_it_is_slowed_only_while_it_is() {
        assert!(!slowed());
        hold(2);
        assert!(slowed());
        hold(usize::MAX);
        assert!(!slowed());
    }
}
