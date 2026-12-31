//! The stock check that holds a post: a rapid that takes the tool through material, or the shank
//! or holder rubbing material on a feed move (the classic crash). Run on the job's in-process
//! stock (`cam_sim::process::run`): the setups the stock comes from are cut first, in order, so
//! a setup whose stock is an earlier setup's is checked against what that setup left, not a
//! fresh box.
//!
//! Verify Vera's rules (2026-12-06):
//! 1. Decided on [`StockModel::Conservative`] stock, which never takes away material the tool
//!    left, so it errs toward holding.
//! 2. Each hit names the operation, the move and the depth; one no deeper than the conservative
//!    margin ([`margin`]) reads "may touch", and it still holds.
//! 3. A simulation that errors, is stopped or leaves an operation unsimulated holds like a hit
//!    (`unchecked`).
//! 4. The stock follows the setups it comes from ([`stock_chain`]).
//!
//! Its tests are in `manufacture_output_tests.rs`, beside the post's.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use cad_geom::det::DetMath;
use solidcraft_cam_sim as cam_sim;
use solidcraft_doc::ModelState;
use solidcraft_doc::manufacture::Manufacture;
use solidcraft_doc::manufacture::model::{
    BodyShape, FindingKind, Holder, HolderSegment, Machine, MoveKind, Primitive, Setup, Stock, Tool, ToolKind, Toolpath,
};
use solidcraft_geom::{Aabb3, Vec2Geom};
use solidcraft_kernel::{Body, BoolOp};
use solidcraft_math::{Vec2, Vec3};

use cam_sim::process::conservative_erosion;
use cam_sim::{Obstacle, OperationRun, SetupRun, SpindleBox, SpindleRing, SpindleShape};

use solidcraft_cam_sheet::SheetUnits;

use super::manufacture_output::length_words;
use crate::Session;
use crate::schema::manufacture_output::SimulationIssue;

/// What the stock check found on one setup's toolpaths.
#[derive(Debug, Default)]
pub(crate) struct StockCheck {
    /// Every event the simulation raised on the setup's operations, in program order, as an
    /// issue. Those [`holds`] names hold a post.
    pub(crate) issues: Vec<SimulationIssue>,
    /// What could not be checked, and why. A post holds for these too.
    pub(crate) unchecked: Vec<String>,
    /// Notes that hold nothing back.
    pub(crate) notes: Vec<String>,
    /// What the check leaves out every time, or found to be only its own margin. Nothing to do.
    pub(crate) details: Vec<String>,
    /// The shortest stick-out of each operation's tool that clears the stock, for tools with a holder.
    pub(crate) stick_outs: Vec<(String, super::manufacture_stick_out::Found)>,
}

impl StockCheck {
    /// The issues a post holds for.
    pub(crate) fn holding(&self) -> impl Iterator<Item = &SimulationIssue> {
        self.issues.iter().filter(|i| holds(&i.kind))
    }

    fn unchecked(why: String) -> Self {
        Self { unchecked: vec![why], ..Self::default() }
    }
}

/// The stock issue kinds that say the tool is in the stock where it must not be.
pub(crate) fn holds(kind: &str) -> bool {
    matches!(
        kind,
        "rapid_into_stock"
            | "holder_hits_stock"
            | super::manufacture_output::SHANK_RUBS
            | super::manufacture_output::SHANK_HITS
            | super::manufacture_output::SPINDLE_HITS
            | super::manufacture_output::PLUNGES
    )
}

/// What Post says, with no stock check to go by, of the first toolpath of `setup` that cuts: that it
/// comes straight down into the stock with a tool that isn't center cutting. The same line as the
/// stock check's ([`super::manufacture_output::plunge_line`]). Nothing for a later toolpath, for
/// stock that isn't a plain bar, plate or tube, or where its own making already says so.
///
/// A stock changed in Design is read as the design has it: `st`, `None` where it can't be.
pub(crate) fn plunges_at_a_glance(
    (m, st): (&Manufacture, Option<&ModelState>),
    setup: &Setup,
    own: &[(String, Arc<Toolpath>)],
    units: SheetUnits,
) -> Option<SimulationIssue> {
    let passes_by = |o: &&solidcraft_doc::manufacture::model::Operation| {
        !o.suppressed && !solidcraft_doc::manufacture::is_manual_nc(o) && !super::manufacture_toolpath::is_probing(o)
    };
    let op = setup.operations.iter().find(passes_by)?;
    let (_, toolpath) = own.iter().find(|(id, _)| *id == op.id)?;
    if toolpath.findings.iter().any(|f| matches!(f.kind, FindingKind::StraightIntoStock { .. })) {
        return None;
    }
    let tool = m.tool(&op.tool)?;
    // One changed in Design: the highest of its metal anywhere under the tool.
    let changed = if setup.stock_typed.is_some() { stock_in_wcs(st?, setup)? } else { Vec::new() };
    let top = |x: f64, y: f64| match &setup.stock {
        Stock::Box { min, max, .. } => (min[0] <= x && x <= max[0] && min[1] <= y && y <= max[1]).then_some(max[2]),
        Stock::Cylinder { center, radius, z_max, .. } => ((x - center[0]).det_hypot(y - center[1]) <= *radius).then_some(*z_max),
        Stock::Tube { center, outer_radius, inner_radius, z_max, .. } => {
            let r = (x - center[0]).det_hypot(y - center[1]);
            (*inner_radius <= r && r <= *outer_radius).then_some(*z_max)
        }
        Stock::Body { .. } | Stock::FromSetup { .. } => {
            changed.iter().filter_map(|(body, bounds)| highest_under(body, bounds, [x, y], tool.diameter / 2.0)).reduce(f64::max)
        }
    };
    let plunges = cam_sim::at_a_glance(toolpath, tool, &top);
    super::manufacture_output::plunge_issue(&op.id, &op.name, &plunges, units)
}

/// The bodies of `setup`'s stock in its WCS, with their boxes. `None` when one can't be read.
pub(super) fn stock_in_wcs(st: &ModelState, setup: &Setup) -> Option<Vec<(Body, Aabb3)>> {
    let to_wcs = super::manufacture_fixture_solids::design_to_wcs(&setup.wcs);
    let read = |n: &String| {
        let body = solidcraft_kernel::transform_matrix(&st.body(n)?.body, to_wcs).ok()?;
        let bounds = body.exact_bounds().ok()?;
        Some((body, bounds))
    };
    setup.stock.bodies().iter().map(read).collect()
}

/// The highest Z of `body` within `radius` of `at`, or `None` with nothing of it there. The top of
/// its box where that can't be cut out: a stock taken for higher than it is is only said, never cut.
pub(super) fn highest_under(body: &Body, bounds: &Aabb3, at: [f64; 2], radius: f64) -> Option<f64> {
    let base = Vec3::new(at[0], at[1], bounds.min.z - 1.0);
    let under = solidcraft_kernel::cylinder(base, Vec3::new(0.0, 0.0, 1.0), radius, bounds.max.z - bounds.min.z + 2.0)
        .and_then(|column| solidcraft_kernel::boolean(body, &column, BoolOp::Intersect));
    match under {
        Ok(None) => None,
        Ok(Some(met)) => Some(met.exact_bounds().map_or(bounds.max.z, |b| b.max.z)),
        Err(_) => Some(bounds.max.z),
    }
}

/// How deep a stock hit may be and still be only the conservative stock's own extra material:
/// the column's half diagonal (the grid) plus the flutes' erosion, cell/√2 each (the skin across,
/// `cam_sim::conservative_skin`).
pub(crate) fn margin(cell: f64) -> f64 {
    2.0 * conservative_erosion(cell)
}

/// How far inside the tool a point of the stock must be for a hit to be certain, mm (0.001 in):
/// more than the chords, the toolpaths and the bodies are ever drawn off by, far less than any
/// hit that matters.
const SURE_INSIDE: f64 = 0.025;

/// Whether a stock event can't be told from the stock check's own extra material: the tool less
/// the skin cleared it, or it is within the margin of the cells, or in from a side ([`in_by_the_skin`]).
fn in_doubt(e: &cam_sim::SimEvent, edge: f64) -> bool {
    matches!(e.kind, cam_sim::EventKind::RapidIntoStock { .. } | cam_sim::EventKind::StockCollision { .. })
        && !of_spindle(e)
        && (e.within_erosion || (e.depth.is_finite() && e.depth <= edge) || in_by_the_skin(e, edge))
}

/// Whether the flutes or the shank are in from the stock's side by no more than the skin the check
/// keeps along every wall already cut (half of `edge`) and [`SURE_INSIDE`]. What they are really in
/// by is what is over that skin: a wall that leans in by a hair from one level to the next, less
/// than .0001 in, had the shank "rub" by the size of the check's cells on a long block. A holder is
/// wider than the cut, so it stands in no skin of it: what it is in by is said.
fn in_by_the_skin(e: &cam_sim::SimEvent, edge: f64) -> bool {
    use cam_sim::{EventKind as K, ToolPart as P};
    matches!(e.kind, K::RapidIntoStock { part: P::Flutes | P::Shank } | K::StockCollision { part: P::Flutes | P::Shank })
        && e.aside.is_some_and(|a| !a.at_least && a.by <= 0.5 * edge + SURE_INSIDE)
}

/// Whether a rapid, whichever way it goes, reads the flutes or the shank in from the stock's side by
/// more than one skin ([`in_by_the_skin`]) but within the whole margin `edge`. Where the cuts of two
/// levels higher up meet just at the edge of a rapid the check keeps more than a skin of what both
/// took, so this may be nothing at all: it is a hit unless a look of its own with small cells
/// ([`cam_sim::sure_hits_at_rapids`]) goes all the way through and finds none.
fn rapid_over_the_skin(e: &cam_sim::SimEvent, edge: f64) -> bool {
    use cam_sim::{EventKind as K, ToolPart as P};
    matches!(e.kind, K::RapidIntoStock { part: P::Flutes | P::Shank }) && !in_doubt(e, edge) && e.aside.is_some_and(|a| !a.at_least && a.by <= edge)
}

/// The widest cells, mm (.003 in), such a rapid may have been looked at with for "nothing there" to
/// count: what two cuts leave between those rows is no more than .010 in (Verify Vera, 2026-12-31).
const RAPID_SEEN: f64 = 0.075;
/// The most, mm (.002 in), the tool may have been drawn in by for it to count.
const RAPID_DRAWN_IN: f64 = 0.05;

/// Whether a stock event is of the machine's spindle.
fn of_spindle(e: &cam_sim::SimEvent) -> bool {
    use cam_sim::{EventKind as K, ToolPart::Spindle};
    matches!(e.kind, K::RapidIntoStock { part: Spindle } | K::StockCollision { part: Spindle })
}

/// A machine's spindle nose and head over the spindle's face, and whether any of it is a stand-in
/// nobody measured. `Err` says why its spindle can't be checked.
pub(crate) fn spindle_of(machine: &Machine) -> Result<(SpindleShape, bool), String> {
    let mut shape = SpindleShape::default();
    let mut guess = false;
    let unread = || format!("the {}'s spindle has a shape that is not read yet", machine.name);
    for b in &solidcraft_cam_kinematics::spindle_bodies(machine) {
        let BodyShape::Primitives { shapes } = &b.shape else { return Err(unread()) };
        guess |= b.source.starts_with("Nominal");
        for s in shapes {
            let along = |axis: &[f64; 3]| axis[0].abs() + axis[1].abs() < 1e-9 && axis[2] > 0.0;
            // A shape that comes down over the holder starts at the spindle's face here. A round one
            // to one side reaches as far as it does from the spindle's own axis.
            let ring = match s {
                Primitive::Box { min, max } => {
                    if max[2] > 0.0 {
                        shape.boxes.push(SpindleBox { from: min[2].max(0.0), to: max[2], min: [min[0], min[1]], max: [max[0], max[1]] });
                    }
                    continue;
                }
                Primitive::Cylinder { base, axis, radius, height } if along(axis) => {
                    SpindleRing { from: base[2], to: base[2] + height, radius: radius + Vec2::new(base[0], base[1]).len() }
                }
                Primitive::Frustum { base, axis, r0, r1, height } if along(axis) => {
                    SpindleRing { from: base[2], to: base[2] + height, radius: r0.max(*r1) + Vec2::new(base[0], base[1]).len() }
                }
                _ => return Err(unread()),
            };
            if ring.to > 0.0 {
                shape.rings.push(SpindleRing { from: ring.from.max(0.0), ..ring });
            }
        }
    }
    if shape.rings.is_empty() && shape.boxes.is_empty() { Err(format!("the {} has no spindle shape", machine.name)) } else { Ok((shape, guess)) }
}

/// `tool` with the machine's spindle over it as one holder: what the fixtures are checked against.
/// Where nothing of the spindle stands at a height, a thread of holder does.
pub(crate) fn with_spindle(tool: &Tool, rings: &[SpindleRing]) -> Tool {
    const THREAD: f64 = 0.01;
    let mut at: Vec<f64> = rings.iter().flat_map(|r| [r.from, r.to]).chain([0.0]).collect();
    at.sort_by(f64::total_cmp);
    at.dedup();
    let mut held = tool.clone();
    let holder = held.holder.get_or_insert_with(|| Holder { description: String::new(), product_id: None, segments: Vec::new() });
    for (&from, &to) in at.iter().zip(at.iter().skip(1)) {
        let radius = rings.iter().filter(|r| r.from <= from && r.to >= to).map(|r| r.radius).fold(THREAD, f64::max);
        holder.segments.push(HolderSegment { height: to - from, lower_diameter: 2.0 * radius, upper_diameter: 2.0 * radius });
    }
    held
}

/// The spindles the stock is checked against, by setup: one for each setup whose machine has a
/// spindle [`spindle_of`] reads.
pub(crate) fn spindles(m: &Manufacture, setups: &[usize]) -> BTreeMap<String, SpindleShape> {
    let of = |k: &usize| {
        let su = m.setups.get(*k)?;
        let machine = m.machines.iter().find(|x| Some(x.id.as_str()) == su.machine.as_deref())?;
        Some((su.id.clone(), spindle_of(machine).ok()?.0))
    };
    setups.iter().filter_map(of).collect()
}

/// The moves of a setup's operations with an event [`in_doubt`], to look at again on the stock's
/// real centre lines ([`cam_sim::sure_hits`]): a cutter .03 in into the edge of an uncut plate
/// read only "may touch" (SurfCAM rows 236 and 188, 2026-12-22).
fn doubtful_moves(done: &cam_sim::SetupEnd) -> BTreeMap<String, BTreeSet<usize>> {
    let edge = margin(done.end.dexels.cell());
    moves_with(done, |e| in_doubt(e, edge))
}

/// The moves of a setup's operations with an event `like` this.
fn moves_with(done: &cam_sim::SetupEnd, like: impl Fn(&cam_sim::SimEvent) -> bool) -> BTreeMap<String, BTreeSet<usize>> {
    let mut out: BTreeMap<String, BTreeSet<usize>> = BTreeMap::new();
    for o in &done.operations {
        let Ok(report) = &o.report else { continue };
        let moves: BTreeSet<usize> = report.events.iter().filter(|e| like(e)).map(|e| e.move_index).collect();
        if !moves.is_empty() {
            out.insert(o.operation.clone(), moves);
        }
    }
    out
}

/// The shapes of a stock's bodies by name, for telling whether a kept stock still holds.
pub(super) fn stock_shapes(st: &ModelState, stock: &Stock) -> Vec<(String, solidcraft_kernel::Body)> {
    stock.bodies().into_iter().filter_map(|b| st.body(&b).map(|m| (b.clone(), m.body.clone()))).collect()
}

/// A stock's solid as the simulation reads it, on several cores at once.
pub(super) type StockSolid = Box<dyn Obstacle + Send + Sync>;

/// How far a body stock's facets may stand off its faces, mm (0.0004 in, far below the stock's
/// grid), then coarser ones (0.002 and 0.008 in) for a body they don't work out on: the stock is
/// that much larger, never smaller.
const STOCK_CHORDS: [f64; 3] = [0.01, 0.05, 0.2];

/// A body stock, ready to simulate.
pub(super) struct ReadStock {
    /// The name the simulation finds the solid by.
    pub(super) name: String,
    pub(super) solid: StockSolid,
    /// The most the solid stands outside the body, mm: nothing on the exact faces.
    pub(super) proud: f64,
    /// What to say about how it is read: that it is on its exact faces, and why.
    pub(super) note: Option<String>,
}

/// The solid of a body stock, all of its bodies as one; `None` for any other stock. Read on its
/// facets, never smaller than the body; a body that has no closed facets is measured exactly and
/// the note says so (Verify Vera on #684: never slow without a word). `Err` names a body that is
/// gone or can't be measured.
pub(super) fn stock_solid(st: &ModelState, stock: &Stock) -> Result<Option<ReadStock>, String> {
    let Some(name) = stock.solid_name() else { return Ok(None) };
    let bodies = stock.bodies();
    let solids = bodies
        .iter()
        .map(|b| st.body(b).map(|m| m.body.clone()).ok_or_else(|| format!("the stock body {b:?} is not in the design")))
        .collect::<Result<Vec<_>, _>>()?;
    let mesh = solids.iter().any(solidcraft_kernel::Body::is_mesh);
    let mut solid = solidcraft_cam_part::PartSolid::for_stock(solids)
        .map_err(|e| format!("the stock body {:?} could not be measured: {e}", bodies.join(", ")))?
        // Grown stock is wherever the body is nearer than the growth, so its distance has to be
        // exact that far out, not its box's: that put thin slabs of material off the body.
        .with_exact_within(f64::MAX);
    let mut reason = String::new();
    for chord in STOCK_CHORDS {
        match solidcraft_cam_part::FacetSolid::for_stock(solid, chord) {
            Ok(facets) => return Ok(Some(ReadStock { name, proud: facets.proud(), solid: Box::new(facets), note: None })),
            // The finest facets' reason: the coarser ones only stand in for them.
            Err((exact, why)) => {
                solid = *exact;
                if reason.is_empty() {
                    reason = why;
                }
            }
        }
    }
    // A mesh body has no exact faces to be read on.
    if mesh {
        return Err(format!("the stock body {:?} could not be measured: {reason}", bodies.join(", ")));
    }
    let note = format!("the stock {} is read on its exact faces, which is slow: {reason}", bodies.join(", "));
    Ok(Some(ReadStock { name, solid: Box::new(solid), proud: 0.0, note: Some(note) }))
}

/// What there is to say about how `stocks` are read, once each.
pub(super) fn read_notes(stocks: &[ReadStock]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for note in stocks.iter().filter_map(|r| r.note.as_ref()) {
        if !out.contains(note) {
            out.push(note.clone());
        }
    }
    out
}

/// The setups whose cutting `setup` (index `si`) starts from, in the order they run, ending with
/// `si`: each `FromSetup` stock is followed back to the setup it names, which must come earlier.
pub(crate) fn stock_chain(m: &Manufacture, si: usize) -> Result<Vec<usize>, String> {
    let mut chain = vec![si];
    let mut k = si;
    while let Some(Stock::FromSetup { setup, .. }) = m.setups.get(k).map(|s| &s.stock) {
        let name = m.setups.get(k).map_or("", |s| s.name.as_str());
        match m.setups.iter().position(|s| s.id == *setup) {
            Some(j) if j < k && !chain.contains(&j) => {
                chain.push(j);
                k = j;
            }
            Some(_) => return Err(format!("{name}'s stock comes from a setup that does not run before it")),
            None => return Err(format!("{name}'s stock comes from a setup that is not in the program")),
        }
    }
    chain.reverse();
    Ok(chain)
}

/// The toolpaths of the setups `setup`'s stock comes from (not its own), earlier ones first, made
/// (or taken from the session's) as Generate makes them. `Err` says why the stock can't be
/// followed, or names a setup whose toolpaths cannot be made.
pub(crate) fn earlier_toolpaths(s: &mut Session, setup: &str) -> Result<Vec<(String, Vec<(String, Arc<Toolpath>)>)>, String> {
    let m = &s.doc.manufacture;
    let si = m.setups.iter().position(|x| x.id == setup).ok_or_else(|| format!("no setup {setup:?}"))?;
    let chain: Vec<(String, String)> =
        stock_chain(m, si)?.into_iter().filter(|&k| k != si).filter_map(|k| m.setups.get(k).map(|x| (x.id.clone(), x.name.clone()))).collect();
    let mut out = Vec::new();
    for (id, name) in chain {
        let paths = super::manufacture_toolpath::setup_toolpaths(s, &id).map_err(|e| format!("{name}: {e}"))?;
        out.push((id, paths));
    }
    Ok(out)
}

/// The setups before the last of `made` (each setup's index and its toolpaths simulated) as they
/// ran, or `None` when anything of theirs that cuts, or might, was not simulated: a toolpath left
/// out, suppressed or failed, or one with a move that could not be followed.
fn earlier_runs<'a>(
    m: &'a Manufacture,
    made: &'a [(usize, Vec<(Arc<Toolpath>, &'a Tool, &'a str)>)],
    stock: &cam_sim::ProcessEnds,
) -> Option<Vec<SetupRun<'a>>> {
    let (_, earlier) = made.split_last()?;
    let mut runs = Vec::with_capacity(earlier.len());
    for (k, ops) in earlier {
        let setup = m.setups.get(*k)?;
        let done = stock.setups.iter().find(|x| x.setup == setup.id)?;
        let mut operations = Vec::with_capacity(ops.len());
        // A probe takes nothing off.
        for o in setup.operations.iter().filter(|o| !super::manufacture_toolpath::is_probing(o)) {
            let (toolpath, tool, id) = ops.iter().find(|(_, _, id)| *id == o.id)?;
            let report = done.operations.iter().find(|r| r.operation == *id)?.report.as_ref().ok()?;
            if !report.left_out.is_empty() {
                return None;
            }
            operations.push(OperationRun { toolpath, tool });
        }
        runs.push(SetupRun { setup, operations });
    }
    Some(runs)
}

/// The stock check of the last setup in `chain` (each setup's id and toolpaths, earlier setups
/// first: [`earlier_toolpaths`], then the setup's own). `cancel` is asked between operations.
pub(crate) fn stock_check(s: &Session, chain: &[(String, Vec<(String, Arc<Toolpath>)>)], cancel: &dyn Fn() -> bool, units: SheetUnits) -> StockCheck {
    let m = &s.doc.manufacture;
    let mut clock = solidcraft_cam_surface::stage_times::Clock::new("stock check");
    let Some((last, own)) = chain.last() else {
        return StockCheck::default();
    };
    let Some(setup) = m.setup(last) else {
        return StockCheck::unchecked(format!("no setup {last:?}"));
    };
    if own.is_empty() {
        return StockCheck::default();
    }
    let st = match s.world_state() {
        Ok(st) => st,
        Err(e) => return StockCheck::unchecked(format!("the stock could not be checked: {e}")),
    };
    let mut solids = Vec::new();
    let mut shapes = Vec::new();
    for (id, _) in chain {
        match m.setup(id).map(|x| stock_solid(&st, &x.stock)) {
            Some(Ok(Some(solid))) => solids.push(solid),
            Some(Err(e)) => return StockCheck::unchecked(format!("{e}, so the stock is not checked")),
            _ => {}
        }
        if let Some(su) = m.setup(id) {
            shapes.extend(stock_shapes(&st, &su.stock));
        }
    }
    let bodies: Vec<(&str, &(dyn Obstacle + Sync))> = solids.iter().map(|r| (r.name.as_str(), &*r.solid as &(dyn Obstacle + Sync))).collect();
    clock.lap("design and stock bodies read");
    let mut missing_tools = Vec::new();
    let mut ran: Vec<&str> = Vec::new();
    let mut made = Vec::new();
    let mut skipped = Vec::new();
    for (id, paths) in chain {
        let Some(su) = m.setup(id) else { continue };
        let Some(k) = m.setups.iter().position(|x| x.id == *id) else { continue };
        let mut ops = Vec::new();
        for (op, t) in paths {
            // Typed lines, a stop or a tool check: no tool of its own, nothing to simulate, and
            // nothing left out (as the stock rest roughing reads, so both read one kept stock).
            if su.operations.iter().any(|o| o.id == *op && solidcraft_doc::manufacture::is_manual_nc(o)) {
                continue;
            }
            // One Generate could not make is an empty toolpath that cuts nothing: left out, as
            // rest roughing leaves it out of the stock it reads, so both read one kept stock.
            if let Some(why) = super::manufacture_output::why_not_made(s, t) {
                skipped.push((name_of(su, op), why));
                continue;
            }
            match m.tool(&t.tool) {
                Some(tool) => {
                    if id == last {
                        ran.push(t.operation.as_str());
                    }
                    ops.push((t.clone(), tool, op.as_str()));
                }
                None => {
                    missing_tools.push(format!("{} uses tool {:?}, which is not in the program", name_of(su, &t.operation), t.tool));
                    skipped.push((name_of(su, op), format!("its tool {:?} is not in the program", t.tool)));
                }
            }
        }
        made.push((k, ops));
    }
    let stock = match super::manufacture_toolpath::kept_process(s, last, &made, &skipped, &shapes, &bodies, None, cancel) {
        Ok(stock) => stock,
        Err(_) if cancel() => return StockCheck::unchecked("the stock check was stopped before every toolpath was checked".into()),
        Err(e) => return StockCheck::unchecked(format!("the stock could not be simulated: {e}")),
    };
    clock.lap("in-process stock simulated or kept");
    let looks = std::time::Instant::now();
    let mut out = StockCheck { unchecked: missing_tools, notes: read_notes(&solids), ..StockCheck::default() };
    if !stock.complete {
        out.unchecked.push("the stock check was stopped before every toolpath was checked".into());
    }
    // Setups whose stock could not be made: none of their operations was cut, so the stock this
    // setup starts from (or its own) is not checked. Said, never read as clear.
    for n in &stock.not_run {
        let named = s.doc.manufacture.setup(&n.setup).map_or_else(|| n.setup.clone(), |x| x.name.clone());
        out.unchecked.push(format!("{named} could not be simulated against the stock: {}", n.why));
    }
    let own_not_run = stock.not_run.iter().any(|n| n.setup == setup.id);
    let done = stock.setups.iter().find(|x| x.setup == setup.id);
    let doubtful = done.map(doubtful_moves).unwrap_or_default();
    // The setups its stock comes from, when all that cuts in them was simulated: else what they
    // left is not known, a wall one of them cut is said as uncut stock is, and only the lines "may
    // touch" are sure.
    let earlier = earlier_runs(m, &made, &stock);
    let earlier_known = earlier.is_some();
    // Rapids that read further in than one skin, and what a look of their own says of them.
    let over = done.map(|d| moves_with(d, |e| rapid_over_the_skin(e, margin(d.end.dexels.cell())))).unwrap_or_default();
    let mut at_rapids = cam_sim::CloserLook::default();
    // Said as each look ends: they can be most of a check, and a check that is stopped or done over
    // never gets to its own sums.
    let said = |look: &str, asked: &BTreeMap<String, BTreeSet<usize>>, since: std::time::Instant| {
        let moves: usize = asked.values().map(BTreeSet::len).sum();
        solidcraft_cam_surface::stage_times::print(&format!("stock check: {look} ({moves} moves), since the stock was there"), since.elapsed().as_secs_f64());
    };
    let sure = match (made.last(), done) {
        (Some((_, ops)), Some(d)) if !doubtful.is_empty() || !over.is_empty() => {
            let run = SetupRun { setup, operations: ops.iter().map(|(t, tool, _)| OperationRun { toolpath: t, tool }).collect() };
            let runs = earlier.unwrap_or_default();
            let mut before = cam_sim::Earlier::new(&runs);
            let proud = solids.iter().map(|r| r.proud).fold(0.0, f64::max);
            let cell = d.end.dexels.cell();
            // A body stock's columns end within a hundredth of a cell of its solid.
            let inside = SURE_INSIDE + proud + if solids.is_empty() { 0.0 } else { cell / 100.0 };
            // Stopped or not made: the lines stay "may touch", the safe side.
            let mut hits = cam_sim::sure_hits(&mut before, &run, &bodies, cell, inside, &doubtful, cancel).ok().flatten().unwrap_or_default();
            clock.lap("near hits looked at again");
            said("near hits looked at again", &doubtful, looks);
            // The moves it is not certain of, with smaller cells just where they pass: a tool .030
            // in into a side can stand between two rows of a big plate's cells (Verify Vera,
            // 2026-12-24).
            let mut left = doubtful.clone();
            for (op, events) in &hits {
                if let Some(moves) = left.get_mut(op) {
                    moves.retain(|m| events.iter().all(|e| e.move_index != *m));
                }
            }
            left.retain(|_, moves| !moves.is_empty());
            if !left.is_empty() && !cancel() {
                let look = cam_sim::sure_hits_closer(&mut before, &run, &bodies, cell, inside, &left, cancel);
                for (op, events) in look.ok().flatten().unwrap_or_default() {
                    match hits.iter_mut().find(|(o, _)| *o == op) {
                        Some((_, all)) => all.extend(events),
                        None => hits.push((op, events)),
                    }
                }
                said("near hits looked at closer", &left, looks);
            }
            if !over.is_empty() && inside <= RAPID_DRAWN_IN && !cancel() {
                let look = cam_sim::sure_hits_at_rapids(&mut before, &run, &bodies, cell, inside, &over, cancel);
                at_rapids = look.ok().flatten().unwrap_or_default();
                said("rapids beside a wall looked at closest", &over, looks);
            }
            hits
        }
        _ => Vec::new(),
    };
    clock.lap("near hits looked at closer");
    // Only where the spindle comes down that far is there anything to say of it.
    let mut turned: Vec<String> = Vec::new();
    let low: Vec<String> = match (made.last(), done) {
        (Some((_, ops)), Some(d)) => {
            let below = |t: &Toolpath, tool: &Tool| {
                cam_sim::spindle_comes_below((&d.end.frame, d.first), &setup.wcs, t, tool, &cam_sim::SimOptions::default())
            };
            let mut low = Vec::new();
            // (With no holder on the tool how low it comes isn't known, so that isn't said of it.)
            let plain = no_spindle(m, setup).is_some();
            for (t, tool, op) in ops.iter().filter(|(_, tool, _)| !(plain && no_holder(tool))) {
                let at = below(t, tool).unwrap_or_default();
                if at.below {
                    low.push(name_of(setup, op));
                    if !at.square {
                        turned.push(name_of(setup, op));
                    }
                }
            }
            low
        }
        _ => Vec::new(),
    };
    let guessed = spindle_said(m, setup, &low, &turned, &mut out);
    for (op, toolpath) in own {
        let name = name_of(setup, op);
        let Some(record) = done.and_then(|d| d.operations.iter().find(|o| o.operation == *op)) else {
            if stock.complete && !own_not_run && ran.contains(&op.as_str()) {
                out.unchecked.push(format!("{name} was not simulated against the stock"));
            }
            continue;
        };
        let report = match &record.report {
            Ok(r) => r,
            // A probe cuts nothing: its moves are named once for the setup, with the part check's
            // notes (`manufacture_output::probe_note`), and leave the rest of the stock checked.
            Err(_) if setup.operations.iter().any(|o| o.id == *op && super::manufacture_toolpath::is_probing(o)) => continue,
            Err(e) => {
                out.unchecked.push(format!("{name} could not be simulated against the stock: {e}"));
                continue;
            }
        };
        let edge = margin(done.map_or(0.0, |d| d.end.dexels.cell()));
        // The tool reaching only the thin layer the stock check keeps along cuts already made
        // (the eroded tool cleared everything, and every column it met is in a cut's skin):
        // that layer is the check's own extra material, so it is said in one plain note per
        // operation, not a warning (Iggy, 2026-12-19: the big plate's Steep and Shallow still listed
        // 1000 moves at about 0.333 mm). Within the erosion but in stock no cut has touched, or
        // within the margin of the check's cells, "may touch" lines are folded into one line per
        // operation, each move still marked (Verify Vera, 2026-12-10 and 12-19).
        let mut thin: Vec<(usize, bool)> = Vec::new();
        let mut may_touch: Vec<(SimulationIssue, bool)> = Vec::new();
        let sure = sure.iter().find(|(o, _)| o == op).map(|(_, events)| events.as_slice()).unwrap_or_default();
        // With no holder the spindle was taken to start at the tool's stick-out, lower than it can be:
        // clear there it is clear, and else how low it comes isn't known.
        let tool = made.last().and_then(|(_, ops)| ops.iter().find(|(_, _, o)| o == op)).map(|(_, tool, _)| *tool);
        let bare = tool.is_some_and(no_holder);
        // The words and the kind of one: a shank driven into stock is a hit, else it only rubs. `sure`:
        // it is deeper in than the check can tell.
        let said = |e: &cam_sim::SimEvent, sure: bool| {
            let mut issue = super::manufacture_output::issue_of(op, &name, e, units);
            if issue.kind == super::manufacture_output::SHANK_RUBS && tool.is_none_or(|t| shank_driven_in(toolpath, t, e, sure)) {
                issue.kind = super::manufacture_output::SHANK_HITS.into();
                issue.message = issue.message.replace("the shank rubs material", "the shank is driven into material");
            }
            issue
        };
        if !bare {
            let holder = |e: &cam_sim::SimEvent| {
                use cam_sim::{EventKind as K, ToolPart as P};
                matches!(e.kind, K::RapidIntoStock { part: P::Holder | P::Spindle } | K::StockCollision { part: P::Holder | P::Spindle })
            };
            // (Moves left out were not looked at: what they need isn't known.)
            let shortest = report.stick_out.filter(|_| report.left_out.is_empty());
            out.stick_outs.push((op.clone(), super::manufacture_stick_out::Found { shortest, hits: report.events.iter().any(holder) }));
        }
        if bare && report.events.iter().any(of_spindle) {
            out.unchecked.push(format!("{name}{}", super::manufacture_said_once::BARE_STOCK));
        }
        let found_at_rapid = |op: &str, e: &cam_sim::SimEvent| {
            let (_, hits) = at_rapids.hits.iter().find(|(o, _)| o == op)?;
            hits.iter().find(|h| h.move_index == e.move_index && h.kind == e.kind && h.aside.is_some())
        };
        for e in report.events.iter().filter(|e| !(bare && of_spindle(e))) {
            // One the second look is certain of is a plain hit, at the depth that look found.
            if let Some(hit) = sure.iter().find(|h| h.move_index == e.move_index && h.kind == e.kind)
                && doubtful.get(op).is_some_and(|m| m.contains(&e.move_index))
                && in_doubt(e, edge)
            {
                out.issues.push(said(hit, true));
                continue;
            }
            // So is a rapid over the skin whose own look found stock in its way: what it is in by there
            // is certain, and the check's own reading has the skin in it.
            if rapid_over_the_skin(e, edge)
                && let Some(hit) = found_at_rapid(op, e)
            {
                out.issues.push(super::manufacture_output::issue_of(op, &name, hit, units));
                continue;
            }
            // One in doubt is said by how much of the stock's height it goes through, as its margin is.
            // Where it is its reach in from a side that is in doubt, that reach is what is said.
            // A rapid over the skin with nothing in it: any hit of that move keeps it red.
            let not_there = rapid_over_the_skin(e, edge)
                && at_rapids.through.contains(op)
                && at_rapids.cell <= RAPID_SEEN
                && !at_rapids.hits.iter().any(|(o, hits)| o == op && hits.iter().any(|h| h.move_index == e.move_index));
            let by_the_side = not_there || !e.within_erosion && e.depth > edge && in_by_the_skin(e, edge);
            let e = &cam_sim::SimEvent { aside: e.aside.filter(|_| by_the_side || !in_doubt(e, edge)), ..*e };
            let unsure = by_the_side && (not_there || in_doubt(e, edge)) || e.depth.is_finite() && e.depth <= edge;
            let mut issue = said(e, !unsure);
            if holds(&issue.kind) && e.within_erosion && (e.in_cut_skin || (earlier_known && e.in_earlier_cut_skin)) {
                thin.push((e.move_index, issue.rapid));
            } else if holds(&issue.kind) && e.within_erosion {
                // The depth is how much of the kept skin the tool runs through (up a wall it cut,
                // the wall's height), not how far into real material: Bill read "3.000 mm deep
                // (... 0.407 mm margin)" as a contradiction. Say what it is instead.
                let deep = format!(", {} deep", length_words(e.depth, units));
                let head = issue.message.strip_suffix(deep.as_str()).unwrap_or(&issue.message).to_string();
                issue.message = format!(
                    "{head} (may touch: it is beside stock the check can't tell from uncut, no further in than the stock check can measure (about {}))",
                    length_words(edge, units)
                );
                issue.may_touch = true;
                may_touch.push((issue, true));
            } else if holds(&issue.kind) && unsure {
                issue.message = format!("{} (may touch: within the stock check's {} margin)", issue.message, length_words(edge, units));
                issue.may_touch = true;
                may_touch.push((issue, false));
            } else {
                if guessed && of_spindle(e) {
                    issue.message += " (the spindle's size is a guess, not measured)";
                }
                out.issues.push(issue);
            }
        }
        // One its own making already says comes straight down has that line.
        if !toolpath.findings.iter().any(|f| matches!(f.kind, FindingKind::StraightIntoStock { .. })) {
            out.issues.extend(super::manufacture_output::plunge_issue(op, &name, &report.plunges, units));
        }
        if let Some(note) = thin_layer_note(&name, &thin, report.truncated, edge, units) {
            out.details.push(note);
        }
        // Each kind in its own line: stock no cut has reached, then within the cells' margin
        // (Verify Vera, 2026-12-20: a mixed line took the margin lines' depths as a length).
        // A rapid's apart from those at feed, so one that may touch is never behind a rub that may
        // (Verify Vera, 2026-12-23).
        let (rapids, feeds): (Vec<_>, Vec<_>) = may_touch.into_iter().partition(|(i, _)| i.rapid);
        // And the shank's apart from the holder's, as they are of another color.
        let (shank, feeds): (Vec<_>, Vec<_>) = feeds.into_iter().partition(|(i, _)| i.kind == super::manufacture_output::SHANK_RUBS);
        let mut kinds = Vec::with_capacity(6);
        for lines in [rapids, feeds, shank] {
            let (uncut, margin_only): (Vec<_>, Vec<_>) = lines.into_iter().partition(|(_, u)| *u);
            kinds.extend([uncut, margin_only]);
        }
        for lines in kinds {
            if let Some(folded) = fold_may_touch(&name, lines, report.truncated, edge, units) {
                out.issues.push(folded);
            }
        }
        // A shank no wider than the cut brushing the skin this operation's own cuts left: counted
        // in a plain note, not a problem (Verify Vera, 2026-12-10).
        if !report.skin_brushes.is_empty() {
            let n = report.skin_brushes.len();
            let deepest = report.skin_brushes.iter().map(|b| b.depth).fold(0.0, f64::max);
            out.details.push(format!(
                "{name}: the shank brushes the in-process stock's safety skin on {n} feed move{} (at most {} deep), not counted",
                if n == 1 { "" } else { "s" },
                length_words(deepest, units)
            ));
        }
        // Red, not a plain note: the ones not listed may be real hits (Verify Vera, 2026-12-23).
        // Only a list's end that is all skin of cuts already made is none: the note above has those.
        let in_skin = |e: &cam_sim::SimEvent| e.within_erosion && (e.in_cut_skin || (earlier_known && e.in_earlier_cut_skin));
        let skin = if earlier_known { report.unlisted.in_any_cut_skin } else { report.unlisted.in_cut_skin };
        let hits: Vec<_> = report
            .events
            .iter()
            .filter(|e| !in_skin(e) && !(bare && of_spindle(e)))
            .map(|e| {
                let proven = sure.iter().find(|h| h.move_index == e.move_index && h.kind == e.kind);
                let proven = proven.or_else(|| found_at_rapid(op, e).filter(|_| rapid_over_the_skin(e, edge)));
                (e.move_index, proven.map(cam_sim::SimEvent::how_deep).or_else(|| (!in_doubt(e, edge)).then(|| e.how_deep())))
            })
            .collect();
        out.unchecked.extend(unlisted_line(&name, &hits, report.unlisted.all - skin.min(report.unlisted.all), edge, units));
        // Moves the simulation could not follow: not checked against the stock.
        let left_out = super::manufacture_part_check::left_out_words(&report.left_out);
        out.unchecked.extend(left_out.into_iter().map(|w| format!("{name}, against the stock: {w}")));
    }
    clock.lap("problems worded");
    clock.report();
    out
}

/// How far into stock from the side a shank only rubs, mm (.020 in): past that it is a hit.
const SHANK_RUBS_TO: f64 = 0.508;

/// Whether `tool`'s shank is driven into stock by the feed move of `e`, not only rubbing it: more
/// than [`SHANK_RUBS_TO`] into it, or a shank or neck wider than the flutes coming down onto it.
/// One no deeper than the check can tell, not `sure`, is not known to be that deep.
fn shank_driven_in(toolpath: &Toolpath, tool: &Tool, e: &cam_sim::SimEvent, sure: bool) -> bool {
    if sure && !e.within_erosion && e.how_deep() > SHANK_RUBS_TO {
        return true;
    }
    let narrows = tool.kind == ToolKind::DovetailMill;
    let taper = if narrows { 0.0 } else { tool.taper_angle.unwrap_or(0.0) };
    let flutes = tool.diameter + 2.0 * tool.flute_length * taper.det_tan();
    let shaft = tool.shaft.iter().flat_map(|s| [s.lower_diameter, s.upper_diameter]);
    if !shaft.chain(tool.neck_diameter).chain([tool.shaft_diameter]).any(|d| d > flutes + 1e-3) {
        return false;
    }
    let Some(at) = toolpath.moves.get(e.move_index) else { return true };
    if matches!(at.kind, MoveKind::Cycle { .. }) {
        return true;
    }
    let Some(from) = toolpath.moves[..e.move_index].iter().rev().find(|m| !m.kind.is_marker()) else { return true };
    let d = [0, 1, 2].map(|k| at.to[k] - from.to[k]);
    let down = -(d[0] * at.axis[0] + d[1] * at.axis[1] + d[2] * at.axis[2]);
    let whole = d[0] * d[0] + d[1] * d[1] + d[2] * d[2];
    // Steeper than halfway it comes down onto what is under it. On a slope or round a helix it does
    // where the stock reaches under it no less than it stands up; else it runs along a wall.
    let steep = matches!(at.kind, MoveKind::Linear) && 2.0 * down * down >= whole;
    down > 1e-6 && (steep || e.aside.is_none())
}

/// Whether a tool has no holder to say how far over it the spindle starts.
pub(crate) fn no_holder(tool: &Tool) -> bool {
    tool.holder.as_ref().is_none_or(|h| h.segments.is_empty())
}

/// Why `setup` has no spindle to check: no machine is picked, or none has said what shape its
/// spindle is. A plain note where it could matter, not a problem on every setup of that machine.
pub(crate) fn no_spindle(m: &Manufacture, setup: &Setup) -> Option<String> {
    let Some(machine) = setup.machine.as_deref().and_then(|id| m.machines.iter().find(|x| x.id == id)) else {
        return Some("no machine is picked, so the machine's spindle is not checked".into());
    };
    let none = solidcraft_cam_kinematics::spindle_bodies(machine).is_empty();
    none.then(|| format!("the {} has no spindle shape, so its spindle is not checked", machine.name))
}

/// What the check never looks at, after the machine's name.
pub(crate) const NOZZLES: &str = "'s coolant nozzles";

/// Says where the machine's spindle was not checked against the stock, and what its size rests on:
/// nothing where it stays over the stock (`low` names the toolpaths in which it does not, `turned`
/// those of them on a tilted tool). Whether that size is a guess.
fn spindle_said(m: &Manufacture, setup: &Setup, low: &[String], turned: &[String], out: &mut StockCheck) -> bool {
    if let Some(why) = no_spindle(m, setup) {
        if !low.is_empty() {
            out.notes.push(format!("{why}{}{}", super::manufacture_said_once::LOW_IN_STOCK, low.join(", ")));
        }
        return false;
    }
    let machine = setup.machine.as_deref().and_then(|id| m.machines.iter().find(|x| x.id == id));
    let fixtures = !setup.workholding.is_empty() || !setup.fixture_bodies.is_empty();
    // A fixture may stand higher than the stock: a machine picked whose spindle can't be checked
    // against it is said all the same.
    if let Some(Err(why)) = machine.filter(|_| fixtures).map(spindle_of) {
        let stock = if low.is_empty() { String::new() } else { format!(" or the stock, and it comes lower than its top in {}", low.join(", ")) };
        out.unchecked.push(format!("{why}, so it is not checked against the fixtures{stock}"));
        return false;
    }
    if low.is_empty() {
        return false;
    }
    let Some(machine) = machine else { return false };
    match spindle_of(machine) {
        Err(why) => {
            out.unchecked.push(format!("{why}, so it is not checked against the stock, and it comes lower than its top in {}", low.join(", ")));
            false
        }
        Ok((shape, guess)) => {
            if guess {
                out.details.push(format!("the size of the {}'s spindle and head is a guess, not measured", machine.name));
            }
            if !shape.boxes.is_empty() && !turned.is_empty() {
                out.unchecked.push(format!(
                    "which way the {}'s head stands over the stock isn't known in {}, so only the round that fits inside it is checked there, not its corners",
                    machine.name,
                    turned.join(", ")
                ));
            }
            out.details.push(format!("the {}{NOZZLES}, and anything else hung beside its spindle, are not checked", machine.name));
            guess
        }
    }
}

/// One operation's moves that reach only the thin layer the stock check keeps along cuts already
/// made (move indices in order, and whether each is a rapid), in one plain note: how many, the first
/// move, the first rapid, and how close is too close for the check to tell. `None` for none. With
/// `more` the check's list was full, and these are what it leaves out first: at least so many. How much of the layer the tool runs through is not
/// said: up a wall it cut, that is the wall's height, and Bill read "at most 1.0000 in deep, not
/// counted" as a real hit passed over (2026-12-24).
pub(crate) fn thin_layer_note(name: &str, moves: &[(usize, bool)], more: bool, edge: f64, units: impl Into<SheetUnits>) -> Option<String> {
    let units = units.into();
    let (first, _) = moves.first()?;
    let n = moves.len();
    let least = if more { "at least " } else { "" };
    let mut rapids = moves.iter().filter(|(_, rapid)| *rapid).map(|(m, _)| m + 1);
    let rapid = rapids.next().map_or_else(String::new, |at| format!(" ({least}{} of them rapid, from move {at})", rapids.count() + 1));
    Some(format!(
        "{name}: on {least}{n} move{}, from move {}{rapid}, the tool runs along a wall or floor already cut, closer than the stock check can measure (about {}). Not counted: a rub there could be no deeper than that",
        if n == 1 { "" } else { "s" },
        first + 1,
        length_words(edge, units)
    ))
}

/// What is said of one operation whose list of places in the stock was full, `rest` of them left
/// out: how many there are, and how deep the worst is and on which move. `hits` are the listed ones,
/// each its move and how deep it is, `None` where that is no deeper than the check can measure;
/// the deepest of all is always among them ([`cam_sim::SimReport::events`]). `None` with none left
/// out.
pub(crate) fn unlisted_line(name: &str, hits: &[(usize, Option<f64>)], rest: usize, edge: f64, units: impl Into<SheetUnits>) -> Option<String> {
    let units = units.into();
    if rest == 0 {
        return None;
    }
    let Some((first, _)) = hits.first() else {
        return Some(format!("{name}: {rest} places where the tool may meet the stock are not listed, and how deep they are is not known"));
    };
    let deepest = hits.iter().filter_map(|(m, d)| Some((m, (*d)?))).reduce(|a, b| if b.1 > a.1 { b } else { a });
    let worst = match deepest {
        Some((m, d)) => format!("the deepest is {} deep, at move {}", length_words(d, units), m + 1),
        None => {
            format!("none is further in than the stock check can measure (about {}), the first is at move {}", length_words(edge, units), first + 1)
        }
    };
    Some(format!("{name}: {} places where the tool may meet the stock, {rest} of them not listed; {worst}", hits.len() + rest))
}

/// `lines`, one operation's "may touch" issues in move order, as one issue: the first move's,
/// with how many there are (at least, where the check's list was full: `more`) and the deepest, and every other move kept to be marked. Each line
/// says whether it is in stock no cut has reached (`true`: the tool cleared by the check's thin
/// layer, its depth how far it runs through that layer, not how far into the stock), else within
/// the margin of the check's cells; the caller folds each kind apart. Lines in stock no cut has reached are never called the check's
/// own extra material (Iggy, 2026-12-20: Bill read "at most ... mm deep" on the big plate's Steep and
/// Shallow rapids as a real depth).
pub(crate) fn fold_may_touch(
    name: &str,
    lines: Vec<(SimulationIssue, bool)>,
    more: bool,
    edge: f64,
    units: impl Into<SheetUnits>,
) -> Option<SimulationIssue> {
    let units = units.into();
    let uncut = lines.iter().any(|(_, u)| *u);
    // Said of the kind the line names only: a length along the move for stock no cut has
    // reached, a depth for the margin.
    let deepest = lines.iter().filter(|(_, u)| *u == uncut).filter_map(|(i, _)| i.depth).fold(0.0, f64::max);
    let mut lines = lines.into_iter().map(|(i, _)| i);
    let mut first = lines.next()?;
    first.may_touch = true;
    let rest: Vec<SimulationIssue> = lines.collect();
    // In stock no cut has reached, the figure is how far along the move the tool runs through the
    // layer, not a depth: the line carries none, so no panel shows it as "deep" (Bill on the big plate,
    // 2026-12-20: the detail line read "0.4099 in deep").
    let depth = (!uncut).then_some(deepest);
    if rest.is_empty() {
        if uncut {
            first.depth = None;
        }
        return Some(first);
    }
    let n = rest.len() + 1;
    // The check's list was full: there may be more.
    let least = if more { "at least " } else { "" };
    let from = first.move_index.map_or_else(String::new, |m| format!(", from move {}", m + 1));
    let (head, moves) = if first.rapid { (super::manufacture_output::RAPID, "rapid moves") } else { ("", "moves") };
    first.message = if uncut {
        format!(
            "{head}{name}: the tool may touch stock the check can't tell from uncut on {least}{n} {moves}{from}: it comes no further into it than the stock check can measure (about {}), along up to {} of a move",
            length_words(edge, units),
            length_words(deepest, units)
        )
    } else {
        format!(
            "{head}{name}: the tool may touch the stock on {least}{n} {moves}{from}, within the stock check's {} margin (the size of its cells), at most {} deep",
            length_words(edge, units),
            length_words(deepest, units)
        )
    };
    first.depth = depth;
    first.also_at = rest.iter().filter_map(|i| i.move_index).collect();
    Some(first)
}

fn name_of(setup: &Setup, op: &str) -> String {
    setup.operations.iter().find(|o| o.id == op).map_or_else(|| op.to_string(), |o| o.name.clone())
}
