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
pub mod parallel;
pub mod part;
pub mod path;
pub mod search;
pub mod stack;
pub mod trim;
pub mod waterline;

pub use boxes::{Box3, sweep_reach};
pub use error::SurfaceError;
pub use part::{Frame, Part3d};
pub use stack::{Offset, Part, Piece, Stack};

use std::sync::atomic::{AtomicBool, Ordering};

/// A request to stop a long generation, set from another thread (the workspace's Cancel).
#[derive(Clone, Copy, Debug, Default)]
pub struct Stop<'a>(Option<&'a AtomicBool>);

impl<'a> Stop<'a> {
    /// Never stops.
    pub const NEVER: Stop<'static> = Stop(None);

    /// Stops once `flag` is set.
    pub fn on(flag: &'a AtomicBool) -> Stop<'a> {
        Stop(Some(flag))
    }

    pub(crate) fn check(&self) -> Result<(), SurfaceError> {
        match self.0 {
            Some(f) if f.load(Ordering::Relaxed) => Err(SurfaceError::Cancelled),
            _ => Ok(()),
        }
    }
}
