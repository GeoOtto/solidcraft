//! The same op programmed for another machine (George, 2026-12-27: "if we wanted to add it to a new
//! machine, we should just have a new version of the op for that machine. And maybe that should be a
//! right-click option"): `cam.setup.copy_for_machine` copies a setup with its toolpaths, and
//! `cam.setup.bring_over` brings what was changed on one over to the other. Nothing links the two.

use serde_json::Value;
use solidcraft_doc::manufacture::{
    self as mfg,
    model::{
        FixtureLink, FixtureUse, Operation, Setup, SetupFinding, Stock, ZeroPick,
        copies::{self, Difference},
    },
};

use super::CommandSpec;
use super::manufacture::{manufacture, new_id, setup_index};
use super::manufacture_fixture_piece::{PieceNow, piece_now};
use crate::params::bad;
use crate::schema::manufacture::{
    BringOverParams, BroughtOver, CopyForMachineParams, MachineCopy, VersionDifference, VersionsDiffer, VersionsDifferParams,
};
use crate::schema::{TypedContract, output_schema_for};
use crate::{Result, Session};

const COPY: TypedContract<CopyForMachineParams> = TypedContract::new();
const DIFFER: TypedContract<VersionsDifferParams> = TypedContract::new();
const BRING: TypedContract<BringOverParams> = TypedContract::new();

pub static COMMANDS: &[CommandSpec] = &[
    CommandSpec::new("cam.setup.copy_for_machine", "Copy for Another Machine", crate::checked!("cam.setup.copy_for_machine", copy_for_machine))
        .icon("copy")
        .contract(&COPY)
        .output(output_schema_for::<MachineCopy>)
        .params("setup: id; machine: a program or shop machine id no other version of the op is on; feeds_folder?, feeds_folder_away?, feeds_folder_as_read? (fill the filled speeds and feeds afresh for that machine) → setup: id of the copy, name, copy_of: id of the setup its op's versions are tied to, feeds_filled?: [operation id], without_hand_changes?: fixtures whose plate or soft jaws were changed by hand, copied without that. The copy has everything of the setup, its toolpaths too, stands right after it, and later setups go on from the one they went on from"),
    CommandSpec::new("cam.setup.versions_differ", "Compare Versions of a Setup", crate::checked!("cam.setup.versions_differ", versions_differ))
        .icon("compare")
        .contract(&DIFFER)
        .output(output_schema_for::<VersionsDiffer>)
        .params("setup: id; with: id of the same op on another machine → toolpaths: [{operation?: id in setup, with?: id in the other, name, cut: bool, feeds: bool}] (a toolpath that only one of them has names only that one; cut: what it cuts or how; feeds: tool, speeds, feeds or coolant)")
        .read_only(),
    CommandSpec::new("cam.setup.bring_over", "Bring Changes Over", crate::checked!("cam.setup.bring_over", bring_over))
        .icon("copy")
        .contract(&BRING)
        .output(output_schema_for::<BroughtOver>)
        .params("from: setup id; to: id of the same op on another machine; cuts?: [operation id in from] (what each cuts and how; one that `to` doesn't have comes over whole); feeds?: [operation id in from] (tool, speeds, feeds and coolant); remove?: [operation id in to that from doesn't have] → setup: id of to, changed: [operation id in to], removed?: [operation id]"),
];

/// The two versions of one op that `a` and `b` are, or why they aren't.
fn two_versions<'a>(cmd: &str, s: &'a Session, a: &str, b: &str) -> Result<(&'a Setup, &'a Setup)> {
    let setups = &s.doc.manufacture.setups;
    let of = |id: &str| setups.get(setup_index(cmd, s, id)?).ok_or_else(|| bad(cmd, format!("no setup {id:?}")));
    let (a, b) = (of(a)?, of(b)?);
    if a.id == b.id || a.op_id() != b.op_id() {
        return Err(bad(cmd, format!("{:?} and {:?} are not the same op on two machines", a.name, b.name)));
    }
    Ok((a, b))
}

fn copy_for_machine(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.setup.copy_for_machine";
    let r: CopyForMachineParams = crate::schema::read(CMD, p)?;
    let at = setup_index(CMD, s, &r.setup)?;
    let setups = &s.doc.manufacture.setups;
    if setups.len() >= mfg::MAX_SETUPS {
        return Err(bad(CMD, "too many setups"));
    }
    let Some(before) = setups.get(at).cloned() else { return Err(bad(CMD, format!("no setup {:?}", r.setup))) };
    if !super::manufacture_machines::known(s, &r.machine) {
        return Err(bad(CMD, format!("`machine`: no machine {:?} in the program or the shop's machines", r.machine)));
    }
    if copies::versions(setups, &before).any(|x| x.machine.as_deref() == Some(r.machine.as_str())) {
        return Err(bad(CMD, format!("{:?} is on that machine already", before.name)));
    }
    let after = setups.iter().rposition(|x| x.op_id() == before.op_id()).unwrap_or(at);
    // (fixture, its soft jaws) of each piece a person changed.
    let of_use = |u: &FixtureUse| [(&u.piece, false), (&u.jaws, true)].map(|(p, jaws)| p.as_ref().map(|p| (piece_now(s, p), jaws)));
    let changed: Vec<(String, bool)> = before
        .workholding
        .iter()
        .flat_map(|u| of_use(u).into_iter().flatten().filter(|(now, _)| *now == PieceNow::Edited).map(|(_, jaws)| (u.use_id().to_string(), jaws)))
        .collect();
    let mut without_hand_changes: Vec<String> = changed.iter().map(|(fixture, _)| fixture.clone()).collect();
    without_hand_changes.dedup();
    let id = new_id(s, "setup")?;
    let mut next = Setup {
        id: id.clone(),
        copy_of: Some(before.op_id().to_string()),
        machine: Some(r.machine.clone()),
        // It gets a stock of its own in the design; one changed there is the same body for both.
        stock_piece: None,
        // The places a component has in the design are the first one's.
        fixture_links: before.fixture_links.iter().map(|l| FixtureLink { occurrences: Vec::new(), ..l.clone() }).collect(),
        ..before.clone()
    };
    for op in &mut next.operations {
        op.copy_of = Some(op.first_id().to_string());
    }
    let called = super::manufacture_piece_names::of(&s.doc.manufacture);
    super::manufacture_machines::ensure(CMD, s, &r.machine)?;
    // One place typed for the other machine says nothing of this one.
    super::manufacture_on_machine::settle(s, &mut next, Some(&before));
    manufacture(s).setups.insert(after + 1, next);
    for i in 0..before.operations.len() {
        let op = new_id(s, "op")?;
        if let Some(x) = manufacture(s).setups.get_mut(after + 1).and_then(|x| x.operations.get_mut(i)) {
            x.id = op;
        }
    }
    if let Some(x) = manufacture(s).setups.get_mut(after + 1) {
        let own = |id: &str| before.operations.iter().position(|o| o.id == id);
        let ids: Vec<String> = x.operations.iter().map(|o| o.id.clone()).collect();
        for f in &mut x.findings {
            if let SetupFinding::OperationsNotFollowed { operations, .. } = f {
                *operations = operations.iter().filter_map(|id| ids.get(own(id)?).cloned()).collect();
            }
        }
        keep_own_originals(&mut x.operations, &before.operations);
    }
    let look = super::manufacture_feeds::Look::of(r.feeds_folder_away, r.feeds_folder_as_read);
    let mut feeds_filled = Vec::new();
    if let (Some(folder), Some(mut made)) = (&r.feeds_folder, s.doc.manufacture.setups.get(after + 1).cloned()) {
        (feeds_filled, _) = super::manufacture_feeds::after_material(&mut made, folder, look, false, &s.doc.manufacture);
        if let Some(x) = manufacture(s).setups.get_mut(after + 1) {
            *x = made;
        }
    }
    // A plate, a vise or soft jaws in the design stand in one setup: the copy gets its own.
    super::manufacture_fixture_piece::settle(CMD, s, &id, None)?;
    super::manufacture_stock_piece::settle(s, &id, None);
    super::manufacture_piece_names::follow(s, &called);
    if let Some(x) = manufacture(s).setup_mut(&id) {
        for (fixture, jaws) in changed {
            let u = x.workholding.iter().find(|u| u.use_id() == fixture);
            let component = u.and_then(|u| if jaws { u.jaws.as_ref() } else { u.piece.as_ref() }).map(|p| p.component);
            x.findings.push(SetupFinding::PieceNotCopied { fixture, jaws, from: before.name.clone(), component });
        }
    }
    let copy_of = before.op_id().to_string();
    serde_json::to_value(MachineCopy { setup: id, name: before.name, copy_of, feeds_filled, without_hand_changes })
        .map_err(|e| bad(CMD, e.to_string()))
}

fn versions_differ(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.setup.versions_differ";
    let r: VersionsDifferParams = crate::schema::read(CMD, p)?;
    let (here, there) = two_versions(CMD, s, &r.setup, &r.with)?;
    let toolpaths = copies::differing(here, there)
        .into_iter()
        .map(|d| match d {
            Difference::Changed { here, there, how } => VersionDifference {
                operation: Some(here.id.clone()),
                with: Some(there.id.clone()),
                name: here.name.clone(),
                cut: how.cut,
                feeds: how.feeds,
            },
            Difference::OnlyHere(o) => VersionDifference { operation: Some(o.id.clone()), with: None, name: o.name.clone(), cut: true, feeds: true },
            Difference::OnlyThere(o) => VersionDifference { operation: None, with: Some(o.id.clone()), name: o.name.clone(), cut: true, feeds: true },
        })
        .collect();
    serde_json::to_value(VersionsDiffer { toolpaths }).map_err(|e| bad(CMD, e.to_string()))
}

/// `to` with what `from` cuts and how, keeping its own tool, speeds, feeds, coolant, note and name.
fn with_cut(to: &Operation, from: &Operation) -> Operation {
    Operation {
        id: to.id.clone(),
        name: to.name.clone(),
        copy_of: to.copy_of.clone(),
        note: to.note.clone(),
        tool: to.tool.clone(),
        preset: to.preset,
        spindle_rpm: to.spindle_rpm,
        cutting_feed: to.cutting_feed,
        plunge_feed: to.plunge_feed,
        free_feed: to.free_feed,
        coolant: to.coolant,
        speed_up_light_cuts: to.speed_up_light_cuts,
        feeds_source: to.feeds_source,
        // A step that came over is this toolpath's own from now on.
        feeds_filled: to.feeds_filled.iter().filter(|f| f.field.is_speed()).cloned().collect(),
        ..from.clone()
    }
}

/// `to` with the tool of `from`, its speeds, feeds and coolant. The name goes along with the tool it says.
fn with_feeds(to: &Operation, from: &Operation) -> Operation {
    Operation {
        name: if to.tool == from.tool { to.name.clone() } else { from.name.clone() },
        tool: from.tool.clone(),
        preset: from.preset,
        spindle_rpm: from.spindle_rpm,
        cutting_feed: from.cutting_feed,
        plunge_feed: from.plunge_feed,
        free_feed: from.free_feed,
        coolant: from.coolant,
        speed_up_light_cuts: from.speed_up_light_cuts,
        feeds_source: from.feeds_source,
        feeds_filled: from
            .feeds_filled
            .iter()
            .filter(|f| f.field.is_speed())
            .chain(to.feeds_filled.iter().filter(|f| !f.field.is_speed()))
            .cloned()
            .collect(),
        ..to.clone()
    }
}

/// Points each imported toolpath of `operations` at the original it is compared with there, where it
/// names the one of `from`, the other version. One that has none there any more has nothing to be
/// compared with.
fn keep_own_originals(operations: &mut [Operation], from: &[Operation]) {
    let ids: Vec<(String, String)> = operations.iter().map(|o| (o.id.clone(), o.first_id().to_string())).collect();
    for i in operations.iter_mut().filter_map(|o| o.imported.as_mut()) {
        let Some(named) = i.original.as_ref().filter(|named| !ids.iter().any(|(id, _)| id == *named)) else { continue };
        let first = from.iter().find(|o| o.id == *named).map(Operation::first_id);
        i.original = ids.iter().find(|(_, x)| Some(x.as_str()) == first).map(|(id, _)| id.clone());
        i.compared = None;
        i.waits &= i.original.is_some();
    }
}

fn bring_over(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.setup.bring_over";
    let r: BringOverParams = crate::schema::read(CMD, p)?;
    let (from, to) = two_versions(CMD, s, &r.from, &r.to)?;
    let from_setup = from;
    if r.cuts.is_empty() && r.feeds.is_empty() && r.remove.is_empty() {
        return Err(bad(CMD, "nothing to bring over: name at least one toolpath"));
    }
    let named = r.cuts.iter().chain(&r.feeds);
    if let Some(gone) = named.into_iter().find(|id| !from.operations.iter().any(|o| o.id == **id)) {
        return Err(bad(CMD, format!("no toolpath {gone:?} in {:?}", from.name)));
    }
    for id in &r.remove {
        let Some(o) = to.operations.iter().find(|o| o.id == *id) else {
            return Err(bad(CMD, format!("`remove`: no toolpath {id:?} in the setup it is brought to")));
        };
        if from.operations.iter().any(|x| x.first_id() == o.first_id()) {
            return Err(bad(CMD, format!("`remove`: both have {:?}", o.name)));
        }
    }
    let (mut next, from) = (to.operations.clone(), from.operations.clone());
    // The ones in `from` nobody has looked at since its stock or zero moved, and why.
    let not_followed = |x: &Setup| {
        x.findings.iter().find_map(|f| match f {
            SetupFinding::OperationsNotFollowed { operations, why } => Some((operations.clone(), why.clone())),
            _ => None,
        })
    };
    let (unseen, why) = not_followed(from_setup).unwrap_or_default();
    let to_id = to.id.clone();
    // The toolpaths of `to` whose cut was brought, those of an unseen one apart.
    let (mut looked_at, mut not_looked_at) = (Vec::new(), Vec::new());
    let mut changed = Vec::new();
    for (i, o) in from.iter().enumerate() {
        let (cut, feeds) = (r.cuts.contains(&o.id), r.feeds.contains(&o.id));
        if !cut && !feeds {
            continue;
        }
        if let Some(mine) = next.iter_mut().find(|x| x.first_id() == o.first_id()) {
            let mut now = if cut { with_cut(mine, o) } else { mine.clone() };
            if feeds {
                now = with_feeds(&now, o);
            }
            if cut {
                now = super::manufacture_formulas::worked_for_its_tool(&s.doc, &now);
                if unseen.contains(&o.id) { &mut not_looked_at } else { &mut looked_at }.push(now.id.clone());
            }
            if now != *mine {
                changed.push(now.id.clone());
                *mine = now;
            }
            continue;
        }
        // One this version doesn't have comes whole, after the one it follows there.
        if next.len() >= mfg::MAX_OPERATIONS {
            return Err(bad(CMD, "too many toolpaths in this setup"));
        }
        let made = Operation { id: new_id(s, "op")?, copy_of: Some(o.first_id().to_string()), ..o.clone() };
        let before = from.iter().take(i).rev().find_map(|b| next.iter().position(|x| x.first_id() == b.first_id()));
        changed.push(made.id.clone());
        if unseen.contains(&o.id) {
            not_looked_at.push(made.id.clone());
        }
        next.insert(before.map_or(0, |b| b + 1), made);
    }
    next.retain(|o| !r.remove.contains(&o.id));
    keep_own_originals(&mut next, &from);
    for o in &mut next {
        let Some(tool) = s.doc.manufacture.tool(&o.tool) else { continue };
        if changed.contains(&o.id) {
            mfg::check_operation(o).and_then(|()| mfg::check_operation_tool(o, tool)).map_err(|e| bad(CMD, format!("{:?}: {e}", o.name)))?;
        }
    }
    if let Some(x) = manufacture(s).setup_mut(&to_id) {
        x.operations = next;
        for id in looked_at.iter().chain(&r.remove) {
            x.operation_checked(id);
        }
        x.note_not_followed(not_looked_at, why);
    }
    serde_json::to_value(BroughtOver { setup: to_id, changed, removed: r.remove }).map_err(|e| bad(CMD, e.to_string()))
}

/// Points what goes on from setup `gone`, which is about to be deleted, at the version of its op that
/// stands first after that: their stock, and a zero taken from it. The setup they go on from now, or
/// `None` where the op has no other version.
pub(super) fn go_on_from_another(s: &mut Session, gone: &str) -> Option<String> {
    let to = copies::takes_over(&s.doc.manufacture.setups, gone)?.id.clone();
    for x in &mut manufacture(s).setups {
        if let Stock::FromSetup { setup, .. } = &mut x.stock
            && setup == gone
        {
            setup.clone_from(&to);
        }
        for z in x.zero_from.iter_mut().flatten() {
            rename_setup(z, gone, &to);
        }
    }
    Some(to)
}

fn rename_setup(pick: &mut ZeroPick, gone: &str, to: &str) {
    match pick {
        ZeroPick::Setup { setup } if setup == gone => *setup = to.to_string(),
        ZeroPick::Axes { pick, .. } | ZeroPick::Away { pick, .. } => rename_setup(pick, gone, to),
        _ => {}
    }
}

#[cfg(test)]
#[path = "manufacture_machine_copy_tests.rs"]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests;
