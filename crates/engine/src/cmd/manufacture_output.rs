//! What the Manufacture workspace makes from a setup: its simulation (`cam.simulate`), its posted
//! program with the setup sheet beside it (`cam.post`), and the shop job the design was opened for
//! (`cam.job`, `cam.job.set`), which names the files and the folder they are filed in.
//!
//! Simulate runs `crates/cam-sim` on the setup's stock ([`check_toolpaths`]); Post runs the
//! machine's post from `crates/cam-post` ([`post_program`]). The toolpaths come from
//! [`setup_toolpaths`], a stand-in until the toolpath command is in `cam`: until then no
//! operation has one, Simulate reports nothing checked and Post writes the setup sheet only, and
//! both say so in `warnings`, never silently.
//!
//! Filing (George, GeoOtto/proshop-project issue #8): the job's sheet folder is the part's
//! `G-Code` folder, and each setup's program and sheet go in its `OP<n>` folder inside it, which
//! is made when missing. The sheet folder itself is never made: a missing one is refused.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::{Value, json};
use solidcraft_cam_sheet::{self as sheet, DisplayUnits, JobContext, SetupSheet, SheetInput};
use solidcraft_doc::manufacture::{Manufacture, model};

use model::{Setup, Stock, Toolpath};
use solidcraft_cam_kinematics as cam_kinematics;
use solidcraft_cam_post as cam_post;
use solidcraft_cam_sim as cam_sim;

use super::CommandSpec;
use crate::params::bad;
use crate::schema::manufacture_output::*;
use crate::schema::{TypedContract, output_schema_for};
use crate::{EngineError, Result, Session};

const SIMULATE: TypedContract<SimulateParams> = TypedContract::new();
const POST: TypedContract<PostParams> = TypedContract::new();
const JOB: TypedContract<JobParams> = TypedContract::new();
const JOB_SET: TypedContract<JobSetParams> = TypedContract::new();

pub static COMMANDS: &[CommandSpec] = &[
    CommandSpec::new("cam.simulate", "Simulate", crate::checked!("cam.simulate", simulate))
        .icon("play")
        .contract(&SIMULATE)
        .output(output_schema_for::<SimulateResult>)
        .noundo()
        .read_only()
        .params("setup: id → operations [{operation, name, generated, cutting_distance, rapid_distance, feed_time, rapid_time, min_z, max_z}], totals, cycle_time, checked, issues [{operation, kind, message, at}], warnings"),
    CommandSpec::new("cam.post", "Post", crate::checked!("cam.post", post))
        .icon("export")
        .contract(&POST)
        .output(output_schema_for::<PostResult>)
        .noundo()
        .read_only()
        .params("setup: id; path?: program file (default <sheet folder>/OP<n>/<OP<n> part WO>.nc); machine?: machine id; program_number?: 1-99999 (default the op number) → folder, program, sheet, lines, warnings"),
    CommandSpec::new("cam.job", "Job", crate::checked!("cam.job", job))
        .contract(&JOB)
        .output(output_schema_for::<Job>)
        .noundo()
        .read_only()
        .doc_only()
        .params("→ job: {work_order, part_number, revision, op_number, sheet_folder}; title"),
    CommandSpec::new("cam.job.set", "Set Job", crate::checked!("cam.job.set", job_set))
        .contract(&JOB_SET)
        .output(output_schema_for::<Job>)
        .noundo()
        .read_only()
        .doc_only()
        .params("work_order?; part?; rev?; op?; sheet_folder? (each left out is cleared; checked like the command line's job options) → job; title"),
];

/// The most a program number may be (Haas: `O00001` to `O99999`, the mill programming manual).
pub const MAX_PROGRAM_NUMBER: u32 = 99_999;

/// The ending of a posted program's file name when the caller names none.
pub const PROGRAM_EXT: &str = "nc";

/// The ending of a program for a machine's post when the caller names none: the shop standard
/// (ProShop issue #14) files Haas programs as `.nc` and Mazak programs as `.eia`.
pub(crate) fn program_ext(m: &Manufacture, setup: &Setup) -> &'static str {
    let post = setup.machine.as_deref().and_then(|id| m.machines.iter().find(|x| x.id == id)).map(|x| x.post.as_str());
    if post == Some("mazak-smooth") { "eia" } else { PROGRAM_EXT }
}

/// The longest program path accepted, in bytes.
const MAX_PATH_BYTES: usize = 1024;

/// Every unsuppressed operation's toolpath in `setup`, in program order: Generate's own, made
/// where missing (shared with `cam.operation.generate`, so both see the same toolpaths).
use super::manufacture_toolpath::setup_toolpaths;

/// The most dexel columns a simulated stock is cut into; a larger stock gets coarser columns.
const SIM_COLUMNS: f64 = 1_000_000.0;
/// The finest dexel column, mm.
const SIM_CELL: f64 = 0.25;

/// The column size for `stock`: [`SIM_CELL`], or coarser so the stock has at most
/// [`SIM_COLUMNS`] columns.
fn stock_cell(stock: &Stock) -> f64 {
    let area = match stock {
        Stock::Box { min, max, .. } => (max[0] - min[0]).abs() * (max[1] - min[1]).abs(),
        Stock::Cylinder { radius, .. } => 4.0 * radius * radius,
        _ => 0.0,
    };
    let cell = if area.is_finite() { (area / SIM_COLUMNS).sqrt() } else { SIM_CELL };
    cell.max(SIM_CELL)
}

/// What an event is called in `cam.simulate`'s `issues`, and in words.
fn issue_of(operation: &str, name: &str, e: &cam_sim::SimEvent) -> SimulationIssue {
    use cam_sim::{EventKind as K, ToolPart};
    let part = |p: ToolPart| match p {
        ToolPart::Flutes => "the flutes",
        ToolPart::Shank => "the shank",
        ToolPart::Holder => "the holder",
    };
    let (kind, what) = match e.kind {
        K::RapidIntoStock { part: p } => ("rapid_into_stock", format!("a rapid move takes {} through material", part(p))),
        K::StockCollision { part: p } => ("holder_hits_stock", format!("{} rubs material on a feed move", part(p))),
        K::Gouge => ("gouge", "the tool cuts into the part".to_string()),
        K::PartCollision { part: p } => ("part_collision", format!("{} hits the part", part(p))),
        K::FixtureCollision { part: p } => ("fixture", format!("{} hits a fixture", part(p))),
        K::OutOfTravel { axis, value } => ("travel", format!("axis {axis} goes past its travel ({value:.3})")),
        K::Unreachable => ("unreachable", "the machine cannot reach the tool's position".to_string()),
    };
    SimulationIssue {
        operation: operation.into(),
        kind: kind.into(),
        message: format!("{name}, move {}: {what}, {:.3} mm deep", e.move_index + 1, e.depth),
        at: e.at.iter().all(|v| v.is_finite()).then_some(e.at),
        depth: e.depth.is_finite().then_some(e.depth),
        design_at: None,
    }
}

/// The most part and fixture hits a result lists; the rest are counted in a warning.
pub const MAX_PART_HITS: usize = 50;

/// What the part check found on a setup's toolpaths.
#[derive(Default)]
struct PartIssues {
    /// Each place a tool meets the part or a fixture, deepest first, at most [`MAX_PART_HITS`].
    hits: Vec<SimulationIssue>,
    /// Notes that hold nothing back (how many more hits there are).
    notes: Vec<String>,
    /// What was not checked, and why. Post holds for these as for a hit (Bench Ben's review: a
    /// check that did not run must not read as clear).
    unchecked: Vec<String>,
}

/// `setup`'s toolpaths checked against the part and its fixture bodies (cam-sim's exact check,
/// `manufacture_part_check`). A hit is data, never a refusal (George, 2026-12-06).
fn part_issues(s: &Session, setup: &Setup, toolpaths: &[(String, Arc<Toolpath>)]) -> PartIssues {
    let mut warnings = Vec::new();
    if toolpaths.is_empty() {
        return PartIssues::default();
    }
    let check = match super::manufacture_part_check::part_gouges(s, &setup.id, toolpaths, &|| false) {
        Ok(c) => c,
        Err(e) => {
            return PartIssues { unchecked: vec![format!("the part and fixtures could not be checked: {e}")], ..PartIssues::default() };
        }
    };
    let wcs = super::manufacture_toolpath::Frame::of_wcs(&setup.wcs).ok();
    let name_of = |id: &str| setup.operations.iter().find(|o| o.id == id).map_or_else(|| id.to_string(), |o| o.name.clone());
    let mut hits = check.hits;
    hits.sort_by(|a, b| b.depth.total_cmp(&a.depth));
    let total = hits.len();
    let issues: Vec<SimulationIssue> = hits
        .iter()
        .take(MAX_PART_HITS)
        .map(|h| {
            let design = [h.at.x, h.at.y, h.at.z];
            let event = cam_sim::SimEvent {
                move_index: h.move_index,
                kind: h.kind,
                depth: h.depth,
                at: wcs.as_ref().map_or([f64::NAN; 3], |f| f.point_in(design)),
                within_erosion: false,
            };
            let mut issue = issue_of(&h.operation, &name_of(&h.operation), &event);
            issue.design_at = design.iter().all(|v| v.is_finite()).then_some(design);
            issue
        })
        .collect();
    if total > MAX_PART_HITS {
        warnings.push(format!("{} more places where a tool meets the part or a fixture are not listed", total - MAX_PART_HITS));
    }
    let mut unchecked = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    for (op, why) in check.unchecked {
        if seen.insert((op.clone(), why.clone())) {
            unchecked.push(format!("{} is not checked against the part: {why}", name_of(&op)));
        }
    }
    if check.cancelled {
        unchecked.push("the part check was stopped before every operation was checked".into());
    }
    PartIssues { hits: issues, notes: warnings, unchecked }
}

/// The checks `crates/cam-sim` makes on `setup`'s toolpaths, in order on one stock: rapids
/// through material, and the shank or holder in material on a feed move. Returns what was found
/// and what was not checked; `Err` when nothing could be checked, with why.
///
/// The part and fixtures need their exact solids as `cam_sim::Obstacle`s and the travel check a
/// probed work offset; neither is given yet, and the warnings say so.
fn check_toolpaths(m: &Manufacture, setup: &Setup, toolpaths: &[Toolpath]) -> std::result::Result<(Vec<SimulationIssue>, Vec<String>), String> {
    if toolpaths.is_empty() {
        return Err("no operation has a toolpath yet, so nothing was checked".into());
    }
    let mut stock =
        cam_sim::DexelStock::from_stock(&setup.stock, stock_cell(&setup.stock)).map_err(|e| format!("the stock could not be simulated: {e}"))?;
    let name_of = |id: &str| setup.operations.iter().find(|o| o.id == id).map_or_else(|| id.to_string(), |o| o.name.clone());
    let mut issues = Vec::new();
    let mut warnings = Vec::new();
    for path in toolpaths {
        let name = name_of(&path.operation);
        let tool = m.tool(&path.tool).ok_or_else(|| format!("{name} uses tool {:?}, which is not in the program", path.tool))?;
        let report =
            cam_sim::simulate(path, tool, &mut stock, &cam_sim::SimOptions::default()).map_err(|e| format!("{name} could not be simulated: {e}"))?;
        issues.extend(report.events.iter().map(|e| issue_of(&path.operation, &name, e)));
        if report.truncated {
            warnings.push(format!("{name} has more problems than are listed"));
        }
    }
    Ok((issues, warnings))
}

/// The programs for `setup`, posted with its machine's own post (`crates/cam-post`): one, or
/// more when a tool is loaded by hand (each such tool gets a program of its own).
fn post_program(
    m: &Manufacture,
    setup: &Setup,
    program_number: u32,
    comment: &str,
    toolpaths: &[Toolpath],
) -> std::result::Result<Vec<cam_post::Program>, String> {
    let id = setup.machine.as_deref().ok_or("the setup has no machine: give it one (or `machine`) to post")?;
    let machine = m.machines.iter().find(|x| x.id == id).ok_or_else(|| format!("machine {id:?} is not in the program"))?;
    // Rotary axes need the machine's kinematics to tilt the tool; a machine the kinematics crate
    // cannot model posts without, and the post refuses any toolpath that would need it.
    let rotary = machine.head_axes.iter().chain(&machine.table_axes).any(|a| a.kind == model::AxisKind::Rotary);
    let tilted = |t: &Toolpath| t.work_plane.is_some() || t.moves.iter().any(|mv| mv.axis[0].abs() > 1e-9 || mv.axis[1].abs() > 1e-9);
    if !rotary && let Some(t) = toolpaths.iter().find(|t| tilted(t)) {
        let name = setup.operations.iter().find(|o| o.id == t.operation).map_or(t.operation.as_str(), |o| o.name.as_str());
        return Err(format!(
            "{} has no rotary axes, so it cannot tilt the tool for {name} (3+2 or 5-axis): post this setup for a 5-axis machine",
            machine.name
        ));
    }
    let kinematics = rotary.then(|| cam_kinematics::TableTable::new(machine, cam_kinematics::table_table::WorkOffset::default()).ok()).flatten();
    let job = cam_post::PostJob {
        program_number,
        comment: comment.to_string(),
        machine,
        tools: &m.tools,
        setups: vec![cam_post::PostSetup { setup, toolpaths }],
        kinematics: kinematics.as_ref().map(|k| k as &dyn cam_post::RotaryKinematics),
        options: machine.post_defaults.clone(),
        program_names: Vec::new(),
    };
    cam_post::post_programs(&job).map_err(|e| e.to_string())
}

/// `seconds` after 1970-01-01 as ISO 8601 UTC (`2026-12-05T21:30:00Z`); the civil date from the
/// day count is the proleptic Gregorian one (H. Hinnant's `civil_from_days`).
pub(crate) fn iso_utc(seconds: u64) -> String {
    let days = (seconds / 86_400) as i64;
    let rest = seconds % 86_400;
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z", rest / 3600, (rest / 60) % 60, rest % 60)
}

/// Now, for the sheet's `created`; `None` when the clock is before 1970.
fn utc_now() -> Option<String> {
    let since = web_time::SystemTime::now().duration_since(web_time::UNIX_EPOCH).ok()?;
    Some(iso_utc(since.as_secs()))
}

fn display_units(s: &Session) -> DisplayUnits {
    if s.doc.units.trim().eq_ignore_ascii_case("in") { DisplayUnits::Inches } else { DisplayUnits::Millimetres }
}

fn generator() -> String {
    format!("SolidCraft {}", env!("CARGO_PKG_VERSION"))
}

/// The sheet of one setup (the program's other setups are left out, but count for its index).
fn build_sheet(s: &Session, setup: &Setup, toolpaths: &[Toolpath], program: Option<&sheet::Program>) -> SetupSheet {
    let m = &s.doc.manufacture;
    let generator = generator();
    let no_extras = std::collections::BTreeMap::new();
    let no_pictures = std::collections::BTreeMap::new();
    let order: Vec<String> = m.setups.iter().map(|x| x.id.clone()).collect();
    let created = utc_now();
    let design = (!s.doc.name.trim().is_empty()).then_some(s.doc.name.as_str());
    sheet::build(&SheetInput {
        generator: &generator,
        display_units: display_units(s),
        job: &s.cam_job,
        design,
        program,
        setups: std::slice::from_ref(setup),
        tools: &m.tools,
        toolpaths,
        machines: &m.machines,
        created: created.as_deref(),
        setup_order: &order,
        extras: &no_extras,
        tool_pictures: &no_pictures,
    })
}

/// The simulation report from the setup's sheet numbers and the checks.
pub(crate) fn report(m: &Manufacture, setup: &Setup, sheet: &SetupSheet, toolpaths: &[Toolpath]) -> SimulateResult {
    let mut out = SimulateResult { setup: setup.id.clone(), ..SimulateResult::default() };
    let Some(sh) = sheet.setups.first() else {
        return out;
    };
    out.operations = sh
        .operations
        .iter()
        .map(|o| SimulatedOperation {
            operation: o.id.clone(),
            name: o.name.clone(),
            generated: o.generated,
            cutting_distance: o.cutting_distance,
            rapid_distance: o.rapid_distance,
            feed_time: o.feed_time,
            rapid_time: o.rapid_time,
            min_z: o.min_z,
            max_z: o.max_z,
        })
        .collect();
    out.cutting_distance = sh.cutting_distance;
    out.rapid_distance = sh.rapid_distance;
    out.feed_time = sh.feed_time;
    out.rapid_time = sh.rapid_time;
    out.cycle_time = sh.cycle_time;
    out.warnings = sheet.warnings.clone();
    for o in out.operations.iter().filter(|o| !o.generated) {
        out.issues.push(SimulationIssue {
            operation: o.operation.clone(),
            kind: "not_generated".into(),
            message: format!("{} has no toolpath yet", o.name),
            at: None,
            depth: None,
            design_at: None,
        });
    }
    match check_toolpaths(m, setup, toolpaths) {
        Ok((found, notes)) => {
            out.checked = true;
            out.issues.extend(found);
            out.warnings.extend(notes);
        }
        Err(why) => out.warnings.push(why),
    }
    if out.cycle_time.is_none() {
        out.warnings.push("no machine is set for this setup, so rapid and cycle times are unknown".into());
    }
    out
}

fn the_setup(cmd: &str, s: &Session, id: &str) -> Result<Setup> {
    s.doc.manufacture.setup(id).cloned().ok_or_else(|| bad(cmd, format!("no setup {id:?}")))
}

fn owned(paths: Vec<(String, Arc<Toolpath>)>) -> Vec<Toolpath> {
    paths.into_iter().map(|(_, t)| Arc::unwrap_or_clone(t)).collect()
}

fn simulate(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.simulate";
    let r: SimulateParams = crate::schema::read(CMD, p)?;
    let setup = the_setup(CMD, s, &r.setup)?;
    let shared = setup_toolpaths(s, &setup.id).map_err(|e| bad(CMD, e.to_string()))?;
    let PartIssues { hits, notes, unchecked } = part_issues(s, &setup, &shared);
    let toolpaths = owned(shared);
    let sheet = build_sheet(s, &setup, &toolpaths, None);
    let mut out = report(&s.doc.manufacture, &setup, &sheet, &toolpaths);
    out.issues.splice(0..0, hits);
    out.warnings.extend(notes);
    out.unchecked = unchecked;
    serde_json::to_value(out).map_err(|e| bad(CMD, e.to_string()))
}

/// The setup's op number: its own, else `OP<n>` in its name, else the job's.
pub(crate) fn op_number(setup: &Setup, job: &JobContext) -> Option<u32> {
    setup.op_number.or_else(|| sheet::op_number_in(&setup.name)).or(job.op_number)
}

/// Where a post writes: the program file and the folder it is in. `path` wins; else the job's
/// sheet folder's `OP<n>` folder, with the file named like the sheet.
pub(crate) fn destination(cmd: &str, path: Option<&str>, job: &JobContext, op: Option<u32>, stem: &str, ext: &str) -> Result<(PathBuf, PathBuf)> {
    if let Some(path) = path {
        let path = path.trim();
        if path.is_empty() || path.len() > MAX_PATH_BYTES || path.chars().any(char::is_control) {
            return Err(bad(cmd, format!("`path` must be a file path of at most {MAX_PATH_BYTES} bytes")));
        }
        let file = PathBuf::from(path);
        let name = file.file_name().and_then(|n| n.to_str()).unwrap_or_default();
        if name.is_empty() || name.to_ascii_lowercase().ends_with(sheet::SHEET_FILE_SUFFIX) {
            return Err(bad(cmd, "`path` must name the program file (the sheet is written beside it)"));
        }
        let folder = file.parent().map(Path::to_path_buf).unwrap_or_default();
        return Ok((folder, file));
    }
    let base = job
        .sheet_folder
        .as_deref()
        .ok_or_else(|| bad(cmd, "there is no sheet folder: give `path`, or set the job's sheet folder (cam.job.set or --sheet-folder)"))?;
    let op = op.ok_or_else(|| bad(cmd, "the setup has no op number: give it one (or OP<n> in its name), or give `path`"))?;
    let folder = Path::new(base).join(format!("OP{op}"));
    let file = folder.join(format!("{stem}.{ext}"));
    Ok((folder, file))
}

fn io_error(path: &Path, e: impl std::fmt::Display) -> EngineError {
    EngineError::Other(format!("{}: {e}", path.display()))
}

/// Makes the `OP<n>` folder when it is missing (`make`); its parent (the sheet folder) must
/// exist. A folder the caller named in `path` is never made.
fn ensure_folder(cmd: &str, folder: &Path, make: bool) -> Result<()> {
    if !folder_can_be_had(cmd, folder, make)? {
        return Ok(());
    }
    std::fs::create_dir(folder).map_err(|e| io_error(folder, e))
}

/// Whether `folder` is missing and may be made (Ok(true)), is there already (Ok(false)), or is
/// refused; nothing is made.
fn folder_can_be_had(cmd: &str, folder: &Path, make: bool) -> Result<bool> {
    if cfg!(target_arch = "wasm32") || folder.as_os_str().is_empty() || folder.is_dir() {
        return Ok(false);
    }
    if !make {
        return Err(bad(cmd, format!("the folder {} does not exist", folder.display())));
    }
    match folder.parent() {
        Some(parent) if !parent.as_os_str().is_empty() && !parent.is_dir() => {
            return Err(bad(cmd, format!("the folder {} does not exist", parent.display())));
        }
        _ => {}
    }
    solidcraft_io::vfs::check_new(&folder.to_string_lossy()).map_err(|e| io_error(folder, e))?;
    Ok(true)
}

fn write_file(path: &Path, bytes: &[u8]) -> Result<()> {
    let text = path.to_string_lossy();
    solidcraft_io::vfs::check_new(&text).map_err(|e| io_error(path, e))?;
    solidcraft_io::write_atomic(path, bytes, false).map_err(|e| io_error(path, e))
}

fn post(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.post";
    let r: PostParams = crate::schema::read(CMD, p)?;
    let mut setup = the_setup(CMD, s, &r.setup)?;
    if let Some(machine) = &r.machine {
        if !s.doc.manufacture.machines.iter().any(|m| m.id == *machine) {
            return Err(bad(CMD, format!("`machine`: no machine {machine:?} in the program")));
        }
        setup.machine = Some(machine.clone());
    }
    if !setup.operations.iter().any(|o| !o.suppressed) {
        return Err(bad(CMD, format!("{} has no operations to post", setup.name)));
    }
    let op = op_number(&setup, &s.cam_job);
    let number = match r.program_number.or(op) {
        Some(n) if (1..=MAX_PROGRAM_NUMBER).contains(&n) => n,
        Some(_) => return Err(bad(CMD, format!("`program_number` must be 1 to {MAX_PROGRAM_NUMBER}"))),
        None => return Err(bad(CMD, "give `program_number`, or an op number on the setup")),
    };
    let shared = setup_toolpaths(s, &setup.id).map_err(|e| bad(CMD, e.to_string()))?;
    let toolpaths: Vec<Toolpath> = shared.iter().map(|(_, t)| Toolpath::clone(t)).collect();
    // The sheet's own name gives the files' stem (`OP50 ACME-1234 26-1177`).
    let draft = build_sheet(s, &setup, &toolpaths, None);
    let named = sheet::file_name(&draft);
    let stem = named.strip_suffix(sheet::SHEET_FILE_SUFFIX).unwrap_or(&named).to_string();
    let (folder, file) = destination(CMD, r.path.as_deref(), &s.cam_job, op, &stem, program_ext(&s.doc.manufacture, &setup))?;
    let mut warnings = Vec::new();
    // Every operation to cut must have its toolpath, or the program would leave one out.
    let missing: Vec<&str> =
        setup.operations.iter().filter(|o| !o.suppressed && !toolpaths.iter().any(|t| t.operation == o.id)).map(|o| o.name.as_str()).collect();
    let programs = if missing.is_empty() {
        post_program(&s.doc.manufacture, &setup, number, &stem, &toolpaths).map_err(|e| bad(CMD, e))?
    } else {
        warnings.push(format!("no program was written, only the setup sheet: {} has no toolpath yet", missing.join(", ")));
        Vec::new()
    };
    // The part check last: it is the slow step, so whatever the post refuses is said first.
    folder_can_be_had(CMD, &folder, r.path.is_none())?;
    let PartIssues { hits: part_hits, notes: part_notes, unchecked } = part_issues(s, &setup, &shared);
    warnings.splice(0..0, part_notes);
    if !part_hits.is_empty() || !unchecked.is_empty() {
        if !r.anyway {
            // Held: nothing written, the hits listed for the person to look at (and post anyway).
            let out = PostResult {
                setup: setup.id,
                folder: folder.to_string_lossy().into_owned(),
                held: true,
                part_hits,
                unchecked,
                warnings,
                ..PostResult::default()
            };
            return serde_json::to_value(out).map_err(|e| bad(CMD, e.to_string()));
        }
        if let Some(first) = part_hits.first() {
            warnings.push(format!(
                "posted anyway: a tool meets the part or a fixture in {} place{} (the first: {})",
                part_hits.len(),
                if part_hits.len() == 1 { "" } else { "s" },
                first.message
            ));
        }
        if let Some(first) = unchecked.first() {
            warnings.push(format!("posted anyway, not fully checked: {first}"));
            warnings.extend(unchecked.iter().skip(1).cloned());
        }
    }
    // The first program is the file asked for; a hand-loaded tool's own program goes beside it,
    // named with its program number.
    let ext = file.extension().map_or_else(|| program_ext(&s.doc.manufacture, &setup).to_string(), |e| e.to_string_lossy().into_owned());
    let file_stem = file.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| stem.clone());
    let files: Vec<PathBuf> = programs
        .iter()
        .enumerate()
        .map(|(i, p)| if i == 0 { file.clone() } else { folder.join(format!("{file_stem} O{}.{ext}", p.number)) })
        .collect();
    let program_record = sheet::Program {
        number: Some(number),
        comment: (!programs.is_empty()).then(|| stem.clone()),
        file: files.first().and_then(|f| f.file_name()).map(|n| n.to_string_lossy().into_owned()),
        post: (!programs.is_empty())
            .then(|| setup.machine.as_ref().and_then(|id| s.doc.manufacture.machines.iter().find(|m| m.id == *id)).map(|m| m.post.clone()))
            .flatten(),
    };
    let mut built = build_sheet(s, &setup, &toolpaths, Some(&program_record));
    warnings.extend(built.warnings.iter().cloned());
    // The machinist reading the sheet sees that the program was posted past a hold.
    let mut anyway_notes = Vec::new();
    if !part_hits.is_empty() {
        let n = part_hits.len();
        anyway_notes.push(format!("Posted anyway with {n} part hit{}", if n == 1 { "" } else { "s" }));
    }
    if let Some(first) = unchecked.first() {
        anyway_notes.push(format!("Posted anyway, not fully checked: {first}"));
    }
    built.warnings.splice(0..0, anyway_notes);
    let sheet_path = folder.join(format!("{file_stem}{}", sheet::SHEET_FILE_SUFFIX));
    let json = sheet::to_json(&built).map_err(|e| bad(CMD, e))?;
    ensure_folder(CMD, &folder, r.path.is_none())?;
    let mut lines = 0;
    for (path, program) in files.iter().zip(&programs) {
        write_file(path, program.text.as_bytes())?;
        lines += program.text.lines().count();
        if let Some(t) = program.hand_loaded_tool {
            warnings.push(format!("T{t} is loaded by hand: its program is {}", path.display()));
        }
    }
    write_file(&sheet_path, json.as_bytes())?;
    let written: Vec<String> = files.iter().map(|f| f.to_string_lossy().into_owned()).collect();
    let out = PostResult {
        setup: setup.id,
        folder: folder.to_string_lossy().into_owned(),
        program: written.first().cloned(),
        programs: written,
        sheet: sheet_path.to_string_lossy().into_owned(),
        lines,
        warnings,
        held: false,
        part_hits,
        unchecked,
    };
    serde_json::to_value(out).map_err(|e| bad(CMD, e.to_string()))
}

fn job_value(job: &JobContext) -> Value {
    json!({ "job": job, "title": job.title() })
}

fn job(s: &mut Session, _p: &Value) -> Result<Value> {
    Ok(job_value(&s.cam_job))
}

/// The job from `cam.job.set`'s fields, checked by the same rules as the command line's options.
pub(crate) fn job_from(cmd: &str, r: &JobSetParams) -> Result<JobContext> {
    let mut args = Vec::new();
    for (option, value) in [("--work-order", &r.work_order), ("--part", &r.part), ("--rev", &r.rev), ("--sheet-folder", &r.sheet_folder)] {
        if let Some(v) = value {
            args.push(format!("{option}={v}"));
        }
    }
    if let Some(op) = r.op {
        args.push(format!("--op={op}"));
    }
    let (job, rest) = sheet::take_job_args(args).map_err(|e| bad(cmd, e))?;
    if !rest.is_empty() {
        return Err(bad(cmd, "a job value could not be read"));
    }
    Ok(job)
}

fn job_set(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.job.set";
    let r: JobSetParams = crate::schema::read(CMD, p)?;
    s.cam_job = job_from(CMD, &r)?;
    Ok(job_value(&s.cam_job))
}

#[cfg(test)]
#[path = "manufacture_output_tests.rs"]
mod tests;
