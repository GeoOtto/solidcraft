//! `cam.operation.compare_import`: how a rebuilt operation's cut differs from its original's (plan
//! `cam-plan/Plan - Rebuilt SurfCAM operations (2026-12-09).md`, step B3, Verify Vera's
//! conditions 1 and 2 on #338).
//!
//! Both toolpaths run through the same stock, a dexel grid over the area either can reach, and
//! the material left is compared column by column, both ways. A column one cut lower than the
//! other counts by the smaller of how much lower it is and how far across the other cut reaches
//! the same depth, so a wall a hair to one side reads as that hair, not as the wall's height. The
//! grid is stated with the result: no coarser than [`ImportedFrom::COMPARE_TOLERANCE`], in strips
//! where one grid can't hold the area, and said when even that many can't. The result is kept on the operation with the key
//! of what was compared; a change to either toolpath, the tool, the stock or the operations
//! before it makes it "not yet compared" again.
//!
//! Differences in air are not counted (Verify Vera's ruling on #570): where both cuts lie above
//! the Conservative in-process stock that the operations before it leave, grown by the tolerance,
//! or beside it, the two toolpaths only lead in, link or run out differently there. The tools'
//! radii are in what each cut sweeps already, so the stock isn't grown by them too: a facing that
//! runs a little further past the stock than its original read as too deep (Verify Vera,
//! 2026-12-24). Those are said in a plain note, never counted as a match by themselves; anything
//! that reaches the stock is counted as before. When that stock can't be made, every difference
//! counts and the note says why. Rapids and links are still checked against the part and the
//! fixtures by the part check: the compare only judges whether the cut matches.

use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, Weak};

use cad_geom::det::DetMath;
use serde_json::Value;
use solidcraft_cam_sim::Obstacle;
use solidcraft_cam_sim::process::{InProcessStock, OperationRun, ProcessOptions, SetupRun, StockModel, toolpath_frame, wcs_frame};
use solidcraft_cam_sim::stock::{CANCEL_SPANS, DexelStock, MAX_COLUMNS};
use solidcraft_cam_sim::{Cutter, SimOptions, motion::Span, spans_through};
use solidcraft_doc::manufacture::Manufacture;
use solidcraft_doc::manufacture::model::{
    Finding, FindingKind, ImportCompare, ImportInAir, ImportedFrom, MoveKind, Operation, OperationKind, Setup, Stock, Tool, Toolpath,
};
use solidcraft_doc::manufacture_locked as locked;
use solidcraft_doc::{Document, ModelState};
use solidcraft_geom::Vec3Geom;
use solidcraft_math::{Rigid3, Vec3};

use super::CommandSpec;
use crate::params::bad;
use crate::schema::manufacture_import_compare::*;
use crate::schema::{TypedContract, output_schema_for};
use crate::{EngineError, Result, Session};

const COMPARE: TypedContract<CompareImportParams> = TypedContract::new();

pub static COMMANDS: &[CommandSpec] =
    &[CommandSpec::new("cam.operation.compare_import", "Compare With Original", crate::checked!("cam.operation.compare_import", compare_import))
        .icon("cam_locked")
        .contract(&COMPARE)
        .output(output_schema_for::<ImportCompared>)
        .params("operation: id of an operation rebuilt from an imported job → deeper, leaves, cell (mm), within_tolerance")];

#[cfg(test)]
thread_local! {
    /// Compares worked out on this thread, not taken from a copy.
    pub(super) static COMPARED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// How far across a column's match is looked for, mm, whatever the grid: a fixed distance, so a
/// coarse grid's search can't make a real gouge read small (Verify Vera, #350, who asked for about
/// 0.5 mm; 1.5 mm so that a wall 1 mm over still reads as 1 mm, her own test, not as its height).
/// Past it a difference counts by height, "up to"; within it, by how far across, "at least".
const REACH_MM: f64 = 1.5;
/// Past this many differing columns, a difference counts by height alone (the search across
/// would take too long); the result then reads larger, never smaller.
const MAX_SEARCHED: usize = 200_000;
/// The most strips an area too large for one grid at the tolerance is compared in, one after the
/// other: about a 13 in square. Past that the grid gets coarser than the tolerance, and it is said.
const MOST_STRIPS: usize = 12;
/// How much of a grid's [`MAX_COLUMNS`] one strip fills before its overlap with the next.
const STRIP_FILL: f64 = 0.85;
/// About how many columns are cut between asking to stop: well under a second's work.
const COLUMNS_PER_ASK: f64 = 2e7;

/// One that waited off for a compare is on now, by a compare that matched or by hand: its original
/// goes off, so only one of the two cuts, and it waits no longer.
pub(super) fn takes_over(setup: &mut Setup, at: usize) {
    let Some(op) = setup.operations.get_mut(at).filter(|o| !o.suppressed) else { return };
    let Some(i) = op.imported.as_mut().filter(|i| i.waits) else { return };
    i.waits = false;
    let (original, own) = (i.original.clone(), op.id.clone());
    for o in setup.operations.iter_mut().filter(|o| Some(&o.id) == original.as_ref() && o.id != own) {
        o.suppressed = true;
    }
}

/// The original operation `op` keeps beside it, when it is still in the setup as an imported
/// toolpath.
fn original_of<'a>(setup: &'a Setup, op: &Operation) -> Option<&'a Operation> {
    let id = op.imported.as_ref()?.original.as_deref()?;
    setup.operations.iter().find(|o| o.id == id && o.id != op.id && locked::locked_of(&o.kind).is_some())
}

/// The tool of `op`'s original imported toolpath, when both are still there.
pub(super) fn original_tool<'a>(program: &'a Manufacture, setup: &Setup, op: &Operation) -> Option<&'a Tool> {
    program.tool(&original_of(setup, op)?.tool)
}

/// Which rules a compare is made by, part of its [`key`]: raised when they change, so a result kept
/// in a design from before reads "not yet compared". 2: the stock is no longer grown by the tool's
/// radius (Verify Vera, 2026-12-24).
const RULES: u32 = 2;

/// The key of what a compare of `op` reads now: its toolpath's moves, the original's moves hash,
/// both tools, the stock, and the setup's zero and operations before it (they decide what is
/// air), under [`RULES`]. `None` when there is no original to compare with.
pub(super) fn key(setup: &Setup, op: &Operation, tool: &Tool, original_tool: &Tool, toolpath: &Toolpath) -> Option<String> {
    let original = locked::locked_of(&original_of(setup, op)?.kind)?;
    let own = op.imported.as_ref().and_then(|i| i.original.as_deref());
    let before: Vec<&Operation> = setup.operations.iter().take_while(|o| o.id != op.id).filter(|o| Some(o.id.as_str()) != own).collect();
    let bytes = serde_json::to_vec(&(RULES, &toolpath.moves, &original.moves_hash, tool, original_tool, &setup.stock, &before, &setup.wcs)).ok()?;
    Some(locked::sha256_hex(&bytes))
}

/// The findings a kept compare gives: red where the cut differs past the tolerance, deeper or
/// wider first, or where the grid was too coarse to say; otherwise a note that it matches.
pub(super) fn findings(c: &ImportCompare) -> Vec<Finding> {
    let tol = ImportedFrom::COMPARE_TOLERANCE;
    let mut out = Vec::new();
    if c.deeper > tol {
        out.push(Finding { at: c.deeper_at.unwrap_or([0.0; 3]), kind: FindingKind::ImportCutsDeeper { by: c.deeper, cell: c.cell, at_least: c.deeper_at_least } });
    }
    if c.leaves > tol {
        out.push(Finding { at: c.leaves_at.unwrap_or([0.0; 3]), kind: FindingKind::ImportLeavesMore { by: c.leaves, cell: c.cell, at_least: c.leaves_at_least } });
    }
    if out.is_empty() {
        let kind = if c.cell > tol {
            FindingKind::ImportCompareCoarse { cell: c.cell }
        } else {
            FindingKind::note("Matches its original imported toolpath within {}, compared on a {} grid", &[tol, c.cell])
        };
        out.push(Finding { at: [0.0; 3], kind });
    }
    if let Some(air) = &c.in_air {
        let text = "Leads and links differ in air, above the stock the toolpaths before it leave: by up to {} within {} by {}, not counted";
        out.push(Finding { at: air.at, kind: FindingKind::note(text, &[air.most, air.hi[0] - air.lo[0], air.hi[1] - air.lo[1]]) });
    }
    if let Some(why) = &c.air_not_known {
        out.push(Finding { at: [0.0; 3], kind: FindingKind::note(format!("Differences in air were counted too: {why}"), &[]) });
    }
    out
}

/// The most nodes an [`AirMap`] keeps.
const MAX_AIR_NODES: usize = 250_000;
/// The most points an [`AirMap`] reads the stock at; past this the stock is not known.
const MAX_AIR_SAMPLES: usize = 16_000_000;

/// The highest material within a distance of a point, `None` for none: `(x, y, distance)`.
type Near<'a> = Box<dyn Fn(f64, f64, f64) -> std::result::Result<Option<f64>, String> + 'a>;

/// Where there is stock before an operation, read on a grid of nodes over the compare's area:
/// each node holds the highest material within `grow` of it (and of anything its node stands
/// for), so a column is air when it is above that by the tolerance. Grown on squares, which hold
/// the circles: too much stock is the safe side (a difference counts).
///
/// That rounding reaches up to two and a half nodes past the stock's real edge, where a facing that
/// runs out a little further than its original read as cutting into it (proshop-project #40). So
/// where the nodes say stock, the stock itself is asked, when it is here to ask
/// ([`AirMap::asking`]): the nodes only answer what is surely air.
pub(super) struct AirMap<'a> {
    lo: [f64; 2],
    step: f64,
    nx: usize,
    ny: usize,
    top: Vec<Option<f64>>,
    near: Option<Near<'a>>,
}

impl<'a> AirMap<'a> {
    /// Reads `top` (the highest material over a point, `None` for none) at points `step` apart
    /// over `lo..hi`, and keeps it on nodes as far apart (further when that would be past
    /// [`MAX_AIR_NODES`]: each node then keeps the highest of every point in its square, so a
    /// wall thinner than the nodes' spacing is never lost between them), each grown by `grow`
    /// across. `step` must be no coarser than what `top` reads (a dexel stock's cell, whose
    /// [`top_at`](solidcraft_cam_sim::process::StockView::top_at) holds each column's whole
    /// square), so that no column falls between two points.
    ///
    /// # Errors
    /// What `top` says, or an area that can't be sampled.
    pub(super) fn sample(
        lo: [f64; 2],
        hi: [f64; 2],
        step: f64,
        grow: f64,
        top: impl Fn(f64, f64) -> std::result::Result<Option<f64>, String>,
    ) -> std::result::Result<Self, String> {
        let (w, h) = (hi[0] - lo[0], hi[1] - lo[1]);
        if !(w.is_finite() && h.is_finite() && w >= 0.0 && h >= 0.0 && step > 0.0 && step.is_finite() && grow >= 0.0 && grow.is_finite()) {
            return Err("the area to compare can't be sampled".into());
        }
        let (fx, fy) = ((w / step).ceil() as usize + 1, (h / step).ceil() as usize + 1);
        if fx.saturating_mul(fy) > MAX_AIR_SAMPLES {
            return Err("the area to compare is too large to read the stock over".into());
        }
        let fine = step;
        let step = step.max((w * h / MAX_AIR_NODES as f64).sqrt());
        let nx = (w / step).ceil() as usize + 1;
        let ny = (h / step).ceil() as usize + 1;
        let max_of = |a: Option<f64>, b: Option<f64>| match (a, b) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (a, None) => a,
            (None, b) => b,
        };
        // Every point folded into its nearest node by the highest top.
        let mut raw: Vec<Option<f64>> = vec![None; nx * ny];
        for fj in 0..fy {
            let y = lo[1] + fj as f64 * fine;
            let j = (((y - lo[1]) / step).round() as usize).min(ny - 1);
            for fi in 0..fx {
                let x = lo[0] + fi as f64 * fine;
                let i = (((x - lo[0]) / step).round() as usize).min(nx - 1);
                raw[j * nx + i] = max_of(raw[j * nx + i], top(x, y)?);
            }
        }
        // A column is read at its nearest node, and a node holds what is up to half a step from
        // it each way: grow by a whole step more.
        let k = ((grow + step) / step).ceil() as usize;
        let mut rows = vec![None; nx * ny];
        for j in 0..ny {
            for i in 0..nx {
                rows[j * nx + i] = (i.saturating_sub(k)..=(i + k).min(nx - 1)).fold(None, |m, ii| max_of(m, raw[j * nx + ii]));
            }
        }
        let mut grown = vec![None; nx * ny];
        for j in 0..ny {
            for i in 0..nx {
                grown[j * nx + i] = (j.saturating_sub(k)..=(j + k).min(ny - 1)).fold(None, |m, jj| max_of(m, rows[jj * nx + i]));
            }
        }
        Ok(Self { lo, step, nx, ny, top: grown, near: None })
    }

    /// This map, asking `near` where its nodes say there is stock. It must count all the material a
    /// column of the stock stands for (as
    /// [`top_near`](solidcraft_cam_sim::process::StockView::top_near) does), so that a thin wall is
    /// never read as air.
    pub(super) fn asking(self, near: impl Fn(f64, f64, f64) -> std::result::Result<Option<f64>, String> + 'a) -> Self {
        Self { near: Some(Box::new(near)), ..self }
    }

    /// How a cut down to `z` at `(x, y)` meets the stock: `None` in air (above the grown stock by
    /// the tolerance), else how far below the grown stock's top it reaches (at least 0), or
    /// infinity off the map (stock not known there: the whole difference counts). With `ask`, the
    /// stock itself is asked for what is within that distance where the nodes say stock.
    fn depth_in_stock(&self, x: f64, y: f64, z: f64, ask: Option<f64>) -> Option<f64> {
        let i = ((x - self.lo[0]) / self.step).round();
        let j = ((y - self.lo[1]) / self.step).round();
        if !(i >= 0.0 && j >= 0.0 && (i as usize) < self.nx && (j as usize) < self.ny) {
            return Some(f64::INFINITY);
        }
        let mut t = self.top[j as usize * self.nx + i as usize]?;
        if z >= t + ImportedFrom::COMPARE_TOLERANCE {
            return None;
        }
        // A stock that can't be read here stays as the nodes have it: too much, never too little.
        if let (Some(near), Some(within)) = (&self.near, ask)
            && let Ok(top) = near(x, y, within)
        {
            t = top?;
        }
        (z < t + ImportedFrom::COMPARE_TOLERANCE).then_some((t - z).max(0.0))
    }
}

/// The lowest and highest heights `t` cuts at (feed moves and the bottoms of its cycles), and its
/// XY reach (moves other than rapids).
fn cut_extent(t: &Toolpath) -> Option<([f64; 2], [f64; 2], f64, f64)> {
    let (mut lo, mut hi) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
    let (mut z_lo, mut z_hi) = (f64::INFINITY, f64::NEG_INFINITY);
    for m in &t.moves {
        let bottom = match &m.kind {
            MoveKind::Rapid => continue,
            MoveKind::Cycle { depth, .. } => m.to[2] - depth,
            _ => m.to[2],
        };
        for k in 0..2 {
            lo[k] = lo[k].min(m.to[k]);
            hi[k] = hi[k].max(m.to[k]);
        }
        z_lo = z_lo.min(bottom);
        z_hi = z_hi.max(m.to[2]);
    }
    (z_lo.is_finite() && z_hi.is_finite()).then_some((lo, hi, z_lo, z_hi))
}

/// The toolpaths the stock before `op` comes from, each setup's (id and its operations' ids and
/// toolpaths) in the order they run: every operation of the setups its stock comes from, then
/// those before it in its own setup. Suppressed operations cut nothing. `Err` says why.
type Chain = Vec<(String, Vec<(String, Arc<Toolpath>)>)>;

fn chain_toolpaths(s: &Session, st: &ModelState, setup: &Setup, op: &Operation, stop: Option<&AtomicBool>) -> std::result::Result<Chain, String> {
    chain_with(s, setup, op, |o| made_until(s, st, o, stop))
}

/// Operation `op`'s toolpath, made now or as kept, ending when `stop` is set.
fn made_until(s: &Session, st: &ModelState, op: &str, stop: Option<&AtomicBool>) -> std::result::Result<Arc<Toolpath>, String> {
    let made = match stop {
        Some(stop) => super::manufacture_toolpath::toolpath_until(s, st, op, stop),
        None => super::manufacture_toolpath::toolpath_of(s, st, op),
    };
    made.map(|(t, _, _)| t)
}

/// [`chain_toolpaths`], each operation's toolpath as `made` answers it.
fn chain_with(
    s: &Session,
    setup: &Setup,
    op: &Operation,
    made: impl Fn(&str) -> std::result::Result<Arc<Toolpath>, String>,
) -> std::result::Result<Chain, String> {
    let m = &s.doc.manufacture;
    let si = m.setups.iter().position(|x| x.id == setup.id).ok_or("its setup is not in the program")?;
    // Its own original stands for the same cut, not for one before it, wherever it is in the list.
    let original = op.imported.as_ref().and_then(|i| i.original.as_deref());
    let mut chain = Vec::new();
    for k in super::manufacture_stock_check::stock_chain(m, si)? {
        let su = m.setups.get(k).ok_or("its setup is not in the program")?;
        let own = k == si;
        let mut paths = Vec::new();
        for o in su.operations.iter().take_while(|o| !own || o.id != op.id).filter(|o| !o.suppressed && Some(o.id.as_str()) != original) {
            let t = made(&o.id).map_err(|e| format!("{}: {e}", o.name))?;
            paths.push((o.id.clone(), t));
        }
        chain.push((su.id.clone(), paths));
    }
    Ok(chain)
}

/// Kept digests of toolpaths' moves, by the toolpath kept (so a pointer is never reused).
static MOVES_DIGESTS: Mutex<Vec<(Arc<Toolpath>, String)>> = Mutex::new(Vec::new());
const MOVES_DIGESTS_KEPT: usize = 256;

fn moves_digest(t: &Arc<Toolpath>) -> String {
    let mut kept = MOVES_DIGESTS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some((_, d)) = kept.iter().find(|(k, _)| Arc::ptr_eq(k, t)) {
        return d.clone();
    }
    let d = locked::sha256_hex(&serde_json::to_vec(&(&t.tool, &t.work_plane, &t.moves)).unwrap_or_default());
    if kept.len() >= MOVES_DIGESTS_KEPT {
        kept.remove(0);
    }
    kept.push((t.clone(), d.clone()));
    d
}

/// The key of the stock before an operation, as `chain` makes it: each setup's id, stock and zero,
/// and each operation's id, tool and moves (Verify Vera on #574: a toolpath made again after a
/// model or tool change leaves its operation the same).
fn stock_key(m: &Manufacture, chain: &Chain) -> String {
    let mut parts: Vec<String> = Vec::new();
    for (id, paths) in chain {
        let su = m.setup(id);
        parts.push(serde_json::to_string(&(id, su.map(|x| &x.stock), su.map(|x| &x.wcs))).unwrap_or_default());
        for (op, t) in paths {
            parts.push(serde_json::to_string(&(op, m.tool(&t.tool))).unwrap_or_default());
            parts.push(moves_digest(t));
        }
    }
    locked::sha256_hex(parts.join("\n").as_bytes())
}

/// `toolpath` (of operation `op_id`) as handed out, with its kept compare's findings taken back
/// and "not yet compared" in their place when the stock it read air from has changed since: a
/// toolpath before it made again, or a setup its stock comes from changed. Asked every time a
/// toolpath is handed out, since none of that is in this operation's own toolpath key.
pub(super) fn with_stock_check(s: &Session, st: &ModelState, op_id: &str, toolpath: Arc<Toolpath>) -> Arc<Toolpath> {
    stock_checked(s, op_id, toolpath, |setup, op| chain_toolpaths(s, st, setup, op, None))
}

/// [`with_stock_check`] for a command that only reads: no toolpath is made, so when one before it
/// is not current the compare reads "not yet compared" (Verify Vera on cam-preview-import-1224).
pub(super) fn with_stock_check_as_kept(s: &Session, st: &ModelState, op_id: &str, toolpath: Arc<Toolpath>) -> Arc<Toolpath> {
    stock_checked(s, op_id, toolpath, |setup, op| kept_chain(s, st, setup, op))
}

/// [`chain_toolpaths`] from the toolpaths kept, making none.
fn kept_chain(s: &Session, st: &ModelState, setup: &Setup, op: &Operation) -> std::result::Result<Chain, String> {
    chain_with(s, setup, op, |o| {
        super::manufacture_toolpath::current_toolpath_in(s, st, o).ok_or_else(|| "it has no current toolpath".to_string())
    })
}

fn stock_checked(
    s: &Session,
    op_id: &str,
    toolpath: Arc<Toolpath>,
    chain: impl Fn(&Setup, &Operation) -> std::result::Result<Chain, String>,
) -> Arc<Toolpath> {
    let Some(shown) = old_compare(s, op_id, |shown| shown.iter().all(|f| toolpath.findings.contains(f)), chain) else { return toolpath };
    let mut t = (*toolpath).clone();
    for f in &shown {
        if let Some(k) = t.findings.iter().position(|x| x == f) {
            t.findings.remove(k);
        }
    }
    let at = t.moves.first().map_or([0.0; 3], |m| m.to);
    t.findings.push(Finding { at, kind: FindingKind::ImportNotCompared });
    Arc::new(t)
}

/// The findings of `op_id`'s kept compare when the stock it read air from has changed since, as
/// `chain` gives it; `None` while it still holds, or when its findings are not `there` to take back.
fn old_compare(
    s: &Session,
    op_id: &str,
    there: impl Fn(&[Finding]) -> bool,
    chain: impl Fn(&Setup, &Operation) -> std::result::Result<Chain, String>,
) -> Option<Vec<Finding>> {
    let m = &s.doc.manufacture;
    let (si, oi) = m.find_operation(op_id)?;
    let setup = m.setups.get(si)?;
    let op = setup.operations.get(oi)?;
    let c = op.imported.as_ref()?.compared.as_ref()?;
    let kept = c.stock_key.as_ref()?;
    let shown = findings(c);
    if !there(&shown) {
        return None;
    }
    let now = chain(setup, op).map(|chain| stock_key(m, &chain));
    (now.as_ref() != Ok(kept)).then_some(shown)
}

/// The operations whose kept compare is out of date, each with the findings to take back, for one
/// design's revision and count of toolpaths made.
type OldCompares = Arc<Vec<(String, Vec<Finding>)>>;
static OLD_COMPARES: Mutex<Option<((u64, u64, u64), OldCompares)>> = Mutex::new(None);

/// [`with_stock_check_as_kept`] for the findings the panel lists: `ops`, those shown. The panel
/// asks every frame, so the answer is worked out only when the design changes or a toolpath is
/// made. Not to be called while the kept toolpaths are held.
pub(super) fn old_compares(s: &Session, st: &ModelState, ops: &[&str]) -> OldCompares {
    let compared = |id: &str| {
        s.doc.manufacture.find_operation(id).and_then(|(si, oi)| s.doc.manufacture.setups.get(si)?.operations.get(oi)).is_some_and(|o| {
            o.imported.as_ref().and_then(|i| i.compared.as_ref()).is_some_and(|c| c.stock_key.is_some())
        })
    };
    // Hardly any design has one: nothing more is asked then.
    if !ops.iter().any(|o| compared(o)) {
        return OldCompares::default();
    }
    let key = (s.uid, s.doc_revision(), super::manufacture_toolpath::toolpaths_made());
    let lock = || OLD_COMPARES.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some((k, old)) = &*lock()
        && *k == key
    {
        return old.clone();
    }
    let all = s.doc.manufacture.setups.iter().flat_map(|su| &su.operations).filter(|o| !o.suppressed && compared(&o.id));
    let old: OldCompares =
        Arc::new(all.filter_map(|o| old_compare(s, &o.id, |_| true, |setup, op| kept_chain(s, st, setup, op)).map(|f| (o.id.clone(), f))).collect());
    *lock() = Some((key, old.clone()));
    old
}

/// The XY area a compare of the two toolpaths covers: both cuts' reach, and the larger tool's
/// radius and a millimetre round it. `None` when either cuts nothing.
pub(super) fn area(tool: &Tool, original_tool: &Tool, rebuilt: &Toolpath, original: &Toolpath) -> Option<([f64; 2], [f64; 2])> {
    let (alo, ahi, _, _) = cut_extent(rebuilt)?;
    let (blo, bhi, _, _) = cut_extent(original)?;
    let reach = tool.diameter.max(original_tool.diameter) / 2.0 + 1.0;
    Some(([alo[0].min(blo[0]) - reach, alo[1].min(blo[1]) - reach], [ahi[0].max(bhi[0]) + reach, ahi[1].max(bhi[1]) + reach]))
}

/// Runs `rebuilt` with `tool` and `original` with `original_tool` (each its own, Verify Vera on
/// #350) through the same stock (the setup's `stock` top, or the original's highest cut) and
/// compares what each leaves. In the operation's frame. With `air`, a column where both cuts are
/// in air is kept apart in [`ImportCompare::in_air`] instead of counted. Ends with an error once
/// `stopped` says so.
pub(super) fn compare(
    stock: &Stock,
    tool: &Tool,
    original_tool: &Tool,
    rebuilt: &Toolpath,
    original: &Toolpath,
    air: Option<&AirMap<'_>>,
    stopped: &dyn Fn() -> bool,
) -> std::result::Result<ImportCompare, String> {
    let (_, _, az_lo, _) = cut_extent(rebuilt).ok_or("the rebuilt toolpath cuts nothing")?;
    let (_, _, bz_lo, bz_hi) = cut_extent(original).ok_or("the original toolpath cuts nothing")?;
    let (lo, hi) = area(tool, original_tool, rebuilt, original).ok_or("a toolpath cuts nothing")?;
    let top = match stock {
        Stock::Box { max, .. } => max[2],
        Stock::Cylinder { z_max, .. } | Stock::Tube { z_max, .. } => *z_max,
        _ => bz_hi,
    };
    let bottom = az_lo.min(bz_lo) - 1.0;
    if !(top > bottom) {
        return Err("neither toolpath reaches the stock".into());
    }
    let (rebuilt, original) = (Cut::new(rebuilt, tool, "rebuilt")?, Cut::new(original, original_tool, "original")?);
    let (cell, strips) = grid_for((hi[0] - lo[0]) * (hi[1] - lo[1]));
    // Strips across the longer side.
    let axis = usize::from(hi[1] - lo[1] > hi[0] - lo[0]);
    let mut found = Found::default();
    for k in 0..strips {
        let edge = |k: usize| lo[axis] + (hi[axis] - lo[axis]) * k as f64 / strips as f64;
        let own = (edge(k), if k + 1 == strips { f64::INFINITY } else { edge(k + 1) });
        // Past its own columns as far as a match is looked for across, so a difference beside the
        // next strip reads the same as in one grid.
        let (mut from, mut to) = (lo, hi);
        from[axis] = (own.0 - REACH_MM - cell).max(lo[axis]);
        to[axis] = (own.1 + REACH_MM + cell).min(hi[axis]);
        let fresh = DexelStock::boxed([from[0], from[1], bottom], [to[0], to[1], top], cell).map_err(|e| e.to_string())?;
        let (mut a, mut b) = (fresh.clone(), fresh);
        rebuilt.through(&mut a, axis, (from[axis], to[axis]), stopped)?;
        original.through(&mut b, axis, (from[axis], to[axis]), stopped)?;
        found.add(&a, &b, bottom, (axis, if k == 0 { f64::NEG_INFINITY } else { own.0 }, own.1), air, stopped)?;
    }
    let Found { deeper, leaves, in_air, .. } = found;
    Ok(ImportCompare {
        key: String::new(),
        cell,
        deeper: deeper.0,
        deeper_at: deeper.1,
        deeper_at_least: deeper.2,
        leaves: leaves.0,
        leaves_at: leaves.1,
        leaves_at_least: leaves.2,
        in_air,
        air_not_known: None,
        stock_key: None,
    })
}

/// A toolpath's cutting moves and the tool that makes them. Only what they cut is worked out: a
/// shank or holder in the stock is Simulate's to find, and a compare never reads it.
struct Cut {
    cutter: Cutter,
    spans: Vec<Span>,
}

impl Cut {
    /// A move that can't be followed is an error: with it left out, the cut could read as a match.
    fn new(toolpath: &Toolpath, tool: &Tool, which: &str) -> std::result::Result<Self, String> {
        let options = SimOptions::default();
        let (mut spans, left_out) = spans_through(toolpath, options.start, options.chord_tol).map_err(|e| e.to_string())?;
        if let Some(l) = left_out.first() {
            return Err(format!("move {} of the {which} toolpath can't be followed: {}", l.move_index + 1, l.why));
        }
        spans.retain(|s| !s.rapid);
        Ok(Cut { cutter: Cutter::from_tool(tool).map_err(|e| e.to_string())?, spans })
    }

    /// Cuts `stock`, which runs from `within.0` to `within.1` along `axis` (0 X, 1 Y). Ends with an
    /// error once `stopped` says so.
    fn through(&self, stock: &mut DexelStock, axis: usize, within: (f64, f64), stopped: &dyn Fn() -> bool) -> std::result::Result<(), String> {
        let wide = self.cutter.max_radius(|_| true);
        let near = |s: &Span| {
            let upright = s.fixed_axis() && (s.axis_from - Vec3::Z).length() < 1e-9;
            // Half a square past the edge too: a column stands for its whole square.
            let r = stock.cell() + if upright { wide } else { wide + self.cutter.length() };
            let (a, b) = if axis == 0 { (s.from.x, s.to.x) } else { (s.from.y, s.to.y) };
            a.min(b) - r <= within.1 && a.max(b) + r >= within.0
        };
        let spans: Vec<Span> = self.spans.iter().filter(|s| near(s)).copied().collect();
        let columns = |s: &Span| ((s.to - s.from).length() + 2.0 * wide) * 2.0 * wide / (stock.cell() * stock.cell());
        let mut ends = Vec::new();
        let (mut count, mut work) = (0, 0.0);
        for (k, s) in spans.iter().enumerate() {
            count += 1;
            work += columns(s);
            if count >= CANCEL_SPANS || work >= COLUMNS_PER_ASK {
                ends.push(k + 1);
                (count, work) = (0, 0.0);
            }
        }
        ends.push(spans.len());
        let mut from = 0;
        for end in ends {
            if stopped() {
                return Err(super::manufacture_toolpath::STOPPED.into());
            }
            stock.cut_spans(&self.cutter, spans.get(from..end).unwrap_or(&[]), &|| false);
            from = end;
        }
        Ok(())
    }
}

/// The grid a compare over `area` mm² is made on, and in how many strips: finer than the tolerance
/// in one grid where that holds enough columns, else at the tolerance in up to [`MOST_STRIPS`],
/// else as fine as that many hold.
fn grid_for(area: f64) -> (f64, usize) {
    let tol = ImportedFrom::COMPARE_TOLERANCE;
    let one = (tol / 2.0).max((area / (MAX_COLUMNS as f64 * 0.9)).sqrt());
    if one <= tol {
        return (one, 1);
    }
    let holds = MAX_COLUMNS as f64 * STRIP_FILL;
    let strips = (area / (holds * tol * tol)).ceil();
    if strips <= MOST_STRIPS as f64 { (tol, strips as usize) } else { ((area / (holds * MOST_STRIPS as f64)).sqrt(), MOST_STRIPS) }
}

/// Most found, where, and whether it came from the search across (then it is a least).
type Worst = (f64, Option<[f64; 3]>, bool);

/// What a compare has found so far.
#[derive(Default)]
struct Found {
    deeper: Worst,
    leaves: Worst,
    in_air: Option<ImportInAir>,
    searched: usize,
}

impl Found {
    /// Adds what the rebuilt cut `a` and the original's `b` differ by, over the columns whose
    /// centre along the axis `own.0` is from `own.1` up to `own.2`.
    fn add(
        &mut self,
        a: &DexelStock,
        b: &DexelStock,
        bottom: f64,
        own: (usize, f64, f64),
        air: Option<&AirMap<'_>>,
        stopped: &dyn Fn() -> bool,
    ) -> std::result::Result<(), String> {
        let Self { deeper, leaves, in_air, searched } = self;
        let (nx, ny) = a.dims();
        let cell = a.cell();
        let height = |s: &DexelStock, i: usize, j: usize| s.column(i, j).last().map_or(bottom, |iv| iv.1);
        let reach_cells = (REACH_MM / cell).floor() as i64;
        // A column stands for its whole square, not its middle: the stock is looked for as far as the
        // tolerance from anywhere in it (Verify Vera, #823).
        let within = ImportedFrom::COMPARE_TOLERANCE + cell * std::f64::consts::FRAC_1_SQRT_2;
        for j in 0..ny {
            if stopped() {
                return Err(super::manufacture_toolpath::STOPPED.into());
            }
            for i in 0..nx {
                let (ha, hb) = (height(a, i, j), height(b, i, j));
                if (ha - hb).abs() <= 1e-9 {
                    continue;
                }
                let (x, y) = a.center(i, j);
                let along = [x, y][own.0];
                if along < own.1 || along >= own.2 {
                    continue;
                }
                // How far into the stock before it the lower cut reaches here: the difference counts no
                // more than that (both are read against the whole blank above).
                let mut into = f64::INFINITY;
                if let Some(air) = air {
                    match air.depth_in_stock(x, y, ha.min(hb), ((ha - hb).abs() > ImportedFrom::COMPARE_TOLERANCE).then_some(within)) {
                        Some(d) => into = d,
                        None => {
                            let (by, at) = ((ha - hb).abs(), [x, y, ha.min(hb)]);
                            let e = in_air.get_or_insert(ImportInAir { most: 0.0, at, lo: [x, y], hi: [x, y] });
                            if by > e.most {
                                (e.most, e.at) = (by, at);
                            }
                            e.lo = [e.lo[0].min(x), e.lo[1].min(y)];
                            e.hi = [e.hi[0].max(x), e.hi[1].max(y)];
                            continue;
                        }
                    }
                }
                // `low` cut deeper here than `high`: how far across does `high` reach the same depth?
                let (low, high, down, worst) = if ha < hb { (ha, b, hb - ha, &mut *deeper) } else { (hb, a, ha - hb, &mut *leaves) };
                let down = down.min(into);
                if down <= worst.0 {
                    continue;
                }
                let near = if *searched < MAX_SEARCHED && reach_cells > 0 {
                    *searched += 1;
                    across(high, i, j, low, nx, ny, bottom, reach_cells).filter(|d| *d < down)
                } else {
                    None
                };
                let by = near.unwrap_or(down);
                if by > worst.0 {
                    *worst = (by, Some([x, y, low]), near.is_some());
                }
            }
        }
        Ok(())
    }
}

/// The distance from column `(i, j)` to the nearest column of `s` cut down to `depth` or lower,
/// within `reach` cells and [`REACH_MM`]. Looked for ring by ring outwards, stopping once no
/// farther ring can be nearer.
#[allow(clippy::too_many_arguments)]
fn across(s: &DexelStock, i: usize, j: usize, depth: f64, nx: usize, ny: usize, bottom: f64, reach: i64) -> Option<f64> {
    let cell = s.cell();
    let mut best: Option<f64> = None;
    let look = |di: i64, dj: i64, best: &mut Option<f64>| {
        let (ii, jj) = (i as i64 + di, j as i64 + dj);
        if ii < 0 || jj < 0 || ii >= nx as i64 || jj >= ny as i64 {
            return;
        }
        let h = s.column(ii as usize, jj as usize).last().map_or(bottom, |iv| iv.1);
        let d = ((di * di + dj * dj) as f64).sqrt() * cell;
        if h <= depth + 1e-9 && d <= REACH_MM && best.is_none_or(|b| d < b) {
            *best = Some(d);
        }
    };
    for k in 1..=reach {
        if best.is_some_and(|b| b <= k as f64 * cell) {
            break;
        }
        for t in -k..=k {
            look(t, -k, &mut best);
            look(t, k, &mut best);
            if t != -k && t != k {
                look(-k, t, &mut best);
                look(k, t, &mut best);
            }
        }
    }
    best
}

/// Compares a copy computed ahead for the window ([`crate::Session::ahead`]): a compare takes
/// seconds to minutes, so the window's own run takes the copy's answer instead of cutting it all
/// again and freezing meanwhile.
#[derive(Default)]
struct KeptCompares(Vec<KeptCompare>);

/// One compare: where it started (the model's evaluation held weakly, so its address can't be
/// reused while this is kept), and its reply with the program it left, or why it refused.
struct KeptCompare {
    params: Value,
    doc: Arc<Document>,
    state: Weak<ModelState>,
    answer: std::result::Result<(Value, Arc<Manufacture>), String>,
}

impl KeptCompare {
    /// Whether compare `p` on `s` starts here: the cheap checks first, the design last.
    fn is(&self, s: &Session, p: &Value) -> bool {
        self.params == *p
            && std::ptr::eq(self.state.as_ptr(), Arc::as_ptr(&s.model.state()))
            && (Arc::ptr_eq(&self.doc, &s.doc) || *self.doc == *s.doc)
    }
}

/// `cam.operation.compare_import`. A copy computing ahead keeps its answer, and the window's run
/// that follows takes it when it starts from the same design.
fn compare_import(s: &mut Session, p: &Value) -> Result<Value> {
    let Some(kept) = s.model.kept() else { return compare_now(s, p) };
    if !s.is_copy {
        let here: &Session = s;
        let found = kept.with_attached::<KeptCompares, _>(|k| k.0.iter().find(|c| c.is(here, p)).map(|c| c.answer.clone()));
        return match found.flatten() {
            Some(Ok((reply, program))) => {
                s.doc_mut().manufacture = program;
                Ok(reply)
            }
            Some(Err(why)) => Err(EngineError::Other(why)),
            None => compare_now(s, p),
        };
    }
    let (doc, state) = (s.doc.clone(), Arc::downgrade(&s.model.state()));
    let answer = compare_now(s, p);
    // One stopped has no answer to keep.
    if !s.stop_token().is_stopped() && !solidcraft_doc::progress::cancelled() {
        let answer = answer.as_ref().map(|reply| (reply.clone(), s.doc.manufacture.clone())).map_err(ToString::to_string);
        let _ = kept.with_attached::<KeptCompares, _>(|k| k.0.push(KeptCompare { params: p.clone(), doc, state, answer }));
    }
    answer
}

fn compare_now(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.operation.compare_import";
    #[cfg(test)]
    COMPARED.with(|n| n.set(n.get() + 1));
    let r: CompareImportParams = crate::schema::read(CMD, p)?;
    let (si, oi) = s.doc.manufacture.find_operation(&r.operation).ok_or_else(|| bad(CMD, "that toolpath is no longer in the program"))?;
    let setup = s.doc.manufacture.setups[si].clone();
    let op = setup.operations[oi].clone();
    if op.imported.is_none() {
        return Err(bad(CMD, "this toolpath was not rebuilt from an imported job, so there is nothing to compare it with"));
    }
    let original = original_of(&setup, &op).ok_or_else(|| bad(CMD, "its original imported toolpath is no longer in the setup"))?.clone();
    if !matches!(op.kind, OperationKind::ThreeAxis(_)) || !matches!(original.kind, OperationKind::ThreeAxis(_)) {
        return Err(bad(CMD, "only 3-axis toolpaths can be compared with their original yet"));
    }
    let tool = s.doc.manufacture.tool(&op.tool).cloned().ok_or_else(|| bad(CMD, format!("its tool {:?} is not in the program", op.tool)))?;
    let original_tool = s.doc.manufacture.tool(&original.tool).cloned().ok_or_else(|| bad(CMD, "its original's tool is not in the program"))?;
    let st = s.world_state()?;
    let stop = s.stop_token();
    let stopped = || stop.is_stopped() || solidcraft_doc::progress::cancelled();
    let ended = || EngineError::Other("the compare was stopped".into());
    // The toolpaths that have to be made first hear the same Stop, not only the compare after them.
    let watch = solidcraft_doc::progress::current();
    let flag = watch.as_deref().map(|p| p.cancelled_flag());
    let rebuilt = made_until(s, &st, &op.id, flag).map_err(|e| if stopped() { ended() } else { bad(CMD, e) })?;
    let theirs = locked::toolpath(&s.doc.plugin_data, &setup, &original, &original_tool, None).ok_or_else(|| bad(CMD, "its original is not an imported toolpath"))?;
    if theirs.moves.is_empty() {
        return Err(bad(CMD, "its original imported toolpath's moves are missing or damaged"));
    }
    let chain = chain_toolpaths(s, &st, &setup, &op, flag);
    let mut notes = Vec::new();
    let before = chain.as_ref().map_err(|e| e.clone()).and_then(|chain| stock_before(s, &st, chain, &setup, &rebuilt, &mut notes, &stopped));
    let air = before.as_ref().map_err(|e| e.clone()).and_then(|b| {
        let (lo, hi) = area(&tool, &original_tool, &rebuilt, &theirs).ok_or("a toolpath cuts nothing")?;
        b.air_map(lo, hi, &stopped)
    });
    // A stock left half made is not one that can't be worked out.
    if stopped() {
        return Err(ended());
    }
    let mut result = compare(&super::manufacture::outline_of_stock(s, &setup), &tool, &original_tool, &rebuilt, &theirs, air.as_ref().ok(), &stopped)
        .map_err(|e| if stopped() { ended() } else { bad(CMD, e) })?;
    match (air, &chain) {
        (Ok(_), Ok(chain)) => result.stock_key = Some(stock_key(&s.doc.manufacture, chain)),
        (Err(why), _) => result.air_not_known = Some(format!("the stock before it could not be worked out ({why})")),
        (Ok(_), Err(_)) => {}
    }
    result.key = key(&setup, &op, &tool, &original_tool, &rebuilt).ok_or_else(|| bad(CMD, "its original imported toolpath is no longer in the setup"))?;
    let tol = ImportedFrom::COMPARE_TOLERANCE;
    let out = ImportCompared {
        operation: op.id.clone(),
        deeper: result.deeper,
        leaves: result.leaves,
        cell: result.cell,
        within_tolerance: result.deeper <= tol && result.leaves <= tol && result.cell <= tol,
        notes,
    };
    let mut program = (*s.doc.manufacture).clone();
    let ours = &mut program.setups[si].operations[oi];
    if let Some(i) = ours.imported.as_mut() {
        i.compared = Some(result);
        // It cuts as its original does: it goes on in the original's place.
        if out.within_tolerance && i.waits && op.suppressed && !original.suppressed {
            ours.suppressed = false;
            takes_over(&mut program.setups[si], oi);
        }
    }
    s.doc_mut().manufacture = Arc::new(program);
    serde_json::to_value(out).map_err(|e| bad(CMD, e.to_string()))
}

/// The stock before an operation, and the frame its toolpaths are in.
struct StockBefore {
    stock: InProcessStock,
    frame: Rigid3,
    /// The setup's own blank, and the motion from the toolpaths' frame to its. Cuts only take
    /// material away, so there is none past it, though the stock's columns reach up to half a cell
    /// (a round one's a little more) past its sides.
    blank: (Stock, Rigid3),
}

/// How far across `(x, y)` is outside the blank, in its own frame: 0 inside it, and for a stock
/// whose sides aren't known here (a body, another setup's).
fn outside(blank: &Stock, x: f64, y: f64) -> f64 {
    match blank {
        Stock::Box { min, max, .. } => {
            let past = |v: f64, k: usize| (min[k] - v).max(v - max[k]).max(0.0);
            past(x, 0).det_hypot(past(y, 1))
        }
        Stock::Cylinder { center, radius: r, .. } | Stock::Tube { center, outer_radius: r, .. } => {
            ((x - center[0]).det_hypot(y - center[1]) - r).max(0.0)
        }
        _ => 0.0,
    }
}

impl StockBefore {
    /// Where there is stock over `lo..hi`, grown by the tolerance (what each tool sweeps is in the
    /// compare's columns already).
    fn air_map(&self, lo: [f64; 2], hi: [f64; 2], stopped: &dyn Fn() -> bool) -> std::result::Result<AirMap<'_>, String> {
        let view = self.stock.view(&self.frame);
        let (blank, to_blank) = &self.blank;
        let near = move |x: f64, y: f64, within: f64| {
            // Refused unless the two frames' Z are in line, so the point is over the same place in both.
            let top = view.top_near(x, y, within).map_err(|e| e.to_string())?;
            let p = to_blank.point(Vec3::new(x, y, 0.0));
            Ok(top.filter(|_| outside(blank, p.x, p.y) <= within))
        };
        let map = AirMap::sample(lo, hi, self.stock.dexels.cell(), ImportedFrom::COMPARE_TOLERANCE, |x, y| {
            if stopped() { Err(super::manufacture_toolpath::STOPPED.into()) } else { view.top_at(x, y).map_err(|e| e.to_string()) }
        })?;
        Ok(map.asking(near))
    }
}

/// The Conservative in-process stock that `chain` ([`chain_toolpaths`]) leaves before an operation,
/// read in `rebuilt`'s frame. `Err` says, in shop words, why it could not be made.
fn stock_before(
    s: &Session,
    st: &ModelState,
    chain: &Chain,
    setup: &Setup,
    rebuilt: &Toolpath,
    notes: &mut Vec<String>,
    stopped: &dyn Fn() -> bool,
) -> std::result::Result<StockBefore, String> {
    let m = &s.doc.manufacture;
    // Body stocks are read as the stock check reads them.
    let mut solids = Vec::new();
    for (id, _) in chain {
        let Some(su) = m.setup(id) else { continue };
        solids.extend(super::manufacture_stock_check::stock_solid(st, &su.stock)?);
    }
    notes.extend(super::manufacture_stock_check::read_notes(&solids));
    let bodies: Vec<(&str, &(dyn Obstacle + Sync))> = solids.iter().map(|r| (r.name.as_str(), &*r.solid as &(dyn Obstacle + Sync))).collect();
    let mut runs = Vec::new();
    for (id, paths) in chain {
        let su = m.setup(id).ok_or("a setup its stock comes from is not in the program")?;
        let mut ops = Vec::new();
        for (_, t) in paths {
            let tool = m.tool(&t.tool).ok_or_else(|| format!("tool {:?} is not in the program", t.tool))?;
            ops.push(OperationRun { toolpath: t, tool });
        }
        runs.push(SetupRun { setup: su, operations: ops });
    }
    let options = ProcessOptions { model: StockModel::Conservative, ..ProcessOptions::default() };
    let stock = solidcraft_cam_sim::process::run(&runs, &bodies, &options, stopped).map_err(|e| e.to_string())?;
    if let Some(n) = stock.not_run.first() {
        return Err(n.why.clone());
    }
    let done = stock.setups.iter().find(|x| x.setup == setup.id).ok_or("its setup was not simulated")?;
    if done.operations.iter().any(|o| o.report.is_err()) {
        return Err("a toolpath before it could not be simulated".into());
    }
    let frame = toolpath_frame(&setup.wcs, rebuilt).map_err(|e| e.to_string())?;
    let to_blank = frame.then(&wcs_frame(&setup.wcs).map_err(|e| e.to_string())?.inverse());
    Ok(StockBefore { stock: done.end().clone(), frame, blank: (setup.stock.clone(), to_blank) })
}

#[cfg(test)]
#[path = "manufacture_import_compare_tests.rs"]
mod tests;
