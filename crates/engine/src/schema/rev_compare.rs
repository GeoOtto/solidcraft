//! Contract and result types for `inspect.compare_revs` in `cmd/rev_compare.rs`.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Compare a new revision of a part with the old one, face by face, on their exact surfaces: line
/// the two up, find each face of one on the other, and list what moved, grew, came and went.
/// Changes nothing in the design.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct CompareRevsParams {
    /// The old revision's body, by name. Give both `old` and `new`, or neither: then the two
    /// selected bodies, or the design's only two, the first as the old one.
    #[serde(default)]
    pub old: Option<String>,
    /// The new revision's body, by name.
    #[serde(default)]
    pub new: Option<String>,
    /// Which way of lining them up to use, when the answer's `placings` lists more than one: 0
    /// (default) is the best.
    #[serde(default)]
    pub placing: Option<usize>,
}

/// What differs between two revisions. Only the shape is compared: threads, tolerances and notes
/// are on the print.
#[derive(Debug, Serialize, JsonSchema)]
pub struct RevComparison {
    pub old: String,
    pub new: String,
    /// Whether the two lie on each other well enough for a list. When not, `changes` is empty and
    /// nothing is said to be the same.
    pub lined_up: bool,
    /// The two only nearly lie on each other: no face is the same and some are the same but for a
    /// little. The lining up may be at fault, not the part.
    pub loose: bool,
    /// The ways the old one lies on the new, best first; more than one for a part that fits
    /// nearly as well another way round.
    pub placings: Vec<RevPlacing>,
    /// Which of `placings` the rest is told for.
    pub placing: usize,
    /// How many faces of each came out each way.
    pub faces: [RevCounts; 2],
    /// What changed, a row for each hole, pocket, slot or face.
    pub changes: Vec<RevChange>,
    /// Nothing is listed, and yet the two enclose another volume (mm³, new less old).
    pub unexplained_volume_mm3: Option<f64>,
}

/// A way the old revision lies on the new one.
#[derive(Debug, Serialize, JsonSchema)]
pub struct RevPlacing {
    /// How much of the two is found again, 0 to 1.
    pub share: f64,
    /// Whether the old one did not have to be moved.
    pub as_it_lies: bool,
    /// How far it had to be turned (degrees).
    pub turned_deg: f64,
    /// The motion's axes, the columns of its turn.
    pub axes: [[f64; 3]; 3],
    /// The motion's shift, after the turn (mm).
    pub shift: [f64; 3],
    /// The largest distance between two faces called the same (mm).
    pub apart_mm: f64,
}

/// How many faces of one revision came out each way.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, JsonSchema)]
pub struct RevCounts {
    pub same: usize,
    /// The same at every point asked about: a free-form face, known only there.
    pub same_at_points: usize,
    /// The same but for less than .001 in.
    pub slight: usize,
    /// The same surface that ends elsewhere, beside something that changed.
    pub outline: usize,
    pub changed: usize,
    pub unsure: usize,
}

/// What became of a feature.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, JsonSchema)]
#[serde(tag = "what", rename_all = "snake_case")]
pub enum RevWhat {
    /// It is somewhere else, by this much (mm).
    Moved {
        by: [f64; 3],
    },
    /// Another diameter (mm).
    Resized {
        from_mm: f64,
        to_mm: f64,
    },
    /// A flat that lies further out of the material by this much, or into it when negative (mm).
    Offset {
        out_mm: f64,
        /// The same as a shift (mm).
        by: [f64; 3],
    },
    /// It goes all the way through now, or no longer does.
    Through {
        through: bool,
    },
    /// Its shape changed: `old` and `new` say from what to what.
    Reshaped,
    /// The same but for this much (mm); `at_points` when only the points asked about are known.
    Slight {
        by_mm: f64,
        at_points: bool,
    },
    /// Only where the face ends changed.
    Outline,
    New,
    Gone,
    /// It could not be measured.
    Unsure,
}

/// What else changed on a feature.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, JsonSchema)]
#[serde(tag = "also", rename_all = "snake_case")]
pub enum RevAlso {
    /// Its diameter (mm).
    Size { from_mm: f64, to_mm: f64 },
    /// How deep it is: deeper by this much (mm), or not said by one amount.
    Depth { deeper_mm: Option<f64> },
    /// Its width or length, as `old` and `new` give them.
    Sides,
    /// It goes all the way through now, or no longer does.
    Through { through: bool },
    /// Anything else of its shape.
    Shape,
}

/// What a feature is, in mm.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RevKind {
    Hole { diameter: f64 },
    Boss { diameter: f64 },
    Slot { width: f64, length: f64 },
    Pocket { width: f64, length: f64 },
    Pad { width: f64, length: f64 },
    Round { radius: f64 },
    Cone,
    Flat,
    Surface,
}

/// One revision's side of a row.
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
pub struct RevPart {
    #[serde(flatten)]
    pub kind: RevKind,
    /// Its changed faces, by index, as `model.faces` lists them.
    pub faces: Vec<usize>,
    /// A point on or in it (mm), where the body lies in the design.
    pub at: [f64; 3],
}

/// One row of what changed.
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
pub struct RevChange {
    #[serde(flatten)]
    pub what: RevWhat,
    /// What changed on it besides; left out when nothing did.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub also: Vec<RevAlso>,
    pub old: Option<RevPart>,
    pub new: Option<RevPart>,
}
