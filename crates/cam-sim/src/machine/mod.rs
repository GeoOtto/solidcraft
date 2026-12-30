//! Machine simulation: the whole machine moving through the posted program (plan:
//! `cam-plan/Plan - Machine simulation from the posted program (2026-12-06).md`).
//!
//! This first piece is step 5's geometry ([`pair`]): a certified lower bound on the gap between
//! two convex bodies, how far a body carried by a chain of axes can move over a step, and the
//! sweep certificate that a step between two samples is clear. [`replay`] (step 2) turns the posted program into joint values, and [`fit`] checks what it can of them
//! before the work offsets' places are known; the pairs table
//! (step 4) and the posted-against-toolpath comparison (step 6) build on it.

pub mod chain;
pub mod fit;
pub mod pair;
pub mod place;
pub mod posted;
pub mod program_moves;
pub mod program_time;
pub mod replay;
pub mod scene;

pub use chain::{MachineChain, PlacedBody, bodies_at};
pub use fit::{OffsetWindow, PastTravel, PostedFit, WINDOWS_ASSUME, fit};
pub use pair::{
    ChainAxis, Convex, Gap, PairError, Placed, SweepOutcome, bounding_sphere, certify_sweep, chain_displacement, cutter_convexes, gap, gap_between,
    step_is_clear,
};
pub use place::{MachineAt, MachinePose, machine_at, nominal_offset, pose_for_tip};
pub use posted::{NOMINAL, PostedCheck, PostedOffsets, PostedReport, ROUGH_SHAPES, check_posted, check_posted_with, tool_lengths};
pub use program_moves::{ProgramMoves, ProgramRun, program_moves, program_moves_on};
pub use program_time::{TimeOptions, program_time};
pub use replay::{JointFrom, NotChecked, Replay, ReplayOptions, replay};
pub use scene::{JointSample, MachineCheck, MachineFinding, SceneError, SceneOptions, SpindleTool, WorkBody, WorkKind, check_path, check_path_with};
