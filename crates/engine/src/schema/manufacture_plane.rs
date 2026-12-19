//! Typed contract for `cam.work_plane`: a 3+2 work plane from a picked face, or a given plane
//! checked against the setup's machine.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// A work plane in a setup's WCS, as a 3+2 operation stores it (`OperationKind::Positional`):
/// its origin, its X axis and its Z axis (the tool axis, pointing from the tip to the spindle).
#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema, PartialEq)]
#[schemars(deny_unknown_fields)]
pub struct WorkPlaneValue {
    pub origin: [f64; 3],
    pub x_axis: [f64; 3],
    pub z_axis: [f64; 3],
}

/// Make a work plane from a flat face (`face`, with `x_edge` and `flip`), or check a given one
/// (`plane`). Give exactly one of `face` and `plane`.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct CamWorkPlaneParams {
    /// The setup whose WCS the plane is in.
    pub setup: String,
    /// A flat face (`<body>::<name>`, or a bare name on the setup's part bodies): the tool axis
    /// is its outward normal, the origin the WCS origin moved onto the face along that axis.
    #[serde(default)]
    pub face: Option<String>,
    /// A straight edge whose direction, laid into the plane, is the plane's X axis. Without it, X
    /// is the WCS X laid into the plane (the WCS Y where X is along the tool axis).
    #[serde(default)]
    pub x_edge: Option<String>,
    /// Turn X (and so Y) round.
    #[serde(default)]
    pub flip: Option<bool>,
    /// A plane already made, to check.
    #[serde(default)]
    pub plane: Option<WorkPlaneValue>,
}

/// One rotary axis's position for the plane.
#[derive(Clone, Debug, Serialize, JsonSchema, PartialEq)]
pub struct RotaryPosition {
    /// The axis's address, for example `B`.
    pub address: String,
    pub degrees: f64,
}

/// The result of `cam.work_plane`.
#[derive(Debug, Serialize, JsonSchema)]
pub struct WorkPlaneResult {
    /// The plane, in the setup's WCS: give these to `OperationKind::Positional`.
    pub origin: [f64; 3],
    pub x_axis: [f64; 3],
    pub z_axis: [f64; 3],
    /// Where the setup's machine turns its rotaries for this plane (none on a 3-axis machine, or
    /// with no machine).
    pub rotary: Vec<RotaryPosition>,
    /// What was not checked, in words: no machine on the setup, or a machine this check can't
    /// solve.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// False when the setup's machine can't turn the part to this plane (outside its rotary
    /// limits, no rotaries, a tool pointing down): `note` says why, and the plane is given anyway
    /// for the programmer to decide.
    pub reachable: bool,
}
