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
    /// Measure the tool's clearance from the part (default true). The view leaves it out and
    /// measures it beside the window, as it can take a while on a big part.
    #[serde(default)]
    pub part: Option<bool>,
}

/// How far the tool is from the part along a picked move.
#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct PartDistance {
    /// The least signed distance from the tool's cutting part (grown by the operation's stock to
    /// leave on a feed move) to the part bodies' exact faces over the whole move, mm: the
    /// clearance. Negative when the tool goes into the part (by that much); about 0 where it
    /// touches, as a finishing pass on its wall does (to within `resolution`).
    pub clearance: f64,
    /// How finely it was measured, mm: the clearance is at most this above the true one (the
    /// search's resolution on the tool plus half the step between the poses checked), and at most
    /// this below it (where the part is measured on facets, which stand off its faces).
    pub resolution: f64,
    /// Whether the clearance is only "at least this" (measured no further than this out).
    pub at_least: bool,
    /// The stock to leave the tool was grown by (radially and along its axis), mm: the clearance
    /// is from the part plus this much stock. 0 on a rapid, which is measured from the part
    /// itself.
    pub radial_stock: f64,
    pub axial_stock: f64,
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
    /// `rapid`, `feed`, `arc`, `cycle`, `engrave`, `section`, `probe_move`, `probe`, `manual` (a Manual NC entry) or `compensation`.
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
    /// None when the setup names no part body, when asked without it (`part: false`), or when it
    /// could not be measured (then `part_error` says why).
    pub part: Option<PartDistance>,
    /// Why the clearance could not be measured (a part body missing from the design, the part's
    /// faces or the tool not readable by the check); never set with `part`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub part_error: Option<String>,
}
