//! Multi-axis toolpaths: work where the tool axis is not the setup's Z for the whole operation.
//! Today the 4th-axis indexed operation (`cam-plan/Plan - 4th-axis work on the UMCs
//! (2026-12-06).md`, step 3); the wrap and simultaneous 5-axis follow their plans.
//!
//! Pure geometry on `cam-model` and `cam-kinematics`: the flat 2.5D paths themselves come from
//! the same strategy crates a 3+2 operation uses, through the caller, so this crate never reaches
//! the kernel. Units follow the model: millimetres and radians, everything in the setup's WCS.

pub mod indexed;
pub mod machine;

pub use indexed::{IndexedError, Position, join_indexed, position_operation, positions};
pub use machine::Unready;
