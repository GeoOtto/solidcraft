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
