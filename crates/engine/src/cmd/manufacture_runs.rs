//! The vises a setup is cut in, for the checks and the pictures (`Setup::runs`).
//!
//! Every one cuts the same toolpath moved by its run's motion (cam-fixture `Placement::runs`, in
//! the WCS): the copies are the same part in the same vise set up the same way, moved only, so the
//! flutes against the part are checked once, in the holding vise. Each is checked for the whole
//! tool against every fixture (every vise is placed closed on its own copy) and against the stock
//! of every other one, taken as it is before anything is cut: never smaller than it is at any
//! moment of the program, so a tool that clears it clears the stock at its true moment.

use solidcraft_cam_sim::{BoxSolid, EventKind, Obstacle, ObstacleError, PartCheckOptions, ToolPart, check_part_on_cores};
use solidcraft_doc::manufacture::model::{Move, MoveKind, MoveRole, Run, RunOrder, Setup, Tool, Toolpath, Visit, post_slot, run_visits};
use solidcraft_kernel_api::Vec3;

use super::manufacture_part_check::{Framed, PartCheck, PartHit, as_a_cutter, left_out_words};
use super::manufacture_toolpath::Frame;
use crate::Session;

/// The runs of one setup.
pub(crate) struct Runs {
    /// Each run's shop name ("Vise 2 (G55)") and its motion from the holding vise's copy, in the
    /// WCS. Empty or one run: nothing more to check.
    runs: Vec<(String, Frame)>,
    /// The stock's box in the WCS, before anything is cut, in the holding vise.
    stock: Option<([f64; 3], [f64; 3])>,
    /// The holding vise's work offset ("G54"): the WCS everything here is measured in.
    holder: String,
    /// Each of `runs`' vise use id (empty for the setup's own place).
    ids: Vec<String>,
    /// The shop names of the copies whose vise could not be placed, left out of `runs`.
    unplaced: Vec<String>,
    /// For each of the setup's runs as the post makes them, its place in `runs`, `None` for one
    /// that could not be placed: the post still cuts it, so the order is worked out over every run.
    post: Vec<Option<usize>>,
}

/// One toolpath as it is cut in one vise: what stands round it, seen from the toolpath.
pub(super) struct View<'a> {
    /// "in Vise 2 (G55)"; `None` in a setup cut in one vise.
    pub(super) name: Option<String>,
    /// The motion to this vise's copy, in the WCS; `None` in the holding vise.
    pub(super) motion: Option<Frame>,
    /// The toolpath's own coordinates into the design, as cut here.
    frame: Frame,
    /// The design's own fixture bodies.
    held: Option<Framed<'a>>,
    /// The stock in each other vise, with what it is called.
    stocks: Vec<(String, OwnedFramed<BoxSolid>)>,
}

impl View<'_> {
    /// What the tool may meet here besides the part and the library's fixtures, each with what it
    /// is called when it is no fixture. For the `spindle` all of it; for the tool without the
    /// fixture bodies in the holding vise, which are checked with the part.
    pub(super) fn solids(&self, spindle: bool) -> Vec<(Option<&str>, &(dyn Obstacle + Sync))> {
        let held = self.held.iter().filter(|_| spindle || self.motion.is_some()).map(|h| (None, h as &(dyn Obstacle + Sync)));
        held.chain(self.stocks.iter().map(|(n, s)| (Some(n.as_str()), s as &(dyn Obstacle + Sync)))).collect()
    }

    /// `part` of the tool meets `met` (a fixture when `None`) at `at`, in the toolpath's own
    /// coordinates, so deep and whether that is how far it went in.
    pub(super) fn hit(&self, op: &str, met: Option<&str>, move_index: usize, part: ToolPart, (depth, went_in): (f64, bool), at: [f64; 3]) -> PartHit {
        PartHit {
            operation: op.to_string(),
            move_index,
            kind: if met.is_some() { EventKind::PartCollision { part } } else { EventKind::FixtureCollision { part } },
            depth,
            went_in,
            corners: None,
            at: v(self.frame.point_out(at)),
            run: self.name.clone(),
            met: met.map(str::to_string),
        }
    }
}

impl Runs {
    /// The runs of `su` (as readers take it: `setup_for_readers`), each with its motion; one whose
    /// place can't be worked out is left out of the check and said in `notes`.
    pub(crate) fn of(s: &Session, su: &Setup, notes: &mut Vec<String>) -> Runs {
        let all = su.runs();
        let named = |r: &Run| {
            let vise = if r.use_id.is_empty() {
                "the setup's own place".to_string()
            } else {
                su.workholding.iter().find(|u| u.use_id() == r.use_id).map_or_else(|| r.use_id.clone(), |u| u.def.name.clone())
            };
            format!("{vise} ({})", r.offset.name())
        };
        let holder = all.first().map_or_else(|| su.wcs.offset.name(), |r| r.offset.name());
        let mut out = Runs { runs: Vec::new(), stock: None, holder, ids: Vec::new(), unplaced: Vec::new(), post: Vec::new() };
        if all.len() < 2 {
            return out;
        }
        let placed = solidcraft_cam_fixture::place_setup(su, super::manufacture_toolpath::fixture_stock_box(s, su));
        for (i, r) in all.iter().enumerate() {
            let motion = if i == 0 {
                Some(IDENTITY)
            } else {
                let motion = placed.as_ref().ok().and_then(|p| p.runs.iter().find(|x| x.fixture == r.use_id)).map(|x| x.motion);
                motion.and_then(|m| Frame::new(m.origin, m.x_axis, m.z_axis).ok())
            };
            let Some(motion) = motion else {
                notes.push(format!("the copy in {} was not checked, nor the moves to and from it: its vise could not be placed", named(r)));
                out.unplaced.push(named(r));
                out.post.push(None);
                continue;
            };
            out.post.push(Some(out.runs.len()));
            out.runs.push((named(r), motion));
            out.ids.push(r.use_id.clone());
        }
        out.stock = stock_box_wcs(s, su);
        if out.stock.is_none() && out.is_several() {
            notes.push("the stock in the other vises was not checked: its size could not be worked out".into());
        }
        out
    }

    /// The height (WCS Z) a move between vises goes over at, for drawing it: [`LINK_ABOVE`] over
    /// `passes` (points in the WCS) moved into every run, and every run's stock. The check itself
    /// also goes over every fixture.
    pub(crate) fn link_height(&self, passes: impl Iterator<Item = [f64; 3]>) -> f64 {
        let tops = passes.flat_map(|p| self.runs.iter().map(move |(_, m)| m.point_out(p)[2]));
        tops.fold(self.stock_top(), f64::max) + LINK_ABOVE
    }

    /// The top of the highest copy's stock.
    fn stock_top(&self) -> f64 {
        let corners = self.stock.iter().flat_map(|(lo, hi)| corners(*lo, *hi)).collect::<Vec<_>>();
        self.runs.iter().flat_map(|(_, m)| corners.iter().map(|c| m.point_out(*c)[2])).fold(f64::NEG_INFINITY, f64::max)
    }

    /// The shop names ("Vise 2 (G55)") of the copies whose vise could not be placed.
    pub(crate) fn unplaced(&self) -> &[String] {
        &self.unplaced
    }

    /// The post's order (cam-model `run_visits` over every run the post cuts, placed or not): each
    /// (slot, place in [`Runs::placed`]), `None` for a visit to a copy that could not be placed.
    pub(crate) fn visits(&self, kinds: &[Visit], by: RunOrder) -> Vec<(usize, Option<usize>)> {
        post_order(kinds, &self.post, by)
    }

    /// Each placed run: its shop name, its vise's use id and its motion from the holding vise's
    /// copy in the WCS; the holding run first. One run or none when the setup is cut in one place.
    pub(crate) fn placed(&self) -> impl Iterator<Item = (&str, &str, &Frame)> {
        self.runs.iter().zip(&self.ids).map(|((name, motion), id)| (name.as_str(), id.as_str(), motion))
    }

    pub(super) fn is_several(&self) -> bool {
        self.runs.len() > 1
    }

    /// Run `i`'s shop name when the setup runs more than once.
    pub(super) fn label(&self, i: usize) -> Option<String> {
        self.runs.get(i).filter(|_| self.is_several()).map(|(n, _)| format!("in {n}"))
    }

    /// Whether a vise it is cut in could not be placed, so nothing looks round it.
    pub(super) fn any_unplaced(&self) -> bool {
        !self.unplaced.is_empty()
    }

    /// A toolpath in frame `own` (its coordinates into the design), as it is cut in every vise, the
    /// holding one first; `bodies` are the design's own fixture bodies, in the design.
    pub(super) fn views<'a>(&self, wcs: &Frame, own: &Frame, bodies: Option<&'a (dyn Obstacle + Sync)>) -> Vec<View<'a>> {
        let framed = |frame: Frame| bodies.map(|inner| Framed { inner, frame });
        if !self.is_several() {
            return vec![View { name: None, motion: None, frame: *own, held: framed(*own), stocks: Vec::new() }];
        }
        // The toolpath's own frame into the WCS, for moving it by a run's motion.
        let in_wcs = chained(own, |p| wcs.point_in(p));
        let view = |(k, (_, motion)): (usize, &(String, Frame))| {
            let frame = if k == 0 { *own } else { chained(&in_wcs, |p| wcs.point_out(motion.point_out(p))) };
            let others = self.runs.iter().enumerate().filter(|(j, _)| *j != k);
            let stocks = others.filter_map(|(_, run)| self.stock_in(run, |p| motion.point_out(in_wcs.point_out(p))));
            View { name: self.label(k), motion: (k > 0).then_some(*motion), frame, held: framed(frame), stocks: stocks.collect() }
        };
        self.runs.iter().enumerate().map(view).collect()
    }

    /// The stock held in `run`, and what it is called, for something whose coordinates `to_wcs`
    /// takes to the WCS.
    fn stock_in(&self, (name, motion): &(String, Frame), to_wcs: impl Fn([f64; 3]) -> [f64; 3]) -> Option<(String, OwnedFramed<BoxSolid>)> {
        let (lo, hi) = self.stock?;
        let frame = chained(&IDENTITY, |p| motion.point_in(to_wcs(p)));
        Some((format!("the stock in {name}"), OwnedFramed { inner: BoxSolid { min: v(lo), max: v(hi) }, frame }))
    }

    /// The moves between vises in the posted order (`run_visits` over `visits`, each an operation,
    /// its toolpath and its tool): wherever the next visit is in another run, the tool goes
    /// straight up from where the last pass ended, across over the top of everything, and straight
    /// down to where the next pass starts, every part of it checked against every fixture and every
    /// run's stock. That is lower than the program's machine Z home, so a tool that clears there
    /// clears higher. `bodies` are the design's own fixture bodies.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn check_links(
        &self,
        (s, su): (&Session, &Setup),
        visits: &[(String, &Toolpath, &Tool)],
        slots: &[(Visit, Option<usize>)],
        order: RunOrder,
        wcs: &Frame,
        bodies: Option<&(dyn Obstacle + Sync)>,
        base: &PartCheckOptions,
        cancel: &dyn Fn() -> bool,
        out: &mut PartCheck,
    ) {
        use super::manufacture_fixture_keepout::SAME_FRAME;
        use super::manufacture_toolpath::library_hits_from;
        if !self.is_several() || visits.is_empty() {
            return;
        }
        // A pass's end points in the WCS, in run `r`; `None` for a pass on a tilted plane.
        let ends = |i: usize, r: usize| -> Option<([f64; 3], [f64; 3])> {
            let (_, t, _) = visits.get(i)?;
            let (_, m) = self.runs.get(r).filter(|_| t.work_plane.is_none())?;
            let mut goes = t.moves.iter().filter(|x| !matches!(x.kind, MoveKind::Section { .. } | MoveKind::Manual { .. }));
            let first = goes.next()?;
            let last = goes.next_back().unwrap_or(first);
            // A drill cycle's own point is the hole's top; the tool comes out of it at the height it
            // went in from, the last move before the cycles.
            let mut out = last.to;
            if matches!(last.kind, MoveKind::Cycle { .. }) {
                out[2] = goes.rfind(|x| !matches!(x.kind, MoveKind::Cycle { .. })).unwrap_or(first).to[2].max(out[2]);
            }
            Some((m.point_out(first.to), m.point_out(out)))
        };
        // Over the top of everything: every pass in every run (moved by that run's motion, so a
        // vise on a riser lifts its passes), every fixture, every copy's stock.
        let mut top = self.stock_top();
        for x in visits.iter().filter(|(_, t, _)| t.work_plane.is_none()).flat_map(|(_, t, _)| &t.moves) {
            top = self.runs.iter().map(|(_, m)| m.point_out(x.to)[2]).fold(top, f64::max);
        }
        if let Some((lo, hi)) = bodies.map(Obstacle::bounds) {
            top = corners(a(lo), a(hi)).iter().map(|c| wcs.point_in(*c)[2]).fold(top, f64::max);
        }
        if let Some((_, _, tool)) = visits.first().filter(|_| !su.workholding.is_empty()) {
            let stands = std::cell::Cell::new(f64::NEG_INFINITY);
            let look = |(_, hi): (Vec3, Vec3)| {
                stands.set(hi.z);
                false
            };
            // Whatever can't be read is said where its hits are looked for.
            let _ = library_hits_from(s, su, &SAME_FRAME, tool, (&[], false), &look, cancel);
            top = top.max(stands.get());
        }
        if !top.is_finite() {
            return;
        }
        let height = top + LINK_ABOVE;
        let options = PartCheckOptions {
            radial_stock_to_leave: 0.0,
            axial_stock_to_leave: 0.0,
            flutes_on_feeds: true,
            whole_tool_on_cuts: false,
            ..base.clone()
        };
        // Seen from the WCS, in which the moves are written.
        let beside = bodies.map(|inner| Framed { inner, frame: *wcs });
        let stocks: Vec<_> = self.runs.iter().filter_map(|run| self.stock_in(run, |p| p)).collect();
        let fixtures = beside.iter().map(|b| (None, b as &(dyn Obstacle + Sync)));
        let solids: Vec<(Option<&str>, &(dyn Obstacle + Sync))> =
            fixtures.chain(stocks.iter().map(|(n, b)| (Some(n.as_str()), b as &(dyn Obstacle + Sync)))).collect();
        let mut tilted: Vec<usize> = Vec::new();
        for ((i, r), (j, q)) in link_pairs(slots, &self.post, order) {
            if cancel() {
                out.cancelled = true;
                return;
            }
            let (Some((_, from)), Some((to, _))) = (ends(i, r), ends(j, q)) else {
                // Both ends of a move not checked carry it: each reads as not fully checked.
                tilted.extend([i, j]);
                continue;
            };
            let (Some((op, next, tool)), Some((left, _)), Some((entered, _))) = (visits.get(j), self.runs.get(r), self.runs.get(q)) else { continue };
            let rapid = |p: [f64; 3]| Move { kind: MoveKind::Rapid, to: p, axis: [0.0, 0.0, 1.0], feed: 0.0, role: MoveRole::Auto };
            let moves = vec![rapid(from), rapid([from[0], from[1], height]), rapid([to[0], to[1], height]), rapid(to)];
            let link = Toolpath { moves, work_plane: None, findings: Vec::new(), ..(*next).clone() };
            let way = format!("on the way from {left} to {entered}");
            let view = View { name: Some(way.clone()), motion: None, frame: *wcs, held: None, stocks: Vec::new() };
            // The move is before the toolpath's own first.
            let mut found = Vec::new();
            let drawn = as_a_cutter(tool);
            for (met, solid) in &solids {
                match check_part_on_cores(&link, &drawn, None, Some(*solid), &options, cancel) {
                    Ok(report) => {
                        for e in &report.events {
                            if let EventKind::FixtureCollision { part } = e.kind {
                                found.push(view.hit(op, *met, 0, part, (e.depth, e.went_in), e.at));
                            }
                        }
                        out.partly.extend(left_out_words(&report.left_out).into_iter().map(|w| (op.clone(), format!("{way}, {w}"))));
                    }
                    Err(e) => out.partly.push((op.clone(), format!("{way} it was not checked: {e}"))),
                }
            }
            if !su.workholding.is_empty() {
                match library_hits_from(s, su, &SAME_FRAME, tool, (&link.moves, false), &|_| true, cancel) {
                    Ok((hits, ..)) => found.extend(hits.into_iter().map(|h| view.fixture_hit(op, 0, tool_part(h.body), h.depth, h.at))),
                    Err(e) => out.partly.push((op.clone(), format!("{way} it was not checked against the fixtures: {e}"))),
                }
            }
            out.hits.extend(found);
        }
        out.link_height = Some(height);
        out.link_offset = Some(self.holder.clone());
        tilted.sort_unstable();
        tilted.dedup();
        for (op, ..) in tilted.into_iter().filter_map(|i| visits.get(i)) {
            out.partly.push((op.clone(), "its moves between vises were not checked: one end of them cuts on a tilted plane".to_string()));
        }
    }
}

impl View<'_> {
    /// [`View::hit`] on a fixture of the library, whose depth is to its nearest face.
    pub(super) fn fixture_hit(&self, op: &str, move_index: usize, part: ToolPart, depth: f64, at: [f64; 3]) -> PartHit {
        self.hit(op, None, move_index, part, (depth, false), at)
    }
}

/// The vises of `su`, the one holding the stock first, and why the same part can't be cut in each
/// other one, in words that call the vises by their names ([`solidcraft_doc::manufacture::same_part`]).
#[must_use]
pub fn same_part(su: &Setup) -> Vec<solidcraft_doc::manufacture::SamePart> {
    use solidcraft_doc::manufacture::model::SetupFinding;
    let mut out = solidcraft_doc::manufacture::same_part(su);
    for v in &mut out {
        let Some(why) = v.why.take() else { continue };
        let said = solidcraft_cam_sheet::by_name(&SetupFinding::RunLeftOut { fixture: v.use_id.clone(), why }, &su.workholding);
        v.why = if let SetupFinding::RunLeftOut { why, .. } = said { Some(why) } else { None };
    }
    out
}

/// The part of the tool a library fixture is met by, as cam-sim calls it.
pub(super) fn tool_part(body: solidcraft_cam_toolpath::fixtures::ToolBody) -> ToolPart {
    use solidcraft_cam_toolpath::fixtures::ToolBody;
    match body {
        ToolBody::Flutes => ToolPart::Flutes,
        ToolBody::Shank => ToolPart::Shank,
        ToolBody::Holder => ToolPart::Holder,
    }
}

/// How the post takes an operation with its toolpath `t` (cam-model's `post_slot`, the one rule
/// for the post, Simulate's check and its playback): a Manual NC entry is typed where it stands; no
/// toolpath or no moves, or a tool not in the program is left out; the rest cuts.
pub(crate) fn post_visit(mfg: &solidcraft_doc::manufacture::Manufacture, t: Option<&Toolpath>) -> Visit {
    let Some(t) = t else { return Visit::LeftOut };
    match post_slot(t, &mfg.tools) {
        Ok(Some(_)) => Visit::Cuts,
        Ok(None) => Visit::Typed,
        Err(_) => Visit::LeftOut,
    }
}

/// `run_visits` over every run in `post` (each run's place among the placed ones, `None` when
/// unplaced), as (slot, placed run).
pub(super) fn post_order(kinds: &[Visit], post: &[Option<usize>], by: RunOrder) -> Vec<(usize, Option<usize>)> {
    run_visits(kinds, post.len(), by).into_iter().map(|(j, r)| (j, post.get(r).copied().flatten())).collect()
}

/// The moves between vises in the post's order: each a pair of cutting visits, (place in `visits`,
/// placed run) from and to, one after the other with different runs. A Manual NC entry between
/// them goes up to Z home where it stands and a left-out one is not posted, so neither breaks a
/// pair. A move to or from a copy that could not be placed (`None` in `post`) is not checked, and
/// none is made up around it: the post never moves straight past it.
pub(super) fn link_pairs(slots: &[(Visit, Option<usize>)], post: &[Option<usize>], by: RunOrder) -> Vec<((usize, usize), (usize, usize))> {
    let kinds: Vec<Visit> = slots.iter().map(|(k, _)| *k).collect();
    let cuts: Vec<(usize, Option<usize>)> =
        post_order(&kinds, post, by).into_iter().filter_map(|(j, r)| slots.get(j).and_then(|(_, i)| *i).map(|i| (i, r))).collect();
    let pair = |w: &[(usize, Option<usize>)]| match w {
        &[(i, Some(r)), (j, Some(q))] if r != q => Some(((i, r), (j, q))),
        _ => None,
    };
    cuts.windows(2).filter_map(pair).collect()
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

/// The corners of the box `lo`..`hi`.
fn corners(lo: [f64; 3], hi: [f64; 3]) -> [[f64; 3]; 8] {
    std::array::from_fn(|i| std::array::from_fn(|k| if i >> k & 1 == 0 { lo[k] } else { hi[k] }))
}

/// The stock's box in the WCS before anything is cut: a box stock's own, a cylinder's or a tube's
/// box, a body's or an earlier setup's measured box; `None` when it can't be measured.
pub(super) fn stock_box_wcs(s: &Session, su: &Setup) -> Option<([f64; 3], [f64; 3])> {
    solidcraft_cam_fixture::stock_bounds(&su.stock, super::manufacture_toolpath::fixture_stock_box(s, su)).ok()
}

/// [`Framed`] owning its solid (an analytic one made for the ask).
struct OwnedFramed<T: Obstacle + Sync> {
    inner: T,
    frame: Frame,
}

impl<T: Obstacle + Sync> OwnedFramed<T> {
    fn seen(&self) -> Framed<'_> {
        Framed { inner: &self.inner, frame: self.frame }
    }
}

impl<T: Obstacle + Sync> Obstacle for OwnedFramed<T> {
    fn signed_distance(&self, p: Vec3) -> Result<f64, ObstacleError> {
        self.seen().signed_distance(p)
    }
    fn signed_distance_over(&self, p: Vec3, want: f64) -> Result<f64, ObstacleError> {
        self.seen().signed_distance_over(p, want)
    }
    fn signed_distances(&self, points: &[Vec3]) -> Result<Vec<f64>, ObstacleError> {
        self.seen().signed_distances(points)
    }
    fn box_bounds(&self, min: Vec3, max: Vec3) -> Option<Result<(f64, f64), ObstacleError>> {
        self.seen().box_bounds(min, max)
    }
    fn bounds(&self) -> (Vec3, Vec3) {
        self.seen().bounds()
    }
    fn min_over_disc(&self, center: Vec3, normal: Vec3, radius: f64) -> Option<Result<f64, ObstacleError>> {
        self.seen().min_over_disc(center, normal, radius)
    }
    fn misses_cylinder(&self, base: Vec3, axis: Vec3, h0: f64, h1: f64, radius: f64) -> Option<Result<bool, ObstacleError>> {
        self.seen().misses_cylinder(base, axis, h0, h1, radius)
    }
}

fn v(a: [f64; 3]) -> Vec3 {
    Vec3::new(a[0], a[1], a[2])
}

fn a(v: Vec3) -> [f64; 3] {
    [v.x, v.y, v.z]
}
