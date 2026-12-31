//! The generated toolpaths of a setup checked against the part and the setup's fixture bodies,
//! exactly (cam-sim's `check_part_on_cores` on cam-part's `PartSolid`), for Simulate and Post to show.
//! A strategy cuts a picked floor's outline without looking for material above it, so a floor
//! under an overhang, a lip or a T-slot would be cut through: this is what finds it.
//!
//! A gouge or a touch is data, never a refusal (George, 2026-12-06: a red warning in the Post
//! dialog with "Post anyway"). An operation that could not be checked is listed too, with why.

use std::sync::Arc;

use solidcraft_cam_part::{FacetSolid, PartSolid};
use solidcraft_cam_sim::{EventKind, Less, Obstacle, ObstacleError, PartCheckOptions, check_part_on_cores, check_part_with_cuts};
use solidcraft_doc::manufacture::model::{
    MoveKind, MultiAxisStrategy, Operation, OperationKind, Passes, Setup, SetupFinding, Strategy, SurfaceGroup, SurfaceRole, Tool, Toolpath,
    Visit,
};
use solidcraft_kernel_api::Vec3;

use super::manufacture_runs::{Runs, View, post_visit, tool_part};
use super::manufacture_same_part::same_part;
use super::manufacture_stick_out::{Around, Found};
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
    /// How deep, mm: to the nearest face, or how far the tool went in where that is known.
    pub depth: f64,
    /// Whether `depth` is how far it went in ([`solidcraft_cam_sim::SimEvent::went_in`]).
    pub went_in: bool,
    /// Of a gouge, where that is why: the part's inside corner radius there and the smaller one of
    /// the tool that cuts into it, mm ([`Obstacle::corner_radius_cut`]).
    pub corners: Option<(f64, f64)>,
    /// Where, in design coordinates.
    pub at: Vec3,
    /// In a setup cut in several vises, which it happens in, in shop words ("in Vise 2 (G55)", or
    /// "on the way from ... to ..."). `None` in a setup cut in one.
    pub run: Option<String>,
    /// What it meets when that is neither the part nor a fixture: another vise's stock.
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
    /// Drillings with a drill a hair bigger than the hole is drawn, where nothing says the hole is
    /// threaded: in how many holes, and the most, mm. Told to whoever looks, never as a gouge.
    pub drill_over: Vec<(String, usize, f64)>,
    /// Operations on a setup with no spindle to check ([`super::manufacture_stock_check::no_spindle`])
    /// where one could reach a fixture: a fixture stands higher than its face comes, near the tool.
    pub spindle_low: Vec<String>,
    /// Part bodies whose corners or edges are looser than the check can see, one for each body,
    /// whatever the number of operations.
    pub loose: Vec<LooseCorners>,
    /// Bodies whose model could not be made into facets, checked on their exact faces: slower, and
    /// beside a faulty face the kernel's one answer about a point's side is not held against
    /// another. Each named once, whatever the number of operations.
    pub on_exact_faces: Vec<String>,
    /// What the part and the fixtures say of each operation's stick-out; none where it wasn't asked
    /// for ([`part_gouges_and_stick_outs`]).
    pub(crate) stick_outs: Vec<(String, Around)>,
    /// The height (WCS Z, mm) the moves between vises were checked at; `None` when there are none.
    pub link_height: Option<f64>,
    /// The work offset `link_height` is measured in: the holding vise's ("G54").
    pub link_offset: Option<String>,
}

/// A part body with a corner or an edge of a looser tolerance than the check's: the kernel takes a
/// point within that of it as on the part, so a gouge shallower than that, right there, is not
/// found.
#[derive(Clone, Debug, PartialEq)]
pub struct LooseCorners {
    pub body: String,
    /// The loosest corner's or edge's tolerance, mm.
    pub off: f64,
    /// The operations not wholly checked for it: every one checked where `off` is past
    /// [`LOOSE_ENOUGH_TO_HOLD`], else none (it is said as a plain note).
    pub operations: Vec<String>,
}

/// How loose a corner or an edge may be before the operations are marked as not wholly checked,
/// mm (.002 in). Many imported files have one a thousandth loose, and a mark on every import is
/// one nobody looks at (Verify Vera, 2026-12-23).
const LOOSE_ENOUGH_TO_HOLD: f64 = 0.0508;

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
            | Strategy::SteepShallow3d { .. }
    );
    let part_left_out = op.model.as_ref().is_some_and(|m| m.in_place);
    three_d && !part_left_out && !op.edits.iter().any(|e| e.on)
}

/// Whether `op`'s strategy proves every move it hands on with the whole tool (flutes, shank where
/// wider, holder) against every face of the setup's part bodies: `cam_surface::verify`, run by
/// Parallel (`parallel.rs`), Flow (`flow.rs`), Steep and Shallow and 3D Contour (`steep.rs`, its steep side alone),
/// whose failing moves are never handed on. On its cuts Simulate then leaves out the shank and holder too (Vera, 2026-12-20:
/// keyed per strategy, only those that run the proof). Add a strategy here only when it runs
/// `verify` on every cutting move it makes.
pub(crate) fn proves_whole_tool(op: &Operation) -> bool {
    let st = match &op.kind {
        OperationKind::ThreeAxis(st) | OperationKind::Positional { strategy: st, .. } => st,
        OperationKind::MultiAxis(_) => return false,
    };
    made_against_the_part(op) && matches!(st, Strategy::Parallel3d { .. } | Strategy::Flow3d { .. } | Strategy::Blend3d { .. } | Strategy::SteepShallow3d { .. } | Strategy::Contour3d { .. })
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
    if t.work_plane.is_none() {
        return Cow::Borrowed(t);
    }
    Cow::Owned(Toolpath { work_plane: None, ..t.clone() })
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

    fn signed_distances_above(&self, points: &[Vec3], least: &[f64]) -> std::result::Result<Vec<f64>, ObstacleError> {
        let out: Vec<Vec3> = points.iter().map(|&p| v(self.frame.point_out(a(p)))).collect();
        self.inner.signed_distances_above(&out, least)
    }

    fn box_bounds(&self, min: Vec3, max: Vec3) -> Option<std::result::Result<(f64, f64), ObstacleError>> {
        self.box_bounds_above(min, max, f64::NEG_INFINITY)
    }

    fn box_bounds_above(&self, min: Vec3, max: Vec3, least: f64) -> Option<std::result::Result<(f64, f64), ObstacleError>> {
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
        self.inner.box_bounds_above(v(lo), v(hi), least)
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

    fn corner_radius_cut(&self, tip: Vec3, axis: Vec3, radius: f64, corner: f64, depth: f64) -> Option<f64> {
        self.inner.corner_radius_cut(v(self.frame.point_out(a(tip))), v(self.frame.dir_out(a(axis))), radius, corner, depth)
    }

    fn words_at(&self, p: Vec3) -> Option<String> {
        self.inner.words_at(v(self.frame.point_out(a(p))))
    }

    fn holds_cylinder(&self, base: Vec3, axis: Vec3, h0: f64, h1: f64, radius: f64) -> Option<(f64, f64)> {
        self.inner.holds_cylinder(v(self.frame.point_out(a(base))), v(self.frame.dir_out(a(axis))), h0, h1, radius)
    }
}

/// How many gouges of an operation, the deepest, the app's log says how they were told of.
const GOUGES_LOGGED: usize = 3;

/// The part's inside corner radius and the tool's own, where the gouge `e` is only the one being
/// bigger than the other: what to change is then the tool or the model, not the toolpath.
fn corners_of(part: &dyn Obstacle, t: &Toolpath, tool: &Tool, (radial, axial): (f64, f64), e: &solidcraft_cam_sim::SimEvent) -> Option<(f64, f64)> {
    let m = t.moves.get(e.move_index)?;
    let axis = v(m.axis);
    // The tool the check looks at is grown by the stock to leave. A plunge is deepest in at its
    // end, which the check's own place on the move may be a step short of.
    let at = |tip: [f64; 3]| part.corner_radius_cut(v(tip) - axis * axial, axis, tool.diameter / 2.0 + radial, tool.corner_radius, e.depth);
    // One along a wall is told at the first place it is met, which may be before the tool is at the
    // corner radius all the way: then places on the way from there.
    let part_way = |k: f64| std::array::from_fn(|i| e.at[i] + (m.to[i] - e.at[i]) * k);
    let straight = matches!(m.kind, MoveKind::Rapid | MoveKind::Linear);
    let theirs = at(e.at).or_else(|| at(m.to)).or_else(|| straight.then(|| [0.5, 0.25, 0.75, 0.1].into_iter().find_map(|k| at(part_way(k))))?)?;
    Some((theirs, tool.corner_radius))
}

/// The stock an operation leaves (radial, axial), mm, from its passes; none for a strategy
/// without passes. Negative stock (a finishing pass cut a little under size) is kept: cam-sim
/// grows the flutes by it, so a wall cut on purpose is not a gouge.
///
/// Engraving and scribing cut into the part's face on purpose, down to their depth, and the
/// letters or lines are seldom modelled: their flutes are taken in by that depth all round, so
/// the cut they were asked for is not a gouge and anything deeper still is (George, 2026-12-22,
/// a shop part: a small ball engraving a few thousandths deep was listed as cutting into the part).
pub(crate) fn stock_to_leave(op: &Operation) -> (f64, f64) {
    let marks = match &op.kind {
        OperationKind::ThreeAxis(st) | OperationKind::Positional { strategy: st, .. } => match st {
            Strategy::Engrave(e) => Some(e.depth),
            Strategy::Scribe { depth, .. } => Some(*depth),
            _ => None,
        },
        OperationKind::MultiAxis(_) => None,
    };
    if let Some(depth) = marks {
        let d = if depth.is_finite() { depth.max(0.0) } else { 0.0 };
        return (-d, -d);
    }
    fn strategy_passes(st: &Strategy) -> Option<(&Passes, &[SurfaceGroup])> {
        match st {
            Strategy::Face { passes, .. }
            | Strategy::Contour2d { passes, .. }
            | Strategy::Pocket2d { passes, .. }
            | Strategy::Adaptive2d { passes, .. }
            | Strategy::Slot { passes, .. }
            | Strategy::Bore { passes, .. }
            | Strategy::Trace { passes, .. } => Some((passes, &[])),
            Strategy::Adaptive3d { passes, surfaces, .. }
            | Strategy::Parallel3d { passes, surfaces, .. }
            | Strategy::Flow3d { passes, surfaces, .. }
            | Strategy::Blend3d { passes, surfaces, .. }
            | Strategy::Scallop3d { passes, surfaces, .. }
            | Strategy::Pencil3d { passes, surfaces, .. }
            | Strategy::Contour3d { passes, surfaces, .. }
            | Strategy::SteepShallow3d { passes, surfaces, .. } => Some((passes, surfaces)),
            Strategy::Chamfer2d { .. }
            | Strategy::Drill { .. }
            | Strategy::ThreadMill { .. }
            | Strategy::Engrave(_)
            | Strategy::Probe(_)
            | Strategy::Scribe { .. }
            | Strategy::DovetailFlanks { .. }
            | Strategy::ManualNc(_)
            | Strategy::Locked(_) => None,
        }
    }
    let found = match &op.kind {
        OperationKind::ThreeAxis(st) | OperationKind::Positional { strategy: st, .. } => strategy_passes(st),
        OperationKind::MultiAxis(MultiAxisStrategy::Swarf { passes, .. }) => Some((passes, &[][..])),
        OperationKind::MultiAxis(MultiAxisStrategy::MultiAxisContour { .. } | MultiAxisStrategy::Flow { .. } | MultiAxisStrategy::Locked(_)) => None,
    };
    let finite = |x: f64| if x.is_finite() { x } else { 0.0 };
    let Some((p, groups)) = found else { return (0.0, 0.0) };
    let (op_r, op_a) = (finite(p.radial_stock_to_leave), finite(p.axial_stock_to_leave));
    // A `Cut` surface group may leave less stock on its own faces than the operation does. The
    // check reads one stock for every face, so it takes the least, but a group never takes it
    // below min(operation's, 0): a group cut under size would otherwise hide a gouge that deep
    // on every other face (Vera on #48). Per-face stock is a follow-up.
    let relax = |op: f64, group: f64| op.min(finite(group).max(op.min(0.0)));
    groups.iter().fold((op_r, op_a), |(r, a), g| match g.role {
        SurfaceRole::Cut { radial_stock_to_leave, axial_stock_to_leave } => {
            (r.min(relax(op_r, radial_stock_to_leave)), a.min(relax(op_a, axial_stock_to_leave)))
        }
        SurfaceRole::Avoid { .. } | SurfaceRole::Ride { .. } => (r, a),
    })
}

/// How far an operation's toolpath may stand off the part by its own settings, mm: a 3D
/// strategy's tolerance (its chords and fitted arcs keep within it); 0 for one without, whose
/// moves follow the part's curves exactly or are cut by the check's own chord tolerance.
pub(crate) fn path_tolerance(op: &Operation) -> f64 {
    let st = match &op.kind {
        OperationKind::ThreeAxis(st) | OperationKind::Positional { strategy: st, .. } => st,
        OperationKind::MultiAxis(_) => return 0.0,
    };
    let t = match st {
        Strategy::Adaptive3d { tolerance, .. }
        | Strategy::Parallel3d { tolerance, .. }
        | Strategy::Flow3d { tolerance, .. }
        | Strategy::Blend3d { tolerance, .. }
        | Strategy::Scallop3d { tolerance, .. }
        | Strategy::Pencil3d { tolerance, .. }
        | Strategy::Contour3d { tolerance, .. }
        | Strategy::SteepShallow3d { tolerance, .. } => *tolerance,
        _ => 0.0,
    };
    if t.is_finite() && t > 0.0 { t } else { 0.0 }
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

/// Part body `body`'s loosest corner or edge, where it is looser than the check's `tolerance` (mm);
/// no operation is marked for it yet.
fn loose_corners(name: &str, body: &solidcraft_kernel::Body, tolerance: f64) -> Option<LooseCorners> {
    if body.is_mesh() {
        return None;
    }
    let corners = (0..body.vertex_count()).filter_map(|v| body.vertex_tolerance(v));
    let edges = (0..body.edge_count()).filter_map(|e| body.edge_tolerance(e));
    let off = corners.chain(edges).filter(|t| t.is_finite()).fold(0.0, f64::max);
    (off > tolerance).then(|| LooseCorners { body: name.to_string(), off, operations: Vec::new() })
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
    check_inner(s, setup, toolpaths, cancel, started, &base, None)
}

/// [`part_gouges_watched`], and what the part and the fixtures say of each stick-out, given what
/// the stock check found (`stock`): the fixtures are asked only from the stock's answer up.
///
/// # Errors
/// As [`part_gouges`].
pub(crate) fn part_gouges_and_stick_outs(
    s: &Session,
    setup: &str,
    toolpaths: &[(String, Arc<Toolpath>)],
    cancel: &dyn Fn() -> bool,
    started: &dyn Fn(usize),
    every: bool,
    stock: &[(String, Found)],
) -> Result<PartCheck> {
    let base = PartCheckOptions { flutes_on_feeds: every, ..gouges_only() };
    check_inner(s, setup, toolpaths, cancel, started, &base, Some(stock))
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
    check_inner(s, setup, toolpaths, cancel, &|_| {}, base, None)
}

/// What `op`'s toolpath is checked with: `base`, with its stock to leave and its own tolerance.
fn options_of(op: &Operation, base: &PartCheckOptions) -> PartCheckOptions {
    let (radial, axial) = stock_to_leave(op);
    // The operation's own toolpath may sit off the part by its tolerance (a chord sags that
    // far into a curved face), so only a depth past that and the check's own is a gouge:
    // The big plate's Steep and Shallow at 0.0004 in had a thousand chord sags reported against
    // 0.01 mm, each one sent to the slow exact search.
    let allowed = base.tolerance + path_tolerance(op);
    // `base.flutes_on_feeds` on asks for every operation's flutes; off leaves out only those
    // of an operation made against the part.
    let trusted = !base.flutes_on_feeds && made_against_the_part(op);
    PartCheckOptions {
        radial_stock_to_leave: radial,
        axial_stock_to_leave: axial,
        tolerance: allowed,
        clearance_limit: base.clearance_limit.max(allowed),
        flutes_on_feeds: !trusted,
        whole_tool_on_cuts: trusted && proves_whole_tool(op),
        ..base.clone()
    }
}

/// The fixtures round one toolpath, to be asked again of its tool at other stick-outs.
struct Fixtures<'a> {
    s: &'a Session,
    su: &'a Setup,
    op: &'a Operation,
    t: &'a Toolpath,
    /// Each vise it is cut in, the design's fixture bodies and the other vises' stock round it in the
    /// toolpath's frame: `t` is in it too ([`in_its_plane`]).
    views: &'a [View<'a>],
    spindle: Option<&'a solidcraft_cam_sim::SpindleShape>,
    options: &'a PartCheckOptions,
}

impl Fixtures<'_> {
    /// The shortest stick-out from `from` up at which the holder and the spindle clear them in every
    /// vise; `hits`
    /// says they met one as the tool sticks out now. `None` where it can't be told.
    fn shortest(&self, tool: &Tool, from: f64, hits: bool, cancel: &dyn Fn() -> bool) -> Option<f64> {
        // Placed and read once, whatever the number of stick-outs asked about.
        let library = std::cell::OnceCell::new();
        let read_in = |view: &View| match super::manufacture_toolpath::LibraryFixtures::read(self.s, self.su, self.op, view.motion.as_ref(), self.t, cancel) {
            Ok(l) if l.all_read() => Ok(std::cell::RefCell::new(l)),
            Ok(_) => Err("not every fixture could be read".to_string()),
            Err(e) => Err(e),
        };
        let read = || self.views.iter().map(read_in).collect::<std::result::Result<Vec<_>, String>>();
        let rings = self.spindle.map(|shape| shape.around());
        let meets = |asked: &Tool, reached: &dyn Fn((Vec3, Vec3)) -> bool| -> std::result::Result<bool, String> {
            use solidcraft_cam_sim::ToolPart;
            let over = rings.as_ref().map(|r| super::manufacture_stock_check::with_spindle(asked, r));
            let asked = over.as_ref().unwrap_or(asked);
            if !self.su.workholding.is_empty() {
                let library = library.get_or_init(read).as_ref().map_err(Clone::clone)?;
                for round in library {
                    if round.try_borrow_mut().map_err(|e| e.to_string())?.holder_meets(asked, reached)? {
                        return Ok(true);
                    }
                }
            }
            for (_, held) in self.views.iter().flat_map(|v| v.solids(true)).filter(|(_, f)| reached(f.bounds())) {
                // One that can't say it (bodies whose facets don't close) is checked in full.
                let met = solidcraft_cam_sim::reach::holder_meets(self.t, asked, held, self.options, cancel).map_err(|e| e.to_string())?;
                if met == Some(true) {
                    return Ok(true);
                }
                if met.is_some() {
                    continue;
                }
                let r = check_part_on_cores(self.t, asked, None, Some(held), self.options, cancel).map_err(|e| e.to_string())?;
                let holder = |e: &solidcraft_cam_sim::SimEvent| matches!(e.kind, EventKind::FixtureCollision { part: ToolPart::Holder });
                if r.events.iter().any(holder) {
                    return Ok(true);
                }
                if r.truncated || r.cancelled || !r.left_out.is_empty() || r.unsure.is_some() {
                    return Err("not all of it was looked at".into());
                }
            }
            Ok(false)
        };
        super::manufacture_stick_out::over_fixtures(self.t, tool, from, hits, &meets).ok().flatten()
    }
}

fn check_inner(
    s: &Session,
    setup: &str,
    toolpaths: &[(String, Arc<Toolpath>)],
    cancel: &dyn Fn() -> bool,
    started: &dyn Fn(usize),
    base: &PartCheckOptions,
    stock: Option<&[(String, Found)]>,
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
    let solid = |names: &[String]| -> std::result::Result<Option<Solid>, String> {
        let bodies: Vec<_> = names.iter().filter_map(|n| st.body(n).map(|b| b.body.clone())).collect();
        if bodies.is_empty() {
            return Ok(None);
        }
        let began = web_time::Instant::now();
        // A mesh body has no other faces than its own: nothing is wrong with it.
        let a_mesh = bodies.iter().any(solidcraft_kernel::Body::is_mesh);
        let exact = PartSolid::new(bodies).map_err(|e| e.to_string())?;
        let bounded = began.elapsed().as_secs_f64();
        // One line in the app's log for each solid, so a slow check can be read on the shop's PC
        // (Bill's runs of the big plate, 2026-12-10: nothing said where the time went).
        Ok(Some(match FacetSolid::from_part(exact, base.tolerance * FACET_SHARE, base.tolerance) {
            Ok(f) => {
                let t = f.took();
                log::info!(
                    "part check: {} read in {:.1} s: {bounded:.1} s its faces' bounds, {:.1} s its mesh, {:.1} s joining it over {} round(s), {:.1} s which side is out",
                    names.join(", "),
                    began.elapsed().as_secs_f64(),
                    t.mesh,
                    t.join,
                    t.rounds,
                    t.sides
                );
                log::info!(
                    "part check: {} on facets, {} triangles ({} at loose corners or edges, {} of them by over .1 mm), {} face(s) without any (the exact part near them), slack {:.5} mm, {:.5} at the loosest corner (check tolerance {} mm), mesh mark {:016x}",
                    names.join(", "),
                    f.triangles(),
                    f.loose_facets(),
                    f.facets_looser_than(0.1),
                    f.bare_faces(),
                    f.slack_elsewhere(),
                    f.slack(),
                    base.tolerance,
                    t.mark
                );
                if t.filled > 0 {
                    log::info!("part check: {}: {} flat face(s) given triangles from the ones round them", names.join(", "), t.filled);
                }
                if f.bare_faces() > 0 {
                    log::info!("part check: {}: the face(s) without triangles: {}", names.join(", "), f.bare_words());
                    if t.undecided.0 > 0 {
                        log::info!(
                            "part check: {}: {} of them, in {} piece(s), because too few points told which side is out",
                            names.join(", "),
                            t.undecided.1,
                            t.undecided.0
                        );
                    }
                }
                (Box::new(f), Vec::new())
            }
            Err((exact, why)) => {
                log::info!("part check: {} measured on the exact faces: {why}", names.join(", "));
                (exact, if a_mesh { Vec::new() } else { names.to_vec() })
            }
        }))
    };
    if !su.part_bodies.iter().any(|n| st.body(n).is_some()) {
        out.unchecked = toolpaths.iter().map(|(op, _)| (op.clone(), "no part body to check against".to_string())).collect();
        return Ok(out);
    }
    // The bodies' shapes, for keeping each operation's answer ([`CHECKS`]).
    let mut shapes: Vec<(String, solidcraft_kernel::Body)> =
        su.part_bodies.iter().chain(&su.fixture_bodies).filter_map(|n| st.body(n).map(|b| (n.clone(), b.body.clone()))).collect();
    // Soft jaws are checked as cut to what they hold, which can be a stock body.
    if super::manufacture_soft_jaws::wanted(&su.workholding) {
        shapes.extend(super::manufacture_soft_jaws::held(su, &st).bodies);
    }
    // Its name touches nothing (a rename, or OP50 becoming OP50-2).
    let bare = serde_json::to_string(&super::manufacture_toolpath::without_name(su)).ok();
    // The solids are read only when an operation is not kept: Simulate after the background
    // check asks nothing new.
    let mut read: Option<(Solid, Option<Solid>)> = None;
    // The fixtures alone, for a stick-out asked about an answer that was kept.
    let mut fixtures_alone: Option<Option<Solid>> = None;
    let mut links_beside: Option<Solid> = None;
    // Notes every operation carries, though the rest of it is checked.
    let mut notes = Vec::new();
    if !missing.is_empty() {
        notes.push(format!("not in the design, so not checked: {}", missing.join(", ")));
    }
    out.loose = su.part_bodies.iter().filter_map(|n| loose_corners(n, &st.body(n)?.body, base.tolerance)).collect();
    // The library fixtures (vises, plates) are checked per operation below, against the boxes
    // the toolpaths keep out of (Bill, 2026-12-17: every op kept saying "not yet against the
    // setup's library fixtures").
    notes.extend(workholding_notes(su));
    // The vises it is cut in, as the workholding is now: one that no longer matches is left out.
    let now = solidcraft_doc::manufacture::setup_for_readers(&s.doc.manufacture.setups, &super::manufacture_stock_joint::follow(s, su));
    let runs = Runs::of(s, &now, &mut notes);
    // Each toolpath as the post takes it: one that cuts (with its place in `visits`), one typed
    // where it stands, or one the post leaves out.
    let mut slots: Vec<(Visit, Option<usize>)> = Vec::new();
    let mut visits: Vec<(String, &Toolpath, &Tool)> = Vec::new();
    let wcs = match Frame::of_wcs(&su.wcs) {
        Ok(f) => f,
        Err(e) => {
            out.unchecked = toolpaths.iter().map(|(op, _)| (op.clone(), e.clone())).collect();
            return Ok(out);
        }
    };
    // The machine's spindle, checked against the fixtures over each tool; the stock check does it
    // against the stock, the part in it, and says so where there is none to read.
    let spindle = su
        .machine
        .as_deref()
        .and_then(|id| s.doc.manufacture.machines.iter().find(|m| m.id == id))
        .and_then(|m| super::manufacture_stock_check::spindle_of(m).ok())
        .map(|(shape, _)| shape);
    let no_spindle = super::manufacture_stock_check::no_spindle(&s.doc.manufacture, su).is_some();
    let fixture_gone = su.fixture_bodies.iter().any(|n| st.body(n).is_none());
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
        // A Manual NC entry cuts nothing and has no tool: nothing to check against the part.
        if solidcraft_doc::manufacture::is_manual_nc(op) {
            continue;
        }
        let Some(tool) = s.doc.manufacture.tool(&op.tool) else {
            out.unchecked.push((op_id.clone(), format!("its tool {:?} is not in the program", op.tool)));
            continue;
        };
        if kind == Visit::Cuts {
            visits.push((op_id.clone(), t.as_ref(), tool));
        }
        out.partly.extend(notes.iter().map(|n| (op_id.clone(), n.clone())));
        for loose in out.loose.iter_mut().filter(|l| l.off > LOOSE_ENOUGH_TO_HOLD) {
            loose.operations.push(op_id.clone());
        }
        // The library fixtures as they are now (files on the shared drive change without the
        // design changing): a setup with some whose key cannot be told is never kept.
        let library = if su.workholding.is_empty() { Some(None) } else { super::manufacture_toolpath::library_fixture_key(s, su, op).map(Some) };
        let key = bare.as_ref().zip(library).and_then(|(bare, library)| {
            Some(CheckKey {
                library,
                session: s.uid,
                setup: bare.clone(),
                operation: serde_json::to_string(&op.without_note()).ok()?,
                tool: serde_json::to_string(tool).ok()?,
                threads: super::manufacture_toolpath::threads_key(&s.doc.manufacture, op)?,
                toolpath: t.clone(),
                bodies: shapes.clone(),
                base: base.clone(),
                spindle: spindle.clone(),
                no_spindle,
            })
        });
        // The stick-out, where the stock check has something to say of it. A probe's body is no holder.
        let told = stock.and_then(|all| all.iter().find(|(id, _)| id == op_id)).map(|(_, found)| *found);
        let told = told.filter(|_| !super::manufacture_stock_check::no_holder(tool) && super::manufacture_toolpath::probed_as_run(op, t).is_none());
        let from = told.and_then(|found| found.shortest).filter(|_| !su.workholding.is_empty() || !su.fixture_bodies.is_empty());
        // Finds it over the fixtures from there, into the operation's answer; `false` when stopped.
        let look = |mine: &mut OpFound, held: Option<&Solid>| -> bool {
            let Some(from) = from.filter(|from| mine.over_fixtures.is_none_or(|(at, _)| at != *from)) else { return true };
            let began = web_time::Instant::now();
            let around = mine.around(false);
            let frame = toolpath_frame(&wcs, t);
            let in_its_plane = in_its_plane(t);
            let t = &*in_its_plane;
            let views = runs.views(&wcs, &frame, held.map(|(f, _)| f.as_ref() as &(dyn Obstacle + Sync)));
            let asked = Fixtures { s, su, op, t, views: &views, spindle: spindle.as_ref(), options: &options_of(op, base) };
            // One that is gone from the design, or a vise that couldn't be placed, can't be looked at, so
            // no length is known to clear it.
            let shortest = if fixture_gone || runs.any_unplaced() { None } else { asked.shortest(tool, from, around.hits, cancel) };
            if cancel() {
                return false;
            }
            mine.over_fixtures = Some((from, shortest));
            let said = format!("part check: {}: the shortest stick-out over the fixtures", op.name);
            solidcraft_cam_surface::stage_times::print(&said, began.elapsed().as_secs_f64());
            true
        };
        if let Some(mut found) = key.as_ref().and_then(kept_check) {
            let new = from.is_some_and(|from| found.over_fixtures.is_none_or(|(at, _)| at != from));
            if new && !su.fixture_bodies.is_empty() && read.is_none() && fixtures_alone.is_none() {
                // One that can't be read is said by the check already: then there is no answer.
                fixtures_alone = hearing(cancel, || solid(&su.fixture_bodies)).ok();
            }
            let held = read.as_ref().map(|(_, f)| f).or(fixtures_alone.as_ref());
            if new && (su.fixture_bodies.is_empty() || held.is_some()) {
                if !look(&mut found, held.and_then(Option::as_ref)) {
                    found.partly.push((op_id.clone(), "the part check was stopped partway through this toolpath".into()));
                    found.add_to(&mut out);
                    out.cancelled = true;
                    break;
                }
                if let Some(key) = key {
                    keep_check(key, found.clone());
                }
            }
            if told.is_some() {
                out.stick_outs.push((op_id.clone(), found.around(from.is_some())));
            }
            found.add_to(&mut out);
            continue;
        }
        if read.is_none() {
            let solids_began = web_time::Instant::now();
            let solids = hearing(cancel, || (solid(&su.part_bodies), solid(&su.fixture_bodies)));
            solidcraft_cam_surface::stage_times::print("part check: part and fixture bodies read", solids_began.elapsed().as_secs_f64());
            // Stopped while they were read: what the kernel gave is cut short, and nothing is kept.
            if cancel() {
                out.cancelled = true;
                break;
            }
            match solids {
                (Ok(Some(p)), Ok(f)) => read = Some((p, f)),
                (Ok(None), Ok(_)) => {
                    let unchecked = toolpaths.iter().map(|(op, _)| (op.clone(), "no part body to check against".to_string())).collect();
                    return Ok(PartCheck { unchecked, ..PartCheck::default() });
                }
                (Err(e), _) | (_, Err(e)) => {
                    let unchecked =
                        toolpaths.iter().map(|(op, _)| (op.clone(), format!("the part or fixtures could not be measured: {e}"))).collect();
                    return Ok(PartCheck { unchecked, ..PartCheck::default() });
                }
            }
        }
        let Some(((part, slow), fixtures)) = read.as_ref() else { continue };
        // What this operation adds, kept apart so it can be kept.
        let on_exact_faces = slow.iter().chain(fixtures.iter().flat_map(|(_, slow)| slow)).cloned().collect();
        let mut mine = OpFound { on_exact_faces, ..OpFound::default() };
        solidcraft_cam_surface::stage_times::begin(&format!("part check (background check / Simulate): {} ({} moves)", op.name, t.moves.len()));
        let frame = toolpath_frame(&wcs, t);
        let in_its_plane = in_its_plane(t);
        let t = &*in_its_plane;
        let placed = Framed { inner: part.as_ref(), frame };
        let fixtures = fixtures.as_ref().map(|(f, _)| Framed { inner: f.as_ref(), frame });
        // A 2D chamfer cuts the corner off on purpose: it is checked against the part less the
        // chamfer asked for, so only what goes deeper, onto another edge or into a wall or floor
        // is a gouge. One that can't be read is checked against the part as modelled, and said.
        let chamfer = match super::manufacture_toolpath::asked_chamfer(&st, su, op, tool) {
            Some(Ok(c)) => Some(c),
            Some(Err(why)) => {
                // Kept with the operation's answer, so a kept check says it again.
                mine.partly.push((
                    op_id.clone(),
                    format!("the chamfer asked for could not be read ({why}), so it was checked against the part as modelled"),
                ));
                None
            }
            None => None,
        };
        let less = chamfer.as_ref().map(|c| Less { solid: &placed, cut: c });
        // Likewise a tap, a thread mill or a hole chamfer in the holes it picked: the part is
        // modelled at the drilled size, so it is checked against the part less that thread.
        let holes = super::manufacture_toolpath::asked_hole_cuts(&st, &s.doc.manufacture, su, op, tool, &placed).map(|asked| {
            mine.partly.extend(asked.why.into_iter().map(|why| (op_id.clone(), why)));
            if let Some(most) = asked.over.iter().copied().reduce(f64::max) {
                mine.drill_over = Some((op_id.clone(), asked.over.len(), most));
            }
            asked.cuts
        });
        let threaded = holes.as_ref().filter(|c| !c.is_empty());
        let part_now: &(dyn Obstacle + Sync) = match &less {
            Some(l) => l,
            None => &placed,
        };
        let options = options_of(op, base);
        let began = web_time::Instant::now();
        let asked = solidcraft_cam_part::exact_asked();
        let sides = solidcraft_cam_part::sides_told();
        let turned = solidcraft_cam_part::sides_turned();
        let _ = solidcraft_cam_part::take_not_cleared();
        let exact = || {
            let now = solidcraft_cam_part::exact_asked();
            let told = solidcraft_cam_part::sides_told().saturating_sub(sides);
            let turned = solidcraft_cam_part::sides_turned().saturating_sub(turned);
            format!(
                "the exact part asked {} times, {:.1} s over every core, {told} points told in or out, {turned} of them wrong at first",
                now.0.saturating_sub(asked.0),
                now.1 - asked.1
            )
        };
        // A long check says where it is, so one that is given up on can still be read.
        let said = std::cell::Cell::new(0.0);
        let cancel = &|| {
            let secs = began.elapsed().as_secs_f64();
            if secs - said.get() >= STILL_CHECKING {
                said.set(secs);
                log::info!("part check: {}: still going after {secs:.0} s, {}", op.name, exact());
            }
            cancel()
        };
        // Spread over every core (George's plate sat 15 minutes on one): the same report as one core.
        let held = fixtures.as_ref().map(|f| f as &(dyn Obstacle + Sync));
        // The same cut in every vise: the first is the holding one's.
        let views = runs.views(&wcs, &frame, fixtures.as_ref().map(|f| f.inner));
        // A probe cuts nothing and Generate keeps it clear of the part it measures. The fixtures may
        // have moved since, so it is followed down every side it measures against them, as they are
        // now, with its ball and stem drawn as a cutter's (Verify Vera, 2026-12-26).
        let run = super::manufacture_toolpath::probed_as_run(op, t);
        let probe = run.as_ref().map(|_| as_a_cutter(tool));
        let answer = match (&run, threaded) {
            (Some((run, from)), _) => match held {
                Some(_) => {
                    let options = PartCheckOptions { flutes_on_feeds: true, whole_tool_on_cuts: false, ..options.clone() };
                    check_part_on_cores(run, probe.as_ref().unwrap_or(tool), None, held, &options, cancel).map(|r| on_its_moves(r, from))
                }
                None => Ok(solidcraft_cam_sim::PartReport {
                    events: Vec::new(),
                    truncated: false,
                    min_clearance: Vec::new(),
                    cells_searched: 0,
                    looks_ended: 0,
                    cancelled: false,
                    left_out: Vec::new(),
                    unsure: None,
                }),
            },
            // Only the flutes may be in the thread: the shank and holder see the part as modelled.
            (None, Some(cuts)) => check_part_with_cuts(t, tool, part_now, cuts, held, &options, cancel),
            (None, None) => check_part_on_cores(t, tool, Some(part_now), held, &options, cancel),
        };
        solidcraft_cam_surface::stage_times::print(&format!("part check (background check / Simulate): {}", op.name), began.elapsed().as_secs_f64());
        // Per operation in the app's log: where Simulate's time goes.
        if let Ok(r) = &answer {
            log::info!(
                "part check: {}: {:.1} s, {} moves, {} cells searched, {}, {} events, tolerance {} mm{}{}",
                op.name,
                began.elapsed().as_secs_f64(),
                t.moves.len(),
                r.cells_searched,
                exact(),
                r.events.len(),
                options.tolerance,
                if !options.flutes_on_feeds { ", made against the part (flutes on feeds not checked)" } else { "" },
                if r.cancelled { ", stopped" } else { "" }
            );
            if r.looks_ended > 0 || !r.left_out.is_empty() {
                log::info!(
                    "part check: {}: {} move(s) not checked in full, {} pose(s) where the look for a gouge just past the tolerance was ended",
                    op.name,
                    r.left_out.len(),
                    r.looks_ended
                );
            }
            // What made it search rather than clear the tool in one look (part 9's drill in its own
            // hole, 2026-12-24: 449 s).
            let (tools, why) = solidcraft_cam_part::take_not_cleared();
            for (reason, n) in why.iter().take(4) {
                log::info!("part check: {}: of {tools} tools not cleared whole, {n} of the first looked at: {reason}", op.name);
            }
        }
        for view in views.iter().filter(|_| !su.workholding.is_empty()) {
            let fixtures_began = web_time::Instant::now();
            let library = super::manufacture_toolpath::library_fixture_hits(s, su, op, view.motion.as_ref(), tool, t, &|_| true, cancel);
            solidcraft_cam_surface::stage_times::print(
                &format!("part check: {}: against the library fixtures", op.name),
                fixtures_began.elapsed().as_secs_f64(),
            );
            match library {
                Ok((hits, more, unread)) => {
                    mine.hits.extend(hits.into_iter().map(|h| view.fixture_hit(op_id, h.move_index, tool_part(h.body), h.depth, h.at)));
                    if more {
                        mine.say(op_id, view, "too many fixture hits to list: only the first are shown");
                    }
                    // The same fixtures are read for every vise.
                    for (fixture, why) in unread.into_iter().filter(|_| view.motion.is_none()) {
                        let line = if solidcraft_doc::manufacture::model::kept_off_as_drawn(&why) {
                            format!("fixture {fixture} is checked where it is drawn, but {why}")
                        } else {
                            format!("fixture {fixture} could not be read, so nothing checks against it: {why}")
                        };
                        mine.partly.push((op_id.clone(), line));
                    }
                }
                Err(e) => mine.say(op_id, view, &format!("it was checked against the part, but not against the setup's library fixtures: {e}")),
            }
        }
        // Each copy against the design's own fixture bodies, and every vise against the stock the
        // others hold. The flutes against the part are checked once: the copies are the same part.
        let beside = PartCheckOptions {
            radial_stock_to_leave: 0.0,
            axial_stock_to_leave: 0.0,
            flutes_on_feeds: true,
            whole_tool_on_cuts: false,
            ..options.clone()
        };
        for view in &views {
            for (met, solid) in view.solids(false) {
                let found = match &run {
                    Some((run, from)) => {
                        check_part_on_cores(run, probe.as_ref().unwrap_or(tool), None, Some(solid), &beside, cancel).map(|r| on_its_moves(r, from))
                    }
                    None => check_part_on_cores(t, tool, None, Some(solid), &beside, cancel),
                };
                match found {
                    Ok(r) => {
                        for e in &r.events {
                            if let EventKind::FixtureCollision { part } = e.kind {
                                mine.hits.push(view.hit(op_id, met, e.move_index, part, (e.depth, e.went_in), e.at));
                            }
                        }
                        if r.truncated {
                            mine.say(op_id, view, "too many hits to list: only the first are shown");
                        }
                        for w in left_out_words(&r.left_out) {
                            mine.say(op_id, view, &w);
                        }
                    }
                    Err(e) => mine.say(op_id, view, &format!("it was not checked: {e}")),
                }
            }
        }
        // A move the tool itself hits a fixture on is already said.
        let said = |mine: &OpFound, view: &View| {
            let here = |h: &&PartHit| h.run == view.name && (h.met.is_some() || matches!(h.kind, EventKind::FixtureCollision { .. }));
            let mut said: std::collections::BTreeSet<usize> = mine.hits.iter().filter(here).map(|h| h.move_index).collect();
            if let Ok(r) = &answer
                && view.motion.is_none()
            {
                said.extend(r.events.iter().filter(|e| matches!(e.kind, EventKind::FixtureCollision { .. })).map(|e| e.move_index));
            }
            said
        };
        // What the tool under `rings` runs into, and why some of it wasn't looked at.
        let under = |rings: &[solidcraft_cam_sim::SpindleRing], view: &View, said: &std::collections::BTreeSet<usize>| {
            let over = super::manufacture_stock_check::with_spindle(tool, rings);
            // Most fixtures stand lower than the spindle ever comes: nothing to ask then. (Asked of
            // every move, vise jaws made a plate's check a third longer and tall ones three times.)
            let down_to = |stands: (Vec3, Vec3)| solidcraft_cam_sim::spindle_comes_down_to(stands, t, tool, rings, &options).unwrap_or(true);
            let mut found: Vec<SpindleHit> = Vec::new();
            let mut failed: Vec<String> = Vec::new();
            let many = || "too many hits to look at them all".to_string();
            if !su.workholding.is_empty() {
                match super::manufacture_toolpath::library_fixture_hits(s, su, op, view.motion.as_ref(), &over, t, &down_to, cancel) {
                    Ok((hits, more, _)) => {
                        // (The spindle's rings stand on the tool as more of its holder.)
                        let hits = hits.into_iter().filter(|h| h.body == solidcraft_cam_toolpath::fixtures::ToolBody::Holder);
                        found.extend(hits.map(|h| SpindleHit { move_index: h.move_index, depth: h.depth, went_in: false, at: h.at, met: None }));
                        failed.extend(more.then(many));
                    }
                    Err(e) => failed.push(e),
                }
            }
            for (met, solid) in view.solids(true).into_iter().filter(|(_, f)| down_to(f.bounds())) {
                let answer = match &run {
                    Some((run, from)) => {
                        check_part_on_cores(run, &as_a_cutter(&over), None, Some(solid), &options, cancel).map(|r| on_its_moves(r, from))
                    }
                    None => check_part_on_cores(t, &over, None, Some(solid), &options, cancel),
                };
                match answer {
                    Ok(r) => {
                        let hits = r.events.iter().filter(|e| matches!(e.kind, EventKind::FixtureCollision { .. }));
                        found.extend(hits.map(|e| SpindleHit {
                            move_index: e.move_index,
                            depth: e.depth,
                            went_in: e.went_in,
                            at: e.at,
                            met: met.map(str::to_string),
                        }));
                        failed.extend(r.truncated.then(many));
                        failed.extend(r.unsure.map(|u| unsure_words(&u, super::manufacture_output::sheet_units(s, None))));
                    }
                    Err(e) => failed.push(e.to_string()),
                }
            }
            found.retain(|h| !said.contains(&h.move_index));
            (found, failed)
        };
        if no_spindle && !super::manufacture_stock_check::no_holder(tool) && !cancel() {
            let low = views.iter().any(|view| !under(&[NEAR_THE_TOOL], view, &said(&mine, view)).0.is_empty());
            mine.spindle_low = low.then(|| op_id.clone());
        }
        for (shape, view) in spindle.iter().flat_map(|shape| views.iter().map(move |view| (shape, view))) {
            if cancel() {
                break;
            }
            let said = said(&mine, view);
            let began = web_time::Instant::now();
            // Clear as wide as the head's corners it is clear however the head is turned; else what
            // the round inside it meets is a hit, and what only a corner may is not known.
            let (mut found, mut failed) = under(&shape.around(), view, &said);
            if super::manufacture_stock_check::no_holder(tool) {
                // Without one the spindle was taken to start at the tool's stick-out, lower than it
                // can be: clear there it is clear, and else how low it comes isn't known.
                if !found.is_empty() {
                    failed.push("its tool has no holder, so how low the spindle comes is not known".into());
                    found.clear();
                }
            } else if !found.is_empty() && !shape.boxes.is_empty() {
                let (sure, more) = under(&shape.round(), view, &said);
                let maybe: std::collections::BTreeSet<usize> =
                    found.iter().map(|f| f.move_index).filter(|m| sure.iter().all(|s| s.move_index != *m)).collect();
                if let Some(first) = maybe.first() {
                    let n = maybe.len();
                    failed.push(format!(
                        "a corner of its square head may reach one on {n} move{}, from move {}",
                        if n == 1 { "" } else { "s" },
                        first + 1
                    ));
                }
                failed.extend(more);
                found = sure;
            }
            for why in failed {
                mine.say(op_id, view, &format!("the machine's spindle is not checked against the fixtures: {why}"));
            }
            for h in found {
                let part = solidcraft_cam_sim::ToolPart::Spindle;
                mine.hits.push(view.hit(op_id, h.met.as_deref(), h.move_index, part, (h.depth, h.went_in), h.at));
            }
            solidcraft_cam_surface::stage_times::print(
                &format!("part check: {}: the machine's spindle against the fixtures", op.name),
                began.elapsed().as_secs_f64(),
            );
        }
        match answer {
            Ok(report) if report.cancelled => {
                // Stopped inside this operation: what it found so far is not the whole answer,
                // so the operation reads as not checked (a post holds on it).
                mine.partly.push((op_id.clone(), "the part check was stopped partway through this toolpath".into()));
                mine.add_to(&mut out);
                out.cancelled = true;
                break;
            }
            Ok(report) => {
                if !options.flutes_on_feeds {
                    mine.made_against_part = Some(op_id.clone());
                }
                // Why, of as many of its gouges as are ever listed, the deepest.
                let mut gouges: Vec<&solidcraft_cam_sim::SimEvent> = report.events.iter().filter(|e| matches!(e.kind, EventKind::Gouge)).collect();
                gouges.sort_by(|a, b| b.depth.total_cmp(&a.depth).then(a.move_index.cmp(&b.move_index)));
                for e in gouges.iter().take(GOUGES_LOGGED).take_while(|_| !cancel()) {
                    let Some(axis) = t.moves.get(e.move_index).map(|m| m.axis) else { continue };
                    if let Some((p, d)) = solidcraft_cam_sim::deepest_place(tool, &options, e.at, axis, part_now) {
                        log::info!(
                            "part check: {}: move {} is {:.4} mm in, {:.4} at its deepest place found: {}",
                            op.name,
                            e.move_index,
                            e.depth,
                            -d,
                            part_now.words_at(p).unwrap_or_default()
                        );
                    }
                }
                let mut why: std::collections::BTreeMap<usize, (f64, f64)> = std::collections::BTreeMap::new();
                for e in gouges.into_iter().take(super::manufacture_output::MAX_PART_HITS).take_while(|_| !cancel()) {
                    if let Some(c) = corners_of(part_now, t, tool, stock_to_leave(op), e) {
                        // Of two on one move, the deeper one's.
                        why.entry(e.move_index).or_insert(c);
                    }
                }
                for e in report.events {
                    if matches!(e.kind, EventKind::Gouge | EventKind::PartCollision { .. } | EventKind::FixtureCollision { .. }) {
                        mine.hits.push(PartHit {
                            operation: op_id.clone(),
                            move_index: e.move_index,
                            kind: e.kind,
                            depth: e.depth,
                            went_in: e.went_in,
                            corners: matches!(e.kind, EventKind::Gouge).then(|| why.get(&e.move_index).copied()).flatten(),
                            at: v(frame.point_out(e.at)),
                            run: runs.label(0),
                            met: None,
                        });
                    }
                }
                if report.truncated {
                    mine.partly.push((op_id.clone(), "too many hits to list: only the first are shown".into()));
                }
                // Moves the check could not follow or measure: said, never read as clear.
                mine.partly.extend(left_out_words(&report.left_out).into_iter().map(|w| (op_id.clone(), w)));
                // Nor where the part's own faces and its solid don't agree on which side the tool is.
                mine.partly.extend(report.unsure.map(|u| (op_id.clone(), unsure_words(&u, super::manufacture_output::sheet_units(s, None)))));
            }
            Err(e) => mine.unchecked.push((op_id.clone(), e.to_string())),
        }
        // Stopped at its end (a vise's model being read): its answer may be cut short.
        if cancel() {
            mine.partly.push((op_id.clone(), "the part check was stopped partway through this toolpath".into()));
            mine.add_to(&mut out);
            out.cancelled = true;
            break;
        }
        // Last, with what the tool met as it sticks out now known. Stopped on the way, what it says
        // is no answer to keep.
        if !look(&mut mine, read.as_ref().and_then(|(_, f)| f.as_ref())) {
            mine.partly.push((op_id.clone(), "the part check was stopped partway through this toolpath".into()));
            mine.add_to(&mut out);
            out.cancelled = true;
            break;
        }
        if told.is_some() {
            out.stick_outs.push((op_id.clone(), mine.around(from.is_some())));
        }
        if let Some(key) = key {
            keep_check(key, mine.clone());
        }
        mine.add_to(&mut out);
    }
    if !out.cancelled && runs.is_several() {
        // Every toolpath kept: the design's fixture bodies were not read for them.
        if read.is_none() && !su.fixture_bodies.is_empty() {
            match hearing(cancel, || solid(&su.fixture_bodies)) {
                Ok(f) => links_beside = f,
                Err(e) => out.partly.extend(visits.iter().map(|(op, ..)| (op.clone(), format!("its moves between vises were not checked: {e}")))),
            }
        }
        let bodies = read.as_ref().and_then(|(_, f)| f.as_ref()).or(links_beside.as_ref()).map(|(f, _)| f.as_ref() as &(dyn Obstacle + Sync));
        runs.check_links((s, su), &visits, &slots, now.run_order, &wcs, bodies, base, cancel, &mut out);
    }
    Ok(out)
}

/// Probe `tool` as the check draws it: a ball on its stem, the shape of a lollipop mill.
pub(super) fn as_a_cutter(tool: &Tool) -> Tool {
    use solidcraft_doc::manufacture::model::ToolKind;
    if tool.kind != ToolKind::Probe {
        return tool.clone();
    }
    Tool { kind: ToolKind::LollipopMill, flute_length: tool.diameter, corner_radius: 0.0, taper_angle: None, ..tool.clone() }
}

/// What was found on a probing followed down its sides, on the moves of the toolpath itself
/// (`from`, [`super::manufacture_toolpath::probed_as_run`]): a cycle that meets a fixture on its way
/// in and out is one hit with that part of the tool, the deepest.
fn on_its_moves(mut report: solidcraft_cam_sim::PartReport, from: &[usize]) -> solidcraft_cam_sim::PartReport {
    let of = |i: usize| from.get(i).copied().unwrap_or(i);
    let mut one: Vec<solidcraft_cam_sim::SimEvent> = Vec::with_capacity(report.events.len());
    for mut e in report.events {
        e.move_index = of(e.move_index);
        match one.iter_mut().find(|o| o.move_index == e.move_index && o.kind == e.kind) {
            Some(o) if o.depth >= e.depth => {}
            Some(o) => *o = e,
            None => one.push(e),
        }
    }
    if let Some(u) = report.unsure.as_mut() {
        u.deepest.move_index = of(u.deepest.move_index);
    }
    report.events = one;
    for l in &mut report.left_out {
        l.move_index = of(l.move_index);
    }
    report.left_out.dedup();
    report
}

/// How near the tool a fixture standing higher than the spindle's face is said to be in the way of a
/// spindle nobody has given the size of: 6 in out, about as far as the front of a Haas's head.
const NEAR_THE_TOOL: solidcraft_cam_sim::SpindleRing = solidcraft_cam_sim::SpindleRing { from: 0.0, to: 500.0, radius: 152.4 };

/// How often a part check still going says so in the log, seconds.
const STILL_CHECKING: f64 = 30.0;

/// How often `cancel` is asked while the bodies are read ([`hearing`]).
#[cfg(not(target_arch = "wasm32"))]
const READING_LOOK: std::time::Duration = std::time::Duration::from_millis(20);

#[cfg(test)]
thread_local! {
    /// Whether this thread waits for the bodies to be read: for a test whose stop comes later.
    pub(crate) static READING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// `read` on a thread of its own with the kernel stopping on `cancel`, asked here meanwhile: the
/// bodies of an imported die block take minutes to read (SurfCAM row 39, 112 s), all of it inside
/// the kernel. What it gives once stopped may be cut short.
#[cfg(not(target_arch = "wasm32"))]
fn hearing<R: Send>(cancel: &dyn Fn() -> bool, read: impl Fn() -> R + Sync) -> R {
    let stop = solidcraft_kernel::Stop::new();
    #[cfg(test)]
    READING.set(true);
    let read_there = std::thread::scope(|scope| {
        let worker = solidcraft_kernel::kernel_thread("part-check-read").spawn_scoped(scope, || stop.within(&read)).ok()?;
        while !worker.is_finished() {
            if cancel() {
                stop.stop();
            }
            std::thread::park_timeout(READING_LOOK);
        }
        worker.join().ok()
    });
    #[cfg(test)]
    READING.set(false);
    // No thread to be had (or it was lost): read here, as before.
    read_there.unwrap_or_else(read)
}

#[cfg(target_arch = "wasm32")]
fn hearing<R>(_: &dyn Fn() -> bool, read: impl Fn() -> R) -> R {
    read()
}

/// The part or the fixtures as one solid, with the bodies in it that had to be measured on their
/// exact faces ([`PartCheck::on_exact_faces`]).
type Solid = (Box<dyn Obstacle + Send + Sync>, Vec<String>);

/// The machine's spindle over a tool meets a fixture, or `met` where that is another vise's stock.
struct SpindleHit {
    move_index: usize,
    depth: f64,
    went_in: bool,
    /// In the toolpath's own coordinates.
    at: [f64; 3],
    met: Option<String>,
}

/// What one operation's part check found ([`PartCheck`]'s lists, for that operation alone).
#[derive(Clone, Debug, Default)]
struct OpFound {
    hits: Vec<PartHit>,
    unchecked: Vec<(String, String)>,
    partly: Vec<(String, String)>,
    made_against_part: Option<String>,
    drill_over: Option<(String, usize, f64)>,
    spindle_low: Option<String>,
    on_exact_faces: Vec<String>,
    /// The stick-out the fixtures were asked from, and the shortest from there up that clears them.
    over_fixtures: Option<(f64, Option<f64>)>,
}

impl OpFound {
    /// What the part and the fixtures say of the stick-out.
    fn around(&self, fixtures: bool) -> Around {
        use solidcraft_cam_sim::ToolPart::{Holder, Spindle};
        // The stock in another vise is one of the things that stand round it, as a fixture is.
        let round = |h: &PartHit| h.met.is_some() || matches!(h.kind, EventKind::FixtureCollision { .. });
        let upper = |k: &EventKind| matches!(k, EventKind::PartCollision { part: Holder | Spindle } | EventKind::FixtureCollision { part: Holder | Spindle });
        let met = |by_round: bool| self.hits.iter().any(|h| upper(&h.kind) && round(h) == by_round);
        Around {
            part: met(false),
            hits: met(true),
            fixtures,
            shortest: self.over_fixtures.and_then(|(_, s)| s),
        }
    }

    /// Says `what` is not wholly checked, in the vise of `view` when there are several.
    fn say(&mut self, op: &str, view: &View, what: &str) {
        let what = view.name.as_ref().map_or_else(|| what.to_string(), |n| format!("{n}, {what}"));
        self.partly.push((op.to_string(), what));
    }

    fn add_to(self, out: &mut PartCheck) {
        out.hits.extend(self.hits);
        out.unchecked.extend(self.unchecked);
        out.partly.extend(self.partly);
        out.made_against_part.extend(self.made_against_part);
        out.drill_over.extend(self.drill_over);
        out.spindle_low.extend(self.spindle_low);
        for body in self.on_exact_faces {
            if !out.on_exact_faces.contains(&body) {
                out.on_exact_faces.push(body);
            }
        }
    }
}

/// Everything one operation's part check is made from: the setup whole (its operations aside),
/// the operation and its tool as the check reads them (the job's tool, holder and stick-out in it,
/// as it is after any library update), its toolpath move for move, the part and fixture bodies'
/// shapes, the library fixtures as they are on disk, and the check's options.
struct CheckKey {
    session: u64,
    /// The library fixtures' key (`library_fixture_key`), `None` with none in the setup.
    library: Option<String>,
    setup: String,
    operation: String,
    tool: String,
    /// The setup's threading operations, for a drill ([`super::manufacture_toolpath::threads_key`]).
    threads: String,
    toolpath: Arc<Toolpath>,
    bodies: Vec<(String, solidcraft_kernel::Body)>,
    base: PartCheckOptions,
    /// The machine's spindle.
    spindle: Option<solidcraft_cam_sim::SpindleShape>,
    /// There is none to check.
    no_spindle: bool,
}

impl CheckKey {
    fn same(&self, other: &CheckKey) -> bool {
        self.session == other.session
            && self.library == other.library
            && self.threads == other.threads
            && self.setup == other.setup
            && self.operation == other.operation
            && self.tool == other.tool
            && self.base == other.base
            && self.spindle == other.spindle
            && self.no_spindle == other.no_spindle
            && self.bodies.len() == other.bodies.len()
            && self.bodies.iter().zip(&other.bodies).all(|((a, was), (b, is))| a == b && same_part(is, was))
            && (Arc::ptr_eq(&self.toolpath, &other.toolpath) || *self.toolpath == *other.toolpath)
    }
}

/// How many operations' answers are kept, newest last.
const MAX_KEPT_CHECKS: usize = 256;

/// Each operation's part check, kept while everything it was made from is the same
/// ([`CheckKey`]): the background check and Simulate, or a check after one operation changed,
/// check only what is new (Sam, 2026-12-19: Simulate checked every operation again right after
/// the background check had). In memory only, never in the design.
static CHECKS: std::sync::Mutex<Vec<(CheckKey, OpFound)>> = std::sync::Mutex::new(Vec::new());

fn kept_check(key: &CheckKey) -> Option<OpFound> {
    let kept = CHECKS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    kept.iter().rev().find(|(k, _)| k.same(key)).map(|(_, f)| f.clone())
}

fn keep_check(key: CheckKey, found: OpFound) {
    let mut kept = CHECKS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    kept.retain(|(k, _)| !k.same(&key));
    if kept.len() >= MAX_KEPT_CHECKS {
        kept.remove(0);
    }
    kept.push((key, found));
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

/// The one line for the places where the part or a fixture could not say on which side of it the
/// tool is: how far in it may be there at most, on how many moves, and the move of the deepest.
fn unsure_words(unsure: &solidcraft_cam_sim::Unsure, units: solidcraft_cam_sheet::SheetUnits) -> String {
    let n = unsure.places;
    format!(
        "it couldn't be checked closer than {} on {n} move{}, the most on move {}",
        super::manufacture_output::length_words(unsure.deepest.depth, units),
        if n == 1 { "" } else { "s" },
        unsure.deepest.move_index + 1
    )
}

#[cfg(test)]
#[path = "manufacture_part_check_tests.rs"]
pub(crate) mod tests;
