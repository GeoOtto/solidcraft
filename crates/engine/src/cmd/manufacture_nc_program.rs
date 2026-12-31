//! The NC programs a design keeps under its setups:
//! what a post goes by (`cam.program.*`), and whether anything in one was
//! changed since it was posted.

use std::collections::hash_map::DefaultHasher;
use std::collections::{BTreeSet, HashMap};
use std::hash::{Hash, Hasher};
use std::path::Path;
use std::sync::{Arc, Mutex, Weak};

use serde_json::{Value, json};
use solidcraft_cam_sheet::filing::{self, Spelled};
use solidcraft_cam_sheet::{JobContext, naming};
use solidcraft_doc::manufacture::{Manufacture, model};
use solidcraft_doc::manufacture_program::{LastPost, MAX_NC_PROGRAMS, NcProgram};

use model::{
    AngleSettings, AngleUse, Coolant, ManualNc, Move, MoveKind, MoveRole, Operation, Probe, ProbeAxis, ProbeCycle, ProbeKind, ProbeUpdate, Setup,
    Strategy, Toolpath,
};

use super::CommandSpec;
use super::manufacture::{manufacture, new_id};
use super::manufacture_posted_from as posted_from;
pub use super::manufacture_posted_from::Since;
use crate::params::bad;
use crate::schema::manufacture_nc_program::*;
use crate::schema::{TypedContract, output_schema_for};
use crate::{Result, Session};

const CREATE: TypedContract<ProgramCreateParams> = TypedContract::new();
const UPDATE: TypedContract<ProgramUpdateParams> = TypedContract::new();
const COPY: TypedContract<ProgramRef> = TypedContract::new();
const DELETE: TypedContract<ProgramRef> = TypedContract::new();
const POSTED: TypedContract<ProgramPostedParams> = TypedContract::new();

pub static COMMANDS: &[CommandSpec] = &[
    CommandSpec::new("cam.program.create", "New NC Program", crate::checked!("cam.program.create", create))
        .icon("cam_program")
        .contract(&CREATE)
        .output(output_schema_for::<ProgramId>)
        .params("setup: id; name?, number?, machine?, folder? (as in cam.program.update; default the setup's and the shop's standard); operations?: [ids] (default all of the setup's, also those added until it is first posted); try_as?: R|S|F|D|T, a try of a part of the setup, under the setup's name and number with the try's mark; restart?: true, its toolpaths go on with the part a stopped program left on the machine → program: id. The setup's first posts under its own name; a later one that is no try takes the next stage (OP50-2) and its number"),
    CommandSpec::new("cam.program.update", "Edit NC Program", crate::checked!("cam.program.update", update))
        .icon("cam_program")
        .contract(&UPDATE)
        .output(output_schema_for::<ProgramId>)
        .params("program: id; name? (\"\" for the shop's standard name); number? (0 for op x 100 + stage); machine? (\"\" for the setup's); folder? (\"\" for the op's folder); operations?: [ids]; try_as? (\"\" for the setup's program) → program"),
    CommandSpec::new("cam.program.copy", "Copy NC Program", crate::checked!("cam.program.copy", copy))
        .icon("copy")
        .contract(&COPY)
        .output(output_schema_for::<ProgramId>)
        .params("program: id → program: id of the copy, a try of the same toolpaths under the same setup, not posted yet"),
    CommandSpec::new("cam.program.delete", "Delete NC Program", crate::checked!("cam.program.delete", delete))
        .icon("cam_program")
        .contract(&DELETE)
        .output(output_schema_for::<ProgramDeleted>)
        .params("program: id → deleted. The files it wrote stay where they are"),
    CommandSpec::new("cam.program.posted", "Keep Posted Program", crate::checked!("cam.program.posted", posted))
        .icon("cam_post")
        .contract(&POSTED)
        .output(output_schema_for::<ProgramId>)
        .doc_only()
        .params("setup: id; program?: id (default the setup's first, made when it has none); posted: cam.post's `posted`; toolpaths?: [ids] the setup had when it was posted (default those it has now) → program: id. A program that took all of them keeps those: one made later goes in it when it is ticked"),
];

fn find(cmd: &str, s: &Session, id: &str) -> Result<usize> {
    s.doc.manufacture.nc_programs.iter().position(|p| p.id == id).ok_or_else(|| bad(cmd, format!("no NC program {id:?}")))
}

/// The toolpaths `ids` ticked in `setup`, in its order; `None` when that is all of them.
fn ticked(cmd: &str, setup: &Setup, ids: &[String]) -> Result<Option<Vec<String>>> {
    if let Some(id) = ids.iter().find(|id| !setup.operations.iter().any(|o| o.id == **id)) {
        return Err(bad(cmd, format!("{} has no toolpath {id:?}", setup.name)));
    }
    let its: Vec<String> = setup.operations.iter().filter(|o| ids.contains(&o.id)).map(|o| o.id.clone()).collect();
    if its.is_empty() {
        return Err(bad(cmd, "tick at least one toolpath"));
    }
    Ok((its.len() < setup.operations.len()).then_some(its))
}

/// The stage of one more program of `setup`: none for its first, which takes the setup's own; for
/// a later one the next after every stage the op's setups and their programs have.
fn next_stage(s: &Session, setup: &Setup) -> Option<u32> {
    let m = &s.doc.manufacture;
    if !m.nc_programs.iter().any(|p| p.setup == setup.id && p.try_as.is_none()) {
        return None;
    }
    let op = |x: &Setup| super::manufacture_output::op_number(x, &s.cam_job);
    let of_op = m.setups.iter().filter(|x| x.id == setup.id || (op(x).is_some() && op(x) == op(setup)));
    of_op
        .flat_map(|x| {
            let own = super::manufacture_program_names::stage_of(x);
            m.nc_programs.iter().filter(|p| p.setup == x.id).filter_map(|p| p.stage).chain([own])
        })
        .max()
        .map(|n| n.saturating_add(1))
}

/// Adds `program` after its setup's others.
fn add(cmd: &str, s: &mut Session, mut program: NcProgram) -> Result<String> {
    if s.doc.manufacture.nc_programs.len() >= MAX_NC_PROGRAMS {
        return Err(bad(cmd, "too many NC programs"));
    }
    program.check().map_err(|e| bad(cmd, e))?;
    program.id = new_id(s, "nc")?;
    let id = program.id.clone();
    let all = &mut manufacture(s).nc_programs;
    let at = all.iter().rposition(|p| p.setup == program.setup).map_or(all.len(), |i| i + 1);
    all.insert(at, program);
    Ok(id)
}

fn create(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.program.create";
    let r: ProgramCreateParams = crate::schema::read(CMD, p)?;
    let setup = s.doc.manufacture.setup(&r.setup).ok_or_else(|| bad(CMD, format!("no setup {:?}", r.setup)))?;
    let stage = next_stage(s, setup).filter(|_| r.try_as.as_deref().is_none_or(str::is_empty));
    let mut program = NcProgram { setup: setup.id.clone(), stage, restart: r.restart, ..NcProgram::default() };
    let typed = ProgramUpdateParams {
        program: String::new(),
        name: r.name,
        number: r.number,
        machine: r.machine,
        folder: r.folder,
        operations: r.operations,
        try_as: r.try_as,
        try_to: r.try_to,
        proven_to: r.proven_to,
    };
    fill(CMD, s, &mut program, typed)?;
    if let Some(why) = super::manufacture_try_files::no_restart(&s.doc.manufacture, &program, None) {
        return Err(bad(CMD, format!("`restart`: {why}")));
    }
    let id = add(CMD, s, program)?;
    Ok(json!({ "program": id }))
}

fn copy(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.program.copy";
    let r: ProgramRef = crate::schema::read(CMD, p)?;
    let from = &s.doc.manufacture.nc_programs[find(CMD, s, &r.program)?];
    let setup = s.doc.manufacture.setup(&from.setup).ok_or_else(|| bad(CMD, "its setup is gone"))?;
    // Its own name, number and last post are the first one's. It is made to split the toolpaths, which
    // makes each a try of a part of the setup (George, 2026-12-27: "We don't split up unless you
    // actually make a part 2").
    let its = || setup.operations.iter().filter(|o| from.takes(&o.id));
    let try_as = from.try_as.or_else(|| Some(super::manufacture_try_files::try_letter(its())));
    let operations = Some(its().map(|o| o.id.clone()).collect());
    let next = NcProgram { try_as, operations, restart: false, name: None, number: None, last_post: None, ..from.clone() };
    let id = add(CMD, s, next)?;
    Ok(json!({ "program": id }))
}

/// Puts what is typed (all of `r` but its `program`) in `next`; a field left out stays.
fn fill(cmd: &str, s: &Session, next: &mut NcProgram, r: ProgramUpdateParams) -> Result<()> {
    let m = &s.doc.manufacture;
    let text = |t: String| Some(t.trim().to_string()).filter(|t| !t.is_empty());
    if let Some(name) = r.name {
        next.name = text(name);
    }
    if let Some(n) = r.number {
        next.number = Some(n).filter(|n| *n > 0);
        if next.number.is_some_and(|n| solidcraft_cam_sheet::filing::MACRO_NUMBERS.contains(&n)) {
            return Err(bad(cmd, "the control keeps the 9000s for macros: give another program number"));
        }
    }
    if let Some(machine) = r.machine {
        next.machine = text(machine);
        if let Some(id) = next.machine.as_ref().filter(|id| !m.machines.iter().any(|x| x.id == **id)) {
            return Err(bad(cmd, format!("`machine`: no machine {id:?} in the design")));
        }
    }
    if let Some(folder) = r.folder {
        next.folder = text(folder);
    }
    next.try_to = r.try_to.or(next.try_to);
    next.proven_to = r.proven_to.or(next.proven_to);
    if let Some(letter) = r.try_as {
        let mut letters = letter.trim().chars();
        next.try_as = letters.next();
        if letters.next().is_some() {
            return Err(bad(cmd, "`try_as` is one letter: R, S, F, D or T, or \"\" for the setup's program"));
        }
    }
    let setup = || m.setup(&next.setup).ok_or_else(|| bad(cmd, "its setup is gone"));
    let mut operations = next.operations.clone();
    if let Some(ids) = &r.operations {
        operations = ticked(cmd, setup()?, ids)?;
    }
    // Posted before ([`posted`]), or a try, it names them also when that is all of them.
    if operations.is_none() && (next.try_as.is_some() || next.last_post.is_some() && r.operations.is_some()) {
        operations = Some(setup()?.operations.iter().map(|o| o.id.clone()).collect());
    }
    next.operations = operations;
    next.check().map_err(|e| bad(cmd, e))
}

fn update(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.program.update";
    let r: ProgramUpdateParams = crate::schema::read(CMD, p)?;
    let i = find(CMD, s, &r.program)?;
    let mut next = s.doc.manufacture.nc_programs[i].clone();
    let id = r.program.clone();
    fill(CMD, s, &mut next, r)?;
    // A try made the setup's program is one more of them, when it has one already.
    if s.doc.manufacture.nc_programs[i].try_as.is_some() && next.try_as.is_none() && next.stage.is_none() {
        next.stage = s.doc.manufacture.setup(&next.setup).and_then(|x| next_stage(s, x));
    }
    if s.doc.manufacture.nc_programs[i] != next {
        manufacture(s).nc_programs[i] = next;
    }
    Ok(json!({ "program": id }))
}

fn delete(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.program.delete";
    let r: ProgramRef = crate::schema::read(CMD, p)?;
    let i = find(CMD, s, &r.program)?;
    manufacture(s).nc_programs.remove(i);
    Ok(json!({ "deleted": r.program }))
}

fn posted(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.program.posted";
    let r: ProgramPostedParams = crate::schema::read(CMD, p)?;
    let id = match r.program {
        Some(id) => id,
        None => match s.doc.manufacture.nc_programs.iter().find(|x| x.setup == r.setup && x.try_as.is_none()) {
            Some(first) => first.id.clone(),
            None => {
                if s.doc.manufacture.setup(&r.setup).is_none() {
                    return Err(bad(CMD, format!("no setup {:?}", r.setup)));
                }
                add(CMD, s, NcProgram { setup: r.setup.clone(), ..NcProgram::default() })?
            }
        },
    };
    let i = find(CMD, s, &id)?;
    let posted = r.toolpaths.or_else(|| {
        let of = s.doc.manufacture.setup(&s.doc.manufacture.nc_programs[i].setup)?;
        Some(of.operations.iter().map(|o| o.id.clone()).collect())
    });
    // A try of all of the setup that was proven is the setup's program from here on.
    let is = &s.doc.manufacture.nc_programs[i];
    let all = || s.doc.manufacture.setup(&is.setup).is_some_and(|x| x.operations.iter().all(|o| o.suppressed || is.takes(&o.id)));
    let proven = is.try_as.is_some() && filing::parse_program_name(&r.posted.name).name.is_some_and(|n| n.try_mark.is_none()) && all();
    let program = &mut manufacture(s).nc_programs[i];
    if proven {
        program.try_as = None;
    }
    let its_folder = |l: &LastPost| l.files.first().map(|f| folder_of(f).to_ascii_lowercase());
    let folder = its_folder(&r.posted);
    program.last_post = Some(r.posted);
    // From here on it is a file that may be running: a toolpath made later goes in it only when it
    // is ticked.
    if program.operations.is_none() {
        program.operations = posted.filter(|ids| !ids.is_empty());
    }
    // The parts it was proven from are in the archive now. One in another folder is a file that is
    // still there to be run: its row stays until a person clears it (Verify Vera, 2026-12-27).
    let gone = |p: &NcProgram| {
        let last = p.last_post.as_ref().filter(|l| l.at_machine.is_empty() && its_folder(l) == folder);
        last.and_then(|l| l.files.first()).is_some_and(|f| r.archived.iter().any(|a| a.eq_ignore_ascii_case(file_name(f))))
    };
    let setup = r.setup;
    manufacture(s).nc_programs.retain(|p| p.id == id || p.setup != setup || p.try_as.is_none() || !gone(p));
    Ok(json!({ "program": id }))
}

/// `setup` as saved program `id` posts it: only its ticked toolpaths, on its machine.
pub(super) fn as_posted(cmd: &str, s: &Session, setup: &mut Setup, id: &str) -> Result<NcProgram> {
    let program = s.doc.manufacture.nc_programs[find(cmd, s, id)?].clone();
    if program.setup != setup.id {
        return Err(bad(cmd, format!("NC program {id:?} belongs to another setup")));
    }
    setup.operations.retain(|o| program.takes(&o.id));
    if let Some(machine) = program.machine.as_ref().filter(|id| s.doc.manufacture.machines.iter().any(|m| m.id == **id)) {
        setup.machine = Some(machine.clone());
    }
    Ok(program)
}

/// What stands above the last of `toolpaths` in setup `id` and isn't among them, in the setup's
/// order: what a post of them has to know was cut, measured or left before. `None` where nothing
/// is left out, or only toolpaths that couldn't be made and that the program has no more to know of.
///
/// An angle probe and typed lines are taken from their settings: they are left out all the same
/// while their toolpath is out of date or can't be made. Another one not ticked counts as a cut of
/// its tool then, so that a probe doesn't correct that tool for a cut it may not have measured.
pub(super) fn left_out_above(s: &Session, id: &str, program: Option<&NcProgram>, toolpaths: &[Toolpath]) -> Option<Vec<Toolpath>> {
    let live: Vec<_> = s.doc.manufacture.setup(id).into_iter().flat_map(|x| &x.operations).filter(|o| !o.suppressed).collect();
    let angle = |o: &Operation| matches!(o.kind.strategy(), Some(Strategy::Probe(p)) if matches!(p.probe, ProbeKind::AngleX | ProbeKind::AngleY));
    // One that couldn't be made is there without its moves.
    let holds = |t: &Toolpath, o: &Operation| !t.moves.is_empty() && (!angle(o) || t.moves.iter().any(|m| angle_of(m).is_some()));
    let is_in = |o: &Operation| toolpaths.iter().any(|t| t.operation == o.id && holds(t, o));
    let last = live.iter().rposition(|o| is_in(o))?;
    let gone: Vec<&Operation> = live.into_iter().take(last).filter(|o| !is_in(o)).collect();
    let not_ticked = gone.iter().any(|o| program.is_some_and(|p| !p.takes(&o.id)));
    let statuses = not_ticked.then(|| super::manufacture_toolpath::statuses(s));
    let made = |o: &Operation| statuses.as_ref()?.made().iter().find(|(of, t)| *of == o.id && !t.moves.is_empty()).map(|(_, t)| Toolpath::clone(t));
    let above: Vec<Toolpath> = gone
        .iter()
        .filter_map(|o| match o.kind.strategy() {
            Some(Strategy::Probe(p)) if angle(o) => angle_probe(o, p),
            Some(Strategy::ManualNc(_)) => ManualNc::toolpath(o).ok(),
            Some(Strategy::Probe(_)) => made(o),
            _ => made(o).or_else(|| program.is_some_and(|p| !p.takes(&o.id)).then(|| stand_in(o, MoveKind::Linear))),
        })
        .collect();
    (not_ticked || !above.is_empty()).then_some(above)
}

/// What the angle that `m` measures is used for; `None` for any other move.
fn angle_of(m: &Move) -> Option<&AngleSettings> {
    match &m.kind {
        MoveKind::Probe { cycle: ProbeCycle::Angle { angle, .. }, .. } => Some(angle),
        _ => None,
    }
}

/// What a program has to know of angle probe `o` that it goes without: how the toolpaths after it
/// turn. `None` for one that only checks the angle.
fn angle_probe(o: &Operation, p: &Probe) -> Option<Toolpath> {
    if p.angle.apply == AngleUse::CheckOnly {
        return None;
    }
    let axis = if p.probe == ProbeKind::AngleX { ProbeAxis::X } else { ProbeAxis::Y };
    let cycle = ProbeCycle::Angle { axis, target: 0.0, spacing: 0.0, nominal_deg: 0.0, angle: p.angle };
    let kind = MoveKind::Probe { cycle, overtravel: 0.0, clearance: 0.0, stylus_radius: 0.0, update: ProbeUpdate::default() };
    Some(stand_in(o, kind))
}

/// A toolpath of `o` with one move, for one that isn't made.
fn stand_in(o: &Operation, kind: MoveKind) -> Toolpath {
    Toolpath {
        operation: o.id.clone(),
        tool: o.tool.clone(),
        spindle_rpm: 0.0,
        coolant: Coolant::Off,
        work_plane: None,
        moves: vec![Move { role: MoveRole::Auto, kind, to: [0.0; 3], axis: [0.0, 0.0, 1.0], feed: 0.0 }],
        findings: Vec::new(),
        control_profile: None,
    }
}

/// The red lines for the angle probes among `left_out` that no program says it stops for: it cuts
/// without their turn.
pub(super) fn turns_missing(setup: &Setup, left_out: &[Toolpath], programs: &[solidcraft_cam_post::Program]) -> Vec<String> {
    let turns = |t: &&Toolpath| t.moves.iter().filter_map(angle_of).any(|a| a.apply != AngleUse::CheckOnly);
    let told = |t: &Toolpath| programs.iter().flat_map(|p| &p.warnings).any(|w| !w.left_out && w.operation.as_ref() == Some(&t.operation));
    let name = |t: &Toolpath| setup.operations.iter().find(|o| o.id == t.operation).map_or_else(|| t.operation.clone(), |o| o.name.clone());
    let missing = left_out.iter().filter(turns).filter(|t| !told(t));
    missing
        .map(|t| format!("{} measures the part's angle and isn't in this program: what it turns is cut without that turn. Put it in", name(t)))
        .collect()
}

/// The files `program`'s last post wrote, when it was of the toolpaths `setup` has now ([`as_posted`]):
/// posted as the next try, they are what it takes the place of.
pub(super) fn posted_of_the_same(program: &NcProgram, setup: &Setup) -> Vec<String> {
    let Some(last) = &program.last_post else { return Vec::new() };
    let now: BTreeSet<&str> = setup.operations.iter().map(|o| o.id.as_str()).collect();
    let was: BTreeSet<&str> = last.toolpaths.iter().map(String::as_str).collect();
    if now == was { file_names(program) } else { Vec::new() }
}

/// A path's last part, and the folder before it.
fn file_name(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

fn folder_of(path: &str) -> &str {
    path.rsplit_once(['/', '\\']).map_or("", |(folder, _)| folder)
}

/// The names of the files `program`'s last post wrote with the part.
fn file_names(program: &NcProgram) -> Vec<String> {
    let files = program.last_post.iter().flat_map(|l| l.files.iter().filter(|f| !l.at_machine.contains(f)));
    files.map(|f| file_name(f).to_string()).collect()
}

/// The names of the programs of `setup` last posted into a machine's own folder.
pub(super) fn at_machine(m: &Manufacture, setup: &str) -> Vec<String> {
    let last = m.nc_programs.iter().filter(|p| p.setup == setup).filter_map(|p| p.last_post.as_ref());
    last.flat_map(|l| &l.at_machine).map(|f| file_name(f).to_string()).collect()
}

/// The files last posted of `setup`: its tries of a part of it, and its own program when that was
/// not posted as a try, proven or as a new revision.
pub(super) fn filed(m: &Manufacture, setup: &str) -> (Vec<String>, Vec<String>) {
    let of = |part: bool| m.nc_programs.iter().filter(move |p| p.setup == setup && p.try_as.is_some() == part);
    let unproven = of(false).filter(|p| p.last_post.as_ref().is_some_and(|l| !l.keep));
    (of(true).flat_map(file_names).collect(), unproven.flat_map(file_names).collect())
}

/// What is said in red when `part`, a try of a part of its setup, is posted: what has to run
/// before it and does not hold any more.
pub(super) fn part_alerts(s: &Session, part: &NcProgram) -> Vec<String> {
    let statuses = super::manufacture_toolpath::statuses(s);
    let now: Made<'_> = statuses.made().iter().map(|(id, t)| (id.as_str(), t.as_ref())).collect();
    let found = posted_from::found(s, true);
    super::manufacture_try_files::red_lines(
        &s.doc.manufacture,
        part,
        |p| {
            let its = found.as_deref().and_then(|f| f.iter().find(|(id, _)| *id == p.id)).filter(|_| part.restart);
            state(s, p, &now, found.as_deref()).0 == ProgramState::Changed
                && its.is_none_or(|(_, told)| told.changed_above(&s.doc.manufacture, p, part))
        },
        |id| now.contains_key(id),
    )
}

/// What is said, not in red, when `part` is posted after programs nobody can tell are still right:
/// posted before Millmold kept what a program was made from, or with a fixture's file out of reach.
pub(super) fn part_not_told(s: &Session, part: &NcProgram) -> Vec<String> {
    let statuses = super::manufacture_toolpath::statuses(s);
    let now: Made<'_> = statuses.made().iter().map(|(id, t)| (id.as_str(), t.as_ref())).collect();
    let found = posted_from::found(s, true);
    let m = &s.doc.manufacture;
    // Those that say what they were made from, or those that don't.
    let not_told = |id: &str, says: bool| {
        let its = |p: &NcProgram| p.id == id && p.last_post.as_ref().is_some_and(|l| l.from.is_empty() != says);
        m.nc_programs.iter().any(|p| its(p) && state(s, p, &now, found.as_deref()).0 == ProgramState::NotChecked)
    };
    let first = super::manufacture_try_files::before(m, part).programs;
    let line = |says: bool| {
        let names: Vec<String> = first.iter().filter(|p| not_told(&p.id, says)).map(super::manufacture_try_files::Earlier::short).collect();
        let (is, was, it) = if names.len() == 1 { ("is", "was", "it") } else { ("are", "were", "them") };
        let which = names.join(" and ");
        let why = if says { "a fixture's file couldn't be read".to_string() } else { format!("{was} posted by an older version") };
        (!names.is_empty())
            .then(|| format!("couldn't tell whether {which} {is} still what this job makes ({why}): post {it} again if the job was changed since"))
    };
    [false, true].into_iter().filter_map(line).collect()
}

/// What a program of `setup` is made from: everything typed that reaches the file (its toolpaths'
/// values, tools, machine, zero, what the setup's name says of the program's), a point, and the
/// moves themselves.
pub(super) fn made_from(m: &Manufacture, setup: &Setup, toolpaths: &[(String, Arc<Toolpath>)]) -> String {
    let moves: Vec<&Toolpath> = toolpaths.iter().map(|(_, t)| t.as_ref()).collect();
    format!("{:016x}.{:016x}", typed(m, setup), moves_of(&moves))
}

fn typed(m: &Manufacture, setup: &Setup) -> u64 {
    let mut setup = setup.clone();
    setup.findings.clear();
    setup.operations.retain(|o| !o.suppressed);
    for o in &mut setup.operations {
        o.preset = None;
        o.feeds_source = Default::default();
        o.feeds_filled.clear();
        o.formulas.clear();
        o.auto.clear();
        o.same_size = None;
    }
    let (mut name, _) = naming::setup_program("", setup.op_number.unwrap_or(0), &setup.name, false);
    // Written out, as the programs posted before the short names were (George, 2026-12-27).
    name.spelled = Spelled { stage: true, rev: true };
    let name = name.to_string();
    setup.name.clear();
    let tools: Vec<_> = m.tools.iter().filter(|t| setup.operations.iter().any(|o| o.tool == t.id)).collect();
    let machine = m.machines.iter().find(|x| Some(&x.id) == setup.machine.as_ref());
    let mut h = DefaultHasher::new();
    serde_json::to_string(&(name, &setup, tools, machine)).unwrap_or_default().hash(&mut h);
    h.finish()
}

/// One number for all the moves of `toolpaths`: a million of them take some milliseconds.
fn moves_of(toolpaths: &[&Toolpath]) -> u64 {
    let mut h = DefaultHasher::new();
    for t in toolpaths {
        t.operation.hash(&mut h);
        for m in &t.moves {
            match &m.kind {
                MoveKind::Rapid => 0_u8.hash(&mut h),
                MoveKind::Linear => 1_u8.hash(&mut h),
                other => serde_json::to_string(other).unwrap_or_default().hash(&mut h),
            }
            for x in m.to.iter().chain(&m.axis).chain([&m.feed]) {
                x.to_bits().hash(&mut h);
            }
        }
    }
    h.finish()
}

/// Whether a saved program's file is what the design makes now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProgramState {
    NotPosted,
    Posted,
    /// Something in it was changed since it was posted.
    Changed,
    /// Nothing tells: posted by a version that didn't say what it was made from, the design was just
    /// opened and is still being looked at, or a fixture's file can't be read ([`ProgramRow::files_away`]).
    NotChecked,
}

/// What the panel says of a saved program without a press, and what its next post goes under.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProgramRow {
    pub id: String,
    pub state: ProgramState,
    /// What was changed since it was posted, as far as it is known.
    pub since: Vec<Since>,
    /// It is not checked because a fixture's file can't be read, or couldn't when it was posted.
    pub files_away: bool,
    /// The name it posts under, with no try mark; `None` when no op or part is known to name it by.
    pub name: Option<String>,
    pub number: u32,
    /// Where it goes; `None` with no job's folder and none picked.
    pub folder: Option<String>,
    /// For a try of a part of the setup: what is run before it, without the part's number (`OP50R1`).
    pub run_first: Vec<String>,
}

/// [`ProgramRow`]s as last given: the design's session and revision, the job, and the toolpaths.
struct Kept {
    of: (u64, u64),
    job: JobContext,
    /// Only looked at for being the same ones: the paths themselves are not kept for it.
    made: Vec<Weak<Toolpath>>,
    looks: u64,
    rows: Arc<Vec<ProgramRow>>,
}

/// The design's saved programs, in their order. A toolpath that is not made just now says nothing
/// of its moves, only its values are looked at. The same `Arc` is given until something changes, so
/// it is cheap to ask each frame, and the fixture files are gone by as held, never read for it.
pub fn program_rows(s: &Session) -> Arc<Vec<ProgramRow>> {
    static LAST: Mutex<Vec<Kept>> = Mutex::new(Vec::new());
    let m = &s.doc.manufacture;
    if m.nc_programs.is_empty() {
        return Arc::default();
    }
    let statuses = super::manufacture_toolpath::statuses(s);
    let made = statuses.made();
    let same = |was: &[Weak<Toolpath>]| was.len() == made.len() && was.iter().zip(made).all(|(a, (_, b))| std::ptr::eq(a.as_ptr(), Arc::as_ptr(b)));
    let last = || LAST.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let of = (s.uid, s.doc_revision());
    let found = posted_from::found(s, false);
    let looks = posted_from::looks();
    if let Some(k) = last().iter().find(|k| k.of == of && k.looks == looks && same(&k.made) && k.job == s.cam_job) {
        return k.rows.clone();
    }
    let now: Made<'_> = made.iter().map(|(id, t)| (id.as_str(), t.as_ref())).collect();
    let rows = Arc::new(m.nc_programs.iter().map(|p| row(s, p, &now, found.as_deref())).collect::<Vec<_>>());
    let mut last = last();
    last.retain(|k| k.of.0 != s.uid);
    if last.len() >= MOST_KEPT {
        last.remove(0);
    }
    let made = made.iter().map(|(_, t)| Arc::downgrade(t)).collect();
    last.push(Kept { of, job: s.cam_job.clone(), made, looks, rows: rows.clone() });
    rows
}

/// What a first program of `setup` would post under, for the form that makes it.
pub fn first_program(s: &Session, setup: &str) -> ProgramRow {
    row(s, &NcProgram { setup: setup.to_string(), ..NcProgram::default() }, &HashMap::new(), None)
}

/// What a post of `setup` (its saved `program`, or its first one) says in red when program number
/// `number` is another setup's in this job; the form says it while the number is typed.
pub fn number_taken(s: &Session, setup: &str, program: Option<&str>, number: u32) -> Option<String> {
    let setup = s.doc.manufacture.setup(setup)?;
    super::manufacture_program_names::program_names(s, setup, program, Some(number)).ok()?.taken
}

/// The part's folder a program's last post went into; a machine's own is none of the op's.
pub(super) fn posted_folder(p: &NcProgram) -> Option<&Path> {
    let last = p.last_post.as_ref()?;
    // The setup sheet, last of the files, is in a folder of its own inside the op's.
    let programs = last.files.split_last().map_or(&[][..], |(_, programs)| programs);
    programs.iter().find(|f| !last.at_machine.contains(f)).and_then(|f| Path::new(f).parent())
}

/// The toolpaths made as the design is now, by their operation.
type Made<'a> = HashMap<&'a str, &'a Toolpath>;

fn row(s: &Session, p: &NcProgram, now: &Made<'_>, found: Option<&posted_from::Found>) -> ProgramRow {
    let (state, since) = state(s, p, now, found);
    let files_away = state == ProgramState::NotChecked && found.is_some_and(|f| f.iter().any(|(id, told)| *id == p.id && told.files_away));
    let (name, folder) = (p.name.clone(), p.folder.clone());
    let mut row = ProgramRow { id: p.id.clone(), state, since, files_away, name, number: 0, folder, run_first: Vec::new() };
    // A restart goes on where a stopped program left off: nothing runs before it.
    if !p.restart {
        row.run_first = super::manufacture_try_files::before(&s.doc.manufacture, p).programs.iter().map(|x| x.short()).collect();
    }
    let Some(setup) = s.doc.manufacture.setup(&p.setup) else { return row };
    if let Ok(names) = super::manufacture_program_names::program_names(s, setup, Some(p.id.as_str()).filter(|id| !id.is_empty()), p.number) {
        row.name = row.name.or(names.name.map(|n| n.to_string()));
        row.number = names.numbers.first().copied().unwrap_or_default();
    }
    row.folder = row.folder.or_else(|| {
        let op = super::manufacture_output::op_number(setup, &s.cam_job);
        // Drawn often, and the folder can be on a slow network drive: a program that was posted
        // says itself which folder is there (its own, or the op's its machine's is in), and one that
        // wasn't is looked for once by its form.
        let there = |folder: &Path| {
            if p.id.is_empty() { folder.is_dir() } else { posted_folder(p).is_some_and(|x| x == folder || x.parent() == Some(folder)) }
        };
        super::manufacture_output::setup_folder(&s.doc.manufacture, &s.cam_job, op, setup, there).map(|f| f.to_string_lossy().into_owned())
    });
    row
}

/// Whether `p`'s file is what the design makes now, and what was changed when it isn't. `found`: what
/// the last look at the design's posted programs found.
fn state(s: &Session, p: &NcProgram, now: &Made<'_>, found: Option<&posted_from::Found>) -> (ProgramState, Vec<Since>) {
    let Some(last) = &p.last_post else { return (ProgramState::NotPosted, Vec::new()) };
    let Some(mut setup) = s.doc.manufacture.setup(&p.setup).cloned() else { return (ProgramState::Changed, Vec::new()) };
    if as_posted("cam.program", s, &mut setup, &p.id).is_err() {
        return (ProgramState::Changed, Vec::new());
    }
    if last.from.is_empty() {
        // Posted by a version that kept one number for all of it: that one can say it was changed,
        // but not that nothing was.
        let changed = by_one_number(s, &setup, last, now) == ProgramState::Changed;
        return (if changed { ProgramState::Changed } else { ProgramState::NotChecked }, Vec::new());
    }
    match found.and_then(|f| f.iter().find(|(id, _)| *id == p.id)) {
        None => (ProgramState::NotChecked, Vec::new()),
        Some((_, told)) if !told.since.is_empty() => (ProgramState::Changed, told.since.clone()),
        Some((_, told)) if told.files_away => (ProgramState::NotChecked, Vec::new()),
        Some(_) => (ProgramState::Posted, Vec::new()),
    }
}

/// Whether `setup`, as its program posts it, gives the one number it was posted with.
fn by_one_number(s: &Session, setup: &Setup, last: &LastPost, now: &Made<'_>) -> ProgramState {
    let m = &s.doc.manufacture;
    let Some((values, moves)) = last.made_from.split_once('.') else { return ProgramState::Changed };
    if values != format!("{:016x}", typed(m, setup)) {
        return ProgramState::Changed;
    }
    let own: Option<Vec<&Toolpath>> = setup.operations.iter().filter(|o| !o.suppressed).map(|o| now.get(o.id.as_str()).copied()).collect();
    match own {
        Some(own) if moves != format!("{:016x}", moves_of(&own)) => ProgramState::Changed,
        _ => ProgramState::Posted,
    }
}

/// How many designs' [`program_rows`] are kept.
const MOST_KEPT: usize = 8;

#[cfg(test)]
#[path = "manufacture_nc_program_tests.rs"]
mod tests;
