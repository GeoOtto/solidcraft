//! Opening a job's part by its number, and naming its setups from its ops: the SolidCraft side of
//! the shop's Open Work Order, open-part and Name Setups commands (plan: `cam-plan/Plan - ProShop
//! commands in SolidCraft (2026-12-07).md`). Plain rules over folder listings and names: the app
//! lists the jobs folder and opens what these pick. Nothing here builds a path from typed text.

use crate::filing::{is_fixture_program, parse_program_name};
use crate::job::JobContext;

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

/// Names the setups (in setup order) from the job's ops: the ops the Work Order plans a machine
/// for, plus a dovetail op on any resource (`--op-name OP40=DT`), in op order. A setup already set
/// for an OP number or named from one of the job's ops, and a fixture setup, keeps its name (plan
/// #201: "never touching a setup that already has an op"); every other setup takes the next op no
/// setup has claimed, as `<part>_OP<op>-1A`. An op with a letter (OP50.a) can't name a setup, so
/// once one comes next, that setup and those after it are left to the person: offered OP60, the
/// setup for OP50.a would be posted as OP60's. Nothing is proposed without a part number.
pub fn propose_setup_names(job: &JobContext, setups: &[SetupNow]) -> SetupNames {
    let mut out = SetupNames::default();
    let Some(part) = job.part_number.as_deref() else {
        out.left_alone = setups.iter().map(|s| (s.name.clone(), "no part number: open the part from ProShop".to_string())).collect();
        return out;
    };
    let ops = setup_ops(job);
    let own_op = |name: &str| -> Option<u32> { parse_program_name(name).name.and_then(|n| n.op.parse::<u32>().ok()).filter(|op| ops.contains(op)) };
    let claimed: Vec<u32> = setups.iter().filter(|s| !is_fixture_program(&s.name)).filter_map(|s| s.op_number.or_else(|| own_op(&s.name))).collect();
    let mut free = ops.iter().copied().filter(|op| !claimed.contains(op)).peekable();
    let named: Vec<String> = setups
        .iter()
        .filter(|s| !is_fixture_program(&s.name))
        .filter_map(|s| parse_program_name(&s.name).name.map(|n| n.op.to_ascii_lowercase()))
        .collect();
    // The first op with a letter that no setup is named for yet.
    let lettered = job
        .ops
        .iter()
        .filter(|o| o.names_a_setup() && !named.contains(&o.number().to_ascii_lowercase()))
        .map(|o| (o.op, o.number()))
        .min_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.to_ascii_lowercase().cmp(&b.1.to_ascii_lowercase())));
    for s in setups {
        let name = &s.name;
        if is_fixture_program(name) {
            out.left_alone.push((name.clone(), "a fixture program".to_string()));
        } else if let Some(op) = s.op_number {
            out.left_alone.push((name.clone(), format!("already set for OP{op}")));
        } else if let Some(op) = own_op(name) {
            out.left_alone.push((name.clone(), format!("already named for OP{op}")));
        } else if let Some(op) = parse_program_name(name).name.map(|n| n.op).filter(|op| job.ops.iter().any(|o| o.is_lettered_op(op))) {
            out.left_alone.push((name.clone(), format!("already named for OP{op}")));
        } else if let Some((_, op)) = lettered.as_ref().filter(|(n, _)| free.peek().is_none_or(|next| n < next)) {
            out.left_alone.push((name.clone(), format!("OP{op} comes next, and an op with a letter can't name a setup yet: name this one by hand")));
        } else if let Some(op) = free.next() {
            out.renames.push(Rename { setup_id: s.id.clone(), from: name.clone(), to: format!("{part}_OP{op}-1A"), op });
        } else {
            out.left_alone.push((name.clone(), "no op left for it on the Work Order".to_string()));
        }
    }
    out
}

/// The whole-number ops of the job that a setup is made or named for, in op order: the ones it
/// plans a machine for, and a dovetail op on any resource.
fn setup_ops(job: &JobContext) -> Vec<u32> {
    let mut ops: Vec<u32> = job.machines.iter().filter_map(|m| m.op).collect();
    ops.extend(job.op_names.iter().filter(|o| is_dovetail(&o.name)).map(|o| o.op));
    ops.sort_unstable();
    ops.dedup();
    ops
}

/// An op of the job that has no setup yet, for Make Setups.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlannedSetup {
    /// The op as the shop writes it: `50`, or `50.a`.
    pub number: String,
    pub op: u32,
    pub description: Option<String>,
    /// The machine or group of machines the Work Order plans, as written.
    pub resource: Option<String>,
    /// The name its setup gets, `<part>_OP<op>-1A`; none for an op with a letter.
    pub name: Option<String>,
    /// Why no setup can be made for it here.
    pub hold: Option<PlannedHold>,
    /// An op with a letter that comes first and has no setup yet. The setup can be made, but its
    /// stock would not have that op's cuts.
    pub after: Option<String>,
}

/// Why an op's setup has to be made by hand.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PlannedHold {
    /// An op with a letter can't name a setup yet.
    Lettered,
    /// It comes before this setup, whose stock would not start from the new one.
    Before(String),
    /// This setup has no op number, and by Name Setups' order it is this op's.
    Unnamed(String),
}

/// The job's ops that have no setup yet, in op order, by the rules Name Setups has: the ops a
/// machine is planned for or that are a dovetail op, named `<part>_OP<op>-1A`. Fixture setups are
/// passed over. Empty without a part number.
pub fn planned_setups(job: &JobContext, setups: &[SetupNow]) -> Vec<PlannedSetup> {
    let Some(part) = job.part_number.as_deref() else { return Vec::new() };
    let setups: Vec<&SetupNow> = setups.iter().filter(|s| !is_fixture_program(&s.name)).collect();
    // The op a setup's name gives, as written: `50`, or `50.a`.
    let written = |s: &SetupNow| parse_program_name(&s.name).name.map(|n| n.op);
    let op_of = |s: &SetupNow| s.op_number.or_else(|| crate::op_number_in(&s.name));
    let last = setups.iter().filter_map(|s| op_of(s).map(|op| (op, &s.name))).max_by_key(|(op, _)| *op);
    let unnamed = propose_setup_names(job, &setups.iter().map(|s| (*s).clone()).collect::<Vec<_>>()).renames;
    let place = |op: u32| {
        if let Some((_, name)) = last.filter(|(at, _)| op < *at) {
            return Some(PlannedHold::Before(name.clone()));
        }
        unnamed.iter().find(|r| r.op == op).map(|r| PlannedHold::Unnamed(r.from.clone()))
    };
    let mut out: Vec<PlannedSetup> = setup_ops(job)
        .into_iter()
        .filter(|op| !setups.iter().any(|s| op_of(s) == Some(*op) && written(s).is_none_or(|w| w.parse::<u32>().is_ok())))
        .map(|op| PlannedSetup {
            number: op.to_string(),
            op,
            description: job.op_names.iter().find(|o| o.op == op).map(|o| o.name.clone()),
            resource: job.planned_machine(Some(op)).map(str::to_string),
            name: Some(format!("{part}_OP{op}-1A")),
            hold: place(op),
            after: None,
        })
        .collect();
    out.extend(job.ops.iter().filter(|o| o.names_a_setup() && !setups.iter().any(|s| written(s).is_some_and(|w| o.is_lettered_op(&w)))).map(|o| {
        PlannedSetup {
            number: o.number(),
            op: o.op,
            description: o.description.clone(),
            resource: o.resource.clone(),
            name: None,
            hold: Some(PlannedHold::Lettered),
            after: None,
        }
    }));
    out.sort_by(|a, b| a.op.cmp(&b.op).then_with(|| a.number.to_ascii_lowercase().cmp(&b.number.to_ascii_lowercase())));
    let mut letter: Option<String> = None;
    for row in &mut out {
        if row.hold == Some(PlannedHold::Lettered) {
            letter = Some(row.number.clone());
        } else if row.hold.is_none() {
            row.after.clone_from(&letter);
        }
    }
    out
}

/// "DT" as a word, or "dovetail", in an op's description.
pub(crate) fn is_dovetail(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.contains("dovetail") || lower.split(|c: char| !c.is_ascii_alphanumeric()).any(|w| w == "dt")
}
