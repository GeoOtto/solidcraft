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

use std::collections::hash_map::Entry;
use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::{Value, json};
use solidcraft_cam_fixture::StockBox;
pub use solidcraft_cam_sheet::JobContext;
use solidcraft_cam_sheet::filing::ProgramName;
use solidcraft_cam_sheet::tries::{self, Control, PostAs, Tried};
use solidcraft_cam_sheet::{self as sheet, DisplayUnits, SetupSheet, SheetInput, SheetUnits, filing, naming};
use solidcraft_doc::manufacture::{Manufacture, check_short_part, model};
use solidcraft_doc::manufacture_program::LastPost;

use model::{FindingKind, NcTime, Operation, Setup, Toolpath};
use solidcraft_cam_kinematics as cam_kinematics;
use solidcraft_cam_post as cam_post;
use solidcraft_cam_sim as cam_sim;

use super::CommandSpec;
use super::manufacture_machine_folder::MachineFolder;
use super::manufacture_pictures::Pictures;
use super::manufacture_toolpath::fixture_stock_box;
use crate::params::bad;
use crate::schema::manufacture_output::*;
use crate::schema::{TypedContract, output_schema_for};
use crate::{EngineError, Result, Session};

const SIMULATE: TypedContract<SimulateParams> = TypedContract::new();
const POST: TypedContract<PostParams> = TypedContract::new();
const JOB: TypedContract<JobParams> = TypedContract::new();
const JOB_SET: TypedContract<JobSetParams> = TypedContract::new();
const SHORT_PART: TypedContract<ShortPartParams> = TypedContract::new();

pub static COMMANDS: &[CommandSpec] = &[
    CommandSpec::new("cam.simulate", "Simulate", crate::checked!("cam.simulate", simulate))
        .icon("cam_simulate")
        .contract(&SIMULATE)
        .output(output_schema_for::<SimulateResult>)
        .noundo()
        .read_only()
        .params("setup: id → operations [{operation, name, generated, cutting_distance, rapid_distance, feed_time, rapid_time, min_z, max_z}], totals, cycle_time, checked, issues [{operation, kind, message, at}], warnings"),
    CommandSpec::new("cam.post", "Post", crate::checked!("cam.post", post))
        .icon("cam_post")
        .contract(&POST)
        .output(output_schema_for::<PostResult>)
        .noundo()
        .read_only()
        .params("setup: id; path?: program file (default <sheet folder>/OP<n>/<part>_OP<n>.nc, sheet and pictures in its Setup sheet folder); machine?: machine id; program_number?: 1-99999 (default op x 100 + stage); program?: a saved NC program of the setup, by id (its toolpaths, name, number, machine and folder); post_as?: program|try_rough|try_semi_finish|try_finish|try_drill|try_other|proven|next_revision; try_number? (default the next one) → folder, program, sheet, lines, warnings, posted, toolpaths (both for cam.program.posted)"),
    CommandSpec::new("cam.job", "Job", crate::checked!("cam.job", job))
        .icon("cam_program")
        .contract(&JOB)
        .output(output_schema_for::<Job>)
        .noundo()
        .read_only()
        .doc_only()
        .params("→ job: {work_order, part_number, revision, op_number, sheet_folder}; title"),
    CommandSpec::new("cam.job.set", "Set Job", crate::checked!("cam.job.set", job_set))
        .icon("cam_program")
        .contract(&JOB_SET)
        .output(output_schema_for::<Job>)
        .noundo()
        .read_only()
        .doc_only()
        .params("work_order?; part?; rev?; op?; sheet_folder? (each left out is cleared; checked like the command line's job options) → job; title"),
    CommandSpec::new("cam.short_part.set", "Short Part Name", crate::checked!("cam.short_part.set", short_part_set))
        .icon("rename")
        .contract(&SHORT_PART)
        .output(output_schema_for::<ShortPart>)
        .params("name?: 1 to 8 characters, for a control that can't take a long program name (left out: the end of the part number) → name"),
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

/// The setup's control, when it takes only so many characters in a program's name. A short part
/// name a design file holds that the control would not take counts as none.
pub(super) fn name_limit<'a>(m: &'a Manufacture, setup: &Setup, letter: Option<&'a str>) -> Option<Control<'a>> {
    let short_part = m.short_part.as_deref().filter(|n| check_short_part(n).is_ok());
    (program_ext(m, setup) == "eia").then_some(Control { max: tries::MAZAK_NAME_LEN, short_part, letter })
}

/// Whether `posted`, a setup with only the toolpaths a program posts, has all the setup cuts.
fn holds_all(s: &Session, posted: &Setup) -> bool {
    let of = s.doc.manufacture.setup(&posted.id);
    of.is_some_and(|x| x.operations.iter().filter(|o| !o.suppressed).all(|o| posted.operations.iter().any(|p| p.id == o.id)))
}

/// What `post_as` asks for, as the naming rules take it.
fn post_as_of(r: &PostParams) -> PostAs {
    let attempt = |letter| PostAs::Try { letter, number: r.try_number };
    match r.post_as {
        PostAsParam::Program => PostAs::Program,
        PostAsParam::TryRough => attempt('R'),
        PostAsParam::TrySemiFinish => attempt('S'),
        PostAsParam::TryFinish => attempt('F'),
        PostAsParam::TryDrill => attempt('D'),
        PostAsParam::TryOther => attempt('T'),
        PostAsParam::Proven => PostAs::Proven,
        PostAsParam::NextRevision => PostAs::NextRevision,
    }
}

/// A red line for each of `programs`, posted as proven under `name`, that is not the program that
/// was tried last: what ran on the machine is not what this file holds (an edit since, in the
/// design or by hand). A tool loaded by hand has a program of its own, compared with its own try.
fn differs_from_last_try(folder: &Path, tried: &[Tried], programs: &[cam_post::Program], name: &ProgramName) -> Vec<String> {
    let written = |t: &&Tried| std::fs::metadata(folder.join(&t.file)).and_then(|m| m.modified()).ok();
    let Some(last) = tried.iter().filter(|t| t.piece.is_none()).max_by_key(written) else { return Vec::new() };
    let mut its: Vec<&Tried> = tried.iter().filter(|t| t.name == last.name).collect();
    its.sort_by_key(|t| t.piece);
    let mut out = Vec::new();
    if its.len() != programs.len() {
        out.push(format!(
            "this post makes {} program(s) and the last try, {}, had {}: something was changed after that try was posted",
            programs.len(),
            last.file,
            its.len()
        ));
    }
    for (t, program) in its.iter().zip(programs) {
        match std::fs::read(folder.join(&t.file)) {
            Ok(old) if tries::same_but_name((&String::from_utf8_lossy(&old), &t.name.to_string()), (&program.text, &name.to_string())) => {}
            Ok(_) => {
                out.push(format!(
                    "program O{:05} is not the same as the last try, {}: something was changed after that try was posted",
                    program.number, t.file
                ));
            }
            Err(e) => out.push(format!("program O{:05} could not be compared with the last try, {}: {e}", program.number, t.file)),
        }
    }
    out
}

/// The longest program path accepted, in bytes.
const MAX_PATH_BYTES: usize = 1024;

use super::manufacture_stock_check::{StockCheck, earlier_toolpaths, stock_check};
/// What an event is called in `cam.simulate`'s `issues`, and in words.
pub(crate) fn issue_of(operation: &str, name: &str, e: &cam_sim::SimEvent, units: impl Into<SheetUnits>) -> SimulationIssue {
    use cam_sim::{EventKind as K, ToolPart};
    // The flutes are in the part as a collision only on a rapid (at feed that is a gouge).
    let rapid = matches!(e.kind, K::RapidIntoStock { .. } | K::PartCollision { part: ToolPart::Flutes });
    issue_on(operation, name, e, rapid, units)
}

/// The kind of a hit of the machine's spindle on the stock.
pub(crate) const SPINDLE_HITS: &str = "spindle_hits_stock";

/// The kind of the tool's shank rubbing stock on a feed move: it seldom ruins a part, so it is said in
/// yellow. On a rapid, or in the part or a fixture, the shank is red like the rest of the tool.
pub(crate) const SHANK_RUBS: &str = "shank_rubs_stock";

/// The kind of a shank driven into stock on a feed move, not only rubbing it.
pub(crate) const SHANK_HITS: &str = "shank_hits_stock";

/// The kind of a hit a toolpath's own making found: the tool feeds into a fixture under the hole
/// ([`FindingKind::DrillsIntoFixture`]).
pub(crate) const DRILLS_INTO: &str = "drills_into_fixture";

/// The kind of a tool with no cutting edge at its middle feeding straight down into stock
/// ([`cam_sim::Plunge`]).
pub(crate) const PLUNGES: &str = "plunges_into_stock";

/// The red line of a toolpath that feeds straight down into stock with a tool that isn't center
/// cutting: `deepest` of `count` moves that do, the first of them `first` (its index). One line for
/// each toolpath, the same in Simulate, Post and on the setup sheet.
pub(crate) fn plunge_line(name: &str, deepest: f64, first: usize, count: usize, units: impl Into<SheetUnits>) -> String {
    let deep = length_words(deepest, units);
    let on = if count > 1 { format!("{count} moves from move {} on", first + 1) } else { format!("move {}", first + 1) };
    format!("{name}, {on}: feeds straight down into stock with a tool that isn't center cutting, {deep} deep")
}

/// [`plunge_line`] for what the stock check saw of one toolpath, marked at each of the moves.
/// `None` where it saw none.
pub(crate) fn plunge_issue(operation: &str, name: &str, plunges: &[cam_sim::Plunge], units: impl Into<SheetUnits>) -> Option<SimulationIssue> {
    let first = plunges.first()?;
    let worst = plunges.iter().fold(first, |a, b| if b.depth > a.depth { b } else { a });
    Some(SimulationIssue {
        operation: operation.into(),
        kind: PLUNGES.into(),
        message: plunge_line(name, worst.depth, first.move_index, plunges.len(), units),
        at: worst.at.iter().all(|v| v.is_finite()).then_some(worst.at),
        depth: worst.depth.is_finite().then_some(worst.depth),
        at_least: false,
        design_at: None,
        move_index: Some(first.move_index),
        also_at: plunges.iter().skip(1).map(|p| p.move_index).collect(),
        may_touch: false,
        rapid: false,
    })
}

/// What a red line of a hit on a rapid starts with, so it stands out from every other.
pub(crate) const RAPID: &str = "RAPID ";

/// A hit no deeper than this is said as only touching, not with a depth that reads as none, mm
/// (what rounds to 0.0000 in).
pub const ONLY_TOUCHES: f64 = 0.000_05 * 25.4;

/// A gouge's words, where no more is known of it than that.
const CUTS_IN: &str = "the tool cuts into the part";

/// A gouge's words where the part's inside corner radius is bigger than the tool's own, `corners`
/// the two in mm: George's shop words for what to look at, the model or the tool picked.
fn corner_words((part, tool): (f64, f64), units: impl Into<SheetUnits>) -> String {
    let units = units.into();
    let tool = if tool < 1e-6 { "which is sharp".to_string() } else { length_words(tool, units) };
    format!("the part's corner radius here ({}) is bigger than the tool's ({tool}), so the tool cuts into it", length_words(part, units))
}

/// [`issue_of`], told whether the move is a `rapid`: the words then say so first.
pub(crate) fn issue_on(operation: &str, name: &str, e: &cam_sim::SimEvent, rapid: bool, units: impl Into<SheetUnits>) -> SimulationIssue {
    use cam_sim::{EventKind as K, ToolPart};
    let units = units.into();
    let part = |p: ToolPart| match p {
        ToolPart::Flutes => "the flutes",
        ToolPart::Shank => "the shank",
        ToolPart::Holder => "the holder",
        ToolPart::Spindle => "the machine's spindle",
    };
    let (kind, what) = match e.kind {
        K::RapidIntoStock { part: p @ ToolPart::Spindle } => (SPINDLE_HITS, part(p).to_string()),
        K::StockCollision { part: p @ ToolPart::Spindle } => (SPINDLE_HITS, format!("{} hits the stock", part(p))),
        K::RapidIntoStock { part: p } => ("rapid_into_stock", part(p).to_string()),
        K::StockCollision { part: p @ ToolPart::Shank } => (SHANK_RUBS, format!("{} rubs material on a feed move", part(p))),
        K::StockCollision { part: p } => ("holder_hits_stock", format!("{} rubs material on a feed move", part(p))),
        K::Gouge => ("gouge", CUTS_IN.to_string()),
        K::PartCollision { part: p } if rapid => ("part_collision", part(p).to_string()),
        K::PartCollision { part: p } => ("part_collision", format!("{} hits the part", part(p))),
        K::FixtureCollision { part: p } if rapid => ("fixture", part(p).to_string()),
        K::FixtureCollision { part: p } => ("fixture", format!("{} hits a fixture", part(p))),
        K::OutOfTravel { axis, value } => {
            // A linear axis in the design's units, a rotary one in degrees (its joint value is radians).
            let at = if matches!(axis, 'X' | 'Y' | 'Z') { length_words(value, units) } else { format!("{:.3}°", value.to_degrees()) };
            ("travel", format!("axis {axis} goes past its travel ({at})"))
        }
        K::Unreachable => ("unreachable", "the machine cannot reach the tool's position".to_string()),
    };
    // Measured to the nearest face of the part, which in a thin floor or beside a wall is not the
    // one the tool came in by.
    let at_least =
        !e.went_in && matches!(e.kind, K::Gouge | K::PartCollision { .. } | K::FixtureCollision { .. }) || e.aside.is_some_and(|a| a.at_least);
    // Past stock standing beside it: how far in from its side is how deep the tool is. How tall the
    // stock stands is said as that: "the flutes, 0.3 in deep" was a ball a few thousandths wider
    // than its neck going up past stock .3 tall.
    let depth = e.aside.map_or(e.depth, |a| a.by);
    let tall = || format!("the side of stock {} tall", length_words(e.depth, units));
    let what = match (e.aside, e.kind) {
        (Some(_), K::StockCollision { part: p }) => format!("{} rubs {} on a feed move", part(p), tall()),
        (Some(_), _) => format!("{what} through {}", tall()),
        (None, _) => what,
    };
    // How far: into material, or past a travel limit (a rotary's in degrees, from radians).
    let amount = match e.kind {
        K::OutOfTravel { axis, .. } if !matches!(axis, 'X' | 'Y' | 'Z') => format!("{:.3}° over", e.depth.to_degrees()),
        K::OutOfTravel { .. } => format!("{} over", length_words(e.depth, units)),
        K::Unreachable => format!("{} deep", length_words(e.depth, units)),
        _ if depth < ONLY_TOUCHES && at_least => "touching, maybe deeper".to_string(),
        _ if depth < ONLY_TOUCHES => "only touching".to_string(),
        _ if at_least => format!("at least {} deep", length_words(depth, units)),
        _ => format!("{} deep", length_words(depth, units)),
    };
    let into = match kind {
        "rapid_into_stock" | SPINDLE_HITS => "through stock",
        "fixture" => "into a fixture",
        _ => "into the part",
    };
    let message = if rapid {
        format!("{RAPID}{into}: {name}, move {}, {what}, {amount}", e.move_index + 1)
    } else {
        format!("{name}, move {}: {what}, {amount}", e.move_index + 1)
    };
    SimulationIssue {
        operation: operation.into(),
        kind: kind.into(),
        message,
        at: e.at.iter().all(|v| v.is_finite()).then_some(e.at),
        depth: depth.is_finite().then_some(depth),
        at_least,
        design_at: None,
        move_index: Some(e.move_index),
        also_at: Vec::new(),
        may_touch: false,
        rapid,
    }
}

/// What Simulate and Post say of `toolpaths` against the part and the fixtures: each hit, and what
/// could not be checked.
#[cfg(test)]
pub(crate) fn issues_with(s: &Session, setup: &Setup, toolpaths: &[(String, Arc<Toolpath>)]) -> (Vec<SimulationIssue>, Vec<String>) {
    let units = SheetUnits::from(solidcraft_cam_sheet::DisplayUnits::Inches);
    let found = part_issues(s, setup, toolpaths, &Watch { cancel: &|| false, progress: &|_| {} }, false, units, None);
    (found.hits, found.unchecked)
}

/// The most part and fixture hits a result lists; the rest are counted in a warning.
pub const MAX_PART_HITS: usize = 50;

/// How the setup sheet's line about a stock size worked out by Simulate ends.
const MEASURE_IT: &str = ": measure it";

/// Of what the check on the machine and the stock check say, the lines the one at the machine needs
/// on the setup sheet: where each offset has to be, and what nobody checked beside the spindle.
fn for_the_paper(lines: &[String]) -> Vec<String> {
    let needed = |l: &&String| {
        l.contains(super::manufacture_machine_check::PROBE_BETWEEN)
            || l.starts_with(super::manufacture_machine_check::CHECKED_WITH)
            || l.contains(super::manufacture_stock_check::NOZZLES)
    };
    let mut out: Vec<String> = Vec::new();
    for line in lines.iter().filter(needed) {
        if !out.contains(line) {
            out.push(line.clone());
        }
    }
    out
}

/// What the part check found on a setup's toolpaths.
#[derive(Default)]
struct PartIssues {
    /// Each place a tool meets the part or a fixture, those on a rapid first, then the deepest;
    /// at most [`MAX_PART_HITS`] and past them only each operation's worst of each kind.
    hits: Vec<SimulationIssue>,
    /// Notes that hold nothing back (how many more hits there are).
    notes: Vec<String>,
    /// What was checked another way, so nothing to look into.
    details: Vec<String>,
    /// What was not checked, and why. Said in red like a hit (Bench Ben's review: a
    /// check that did not run must not read as clear).
    unchecked: Vec<String>,
    /// The operations in `unchecked`, each with its line.
    operations: Vec<(String, String)>,
    /// Something in `unchecked` is no one operation's: the check failed or was stopped.
    whole: bool,
    /// What the part and the fixtures say of each stick-out, where it was asked for.
    stick_outs: Vec<(String, super::manufacture_stick_out::Around)>,
}

/// What a probe operation's moves were and were not checked against: Generate looks at the part
/// and the fixtures (`cam_toolpath::probe`), and the part check at the fixtures again as they are now.
fn probe_checked(setup: &Setup) -> &'static str {
    if holds_something(setup) {
        "checked against the part when generated and against the fixtures as they are now, not against the stock left"
    } else {
        "checked against the part when generated, not against the stock left"
    }
}

/// Whether `setup` has a fixture, from the library or drawn in the design.
fn holds_something(setup: &Setup) -> bool {
    !setup.workholding.is_empty() || !setup.fixture_bodies.is_empty()
}

/// `out` as a command answers it: its lines are read on the screen, so their lengths are in the
/// design's unit alone (George: the shop works in inches only). The setup sheet's, written from the
/// same lines, keep both.
fn on_screen(cmd: &str, out: impl serde::Serialize, units: SheetUnits) -> Result<Value> {
    fn alone(v: &mut Value, units: SheetUnits, said: bool) {
        match v {
            Value::String(line) if said => *line = units.first_alone(line),
            Value::Array(all) => all.iter_mut().for_each(|v| alone(v, units, said)),
            Value::Object(all) => {
                for (key, v) in all.iter_mut() {
                    alone(v, units, matches!(key.as_str(), "alerts" | "rubs" | "unchecked" | "warnings" | "details" | "message" | "why"));
                }
            }
            _ => {}
        }
    }
    let mut value = serde_json::to_value(out).map_err(|e| bad(cmd, e.to_string()))?;
    alone(&mut value, units, false);
    Ok(value)
}

/// The one line that says what a setup's probe operations were not checked against; none when it
/// has none.
fn probe_note(setup: &Setup, probes: &[&Operation]) -> Option<String> {
    let names: Vec<&str> = probes.iter().map(|o| o.name.as_str()).collect();
    (!names.is_empty()).then(|| format!("Probing ({}): {}. Watch them the first time through", names.join(", "), probe_checked(setup)))
}

/// `setup`'s toolpaths checked against the part and its fixture bodies (cam-sim's exact check,
/// `manufacture_part_check`). A hit is data, never a refusal (George, 2026-12-06). With what the
/// `stock` check found of the stick-outs, what the part and the fixtures say of them too.
fn part_issues(
    s: &Session,
    setup: &Setup,
    toolpaths: &[(String, Arc<Toolpath>)],
    w: &Watch<'_>,
    every: bool,
    units: SheetUnits,
    stock: Option<&[(String, super::manufacture_stick_out::Found)]>,
) -> PartIssues {
    // A probe cuts nothing: its operations are checked against the fixtures alone, and what they
    // were checked against is said in one plain line.
    let probing = |op: &str| setup.operations.iter().find(|o| o.id == op && super::manufacture_toolpath::is_probing(o));
    // One with no toolpath has its own red line, and was checked against nothing.
    let not_made = |t: &Toolpath| t.findings.iter().any(|f| matches!(f.kind, FindingKind::NotMade { .. }));
    let (none, probes): (Vec<_>, Vec<_>) = toolpaths.iter().filter_map(|(op, t)| Some((probing(op)?, not_made(t)))).partition(|(_, none)| *none);
    let probes: Vec<&Operation> = probes.into_iter().map(|(o, _)| o).collect();
    let mut warnings: Vec<String> = probe_note(setup, &probes).into_iter().collect();
    // Not in red, but no clear mark in the tree either: not all of it was checked.
    let mut operations: Vec<(String, String)> = probes.iter().map(|o| (o.id.clone(), format!("{}: {}", o.name, probe_checked(setup)))).collect();
    operations.extend(none.iter().map(|(o, _)| (o.id.clone(), format!("{} has no toolpath, so it is not checked", o.name))));
    let held = holds_something(setup);
    let toolpaths: Vec<(String, Arc<Toolpath>)> =
        toolpaths.iter().filter(|(op, t)| probing(op).is_none() || (held && !not_made(t))).cloned().collect();
    let toolpaths = toolpaths.as_slice();
    if toolpaths.is_empty() {
        return PartIssues { notes: warnings, operations, ..PartIssues::default() };
    }
    // Each operation's check said as it starts (the check of one operation can be long).
    let started = |k: usize| {
        if let Some((op, _)) = toolpaths.get(k) {
            let m = &s.doc.manufacture;
            let named = m.find_operation(op).and_then(|(si, oi)| m.setups.get(si).and_then(|x| x.operations.get(oi)));
            let operation = named.map_or_else(|| op.clone(), |o| o.name.clone());
            (w.progress)(OutputStep::Part { done: k, of: toolpaths.len(), operation });
        }
    };
    let check = match stock {
        Some(stock) => super::manufacture_part_check::part_gouges_and_stick_outs(s, &setup.id, toolpaths, w.cancel, &started, every, stock),
        None => super::manufacture_part_check::part_gouges_watched(s, &setup.id, toolpaths, w.cancel, &started, every),
    };
    let check = match check {
        Ok(c) => c,
        Err(e) => {
            let unchecked = vec![format!("the part and fixtures could not be checked: {e}")];
            return PartIssues { unchecked, whole: true, notes: warnings, operations, ..PartIssues::default() };
        }
    };
    let wcs = super::manufacture_toolpath::Frame::of_wcs(&setup.wcs).ok();
    let name_of = |id: &str| setup.operations.iter().find(|o| o.id == id).map_or_else(|| id.to_string(), |o| o.name.clone());
    let on_rapid = |h: &super::manufacture_part_check::PartHit| {
        matches!(h.kind, cam_sim::EventKind::PartCollision { part: cam_sim::ToolPart::Flutes })
            || toolpaths
                .iter()
                .find(|(op, _)| *op == h.operation)
                .and_then(|(_, t)| t.moves.get(h.move_index))
                .is_some_and(|m| matches!(m.kind, model::MoveKind::Rapid))
    };
    let mut hits: Vec<(bool, super::manufacture_part_check::PartHit)> = check.hits.into_iter().map(|h| (on_rapid(&h), h)).collect();
    hits.sort_by(|(ra, a), (rb, b)| rb.cmp(ra).then(b.depth.total_cmp(&a.depth)));
    let total = hits.len();
    // Past the most listed, still each operation's worst of each kind, so none goes unsaid: a
    // fixture hit or a gouge never behind fifty deeper hits of the holder.
    let kind_of = |k: &cam_sim::EventKind| match k {
        cam_sim::EventKind::Gouge => 0u8,
        cam_sim::EventKind::PartCollision { .. } => 1,
        cam_sim::EventKind::FixtureCollision { part: cam_sim::ToolPart::Spindle } => 3,
        _ => 2,
    };
    let mut said = std::collections::BTreeSet::new();
    let issues: Vec<SimulationIssue> = hits
        .iter()
        .enumerate()
        .filter(|(k, (rapid, h))| said.insert((h.operation.as_str(), h.run.as_deref(), *rapid, kind_of(&h.kind))) || *k < MAX_PART_HITS)
        .map(|(_, (rapid, h))| {
            let design = [h.at.x, h.at.y, h.at.z];
            let event = cam_sim::SimEvent {
                move_index: h.move_index,
                kind: h.kind,
                depth: h.depth,
                at: wcs.as_ref().map_or([f64::NAN; 3], |f| f.point_in(design)),
                within_erosion: false,
                in_cut_skin: false,
                in_earlier_cut_skin: false,
                went_in: h.went_in,
                aside: None,
            };
            // In a setup cut in several vises, the vise it happens in ("Face 1 in vise-2 (G55)"),
            // and another vise's stock said as such, never as the part.
            let name = match &h.run {
                Some(run) => format!("{} {run}", name_of(&h.operation)),
                None => name_of(&h.operation),
            };
            let mut issue = issue_on(&h.operation, &name, &event, *rapid, units);
            if let Some(corners) = h.corners {
                issue.message = issue.message.replace(CUTS_IN, &corner_words(corners, units));
            }
            if probing(&h.operation).is_some() {
                for (cutter, probe) in [("the flutes", "the probe's ball"), ("the shank", "the probe's stem"), ("the holder", "the probe's body")] {
                    issue.message = issue.message.replace(cutter, probe);
                }
            }
            if let Some(met) = &h.met {
                let said = issue.message.replace("hits the part", &format!("hits {met}"));
                issue.message = match said.strip_prefix(RAPID).and_then(|l| l.strip_prefix("into the part")) {
                    Some(rest) => format!("{RAPID}into {met}{rest}"),
                    None => said,
                };
            }
            issue.design_at = design.iter().all(|v| v.is_finite()).then_some(design);
            issue
        })
        .collect();
    if total > issues.len() {
        warnings.push(format!("{} more places where a tool meets the part or a fixture are not listed", total - issues.len()));
    }
    let mut unchecked = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    // Not checked at all and checked only in part stay apart: under the go-through rule these
    // lines are all that stands between the programmer and a gouge, so neither may soften.
    for (op, why) in check.unchecked {
        if seen.insert((op.clone(), why.clone())) {
            let line = format!("{} is not checked against the part: {why}", name_of(&op));
            operations.push((op, line.clone()));
            unchecked.push(line);
        }
    }
    for (op, why) in check.partly {
        if seen.insert((op.clone(), why.clone())) {
            let line = format!("{} is not fully checked: {why}", name_of(&op));
            operations.push((op, line.clone()));
            unchecked.push(line);
        }
    }
    // One line for the setup, not one on each operation; the operations are marked only where it
    // is loose enough to matter.
    for loose in check.loose {
        let off = length_words(loose.off, units);
        let line = format!(
            "some corners or edges of {} are drawn up to {off} off, so a gouge smaller than that right at one of them is not seen",
            loose.body
        );
        if loose.operations.is_empty() {
            warnings.push(line);
        } else {
            operations.extend(loose.operations.into_iter().map(|op| (op, line.clone())));
            unchecked.push(line);
        }
    }
    if let Some(why) = super::manufacture_stock_check::no_spindle(&s.doc.manufacture, setup).filter(|_| !check.spindle_low.is_empty()) {
        let names: Vec<String> = check.spindle_low.iter().map(|op| name_of(op)).collect();
        warnings.push(format!("{why}{}{}", super::manufacture_said_once::LOW_BY_FIXTURE, names.join(", ")));
    }
    if !check.on_exact_faces.is_empty() {
        warnings.push(slow_check_line(&check.on_exact_faces));
    }
    if check.cancelled {
        unchecked.push("the part check was stopped before every toolpath was checked".into());
    }
    let whole = check.cancelled;
    // Several vises: the height the moves between them were checked at, said (Verify Vera).
    let mut details = Vec::new();
    for (op, holes, over) in &check.drill_over {
        let places = if *holes == 1 { "the hole is".to_string() } else { format!("{holes} holes are") };
        details.push(format!("{}: the drill is {} bigger than {places} drawn, so that is the size drilled", name_of(op), length_words(*over, units)));
    }
    if let Some(h) = check.link_height {
        let offset = check.link_offset.as_deref().unwrap_or("G54");
        details.push(format!(
            "the moves between vises were checked going over at {} on the work Z ({offset}), just over every vise, stock and pass; the program goes higher, to machine Z home (G53 Z0.)",
            length_words(h, display_units(s))
        ));
    }
    // A plain note: nothing was left unchecked that could have gone wrong (George, 2026-12-10).
    // Named with the tolerance it was made to, so the shop knows what it trusts (Verify Vera).
    // One line for all of one tolerance: there is one for each finish otherwise.
    let mut trusted: Vec<(String, Vec<String>)> = Vec::new();
    for op in &check.made_against_part {
        let tolerance = setup
            .operations
            .iter()
            .find(|o| o.id == *op)
            .map(super::manufacture_part_check::path_tolerance)
            .filter(|t| *t > 0.0)
            .map_or_else(String::new, |t| format!(" within its {} tolerance", length_words(t, units)));
        match trusted.iter_mut().find(|(t, _)| *t == tolerance) {
            Some((_, names)) => names.push(name_of(op)),
            None => trusted.push((tolerance, vec![name_of(op)])),
        }
    }
    details.extend(trusted.into_iter().map(|(tolerance, names)| match names.as_slice() {
        [one] => format!("{one} was made against the part{tolerance}, so its cuts are not checked against it again (its rapids and links are)"),
        _ => format!(
            "{} toolpaths were made against the part{tolerance}, so their cuts are not checked against it again (their rapids and links are): {}",
            names.len(),
            names.join(", ")
        ),
    }));
    PartIssues { hits: issues, notes: warnings, details, unchecked, operations, whole, stick_outs: check.stick_outs }
}

/// What is said of `bodies` whose model would not make facets
/// ([`super::manufacture_part_check::PartCheck::on_exact_faces`]).
fn slow_check_line(bodies: &[String]) -> String {
    format!(
        "the model of {} is too faulty or too big for the quick check, so its check takes longer; near a faulty face a red line can be wrong or missing",
        bodies.join(", ")
    )
}

/// The programs for `setup`, posted with its machine's own post (`crates/cam-post`): one, or
/// more when a tool is loaded by hand (each such tool gets a program of its own). They take
/// `numbers` in order, and past those the next free ones that are not in `others`.
fn post_program(
    m: &Manufacture,
    setup: &Setup,
    numbers: &[u32],
    others: &BTreeSet<u32>,
    comment: &str,
    toolpaths: &[Toolpath],
    part_file: Option<cam_post::PartFile<'_>>,
) -> std::result::Result<Vec<cam_post::Program>, String> {
    let id = setup.machine.as_deref().ok_or("the setup has no machine: edit the setup and pick one, then post")?;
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
    let program_number = numbers.first().copied().ok_or("the setup has no program number")?;
    let mut job = cam_post::PostJob {
        program_number,
        comment: comment.to_string(),
        machine,
        tools: &m.tools,
        setups: vec![cam_post::PostSetup { setup, toolpaths }],
        kinematics: kinematics.as_ref().map(|k| k as &dyn cam_post::RotaryKinematics),
        options: machine.post_defaults.clone(),
        program_names: Vec::new(),
        part_file,
    };
    let pieces = cam_post::plan_programs(&job).map_err(|e| e.to_string())?;
    if pieces.len() > 1 {
        let mut taken: BTreeSet<u32> = others.iter().chain(numbers).copied().collect();
        let mut last = program_number;
        for (i, piece) in pieces.iter().enumerate() {
            last = match numbers.get(i) {
                Some(n) => *n,
                None => filing::next_free_number(last, &taken).ok_or("every program number is taken")?,
            };
            taken.insert(last);
            job.program_names.push((last, cam_post::haas::program_name(comment, piece.hand_loaded_tool)));
        }
    }
    cam_post::post_programs(&job).map_err(|e| e.to_string())
}

/// The programs of `toolpaths`, leaving out each operation the post refuses (a move or code the
/// control has no correct form for), with the id and a line per one left out. `part_file`
/// is for a program with some of the setup's toolpaths. Refused as a whole only when nothing can be
/// posted for a reason that is not one operation's (no machine).
pub(crate) fn post_what_can_be(
    m: &Manufacture,
    setup: &Setup,
    numbers: &[u32],
    others: &BTreeSet<u32>,
    comment: &str,
    toolpaths: &[Toolpath],
    part_file: Option<cam_post::PartFile<'_>>,
) -> std::result::Result<(Vec<cam_post::Program>, Vec<(String, String)>), String> {
    if toolpaths.is_empty() {
        return Ok((Vec::new(), Vec::new()));
    }
    let whole = match post_program(m, setup, numbers, others, comment, toolpaths, part_file) {
        Ok(p) => return Ok((p, Vec::new())),
        Err(e) => e,
    };
    let name_of = |id: &str| setup.operations.iter().find(|o| o.id == id).map_or_else(|| id.to_string(), |o| o.name.clone());
    // Which operations the post refuses, each asked alone.
    let mut kept = Vec::new();
    let mut left_out = Vec::new();
    for t in toolpaths {
        match post_program(m, setup, numbers, others, comment, std::slice::from_ref(t), part_file) {
            Ok(_) => kept.push(t.clone()),
            Err(e) => left_out.push((t.operation.clone(), format!("{} is left out of the program: {e}", name_of(&t.operation)))),
        }
    }
    if kept.is_empty() {
        // Nothing posts alone either: a reason of the whole setup (its machine), so refused.
        return Err(whole);
    }
    match post_program(m, setup, numbers, others, comment, &kept, part_file) {
        Ok(p) => Ok((p, left_out)),
        Err(e) => Err(e),
    }
}

/// Whether `programs` cut nothing: every operation of `toolpaths` was `refused` by the post, or
/// left out by the program itself with a warning.
fn nothing_posted(toolpaths: &[Toolpath], programs: &[cam_post::Program], refused: &[(String, String)]) -> bool {
    let left_out = |id: &str| {
        refused.iter().any(|(r, _)| r == id) || programs.iter().flat_map(|p| &p.warnings).any(|w| w.left_out && w.operation.as_deref() == Some(id))
    };
    toolpaths.iter().all(|t| left_out(&t.operation))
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
pub(crate) fn utc_now() -> Option<String> {
    let since = web_time::SystemTime::now().duration_since(web_time::UNIX_EPOCH).ok()?;
    Some(iso_utc(since.as_secs()))
}

/// A length of `mm` in the design's units, as the shop reads it: inches to four places, or mm to
/// three (Vera on #419: the shop works in inches).
pub(crate) fn length_words(mm: f64, units: impl Into<SheetUnits>) -> String {
    let units = units.into();
    units.write(|u| match u {
        DisplayUnits::Inches => format!("{:.4} in", mm / 25.4),
        DisplayUnits::Millimetres => format!("{mm:.3} mm"),
    })
}

pub(crate) fn display_units(s: &Session) -> DisplayUnits {
    if s.doc.units.trim().eq_ignore_ascii_case("in") { DisplayUnits::Inches } else { DisplayUnits::Millimetres }
}

/// The units a program's sheet and red lines are written in: the design's, and the other one after
/// it unless `dual` says not to (George: dual dimensions on the setup sheet, always).
pub(crate) fn sheet_units(s: &Session, dual: Option<bool>) -> SheetUnits {
    SheetUnits { first: display_units(s), dual: dual.unwrap_or(true) }
}

fn generator() -> String {
    format!("SolidCraft {}", env!("CARGO_PKG_VERSION"))
}

/// The sheet of one setup (the program's other setups are left out, but count for its index).
fn build_sheet(s: &Session, setup: &Setup, toolpaths: &[Toolpath], program: Option<&sheet::Program>, units: SheetUnits) -> SetupSheet {
    build_sheet_with(s, setup, toolpaths, program, units, None, None)
}

/// [`build_sheet`] naming the pictures written beside it, with the posted program's time.
fn build_sheet_with(
    s: &Session,
    setup: &Setup,
    toolpaths: &[Toolpath],
    program: Option<&sheet::Program>,
    units: SheetUnits,
    pictures: Option<&Pictures>,
    program_time: Option<NcTime>,
) -> SetupSheet {
    let m = &s.doc.manufacture;
    let generator = generator();
    let mut setup_extras = sheet::SetupExtras { program_time, ..workholding_extras(setup, fixture_stock_box(s, setup)) };
    // A body's box, or what the setups before left of theirs.
    let left = super::manufacture_toolpath::stock_left(s, setup);
    let boxed = left.map(|l| l.size).or_else(|| fixture_stock_box(s, setup));
    setup_extras.stock_box = boxed.map(|(min, max)| sheet::BoxWcs { min, max });
    let mut tool_pictures = std::collections::BTreeMap::new();
    if let Some(p) = pictures {
        setup_extras.picture = p.setup.clone();
        setup_extras.plan_picture = p.top.clone();
        tool_pictures = p.tools.clone();
    }
    let extras = std::collections::BTreeMap::from([(setup.id.clone(), setup_extras)]);
    let order: Vec<String> = m.setups.iter().map(|x| x.id.clone()).collect();
    let created = utc_now();
    let design = (!s.doc.name.trim().is_empty()).then_some(s.doc.name.as_str());
    let mut out = sheet::build(&SheetInput {
        generator: &generator,
        display_units: units.first,
        dual_units: units.dual,
        job: &s.cam_job,
        design,
        program,
        setups: std::slice::from_ref(setup),
        tools: &m.tools,
        toolpaths,
        machines: &m.machines,
        created: created.as_deref(),
        setup_order: &order,
        extras: &extras,
        tool_pictures: &tool_pictures,
    });
    match left {
        Some(l) if !l.cut => {
            out.warnings
                .push(format!("{}: the stock size is from before the last setup cut it. Simulate, then post again, for what is left", setup.name));
        }
        Some(l) => {
            let within = l.within.map_or_else(String::new, |w| format!(" and can be up to {} too big", length_words(w, units)));
            out.warnings.push(format!("{}: the stock size is from the simulation{within}{MEASURE_IT}", setup.name));
        }
        None => {}
    }
    out
}

/// The setup's workholding as the sheet shows it: each fixture with the jaws it takes, and what
/// placing it found (jaws picked or missing, a shallow grip, an opening that does not hold).
/// `stock_box` as [`fixture_stock_box`] has it. One that can't be placed is listed all the same,
/// with the jaws picked for it: the machinist loads it either way.
pub(super) fn workholding_extras(setup: &Setup, stock_box: Option<StockBox>) -> sheet::SetupExtras {
    let placed = solidcraft_cam_fixture::place_setup(setup, stock_box).ok();
    let workholding = setup
        .workholding
        .iter()
        .enumerate()
        .map(|(i, u)| {
            let fitted = placed.as_ref().map_or_else(|| u.config.jaw_set.clone(), |p| p.fixtures.get(i).and_then(|f| f.jaw_set.clone()));
            let set = fitted.as_ref().and_then(|n| u.def.jaw_sets.iter().find(|j| &j.name == n));
            let said = set.and_then(|s| solidcraft_cam_fixture::pair::words(u, s)).or_else(|| fitted.clone());
            let how = [said, solidcraft_cam_fixture::reversed::words(u, set)];
            let how: Vec<String> = how.into_iter().flatten().collect();
            sheet::SheetFixture {
                id: u.use_id().to_string(),
                name: u.def.name.clone(),
                jaws: (!how.is_empty()).then(|| how.join(", ")),
                offset: u.offset.and_then(sheet::work_offset_code),
                // Only a link the library would keep: the sheet makes it one to press.
                proshop: u.def.proshop.clone().filter(|l| solidcraft_cam_fixture::edit::proshop_link_is_valid(l)),
            }
        })
        .collect();
    sheet::SetupExtras { workholding, placement_findings: placed.map(|p| p.findings).unwrap_or_default(), ..sheet::SetupExtras::default() }
}

/// The simulation report from the setup's sheet numbers and the stock check.
pub(crate) fn report(setup: &Setup, sheet: &SetupSheet, toolpaths: &[Toolpath], stock: StockCheck) -> SimulateResult {
    let mut out = SimulateResult { setup: setup.id.clone(), ..SimulateResult::default() };
    let Some(sh) = sheet.setups.first() else {
        return out;
    };
    // In every vise the setup is cut in, as the sheet and a toolpath's row count them.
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
    out.cycle_time_leaves_out.clone_from(&sh.cycle_time_leaves_out);
    out.warnings = sheet.warnings.clone();
    // A Manual NC entry moves nothing the simulation can follow: one plain note each (plan
    // "Manual NC finish").
    for tp in toolpaths {
        if let Some(note) = manual_note(tp) {
            let name = out.operations.iter().find(|o| o.operation == tp.operation).map_or(tp.operation.as_str(), |o| o.name.as_str());
            out.warnings.push(format!("{name}: {note}"));
        }
    }
    for o in out.operations.iter().filter(|o| !o.generated) {
        out.issues.push(SimulationIssue {
            operation: o.operation.clone(),
            kind: "not_generated".into(),
            message: format!("{} has no toolpath yet", o.name),
            at: None,
            depth: None,
            at_least: false,
            design_at: None,
            move_index: None,
            also_at: Vec::new(),
            may_touch: false,
            rapid: false,
        });
    }
    if toolpaths.is_empty() {
        out.warnings.push("no toolpath is generated yet, so nothing was checked".into());
    } else {
        out.checked = stock.unchecked.is_empty();
        out.issues.extend(stock.issues);
        out.warnings.extend(stock.notes);
        out.warnings.extend(stock.details);
        out.unchecked.extend(stock.unchecked);
    }
    if out.cycle_time.is_none() {
        out.warnings.push("no machine is set for this setup, so rapid and cycle times are unknown".into());
    }
    out
}

/// What Simulate says of a Manual NC entry's toolpath, which it passes over; `None` for any other
/// toolpath and for a comment, which changes nothing.
fn manual_note(tp: &Toolpath) -> Option<&'static str> {
    use solidcraft_doc::manufacture::model::{ManualAction, MoveKind};
    tp.moves.iter().find_map(|m| match &m.kind {
        MoveKind::Manual { action } => match action {
            ManualAction::Comment { .. } => None,
            ManualAction::Stop { .. } | ManualAction::OptionalStop => Some("not simulated, the machine stops here"),
            ManualAction::Dwell { .. } => Some("not simulated, the machine waits here (the wait is in the cycle time)"),
            ManualAction::PassThrough { .. } => Some("typed lines are not simulated, they run on the machine only"),
            ManualAction::BreakCheck { .. } => Some("the tool break check is not simulated, the tool goes to the tool setter to be measured"),
        },
        _ => None,
    })
}

fn the_setup(cmd: &str, s: &Session, id: &str) -> Result<Setup> {
    // With what its pre-op link says (`Setup::made_by`), and whether its soft jaws were cut to the
    // part as it was, for the sheet and the red warnings, and the vises it also runs in checked
    // against the workholding as it is now: one edited since, say turned, is left out and named.
    let m = &s.doc.manufacture;
    m.setup(id)
        .map(|x| solidcraft_doc::manufacture::setup_for_readers(&m.setups, &super::manufacture_stock_joint::follow(s, x)))
        .map(|x| super::manufacture_soft_jaws::with_findings(x, s))
        .map(|x| super::manufacture_fixture_piece::with_elsewhere(s, super::manufacture_stock_joint::with_misses(s, x)))
        .map(|x| super::manufacture_stock_holding::with_heights(s, x))
        .map(|x| super::manufacture_fixtures::with_library_changes(s, x))
        .map(|mut x| {
            x.findings.extend(super::manufacture_stock_follow::stock_finding(s, &x));
            x
        })
        .ok_or_else(|| bad(cmd, format!("no setup {id:?}")))
}

/// What the toolpaths' own findings leave not checked or not done as asked, said per operation:
/// each kind that once held the post ([`FindingKind::holds_post`]). Each is said in red like an
/// unchecked part check (Verify Vera, 2026-12-07).
pub(crate) fn finding_holds(setup: &Setup, toolpaths: &[(String, Arc<Toolpath>)], units: impl Into<SheetUnits>) -> Vec<String> {
    let units = units.into();
    let mut out: Vec<String> = Vec::new();
    for (_, line) in finding_holds_of(setup, toolpaths, units, |_| true) {
        if !out.contains(&line) {
            out.push(line);
        }
    }
    out
}

/// [`finding_holds`], each line with the operation it is about: `None` for the setup's own
/// (its zero, its stock), which no one operation carries. Only the kinds `take` takes.
fn finding_holds_of(
    setup: &Setup,
    toolpaths: &[(String, Arc<Toolpath>)],
    units: SheetUnits,
    take: fn(&FindingKind) -> bool,
) -> Vec<(Option<String>, String)> {
    let name_of = |id: &str| setup.operations.iter().find(|o| o.id == id).map_or_else(|| id.to_string(), |o| o.name.clone());
    let fixture_of = |id: &str| setup.workholding.iter().find(|w| w.def.id == id).map_or_else(|| id.to_string(), |w| w.def.name.clone());
    // The toolpaths made without a fixture for one reason: one line names them all.
    let without = |kind: &FindingKind| -> Vec<String> {
        toolpaths.iter().filter(|(_, t)| t.findings.iter().any(|f| f.kind == *kind)).map(|(id, _)| name_of(id)).collect()
    };
    let mut out = Vec::new();
    for (id, t) in toolpaths {
        for f in t.findings.iter().filter(|f| f.kind.holds_post() && take(&f.kind)) {
            let op = name_of(id);
            let whose = (!matches!(f.kind, FindingKind::ZeroPicksMoved { .. } | FindingKind::StockChangeBroken { .. })).then(|| id.clone());
            let line = match &f.kind {
                // The setup's own line says it once, for every operation.
                FindingKind::FixtureUnchecked { reason, .. } if reason == super::manufacture_fixture_keepout::PLACE_GUESSED => continue,
                FindingKind::FixtureUnchecked { fixture, reason } if model::kept_off_as_drawn(reason) => {
                    format!("{op} keeps off {} where it is drawn, but {reason}", fixture_of(fixture))
                }
                FindingKind::FixtureUnchecked { fixture, reason } => {
                    let ops = without(&f.kind);
                    let (were, are) = if ops.len() > 1 { ("were", "they are") } else { ("was", "it is") };
                    format!("{} {were} made without fixture {} ({reason}), so {are} not checked against it", ops.join(", "), fixture_of(fixture))
                }
                FindingKind::HeightUnresolved { height, why } => {
                    format!("{op}'s {height} height could not be worked out ({why}), so it was made from its last heights")
                }
                FindingKind::EditSkipped { edit, .. } => {
                    format!("{op}: the hand edit {edit} could not be made, so the toolpath is not the one that was edited")
                }
                // The setup's, not the operation's: said once whichever toolpaths carry it.
                kind @ FindingKind::ZeroPicksMoved { .. } => zero_line(kind, units).unwrap_or_default(),
                FindingKind::StockChangeBroken { setup, change } => model::stock_change_broken_text(setup, change),
                FindingKind::LockedNotChecked => {
                    format!("{op} is an imported toolpath not yet checked against the part, fixtures and stock as they are now")
                }
                FindingKind::LockedModelChanged { import } => {
                    format!("{op} is an imported toolpath made for an older version of model {import}")
                }
                FindingKind::LockedMovesMissing => format!("{op} is an imported toolpath whose moves are missing or damaged"),
                FindingKind::LockedHolderUnproved { reason } => {
                    format!("{op} is an imported toolpath whose holder is not proved clear ({reason})")
                }
                FindingKind::ImportGap { text } => format!("{op} was rebuilt from an imported job without this: {text}"),
                FindingKind::Pasted { check } => format!("{op} was pasted. {}", check.words(&|mm| length_in(mm, units))),
                FindingKind::ImportNotCompared => {
                    format!("{op} was rebuilt from an imported job and is not yet compared with its original toolpath")
                }
                FindingKind::ImportOriginalActive { original } => {
                    format!("{op} and its original imported toolpath {original} are both on, so both would cut")
                }
                FindingKind::DeepFirstCut { over, depth } => format!(
                    "{op}'s first pass cuts {} deep: {} of stock still stands over its top. Face the stock off first, or raise the top",
                    length_in(*depth, units),
                    length_in(*over, units)
                ),
                FindingKind::ImportCutsDeeper { by, at_least, .. } => {
                    format!(
                        "{op} cuts {} {} deeper or wider than its original imported toolpath",
                        if *at_least { "at least" } else { "up to" },
                        length_in(*by, units)
                    )
                }
                FindingKind::ImportLeavesMore { by, at_least, .. } => {
                    format!(
                        "{op} leaves {} {} more than its original imported toolpath",
                        if *at_least { "at least" } else { "up to" },
                        length_in(*by, units)
                    )
                }
                FindingKind::ImportCompareCoarse { cell } => {
                    format!("{op} was compared with its original imported toolpath only on a {} grid", length_in(*cell, units))
                }
                FindingKind::NotMade { why, lengths } => {
                    format!("{op} has no toolpath, so it is left out: {}", model::note_text(why, lengths, |mm| length_in(mm, units)))
                }
                FindingKind::LeftUncut { why, lengths } | FindingKind::ProbeWarning { why, lengths } => {
                    format!("{op}: {}", model::note_text(why, lengths, |mm| length_in(mm, units)))
                }
                // Work the toolpath left undone, in the words the setup sheet uses (Paul's
                // look-alike, 2026-12-19: a probe's left-out cycle read "a finding this version
                // does not know").
                FindingKind::ProbeCycleLeftOut { cycle, feature, why } => {
                    let why = match why {
                        model::ProbeLeftOut::NoClearApproach => "no clear way to it",
                        model::ProbeLeftOut::WallTooShort => "the wall is too short for the stylus",
                        model::ProbeLeftOut::FixtureUnder => "a fixture is too close under the ball",
                        model::ProbeLeftOut::Collision => "the probe would hit something on the way",
                        model::ProbeLeftOut::TooNarrow => "too narrow for the stylus",
                        model::ProbeLeftOut::NotSupported => "this probe cycle is not posted yet",
                    };
                    format!(
                        "{op}: probe cycle not posted, {} at {feature} ({why}), so the work offset is not checked there",
                        sheet::probe_name(*cycle)
                    )
                }
                FindingKind::ScribeLineLeftOut { line, why } if line.is_empty() => format!("{op}: nothing scribed ({why})"),
                FindingKind::ScribeLineLeftOut { line, why } => format!("{op}: scribe line {line} not marked ({why})"),
                FindingKind::EngraveCharsLeftOut { cut, left_out } => format!("{op}: {}", model::engrave_left_out_text(cut, left_out)),
                FindingKind::ProbeEmptyFixture => {
                    format!("{op} probes the fixture where the stock sits: run it with the fixture empty, or the probe comes down on the stock")
                }
                FindingKind::ProbeTurnedJaw { jaw } => {
                    format!("{op} probes the back of {jaw}: that jaw is reversed, so pick the face that holds the stock")
                }
                FindingKind::ProbeNearFixture { fixture, gap } => {
                    format!(
                        "{op}: the probe's tip passes only {} above {fixture}: type a smaller Depth, or hold the stock higher",
                        length_in(*gap, units)
                    )
                }
                FindingKind::PickLeftOut { why, .. } => format!("{op}: a pick was left out and not cut ({why})"),
                FindingKind::ChamferWidthUnconfirmed { .. } => {
                    format!("{op}: saved before Width meant the extra past a modeled chamfer, so it is cut as before: open it, check Width and save")
                }
                FindingKind::HoleNotOpen { stands } => {
                    format!(
                        "{op}: a hole is not open, {} of material may still stand in it where the tool comes down: drill it first",
                        length_in(*stands, units)
                    )
                }
                FindingKind::RapidsIntoStock { into } => {
                    format!("{op}: rapids down into {} of stock still over a hole: raise its Top, or cut that stock away first", length_in(*into, units))
                }
                FindingKind::DeeperThanFlutes { cut, flutes } => format!(
                    "{op}: each pass is {} deep and the tool has {} of flute: cut less deep, or use a tool with longer flutes",
                    length_in(*cut, units),
                    length_in(*flutes, units)
                ),
                FindingKind::StockNotRoughed { depth, length } => {
                    format!(
                        "{op}: cuts stock no roughing took, {} deep, over {} of cut: rough there first",
                        length_in(*depth, units),
                        length_in(*length, units)
                    )
                }
                FindingKind::StraightIntoStock { depth, no_ramp: true } => {
                    let depth = length_in(*depth, units);
                    format!("{op}: comes straight down into stock, {depth} deep, with no ramp set: drill there first or set a ramp angle")
                }
                FindingKind::StraightIntoStock { depth, no_ramp: false } => {
                    format!("{op}: comes straight down into stock, {} deep: drill there first, don't run it as it is", length_in(*depth, units))
                }
                FindingKind::ModelBodyLeftOut { why, .. } => format!("{op}: this toolpath's own model: {why}"),
                FindingKind::PartNotKept { why, .. } => format!("{op}: part not kept off, check the cut ({why})"),
                FindingKind::DrillsIntoFixture { fixture, depth } => drills_into_line(&op, fixture, *depth, units),
                FindingKind::DrillsIntoPart { body, depth } => {
                    format!("{op}: the tool goes {} into {body}, another body of the part", length_in(*depth, units))
                }
                FindingKind::WiderThanHole { tool, hole, drill, cut } => {
                    let (tool, hole) = (length_in(*tool, units), length_in(*hole, units));
                    let not = if *drill { "" } else { ", not a drill," };
                    let left = if *cut { "" } else { ", so it is not drilled" };
                    format!("{op}: the {tool} tool{not} is too big for a {hole} hole{left}")
                }
                FindingKind::PartBlocked { body, length } if *length <= 0.0 => {
                    format!("{op}: a place is left out, the tool would hit {body}, another body of the part")
                }
                FindingKind::PartBlocked { body, length } => {
                    format!("{op}: part body {body} is in the way, {} of cutting left out", length_in(*length, units))
                }
                FindingKind::AngleProbeNotFirst { before } => {
                    format!("{op} measures the part's angle, but {before} runs before it, on the part before its angle is corrected")
                }
                _ => format!("{op} has a finding this version does not know, so it is not checked"),
            };
            if !line.is_empty() && !out.iter().any(|(w, l)| *w == whose && *l == line) {
                out.push((whose, line));
            }
        }
    }
    out
}

/// The red line of a [`FindingKind::DrillsIntoFixture`], the same in Simulate, in Post and on the
/// sheet, so that it is said once.
fn drills_into_line(op: &str, fixture: &str, depth: f64, units: SheetUnits) -> String {
    format!("{op}: the tool goes {} into {fixture}: stop it higher or move the fixture", length_in(depth, units))
}

/// Whether a finding is a hit, not something left unchecked.
fn is_hit(kind: &FindingKind) -> bool {
    matches!(kind, FindingKind::DrillsIntoFixture { .. })
}

/// The hits the toolpaths' own making found, less those the part check already has at the same
/// hole (`hits`). In Simulate they stand as hits: "Not wholly checked: the tool goes 0.0171" into
/// the vise" read as a check that had not finished (George's first part, 2026-12-25).
fn made_hits(setup: &Setup, toolpaths: &[(String, Arc<Toolpath>)], hits: &[SimulationIssue], units: SheetUnits) -> Vec<SimulationIssue> {
    use super::manufacture_toolpath::{Frame, toolpath_frame};
    /// How far beside a hole's middle a hit the check found may be and still be the same one, mm.
    const SAME_HOLE: f64 = 0.1;
    let wcs = Frame::of_wcs(&setup.wcs).ok();
    let mut out = Vec::new();
    for (id, t) in toolpaths {
        let name = setup.operations.iter().find(|o| o.id == *id).map_or(id.as_str(), |o| o.name.as_str());
        let frame = wcs.as_ref().map(|w| toolpath_frame(w, t));
        for f in &t.findings {
            let FindingKind::DrillsIntoFixture { fixture, depth } = &f.kind else { continue };
            let there = |h: &SimulationIssue| {
                let at = h.design_at.zip(frame.as_ref()).map(|(d, frame)| frame.point_in(d));
                h.kind == "fixture"
                    && h.operation == *id
                    && !h.may_touch
                    && at.is_some_and(|a| (a[0] - f.at[0]).abs() <= SAME_HOLE && (a[1] - f.at[1]).abs() <= SAME_HOLE)
            };
            if hits.iter().any(there) {
                continue;
            }
            let design = frame.as_ref().map(|frame| frame.point_out(f.at)).filter(|d| d.iter().all(|v| v.is_finite()));
            out.push(SimulationIssue {
                operation: id.clone(),
                kind: DRILLS_INTO.into(),
                message: drills_into_line(name, fixture, *depth, units),
                at: design.zip(wcs.as_ref()).map(|(d, w)| w.point_in(d)),
                depth: depth.is_finite().then_some(*depth),
                at_least: false,
                design_at: design,
                move_index: None,
                also_at: Vec::new(),
                may_touch: false,
                rapid: false,
            });
        }
    }
    worst_first(out)
}

/// The setup's own findings (the zero, the workholding), one red line each, in the sheet's words
/// (Verify Vera, 2026-12-08: a zero nobody set is red, like one whose picks moved).
/// With them, what placing the workholding finds (jaws wanted but missing, a typed opening that
/// does not hold the stock), each fixture by its own name. Only the red ones (`SetupFinding::is_red`): a jaw set picked for the
/// stock is a plain sheet line, never red on every post. `stock_box` as [`fixture_stock_box`] has it.
pub(crate) fn setup_lines(setup: &Setup, stock_box: Option<StockBox>, units: impl Into<SheetUnits>) -> Vec<String> {
    let units = units.into();
    let mut out: Vec<String> = Vec::new();
    let placed = solidcraft_cam_fixture::place(&setup.workholding, &setup.stock, stock_box).map(|p| p.findings).unwrap_or_default();
    for f in setup.findings.iter().chain(&placed).filter(|f| f.is_red()) {
        let line = sheet::setup_finding(&sheet::by_name(f, &setup.workholding), units).text;
        if !line.is_empty() && !out.contains(&line) {
            out.push(line);
        }
    }
    out
}

/// Jaws that aren't closed on what the last setup leaves now, and a fixture the library has a little
/// different, in the sheet's words: a plain warning on Post, since the one who posts is the one who
/// can open the setup and save it.
pub(crate) fn jaw_lines(setup: &Setup, units: impl Into<SheetUnits>) -> Vec<String> {
    use solidcraft_doc::manufacture::model::SetupFinding;
    let units = units.into();
    let plain = |f: &&SetupFinding| matches!(f, SetupFinding::JawsNotOnStockLeft { .. } | SetupFinding::LibraryDiffers { .. } | SetupFinding::FixtureTwiceInTemplate { .. }) && !f.is_red();
    let said = setup.findings.iter().filter(plain);
    said.map(|f| sheet::setup_finding(&sheet::by_name(f, &setup.workholding), units).text).collect()
}

/// What the post said about `programs`, in red lines: the operations it left out (the control
/// has no correct code for one of their moves or codes; a comment stands in the program where
/// each would have been), then its other warnings, each named by its operation.
pub(crate) fn post_warning_lines(setup: &Setup, programs: &[cam_post::Program]) -> (Vec<String>, Vec<String>) {
    let name_of = |id: &str| setup.operations.iter().find(|o| o.id == id).map_or_else(|| id.to_string(), |o| o.name.clone());
    let (mut left_out, mut notes) = (Vec::new(), Vec::new());
    for w in programs.iter().flat_map(|p| &p.warnings) {
        let line = match (&w.operation, w.left_out) {
            (Some(op), true) => format!("{} is left out of the program: {}", name_of(op), w.text),
            (None, true) => format!("left out of the program: {}", w.text),
            (Some(op), false) => format!("{}: {}", name_of(op), w.text),
            (None, false) => w.text.clone(),
        };
        let list = if w.left_out { &mut left_out } else { &mut notes };
        if !list.contains(&line) {
            list.push(line);
        }
    }
    (left_out, notes)
}

/// Why `t` cuts nothing, its lengths written in the design's units; `None` when it was made.
pub(crate) fn why_not_made(s: &Session, t: &Toolpath) -> Option<String> {
    t.findings.iter().find_map(|f| match &f.kind {
        FindingKind::NotMade { why, lengths } => Some(model::note_text(why, lengths, |mm| length_in(mm, display_units(s).into()))),
        _ => None,
    })
}

/// The red line for a setup whose zero picks no longer give its stored zero, in the design's
/// units; `None` for any other finding.
/// A length for a sheet line, in the design's units.
pub(super) fn length_in(mm: f64, units: SheetUnits) -> String {
    units.write(|u| match u {
        DisplayUnits::Inches => format!("{:.4}\"", mm / 25.4),
        DisplayUnits::Millimetres => format!("{mm:.3} mm"),
    })
}

pub(crate) fn zero_line(kind: &FindingKind, units: impl Into<SheetUnits>) -> Option<String> {
    let units = units.into();
    let FindingKind::ZeroPicksMoved { by, why } = kind else { return None };
    Some(if why.is_empty() {
        let by = length_in(*by, units);
        format!("the zero is not confirmed: the faces it was picked from have moved {by} since it was set; set the zero again")
    } else {
        format!("the zero is not confirmed: {why}; set the zero again")
    })
}

/// The toolpath of every operation of `setup` that is not suppressed, in program order. One that
/// can't be made is left out and said in the second list (George, 2026-12-08: Post and Simulate
/// go through; the programmer takes responsibility for what is sent out).
pub(crate) fn made_toolpaths(s: &mut Session, setup: &Setup) -> Result<(Vec<(String, Arc<Toolpath>)>, Vec<String>)> {
    super::manufacture_fixture_files::read_again(s);
    let st = s.world_state()?;
    let mut made = Vec::new();
    let mut left_out = Vec::new();
    for op in setup.operations.iter().filter(|o| !o.suppressed) {
        match super::manufacture_toolpath::toolpath_of(s, &st, &op.id) {
            Ok((t, _, _)) => made.push((op.id.clone(), t)),
            Err(e) => left_out.push(format!("{} has no toolpath, so it is left out: {e}", op.name)),
        }
    }
    Ok((made, left_out))
}

/// What Post says in red when it was asked to leave the part and stock checks out and no check
/// had run on its toolpaths.
pub const NOT_CHECKED_AT_POST: &str = "the part and the stock were not checked: posted without waiting for the check (Simulate checks them)";

/// The most lines a caller's `found` may hand Post, and the longest line kept: the lines go on
/// the setup sheet.
const MAX_FOUND_LINES: usize = 200;
const MAX_FOUND_CHARS: usize = 1000;

/// The lines of a caller's `found` or `rubs` that Post keeps: all of them, or past [`MAX_FOUND_LINES`] the
/// ones of a hit on a rapid first, with a last line that says how many `what` are not listed.
fn found_kept(mut found: Vec<String>, what: &str) -> Vec<String> {
    let more = found.len().saturating_sub(MAX_FOUND_LINES);
    if more > 0 {
        found.sort_by_key(|l| !l.starts_with(RAPID));
        found.truncate(MAX_FOUND_LINES);
    }
    let mut kept: Vec<String> = found.into_iter().map(|l| l.chars().take(MAX_FOUND_CHARS).collect()).collect();
    if more > 0 {
        kept.push(format!("{more} more {what} of the check are not listed here: see them in Simulate"));
    }
    kept
}

/// `lines` with each kept once, in order. A line a check found and the post says again is the same
/// line though the check's has one unit and the post's may have two: the fuller one is kept.
fn once_each(lines: Vec<String>, units: SheetUnits) -> Vec<String> {
    let mut at: HashMap<String, usize> = HashMap::with_capacity(lines.len());
    let mut out: Vec<String> = Vec::with_capacity(lines.len());
    for l in lines {
        match at.entry(units.first_alone(&l)) {
            Entry::Occupied(e) => {
                let kept = &mut out[*e.get()];
                if kept.len() < l.len() {
                    *kept = l;
                }
            }
            Entry::Vacant(e) => {
                e.insert(out.len());
                out.push(l);
            }
        }
    }
    out
}

/// `hits` with the worst first: every plain hit before any that only may touch, in each those on a
/// rapid before those at feed, however deep, then the deepest first (one whose depth is not known
/// counts as the deepest), else as they came.
pub(crate) fn worst_first(mut hits: Vec<SimulationIssue>) -> Vec<SimulationIssue> {
    let depth = |i: &SimulationIssue| i.depth.unwrap_or(f64::INFINITY);
    hits.sort_by(|a, b| a.may_touch.cmp(&b.may_touch).then(b.rapid.cmp(&a.rapid)).then(depth(b).total_cmp(&depth(a))));
    hits
}

/// One line for each operation and kind of hit in `hits`, in [`worst_first`]'s order: the worst of
/// that kind in words and how many it stands for. Whether the line is only of moves that may
/// touch goes with it. A kind never stands behind another: "the shank rubs, 0.2223 in deep (the
/// worst of at least 104 hits)" hid two rapids through stock in the same operation (Fusion part 5
/// op 50, 2026-12-23), as ten drill rapids into solid plate were missed on 2026-12-22 behind "15
/// places (the first: ... may touch)".
fn hit_lines(hits: Vec<SimulationIssue>, cut_short: bool) -> Vec<(bool, String)> {
    let hits = worst_first(hits);
    let kind_of = |h: &SimulationIssue| (h.operation.clone(), h.kind.clone(), h.rapid);
    let mut counts: std::collections::BTreeMap<_, (usize, usize)> = std::collections::BTreeMap::new();
    for h in &hits {
        let (firm, may) = counts.entry(kind_of(h)).or_default();
        // A folded line says its own count of moves; it is one line here.
        *(if h.may_touch { may } else { firm }) += 1;
    }
    let mut out = Vec::new();
    for worst in &hits {
        // The first of its kind is its worst; the rest are in its count.
        let Some((firm, may)) = counts.remove(&kind_of(worst)) else { continue };
        let mut line = worst.message.clone();
        if !worst.may_touch {
            if firm > 1 {
                // A long list is cut short, so its count is only a least one.
                let least = if cut_short { "at least " } else { "" };
                line.push_str(&match (worst.rapid, worst.kind.as_str()) {
                    // How deep most of these went is only known to be at least so much, so none
                    // is said to be the worst.
                    (_, "gouge" | "part_collision" | "fixture") => format!(" (one of {least}{firm} like it in this toolpath)"),
                    (true, _) => format!(" (the deepest of {least}{firm} rapids like it in this toolpath)"),
                    (false, "holder_hits_stock" | SHANK_RUBS) => format!(" (the worst of {least}{firm} rubs in this toolpath)"),
                    (false, _) => format!(" (the worst of {least}{firm} like it in this toolpath)"),
                });
            }
            if may > 0 {
                line.push_str("; other moves of it may touch");
            }
        }
        out.push((worst.may_touch, line));
    }
    out
}

/// The red lines at the top of a Simulate or Post result and of the setup sheet: everything that
/// once held a post (hits, what was not checked, operations left out). Nothing is held for them
/// any more (George, 2026-12-08); they are said first, in red, so they are read: the hits first,
/// one line for each operation and kind with its worst, rapids before the rest, and what only may
/// touch last of all.
pub(crate) fn alerts_of(
    part_hits: &[SimulationIssue],
    stock_hits: &[SimulationIssue],
    unchecked: &[String],
    left_out: &[String],
    post_notes: &[String],
) -> Vec<String> {
    // One list, so that a rapid through stock comes before a gouge at feed; a hit on the part never
    // folds away behind one on the stock, as they are of other kinds.
    let cut_short = part_hits.len() >= MAX_PART_HITS || stock_hits.len() >= MAX_PART_HITS;
    let red = part_hits.iter().chain(stock_hits).filter(|h| h.kind != SHANK_RUBS).cloned().collect();
    let (may, firm): (Vec<_>, Vec<_>) = hit_lines(red, cut_short).into_iter().partition(|(may, _)| *may);
    let mut out: Vec<String> = firm.into_iter().map(|(_, line)| line).collect();
    out.extend(left_out.iter().cloned());
    out.extend(post_notes.iter().cloned());
    out.extend(unchecked.iter().cloned());
    out.extend(may.into_iter().map(|(_, line)| line));
    out
}

/// The yellow lines of the shank rubbing stock on a feed move, one for each toolpath with its worst.
pub(crate) fn rubs_of(stock_hits: &[SimulationIssue]) -> Vec<String> {
    let rubs = stock_hits.iter().filter(|h| h.kind == SHANK_RUBS).cloned().collect();
    hit_lines(rubs, stock_hits.len() >= MAX_PART_HITS).into_iter().map(|(_, line)| line).collect()
}

/// The toolpaths of `setup` whose tool is tilted a way its machine can't reach, each with the line
/// that says so. The part and the stock are checked all the same, but nothing says the machine can
/// run it, so its row must not read as checked and clear. The machine is asked as the playback asks
/// it, and the plane as the toolpath's form asks it, which knows how far the rotaries turn. A setup
/// with no machine picked has none to ask.
fn tilts_out_of_reach(m: &Manufacture, setup: &Setup, paths: &[(String, Arc<Toolpath>)]) -> Vec<(String, String)> {
    let Some(machine) = setup.machine.as_deref().and_then(|id| m.machines.iter().find(|x| x.id == id)) else { return Vec::new() };
    let refused = |t: &Toolpath| {
        let (_, x, z) = t.work_plane.unwrap_or(([0.0; 3], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]));
        let y = [z[1] * x[2] - z[2] * x[1], z[2] * x[0] - z[0] * x[2], z[0] * x[1] - z[1] * x[0]];
        let mut last = None;
        let no_way = t.moves.iter().find_map(|mv| {
            // Most toolpaths keep one axis from end to end: it is asked once.
            if last.replace(mv.axis) == Some(mv.axis) {
                return None;
            }
            let axis: [f64; 3] = std::array::from_fn(|i| x[i] * mv.axis[0] + y[i] * mv.axis[1] + z[i] * mv.axis[2]);
            let tilted = axis[0].abs() > 1e-9 || axis[1].abs() > 1e-9 || axis[2] < 0.0;
            tilted.then(|| cam_sim::machine::pose_for_tip(machine, [0.0; 3], 0.0, [0.0; 3], axis, None).err()).flatten()
        });
        no_way.or_else(|| t.work_plane.filter(|_| !t.moves.is_empty()).and_then(|plane| super::manufacture_plane::reach(machine, plane).err()))
    };
    let name = |id: &str| setup.operations.iter().find(|o| o.id == id).map_or_else(|| id.to_string(), |o| o.name.clone());
    paths.iter().filter_map(|(id, t)| refused(t).map(|why| (id.clone(), format!("{} is not checked on the machine: {why}", name(id))))).collect()
}

/// The note for the toolpaths of `setup` whose tool turns from move to move: how far that takes the
/// machine's axes is looked at on the posted program alone.
fn turns_while_cutting(setup: &Setup, paths: &[(String, Arc<Toolpath>)]) -> Option<String> {
    let turns = |t: &Toolpath| t.moves.windows(2).any(|w| matches!(w, [a, b] if a.axis.iter().zip(&b.axis).any(|(a, b)| (a - b).abs() > 1e-9)));
    let named = |(id, _): &(String, Arc<Toolpath>)| setup.operations.iter().find(|o| o.id == *id).map_or_else(|| id.clone(), |o| o.name.clone());
    let names: Vec<String> = paths.iter().filter(|(_, t)| turns(t)).map(named).collect();
    (!names.is_empty()).then(|| format!("{}: the machine's travel is not checked here, only when the program is posted", names.join(", ")))
}

fn owned(paths: Vec<(String, Arc<Toolpath>)>) -> Vec<Toolpath> {
    paths.into_iter().map(|(_, t)| Arc::unwrap_or_clone(t)).collect()
}

/// The stock check of `setup` with `own` toolpaths: the setups its stock comes from are made and
/// cut first. One that cannot be made leaves the stock unchecked (said in red).
fn stock_issues(s: &mut Session, setup: &Setup, own: &[(String, Arc<Toolpath>)], w: &Watch<'_>, units: SheetUnits) -> StockCheck {
    (w.progress)(OutputStep::Stock);
    let began = std::time::Instant::now();
    let mut chain = match earlier_toolpaths(s, &setup.id) {
        Ok(chain) => chain,
        Err(e) => return StockCheck { unchecked: vec![format!("the stock is not checked: {e}")], ..StockCheck::default() },
    };
    solidcraft_cam_surface::stage_times::print("stock check: earlier setups' toolpaths read", began.elapsed().as_secs_f64());
    chain.push((setup.id.clone(), own.to_vec()));
    stock_check(s, &chain, w.cancel, units)
}

fn simulate(s: &mut Session, p: &Value) -> Result<Value> {
    watched(|w| simulate_with(s, p, w))
}

/// What the stock check found, as `cam.simulate` answers it, for the window to show while the part
/// is still being checked: that check took ten minutes more on a big casting, and the holder going
/// into the stock was not said until it ended (George, 2026-12-24). `None` when it found nothing.
fn stock_found(
    cmd: &str,
    (m, setup): (&Manufacture, &Setup),
    stock: &StockCheck,
    hits: &[SimulationIssue],
    left_out: &[String],
    units: SheetUnits,
) -> Option<Value> {
    if hits.is_empty() && stock.unchecked.is_empty() {
        return None;
    }
    let mut unchecked = stock.unchecked.clone();
    super::manufacture_said_once::tools_without_holders(m, setup, &mut unchecked);
    let found = SimulateResult {
        setup: setup.id.clone(),
        issues: hits.iter().chain(stock.issues.iter().filter(|i| !super::manufacture_stock_check::holds(&i.kind))).cloned().collect(),
        alerts: alerts_of(&[], hits, &unchecked, left_out, &[]),
        rubs: rubs_of(hits),
        unchecked,
        unchecked_whole: true,
        ..SimulateResult::default()
    };
    on_screen(cmd, found, units).ok()
}

/// What the stock check, and the part and the fixtures (`around`), say of each toolpath's
/// stick-out, put together. In a setup with fixtures one they say nothing of is left out.
fn shortest_stick_outs(
    s: &Session,
    setup: &Setup,
    stock: &[(String, super::manufacture_stick_out::Found)],
    around: &[(String, super::manufacture_stick_out::Around)],
) -> Vec<crate::schema::manufacture_output::ShortestStickOut> {
    let some = holds_something(setup);
    let of = |(id, found): &(String, super::manufacture_stick_out::Found)| {
        let tool = s.doc.manufacture.tool(&setup.operations.iter().find(|o| o.id == *id)?.tool)?;
        let met = around.iter().find(|(o, _)| o == id).map(|(_, a)| *a);
        (!some || met.is_some()).then(|| super::manufacture_stick_out::shown(id, tool, *found, met.unwrap_or_default()))
    };
    stock.iter().filter_map(of).collect()
}

/// `cam.simulate`, asking `cancel` between pieces of work.
fn simulate_with(s: &mut Session, p: &Value, w: &Watch<'_>) -> Result<Value> {
    const CMD: &str = "cam.simulate";
    let r: SimulateParams = crate::schema::read(CMD, p)?;
    let setup = the_setup(CMD, s, &r.setup)?;
    let units = sheet_units(s, r.dual_units);
    // Where Simulate's time goes, with MILLMOLD_STAGE_TIMES set (Bill, 2026-12-20: a big part's
    // background check took 5 s with no stage line saying where).
    let mut clock = solidcraft_cam_surface::stage_times::Clock::new("simulate");
    (w.progress)(OutputStep::Toolpaths);
    let (shared, left_out) = made_toolpaths(s, &setup)?;
    clock.lap("toolpaths read");
    let stock = stock_issues(s, &setup, &shared, w, units);
    let stock_hits = worst_first(stock.holding().cloned().collect());
    clock.lap("stock check, in all");
    if !(w.cancel)()
        && let Some(found) = stock_found(CMD, (&s.doc.manufacture, &setup), &stock, &stock_hits, &left_out, units)
    {
        (w.progress)(OutputStep::Found(Box::new(found)));
    }
    let PartIssues { mut hits, notes, details, mut unchecked, mut operations, whole, stick_outs } =
        part_issues(s, &setup, &shared, w, r.check_every_operation, units, Some(&stock.stick_outs));
    clock.lap("part check, in all");
    let held = fixture_stock_box(s, &setup);
    let setup_own = setup_lines(&setup, held, units);
    // Which operations a line leaves unchecked, for their marks; a line of no one operation's
    // leaves none of them clear (Verify Vera on #575).
    let mut holds = finding_holds_of(&setup, &shared, units, |k| !is_hit(k));
    let drilling = super::manufacture_drill_tools::said(&s.doc.manufacture, &setup, held, &shared, units);
    holds.extend(drilling.red.into_iter().map(|(op, line)| (Some(op), line)));
    let made = made_hits(&setup, &shared, &hits, units);
    // Only from checks that ran to their end: a part of the answer would read too short.
    let stick_outs = if whole { Vec::new() } else { shortest_stick_outs(s, &setup, &stock.stick_outs, &stick_outs) };
    let own: BTreeSet<String> = holds.iter().map(|(_, line)| line.clone()).collect();
    let mut whole = whole || !setup_own.is_empty() || !stock.unchecked.is_empty();
    for (op, line) in holds {
        if !unchecked.contains(&line) {
            unchecked.push(line.clone());
        }
        match op {
            Some(op) => operations.push((op, line)),
            None => whole = true,
        }
    }
    for (op, line) in tilts_out_of_reach(&s.doc.manufacture, &setup, &shared) {
        unchecked.push(line.clone());
        operations.push((op, line));
    }
    unchecked.extend(setup_own);
    let turning = turns_while_cutting(&setup, &shared);
    let toolpaths = owned(shared);
    clock.lap("findings and toolpath copies");
    let sheet = build_sheet(s, &setup, &toolpaths, None, units);
    clock.lap("setup sheet");
    let mut out = report(&setup, &sheet, &toolpaths, stock);
    out.unchecked_operations =
        operations.into_iter().map(|(operation, why)| UncheckedOperation { own: own.contains(&why), operation, why }).collect();
    out.unchecked_whole = whole;
    out.stick_outs = stick_outs;
    out.unchecked.splice(0..0, unchecked);
    super::manufacture_said_once::tools_without_holders(&s.doc.manufacture, &setup, &mut out.unchecked);
    // After the check's own hits and before what was not checked, each in the words Post has for it.
    let said = once_each(made.iter().map(|h| h.message.clone()).chain(left_out).collect(), units);
    out.rubs = rubs_of(&stock_hits);
    out.alerts = alerts_of(&hits, &stock_hits, &out.unchecked, &said, &[]);
    hits.extend(made);
    let listed: std::collections::BTreeSet<&str> =
        ["gouge", "part_collision", "fixture", DRILLS_INTO, "rapid_into_stock", "holder_hits_stock", SHANK_RUBS, SHANK_HITS, SPINDLE_HITS, PLUNGES]
            .into();
    let (hit, other): (Vec<_>, Vec<_>) = hits.into_iter().chain(std::mem::take(&mut out.issues)).partition(|i| listed.contains(i.kind.as_str()));
    out.issues = worst_first(hit);
    out.issues.extend(other);
    out.warnings.extend(notes);
    super::manufacture_said_once::no_spindle_shape(&mut out.warnings);
    out.warnings.extend(drilling.notes);
    out.warnings.extend(details);
    out.warnings.extend(turning);
    clock.lap("report");
    let value = on_screen(CMD, out, units);
    clock.lap("answer written");
    clock.report();
    value
}

/// The setup's op number: its own, else `OP<n>` in its name, else the job's.
pub(crate) fn op_number(setup: &Setup, job: &JobContext) -> Option<u32> {
    setup.op_number.or_else(|| sheet::op_number_in(&setup.name)).or(job.op_number)
}

/// The op number a new setup starts with. The first is the op the Work Order was opened on, else
/// the first op it plans a machine for, else `first`. The next is the Work Order's next planned
/// op, else the next ten after the last setup's (40, 50, 60), never one a setup has already.
pub fn next_op_number(s: &Session, first: u32) -> u32 {
    let own = |setup: &Setup| setup.op_number.or_else(|| sheet::op_number_in(&setup.name));
    let used: Vec<u32> = s.doc.manufacture.setups.iter().filter_map(own).collect();
    let mut planned: Vec<u32> = s.cam_job.machines.iter().filter_map(|machine| machine.op).collect();
    planned.sort_unstable();
    let Some(&last) = used.last() else {
        return s.cam_job.op_number.or(planned.first().copied()).unwrap_or(first);
    };
    let tens = (1..).map_while(|n| (last / 10).checked_add(n)?.checked_mul(10));
    planned.into_iter().filter(|op| *op > last).chain(tens).find(|op| !used.contains(op)).unwrap_or(first)
}

/// The folder in the job's sheet folder for programs of a setup with no op number, beside the
/// `OP<n>` ones.
pub(super) const NO_OP_FOLDER: &str = "No op number";

/// The op's folder in the job's sheet folder ([`naming::op_folder_names`], or [`NO_OP_FOLDER`]
/// with no op number); `None` when the job has no sheet folder. The one that is `there` already is
/// used whichever name it has, so an op's programs are never split over two folders.
pub(super) fn op_folder(job: &JobContext, op: Option<u32>, setup_name: &str, there: impl Fn(&Path) -> bool) -> Option<PathBuf> {
    let base = Path::new(job.sheet_folder.as_deref()?);
    let Some(op) = op else { return Some(base.join(NO_OP_FOLDER)) };
    let [new, other] = naming::op_folder_names(job, op, setup_name).map(|name| base.join(name));
    Some(if new != other && !there(&new) && there(&other) { other } else { new })
}

/// The folder a copy of an op for another machine has inside the op's own, named after that machine:
/// `7501-201_OP50\VM-3` (George, 2026-12-27: "In a folder for its machine"). `None` for the op's
/// first version, whose programs are in the op's folder itself, and for a copy with no machine.
pub(super) fn version_folder(m: &Manufacture, setup: &Setup) -> Option<String> {
    let id = setup.machine.as_deref().filter(|_| setup.copy_of.is_some())?;
    let name = m.machines.iter().find(|x| x.id == id).map_or(id, |x| x.name.as_str());
    solidcraft_cam_sheet::filing::file_stem(model::copies::short_machine(name))
}

/// Where `setup`'s own programs go in the job's sheet folder: its op's folder ([`op_folder`]), and
/// for a copy for another machine that machine's in it ([`version_folder`]).
pub(super) fn setup_folder(m: &Manufacture, job: &JobContext, op: Option<u32>, setup: &Setup, there: impl Fn(&Path) -> bool) -> Option<PathBuf> {
    let folder = op_folder(job, op, &setup.name, there)?;
    Some(match version_folder(m, setup) {
        Some(machine) => folder.join(machine),
        None => folder,
    })
}

/// Where a post writes: the program file and the folder it is in. `path` wins; else `folder`, the
/// op's in the job's sheet folder ([`op_folder`]), with the file named like the sheet.
pub(crate) fn destination(cmd: &str, path: Option<&str>, folder: Option<PathBuf>, stem: &str, ext: &str) -> Result<(PathBuf, PathBuf)> {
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
    let folder =
        folder.ok_or_else(|| bad(cmd, "there is no sheet folder: give `path`, or set the job's sheet folder (cam.job.set or --sheet-folder)"))?;
    let file = folder.join(format!("{stem}.{ext}"));
    Ok((folder, file))
}

pub(super) fn io_error(path: &Path, e: impl std::fmt::Display) -> EngineError {
    EngineError::Other(format!("{}: {e}", path.display()))
}

/// Makes the `OP<n>` folder when it is missing, and the machine's in it (`make`: how many of them may
/// be made); the sheet folder above them must exist. A folder the caller named in `path` is never made.
fn ensure_folder(cmd: &str, folder: &Path, make: u8) -> Result<()> {
    if !folder_can_be_had(cmd, folder, make)? {
        return Ok(());
    }
    if let Some(parent) = folder.parent().filter(|x| make > 1 && !x.as_os_str().is_empty()) {
        ensure_folder(cmd, parent, make - 1)?;
    }
    std::fs::create_dir(folder).map_err(|e| io_error(folder, e))
}

/// Whether `folder` is missing and may be made (Ok(true)), is there already (Ok(false)), or is
/// refused; nothing is made.
fn folder_can_be_had(cmd: &str, folder: &Path, make: u8) -> Result<bool> {
    if cfg!(target_arch = "wasm32") || folder.as_os_str().is_empty() || folder.is_dir() {
        return Ok(false);
    }
    if make == 0 {
        return Err(bad(cmd, format!("the folder {} does not exist", folder.display())));
    }
    match folder.parent() {
        Some(parent) if make > 1 && !parent.as_os_str().is_empty() => {
            folder_can_be_had(cmd, parent, make - 1)?;
        }
        Some(parent) if !parent.as_os_str().is_empty() && !parent.is_dir() => {
            return Err(bad(cmd, format!("the folder {} does not exist", parent.display())));
        }
        _ => {}
    }
    solidcraft_io::vfs::check_new(&folder.to_string_lossy()).map_err(|e| io_error(folder, e))?;
    Ok(true)
}

/// A program as its file holds it: Windows line ends, as the shop's other programs have. An editor
/// that knows no other shows the whole program as one line.
pub(super) fn program_file(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\n', "\r\n")
}

pub(super) fn write_file(path: &Path, bytes: &[u8]) -> Result<()> {
    let text = path.to_string_lossy();
    solidcraft_io::vfs::check_new(&text).map_err(|e| io_error(path, e))?;
    solidcraft_io::write_atomic(path, bytes, false).map_err(|e| io_error(path, e))
}

fn post(s: &mut Session, p: &Value) -> Result<Value> {
    watched(|w| post_with(s, p, w))
}

/// The time of each operation in the posted program: its sections added up.
fn operation_times(time: &NcTime) -> Vec<OperationTime> {
    let mut out: Vec<OperationTime> = Vec::new();
    for s in &time.sections {
        let Some(id) = &s.operation else { continue };
        let i = out.iter().position(|o| o.operation == *id).unwrap_or_else(|| {
            out.push(OperationTime { operation: id.clone(), ..OperationTime::default() });
            out.len() - 1
        });
        if let Some(o) = out.get_mut(i) {
            o.feed += s.parts.feed_s;
            o.rapid += s.parts.rapid_s;
            o.rotary += s.parts.rotary_s;
            o.tool_change += s.parts.tool_change_s;
            o.dwell += s.parts.dwell_s;
        }
    }
    out
}

/// What a check made for the setup's own machine can't say of a program posted for another one.
fn checked_on_another(s: &Session, posted: &Setup) -> Option<String> {
    let m = &s.doc.manufacture;
    let own = m.setup(&posted.id).and_then(|x| x.machine.as_ref());
    if own == posted.machine.as_ref() {
        return None;
    }
    let name = |id: Option<&String>| id.and_then(|id| m.machines.iter().find(|x| x.id == *id)).map_or("no machine", |x| x.name.as_str());
    Some(format!("checked with {}: the spindle and head of {} were not checked", name(own), name(posted.machine.as_ref())))
}

/// `cam.post`, asking `cancel` between pieces of work (stopped, nothing is written).
fn post_with(s: &mut Session, p: &Value, w: &Watch<'_>) -> Result<Value> {
    const CMD: &str = "cam.post";
    let r: PostParams = crate::schema::read(CMD, p)?;
    let mut setup = the_setup(CMD, s, &r.setup)?;
    let it_had: Vec<String> = setup.operations.iter().map(|o| o.id.clone()).collect();
    let saved = r.program.as_deref().map(|id| super::manufacture_nc_program::as_posted(CMD, s, &mut setup, id)).transpose()?;
    if let Some(why) = saved.as_ref().and_then(|p| super::manufacture_try_files::no_restart(&s.doc.manufacture, p, r.machine.as_ref())) {
        return Err(bad(CMD, why));
    }
    if let Some(machine) = &r.machine {
        if !s.doc.manufacture.machines.iter().any(|m| m.id == *machine) {
            return Err(bad(CMD, format!("`machine`: no machine {machine:?} in the program")));
        }
        setup.machine = Some(machine.clone());
    }
    if !setup.operations.iter().any(|o| !o.suppressed) {
        return Err(bad(CMD, format!("{} has no toolpaths to post", setup.name)));
    }
    let at_machine = r.machine_folder.as_deref().map(|f| MachineFolder::open(CMD, f, r.replace)).transpose()?;
    if at_machine.is_some() && r.path.is_some() {
        return Err(bad(CMD, "`machine_folder` goes with the job's own folder and name: leave `path` out"));
    }
    let op = op_number(&setup, &s.cam_job);
    let units = sheet_units(s, r.dual_units);
    let lettered = naming::lettered_op(&s.cam_job, &setup.name, op).cloned();
    let ops_folder = saved
        .as_ref()
        .and_then(|p| p.folder.as_ref().map(PathBuf::from))
        .or_else(|| setup_folder(&s.doc.manufacture, &s.cam_job, op, &setup, Path::is_dir));
    let mut warnings = Vec::new();
    // The shop's program name and O number (proshop-project #14), no number used twice in the job.
    let asked = r.program_number.or_else(|| saved.as_ref().and_then(|p| p.number));
    let mut names = super::manufacture_program_names::program_names(s, &setup, r.program.as_deref(), asked).map_err(|e| bad(CMD, e))?;
    // A name typed for the saved program is kept; one the standard can read still takes a try mark.
    let typed = saved.as_ref().and_then(|p| p.name.clone());
    if let Some(typed) = &typed {
        names.name = filing::parse_program_name(typed).name.filter(|n| !n.part.is_empty() && n.to_string() == *typed);
    }
    warnings.extend(names.notes);
    let runs_on = setup.machine.as_ref().and_then(|id| s.doc.manufacture.machines.iter().find(|m| m.id == *id));
    warnings.extend(runs_on.and_then(|m| super::manufacture_machine_library::unproved_line(s, m)));
    (w.progress)(OutputStep::Toolpaths);
    let (shared, mut left_out) = made_toolpaths(s, &setup)?;
    let toolpaths: Vec<Toolpath> = shared.iter().map(|(_, t)| Toolpath::clone(t)).collect();
    // The files' stem: the shop's program name when the part and op are known, else the sheet's
    // own name (`OP50 ACME-1234 26-1177`).
    let program = s.doc.manufacture.clone();
    let limit = name_limit(&program, &setup, lettered.as_ref().and_then(|o| o.letter.as_deref()));
    // A try of a part of the setup is posted as one, whatever it is asked to be in plain words.
    let post_as = match (post_as_of(&r), saved.as_ref().and_then(|p| p.try_as)) {
        (PostAs::Program, Some(letter)) => PostAs::Try { letter, number: r.try_number },
        // One that holds all of the setup is proven as any try of it.
        (PostAs::Proven | PostAs::NextRevision, Some(_)) if !holds_all(s, &setup) => {
            return Err(bad(CMD, "this program is a try of a part of the setup: post the whole setup as proven or as a new revision"));
        }
        (asked, _) => asked,
    };
    // A try is told from what is in its folder by its number, with a part's in front of it or not.
    if matches!(post_as, PostAs::Try { .. }) && names.name.is_none() && typed.is_none() {
        names.name = names.no_part.take();
    }
    let mut named = None;
    // The next try's name beside the ones in the machine's folder, should this one be there.
    let mut free = None;
    match (&names.name, ops_folder.clone().filter(|_| r.path.is_none())) {
        (Some(own), Some(folder)) => {
            let there = super::manufacture_filing::listing(&folder)?;
            let archived = super::manufacture_filing::archived_names(&folder)?;
            let same_toolpaths = saved.as_ref().map(|p| super::manufacture_nc_program::posted_of_the_same(p, &setup)).unwrap_or_default();
            let (parts, unproven) = super::manufacture_nc_program::filed(&s.doc.manufacture, &setup.id);
            // Only a try of a part of the setup goes on with the revision of a program not proven yet.
            let unproven = if saved.as_ref().is_some_and(|p| p.try_as.is_some()) { unproven } else { Vec::new() };
            let posted_there = super::manufacture_nc_program::at_machine(&s.doc.manufacture, &setup.id);
            let filed = tries::Filed { same_toolpaths: &same_toolpaths, parts: &parts, unproven: &unproven, at_machine: &posted_there };
            if let (Some(machine), PostAs::Try { letter, .. }) = (&at_machine, post_as) {
                let at_machine = [&posted_there, machine.there()].concat();
                let filed = tries::Filed { at_machine: &at_machine, ..filed };
                free = tries::name_post(PostAs::Try { letter, number: None }, own, &there, &archived, limit, filed).ok().map(|n| n.name);
            }
            named = Some(tries::name_post(post_as, own, &there, &archived, limit, filed).map_err(|e| bad(CMD, e))?);
        }
        _ if post_as != PostAs::Program => {
            return Err(bad(
                CMD,
                if r.path.is_some() || s.cam_job.sheet_folder.is_none() {
                    "a try, a proven program or a new revision is only posted into the job's folder: open the part from ProShop, or post as Program"
                } else {
                    "a try, a proven program or a new revision needs the op and the part number for its name: put OP and its number in the setup's name (OP50), set the job's part number, or post as Program"
                },
            ));
        }
        _ => {}
    }
    if let Some(n) = &mut named {
        warnings.append(&mut n.notes);
    }
    let name = named.as_ref().map(|n| n.name.clone()).or(names.name);
    let try_mark = name.as_ref().and_then(|n| n.try_mark);
    // The whole name, which the program's first comment line carries whatever the control takes.
    let full = name.as_ref().map(ToString::to_string).or(typed).and_then(|name| filing::file_stem(&name)).unwrap_or_else(|| {
        let named = sheet::file_name(&build_sheet(s, &setup, &toolpaths, None, units));
        named.strip_suffix(sheet::SHEET_FILE_SUFFIX).unwrap_or(&named).to_string()
    });
    let stem = match (limit, &name) {
        (Some(control), Some(name)) => tries::control_name(name, control, None),
        (Some(control), None) => tries::control_stem(&full, control.max),
        (None, _) => full.clone(),
    };
    if let Some(Control { max, .. }) = limit
        && r.path.is_none()
        && stem != full
    {
        warnings.push(format!(
            "the control takes {max} characters in a program's name, so {full} is filed as {stem}; the whole name is in its first line"
        ));
    }
    let (folder, file) = destination(CMD, r.path.as_deref(), ops_folder, &stem, program_ext(&s.doc.manufacture, &setup))?;
    // Asked before the slow checks, and once more when it is written: it may be running.
    let in_the_way = |files: &[String]| -> Result<Option<PostResult>> {
        let Some(name) = at_machine.as_ref().map(|m| m.in_the_way(files)).transpose()?.flatten() else { return Ok(None) };
        let name = Path::new(&name).file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or(name);
        let next = free.as_ref().map(|n| limit.map_or_else(|| n.to_string(), |c| tries::control_name(n, c, None)));
        let next_number = free.as_ref().and_then(|n| n.try_mark).map(|(_, n)| n);
        Ok(Some(PostResult { setup: setup.id.clone(), held: true, in_the_way: Some(InTheWay { name, next, next_number }), ..PostResult::default() }))
    };
    if let Some(out) = in_the_way(&file.file_name().map(|n| n.to_string_lossy().into_owned()).into_iter().collect::<Vec<_>>())? {
        return on_screen(CMD, out, units);
    }
    // The program sits on its own in the op's folder; the sheet and its pictures go in a folder
    // inside it (George, 2026-12-22).
    let sheet_folder = folder.join(naming::SHEET_SUBFOLDER);
    // What the control can't be given is left out, said in red, and the rest is posted.
    let run_first = saved.as_ref().filter(|_| !holds_all(s, &setup)).map(|p| super::manufacture_try_files::run_first(s, p));
    let above = super::manufacture_nc_program::left_out_above(s, &setup.id, saved.as_ref(), &toolpaths);
    let on = saved.as_ref().filter(|p| p.restart).map(|p| {
        super::manufacture_try_files::done_and_not(&s.doc.manufacture, p, |id| toolpaths.iter().any(|t| t.operation == id && !t.moves.is_empty()))
    });
    let restart = on.as_ref().map(|(done, not_here)| cam_post::Restart { done, not_here });
    let part_file = (run_first.is_some() || above.is_some()).then(|| {
        let (run_first, left_out) = (run_first.as_deref().unwrap_or_default(), above.as_deref().unwrap_or_default());
        cam_post::PartFile { run_first, left_out, restart }
    });
    // What it leaves out is judged, and named, by where it stands in the whole setup.
    let whole = Setup { operations: part_file.and(s.doc.manufacture.setup(&setup.id)).unwrap_or(&setup).operations.clone(), ..setup.clone() };
    let (mut programs, refused) =
        post_what_can_be(&s.doc.manufacture, &whole, &names.numbers, &names.others, &full, &toolpaths, part_file).map_err(|e| bad(CMD, e))?;
    let cuts_nothing = nothing_posted(&toolpaths, &programs, &refused);
    let (mut not_posted, refused): (Vec<String>, Vec<String>) = refused.into_iter().unzip();
    let in_file = |id: &str| {
        let warned = || programs.iter().flat_map(|p| &p.warnings).any(|w| w.left_out && w.operation.as_deref() == Some(id));
        toolpaths.iter().any(|t| t.operation == id) && !not_posted.iter().any(|n| n == id) && !warned()
    };
    let missing: Vec<String> = setup.operations.iter().filter(|o| !o.suppressed && !in_file(&o.id)).map(|o| o.name.clone()).collect();
    left_out.extend(refused);
    // What the post itself says about the programs (#314): operations it left out first, then
    // the rest, each in red.
    // One of them may be about a toolpath the program goes without, so by the whole setup's names.
    let (post_left_out, mut post_notes) = post_warning_lines(&whole, &programs);
    left_out.extend(post_left_out);
    post_notes.extend(super::manufacture_nc_program::turns_missing(&whole, above.as_deref().unwrap_or_default(), &programs));
    // The programs read back and run on the machine: a rotary past its travel or a program wider
    // than an axis is said in red like the post's own warnings; the probe ranges are warnings.
    let (placed, dropped) = super::manufacture_on_machine::as_it_stands(s, &setup);
    let mut on_machine = super::manufacture_machine_check::check_programs(&s.doc.manufacture, &placed, &programs, units, w.cancel);
    on_machine.unchecked.extend(dropped.map(|why| format!("where the work offset sits on the machine was not used: {why}")));
    if let Some(t) = &mut on_machine.time {
        not_posted.extend(programs.iter().flat_map(|p| &p.warnings).filter(|w| w.left_out).filter_map(|w| w.operation.clone()));
        let posted = |id: &str| toolpaths.iter().any(|t| t.operation == id) && !not_posted.iter().any(|n| n == id);
        super::manufacture_machine_check::name_operations(t, &setup, &posted);
    }
    post_notes.extend(on_machine.alerts);
    if let Some(part) = saved.as_ref().filter(|_| !holds_all(s, &setup)) {
        post_notes.extend(super::manufacture_nc_program::part_alerts(s, part));
        warnings.extend(super::manufacture_try_files::same_number(&s.doc.manufacture, part, &setup));
        warnings.extend(super::manufacture_nc_program::part_not_told(s, part));
    }
    // Said for the op's own folder, where the other setup's program is moved to the archive.
    let files_away = r.path.is_none() || r.keep_earlier;
    if files_away || asked.is_some() || op.is_none() {
        post_notes.extend(names.alerts);
    }
    if let Some(Control { max, .. }) = limit
        && r.path.is_some()
        && file.file_stem().is_some_and(|f| tries::control_stem(&f.to_string_lossy(), max) != f.to_string_lossy())
    {
        post_notes.push(format!("the control may not take this file's name: at most {max} letters, digits and + - _ . and not starting with a zero"));
    }
    if let Some(n) = &mut named {
        // With every operation left out the program would hold only their comments: it is not
        // written under a name the machinist runs, and what is in the folder stays as it is.
        if cuts_nothing {
            post_notes.push("no toolpath was posted, so no program was written; the programs already in the folder were left there".into());
            programs.clear();
            n.archive.clear();
        } else {
            post_notes.append(&mut n.alerts);
            post_notes.extend(differs_from_last_try(&folder, &n.tries, &programs, &n.name));
        }
    }
    // The part check last: it is the slow step, so whatever the post refuses is said first.
    // The op's folder, and in it the machine's for a copy of the op.
    let may_make = match (&r.path, version_folder(&s.doc.manufacture, &setup)) {
        (Some(_), _) => 0,
        (None, Some(_)) => 2,
        (None, None) => 1,
    };
    folder_can_be_had(CMD, &folder, may_make)?;
    // What a check found before is a list with its worst first: said ahead of the rest.
    let mut found_first: Vec<String> = Vec::new();
    let mut details: Vec<String> = Vec::new();
    let (part_hits, part_notes, mut unchecked, stock_hits, stock_notes) = if r.skip_checks {
        // Not checked here: what a check already found on these toolpaths, or that none did.
        // With none, the first toolpath's own moves still tell of a face mill coming straight down.
        let glance = if r.found.is_none() {
            super::manufacture_stock_check::plunges_at_a_glance((&s.doc.manufacture, s.world_state().ok().as_deref()), &setup, &shared, units)
        } else {
            None
        };
        let mut found = r.found.clone().unwrap_or_else(|| vec![NOT_CHECKED_AT_POST.to_string()]);
        found.extend(r.found.as_ref().and_then(|_| checked_on_another(s, &setup)));
        let found = found_kept(found, "red lines");
        found_first.clone_from(&found);
        (Vec::new(), Vec::new(), found, glance.into_iter().collect(), Vec::new())
    } else {
        let PartIssues { hits, notes, details: rests_on, mut unchecked, .. } =
            part_issues(s, &setup, &shared, w, r.check_every_operation, units, None);
        // The stock check too: a rapid through material, or the shank or holder in it, is said in
        // red like a gouge (Verify Vera, 2026-12-06).
        let stock = stock_issues(s, &setup, &shared, w, units);
        let stock_hits = worst_first(stock.holding().cloned().collect());
        unchecked.extend(stock.unchecked);
        details.extend(rests_on.into_iter().chain(stock.details));
        (hits, notes, unchecked, stock_hits, stock.notes)
    };
    unchecked.extend(on_machine.unchecked);
    details.extend(on_machine.details);
    // A vise's typed offset place that disagrees with where it stands (several parts per run).
    unchecked.extend(super::manufacture_machine_check::places_off_spacing(s, &setup, units));
    unchecked.extend(finding_holds(&setup, &shared, units));
    // Read off the moves posted now, so a toolpath kept from before says it too.
    let held = fixture_stock_box(s, &setup);
    let drilling = super::manufacture_drill_tools::said(&s.doc.manufacture, &setup, held, &shared, units);
    unchecked.extend(drilling.red.into_iter().map(|(_, line)| line));
    unchecked.extend(setup_lines(&setup, held, units));
    unchecked.extend(super::manufacture_formulas::lines(&s.doc, setup.operations.iter(), &|mm| length_words(mm, units)));
    // The zero asked again now: a kept toolpath says nothing about a part, stock or fixture
    // changed after it was made.
    if let Some(line) = super::manufacture_zero::finding(s, &setup).and_then(|f| zero_line(&f.kind, units))
        && !unchecked.contains(&line)
    {
        unchecked.push(line);
    }
    super::manufacture_said_once::tools_without_holders(&s.doc.manufacture, &setup, &mut unchecked);
    warnings.extend(jaw_lines(&setup, units));
    warnings.extend(super::manufacture_own_model::in_place_lines(&setup, &shared));
    warnings.splice(0..0, part_notes.into_iter().chain(stock_notes).chain(on_machine.notes).chain(drilling.notes));
    super::manufacture_said_once::no_spindle_shape(&mut warnings);
    // That it is a try is read first, before any of them.
    warnings.splice(0..0, try_mark.map(tries::try_line));
    let all_alerts = |part_hits: &[SimulationIssue], stock_hits: &[SimulationIssue], unchecked: &[String]| {
        let mut lines = found_first.clone();
        lines.extend(alerts_of(part_hits, stock_hits, unchecked, &left_out, &post_notes));
        once_each(lines, units)
    };
    // Nothing holds the post any more (George, 2026-12-08: "the programmer takes all
    // responsibility for what gets sent out"): what once held it is said in red at the top.
    let alerts = all_alerts(&part_hits, &stock_hits, &unchecked);
    let rubs = if r.skip_checks { found_kept(r.rubs.clone(), "lines of a shank that rubs") } else { rubs_of(&stock_hits) };
    // Stop pressed while the last check ran (it can't be stopped inside one operation): nothing
    // is written, since the person asked it to stop. Said first, then asked ([`OutputStep::Writing`]).
    (w.progress)(OutputStep::Writing);
    if (w.cancel)() {
        unchecked.push("stopped before the program was written".into());
        let alerts = all_alerts(&part_hits, &stock_hits, &unchecked);
        let out = PostResult {
            setup: setup.id,
            folder: folder.to_string_lossy().into_owned(),
            held: true,
            part_hits,
            stock_hits,
            alerts,
            unchecked,
            rubs,
            warnings,
            details,
            ..PostResult::default()
        };
        return on_screen(CMD, out, units);
    }
    // The first program is the file asked for; a hand-loaded tool's own program goes beside it,
    // named with its program number.
    let ext = file.extension().map_or_else(|| program_ext(&s.doc.manufacture, &setup).to_string(), |e| e.to_string_lossy().into_owned());
    let file_stem = file.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| stem.clone());
    let files: Vec<PathBuf> = programs
        .iter()
        .enumerate()
        .map(|(i, p)| match (limit.filter(|_| r.path.is_none()), &name) {
            _ if i == 0 => file.clone(),
            (Some(control), Some(name)) => folder.join(format!("{}.{ext}", tries::control_name(name, control, Some(i + 1)))),
            _ => folder.join(format!("{file_stem} O{}.{ext}", p.number)),
        })
        .collect();
    let program_record = sheet::Program {
        number: programs.first().map(|p| p.number).or(names.numbers.first().copied()),
        comment: (!programs.is_empty()).then(|| full.clone()),
        try_mark: try_mark.map(|(letter, n)| format!("{letter}{n}")),
        file: files.first().and_then(|f| f.file_name()).map(|n| n.to_string_lossy().into_owned()),
        post: (!programs.is_empty())
            .then(|| setup.machine.as_ref().and_then(|id| s.doc.manufacture.machines.iter().find(|m| m.id == *id)).map(|m| m.post.clone()))
            .flatten(),
    };
    // Checked before anything is written: a sheet that can't be made writes nothing.
    sheet::to_json(&build_sheet(s, &setup, &toolpaths, Some(&program_record), units)).map_err(|e| bad(CMD, e))?;
    ensure_folder(CMD, &folder, may_make)?;
    ensure_folder(CMD, &sheet_folder, 1)?;
    let by_name: Vec<(String, &str)> =
        files.iter().zip(&programs).filter_map(|(f, p)| Some((f.file_name()?.to_string_lossy().into_owned(), p.text.as_str()))).collect();
    // The machine's folder first: when it fails nothing is posted, and nothing of the part is moved.
    let mut there = Vec::new();
    if let Some(machine) = at_machine.as_ref().filter(|_| !programs.is_empty()) {
        let names: Vec<String> = by_name.iter().map(|(n, _)| n.clone()).collect();
        if let Some(out) = in_the_way(&names)? {
            return on_screen(CMD, out, units);
        }
        let (written, kept) = machine.write(op, &folder, &by_name)?;
        there = written;
        warnings.extend(kept);
    }
    let with_part = at_machine.is_none() || r.part_too;
    // Said when the part's side fails after that: the program is in the machine's folder already.
    let posted_there = |e: EngineError| match there.is_empty() {
        true => e,
        false => EngineError::Other(format!("{full} is in the machine's folder, but not all of it is with the part: {e}")),
    };
    // In the op's folder, or asked to, a different program of the same name goes to the archive
    // first; else a file named in `path` is written as asked.
    if with_part && files_away {
        warnings.extend(super::manufacture_filing::file_programs(op, &folder, &by_name).map_err(posted_there)?);
    } else if with_part {
        for (path, program) in files.iter().zip(&programs) {
            write_file(path, program_file(&program.text).as_bytes())?;
        }
    }
    let lines = programs.iter().map(|p| p.text.lines().count()).sum();
    let files = if with_part { files } else { there.clone() };
    for (path, program) in files.iter().zip(&programs) {
        if let Some(t) = program.hand_loaded_tool {
            warnings.push(format!("T{t} is loaded by hand: its program is {}", path.display()));
        }
    }
    // The pictures beside the programs, before the sheet that names them (George, 2026-12-06).
    // A picture never stops the post: one that can't be drawn or written is a warning.
    let mut pictures = super::manufacture_pictures::make_pictures(s, &setup, &file_stem, w.cancel);
    for (name, bytes) in std::mem::take(&mut pictures.files) {
        match write_file(&sheet_folder.join(&name), &bytes) {
            Ok(()) => pictures.files.push((name, Vec::new())),
            Err(e) => {
                pictures.warnings.push(format!("The picture {name} was not written: {e}"));
                pictures.drop_file(&name);
            }
        }
    }
    let mut built = build_sheet_with(s, &setup, &toolpaths, Some(&program_record), units, Some(&pictures), on_machine.time);
    // For whoever measures the stock at the machine: said on the sheet, nothing to do here.
    let (measure, built_warnings): (Vec<String>, Vec<String>) = built.warnings.iter().cloned().partition(|w| w.ends_with(MEASURE_IT));
    built.warnings.extend(for_the_paper(&[warnings.as_slice(), details.as_slice()].concat()));
    details.extend(measure);
    warnings.extend(built_warnings);
    // A picture left out is said on the sheet too, where the operator looks for it.
    built.warnings.extend(pictures.warnings.iter().cloned());
    warnings.extend(pictures.warnings);
    // The machinist reading the sheet sees the same red lines first.
    built
        .warnings
        .splice(0..0, try_mark.map(tries::try_line).into_iter().chain(alerts.iter().map(|a| format!("WARNING: {a}"))).chain(rubs.iter().cloned()));
    let sheet_path = sheet_folder.join(format!("{file_stem}{}", sheet::SHEET_FILE_SUFFIX));
    let json = sheet::to_json(&built).map_err(|e| bad(CMD, e))?;
    write_file(&sheet_path, json.as_bytes()).map_err(posted_there)?;
    // The earlier try or revision last, once this program and its sheet are there.
    let mut archived = Vec::new();
    if let Some(n) = named.as_ref().filter(|_| with_part) {
        let old: Vec<String> =
            n.archive.iter().filter(|f| !files.iter().any(|w| w.file_name().is_some_and(|w| w.eq_ignore_ascii_case(f.as_str())))).cloned().collect();
        warnings.extend(super::manufacture_filing::archive_programs(op, &folder, &old));
        // One that couldn't be moved is still there to be run.
        archived = old.into_iter().filter(|f| !folder.join(f).exists()).collect();
    }
    let as_text = |f: &PathBuf| f.to_string_lossy().into_owned();
    let mut written: Vec<String> = files.iter().map(as_text).collect();
    let there: Vec<String> = there.iter().map(as_text).collect();
    written.extend(there.iter().filter(|_| with_part).cloned());
    let folder = files.first().and_then(|f| f.parent()).map_or(folder, Path::to_path_buf);
    let cycle_time = (!written.is_empty()).then(|| built.setups.first().and_then(|x| x.cycle_time)).flatten();
    // The setup as the design has it, so that the panel's look at it later compares like with like.
    let mut as_kept = s.doc.manufacture.setup(&setup.id).cloned().unwrap_or_else(|| setup.clone());
    if let Some(id) = &r.program {
        super::manufacture_nc_program::as_posted(CMD, s, &mut as_kept, id)?;
    }
    let posted = (!written.is_empty()).then(|| LastPost {
        at: utc_now().unwrap_or_default(),
        name: full,
        number: program_record.number.unwrap_or_default(),
        files: written.iter().cloned().chain([sheet_path.to_string_lossy().into_owned()]).collect(),
        at_machine: there,
        made_from: super::manufacture_nc_program::made_from(&s.doc.manufacture, &as_kept, &shared),
        from: super::manufacture_posted_from::posted_from(s, &as_kept, &shared),
        toolpaths: setup.operations.iter().map(|o| o.id.clone()).collect(),
        alerts: alerts.clone(),
        left_out: missing,
        unchecked: r.skip_checks && r.found.is_none(),
        keep: post_as != PostAs::Program,
        design: s.path.clone(),
        runs: cycle_time,
    });
    let out = PostResult {
        setup: setup.id,
        folder: folder.to_string_lossy().into_owned(),
        program: written.first().cloned(),
        sheet: sheet_path.to_string_lossy().into_owned(),
        lines,
        cycle_time,
        cycle_time_leaves_out: built.setups.first().map(|x| x.cycle_time_leaves_out.clone()).unwrap_or_default(),
        operation_times: built.setups.first().and_then(|x| x.program_time.as_ref()).map(operation_times).unwrap_or_default(),
        programs: written,
        rubs,
        warnings,
        details,
        held: false,
        part_hits,
        stock_hits,
        unchecked,
        alerts,
        posted,
        toolpaths: it_had,
        archived,
        in_the_way: None,
    };
    on_screen(CMD, out, units)
}

/// ProShop's stock sizes for a part, as the shop's tools leave them on the shop's drive.
pub use solidcraft_cam_sheet::part_stock;

/// Where ProShop's stock sizes for the open part would be: by the job's folder, else the design's.
/// `customers_folder` is the preference; blank, the shop's usual one. Nothing is read here.
pub fn part_stock_file(s: &Session, customers_folder: &str) -> Option<PathBuf> {
    let customers = if customers_folder.trim().is_empty() { super::print_find::CUSTOMERS_FOLDER } else { customers_folder };
    part_stock::find(&s.cam_job, s.path.as_deref(), customers)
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

fn short_part_set(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.short_part.set";
    let r: ShortPartParams = crate::schema::read(CMD, p)?;
    let name = r.name.map(|n| n.trim().to_string()).filter(|n| !n.is_empty());
    if let Some(name) = &name {
        check_short_part(name).map_err(|e| bad(CMD, e))?;
    }
    if s.doc.manufacture.short_part != name {
        super::manufacture::manufacture(s).short_part = name.clone();
    }
    Ok(json!({ "name": name }))
}

/// `cam.simulate` or `cam.post` made off the window's thread, from a copy of the session (which
/// shares the session's toolpaths and job): the part and stock checks are slow on a real part,
/// and the window must never wait on them. Stopped, nothing is written: the person asked it to stop.
pub struct OutputJob {
    session: Session,
    command: &'static str,
    params: Value,
}

/// Starts `command` (`cam.simulate` or `cam.post`) with `params` for a worker thread: refused at
/// once, like the command, when its parameters or setup are wrong.
pub fn begin_output(s: &Session, command: &str, params: &Value) -> Result<OutputJob> {
    let (command, setup) = match command {
        "cam.simulate" => ("cam.simulate", crate::schema::read::<SimulateParams>("cam.simulate", params)?.setup),
        "cam.post" => ("cam.post", crate::schema::read::<PostParams>("cam.post", params)?.setup),
        other => return Err(bad(other, "only cam.simulate and cam.post run as a job")),
    };
    // Only whether it is there: what the_setup adds is worked out on the worker.
    if s.doc.manufacture.setup(&setup).is_none() {
        return Err(bad(command, format!("no setup {setup:?}")));
    }
    Ok(OutputJob { session: s.scratch(), command, params: params.clone() })
}

impl OutputJob {
    /// The command it runs.
    pub fn command(&self) -> &str {
        self.command
    }

    /// [`OutputJob::run`] for work nobody is waiting on (the Manufacture window's check in the
    /// background): on half the cores CAM work may take, so the view stays smooth while it runs.
    /// On every core but one it held the PC at 100% and an orbit of the part stuttered (George,
    /// 2026-12-17). It stands still, between two pieces of work, for as long as `hold` says so: a
    /// moment at a time, as what it is in the middle of may be waited for.
    pub fn run_quietly(self, stop: &std::sync::atomic::AtomicBool, hold: &dyn Fn() -> bool, progress: &dyn Fn(OutputStep)) -> Result<Value> {
        let threads = (solidcraft_cam_par::threads() / 2).max(1);
        solidcraft_cam_par::with_threads(threads, || self.run_held(stop, hold, progress))
    }

    /// Runs it, on any thread; `stop` is asked between pieces of work and `progress` told what
    /// it is doing.
    pub fn run(self, stop: &std::sync::atomic::AtomicBool, progress: &dyn Fn(OutputStep)) -> Result<Value> {
        self.run_held(stop, &|| false, progress)
    }

    fn run_held(mut self, stop: &std::sync::atomic::AtomicBool, hold: &dyn Fn() -> bool, progress: &dyn Fn(OutputStep)) -> Result<Value> {
        let stopped = || stop.load(std::sync::atomic::Ordering::SeqCst);
        let cancel = || {
            while !stopped() && hold() {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            stopped()
        };
        let w = Watch { cancel: &cancel, progress };
        if self.command == "cam.post" { post_with(&mut self.session, &self.params, &w) } else { simulate_with(&mut self.session, &self.params, &w) }
    }
}

/// What a running [`OutputJob`] is doing, for its progress line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OutputStep {
    /// Making (or taking the session's) toolpaths.
    Toolpaths,
    /// Cutting the stock, the earlier setups' first.
    Stock,
    /// Checking operation `operation` (named), the `done + 1`th of `of`, against the part and
    /// fixtures.
    Part { done: usize, of: usize, operation: String },
    /// What `cam.simulate` has found in the stock, in the shape of its answer, said before the part
    /// is checked. The answer holds it all again.
    Found(Box<Value>),
    /// Writing the program and its sheet. Said just before a stop is asked for the last time: one
    /// asked for before this was said writes nothing, so a window that hasn't heard it may say so
    /// without waiting for the answer.
    Writing,
}

/// How a run is asked to stop and told what is happening.
struct Watch<'a> {
    cancel: &'a dyn Fn() -> bool,
    progress: &'a dyn Fn(OutputStep),
}

/// Runs `f` asking the watch over this thread, if any, to stop it: a control request answered off
/// the window's thread is then cancelled between pieces of work, as `cam.operation.generate` is
/// (comparison part 9, 2026-12-22: a `cam.post` held the window for over ten minutes).
fn watched<R>(f: impl FnOnce(&Watch<'_>) -> R) -> R {
    let progress = solidcraft_doc::progress::current();
    f(&Watch { cancel: &|| progress.as_ref().is_some_and(|p| p.is_cancelled()), progress: &|_| {} })
}

#[cfg(test)]
#[path = "manufacture_output_tests.rs"]
pub(crate) mod tests;
