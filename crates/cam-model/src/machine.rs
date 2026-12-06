//! Machines: the axis chain, travels and limits used by kinematics, simulation and the post.
//! Values come from the machine builder's published specifications, never from another CAM
//! product's machine files.

use serde::{Deserialize, Serialize};

use crate::Vec3;

/// A machine tool. For the shop's Haas UMCs: X, Y, Z linear on the head side and B (tilt) then C
/// (rotary) on the table side.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Machine {
    pub id: String,
    pub name: String,
    /// The post this machine uses, for example `haas-ngc`.
    pub post: String,
    /// Axes from the spindle back to the machine frame, then from the frame out to the table.
    pub head_axes: Vec<Axis>,
    pub table_axes: Vec<Axis>,
    pub max_spindle_rpm: f64,
    pub max_feed: f64,
    pub rapid_feed: f64,
    pub tool_change_position: Option<Vec3>,
    /// Whether the control does tool centre point control (Haas G234) and dynamic work offsets
    /// (Haas G254).
    pub tcpc: bool,
    pub dynamic_work_offset: bool,
    /// Bodies for the head and table, for machine simulation (file paths or design body ids).
    pub models: Vec<String>,
    /// True once the rotary pivots are the machine's own measured values (on a Haas UMC, the MRZP
    /// in Settings 255-257), set by whoever enters them. While false, every pivot is nominal and
    /// simulation and travel checks must say so.
    #[serde(default)]
    pub pivot_measured: bool,
    /// The machine's ProShop resource (work cell) names, for example `["VM-05"]` or `["5X-01"]`,
    /// so a Work Order's planned resource can be checked against the setup's machine before
    /// posting. Matched ignoring case and only up to the first `_`. Empty when not set.
    #[serde(default)]
    pub proshop_resources: Vec<String>,
    /// The file name (without `.json`) of this machine's tool library in the shop's shared tool
    /// library folder, for example `_VF2ss` or `500`. `None`: no library is checked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_library: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Axis {
    /// The address posted: X, Y, Z, A, B or C.
    pub address: char,
    pub kind: AxisKind,
    /// Direction (linear) or rotation axis (rotary), unit, in machine coordinates.
    pub direction: Vec3,
    /// A point on a rotary axis, in machine coordinates; ignored for linear axes.
    pub pivot: Vec3,
    pub limits: RotaryLimits,
    /// The entry of `Machine.models` this axis moves, if any.
    #[serde(default)]
    pub model: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AxisKind {
    Linear,
    Rotary,
}

/// Travel limits: mm for linear axes, radians for rotary. `None` on both ends means continuous.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct RotaryLimits {
    pub min: Option<f64>,
    pub max: Option<f64>,
}
