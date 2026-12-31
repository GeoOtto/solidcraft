//! Heights given as references (`Passes.height_refs`, #195): each of an operation's top, bottom,
//! clearance and retract measured from a level of the design (the part's top or bottom, the
//! stock's, a picked face, or the operation's own top) plus an offset, along the tool axis in the
//! operation's own work plane. Resolved again before every generate (so the part check, which
//! reads the generated toolpaths, sees them too): a changed model or stock moves them. A height
//! that can't be resolved keeps its last absolute value (never zero) while the others go on, a clearance
//! or retract going up with the top; heights out of order all keep theirs. Both say so as a finding. `cam.operation.resolve_heights` writes the resolved values into the
//! saved operation, only where they changed.

use std::borrow::Cow;

use serde_json::{Value, json};
use solidcraft_doc::ModelState;
use solidcraft_doc::manufacture::model::{
    DrillTop, HeightFrom, HeightLevels, HeightRef, HeightRefs, MultiAxisStrategy, Operation, OperationKind, Passes, ResolvedHeights, Setup, Stock, StockRule,
    Strategy, UnresolvedHeight,
};

use super::CommandSpec;
use super::manufacture_clear_top::WorkPlane;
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

/// Stands in for the heights a drill has none of (mm): over and under everything.
const FAR: f64 = 1e9;

fn drill_top(kind: &OperationKind) -> Option<&DrillTop> {
    match kind.strategy() {
        Some(Strategy::Drill { top, .. }) => top.as_ref(),
        _ => None,
    }
}

fn drill_top_mut(kind: &mut OperationKind) -> Option<&mut DrillTop> {
    match kind {
        OperationKind::ThreeAxis(Strategy::Drill { top, .. }) | OperationKind::Positional { strategy: Strategy::Drill { top, .. }, .. } => top.as_mut(),
        _ => None,
    }
}

/// What `kind`'s heights are measured from; `None` when each is a plain one. Of a drill only the top.
pub(super) fn refs_of(kind: &OperationKind) -> Option<Cow<'_, HeightRefs>> {
    if let Some(p) = passes_of(kind) {
        return p.height_refs.as_deref().map(Cow::Borrowed);
    }
    let top = drill_top(kind)?.from.as_deref()?.clone();
    let at = |offset: f64| HeightRef { from: HeightFrom::Absolute, offset, follows: false, lost_over_top: None };
    Some(Cow::Owned(HeightRefs { top, bottom: at(-FAR), clearance: at(FAR), retract: at(FAR) }))
}

/// `kind`'s heights as they are saved.
fn saved(kind: &OperationKind) -> Option<ResolvedHeights> {
    match passes_of(kind) {
        Some(p) => Some(ResolvedHeights { top: p.top, bottom: p.bottom, clearance: p.clearance_height, retract: p.retract_height }),
        None => drill_top(kind).map(|t| ResolvedHeights { top: t.z, bottom: -FAR, clearance: FAR, retract: FAR }),
    }
}

/// Writes `h` as `kind`'s heights.
fn put(kind: &mut OperationKind, h: &Heights) {
    if let Some(p) = passes_mut(kind) {
        set_heights(p, h);
    } else if let Some(t) = drill_top_mut(kind) {
        t.z = h.now.top;
    }
}

/// A height that could not be resolved: which one (`top`, `bottom`, `clearance`, `retract`) and
/// why, in the machinist's words.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Unresolved {
    pub(crate) height: &'static str,
    pub(crate) why: String,
    /// It is measured from what holds the part.
    pub(crate) from_fixture: bool,
}

/// What an operation's height references give, and what could not be worked out of them.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Heights {
    pub(crate) now: ResolvedHeights,
    pub(crate) lost: Vec<Unresolved>,
}

/// The level of a [`HeightFrom::FixtureTop`] or [`HeightFrom::FixtureFace`]
/// ([`super::manufacture_height_levels::fixture_level`]), asked only for a height measured from one.
pub(crate) type FixtureLevel<'a> = &'a dyn Fn(&HeightFrom) -> Option<f64>;

/// Where the fixtures' models aren't at hand: a height from them keeps its last number.
pub(crate) const NO_FIXTURES: FixtureLevel<'static> = &|_| None;

/// What `op`'s height references give now: `None` when it has none (its typed heights stand).
pub(crate) fn resolve(st: &ModelState, setup: &Setup, op: &Operation, fixtures: FixtureLevel<'_>) -> Option<Heights> {
    let refs = refs_of(&op.kind)?;
    Some(resolve_refs(st, setup, op, &refs, saved(&op.kind)?, fixtures))
}

/// Whether one of `op`'s heights is measured from the bottom of the stock.
pub(crate) fn from_stock_bottom(op: &Operation) -> bool {
    refs_of(&op.kind).is_some_and(|r| [&r.top, &r.bottom, &r.clearance, &r.retract].iter().any(|h| matches!(h.from, HeightFrom::StockBottom)))
}

/// `op` with its heights resolved, and those that could not be (each at its last number).
pub(crate) fn resolved_operation(st: &ModelState, setup: &Setup, op: &Operation, fixtures: FixtureLevel<'_>) -> (Option<Operation>, Vec<Unresolved>) {
    let Some(h) = resolve(st, setup, op, fixtures) else { return (None, Vec::new()) };
    let mut moved = op.clone();
    put(&mut moved.kind, &h);
    (Some(moved), h.lost)
}

/// Writes `h` as `p`'s heights. A clearance or retract that is lost and went up with the top keeps
/// how far over the top it was before that, so the next change measures from there.
fn set_heights(p: &mut Passes, h: &Heights) {
    let now = h.now;
    if let Some(refs) = p.height_refs.as_deref_mut() {
        for (height, r, was, z) in
            [("clearance", &mut refs.clearance, p.clearance_height, now.clearance), ("retract", &mut refs.retract, p.retract_height, now.retract)]
        {
            if !h.lost.iter().any(|u| u.height == height) {
                r.lost_over_top = None;
            } else if z > was {
                r.lost_over_top.get_or_insert(was - p.top);
            }
        }
    }
    p.top = now.top;
    p.bottom = now.bottom;
    p.clearance_height = now.clearance;
    p.retract_height = now.retract;
}

/// What `refs` give now, and those that can't be found. `Err`: the operation's plane can't be read.
fn read_refs(
    st: &ModelState,
    setup: &Setup,
    op: &Operation,
    refs: &HeightRefs,
    last: ResolvedHeights,
    fixtures: FixtureLevel<'_>,
) -> std::result::Result<(ResolvedHeights, Vec<UnresolvedHeight>), String> {
    let frame = Frame::of_operation(&setup.wcs, op)?;
    let froms = [&refs.top.from, &refs.bottom.from, &refs.clearance.from, &refs.retract.from];
    let needs = |f: fn(&HeightFrom) -> bool| froms.iter().any(|from| f(from));
    let model = if needs(|f| matches!(f, HeightFrom::ModelTop | HeightFrom::ModelBottom)) {
        span_of(st, &super::manufacture_own_model::machined(st, setup, op), &frame)
    } else {
        None
    };
    let stock = if needs(|f| matches!(f, HeightFrom::StockTop | HeightFrom::StockBottom)) {
        stock_span(st, setup, plane_of(op).as_ref(), &frame)
    } else {
        None
    };
    let face = |reference: &str| measure_one(st, setup, &frame, reference).ok().map(|m| m.z_max);
    let levels = HeightLevels {
        model_top: model.map(|(_, hi)| hi),
        model_bottom: model.map(|(lo, _)| lo),
        stock_top: stock.map(|(_, hi)| hi),
        stock_bottom: stock.map(|(lo, _)| lo),
        fixture: fixtures,
        face: &face,
    };
    Ok(refs.resolve(&levels, last))
}

/// The references that give `last` measured from `from` (top, bottom, clearance, retract), and
/// which of them can't be measured here: those stay the number they are.
pub(super) fn measured_from(st: &ModelState, setup: &Setup, op: &Operation, from: [HeightFrom; 4], last: ResolvedHeights) -> HeightRefs {
    let at = |from: HeightFrom, offset: f64| HeightRef { from, offset, follows: false, lost_over_top: None };
    let [top, bottom, clearance, retract] = from;
    // From the top itself the offset needs no level of the part, and is taken from its number.
    let zero = |from: &HeightFrom| at(if *from == HeightFrom::Top { HeightFrom::Absolute } else { from.clone() }, 0.0);
    let probe = HeightRefs { top: zero(&top), bottom: zero(&bottom), clearance: zero(&clearance), retract: zero(&retract) };
    let read = read_refs(st, setup, op, &probe, last, NO_FIXTURES);
    let refer = |name: &str, from: HeightFrom, z: f64, level: fn(&ResolvedHeights) -> f64| match (&read, from) {
        (_, HeightFrom::Top) if name != "top" => at(HeightFrom::Top, z - last.top),
        (Ok((now, lost)), from) if from != HeightFrom::Top && !lost.iter().any(|u| u.height == name) => at(from, z - level(now)),
        _ => at(HeightFrom::Absolute, z),
    };
    HeightRefs {
        top: refer("top", top, last.top, |h| h.top),
        bottom: refer("bottom", bottom, last.bottom, |h| h.bottom),
        clearance: refer("clearance", clearance, last.clearance, |h| h.clearance),
        retract: refer("retract", retract, last.retract, |h| h.retract),
    }
}

fn resolve_refs(st: &ModelState, setup: &Setup, op: &Operation, refs: &HeightRefs, last: ResolvedHeights, fixtures: FixtureLevel<'_>) -> Heights {
    let (mut now, gone) = match read_refs(st, setup, op, refs, last, fixtures) {
        Ok(read) => read,
        Err(why) => return Heights { now: last, lost: vec![Unresolved { height: "top", why, from_fixture: false }] },
    };
    let mut lost: Vec<Unresolved> = gone
        .into_iter()
        .map(|u| Unresolved {
            height: u.height,
            why: why_unresolved(&u.from, setup),
            from_fixture: matches!(u.from, HeightFrom::FixtureTop | HeightFrom::FixtureFace { .. }),
        })
        .collect();
    raise_lost(&mut now, last, refs, &mut lost);
    // A retract nobody typed is never over the clearance, which a person measured from something
    // lower, or which came down with it: rapids run at the clearance already.
    if refs.retract.from == HeightFrom::Absolute && refs.retract.follows && now.clearance >= now.top {
        now.retract = now.retract.min(now.clearance);
    }
    // The order rules typed heights meet (doc's `check_passes`).
    let wrong = if now.bottom > now.top {
        Some(("bottom", "it would be above the top"))
    } else if now.clearance < now.retract {
        Some(("clearance", "it would be below the retract height"))
    } else {
        None
    };
    let Some((height, why)) = wrong else { return Heights { now, lost } };
    lost.push(Unresolved { height, why: why.into(), from_fixture: false });
    Heights { now: last, lost }
}

/// A clearance or a retract that is lost stays as far over the top as when it was last known, and
/// the clearance over the retract: a thicker bar never ends over a rapid (Verify Vera). Neither ever
/// goes down, and a bar that goes thin and thick again doesn't lift them further each time.
fn raise_lost(now: &mut ResolvedHeights, last: ResolvedHeights, refs: &HeightRefs, lost: &mut [Unresolved]) {
    let mut raise = |height: &str, r: &HeightRef, z: &mut f64, least: f64| {
        let over = r.lost_over_top.unwrap_or(*z - last.top);
        let to = z.max(now.top + over).max(least);
        // Adding the top back can come out a hair over where it was: that is no move.
        if to > *z + 1e-6
            && let Some(u) = lost.iter_mut().find(|u| u.height == height)
        {
            *z = to;
            u.why.push_str("; it went up with the top");
        }
    };
    raise("retract", &refs.retract, &mut now.retract, f64::MIN);
    raise("clearance", &refs.clearance, &mut now.clearance, now.retract);
}

/// `setup` with an earlier setup's in-process stock given as the box around it
/// ([`super::manufacture::stock_as_box`]: top never below the stock, bottom never below the
/// part), so stock top and bottom can be measured: George's go-through rule. Other stocks are
/// measured as they are (a body exactly).
pub(crate) fn measurable<'a>(s: &Session, setup: &'a Setup) -> Cow<'a, Setup> {
    match (&setup.stock, super::manufacture::stock_as_box(s, setup)) {
        // The part's box standing in is no measure of the stock: its heights stay unresolved.
        (Stock::FromSetup { .. }, Some(b)) if !b.part_box => Cow::Owned(Setup { stock: b.stock, ..setup.clone() }),
        _ => Cow::Borrowed(setup),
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
        HeightFrom::FixtureTop => "nothing holds the part in this setup, or a fixture can't be read".into(),
        HeightFrom::FixtureFace { .. } => "the fixture face it is measured from is not in this setup now, or can't be read".into(),
        HeightFrom::Face { face } => format!("the face `{face}` is not on the part any more"),
    }
}

/// The lowest and highest points of the named bodies along `frame`'s Z, measured exactly: each
/// body moved into the frame, then its exact box. `None` with no body, or one not found.
pub(super) fn span_of(st: &ModelState, names: &[String], frame: &Frame) -> Option<(f64, f64)> {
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

/// How far from a level a height may be and still be on it (mm): the forms write lengths to a
/// millionth of an inch, people to four places.
const ON_LEVEL: f64 = 3e-3;

/// A level of the design along an operation's tool axis, before and after a change.
type Moved = Option<(f64, f64)>;

/// How far `z` goes when it lay on one of `levels`: with the first it was on. 0 on none.
fn goes_with(z: f64, levels: &[Moved]) -> f64 {
    levels.iter().flatten().find(|(old, _)| (z - old).abs() <= ON_LEVEL).map_or(0.0, |(old, new)| new - old)
}

/// The part's lowest and highest points in setup `was`, as its stock was sized on them: the rule's
/// top is over the part's exactly, its bottom only where the size was not rounded up.
fn part_under(was: &Setup, before: Option<(f64, f64)>) -> (Option<f64>, Option<f64>) {
    let (lo, hi) = (before.map(|b| b.0), before.map(|b| b.1));
    let (Some(rule), Stock::Box { min: [.., z_min], max: [.., z_max], .. } | Stock::Cylinder { z_min, z_max, .. } | Stock::Tube { z_min, z_max, .. }) =
        (was.stock_rule, was.typed_stock())
    else {
        return (lo, hi);
    };
    let (StockRule::RelativeBox { top, bottom, round_to, .. } | StockRule::RelativeCylinder { top, bottom, round_to, .. }) = rule;
    (if round_to.is_none() { Some(z_min + bottom) } else { lo }, Some(z_max - top))
}

/// Takes the operations of `now` along with its stock, sized again from what it was in `was`, and
/// its part (`before`: the design before the change, where that is known), each in its own work
/// plane. A top or bottom that lay on the stock or the part stays on it, so a Face still starts on
/// the stock and stops at the part, and a pocket still starts at the part (Fern, 2026-12-23: what
/// the forms fill in); a clearance or retract nobody typed goes up as far as the stock does, never
/// down. A typed height stays. Gives the ids of the operations that no longer start, or run their
/// rapids, over the stock as they did, that no longer cut down through the part as they did, and of
/// tilted ones whose old part can't be measured.
pub(super) fn follow_stock(st: &ModelState, before: Option<&ModelState>, was: &Setup, now: &mut Setup) -> Vec<String> {
    let mut left = Vec::new();
    let mut operations = std::mem::take(&mut now.operations);
    for op in &mut operations {
        let Ok(frame) = Frame::of_operation(&was.wcs, op) else { continue };
        let plane = plane_of(op);
        let (Some(stock_was), Some(stock_now)) = (stock_span(st, was, plane.as_ref(), &frame), stock_span(st, now, plane.as_ref(), &frame)) else {
            continue;
        };
        let (tilted, face, over_stock) = match &op.kind {
            OperationKind::ThreeAxis(k) => (false, matches!(k, Strategy::Face { .. }), starts_on_stock(k)),
            OperationKind::Positional { strategy: k, .. } => (true, matches!(k, Strategy::Face { .. }), starts_on_stock(k)),
            OperationKind::MultiAxis(_) => continue,
        };
        let own_bottom = matches!(
            &op.kind,
            OperationKind::ThreeAxis(k) | OperationKind::Positional { strategy: k, .. }
                if matches!(k, Strategy::Bore { .. } | Strategy::Flow3d { .. } | Strategy::Blend3d { .. })
        );
        if passes_of(&op.kind).is_none() {
            continue;
        }
        let old_part = before.and_then(|was_st| span_of(was_st, &was.part_bodies, &frame));
        let (lo, hi) = if tilted { (old_part.map(|p| p.0), old_part.map(|p| p.1)) } else { part_under(was, old_part) };
        let part_now = span_of(st, &now.part_bodies, &frame);
        let part_top: Moved = hi.zip(part_now.map(|p| p.1));
        let part_bottom: Moved = lo.zip(part_now.map(|p| p.0));
        let stock_top: Moved = Some((stock_was.1, stock_now.1));
        let stock_bottom: Moved = Some((stock_was.0, stock_now.0));
        // A height somebody typed math for is what its math makes, wherever the stock is.
        let [math_top, math_bottom] = ["top", "bottom"].map(|height| op.formulas.iter().any(|f| f.field == height));
        let Some(p) = passes_mut(&mut op.kind) else { continue };
        let was_at = [p.top, p.clearance_height, p.retract_height];
        // Down to the part's bottom or past it; where that was is not known, past the stock's. A
        // hole's own bottom is worked out from the hole.
        let own = own_bottom && p.height_refs.as_deref().is_some_and(|r| r.bottom.follows);
        let through = !own && p.bottom <= lo.unwrap_or(stock_was.0) + ON_LEVEL;
        let up = if math_top { 0.0 } else { goes_with(p.top, &if over_stock { [stock_top, part_top] } else { [part_top, stock_top] }) };
        let down_to = if math_bottom { 0.0 } else { goes_with(p.bottom, &[if face { part_top } else { None }, part_bottom, stock_bottom]) };
        let risen = (stock_now.1 - stock_was.1).max(0.0);
        match p.height_refs.as_deref_mut() {
            Some(refs) => {
                for (r, by) in [(&mut refs.top, up), (&mut refs.bottom, down_to)] {
                    if r.from == HeightFrom::Absolute {
                        r.offset += by;
                    }
                }
                for r in [&mut refs.clearance, &mut refs.retract] {
                    if r.from == HeightFrom::Absolute && r.follows {
                        r.offset += risen;
                    }
                }
            }
            None => {
                p.top += up;
                p.bottom += down_to;
            }
        }
        // The saved heights are what the references give, as Update Heights leaves them.
        if let Some(h) = resolve(st, now, op, NO_FIXTURES)
            && let Some(p) = passes_mut(&mut op.kind)
        {
            set_heights(p, &h);
        }
        let is_at = surely_at(op, was_at);
        let under = was_at.iter().zip(is_at).any(|(b, a)| *b >= stock_was.1 - ON_LEVEL && a < stock_now.1 - ON_LEVEL);
        let short = through && part_now.zip(passes_of(&op.kind)).is_some_and(|((bottom, _), p)| p.bottom > bottom + ON_LEVEL);
        if under || short || (tilted && part_top.is_none()) {
            left.push(op.id.clone());
        }
    }
    now.operations = operations;
    left
}

/// `op`'s top, clearance and retract as saved now, `was` before. One from what holds the part isn't
/// read here: it may still be there and not go up with the stock, so it counts where it was.
fn surely_at(op: &Operation, was: [f64; 3]) -> [f64; 3] {
    let Some(p) = passes_of(&op.kind) else { return was };
    let from = p.height_refs.as_deref().map(|r| [&r.top, &r.clearance, &r.retract].map(|r| &r.from));
    let mut now = [p.top, p.clearance_height, p.retract_height];
    for (k, z) in now.iter_mut().enumerate() {
        if from.is_some_and(|f| matches!(f[k], HeightFrom::FixtureTop | HeightFrom::FixtureFace { .. })) {
            *z = z.min(was[k]);
        }
    }
    now
}

/// Takes the operations of `later`, whose stock is what setup `was` leaves, along where that
/// setup's stock (`now`) grew up toward their tool: a clearance or retract nobody typed goes up as
/// far as it did. Nothing is over the stock a setup leaves but the stock it was given. Gives the ids
/// of the operations that start, or run their rapids, under it now and did not before.
pub(super) fn follow_first_stock(st: &ModelState, was: &Setup, now: &Setup, later: &mut Setup) -> Vec<String> {
    let mut left = Vec::new();
    let mut operations = std::mem::take(&mut later.operations);
    for op in &mut operations {
        let Ok(frame) = Frame::of_operation(&later.wcs, op) else { continue };
        let (Some(top_was), Some(top_now)) = (top_along(was, &frame), top_along(now, &frame)) else { continue };
        let risen = top_now - top_was;
        if risen <= ON_LEVEL {
            continue;
        }
        let Some(p) = passes_mut(&mut op.kind) else { continue };
        let was_at = [p.top, p.clearance_height, p.retract_height];
        // One measured from the stock is worked out again from it.
        let mut from_stock = [false; 3];
        if let Some(refs) = p.height_refs.as_deref_mut() {
            let on_stock = |r: &HeightRef| r.from == HeightFrom::StockTop;
            let top = on_stock(&refs.top);
            from_stock = [&refs.top, &refs.clearance, &refs.retract].map(|r| on_stock(r) || (top && r.from == HeightFrom::Top));
            for (r, z) in [(&mut refs.clearance, &mut p.clearance_height), (&mut refs.retract, &mut p.retract_height)] {
                if r.from == HeightFrom::Absolute && r.follows {
                    r.offset += risen;
                    *z += risen;
                }
            }
        }
        if let Some(h) = resolve(st, later, op, NO_FIXTURES)
            && let Some(p) = passes_mut(&mut op.kind)
        {
            set_heights(p, &h);
        }
        let is_at = surely_at(op, was_at);
        let under = |((b, a), by): ((&f64, f64), bool)| !by && *b >= top_was - ON_LEVEL && a < top_now - ON_LEVEL;
        if was_at.iter().zip(is_at).zip(from_stock).any(under) {
            left.push(op.id.clone());
        }
    }
    later.operations = operations;
    left
}

/// The highest point along `frame`'s Z of the box round `setup`'s stock.
fn top_along(setup: &Setup, frame: &Frame) -> Option<f64> {
    let (lo, hi) = solidcraft_cam_toolpath::face::stock_extent(&setup.stock, None).ok()?;
    let own = Frame::of_wcs(&setup.wcs).ok()?;
    let corner = |i: usize| std::array::from_fn(|k| if i >> k & 1 == 0 { lo[k] } else { hi[k] });
    (0..8).map(|i| frame.point_in(own.point_out(corner(i)))[2]).reduce(f64::max)
}

/// Whether the forms start this kind on the stock's top; the others start on the part's.
fn starts_on_stock(kind: &Strategy) -> bool {
    matches!(
        kind,
        Strategy::Face { .. }
            | Strategy::Adaptive3d { .. }
            | Strategy::Parallel3d { .. }
            | Strategy::Flow3d { .. }
            | Strategy::Blend3d { .. }
            | Strategy::Scallop3d { .. }
            | Strategy::Pencil3d { .. }
            | Strategy::Contour3d { .. }
            | Strategy::SteepShallow3d { .. }
    )
}

/// A 3+2 operation's work plane (its origin, X and Z in the WCS).
pub(super) fn plane_of(op: &Operation) -> Option<WorkPlane> {
    match &op.kind {
        OperationKind::Positional { origin, x_axis, z_axis, .. } => Some((*origin, *x_axis, *z_axis)),
        _ => None,
    }
}

/// The stock's lowest and highest points along `frame`'s Z, the frame of `plane` or the WCS.
pub(super) fn stock_span(st: &ModelState, setup: &Setup, plane: Option<&WorkPlane>, frame: &Frame) -> Option<(f64, f64)> {
    match &setup.stock {
        stock @ Stock::Body { .. } => span_of(st, &stock.bodies(), frame),
        Stock::FromSetup { .. } => None,
        stock => {
            let (lo, hi) = solidcraft_cam_toolpath::face::stock_extent(stock, plane).ok()?;
            Some((lo[2], hi[2]))
        }
    }
}

/// The bodies a height reference reads (besides the setup's part bodies and stock body): the
/// bodies of its picked faces, so a change to them makes the toolpath out of date.
pub(crate) fn bodies_read(op: &Operation) -> Vec<String> {
    let Some(refs) = refs_of(&op.kind) else { return Vec::new() };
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
    let mut changes: Vec<(usize, usize, Heights)> = Vec::new();
    let mut unresolved = Vec::new();
    for (si, su) in s.doc.manufacture.setups.iter().enumerate() {
        if r.setup.as_ref().is_some_and(|id| *id != su.id) {
            continue;
        }
        for (oi, op) in su.operations.iter().enumerate() {
            if r.operation.as_ref().is_some_and(|id| *id != op.id) {
                continue;
            }
            let fixtures = |from: &_| super::manufacture_height_levels::fixture_level(s, &st, su, op, from, &|| false);
            let Some(h) = resolve(&st, &measurable(s, su), op, &fixtures) else { continue };
            let items = h.lost.iter().map(|u| UnresolvedHeightItem { operation: op.id.clone(), height: u.height.to_string(), why: u.why.clone() });
            unresolved.extend(items);
            if saved(&op.kind).is_some_and(|was| was != h.now) {
                changes.push((si, oi, h));
            }
        }
    }
    let changed: Vec<String> = changes.iter().map(|(si, oi, _)| s.doc.manufacture.setups[*si].operations[*oi].id.clone()).collect();
    if !changes.is_empty() {
        let mfg = std::sync::Arc::make_mut(&mut s.doc_mut().manufacture);
        for (si, oi, h) in changes {
            if let Some(op) = mfg.setups.get_mut(si).and_then(|su| su.operations.get_mut(oi)) {
                put(&mut op.kind, &h);
            }
        }
    }
    Ok(json!(HeightsResolved { changed, unresolved }))
}

#[cfg(test)]
#[path = "manufacture_heights_tests.rs"]
mod tests;
