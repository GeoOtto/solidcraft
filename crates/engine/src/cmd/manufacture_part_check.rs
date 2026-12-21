//! The generated toolpaths of a setup checked against the part and the setup's fixture bodies,
//! exactly (cam-sim's `check_part_on_cores` on cam-part's `PartSolid`), for Simulate and Post to show.
//! A strategy cuts a picked floor's outline without looking for material above it, so a floor
//! under an overhang, a lip or a T-slot would be cut through: this is what finds it.
//!
//! A gouge or a touch is data, never a refusal (George, 2026-12-06: a red warning in the Post
//! dialog with "Post anyway"). An operation that could not be checked is listed too, with why.

use std::sync::Arc;

use solidcraft_cam_part::{FacetSolid, PartSolid};
use solidcraft_cam_sim::{EventKind, Obstacle, ObstacleError, PartCheckOptions, check_part_on_cores};
use solidcraft_doc::manufacture::model::{MultiAxisStrategy, Operation, OperationKind, Passes, Setup, SetupFinding, Stock, Strategy, Toolpath};
use solidcraft_kernel_api::Vec3;

use super::manufacture_toolpath::{Frame, toolpath_frame};
use crate::{Result, Session};

/// Where a tool meets the part or a fixture, in one operation's toolpath.
#[derive(Clone, Debug, PartialEq)]
pub struct PartHit {
    pub operation: String,
    /// The move it happens on (index into the toolpath's moves).
    pub move_index: usize,
    /// `Gouge` (the flutes, grown by the stock to leave, in the part on a feed move),
    /// `PartCollision` (the shank or holder in the part, or the tool in it on a rapid) or
    /// `FixtureCollision`.
    pub kind: EventKind,
    /// How deep, mm.
    pub depth: f64,
    /// Where, in design coordinates.
    pub at: Vec3,
}

/// What checking a setup's toolpaths found.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PartCheck {
    pub hits: Vec<PartHit>,
    /// Operations not checked against the part at all, and why (their toolpath is still made):
    /// no part body, a part that could not be measured, an operation whose tool is gone.
    pub unchecked: Vec<(String, String)>,
    /// Operations checked against the part but not wholly, and what was left out: a named body
    /// not in the design, library fixtures, a check stopped partway, moves left out, hits past
    /// the list's end. Kept apart from `unchecked` so neither reads as the other (Vera on #439).
    /// An operation may be listed here and have hits too.
    pub partly: Vec<(String, String)>,
    /// The check stopped early when `cancel` said so: the operations after it are not checked.
    pub cancelled: bool,
    /// Operations whose cutting edges were not checked against the part on feed moves, because
    /// their strategy made the toolpath against the part itself ([`made_against_the_part`]);
    /// their holder, shank, rapids and fixtures were. Said as a plain note, not in red: George
    /// (2026-12-10) "We don't have to gouge check if we never gouge".
    pub made_against_part: Vec<String>,
}

/// Whether `op`'s toolpath comes from a strategy that drops the tool on the part itself (the 3D
/// roughing and finishing strategies), untouched by toolpath edits: its flutes cannot go into the
/// part deeper than the strategy's own tolerance, so Simulate and Post do not check them again on
/// feed moves. 2.5D and drilling are always checked: their heights and depths are typed or
/// picked, and a wrong one cuts into the part.
pub(crate) fn made_against_the_part(op: &Operation) -> bool {
    let st = match &op.kind {
        OperationKind::ThreeAxis(st) | OperationKind::Positional { strategy: st, .. } => st,
        OperationKind::MultiAxis(_) => return false,
    };
    let three_d = matches!(
        st,
        Strategy::Adaptive3d { .. } | Strategy::Parallel3d { .. } | Strategy::Scallop3d { .. } | Strategy::Pencil3d { .. } | Strategy::Contour3d { .. }
    );
    three_d && !op.edits.iter().any(|e| e.on)
}

/// A solid placed in a toolpath's frame: `inner` is in design coordinates, and `frame` maps the
/// toolpath's coordinates into the design. A rigid motion keeps every distance, so the inner
/// solid's answers stand as they are.
pub(crate) struct Framed<'a> {
    pub(crate) inner: &'a (dyn Obstacle + Sync),
    pub(crate) frame: Frame,
}

fn v(a: [f64; 3]) -> Vec3 {
    Vec3::new(a[0], a[1], a[2])
}

fn a(v: Vec3) -> [f64; 3] {
    [v.x, v.y, v.z]
}

impl Obstacle for Framed<'_> {
    fn signed_distance(&self, p: Vec3) -> std::result::Result<f64, ObstacleError> {
        self.inner.signed_distance(v(self.frame.point_out(a(p))))
    }

    fn signed_distance_over(&self, p: Vec3, want: f64) -> std::result::Result<f64, ObstacleError> {
        self.inner.signed_distance_over(v(self.frame.point_out(a(p))), want)
    }

    fn signed_distances(&self, points: &[Vec3]) -> std::result::Result<Vec<f64>, ObstacleError> {
        // Asked together, as the check asks: a part answers a batch with one set-up of the kernel.
        let out: Vec<Vec3> = points.iter().map(|&p| v(self.frame.point_out(a(p)))).collect();
        self.inner.signed_distances(&out)
    }

    fn box_bounds(&self, min: Vec3, max: Vec3) -> Option<std::result::Result<(f64, f64), ObstacleError>> {
        // The box, moved into the design, held in the axis-aligned box around it (the same box
        // when the frame turns by quarter turns): bounds over a box that holds it hold over it.
        let (mut lo, mut hi) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
        for i in 0..8 {
            let c = [if i & 1 == 0 { min.x } else { max.x }, if i & 2 == 0 { min.y } else { max.y }, if i & 4 == 0 { min.z } else { max.z }];
            let q = self.frame.point_out(c);
            for k in 0..3 {
                lo[k] = lo[k].min(q[k]);
                hi[k] = hi[k].max(q[k]);
            }
        }
        self.inner.box_bounds(v(lo), v(hi))
    }

    fn bounds(&self) -> (Vec3, Vec3) {
        let (lo, hi) = self.inner.bounds();
        let mut min = [f64::INFINITY; 3];
        let mut max = [f64::NEG_INFINITY; 3];
        for i in 0..8 {
            let c = [if i & 1 == 0 { lo.x } else { hi.x }, if i & 2 == 0 { lo.y } else { hi.y }, if i & 4 == 0 { lo.z } else { hi.z }];
            let q = self.frame.point_in(c);
            for k in 0..3 {
                min[k] = min[k].min(q[k]);
                max[k] = max[k].max(q[k]);
            }
        }
        (v(min), v(max))
    }

    fn min_over_disc(&self, center: Vec3, normal: Vec3, radius: f64) -> Option<std::result::Result<f64, ObstacleError>> {
        self.inner.min_over_disc(v(self.frame.point_out(a(center))), v(self.frame.dir_out(a(normal))), radius)
    }

    fn misses_cylinder(&self, base: Vec3, axis: Vec3, h0: f64, h1: f64, radius: f64) -> Option<std::result::Result<bool, ObstacleError>> {
        self.inner.misses_cylinder(v(self.frame.point_out(a(base))), v(self.frame.dir_out(a(axis))), h0, h1, radius)
    }
}

/// The stock an operation leaves (radial, axial), mm, from its passes; none for a strategy
/// without passes. Negative stock (a finishing pass cut a little under size) is kept: cam-sim
/// grows the flutes by it, so a wall cut on purpose is not a gouge.
pub(crate) fn stock_to_leave(op: &Operation) -> (f64, f64) {
    fn strategy_passes(st: &Strategy) -> Option<&Passes> {
        match st {
            Strategy::Face { passes }
            | Strategy::Contour2d { passes, .. }
            | Strategy::Pocket2d { passes, .. }
            | Strategy::Adaptive2d { passes, .. }
            | Strategy::Slot { passes, .. }
            | Strategy::Adaptive3d { passes, .. }
            | Strategy::Bore { passes, .. }
            | Strategy::Trace { passes, .. } => Some(passes),
            Strategy::Chamfer2d { .. }
            | Strategy::Drill { .. }
            | Strategy::ThreadMill { .. }
            | Strategy::Parallel3d { .. }
            | Strategy::Scallop3d { .. }
            | Strategy::Pencil3d { .. }
            | Strategy::Contour3d { .. }
            | Strategy::SteepShallow3d { .. }
            | Strategy::Scribe { .. }
            | Strategy::DovetailFlanks { .. }
            | Strategy::Engrave(_)
            | Strategy::Probe(_)
            | Strategy::ManualNc(_)
            | Strategy::Locked(_) => None,
        }
    }
    let passes = match &op.kind {
        OperationKind::ThreeAxis(st) | OperationKind::Positional { strategy: st, .. } => strategy_passes(st),
        OperationKind::MultiAxis(MultiAxisStrategy::Swarf { passes, .. }) => Some(passes),
        OperationKind::MultiAxis(MultiAxisStrategy::MultiAxisContour { .. } | MultiAxisStrategy::Flow { .. } | MultiAxisStrategy::Locked(_)) => None,
    };
    let finite = |x: f64| if x.is_finite() { x } else { 0.0 };
    passes.map_or((0.0, 0.0), |p| (finite(p.radial_stock_to_leave), finite(p.axial_stock_to_leave)))
}

/// What every operation of setup `su` carries as not checked for its fixtures, beyond the
/// library fixtures themselves: a template's fixture the library did not have or named twice
/// (said until the finding is cleared), and a second fixture placed on the same stock as
/// another (it stands somewhere on the table that nothing has checked).
pub(crate) fn workholding_notes(su: &Setup) -> Vec<String> {
    let mut notes = Vec::new();
    for f in &su.findings {
        match f {
            SetupFinding::FixtureMissing { fixture } => {
                notes.push(format!("fixture {fixture} is not in the fixture library, so nothing checks the stock against it"))
            }
            SetupFinding::FixtureTwiceInTemplate { fixture } => {
                notes.push(format!("the setup's template named fixture {fixture} twice; the second was left out, so nothing checks against it"))
            }
            _ => {}
        }
    }
    if let Ok(placed) = solidcraft_cam_fixture::place(&su.workholding, &su.stock, None) {
        for f in &placed.findings {
            if let SetupFinding::StockHeldTwice { fixture, first } = f {
                notes.push(format!("fixture {fixture} is placed on the same stock as {first}: give it its place on the table, so it can be checked"));
            }
        }
    }
    notes
}

/// The setup's library fixtures (`Setup::workholding`) as solids in design coordinates, for the
/// check, and a note for each that could not be read. Each body the setup places is read from the
/// design where the setup shows it there (`Setup::fixture_links`, placed by
/// `cam.setup.fixtures_in_design`), so a linked fixture is checked where the design has it; a body
/// the design does not show (never placed, or hidden) is read from the fixture library where the
/// setup puts it (`fixture_solids`, what Generate keeps out of). A vise's parallels come from the
/// placement.
fn library_fixtures(s: &Session, st: &solidcraft_doc::ModelState, su: &Setup, cancel: &dyn Fn() -> bool) -> (Vec<solidcraft_kernel::Body>, Vec<String>) {
    let mut bodies = Vec::new();
    let mut notes = Vec::new();
    if su.workholding.is_empty() {
        return (bodies, notes);
    }
    // The design's bodies of each fixture's placements: (use, source body name, world name).
    let hidden = &s.doc.visibility.hidden_bodies;
    let mut in_design: Vec<(&str, String, String)> = Vec::new();
    if su.fixture_links.iter().any(|l| !l.occurrences.is_empty()) {
        for (world, source, _, path, _) in s.placed_document().body_frames_with_source(&s.model.state()) {
            if hidden.contains(&world) {
                continue;
            }
            if let Some(link) = su.fixture_links.iter().find(|l| path.iter().any(|o| l.occurrences.contains(o))) {
                in_design.push((link.use_id.as_str(), source, world));
            }
        }
    }
    let take = |world: &str, bodies: &mut Vec<solidcraft_kernel::Body>| -> bool {
        match st.body(world) {
            Some(b) => {
                bodies.push(b.body.clone());
                true
            }
            None => false,
        }
    };
    let folder = s.cam_fixture_folder.as_deref().map(std::path::Path::new);
    let stock_box = match &su.stock {
        Stock::Body { .. } | Stock::FromSetup { .. } => super::manufacture::stock_box("cam.simulate", s, &su.wcs, &su.stock, 0).ok(),
        _ => None,
    };
    let to_design = super::manufacture_fixture_view::wcs_to_design(&su.wcs);
    let solids = match super::manufacture_fixture_solids::fixture_solids(su, folder, stock_box, cancel) {
        Ok(solids) => solids,
        Err(why) => {
            for u in &su.workholding {
                let mut shown = false;
                for (_, _, world) in in_design.iter().filter(|(id, _, _)| *id == u.use_id()) {
                    shown |= take(world, &mut bodies);
                }
                if !shown {
                    notes.push(format!("fixture {} was not checked: {why}", u.use_id()));
                }
            }
            return (bodies, notes);
        }
    };
    for f in &solids.solids {
        let mut shown = false;
        for (_, _, world) in in_design.iter().filter(|(id, source, _)| *id == f.fixture && *source == f.body) {
            shown |= take(world, &mut bodies);
        }
        if shown {
            continue;
        }
        match solidcraft_kernel::transform_matrix(&f.solid, to_design) {
            Ok(b) => bodies.push(b),
            Err(e) => notes.push(format!("fixture {} was not checked: its body {} could not be placed ({e})", f.fixture, f.body)),
        }
    }
    for p in &solids.parallels {
        let v = |a: [f64; 3]| Vec3::new(a[0], a[1], a[2]);
        match solidcraft_kernel::box_solid(v(p.min), v(p.max)).and_then(|b| solidcraft_kernel::transform_matrix(&b, to_design)) {
            Ok(b) => bodies.push(b),
            Err(e) => notes.push(format!("the parallels in fixture {} were not checked: {e}", p.fixture)),
        }
    }
    // A fixture whose library model could not be read is still checked where the design shows it.
    for u in &solids.unchecked {
        let mut shown = false;
        for (_, _, world) in in_design.iter().filter(|(id, _, _)| *id == u.fixture) {
            shown |= take(world, &mut bodies);
        }
        if !shown {
            notes.push(format!("fixture {} was not checked: {}", u.fixture, u.reason));
        }
    }
    (bodies, notes)
}

/// Checks `toolpaths` (setup `setup`'s, as [`super::manufacture_toolpath::setup_toolpaths`] gives
/// them) against the setup's part bodies and fixture bodies. `cancel` is asked before each
/// operation and often while one is checked; once it says true the operation it stopped in and
/// the rest are left unchecked and `cancelled` is set.
///
/// # Errors
/// Only for an unknown setup or a design that cannot be read; anything about one operation is
/// in the answer.
pub fn part_gouges(s: &Session, setup: &str, toolpaths: &[(String, Arc<Toolpath>)], cancel: &dyn Fn() -> bool) -> Result<PartCheck> {
    part_gouges_watched(s, setup, toolpaths, cancel, &|_| {}, false)
}

/// [`part_gouges`], telling `started` the index (into `toolpaths`) of each operation as its
/// check starts: once per toolpath, in order, for a progress line. `every` checks the flutes of
/// an operation made against the part too (the Preferences switch), which is slow on a big 3D
/// finish.
///
/// # Errors
/// As [`part_gouges`].
pub fn part_gouges_watched(
    s: &Session,
    setup: &str,
    toolpaths: &[(String, Arc<Toolpath>)],
    cancel: &dyn Fn() -> bool,
    started: &dyn Fn(usize),
    every: bool,
) -> Result<PartCheck> {
    let base = PartCheckOptions { flutes_on_feeds: every, ..gouges_only() };
    check_inner(s, setup, toolpaths, cancel, started, &base)
}

/// The check Simulate and Post run: only whether the tool goes into the part or a fixture deeper
/// than the tolerance. No move's clearance is measured (nothing here reads it), so a pose whose
/// tool box clears the solids is passed over and a search stops once nothing can go deeper; the
/// gouges and collisions found are the same (George, 2026-12-09: "i havent gotten the
/// simulation to finish once").
fn gouges_only() -> PartCheckOptions {
    let base = PartCheckOptions::default();
    PartCheckOptions { clearance_limit: base.tolerance, ..base }
}

/// [`part_gouges`] with the search's fineness given (`base`; each operation's stock to leave is
/// put in it).
#[cfg(test)]
pub(crate) fn check_with(
    s: &Session,
    setup: &str,
    toolpaths: &[(String, Arc<Toolpath>)],
    cancel: &dyn Fn() -> bool,
    base: &PartCheckOptions,
) -> Result<PartCheck> {
    check_inner(s, setup, toolpaths, cancel, &|_| {}, base)
}

fn check_inner(
    s: &Session,
    setup: &str,
    toolpaths: &[(String, Arc<Toolpath>)],
    cancel: &dyn Fn() -> bool,
    started: &dyn Fn(usize),
    base: &PartCheckOptions,
) -> Result<PartCheck> {
    const CMD: &str = "cam.post";
    let su = s.doc.manufacture.setup(setup).ok_or_else(|| crate::params::bad(CMD, format!("no setup {setup:?}")))?;
    let st = s.world_state()?;
    let mut out = PartCheck::default();
    // Every named body that is not in the design is said, never skipped quietly: an operation
    // checked against fewer bodies than the setup names must not read as clear.
    let missing: Vec<String> = su.part_bodies.iter().chain(&su.fixture_bodies).filter(|n| st.body(n).is_none()).cloned().collect();
    // Measured on facets within a small share of the check's tolerance (George, 2026-12-08:
    // facets within tolerance for everything), the exact bodies asked only where a gouge may be:
    // on the exact bodies alone a 3D Adaptive along a plate's walls never finished (2026-12-09).
    // Bodies whose facets do not close are measured exactly, as before.
    let solid = |bodies: Vec<solidcraft_kernel::Body>| -> std::result::Result<Option<Box<dyn Obstacle + Sync>>, String> {
        if bodies.is_empty() {
            return Ok(None);
        }
        let exact = PartSolid::new(bodies).map_err(|e| e.to_string())?;
        Ok(Some(match FacetSolid::from_part(exact, base.tolerance * FACET_SHARE, base.tolerance) {
            Ok(f) => Box::new(f),
            Err((exact, _why)) => exact,
        }))
    };
    let named = |names: &[String]| -> Vec<solidcraft_kernel::Body> { names.iter().filter_map(|n| st.body(n).map(|b| b.body.clone())).collect() };
    // The fixtures: the design's fixture bodies named in the setup, and its library fixtures
    // (vises, plates) where the setup places them: what Generate keeps out of (Iggy 2026-12-21).
    let (library, library_notes) = library_fixtures(s, &st, su, cancel);
    let mut fixture_solids = named(&su.fixture_bodies);
    fixture_solids.extend(library);
    let (part, fixtures) = match (solid(named(&su.part_bodies)), solid(fixture_solids)) {
        (Ok(p), Ok(f)) => (p, f),
        (Err(e), _) | (_, Err(e)) => {
            out.unchecked = toolpaths.iter().map(|(op, _)| (op.clone(), format!("the part or fixtures could not be measured: {e}"))).collect();
            return Ok(out);
        }
    };
    let Some(part) = part else {
        out.unchecked = toolpaths.iter().map(|(op, _)| (op.clone(), "no part body to check against".to_string())).collect();
        return Ok(out);
    };
    // Notes every operation carries, though the rest of it is checked.
    let mut notes = Vec::new();
    if !missing.is_empty() {
        notes.push(format!("not in the design, so not checked: {}", missing.join(", ")));
    }
    // A library fixture that could not be read is said, never passed over quietly.
    notes.extend(library_notes);
    notes.extend(workholding_notes(su));
    let wcs = match Frame::of_wcs(&su.wcs) {
        Ok(f) => f,
        Err(e) => {
            out.unchecked = toolpaths.iter().map(|(op, _)| (op.clone(), e.clone())).collect();
            return Ok(out);
        }
    };
    for (k, (op_id, t)) in toolpaths.iter().enumerate() {
        started(k);
        if cancel() {
            out.cancelled = true;
            break;
        }
        let Some((si, oi)) = s.doc.manufacture.find_operation(op_id) else {
            out.unchecked.push((op_id.clone(), "the operation is gone".into()));
            continue;
        };
        let Some(op) = s.doc.manufacture.setups.get(si).and_then(|x| x.operations.get(oi)) else { continue };
        // A Manual NC entry cuts nothing and has no tool: nothing to check against the part.
        if solidcraft_doc::manufacture::is_manual_nc(op) {
            continue;
        }
        let Some(tool) = s.doc.manufacture.tool(&op.tool) else {
            out.unchecked.push((op_id.clone(), format!("its tool {:?} is not in the program", op.tool)));
            continue;
        };
        out.partly.extend(notes.iter().map(|n| (op_id.clone(), n.clone())));
        let frame = toolpath_frame(&wcs, t);
        let placed = Framed { inner: part.as_ref(), frame };
        let fixtures = fixtures.as_ref().map(|f| Framed { inner: f.as_ref(), frame });
        let (radial, axial) = stock_to_leave(op);
        // `base.flutes_on_feeds` on asks for every operation's flutes; off leaves out only those
        // of an operation made against the part.
        let trusted = !base.flutes_on_feeds && made_against_the_part(op);
        let options = PartCheckOptions {
            radial_stock_to_leave: radial,
            axial_stock_to_leave: axial,
            flutes_on_feeds: !trusted,
            ..base.clone()
        };
        // Spread over every core (George's plate sat 15 minutes on one): the same report as one core.
        match check_part_on_cores(
            t,
            tool,
            Some(&placed as &(dyn Obstacle + Sync)),
            fixtures.as_ref().map(|f| f as &(dyn Obstacle + Sync)),
            &options,
            cancel,
        ) {
            Ok(report) if report.cancelled => {
                // Stopped inside this operation: what it found so far is not the whole answer,
                // so the operation reads as not checked (a post holds on it).
                out.partly.push((op_id.clone(), "the part check was stopped partway through this operation".into()));
                out.cancelled = true;
                break;
            }
            Ok(report) => {
                if trusted {
                    out.made_against_part.push(op_id.clone());
                }
                for e in report.events {
                    if matches!(e.kind, EventKind::Gouge | EventKind::PartCollision { .. } | EventKind::FixtureCollision { .. }) {
                        out.hits.push(PartHit {
                            operation: op_id.clone(),
                            move_index: e.move_index,
                            kind: e.kind,
                            depth: e.depth,
                            at: v(frame.point_out(e.at)),
                        });
                    }
                }
                if report.truncated {
                    out.partly.push((op_id.clone(), "too many hits to list: only the first are shown".into()));
                }
                // Moves the check could not follow or measure: said, never read as clear.
                out.partly.extend(left_out_words(&report.left_out).into_iter().map(|w| (op_id.clone(), w)));
            }
            Err(e) => out.unchecked.push((op_id.clone(), e.to_string())),
        }
    }
    Ok(out)
}

/// The share of the check's tolerance the part's facets may stand off its faces: a value on the
/// facets is at most 2 × (this × tolerance + the body's tolerance) below the true one, so a
/// wall touched at the stock to leave stays clear of the tolerance and needs no exact measure.
const FACET_SHARE: f64 = 0.125;

/// The most moves left out that are each named; the rest are counted.
const LEFT_OUT_NAMED: usize = 10;

/// Moves a check or a simulation could not follow, in shop words: one line per move (counted from
/// 1, as the program's lines are read), the first [`LEFT_OUT_NAMED`], then how many more.
pub(crate) fn left_out_words(left_out: &[solidcraft_cam_sim::MoveLeftOut]) -> Vec<String> {
    let mut out: Vec<String> =
        left_out.iter().take(LEFT_OUT_NAMED).map(|l| format!("move {} was not checked: {}", l.move_index + 1, l.why)).collect();
    if left_out.len() > LEFT_OUT_NAMED {
        out.push(format!("{} more moves were not checked", left_out.len() - LEFT_OUT_NAMED));
    }
    out
}

#[cfg(test)]
#[path = "manufacture_part_check_tests.rs"]
mod tests;
