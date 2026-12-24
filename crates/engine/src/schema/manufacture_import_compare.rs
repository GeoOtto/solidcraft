//! Typed contract for `cam.operation.compare_import`: how an operation rebuilt from an imported
//! job cuts compared with the original imported toolpath kept beside it.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Compare a rebuilt operation's cut with its original's, and keep the result on the operation.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct CompareImportParams {
    /// The rebuilt operation's id.
    pub operation: String,
}

/// What the compare found, in mm.
#[derive(Debug, Serialize, JsonSchema)]
pub struct ImportCompared {
    pub operation: String,
    /// Most the rebuilt operation cuts deeper or wider than the original.
    pub deeper: f64,
    /// Most it leaves above what the original left.
    pub leaves: f64,
    /// The grid the two were compared on.
    pub cell: f64,
    /// Both within the tolerance, on a grid finer than it.
    pub within_tolerance: bool,
    /// How the stock before it was read, when there is something to say (a body read slowly on
    /// its exact faces).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
}
