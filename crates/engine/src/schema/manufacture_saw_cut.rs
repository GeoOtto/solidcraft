//! Typed contract for `cam.saw_cut.plane`: a saw cut made by hand between setups, as the stock
//! form shows it (an axis and a value in the earlier setup's WCS) and as the model stores it (a
//! plane in design coordinates whose normal points into the offcut).

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// One saw cut, given one of three ways: `axis` + `at` + `keep` in the setup's WCS; `face`, a flat
/// face of the part whose plane the cut follows; or `point` + `normal` in design coordinates (to
/// read a stored cut back in the setup's WCS).
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct SawCutPlaneParams {
    /// The setup the part comes off before the cut: its WCS is the one the cut is read in.
    pub setup: String,
    /// `x`, `y` or `z` of the setup's WCS: the cut is square to it.
    #[serde(default)]
    pub axis: Option<String>,
    /// Where the cut crosses `axis`, mm in the setup's WCS.
    #[serde(default)]
    pub at: Option<f64>,
    /// Which side is kept: `minus` (the offcut is on the + side) or `plus`. Default `minus`.
    #[serde(default)]
    pub keep: Option<String>,
    /// A flat face of the part, `<body>::<face name>` (a bare name is looked for on the setup's
    /// part bodies). The offcut is on the face's outside unless `flip`.
    #[serde(default)]
    pub face: Option<String>,
    /// Keep the face's outside instead.
    #[serde(default)]
    pub flip: bool,
    /// A point on the cut, design coordinates, mm.
    #[serde(default)]
    pub point: Option<[f64; 3]>,
    /// The cut's normal, pointing into the offcut, design coordinates.
    #[serde(default)]
    pub normal: Option<[f64; 3]>,
}

/// A saw cut as the model stores it, and as the setup's WCS reads it.
#[derive(Debug, Serialize, JsonSchema)]
pub struct SawCutPlane {
    /// A point on the cut, design coordinates, mm.
    pub point: [f64; 3],
    /// Unit normal into the offcut, design coordinates.
    pub normal: [f64; 3],
    /// The WCS axis the cut is square to, or `None` for an angled cut.
    pub axis: Option<String>,
    /// Where the cut crosses `axis`, mm in the WCS.
    pub at: Option<f64>,
    /// The side kept along `axis`: `minus` or `plus`.
    pub keep: Option<String>,
}
