//! SolidCraft CAM: hand edits of a generated toolpath.
//!
//! A programmer edits a toolpath after it is made: trims it to a boundary (keeping inside or
//! outside), deletes passes or a stretch of one, splits, reverses or moves a pass, and changes how
//! passes link. The edits are kept on the operation (`Operation.edits`, `crates/cam-model`) and
//! [`apply`] runs them again, in order, on every toolpath the strategy makes, so a regeneration
//! keeps them. An edit that no longer fits (its pass is gone, its trim would leave nothing) is
//! skipped and named by an `EditSkipped` finding; the toolpath is still made (George's rule,
//! `cam-plan/INTERFACES.md`). Removing cutting leaves material, named by `EditLeftUncut`.
//!
//! Safety: a link between two passes the edits left as neighbours is written back move for move.
//! Every other link is made the way the strategies make theirs (straight up to the retract height,
//! across, down), and a pass cut short at its start gets a new entry: down to the level above and
//! a ramp along its own path at the operation's ramp angle (a plunge only where the operation
//! plunges). Every move an edit adds is listed in [`Edited::added`] so the caller checks it for
//! gouges and collisions (`cam-sim`) before the toolpath is used, and skips an edit that fails.
//! A ramp starts from the level above only where the moves already written cut that level along
//! the ramp's whole path; else from the top. Links of passes at or below a level an edit removed
//! cutting from are rebuilt to the clearance height.
//!
//! Plan: `cam-plan/Plan - Toolpath editing (2026-12-05).md`. Lines, arcs and helices are cut
//! exactly (closed-form crossings), never through a mesh or a polyline. Millimetres, radians, the
//! toolpath's own frame. Hostile values never panic: they skip the edit.
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]
#![forbid(unsafe_code)]

mod apply;
mod geom;
mod passes;

pub use apply::{Context, Edited, MIN_ARC_CHORD, MIN_PIECE, apply};
pub use passes::{pass_moves, pass_refs};
