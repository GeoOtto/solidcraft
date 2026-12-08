//! Hand edits of a generated toolpath (`Operation.edits`, `crates/cam-edit`), run on every
//! toolpath the strategy makes, and the `cam.toolpath.passes` / `cam.toolpath.edit.*` commands that
//! read passes and change the edit list.
//!
//! An edited toolpath is never trusted (`cam-plan/INTERFACES.md`, toolpath edits rule 2): the
//! moves the edits made that the strategy did not are checked by the simulation against the
//! conservative copy of the setup's stock (a rapid into material, a shank or holder in it; see
//! [`check`]: a rapid that only touches that copy's skin runs at feed). When a check fails, the edit
//! that made the motion is found by running the edits one more at a time, and it is skipped and
//! named (`EditSkipped { why: would_gouge }`); the rest stand. When the stock cannot be simulated
//! (a body, a setup's leftover, a tilted work plane), edits that add motion are skipped as
//! `not_editable_here` rather than used unchecked.
//!
//! The part itself: the edits here only remove cuts, re-run kept cuts the other way or at another
//! time, and add links above the retract height and entries that ramp down along a kept cut's own
//! path from above it. None of these goes where the strategy's gouge-free cut did not already go
//! in XY, at or above its height. Until the part itself can be checked, a reversed pass and an
//! entry that ramps along a kept cut are skipped as `not_editable_here` too; so are edits that
//! could go where the strategy did not (leads, staying down).

use std::sync::Arc;

use serde_json::{Value, json};

use solidcraft_cam_edit::{Context, apply};
use solidcraft_cam_sim as cam_sim;
use solidcraft_doc::ModelState;
use solidcraft_doc::manufacture::model::{
    BoundarySeg, EditKind, MoveKind, Operation, OperationKind, Setup, SkipReason, Stock, Strategy, Tool, Toolpath, ToolpathEdit,
};
use solidcraft_doc::manufacture::{self as mfg, Manufacture};

use super::CommandSpec;
use super::manufacture_toolpath::{Frame, RefKind, floor, locate};
use crate::params::bad;
use crate::schema::manufacture_toolpath_edit::*;
use crate::schema::{TypedContract, output_schema_for};
use crate::{Result, Session};

const PASSES: TypedContract<PassesParams> = TypedContract::new();
const ADD: TypedContract<EditAddParams> = TypedContract::new();
const UPDATE: TypedContract<EditUpdateParams> = TypedContract::new();
const DELETE: TypedContract<EditRefParams> = TypedContract::new();
const MOVE: TypedContract<EditMoveParams> = TypedContract::new();

pub static COMMANDS: &[CommandSpec] = &[
    CommandSpec::new("cam.toolpath.passes", "Toolpath Passes", crate::checked!("cam.toolpath.passes", passes))
        .contract(&PASSES)
        .output(output_schema_for::<PassesResult>)
        .noundo()
        .read_only()
        .params("operation: id → passes: [{index, start, end, z, length}] of its current (edited) toolpath, the references edits name passes by"),
    CommandSpec::new("cam.toolpath.edit.add", "Edit Toolpath", crate::checked!("cam.toolpath.edit.add", edit_add))
        .contract(&ADD)
        .output(output_schema_for::<EditResult>)
        .params("operation: id; edit: {edit: trim|delete_passes|delete_span|split|reverse|move_pass|link|lead, ...}; on?: bool (true) → operation, edit: id (added last)"),
    CommandSpec::new("cam.toolpath.edit.update", "Change Toolpath Edit", crate::checked!("cam.toolpath.edit.update", edit_update))
        .contract(&UPDATE)
        .output(output_schema_for::<EditResult>)
        .params("operation: id; edit: id; on?: bool; kind?: {edit: ..., ...} → operation, edit"),
    CommandSpec::new("cam.toolpath.edit.delete", "Delete Toolpath Edit", crate::checked!("cam.toolpath.edit.delete", edit_delete))
        .contract(&DELETE)
        .output(output_schema_for::<EditResult>)
        .params("operation: id; edit: id → operation, edit"),
    CommandSpec::new("cam.toolpath.edit.move", "Move Toolpath Edit", crate::checked!("cam.toolpath.edit.move", edit_move))
        .contract(&MOVE)
        .output(output_schema_for::<EditResult>)
        .params("operation: id; edit: id; before?: edit id (absent: last) → operation, edit"),
];

// ---------------------------------------------------------------------------------------------
// Running the edits

/// `raw` (the strategy's toolpath for `op`) with `op`'s edits run on it, checked as the module
/// says. With no edit turned on, `raw` itself.
pub(crate) fn edited(st: &ModelState, setup: &Setup, op: &Operation, tool: &Tool, frame: &Frame, raw: &Toolpath) -> Toolpath {
    if !op.edits.iter().any(|e| e.on) {
        return raw.clone();
    }
    let mut ctx = context(op, tool, raw);
    ctx.boundaries = boundaries(st, setup, frame, &op.edits);
    // Until the part itself can be checked (Verify Vera on #41): a reversed pass, and an entry
    // that ramps along a kept cut, wait. Links above the retract and straight plunges stay.
    for e in op.edits.iter().filter(|e| e.on && matches!(e.kind, EditKind::Reverse { .. })) {
        ctx.skip.push((e.id.clone(), SkipReason::NotEditableHere));
    }
    for id in culprits(raw, &op.edits, &ctx, ramps) {
        ctx.skip.push((id, SkipReason::NotEditableHere));
    }
    let checkable = matches!(setup.stock, Stock::Box { .. } | Stock::Cylinder { .. }) && raw.work_plane.is_none();
    // At most one more round per edit: each round skips one more.
    for _ in 0..=op.edits.len() {
        let e = apply(raw, &op.edits, &ctx);
        if e.added.is_empty() {
            return e.toolpath;
        }
        if !checkable {
            // Nothing can check the new motion: every edit that adds any is skipped.
            let mut changed = false;
            for id in culprits(raw, &op.edits, &ctx, |_, r| r.len()) {
                ctx.skip.push((id, SkipReason::NotEditableHere));
                changed = true;
            }
            if !changed {
                return e.toolpath;
            }
            continue;
        }
        match checked(setup, op, tool, &e.toolpath, &e.added) {
            Some(t) => return t,
            None => {
                // No edit alone is to blame: keep the strategy's own toolpath, never unchecked motion.
                let Some(id) = culprit(setup, op, tool, raw, &ctx) else { return raw.clone() };
                ctx.skip.push((id, SkipReason::WouldGouge));
            }
        }
    }
    apply(raw, &op.edits, &ctx).toolpath
}

/// The edits' context from the operation: its heights and feeds, or, for a strategy without
/// depths (drilling, chamfer, engraving), the toolpath's own highest point for both heights.
fn context(op: &Operation, tool: &Tool, raw: &Toolpath) -> Context {
    let strategy = match &op.kind {
        OperationKind::ThreeAxis(s) | OperationKind::Positional { strategy: s, .. } => Some(s),
        // A 4th-axis toolpath's heights are in its own tilted frames, not the WCS: edits read its
        // highest point instead, like a multi-axis one.
        OperationKind::MultiAxis(_) | OperationKind::RotaryIndexed { .. } | OperationKind::Wrapped { .. } => None,
    };
    let passes = strategy.and_then(|s| match s {
        Strategy::Face { passes }
        | Strategy::Contour2d { passes, .. }
        | Strategy::Pocket2d { passes, .. }
        | Strategy::Adaptive2d { passes, .. }
        | Strategy::Slot { passes, .. }
        | Strategy::Adaptive3d { passes, .. } => Some(passes),
        _ => None,
    });
    let highest = raw.moves.iter().map(|m| m.to[2]).fold(f64::NEG_INFINITY, f64::max);
    let feeds = solidcraft_cam_toolpath::Feeds::of(op, tool).ok();
    let plunge = feeds.map_or(op.plunge_feed, |f| f.plunge);
    let ramp = feeds.map_or(op.plunge_feed, |f| f.ramp);
    match passes {
        Some(p) => Context {
            retract: p.retract_height,
            clearance: p.clearance_height,
            top: p.top,
            stepdown: p.stepdown.max(0.0),
            ramp_angle: p.ramp_angle,
            plunge_feed: plunge,
            ramp_feed: ramp,
            boundaries: Vec::new(),
            skip: Vec::new(),
        },
        None => Context {
            retract: highest,
            clearance: highest,
            top: highest,
            stepdown: 0.0,
            ramp_angle: None,
            plunge_feed: plunge,
            ramp_feed: ramp,
            boundaries: Vec::new(),
            skip: Vec::new(),
        },
    }
}

/// The outline, in the toolpath's frame, of each geometry trim boundary that can be read: the
/// regions of its flat faces facing up the tool axis. One that cannot be read is left out, and
/// its edit is skipped as `boundary_unreadable`.
fn boundaries(st: &ModelState, setup: &Setup, frame: &Frame, edits: &[ToolpathEdit]) -> Vec<(String, Vec<Vec<BoundarySeg>>)> {
    let mut out = Vec::new();
    for e in edits.iter().filter(|e| e.on) {
        let EditKind::Trim { boundary: solidcraft_doc::manufacture::model::Boundary::Geometry { refs }, .. } = &e.kind else { continue };
        let mut loops = Vec::new();
        let mut ok = true;
        for r in refs {
            let read = locate(st, &setup.part_bodies, r, RefKind::Face).and_then(|(b, i)| floor(frame, b, i, r));
            match read {
                Ok(regions) => {
                    for region in regions {
                        for l in region.loops() {
                            match l.segs.iter().map(seg_of).collect::<Option<Vec<_>>>() {
                                Some(segs) => loops.push(segs),
                                // A spline edge: the edits read only lines and arcs.
                                None => ok = false,
                            }
                        }
                    }
                }
                Err(_) => ok = false,
            }
        }
        if ok && !loops.is_empty() {
            out.push((e.id.clone(), loops));
        }
    }
    out
}

fn seg_of(s: &solidcraft_cam_toolpath::Seg2) -> Option<BoundarySeg> {
    match *s {
        solidcraft_cam_toolpath::Seg2::Line { a, b } => Some(BoundarySeg::Line { a: [a.x, a.y], b: [b.x, b.y] }),
        solidcraft_cam_toolpath::Seg2::Arc { center, radius, start, sweep } => {
            Some(BoundarySeg::Arc { center: [center.x, center.y], radius, start, sweep })
        }
        _ => None,
    }
}

/// What the simulation finds on the moves an edit added.
struct Verdict {
    /// One of them reaches real material: a rapid deeper into the stock, or the shank or holder
    /// in it, than the conservative copy's skin can explain.
    gouge: bool,
    /// The added rapids that touch only that skin (each overlap no deeper than about the
    /// erosion plus a cell): they may run, at feed.
    skin: Vec<usize>,
}

/// The added moves of `t` checked against the conservative copy of the setup's stock (#45): a
/// column loses only what the tool covers across its whole cell, so that copy never holds less
/// than the true material. It keeps a skin up to the erosion (√3·cell/2) thick along every cut,
/// which the full tool back in its own sweep touches. So (Verify Vera on #53) an added move is
/// allowed only when the flutes and shank shrunk by the erosion, and the full holder, are clear
/// of that copy (`within_erosion`); one that is allowed but not clear at full size must not be a
/// rapid. A touch shallower than the erosion plus a cell then becomes a light cut at feed, never a
/// rapid into material. `None` when the stock cannot be simulated.
fn check(setup: &Setup, tool: &Tool, t: &Toolpath, added: &[std::ops::Range<usize>]) -> Option<Verdict> {
    let cell = stock_cell(&setup.stock);
    // Poses no further apart than a cell, so a skin touch is within the erosion plus a cell.
    let defaults = cam_sim::SimOptions::default();
    let sim = cam_sim::SimOptions { collision_step: defaults.collision_step.min(cell), ..defaults };
    let options = cam_sim::ProcessOptions { cell: Some(cell), sim, model: cam_sim::StockModel::Conservative, grow: 0.0 };
    let run = [cam_sim::SetupRun { setup, operations: vec![cam_sim::OperationRun { toolpath: t, tool }] }];
    let stock = cam_sim::process::run(&run, &[], &options, &|| false).ok()?;
    let report = stock.setups.first()?.operations.first()?.report.as_ref().ok()?;
    if report.truncated {
        return None;
    }
    let mut verdict = Verdict { gouge: false, skin: Vec::new() };
    for ev in &report.events {
        let stock_event = matches!(ev.kind, cam_sim::EventKind::RapidIntoStock { .. } | cam_sim::EventKind::StockCollision { .. });
        if !stock_event || !added.iter().any(|r| r.contains(&ev.move_index)) {
            continue;
        }
        if !ev.within_erosion {
            verdict.gouge = true;
        } else if matches!(ev.kind, cam_sim::EventKind::RapidIntoStock { .. }) && !verdict.skin.contains(&ev.move_index) {
            verdict.skin.push(ev.move_index);
        }
    }
    Some(verdict)
}

/// `t` as it may run: as it is when its added moves are clear, with the rapids that touch only
/// the skin made feed moves when that holds up when checked again, else `None` (or when the stock
/// cannot be simulated).
fn checked(setup: &Setup, op: &Operation, tool: &Tool, t: &Toolpath, added: &[std::ops::Range<usize>]) -> Option<Toolpath> {
    match check(setup, tool, t, added)? {
        Verdict { gouge: true, .. } => None,
        Verdict { skin, .. } if skin.is_empty() => Some(t.clone()),
        Verdict { skin, .. } => {
            let slowed = at_feed(t.clone(), &skin, op, tool);
            match check(setup, tool, &slowed, added)? {
                Verdict { gouge: false, .. } => Some(slowed),
                Verdict { gouge: true, .. } => None,
            }
        }
    }
}

/// `t` with the rapids `moves` made feed moves: the plunge feed for one that changes height (going
/// down into the skin, or up out of it), the cutting feed for one level.
fn at_feed(mut t: Toolpath, moves: &[usize], op: &Operation, tool: &Tool) -> Toolpath {
    let feeds = solidcraft_cam_toolpath::Feeds::of(op, tool).ok();
    let (cutting, plunge) = feeds.map_or((op.cutting_feed, op.plunge_feed), |f| (f.cutting, f.plunge));
    for &i in moves {
        let from = i.checked_sub(1).and_then(|j| t.moves.get(j)).map(|m| m.to);
        let Some(m) = t.moves.get_mut(i) else { continue };
        if m.kind != MoveKind::Rapid {
            continue;
        }
        let level = from.is_some_and(|f| (f[2] - m.to[2]).abs() <= 1e-9);
        m.kind = MoveKind::Linear;
        m.feed = if level { cutting } else { plunge };
    }
    t
}

/// The first edit, in order, whose new motion the simulation finds in the stock (or cannot check).
fn culprit(setup: &Setup, op: &Operation, tool: &Tool, raw: &Toolpath, ctx: &Context) -> Option<String> {
    let edits = &op.edits;
    for k in 1..=edits.len() {
        let e = apply(raw, &edits[..k], ctx);
        if e.added.is_empty() {
            continue;
        }
        if checked(setup, op, tool, &e.toolpath, &e.added).is_none() {
            return edits[..k].iter().rev().find(|x| x.on && !ctx.skip.iter().any(|(id, _)| *id == x.id)).map(|x| x.id.clone());
        }
    }
    None
}

/// Every edit, in order, that adds motion of its own: `count` of what it added grows with it.
fn culprits(raw: &Toolpath, edits: &[ToolpathEdit], ctx: &Context, count: impl Fn(&Toolpath, &[std::ops::Range<usize>]) -> usize) -> Vec<String> {
    let mut out = Vec::new();
    let first = apply(raw, &[], ctx);
    let mut before = count(&first.toolpath, &first.added);
    for k in 1..=edits.len() {
        let e = apply(raw, &edits[..k], ctx);
        let now = count(&e.toolpath, &e.added);
        let id = &edits[k - 1].id;
        if now > before && e.applied.contains(id) && !ctx.skip.iter().any(|(s, _)| s == id) {
            out.push(id.clone());
        }
        before = now;
    }
    out
}

/// How many of the `added` moves of `t` cut on a slant (a ramp: at feed, moving in XY and Z).
fn ramps(t: &Toolpath, added: &[std::ops::Range<usize>]) -> usize {
    added
        .iter()
        .flat_map(|r| r.clone())
        .filter(|&i| {
            let (Some(m), Some(prev)) = (t.moves.get(i), i.checked_sub(1).and_then(|j| t.moves.get(j))) else { return false };
            let dz = (m.to[2] - prev.to[2]).abs() > 1e-9;
            match m.kind {
                MoveKind::Linear => dz && (m.to[0] - prev.to[0]).hypot(m.to[1] - prev.to[1]) > 1e-9,
                // A helix, even a whole turn that ends above where it began.
                MoveKind::Arc { .. } => dz,
                _ => false,
            }
        })
        .count()
}

/// The simulation's cell for the edit check: as fine as the Simulate button's, coarser on big
/// stock (at most about 250,000 columns).
fn stock_cell(stock: &Stock) -> f64 {
    let area = match stock {
        Stock::Box { min, max, .. } => (max[0] - min[0]).abs() * (max[1] - min[1]).abs(),
        Stock::Cylinder { radius, .. } => 4.0 * radius * radius,
        _ => 0.0,
    };
    let cell = if area.is_finite() { (area / 250_000.0).sqrt() } else { 0.25 };
    cell.max(0.25)
}

// ---------------------------------------------------------------------------------------------
// Commands

fn manufacture(s: &mut Session) -> &mut Manufacture {
    Arc::make_mut(&mut s.doc_mut().manufacture)
}

fn find(cmd: &str, s: &Session, op: &str) -> Result<(usize, usize)> {
    s.doc.manufacture.find_operation(op).ok_or_else(|| bad(cmd, format!("no operation {op:?}")))
}

fn passes(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.toolpath.passes";
    let r: PassesParams = crate::schema::read(CMD, p)?;
    find(CMD, s, &r.operation)?;
    let t = super::manufacture_toolpath::current_toolpath(s, &r.operation)
        .ok_or_else(|| bad(CMD, "this operation has no current toolpath: generate it first (cam.operation.generate)"))?;
    let refs = solidcraft_cam_edit::pass_refs(&t);
    Ok(json!({ "operation": r.operation, "passes": refs }))
}

fn read_kind(cmd: &str, v: &Value) -> Result<EditKind> {
    let k: EditKind = serde_json::from_value(v.clone()).map_err(|e| bad(cmd, format!("`edit`: {e}")))?;
    if k == EditKind::Other {
        return Err(bad(cmd, "`edit`: not an edit this version knows"));
    }
    Ok(k)
}

fn set_edits(cmd: &str, s: &mut Session, (si, oi): (usize, usize), edits: Vec<ToolpathEdit>) -> Result<()> {
    mfg::check_edits(&edits).map_err(|e| bad(cmd, e))?;
    manufacture(s).setups[si].operations[oi].edits = edits;
    Ok(())
}

fn edit_add(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.toolpath.edit.add";
    let r: EditAddParams = crate::schema::read(CMD, p)?;
    let at = find(CMD, s, &r.operation)?;
    let kind = read_kind(CMD, &r.edit)?;
    let id = format!("edit-{}", s.doc_mut().allocate_id()?);
    let mut edits = s.doc.manufacture.setups[at.0].operations[at.1].edits.clone();
    edits.push(ToolpathEdit { id: id.clone(), on: r.on.unwrap_or(true), kind });
    set_edits(CMD, s, at, edits)?;
    Ok(json!({ "operation": r.operation, "edit": id }))
}

fn edit_update(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.toolpath.edit.update";
    let r: EditUpdateParams = crate::schema::read(CMD, p)?;
    let at = find(CMD, s, &r.operation)?;
    let mut edits = s.doc.manufacture.setups[at.0].operations[at.1].edits.clone();
    let e = edits.iter_mut().find(|e| e.id == r.edit).ok_or_else(|| bad(CMD, format!("no edit {:?} on this operation", r.edit)))?;
    let before = e.clone();
    if let Some(on) = r.on {
        e.on = on;
    }
    if let Some(k) = &r.kind {
        e.kind = read_kind(CMD, k)?;
    }
    if *e == before {
        return Err(bad(CMD, "nothing to change: give `on` or `kind` that differs"));
    }
    set_edits(CMD, s, at, edits)?;
    Ok(json!({ "operation": r.operation, "edit": r.edit }))
}

fn edit_delete(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.toolpath.edit.delete";
    let r: EditRefParams = crate::schema::read(CMD, p)?;
    let at = find(CMD, s, &r.operation)?;
    let mut edits = s.doc.manufacture.setups[at.0].operations[at.1].edits.clone();
    let i = edits.iter().position(|e| e.id == r.edit).ok_or_else(|| bad(CMD, format!("no edit {:?} on this operation", r.edit)))?;
    edits.remove(i);
    set_edits(CMD, s, at, edits)?;
    Ok(json!({ "operation": r.operation, "edit": r.edit }))
}

fn edit_move(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.toolpath.edit.move";
    let r: EditMoveParams = crate::schema::read(CMD, p)?;
    let at = find(CMD, s, &r.operation)?;
    let mut edits = s.doc.manufacture.setups[at.0].operations[at.1].edits.clone();
    let i = edits.iter().position(|e| e.id == r.edit).ok_or_else(|| bad(CMD, format!("no edit {:?} on this operation", r.edit)))?;
    if r.before.as_deref() == Some(r.edit.as_str()) {
        return Err(bad(CMD, "an edit can't move before itself"));
    }
    let e = edits.remove(i);
    let to = match &r.before {
        Some(b) => edits.iter().position(|x| x.id == *b).ok_or_else(|| bad(CMD, format!("`before`: no edit {b:?} on this operation")))?,
        None => edits.len(),
    };
    edits.insert(to, e);
    set_edits(CMD, s, at, edits)?;
    Ok(json!({ "operation": r.operation, "edit": r.edit }))
}

#[cfg(test)]
#[path = "manufacture_toolpath_edit_tests.rs"]
pub(crate) mod tests;
