//! Typed contract for `cam.inspect.min_radius` and `cam.inspect.accessibility`: the Manufacture
//! tab's part checks. Plan: `cam-plan/Plan - Minimum radius and accessibility (2026-12-09).md`.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Which part to measure: a setup's part bodies, or the shown solid bodies.
#[derive(Debug, Default, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct MinRadiusParams {
    /// The setup whose part bodies are measured, and whose tool axis (its WCS Z) the sharp inside
    /// corners are read along. Default: the shown solid bodies, along +Z.
    #[serde(default)]
    pub setup: Option<String>,
    /// How many sizes to list, smallest first (default 6, at most 50).
    #[serde(default)]
    pub sizes: Option<usize>,
}

/// One face of a body, and a point on it.
#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct FaceAt {
    pub body: String,
    /// The face's index in the body.
    pub face: usize,
    /// A point on the face, design coordinates, mm: where its smallest radius was measured.
    pub at: [f64; 3],
}

/// One inside radius and the faces that have it.
#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct RadiusSize {
    /// The radius, mm.
    pub radius_mm: f64,
    /// The faces whose smallest inside radius this is (to a thousandth of a millimeter).
    pub faces: Vec<FaceAt>,
}

/// A straight inside corner with no radius along the tool axis: no round cutter cuts it.
#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct SharpCorner {
    pub body: String,
    /// The edge's index in the body.
    pub edge: usize,
    /// The middle of the edge, design coordinates, mm.
    pub at: [f64; 3],
    /// The edge's length, mm.
    pub length_mm: f64,
}

/// A face that could not be measured, and why. With no `face`, it is about the whole body, or
/// (`body` naming the setup) about the setup's part not being found.
#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct Unchecked {
    pub body: String,
    pub face: Option<usize>,
    pub why: String,
}

/// The smallest inside radii of a part.
#[derive(Debug, Serialize, JsonSchema)]
pub struct MinRadius {
    /// The bodies measured.
    pub bodies: Vec<String>,
    /// True when `bodies` are the setup's own part; false with no setup, or when none of the
    /// setup's part bodies was found and the shown bodies were checked instead.
    pub setup_part: bool,
    /// The smallest inside radius of all (holes left out), or `None` when the part has none.
    pub minimum: Option<RadiusSize>,
    /// The inside radii, smallest first, `minimum` first among them.
    pub sizes: Vec<RadiusSize>,
    /// The smallest hole: a concave cylinder or cone that goes all the way round its axis (a
    /// drilled or bored hole, a round pocket), which a drill or boring bar makes.
    pub smallest_hole: Option<RadiusSize>,
    /// The tool axis the sharp corners are read along, design coordinates.
    pub tool_axis: [f64; 3],
    /// Inside corners with no radius along the tool axis.
    pub sharp_corners: Vec<SharpCorner>,
    /// Whether the sharp corners were looked for (a body the corner check refuses is not).
    pub sharp_corners_checked: bool,
    /// Curved faces measured, and points measured on them.
    pub faces_measured: usize,
    pub points_measured: usize,
    /// What could not be measured.
    pub unchecked: Vec<Unchecked>,
}

/// Turn the Accessibility analysis on from a setup's tool axis.
#[derive(Debug, Default, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct AccessibilityParams {
    /// The setup whose tool axis (its WCS Z) the part is seen from. Default: +Z.
    #[serde(default)]
    pub setup: Option<String>,
    /// Turn the analysis off.
    #[serde(default)]
    pub clear: bool,
}

/// The analysis turned on.
#[derive(Debug, Serialize, JsonSchema)]
pub struct Accessibility {
    /// Whether the analysis is on now.
    pub on: bool,
    /// The direction the tool comes from, design coordinates.
    pub direction: [f64; 3],
}
