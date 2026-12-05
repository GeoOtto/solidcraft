//! What the Manufacture workspace makes from a setup: its simulation (`cam.simulate`), its posted
//! program with the setup sheet beside it (`cam.post`), and the shop job the design was opened for
//! (`cam.job`, `cam.job.set`), which names the files and the folder they are filed in.
//!
//! The engines plug in at two seams, each one function: [`check_toolpaths`] (the collision and
//! gouge checks, `crates/cam-sim`) and [`post_program`] (the NC program, `crates/cam-post`). Until
//! those crates are in `cam`, simulation reports times and distances only, and a post writes the
//! setup sheet only; both say so in `warnings`, never silently.
//!
//! Filing (George, GeoOtto/proshop-project issue #8): the job's sheet folder is the part's
//! `G-Code` folder, and each setup's program and sheet go in its `OP<n>` folder inside it, which
//! is made when missing. The sheet folder itself is never made: a missing one is refused.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::{Value, json};
use solidcraft_cam_sheet::{self as sheet, DisplayUnits, JobContext, SetupSheet, SheetInput};
use solidcraft_doc::manufacture::{Manufacture, model};

use model::{Setup, Toolpath};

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

/// The longest program path accepted, in bytes.
const MAX_PATH_BYTES: usize = 1024;

/// Every unsuppressed operation's toolpath in `setup`, in program order, generated when missing.
///
/// Stand-in until the toolpath command (`crates/engine/src/cmd/manufacture_toolpath.rs`, piece 3
/// of the Manufacture workspace) is in `cam`: that module's `setup_toolpaths` has this exact
/// signature and replaces this one. Until then no operation has a toolpath.
fn setup_toolpaths(s: &mut Session, setup: &str) -> Result<Vec<(String, Arc<Toolpath>)>> {
    if s.doc.manufacture.setup(setup).is_none() {
        return Err(EngineError::Other(format!("no setup {setup:?}")));
    }
    Ok(Vec::new())
}

/// The collision and gouge checks on `setup`'s toolpaths: `None` when nothing could be checked
/// (with why), else what was found.
///
/// Seam for `crates/cam-sim` (PR #5): its `simulate` (stock against rapids, shank and holder),
/// `check_part` (part and fixtures as exact solids) and `check_travel` (axis limits) fill this.
fn check_toolpaths(_m: &Manufacture, _setup: &Setup, toolpaths: &[Toolpath]) -> std::result::Result<Vec<SimulationIssue>, String> {
    if toolpaths.is_empty() {
        return Err("no operation has a toolpath yet, so nothing was checked".into());
    }
    Err("collision and gouge checks come with the simulation engine; only times and distances were worked out".into())
}

/// The program text for `setup`, posted for `machine`: `Ok(None)` when no post can write it yet.
///
/// Seam for `crates/cam-post` (PR #6): its `post(&PostJob)` with the machine's own post.
fn post_program(_m: &Manufacture, _setup: &Setup, _program_number: u32, _toolpaths: &[Toolpath]) -> std::result::Result<Option<String>, String> {
    Ok(None)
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
    let pictures = std::collections::BTreeMap::new();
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
        pictures: &pictures,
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
        });
    }
    match check_toolpaths(m, setup, toolpaths) {
        Ok(found) => {
            out.checked = true;
            out.issues.extend(found);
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
    let toolpaths = owned(setup_toolpaths(s, &setup.id).map_err(|e| bad(CMD, e.to_string()))?);
    let sheet = build_sheet(s, &setup, &toolpaths, None);
    let out = report(&s.doc.manufacture, &setup, &sheet, &toolpaths);
    serde_json::to_value(out).map_err(|e| bad(CMD, e.to_string()))
}

/// The setup's op number: its own, else `OP<n>` in its name, else the job's.
pub(crate) fn op_number(setup: &Setup, job: &JobContext) -> Option<u32> {
    setup.op_number.or_else(|| sheet::op_number_in(&setup.name)).or(job.op_number)
}

/// Where a post writes: the program file and the folder it is in. `path` wins; else the job's
/// sheet folder's `OP<n>` folder, with the file named like the sheet.
pub(crate) fn destination(cmd: &str, path: Option<&str>, job: &JobContext, op: Option<u32>, stem: &str) -> Result<(PathBuf, PathBuf)> {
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
    let file = folder.join(format!("{stem}.{PROGRAM_EXT}"));
    Ok((folder, file))
}

fn io_error(path: &Path, e: impl std::fmt::Display) -> EngineError {
    EngineError::Other(format!("{}: {e}", path.display()))
}

/// Makes the `OP<n>` folder when it is missing (`make`); its parent (the sheet folder) must
/// exist. A folder the caller named in `path` is never made.
fn ensure_folder(cmd: &str, folder: &Path, make: bool) -> Result<()> {
    if cfg!(target_arch = "wasm32") || folder.as_os_str().is_empty() || folder.is_dir() {
        return Ok(());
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
    std::fs::create_dir(folder).map_err(|e| io_error(folder, e))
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
    let toolpaths = owned(setup_toolpaths(s, &setup.id).map_err(|e| bad(CMD, e.to_string()))?);
    // The sheet's own name gives the files' stem (`OP50 ACME-1234 26-1177`).
    let draft = build_sheet(s, &setup, &toolpaths, None);
    let named = sheet::file_name(&draft);
    let stem = named.strip_suffix(sheet::SHEET_FILE_SUFFIX).unwrap_or(&named).to_string();
    let (folder, file) = destination(CMD, r.path.as_deref(), &s.cam_job, op, &stem)?;
    let mut warnings = Vec::new();
    let program = post_program(&s.doc.manufacture, &setup, number, &toolpaths).map_err(|e| bad(CMD, e))?;
    if program.is_none() {
        warnings.push(if toolpaths.is_empty() {
            "no operation has a toolpath yet, so no program was written; the setup sheet was".to_string()
        } else {
            "posting comes with the Haas post engine; only the setup sheet was written".to_string()
        });
    }
    let file_name = file.file_name().map(|n| n.to_string_lossy().into_owned());
    let program_record = sheet::Program {
        number: Some(number),
        file: program.as_ref().and(file_name),
        post: program
            .as_ref()
            .and_then(|_| setup.machine.as_ref())
            .and_then(|id| s.doc.manufacture.machines.iter().find(|m| m.id == *id))
            .map(|m| m.post.clone()),
    };
    let built = build_sheet(s, &setup, &toolpaths, Some(&program_record));
    warnings.extend(built.warnings.iter().cloned());
    let sheet_stem = file.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or(stem);
    let sheet_path = folder.join(format!("{sheet_stem}{}", sheet::SHEET_FILE_SUFFIX));
    let json = sheet::to_json(&built).map_err(|e| bad(CMD, e))?;
    ensure_folder(CMD, &folder, r.path.is_none())?;
    let mut lines = 0;
    let mut program_path = None;
    if let Some(text) = &program {
        write_file(&file, text.as_bytes())?;
        lines = text.lines().count();
        program_path = Some(file.to_string_lossy().into_owned());
    }
    write_file(&sheet_path, json.as_bytes())?;
    let out = PostResult {
        setup: setup.id,
        folder: folder.to_string_lossy().into_owned(),
        program: program_path,
        sheet: sheet_path.to_string_lossy().into_owned(),
        lines,
        warnings,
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
