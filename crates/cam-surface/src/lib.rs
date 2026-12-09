//! SolidCraft CAM: 3D milling on exact surfaces.
//!
//! The core every 3D strategy stands on (`cam-plan/Plan - 3D milling toolpaths (2026-12-05).md`):
//!
//! - [`Stack`]: the tool as convex solids of revolution: flat, ball or bull-nose flutes widened by
//!   the stock to leave, and the shank and holder above them.
//! - [`Part3d`]: a body's faces in the toolpath's frame (a setup's WCS or a 3+2 work plane), read
//!   from the body's record as rational Bézier patches with their trims. No mesh is made: every
//!   height is decided on the faces themselves.
//! - [`search::drop`]: the lowest the tip may go at a point, never below the true height and
//!   within a tolerance of it; [`search::check_move`]: a proof that a straight move is clear along
//!   its whole length, from the convex sweep of each tool piece.
//! - [`path::follow`]: a line followed over the part with every move proved clear.
//!
//! Conventions (`crates/cam-model`): millimetres, Z up, tool axis +Z in the frame.
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]
#![forbid(unsafe_code)]

pub mod bezier;
mod boxes;
mod error;
pub mod facets;
pub mod parallel;
pub mod part;
pub mod path;
pub mod plane;
pub mod region;
pub mod search;
pub mod silhouette;
pub mod smooth;
pub mod stack;
pub mod steep;
pub mod trim;
pub mod verify;
pub mod waterline;

pub use boxes::{Box3, sweep_reach};
pub use error::SurfaceError;
pub use part::{Frame, Part3d};
pub use stack::{Offset, Part, Piece, Stack};

use std::sync::atomic::{AtomicBool, Ordering};

/// A request to stop a long generation, set from another thread (the workspace's Cancel), and
/// where to say how far it has got (a fraction from 0 to 1, for a progress bar).
#[derive(Clone, Copy, Default)]
pub struct Stop<'a> {
    flag: Option<&'a AtomicBool>,
    progress: Option<&'a dyn Fn(f64)>,
}

impl std::fmt::Debug for Stop<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Stop").field("flag", &self.flag).field("progress", &self.progress.is_some()).finish()
    }
}

impl<'a> Stop<'a> {
    /// Never stops.
    pub const NEVER: Stop<'static> = Stop { flag: None, progress: None };

    /// Stops once `flag` is set.
    pub fn on(flag: &'a AtomicBool) -> Stop<'a> {
        Stop { flag: Some(flag), progress: None }
    }

    /// The same, also telling `report` the fraction done as a strategy goes.
    pub fn with_progress(self, report: &'a dyn Fn(f64)) -> Stop<'a> {
        Stop { progress: Some(report), ..self }
    }

    /// The stop flag, for a caller handing it on to work that takes only a flag.
    pub fn flag(&self) -> Option<&'a AtomicBool> {
        self.flag
    }

    /// Says how far a strategy has got (clamped to 0..=1).
    pub fn report(&self, done: f64) {
        if let Some(f) = self.progress
            && done.is_finite()
        {
            f(done.clamp(0.0, 1.0));
        }
    }

    /// A `Stop` on `flag` that reports no progress: what a piece of work handed to another core
    /// is given ([`Stop::flag`] is taken along; the progress report stays on the calling thread,
    /// so it need not be shareable between threads).
    pub(crate) fn quiet(flag: Option<&'a AtomicBool>) -> Stop<'a> {
        Stop { flag, progress: None }
    }

    pub(crate) fn check(&self) -> Result<(), SurfaceError> {
        match self.flag {
            Some(f) if f.load(Ordering::Relaxed) => Err(SurfaceError::Cancelled),
            _ => Ok(()),
        }
    }
}

/// Timing build only (never merged): with MILLMOLD_SURFACE_TIMING set, prints how long a stage
/// took to standard error.
pub fn timing(label: &str, since: std::time::Instant) {
    if std::env::var_os("MILLMOLD_SURFACE_TIMING").is_some() {
        #[allow(clippy::print_stderr)]
        {
            eprintln!("[surface timing] {label}: {:.2} s", since.elapsed().as_secs_f64());
        }
    }
}

/// Timing build only: how many questions the facets answered, and the time spent in them (ns),
/// for drop, fits and check_move.
pub static ASKED: [std::sync::atomic::AtomicU64; 6] = [const { std::sync::atomic::AtomicU64::new(0) }; 6];

/// Timing build only: adds one question of kind `k` (0 drop, 1 fits, 2 check_move) taking `since`.
pub fn asked(k: usize, since: std::time::Instant) {
    use std::sync::atomic::Ordering;
    if let (Some(n), Some(t)) = (ASKED.get(2 * k), ASKED.get(2 * k + 1)) {
        n.fetch_add(1, Ordering::Relaxed);
        t.fetch_add(since.elapsed().as_nanos() as u64, Ordering::Relaxed);
    }
}

/// Timing build only: prints and clears the question counts under `label`.
pub fn asked_report(label: &str) {
    use std::sync::atomic::Ordering;
    if std::env::var_os("MILLMOLD_SURFACE_TIMING").is_some() {
        let v: Vec<u64> = ASKED.iter().map(|a| a.swap(0, Ordering::Relaxed)).collect();
        #[allow(clippy::print_stderr)]
        {
            eprintln!(
                "[surface timing] {label} questions: drop {} ({:.2} s summed), fits {} ({:.2} s), check_move {} ({:.2} s)",
                v[0], v[1] as f64 * 1e-9, v[2], v[3] as f64 * 1e-9, v[4], v[5] as f64 * 1e-9
            );
        }
    }
}

/// Timing build only: prints a line under MILLMOLD_SURFACE_TIMING.
pub fn timing_note(text: &str) {
    if std::env::var_os("MILLMOLD_SURFACE_TIMING").is_some() {
        #[allow(clippy::print_stderr)]
        {
            eprintln!("[surface timing] {text}");
        }
    }
}
