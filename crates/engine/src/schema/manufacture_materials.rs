//! Typed contract for `cam.materials`: the work materials a setup can pick.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// List the work materials: the shop's own, then the common ones.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct CamMaterialsParams {
    /// The folder that may hold the shop's `materials.json` (beside the tool libraries). Empty: the
    /// common materials only.
    #[serde(default)]
    pub folder: String,
}

/// The shop's materials by name, then the common ones its file doesn't name, each
/// `{id, name, group?, aliases}`, and the ones of the file left out with why.
/// `found` is false when the folder has no materials file.
#[derive(Debug, Serialize, JsonSchema)]
pub struct CamMaterials {
    pub found: bool,
    #[schemars(with = "Vec<Value>")]
    pub materials: Vec<Value>,
    pub problems: Vec<String>,
}
