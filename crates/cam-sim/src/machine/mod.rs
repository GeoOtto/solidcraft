//! Machine simulation: the whole machine moving through the posted program (plan:
//! `cam-plan/Plan - Machine simulation from the posted program (2026-12-06).md`).
//!
//! This first piece is step 5's geometry ([`pair`]): a certified lower bound on the gap between
//! two convex bodies, how far a body carried by a chain of axes can move over a step, and the
//! sweep certificate that a step between two samples is clear. The replay (step 2), the pairs table
//! (step 4) and the posted-against-toolpath comparison (step 6) build on it.

pub mod pair;
pub mod scene;

pub use pair::{
    ChainAxis, Convex, Gap, PairError, Placed, SweepOutcome, bounding_sphere, certify_sweep, chain_displacement, cutter_convexes, gap, gap_between,
    step_is_clear,
};
pub use scene::{JointSample, MachineCheck, MachineFinding, SceneError, SceneOptions, SpindleTool, check_path};
