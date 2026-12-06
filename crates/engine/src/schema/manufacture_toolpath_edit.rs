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

/// Look at one move of an operation's current toolpath, as picked in the view.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct InspectParams {
    /// The operation's id.
    pub operation: String,
    /// The move's index in the toolpath's moves (a drawn path's `moves` gives it for each point).
    #[serde(rename = "move")]
    pub index: usize,
    /// Where it was picked, in design coordinates: on an arc, the distance to the part is
    /// measured from the arc's point nearest it (else from the arc's middle).
    #[serde(default)]
    pub at: Option<[f64; 3]>,
}

/// How far a picked move is from the part.
#[derive(Debug, Serialize, JsonSchema)]
pub struct PartDistance {
    /// The least distance from the tool tip's path along the move to the part bodies' exact
    /// faces, mm (0 where it touches or runs inside).
    pub distance: f64,
    /// The nearest point on the move and on the part, design coordinates.
    pub on_move: [f64; 3],
    pub on_part: [f64; 3],
    /// The part body it is nearest.
    pub body: String,
}

/// The result of `cam.toolpath.inspect`.
#[derive(Debug, Serialize, JsonSchema)]
pub struct InspectResult {
    pub operation: String,
    /// The operation's name and its tool (id, T number, diameter mm).
    pub name: String,
    pub tool: String,
    pub tool_number: u32,
    pub tool_diameter: f64,
    #[serde(rename = "move")]
    pub index: usize,
    /// `rapid`, `feed`, `arc`, `cycle` or `engrave`.
    pub kind: String,
    /// mm/min; 0 for a rapid.
    pub feed: f64,
    /// Where the move starts and ends, in the toolpath's frame (the setup's WCS, or a 3+2
    /// operation's work plane), mm.
    pub start: [f64; 3],
    pub end: [f64; 3],
    /// The pass holding it (the index `cam.toolpath.passes` lists it at) and its moves
    /// `[first, after last)`; none for a link between passes.
    pub pass: Option<usize>,
    pub pass_moves: Option<[usize; 2]>,
    /// Every move of the toolpath, `[0, n)`, for picking it whole.
    pub moves: usize,
    /// None when the setup names no part body or the part is a mesh.
    pub part: Option<PartDistance>,
}
