//! Typed contracts for `cam.shop_defaults` and `cam.shop_defaults.save`: the shop's starting
//! values for new operations, in `shop-defaults.json` beside the tool libraries.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Read the shop defaults file.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct ShopDefaultsParams {
    /// The tool library folder holding `shop-defaults.json`.
    pub folder: String,
}

/// The values to start new operations with (the built-ins where the file has none or a bad one),
/// the file's bad values with why, whether a newer build wrote it, and the SHA-256 of the file as
/// read (`null`: no file yet), which a save hands back.
#[derive(Debug, Serialize, JsonSchema)]
pub struct ShopDefaults {
    pub found: bool,
    #[schemars(with = "Value")]
    pub defaults: Value,
    #[schemars(with = "Vec<Value>")]
    pub bad: Vec<Value>,
    pub newer: bool,
    pub sha256: Option<String>,
}

/// Write the shop defaults file.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct ShopDefaultsSaveParams {
    /// The tool library folder.
    pub folder: String,
    /// Every value (mm, degrees, mm/min, seconds), as `cam.shop_defaults` gives them.
    #[schemars(with = "Value")]
    pub defaults: Value,
    /// The SHA-256 `cam.shop_defaults` gave (`null`: there was no file): the save is refused if
    /// the file changed since, so another PC's save is never overwritten.
    pub base: Option<String>,
}

/// The SHA-256 of the file as written.
#[derive(Debug, Serialize, JsonSchema)]
pub struct ShopDefaultsSaved {
    pub sha256: String,
}
