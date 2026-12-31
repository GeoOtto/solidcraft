//! SolidCraft CAM: imported jobs.
//!
//! A shop's exporter (outside this repository, one per source program) writes a job as a folder:
//! `job.json` in the format `solidcraft-cam-job/1`, one moves file per operation, and the part's
//! model. This crate reads that folder ([`read`]) into setups, tools and operations whose
//! strategy is [`Strategy::Locked`]: the source's own moves, never regenerated and never trusted
//! (plan `cam-plan/Plan - Imported jobs and locked toolpaths (2026-12-07).md`, the contract in
//! `cam-plan/INTERFACES.md`). It reads no other CAM product's format, and nothing it reads decides
//! anything by a source program's name: the `source` texts are shown, never parsed.
//!
//! The full format, for exporter authors, is `FORMAT.md` beside this crate. In short:
//!
//! - `units`: `"inch"` or `"mm"`, for every length, point and feed in `job.json` and the moves
//!   files. Tools are the exception: `tools` lists each tool exactly as a
//!   `solidcraft-tool-library/1` file holds it (millimetres and radians), and operations name one
//!   by its `id`.
//! - Each operation states `point` (`"tip"` or `"centre"`: whether its moves place the tool's
//!   bottom centre or the centre of its corner radius), `compensation` and, under the control's
//!   comp, `comp_side`, and `spindle` (`"cw"` or `"ccw"`). None of them has a default.
//! - Setups give their WCS origin and axes in the model's coordinates; a setup's `stock` box and
//!   an operation's `work_plane` are in that setup's WCS.
//! - A moves file is a JSON list of moves as `cam_model::Move` holds them (`rapid`, `linear`,
//!   `arc`, `cycle` only), in the setup's frame (or the operation's work plane), with feeds per
//!   minute in the folder's units. The first move is a rapid.
//!
//! A job never carries a part check: every operation reads with `checked: None` and `model:
//! None`, whatever the folder says, and only the engine records a check, after a pass in its own
//! session. A source's stated stock to leave is kept only as display text in `settings`.
//!
//! An operation may also carry a `rebuild` block ([`Rebuild`]): the source operation in Millmold's
//! own terms (strategy kind, heights, step-downs, picks in model coordinates), mapped by the
//! exporter, for the caller to rebuild as a live operation beside the locked one (plan
//! `cam-plan/Plan - Rebuilt SurfCAM operations (2026-12-09).md`). A block that can't be read
//! leaves the operation locked only, and the report says why.
//!
//! Setup-level additions (plan `cam-plan/Plan - Fusion migration (2026-12-10).md`, step 3), all
//! optional so an older folder reads as before:
//!
//! - `bodies` (job): the model's bodies by name, each with its `role` (`part`, `stock`,
//!   `fixture`, `other`) and a free-text `source` (where the exporter's program had it from,
//!   shown only). A setup's `part_bodies`, `fixture_bodies` and a `body` stock name only these.
//! - A setup's `stock` is a plain box (`min`, `max`) as before, or one of: `{"kind": "box"}`;
//!   `{"kind": "relative_box", "min", "max", "rule"}` (the box the source computed, with its rule
//!   kept as a note, never worked out again here); `{"kind": "cylinder", "center", "radius",
//!   "z_min", "z_max"}`; `{"kind": "body", "body"}`; `{"kind": "preceding_setup", "setup"}` (an
//!   earlier setup of the job: the caller uses that setup's in-process stock).
//! - A setup's `op_number`, `machine` (one of the shop's Millmold machine ids, mapped by the
//!   exporter through an exact table; the caller checks it exists), `part_bodies`,
//!   `fixture_bodies`, and `fixtures`: fixtures from Millmold's fixture library, each `library`
//!   (the library's id, mapped by the exporter through an exact table) and the `body` of the model
//!   it stands for, if any.
//! - An operation's `suppressed`, `optional` and `protected` marks (default false), and its
//!   `toolpath`: `"current"` (the default) or `"out_of_date"`. An out-of-date operation's moves were
//!   never brought over (`moves` left out): it needs a `rebuild` block, and the caller makes the
//!   rebuilt operation only, never a locked one.
//! - `programs` (job): the source's programs, each `name`, `number`, `comment` and the
//!   `operations` (ids) it held, kept for the setup sheet and shown only; Millmold's own program
//!   rules decide the posted programs.
//!
//! Every folder is hostile input: a whole-job problem refuses the job; an operation's problem
//! refuses that operation, names why in the report, and the rest still import. Nothing panics.
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]
#![forbid(unsafe_code)]

mod files;
mod moves;
mod rebuild;

use std::collections::{BTreeMap, BTreeSet};

use serde::Deserialize;
use sha2::{Digest, Sha256};
use solidcraft_cam_model::{
    Compensation, Coolant, FeedsSource, LockedToolpath, Move, MultiAxisStrategy, Operation, OperationKind, Side, Stock, Strategy, Tool, Vec3, Wcs,
    WorkOffset,
};

pub use files::{BundleFiles, FolderBundle, MemoryBundle, file_in};
pub use rebuild::{
    Boundary, BoundaryTool, HeightLevel, HeightSource, HeightSources, MAX_CURVE_POINTS, MAX_FACE_SAMPLES, MAX_GAPS, MAX_PICKS, PickCurve, PickHole,
    Rebuild, RebuildHeights, RebuildKind, StepoverAt, SurfaceMode, SurfacePick,
};

/// The format tag `job.json` must carry.
pub const FORMAT: &str = "solidcraft-cam-job/1";
/// The file in a job's folder that says what the job is.
pub const JOB_FILE: &str = "job.json";
/// Largest `job.json` read, bytes.
pub const MAX_JOB_BYTES: u64 = 16 * 1024 * 1024;
/// Most moves one operation's file may hold (as `doc::manufacture::MAX_LOCKED_MOVES`).
pub const MAX_LOCKED_MOVES: usize = 2_000_000;
/// Largest moves file, bytes (as `doc::manufacture::MAX_LOCKED_ITEM_BYTES`).
pub const MAX_MOVES_BYTES: u64 = 64 * 1024 * 1024;
/// Largest total of every moves file of one job, bytes (as `doc::manufacture::MAX_LOCKED_TOTAL_BYTES`).
pub const MAX_JOB_MOVES_BYTES: u64 = 512 * 1024 * 1024;
/// Most setups, tools and operations a job may hold (as the design's own limits).
pub const MAX_SETUPS: usize = 200;
pub const MAX_TOOLS: usize = 5000;
pub const MAX_OPERATIONS: usize = 500;
/// Longest id or name, characters.
pub const MAX_NAME_CHARS: usize = 200;
/// Longest `source` text, characters.
pub const MAX_SOURCE_CHARS: usize = 2000;
/// Longest reason kept for a toolpath that came in as moves only, in characters.
pub const MAX_LOCKED_REASON_CHARS: usize = 300;
/// Largest coordinate, mm.
pub const MAX_LENGTH: f64 = 100_000.0;
/// Largest feed, mm/min, and spindle speed, rpm.
pub const MAX_RATE: f64 = 1_000_000.0;
/// Most bodies, programs and fixtures a job may list.
pub const MAX_BODIES: usize = 5000;
pub const MAX_PROGRAMS: usize = 500;
pub const MAX_FIXTURES: usize = 200;
/// Largest op and program number.
pub const MAX_OP_NUMBER: u32 = 9999;
pub const MAX_PROGRAM_NUMBER: u32 = 99_999;

/// Why a job could not be read at all.
#[derive(Clone, Debug, PartialEq)]
pub struct Refusal(pub String);

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Refusal {}

fn refuse<T>(why: impl Into<String>) -> Result<T, Refusal> {
    Err(Refusal(why.into()))
}

/// One line of the import report, for the person.
#[derive(Clone, Debug, PartialEq)]
pub enum Note {
    /// An operation was left out; the rest imported.
    OperationRefused { operation: String, why: String },
    /// The exporter left an operation out of the job, and says why.
    NotExported { operation: String, why: String },
    /// A tool was left out (with every operation that used it).
    ToolRefused { tool: String, why: String },
    /// A tool came in with something in it to check.
    ToolCheck { tool: String, why: String },
    /// A tool came with no holder: the part check can't prove the holder clear until one is set.
    NoHolder { tool: String },
    /// A setup came with no stock: its imported toolpaths stay "not checked" until stock is set and
    /// the part check is run.
    NoStock { setup: String },
    /// An operation's `rebuild` block could not be read: it imported as a locked toolpath only.
    RebuildRefused { operation: String, why: String },
    /// The job gives no rebuild block for the operation, and says why.
    LockedReason { operation: String, why: String },
    /// How many operations have no rebuild block and no reason from the job: each says so itself.
    NoSettings { count: usize },
    /// A setup's stock is the box the source worked out by `rule`: it is used as given.
    StockRule { setup: String, rule: String },
    /// The source's toolpath was out of date: its moves were not brought over, so the rebuilt
    /// operation can't be compared with it.
    OutOfDate { operation: String },
    /// A program named an operation that is not in the job (or was left out).
    ProgramOperationMissing { program: String, operation: String },
}

impl std::fmt::Display for Note {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Note::OperationRefused { operation, why } => write!(f, "{operation} was not imported: {why}"),
            Note::NotExported { operation, why } if why.is_empty() => write!(f, "{operation} was left out by the export"),
            Note::NotExported { operation, why } => write!(f, "{operation} was left out by the export: {why}"),
            Note::ToolRefused { tool, why } => write!(f, "Tool {tool} was not imported: {why}"),
            Note::ToolCheck { tool, why } => write!(f, "Tool {tool}: {why}"),
            Note::NoHolder { tool } => write!(f, "Tool {tool} has no holder: set one before the part check"),
            Note::NoStock { setup } => write!(f, "Setup {setup} has no stock: set the stock before the part check"),
            Note::RebuildRefused { operation, why } => {
                write!(f, "{operation} came in as an imported toolpath only, not rebuilt: {why}")
            }
            Note::LockedReason { operation, why } => write!(f, "{operation} came in as an imported toolpath only: {why}"),
            Note::NoSettings { count: 1 } => write!(f, "1 toolpath can't be edited: {NO_SETTINGS}"),
            Note::NoSettings { count } => write!(f, "{count} toolpaths can't be edited: {NO_SETTINGS}"),
            Note::StockRule { setup, rule } => {
                write!(f, "Setup {setup}: the stock is the box the other program worked out ({rule}); check it fits")
            }
            Note::OutOfDate { operation } => {
                write!(f, "{operation}: its moves were out of date in the other program, so it can't be compared")
            }
            Note::ProgramOperationMissing { program, operation } => {
                write!(f, "Program {program} named {operation}, which did not come in")
            }
        }
    }
}

/// A setup of the job, in design (model) coordinates and millimetres.
#[derive(Clone, Debug, PartialEq)]
pub struct ImportedSetup {
    pub id: String,
    pub name: String,
    pub wcs: Wcs,
    /// The stock (a box or cylinder in WCS coordinates, a body, or an earlier setup's), or
    /// `None` when the source gave none.
    pub stock: Option<Stock>,
    pub op_number: Option<u32>,
    /// A Millmold machine id, as the exporter mapped it; not checked to exist here.
    pub machine: Option<String>,
    /// Body names from the job's `bodies`.
    pub part_bodies: Vec<String>,
    /// Which placement of its part body the setup's part is, from 1 in the model file's order.
    /// `None` when the job doesn't say: the first, said when there are several.
    pub part_placement: Option<u32>,
    pub fixture_bodies: Vec<String>,
    /// Library fixtures, as the exporter mapped them; not checked to exist here.
    pub fixtures: Vec<ImportedFixture>,
}

/// A fixture from Millmold's fixture library that a setup uses.
#[derive(Clone, Debug, PartialEq)]
pub struct ImportedFixture {
    /// The fixture library's id, matched exactly (ignoring case) by the caller.
    pub library: String,
    /// The model body it stands for, if any (from the job's `bodies`).
    pub body: Option<String>,
}

/// A body of the job's model, as the exporter named it.
#[derive(Clone, Debug, PartialEq)]
pub struct ImportedBody {
    pub name: String,
    pub role: BodyRole,
    /// Where the source program had it from: shown, never parsed.
    pub source: String,
}

/// What a body of the model is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BodyRole {
    Part,
    Stock,
    Fixture,
    Other,
}

/// One of the source's programs, kept for the setup sheet and shown only.
#[derive(Clone, Debug, PartialEq)]
pub struct ImportedProgram {
    pub name: String,
    pub number: Option<u32>,
    pub comment: String,
    /// Ids of the job's operations it held, in order (only those that came in).
    pub operations: Vec<String>,
}

/// An operation of the job: a locked toolpath and the moves it names.
#[derive(Clone, Debug, PartialEq)]
pub struct ImportedOperation {
    /// The setup's id.
    pub setup: String,
    /// Its strategy is `Locked`, with `moves` = [`ImportedOperation::key`], the hash, count and
    /// bounds of `bytes`, `model: None` (the caller sets it once the model is imported) and
    /// `checked: None`.
    pub operation: Operation,
    /// The moves: tool tip, millimetres, mm/min, in the operation's frame.
    pub moves: Vec<Move>,
    /// `moves` as stored (JSON), which `moves_hash` is the SHA-256 of.
    pub bytes: Vec<u8>,
    /// What the source stated about the operation's settings, shown read-only; never decides.
    pub settings: serde_json::Map<String, serde_json::Value>,
    /// What the exporter says the operation is in Millmold's terms, for the caller to rebuild it
    /// as a live operation beside the locked one; `None` when the job gave none (or it could not
    /// be read, which the report says).
    pub rebuild: Option<Rebuild>,
    /// The source's optional and protected marks, shown only (suppressed is on `operation`).
    pub optional: bool,
    pub protected: bool,
    /// The source's toolpath was out of date: `moves` and `bytes` are empty and `operation` must
    /// not be stored as a locked operation; only the rebuilt operation is made (there is always a
    /// `rebuild` block then).
    pub out_of_date: bool,
}

impl ImportedOperation {
    /// The stored item's key.
    pub fn key(&self) -> &str {
        match &self.operation.kind {
            OperationKind::ThreeAxis(Strategy::Locked(l))
            | OperationKind::Positional { strategy: Strategy::Locked(l), .. }
            | OperationKind::MultiAxis(MultiAxisStrategy::Locked(l)) => &l.moves,
            _ => "",
        }
    }
}

/// A job read from a folder.
#[derive(Clone, Debug, PartialEq)]
pub struct ImportedJob {
    /// The exporter's own words about where the job came from.
    pub source: String,
    /// The model file, relative to the folder, for the caller to import; `None` when none came.
    pub model: Option<String>,
    pub setups: Vec<ImportedSetup>,
    pub tools: Vec<Tool>,
    pub operations: Vec<ImportedOperation>,
    pub bodies: Vec<ImportedBody>,
    pub programs: Vec<ImportedProgram>,
    pub notes: Vec<Note>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Units {
    Inch,
    Mm,
}

impl Units {
    fn mm(self) -> f64 {
        match self {
            Units::Inch => 25.4,
            Units::Mm => 1.0,
        }
    }
}

#[derive(Deserialize)]
struct JobFile {
    format: String,
    units: Units,
    #[serde(default)]
    source: String,
    #[serde(default)]
    model: Option<String>,
    setups: Vec<SetupIn>,
    tools: Vec<serde_json::Value>,
    operations: Vec<serde_json::Value>,
    #[serde(default)]
    bodies: Vec<BodyIn>,
    #[serde(default)]
    programs: Vec<ProgramIn>,
    /// The exporter's own block: only its list of what it left out is read, and never trusted to
    /// have a shape.
    #[serde(default)]
    mmt: serde_json::Value,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BodyIn {
    name: String,
    role: BodyRole,
    #[serde(default)]
    source: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProgramIn {
    name: String,
    #[serde(default)]
    number: Option<u32>,
    #[serde(default)]
    comment: String,
    operations: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FixtureIn {
    library: String,
    #[serde(default)]
    body: Option<String>,
}

/// A setup's stock: a tagged kind, or a plain box as older folders give it.
#[derive(Deserialize)]
#[serde(untagged)]
enum StockIn {
    Kind(StockKindIn),
    Plain(BoxIn),
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum StockKindIn {
    Box { min: Vec3, max: Vec3 },
    RelativeBox { min: Vec3, max: Vec3, rule: String },
    Cylinder { center: Vec3, radius: f64, z_min: f64, z_max: f64 },
    Body { body: String },
    PrecedingSetup { setup: String },
}

/// A stock box, in the setup's WCS (as `Stock::Box`).
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BoxIn {
    min: Vec3,
    max: Vec3,
}

/// A setup: its WCS origin and axes in the model's coordinates (as `Wcs`).
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SetupIn {
    id: String,
    name: String,
    origin: Vec3,
    x_axis: Vec3,
    z_axis: Vec3,
    work_offset: String,
    stock: Option<StockIn>,
    #[serde(default)]
    op_number: Option<u32>,
    #[serde(default)]
    machine: Option<String>,
    #[serde(default)]
    part_bodies: Vec<String>,
    #[serde(default)]
    part_placement: Option<u32>,
    #[serde(default)]
    fixture_bodies: Vec<String>,
    #[serde(default)]
    fixtures: Vec<FixtureIn>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum ToolpathState {
    #[default]
    Current,
    OutOfDate,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Point {
    Tip,
    Centre,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Spindle {
    Cw,
    Ccw,
}

/// A 3+2 work plane, in the setup's WCS (as `OperationKind::Positional`); the moves are then in
/// this plane.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PlaneIn {
    origin: Vec3,
    x_axis: Vec3,
    z_axis: Vec3,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OpIn {
    id: String,
    name: String,
    setup: String,
    tool: String,
    spindle_rpm: f64,
    cutting_feed: f64,
    plunge_feed: f64,
    coolant: Coolant,
    compensation: Compensation,
    comp_side: Option<Side>,
    spindle: Spindle,
    point: Point,
    #[serde(default)]
    work_plane: Option<PlaneIn>,
    #[serde(default)]
    multi_axis: bool,
    #[serde(default)]
    moves: Option<String>,
    #[serde(default)]
    suppressed: bool,
    #[serde(default)]
    optional: bool,
    #[serde(default)]
    protected: bool,
    #[serde(default)]
    toolpath: ToolpathState,
    #[serde(default)]
    source: String,
    #[serde(default)]
    settings: serde_json::Map<String, serde_json::Value>,
    #[serde(default)]
    rebuild: Option<serde_json::Value>,
}

/// Said of an operation with no rebuild block when the exporter gives no reason of its own.
pub const NO_SETTINGS: &str = "the export has its moves but no settings to make it again from";

/// The exporter's own reason for giving an operation no rebuild block: `locked_reason` in its
/// `settings`. Empty when it gave none.
fn locked_reason(settings: &serde_json::Map<String, serde_json::Value>) -> String {
    one_line(settings.get("locked_reason").and_then(serde_json::Value::as_str).unwrap_or_default())
}

/// `said` on one line, cut to [`MAX_LOCKED_REASON_CHARS`].
fn one_line(said: &str) -> String {
    said.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(MAX_LOCKED_REASON_CHARS).collect()
}

/// What the exporter says it left out of the job: `skipped_operations` in its own block. An entry
/// with neither a name nor an id is passed over.
fn not_exported(own: &serde_json::Value) -> impl Iterator<Item = Note> + '_ {
    let listed = own.get("skipped_operations").and_then(serde_json::Value::as_array).map(Vec::as_slice).unwrap_or_default();
    listed.iter().take(MAX_OPERATIONS).filter_map(|o| {
        let said = |key: &str| o.get(key).and_then(serde_json::Value::as_str).map(one_line).unwrap_or_default();
        let operation = [said("name"), said("id")].into_iter().find(|n| !n.is_empty())?;
        Some(Note::NotExported { operation, why: said("why") })
    })
}

fn locked_mut(kind: &mut OperationKind) -> Option<&mut LockedToolpath> {
    match kind {
        OperationKind::ThreeAxis(Strategy::Locked(l))
        | OperationKind::Positional { strategy: Strategy::Locked(l), .. }
        | OperationKind::MultiAxis(MultiAxisStrategy::Locked(l)) => Some(l),
        _ => None,
    }
}

fn name_ok(s: &str) -> bool {
    !s.trim().is_empty() && s.chars().count() <= MAX_NAME_CHARS
}

fn finite_point(p: &Vec3) -> bool {
    p.iter().all(|c| c.is_finite() && c.abs() <= MAX_LENGTH)
}

fn scaled(p: Vec3, k: f64) -> Vec3 {
    [p[0] * k, p[1] * k, p[2] * k]
}

fn norm(v: &Vec3) -> f64 {
    (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt()
}

fn dot(a: &Vec3, b: &Vec3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// Two unit axes at right angles, given as directions.
fn axes(what: &str, x: Vec3, z: Vec3) -> Result<(Vec3, Vec3), String> {
    let (nx, nz) = (norm(&x), norm(&z));
    if !(nx.is_finite() && nz.is_finite() && nx > 1e-9 && nz > 1e-9) {
        return Err(format!("{what}: its axes must be directions, not zero"));
    }
    let (x, z) = (scaled(x, 1.0 / nx), scaled(z, 1.0 / nz));
    if dot(&x, &z).abs() > 1e-6 {
        return Err(format!("{what}: its X and Z axes must be at right angles"));
    }
    Ok((x, z))
}

/// "G54" to "G59", "G154 P1" to "G154 P99" (or "G54.1 P1"...).
fn work_offset(s: &str) -> Option<WorkOffset> {
    let t: String = s.chars().filter(|c| !c.is_whitespace()).collect::<String>().to_ascii_uppercase();
    let o = if let Some(p) = t.strip_prefix("G154P").or_else(|| t.strip_prefix("G54.1P")) {
        WorkOffset::Extended { p: p.parse().ok()? }
    } else {
        WorkOffset::Standard { number: t.strip_prefix('G')?.parse().ok()? }
    };
    o.is_valid().then_some(o)
}

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

/// Reads a job folder. `files` gives the folder's files by relative path; [`FolderBundle`] reads
/// a folder on disk and refuses any path that leaves it.
pub fn read(files: &dyn BundleFiles) -> Result<ImportedJob, Refusal> {
    let bytes = files.read(JOB_FILE, MAX_JOB_BYTES).map_err(Refusal)?;
    let job: JobFile = serde_json::from_slice(&bytes).map_err(|e| Refusal(format!("job.json can't be read: {e}")))?;
    if job.format != FORMAT {
        return refuse(format!("job.json is format {:?}; this version reads {FORMAT}", job.format));
    }
    if job.source.chars().count() > MAX_SOURCE_CHARS {
        return refuse(format!("`source` is longer than {MAX_SOURCE_CHARS} characters"));
    }
    if job.setups.len() > MAX_SETUPS || job.tools.len() > MAX_TOOLS || job.operations.len() > MAX_OPERATIONS {
        return refuse(format!("a job holds at most {MAX_SETUPS} setups, {MAX_TOOLS} tools and {MAX_OPERATIONS} toolpaths"));
    }
    if let Some(m) = &job.model {
        files::relative(m).map_err(Refusal)?;
    }
    let k = job.units.mm();
    let mut notes = Vec::new();

    if job.bodies.len() > MAX_BODIES || job.programs.len() > MAX_PROGRAMS {
        return refuse(format!("a job lists at most {MAX_BODIES} bodies and {MAX_PROGRAMS} programs"));
    }
    let mut bodies = Vec::new();
    for b in job.bodies {
        if !name_ok(&b.name) || bodies.iter().any(|o: &ImportedBody| o.name == b.name) {
            return refuse(format!("body {:?}: its name must be set, unique and at most {MAX_NAME_CHARS} characters", b.name));
        }
        if b.source.chars().count() > MAX_SOURCE_CHARS {
            return refuse(format!("body {}: its `source` is longer than {MAX_SOURCE_CHARS} characters", b.name));
        }
        bodies.push(ImportedBody { name: b.name, role: b.role, source: b.source });
    }

    let mut setups = Vec::new();
    let mut seen = BTreeSet::new();
    for s in job.setups {
        if !name_ok(&s.id) || !name_ok(&s.name) || !seen.insert(s.id.clone()) {
            return refuse(format!("setup {:?}: its id and name must be set, unique and at most {MAX_NAME_CHARS} characters", s.id));
        }
        let origin = scaled(s.origin, k);
        if !finite_point(&origin) {
            return refuse(format!("setup {}: its origin is not a usable point", s.name));
        }
        let (x_axis, z_axis) = axes(&format!("setup {}", s.name), s.x_axis, s.z_axis).map_err(Refusal)?;
        let offset = work_offset(&s.work_offset)
            .ok_or_else(|| Refusal(format!("setup {}: work offset {:?} is not G54-G59 or G154 P1-P99", s.name, s.work_offset)))?;
        let stock = match s.stock {
            None => {
                notes.push(Note::NoStock { setup: s.name.clone() });
                None
            }
            Some(stock) => Some(setup_stock(stock, k, &s.name, &setups, &bodies, &mut notes).map_err(Refusal)?),
        };
        if s.op_number.is_some_and(|n| n == 0 || n > MAX_OP_NUMBER) {
            return refuse(format!("setup {}: its op number must be 1 to {MAX_OP_NUMBER}", s.name));
        }
        if s.machine.as_deref().is_some_and(|m| !name_ok(m)) {
            return refuse(format!("setup {}: its machine must be a name of at most {MAX_NAME_CHARS} characters", s.name));
        }
        let known = |list: &[String], what: &str| -> Result<(), Refusal> {
            if list.len() > MAX_BODIES {
                return refuse(format!("setup {}: it lists more than {MAX_BODIES} {what}", s.name));
            }
            match list.iter().find(|n| !bodies.iter().any(|b| &b.name == *n)) {
                Some(n) => refuse(format!("setup {}: {what} {n:?} is not in the job's bodies", s.name)),
                None => Ok(()),
            }
        };
        known(&s.part_bodies, "part body")?;
        known(&s.fixture_bodies, "fixture body")?;
        if s.part_placement == Some(0) || (s.part_placement.is_some() && s.part_bodies.len() != 1) {
            return refuse(format!("setup {}: a part placement counts from 1 and needs exactly one part body", s.name));
        }
        if s.fixtures.len() > MAX_FIXTURES {
            return refuse(format!("setup {}: it uses more than {MAX_FIXTURES} fixtures", s.name));
        }
        let mut fixtures = Vec::new();
        for f in s.fixtures {
            if !name_ok(&f.library) {
                return refuse(format!("setup {}: a fixture's library id must be set and at most {MAX_NAME_CHARS} characters", s.name));
            }
            if let Some(b) = &f.body {
                known(std::slice::from_ref(b), "fixture body")?;
            }
            fixtures.push(ImportedFixture { library: f.library, body: f.body });
        }
        setups.push(ImportedSetup {
            id: s.id,
            name: s.name,
            wcs: Wcs { origin, x_axis, z_axis, offset },
            stock,
            op_number: s.op_number,
            machine: s.machine,
            part_bodies: s.part_bodies,
            part_placement: s.part_placement,
            fixture_bodies: s.fixture_bodies,
            fixtures,
        });
    }

    let mut tools: Vec<Tool> = Vec::new();
    for (i, t) in job.tools.into_iter().enumerate() {
        let label = t.get("id").and_then(|v| v.as_str()).map_or_else(|| format!("{}", i + 1), str::to_string);
        let mut tool: Tool = match serde_json::from_value(t) {
            Ok(tool) => tool,
            Err(e) => {
                notes.push(Note::ToolRefused { tool: label, why: format!("it can't be read ({e})") });
                continue;
            }
        };
        let point = solidcraft_cam_library::point_from_side_angle(i, &mut tool);
        let errors: Vec<String> = solidcraft_cam_library::check_tool(i, &tool)
            .into_iter()
            .filter(|p| p.severity == solidcraft_cam_library::Severity::Error)
            .map(|p| p.to_string())
            .collect();
        if let Some(why) = errors.first() {
            notes.push(Note::ToolRefused { tool: label, why: why.clone() });
            continue;
        }
        if tools.iter().any(|o| o.id == tool.id) {
            notes.push(Note::ToolRefused { tool: label, why: "another tool has the same id".into() });
            continue;
        }
        if let Some(p) = point {
            notes.push(Note::ToolCheck { tool: tool.id.clone(), why: format!("its {} {}", p.field, p.message) });
        }
        if tool.holder.is_none() {
            notes.push(Note::NoHolder { tool: tool.id.clone() });
        }
        tools.push(tool);
    }

    let setup_ids: BTreeSet<String> = setups.iter().map(|s| s.id.clone()).collect();
    let by_id: BTreeMap<&str, &Tool> = tools.iter().map(|t| (t.id.as_str(), t)).collect();
    let mut operations = Vec::new();
    let mut op_ids = BTreeSet::new();
    let mut total: u64 = 0;
    for (i, raw) in job.operations.into_iter().enumerate() {
        let label = raw.get("name").and_then(|v| v.as_str()).map_or_else(|| format!("{}", i + 1), str::to_string);
        let op: OpIn = match serde_json::from_value(raw) {
            Ok(op) => op,
            Err(e) => {
                notes.push(Note::OperationRefused { operation: label, why: format!("it can't be read ({e})") });
                continue;
            }
        };
        match operation(op, k, &setup_ids, &by_id, &mut op_ids, files, &mut total, &mut notes) {
            Ok(o) => operations.push(o),
            Err(why) => notes.push(Note::OperationRefused { operation: label, why }),
        }
        if total > MAX_JOB_MOVES_BYTES {
            return refuse(format!("the job's moves files are larger than {MAX_JOB_MOVES_BYTES} bytes in all"));
        }
    }
    let count = operations.iter_mut().filter_map(|o| locked_mut(&mut o.operation.kind)).filter(|l| l.why == NO_SETTINGS).count();
    if count > 0 {
        notes.push(Note::NoSettings { count });
    }
    notes.extend(not_exported(&job.mmt));
    let mut programs = Vec::new();
    for p in job.programs {
        if !name_ok(&p.name) || p.comment.chars().count() > MAX_SOURCE_CHARS {
            return refuse(format!(
                "program {:?}: its name must be set and at most {MAX_NAME_CHARS} characters, its comment {MAX_SOURCE_CHARS}",
                p.name
            ));
        }
        if p.number.is_some_and(|n| n == 0 || n > MAX_PROGRAM_NUMBER) || p.operations.len() > MAX_OPERATIONS {
            return refuse(format!("program {}: its number is 1 to {MAX_PROGRAM_NUMBER}, and it holds at most {MAX_OPERATIONS} toolpaths", p.name));
        }
        let mut held = Vec::new();
        for id in p.operations {
            if operations.iter().any(|o: &ImportedOperation| o.operation.id == id) {
                held.push(id);
            } else {
                notes.push(Note::ProgramOperationMissing { program: p.name.clone(), operation: id.chars().take(MAX_NAME_CHARS).collect() });
            }
        }
        programs.push(ImportedProgram { name: p.name, number: p.number, comment: p.comment, operations: held });
    }
    Ok(ImportedJob { source: job.source, model: job.model, setups, tools, operations, bodies, programs, notes })
}

/// A setup's stock in mm: boxes and cylinders in its WCS, a body of the job, or an earlier setup.
fn setup_stock(
    stock: StockIn,
    k: f64,
    setup: &str,
    earlier: &[ImportedSetup],
    bodies: &[ImportedBody],
    notes: &mut Vec<Note>,
) -> Result<Stock, String> {
    let boxed = |min: Vec3, max: Vec3| {
        let (min, max) = (scaled(min, k), scaled(max, k));
        if !finite_point(&min) || !finite_point(&max) || (0..3).any(|i| min[i] >= max[i]) {
            return Err(format!("setup {setup}: its stock box must have a lowest corner below its highest"));
        }
        Ok(Stock::Box { min, max, tenon: None })
    };
    match stock {
        StockIn::Plain(b) => boxed(b.min, b.max),
        StockIn::Kind(StockKindIn::Box { min, max }) => boxed(min, max),
        StockIn::Kind(StockKindIn::RelativeBox { min, max, rule }) => {
            if rule.trim().is_empty() || rule.chars().count() > MAX_SOURCE_CHARS {
                return Err(format!("setup {setup}: a relative stock box needs its rule, at most {MAX_SOURCE_CHARS} characters"));
            }
            let stock = boxed(min, max)?;
            notes.push(Note::StockRule { setup: setup.to_string(), rule });
            Ok(stock)
        }
        StockIn::Kind(StockKindIn::Cylinder { center, radius, z_min, z_max }) => {
            let (center, radius, z_min, z_max) = (scaled(center, k), radius * k, z_min * k, z_max * k);
            let fine = |v: f64| v.is_finite() && v.abs() <= MAX_LENGTH;
            if !finite_point(&center) || !fine(radius) || radius <= 0.0 || !fine(z_min) || !fine(z_max) || z_min >= z_max {
                return Err(format!("setup {setup}: its stock cylinder needs a radius above 0 and a bottom below its top"));
            }
            Ok(Stock::Cylinder { center, radius, z_min, z_max })
        }
        StockIn::Kind(StockKindIn::Body { body }) => match bodies.iter().find(|b| b.name == body) {
            Some(_) => Ok(Stock::Body { body, also: Vec::new(), tenon: None }),
            None => Err(format!("setup {setup}: its stock body {body:?} is not in the job's bodies")),
        },
        StockIn::Kind(StockKindIn::PrecedingSetup { setup: from }) => match earlier.iter().find(|s| s.id == from) {
            Some(_) => Ok(Stock::FromSetup { setup: from, cuts: Vec::new(), tenon: None }),
            None => Err(format!("setup {setup}: its stock comes from setup {from:?}, which is not an earlier setup of the job")),
        },
    }
}

#[allow(clippy::too_many_arguments)]
fn operation(
    op: OpIn,
    k: f64,
    setups: &BTreeSet<String>,
    tools: &BTreeMap<&str, &Tool>,
    ids: &mut BTreeSet<String>,
    files: &dyn BundleFiles,
    total: &mut u64,
    notes: &mut Vec<Note>,
) -> Result<ImportedOperation, String> {
    if !name_ok(&op.id) || !name_ok(&op.name) {
        return Err(format!("its id and name must be set and at most {MAX_NAME_CHARS} characters"));
    }
    if !ids.insert(op.id.clone()) {
        return Err("another toolpath has the same id".into());
    }
    if !setups.contains(&op.setup) {
        return Err(format!("its setup {:?} is not in the job", op.setup));
    }
    let tool = *tools.get(op.tool.as_str()).ok_or_else(|| format!("its tool {:?} is not in the job (or was left out)", op.tool))?;
    if op.source.chars().count() > MAX_SOURCE_CHARS {
        return Err(format!("its `source` is longer than {MAX_SOURCE_CHARS} characters"));
    }
    let rate = |name: &str, v: f64| {
        if v.is_finite() && (0.0..=MAX_RATE).contains(&v) { Ok(v) } else { Err(format!("its {name} must be between 0 and {MAX_RATE}")) }
    };
    let spindle_rpm = rate("spindle speed", op.spindle_rpm)?;
    if spindle_rpm <= 0.0 {
        return Err("its spindle speed must be above 0".into());
    }
    let cutting_feed = rate("cutting feed", op.cutting_feed * k)?;
    let plunge_feed = rate("plunge feed", op.plunge_feed * k)?;
    match (op.compensation, op.comp_side) {
        (Compensation::Computer, None)
        | (Compensation::Control | Compensation::Wear | Compensation::InverseWear, Some(Side::Outside | Side::Inside)) => {}
        (Compensation::Computer, Some(_)) => return Err("it gives a comp side under computer comp".into()),
        _ => return Err("under the control's comp it must give the side, outside or inside".into()),
    }
    let plane = match &op.work_plane {
        None => None,
        Some(p) => {
            let origin = scaled(p.origin, k);
            if !finite_point(&origin) {
                return Err("its work plane's origin is not a usable point".into());
            }
            let (x, z) = axes("its work plane", p.x_axis, p.z_axis)?;
            Some((origin, x, z))
        }
    };
    if op.multi_axis && plane.is_some() {
        return Err("it gives both a work plane and multi-axis moves".into());
    }
    let out_of_date = op.toolpath == ToolpathState::OutOfDate;
    let moves_file = match (&op.moves, out_of_date) {
        (_, true) if op.rebuild.is_none() => {
            return Err("its toolpath was out of date in the other program and it has no rebuild block, so nothing can be made of it".into());
        }
        (_, true) => None,
        (Some(m), false) => Some(m.clone()),
        (None, false) => return Err("it names no moves file".into()),
    };
    let raw = match &moves_file {
        Some(m) => {
            files::relative(m)?;
            let raw = files.read(m, MAX_MOVES_BYTES)?;
            *total += raw.len() as u64;
            Some(raw)
        }
        None => None,
    };
    let lift = match op.point {
        Point::Tip => 0.0,
        // A library ball may say corner radius 0: its centre is still half its diameter up.
        Point::Centre if tool.kind == solidcraft_cam_model::ToolKind::BallEndMill => tool.corner_radius.max(tool.diameter / 2.0),
        Point::Centre => tool.corner_radius,
    };
    let moves = match &raw {
        Some(raw) => moves::convert(raw, k, lift, op.multi_axis)?,
        None => Vec::new(),
    };
    let bytes = if out_of_date { Vec::new() } else { serde_json::to_vec(&moves).map_err(|e| format!("its moves can't be stored ({e})"))? };
    *total += bytes.len() as u64;
    if bytes.len() as u64 > MAX_MOVES_BYTES {
        return Err(format!("its moves are larger than {MAX_MOVES_BYTES} bytes"));
    }
    // An out-of-date operation has no moves: its locked record is never stored (see `out_of_date`).
    let bounds = if moves.is_empty() { [[0.0; 3]; 2] } else { moves::bounds(&moves) };
    let count = u32::try_from(moves.len()).map_err(|_| "it has too many moves".to_string())?;
    let locked = LockedToolpath {
        moves: format!("locked/{}", op.id),
        moves_hash: sha256_hex(&bytes),
        move_count: count,
        bounds,
        model: None,
        comp_side: op.comp_side,
        spindle_ccw: op.spindle == Spindle::Ccw,
        checked: None,
        source: op.source,
        why: locked_reason(&op.settings),
    };
    let kind = match (op.multi_axis, plane) {
        (true, _) => OperationKind::MultiAxis(MultiAxisStrategy::Locked(locked)),
        (false, Some((origin, x_axis, z_axis))) => OperationKind::Positional { origin, x_axis, z_axis, strategy: Strategy::Locked(locked) },
        (false, None) => OperationKind::ThreeAxis(Strategy::Locked(locked)),
    };
    let mut operation = Operation {
        fixture_avoid: None,
        fixtures_ignored: Vec::new(),
        model: None,
        id: op.id,
        name: op.name,
        tool: tool.id.clone(),
        preset: None,
        spindle_rpm,
        cutting_feed,
        plunge_feed,
        coolant: op.coolant,
        compensation: op.compensation,
        kind,
        suppressed: op.suppressed,
        edits: Vec::new(),
        feeds_source: FeedsSource::Typed,
        feeds_filled: Vec::new(),
        imported: None,
        copy_of: None,
        speed_up_light_cuts: true,
        pasted: None,
        both_ways: false,
        free_feed: None,
        note: String::new(),
        formulas: Vec::new(),
        auto: Vec::new(),
        same_size: None,
    };
    let on_setup_part = op.settings.get("own_model").and_then(serde_json::Value::as_str) == Some("none");
    let rebuild = match op.rebuild.map(|r| rebuild::read(r, k)) {
        None => {
            if let Some(l) = locked_mut(&mut operation.kind) {
                if l.why.is_empty() {
                    // Counted by the caller, one line for all of them.
                    l.why = NO_SETTINGS.into();
                } else {
                    notes.push(Note::LockedReason { operation: operation.name.clone(), why: l.why.clone() });
                }
            }
            None
        }
        Some(Ok(r)) => Some(Rebuild { on_setup_part, ..r }),
        Some(Err(why)) => {
            if let Some(l) = locked_mut(&mut operation.kind) {
                l.why = one_line(&why);
            }
            notes.push(Note::RebuildRefused { operation: operation.name.clone(), why });
            None
        }
    };
    if out_of_date {
        if rebuild.is_none() {
            return Err("its toolpath was out of date in the other program and its rebuild block can't be read, so nothing can be made of it".into());
        }
        notes.push(Note::OutOfDate { operation: operation.name.clone() });
    }
    Ok(ImportedOperation {
        setup: op.setup,
        operation,
        moves,
        bytes,
        settings: op.settings,
        rebuild,
        optional: op.optional,
        protected: op.protected,
        out_of_date,
    })
}
