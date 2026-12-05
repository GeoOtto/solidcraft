//! Typed contracts for the toolpath editing commands: `cam.toolpath.passes` and
//! `cam.toolpath.edit.add|update|delete|move`. Edits are the shared CAM model's `ToolpathEdit`
//! JSON (`solidcraft-cam-model`), kept on the operation and applied again after every generate.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// List the passes of an operation's current toolpath (edits applied), each as the reference an
/// edit names it by.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct PassesParams {
    /// The operation's id.
    pub operation: String,
}

/// Add an edit at the end of an operation's edits.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct EditAddParams {
    /// The operation's id.
    pub operation: String,
    /// The edit, as the CAM model writes it (`{"edit": "trim", ...}`), without `id` or `on`.
    #[schemars(with = "Value")]
    pub edit: Value,
    /// Whether the edit is applied (true by default).
    #[serde(default)]
    pub on: Option<bool>,
}

/// Turn an edit on or off, or replace what it does.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct EditUpdateParams {
    /// The operation's id.
    pub operation: String,
    /// The edit's id.
    pub edit: String,
    #[serde(default)]
    pub on: Option<bool>,
    /// What the edit does now, as in `cam.toolpath.edit.add`.
    #[serde(default)]
    #[schemars(with = "Option<Value>")]
    pub kind: Option<Value>,
}

/// Name one edit of an operation.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct EditRefParams {
    /// The operation's id.
    pub operation: String,
    /// The edit's id.
    pub edit: String,
}

/// Move an edit in the order edits are applied.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct EditMoveParams {
    /// The operation's id.
    pub operation: String,
    /// The edit's id.
    pub edit: String,
    /// The edit it goes before; none puts it last.
    #[serde(default)]
    pub before: Option<String>,
}

/// The result of `cam.toolpath.passes`.
#[derive(Debug, Serialize, JsonSchema)]
pub struct PassesResult {
    pub operation: String,
    /// One CAM model `PassRef` (`{index, start, end, z, length}`) per pass, in order.
    #[schemars(with = "Vec<Value>")]
    pub passes: Vec<Value>,
}

/// The result of an edit command.
#[derive(Debug, Serialize, JsonSchema)]
pub struct EditResult {
    pub operation: String,
    /// The edit's id (a new one for `cam.toolpath.edit.add`).
    pub edit: String,
}
