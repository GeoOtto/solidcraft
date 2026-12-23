//! Heights given as references (`Passes.height_refs`, #195): each of an operation's top, bottom,
//! clearance and retract measured from a level of the design (the part's top or bottom, the
//! stock's, a picked face, or the operation's own top) plus an offset, along the tool axis in the
//! operation's own work plane. Resolved again before every generate (so the part check, which
//! reads the generated toolpaths, sees them too): a changed model or stock moves them. A height
//! that can't be resolved, or heights out of order, keep the last absolute values (never zero)
//! and say so as a finding. `cam.operation.resolve_heights` writes the resolved values into the
//! saved operation, only where they changed.

use serde_json::{Value, json};
use solidcraft_doc::ModelState;
use solidcraft_doc::manufacture::model::{
    HeightFrom, HeightLevels, HeightRefs, MultiAxisStrategy, Operation, OperationKind, Passes, ResolvedHeights, Setup, Stock, Strategy,
};

use super::CommandSpec;
use super::manufacture_toolpath::{Frame, measure_one, parse_geometry_ref};
use crate::params::bad;
use crate::schema::manufacture_toolpath::{HeightsResolved, ResolveHeightsParams, UnresolvedHeightItem};
use crate::schema::{TypedContract, output_schema_for};
use crate::{Result, Session};

static RESOLVE: TypedContract<ResolveHeightsParams> = TypedContract::new();

pub static COMMANDS: &[CommandSpec] =
    &[CommandSpec::new("cam.operation.resolve_heights", "Update Heights", crate::checked!("cam.operation.resolve_heights", resolve_command))
        .icon("measure")
        .contract(&RESOLVE)
        .output(output_schema_for::<HeightsResolved>)
        .params("setup?: id; operation?: id (every operation by default) → changed: [id], unresolved: [{operation, height, why}]")];

/// The passes of an operation whose strategy has them.
pub(crate) fn passes_of(kind: &OperationKind) -> Option<&Passes> {
    match kind {
        OperationKind::ThreeAxis(st) | OperationKind::Positional { strategy: st, .. } => match st {
            Strategy::Face { passes, .. }
            | Strategy::Contour2d { passes, .. }
            | Strategy::Pocket2d { passes, .. }
            | Strategy::Adaptive2d { passes, .. }
            | Strategy::Slot { passes, .. }
            | Strategy::Bore { passes, .. }
            | Strategy::Trace { passes, .. }
            | Strategy::Adaptive3d { passes, .. }
            | Strategy::Parallel3d { passes, .. }
            | Strategy::Flow3d { passes, .. }
            | Strategy::Blend3d { passes, .. }
            | Strategy::Scallop3d { passes, .. }
            | Strategy::Pencil3d { passes, .. }
            | Strategy::Contour3d { passes, .. }
            | Strategy::SteepShallow3d { passes, .. }
            | Strategy::Scribe { passes, .. }
            | Strategy::DovetailFlanks { passes, .. } => Some(passes),
            Strategy::Chamfer2d { .. }
            | Strategy::Drill { .. }
            | Strategy::ThreadMill { .. }
            | Strategy::Engrave(_)
            | Strategy::Probe(_)
            | Strategy::ManualNc(_)
            // An imported toolpath's heights are in its stored moves.
            | Strategy::Locked(_) => None,
        },
        OperationKind::MultiAxis(MultiAxisStrategy::Swarf { passes, .. }) => Some(passes),
        OperationKind::MultiAxis(MultiAxisStrategy::MultiAxisContour { .. } | MultiAxisStrategy::Flow { .. } | MultiAxisStrategy::Locked(_)) => None,
    }
}

pub(super) fn passes_mut(kind: &mut OperationKind) -> Option<&mut Passes> {
    match kind {
        OperationKind::ThreeAxis(st) | OperationKind::Positional { strategy: st, .. } => match st {
            Strategy::Face { passes, .. }
            | Strategy::Contour2d { passes, .. }
            | Strategy::Pocket2d { passes, .. }
            | Strategy::Adaptive2d { passes, .. }
            | Strategy::Slot { passes, .. }
            | Strategy::Bore { passes, .. }
            | Strategy::Trace { passes, .. }
            | Strategy::Adaptive3d { passes, .. }
            | Strategy::Parallel3d { passes, .. }
            | Strategy::Flow3d { passes, .. }
            | Strategy::Blend3d { passes, .. }
            | Strategy::Scallop3d { passes, .. }
            | Strategy::Pencil3d { passes, .. }
            | Strategy::Contour3d { passes, .. }
            | Strategy::SteepShallow3d { passes, .. }
            | Strategy::Scribe { passes, .. }
            | Strategy::DovetailFlanks { passes, .. } => Some(passes),
            Strategy::Chamfer2d { .. }
            | Strategy::Drill { .. }
            | Strategy::ThreadMill { .. }
            | Strategy::Engrave(_)
            | Strategy::Probe(_)
            | Strategy::ManualNc(_)
            // An imported toolpath's heights are in its stored moves.
            | Strategy::Locked(_) => None,
        },
        OperationKind::MultiAxis(MultiAxisStrategy::Swarf { passes, .. }) => Some(passes),
        OperationKind::MultiAxis(MultiAxisStrategy::MultiAxisContour { .. } | MultiAxisStrategy::Flow { .. } | MultiAxisStrategy::Locked(_)) => None,
    }
}

/// A height that could not be resolved: which one (`top`, `bottom`, `clearance`, `retract`) and
/// why, in the machinist's words.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Unresolved {
    pub(crate) height: &'static str,
    pub(crate) why: String,
}

/// What `op`'s height references give now: `None` when it has none (its typed heights stand).
pub(crate) fn resolve(st: &ModelState, setup: &Setup, op: &Operation) -> Option<std::result::Result<ResolvedHeights, Unresolved>> {
    let refs = passes_of(&op.kind)?.height_refs.as_deref()?;
    Some(resolve_refs(st, setup, op, refs))
}

/// `op` with its heights resolved, and the height that could not be (the typed heights kept).
pub(crate) fn resolved_operation(st: &ModelState, setup: &Setup, op: &Operation) -> (Option<Operation>, Option<Unresolved>) {
    match resolve(st, setup, op) {
        None => (None, None),
        Some(Err(u)) => (None, Some(u)),
        Some(Ok(h)) => {
            let mut moved = op.clone();
            if let Some(p) = passes_mut(&mut moved.kind) {
                set_heights(p, h);
            }
            (Some(moved), None)
        }
    }
}

fn set_heights(p: &mut Passes, h: ResolvedHeights) {
    p.top = h.top;
    p.bottom = h.bottom;
    p.clearance_height = h.clearance;
    p.retract_height = h.retract;
}

fn resolve_refs(st: &ModelState, setup: &Setup, op: &Operation, refs: &HeightRefs) -> std::result::Result<ResolvedHeights, Unresolved> {
    let frame = Frame::of_operation(&setup.wcs, op).map_err(|why| Unresolved { height: "top", why })?;
    let froms = [&refs.top.from, &refs.bottom.from, &refs.clearance.from, &refs.retract.from];
    let needs = |f: fn(&HeightFrom) -> bool| froms.iter().any(|from| f(from));
    let model = if needs(|f| matches!(f, HeightFrom::ModelTop | HeightFrom::ModelBottom)) { span_of(st, &setup.part_bodies, &frame) } else { None };
    let stock = if needs(|f| matches!(f, HeightFrom::StockTop | HeightFrom::StockBottom)) { stock_span(st, setup, op, &frame) } else { None };
    let face = |reference: &str| measure_one(st, setup, &frame, reference).ok().map(|m| m.z_max);
    let levels = HeightLevels {
        model_top: model.map(|(_, hi)| hi),
        model_bottom: model.map(|(lo, _)| lo),
        stock_top: stock.map(|(_, hi)| hi),
        stock_bottom: stock.map(|(lo, _)| lo),
        face: &face,
    };
    let got = refs.resolve(&levels).map_err(|u| Unresolved { height: u.height, why: why_unresolved(&u.from, setup) })?;
    // The order rules typed heights meet (doc's `check_passes`).
    if got.bottom > got.top {
        return Err(Unresolved { height: "bottom", why: "it would be above the top".into() });
    }
    if got.clearance < got.retract {
        return Err(Unresolved { height: "clearance", why: "it would be below the retract height".into() });
    }
    Ok(got)
}

/// `setup` with an earlier setup's in-process stock given as the box around it
/// ([`super::manufacture::stock_as_box`]: top never below the stock, bottom never below the
/// part), so stock top and bottom can be measured: George's go-through rule. Other stocks are
/// measured as they are (a body exactly).
pub(crate) fn measurable<'a>(s: &Session, setup: &'a Setup) -> std::borrow::Cow<'a, Setup> {
    match (&setup.stock, super::manufacture::stock_as_box(s, setup)) {
        // The part's box standing in is no measure of the stock: its heights stay unresolved.
        (Stock::FromSetup { .. }, Some(b)) if !b.part_box => std::borrow::Cow::Owned(Setup { stock: b.stock, ..setup.clone() }),
        _ => std::borrow::Cow::Borrowed(setup),
    }
}

fn why_unresolved(from: &HeightFrom, setup: &Setup) -> String {
    match from {
        HeightFrom::Absolute => "its offset is not a number".into(),
        HeightFrom::Top => "the top it is measured from could not be found".into(),
        HeightFrom::ModelTop | HeightFrom::ModelBottom => "the setup has no part body that can be measured".into(),
        HeightFrom::StockTop | HeightFrom::StockBottom => match setup.stock {
            Stock::FromSetup { .. } => "the stock comes from an earlier setup that can't be measured".into(),
            _ => "the stock can't be measured".into(),
        },
        HeightFrom::Face { face } => format!("the face `{face}` is not on the part any more"),
    }
}

/// The lowest and highest points of the named bodies along `frame`'s Z, measured exactly: each
/// body moved into the frame, then its exact box. `None` with no body, or one not found.
fn span_of(st: &ModelState, names: &[String], frame: &Frame) -> Option<(f64, f64)> {
    let t = frame.point_in([0.0; 3]);
    let m = [
        [frame.x[0], frame.y[0], frame.z[0], 0.0],
        [frame.x[1], frame.y[1], frame.z[1], 0.0],
        [frame.x[2], frame.y[2], frame.z[2], 0.0],
        [t[0], t[1], t[2], 1.0],
    ];
    let mut span: Option<(f64, f64)> = None;
    for name in names {
        let b = st.body(name)?;
        let bx = solidcraft_kernel::transform_matrix(&b.body, m).ok()?.exact_bounds().ok()?;
        span = Some(span.map_or((bx.min.z, bx.max.z), |(lo, hi)| (lo.min(bx.min.z), hi.max(bx.max.z))));
    }
    span
}

/// How far over a level a height may be and still be that level (mm): the forms write lengths to
/// four places in inches.
const ON_LEVEL: f64 = 3e-3;

/// Takes the operations of `now` along with the top of its stock, from where it was in `was`: a
/// top that lay on the stock's top stays on it, and a clearance or retract nobody typed goes up as
/// far as the stock does (never down). A typed height stays. Gives the ids of the operations that
/// started over the stock, or ran their rapids over it, and no longer do.
pub(super) fn follow_stock_top(st: &ModelState, was: &Setup, now: &mut Setup) -> Vec<String> {
    let mut under = Vec::new();
    let mut operations = std::mem::take(&mut now.operations);
    for op in &mut operations {
        let Ok(frame) = Frame::of_operation(&was.wcs, op) else { continue };
        let (Some((_, old)), Some((_, new))) = (stock_span(st, was, op, &frame), stock_span(st, now, op, &frame)) else { continue };
        let up = new - old;
        if up.abs() <= 1e-6 {
            continue;
        }
        let Some(p) = passes_mut(&mut op.kind) else { continue };
        let before = [p.top, p.clearance_height, p.retract_height];
        let on_top = (p.top - old).abs() <= ON_LEVEL;
        match p.height_refs.as_deref_mut() {
            Some(refs) => {
                if refs.top.from == HeightFrom::Absolute && on_top {
                    refs.top.offset += up;
                }
                for r in [&mut refs.clearance, &mut refs.retract] {
                    if r.from == HeightFrom::Absolute && r.follows {
                        r.offset += up.max(0.0);
                    }
                }
            }
            None if on_top => p.top += up,
            None => {}
        }
        // The saved heights are what the references give, as Update Heights leaves them.
        if let Some(Ok(h)) = resolve(st, now, op)
            && let Some(p) = passes_mut(&mut op.kind)
        {
            set_heights(p, h);
        }
        let after = passes_of(&op.kind).map(|p| [p.top, p.clearance_height, p.retract_height]);
        if after.is_some_and(|after| before.iter().zip(after).any(|(b, a)| *b >= old - ON_LEVEL && a < new - ON_LEVEL)) {
            under.push(op.id.clone());
        }
    }
    now.operations = operations;
    under
}

/// The stock's lowest and highest points along the operation's tool axis.
fn stock_span(st: &ModelState, setup: &Setup, op: &Operation, frame: &Frame) -> Option<(f64, f64)> {
    match &setup.stock {
        stock @ Stock::Body { .. } => span_of(st, &stock.bodies(), frame),
        Stock::FromSetup { .. } => None,
        stock => {
            let plane = match &op.kind {
                OperationKind::Positional { origin, x_axis, z_axis, .. } => Some((*origin, *x_axis, *z_axis)),
                _ => None,
            };
            let (lo, hi) = solidcraft_cam_toolpath::face::stock_extent(stock, plane.as_ref()).ok()?;
            Some((lo[2], hi[2]))
        }
    }
}

/// The bodies a height reference reads (besides the setup's part bodies and stock body): the
/// bodies of its picked faces, so a change to them makes the toolpath out of date.
pub(crate) fn bodies_read(op: &Operation) -> Vec<String> {
    let Some(refs) = passes_of(&op.kind).and_then(|p| p.height_refs.as_deref()) else { return Vec::new() };
    [&refs.top, &refs.bottom, &refs.clearance, &refs.retract]
        .iter()
        .filter_map(|r| match &r.from {
            HeightFrom::Face { face } => parse_geometry_ref(face).0.map(str::to_string),
            _ => None,
        })
        .collect()
}

/// `cam.operation.resolve_heights`: the saved absolute heights of every operation with height
/// references (of one setup or operation, when given) set to what the references give now, only
/// where they changed, so nothing changes (and no undo step is made) when the design has not.
fn resolve_command(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.operation.resolve_heights";
    let r: ResolveHeightsParams = crate::schema::read(CMD, p)?;
    if let Some(setup) = &r.setup
        && s.doc.manufacture.setup(setup).is_none()
    {
        return Err(bad(CMD, format!("no setup {setup:?}")));
    }
    if let Some(op) = &r.operation
        && s.doc.manufacture.find_operation(op).is_none()
    {
        return Err(bad(CMD, format!("no operation {op:?}")));
    }
    let st = s.world_state()?;
    let mut changes: Vec<(usize, usize, ResolvedHeights)> = Vec::new();
    let mut unresolved = Vec::new();
    for (si, su) in s.doc.manufacture.setups.iter().enumerate() {
        if r.setup.as_ref().is_some_and(|id| *id != su.id) {
            continue;
        }
        for (oi, op) in su.operations.iter().enumerate() {
            if r.operation.as_ref().is_some_and(|id| *id != op.id) {
                continue;
            }
            match resolve(&st, &measurable(s, su), op) {
                None => {}
                Some(Err(u)) => unresolved.push(UnresolvedHeightItem { operation: op.id.clone(), height: u.height.to_string(), why: u.why }),
                Some(Ok(h)) => {
                    let differs = passes_of(&op.kind)
                        .is_some_and(|p| (p.top, p.bottom, p.clearance_height, p.retract_height) != (h.top, h.bottom, h.clearance, h.retract));
                    if differs {
                        changes.push((si, oi, h));
                    }
                }
            }
        }
    }
    let changed: Vec<String> = changes.iter().map(|(si, oi, _)| s.doc.manufacture.setups[*si].operations[*oi].id.clone()).collect();
    if !changes.is_empty() {
        let mfg = std::sync::Arc::make_mut(&mut s.doc_mut().manufacture);
        for (si, oi, h) in changes {
            if let Some(p) = mfg.setups.get_mut(si).and_then(|su| su.operations.get_mut(oi)).and_then(|op| passes_mut(&mut op.kind)) {
                set_heights(p, h);
            }
        }
    }
    Ok(json!(HeightsResolved { changed, unresolved }))
}

#[cfg(test)]
#[path = "manufacture_heights_tests.rs"]
mod tests;
