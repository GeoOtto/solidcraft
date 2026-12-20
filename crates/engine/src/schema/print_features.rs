//! Contract and reply types for `print.features` in `cmd/print_features.rs`: the print's
//! numbered feature list (`solidcraft-feature-list` v1, cam-plan piece E5), made from the callouts
//! read from it and matched to the model.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// `print.features`: the callouts a print gave (as `solidcraft-cli print-callouts` reads them),
/// matched to the model as `print.match` does, written as the numbered feature list.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct PrintFeaturesParams {
    /// The callouts as the print reader gives them, with their `page` and `box_mm`.
    pub callouts: Vec<Value>,
    /// The print's pages, as the print reader gives them: `number`, `width_mm`, `height_mm`.
    /// Without a page's size, its callouts carry no box.
    #[serde(default)]
    pub pages: Vec<PageIn>,
    /// The part the print is of.
    pub part: PartIn,
    /// The print file that was read.
    pub print: PrintIn,
    /// The bodies the print is of (default: every solid body).
    #[serde(default)]
    pub bodies: Option<Vec<String>>,
    /// `in` or `mm` (default: read from the print, else inch).
    #[serde(default)]
    pub units: Option<String>,
    /// When the list is written, UTC (RFC 3339).
    #[serde(default)]
    pub created: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct PageIn {
    pub number: u32,
    pub width_mm: f64,
    pub height_mm: f64,
    /// The page is a picture with no text (a scan): its callouts are not read.
    #[serde(default)]
    pub scan: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct PartIn {
    pub number: String,
    #[serde(default)]
    pub revision: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct PrintIn {
    /// The print's file name (no folder).
    pub file: String,
    #[serde(default)]
    pub sha256: Option<String>,
}

/// `print.features`' reply.
#[derive(Debug, Serialize, JsonSchema)]
pub struct PrintFeatures {
    /// The name to save the list under: `<part #>_REV<rev>.features.json`.
    pub file_name: String,
    /// The list (`solidcraft-feature-list` v1, see `crates/cam-sheet/FEATURE-LIST.md`).
    pub list: Value,
    /// How many rows, and how many need a person.
    pub rows: usize,
    pub needs_review: usize,
    pub unmatched: usize,
}

/// What `print.to_model` did: the print's rows put on the model as notes on its own annotation
/// plane, each read "from print, not OK'd" (cam-plan "Print callouts onto the model", piece 1).
#[derive(Debug, Serialize, JsonSchema)]
pub struct PrintToModel {
    /// The annotation plane that holds the print's notes, and its name (`Print <part> Rev <rev>`).
    pub plane: u64,
    pub plane_name: String,
    /// The notes put on, one a row, in balloon order: `{number, note}`.
    pub notes: Vec<PrintNote>,
    /// Notes taken off first: the plane's notes from an earlier run on the same print.
    pub replaced: usize,
    /// Rows not put on the model, with why (nothing on the model matched, or a note or GD&T
    /// frame not tied to a face): they stay in the feature list.
    pub left_off: Vec<PrintLeftOff>,
    /// The design already has this part and revision from a print with another SHA-256: this is
    /// a changed print, on a plane of its own (its name ends with the new SHA-256's first 8).
    pub changed_print: bool,
}

/// One row's note.
#[derive(Debug, Serialize, JsonSchema)]
pub struct PrintNote {
    /// The balloon number (`F<n>`).
    pub number: u32,
    pub note: u64,
    pub text: String,
}

/// A row left off the model.
#[derive(Debug, Serialize, JsonSchema)]
pub struct PrintLeftOff {
    pub number: u32,
    pub why: String,
}

/// `print.accept`: rows of a print put on the model (`print.to_model`) that a person OK'd, each
/// turned from its note into a driven, toleranced dimension on an annotation plane (cam-plan
/// "Print callouts onto the model", piece 2).
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(deny_unknown_fields)]
pub struct PrintAcceptParams {
    /// The print's annotation plane, as `print.to_model` named it.
    pub plane: u64,
    /// The rows to accept, each by its balloon number.
    #[serde(default)]
    pub rows: Vec<AcceptRow>,
    /// Also every row the match confirmed (one size fits, inside its limits, with a tolerance):
    /// "Accept all". Rows outside their limits, with more than one fitting size, or with no
    /// tolerance are never taken this way.
    #[serde(default)]
    pub confirmed: bool,
}

/// One row a person accepts.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(deny_unknown_fields)]
pub struct AcceptRow {
    /// The balloon number (`F<n>`).
    pub number: u32,
    /// Which of the row's fitting sizes (0 = the best), when more than one fits.
    #[serde(default)]
    pub pick: Option<usize>,
    /// The person saw that the model is outside the print's limits and keeps the row anyway.
    #[serde(default)]
    pub outside_ok: bool,
    /// A tolerance typed by the person, model mm: `+plus_mm / -minus_mm` (minus as a size,
    /// 0.1 for -0.1). Replaces the print's and the title block's.
    #[serde(default)]
    pub plus_mm: Option<f64>,
    #[serde(default)]
    pub minus_mm: Option<f64>,
}

/// What `print.accept` did.
#[derive(Debug, Serialize, JsonSchema)]
pub struct PrintAccepted {
    /// The rows now on the model as dimensions.
    pub accepted: Vec<AcceptedRow>,
    /// The rows asked for that were not accepted, with why (they keep their note).
    pub left: Vec<PrintLeftOff>,
}

/// One accepted row.
#[derive(Debug, Serialize, JsonSchema)]
pub struct AcceptedRow {
    pub number: u32,
    /// The annotation plane its dimension is on (the print's, or one made facing the top or the
    /// right for a size the print's plane sees edge-on).
    pub plane: u64,
    /// The dimension's constraint id on that plane.
    pub dimension: String,
    /// `print`, `title_block` or `typed`.
    pub tolerance_from: String,
    /// The model's value and the print's, model mm: an outside row is accepted only alone, and
    /// shows both.
    pub model_mm: f64,
    pub print_mm: Option<f64>,
}
