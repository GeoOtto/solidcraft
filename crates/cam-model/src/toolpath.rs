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
    /// Engraved text at `to` (the lower left of the first letter, on the baseline, at the face's
    /// Z); `feed` is the engraving feed. A post whose control has an engraving cycle emits that
    /// cycle (Haas G47) and ignores `strokes`; any other post posts `strokes`, which hold the
    /// same text in SolidCraft's single-line font as plain rapid and linear moves, and refuses a
    /// serial number or date, which only a control can fill in. Simulation and previews show
    /// `strokes`, which are close to, not the same as, a control's own font. `strokes` holds only
    /// `Rapid` and `Linear` moves (never another `TextEngrave` or a `Cycle`; a reader may reject
    /// anything else), in the same frame as this move.
    TextEngrave {
        content: crate::operation::EngraveContent,
        /// Capital letter height (mm) and baseline angle from +X (radians, counter-clockwise).
        height: f64,
        angle: f64,
        /// Depth below `to`'s Z (positive) and the absolute Z of the retract (R) plane.
        depth: f64,
        retract: f64,
        /// Feed going down into each stroke, mm/min.
        plunge_feed: f64,
        sharp_corners: bool,
        strokes: Vec<Move>,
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
