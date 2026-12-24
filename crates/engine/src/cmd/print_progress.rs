//! What a print is having done to it right now, so the window can say so while it waits (George,
//! 2026-12-23: "I like live feedback when reading a print and it's taking a long time"), and a
//! stop the work looks at as it goes.
//!
//! The work runs on a worker thread inside [`PrintProgress::run`]; the code doing it calls
//! [`step`] as it starts each piece and gives up when [`stopped`] says so. Outside `run` (the
//! CLI, a command run by an agent) both do nothing, so no command takes a progress argument.

use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// The step a print is really on, with its counts where there are any.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PrintStep {
    /// Looking for the approved print; the customer folders looked in so far, of how many (0 of 0
    /// until the customers are listed).
    Finding { done: usize, total: usize },
    /// Getting the PDF off the disk or the share.
    Opening,
    /// Reading a page's text.
    Page { page: usize, of: usize },
    /// Taking the sizes off the model's faces.
    Measuring { done: usize, total: usize },
    /// Matching what the print says to those sizes.
    Matching { done: usize, total: usize },
    /// Laying the print's views on the part.
    Laying,
    /// Writing the copy with the numbered tags.
    Tagging,
}

/// The words a stopped piece of work ends with.
pub const PRINT_STOPPED: &str = "stopped";

/// One piece of print work: the step it is on, and whether it was told to stop.
#[derive(Debug)]
pub struct PrintProgress {
    step: Mutex<PrintStep>,
    stop: AtomicBool,
}

thread_local! {
    static CURRENT: RefCell<Option<Arc<PrintProgress>>> = const { RefCell::new(None) };
}

impl PrintProgress {
    pub fn new(first: PrintStep) -> Arc<Self> {
        Arc::new(Self { step: Mutex::new(first), stop: AtomicBool::new(false) })
    }

    /// The step the work is on.
    pub fn step(&self) -> PrintStep {
        *self.step.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Says which step the work is on.
    pub fn set(&self, step: PrintStep) {
        *self.step.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = step;
    }

    /// Tells the work to stop: it gives up at its next look.
    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }

    pub fn stopped(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }

    /// Runs `work` on this thread with its [`step`]s told to this progress.
    pub fn run<T>(self: &Arc<Self>, work: impl FnOnce() -> T) -> T {
        /// Puts back what was there, also when the work panics.
        struct Back(Option<Arc<PrintProgress>>);
        impl Drop for Back {
            fn drop(&mut self) {
                let was = self.0.take();
                CURRENT.with(|c| *c.borrow_mut() = was);
            }
        }
        let _back = Back(CURRENT.with(|c| c.borrow_mut().replace(Arc::clone(self))));
        work()
    }
}

/// The progress this thread's work is told to, for handing to a thread it starts.
pub fn current() -> Option<Arc<PrintProgress>> {
    CURRENT.with(|c| c.borrow().clone())
}

/// Says the work on this thread has reached `step`.
pub fn step(step: PrintStep) {
    CURRENT.with(|c| {
        if let Some(progress) = c.borrow().as_ref() {
            progress.set(step);
        }
    });
}

/// Whether the work on this thread was told to stop.
pub fn stopped() -> bool {
    CURRENT.with(|c| c.borrow().as_ref().is_some_and(|p| p.stopped()))
}
