//! A try that holds a part of a setup, posted while the rest of it is programmed: which letter it
//! takes, what it will be called, what has to be run before it, and what is said in red of it.

use std::collections::BTreeMap;
use std::path::Path;

use solidcraft_cam_sheet::tries::{self, PostAs};
use solidcraft_cam_sheet::{filing, naming};
use solidcraft_doc::manufacture::{Manufacture, model};
use solidcraft_doc::manufacture_program::{LastPost, NcProgram};

use model::{AngleUse, Operation, Passes, RunOrder, Setup, Strategy, Toolpath};

use crate::{Result, Session};

/// The try letter for `operations`: rough, semi-finish, finish or drill when all of them do that,
/// else T. Facing and probing go with any of them; suppressed ones aren't looked at.
pub fn try_letter<'a>(operations: impl IntoIterator<Item = &'a Operation>) -> char {
    let mut letters = operations.into_iter().filter(|o| !o.suppressed).filter_map(letter_of);
    let Some(first) = letters.next() else { return 'T' };
    if letters.all(|l| l == first) { first } else { 'T' }
}

fn letter_of(o: &Operation) -> Option<char> {
    let finishes = |p: &Passes| if p.radial_stock_to_leave.max(p.axial_stock_to_leave) > 1e-9 { 'S' } else { 'F' };
    Some(match o.kind.strategy()? {
        Strategy::Face { .. } | Strategy::Probe(_) => return None,
        Strategy::Adaptive2d { .. } | Strategy::Adaptive3d { .. } => 'R',
        Strategy::Drill { .. } => 'D',
        Strategy::Contour2d { passes, .. }
        | Strategy::Pocket2d { passes, .. }
        | Strategy::Slot { passes, .. }
        | Strategy::Bore { passes, .. }
        | Strategy::Parallel3d { passes, .. }
        | Strategy::Flow3d { passes, .. }
        | Strategy::Blend3d { passes, .. }
        | Strategy::Scallop3d { passes, .. }
        | Strategy::Pencil3d { passes, .. }
        | Strategy::Contour3d { passes, .. }
        | Strategy::SteepShallow3d { passes, .. } => finishes(passes),
        _ => 'T',
    })
}

/// What has to be cut before a try that holds a part of its setup.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Before {
    /// The programs to run first, in the order they run.
    pub programs: Vec<Earlier>,
    /// The toolpaths above it that no program was posted with, by name.
    pub never_posted: Vec<String>,
    /// A toolpath of the try, one that stands below it in the list, and the program that one is in
    /// already: the checks cut them in the list's order.
    pub out_of_order: Option<(String, String, String)>,
    /// An angle probe above it that turns what comes after: its id and name.
    pub angle: Option<(String, String)>,
}

/// A program to run before a try.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Earlier {
    /// The saved program, by id.
    pub id: String,
    /// The name it was last posted under, with the part's.
    pub name: String,
    /// The toolpaths of it the try counts on, by id.
    pub operations: Vec<String>,
}

impl Earlier {
    /// Its name without the part's, as a person says it: `OP50R1`.
    pub fn short(&self) -> String {
        short_name(&self.name)
    }
}

/// `name` without the part's number, when it is one of the standard.
pub fn short_name(name: &str) -> String {
    filing::parse_program_name(name).name.map_or_else(|| name.to_string(), |n| filing::ProgramName { part: String::new(), ..n }.to_string())
}

/// The files of a program folder and of the archive beside it, by name: what the next name goes by.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct InFolder {
    there: Vec<String>,
    archived: Vec<String>,
}

impl InFolder {
    /// Reads `folder`; none are in one that isn't there yet. It can be on a slow drive: never read
    /// it on the window's thread.
    pub fn read(folder: &Path) -> Result<InFolder> {
        let there = super::manufacture_filing::listing(folder)?;
        Ok(InFolder { there, archived: super::manufacture_filing::archived_names(folder)? })
    }
}

/// The name a post of `setup` gets as things are in its `folder`, with the part's: a try of
/// `letter`, or the setup's own program. `None` when no op is known to name it by, or for the
/// setup's own when no part is.
pub fn next_name(s: &Session, setup: &str, letter: Option<char>, folder: &InFolder) -> Option<String> {
    let m = &s.doc.manufacture;
    let setup = m.setup(setup)?;
    let whole = m.nc_programs.iter().find(|p| p.setup == setup.id && p.try_as.is_none());
    let typed = whole.and_then(|p| p.name.clone());
    let read = typed.as_ref().and_then(|typed| filing::parse_program_name(typed).name.filter(|n| !n.part.is_empty() && n.to_string() == *typed));
    let own = match read {
        None if typed.is_none() || letter.is_some() => {
            let names = super::manufacture_program_names::program_names(s, setup, whole.map(|p| p.id.as_str()), None).ok()?;
            names.name.or(names.no_part.filter(|_| letter.is_some()))
        }
        read => read,
    };
    let Some(own) = own else { return typed.filter(|_| letter.is_none()) };
    let op = super::manufacture_output::op_number(setup, &s.cam_job);
    let lettered = naming::lettered_op(&s.cam_job, &setup.name, op).and_then(|o| o.letter.as_deref());
    let limit = super::manufacture_output::name_limit(m, setup, lettered);
    let (parts, unproven) = super::manufacture_nc_program::filed(m, &setup.id);
    let at_machine = super::manufacture_nc_program::at_machine(m, &setup.id);
    let unproven: &[String] = if letter.is_some() { &unproven } else { &[] };
    let filed = tries::Filed { same_toolpaths: &[], parts: &parts, unproven, at_machine: &at_machine };
    let post_as = letter.map_or(PostAs::Program, |letter| PostAs::Try { letter, number: None });
    let named = tries::name_post(post_as, &own, &folder.there, &folder.archived, limit, filed).ok()?;
    Some(limit.map_or_else(|| named.name.to_string(), |c| tries::control_name(&named.name, c, None)))
}

/// What has to be cut before `program`, one of a part of its setup: a try, or a program ticked by
/// hand. Nothing for one that holds all of it. A
/// toolpath is looked up in the program it was last posted in, so a rough posted twice is run once.
pub fn before(m: &Manufacture, program: &NcProgram) -> Before {
    let mut out = Before::default();
    let Some(setup) = m.setup(&program.setup) else { return out };
    let ops: Vec<&Operation> = setup.operations.iter().filter(|o| !o.suppressed).collect();
    let Some(last) = ops.iter().rposition(|o| program.takes(&o.id)) else { return out };
    // The setup's other programs as they were last posted, the newest of them last.
    let mut posted: Vec<&NcProgram> = m.nc_programs.iter().filter(|p| p.setup == setup.id && p.id != program.id && p.last_post.is_some()).collect();
    posted.sort_by_key(|p| p.last_post.as_ref().map(|l| l.at.as_str()));
    let had = |p: &NcProgram, id: &str| {
        p.last_post.as_ref().is_some_and(|l| if l.toolpaths.is_empty() { p.takes(id) } else { l.toolpaths.iter().any(|t| t == id) })
    };
    let last_in = |id: &str| posted.iter().rev().find(|p| had(p, id)).copied();
    // The rest of a setup comes after everything posted so far; a toolpath posted once more, after
    // those above it in the list.
    let rest = !ops.iter().any(|o| program.takes(&o.id) && last_in(&o.id).is_some());
    let mut needs: BTreeMap<usize, Earlier> = BTreeMap::new();
    for (i, o) in ops.iter().enumerate().filter(|(_, o)| !program.takes(&o.id)) {
        if i < last
            && let Some(Strategy::Probe(p)) = o.kind.strategy()
            && p.angle.apply != AngleUse::CheckOnly
        {
            out.angle.get_or_insert_with(|| (o.id.clone(), o.name.clone()));
        }
        let Some(from) = last_in(&o.id) else {
            if i < last {
                out.never_posted.push(o.name.clone());
            }
            continue;
        };
        let Some(name) = from.last_post.as_ref().map(|l| l.name.clone()).filter(|_| rest || i < last) else { continue };
        if rest && let Some(above) = ops.iter().take(i).find(|o| program.takes(&o.id)) {
            out.out_of_order.get_or_insert_with(|| (above.name.clone(), o.name.clone(), short_name(&name)));
        }
        needs.entry(i).or_insert_with(|| Earlier { id: from.id.clone(), name, operations: vec![o.id.clone()] });
    }
    // One entry for each program, where its first toolpath stands.
    for (_, one) in needs {
        match out.programs.iter_mut().find(|p| p.id == one.id) {
            Some(p) => p.operations.extend(one.operations),
            None => out.programs.push(one),
        }
    }
    out
}

/// Why `program`, which goes on with a part a stopped one left on the machine, can't be posted as
/// its setup is now; the reason the window's menu gives too. `machine`: the one it is posted for
/// this once, in place of its own or its setup's.
pub fn no_restart(m: &Manufacture, program: &NcProgram, machine: Option<&String>) -> Option<String> {
    let setup = m.setup(&program.setup).filter(|_| program.restart)?;
    let machine = machine.or(program.machine.as_ref()).or(setup.machine.as_ref()).cloned();
    let mut cutting = setup.operations.iter().filter(|o| !o.suppressed && !by_hand(o));
    if program.try_as.is_none() {
        Some("a program that goes on with a stopped part is a try: give `try_as`".into())
    } else if super::manufacture_output::program_ext(m, &Setup { machine, ..setup.clone() }) == "eia" {
        Some("Only on the Haas machines for now. Post Whole Setup works on the Mazak.".into())
    } else if by_part(setup) {
        Some(NOT_BY_PART.into())
    } else if cutting.all(|o| program.takes(&o.id)) {
        Some("it has every toolpath of the setup, so it starts at the first one: post the whole setup".into())
    } else {
        None
    }
}

/// Lines typed by hand, which cut nothing the program knows of.
pub fn by_hand(op: &Operation) -> bool {
    matches!(op.kind.strategy(), Some(Strategy::ManualNc(_)))
}

/// Whether `setup` finishes one of several parts before the next. Stopped in the second vise, the
/// third is still raw stock, and a file from a later toolpath on would cut that one too.
pub fn by_part(setup: &Setup) -> bool {
    setup.run_order == RunOrder::ByPart && setup.runs().len() > 1
}

const NOT_BY_PART: &str =
    "The setup finishes one vise before the next, so the vises after the stop are still raw. Untick those vises in the setup first.";

/// The toolpaths of its setup that aren't in `program`, one that goes on with a stopped part, by
/// name: those a posted program had before the first one it starts at, and the others, with its own
/// that aren't `made`. Lines typed by hand are told apart from both.
pub(super) fn done_and_not(m: &Manufacture, program: &NcProgram, made: impl Fn(&str) -> bool) -> (Vec<String>, Vec<String>) {
    let live: Vec<&Operation> = m.setup(&program.setup).into_iter().flat_map(|s| &s.operations).filter(|o| !o.suppressed).collect();
    let start = live.iter().position(|o| program.takes(&o.id)).unwrap_or(live.len());
    let below = |id: &String| live.iter().skip(start).any(|o| o.id == *id);
    let mut posted: Vec<&LastPost> =
        m.nc_programs.iter().filter(|p| p.setup == program.setup && p.id != program.id).filter_map(|p| p.last_post.as_ref()).collect();
    posted.sort_by_key(|l| l.at.as_str());
    let was_cut = |i: usize, id: &str| {
        // One moved up since the program was posted stood after the stop in it.
        let last = posted.iter().rev().find(|l| l.toolpaths.iter().any(|t| t == id));
        i < start && last.is_some_and(|l| l.toolpaths.iter().take_while(|t| !below(t)).any(|t| t == id))
    };
    let (mut done, mut not_here) = (Vec::new(), Vec::new());
    for (i, o) in live.iter().enumerate().filter(|(_, o)| !by_hand(o)) {
        if program.takes(&o.id) && made(&o.id) {
            continue;
        }
        if was_cut(i, &o.id) { done.push(o.name.clone()) } else { not_here.push(o.name.clone()) }
    }
    (done, not_here)
}

/// What a post of `program` has to know of the rest of its setup: the programs to run before it, and
/// the made toolpaths above its last one that aren't in it, in the setup's order.
pub(super) fn rest_of(s: &Session, program: &NcProgram) -> (Vec<String>, Vec<Toolpath>) {
    let m = &s.doc.manufacture;
    let first = before(m, program).programs.into_iter().map(|p| p.name).collect();
    let live = m.setup(&program.setup).into_iter().flat_map(|x| &x.operations).filter(|o| !o.suppressed);
    let ops: Vec<&Operation> = live.collect();
    let last = ops.iter().rposition(|o| program.takes(&o.id)).unwrap_or(0);
    let statuses = super::manufacture_toolpath::statuses(s);
    let made: Vec<_> = statuses.made().iter().collect();
    let left_out = ops.iter().take(last).filter(|o| !program.takes(&o.id));
    (first, left_out.filter_map(|o| made.iter().find(|(id, _)| *id == o.id).map(|(_, t)| Toolpath::clone(t))).collect())
}

/// What a post of `program` says for a Haas: a try has its setup's own O number, so the control
/// has it from more than one file.
pub(super) fn same_number(m: &Manufacture, program: &NcProgram, setup: &Setup) -> Option<String> {
    let first = before(m, program).programs;
    let haas = m.machines.iter().any(|x| Some(x.id.as_str()) == setup.machine.as_deref() && super::manufacture_play_program::reads_back(x));
    let names: Vec<String> = first.iter().map(Earlier::short).collect();
    (haas && !names.is_empty()).then(|| format!("the same O number as {}", names.join(" and ")))
}

/// The red lines of a post of `program`. `changed` says whether what a program was last posted from
/// is not what the design makes now, and `made` whether a toolpath is made as the design is now.
pub(super) fn red_lines(m: &Manufacture, program: &NcProgram, changed: impl Fn(&NcProgram) -> bool, made: impl Fn(&str) -> bool) -> Vec<String> {
    let b = before(m, program);
    let name = |id: &String| m.setup(&program.setup).and_then(|s| s.operations.iter().find(|o| o.id == *id)).map_or(id.clone(), |o| o.name.clone());
    let mut out = Vec::new();
    for p in &b.programs {
        if let Some(x) = m.nc_programs.iter().find(|x| x.id == p.id).filter(|x| changed(x)) {
            let file = p.short();
            let by_one_number = x.last_post.as_ref().is_some_and(|l| l.from.is_empty());
            out.push(if program.restart && by_one_number {
                format!(
                    "couldn't tell whether what {file} left on the machine is still right: the job was changed since, and {file} was posted by an older version, which didn't keep what"
                )
            } else if program.restart {
                format!(
                    "{file} was changed after it was posted: what is on the machine was cut by the old one, and this program counts on the new cut"
                )
            } else {
                format!("{file} was changed after it was posted, and this program counts on the new cut: post {file} again and run it first")
            });
        }
    }
    let unmade: Vec<String> = b.programs.iter().flat_map(|p| &p.operations).filter(|o| !made(o)).map(name).collect();
    if !unmade.is_empty() {
        let is = if unmade.len() == 1 { "is" } else { "are" };
        out.push(format!("{} {is} cut before this program and not generated as the job is now: what is left to cut may be wrong", unmade.join(", ")));
    }
    if !b.never_posted.is_empty() {
        let (names, are) = (
            b.never_posted.join(", "),
            if b.never_posted.len() == 1 { "stands above this program's toolpaths and is" } else { "stand above this program's toolpaths and are" },
        );
        out.push(format!("{names} {are} in no posted program: not cut yet"));
    }
    if let Some((this, below, file)) = &b.out_of_order {
        out.push(format!("{this} stands above {below} in the list, and {below} is in {file} already: Simulate and the checks cut {this} first, the machine cuts it after. Move it below"));
    }
    // One that is made is the post's to judge: it stops the program where the angle is missing.
    if let Some((_, probe)) = b.angle.as_ref().filter(|(id, _)| !made(id)) {
        out.push(format!("{probe} measures the part's angle and is not in this program: it runs without that turn. Put the probe in"));
    }
    out
}

#[cfg(test)]
#[path = "manufacture_try_files_tests.rs"]
mod tests;
