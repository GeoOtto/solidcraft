//! What the programs of a setup are called and numbered, by the shop's standard (proshop-project
//! #14, `solidcraft_cam_sheet::{naming, filing}`), with the job's other setups in view: two setups
//! of one op would post under one name, and a program number must never be used twice in a job.

use std::collections::BTreeSet;

use solidcraft_cam_sheet::filing::{self, MACRO_NUMBERS, ProgramName};
use solidcraft_cam_sheet::{JobContext, naming};
use solidcraft_doc::manufacture::{Manufacture, model};
use solidcraft_doc::manufacture_program::NcProgram;

use model::{OperationKind, Setup, Strategy};

use super::manufacture_output::{MAX_PROGRAM_NUMBER, op_number, setup_folder, version_folder};
use crate::Session;

/// The names and numbers one setup posts under.
#[derive(Debug, Default)]
pub(super) struct ProgramNames {
    /// The shop's program name; `None` when the setup's op or the part isn't known.
    pub name: Option<ProgramName>,
    /// That name with no part in it, when only the part isn't known: what a try goes by (`OP50T1`).
    pub no_part: Option<ProgramName>,
    /// The program numbers, one per program the setup is expected to post, never empty.
    pub numbers: Vec<u32>,
    /// The numbers the job's other setups post under.
    pub others: BTreeSet<u32>,
    /// Lines for the person.
    pub notes: Vec<String>,
    /// Lines said in red.
    pub alerts: Vec<String>,
    /// The one of `alerts` that says the number asked for is another setup's.
    pub taken: Option<String>,
}

/// The first number for a setup with no op number: the post goes through and says it in red.
const NO_OP_NUMBER: u32 = 1;

/// One setup of the job that posts, or one saved program of it, as the standard names it.
struct Named<'a> {
    setup: &'a Setup,
    /// The saved program it is; `None` for a setup that has none yet.
    program: Option<&'a NcProgram>,
    /// `None` for a setup with no op number, which has no standard name.
    name: Option<ProgramName>,
    notes: Vec<String>,
    /// The number its name gives, or why it gives none.
    standard: Result<u32, String>,
}

impl Named<'_> {
    /// The number to ask for: the rule's, else the op's own, else [`NO_OP_NUMBER`].
    fn wanted(&self) -> u32 {
        if let Some(n) = self.program.and_then(|p| p.number) {
            return n;
        }
        match (&self.standard, &self.name) {
            (Ok(n), _) if *n > 0 => *n,
            (_, Some(name)) => name.op.parse().unwrap_or(MAX_PROGRAM_NUMBER).clamp(1, MAX_PROGRAM_NUMBER),
            (_, None) => NO_OP_NUMBER,
        }
    }
}

/// Whether every operation of the setup that cuts or measures is a probing one: the only setup
/// whose program is stage `-0`.
pub(super) fn probe_only(setup: &Setup) -> bool {
    let is = |kind: &OperationKind| {
        matches!(kind, OperationKind::ThreeAxis(Strategy::Probe(_)) | OperationKind::Positional { strategy: Strategy::Probe(_), .. })
    };
    let mut made = setup.operations.iter().filter(|o| !o.suppressed && !o.tool.is_empty()).peekable();
    made.peek().is_some() && made.all(|o| is(&o.kind))
}

/// The stage the setup's own program posts under: its name's, else 1 (0 when it only probes).
pub(super) fn stage_of(setup: &Setup) -> u32 {
    filing::parse_program_name(&setup.name).name.and_then(|n| n.stage).unwrap_or(u32::from(!probe_only(setup)))
}

/// How many programs the setup posts, or its saved `program` alone: a new one wherever the tool
/// changes between the changer and a hand-loaded tool, as the post splits them.
fn programs_of(m: &Manufacture, setup: &Setup, program: Option<&NcProgram>) -> usize {
    let mut hand: Vec<Option<u32>> = setup
        .operations
        .iter()
        .filter(|o| !o.suppressed && program.is_none_or(|p| p.takes(&o.id)))
        .filter_map(|o| m.tools.iter().find(|t| t.id == o.tool))
        .map(|t| t.manual_tool_change.then_some(t.number))
        .collect();
    hand.dedup();
    hand.len().max(1)
}

/// What to say when the Work Order has OP50.a but no plain OP50 and a setup for OP50 doesn't say
/// which piece it is: it is filed as OP50.
fn no_plain_op(job: &JobContext, op: u32, letter: Option<&str>) -> Option<String> {
    let of_op = || job.ops.iter().filter(|o| o.op == op);
    if letter.is_some() || of_op().next().is_none() || of_op().any(|o| o.letter.is_none()) {
        return None;
    }
    let lettered: Vec<String> = of_op().map(|o| format!("OP{}", o.number())).collect();
    Some(format!(
        "the Work Order has {} but no plain OP{op}, and this is filed as OP{op}: put the op's letter on the part in the setup's name (Name Setups does)",
        lettered.join(" and ")
    ))
}

/// The names and numbers of `setup`'s programs, or of its saved `program` alone. `asked` is a
/// program number given for this post.
pub(super) fn program_names(s: &Session, setup: &Setup, program: Option<&str>, asked: Option<u32>) -> Result<ProgramNames, String> {
    if let Some(n) = asked
        && (!(1..=MAX_PROGRAM_NUMBER).contains(&n) || MACRO_NUMBERS.contains(&n))
    {
        return Err(format!("`program_number` must be 1 to {MAX_PROGRAM_NUMBER}, and not in the 9000s, which the control keeps for macros"));
    }
    let m = &s.doc.manufacture;
    let part = naming::part_for_name(s.cam_job.sheet_folder.as_deref(), s.cam_job.part_number.as_deref());
    let letter_of = |x: &Setup| naming::lettered_op(&s.cam_job, &x.name, op_number(x, &s.cam_job)).and_then(|o| o.letter.as_deref());
    // Each piece of the part has its own programs, and their numbers are shared between the pieces:
    // OP50, OP50.a and OP50.b are all O05001 (George, 2026-12-24, proshop-project #27).
    let piece = letter_of(setup);
    // The versions of one op for several machines share its name and number, each in a folder of its
    // own (George, 2026-12-27): the job counts one of them, the setup asked about before the others.
    // Two that would post into one folder are both counted, so they are told apart, and so is a version's
    // program with another number than the counted ones have: another op could want that one.
    let folder = |x: &Setup| version_folder(m, x);
    let made = |x: &Setup| x.operations.iter().any(|o| !o.suppressed);
    let counted_already = |x: &Setup| {
        let mut before = m.setups.iter().take_while(|y| y.id != x.id).filter(|y| y.op_id() == x.op_id() && made(y));
        let mine = x.id != setup.id && x.op_id() == setup.op_id() && folder(x) != folder(setup);
        mine || (x.op_id() != setup.op_id() && before.any(|y| folder(y) != folder(x)))
    };
    let mut job: Vec<Named<'_>> = m
        .setups
        .iter()
        .filter(|x| x.id == setup.id || (x.operations.iter().any(|o| !o.suppressed) && letter_of(x) == piece))
        .flat_map(|x| {
            // A setup with saved programs posts each of them; one with none posts as it stands. A try
            // of a part of it has the setup's own name and number.
            let saved: Vec<_> = m.nc_programs.iter().filter(|p| p.setup == x.id && p.try_as.is_none()).map(Some).collect();
            let units = if saved.is_empty() { vec![None] } else { saved };
            units.into_iter().map(move |program| (x, program))
        })
        .map(|(x, program)| {
            let Some(op) = op_number(x, &s.cam_job) else {
                return Named { setup: x, program, name: None, notes: Vec::new(), standard: Ok(NO_OP_NUMBER) };
            };
            // An op with a letter is a separate piece: its letter goes on the part.
            let letter = letter_of(x);
            let part = part.as_deref().unwrap_or_default();
            let with_letter = letter.and_then(|l| naming::part_with_letter(part, l));
            let (mut name, mut notes) = naming::setup_program(with_letter.as_deref().unwrap_or(part), op, &x.name, probe_only(x));
            // A copy of a setup's program is the next stage of the op.
            name.stage = program.and_then(|p| p.stage).or(name.stage);
            notes.extend(no_plain_op(&s.cam_job, op, letter));
            let standard = filing::o_number(&name.op, name.stage);
            Named { setup: x, program, name: Some(name), notes, standard }
        })
        .collect();
    let counted: Vec<(&str, u32)> = job.iter().filter(|x| !counted_already(x.setup)).map(|x| (x.setup.op_id(), x.wanted())).collect();
    job.retain(|x| !counted_already(x.setup) || !counted.contains(&(x.setup.op_id(), x.wanted())));
    let mut given = filing::job_numbers(&job.iter().map(|x| (x.wanted(), programs_of(m, x.setup, x.program))).collect::<Vec<_>>());
    let mut out = ProgramNames::default();
    let saved = program.and_then(|id| m.nc_programs.iter().find(|p| p.id == id));
    let at = match saved.filter(|p| p.try_as.is_none()) {
        Some(p) => job.iter().position(|x| x.program.is_some_and(|x| x.id == p.id)),
        // A try goes by the setup's own program, whether that is saved yet or not.
        None => {
            let stage = saved.and_then(|p| p.stage);
            let of_setup = |own: bool| job.iter().position(|x| x.setup.id == setup.id && (!own || x.program.and_then(|p| p.stage) == stage));
            of_setup(true).or_else(|| of_setup(false))
        }
    };
    let own = |x: &Named<'_>| at.and_then(|at| job.get(at)).is_some_and(|its| std::ptr::eq(its, x));
    if let Some(at) = at {
        out.numbers = given.remove(at);
    }
    out.others = given.into_iter().flatten().collect();
    if let Some(n) = asked {
        // Typed for this program it comes before the others, which are then given the next free one:
        // the number is still theirs by the rule, or typed for them too.
        let by_rule = at.and_then(|at| job.get(at)).is_some_and(|x| x.standard == Ok(n));
        let theirs = |x: &Named<'_>| !own(x) && x.program.and_then(|p| p.number).map_or(!by_rule && x.standard == Ok(n), |typed| typed == n);
        if out.others.contains(&n) || job.iter().any(theirs) {
            let taken = format!("{} is another setup's program number in this job", filing::o_word(n));
            out.alerts.push(taken.clone());
            out.taken = Some(taken);
        }
        out.numbers = vec![n];
    }
    let Some(number) = out.numbers.first().copied() else {
        return Err("every program number is taken: give `program_number`".into());
    };
    let Some(this) = at.and_then(|at| job.get(at)) else { return Ok(out) };
    // Two programs typed the same name take turns in the archive, whatever their setups are called.
    let posts = saved.or(this.program);
    if let Some(typed) = posts.and_then(|p| p.name.as_ref()) {
        let in_use = |folder: &std::path::Path| {
            let is = |x: &NcProgram| {
                let its = super::manufacture_nc_program::posted_folder(x).or(x.folder.as_deref().map(std::path::Path::new));
                its.is_some_and(|its| its == folder || its.parent() == Some(folder))
            };
            m.nc_programs.iter().any(is)
        };
        // Each goes to its own folder, or its op's.
        let goes = |x: &NcProgram| {
            let own = x.folder.as_deref().map(std::path::PathBuf::from);
            own.or_else(|| {
                let of = m.setups.iter().find(|y| y.id == x.setup)?;
                let op = op_number(of, &s.cam_job);
                // With no job's folder it is asked for at the post, once for each op and machine.
                let asked = || {
                    let folder = std::path::PathBuf::from(naming::op_folder_names(&s.cam_job, op?, &of.name)[0].clone());
                    Some(version_folder(m, of).map_or_else(|| folder.clone(), |machine| folder.join(machine)))
                };
                // The disk isn't read for it: a folder that a program of the job is in is there.
                setup_folder(m, &s.cam_job, op, of, in_use).or_else(asked)
            })
        };
        let twin = |x: &&NcProgram| {
            posts.is_some_and(|p| p.id != x.id && goes(p) == goes(x)) && x.name.as_ref().is_some_and(|n| n.eq_ignore_ascii_case(typed))
        };
        if m.nc_programs.iter().any(|x| twin(&x)) {
            out.alerts.push(format!("another NC program is named {typed} too, and posts over this one: give one of them another name"));
        }
    }
    let Some(name) = &this.name else {
        out.alerts.push(format!("no op number on {}: posted as {}. Put OP and its number in the setup's name", setup.name, filing::o_word(number)));
        return Ok(out);
    };
    out.notes.extend(this.notes.iter().cloned());
    if asked.is_none() {
        let (typed, wanted) = (this.program.and_then(|p| p.number), this.wanted());
        match &this.standard {
            Err(why) if typed.is_none() => out.notes.push(format!("{why} (posted as {})", filing::o_word(number))),
            _ if wanted != number => out.notes.push(format!(
                "{} is already another setup's program number in this job, so {} is posted as {}",
                filing::o_word(wanted),
                setup.name,
                filing::o_word(number)
            )),
            _ => {}
        }
    }
    let version = |x: &Named<'_>| x.setup.op_id() == setup.op_id() && folder(x.setup) != folder(setup);
    let same = |x: &&Named<'_>| !own(x) && !version(x) && x.name.as_ref().is_some_and(|n| n.is(name));
    if let Some(other) = job.iter().find(same) {
        let op = &name.op;
        out.alerts.push(format!(
            "{} posts under the same program name as {}, {name}: name the setups OP{op} and OP{op}-2",
            other.setup.name, setup.name
        ));
    }
    *(if name.part.is_empty() { &mut out.no_part } else { &mut out.name }) = Some(name.clone());
    Ok(out)
}
