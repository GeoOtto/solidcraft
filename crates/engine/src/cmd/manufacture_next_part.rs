//! Splitting an op into parts (George, 2026-12-26: "How do we easily make a op50-1 op50-2", "Like
//! rightclick on the setup and make part 2 or something"): `cam.setup.next_part` adds OP50-2 after
//! OP50, set up the same way on the stock OP50 leaves. OP50 keeps its name: its 1 is implied
//! (George, 2026-12-27).

use serde_json::Value;
use solidcraft_cam_sheet::filing;
use solidcraft_doc::manufacture::{
    self as mfg,
    model::{FixtureLink, FixtureUse, PieceJoint, Setup, SetupFinding, Stock, Tenon, ZeroPick, copies},
};
use solidcraft_doc::manufacture_program::NcProgram;

use super::CommandSpec;
use super::manufacture::{manufacture, new_id};
use super::manufacture_fixture_piece::{PieceNow, piece_now};
use crate::params::bad;
use crate::schema::manufacture::{NextPart, SetupRef};
use crate::schema::{TypedContract, output_schema_for};
use crate::{Result, Session};

const NEXT_PART: TypedContract<SetupRef> = TypedContract::new();

pub static COMMANDS: &[CommandSpec] = &[CommandSpec::new("cam.setup.next_part", "Make Next Part", crate::checked!("cam.setup.next_part", next_part))
    .icon("copy")
    .contract(&NEXT_PART)
    .output(output_schema_for::<NextPart>)
    .params("setup: id (any part of its op) → setup: id of the new one, name, after: id of the setup it follows, renamed?: that setup's new name, when its part number has to be said (a second setup named OP50 becomes OP50-2), without_hand_changes?: fixtures whose plate or soft jaws were changed by hand, copied without that (the new setup says so in its findings until they are changed there too). The new one has the same machine, fixtures, zero, work offset and material, its stock is what the one before leaves, and it has no operations; its fixtures change on their own")];

/// What [`next_part`] would do to a setup's op: read by the menu for its words.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Split {
    /// Where the op's last part is in the program: the new one is a copy of it and goes after it.
    pub last: usize,
    /// The last part's own name with its stage put in, when it had none and is not part 1.
    pub renamed: Option<String>,
    /// The new part's number: 2 for `OP50-2`.
    pub number: u32,
    /// The new setup's name.
    pub name: String,
}

/// How setup `id`'s op takes another part; `None` when there is no such setup. A part never takes the
/// number that one of `programs`, a copy of the op's program, posts as.
pub fn split(setups: &[Setup], programs: &[NcProgram], id: &str) -> Option<Split> {
    let at = setups.iter().position(|x| x.id == id)?;
    let picked = setups.get(at)?;
    // Its op as its program is named by it: what stands in front of the op counts only for a fixture
    // and for a piece of the part (`1234-501.a`), whose OP50 is another op.
    let read = |x: &Setup| filing::parse_program_name(&x.name).name;
    let own_part = |x: &Setup, part: &str| {
        let piece = part.rsplit_once('.').is_some_and(|(_, end)| !end.is_empty() && end.chars().all(|c| c.is_ascii_alphabetic()));
        piece || filing::is_fixture_program(&x.name)
    };
    let op_of = |x: &Setup| match read(x) {
        Some(n) => Some((if own_part(x, &n.part) { n.part.to_ascii_lowercase() } else { String::new() }, n.op)),
        None => solidcraft_cam_sheet::op_number_in(&x.name).or(x.op_number).map(|n| (String::new(), n.to_string())),
    };
    let Some(op) = op_of(picked) else { return Some(split_by_name(setups, at, &picked.name)) };
    // A program that only probes is -0, and one with no stage in its name posts as -1.
    let stage = |x: &Setup| read(x).and_then(|n| n.stage).unwrap_or(u32::from(!super::manufacture_program_names::probe_only(x)));
    // The same part for another machine is no part of its own.
    let parts = || setups.iter().enumerate().filter(|(i, x)| op_of(x).as_ref() == Some(&op) && copies::stands_first(setups, *i));
    let last = parts().map(|(i, _)| i).max().unwrap_or(at);
    let source = setups.get(last)?;
    let own = read(source);
    let others = parts().filter(|(i, _)| *i != last).map(|(_, x)| stage(x)).max();
    // One with no stage of its own never takes one that is taken.
    let first = match (own.as_ref().and_then(|n| n.stage), others) {
        (None, Some(o)) => stage(source).max(o.saturating_add(1)),
        _ => stage(source),
    };
    let copies = parts().flat_map(|(_, x)| programs.iter().filter(|p| p.setup == x.id).filter_map(|p| p.stage)).max();
    let number = first.max(others.unwrap_or(0)).max(copies.unwrap_or(0)).saturating_add(1);
    let head = own.as_ref().and_then(|_| filing::up_to_op(&source.name)).unwrap_or_else(|| format!("OP{}", op.1));
    let renamed = match &own {
        // Part 1 is implied where a name doesn't say it.
        Some(_) if first == 1 => None,
        Some(_) => filing::with_stage(&source.name, first),
        // The op number is only in its own box: the name takes it, so both parts read alike.
        None if solidcraft_cam_sheet::op_number_in(&source.name).is_none() => {
            let part = if first == 1 { String::new() } else { format!("-{first}") };
            Some(format!("OP{}{part} {}", op.1, source.name.trim()))
        }
        None => None,
    };
    Some(Split { last, renamed: renamed.filter(|n| mfg::name_is_valid(n)), number, name: format!("{head}-{number}") })
}

/// A setup with no op number: "Side 1" gives "Side 1 part 2".
fn split_by_name(setups: &[Setup], at: usize, name: &str) -> Split {
    let (head, _) = part_in(name);
    let parts = || setups.iter().enumerate().filter(|(i, x)| part_in(&x.name).0 == head && copies::stands_first(setups, *i));
    let last = parts().map(|(i, _)| i).max().unwrap_or(at);
    let number = parts().map(|(_, x)| part_in(&x.name).1).max().unwrap_or(1).saturating_add(1);
    Split { last, renamed: None, number, name: format!("{head} part {number}") }
}

/// The name before its "part n", and that number: 1 without one.
fn part_in(name: &str) -> (&str, u32) {
    let name = name.trim();
    match name.rsplit_once(" part ").and_then(|(head, n)| Some((head.trim_end(), n.parse().ok()?))) {
        Some((head, n)) if !head.is_empty() => (head, n),
        _ => (name, 1),
    }
}

/// The dovetail tenon `setup` still stands on: the one of the setup its stock comes from, while the
/// part is the same way up and round and no saw has been through it. Anything else has none.
fn tenon_left(setups: &[Setup], setup: &Setup) -> Option<Tenon> {
    let Stock::FromSetup { setup: earlier, cuts, .. } = &setup.stock else { return None };
    let from = setups.iter().find(|x| x.id == *earlier)?;
    let same = |a: [f64; 3], b: [f64; 3]| a.iter().zip(b).all(|(p, q)| (p - q).abs() <= 1e-9);
    let stands = same(from.wcs.x_axis, setup.wcs.x_axis) && same(from.wcs.z_axis, setup.wcs.z_axis);
    from.stock.tenon().filter(|_| cuts.is_empty() && stands).copied()
}

/// Keeps the tenon of a changed `setup` that had one `before`: a caller that gives the stock never
/// says it, and a part that was turned over no longer stands on it.
pub(super) fn keep_tenon(setups: &[Setup], setup: &mut Setup, before: &Setup) {
    let from = |x: &Setup| match &x.stock {
        Stock::FromSetup { setup, .. } => Some(setup.clone()),
        _ => None,
    };
    let had = before.stock.tenon().is_some() && from(before) == from(setup);
    let left = tenon_left(setups, setup).filter(|_| had);
    if let Stock::FromSetup { tenon, .. } = &mut setup.stock {
        *tenon = left;
    }
}

/// After setup `from` changed: the parts that stand on its tenon stand on it as it is now.
pub(super) fn tenons_follow(s: &mut Session, from: usize) {
    for j in from + 1..s.doc.manufacture.setups.len() {
        let setups = &s.doc.manufacture.setups;
        let Some(x) = setups.get(j) else { break };
        if !matches!(&x.stock, Stock::FromSetup { tenon: Some(_), .. }) {
            continue;
        }
        let left = tenon_left(setups, x);
        if left.as_ref() == x.stock.tenon() {
            continue;
        }
        if let Some(Stock::FromSetup { tenon, .. }) = manufacture(s).setups.get_mut(j).map(|x| &mut x.stock) {
            *tenon = left;
        }
    }
}

fn next_part(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.setup.next_part";
    let r: SetupRef = crate::schema::read(CMD, p)?;
    let setups = &s.doc.manufacture.setups;
    if setups.len() >= mfg::MAX_SETUPS {
        return Err(bad(CMD, "too many setups"));
    }
    let no_setup = || bad(CMD, format!("no setup {:?}", r.setup));
    let Split { last, renamed, name, .. } = split(setups, &s.doc.manufacture.nc_programs, &r.setup).ok_or_else(no_setup)?;
    let first = setups.get(last).ok_or_else(no_setup)?;
    // Asked of the last part's version for another machine, the new one goes on from that one.
    let before = setups.iter().find(|x| x.id == r.setup && x.op_id() == first.op_id()).unwrap_or(first).clone();
    let after = setups.iter().rposition(|x| x.op_id() == before.op_id()).unwrap_or(last);
    let name = super::manufacture::check_name(CMD, &name)?;
    // (fixture, its soft jaws) of each piece a person changed.
    let of_use = |u: &FixtureUse| [(&u.piece, false), (&u.jaws, true)].map(|(p, jaws)| p.as_ref().map(|p| (piece_now(s, p), jaws)));
    let changed: Vec<(String, bool)> = before
        .workholding
        .iter()
        .flat_map(|u| of_use(u).into_iter().flatten().filter(|(now, _)| *now == PieceNow::Edited).map(|(_, jaws)| (u.use_id().to_string(), jaws)))
        .collect();
    let mut without_hand_changes: Vec<String> = changed.iter().map(|(fixture, _)| fixture.clone()).collect();
    without_hand_changes.dedup();
    let from = renamed.clone().unwrap_or_else(|| before.name.clone());
    let id = new_id(s, "setup")?;
    let mut next = Setup {
        id: id.clone(),
        name: name.clone(),
        stock: Stock::FromSetup { setup: before.id.clone(), cuts: Vec::new(), tenon: before.stock.tenon().copied() },
        stock_rule: None,
        // The same zero, following the first part's when that is moved.
        zero_from: Some(vec![ZeroPick::Setup { setup: before.id.clone() }]),
        made_by: None,
        stock_piece: None,
        stock_typed: None,
        copy_of: None,
        // The places a component has in the design are the first part's.
        fixture_links: before.fixture_links.iter().map(|l| FixtureLink { occurrences: Vec::new(), ..l.clone() }).collect(),
        operations: Vec::new(),
        findings: Vec::new(),
        ..before.clone()
    };
    // What the last part leaves has no faces to be joined to: a clamp on the stock keeps its place.
    for u in &mut next.workholding {
        let on_stock = |j: &PieceJoint| j.to.as_ref().is_some_and(|to| matches!(to.to, ZeroPick::Stock { .. }));
        u.joint.take_if(|j| on_stock(j));
    }
    mfg::check_workholding(&next.workholding, &next.stock).map_err(|e| bad(CMD, e))?;
    super::manufacture_on_machine::settle(s, &mut next, Some(&before));
    let called = super::manufacture_piece_names::of(&s.doc.manufacture);
    let m = manufacture(s);
    // What started from this op's stock starts from what its new last part leaves.
    for x in &mut m.setups {
        if let Stock::FromSetup { setup, .. } = &mut x.stock
            && *setup == before.id
        {
            setup.clone_from(&id);
        }
    }
    if let (Some(new), Some(x)) = (&renamed, m.setups.get_mut(last)) {
        let (id, was) = (x.id.clone(), std::mem::replace(&mut x.name, new.clone()));
        m.setup_renamed(&id, &was);
    }
    m.setups.insert(after + 1, next);
    // A plate or soft jaws made in the design stand in one setup: the new part gets its own.
    super::manufacture_fixture_piece::settle(CMD, s, &id, None)?;
    super::manufacture_piece_names::follow(s, &called);
    if let Some(x) = manufacture(s).setup_mut(&id) {
        for (fixture, jaws) in changed {
            let u = x.workholding.iter().find(|u| u.use_id() == fixture);
            let component = u.and_then(|u| if jaws { u.jaws.as_ref() } else { u.piece.as_ref() }).map(|p| p.component);
            x.findings.push(SetupFinding::PieceNotCopied { fixture, jaws, from: from.clone(), component });
        }
    }
    serde_json::to_value(NextPart { setup: id, name, after: before.id, renamed, without_hand_changes }).map_err(|e| bad(CMD, e.to_string()))
}

#[cfg(test)]
#[path = "manufacture_next_part_tests.rs"]
mod tests;
