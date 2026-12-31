//! SolidCraft CAM: simulation and verification of toolpaths.
//!
//! What it answers for a [`Toolpath`](solidcraft_cam_model::Toolpath):
//! - **Stock removal**: what the cut leaves of the setup's [`Stock`](solidcraft_cam_model::Stock),
//!   as a Z-dexel model ([`DexelStock`]): a grid of vertical columns, each a list of material
//!   intervals. It is the in-process stock itself, not a mesh of something exact; a display mesh
//!   can be made from it, decisions about the B-rep part are never made from it.
//! - **Collisions with the stock**: a rapid that touches material, and a shank or holder that
//!   touches material on a feed move ([`simulate`]).
//! - **Gouges and fixture collisions**: the tool against the part and the fixtures, given as
//!   exact solids through the [`Obstacle`] trait (signed distance), so the check is as exact as the
//!   solid's distance and the stated tolerance ([`check_part`]). The app supplies a kernel-backed
//!   [`Obstacle`] for design bodies; the analytic ones here ([`BoxSolid`], [`CylinderSolid`],
//!   [`Prism`], [`HalfSpace`], [`Union`], [`Difference`]) serve tests and simple fixtures.
//! - **Travel**: every pose turned into machine joints through [`MachineKinematics`] and checked
//!   against the [`Machine`](solidcraft_cam_model::Machine)'s axis limits ([`check_travel`]).
//! - **In-process stock**: every setup simulated in order, the stock kept before and after each
//!   operation and carried into later setups (flips, 3+2), with a display mesh and a view a
//!   toolpath strategy reads to machine only what is left ([`process`]).
//! - **Cycle time** from the moves' lengths, feeds and the machine's rapid rate ([`cycle_time`]).
//!
//! Conventions are the model's: millimetres, radians, mm/min, Z up, tool axis from tip to shank,
//! everything in the toolpath's frame (its setup's WCS, or its work plane for 3+2).
//!
//! Independence: every rule here is general machining geometry; no expected value or behaviour is
//! taken from another CAM product. Hostile input (NaN, huge grids, zero feeds) is refused with
//! [`SimError`], never a panic.

#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]
#![forbid(unsafe_code)]

pub mod cutter;
pub mod doubt;
pub mod facet_columns;
mod head;
pub mod kinematics;
pub mod machine;
pub mod motion;
pub mod obstacle;
pub mod picture;
pub mod playback;
pub mod plunge;
pub mod process;
pub mod reach;
pub mod round;
pub mod sim;
pub mod solid;
pub mod stock;
pub mod time;

#[cfg(test)]
mod tests;
pub mod work;

pub use cutter::{Cutter, Piece, SpindleRing, ToolPart};
pub use facet_columns::ClosedFacets;
pub use head::{SpindleBox, SpindleLow, SpindleShape};
pub use kinematics::{KinematicsError, MachineKinematics, RigidPose, ThreeAxis, TravelReport, check_travel};
pub use motion::{MoveLeftOut, Pose, poses, spans_through};
pub use obstacle::{BoxSolid, CylinderSolid, Difference, EdgeChamfer, HalfSpace, HoleCuts, Less, Obstacle, ObstacleError, Prism, RunTool, Union};
pub use picture::{StockPicture, Struck};
pub use playback::{Bite, Playback, PlaybackOptions, PlayedOp, PlayedPose, PlayedStock, bitten};
pub use plunge::{Plunge, at_a_glance, no_center_edge};
pub use process::{
    CloserLook, ConservativeSkin, Earlier, InProcessStock, OperationEnd, OperationRun, OperationStock, ProcessEnds, ProcessOptions, ProcessStock,
    SetupEnd, SetupNotRun, SetupRun, SetupStock, StockModel, StockView, SureHits, conservative_erosion, conservative_skin, run_ends, run_from,
    same_cut, snapshot_growth, spindle_comes_below, spindle_comes_down_to, sure_hits, sure_hits_at_rapids, sure_hits_closer,
};
pub use round::{RoundWall, round_walls};
pub use sim::{
    Aside, EventKind, PartCheckOptions, PartReport, SimEvent, SimOptions, SimReport, Unlisted, Unsure, check_part, check_part_cancellable,
    check_part_on_cores, check_part_with_cuts, deepest_place, simulate,
};
pub use solid::ClosedMesh;
pub use stock::{Against, DexelStock, StockMesh};
pub use time::{CycleTime, cycle_time};

/// Why a simulation was refused. Every variant says what to fix.
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum SimError {
    /// The tool's geometry cannot be simulated (a non-finite or non-positive size, a probe).
    #[error("tool {tool}: {why}")]
    Tool { tool: String, why: String },
    /// The stock cannot be modelled (not supported yet, empty, or too fine a grid).
    #[error("stock: {0}")]
    Stock(String),
    /// A move cannot be followed (non-finite coordinates, a zero tool axis, a bad arc).
    #[error("move {index}: {why}")]
    Move { index: usize, why: String },
    /// An option is out of range (tolerance, cell size, step).
    #[error("option {name}: {why}")]
    Option { name: &'static str, why: String },
    /// The obstacle (part or fixture) could not answer.
    #[error("obstacle: {0}")]
    Obstacle(#[from] ObstacleError),
    /// The machine's kinematics could not answer.
    #[error("kinematics: {0}")]
    Kinematics(#[from] KinematicsError),
    /// A cap on work was reached (too many poses or columns for the given tolerance).
    #[error("too much work: {0}")]
    TooMuchWork(String),
    /// Stopped by the caller part way through a toolpath: what was cut so far is no stock to use.
    #[error("stopped part way through")]
    Stopped,
}

/// The largest number of poses one toolpath may expand to before the simulation refuses.
pub const MAX_POSES: usize = 20_000_000;

/// A finite number, or an error naming it.
pub(crate) fn finite(name: &'static str, v: f64) -> Result<f64, SimError> {
    if v.is_finite() { Ok(v) } else { Err(SimError::Option { name, why: format!("{v} is not a finite number") }) }
}

/// A finite number above zero, or an error naming it.
pub(crate) fn positive(name: &'static str, v: f64) -> Result<f64, SimError> {
    if v.is_finite() && v > 0.0 { Ok(v) } else { Err(SimError::Option { name, why: format!("{v} is not a number above zero") }) }
}
