//! The generated toolpaths of a setup checked against the part and the setup's fixture bodies,
//! exactly (cam-sim's `check_part_on_cores` on cam-part's `PartSolid`), for Simulate and Post to show.
//! A strategy cuts a picked floor's outline without looking for material above it, so a floor
//! under an overhang, a lip or a T-slot would be cut through: this is what finds it.
//!
//! A gouge or a touch is data, never a refusal (George, 2026-12-06: a red warning in the Post
//! dialog with "Post anyway"). An operation that could not be checked is listed too, with why.

use std::sync::Arc;

use solidcraft_cam_part::{FacetSolid, PartSolid};
use solidcraft_cam_sim::{EventKind, Less, Obstacle, ObstacleError, PartCheckOptions, check_part_on_cores};
use solidcraft_doc::manufacture::model::{
    MoveKind, MultiAxisStrategy, Operation, OperationKind, Passes, Setup, SetupFinding, Strategy, Toolpath, Visit,
};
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
    /// Where in a setup cut in more than one vise (`Setup::runs`) it happens, as the shop says
    /// it: "in vise-2 (G55)", or "on the way from vise (G54) to vise-2 (G55)"; `None` when the
    /// setup runs once.
    pub run: Option<String>,
    /// What other than the part or a fixture was met, in shop words: another run's stock
    /// ("the stock in vise-2 (G55)"). `None` for the part or a fixture.
    pub met: Option<String>,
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
    /// In a setup cut in several vises: the height (WCS Z, mm) the tool was checked going over
    /// at between vises, the lowest that clears every fixture, stock and pass top; the program
    /// itself goes up to machine Z home (`G53 Z0`), higher still (Verify Vera on plan #608).
    pub link_height: Option<f64>,
    /// The work offset `link_height` is measured in: the holding vise's ("G54").
    pub link_offset: Option<String>,
    /// Bodies whose model could not be made into facets, checked on their exact faces: slower, and
    /// beside a faulty face the kernel's one answer about a point's side is not held against
    /// another. Each named once, whatever the number of operations.
    pub on_exact_faces: Vec<String>,
}

/// The bodies to check against as one solid, and whether it is asked on its exact faces for want of
/// facets (a mesh body has no other faces than its own: nothing is wrong with it).
type Solid = (Box<dyn Obstacle + Sync>, bool);

/// Whether `op`'s toolpath comes from a strategy that drops the tool on the part itself (the 3D
/// roughing and finishing strategies), untouched by toolpath edits: its flutes cannot go into the
/// part deeper than the strategy's own tolerance, so Simulate and Post do not check them again on
/// feed moves. 2.5D and drilling are always checked: their heights and depths are typed or
/// picked, and a wrong one cuts into the part.
/// So is a toolpath made from bodies in place of the part: it never looked at the part itself.
pub(crate) fn made_against_the_part(op: &Operation) -> bool {
    let st = match &op.kind {
        OperationKind::ThreeAxis(st) | OperationKind::Positional { strategy: st, .. } => st,
        OperationKind::MultiAxis(_) => return false,
    };
    let three_d = matches!(
        st,
        Strategy::Adaptive3d { .. }
            | Strategy::Parallel3d { .. }
            | Strategy::Flow3d { .. }
            | Strategy::Blend3d { .. }
            | Strategy::Scallop3d { .. }
            | Strategy::Pencil3d { .. }
            | Strategy::Contour3d { .. }
    );
    let part_left_out = op.model.as_ref().is_some_and(|m| m.in_place);
    three_d && !part_left_out && !op.edits.iter().any(|e| e.on)
}

/// A solid placed in a toolpath's frame: `inner` is in design coordinates, and `frame` maps the
/// toolpath's coordinates into the design. A rigid motion keeps every distance, so the inner
/// solid's answers stand as they are.
pub(crate) struct Framed<'a> {
    pub(crate) inner: &'a (dyn Obstacle + Sync),
    pub(crate) frame: Frame,
}

/// `t` with its moves in its own frame and no more: what is asked of a solid brought into that frame
/// ([`Framed`]). cam-sim follows a toolpath that has a work plane out of it, into the setup's
/// coordinates, so a tilted one would be turned by its plane twice, and the tool looked for where it
/// never goes.
pub(crate) fn in_its_plane(t: &Toolpath) -> std::borrow::Cow<'_, Toolpath> {
    use std::borrow::Cow;
    if t.work_plane.is_none() { Cow::Borrowed(t) } else { Cow::Owned(Toolpath { work_plane: None, ..t.clone() }) }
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
            Strategy::Face { passes, .. }
            | Strategy::Contour2d { passes, .. }
            | Strategy::Pocket2d { passes, .. }
            | Strategy::Adaptive2d { passes, .. }
            | Strategy::Slot { passes, .. }
            | Strategy::Adaptive3d { passes, .. }
            | Strategy::Parallel3d { passes, .. }
            | Strategy::Flow3d { passes, .. }
            | Strategy::Blend3d { passes, .. }
            | Strategy::Scallop3d { passes, .. }
            | Strategy::Pencil3d { passes, .. }
            | Strategy::Contour3d { passes, .. }
            | Strategy::SteepShallow3d { passes, .. }
            | Strategy::Bore { passes, .. }
            | Strategy::Trace { passes, .. } => Some(passes),
            Strategy::Chamfer2d { .. }
            | Strategy::Drill { .. }
            | Strategy::ThreadMill { .. }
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
    let (mut radial, mut axial) = passes.map_or((0.0, 0.0), |p| (finite(p.radial_stock_to_leave), finite(p.axial_stock_to_leave)));
    // A 3D surface group may leave less on its own faces. The check takes one value for the whole
    // part, so it takes the strictest (Verify Vera, 2026-12-09; per group later): the least stock
    // any `Cut` group leaves. `Avoid` and `Ride` groups only lift the tool.
    for g in surface_groups(op) {
        if let solidcraft_doc::manufacture::model::SurfaceRole::Cut { radial_stock_to_leave, axial_stock_to_leave } = g.role {
            radial = radial.min(finite(radial_stock_to_leave));
            axial = axial.min(finite(axial_stock_to_leave));
        }
    }
    (radial, axial)
}

/// The surface groups of a 3D strategy; none for any other.
fn surface_groups(op: &Operation) -> &[solidcraft_doc::manufacture::model::SurfaceGroup] {
    match &op.kind {
        OperationKind::ThreeAxis(st) | OperationKind::Positional { strategy: st, .. } => match st {
            Strategy::Adaptive3d { surfaces, .. }
            | Strategy::Parallel3d { surfaces, .. }
            | Strategy::Flow3d { surfaces, .. }
            | Strategy::Blend3d { surfaces, .. }
            | Strategy::Scallop3d { surfaces, .. }
            | Strategy::Pencil3d { surfaces, .. }
            | Strategy::Contour3d { surfaces, .. }
            | Strategy::SteepShallow3d { surfaces, .. } => surfaces,
            _ => &[],
        },
        OperationKind::MultiAxis(_) => &[],
    }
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
fn library_fixtures(
    s: &Session,
    st: &solidcraft_doc::ModelState,
    su: &Setup,
    cancel: &dyn Fn() -> bool,
) -> (Vec<solidcraft_kernel::Body>, Vec<String>) {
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
            if let Some(link) = su.fixture_links.iter().find(|l| path.first().is_some_and(|o| l.occurrences.contains(o))) {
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
    // Placed round the same stock box as Generate's, so the check and Generate place the same jaws.
    let stock_box = super::manufacture_toolpath::fixture_stock_box(s, su);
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
    // As every reader takes it (Verify Vera, #616): its runs checked against the workholding as
    // it is now, a vise that no longer matches left out and named.
    let su = &solidcraft_doc::manufacture::setup_for_readers(&s.doc.manufacture.setups, su);
    let st = s.world_state()?;
    let mut out = PartCheck::default();
    // Every named body that is not in the design is said, never skipped quietly: an operation
    // checked against fewer bodies than the setup names must not read as clear.
    let missing: Vec<String> = su.part_bodies.iter().chain(&su.fixture_bodies).filter(|n| st.body(n).is_none()).cloned().collect();
    // Measured on facets within a small share of the check's tolerance (George, 2026-12-08:
    // facets within tolerance for everything), the exact bodies asked only where a gouge may be:
    // on the exact bodies alone a 3D Adaptive along a plate's walls never finished (2026-12-09).
    // Bodies whose facets do not close are measured exactly, as before.
    let solid = |bodies: Vec<solidcraft_kernel::Body>| -> std::result::Result<Option<Solid>, String> {
        if bodies.is_empty() {
            return Ok(None);
        }
        let a_mesh = bodies.iter().any(solidcraft_kernel::Body::is_mesh);
        let exact = PartSolid::new(bodies).map_err(|e| e.to_string())?;
        Ok(Some(match FacetSolid::from_part(exact, base.tolerance * FACET_SHARE, base.tolerance) {
            Ok(f) => (Box::new(f), false),
            Err((exact, _why)) => (exact, !a_mesh),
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
    let Some((part, slow)) = part else {
        out.unchecked = toolpaths.iter().map(|(op, _)| (op.clone(), "no part body to check against".to_string())).collect();
        return Ok(out);
    };
    let in_design = |names: &[String]| names.iter().filter(|n| st.body(n).is_some()).cloned().collect::<Vec<_>>();
    if slow {
        out.on_exact_faces = in_design(&su.part_bodies);
    }
    let fixtures = fixtures.map(|(fixtures, slow)| {
        if slow {
            out.on_exact_faces.extend(in_design(&su.fixture_bodies));
            out.on_exact_faces.extend(su.workholding.iter().map(|u| format!("fixture {}", u.use_id())));
        }
        fixtures
    });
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
    let runs = Runs::of(s, su, &mut notes);
    let every_fixture: Option<&(dyn Obstacle + Sync)> = fixtures.as_deref();
    let mut visits: Vec<(String, &Toolpath, &solidcraft_doc::manufacture::model::Tool)> = Vec::new();
    // Each toolpath as the post takes it (cam-post `haas::visits_of`, Verify Vera on #631): one
    // that cuts (with its place in `visits`), a Manual NC entry, or one the post leaves out.
    let mut slots: Vec<(Visit, Option<usize>)> = Vec::new();
    for (k, (op_id, t)) in toolpaths.iter().enumerate() {
        started(k);
        if cancel() {
            out.cancelled = true;
            break;
        }
        let Some((si, oi)) = s.doc.manufacture.find_operation(op_id) else {
            out.unchecked.push((op_id.clone(), "the toolpath is gone".into()));
            slots.push((Visit::LeftOut, None));
            continue;
        };
        let Some(op) = s.doc.manufacture.setups.get(si).and_then(|x| x.operations.get(oi)) else {
            slots.push((Visit::LeftOut, None));
            continue;
        };
        let kind = post_visit(&s.doc.manufacture, Some(t));
        slots.push((kind, (kind == Visit::Cuts).then_some(visits.len())));
        if t.moves.iter().all(|m| matches!(m.kind, MoveKind::Section { .. })) {
            continue;
        }
        // A Manual NC entry cuts nothing and has no tool: nothing to check against the part.
        if solidcraft_doc::manufacture::is_manual_nc(op) {
            continue;
        }
        let Some(tool) = s.doc.manufacture.tool(&op.tool) else {
            out.unchecked.push((op_id.clone(), format!("its tool {:?} is not in the program", op.tool)));
            continue;
        };
        out.partly.extend(notes.iter().map(|n| (op_id.clone(), n.clone())));
        // An operation the post leaves out is still checked.
        visits.push((op_id.clone(), t.as_ref(), tool));
        let frame = toolpath_frame(&wcs, t);
        let placed = Framed { inner: part.as_ref(), frame };
        let fixtures = fixtures.as_ref().map(|f| Framed { inner: f.as_ref(), frame });
        // A 2D chamfer cuts the corner off on purpose: it is checked against the part less the
        // chamfer asked for, so only what goes deeper, onto another edge or into a wall or floor
        // is a gouge. One that can't be read is checked against the part as modelled, and said.
        let chamfer = match super::manufacture_toolpath::asked_chamfer(&st, su, op, tool) {
            Some(Ok(c)) => Some(c),
            Some(Err(why)) => {
                out.partly.push((
                    op_id.clone(),
                    format!("the chamfer asked for could not be read ({why}), so it was checked against the part as modelled"),
                ));
                None
            }
            None => None,
        };
        let less = chamfer.as_ref().map(|c| Less { solid: &placed, cut: c });
        let part_now: &(dyn Obstacle + Sync) = match &less {
            Some(l) => l,
            None => &placed,
        };
        let (radial, axial) = stock_to_leave(op);
        // `base.flutes_on_feeds` on asks for every operation's flutes; off leaves out only those
        // of an operation made against the part.
        let trusted = !base.flutes_on_feeds && made_against_the_part(op);
        let options = PartCheckOptions { radial_stock_to_leave: radial, axial_stock_to_leave: axial, flutes_on_feeds: !trusted, ..base.clone() };
        // Spread over every core (George's plate sat 15 minutes on one): the same report as one core.
        match check_part_on_cores(&in_its_plane(t), tool, Some(part_now), fixtures.as_ref().map(|f| f as &(dyn Obstacle + Sync)), &options, cancel) {
            Ok(report) if report.cancelled => {
                // Stopped inside this operation: what it found so far is not the whole answer,
                // so the operation reads as not checked (a post holds on it).
                out.partly.push((op_id.clone(), "the part check was stopped partway through this toolpath".into()));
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
                            run: runs.label(0),
                            met: None,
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
        // The same cut in every other vise the setup runs in (several parts per run).
        if runs.is_several() && !runs.check_copies(op_id, t, tool, &wcs, every_fixture, &options, cancel, &mut out) {
            break;
        }
    }
    if !out.cancelled {
        runs.check_links(&visits, &slots, su.run_order, &wcs, every_fixture, base, cancel, &mut out);
    }
    Ok(out)
}

/// The runs of a setup cut in several vises (`Setup::runs`, plan #608), for the check. Every run
/// cuts the same toolpath moved by its run's motion (cam-fixture `Placement::runs`, in the WCS):
/// the copies are the same part in the same vise set up the same way, moved only, so the flutes
/// against the part are checked once, in the holding vise's run. Each run is checked for the
/// whole tool (flutes, shank and holder, on feeds and rapids) against every fixture (every vise
/// is placed closed on its own copy) and against the stock of every OTHER run, taken as it is
/// before anything is cut: never smaller than it is at any moment of the program, so a tool
/// that clears it clears the stock at its true moment (Verify Vera on plan #608).
pub(crate) struct Runs {
    /// Each run's shop name ("vise-2 (G55)") and its motion from the holding vise's copy, in
    /// the WCS. Empty or one run: nothing more to check.
    runs: Vec<(String, Frame)>,
    /// The stock's box in the WCS, before anything is cut, in the holding vise.
    stock: Option<([f64; 3], [f64; 3])>,
    /// The holding vise's work offset ("G54"): the WCS everything here is measured in.
    holder: String,
    /// Each of `runs`' vise use id (empty for the setup's own place).
    ids: Vec<String>,
    /// The shop names of the copies whose vise could not be placed, left out of `runs`.
    unplaced: Vec<String>,
    /// For each of the setup's runs as the post makes them (`Setup::runs`), its place in
    /// `runs`, `None` for one that could not be placed: the post still cuts it, so the order
    /// is worked out over every run (Verify Vera on #631).
    post: Vec<Option<usize>>,
}

impl Runs {
    /// The setup's runs, each with its motion; a run whose place can't be worked out is left
    /// out of the check and said in `notes`.
    pub(crate) fn of(s: &Session, su: &Setup, notes: &mut Vec<String>) -> Runs {
        let all = su.runs();
        let named = |r: &solidcraft_doc::manufacture::model::Run| {
            let vise = if r.use_id.is_empty() { "the setup's own place" } else { r.use_id.as_str() };
            format!("{vise} ({})", r.offset.name())
        };
        let mut runs = Vec::new();
        let holder = all.first().map_or_else(|| su.wcs.offset.name(), |r| r.offset.name());
        if all.len() < 2 {
            return Runs { runs, stock: None, holder, ids: Vec::new(), unplaced: Vec::new(), post: Vec::new() };
        }
        let mut ids = Vec::new();
        let mut unplaced = Vec::new();
        let mut post = Vec::new();
        let placed = solidcraft_cam_fixture::place_setup(su, super::manufacture_toolpath::fixture_stock_box(s, su));
        for (i, r) in all.iter().enumerate() {
            if i == 0 {
                post.push(Some(runs.len()));
                runs.push((named(r), IDENTITY));
                ids.push(r.use_id.clone());
                continue;
            }
            let motion = placed.as_ref().ok().and_then(|p| p.runs.iter().find(|x| x.fixture == r.use_id)).map(|x| x.motion);
            match motion.and_then(|m| Frame::new(m.origin, m.x_axis, m.z_axis).ok()) {
                Some(m) => {
                    post.push(Some(runs.len()));
                    runs.push((named(r), m));
                    ids.push(r.use_id.clone());
                }
                None => {
                    notes.push(format!("the copy in {} was not checked, nor the moves to and from it: its vise could not be placed", named(r)));
                    unplaced.push(named(r));
                    post.push(None);
                }
            }
        }
        Runs { runs, stock: stock_box_wcs(s, su), holder, ids, unplaced, post }
    }

    /// The height (WCS Z) a move between vises goes over at, for drawing it: [`LINK_ABOVE`]
    /// over `passes` (points in the WCS) moved into every run, and every run's stock. The check
    /// itself also goes over every fixture.
    pub(crate) fn link_height(&self, passes: impl Iterator<Item = [f64; 3]>) -> f64 {
        let mut top = f64::NEG_INFINITY;
        for p in passes {
            for (_, m) in &self.runs {
                top = top.max(m.point_out(p)[2]);
            }
        }
        if let Some((lo, hi)) = self.stock {
            for (_, m) in &self.runs {
                for c in [lo, hi] {
                    top = top.max(m.point_out(c)[2]);
                }
            }
        }
        top + LINK_ABOVE
    }

    /// The shop names ("vise-2 (G55)") of the copies whose vise could not be placed.
    pub(crate) fn unplaced(&self) -> &[String] {
        &self.unplaced
    }

    /// The post's order (cam-model `run_visits` over every run the post cuts, placed or not):
    /// each (slot, place in [`Runs::placed`]), `None` for a visit to a copy that could not be
    /// placed. Snake order by tool depends on how many runs there are, so an unplaced copy
    /// still counts.
    pub(crate) fn visits(&self, kinds: &[Visit], by: solidcraft_doc::manufacture::model::RunOrder) -> Vec<(usize, Option<usize>)> {
        post_order(kinds, &self.post, by)
    }

    /// Each placed run: its shop name ("vise-2 (G55)"), its vise's use id and its motion from
    /// the holding vise's copy in the WCS; the holding run first. One run or none when the setup
    /// is cut in one place.
    pub(crate) fn placed(&self) -> impl Iterator<Item = (&str, &str, &Frame)> {
        self.runs.iter().zip(&self.ids).map(|((name, motion), id)| (name.as_str(), id.as_str(), motion))
    }

    fn is_several(&self) -> bool {
        self.runs.len() > 1
    }

    /// Run `i`'s shop name when the setup runs more than once.
    fn label(&self, i: usize) -> Option<String> {
        if self.is_several() { self.runs.get(i).map(|(n, _)| format!("in {n}")) } else { None }
    }

    /// Checks toolpath `t` of operation `op_id` in every run but the first against `fixtures`,
    /// and in every run against the other runs' stock, adding hits and notes to `out`. False
    /// when `cancel` stopped it.
    #[allow(clippy::too_many_arguments)]
    fn check_copies(
        &self,
        op_id: &str,
        t: &Toolpath,
        tool: &solidcraft_doc::manufacture::model::Tool,
        wcs: &Frame,
        fixtures: Option<&(dyn Obstacle + Sync)>,
        options: &PartCheckOptions,
        cancel: &dyn Fn() -> bool,
        out: &mut PartCheck,
    ) -> bool {
        // The whole tool, on every move: no stock to leave, and the flutes too.
        let options = PartCheckOptions { radial_stock_to_leave: 0.0, axial_stock_to_leave: 0.0, flutes_on_feeds: true, ..options.clone() };
        let own = toolpath_frame(wcs, t);
        // The toolpath's own frame into the WCS, for moving it by a run's motion.
        let in_wcs = chained(&own, |p| wcs.point_in(p));
        for (k, (name, motion)) in self.runs.iter().enumerate() {
            if cancel() {
                out.partly.push((op_id.to_string(), "the part check was stopped partway through this operation".into()));
                out.cancelled = true;
                return false;
            }
            // Run k's toolpath into the design: moved in the WCS by its motion.
            let to_design = chained(&in_wcs, |p| wcs.point_out(motion.point_out(p)));
            let mut asks: Vec<(Option<String>, Box<dyn Obstacle + Sync + '_>, Frame)> = Vec::new();
            if k > 0
                && let Some(f) = fixtures
            {
                asks.push((None, Box::new(Framed { inner: f, frame: to_design }), to_design));
            }
            if let Some((lo, hi)) = self.stock {
                for (j, (other, m)) in self.runs.iter().enumerate() {
                    if j == k {
                        continue;
                    }
                    // Run k's toolpath into the holding vise's stock box, by way of run j's copy.
                    let into_box = chained(&in_wcs, |p| m.point_in(motion.point_out(p)));
                    let solid = solidcraft_cam_sim::BoxSolid { min: v(lo), max: v(hi) };
                    asks.push((Some(format!("the stock in {other}")), Box::new(OwnedFramed { inner: solid, frame: into_box }), to_design));
                }
            }
            if !ask_all(op_id, t, tool, &options, &asks, &format!("in {name}"), cancel, out) {
                return false;
            }
        }
        true
    }
}

/// One check of toolpath `t` against each of `asks` (what is met, in shop words or `None` for a
/// fixture; the obstacle seen from the toolpath; the toolpath's frame into the design), adding
/// hits `run` names and notes to `out`. False when `cancel` stopped it.
#[allow(clippy::too_many_arguments)]
fn ask_all(
    op_id: &str,
    t: &Toolpath,
    tool: &solidcraft_doc::manufacture::model::Tool,
    options: &PartCheckOptions,
    asks: &[(Option<String>, Box<dyn Obstacle + Sync + '_>, Frame)],
    run: &str,
    cancel: &dyn Fn() -> bool,
    out: &mut PartCheck,
) -> bool {
    let t = in_its_plane(t);
    for (met, obstacle, to_design) in asks {
        match check_part_on_cores(&t, tool, None, Some(obstacle.as_ref()), options, cancel) {
            Ok(report) if report.cancelled => {
                out.partly.push((op_id.to_string(), "the part check was stopped partway through this operation".into()));
                out.cancelled = true;
                return false;
            }
            Ok(report) => {
                for e in report.events {
                    if let EventKind::FixtureCollision { part } = e.kind {
                        out.hits.push(PartHit {
                            operation: op_id.to_string(),
                            move_index: e.move_index,
                            kind: if met.is_some() { EventKind::PartCollision { part } } else { e.kind },
                            depth: e.depth,
                            at: v(to_design.point_out(e.at)),
                            run: Some(run.to_string()),
                            met: met.clone(),
                        });
                    }
                }
                if report.truncated {
                    out.partly.push((op_id.to_string(), format!("too many hits {run} to list: only the first are shown")));
                }
                out.partly.extend(left_out_words(&report.left_out).into_iter().map(|w| (op_id.to_string(), format!("{run}, {w}"))));
            }
            Err(e) => out.partly.push((op_id.to_string(), format!("{run} it was not checked: {e}"))),
        }
    }
    true
}

impl Runs {
    /// The moves between vises in the posted order (`run_visits` over `visits`, each an
    /// operation, its toolpath and its tool): wherever the next visit is in another run, the
    /// tool goes straight up from where the last pass ended to `height`, across, and straight
    /// down to where the next pass starts, every part of the tool checked against every fixture
    /// and every run's stock. Over the top of everything at `height`, lower than the program's
    /// machine Z home, so a tool that clears there clears higher (Verify Vera on plan #608).
    /// Returns the height (WCS Z) used, or `None` when nothing moves between vises. False in
    /// the second place when `cancel` stopped it.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn check_links(
        &self,
        visits: &[(String, &Toolpath, &solidcraft_doc::manufacture::model::Tool)],
        slots: &[(Visit, Option<usize>)],
        order: solidcraft_doc::manufacture::model::RunOrder,
        wcs: &Frame,
        fixtures: Option<&(dyn Obstacle + Sync)>,
        base: &PartCheckOptions,
        cancel: &dyn Fn() -> bool,
        out: &mut PartCheck,
    ) -> bool {
        use solidcraft_doc::manufacture::model::{Move, MoveRole};
        if !self.is_several() || visits.is_empty() {
            return true;
        }
        // The post's order over every toolpath; only the cutting visits move the tool across
        // (a Manual NC entry goes up to Z home where it stands, a left-out one is not posted).

        // A pass's end points in the WCS, in run `r`; `None` for a pass on a tilted plane.
        let ends = |i: usize, r: usize| -> Option<([f64; 3], [f64; 3])> {
            let (_, t, _) = visits.get(i)?;
            if t.work_plane.is_some() {
                return None;
            }
            let (_, m) = self.runs.get(r)?;
            let first = t.moves.iter().find(|x| !matches!(x.kind, MoveKind::Section { .. } | MoveKind::Manual { .. }))?;
            let last = t.moves.iter().rev().find(|x| !matches!(x.kind, MoveKind::Section { .. } | MoveKind::Manual { .. }))?;
            Some((m.point_out(first.to), m.point_out(last.to)))
        };
        // Over the top of everything: every pass in every run (moved by that run's motion, so a
        // vise on a riser lifts its passes), every fixture, every copy's stock.
        let mut top = f64::NEG_INFINITY;
        for (_, t, _) in visits {
            if t.work_plane.is_none() {
                for x in &t.moves {
                    for (_, m) in &self.runs {
                        top = top.max(m.point_out(x.to)[2]);
                    }
                }
            }
        }
        if let Some(f) = fixtures {
            let (lo, hi) = f.bounds();
            for i in 0..8 {
                let c = [if i & 1 == 0 { lo.x } else { hi.x }, if i & 2 == 0 { lo.y } else { hi.y }, if i & 4 == 0 { lo.z } else { hi.z }];
                top = top.max(wcs.point_in(c)[2]);
            }
        }
        if let Some((lo, hi)) = self.stock {
            for (_, m) in &self.runs {
                for c in [lo, hi] {
                    top = top.max(m.point_out(c)[2]);
                }
            }
        }
        if !top.is_finite() {
            return true;
        }
        let height = top + LINK_ABOVE;
        let options = PartCheckOptions { radial_stock_to_leave: 0.0, axial_stock_to_leave: 0.0, flutes_on_feeds: true, ..base.clone() };
        let mut tilted: Vec<usize> = Vec::new();
        for ((i, r), (j, q)) in link_pairs(slots, &self.post, order) {
            let (Some((_, from)), Some((to, _))) = (ends(i, r), ends(j, q)) else {
                // Both ends of a move not checked carry it: each reads as not fully checked.
                tilted.extend([i, j]);
                continue;
            };
            let Some((op_id, next, tool)) = visits.get(j) else { continue };
            let rapid = |p: [f64; 3]| Move { kind: MoveKind::Rapid, to: p, axis: [0.0, 0.0, 1.0], feed: 0.0, role: MoveRole::Auto };
            let link = Toolpath {
                moves: vec![rapid(from), rapid([from[0], from[1], height]), rapid([to[0], to[1], height]), rapid(to)],
                work_plane: None,
                findings: Vec::new(),
                ..(*next).clone()
            };
            // The link is written in the WCS.
            let mut asks: Vec<(Option<String>, Box<dyn Obstacle + Sync + '_>, Frame)> = Vec::new();
            if let Some(f) = fixtures {
                asks.push((None, Box::new(Framed { inner: f, frame: *wcs }), *wcs));
            }
            if let Some((lo, hi)) = self.stock {
                for (other, m) in &self.runs {
                    let into_box = chained(&IDENTITY, |p| m.point_in(p));
                    let solid = solidcraft_cam_sim::BoxSolid { min: v(lo), max: v(hi) };
                    asks.push((Some(format!("the stock in {other}")), Box::new(OwnedFramed { inner: solid, frame: into_box }), *wcs));
                }
            }
            let (a, b) = (&self.runs[r].0, &self.runs[q].0);
            if !ask_all(op_id, &link, tool, &options, &asks, &format!("on the way from {a} to {b}"), cancel, out) {
                return false;
            }
        }
        out.link_height = Some(height);
        out.link_offset = Some(self.holder.clone());
        tilted.sort_unstable();
        tilted.dedup();
        for i in tilted {
            if let Some((op, _, _)) = visits.get(i) {
                out.partly.push((op.clone(), "its moves between vises were not checked: one end of them cuts on a tilted plane".to_string()));
            }
        }
        true
    }
}

/// How the post takes an operation with its toolpath `t`: cam-model's `post_slot`, the one
/// rule for the post, Simulate's check and its playback (Verify Vera on #631 and #636). A
/// Manual NC entry is typed where it stands; no toolpath or no moves, or a tool not in the
/// program is left out; the rest cuts.
pub(crate) fn post_visit(mfg: &solidcraft_doc::manufacture::Manufacture, t: Option<&Toolpath>) -> Visit {
    let Some(t) = t else { return Visit::LeftOut };
    match solidcraft_doc::manufacture::model::post_slot(t, &mfg.tools) {
        Ok(Some(_)) => Visit::Cuts,
        Ok(None) => Visit::Typed,
        Err(_) => Visit::LeftOut,
    }
}

/// `run_visits` over every run in `post` (each run's place among the placed ones, `None` when
/// unplaced), as (slot, placed run).
fn post_order(kinds: &[Visit], post: &[Option<usize>], by: solidcraft_doc::manufacture::model::RunOrder) -> Vec<(usize, Option<usize>)> {
    solidcraft_doc::manufacture::model::run_visits(kinds, post.len(), by).into_iter().map(|(j, r)| (j, post.get(r).copied().flatten())).collect()
}

/// The moves between vises in the post's order (cam-model `run_visits` over every toolpath's
/// slot and every run the post cuts, the order cam-post writes): each a pair of cutting visits,
/// (place in `visits`, placed run) from and to, one after the other with different runs. A
/// Manual NC entry between them goes up to Z home where it stands and a left-out one is not
/// posted, so neither breaks a pair. A move to or from a copy that could not be placed (`None`
/// in `post`) is not checked, and none is made up around it: the post never moves straight past
/// it (Verify Vera on #631).
fn link_pairs(
    slots: &[(Visit, Option<usize>)],
    post: &[Option<usize>],
    by: solidcraft_doc::manufacture::model::RunOrder,
) -> Vec<((usize, usize), (usize, usize))> {
    let kinds: Vec<Visit> = slots.iter().map(|(k, _)| *k).collect();
    let cuts: Vec<(usize, Option<usize>)> =
        post_order(&kinds, post, by).into_iter().filter_map(|(j, r)| slots.get(j).and_then(|(_, i)| *i).map(|i| (i, r))).collect();
    cuts.windows(2)
        .filter_map(|w| match w {
            &[(i, Some(r)), (j, Some(q))] if r != q => Some(((i, r), (j, q))),
            _ => None,
        })
        .collect()
}

/// The frame that changes nothing.
const IDENTITY: Frame = Frame { origin: [0.0; 3], x: [1.0, 0.0, 0.0], y: [0.0, 1.0, 0.0], z: [0.0, 0.0, 1.0] };

/// How far over the top of everything the tool is taken between vises, mm.
const LINK_ABOVE: f64 = 1.0;

/// The rigid frame `f ∘ g`: a point of `g`'s coordinates taken out by `g`, then through `f`
/// (`f` rigid). Made from the images of the origin and the axes.
fn chained(g: &Frame, f: impl Fn([f64; 3]) -> [f64; 3]) -> Frame {
    let o = f(g.point_out([0.0; 3]));
    let axis = |e: [f64; 3]| {
        let q = f(g.point_out(e));
        [q[0] - o[0], q[1] - o[1], q[2] - o[2]]
    };
    let (x, y, z) = (axis([1.0, 0.0, 0.0]), axis([0.0, 1.0, 0.0]), axis([0.0, 0.0, 1.0]));
    Frame { origin: o, x, y, z }
}

/// The stock's box in the WCS before anything is cut: a box stock's own, a cylinder's or a
/// tube's box, a body's or an earlier setup's measured box; `None` when it can't be measured.
pub(super) fn stock_box_wcs(s: &Session, su: &Setup) -> Option<([f64; 3], [f64; 3])> {
    use solidcraft_doc::manufacture::model::Stock;
    match &su.stock {
        Stock::Box { min, max, .. } => Some((*min, *max)),
        Stock::Cylinder { center, radius, z_min, z_max } | Stock::Tube { center, outer_radius: radius, z_min, z_max, .. } => {
            Some(([center[0] - radius, center[1] - radius, *z_min], [center[0] + radius, center[1] + radius, *z_max]))
        }
        Stock::Body { .. } | Stock::FromSetup { .. } => super::manufacture_toolpath::fixture_stock_box(s, su),
    }
}

/// [`Framed`] owning its solid (an analytic one made for the ask).
struct OwnedFramed<T: Obstacle + Sync> {
    inner: T,
    frame: Frame,
}

impl<T: Obstacle + Sync> Obstacle for OwnedFramed<T> {
    fn signed_distance(&self, p: Vec3) -> std::result::Result<f64, ObstacleError> {
        Framed { inner: &self.inner, frame: self.frame }.signed_distance(p)
    }
    fn signed_distance_over(&self, p: Vec3, want: f64) -> std::result::Result<f64, ObstacleError> {
        Framed { inner: &self.inner, frame: self.frame }.signed_distance_over(p, want)
    }
    fn signed_distances(&self, points: &[Vec3]) -> std::result::Result<Vec<f64>, ObstacleError> {
        Framed { inner: &self.inner, frame: self.frame }.signed_distances(points)
    }
    fn box_bounds(&self, min: Vec3, max: Vec3) -> Option<std::result::Result<(f64, f64), ObstacleError>> {
        Framed { inner: &self.inner, frame: self.frame }.box_bounds(min, max)
    }
    fn bounds(&self) -> (Vec3, Vec3) {
        Framed { inner: &self.inner, frame: self.frame }.bounds()
    }
    fn min_over_disc(&self, center: Vec3, normal: Vec3, radius: f64) -> Option<std::result::Result<f64, ObstacleError>> {
        Framed { inner: &self.inner, frame: self.frame }.min_over_disc(center, normal, radius)
    }
    fn misses_cylinder(&self, base: Vec3, axis: Vec3, h0: f64, h1: f64, radius: f64) -> Option<std::result::Result<bool, ObstacleError>> {
        Framed { inner: &self.inner, frame: self.frame }.misses_cylinder(base, axis, h0, h1, radius)
    }
}

/// The share of the check's tolerance the part's facets may stand off its faces: a value on the
/// facets is at most 2 × (this × tolerance + the body's tolerance) below the true one, so a
/// wall touched at the stock to leave stays clear of the tolerance and needs no exact measure.
pub(super) const FACET_SHARE: f64 = 0.125;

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
pub(crate) mod tests;
