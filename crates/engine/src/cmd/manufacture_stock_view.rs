//! The in-process stock after an operation, for the view to draw (George, 2026-12-05: "I'm not
//! seeing in process stock"; again 2026-12-07). The setups the stock comes from are cut in order
//! (cam-sim `process::run`) with the operations' toolpaths, made or taken from the session's,
//! and the material left after the picked operation becomes a closed mesh in design
//! coordinates, with the creases where its faces meet drawn as lines.
//!
//! Display only: it is the closest picture of the stock (cam-sim's `Centre` model), never used to
//! decide anything. It is slow on a real part, so the window runs [`StockViewJob::run`] on a
//! thread of its own, from a copy of the session that shares its toolpaths.

use cad_geom::det::DetMath;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use solidcraft_cam_part::PartSolid;
use solidcraft_cam_sim::process::{self, OperationRun, ProcessOptions, SetupRun};
use solidcraft_cam_sim::{ClosedMesh, Obstacle, SimError};
use solidcraft_doc::manufacture::Manufacture;
use solidcraft_doc::manufacture::model::{OperationKind, Setup, Stock, Strategy, Tool, Toolpath};
use solidcraft_kernel::Body;

use super::manufacture_toolpath::toolpath_of;
use crate::Session;

/// The most triangles drawn for a stock; a finer stock is worked out again on a coarser grid.
pub const MAX_SHOWN_TRIANGLES: usize = 300_000;
/// The most triangles kept across every stock already worked out ([`KeptStocks`]), about
/// 70 MB: a dozen or so stocks of a real part.
const KEPT_TRIANGLES: usize = 3_000_000;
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
        self.run_kept(stop, &KeptStocks::default()).map(|s| (*s).clone())
    }

    /// [`Self::run`], answering at once with a stock in `kept` that was cut from the same
    /// setups, toolpaths, tools and stock bodies, and keeping what it works out there. So picking
    /// another operation, or editing a later one, never cuts the stock again (George,
    /// 2026-12-09: "why does the in process stock need to regenerate everytime i select the
    /// toolpath").
    ///
    /// # Errors
    /// As [`Self::run`].
    pub fn run_kept(self, stop: &AtomicBool, kept: &KeptStocks) -> Result<Arc<ShownStock>, String> {
        let cancel = || stop.load(Ordering::Relaxed);
        let s = &self.session;
        let st = s.world_state().map_err(|e| e.to_string())?;
        let mfg = &s.doc.manufacture;
        let (si, oi) = mfg.find_operation(&self.operation).ok_or_else(|| format!("no operation {:?}", self.operation))?;
        let gathered = gather(s, &st, si, Some(oi), &cancel)?;
        let inputs = gathered.inputs(&self.operation, &mfg.setups[si].id, oi);
        if let Some(found) = kept.find(&inputs) {
            return Ok(found);
        }
        let shown = self.cut(&gathered, si, &cancel)?;
        let shown = Arc::new(shown);
        kept.keep(inputs, shown.clone());
        Ok(shown)
    }

    fn cut(&self, gathered: &Gathered<'_>, si: usize, cancel: &dyn Fn() -> bool) -> Result<ShownStock, String> {
        let mfg = &self.session.doc.manufacture;
        let notes = gathered.notes.clone();
        let solids = gathered.solids()?;
        let (runs, bodies) = (gathered.runs(), Gathered::bodies(&solids));
        let setup = &mfg.setups[si];
        let mut cell = None;
        // A stock too fine to draw is worked out again on a grid twice as coarse, twice at most.
        for _ in 0..3 {
            let options = ProcessOptions { cell, ..ProcessOptions::default() };
            let done = process::run(&runs, &bodies, &options, cancel).map_err(|e| e.to_string())?;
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
            match stock.solid_mesh(MAX_SHOWN_TRIANGLES) {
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
                Err(_) => out.push(format!(
                    "'{}' could not be followed to its end, so the in-process stock shows only part of its cut",
                    op_name(&op.operation)
                )),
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
    /// The stock bodies' shapes, by body.
    shapes: Vec<(String, Body)>,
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

    /// The solids of the stock bodies, by body, for [`Self::bodies`].
    ///
    /// # Errors
    /// A stock body the simulation cannot read.
    pub(crate) fn solids(&self) -> Result<Vec<(String, PartSolid)>, String> {
        self.shapes.iter().map(|(n, b)| Ok((n.clone(), PartSolid::new(vec![b.clone()]).map_err(|e| e.to_string())?))).collect()
    }

    /// The stock bodies as the simulation reads them.
    pub(crate) fn bodies(solids: &[(String, PartSolid)]) -> Vec<(&str, &dyn Obstacle)> {
        solids.iter().map(|(n, p)| (n.as_str(), p as &dyn Obstacle)).collect()
    }

    /// What the stock after `operation` (number `oi` of setup `setup`) is cut from.
    fn inputs(&self, operation: &str, setup: &str, oi: usize) -> StockInputs {
        let setups = self
            .made
            .iter()
            .map(|(su, ops)| {
                let mut su = (*su).clone();
                // The operations after the picked one cut nothing in this stock.
                if su.id == setup {
                    su.operations.truncate(oi + 1);
                }
                (su, ops.iter().map(|(t, tool)| (t.clone(), (*tool).clone())).collect())
            })
            .collect();
        StockInputs { operation: operation.to_string(), setups, shapes: self.shapes.clone(), notes: self.notes.clone() }
    }
}

/// What one stock was cut from: the setups (with the operations up to the picked one) and their
/// toolpaths and tools, the stock bodies' shapes, and what was said about it.
struct StockInputs {
    operation: String,
    setups: Vec<(Setup, Vec<(Arc<Toolpath>, Tool)>)>,
    shapes: Vec<(String, Body)>,
    notes: Vec<String>,
}

impl StockInputs {
    /// Whether a stock cut from `self` is the stock cut from `other`.
    fn same(&self, other: &StockInputs) -> bool {
        let same_ops = |a: &[(Arc<Toolpath>, Tool)], b: &[(Arc<Toolpath>, Tool)]| {
            a.len() == b.len() && a.iter().zip(b).all(|((ta, ka), (tb, kb))| (Arc::ptr_eq(ta, tb) || ta == tb) && ka == kb)
        };
        self.operation == other.operation
            && self.notes == other.notes
            && self.setups.len() == other.setups.len()
            && self.setups.iter().zip(&other.setups).all(|((sa, oa), (sb, ob))| sa == sb && same_ops(oa, ob))
            && self.shapes.len() == other.shapes.len()
            && self.shapes.iter().zip(&other.shapes).all(|((na, a), (nb, b))| na == nb && a.same_shape(b))
    }
}

/// Stocks already worked out, newest first, shared by every run that is given them: a stock is
/// cut again only when its operation, an operation before it, a tool, a setup or a stock body
/// changes. At most [`KEPT_TRIANGLES`] are kept; the oldest go first.
#[derive(Clone, Default)]
pub struct KeptStocks(Arc<Mutex<Vec<(StockInputs, Arc<ShownStock>)>>>);

impl KeptStocks {
    fn find(&self, inputs: &StockInputs) -> Option<Arc<ShownStock>> {
        let mut kept = self.0.lock().ok()?;
        let at = kept.iter().position(|(k, _)| k.same(inputs))?;
        let entry = kept.remove(at);
        let found = entry.1.clone();
        kept.insert(0, entry);
        Some(found)
    }

    fn keep(&self, inputs: StockInputs, shown: Arc<ShownStock>) {
        let Ok(mut kept) = self.0.lock() else { return };
        kept.retain(|(k, _)| !k.same(&inputs));
        kept.insert(0, (inputs, shown));
        let mut total = 0;
        let mut n = 0;
        for (_, s) in kept.iter() {
            total += s.triangles.len();
            // The newest is always kept, however big.
            if n > 0 && total > KEPT_TRIANGLES {
                break;
            }
            n += 1;
        }
        kept.truncate(n);
    }

    /// How many stocks are kept.
    pub fn len(&self) -> usize {
        self.0.lock().map_or(0, |k| k.len())
    }

    /// Whether none is kept.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// Gathers setup `si` and the setups its stock comes from: every live operation of the earlier
/// ones, and of `si` up to and including operation `upto` (all of them when `None`). Toolpaths
/// are the session's, made when it has none yet. An operation with no tool or no toolpath is
/// left out and named in the notes. `cancel` is asked before each operation.
///
/// # Errors
/// Stopped ([`STOPPED`]), a stock chain that is broken, or a stock body that is gone.
pub(crate) fn gather<'a>(
    s: &'a Session,
    st: &solidcraft_doc::ModelState,
    si: usize,
    upto: Option<usize>,
    cancel: &dyn Fn() -> bool,
) -> Result<Gathered<'a>, String> {
    let mfg = &s.doc.manufacture;
    let chain = chain(&mfg.setups, si)?;
    let mut notes = Vec::new();
    let mut made: Vec<(&Setup, Vec<(Arc<Toolpath>, &Tool)>)> = Vec::new();
    for &k in &chain {
        let Some(su) = mfg.setups.get(k) else { continue };
        let ops = match upto {
            Some(oi) if k == si => su.operations.get(..=oi).unwrap_or(&su.operations),
            _ => &su.operations[..],
        };
        let mut runs = Vec::new();
        for o in ops.iter().filter(|o| !o.suppressed) {
            if cancel() {
                return Err(STOPPED.into());
            }
            let Some(tool) = mfg.tool(&o.tool) else {
                notes.push(format!("'{}' has no tool in the job's tool list, so the in-process stock is shown without its cut", o.name));
                continue;
            };
            // An operation nothing could be made for has an empty toolpath saying why
            // (`FindingKind::NotMade`): it cuts nothing, so it is named like one with none.
            let made = toolpath_of(s, st, &o.id).ok().filter(|(t, _, _)| {
                !t.findings.iter().any(|f| matches!(f.kind, solidcraft_doc::manufacture::model::FindingKind::NotMade { .. }))
            });
            match made {
                Some((t, _, _)) => runs.push((t, tool)),
                // A probe never cuts: with no toolpath its stock is the same, and nothing is said.
                None if is_probe(&o.kind) => {}
                // Why it has none is on the operation's own row; here it is said in shop words.
                None => notes.push(format!("'{}' has no toolpath yet, so the in-process stock is shown without its cut", o.name)),
            }
        }
        made.push((su, runs));
    }
    let mut shapes = Vec::new();
    for &k in &chain {
        if let Some(Stock::Body { body }) = mfg.setups.get(k).map(|su| &su.stock) {
            let b = st.body(body).ok_or_else(|| format!("the stock body {body:?} is not in the design"))?;
            shapes.push((body.clone(), b.body.clone()));
        }
    }
    Ok(Gathered { made, shapes, notes })
}

/// Whether an operation is a probing cycle, which touches the part and cuts nothing.
fn is_probe(kind: &OperationKind) -> bool {
    matches!(kind, OperationKind::ThreeAxis(Strategy::Probe(_)) | OperationKind::Positional { strategy: Strategy::Probe(_), .. })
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
