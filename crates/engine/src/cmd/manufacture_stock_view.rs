//! The in-process stock after an operation, for the view to draw (George, 2026-12-05: "I'm not
//! seeing in process stock"; again 2026-12-07). The setups the stock comes from are cut in order
//! (cam-sim `process::run`) with the operations' toolpaths, made or taken from the session's,
//! and the material left after the picked operation becomes a closed mesh in design
//! coordinates, with the creases where its faces meet drawn as lines.
//!
//! Display only: it is the closest picture of the stock (cam-sim's `Centre` model), never used to
//! decide anything. It is slow on a real part, so the window runs [`StockViewJob::run`] on a
//! thread of its own, from a copy of the session that shares its toolpaths.

use std::hash::{Hash, Hasher};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use solidcraft_cam_sim::process::{self, InProcessStock, OperationRun, ProcessOptions, SetupRun};
use solidcraft_cam_sim::{ClosedMesh, Obstacle, SimError};
use solidcraft_doc::manufacture::Manufacture;
use solidcraft_doc::manufacture::model::{Operation, Setup, Stock, Tool, Toolpath};

use super::manufacture_stock_check::{ReadStock, read_notes, stock_solid};
use super::manufacture_toolpath::{current_made, current_toolpath_in, is_probing, toolpath_until};
use crate::Session;

/// The most triangles drawn for a stock; a finer stock is worked out again on a coarser grid.
pub const MAX_SHOWN_TRIANGLES: usize = 300_000;
/// Two faces meeting at more than this (radians, about 20°) draw their edge as a line.
const CREASE: f64 = 0.35;

/// The stock after one operation, ready to draw.
#[derive(Clone, Debug, Default)]
pub struct ShownStock {
    /// The operation it is after.
    pub operation: String,
    /// The mesh's corners, design coordinates (mm).
    pub positions: Arc<[[f64; 3]]>,
    /// Three corners each, wound outward.
    pub triangles: Arc<[[u32; 3]]>,
    /// Lines where faces meet at a crease, design coordinates.
    pub edges: Arc<[[[f64; 3]; 2]]>,
    /// The simulation's grid, mm: walls are within about this of where they are.
    pub cell: f64,
    /// What it could not show, in words: an earlier operation with no toolpath, one the
    /// simulation could not follow. The stock then shows more material than there is.
    pub notes: Vec<String>,
}

/// Working out [`ShownStock`] for an operation, on any thread.
pub struct StockViewJob {
    session: Session,
    operation: String,
}

/// Starts the stock after `operation`: refused at once when there is no such operation.
///
/// # Errors
/// An operation that is not in the program, or one that is suppressed.
pub fn begin_stock_view(s: &Session, operation: &str) -> Result<StockViewJob, String> {
    let mfg = &s.doc.manufacture;
    let (si, oi) = mfg.find_operation(operation).ok_or_else(|| format!("no operation {operation:?}"))?;
    if mfg.setups[si].operations[oi].suppressed {
        return Err("the operation is suppressed: it cuts nothing".into());
    }
    Ok(StockViewJob { session: s.scratch(), operation: operation.to_string() })
}

/// What the stock after an operation is cut with ([`stock_toolpaths`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StockToolpaths {
    /// Another number whenever one of those toolpaths is made, changed or goes out of date.
    pub key: u64,
    /// Whether an operation among them has no current toolpath, so its cut would be missing.
    pub missing: bool,
}

/// The toolpaths the stock after `operation` is cut with: those the session has now, of every
/// live operation up to it and of the setups its stock comes from. None is made. Each call
/// checks the operations' keys, so ask it when the design's revision or
/// [`toolpaths_made`](super::manufacture_toolpath::toolpaths_made) changes, not every frame.
pub fn stock_toolpaths(s: &Session, operation: &str) -> StockToolpaths {
    let mfg = &s.doc.manufacture;
    let st = s.world_state().ok();
    let mut h = std::collections::hash_map::DefaultHasher::new();
    let mut missing = false;
    if let Some((si, oi)) = mfg.find_operation(operation)
        && let Ok(chain) = chain(&mfg.setups, si)
    {
        for k in chain {
            let Some(su) = mfg.setups.get(k) else { continue };
            for o in cut_before(su, (k == si).then_some(oi)) {
                let made = current_made(s, st.as_deref(), &o.id);
                missing |= made.is_none();
                (&o.id, made).hash(&mut h);
            }
        }
    }
    StockToolpaths { key: h.finish(), missing }
}

/// The live operations of `su`, up to and including `upto` when it is given.
fn cut_before(su: &Setup, upto: Option<usize>) -> impl Iterator<Item = &Operation> {
    let ops = upto.and_then(|oi| su.operations.get(..=oi)).unwrap_or(&su.operations);
    ops.iter().filter(|o| !o.suppressed)
}

/// What a stopped job answers.
pub const STOPPED: &str = "stopped";

impl StockViewJob {
    /// The operation it is for.
    pub fn operation(&self) -> &str {
        &self.operation
    }

    /// Works it out; `stop` is asked between operations and inside the simulation.
    ///
    /// # Errors
    /// Stopped ([`STOPPED`]), a stock that cannot be made, or one with no material left.
    pub fn run(self, stop: &AtomicBool) -> Result<ShownStock, String> {
        let cancel = || stop.load(Ordering::Relaxed);
        let s = &self.session;
        let st = s.world_state().map_err(|e| e.to_string())?;
        let mfg = &s.doc.manufacture;
        let (si, oi) = mfg.find_operation(&self.operation).ok_or_else(|| format!("no operation {:?}", self.operation))?;
        // Only what is made already: the display never makes a toolpath, least of all one whose
        // Generate the person has just stopped.
        let gathered = gather(s, &st, si, Some(oi), Toolpaths::Kept, &cancel)?;
        let notes = gathered.notes.clone();
        let (runs, bodies) = (gathered.runs(), gathered.bodies());
        let setup = &mfg.setups[si];
        let mut cell = None;
        // A stock too fine to draw is worked out again on a grid twice as coarse, twice at most.
        for _ in 0..3 {
            let options = ProcessOptions { cell, ..ProcessOptions::default() };
            let done = process::run(&runs, &bodies, &options, &cancel).map_err(|e| e.to_string())?;
            if !done.complete || cancel() {
                return Err(STOPPED.into());
            }
            let mut these = notes.clone();
            these.extend(run_notes(mfg, &done));
            // The picked operation itself may have been left out (no toolpath yet): the stock is
            // then the one after the last operation before it that cut, or the uncut stock.
            let stock = done.after(&setup.id, &self.operation).or_else(|| done.after_setup(&setup.id)).ok_or_else(|| {
                let why = done.not_run.iter().find(|n| n.setup == setup.id).map_or("", |n| n.why.as_str());
                if why.is_empty() {
                    "this setup's in-process stock could not be worked out".to_string()
                } else {
                    format!("this setup's in-process stock could not be worked out: {why}")
                }
            })?;
            let used = stock.dexels.cell();
            // Drawn with the dovetail's undercut; the stock the run worked with is untouched.
            match drawn(gathered.tenon(), stock).solid_mesh(MAX_SHOWN_TRIANGLES) {
                Ok(mesh) => return Ok(shown(&self.operation, &mesh, used, these)),
                Err(SimError::TooMuchWork(_)) => cell = Some(used * 2.0),
                Err(e) => return Err(e.to_string()),
            }
        }
        Err("the in-process stock has too much detail to draw".into())
    }
}

/// What a run of the stock could not do, in shop words: operations it could not simulate, moves
/// it could not follow (left out, so their cuts are not in the stock), and setups whose stock could
/// not be made. Nothing a run leaves out may pass without a word (George's go-through rule: the
/// stock is still shown, and the programmer is told what it lacks).
pub(crate) fn run_notes(mfg: &Manufacture, done: &process::ProcessStock) -> Vec<String> {
    let op_name = |id: &str| mfg.find_operation(id).map_or(id.to_string(), |(a, b)| mfg.setups[a].operations[b].name.clone());
    let mut out = Vec::new();
    for n in &done.not_run {
        let name = mfg.setup(&n.setup).map_or(n.setup.clone(), |su| su.name.clone());
        out.push(format!("setup '{name}' could not be simulated, so none of its cuts are in the in-process stock ({})", n.why));
    }
    for ss in &done.setups {
        for op in &ss.operations {
            match &op.report {
                // A probe cuts nothing, so the stock lacks nothing of it.
                Err(_) if mfg.find_operation(&op.operation).is_some_and(|(a, b)| is_probing(&mfg.setups[a].operations[b])) => {}
                Err(_) => out.push(format!("'{}' could not be followed to its end, so the in-process stock shows only part of its cut", op_name(&op.operation))),
                Ok(r) => {
                    if let Some(first) = r.left_out.first() {
                        let n = first.move_index + 1;
                        let what = match r.left_out.len() - 1 {
                            0 => format!("move {n} could not be followed and is not cut"),
                            more => format!("move {n} and {more} more could not be followed and are not cut"),
                        };
                        out.push(format!("'{}': {what} ({})", op_name(&op.operation), first.why));
                    }
                }
            }
        }
    }
    out
}

/// The setups a stock comes from with their operations' toolpaths and tools, and the solids of
/// the bodies their stocks name: what cam-sim needs to cut them in order.
pub(crate) struct Gathered<'a> {
    made: Vec<(&'a Setup, Vec<(Arc<Toolpath>, &'a Tool)>)>,
    solids: Vec<ReadStock>,
    /// The operations left out, each named in shop words.
    pub(crate) notes: Vec<String>,
}

/// A dovetail tenon to show on a drawn stock: the box it is on and its sizes, in the frame of
/// the first setup of the chain (the frame the stock keeps through the setups after it).
///
/// DISPLAY ONLY. The simulated stock keeps the wedges beside a tenon as material on purpose
/// (the safe side for every check); this takes them out of the copy that is turned into the
/// picture, and of nothing else.
#[derive(Clone, Copy, Debug)]
pub(crate) struct DrawnTenon {
    min: [f64; 3],
    max: [f64; 3],
    tenon: solidcraft_doc::manufacture::model::Tenon,
}

impl DrawnTenon {
    /// The stock to draw for `stock`: the same, with the tenon's undercut showing.
    pub(crate) fn draw(&self, stock: &InProcessStock) -> InProcessStock {
        InProcessStock { dexels: stock.dexels.drawn_with_tenon(self.min, self.max, &self.tenon), frame: stock.frame }
    }
}

/// The stock to draw for `stock`, with `tenon`'s undercut when there is one.
pub(crate) fn drawn(tenon: Option<DrawnTenon>, stock: &InProcessStock) -> std::borrow::Cow<'_, InProcessStock> {
    match tenon {
        Some(t) => std::borrow::Cow::Owned(t.draw(stock)),
        None => std::borrow::Cow::Borrowed(stock),
    }
}

impl Gathered<'_> {
    /// The dovetail tenon on the blank the chain starts from, to show on the drawn stock.
    pub(crate) fn tenon(&self) -> Option<DrawnTenon> {
        match &self.made.first()?.0.stock {
            Stock::Box { min, max, tenon: Some(tenon) } => Some(DrawnTenon { min: *min, max: *max, tenon: *tenon }),
            _ => None,
        }
    }

    /// The setups in the order they run, the last one the setup asked for.
    pub(crate) fn runs(&self) -> Vec<SetupRun<'_>> {
        self.made
            .iter()
            .map(|(setup, ops)| SetupRun { setup, operations: ops.iter().map(|(t, tool)| OperationRun { toolpath: t, tool }).collect() })
            .collect()
    }

    /// The solids of the stock bodies, by body.
    pub(crate) fn bodies(&self) -> Vec<(&str, &(dyn Obstacle + Sync))> {
        self.solids.iter().map(|r| (r.name.as_str(), &*r.solid as &(dyn Obstacle + Sync))).collect()
    }
}

/// Where [`gather`] gets an operation's toolpath.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Toolpaths<'a> {
    /// The session's, made now when it has no current one, until this is set.
    Made(&'a AtomicBool),
    /// The session's current ones only: an operation without one is named in the notes.
    Kept,
}

/// Gathers setup `si` and the setups its stock comes from: every live operation of the earlier
/// ones, and of `si` up to and including operation `upto` (all of them when `None`), with the
/// toolpaths `toolpaths` says. An operation with no tool or no toolpath is left out and named in
/// the notes. `cancel` is asked before each operation.
///
/// # Errors
/// Stopped ([`STOPPED`]), a stock chain that is broken, or a stock body that is gone.
pub(crate) fn gather<'a>(
    s: &'a Session,
    st: &solidcraft_doc::ModelState,
    si: usize,
    upto: Option<usize>,
    toolpaths: Toolpaths<'_>,
    cancel: &dyn Fn() -> bool,
) -> Result<Gathered<'a>, String> {
    let mfg = &s.doc.manufacture;
    let chain = chain(&mfg.setups, si)?;
    let mut notes = Vec::new();
    let mut made: Vec<(&Setup, Vec<(Arc<Toolpath>, &Tool)>)> = Vec::new();
    for &k in &chain {
        let Some(su) = mfg.setups.get(k) else { continue };
        let mut runs = Vec::new();
        for o in cut_before(su, upto.filter(|_| k == si)) {
            if cancel() {
                return Err(STOPPED.into());
            }
            let Some(tool) = mfg.tool(&o.tool) else {
                notes.push(format!("'{}' has no tool in the job's tool list, so the in-process stock is shown without its cut", o.name));
                continue;
            };
            // An operation nothing could be made for has an empty toolpath saying why
            // (`FindingKind::NotMade`): it cuts nothing, so it is named like one with none.
            let found = match toolpaths {
                Toolpaths::Made(stop) => toolpath_until(s, st, &o.id, stop).ok().map(|(t, _, _)| t),
                Toolpaths::Kept => current_toolpath_in(s, st, &o.id),
            };
            // Stopped while it was being made: that is no toolpath it cannot have.
            if found.is_none() && cancel() {
                return Err(STOPPED.into());
            }
            let made = found.filter(|t| {
                !t.findings.iter().any(|f| matches!(f.kind, solidcraft_doc::manufacture::model::FindingKind::NotMade { .. }))
            });
            match made {
                Some(t) => runs.push((t, tool)),
                // Why it has none is on the operation's own row; here it is said in shop words.
                None => notes.push(format!("'{}' has no toolpath yet, so the in-process stock is shown without its cut", o.name)),
            }
        }
        made.push((su, runs));
    }
    let mut solids = Vec::new();
    for &k in &chain {
        if let Some(su) = mfg.setups.get(k) {
            solids.extend(stock_solid(st, &su.stock)?);
        }
    }
    notes.extend(read_notes(&solids));
    Ok(Gathered { made, solids, notes })
}

/// The setups the stock of setup `si` comes from, earliest first.
fn chain(setups: &[Setup], si: usize) -> Result<Vec<usize>, String> {
    let mut out = vec![si];
    let mut at = si;
    while let Stock::FromSetup { setup, .. } = &setups[at].stock {
        at =
            setups.iter().position(|s| s.id == *setup).ok_or_else(|| format!("the stock comes from setup {setup:?}, which is not in the program"))?;
        if out.contains(&at) {
            return Err("the setups' stocks come round in a loop".into());
        }
        out.push(at);
    }
    out.reverse();
    Ok(out)
}

fn sub(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn normal(m: &ClosedMesh, t: &[u32; 3]) -> Option<[f64; 3]> {
    let p = |k: u32| m.positions.get(k as usize).copied();
    let (a, b, c) = (p(t[0])?, p(t[1])?, p(t[2])?);
    let (u, v) = (sub(b, a), sub(c, a));
    let n = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]];
    let l = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
    (l > 0.0).then(|| [n[0] / l, n[1] / l, n[2] / l])
}

/// The mesh to draw, with a line wherever the faces on either side of an edge turn by more than
/// [`CREASE`] (or an edge that is not between exactly two faces).
pub(crate) fn shown(operation: &str, m: &ClosedMesh, cell: f64, notes: Vec<String>) -> ShownStock {
    // Every triangle side with its triangle's normal, gathered by its lower corner (counted
    // first, then placed: no sort of the whole list, nor a map of lists, on a mesh this size),
    // then each corner's few sides put together by their other corner.
    let corners = m.triangles.iter().flatten().map(|&k| k as usize + 1).max().unwrap_or(0);
    let mut start = vec![0usize; corners + 1];
    for t in &m.triangles {
        for k in 0..3 {
            let a = t[k].min(t[(k + 1) % 3]) as usize;
            if let Some(c) = start.get_mut(a + 1) {
                *c += 1;
            }
        }
    }
    for k in 1..start.len() {
        start[k] += start[k - 1];
    }
    let mut sides: Vec<(u32, Option<[f64; 3]>)> = vec![(0, None); start.last().copied().unwrap_or(0)];
    let mut next = start.clone();
    for t in &m.triangles {
        let n = normal(m, t);
        for k in 0..3 {
            let (a, b) = (t[k], t[(k + 1) % 3]);
            if let Some(at) = next.get_mut(a.min(b) as usize)
                && let Some(side) = sides.get_mut(*at)
            {
                *side = (a.max(b), n);
                *at += 1;
            }
        }
    }
    let cos = CREASE.cos();
    let at = |k: u32| m.positions.get(k as usize).copied().unwrap_or_default();
    let mut edges: Vec<[[f64; 3]; 2]> = Vec::new();
    for (a, w) in start.windows(2).enumerate() {
        let Some(group) = sides.get_mut(w[0]..w[1]) else { continue };
        group.sort_unstable_by_key(|(b, _)| *b);
        for g in group.chunk_by(|x, y| x.0 == y.0) {
            let crease = match g {
                [(_, Some(p)), (_, Some(q))] => p[0] * q[0] + p[1] * q[1] + p[2] * q[2] < cos,
                [(_, None), _] | [_, (_, None)] => false,
                _ => true,
            };
            if crease && let Some((b, _)) = g.first() {
                edges.push([at(a as u32), at(*b)]);
            }
        }
    }
    // The same lines in the same order every time, so a redraw never flickers.
    edges.sort_by(|x, y| x.partial_cmp(y).unwrap_or(std::cmp::Ordering::Equal));
    ShownStock {
        operation: operation.to_string(),
        positions: m.positions.clone().into(),
        triangles: m.triangles.clone().into(),
        edges: edges.into(),
        cell,
        notes,
    }
}

#[cfg(test)]
#[path = "manufacture_stock_view_tests.rs"]
pub(crate) mod tests;
