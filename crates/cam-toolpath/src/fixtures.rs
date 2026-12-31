//! Keeping 2.5D toolpaths out of the setup's fixtures (cam-plan "Plan - Fixture keep-out for 2.5D
//! toolpaths (2026-12-06)").
//!
//! The engine hands a strategy the vise jaws, clamps, plates, parallels and the design's own
//! fixture bodies through [`Fixtures`]: a superset of each fixture's material in a band of
//! heights, named by fixture. The tool is a column of bands over its tip (the flutes, then the
//! shank, then each holder segment), each with its own radius; at depth `z` its centre must stay
//! out of
//!
//! `K(z) = ⋃ᵢ section(z + aᵢ, R + bᵢ) ⊕ (ρᵢ + radial)`
//!
//! where `R` is the retract height, and the band at the tip starts `axial` below it, so a fixture
//! just under a floor is kept off too. `radial` and `axial` are the operation's fixture avoid
//! distances ([`Fixtures::avoid`]: the operation's, else the setup's, else the shop's .100"). The band reaches up to `R`, not only to `z`: a point outside
//! `K(z)` is clear for the cutting at `z` and for every height the tool passes coming down to it
//! from the retract height (Verify Vera: every descent checked down the whole column). The
//! retract and clearance heights are raised above the tallest fixture plus the clearance
//! ([`KeepOut::lift`]), so every link and rapid at those heights passes over all of them.
//!
//! Area clearing (the pocket, the 2D adaptive, rest or not, and the face) and holes (drilling
//! and thread milling: a hole whose tool centres meet `K` at any depth is skipped whole, never
//! cut partway) keep out. Path following comes in the next step of the plan; until then those
//! strategies cut as before and name each fixture as [`FindingKind::FixtureUnchecked`], so Post
//! holds the program for its own check.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};

use cad_values::{Region2, Seg2};
use solidcraft_cam_model::{Finding, FindingKind, FixtureAvoid, Passes, Tool, ToolKind};
use solidcraft_cam_surface::stage_times;
use solidcraft_kernel_api::BoolOp;
use solidcraft_kernel_api::regions::{RegionPlace, Regions};

use solidcraft_math::{Aabb2, prelude::*};

use crate::offset::offset_regions;
use crate::place::Places;
use crate::probe::Obstacle;
use crate::remaining::combine;
use crate::resolve;
use crate::{Loop2, ToolpathError, Vec2};

/// How far the tool is kept from a fixture's material when nothing sets it (mm): the shop's
/// default, .100" both ways ([`FixtureAvoid::DEFAULT`]; George, 2026-12-16: "Let's default to
/// .1in"). It was a fixed 1.0 mm before the setting.
pub const FIXTURE_CLEARANCE: f64 = FixtureAvoid::DEFAULT.radial;

/// The radius of the disc a hole's tool centers are checked in when they all lie on its axis
/// (a drill): a point, made a region (mm).
pub(crate) const HOLE_CENTRE: f64 = 0.01;

/// How much wider than the true fixture material a section may be read (mm).
pub const FIXTURE_SECTION_TOL: f64 = 0.05;

/// The setup's fixtures in the operation's frame (the WCS, or the work plane for 3+2).
pub trait Fixtures {
    /// The fixture material anywhere in the band of heights `low..=high`, seen along the frame's
    /// Z: regions in the frame's XY plane, each with the fixture it came from, holding every
    /// point of that fixture's material in the band, widened by `tol` (a superset).
    ///
    /// # Errors
    /// A fixture that cannot be read, in words.
    fn section(&self, low: f64, high: f64, tol: f64) -> Result<Vec<(String, Region2)>, String>;
    /// A height at or above the highest fixture point, if there is any fixture.
    fn top(&self) -> Option<f64>;
    /// A height at or above every point of fixture `name` within `reach` of `at`, seen from above;
    /// `None` where that is not told (`top` is then all that is known). A riser's corner is not as
    /// tall as the vise standing on another.
    fn top_near(&self, _name: &str, _at: Vec2, _reach: f64) -> Option<f64> {
        None
    }
    /// The fixtures the engine could not check (a model missing, changed or not read), each with
    /// the reason. They count as unknown, never as clear.
    fn unchecked(&self) -> Vec<(String, String)>;
    /// Every checked fixture's name.
    fn names(&self) -> Vec<String>;
    /// How far the operation keeps off these fixtures: sideways from each tool band (`radial`)
    /// and under the tool's tip and over the tallest fixture (`axial`). The engine gives
    /// [`FixtureAvoid::of`] the setup's and the operation's; fixtures the operation ignores are
    /// left out of [`Fixtures::section`] and [`Fixtures::names`] altogether.
    fn avoid(&self) -> FixtureAvoid {
        FixtureAvoid::DEFAULT
    }
    /// What to call the piece of fixture `name` that is within `reach` of `at` somewhere in the
    /// heights `low..=high`: a vise's parallels or jaw, not only the vise. `None`: `name` will do.
    fn piece(&self, _name: &str, _at: Vec2, _reach: f64, _low: f64, _high: f64) -> Option<String> {
        None
    }
    /// The fixtures the operation ignores, as [`Fixtures`] of their own (their `unchecked`: those
    /// that could not be read): cuts are not kept off them, links still go over or past them.
    fn ignored(&self) -> Option<&dyn Fixtures> {
        None
    }
    /// The setup's other part bodies (not the ones the operation's picks are on), kept off with
    /// the fixtures but by [`Fixtures::part_stock`] instead of the avoid distances: a part body
    /// may stand against the picked one, so only a cut into it is left out.
    fn parts(&self) -> &[Obstacle] {
        &[]
    }
    /// The setup's part where the operation is made from other bodies in its place: the flutes may
    /// cut into it, a wider shank, the holder and every link keep off it.
    fn real_part(&self) -> &[Obstacle] {
        &[]
    }
    /// The part body a 2D contour's or chamfer's own picks are on, where it stands over the picked edges
    /// ([`OwnSection`]).
    fn own_part(&self) -> &[OwnSection] {
        &[]
    }
    /// How far past the picked part's own walls the operation cuts on purpose (mm, 0 or less:
    /// negative stock to leave).
    fn past_own_part(&self) -> f64 {
        0.0
    }
    /// The radial stock the operation leaves, left on the other part bodies too (mm).
    fn part_stock(&self) -> f64 {
        0.0
    }
    /// Told that the cut was not kept off `name`, whose outline the kernel could not work with.
    /// Whether it will be said to the user: where it won't, the operation is refused instead.
    fn not_kept(&self, name: &str) -> bool {
        let _ = name;
        false
    }
    /// Whether the person has stopped the toolpath: a body's many outlines take a while to grow.
    fn stopped(&self) -> bool {
        false
    }
    /// Where the outlines grown and joined for these fixtures are kept, shared by every [`KeepOut`]
    /// made from them. None of its own: each keep-out keeps its own.
    fn kept(&self) -> FixturesGrown {
        FixturesGrown::default()
    }
}

/// The outlines of the fixtures grown and joined, with the sections they were made of: every depth over the same steps of a vise asks for the same ones.
#[derive(Clone, Default)]
pub struct FixturesGrown(Arc<Mutex<Vec<(Met, Arc<Named>)>>>);

/// The fixture sections the bands of a tool meet, each with its fixture and how far it is grown.
type Met = Vec<(String, Region2, f64)>;

/// Outlines by whose they are.
type Named = Vec<(String, Vec<Region2>)>;

/// How many of these are kept: a vise of many steps has one for each of its heights.
const FIXTURES_KEPT: usize = 256;

impl FixturesGrown {
    fn get(&self, of: &Met) -> Option<Arc<Named>> {
        self.0.lock().ok()?.iter().rev().find(|(had, _)| had == of).map(|(_, grown)| grown.clone())
    }

    fn put(&self, of: Met, grown: Arc<Named>) {
        if let Ok(mut kept) = self.0.lock()
            && kept.len() < FIXTURES_KEPT
        {
            kept.push((of, grown));
        }
    }
}

/// The picked part body itself over a slab of heights, for a 2D contour or chamfer: following a
/// picked loop all the way round can lead through the part (George's comparison parts 8 and 10,
/// 2026-12-22: two floors either side of a round bar, each one's outline running under the bar
/// between them; a chamfer on a pocket floor's open side, carried on round into the walls).
/// Unlike an [`Obstacle`] this is never larger than the body: a wall that slopes or curves is
/// given as sections at single heights (`bottom` = `top`), so a bull nose is not kept out of the
/// fillet it is there to cut.
#[derive(Clone, Debug, PartialEq)]
pub struct OwnSection {
    pub name: String,
    pub regions: Vec<Region2>,
    pub bottom: f64,
    pub top: f64,
    /// The height of the edges a chamfer was picked on that this stands over, for a cut along
    /// those edges alone: picks at several heights have sections for each. None for a contour,
    /// kept out at every depth.
    pub over: Option<f64>,
}

/// The heights over a floor (mm) where a cutter of `corner_radius` is worth checking against a
/// sloped or curved wall: just over the floor, then up the corner in even steps out from its centre.
pub fn corner_heights(corner_radius: f64) -> Vec<f64> {
    let mut heights = vec![1.5 * PART_TOUCH];
    if corner_radius.is_finite() && corner_radius > 0.0 {
        let up = (1..=8).map(|k| f64::from(k) / 8.0).map(|x| corner_radius * (1.0 - (1.0 - x * x).max(0.0).sqrt()));
        heights.extend(up.filter(|h| *h > 2.0 * PART_TOUCH));
    }
    heights
}

/// The cutter's own radius `h` over its tip: its corner or its cone, then its sides, whatever its
/// flute length. A dovetail narrows going up and a tapered mill widens. None for a cutter that
/// doesn't cut along a wall (a drill, a tap, a probe).
fn cutter_radius_at(tool: &Tool, h: f64) -> Option<f64> {
    use ToolKind::{BallEndMill, CenterDrill, ChamferMill, CounterSink, DovetailMill, Drill, LollipopMill, Probe, SpotDrill, Tap};
    let ok = |v: f64| v.is_finite() && v > 0.0;
    if !ok(tool.diameter) {
        return None;
    }
    let (r, h) = (tool.diameter / 2.0, h.max(0.0));
    let slope = tool.taper_angle.filter(|a| ok(*a) && *a < std::f64::consts::FRAC_PI_2 - 1e-3).map_or(0.0, f64::tan);
    match tool.kind {
        Drill | CenterDrill | Tap | Probe => return None,
        ChamferMill | CounterSink | SpotDrill => {
            let half = tool.tip_angle.map(|a| a / 2.0).filter(|a| a.is_finite() && *a > 1e-3 && *a < std::f64::consts::FRAC_PI_2 - 1e-3)?;
            let flat = tool.tip_diameter.filter(|d| ok(*d)).unwrap_or(0.0) / 2.0;
            return Some((flat + h * half.tan()).min(r));
        }
        // A ball on a neck: over its middle it narrows again.
        LollipopMill => return Some((r * r - (h - r) * (h - r)).max(0.0).sqrt()),
        _ => {}
    }
    let corner = if tool.kind == BallEndMill { r } else { tool.corner_radius.clamp(0.0, r) };
    let up = (corner - h).max(0.0);
    let side = if tool.kind == DovetailMill { -h * slope } else { h * slope };
    Some((r - corner + (corner * corner - up * up).max(0.0).sqrt() + side).max(0.0))
}

/// The widest the tool is anywhere from `low` to `high` over its tip: its cutter as far up as the
/// flutes go, then its body ([`body_radius`]). None where neither is known.
pub(crate) fn widest(tool: &Tool, low: f64, high: f64) -> Option<f64> {
    let flutes = if tool.flute_length.is_finite() && tool.flute_length > 0.0 { tool.flute_length } else { f64::INFINITY };
    let cutter = || {
        // Every outline here is widest at one end of the stretch, but a lollipop's at its middle.
        let end = high.min(flutes).max(low);
        let middle = (tool.kind == ToolKind::LollipopMill).then(|| (tool.diameter / 2.0).clamp(low, end));
        [Some(low), Some(end), middle].into_iter().flatten().filter_map(|h| cutter_radius_at(tool, h)).reduce(f64::max)
    };
    let cut = if low <= flutes { cutter() } else { None };
    let body = if high > flutes { body_radius(tool, flutes, low) } else { None };
    match (cut, body) {
        // A cutter not drawn here: nothing says its body reaches the part where it doesn't.
        (None, _) if low <= flutes => None,
        (cut, body) => cut.into_iter().chain(body).reduce(f64::max),
    }
}

/// The tool's radius over its flutes: the widest of its neck, what is drawn over it, and its shank,
/// and no wider than the cutter, or as wide where that is not known. A holder wider than that is
/// left to Simulate, as a contour down a tall wall is still made with it. A face mill's body is as
/// wide as its cutter up to its shoulder, or all the way up where no shoulder is given: `low` is
/// how far over the tip the stretch asked about starts.
fn body_radius(tool: &Tool, flutes: f64, low: f64) -> Option<f64> {
    let ok = |d: &f64| d.is_finite() && *d > 0.0;
    let cutter = Some(tool.diameter).filter(ok)? / 2.0;
    let cutter = cutter_radius_at(tool, flutes).map_or(cutter, |r| r.max(cutter));
    let shoulder = Some(tool.shoulder_length).filter(|s| s.is_finite() && *s > flutes);
    if tool.kind == ToolKind::FaceMill && shoulder.is_none_or(|s| low < s) {
        return Some(cutter);
    }
    let drawn = tool.shaft.iter().flat_map(|s| [s.lower_diameter, s.upper_diameter]);
    let body = drawn.chain(tool.neck_diameter).chain([tool.shaft_diameter]).filter(ok).reduce(f64::max);
    Some(body.map_or(cutter, |d| (d / 2.0).min(cutter)))
}

/// How far a cut may touch an other part body before it counts as in the way (mm): a wall flush
/// with the picked body's, or a floor at the other body's top, is cut along, not left out. Less
/// than half a thousandth of an inch.
pub const PART_TOUCH: f64 = 0.01;

/// How far over the highest other part body the links and rapids run (mm).
pub const PART_CLEAR_OVER: f64 = 1.0;

/// What one operation keeps out of: the setup's fixtures, when any are given, and its other
/// part bodies (George's comparison part 3, 2026-12-22: a contour round a plate ran through the
/// two corner bodies beside it).
pub(crate) struct Surroundings<'a> {
    pub fixtures: Option<&'a dyn Fixtures>,
    pub parts: &'a [Obstacle],
    pub real: &'a [Obstacle],
    pub own: &'a [OwnSection],
    pub stock: f64,
    pub stop: crate::Stop<'a>,
    /// What the cut was not kept off after all ([`Fixtures::not_kept`]).
    pub not_kept: Mutex<BTreeSet<String>>,
    pub grown: FixturesGrown,
}

impl Surroundings<'_> {
    /// What the cut was not kept off so far, taken out.
    pub(crate) fn take_not_kept(&self) -> BTreeSet<String> {
        self.not_kept.lock().map(|mut l| std::mem::take(&mut *l)).unwrap_or_default()
    }

    /// `names` put back in ([`Surroundings::take_not_kept`]).
    pub(crate) fn put_not_kept(&self, names: BTreeSet<String>) {
        if let Ok(mut l) = self.not_kept.lock() {
            l.extend(names);
        }
    }

    /// A red finding for each body and fixture the cut was not kept off.
    pub fn not_kept_findings(&self, at: [f64; 3]) -> Vec<Finding> {
        let lost = self.not_kept.lock().map(|l| l.clone()).unwrap_or_default();
        let part = |n: &str| self.parts.iter().chain(self.real).any(|o| o.name == n) || self.own.iter().any(|o| o.name == n);
        let said = |name: String| {
            let kind = if part(&name) {
                let why =
                    format!("The outline of {name} could not be worked out here, so the tool was not kept out of it: check this toolpath beside it");
                FindingKind::PartNotKept { body: name, why }
            } else {
                let reason = "its outline could not be worked out here, so the tool was not kept out of it".to_string();
                FindingKind::FixtureUnchecked { fixture: name, reason }
            };
            Finding { at, kind }
        };
        lost.into_iter().map(said).collect()
    }
}

impl Fixtures for Surroundings<'_> {
    fn section(&self, low: f64, high: f64, tol: f64) -> Result<Vec<(String, Region2)>, String> {
        self.fixtures.map_or(Ok(Vec::new()), |f| f.section(low, high, tol))
    }
    fn top(&self) -> Option<f64> {
        self.fixtures.and_then(|f| f.top())
    }
    fn top_near(&self, name: &str, at: Vec2, reach: f64) -> Option<f64> {
        self.fixtures.and_then(|f| f.top_near(name, at, reach))
    }
    fn unchecked(&self) -> Vec<(String, String)> {
        self.fixtures.map_or_else(Vec::new, |f| f.unchecked())
    }
    fn names(&self) -> Vec<String> {
        self.fixtures.map_or_else(Vec::new, |f| f.names())
    }
    fn avoid(&self) -> FixtureAvoid {
        self.fixtures.map_or(FixtureAvoid::DEFAULT, |f| f.avoid())
    }
    fn piece(&self, name: &str, at: Vec2, reach: f64, low: f64, high: f64) -> Option<String> {
        self.fixtures.and_then(|f| f.piece(name, at, reach, low, high))
    }
    fn ignored(&self) -> Option<&dyn Fixtures> {
        self.fixtures.and_then(|f| f.ignored())
    }
    fn parts(&self) -> &[Obstacle] {
        self.parts
    }
    fn real_part(&self) -> &[Obstacle] {
        self.real
    }
    fn own_part(&self) -> &[OwnSection] {
        self.own
    }
    fn past_own_part(&self) -> f64 {
        if self.stock.is_finite() { self.stock.min(0.0) } else { 0.0 }
    }
    fn part_stock(&self) -> f64 {
        if self.stock.is_finite() { self.stock.max(0.0) } else { 0.0 }
    }
    fn not_kept(&self, name: &str) -> bool {
        self.not_kept.lock().map(|mut l| l.insert(name.to_string())).is_ok()
    }
    fn stopped(&self) -> bool {
        self.stop.check().is_err()
    }
    fn kept(&self) -> FixturesGrown {
        self.grown.clone()
    }
}

/// The box round `region`, and whether it fills it: four sides square to the frame.
fn boxed(region: &Region2) -> (Aabb2, bool) {
    let mut around = Aabb2 { min: Vec2::new(f64::INFINITY, f64::INFINITY), max: Vec2::new(f64::NEG_INFINITY, f64::NEG_INFINITY) };
    for b in region.outer.segs.iter().map(|s| s.bounds()) {
        around.min = Vec2::new(around.min.x.min(b.min.x), around.min.y.min(b.min.y));
        around.max = Vec2::new(around.max.x.max(b.max.x), around.max.y.max(b.max.y));
    }
    let square = |s: &Seg2| matches!(s, Seg2::Line { a, b } if a.x == b.x || a.y == b.y);
    let wide = around.max - around.min;
    let full = region.holes.is_empty() && region.outer.segs.len() == 4 && region.outer.segs.iter().all(square);
    (around, full && region.outer.signed_area().abs() >= wide.x * wide.y * (1.0 - 1e-12))
}

/// `new` joined to the first of `sets` the kernel joins it to, or a set of its own: material kept
/// off in several overlapping pieces is kept off all the same. A join the kernel refuses (faces of
/// touching bodies a hair apart: George's bar, 2026-12-23) used to lose the whole toolpath. Once
/// [`JOINS_REFUSED`] sets stand apart no more joins are tried.
fn join_or_keep<K: Regions>(kernel: &K, sets: &mut Vec<Vec<Region2>>, new: Vec<Region2>) {
    if new.is_empty() {
        return;
    }
    if sets.len() <= JOINS_REFUSED
        && let Some(last) = sets.last_mut()
        && let Ok(both) = combine(kernel, last, &new, BoolOp::Union)
    {
        *last = both;
        return;
    }
    sets.push(new);
}

/// Whether `a` and `b` surely have nothing in common: no sides of theirs meet, and neither holds a
/// loop of the other. Told without the kernel's join, which a body of many outlines would ask for
/// at each of them.
fn apart<K: Regions>(kernel: &K, a: &[Region2], b: &[Region2]) -> Result<bool, ToolpathError> {
    let laid: Vec<Places<'_>> = a.iter().map(Places::new).collect();
    let sides = |of: &[Region2]| -> Vec<Seg2> { of.iter().flat_map(Region2::loops).flat_map(|l| l.segs.clone()).collect() };
    let known = |of: &[Seg2]| of.iter().all(|s| matches!(s, Seg2::Line { .. } | Seg2::Arc { .. }));
    let (of_a, of_b) = (sides(a), sides(b));
    if !known(&of_a) || !known(&of_b) {
        return Ok(false);
    }
    let mut met = Vec::new();
    for s in &of_b {
        for r in &laid {
            r.meets(s, &mut met);
        }
        if !met.is_empty() {
            return Ok(false);
        }
    }
    let starts = |of: &[Region2]| -> Vec<Vec2> { of.iter().flat_map(Region2::loops).filter_map(|l| l.segs.first()).map(|s| s.start()).collect() };
    for p in starts(b) {
        for r in &laid {
            if r.place(kernel, p)? != RegionPlace::Outside {
                return Ok(false);
            }
        }
    }
    for p in starts(a) {
        for r in b {
            if crate::place::place_of(kernel, r, p)? != RegionPlace::Outside {
                return Ok(false);
            }
        }
    }
    Ok(true)
}

/// How many refused joins are met before the rest is kept apart without trying: a refusal is slow.
const JOINS_REFUSED: usize = 4;

/// `regions` (overlapping or not) grown by `by`: together, else one at a time, else with
/// its crumbs apart. The second is whether one could not be grown at all, and is missing.
pub(crate) fn grown_apart<K: Regions>(kernel: &K, sets: Vec<Vec<Region2>>, by: f64) -> Result<(Vec<Vec<Region2>>, bool), ToolpathError> {
    let (mut out, mut lost) = (Vec::new(), false);
    for set in sets {
        match offset_regions(kernel, &set, by) {
            Ok(grown) => out.push(grown),
            Err(ToolpathError::Kernel(_)) => {
                for r in &set {
                    match offset_regions(kernel, std::slice::from_ref(r), by) {
                        Ok(grown) => out.push(grown),
                        Err(ToolpathError::Kernel(why)) => {
                            let apart = crate::crumbs::grown_without(kernel, r, by);
                            if apart.is_none() {
                                log::warn!("an outline to keep off could not be grown by {by:.6} mm: {why}");
                            }
                            lost |= apart.is_none();
                            out.extend(apart.into_iter().flatten());
                        }
                        Err(e) => return Err(e),
                    }
                }
            }
            Err(e) => return Err(e),
        }
    }
    out.retain(|g| !g.is_empty());
    Ok((out, lost))
}

/// The height every link and rapid must stay at or above: over the tallest fixture by the axial
/// avoid distance, the ones the operation ignores included, and over the highest other part body,
/// the setup's own part where another body is cut in its place, or the picked one where it stands
/// over its edges, by [`PART_CLEAR_OVER`].
fn clear_height(fixtures: &dyn Fixtures) -> Option<f64> {
    let over = fixtures.top().filter(|t| t.is_finite()).map(|t| t + avoid_of(fixtures).axial);
    let tops = fixtures.parts().iter().chain(fixtures.real_part()).map(|o| o.top).chain(fixtures.own_part().iter().map(|s| s.top));
    let parts = tops.map(|t| t + PART_CLEAR_OVER).filter(|t| t.is_finite());
    // Those the operation ignores too: its cuts are not kept off them, its links go over them.
    let ignored = fixtures.ignored().and_then(clear_height);
    over.into_iter().chain(parts).chain(ignored).reduce(f64::max)
}

/// Each fixture in the way called by the piece of it that is there, a vise's parallels or jaw,
/// in place of its id in the setup ([`Fixtures::piece`]). A finding stands at the depth of the
/// cut, and what holds that cut back may be a jaw just under it, not touched: looked for as low as
/// the axial avoid distance reaches, then further and further off, so the id is never left.
pub fn call_by_piece(findings: &mut [Finding], fixtures: &dyn Fixtures, tool: &Tool) {
    let ids = fixtures.names();
    let off = avoid_of(fixtures);
    let reach = Column::of(tool).bands.iter().map(|b| b.radius).fold(0.0, f64::max) + off.radial;
    for f in findings {
        let [x, y, z] = f.at;
        if let FindingKind::FixtureBlocked { fixture, .. } = &mut f.kind
            && ids.contains(fixture)
        {
            let at = Vec2::new(x, y);
            let near = |low: f64| fixtures.piece(fixture, at, reach, low, f64::INFINITY);
            let wider = || {
                (0..NAME_REACH_DOUBLINGS).find_map(|i| fixtures.piece(fixture, at, reach * f64::from(1_u32 << i), f64::NEG_INFINITY, f64::INFINITY))
            };
            if let Some(piece) = near(z).or_else(|| near(z - off.axial)).or_else(wider) {
                *fixture = piece;
            }
        }
    }
}

/// How often [`call_by_piece`] doubles its reach for a name: from a tool's width past any table.
const NAME_REACH_DOUBLINGS: u32 = 16;

/// Steps a smaller clearance is offered in, mm: .001".
pub(crate) const LESS_STEP: f64 = 0.0254;

/// For each fixture in the way only because the tool runs close over it, down to `lowest`: the
/// place of its finding in `findings`, the clearance over it now and the one that lets it by, whole thousandths, so nobody has to guess it (George's part in low
/// jaws, 2026-12-24: the shop runs .0036" over them and the .100" default left the sides uncut).
/// A fixture that stands higher than the cut anywhere is left out: how close it may come depends
/// on the path beside it. Called before [`call_by_piece`], with the fixtures' own names.
pub(crate) fn cut_with_less(findings: &[Finding], fixtures: &dyn Fixtures, lowest: f64) -> Vec<(usize, [f64; 2])> {
    let off = avoid_of(fixtures);
    let Some(top) = fixtures.top() else { return Vec::new() };
    let mut out = Vec::new();
    let mut said: BTreeSet<&str> = BTreeSet::new();
    for (i, f) in findings.iter().enumerate() {
        let FindingKind::FixtureBlocked { fixture, .. } = &f.kind else { continue };
        if !said.insert(fixture) {
            continue;
        }
        let low = lowest.min(f.at[2]);
        let clears = |by: f64| {
            let found = fixtures.section(low - by, top.max(low) + 1.0, FIXTURE_SECTION_TOL);
            found.is_ok_and(|s| !s.iter().any(|(n, _)| n == fixture))
        };
        if clears(off.axial) {
            continue;
        }
        // The most whole steps that clear, by halves: `under` clears, `over` does not.
        let (mut under, mut over) = (0_i32, (off.axial / LESS_STEP).min(1e6).ceil() as i32);
        while over - under > 1 {
            let mid = under + (over - under) / 2;
            if clears(f64::from(mid) * LESS_STEP) { under = mid } else { over = mid }
        }
        if under > 0 {
            out.push((i, [off.axial, f64::from(under) * LESS_STEP]));
        }
    }
    out
}

/// A note for each of `less` ([`cut_with_less`]), by the name its fixture is called now.
pub(crate) fn say_less(findings: &mut Vec<Finding>, less: &[(usize, [f64; 2])]) {
    for (i, lengths) in less {
        let Some(Finding { at, kind: FindingKind::FixtureBlocked { fixture, .. } }) = findings.get(*i) else { continue };
        // A Note's braces stand for its lengths; a name keeps none.
        let name = fixture.replace(['{', '}'], "");
        let text = format!(
            "Clearance to fixtures (Floor) is {{}}. At {{}} the tool runs over {name} and this is cut: set it in the setup, or on this toolpath"
        );
        let note = Finding { at: *at, kind: FindingKind::note(text, lengths) };
        findings.push(note);
    }
}

/// The avoid distances of `fixtures`, each finite and at least zero (a bad value reads as the
/// shop's default, never as no clearance).
pub(crate) fn avoid_of(fixtures: &dyn Fixtures) -> FixtureAvoid {
    let a = fixtures.avoid();
    if a.is_valid() { a } else { FixtureAvoid::DEFAULT }
}

/// How many steps a chamfer mill's cone is read in ([`Column::beside_a_part`]).
const CONE_STEPS: u32 = 16;

/// One band of the tool column: heights `low..high` above the tip, radius `radius`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Band {
    pub low: f64,
    pub high: f64,
    pub radius: f64,
}

/// The furthest out any part of `tool` stands from its axis, its shank and holder too, mm.
#[must_use]
pub fn reach_of(tool: &Tool) -> f64 {
    Column::of(tool).bands.iter().map(|b| b.radius).fold(0.0, f64::max)
}

/// What part of the tool a [`Band`] is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolBody {
    Flutes,
    Shank,
    Holder,
}

/// The tool as bands over its tip, each a cylinder holding that part (a superset of the tool).
#[derive(Clone, Debug, PartialEq)]
pub struct Column {
    pub bands: Vec<Band>,
    /// How high over the tip the tool's own bands end and the holder's begin.
    pub shank_to: f64,
    /// Whether the tool has a holder; without one only the flutes and shank are kept out.
    pub holder: bool,
}

impl Column {
    /// The flutes (the tool's radius up to the flute length), the shank (its radius up to the
    /// stick-out, the body length) and each holder segment (the larger of its two radii),
    /// stacked as the simulation stacks them. A size that is not a usable length falls back to
    /// the cutting radius, so the column is never thinner than the flutes.
    pub fn of(tool: &Tool) -> Column {
        let ok = |v: f64| v.is_finite() && v > 0.0;
        let r = if ok(tool.diameter) { tool.diameter / 2.0 } else { 0.0 };
        let flute = if ok(tool.flute_length) { tool.flute_length } else { 0.0 };
        let stick = if ok(tool.body_length) && tool.body_length > flute { tool.body_length } else { flute };
        let shank = if ok(tool.shaft_diameter) { (tool.shaft_diameter / 2.0).max(r) } else { r };
        let mut bands = vec![Band { low: 0.0, high: flute, radius: r }];
        if stick > flute {
            bands.push(Band { low: flute, high: stick, radius: shank });
        }
        let mut h = stick;
        if let Some(holder) = &tool.holder {
            for s in &holder.segments {
                if !(ok(s.height) && s.lower_diameter.is_finite() && s.upper_diameter.is_finite()) {
                    continue;
                }
                bands.push(Band { low: h, high: h + s.height, radius: (s.lower_diameter.max(s.upper_diameter) / 2.0).max(shank) });
                h += s.height;
            }
        }
        Column { bands, shank_to: stick, holder: tool.holder.as_ref().is_some_and(|h| !h.segments.is_empty()) }
    }

    /// The column other part bodies are kept out of: as [`Column::of`], with a chamfer mill's
    /// point as steps up its cone, each as wide as the cone at the step's top (still never
    /// thinner than the tool). A chamfer only a few thousandths deep then runs along an edge with
    /// another body beside it, where the full diameter would leave the edge out.
    pub fn beside_a_part(tool: &Tool) -> Column {
        let mut column = Column::of(tool);
        let half = tool.tip_angle.map(|a| a / 2.0).filter(|a| a.is_finite() && *a > 1e-3 && *a < std::f64::consts::FRAC_PI_2 - 1e-3);
        let (ToolKind::ChamferMill, Some(half), Some(flutes)) = (tool.kind, half, column.bands.first().copied()) else { return column };
        let flat = tool.tip_diameter.filter(|d| d.is_finite() && *d > 0.0).unwrap_or(0.0) / 2.0;
        let cone = ((flutes.radius - flat) / half.tan()).min(flutes.high);
        if !(cone.is_finite() && cone > 0.0) {
            return column;
        }
        let step = cone / f64::from(CONE_STEPS);
        let mut bands: Vec<Band> = (0..CONE_STEPS)
            .map(|i| Band {
                low: f64::from(i) * step,
                high: f64::from(i + 1) * step,
                radius: (flat + f64::from(i + 1) * step * half.tan()).min(flutes.radius),
            })
            .collect();
        bands.push(Band { low: cone, ..flutes });
        bands.extend(column.bands.drain(1..));
        column.bands = bands;
        column
    }
}

/// The keep-out of one operation: its fixtures, its tool column and its retract height.
pub struct KeepOut<'a> {
    fixtures: &'a dyn Fixtures,
    column: Column,
    /// The column as the other part bodies are kept out of ([`Column::beside_a_part`]).
    part_column: Column,
    tool: Tool,
    retract: f64,
    /// How far past each band's radius the keep-out reaches: the radial avoid distance, or the
    /// radial stock where that is more ([`KeepOut::with_stock`]).
    margin: f64,
    /// How far under the tool's tip the keep-out reads: the axial avoid distance.
    axial: f64,
    /// Fixtures already named in a [`FindingKind::FixtureBlocked`] finding (one per fixture).
    named: BTreeSet<String>,
    /// The bodies' outlines as they were grown, shared with every keep-out made from this one.
    grown: Arc<Mutex<Grown>>,
    /// The same of outlines joined first ([`KeepOut::together_at`]).
    joined: Arc<Mutex<Joined>>,
    /// The fixtures' own, shared with every keep-out of the same fixtures.
    fixed: FixturesGrown,
    /// The last area [`KeepOut::cut`] took these outlines from, and what was left of it.
    last_cut: Option<(Vec<Region2>, Named, Vec<Region2>)>,
}

/// Whose outline: a section of the picked part, one of another body, or one of the part another
/// body is cut in place of, by its place in the list ([`Fixtures::own_part`], [`Fixtures::parts`],
/// [`Fixtures::real_part`]) and, for a body, which of its regions.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Outline {
    Own(usize),
    Part(usize, usize),
    Real(usize, usize),
}

/// Outlines grown, by whose and how far (its bits), each with whether some of it could not be:
/// every depth of a toolpath asks for the same ones.
type Grown = BTreeMap<(Outline, u64), Arc<(Vec<Vec<Region2>>, bool)>>;

/// Outlines joined and grown together, by which they were and how far.
type Joined = BTreeMap<(Vec<Outline>, u64), Arc<(Vec<Vec<Region2>>, bool)>>;

impl<'a> KeepOut<'a> {
    /// The keep-out of `tool` among `fixtures`, for `passes` as [`KeepOut::lift`] raises them.
    pub fn new(fixtures: &'a dyn Fixtures, tool: &Tool, passes: &Passes) -> KeepOut<'a> {
        let lifted = Self::lift(fixtures, passes);
        let avoid = avoid_of(fixtures);
        KeepOut {
            fixtures,
            column: Column::of(tool),
            part_column: Column::beside_a_part(tool),
            tool: tool.clone(),
            retract: lifted.retract_height,
            margin: avoid.radial,
            axial: avoid.axial,
            named: BTreeSet::new(),
            grown: Arc::default(),
            joined: Arc::default(),
            fixed: fixtures.kept(),
            last_cut: None,
        }
    }

    /// The keep-out of `tool` among `fixtures` for a hole cycle whose links run at `clearance`:
    /// the bands reach up to `clearance` raised above the tallest fixture plus the axial avoid
    /// distance ([`KeepOut::clearance_over`]), so a point outside `K(z)` is clear all the way
    /// down from the links to `z`.
    pub fn for_holes(fixtures: &'a dyn Fixtures, tool: &Tool, clearance: f64) -> KeepOut<'a> {
        let retract = Self::clearance_over(fixtures, clearance);
        let avoid = avoid_of(fixtures);
        KeepOut {
            fixtures,
            column: Column::of(tool),
            part_column: Column::beside_a_part(tool),
            tool: tool.clone(),
            retract,
            margin: avoid.radial,
            axial: avoid.axial,
            named: BTreeSet::new(),
            grown: Arc::default(),
            joined: Arc::default(),
            fixed: fixtures.kept(),
            last_cut: None,
        }
    }

    /// This keep-out with no distance kept off: where the tool itself touches a fixture.
    pub fn touching(&self) -> KeepOut<'a> {
        KeepOut {
            fixtures: self.fixtures,
            column: self.column.clone(),
            part_column: self.part_column.clone(),
            tool: self.tool.clone(),
            retract: self.retract,
            margin: 0.0,
            axial: 0.0,
            named: BTreeSet::new(),
            grown: self.grown.clone(),
            joined: self.joined.clone(),
            fixed: self.fixed.clone(),
            last_cut: None,
        }
    }

    /// This keep-out with the tip only `axial` (mm) over what it runs over, instead of the distance
    /// kept off; the sides keep theirs.
    pub(crate) fn over_by(&self, axial: f64) -> KeepOut<'a> {
        KeepOut { margin: self.margin, axial, ..self.touching() }
    }

    /// How far over the fixtures under tool centres `area` the tip runs at height `z` (mm, to
    /// [`LESS_STEP`], never more than it is), when that is less than the distance kept off and
    /// nothing stands higher there.
    ///
    /// # Errors
    /// As [`KeepOut::at`].
    pub(crate) fn runs_over<K: Regions>(&self, kernel: &K, area: &[Region2], z: f64) -> Result<Option<(String, f64)>, ToolpathError> {
        let Some(name) = self.blocking(kernel, area, z)? else { return Ok(None) };
        if self.over_by(0.0).blocking(kernel, area, z)?.is_some() {
            return Ok(None);
        }
        // Whole steps, by halves: `under` clears, `over` does not.
        let (mut under, mut over) = (0_i32, (self.axial / LESS_STEP).min(1e6).ceil() as i32);
        while over - under > 1 {
            let mid = under + (over - under) / 2;
            if self.over_by(f64::from(mid) * LESS_STEP).blocking(kernel, area, z)?.is_none() { under = mid } else { over = mid }
        }
        Ok(Some((name, f64::from(under) * LESS_STEP)))
    }

    /// The distance kept off the sides of the fixtures (mm).
    #[must_use]
    pub fn kept_off(&self) -> f64 {
        self.margin
    }

    /// The distance kept over the fixtures the tool runs over (mm).
    #[must_use]
    pub(crate) fn kept_over(&self) -> f64 {
        self.axial
    }

    /// This keep-out for each band of the tool by itself, with what part of the tool the band is.
    pub(crate) fn band_by_band(&self) -> Vec<(ToolBody, Band, KeepOut<'a>)> {
        let shank_to = self.column.shank_to;
        let mut out = Vec::new();
        for (i, band) in self.column.bands.iter().enumerate() {
            let body = match i {
                0 => ToolBody::Flutes,
                _ if band.low < shank_to => ToolBody::Shank,
                _ => ToolBody::Holder,
            };
            let mut alone = self.touching();
            (alone.margin, alone.axial) = (self.margin, self.axial);
            alone.column.bands = vec![*band];
            out.push((body, *band, alone));
        }
        out
    }

    /// What to call the piece of fixture `name` the tool meets with its tip at `z` within `reach` of
    /// `at`.
    #[must_use]
    pub fn piece(&self, name: String, at: Vec2, reach: f64, z: f64) -> String {
        let top = self.retract.max(z);
        let met = |b: &Band| self.fixtures.piece(&name, at, reach + b.radius + self.margin, z + b.low, top + b.high);
        self.column.bands.iter().find_map(met).unwrap_or(name)
    }

    /// The first fixture that comes within `off` (as much as is kept off, or less) of what of the tool is over
    /// `over`, with its tip at `z` or on the way down to it within `reach` of `at`. Under `over` the
    /// tool is in its own hole, and how near a jaw stands outside the wall doesn't matter.
    ///
    /// # Errors
    /// As [`KeepOut::at`].
    pub fn near_over<K: Regions>(&self, kernel: &K, at: Vec2, reach: f64, (z, over): (f64, f64), off: f64) -> Result<Option<String>, ToolpathError> {
        let area = [Region2 { outer: Loop2::circle(at, reach), holes: Vec::new() }];
        for band in &self.column.bands {
            let (low, high) = ((z + band.low).max(over), self.retract.max(z) + band.high);
            if !(low.is_finite() && high.is_finite()) || high <= low {
                continue;
            }
            for (name, region) in self.fixtures.section(low, high, FIXTURE_SECTION_TOL).map_err(ToolpathError::Fixtures)? {
                let grown = offset_regions(kernel, &[region], band.radius + off)?;
                let taken = combine(kernel, &area, &grown, BoolOp::Intersect)?;
                if !taken.is_empty() {
                    let piece = self.fixtures.piece(&name, at, reach + band.radius + off, low, high);
                    return Ok(Some(piece.unwrap_or(name)));
                }
            }
        }
        Ok(None)
    }

    /// `clearance` raised, where needed, above the tallest fixture plus the axial avoid distance.
    pub fn clearance_over(fixtures: &dyn Fixtures, clearance: f64) -> f64 {
        clear_height(fixtures).map_or(clearance, |over| clearance.max(over))
    }

    /// The first fixture whose `K(z)` meets the tool centres `area` (on the way down to `z` or
    /// at it), `None` when the area is clear of them all.
    ///
    /// # Errors
    /// As [`KeepOut::at`].
    pub fn blocking<K: Regions>(&self, kernel: &K, area: &[Region2], z: f64) -> Result<Option<String>, ToolpathError> {
        self.blocking_among(kernel, area, z, None)
    }

    /// [`Self::blocking`] asking only about the fixtures of these `names`.
    pub fn blocking_among<K: Regions>(&self, kernel: &K, area: &[Region2], z: f64, names: Option<&[&str]>) -> Result<Option<String>, ToolpathError> {
        for (name, k) in self.at(kernel, z)? {
            if names.is_some_and(|n| !n.contains(&name.as_str())) {
                continue;
            }
            let taken = combine(kernel, area, &k, BoolOp::Intersect)?;
            if !taken.is_empty() {
                return Ok(Some(name));
            }
        }
        Ok(None)
    }

    /// The keep-out for a path that runs on the tool centres' region closed by the tool radius
    /// plus `stock` (pocket rings: the floor offset in by `d` = r + stock, out again, then in):
    /// each band's region grown by its radius plus the larger of the radial avoid distance and
    /// `stock`. Then the closing (a disc of radius `d` rolled round the outside of the keep-out)
    /// never fills a narrow notch or rounds a corner back into the fixture grown by its band
    /// radius and the clearance: a region grown by at least `d` is unchanged by opening by `d`
    /// (Bench Ben, #209).
    pub fn with_stock(mut self, stock: f64) -> KeepOut<'a> {
        if stock.is_finite() {
            self.margin = avoid_of(self.fixtures).radial.max(stock);
        }
        self
    }

    /// `passes` with the retract and clearance heights raised, where needed, above the tallest
    /// fixture plus the axial avoid distance: the tool's tip is then above every fixture through
    /// every link and rapid. Raising a move is safe and gives no finding.
    pub fn lift(fixtures: &dyn Fixtures, passes: &Passes) -> Passes {
        let mut p = passes.clone();
        if let Some(above) = clear_height(fixtures) {
            p.retract_height = p.retract_height.max(above);
            p.clearance_height = p.clearance_height.max(p.retract_height);
        }
        p
    }

    /// Whether the tool has a holder to keep out of the fixtures.
    pub fn has_holder(&self) -> bool {
        self.column.holder
    }

    /// `K(z)` per fixture: where the tool centre must not be at depth `z` (or on the way down to
    /// it), each fixture's region grown by the radius of every tool band that meets it. One whose
    /// pieces the kernel can't join comes as several entries of its name.
    ///
    /// # Errors
    /// A section the fixtures refuse ([`ToolpathError::Fixtures`]), or a kernel refusal.
    pub fn at<K: Regions>(&self, kernel: &K, z: f64) -> Result<Vec<(String, Vec<Region2>)>, ToolpathError> {
        self.at_edges(kernel, z, None)
    }

    /// [`KeepOut::at`] for a cut along the edges at height `edges` with the tip at `z`: the picked
    /// part's own metal is what stands over those edges. A chamfer's tip runs under its edge, often
    /// deeper than another picked edge lies, and what stands over that one is the floor the first
    /// is on.
    ///
    /// # Errors
    /// As [`KeepOut::at`].
    pub fn at_edges<K: Regions>(&self, kernel: &K, z: f64, edges: Option<f64>) -> Result<Vec<(String, Vec<Region2>)>, ToolpathError> {
        self.standing_at(kernel, z, edges, false)
    }

    /// [`KeepOut::at`] for taking away from an area: a body's outlines are joined first, as far as the
    /// kernel joins them. Taken away one after another, those of a wall leaning a hair leave slivers
    /// the kernel refuses to cut again, and a pass that is clear of each needs no join.
    ///
    /// # Errors
    /// As [`KeepOut::at`].
    pub fn together_at<K: Regions>(&self, kernel: &K, z: f64) -> Result<Vec<(String, Vec<Region2>)>, ToolpathError> {
        self.standing_at(kernel, z, None, true)
    }

    /// The fixtures' share of [`KeepOut::at`] with nothing joined: a point is in one of these where it
    /// is in the joined ones, and joining is nearly all the time it takes beside a vise. Their
    /// outlines run on inside one another, so no distance to an edge may be read off them.
    ///
    /// # Errors
    /// As [`KeepOut::at`].
    pub(crate) fn apart_at<K: Regions>(&self, kernel: &K, z: f64) -> Result<Vec<(String, Vec<Region2>)>, ToolpathError> {
        let f = self.fixtures;
        if !(f.parts().is_empty() && f.real_part().is_empty() && f.own_part().is_empty()) {
            return self.at(kernel, z);
        }
        let mut out = Vec::new();
        for (name, region, by) in self.met_at(z)? {
            let (grown, _) = self.grown_sets(kernel, &name, vec![region], by)?;
            out.extend(grown.into_iter().map(|g| (name.clone(), g)));
        }
        Ok(out)
    }

    /// Each band of the tool with the heights the fixtures are read over for it, its tip at `z`.
    fn bands_at(&self, z: f64) -> Result<Vec<(Band, f64, f64)>, ToolpathError> {
        self.column
            .bands
            .iter()
            .map(|band| {
                // The band at the tip reads down to the clearance below it too: a fixture top just
                // under a floor is kept the same distance off as one beside the tool (Verify Vera,
                // #209).
                let below = if band.low <= 0.0 { self.axial } else { 0.0 };
                let (low, high) = (z + band.low - below, self.retract.max(z) + band.high);
                if !(low.is_finite() && high.is_finite()) {
                    return Err(ToolpathError::Parameter { name: "fixture band", value: low });
                }
                Ok((*band, low, high))
            })
            .collect()
    }

    fn standing_at<K: Regions>(&self, kernel: &K, z: f64, edges: Option<f64>, together: bool) -> Result<Vec<(String, Vec<Region2>)>, ToolpathError> {
        let began = stage_times::on().then(std::time::Instant::now);
        let mut out = self.fixtures_at(kernel, z)?;
        let flutes = self.column.bands.first().map_or(0.0, |b| b.radius);
        let wider: Vec<Band> = self.column.bands.iter().skip(1).filter(|b| b.radius > flutes + PART_TOUCH).copied().collect();
        let (parts, real) = (self.fixtures.parts(), self.fixtures.real_part());
        let beside = (&self.part_column.bands[..], self.fixtures.part_stock());
        // Nothing is left on the part by the shank or the holder: the stock to leave is the flutes'.
        if together {
            self.parts_together(kernel, z, parts, beside, Outline::Part, &mut out)?;
            self.parts_together(kernel, z, real, (&wider, 0.0), Outline::Real, &mut out)?;
        } else {
            self.parts_at(kernel, z, parts, beside, Outline::Part, &mut out)?;
            self.parts_at(kernel, z, real, (&wider, 0.0), Outline::Real, &mut out)?;
        }
        self.own_at(kernel, z, edges, &mut out)?;
        if let Some(took) = began.map(|t| t.elapsed().as_secs_f64()).filter(|s| *s >= crate::rough3d::SLOW_STAGE) {
            stage_times::print(&format!("slow: what is in the way at one depth, {} outlines", out.len()), took);
        }
        Ok(out)
    }

    /// The fixtures' share of `K(z)`, each one's outlines joined. The same sections are grown and joined
    /// only once: beside a vise of many steps that is most of a depth's time, and most depths meet the
    /// same steps of it.
    fn fixtures_at<K: Regions>(&self, kernel: &K, z: f64) -> Result<Named, ToolpathError> {
        let met = self.met_at(z)?;
        if let Some(grown) = self.fixed.get(&met) {
            return Ok(grown.to_vec());
        }
        let mut out: Named = Vec::new();
        let mut whole = true;
        for (name, region, by) in &met {
            if self.fixtures.stopped() {
                return Err(ToolpathError::Cancelled);
            }
            whole &= self.add_grown(kernel, name, region, *by, &mut out)?;
        }
        // What could not be grown is told each time it is asked for.
        if whole && !self.fixtures.stopped() {
            self.fixed.put(met, Arc::new(out.clone()));
        }
        Ok(out)
    }

    /// The fixture sections the tool's bands meet with its tip at `z`, and how far each is grown. One
    /// inside another of the same fixture that is grown as far says nothing more: a bolt over the vise's
    /// base, a jaw the holder keeps farther off than the flutes do.
    fn met_at(&self, z: f64) -> Result<Met, ToolpathError> {
        let mut met: Met = Vec::new();
        for (band, low, high) in self.bands_at(z)? {
            let by = band.radius + self.margin;
            for (name, region) in self.fixtures.section(low, high, FIXTURE_SECTION_TOL).map_err(ToolpathError::Fixtures)? {
                met.push((name, region, by));
            }
        }
        let boxes: Vec<(Aabb2, bool)> = met.iter().map(|(_, r, _)| boxed(r)).collect();
        let inside = |i: usize, j: usize| {
            let (Some((a, of, by)), Some((b, other, far))) = (met.get(i), met.get(j)) else { return false };
            let (Some((small, _)), Some((big, filled))) = (boxes.get(i), boxes.get(j)) else { return false };
            let within = small.min.x >= big.min.x && small.min.y >= big.min.y && small.max.x <= big.max.x && small.max.y <= big.max.y;
            a == b && by <= far && (of == other || (*filled && within))
        };
        // Of two alike the first stands for both.
        let keep: Vec<bool> = (0..met.len()).map(|i| !(0..met.len()).any(|j| j != i && inside(i, j) && (j < i || !inside(j, i)))).collect();
        let mut keep = keep.into_iter();
        met.retain(|_| keep.next().unwrap_or(true));
        Ok(met)
    }

    /// `material` of fixture `name` grown by `by`, and whether all of it could be.
    fn grown_sets<K: Regions>(&self, kernel: &K, name: &str, material: Vec<Region2>, by: f64) -> Result<(Vec<Vec<Region2>>, bool), ToolpathError> {
        let (grown, lost) = grown_apart(kernel, vec![resolve::kept_out(material)], by)?;
        if lost && !self.fixtures.not_kept(name) {
            return Err(ToolpathError::Kernel(format!("the outline of {name} could not be grown")));
        }
        Ok((grown, !lost))
    }

    /// `region` of fixture `name` grown by `by` and joined to its others in `out`; whether all of it
    /// could be grown.
    fn add_grown<K: Regions>(&self, kernel: &K, name: &str, region: &Region2, by: f64, out: &mut Named) -> Result<bool, ToolpathError> {
        let (grown, whole) = self.grown_sets(kernel, name, vec![region.clone()], by)?;
        let (same, others): (Vec<_>, Vec<_>) = std::mem::take(out).into_iter().partition(|(n, _)| n == name);
        *out = others;
        let mut sets: Vec<Vec<Region2>> = same.into_iter().map(|(_, k)| k).collect();
        for g in grown {
            join_or_keep(kernel, &mut sets, g);
        }
        out.extend(sets.into_iter().map(|k| (name.to_string(), k)));
        Ok(whole)
    }

    /// The picked part body's own share of `K(z)`, added to `out`: at each height it was read,
    /// its material grown by the tool's radius at that height over the tip, a touch not counted,
    /// so a bull nose still runs in the fillet it is there to cut.
    fn own_at<K: Regions>(&self, kernel: &K, z: f64, edges: Option<f64>, out: &mut Vec<(String, Vec<Region2>)>) -> Result<(), ToolpathError> {
        // Each section is grown by itself, and each only once: joining a free-form wall's sections first
        // took two seconds at every depth.
        let mut met: Vec<(&OwnSection, f64)> = Vec::new();
        // Stock left on is the wall's own business; a cut past the wall on purpose is let through.
        let past = self.fixtures.past_own_part();
        // The edges a chamfer's cut is at: those at the height it is given (nothing stands
        // over them where no section is of that height), and with none given the lowest at or over
        // its tip.
        let own = self.fixtures.own_part();
        let levels = own.iter().filter_map(|s| s.over);
        let at = match edges {
            Some(e) => levels
                .filter(|o| (o - e).abs() <= PART_TOUCH)
                .reduce(|a, b| if (b - e).abs() < (a - e).abs() { b } else { a })
                .unwrap_or(f64::INFINITY),
            None => levels.filter(|o| *o >= z - PART_TOUCH).fold(f64::INFINITY, f64::min),
        };
        for (at_place, s) in own.iter().enumerate() {
            // No higher than a touch over the chamfered edges is the face they bound, not a wall over
            // them: a curved face's box a hair over a flat top has it read there (Verify Vera).
            if s.top <= z + PART_TOUCH || s.over.is_some_and(|o| o != at || s.top <= o + PART_TOUCH) {
                continue;
            }
            let Some(r) = widest(&self.tool, (s.bottom - z).max(0.0), s.top - z) else { continue };
            let by = r + past - PART_TOUCH;
            if by <= 0.0 {
                continue;
            }
            // Stacked stretches are often alike.
            if met.iter().any(|(m, g)| *g == by && m.name == s.name && m.regions == s.regions) {
                continue;
            }
            met.push((s, by));
            self.add_outline(kernel, (&s.name, Outline::Own(at_place), &s.regions), by, out)?;
        }
        Ok(())
    }

    /// `name`'s `regions`, the outline `of`, grown by `by` and added to `out` by itself. Each is grown
    /// only once.
    fn add_outline<K: Regions>(
        &self,
        kernel: &K,
        (name, of, regions): (&str, Outline, &[Region2]),
        by: f64,
        out: &mut Vec<(String, Vec<Region2>)>,
    ) -> Result<(), ToolpathError> {
        let key = (of, by.to_bits());
        let had = self.grown.lock().ok().and_then(|kept| kept.get(&key).cloned());
        let grown = match had {
            Some(grown) => grown,
            None => {
                if self.fixtures.stopped() {
                    return Err(ToolpathError::Cancelled);
                }
                let grown = Arc::new(grown_apart(kernel, vec![resolve::kept_out(regions.to_vec())], by)?);
                // Growth the stop cut short is neither kept nor told as a refusal.
                if self.fixtures.stopped() {
                    return Err(ToolpathError::Cancelled);
                }
                if let Ok(mut kept) = self.grown.lock() {
                    kept.insert(key, grown.clone());
                }
                grown
            }
        };
        if grown.1 && !self.fixtures.not_kept(name) {
            return Err(ToolpathError::Kernel(format!("the outline of {name} could not be grown")));
        }
        out.extend(grown.0.iter().map(|k| (name.to_string(), k.clone())));
        Ok(())
    }

    /// The share of the part bodies `parts` in `K(z)`, added to `out`: each body's prisms standing
    /// in one of `bands` of the tool, a touch not counted, grown by the band's radius and `stock`.
    /// What stands in several bands is grown by the widest, each prism by itself: joining a body's
    /// prisms first took minutes beside a free-form one.
    fn parts_at<K: Regions>(
        &self,
        kernel: &K,
        z: f64,
        parts: &[Obstacle],
        (bands, stock): (&[Band], f64),
        of: impl Fn(usize, usize) -> Outline,
        out: &mut Vec<(String, Vec<Region2>)>,
    ) -> Result<(), ToolpathError> {
        let mut standing: Vec<(&str, Outline, &Region2, f64)> = Vec::new();
        for (i, o) in parts.iter().enumerate() {
            let stands = |b: &&Band| o.top > z + b.low + PART_TOUCH && o.bottom < self.retract.max(z) + b.high - PART_TOUCH;
            let Some(radius) = bands.iter().filter(stands).map(|b| b.radius).reduce(f64::max) else { continue };
            let by = radius + stock - PART_TOUCH;
            for (k, r) in o.regions.iter().enumerate() {
                // Stacked prisms are often alike.
                match standing.iter_mut().find(|(n, _, had, _)| *n == o.name && *had == r) {
                    Some(had) if had.3 >= by => {}
                    Some(had) => *had = (&o.name, of(i, k), r, by),
                    None => standing.push((&o.name, of(i, k), r, by)),
                }
            }
        }
        for (name, whose, r, by) in standing {
            self.add_outline(kernel, (name, whose, std::slice::from_ref(r)), by, out)?;
        }
        Ok(())
    }

    /// [`KeepOut::parts_at`] with each body's prisms in a band joined first, then grown together. The
    /// same ones are joined only once.
    fn parts_together<K: Regions>(
        &self,
        kernel: &K,
        z: f64,
        parts: &[Obstacle],
        (bands, stock): (&[Band], f64),
        of: impl Fn(usize, usize) -> Outline,
        out: &mut Vec<(String, Vec<Region2>)>,
    ) -> Result<(), ToolpathError> {
        let names: BTreeSet<&str> = parts.iter().map(|o| o.name.as_str()).collect();
        for name in names {
            let mut sets: Vec<Vec<Region2>> = Vec::new();
            for band in bands {
                let (low, high) = (z + band.low + PART_TOUCH, self.retract.max(z) + band.high - PART_TOUCH);
                // A prism's regions may overlap one another, and stacked prisms are often alike.
                let mut standing: Vec<(Outline, &Region2)> = Vec::new();
                for (i, o) in parts.iter().enumerate().filter(|(_, o)| o.name == name && o.top > low && o.bottom < high) {
                    for (k, r) in o.regions.iter().enumerate() {
                        if !standing.iter().any(|(_, had)| *had == r) {
                            standing.push((of(i, k), r));
                        }
                    }
                }
                if standing.is_empty() {
                    continue;
                }
                let by = band.radius + stock - PART_TOUCH;
                let key = (standing.iter().map(|(o, _)| *o).collect::<Vec<_>>(), by.to_bits());
                let had = self.joined.lock().ok().and_then(|kept| kept.get(&key).cloned());
                let grown = match had {
                    Some(grown) => grown,
                    None => {
                        let mut joined: Vec<Vec<Region2>> = Vec::new();
                        for (_, r) in &standing {
                            if self.fixtures.stopped() {
                                return Err(ToolpathError::Cancelled);
                            }
                            join_or_keep(kernel, &mut joined, vec![(*r).clone()]);
                        }
                        let joined = joined.into_iter().map(resolve::kept_out).collect();
                        let grown = Arc::new(grown_apart(kernel, joined, by)?);
                        // Growth the stop cut short is neither kept nor told as a refusal.
                        if self.fixtures.stopped() {
                            return Err(ToolpathError::Cancelled);
                        }
                        if let Ok(mut kept) = self.joined.lock() {
                            kept.insert(key, grown.clone());
                        }
                        grown
                    }
                };
                if grown.1 && !self.fixtures.not_kept(name) {
                    return Err(ToolpathError::Kernel(format!("the outline of {name} could not be grown")));
                }
                for g in &grown.0 {
                    join_or_keep(kernel, &mut sets, g.clone());
                }
            }
            out.extend(sets.into_iter().map(|k| (name.to_string(), k)));
        }
        Ok(())
    }

    /// `area` (tool centres at depth `z`) less `K(z)`. The first time a fixture takes some of an
    /// area away, one [`FindingKind::FixtureBlocked`] finding names it at a point it took (length
    /// 0: an area, not a path).
    ///
    /// # Errors
    /// As [`KeepOut::at`].
    pub fn cut<K: Regions>(&mut self, kernel: &K, area: Vec<Region2>, z: f64, findings: &mut Vec<Finding>) -> Result<Vec<Region2>, ToolpathError> {
        if area.is_empty() {
            return Ok(area);
        }
        let standing = self.together_at(kernel, z)?;
        // The depth before met the same: the pocket's floor and the vise's steps seldom change.
        if let Some((of, fence, left)) = &self.last_cut
            && *of == area
            && *fence == standing
        {
            return Ok(left.clone());
        }
        let whole = area.clone();
        let mut area = area;
        for (name, k) in &standing {
            if apart(kernel, &area, k)? {
                continue;
            }
            let taken = combine(kernel, &area, k, BoolOp::Intersect)?;
            if taken.is_empty() {
                continue;
            }
            if !self.named.contains(name)
                && let Some(p) = taken.first().and_then(|r| r.outer.segs.first()).map(|s| s.start())
            {
                findings.push(Finding { at: [p.x, p.y, z], kind: FindingKind::FixtureBlocked { fixture: name.clone(), length: 0.0 } });
                self.named.insert(name.clone());
            }
            area = combine(kernel, &area, k, BoolOp::Cut)?;
            if area.is_empty() {
                break;
            }
        }
        self.last_cut = Some((whole, standing, area.clone()));
        Ok(area)
    }

    /// `area` less `K(z)`, with nothing said of who took any of it.
    ///
    /// # Errors
    /// As [`KeepOut::at`].
    pub(crate) fn clear_of<K: Regions>(&self, kernel: &K, area: Vec<Region2>, z: f64) -> Result<Vec<Region2>, ToolpathError> {
        let mut area = area;
        for (_, k) in self.together_at(kernel, z)? {
            if area.is_empty() {
                break;
            }
            if !apart(kernel, &area, &k)? {
                area = combine(kernel, &area, &k, BoolOp::Cut)?;
            }
        }
        Ok(area)
    }

    /// Whether any fixture reaches the tool centres `area` at any of `levels`.
    ///
    /// # Errors
    /// As [`KeepOut::at`].
    pub fn reaches<K: Regions>(&self, kernel: &K, area: &[Region2], levels: &[f64]) -> Result<bool, ToolpathError> {
        if area.is_empty() {
            return Ok(false);
        }
        for &z in levels {
            for (_, k) in self.together_at(kernel, z)? {
                if apart(kernel, area, &k)? {
                    continue;
                }
                let taken = combine(kernel, area, &k, BoolOp::Intersect)?;
                if !taken.is_empty() {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }
}

/// The findings every operation of a setup with `fixtures` carries: one
/// [`FindingKind::FixtureUnchecked`] per fixture the engine could not check (unknown, never
/// clear), at `at`.
pub fn unchecked_findings(fixtures: &dyn Fixtures, at: [f64; 3]) -> Vec<Finding> {
    fixtures.unchecked().into_iter().map(|(fixture, reason)| Finding { at, kind: FindingKind::FixtureUnchecked { fixture, reason } }).collect()
}

/// For a strategy that does not keep out of fixtures yet: one [`FindingKind::FixtureUnchecked`]
/// per checked fixture, so Post holds the program for its own check.
pub fn not_checked_by(fixtures: &dyn Fixtures, strategy: &str, at: [f64; 3]) -> Vec<Finding> {
    fixtures
        .names()
        .into_iter()
        .map(|fixture| Finding {
            at,
            kind: FindingKind::FixtureUnchecked { fixture, reason: format!("the {strategy} toolpath does not keep out of fixtures yet") },
        })
        .collect()
}

#[cfg(test)]
pub(crate) mod tests {
    use solidcraft_cam_model::toolpath::Coolant;

    use super::*;

    /// A 10 mm flat end mill, 25 of flute.
    pub(crate) fn end_mill() -> Tool {
        Tool {
            id: "t1".into(),
            number: 1,
            length_offset: 1,
            diameter_offset: 1,
            kind: ToolKind::FlatEndMill,
            description: "10 mm flat end mill".into(),
            vendor: None,
            product_id: None,
            diameter: 10.0,
            corner_radius: 0.0,
            tip_angle: None,
            flute_length: 25.0,
            shoulder_length: 30.0,
            body_length: 40.0,
            overall_length: 75.0,
            shaft_diameter: 10.0,
            neck_diameter: None,
            shaft: Vec::new(),
            taper_angle: None,
            flutes: 3,
            thread_pitch: None,
            thread_teeth: None,
            centre_cutting: None,
            profile_angle: None,
            tip_diameter: None,
            material: None,
            coolant: Coolant::Flood,
            manual_tool_change: false,
            holder: None,
            presets: vec![],
            extra: Default::default(),
            source: None,
        }
    }

    /// Verify Vera (2026-12-23): a dovetail narrows going up and a tapered mill widens, so beside a
    /// slab of the part the one is widest at the slab's foot and the other at its top. The 2.5D
    /// toolpaths take straight tools only so far ([`crate::Cutter::of`]): this is for when they don't.
    #[test]
    fn a_dovetail_is_widest_at_the_foot_of_a_wall_and_a_taper_at_its_top() {
        let slope = |t: f64| Some(t.atan());
        let dovetail = Tool { kind: ToolKind::DovetailMill, taper_angle: slope(0.5), flute_length: 8.0, shaft_diameter: 4.0, ..end_mill() };
        let tapered = Tool { kind: ToolKind::TaperedMill, taper_angle: slope(0.2), ..end_mill() };
        for (what, tool, low, high, r) in [
            ("dovetail's foot", &dovetail, 0.0, 6.0, 5.0),
            ("dovetail a way up", &dovetail, 4.0, 6.0, 3.0),
            // A section of the undercut it cuts, leaning out as it narrows: exactly as wide there.
            ("dovetail at one height", &dovetail, 2.0, 2.0, 4.0),
            ("dovetail's shank", &dovetail, 7.8, 20.0, 2.0),
            ("taper from the tip up", &tapered, 0.0, 10.0, 7.0),
            ("taper past its flutes", &tapered, 20.0, 60.0, 10.0),
            ("straight mill", &end_mill(), 0.0, 60.0, 5.0),
        ] {
            let got = widest(tool, low, high).unwrap();
            assert!((got - r).abs() < 1e-9, "{what}: {got}, not {r}");
        }
        assert_eq!(widest(&Tool { kind: ToolKind::Drill, ..end_mill() }, 0.0, 10.0), None);
    }
}
