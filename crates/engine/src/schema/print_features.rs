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
