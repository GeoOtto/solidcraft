//! Opening a job's part by its number, and naming its setups from its ops: the SolidCraft side of
//! the shop's Open Work Order, open-part and Name Setups commands (plan: `cam-plan/Plan - ProShop
//! commands in SolidCraft (2026-12-07).md`). Plain rules over folder listings and names: the app
//! lists the jobs folder and opens what these pick. Nothing here builds a path from typed text.

use crate::filing::{is_fixture_program, parse_program_name};
use crate::job::JobContext;
use crate::naming::{lettered_op, part_with_letter};

/// A part folder found under the jobs folder: `customer` is the folder it sits in
/// (`K:\Current Projects\<customer>\<part>`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PartFolder {
    pub customer: String,
    pub folder: String,
}

/// What a typed part number found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FolderMatch {
    /// One folder: open it.
    One(PartFolder),
    /// Several equally good: list them for the person to pick, never guess (Vera, #201).
    Several(Vec<PartFolder>),
    /// Nothing.
    None,
}

/// The longest part number accepted, in characters.
pub const MAX_PART_LEN: usize = 64;

/// The part folders `typed` names, from the jobs folder's listing (customer, part folder). A
/// folder named exactly the part number wins (ignoring case); else one whose name starts with it
/// followed by a space (`TP-1000 (ProShop Import)` is TP-1000, never TP-100). The typed number
/// is only compared with listed names: one holding a folder separator, a drive, `..` or a control
/// character is refused.
pub fn find_part_folder(typed: &str, listing: &[PartFolder]) -> Result<FolderMatch, String> {
    let t = typed.trim();
    if t.is_empty() {
        return Err("type a part number".to_string());
    }
    if t.chars().count() > MAX_PART_LEN {
        return Err(format!("a part number is at most {MAX_PART_LEN} characters"));
    }
    if t == "." || t.contains("..") || t.chars().any(|c| c.is_control() || matches!(c, '/' | '\\' | ':')) {
        return Err(format!("\"{t}\" is not a part number (no folders, drives or ..)"));
    }
    let exact: Vec<PartFolder> = listing.iter().filter(|p| p.folder.trim().eq_ignore_ascii_case(t)).cloned().collect();
    let found = if exact.is_empty() {
        let prefix = format!("{} ", t.to_ascii_lowercase());
        listing.iter().filter(|p| p.folder.trim().to_ascii_lowercase().starts_with(&prefix)).cloned().collect()
    } else {
        exact
    };
    Ok(match found.len() {
        0 => FolderMatch::None,
        1 => found.into_iter().next().map_or(FolderMatch::None, FolderMatch::One),
        _ => FolderMatch::Several(found),
    })
}

/// The design to open from a part's `CAM_Data` listing (file name, last changed in seconds): the
/// newest `.sc`. The caller says which file it opened and its date (Vera, #201).
pub fn newest_design(listing: &[(String, u64)]) -> Option<&(String, u64)> {
    listing.iter().filter(|(n, _)| n.to_ascii_lowercase().ends_with(".sc")).max_by_key(|(_, t)| *t)
}

/// One proposed new setup name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rename {
    pub setup_id: String,
    pub from: String,
    pub to: String,
    /// The op the new name is for; the setup is set for it too, so Post files it in `OP<op>`.
    pub op: u32,
}

/// A setup as it stands, for Name Setups.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SetupNow {
    pub id: String,
    pub name: String,
    /// The OP number the setup is already set for, if any.
    pub op_number: Option<u32>,
}

/// What Name Setups proposes, shown for OK before anything changes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SetupNames {
    pub renames: Vec<Rename>,
    /// Setups left as they are, and why, in shop words.
    pub left_alone: Vec<(String, String)>,
}

/// The name a setup starts with for op `op` of `part`: `<part>_OP<op>-1A`, the letter of an op like
/// OP50.a on the part ([`part_with_letter`]). `None` when the part already ends in a piece's letter.
pub fn setup_name(part: &str, op: u32, letter: Option<&str>) -> Option<String> {
    let part = letter.map_or_else(|| Some(part.to_string()), |l| part_with_letter(part, l))?;
    Some(format!("{part}_OP{op}-1A"))
}

/// Names the setups (in setup order) from the job's ops: the ops the Work Order plans a machine
/// for or marks as machining, plus a dovetail op on any resource (`--op-name OP40=DT`), in op order, OP50.a after OP50. A
/// setup already set for an OP number or named from one of the job's ops, and a fixture setup, keeps
/// its name (plan #201: "never touching a setup that already has an op"); every other setup takes
/// the next op no setup has claimed ([`setup_name`]). When that op has a letter and the part number
/// already ends in one, no name can be made, so that setup and those after it are left to the
/// person: offered OP60, the setup for OP50.a would be posted as OP60's. Nothing is proposed
/// without a part number. A job that sent no ops leaves each setup its own op number to be named by
/// ([`names_from_own_ops`]).
pub fn propose_setup_names(job: &JobContext, setups: &[SetupNow]) -> SetupNames {
    let mut out = SetupNames::default();
    let Some(part) = job.part_number.as_deref() else {
        out.left_alone = setups.iter().map(|s| (s.name.clone(), "no part number: open the part from ProShop".to_string())).collect();
        return out;
    };
    let ops = job_ops(job);
    if ops.is_empty() {
        return names_from_own_ops(part, setups);
    }
    let shown = |op: &Op| match &op.1 {
        Some(l) => format!("OP{}.{l}", op.0),
        None => format!("OP{}", op.0),
    };
    let owned: Vec<Option<Op>> = setups.iter().map(|s| if is_fixture_program(&s.name) { None } else { own_op(job, &ops, s) }).collect();
    let mut free = ops.iter().filter(|op| !owned.iter().flatten().any(|o| o == *op)).peekable();
    for (s, own) in setups.iter().zip(&owned) {
        let name = &s.name;
        let mut leave = |why: String| out.left_alone.push((name.clone(), why));
        if is_fixture_program(name) {
            leave("a fixture program".to_string());
        } else if let Some(op) = own {
            let how = if s.op_number.is_some() { "set" } else { "named" };
            leave(format!("already {how} for {}", shown(op)));
        } else if let Some(&next) = free.peek() {
            match setup_name(part, next.0, next.1.as_deref()) {
                Some(to) => {
                    free.next();
                    out.renames.push(Rename { setup_id: s.id.clone(), from: name.clone(), to, op: next.0 });
                }
                None => leave(format!("{} comes next, and {part} already ends in a letter: name this one by hand", shown(next))),
            }
        } else {
            leave("no op left for it on the Work Order".to_string());
        }
    }
    out
}

/// Names each setup for the op number it has already, set or in its name (`OP50`), with `part` in
/// front: for a design with no Work Order's ops. A name that has the part and the op already stays,
/// and so does a second setup for one op, since which of the two is the first is the person's to say.
fn names_from_own_ops(part: &str, setups: &[SetupNow]) -> SetupNames {
    let mut out = SetupNames::default();
    let own = |s: &SetupNow| s.op_number.or_else(|| crate::op_number_in(&s.name));
    let named = |s: &SetupNow| {
        parse_program_name(&s.name).name.is_some_and(|n| n.part.eq_ignore_ascii_case(part) && own(s).is_some_and(|op| n.op == op.to_string()))
    };
    let mut taken: Vec<u32> = setups.iter().filter(|s| named(s)).filter_map(own).collect();
    for s in setups {
        let mut leave = |why: String| out.left_alone.push((s.name.clone(), why));
        if is_fixture_program(&s.name) {
            leave("a fixture program".to_string());
        } else if named(s) {
            leave("already named for its op".to_string());
        } else if let Some(op) = own(s) {
            match setup_name(part, op, None) {
                Some(to) if !taken.contains(&op) => {
                    taken.push(op);
                    out.renames.push(Rename { setup_id: s.id.clone(), from: s.name.clone(), to, op });
                }
                _ => leave(format!("another setup is OP{op} already: name this one by hand")),
            }
        } else {
            leave("it has no op number: set one in the setup".to_string());
        }
    }
    out
}

/// An op as its number and the letter as the shop writes it.
type Op = (u32, Option<String>);

/// The ops of the job that a setup is made or named for, in op order, OP50.a after OP50: the ones
/// it plans a machine for or marks as machining, and a dovetail op on any resource.
fn job_ops(job: &JobContext) -> Vec<Op> {
    let mut ops: Vec<Op> = job.machines.iter().filter_map(|m| m.op).map(|op| (op, None)).collect();
    ops.extend(job.op_names.iter().filter(|o| is_dovetail(&o.name)).map(|o| (o.op, None)));
    // A plain op with no machine planned yet is in neither of those.
    ops.extend(job.ops.iter().filter(|o| o.letter.is_none() && o.machining == Some(true)).map(|o| (o.op, None)));
    ops.extend(job.ops.iter().filter(|o| o.is_lettered_setup_op()).map(|o| (o.op, o.letter.clone())));
    ops.sort_by_key(|(op, l)| (*op, l.as_deref().map(str::to_ascii_lowercase)));
    ops.dedup();
    ops
}

/// Whether the job has any op a setup is made or named for.
pub fn has_setup_ops(job: &JobContext) -> bool {
    !job_ops(job).is_empty()
}

/// Which of the job's `ops` a setup is for already, from its set OP number and its name.
fn own_op(job: &JobContext, ops: &[Op], s: &SetupNow) -> Option<Op> {
    if let Some(o) = lettered_op(job, &s.name, s.op_number) {
        return Some((o.op, o.letter.clone()));
    }
    let named = || parse_program_name(&s.name).name.and_then(|n| n.op.parse::<u32>().ok()).filter(|n| ops.iter().any(|(op, _)| op == n));
    let op = s.op_number.or_else(named)?;
    // Set for OP50 on a Work Order with only OP50.a: it is that one's.
    let plain = (op, None);
    if ops.contains(&plain) { Some(plain) } else { ops.iter().find(|(n, _)| *n == op).cloned().or(Some(plain)) }
}

/// The piece of the job a setup cuts: the letter of its op in lower case (`a` for OP50.a, and for
/// `P.a_OP60-1A` too when the job has no OP60.a). `None` for the part itself.
pub fn setup_piece(job: &JobContext, s: &SetupNow) -> Option<String> {
    if let Some((_, Some(letter))) = own_op(job, &job_ops(job), s) {
        return Some(letter.to_ascii_lowercase());
    }
    let name = parse_program_name(&s.name).name?;
    let on_op = name.op.rsplit_once('.').map(|(_, letter)| letter);
    let on_part = || {
        let (_, letter) = name.part.rsplit_once('.').filter(|(_, l)| l.bytes().all(|c| c.is_ascii_alphabetic()))?;
        part_with_letter(job.part_number.as_deref()?, letter).filter(|p| p.eq_ignore_ascii_case(&name.part)).map(|_| letter)
    };
    on_op.or_else(on_part).map(str::to_ascii_lowercase)
}

/// An op of the job that has no setup yet, for Make Setups.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlannedSetup {
    /// The op as the shop writes it: `50`, or `50.a`.
    pub number: String,
    pub op: u32,
    /// The op's letter in lower case: it cuts a separate piece ([`setup_piece`]), so no setup of
    /// another piece comes before it.
    pub piece: Option<String>,
    pub description: Option<String>,
    /// The machine or group of machines the Work Order plans, as written.
    pub resource: Option<String>,
    /// The name its setup gets ([`setup_name`]).
    pub name: Option<String>,
    /// Why no setup can be made for it here.
    pub hold: Option<PlannedHold>,
}

/// Why an op's setup has to be made by hand.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PlannedHold {
    /// An op with a letter, on a part number that ends in one already: no name can be made.
    Lettered,
    /// It comes before this setup of its piece, whose stock would not start from the new one.
    Before(String),
    /// This setup has no op number, and by Name Setups' order it is this op's.
    Unnamed(String),
}

/// The job's ops that have no setup yet, in op order, by the rules Name Setups has: the ops a
/// machine is planned for, that are marked as machining or that are a dovetail op, named by [`setup_name`]. Fixture setups are
/// passed over. Empty without a part number.
pub fn planned_setups(job: &JobContext, setups: &[SetupNow]) -> Vec<PlannedSetup> {
    let Some(part) = job.part_number.as_deref() else { return Vec::new() };
    let setups: Vec<SetupNow> = setups.iter().filter(|s| !is_fixture_program(&s.name)).cloned().collect();
    let ops = job_ops(job);
    // Each setup's piece and op number, one the job doesn't have too.
    let there: Vec<(Option<String>, Option<u32>, &str)> =
        setups.iter().map(|s| (setup_piece(job, s), s.op_number.or_else(|| crate::op_number_in(&s.name)), s.name.as_str())).collect();
    let unnamed = propose_setup_names(job, &setups).renames;
    ops.iter()
        .map(|(op, letter)| (*op, letter.as_deref(), letter.as_deref().map(str::to_ascii_lowercase)))
        .filter(|(op, _, piece)| !there.iter().any(|(p, at, _)| p == piece && *at == Some(*op)))
        .map(|(op, letter, piece)| {
            let name = setup_name(part, op, letter);
            let last = there.iter().filter(|(p, ..)| *p == piece).filter_map(|(_, at, name)| Some(((*at)?, *name))).max_by_key(|(at, _)| *at);
            let hold = match (&name, last) {
                (None, _) => Some(PlannedHold::Lettered),
                (_, Some((at, setup))) if op < at => Some(PlannedHold::Before(setup.to_string())),
                (Some(name), _) => unnamed.iter().find(|r| r.to == *name).map(|r| PlannedHold::Unnamed(r.from.clone())),
            };
            let lettered = letter.and_then(|l| job.ops.iter().find(|o| o.op == op && o.letter.as_deref() == Some(l)));
            let (number, description, resource) = match lettered {
                Some(o) => (o.number(), o.description.clone(), o.resource.clone()),
                None => (
                    op.to_string(),
                    job.op_names.iter().find(|o| o.op == op).map(|o| o.name.clone()),
                    job.planned_machine(Some(op)).map(str::to_string),
                ),
            };
            PlannedSetup { number, op, piece, description, resource, name, hold }
        })
        .collect()
}

/// "DT" as a word, or "dovetail", in an op's description.
pub(crate) fn is_dovetail(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.contains("dovetail") || lower.split(|c: char| !c.is_ascii_alphanumeric()).any(|w| w == "dt")
}
