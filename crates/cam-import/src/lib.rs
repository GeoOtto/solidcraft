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
//! What the folder holds, for exporter authors:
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

pub use files::{BundleFiles, FolderBundle, MemoryBundle};
pub use rebuild::{MAX_FACE_SAMPLES, MAX_GAPS, MAX_PICKS, PickCurve, PickHole, Rebuild, RebuildHeights, RebuildKind};

/// The format tag `job.json` must carry.
pub const FORMAT: &str = "solidcraft-cam-job/1";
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
/// Largest coordinate, mm.
pub const MAX_LENGTH: f64 = 100_000.0;
/// Largest feed, mm/min, and spindle speed, rpm.
pub const MAX_RATE: f64 = 1_000_000.0;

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
    /// A tool was left out (with every operation that used it).
    ToolRefused { tool: String, why: String },
    /// A tool came with no holder: the part check can't prove the holder clear until one is set.
    NoHolder { tool: String },
    /// A setup came with no stock: its imported toolpaths stay "not checked" until stock is set and
    /// the part check is run.
    NoStock { setup: String },
    /// An operation's `rebuild` block could not be read: it imported as a locked toolpath only.
    RebuildRefused { operation: String, why: String },
}

impl std::fmt::Display for Note {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Note::OperationRefused { operation, why } => write!(f, "Operation {operation} was not imported: {why}"),
            Note::ToolRefused { tool, why } => write!(f, "Tool {tool} was not imported: {why}"),
            Note::NoHolder { tool } => write!(f, "Tool {tool} has no holder: set one before the part check"),
            Note::NoStock { setup } => write!(f, "Setup {setup} has no stock: set the stock before the part check"),
            Note::RebuildRefused { operation, why } => {
                write!(f, "Operation {operation} came in as an imported toolpath only, not rebuilt: {why}")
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
    /// A box in WCS coordinates, or `None` when the source gave none.
    pub stock: Option<Stock>,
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
}

/// A stock box, in the setup's WCS (as `Stock::Box`).
#[derive(Deserialize)]
struct BoxIn {
    min: Vec3,
    max: Vec3,
}

/// A setup: its WCS origin and axes in the model's coordinates (as `Wcs`).
#[derive(Deserialize)]
struct SetupIn {
    id: String,
    name: String,
    origin: Vec3,
    x_axis: Vec3,
    z_axis: Vec3,
    work_offset: String,
    stock: Option<BoxIn>,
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
struct PlaneIn {
    origin: Vec3,
    x_axis: Vec3,
    z_axis: Vec3,
}

#[derive(Deserialize)]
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
    moves: String,
    #[serde(default)]
    source: String,
    #[serde(default)]
    settings: serde_json::Map<String, serde_json::Value>,
    #[serde(default)]
    rebuild: Option<serde_json::Value>,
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
    let bytes = files.read("job.json", MAX_JOB_BYTES).map_err(Refusal)?;
    let job: JobFile = serde_json::from_slice(&bytes).map_err(|e| Refusal(format!("job.json can't be read: {e}")))?;
    if job.format != FORMAT {
        return refuse(format!("job.json is format {:?}; this version reads {FORMAT}", job.format));
    }
    if job.source.chars().count() > MAX_SOURCE_CHARS {
        return refuse(format!("`source` is longer than {MAX_SOURCE_CHARS} characters"));
    }
    if job.setups.len() > MAX_SETUPS || job.tools.len() > MAX_TOOLS || job.operations.len() > MAX_OPERATIONS {
        return refuse(format!("a job holds at most {MAX_SETUPS} setups, {MAX_TOOLS} tools and {MAX_OPERATIONS} operations"));
    }
    if let Some(m) = &job.model {
        files::relative(m).map_err(Refusal)?;
    }
    let k = job.units.mm();
    let mut notes = Vec::new();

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
            Some(b) => {
                let (min, max) = (scaled(b.min, k), scaled(b.max, k));
                if !finite_point(&min) || !finite_point(&max) || (0..3).any(|i| min[i] >= max[i]) {
                    return refuse(format!("setup {}: its stock box must have a lowest corner below its highest", s.name));
                }
                Some(Stock::Box { min, max, tenon: None })
            }
        };
        setups.push(ImportedSetup { id: s.id, name: s.name, wcs: Wcs { origin, x_axis, z_axis, offset }, stock });
    }

    let mut tools: Vec<Tool> = Vec::new();
    for (i, t) in job.tools.into_iter().enumerate() {
        let label = t.get("id").and_then(|v| v.as_str()).map_or_else(|| format!("{}", i + 1), str::to_string);
        let tool: Tool = match serde_json::from_value(t) {
            Ok(tool) => tool,
            Err(e) => {
                notes.push(Note::ToolRefused { tool: label, why: format!("it can't be read ({e})") });
                continue;
            }
        };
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
    Ok(ImportedJob { source: job.source, model: job.model, setups, tools, operations, notes })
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
        return Err("another operation has the same id".into());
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
    files::relative(&op.moves)?;
    let raw = files.read(&op.moves, MAX_MOVES_BYTES)?;
    *total += raw.len() as u64;
    let lift = match op.point {
        Point::Tip => 0.0,
        // A library ball may say corner radius 0: its centre is still half its diameter up.
        Point::Centre if tool.kind == solidcraft_cam_model::ToolKind::BallEndMill => tool.corner_radius.max(tool.diameter / 2.0),
        Point::Centre => tool.corner_radius,
    };
    let moves = moves::convert(&raw, k, lift, op.multi_axis)?;
    let bytes = serde_json::to_vec(&moves).map_err(|e| format!("its moves can't be stored ({e})"))?;
    *total += bytes.len() as u64;
    if bytes.len() as u64 > MAX_MOVES_BYTES {
        return Err(format!("its moves are larger than {MAX_MOVES_BYTES} bytes"));
    }
    let bounds = moves::bounds(&moves);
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
    };
    let kind = match (op.multi_axis, plane) {
        (true, _) => OperationKind::MultiAxis(MultiAxisStrategy::Locked(locked)),
        (false, Some((origin, x_axis, z_axis))) => OperationKind::Positional { origin, x_axis, z_axis, strategy: Strategy::Locked(locked) },
        (false, None) => OperationKind::ThreeAxis(Strategy::Locked(locked)),
    };
    let operation = Operation {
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
        suppressed: false,
        edits: Vec::new(),
        feeds_source: FeedsSource::Typed,
        imported: None,
    };
    let rebuild = match op.rebuild.map(|r| rebuild::read(r, k)) {
        None => None,
        Some(Ok(r)) => Some(r),
        Some(Err(why)) => {
            notes.push(Note::RebuildRefused { operation: operation.name.clone(), why });
            None
        }
    };
    Ok(ImportedOperation { setup: op.setup, operation, moves, bytes, settings: op.settings, rebuild })
}
