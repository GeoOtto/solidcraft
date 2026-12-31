//! Typed contracts for the toolpath commands: `cam.operation.generate`, `cam.toolpath` and
//! `cam.geometry.measure`. Toolpaths are the shared CAM model's JSON (`solidcraft-cam-model`).

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Generate the toolpath of one operation, or of every operation of a setup that is not
/// suppressed. Give exactly one of `operation` and `setup`.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct GenerateParams {
    /// One operation's id.
    #[serde(default)]
    pub operation: Option<String>,
    /// A setup's id: every operation in it that is not suppressed, in program order.
    #[serde(default)]
    pub setup: Option<String>,
    /// With `operation`: also the later rest roughing that starts from what it leaves (it is out
    /// of date once the operation changes). Their failures are listed, not refused.
    #[serde(default)]
    pub dependents: bool,
    /// With `operation`: more operations generated with it, all in the program's order. A failure
    /// is then listed, not refused.
    #[serde(default)]
    pub also: Vec<String>,
}

/// Read one operation's generated toolpath.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct ToolpathParams {
    /// The operation's id.
    pub operation: String,
    /// Include the moves (true by default); false gives the statistics alone.
    #[serde(default)]
    pub moves: Option<bool>,
}

/// Measure design geometry named the way operations name it, in a setup's WCS.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct MeasureParams {
    /// The setup whose WCS the heights are in, and whose part bodies a bare name is looked up on.
    pub setup: String,
    /// Faces, edges or holes as operations store them: `<body>::<name>`, or a bare name found on
    /// the setup's part bodies.
    #[serde(default)]
    pub refs: Vec<String>,
    /// A 3+2 operation's work plane (origin, X and Z in the setup's WCS, as the operation stores
    /// it): heights are then along its Z, and the stock's are left out.
    #[serde(default)]
    pub work_plane: Option<WorkPlaneParams>,
    /// Also answer `clear`: what an operation's clearance and retract must stand over. Reads the
    /// fixture library and may simulate the operations before it, so it can take a while.
    #[serde(default)]
    pub clear: bool,
    /// With `clear`: the operation of this setup it is asked for; left out, one after all of them.
    #[serde(default)]
    pub before: Option<String>,
    /// With `clear`: the fixtures (their names in the setup) the operation does not keep off. They
    /// count for the clearance only.
    #[serde(default)]
    pub fixtures_ignored: Vec<String>,
    /// A cutter's ball or corner radius (mm; 0 for a flat one): also answer each face's `tip_low`.
    #[serde(default)]
    pub tip_radius: Option<f64>,
}

/// A tilted work plane in a setup's WCS.
#[derive(Clone, Copy, Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct WorkPlaneParams {
    pub origin: [f64; 3],
    pub x_axis: [f64; 3],
    pub z_axis: [f64; 3],
}

/// A toolpath's figures (mm, mm/min, seconds).
#[derive(Clone, Debug, Default, PartialEq, Serialize, JsonSchema)]
pub struct ToolpathStats {
    /// Moves in the toolpath, sections included.
    pub moves: usize,
    /// Length moved at feed, arcs measured along the arc (helices included), mm.
    pub cutting_length: f64,
    /// Length moved at rapid, mm.
    pub rapid_length: f64,
    /// Holes drilled by canned cycles.
    pub holes: usize,
    /// Time at feed (cutting length over each move's feed, cycles counted down and back), s.
    /// Rapids are left out: their time depends on the machine.
    pub feed_time_s: f64,
    /// The lowest and highest Z the tool tip reaches, in the toolpath's frame.
    pub z_min: f64,
    pub z_max: f64,
    /// How long the toolpath took to make, s (the stock its earlier operations leave included,
    /// for a rest operation). A toolpath taken again from the session's toolpaths keeps the time
    /// it was made in.
    pub generate_time_s: f64,
}

/// One generated operation in the result of `cam.operation.generate`.
#[derive(Debug, Serialize, JsonSchema)]
pub struct Generated {
    pub operation: String,
    /// Taken from the session's toolpaths unchanged (nothing it depends on changed).
    pub reused: bool,
    /// Hand edits turned on for the operation (`cam.toolpath.edit.*`), applied to the toolpath
    /// after the strategy made it. Zero: the toolpath is the strategy's own.
    pub edits: usize,
    pub stats: ToolpathStats,
    /// What the strategy reported about the toolpath (places over a limit it was given, or left
    /// uncut), each at a point in the toolpath's frame like its moves. Empty when there is
    /// nothing to say. The toolpath is made either way.
    #[schemars(with = "Vec<serde_json::Value>")]
    pub findings: Vec<solidcraft_doc::manufacture::model::Finding>,
}

/// An operation whose toolpath could not be made, and why.
#[derive(Debug, Serialize, JsonSchema)]
pub struct GenerateFailure {
    pub operation: String,
    pub error: String,
}

/// The result of `cam.operation.generate`.
#[derive(Debug, Serialize, JsonSchema)]
pub struct GenerateResult {
    pub generated: Vec<Generated>,
    /// Only for a whole setup: the operations that failed. A single operation that fails fails
    /// the command.
    pub failed: Vec<GenerateFailure>,
}

/// The result of `cam.toolpath`.
#[derive(Debug, Serialize, JsonSchema)]
pub struct ToolpathResult {
    pub operation: String,
    pub stats: ToolpathStats,
    /// The CAM model's `Toolpath` (`{operation, tool, spindle_rpm, coolant, work_plane, moves}`),
    /// moves left empty when `moves` was false.
    #[schemars(with = "Value")]
    pub toolpath: Value,
}

/// What a measured reference is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MeasuredKind {
    Plane,
    Cylinder,
    Edge,
    Other,
}

/// One measured reference, heights in the setup's WCS (mm).
#[derive(Debug, Serialize, JsonSchema)]
pub struct MeasuredItem {
    #[serde(rename = "ref")]
    pub reference: String,
    pub kind: MeasuredKind,
    pub z_min: f64,
    pub z_max: f64,
    /// A cylinder's diameter.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub diameter: Option<f64>,
    /// Asked with `tip_radius`: how low that tool's tip goes to touch the whole face from above. A
    /// round end touches a slope above its tip, so this is under a sloped face's `z_min`. Left out
    /// for an edge, and for a face that can't be read or reached.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tip_low: Option<f64>,
}

/// The result of `cam.geometry.measure`.
#[derive(Debug, Serialize, JsonSchema)]
pub struct MeasureResult {
    pub items: Vec<MeasuredItem>,
    /// The highest point of the setup's part bodies in its WCS (or the work plane); null without
    /// part bodies. Measured on their exact boxes' corners, so it can lie above a tilted part.
    pub part_top: Option<f64>,
    /// The lowest point of the setup's part bodies, measured the same way; null without part
    /// bodies. A new 3D operation cuts down to it when nothing lower is picked.
    pub part_bottom: Option<f64>,
    /// The stock's top and bottom in the WCS; null for stock given as a body or an earlier setup,
    /// and when measured in a work plane.
    pub stock_top: Option<f64>,
    pub stock_bottom: Option<f64>,
    /// Asked for with `clear`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub clear: Option<ClearHeights>,
}

/// What stands highest along an operation's tool (mm, in the frame its heights are in), for its
/// clearance and retract to go over.
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
pub struct ClearHeights {
    /// Over everything: the part, the raw stock and every fixture. Null when nothing can be read.
    pub clearance: Option<Highest>,
    /// Over the part, the fixtures the operation keeps off, and the stock the operations before it
    /// left (the raw stock where that can't be told: `stock`).
    pub retract: Option<Highest>,
    pub stock: StockRead,
    /// The part's highest point.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub part_top: Option<f64>,
    /// Where the stock stands at the operation: as the ones before it left it, else the raw
    /// stock's top (`stock`; also where a fixture stands over the raw stock, which is not cut to
    /// find out). The part's top where none of it is left over the part.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stock_top: Option<f64>,
    /// The highest the stock the operations before it left stands inside what is picked (`picks`), clear of
    /// its walls: where a pocket there really starts. Left out where nothing picked closes, nothing was
    /// cut before it, or that stock can't be read.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub picked_top: Option<f64>,
    /// The highest fixture the operation ignores, when it stands over the retract's own height.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ignored: Option<Highest>,
    /// What could not be read, with why. The heights hold the rest.
    pub unread: Vec<NotRead>,
    /// The fixtures the heights are over where they are drawn, which is a guess, with why.
    pub guessed: Vec<NotRead>,
}

/// The highest thing over an operation.
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
pub struct Highest {
    pub top: f64,
    pub by: StandsHighest,
    /// The fixture's name in the setup.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fixture: Option<String>,
    /// The fixture's name in the library.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fixture_name: Option<String>,
    /// The least height the toolpath itself is lifted to over the fixtures.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub at_least: Option<f64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum StandsHighest {
    Part,
    Stock,
    Fixture,
}

/// Which stock the retract is over.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum StockRead {
    /// What the operations before it left.
    Left,
    /// The raw stock: nothing is cut before it.
    Raw,
    /// The raw stock, because an operation before it has no current toolpath, or could not be
    /// simulated.
    RawForNow,
    /// None could be read.
    Unread,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, JsonSchema)]
pub struct NotRead {
    pub name: String,
    pub why: String,
}

/// Set the saved heights of operations with height references to what the references give now.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct ResolveHeightsParams {
    /// Only this setup's operations.
    #[serde(default)]
    pub setup: Option<String>,
    /// Only this operation.
    #[serde(default)]
    pub operation: Option<String>,
}

/// The result of `cam.operation.resolve_heights`.
#[derive(Debug, Serialize, JsonSchema)]
pub struct HeightsResolved {
    /// The operations whose saved heights changed.
    pub changed: Vec<String>,
    /// The operations a height of which could not be resolved: their last heights are kept.
    pub unresolved: Vec<UnresolvedHeightItem>,
}

/// A height that could not be resolved.
#[derive(Debug, Serialize, JsonSchema)]
pub struct UnresolvedHeightItem {
    pub operation: String,
    /// `top`, `bottom`, `clearance` or `retract`.
    pub height: String,
    /// Why, in plain words.
    pub why: String,
}
