//! Contract and reply types for `print.match` in `cmd/print_match.rs`: callouts read from a
//! customer's print matched to the model's exact sizes (cam-plan piece E3).

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// `print.match`: the callouts a print gave (as `solidcraft-cli print-callouts` reads them),
/// each matched to the sizes of the model it calls out.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct PrintMatchParams {
    /// The callouts, as the print reader gives them: each with its `number` and `kind`, and what
    /// was read of it (`count`, `value`, `places`, `fraction`, `bracketed`, `deviations`,
    /// `diameter_sign`, `thru`, `depth`, `thread`, `radius`, `degrees`, `defaults`, `lines`).
    /// Other fields are kept out of the match.
    pub callouts: Vec<CalloutIn>,
    /// The bodies the print is of (default: every solid body).
    #[serde(default)]
    pub bodies: Option<Vec<String>>,
    /// The unit the print's values lead with: `in` or `mm` (default: read from the print, else
    /// inch).
    #[serde(default)]
    pub units: Option<String>,
}

/// One callout as the print reader gives it; only what the match reads.
#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct CalloutIn {
    pub number: usize,
    pub kind: String,
    #[serde(default)]
    pub lines: Vec<String>,
    #[serde(default)]
    pub count: Option<u32>,
    #[serde(default)]
    pub value: Option<f64>,
    #[serde(default)]
    pub places: Option<u8>,
    #[serde(default)]
    pub fraction: bool,
    #[serde(default)]
    pub bracketed: Option<f64>,
    #[serde(default)]
    pub deviations: Option<[f64; 2]>,
    /// Tolerances printed in the callout that are not in `deviations`, as printed.
    #[serde(default)]
    pub tolerances_left: Vec<String>,
    #[serde(default)]
    pub diameter_sign: bool,
    #[serde(default)]
    pub thru: bool,
    #[serde(default)]
    pub depth: Option<f64>,
    #[serde(default)]
    pub thread: Option<String>,
    #[serde(default)]
    pub radius: Option<f64>,
    #[serde(default)]
    pub degrees: Option<f64>,
    #[serde(default)]
    pub defaults: Vec<DefaultIn>,
    /// A limit dimension's two values as written, smaller first.
    #[serde(default)]
    pub limits: Option<[f64; 2]>,
    /// A hole note's counterbore: diameter and depth as written.
    #[serde(default)]
    pub counterbore: Option<[Option<f64>; 2]>,
    /// A hole note's countersink: diameter and included angle as written.
    #[serde(default)]
    pub countersink: Option<[Option<f64>; 2]>,
    /// Where on the sheet it sits: `drawing`, `title_block` or `border`. Only the drawing's
    /// callouts are sizes of the part.
    #[serde(default = "drawing")]
    pub place: String,
    /// Read off a picture of the print (a scan): the feature list marks it so, and it waits for a
    /// person whatever the match says.
    #[serde(default)]
    pub scan: bool,
}

fn drawing() -> String {
    "drawing".to_owned()
}

/// A title block's default tolerance, as the print reader gives it.
#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct DefaultIn {
    #[serde(default)]
    pub places: Option<u8>,
    #[serde(default)]
    pub angular: bool,
    #[serde(default)]
    pub fractional: bool,
    pub tolerance: f64,
}

/// `print.match`'s reply.
#[derive(Debug, Serialize, JsonSchema)]
pub struct PrintMatch {
    /// The unit the values were read in: `in` or `mm`.
    pub units: String,
    /// Where the unit came from: `given`, `bracketed` (the values in brackets are the other
    /// unit), `note` (the print's notes name it), `model` (the print doesn't say, and the model's
    /// sizes fit in mm) or `default` (inches).
    pub units_from: String,
    /// One row a callout, in the callouts' order.
    pub rows: Vec<MatchRow>,
    /// What was measured on the model: holes, plane levels, round faces.
    pub measured: MeasuredCounts,
    /// Bodies left out, with why.
    pub left_out: Vec<String>,
}

/// How many sizes of each kind the model gave.
#[derive(Debug, Serialize, JsonSchema)]
pub struct MeasuredCounts {
    pub holes: usize,
    pub distances: usize,
    pub rounds: usize,
    pub angles: usize,
    /// Hole positions measured: centre to face, centre to centre, bolt circles.
    pub positions: usize,
    /// Chamfer faces measured: a slanted flat face between two flat faces, or a cone between
    /// two round edges.
    pub chamfers: usize,
}

/// One callout's match.
#[derive(Debug, Serialize, JsonSchema)]
pub struct MatchRow {
    /// The callout's number on the print.
    pub number: usize,
    pub kind: String,
    /// `matched` (one size of the model is within the callout's limits), `several` (more than one
    /// is: a person picks), `outside` (the nearest sizes are listed, none within the limits),
    /// `unmatched` (nothing near), `not_a_size` (a note, a frame, the title block) or
    /// `not_matched_yet` (a kind the match does not read yet).
    pub status: String,
    /// The callout's value in mm.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value_mm: Option<f64>,
    /// The limits a size must fall within, mm: low, high.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limits_mm: Option<[f64; 2]>,
    /// Where the limits came from: `callout` (its own deviations), `title_block` (the default for
    /// its decimal places), or `as_written` (half its last written place either way).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limits_from: Option<String>,
    /// The sizes it may be, nearest first (at most [`MAX_CANDIDATES`]).
    pub candidates: Vec<Candidate>,
    /// What the match says of itself (a count that differs, a sign read as lines...).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
}

/// The most candidates a row lists.
pub const MAX_CANDIDATES: usize = 8;

/// A size of the model a callout may be.
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct Candidate {
    /// `hole` (a hole's diameter), `counterbore`, `countersink`, `distance` (between parallel
    /// flat faces), `diameter` or `radius` (of a round face), `angle`, `chamfer` (a leg).
    pub what: String,
    /// The size, mm (degrees for an angle).
    pub size: f64,
    /// The size minus the callout's value.
    pub off: f64,
    /// Whether it is within the callout's limits.
    pub within: bool,
    /// How many holes, or chamfers, of this size there are.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub count: Option<usize>,
    /// The faces it is measured between or on: body and face index (and name when it has one).
    pub faces: Vec<FaceRef>,
    /// For a hole: where each hole starts. For a chamfer: a point on each one.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub at: Vec<[f64; 3]>,
    /// For a chamfer: its angle to the face its leg is measured along, degrees.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub degrees: Option<f64>,
}

/// A face of the model.
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
pub struct FaceRef {
    pub body: String,
    pub index: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}
