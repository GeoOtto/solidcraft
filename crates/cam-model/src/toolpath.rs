//! The toolpath: the machine-independent list of moves a strategy produces and a post turns into
//! G-code. Simulation, the setup sheet and the post all read this and nothing else.

use serde::{Deserialize, Serialize};

use crate::Vec3;

/// The moves for one operation, in its setup's WCS.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Toolpath {
    pub operation: String,
    pub tool: String,
    pub spindle_rpm: f64,
    pub coolant: Coolant,
    /// For a 3+2 operation: the tilted plane (origin, X, Z in WCS). Moves are then in that plane.
    pub work_plane: Option<(Vec3, Vec3, Vec3)>,
    pub moves: Vec<Move>,
}

/// One move of the tool tip. `axis` is the unit tool axis (tip to shank) in the toolpath's frame;
/// it stays +Z except in simultaneous multi-axis toolpaths.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Move {
    pub kind: MoveKind,
    pub to: Vec3,
    pub axis: Vec3,
    /// mm/min; ignored for rapids.
    pub feed: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MoveKind {
    Rapid,
    Linear,
    /// A circular arc in the plane normal to `normal`, about `center`; `ccw` seen from +normal.
    Arc {
        center: Vec3,
        normal: Vec3,
        ccw: bool,
    },
    /// A canned cycle for one hole; the post emits it as the control's cycle or expands it.
    /// `to` is the hole's top on its axis. `depth` is how far the tip goes below `to` along the
    /// tool axis (mm, positive). `retract` is the absolute Z of the R plane in the toolpath's
    /// frame (mm, at or above `to`): the cycle starts there and returns there between holes.
    /// Decided 2026-12-05 (integrator, with Verify Vera); the clearance height is the move before.
    Cycle {
        cycle: crate::operation::DrillCycle,
        depth: f64,
        retract: f64,
    },
    /// A named section for the post's comments and the setup sheet (lead-in, finish pass, ...).
    Section {
        name: String,
        finishing: bool,
    },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Coolant {
    #[default]
    Off,
    Flood,
    Mist,
    ThroughTool,
    Air,
}
