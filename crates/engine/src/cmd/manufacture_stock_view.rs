//! The in-process stock after an operation, for the view to draw (George, 2026-12-05: "I'm not
//! seeing in process stock"; again 2026-12-07). The setups the stock comes from are cut in order
//! (cam-sim `process::run`) with the operations' toolpaths the session has now (none is made for it),
//! and the material left after the picked operation becomes a closed mesh in design
//! coordinates, with the creases where its faces meet drawn as lines.
//!
//! Display only: it is the closest picture of the stock (cam-sim's `Centre` model), never used to
//! decide anything. It is slow on a real part, so the window runs [`StockViewJob::run`] on a
//! thread of its own, from a copy of the session that shares its toolpaths.

use cad_geom::det::DetMath;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use solidcraft_cam_sim::process::{self, OperationRun, ProcessOptions, SetupRun};
use solidcraft_cam_sim::{ClosedMesh, Obstacle, SimError};
use solidcraft_doc::manufacture::Manufacture;
use solidcraft_doc::manufacture::model::{Operation, Setup, Stock, Tool, Toolpath};
use solidcraft_kernel::Body;

use super::manufacture_stock_check::{ReadStock, read_notes, stock_solid};
use super::manufacture_toolpath::{Frame, current_made, current_toolpath_in, is_probing, toolpath_of};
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
        return Err("the toolpath is suppressed: it cuts nothing".into());
    }
    Ok(StockViewJob { session: s.scratch(), operation: operation.to_string() })
}

/// What the stock after an operation is made from ([`stock_toolpaths`]).
#[derive(Clone, Debug, Default)]
pub struct StockToolpaths {
    /// Another number whenever the stock it starts from, or one of the toolpaths it is cut with,
    /// is made, changed or goes out of date.
    pub key: u64,
    /// Whether an operation that cuts has no current toolpath, so its cut would be missing.
    pub missing: bool,
    /// The key as it stands at the start and after each toolpath in turn, up to the first
    /// operation that has none.
    steps: Vec<u64>,
    /// The bodies the setups' stocks are, with the shapes they have.
    bodies: Vec<Body>,
}

impl StockToolpaths {
    /// Whether a stock made from `earlier` still stands: it starts from the same stock and every
    /// toolpath cut from it is still current and in its place. It may lack the cuts that come
    /// after those; it never shows one that is out of date.
    #[must_use]
    pub fn still_holds(&self, earlier: &StockToolpaths) -> bool {
        self.steps.contains(&earlier.key) && self.same_bodies(earlier)
    }

    fn same_bodies(&self, other: &StockToolpaths) -> bool {
        self.bodies.len() == other.bodies.len() && self.bodies.iter().zip(&other.bodies).all(|(a, b)| a.same_shape(b))
    }
}

impl PartialEq for StockToolpaths {
    fn eq(&self, other: &StockToolpaths) -> bool {
        self.missing == other.missing && self.steps == other.steps && self.same_bodies(other)
    }
}

/// What the stock after `operation` is made from now: the stock its setup starts from, and the
/// toolpaths the session has of every live operation up to it and of the setups its stock comes
/// from. None is made. Each call checks the operations' keys, so ask it when the design's revision
/// or [`toolpaths_made`](super::manufacture_toolpath::toolpaths_made) changes, not every frame.
pub fn stock_toolpaths(s: &Session, operation: &str) -> StockToolpaths {
    let mfg = &s.doc.manufacture;
    let st = s.world_state().ok();
    let mut h = std::collections::hash_map::DefaultHasher::new();
    let mut out = StockToolpaths::default();
    s.uid.hash(&mut h);
    if let Some((si, oi)) = mfg.find_operation(operation)
        && let Ok(chain) = chain(&mfg.setups, si)
    {
        let live = |k: usize| mfg.setups.get(k).into_iter().flat_map(move |su| cut_before(su, (k == si).then_some(oi)));
        // Every setup's own stock first: a change to one is a change to all that is cut from it.
        for su in chain.iter().filter_map(|k| mfg.setups.get(*k)) {
            (&su.id, serde_json::to_string(&(&su.stock, &su.wcs)).ok()).hash(&mut h);
            let bodies = su.stock.bodies();
            out.bodies.extend(bodies.iter().filter_map(|b| st.as_deref()?.body(b)).map(|m| m.body.clone()));
        }
        out.steps.push(h.finish());
        for o in chain.iter().flat_map(|k| live(*k)).filter(|o| !cuts_nothing(o)) {
            let made = current_made(s, st.as_deref(), &o.id);
            if made.is_none() {
                out.missing = true;
                break;
            }
            (&o.id, made).hash(&mut h);
            out.steps.push(h.finish());
        }
    }
    out.key = out.steps.last().copied().unwrap_or_default();
    out
}

/// Where the stock after operation `oi` of setup `si` stops being known: the first live operation
/// that cuts and has no current toolpath, or that operation itself.
fn known_up_to(s: &Session, st: &solidcraft_doc::ModelState, si: usize, oi: usize) -> Result<(usize, usize), String> {
    let setups = &s.doc.manufacture.setups;
    for k in chain(setups, si)? {
        let Some(su) = setups.get(k) else { continue };
        let last = if k == si { oi + 1 } else { su.operations.len() };
        let first = su.operations.iter().take(last).position(|o| !o.suppressed && !cuts_nothing(o) && current_made(s, Some(st), &o.id).is_none());
        if let Some(i) = first {
            return Ok((k, i));
        }
    }
    Ok((si, oi))
}

/// Whether `op` takes nothing from the stock whatever its toolpath: a probe, or a Manual NC entry.
/// One not made yet, or out of date, leaves the stock as right as it was (Verify Vera, 2026-12-23).
fn cuts_nothing(op: &Operation) -> bool {
    is_probing(op) || solidcraft_doc::manufacture::is_manual_nc(op)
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
        // Generate the person has just stopped. It ends at the first operation without a current
        // one: what comes after would be cut from a stock that is no longer there (George,
        // 2026-12-23: "it should not show the old in process stock").
        let (at, upto) = known_up_to(s, &st, si, oi)?;
        let gathered = gather(s, &st, at, Some(upto), Toolpaths::Kept, &cancel)?;
        let mut notes = gathered.notes.clone();
        if (at, upto) != (si, oi) {
            notes.push("The toolpaths after it are not cut from the in-process stock until it has one".into());
        }
        let (runs, bodies) = (gathered.runs(), gathered.bodies());
        let setup = mfg.setups.get(at).ok_or("the setup is not in the program")?;
        let last = setup.operations.get(upto).map_or("", |o| o.id.as_str());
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
            let stock = done.after(&setup.id, last).or_else(|| done.after_setup(&setup.id)).ok_or_else(|| {
                let why = done.not_run.iter().find(|n| n.setup == setup.id).map_or("", |n| n.why.as_str());
                if why.is_empty() {
                    "this setup's stock could not be worked out".to_string()
                } else {
                    format!("this setup's stock could not be worked out: {why}")
                }
            })?;
            let used = stock.dexels.cell();
            match stock.solid_mesh(MAX_SHOWN_TRIANGLES) {
                Ok(mesh) => return Ok(in_every_vise(s, si, shown(&self.operation, &mesh, used, these))),
                Err(SimError::TooMuchWork(_)) => cell = Some(used * 2.0),
                Err(e) => return Err(e.to_string()),
            }
        }
        Err("the stock has too much detail to draw".into())
    }
}

/// Two shown stocks as one.
pub(crate) fn joined(mut all: ShownStock, more: &ShownStock) -> ShownStock {
    let base = u32::try_from(all.positions.len()).unwrap_or(u32::MAX);
    let positions: Vec<[f64; 3]> = all.positions.iter().chain(more.positions.iter()).copied().collect();
    let triangles: Vec<[u32; 3]> = all.triangles.iter().copied().chain(more.triangles.iter().map(|t| t.map(|k| k.saturating_add(base)))).collect();
    let edges: Vec<[[f64; 3]; 2]> = all.edges.iter().chain(more.edges.iter()).copied().collect();
    all.positions = positions.into();
    all.triangles = triangles.into();
    all.edges = edges.into();
    all
}

/// A shown stock moved rigidly from frame `from` to frame `to` (design coordinates): what is at
/// a point of `from` is put at the same point of `to`.
pub(crate) fn moved_stock(one: &ShownStock, from: &Frame, to: &Frame) -> ShownStock {
    let moved = |p: [f64; 3]| to.point_out(from.point_in(p));
    let positions: Vec<[f64; 3]> = one.positions.iter().map(|p| moved(*p)).collect();
    let edges: Vec<[[f64; 3]; 2]> = one.edges.iter().map(|e| e.map(moved)).collect();
    ShownStock { positions: positions.into(), edges: edges.into(), ..one.clone() }
}

/// The stock in every vise setup `si` cuts a copy in (several parts per run, plan #608): the
/// holding vise's stock, and each copy at the same point of its own program, moved into its
/// vise. A vise left out of the runs is not drawn; one that cannot be placed is said.
fn in_every_vise(s: &Session, si: usize, one: ShownStock) -> ShownStock {
    let mfg = &s.doc.manufacture;
    let Some(setup) = mfg.setups.get(si) else { return one };
    let setup = solidcraft_doc::manufacture::setup_for_readers(&mfg.setups, setup);
    if setup.runs().len() < 2 {
        return one;
    }
    let Ok(wcs) = Frame::of_wcs(&setup.wcs) else { return one };
    let runs = super::manufacture_part_check::Runs::of(s, &setup, &mut Vec::new());
    let mut out = one.clone();
    out.notes.extend(runs.unplaced().iter().map(|n| format!("the copy in {n} is not shown: its vise could not be placed")));
    for (_, _, m) in runs.placed().skip(1) {
        let to = Frame { origin: wcs.point_out(m.origin), x: wcs.dir_out(m.x), y: wcs.dir_out(m.y), z: wcs.dir_out(m.z) };
        out = joined(out, &moved_stock(&one, &wcs, &to));
    }
    out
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
        out.push(format!("setup '{name}' could not be simulated, so none of its cuts are in the stock ({})", n.why));
    }
    for ss in &done.setups {
        for op in &ss.operations {
            match &op.report {
                // A probe cuts nothing, so the stock lacks nothing of it.
                Err(_) if mfg.find_operation(&op.operation).is_some_and(|(a, b)| is_probing(&mfg.setups[a].operations[b])) => {}
                Err(_) => out.push(format!("'{}' could not be followed to its end, so the stock shows only part of its cut", op_name(&op.operation))),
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

impl Gathered<'_> {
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
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Toolpaths {
    /// The session's, made now when it has no current one.
    Made,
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
    toolpaths: Toolpaths,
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
            // The display has no use for one that cuts nothing, made or not.
            if matches!(toolpaths, Toolpaths::Kept) && cuts_nothing(o) {
                continue;
            }
            let Some(tool) = mfg.tool(&o.tool) else {
                notes.push(format!("'{}' has no tool in the job's tool list, so the stock is shown without its cut", o.name));
                continue;
            };
            // An operation nothing could be made for has an empty toolpath saying why
            // (`FindingKind::NotMade`): it cuts nothing, so it is named like one with none.
            let found = match toolpaths {
                Toolpaths::Made => toolpath_of(s, st, &o.id).ok().map(|(t, _, _)| t),
                Toolpaths::Kept => current_toolpath_in(s, st, &o.id),
            };
            let made =
                found.filter(|t| !t.findings.iter().any(|f| matches!(f.kind, solidcraft_doc::manufacture::model::FindingKind::NotMade { .. })));
            match made {
                Some(t) => runs.push((t, tool)),
                // Why it has none is on the operation's own row; here it is said in shop words.
                None => notes.push(format!("'{}' has no toolpath yet, so the stock is shown without its cut", o.name)),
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
    let mut by_edge: HashMap<(u32, u32), Vec<Option<[f64; 3]>>> = HashMap::new();
    for t in &m.triangles {
        let n = normal(m, t);
        for k in 0..3 {
            let (a, b) = (t[k], t[(k + 1) % 3]);
            by_edge.entry((a.min(b), a.max(b))).or_default().push(n);
        }
    }
    let cos = CREASE.det_cos();
    let at = |k: u32| m.positions.get(k as usize).copied().unwrap_or_default();
    let mut edges: Vec<[[f64; 3]; 2]> = by_edge
        .into_iter()
        .filter(|(_, ns)| match ns.as_slice() {
            [Some(a), Some(b)] => a[0] * b[0] + a[1] * b[1] + a[2] * b[2] < cos,
            [None, _] | [_, None] => false,
            _ => true,
        })
        .map(|((a, b), _)| [at(a), at(b)])
        .collect();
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
