//! Operations: what a programmer asks for. A strategy crate turns one into a `Toolpath`.

use serde::{Deserialize, Serialize};

use crate::Vec3;

/// One machining operation in a setup.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Operation {
    pub id: String,
    pub name: String,
    /// Id of the tool in the document's tool list.
    pub tool: String,
    /// Index into the tool's presets, or None for the values below.
    pub preset: Option<usize>,
    pub spindle_rpm: f64,
    pub cutting_feed: f64,
    pub plunge_feed: f64,
    pub coolant: crate::Coolant,
    /// Where cutter radius compensation is done; most strategies use `Computer`.
    #[serde(default)]
    pub compensation: Compensation,
    pub kind: OperationKind,
    pub suppressed: bool,
}

/// How the tool is oriented for the whole operation.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum OperationKind {
    /// 3-axis, tool along the WCS Z axis.
    ThreeAxis(Strategy),
    /// 3+2: the strategy runs in a tilted work plane (origin, X and Z axes in WCS coordinates).
    Positional { origin: Vec3, x_axis: Vec3, z_axis: Vec3, strategy: Strategy },
    /// Simultaneous multi-axis.
    MultiAxis(MultiAxisStrategy),
}

/// The 2.5D and 3D strategies. Geometry is named by design face and edge ids, resolved through
/// `kernel-api` by the strategy crate.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "strategy", rename_all = "snake_case")]
pub enum Strategy {
    Face { passes: Passes },
    Contour2d { edges: Vec<String>, passes: Passes, side: Side },
    Pocket2d { faces: Vec<String>, passes: Passes },
    Adaptive2d { faces: Vec<String>, passes: Passes, optimal_load: f64 },
    Slot { edges: Vec<String>, passes: Passes },
    Chamfer2d { edges: Vec<String>, width: f64, tip_offset: f64 },
    Drill { holes: Vec<String>, cycle: DrillCycle },
    ThreadMill { holes: Vec<String>, internal: bool, pitch: f64 },
    Adaptive3d { faces: Vec<String>, passes: Passes, optimal_load: f64 },
    Parallel3d { faces: Vec<String>, stepover: f64, angle: f64 },
    Scallop3d { faces: Vec<String>, stepover: f64 },
    Pencil3d { faces: Vec<String> },
    Contour3d { faces: Vec<String>, stepdown: f64 },
}

/// Simultaneous 5-axis strategies (Stage 5).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "strategy", rename_all = "snake_case")]
pub enum MultiAxisStrategy {
    Swarf { faces: Vec<String>, passes: Passes },
    MultiAxisContour { edges: Vec<String> },
    Flow { faces: Vec<String>, stepover: f64 },
}

/// Depths, stock to leave and linking shared by most strategies (mm).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Passes {
    pub top: f64,
    pub bottom: f64,
    pub stepdown: f64,
    pub stepover: f64,
    pub radial_stock_to_leave: f64,
    pub axial_stock_to_leave: f64,
    pub clearance_height: f64,
    pub retract_height: f64,
    /// Ramp angle, radians; None plunges.
    pub ramp_angle: Option<f64>,
    pub lead_radius: f64,
}

/// Cutter radius compensation, as CAM programmers name the choices. `Computer`: the path is
/// already offset and no G41/G42 is posted. `Control`: the path is the part edge and the control
/// offsets it by the full radius from its D register. `Wear`: the path is offset and G41/G42 is
/// posted so the operator can adjust a small wear value. `InverseWear`: as `Wear` with the
/// opposite side code. Decided 2026-12-05 (integrator).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Compensation {
    #[default]
    Computer,
    Control,
    Wear,
    InverseWear,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Side {
    Outside,
    Inside,
    On,
}

/// Canned drilling cycles; the post maps each to the control's own code (G81, G83, G84, ...).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "cycle", rename_all = "snake_case")]
pub enum DrillCycle {
    Drill { dwell_s: f64 },
    Peck { peck: f64 },
    ChipBreak { peck: f64 },
    Tap { rigid: bool },
    Bore { dwell_s: f64 },
}
