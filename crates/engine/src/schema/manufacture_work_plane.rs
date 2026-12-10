//! Typed contract for `cam.work_plane.from_face`: a 3+2 operation's tilted work plane taken from a
//! flat face of the part, and the rotary angles the setup's machine turns to for it.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// The work plane square to a flat face, its tool axis along the face's outward normal.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct WorkPlaneFromFaceParams {
    /// The setup whose WCS the plane is given in, and whose machine turns to it.
    pub setup: String,
    /// A flat face, `<body>::<face name>` (a bare name is looked for on the setup's part bodies).
    pub face: String,
    /// A straight edge of the face that the plane's X runs along (from its first point to its
    /// last). Without it, X is the WCS X laid onto the face (the WCS Y when the face is square to
    /// X).
    #[serde(default)]
    pub x_edge: Option<String>,
}

/// One rotary axis of the setup's machine at the plane.
#[derive(Debug, Serialize, JsonSchema)]
pub struct RotaryAngle {
    /// The axis letter (`B`, `C`).
    pub address: String,
    /// Degrees, as the post writes it.
    pub degrees: f64,
}

/// The result of `cam.work_plane.from_face`: what `cam.operation.create` takes as a positional
/// operation's `origin`, `x_axis` and `z_axis`, and what the machine does for it.
#[derive(Debug, Serialize, JsonSchema)]
pub struct WorkPlaneFromFace {
    /// On the face: the WCS zero laid onto the face's plane (mm, WCS).
    pub origin: [f64; 3],
    /// Unit X of the plane in the WCS.
    pub x_axis: [f64; 3],
    /// Unit Z of the plane in the WCS: the face's outward normal, the tool axis.
    pub z_axis: [f64; 3],
    /// The face already faces up the WCS Z: no tilt is needed, a 3-axis operation does.
    pub flat: bool,
    /// The machine's rotaries at the plane, in its table order; empty without a machine with
    /// rotaries, or when it can't reach the plane.
    pub rotaries: Vec<RotaryAngle>,
    /// Whether the setup's machine can turn the face up to the spindle: null when the setup has
    /// no machine (or one without rotaries).
    pub reachable: Option<bool>,
    /// Why not, in plain words, when `reachable` is false or the machine can't be read.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
}
