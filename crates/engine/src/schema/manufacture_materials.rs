//! Typed contract for `cam.materials`: the work materials in the shop's materials file.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// List the materials in the shop's materials file.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct CamMaterialsParams {
    /// The folder holding `materials.json` (beside the tool libraries).
    pub folder: String,
}

/// The materials by name, each `{id, name, group?, aliases}`, and the ones left out with why.
/// `found` is false when the folder has no materials file.
#[derive(Debug, Serialize, JsonSchema)]
pub struct CamMaterials {
    pub found: bool,
    #[schemars(with = "Vec<Value>")]
    pub materials: Vec<Value>,
    pub problems: Vec<String>,
}
