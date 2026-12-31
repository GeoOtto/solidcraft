//! Probing (`Strategy::Probe`): where each measuring cycle starts, the moves that take the probe
//! there and back, and which cycles are left out, each with its reason. Plan: `cam-plan/Plan -
//! Probing (2026-12-06).md`, section "Toolpath (stream C)" (Verify Vera OK at 51354b1d). The
//! cycles' own moves are the contract's [`ProbeCycle::expanded`]; this module decides the start
//! points and checks every move the stylus can make.
//!
//! What the strategy is given is already in the toolpath's frame ([`ProbeTarget`], read by the
//! caller from the picked faces, or from the stock with [`onto_stock`]), and the solids round it
//! as prisms ([`Obstacle`]).
//!
//! Heights, with `r` the stylus ball's radius, `R` the operation's clearance and `Q` its
//! overtravel:
//! - **X or Y walls** (side surfaces, webs, pockets): the ball's equator, where it touches, sits
//!   `r + 1 mm` below the lowest top of the walls measured, so the whole ball is 1 mm under the top
//!   edge; the tip is `r` lower still. Each wall must run at least [`WALL_MARGIN`] below the
//!   equator, and an internal wall (pocket, bore) down to the tip as well, so the ball clears the
//!   floor; otherwise the cycle is left out ([`ProbeLeftOut::WallTooShort`]), never moved onto a
//!   floor or a fillet.
//! - **A bore shorter than that** is touched halfway down its wall, with at least [`EDGE_ROOM`] of
//!   wall over and under the touch. The tip may then pass the wall's foot, only with
//!   [`WALL_MARGIN`] clear under it all the way down and round the cycle (Verify Vera, 2026-12-25).
//! - **An outside wall of the stock shorter than that** (what is left of the bar's side after the
//!   first setup cut the part out of it) is touched halfway down too, the ball hanging past its foot
//!   beside it: a ledge there is a [`ProbeLeftOut::Collision`].
//! - **A fixture under the ball** (the jaws that hold the bar) lifts a depth that is worked out
//!   until the tip is [`FIXTURE_GAP`] over it, as far as the wall's top allows. A tip still closer
//!   than that gets [`FindingKind::ProbeNearFixture`], and so does a typed [`Probe::depth`] with
//!   less than [`FIXTURE_GAP_TYPED`] over it; from there to [`FIXTURE_GAP`] a typed one is a note.
//! - **A typed depth** is where the tip goes, under the lowest top of the walls measured.
//! - **A side surface** starts with the ball's centre on the face's normal `r + R` off the face
//!   (plan; manual p. 3-3 gives R).
//! - **A Z surface** starts with the tip `R` above the face, over a point of the face at least `r`
//!   inside its edges.
//! - **A top picked beside walls** is a Z surface of its own, before the cycles of the walls.
//! - **A web or boss** starts on its centre line, `R` above the highest top measured; the cycle
//!   goes out, drops to the measuring height and comes in (manual pp. 7-5, 7-9).
//! - **An angle** (one wall square to X or Y) starts like a side surface, level with the middle
//!   of the wall; its two touches are as far apart as the wall allows with the ball 1 mm inside
//!   each end. A wall too short for two touches more than a ball apart is left out
//!   ([`ProbeLeftOut::TooNarrow`]). The post leaves the cycle out until the manual's P9843 page
//!   is cited.
//! - **A pocket or bore** starts at its centre at the measuring height. One with less than
//!   [`WALL_MARGIN`] across to spare round the ball is left out ([`ProbeLeftOut::TooNarrow`]).
//!   The overtravel runs past the wall into the material, so it needs no room inside: a
//!   .6 in bore is probed with a 6 mm ball and Q.4 (`G65 P9814 D0.6 Q0.4`).
//!
//! Moves per cycle: a rapid at the clearance height over the start, a protected move
//! (`ProbeMove`) down to it, the cycle (`MoveKind::Probe`), a protected move back up. Each is
//! checked against the obstacles with the probe as a stack of vertical cylinders, one per part of
//! the tool at its own radius over its own heights above the tip ([`tool_bands`]): the stylus at
//! the ball's radius up its length, then the probe body (the tool's shank) and the holder's
//! segments, the top one carried on up. A part of the tool meets an obstacle when its band round
//! the move overlaps the obstacle's prism and their heights meet. A hit on the way there or back
//! leaves the cycle out as [`ProbeLeftOut::NoClearApproach`], a hit in the cycle as
//! [`ProbeLeftOut::Collision`]. A touch move runs into its target by design, so against the part
//! the stylus is checked only up to [`TOUCH_TOL`] short of the contact (the line the
//! simulation's check draws too); the body above it, and every part against a fixture, all the
//! way to the overtravel, the farthest the probe can go (the plan's vise case). A bore's wall
//! stands all round the ball and stops it, so in a bore every check goes only
//! [`WALL_MARGIN`] past the touch: the jaws under a hole in a bar are farther out than its wall
//! (.6 in, Q.4, jaws 1.2 in apart).

use std::cell::RefCell;
use std::collections::HashMap;

use cad_values::{Loop2, Region2, Seg2, Vec2};
use solidcraft_cam_model::probe::TOUCH_TOL;
use solidcraft_cam_model::{
    Finding, FindingKind, Move, MoveKind, Probe, ProbeAxis, ProbeCycle, ProbeKind, ProbeLeftOut, ProbeUpdate, Stock, Tool, Vec3,
};
use solidcraft_kernel_api::regions::{RegionPlace, Regions};
use solidcraft_math::{Seg2Geom, Vec2Geom};

use crate::ToolpathError;
use crate::offset::{offset_regions, segment_band};

pub use solidcraft_cam_model::probe::WALL_MARGIN;

/// Room round the ball, mm, under which a bore or pocket is probed but called tight. After the
/// first touch the cycle backs off toward the opposite wall before it touches again slowly.
/// Renishaw Inspection Plus manual H-2000-6222 (2008): P9812 (pp. 7-6..7-8) and P9814
/// (pp. 7-10..7-12) set no back-off of their own; both move by basic move P9726, whose back-off
/// is #562 "Basic move control factor" (p. I-3: "A default value of 0.2 is installed by the
/// software"), a factor tuned per machine at install (O9836 into #168, O9724), also depending on
/// the fast feed #169 (p. 9-36); the one figure in mm is p. K-4's example, an optimised back-off
/// under 0.5 mm (0.020"). The back-off runs across the bore, so it needs the room across
/// (`diameter - 2r`): [`WALL_MARGIN`] covers the example's 0.5 mm; past that the real value is
/// the machine's, so under 2 mm the first run is checked. Verify Vera on #531, read by Bill.
pub const TIGHT_ROOM: f64 = 2.0;

/// The note on a bore or pocket with under [`TIGHT_ROOM`] to spare round the ball; `{}` is the
/// room left.
pub const TIGHT_NOTE: &str = "Tight for the probe: only {} to spare round the stylus; check the first run";

/// The note naming the fixture a short bore is left out for, after its name; `{}` is the room asked
/// for, [`WALL_MARGIN`].
const UNDER_NOTE: &str = "is too close under this hole: the probe's tip needs {} clear below it";

/// The note naming the fixture the ball could run on to with no wall to stop it, after the words
/// before it and its name: the cycle would take the fixture for the wall and measure a wrong hole
/// with no alarm (Verify Vera, 2026-12-25).
const BEYOND_NOTE: [&str; 2] = ["If this bore isn't cut yet or is well oversize, the probe can touch", "and measure that instead"];

/// The least wall, mm, over and under where the ball's widest point touches it, where the depth is
/// typed or the wall is a short bore's.
pub const EDGE_ROOM: f64 = 0.5;

/// How far, mm, the tip stays over a fixture it passes over: about .04 in. A working shop
/// program passes .029 in over its vise's jaws; the depth worked out from the wall alone once
/// probed .003 in over them.
pub const FIXTURE_GAP: f64 = 1.0;

/// How far, mm, a typed depth keeps the tip over a fixture for that to be a note and not a red
/// line: .02 in. A guess at how far a real vise may stand from its model, not a maker's number.
/// Between this and [`FIXTURE_GAP`] whoever typed the depth chose it.
pub const FIXTURE_GAP_TYPED: f64 = 0.508;

/// How close a move may come to an obstacle and still be clear, mm.
const CLEAR: f64 = 1e-4;

/// One part of the probe as a vertical cylinder: `radius` from `from` to `to` above the tip, mm
/// (`to` may be infinite: the top part is carried on up to the spindle).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ToolBand {
    pub radius: f64,
    pub from: f64,
    pub to: f64,
}

/// Why a library fixture is not checked against a probing toolpath: its models are read only
/// where a fixture library folder is given, and from there only as they were when it was added.
pub const WORKHOLDING_NOT_PASSED: &str = "its model could not be read for the probe's moves";

/// One [`FindingKind::FixtureUnchecked`] per fixture in the setup's `workholding`, named by its
/// use id (`FixtureUse::use_id`, INTERFACES: everything that names a fixture inside a setup
/// names the use id), each once, in order: it holds Post until the probe's moves are checked
/// against it. Uses with no id at all are named together, once, as "workholding", also beside
/// named ones, so none is passed over; no workholding gives none.
#[must_use]
pub fn workholding_unchecked(workholding: &[solidcraft_cam_model::FixtureUse]) -> Vec<FindingKind> {
    let mut ids: Vec<String> = Vec::new();
    let mut unnamed = false;
    for u in workholding {
        let id = u.use_id();
        if id.is_empty() {
            unnamed = true;
        } else if !ids.iter().any(|known| known == id) {
            ids.push(id.to_string());
        }
    }
    if unnamed {
        ids.push("workholding".to_string());
    }
    ids.into_iter().map(|fixture| FindingKind::FixtureUnchecked { fixture, reason: WORKHOLDING_NOT_PASSED.to_string() }).collect()
}

/// The probe tool's parts as bands, from the tip up, as the simulation stacks a tool: the stylus
/// at half the tool's diameter (the ball) up its `flute_length`; the probe body at half the
/// `shaft_diameter` up to the `body_length` (stick-out); then each holder segment at its larger
/// diameter. The top band runs on up
/// (infinite), so nothing taller than the tool's parts is missed above them.
///
/// # Errors
/// A size that is not a length above zero, and a probe with no body size (shaft diameter and a
/// body length past the stylus), refused by name.
pub fn tool_bands(tool: &Tool) -> Result<Vec<ToolBand>, ToolpathError> {
    positive("probe ball diameter", tool.diameter)?;
    positive("stylus length (flute length)", tool.flute_length)?;
    let r = tool.diameter / 2.0;
    let stylus = tool.flute_length;
    // The body is what meets a jaw or a tall wall the stylus misses: without its size the check
    // would quietly fall back to the stylus, so the tool is refused until it is entered.
    if !(tool.shaft_diameter.is_finite() && tool.shaft_diameter > 0.0 && tool.body_length.is_finite() && tool.body_length > stylus) {
        return Err(ToolpathError::Probe(format!(
            "tool T{} has no probe body size: enter its shaft diameter and body length (longer than the stylus)",
            tool.number
        )));
    }
    let stick = tool.body_length;
    let body = tool.shaft_diameter / 2.0;
    let mut bands = vec![ToolBand { radius: r, from: 0.0, to: stylus }, ToolBand { radius: body, from: stylus, to: stick }];
    let mut h = stick;
    for s in tool.holder.iter().flat_map(|h| &h.segments) {
        let ok = |v: f64| v.is_finite() && (0.0..1.0e5).contains(&v);
        if !(ok(s.height) && ok(s.lower_diameter) && ok(s.upper_diameter)) {
            return Err(ToolpathError::Probe(format!("a holder segment of tool {} has a size that is not a length", tool.id)));
        }
        if s.height > 0.0 {
            bands.push(ToolBand { radius: s.lower_diameter.max(s.upper_diameter) / 2.0, from: h, to: h + s.height });
            h += s.height;
        }
    }
    if let Some(top) = bands.last_mut() {
        top.to = f64::INFINITY;
    }
    Ok(bands)
}

/// A picked feature, in the toolpath's frame (Z up the tool axis).
#[derive(Clone, Debug, PartialEq)]
pub enum ProbeFeature {
    /// A flat face facing up the tool axis, at height `z`, with its outline.
    Top { z: f64, outline: Vec<Region2> },
    /// A flat wall square to X or Y: the plane `axis = at`, its outward normal along `outward`
    /// (+1 or -1) on that axis, spanning `along` (lowest and highest coordinate on the other of X
    /// and Y) and `bottom` to `top` in Z.
    Side { axis: ProbeAxis, outward: f64, at: f64, along: (f64, f64), bottom: f64, top: f64 },
    /// A cylindrical face along the tool axis: a bore (`internal`) or a boss.
    Cylinder { center: Vec2, diameter: f64, internal: bool, bottom: f64, top: f64 },
}

/// A picked feature and the name it was picked by (`<body>::<name>`), which a finding names.
#[derive(Clone, Debug, PartialEq)]
pub struct ProbeTarget {
    pub name: String,
    pub feature: ProbeFeature,
}

/// The probing that measures `features` together, by their shapes alone: one wall or several facing
/// one way are surfaces, two square to one axis a web or a pocket by the way they face, two square
/// to each other a corner, and three or four a rectangle. An angle is measured on a wall a surface
/// is measured on too, so it is never the answer. A top beside other faces is touched before them
/// ([`top_first`]), so they alone say the type. `None` where no one type measures them all.
#[must_use]
pub fn kind_for(features: &[ProbeFeature]) -> Option<ProbeKind> {
    if features.iter().all(is_top) {
        return (!features.is_empty()).then_some(ProbeKind::SurfaceZ);
    }
    let rest = without_tops(features);
    let features = rest.as_slice();
    for (inside, kind) in [(true, ProbeKind::Bore), (false, ProbeKind::Boss)] {
        if features.iter().all(|f| matches!(f, ProbeFeature::Cylinder { internal, .. } if *internal == inside)) {
            return Some(kind);
        }
    }
    let (xs, ys) = (walls(features, ProbeAxis::X), walls(features, ProbeAxis::Y));
    if xs.len() + ys.len() != features.len() {
        return None;
    }
    match (&xs[..], &ys[..]) {
        (many, []) if one_way(many) => Some(ProbeKind::SurfaceX),
        ([], many) if one_way(many) => Some(ProbeKind::SurfaceY),
        ([a, b], []) => Some(if face_away(a, b) { ProbeKind::WebX } else { ProbeKind::PocketX }),
        ([], [a, b]) => Some(if face_away(a, b) { ProbeKind::WebY } else { ProbeKind::PocketY }),
        // Which side of each wall's plane the other one runs on.
        ([x], [y]) => match ((y.middle - x.at) * x.outward, (x.middle - y.at) * y.outward) {
            (a, b) if a > 0.0 && b > 0.0 => Some(ProbeKind::CornerInternal),
            (a, b) if a < 0.0 && b < 0.0 => Some(ProbeKind::CornerExternal),
            _ => None,
        },
        ([a, b], [_]) | ([_], [a, b]) if !one_way(&[*a, *b]) => Some(if face_away(a, b) { ProbeKind::RectBoss } else { ProbeKind::RectPocket }),
        ([a, b], [c, d]) if !one_way(&[*a, *b]) && !one_way(&[*c, *d]) => match (face_away(a, b), face_away(c, d)) {
            (true, true) => Some(ProbeKind::RectBoss),
            (false, false) => Some(ProbeKind::RectPocket),
            _ => None,
        },
        _ => None,
    }
}

/// Every type that measures `features` as they are, the one they say first ([`kind_for`]): a lone
/// wall is a surface or an angle. Empty where no one type measures them all.
#[must_use]
pub fn kinds_for(features: &[ProbeFeature]) -> Vec<ProbeKind> {
    let angle = match (kind_for(features), features) {
        (Some(ProbeKind::SurfaceX), [_]) => Some(ProbeKind::AngleX),
        (Some(ProbeKind::SurfaceY), [_]) => Some(ProbeKind::AngleY),
        _ => None,
    };
    kind_for(features).into_iter().chain(angle).collect()
}

/// Whether `kind` measures `features`, or would with more of them picked: a type chosen by hand is
/// kept while it does.
#[must_use]
pub fn takes(kind: ProbeKind, features: &[ProbeFeature]) -> bool {
    use ProbeKind as K;
    if top_first(kind) && features.iter().any(is_top) {
        // A top alone says a Z surface; with a wall beside it, the walls say.
        let rest = without_tops(features);
        return !rest.is_empty() && takes(kind, &rest);
    }
    let (xs, ys) = (walls(features, ProbeAxis::X), walls(features, ProbeAxis::Y));
    let flat = xs.len() + ys.len() == features.len();
    let pair = |w: &[Side], away: bool| match w {
        [] | [_] => true,
        [a, b] => !one_way(w) && face_away(a, b) == away,
        _ => false,
    };
    match kind {
        K::SurfaceZ | K::Bore | K::Boss => features.is_empty() || kind_for(features) == Some(kind),
        K::SurfaceX => flat && ys.is_empty(),
        K::SurfaceY => flat && xs.is_empty(),
        K::AngleX => flat && ys.is_empty() && xs.len() <= 1,
        K::AngleY => flat && xs.is_empty() && ys.len() <= 1,
        K::WebX | K::PocketX => flat && ys.is_empty() && pair(&xs, kind == K::WebX),
        K::WebY | K::PocketY => flat && xs.is_empty() && pair(&ys, kind == K::WebY),
        K::RectBoss | K::RectPocket => flat && pair(&xs, kind == K::RectBoss) && pair(&ys, kind == K::RectBoss),
        K::CornerExternal | K::CornerInternal => {
            flat && xs.len() <= 1 && ys.len() <= 1 && (features.len() < 2 || kind_for(features).is_none_or(|k| k == kind))
        }
    }
}

/// Whether a probing of this type touches a top picked beside its walls first, and sets Z from it
/// before X and Y in the same toolpath. Not a Z surface, which is only tops, nor an angle, which sets no X or Y.
#[must_use]
pub fn top_first(kind: ProbeKind) -> bool {
    !matches!(kind, ProbeKind::SurfaceZ | ProbeKind::AngleX | ProbeKind::AngleY)
}

fn is_top(feature: &ProbeFeature) -> bool {
    matches!(feature, ProbeFeature::Top { .. })
}

fn without_tops(features: &[ProbeFeature]) -> Vec<ProbeFeature> {
    features.iter().filter(|f| !is_top(f)).cloned().collect()
}

/// A flat wall square to X or Y, for [`kind_for`]: its plane, the way it faces, and its middle
/// along the other axis.
#[derive(Clone, Copy)]
struct Side {
    at: f64,
    outward: f64,
    middle: f64,
}

/// The walls among `features` square to `axis`.
fn walls(features: &[ProbeFeature], axis: ProbeAxis) -> Vec<Side> {
    let side = |f: &ProbeFeature| match f {
        ProbeFeature::Side { axis: a, outward, at, along, .. } if *a == axis => {
            Some(Side { at: *at, outward: *outward, middle: (along.0 + along.1) / 2.0 })
        }
        _ => None,
    };
    features.iter().filter_map(side).collect()
}

/// Whether all of `walls` (at least one) face the same way.
fn one_way(walls: &[Side]) -> bool {
    walls.first().is_some_and(|w| walls.iter().all(|x| x.outward * w.outward > 0.0))
}

/// Whether two walls that face opposite ways face away from each other.
fn face_away(a: &Side, b: &Side) -> bool {
    (b.at - a.at) * b.outward > 0.0
}

/// What an obstacle is: the part (or the stock) the probe measures, which touch moves may reach,
/// the fixture it measures, which they may too, or anything else (a fixture), which nothing may.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ObstacleKind {
    Part,
    /// The fixture body a face was picked on (`Probe::picks`).
    Touched,
    /// The other bodies of that fixture. A touch may reach them as well, but the ball is told when
    /// it comes close to one: a vise's bed under the jaw probed, or its other jaw.
    Picked,
    Fixture,
}

/// Every kind: what a move that touches nothing keeps clear of.
const ANY: [ObstacleKind; 4] = [ObstacleKind::Part, ObstacleKind::Touched, ObstacleKind::Picked, ObstacleKind::Fixture];

/// What a touch may run into.
const MEASURED: [ObstacleKind; 3] = [ObstacleKind::Part, ObstacleKind::Touched, ObstacleKind::Picked];

/// What the ball is kept [`FIXTURE_GAP`] over, and told when it passes close beside.
const NEAR: [ObstacleKind; 2] = [ObstacleKind::Picked, ObstacleKind::Fixture];

/// A solid as a prism in the toolpath's frame: `regions` (XY) from `bottom` to `top` (Z). A solid
/// that is not a prism is given as a stack of them.
#[derive(Clone, Debug, PartialEq)]
pub struct Obstacle {
    pub kind: ObstacleKind,
    pub name: String,
    pub regions: Vec<Region2>,
    pub bottom: f64,
    pub top: f64,
}

/// One cycle as planned: where it starts, what it measures, the point a finding names, and the
/// picks it is for.
struct Planned {
    start: Vec3,
    cycle: ProbeCycle,
    at: Vec3,
    names: String,
    /// How deep it measures; `None` on a face, which is touched from above.
    level: Option<Level>,
}

impl Planned {
    /// Measures `up` mm higher.
    fn lift(&mut self, up: f64) {
        self.at[2] += up;
        match &mut self.cycle {
            // These start over the feature and go down to their own height.
            ProbeCycle::Web { z, .. } | ProbeCycle::Boss { z, .. } => *z += up,
            _ => self.start[2] += up,
        }
        if let Some(level) = &mut self.level {
            level.equator += up;
        }
    }
}

/// How deep the walls of a cycle are measured.
#[derive(Clone, Copy, Debug)]
struct Level {
    /// The height of the ball's widest point, where it touches.
    equator: f64,
    /// The lowest top and the highest bottom of the walls measured.
    top: f64,
    bottom: f64,
    /// A bore measured near its wall's foot, or past it: the room under the tip is checked too.
    room: bool,
}

/// The walls a cycle measures, from the lowest of their tops to the highest of their bottoms.
#[derive(Clone, Copy)]
struct Wall {
    top: f64,
    bottom: f64,
    /// The ball is inside the feature, so the tip needs room as well.
    internal: bool,
    /// A round hole: its tip may pass the wall's foot.
    bore: bool,
    /// Of the stock ([`Probe::on_stock`]): beside an outside wall of it the ball may too.
    stock: bool,
}

/// How deep `wall` is measured, the ball's radius `r`: where `typed` puts the tip, else as the
/// module's heights say. `None` for a wall too short for it.
fn level(typed: Option<f64>, wall: Wall, r: f64) -> Option<Level> {
    let Wall { top, bottom, internal, bore, stock } = wall;
    if let Some(depth) = typed {
        let equator = top - depth + r;
        let on_wall = equator <= top - EDGE_ROOM + CLEAR && equator >= bottom + EDGE_ROOM - CLEAR;
        let clears = !internal || bore || equator - r >= bottom;
        let room = bore && equator - r < bottom - CLEAR;
        return (on_wall && clears).then_some(Level { equator, top, bottom, room });
    }
    let equator = top - r - WALL_MARGIN;
    if bottom <= equator - WALL_MARGIN && (!internal || bottom <= equator - r) {
        return Some(Level { equator, top, bottom, room: false });
    }
    let middle = (top + bottom) / 2.0;
    let beside = stock && !internal;
    ((bore || beside) && top - bottom >= 2.0 * EDGE_ROOM - CLEAR).then_some(Level { equator: middle, top, bottom, room: bore })
}

enum Step {
    Cycle(Planned),
    LeftOut { at: Vec3, names: String, why: ProbeLeftOut },
}

fn bad(name: &'static str, value: f64) -> ToolpathError {
    ToolpathError::Parameter { name, value }
}

fn positive(name: &'static str, v: f64) -> Result<(), ToolpathError> {
    if v.is_finite() && v > 0.0 { Ok(()) } else { Err(bad(name, v)) }
}

pub(crate) fn seg_start(s: &Seg2) -> Option<Vec2> {
    match *s {
        Seg2::Line { a, .. } => Some(a),
        Seg2::Arc { center, radius, start, .. } => Some(center + Vec2::from_angle(start) * radius),
        _ => None,
    }
}

/// The lowest and highest X and Y the region's outer loop reaches (lines by their ends, arcs by
/// their whole circle: a box round it, used only to pick a candidate point).
fn bounds(r: &Region2) -> Option<(Vec2, Vec2)> {
    let mut lo = Vec2::new(f64::INFINITY, f64::INFINITY);
    let mut hi = Vec2::new(f64::NEG_INFINITY, f64::NEG_INFINITY);
    let mut take = |p: Vec2| {
        lo = Vec2::new(lo.x.min(p.x), lo.y.min(p.y));
        hi = Vec2::new(hi.x.max(p.x), hi.y.max(p.y));
    };
    for s in &r.outer.segs {
        match *s {
            Seg2::Line { a, b } => {
                take(a);
                take(b);
            }
            Seg2::Arc { center, radius, .. } => {
                take(center - Vec2::new(radius, radius));
                take(center + Vec2::new(radius, radius));
            }
            _ => return None,
        }
    }
    (lo.x.is_finite() && hi.x.is_finite()).then_some((lo, hi))
}

/// A point of `outline` at least `r` inside its edges: the middle of the room left once the edges
/// are moved in by `r` when it lies in that room, else a point on that room's edge. `None` when
/// there is no such room.
///
/// # Errors
/// The region operation's refusal.
pub fn point_inside<K: Regions>(kernel: &K, outline: &[Region2], r: f64) -> Result<Option<Vec2>, ToolpathError> {
    let room = offset_regions(kernel, outline, -r)?;
    for region in &room {
        let Some((lo, hi)) = bounds(region) else { continue };
        let mid = (lo + hi) * 0.5;
        if crate::place::place_of(kernel, region, mid)? == RegionPlace::Inside {
            return Ok(Some(mid));
        }
    }
    Ok(room.first().and_then(|r| r.outer.segs.first()).and_then(seg_start))
}

/// The cycles `settings` asks for, on `targets`: a top picked beside the walls of another type first,
/// so Z is right before the probe goes down beside them.
fn plan<K: Regions>(kernel: &K, settings: &Probe, targets: &[ProbeTarget], r: f64) -> Result<Vec<Step>, ToolpathError> {
    let (tops, rest): (Vec<ProbeTarget>, Vec<ProbeTarget>) = targets.iter().cloned().partition(|t| is_top(&t.feature));
    if !top_first(settings.probe) || tops.is_empty() || rest.is_empty() {
        return plan_kind(kernel, settings, targets, r);
    }
    if settings.update != ProbeUpdate::WorkOffset {
        return Err(ToolpathError::Probe("a size is measured on the walls alone: take the top out of the picks".into()));
    }
    let mut steps = plan_kind(kernel, &Probe { probe: ProbeKind::SurfaceZ, ..settings.clone() }, &tops, r)?;
    steps.extend(plan_kind(kernel, settings, &rest, r)?);
    Ok(steps)
}

/// The cycles of [`plan`] for one type, on the faces it measures.
fn plan_kind<K: Regions>(kernel: &K, settings: &Probe, targets: &[ProbeTarget], r: f64) -> Result<Vec<Step>, ToolpathError> {
    let rc = settings.clearance;
    let stock = settings.on_stock();
    let depth = |top: f64, bottom: f64, internal: bool, bore: bool| level(settings.depth, Wall { top, bottom, internal, bore, stock }, r);
    // Where a finding points for a wall that is too short.
    let equator_under = |top: f64| top - r - WALL_MARGIN;
    let mut steps = Vec::new();
    let sides = |axis: ProbeAxis| -> Vec<&ProbeTarget> {
        targets.iter().filter(|t| matches!(t.feature, ProbeFeature::Side { axis: a, .. } if a == axis)).collect()
    };
    let wrong = |what: &'static str| ToolpathError::Probe(what.into());
    match settings.probe {
        ProbeKind::SurfaceZ => {
            for t in targets {
                let ProbeFeature::Top { z, outline } = &t.feature else {
                    return Err(wrong("a Z surface is measured on flat faces facing up the tool axis"));
                };
                match point_inside(kernel, outline, r)? {
                    Some(p) => steps.push(Step::Cycle(Planned {
                        start: [p.x, p.y, z + rc],
                        cycle: ProbeCycle::Surface { axis: ProbeAxis::Z, target: *z },
                        at: [p.x, p.y, *z],
                        names: t.name.clone(),
                        level: None,
                    })),
                    None => {
                        let at = outline.first().and_then(bounds).map_or([0.0, 0.0, *z], |(lo, hi)| {
                            let m = (lo + hi) * 0.5;
                            [m.x, m.y, *z]
                        });
                        steps.push(Step::LeftOut { at, names: t.name.clone(), why: ProbeLeftOut::TooNarrow });
                    }
                }
            }
        }
        ProbeKind::SurfaceX | ProbeKind::SurfaceY => {
            let want = if settings.probe == ProbeKind::SurfaceX { ProbeAxis::X } else { ProbeAxis::Y };
            for t in targets {
                let ProbeFeature::Side { axis, outward, at, along, bottom, top } = t.feature else {
                    return Err(wrong("a side surface is measured on a flat wall square to its axis"));
                };
                if axis != want {
                    return Err(wrong("the picked wall is not square to the surface cycle's axis"));
                }
                let level = depth(top, bottom, false, false);
                let equator = level.map_or(equator_under(top), |l| l.equator);
                let mid = (along.0 + along.1) / 2.0;
                let point = |on_axis: f64, z: f64| -> Vec3 { if axis == ProbeAxis::X { [on_axis, mid, z] } else { [mid, on_axis, z] } };
                let nominal = point(at, equator);
                if level.is_none() {
                    steps.push(Step::LeftOut { at: nominal, names: t.name.clone(), why: ProbeLeftOut::WallTooShort });
                    continue;
                }
                steps.push(Step::Cycle(Planned {
                    start: point(at + outward * (r + rc), equator - r),
                    cycle: ProbeCycle::Surface { axis, target: at },
                    at: nominal,
                    names: t.name.clone(),
                    level,
                }));
            }
        }
        ProbeKind::WebX | ProbeKind::WebY | ProbeKind::PocketX | ProbeKind::PocketY | ProbeKind::RectBoss | ProbeKind::RectPocket => {
            let external = matches!(settings.probe, ProbeKind::WebX | ProbeKind::WebY | ProbeKind::RectBoss);
            let axes: &[ProbeAxis] = match settings.probe {
                ProbeKind::WebX | ProbeKind::PocketX => &[ProbeAxis::X],
                ProbeKind::WebY | ProbeKind::PocketY => &[ProbeAxis::Y],
                _ => &[ProbeAxis::X, ProbeAxis::Y],
            };
            let wanted = 2 * axes.len();
            if targets.len() != wanted || axes.iter().any(|a| sides(*a).len() != 2) {
                return Err(ToolpathError::Probe(format!(
                    "pick {wanted} walls: two facing {} on each axis measured",
                    if external { "away from each other" } else { "each other" }
                )));
            }
            for &axis in axes {
                steps.push(pair(&sides(axis), axis, external, (settings.depth, stock), r, rc)?);
            }
        }
        ProbeKind::Bore | ProbeKind::Boss => {
            let internal = settings.probe == ProbeKind::Bore;
            for t in targets {
                let ProbeFeature::Cylinder { center, diameter, internal: i, bottom, top } = t.feature else {
                    return Err(wrong("a bore or boss is measured on a cylindrical face along the tool axis"));
                };
                if i != internal {
                    return Err(wrong(if internal {
                        "the picked cylinder is a boss, not a bore"
                    } else {
                        "the picked cylinder is a bore, not a boss"
                    }));
                }
                let level = depth(top, bottom, internal, internal);
                let equator = level.map_or(equator_under(top), |l| l.equator);
                let tip = equator - r;
                let at = [center.x, center.y, equator];
                let names = t.name.clone();
                if internal && diameter < 2.0 * r + WALL_MARGIN {
                    steps.push(Step::LeftOut { at, names, why: ProbeLeftOut::TooNarrow });
                } else if level.is_none() {
                    steps.push(Step::LeftOut { at, names, why: ProbeLeftOut::WallTooShort });
                } else if internal {
                    steps.push(Step::Cycle(Planned { start: [center.x, center.y, tip], cycle: ProbeCycle::Bore { diameter }, at, names, level }));
                } else {
                    steps.push(Step::Cycle(Planned {
                        start: [center.x, center.y, top + rc],
                        cycle: ProbeCycle::Boss { diameter, z: tip },
                        at,
                        names,
                        level,
                    }));
                }
            }
        }
        ProbeKind::CornerExternal | ProbeKind::CornerInternal => {
            let (xs, ys) = (sides(ProbeAxis::X), sides(ProbeAxis::Y));
            if targets.len() != 2 || xs.len() != 1 || ys.len() != 1 {
                return Err(wrong("pick the corner's two walls: one square to X and one square to Y"));
            }
            steps.push(corner(xs[0], ys[0], settings.probe == ProbeKind::CornerInternal, (settings.depth, stock), r, rc)?);
        }
        ProbeKind::AngleX | ProbeKind::AngleY => {
            let want = if settings.probe == ProbeKind::AngleX { ProbeAxis::X } else { ProbeAxis::Y };
            let [t] = targets else {
                return Err(wrong("pick the one wall whose angle is measured"));
            };
            let ProbeFeature::Side { axis, outward, at, along, bottom, top } = t.feature else {
                return Err(wrong("an angle is measured on a flat wall square to its axis"));
            };
            if axis != want {
                return Err(wrong("the picked wall is not square to the angle cycle's axis"));
            }
            let level = depth(top, bottom, false, false);
            let equator = level.map_or(equator_under(top), |l| l.equator);
            let mid = (along.0 + along.1) / 2.0;
            let point = |on_axis: f64, z: f64| -> Vec3 { if axis == ProbeAxis::X { [on_axis, mid, z] } else { [mid, on_axis, z] } };
            let nominal = point(at, equator);
            // Each touch keeps the ball 1 mm inside the wall's ends (angle plan, Toolpath).
            let spacing = (along.1 - along.0) - 2.0 * (r + WALL_MARGIN);
            if spacing <= 2.0 * r {
                steps.push(Step::LeftOut { at: nominal, names: t.name.clone(), why: ProbeLeftOut::TooNarrow });
            } else if level.is_none() {
                steps.push(Step::LeftOut { at: nominal, names: t.name.clone(), why: ProbeLeftOut::WallTooShort });
            } else {
                // A wall square to its axis: the manual's default A (p. 9-38), 90 probing X and
                // 0 probing Y.
                let nominal_deg = if axis == ProbeAxis::X { 90.0 } else { 0.0 };
                steps.push(Step::Cycle(Planned {
                    start: point(at + outward * (r + rc), equator - r),
                    cycle: ProbeCycle::Angle { axis, target: at, spacing, nominal_deg, angle: settings.angle },
                    at: nominal,
                    names: t.name.clone(),
                    level,
                }));
            }
        }
    }
    Ok(steps)
}

/// The picked feature with `left` mm of stock still on it: a face or wall further out along its
/// normal, a bore smaller and a boss bigger by twice that. A bore the stock closes keeps a
/// diameter of 0, which the cycle leaves out as too narrow.
fn with_stock(mut target: ProbeTarget, left: f64) -> ProbeTarget {
    match &mut target.feature {
        ProbeFeature::Top { z, .. } => *z += left,
        ProbeFeature::Side { outward, at, .. } => *at += *outward * left,
        ProbeFeature::Cylinder { diameter, internal: true, .. } => *diameter = (*diameter - 2.0 * left).max(0.0),
        ProbeFeature::Cylinder { diameter, internal: false, .. } => *diameter += 2.0 * left,
    }
    target
}

/// The highest point of a feature, mm.
pub fn top_of(f: &ProbeFeature) -> f64 {
    match f {
        ProbeFeature::Top { z, .. } => *z,
        ProbeFeature::Side { top, .. } | ProbeFeature::Cylinder { top, .. } => *top,
    }
}

/// A web (two walls facing away from each other) or a pocket (two facing each other) on `axis`.
fn pair(
    walls: &[&ProbeTarget],
    axis: ProbeAxis,
    external: bool,
    (typed, stock): (Option<f64>, bool),
    r: f64,
    rc: f64,
) -> Result<Step, ToolpathError> {
    let mut w: Vec<(f64, f64, (f64, f64), f64, f64)> = walls
        .iter()
        .filter_map(|t| match t.feature {
            ProbeFeature::Side { outward, at, along, bottom, top, .. } => Some((at, outward, along, bottom, top)),
            _ => None,
        })
        .collect();
    w.sort_by(|a, b| a.0.total_cmp(&b.0));
    let names = walls.iter().map(|t| t.name.as_str()).collect::<Vec<_>>().join(", ");
    let [(lo, out_lo, along_lo, bottom_lo, top_lo), (hi, out_hi, along_hi, bottom_hi, top_hi)] = w[..] else {
        return Err(ToolpathError::Probe("pick two walls on each axis measured".into()));
    };
    let facing_away = out_lo < 0.0 && out_hi > 0.0;
    let facing = out_lo > 0.0 && out_hi < 0.0;
    if (external && !facing_away) || (!external && !facing) || hi - lo <= 0.0 {
        return Err(ToolpathError::Probe(if external {
            "a web's two walls must face away from each other".into()
        } else {
            "a pocket's two walls must face each other".into()
        }));
    }
    let (a0, a1) = (along_lo.0.max(along_hi.0), along_lo.1.min(along_hi.1));
    if a1 < a0 {
        return Err(ToolpathError::Probe("the two walls do not overlap across: nothing is measured between them".into()));
    }
    let mid = (a0 + a1) / 2.0;
    let centre = (lo + hi) / 2.0;
    let width = hi - lo;
    let top = top_lo.min(top_hi);
    let bottom = bottom_lo.max(bottom_hi);
    let level = level(typed, Wall { top, bottom, internal: !external, bore: false, stock }, r);
    let equator = level.map_or(top - r - WALL_MARGIN, |l| l.equator);
    let tip = equator - r;
    let point = |on_axis: f64, z: f64| -> Vec3 { if axis == ProbeAxis::X { [on_axis, mid, z] } else { [mid, on_axis, z] } };
    let at = point(centre, equator);
    if !external && width < 2.0 * r + WALL_MARGIN {
        return Ok(Step::LeftOut { at, names, why: ProbeLeftOut::TooNarrow });
    }
    if level.is_none() {
        return Ok(Step::LeftOut { at, names, why: ProbeLeftOut::WallTooShort });
    }
    Ok(Step::Cycle(if external {
        Planned { start: point(centre, top_lo.max(top_hi) + rc), cycle: ProbeCycle::Web { axis, width, z: tip }, at, names, level }
    } else {
        Planned { start: point(centre, tip), cycle: ProbeCycle::Pocket { axis, width }, at, names, level }
    }))
}

/// A corner where a wall square to X meets one square to Y (manual pp. 7-13, 7-17). The corner
/// is where the two walls' planes cross, so a broken or chamfered edge still gives the sharp
/// corner. The start is off the corner on its diagonal, the stylus radius plus the clearance
/// off each face, at the measuring height: outside both faces for an external corner, inside
/// both for an internal one. Each face is then touched that same distance along it from the
/// corner (`ProbeCycle::expanded`), so each wall must run at least that far, and a
/// [`WALL_MARGIN`] more, from the corner.
fn corner(
    x_wall: &ProbeTarget,
    y_wall: &ProbeTarget,
    internal: bool,
    (typed, stock): (Option<f64>, bool),
    r: f64,
    rc: f64,
) -> Result<Step, ToolpathError> {
    let (
        ProbeFeature::Side { outward: ox, at: cx, along: x_along, bottom: x_bottom, top: x_top, .. },
        ProbeFeature::Side { outward: oy, at: cy, along: y_along, bottom: y_bottom, top: y_top, .. },
    ) = (&x_wall.feature, &y_wall.feature)
    else {
        return Err(ToolpathError::Probe("a corner is measured on two flat walls, one square to X and one square to Y".into()));
    };
    let (ox, oy, cx, cy) = (*ox, *oy, *cx, *cy);
    let off = r + rc;
    // Along each wall from the corner: an internal corner's walls run the way the other wall
    // faces (into the pocket); an external corner's run the other way (back along the part).
    let way = if internal { 1.0 } else { -1.0 };
    let on = |v: f64, span: (f64, f64)| v >= span.0 + WALL_MARGIN && v <= span.1 - WALL_MARGIN;
    // Where the wall square to X is touched (a Y coordinate), and the wall square to Y (an X).
    let (touch_y, touch_x) = (cy + way * oy * off, cx + way * ox * off);
    let names = format!("{}, {}", x_wall.name, y_wall.name);
    let top = x_top.min(*y_top);
    let bottom = x_bottom.max(*y_bottom);
    let level = level(typed, Wall { top, bottom, internal, bore: false, stock }, r);
    let equator = level.map_or(top - r - WALL_MARGIN, |l| l.equator);
    let tip = equator - r;
    let at = [cx, cy, equator];
    if !(on(touch_y, *x_along) && on(touch_x, *y_along)) {
        // The walls run the other way from the corner: the other kind of corner was picked.
        let (other_y, other_x) = (cy - way * oy * off, cx - way * ox * off);
        if on(other_y, *x_along) && on(other_x, *y_along) {
            return Err(ToolpathError::Probe(if internal {
                "the picked walls make an outside corner, not an inside one".into()
            } else {
                "the picked walls make an inside corner, not an outside one".into()
            }));
        }
        // A wall too short to be touched that far from the corner.
        return Ok(Step::LeftOut { at, names, why: ProbeLeftOut::TooNarrow });
    }
    if level.is_none() {
        return Ok(Step::LeftOut { at, names, why: ProbeLeftOut::WallTooShort });
    }
    Ok(Step::Cycle(Planned { start: [cx + ox * off, cy + oy * off, tip], cycle: ProbeCycle::Corner { internal, x: cx, y: cy }, at, names, level }))
}

/// How deep, mm, the kernel's overlap has to be to count. It lays chords along every arc to a
/// quarter of this and holds each piece of the other outline against all of them, so 1e-9 took
/// hundreds of thousands of chords and seconds a move at a round wall.
const OVERLAP_EPS: f64 = 1e-6;

/// How far a side must reach into the band round a move to be a hit without asking the kernel, mm.
const PLAIN_HIT: f64 = 1e-3;

/// The most stretches a move is halved into to clear one region by distances alone; past it the
/// kernel is asked.
const MAX_STRETCHES: usize = 256;

/// The obstacles a probing toolpath's moves are checked against, each region's sides ready to be
/// measured to. The kernel answers whether two regions overlap in time that grows with their
/// sides, and one cycle asks some hundred times: on a plate with a few hundred holes that was
/// most of its time (2026-12-23), so a move is first judged by its distance to the sides.
struct Surroundings<'a, K: Regions> {
    kernel: &'a K,
    obstacles: &'a [Obstacle],
    /// Only the obstacles all below this height count.
    below: f64,
    /// Per obstacle and region, the points known to be inside (or outside) it, by their bits: the
    /// end of a move clear of its sides, where the next move starts.
    sides: RefCell<HashMap<(usize, usize, [u64; 2]), bool>>,
}

impl<'a, K: Regions> Surroundings<'a, K> {
    fn new(kernel: &'a K, obstacles: &'a [Obstacle]) -> Self {
        Surroundings { kernel, obstacles, below: f64::INFINITY, sides: RefCell::default() }
    }

    /// Whether any of `bands` (parts of the probe, heights above the tip) meets an obstacle of
    /// `kinds` anywhere on the straight move of the tip from `a` to `b`: a part's band round the
    /// move overlaps the obstacle's prism, and the heights the part sweeps meet the prism's.
    /// Undecided counts as a hit.
    fn hits(&self, a: Vec3, b: Vec3, bands: &[ToolBand], kinds: &[ObstacleKind]) -> Result<bool, ToolpathError> {
        let (low, high) = (a[2].min(b[2]), a[2].max(b[2]));
        let (p, q) = (Vec2::new(a[0], a[1]), Vec2::new(b[0], b[1]));
        for band in bands {
            let radius = band.radius - CLEAR;
            let (from, to) = (low + band.from, high + band.to);
            for (oi, o) in self.obstacles.iter().enumerate().filter(|(_, o)| kinds.contains(&o.kind) && o.top <= self.below) {
                if o.top <= from + CLEAR / 2.0 || o.bottom >= to - CLEAR / 2.0 {
                    continue;
                }
                for (ri, region) in o.regions.iter().enumerate() {
                    if self.meets((oi, ri), region, p, q, radius)? {
                        return Ok(true);
                    }
                }
            }
        }
        Ok(false)
    }

    /// The highest fixture with its top under `under` that a stylus of `radius` passes over on the
    /// straight moves `path`.
    fn fixture_under(&self, path: &[(Vec2, Vec2)], radius: f64, under: f64) -> Result<Option<&'a Obstacle>, ToolpathError> {
        let mut highest: Option<&Obstacle> = None;
        for (oi, o) in self.obstacles.iter().enumerate() {
            if !NEAR.contains(&o.kind) || o.top > under || highest.is_some_and(|h| h.top >= o.top) {
                continue;
            }
            for (ri, region) in o.regions.iter().enumerate() {
                let mut over = false;
                for (p, q) in path {
                    over = over || self.meets((oi, ri), region, *p, *q, radius - CLEAR)?;
                }
                if over {
                    highest = Some(o);
                    break;
                }
            }
        }
        Ok(highest)
    }

    /// The fixture closest beside the ball of `r` on the tip's straight moves `path`, and how far
    /// from its side, mm: one less than [`FIXTURE_GAP_TYPED`] from it there, and up to less than
    /// that under the tip or higher. One right under the ball is [`Surroundings::fixture_under`]'s.
    fn fixture_beside(&self, path: &[(Vec3, Vec3)], r: f64) -> Result<Option<(&'a Obstacle, f64)>, ToolpathError> {
        let mut closest: Option<(&Obstacle, f64)> = None;
        for (oi, o) in self.obstacles.iter().enumerate().filter(|(_, o)| NEAR.contains(&o.kind)) {
            for (a, b) in path {
                if o.top <= a[2].min(b[2]) - FIXTURE_GAP_TYPED + CLEAR {
                    continue;
                }
                let (p, q) = (Vec2::new(a[0], a[1]), Vec2::new(b[0], b[1]));
                for (ri, region) in o.regions.iter().enumerate() {
                    let within = |gap: f64| self.meets((oi, ri), region, p, q, r + gap - CLEAR);
                    let (mut clear, mut met) = (0.0, closest.map_or(FIXTURE_GAP_TYPED, |c| c.1));
                    if !within(met)? || within(clear)? {
                        continue;
                    }
                    while met - clear > CLEAR {
                        let mid = (clear + met) / 2.0;
                        if within(mid)? { met = mid } else { clear = mid }
                    }
                    closest = Some((o, met));
                }
            }
        }
        Ok(closest)
    }

    /// Whether the band of `radius` round the line from `p` to `q` overlaps `region`.
    fn meets(&self, id: (usize, usize), region: &Region2, p: Vec2, q: Vec2, radius: f64) -> Result<bool, ToolpathError> {
        let key = |v: Vec2| (id.0, id.1, [v.x.to_bits(), v.y.to_bits()]);
        match sides_in_band(region, p, q, radius) {
            Some(true) => return Ok(true),
            // No side reaches the band, so all of it is on one side of the region's edge: where
            // either end already was, if a move before it found out.
            Some(false) => {
                let known = [p, q].iter().find_map(|v| self.sides.borrow().get(&key(*v)).copied());
                let inside = match known {
                    Some(inside) => inside,
                    None => crate::place::place_of(self.kernel, region, p)? != RegionPlace::Outside,
                };
                self.sides.borrow_mut().extend([(key(p), inside), (key(q), inside)]);
                return Ok(inside);
            }
            None => {}
        }
        self.overlaps(region, p, q, radius)
    }

    /// The kernel's own answer; undecided counts as an overlap.
    fn overlaps(&self, region: &Region2, p: Vec2, q: Vec2, radius: f64) -> Result<bool, ToolpathError> {
        let swept = segment_band(&Seg2::Line { a: p, b: q }, radius)?;
        Ok(swept.iter().any(|piece| self.kernel.regions_overlap(piece, region, OVERLAP_EPS) != Some(false)))
    }
}

/// Whether a side of `region` runs into the band of `radius` round the line from `p` to `q`, by
/// distances: from a point of the line, no side is nearer to the rest of a stretch than its
/// distance less the stretch's half length. `None` when that can't tell (a side that only just
/// reaches the band, a curve that is neither a line nor an arc, whose distance is not exact, or a
/// number that isn't finite).
fn sides_in_band(region: &Region2, p: Vec2, q: Vec2, radius: f64) -> Option<bool> {
    let sides: Vec<&Seg2> = region.loops().flat_map(|lp| lp.segs.iter()).collect();
    if !sides.iter().all(|s| matches!(s, Seg2::Line { .. } | Seg2::Arc { .. })) {
        return None;
    }
    // Only the sides near the whole line matter to any stretch of it.
    let mid = p.lerp(q, 0.5);
    let half = p.dist(q) / 2.0;
    // A comparison with a number that isn't finite would drop the side, and call the way clear.
    if !(radius + half).is_finite() || sides.iter().any(|s| !s.distance_to(mid).is_finite()) {
        return None;
    }
    let near: Vec<&Seg2> = sides.into_iter().filter(|s| s.distance_to(mid) < radius + half).collect();
    let mut open = vec![(p, q)];
    let mut seen = 0;
    while let Some((a, b)) = open.pop() {
        seen += 1;
        let mid = a.lerp(b, 0.5);
        let away = near.iter().map(|s| s.distance_to(mid)).fold(f64::INFINITY, f64::min);
        if away < radius - PLAIN_HIT {
            return Some(true);
        }
        if away - a.dist(b) / 2.0 >= radius {
            continue;
        }
        if seen >= MAX_STRETCHES || away.is_nan() {
            return None;
        }
        open.extend([(a, mid), (mid, b)]);
    }
    Some(false)
}

/// `name` for a note: its own braces would read as a length.
fn plain(name: &str) -> String {
    name.replace(['{', '}'], "")
}

fn sub(a: Vec3, b: Vec3) -> Vec3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn same(a: Vec3, b: Vec3) -> bool {
    sub(a, b).iter().all(|d| d.abs() <= 1e-9)
}

/// How far past its touches `cycle` is checked, its overtravel `q`: all of it, but in a bore only
/// [`WALL_MARGIN`], since the wall round the ball stops it there.
fn checked_past(cycle: &ProbeCycle, q: f64) -> f64 {
    if matches!(cycle, ProbeCycle::Bore { .. }) { q.min(WALL_MARGIN) } else { q }
}

/// Ends each touch of an expanded cycle (a move the next one undoes) that starts at `from` `by`
/// sooner.
fn stop_short(run: &mut [Move], from: Vec3, by: f64) {
    use solidcraft_math::prelude::*;
    let mut here = from;
    for k in 0..run.len() {
        let Some(to) = run.get(k).map(|m| m.to) else { return };
        if run.get(k + 1).is_some_and(|n| same(n.to, here))
            && let Some(m) = run.get_mut(k)
        {
            let d = sub(to, here);
            let back = (by / d[0].det_hypot(d[1]).det_hypot(d[2]).max(f64::MIN_POSITIVE)).min(1.0);
            m.to = std::array::from_fn(|i| to[i] - d[i] * back);
        }
        here = to;
    }
}

/// Whether the expanded cycle meets anything but its own touches, `q` the overtravel it was
/// expanded with.
fn cycle_hits<K: Regions>(around: &Surroundings<'_, K>, start: Vec3, moves: &[Move], bands: &[ToolBand], q: f64) -> Result<bool, ToolpathError> {
    let (stylus, body) = bands.split_at(1.min(bands.len()));
    let mut from = start;
    let mut retrace: Option<Vec3> = None;
    for (i, m) in moves.iter().enumerate() {
        let to = m.to;
        // The way back from a touch retraces it: checked with the touch.
        if retrace.take().is_some_and(|back_to| same(back_to, to)) {
            from = to;
            continue;
        }
        // A touch is a move the next one undoes: it runs into its target by design, so the
        // stylus against the part only up to the touch (`q` short of its end, and TOUCH_TOL
        // more, the line the simulation draws); the body above it and every fixture all the way.
        let touch = moves.get(i + 1).is_some_and(|n| same(n.to, from));
        if touch {
            retrace = Some(from);
            let d = sub(to, from);
            let len = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
            let back = (q + TOUCH_TOL) / len.max(f64::MIN_POSITIVE);
            let short = if back < 1.0 { [to[0] - d[0] * back, to[1] - d[1] * back, to[2] - d[2] * back] } else { from };
            if around.hits(from, short, stylus, &MEASURED)?
                || around.hits(from, to, body, &MEASURED)?
                || around.hits(from, to, bands, &[ObstacleKind::Fixture])?
            {
                return Ok(true);
            }
        } else if around.hits(from, to, bands, &ANY)? {
            return Ok(true);
        }
        from = to;
    }
    Ok(false)
}

/// `targets` with the stock `settings` says is still on them.
fn as_left(settings: &Probe, targets: &[ProbeTarget]) -> Vec<ProbeTarget> {
    let left = if settings.from_stock { 0.0 } else { settings.stock_left };
    targets.iter().map(|t| if left > 0.0 { with_stock(t.clone(), left) } else { t.clone() }).collect()
}

/// Lifts `p` to [`FIXTURE_GAP`] over the fixtures its ball passes over while it measures, where
/// its depth is worked out and the wall's top allows. Gives the fixture the tip still comes closer
/// to than that and how close, mm.
fn clear_fixtures<K: Regions>(
    around: &Surroundings<'_, K>,
    p: &mut Planned,
    settings: &Probe,
    r: f64,
) -> Result<Option<(String, f64)>, ToolpathError> {
    let Some(level) = p.level else { return Ok(None) };
    let tip = level.equator - r;
    let q = checked_past(&p.cycle, settings.overtravel);
    let expanded = p.cycle.expanded(p.start, r, q, settings.clearance, settings.feed).map_err(ToolpathError::Probe)?;
    let mut from = p.start;
    let mut path = Vec::new();
    for m in &expanded {
        if from[2].max(m.to[2]) <= tip + CLEAR {
            path.push((Vec2::new(from[0], from[1]), Vec2::new(m.to[0], m.to[1])));
        }
        from = m.to;
    }
    // The ball's widest point stays this far down the wall.
    let highest = level.top - WALL_MARGIN - r;
    if settings.depth.is_none()
        && !level.room
        && let Some(o) = around.fixture_under(&path, r, highest)?
    {
        let up = (o.top + FIXTURE_GAP).min(highest) - tip;
        if up > CLEAR {
            p.lift(up);
        }
    }
    let tip = p.level.map_or(tip, |l| l.equator - r);
    // A typed depth is rounded where it is typed, to .0001 in.
    let near = if settings.depth.is_some() { 0.005 } else { CLEAR };
    let close = around.fixture_under(&path, r, tip + CLEAR)?;
    Ok(close.map(|o| (o.name.clone(), (tip - o.top).max(0.0))).filter(|(_, gap)| *gap < FIXTURE_GAP - near))
}

/// A bore probed with the tip past its wall's foot, in the toolpath's frame, mm.
#[derive(Clone, Debug, PartialEq)]
pub struct PastFoot {
    pub center: Vec2,
    pub radius: f64,
    /// Where the wall ends and the lowest the tip goes.
    pub foot: f64,
    pub tip: f64,
}

/// The bores among `targets` that `moves` ([`probe`]'s, with the same `settings` and `bands`)
/// measures with the tip past the wall's foot: what stands under the wall there meets the ball.
#[must_use]
pub fn past_the_foot<K: Regions>(kernel: &K, settings: &Probe, targets: &[ProbeTarget], bands: &[ToolBand], moves: &[Move]) -> Vec<PastFoot> {
    let Some(r) = bands.first().map(|b| b.radius) else { return Vec::new() };
    let steps = plan(kernel, settings, &as_left(settings, targets), r).unwrap_or_default();
    let cycles = steps.into_iter().filter_map(|s| if let Step::Cycle(p) = s { Some(p) } else { None });
    cycles
        .filter_map(|p| {
            let ProbeCycle::Bore { diameter } = p.cycle else { return None };
            let (level, tip) = (p.level?, p.start[2]);
            let made = moves.iter().any(|m| matches!(m.kind, MoveKind::Probe { .. }) && same(m.to, p.start));
            (made && tip < level.bottom - CLEAR).then(|| PastFoot {
                center: Vec2::new(p.start[0], p.start[1]),
                radius: diameter / 2.0,
                foot: level.bottom,
                tip,
            })
        })
        .collect()
}

/// The probing toolpath's moves and findings: for each cycle `settings` asks for on `targets`, a
/// rapid at `clearance_z` (raised to the highest start if that is higher) over its start, a
/// protected move down, the cycle and a protected move back up; every cycle that cannot be made
/// safely is left out with a [`FindingKind::ProbeCycleLeftOut`] instead. `bands` are the probe's
/// parts ([`tool_bands`]): the first is the stylus, its radius the ball's. Errs only for a value
/// that is not usable or picks that do not make the cycle asked for.
pub fn probe<K: Regions>(
    kernel: &K,
    settings: &Probe,
    targets: &[ProbeTarget],
    obstacles: &[Obstacle],
    bands: &[ToolBand],
    clearance_z: f64,
) -> Result<(Vec<Move>, Vec<Finding>), ToolpathError> {
    let Some(stylus) = bands.first() else {
        return Err(ToolpathError::Probe("the probe has no stylus".into()));
    };
    let stylus_radius = stylus.radius;
    positive("stylus radius", stylus_radius)?;
    for b in bands {
        if !(b.radius.is_finite() && b.radius > 0.0 && b.from.is_finite() && b.to > b.from) {
            return Err(ToolpathError::Probe(format!("a part of the probe has a size that is not a length: {b:?}")));
        }
    }
    positive("overtravel", settings.overtravel)?;
    positive("probe feed", settings.feed)?;
    positive("probe clearance", settings.clearance)?;
    settings.update.check(settings.probe).map_err(ToolpathError::Probe)?;
    if !clearance_z.is_finite() {
        return Err(bad("clearance height", clearance_z));
    }
    if targets.is_empty() {
        return Err(ToolpathError::NoGeometry);
    }
    let mut near: Vec<(String, String, f64)> = Vec::new();
    let (r, q, rc, feed) = (stylus_radius, settings.overtravel, settings.clearance, settings.feed);
    if !(settings.stock_left.is_finite() && settings.stock_left >= 0.0) {
        return Err(bad("stock left on the probed faces", settings.stock_left));
    }
    if let Some(depth) = settings.depth {
        positive("depth", depth)?;
        if depth < r + EDGE_ROOM - CLEAR && settings.probe != ProbeKind::SurfaceZ {
            return Err(ToolpathError::Probe("the depth is too small: the ball's widest point must go .020 in (0.5 mm) down the wall".into()));
        }
    }
    let targets = as_left(settings, targets);
    let mut steps = plan(kernel, settings, &targets, r)?;
    // A top left out is said as the Z surface it is, not as the walls' type.
    let cycle_of = |names: &str| {
        if targets.iter().any(|t| t.name == names && is_top(&t.feature)) { ProbeKind::SurfaceZ } else { settings.probe }
    };
    let around = Surroundings::new(kernel, obstacles);
    for step in &mut steps {
        if let Step::Cycle(p) = step {
            // How close the tip still is, where it is too close.
            if let Some((fixture, gap)) = clear_fixtures(&around, p, settings, r)? {
                near.push((p.names.clone(), fixture, gap));
            }
        }
    }
    let safe = steps.iter().fold(clearance_z, |z, s| match s {
        Step::Cycle(p) => z.max(p.start[2]),
        Step::LeftOut { .. } => z,
    });
    let up = [0.0, 0.0, 1.0];
    let mut moves: Vec<Move> = Vec::new();
    let mut findings = Vec::new();
    let mut here: Option<Vec3> = None;
    let mut lowered = bands.to_vec();
    if let Some(stylus) = lowered.first_mut() {
        stylus.from -= WALL_MARGIN;
    }
    for step in steps {
        let p = match step {
            Step::Cycle(p) => p,
            Step::LeftOut { at, names, why } => {
                findings.push(Finding { at, kind: FindingKind::ProbeCycleLeftOut { cycle: cycle_of(&names), feature: names, why } });
                continue;
            }
        };
        let across = match p.cycle {
            ProbeCycle::Bore { diameter } => Some(diameter),
            ProbeCycle::Pocket { width, .. } => Some(width),
            _ => None,
        };
        if let Some(w) = across.filter(|w| *w < 2.0 * r + TIGHT_ROOM) {
            findings.push(Finding { at: p.at, kind: FindingKind::note(TIGHT_NOTE, &[w - 2.0 * r]) });
        }
        if settings.on_stock() && rc < STOCK_ROOM && matches!(p.cycle, ProbeCycle::Web { .. } | ProbeCycle::Boss { .. }) {
            findings.push(Finding { at: p.at, kind: FindingKind::note(STOCK_NOTE, &[rc]) });
        }
        let over = [p.start[0], p.start[1], safe];
        let past = checked_past(&p.cycle, q);
        let expanded = p.cycle.expanded(p.start, r, past, rc, feed).map_err(ToolpathError::Probe)?;
        let mut left_out = |why| {
            findings.push(Finding { at: p.at, kind: FindingKind::ProbeCycleLeftOut { cycle: cycle_of(&p.names), feature: p.names.clone(), why } })
        };
        // What stands under a wall touched near its foot makes the wall too short for the ball.
        if let Some(l) = p.level.filter(|l| l.room) {
            let under = Surroundings { below: l.bottom + CLEAR, ..Surroundings::new(kernel, obstacles) };
            if under.hits(over, p.start, &lowered, &ANY)? || cycle_hits(&under, p.start, &expanded, &lowered, past)? {
                // Only a fixture in the way: it is named, so the person knows what to move.
                let mut named: Option<&Obstacle> = None;
                let mut part = false;
                for o in obstacles.iter().filter(|o| o.top <= under.below) {
                    let one = Surroundings::new(kernel, std::slice::from_ref(o));
                    if one.hits(over, p.start, &lowered, &ANY)? || cycle_hits(&one, p.start, &expanded, &lowered, past)? {
                        part |= o.kind != ObstacleKind::Fixture;
                        named = named.filter(|n| n.top >= o.top).or(Some(o));
                    }
                }
                match named.filter(|_| !part) {
                    Some(o) => {
                        left_out(ProbeLeftOut::FixtureUnder);
                        let name = plain(&o.name);
                        findings.push(Finding { at: p.at, kind: FindingKind::note(format!("{name} {UNDER_NOTE}"), &[WALL_MARGIN]) });
                    }
                    None => left_out(ProbeLeftOut::WallTooShort),
                }
                continue;
            }
        }
        let approach = here.map_or(Ok(false), |h| around.hits(h, over, bands, &ANY))? || around.hits(over, p.start, bands, &ANY)?;
        if approach {
            left_out(ProbeLeftOut::NoClearApproach);
            continue;
        }
        if cycle_hits(&around, p.start, &expanded, bands, past)? {
            left_out(ProbeLeftOut::Collision);
            continue;
        }
        if p.level.is_some_and(|l| l.room)
            && (around.hits(over, p.start, &lowered, &ANY)? || cycle_hits(&around, p.start, &expanded, &lowered, past)?)
        {
            left_out(ProbeLeftOut::WallTooShort);
            continue;
        }
        if let Some((_, fixture, gap)) = near.iter().find(|(names, ..)| *names == p.names) {
            let kind = if settings.depth.is_some() && *gap >= FIXTURE_GAP_TYPED - CLEAR {
                FindingKind::note(format!("At the typed depth the probe's tip passes {{}} above {}", plain(fixture)), &[*gap])
            } else {
                FindingKind::ProbeNearFixture { fixture: fixture.clone(), gap: *gap }
            };
            findings.push(Finding { at: p.at, kind });
        }
        // Past the wall that stops the ball in a bore, the overtravel may still reach a fixture.
        if past < q {
            let whole = p.cycle.expanded(p.start, r, q, rc, feed).map_err(ToolpathError::Probe)?;
            let mut beyond: Option<&Obstacle> = None;
            for o in obstacles.iter().filter(|o| o.kind == ObstacleKind::Fixture) {
                if beyond.is_none_or(|b| o.top > b.top) && cycle_hits(&Surroundings::new(kernel, std::slice::from_ref(o)), p.start, &whole, bands, q)?
                {
                    beyond = Some(o);
                }
            }
            if let Some(o) = beyond {
                // A name's own braces would read as a length.
                let name = o.name.replace(['{', '}'], "");
                findings.push(Finding { at: p.at, kind: FindingKind::note(format!("{} {name} {}", BEYOND_NOTE[0], BEYOND_NOTE[1]), &[]) });
            }
        }
        // A vise's place is as uncertain sideways as in height. Up to that far short of the touch:
        // what is flush with the wall, or behind a thin one, is not beside the ball.
        let mut run = p.cycle.expanded(p.start, r, CLEAR, rc, feed).map_err(ToolpathError::Probe)?;
        stop_short(&mut run, p.start, CLEAR + FIXTURE_GAP_TYPED);
        let tips: Vec<Vec3> = [over, p.start].into_iter().chain(run.iter().map(|m| m.to)).collect();
        let path: Vec<(Vec3, Vec3)> = tips.iter().copied().zip(tips.iter().copied().skip(1)).collect();
        if let Some((o, gap)) = around.fixture_beside(&path, r)? {
            let why = format!(
                "The probe's ball passes only {{}} beside {}. Check where the fixture stands on the table, or type a smaller depth",
                plain(&o.name)
            );
            findings.push(Finding { at: p.at, kind: FindingKind::ProbeWarning { why, lengths: vec![gap] } });
        }
        // One cycle corrects the tool: a second hole measured in the same operation reads the
        // same error again, so correcting from it too would move the offset twice. The rest are
        // checked to the same limit.
        let update = match &settings.update {
            ProbeUpdate::ToolOffset { limit, .. } if !moves.is_empty() => ProbeUpdate::CheckSize { tolerance: *limit },
            update => update.clone(),
        };
        moves.push(Move { role: solidcraft_cam_model::MoveRole::Auto, kind: MoveKind::Rapid, to: over, axis: up, feed: 0.0 });
        moves.push(Move { role: solidcraft_cam_model::MoveRole::Auto, kind: MoveKind::ProbeMove, to: p.start, axis: up, feed });
        moves.push(Move {
            role: solidcraft_cam_model::MoveRole::Auto,
            kind: MoveKind::Probe { cycle: p.cycle, overtravel: q, clearance: rc, stylus_radius: r, update },
            to: p.start,
            axis: up,
            feed,
        });
        moves.push(Move { role: solidcraft_cam_model::MoveRole::Auto, kind: MoveKind::ProbeMove, to: over, axis: up, feed });
        here = Some(over);
    }
    Ok((moves, findings))
}

/// How low anything counts for the cycles `settings` asks for on `targets` (in the toolpath's
/// frame): the lowest the tip goes and the room asked for under it ([`FIXTURE_GAP`],
/// [`WALL_MARGIN`]). An obstacle all below it is never met. `None` when there is no cycle, or
/// when they can't be planned ([`probe`] then says why).
#[must_use]
pub fn lowest_tip<K: Regions>(kernel: &K, settings: &Probe, targets: &[ProbeTarget], bands: &[ToolBand]) -> Option<f64> {
    tip_box(kernel, settings, targets, bands).map(|(low, _)| low[2])
}

/// The box round everywhere the tip goes in the cycles `settings` asks for on `targets`, its low
/// and high corners (the clearance height taken as 0, so only its bottom is a real height, with
/// the room asked for under the tip): every
/// move, the ones between the cycles too, is a straight line between two of its places. An
/// obstacle further outside it than the probe is wide, seen from above, is never met.
#[must_use]
pub fn tip_box<K: Regions>(kernel: &K, settings: &Probe, targets: &[ProbeTarget], bands: &[ToolBand]) -> Option<(Vec3, Vec3)> {
    let (moves, _) = probe(kernel, settings, targets, &[], bands, 0.0).ok()?;
    let (mut low, mut high) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
    for m in &moves {
        let run = match &m.kind {
            MoveKind::Probe { cycle, overtravel, clearance, stylus_radius, .. } => {
                cycle.expanded(m.to, *stylus_radius, *overtravel, *clearance, m.feed).unwrap_or_default()
            }
            _ => Vec::new(),
        };
        for p in run.into_iter().map(|r| r.to).chain([m.to]) {
            low = std::array::from_fn(|i| low[i].min(p[i]));
            high = std::array::from_fn(|i| high[i].max(p[i]));
        }
    }
    low[2] -= WALL_MARGIN.max(FIXTURE_GAP);
    for i in 0..2 {
        low[i] -= FIXTURE_GAP_TYPED;
        high[i] += FIXTURE_GAP_TYPED;
    }
    low.iter().chain(&high).all(|v| v.is_finite()).then_some((low, high))
}

/// Clearance, mm (1/8 in), under which a width or a round blank measured on the stock says how
/// much bigger the blank may be: saw-cut stock is rarely at its nominal size, and the stylus comes
/// down this far outside it (Post Paul, 2026-12-23).
pub const STOCK_ROOM: f64 = 3.175;

/// The note on such a cycle; `{}` is the clearance.
pub const STOCK_NOTE: &str =
    "The probe comes down on the stock if it is more than {} oversize on a side; raise the probe clearance for rough-cut stock";

/// The faces of the stock itself that `kind` touches, each only facing the right way:
/// [`onto_stock`] gives them their places.
fn stock_picks(kind: ProbeKind) -> Vec<ProbeTarget> {
    let pick = |name: &str, feature| ProbeTarget { name: format!("stock {name}"), feature };
    let side = |name, axis, outward| pick(name, ProbeFeature::Side { axis, outward, at: 0.0, along: (0.0, 0.0), bottom: 0.0, top: 0.0 });
    let x = || [side("X-", ProbeAxis::X, -1.0), side("X+", ProbeAxis::X, 1.0)];
    let y = || [side("Y-", ProbeAxis::Y, -1.0), side("Y+", ProbeAxis::Y, 1.0)];
    match kind {
        ProbeKind::SurfaceZ => vec![pick("top", ProbeFeature::Top { z: 0.0, outline: Vec::new() })],
        ProbeKind::WebX => x().into(),
        ProbeKind::WebY => y().into(),
        ProbeKind::RectBoss => x().into_iter().chain(y()).collect(),
        ProbeKind::Boss => {
            let center = Vec2::new(0.0, 0.0);
            vec![pick("round side", ProbeFeature::Cylinder { center, diameter: 0.0, internal: false, bottom: 0.0, top: 0.0 })]
        }
        _ => Vec::new(),
    }
}

/// The targets moved onto the setup's stock (`Probe::from_stock`): each picked face's place is
/// taken from the stock face it faces the same way as, and the part obstacles become the stock.
/// A box stock gives its top and four sides, a cylinder stock its top and its round side (a
/// boss). A type the stock answers alone ([`ProbeKind::found_on_stock`]) takes the stock's own
/// faces and no picks: a part rarely has the flat walls its blank has. In the WCS only (no tilted
/// work plane): the stock is given in the WCS.
pub fn onto_stock(
    kind: ProbeKind,
    targets: &[ProbeTarget],
    obstacles: &[Obstacle],
    stock: &Stock,
) -> Result<(Vec<ProbeTarget>, Vec<Obstacle>), ToolpathError> {
    let own;
    let targets = if kind.found_on_stock() {
        own = stock_picks(kind);
        own.as_slice()
    } else if targets.is_empty() {
        return Err(ToolpathError::Probe("pick a wall of the part facing each side of the stock to touch".into()));
    } else {
        targets
    };
    let unsupported = || ToolpathError::Probe("probing from the stock takes a box or cylinder stock and the setup's top, sides or round side".into());
    let mut out = Vec::new();
    let (prism, bottom, top) = match *stock {
        Stock::Box { min, max, .. } => {
            let rect = Loop2::polygon(&[Vec2::new(min[0], min[1]), Vec2::new(max[0], min[1]), Vec2::new(max[0], max[1]), Vec2::new(min[0], max[1])]);
            let region = Region2 { outer: rect, holes: Vec::new() };
            for t in targets {
                let feature = match t.feature {
                    ProbeFeature::Top { .. } => ProbeFeature::Top { z: max[2], outline: vec![region.clone()] },
                    ProbeFeature::Side { axis, outward, .. } => {
                        let (i, j) = if axis == ProbeAxis::X { (0, 1) } else { (1, 0) };
                        let at = if outward > 0.0 { max[i] } else { min[i] };
                        ProbeFeature::Side { axis, outward, at, along: (min[j], max[j]), bottom: min[2], top: max[2] }
                    }
                    ProbeFeature::Cylinder { .. } => return Err(unsupported()),
                };
                out.push(ProbeTarget { name: t.name.clone(), feature });
            }
            (region, min[2], max[2])
        }
        Stock::Cylinder { center, radius, z_min, z_max } => {
            let c = Vec2::new(center[0], center[1]);
            for t in targets {
                let feature = match t.feature {
                    ProbeFeature::Top { .. } => {
                        ProbeFeature::Top { z: z_max, outline: vec![Region2 { outer: Loop2::circle(c, radius), holes: Vec::new() }] }
                    }
                    ProbeFeature::Cylinder { internal: false, .. } => {
                        ProbeFeature::Cylinder { center: c, diameter: 2.0 * radius, internal: false, bottom: z_min, top: z_max }
                    }
                    _ => return Err(unsupported()),
                };
                out.push(ProbeTarget { name: t.name.clone(), feature });
            }
            (Region2 { outer: Loop2::circle(c, radius), holes: Vec::new() }, z_min, z_max)
        }
        _ => return Err(unsupported()),
    };
    let mut obs: Vec<Obstacle> = obstacles.iter().filter(|o| o.kind == ObstacleKind::Fixture).cloned().collect();
    obs.push(Obstacle { kind: ObstacleKind::Part, name: "stock".into(), regions: vec![prism], bottom, top });
    Ok((out, obs))
}

#[cfg(test)]
mod tests {
    use super::*;
    use solidcraft_kernel::backend::Solidcore;
    use solidcraft_math::Loop2Geom;

    /// Every answer from distances is the kernel's: random moves over a plate with a slot, a round
    /// hole and a boss-side notch, those that only just touch among them.
    #[test]
    fn a_move_judged_by_distances_is_judged_as_the_kernel_does() {
        let poly = |pts: &[(f64, f64)]| Loop2::polygon(&pts.iter().map(|&(x, y)| Vec2::new(x, y)).collect::<Vec<_>>());
        let plate = Region2 {
            outer: poly(&[(0.0, 0.0), (60.0, 0.0), (60.0, 40.0), (35.0, 40.0), (35.0, 30.0), (25.0, 30.0), (25.0, 40.0), (0.0, 40.0)]),
            holes: vec![Loop2::circle(Vec2::new(15.0, 15.0), 6.0).reversed(), poly(&[(35.0, 10.0), (35.0, 18.0), (50.0, 18.0), (50.0, 10.0)])],
        };
        let obstacles = [Obstacle { kind: ObstacleKind::Part, name: "part".into(), regions: vec![plate.clone()], bottom: -10.0, top: 0.0 }];
        let around = Surroundings::new(&Solidcore, &obstacles);
        let mut seed = 7_u64;
        let mut next = |n: u64| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            (seed >> 33) % n
        };
        let (mut told, mut hit) = (0, 0);
        for i in 0..400 {
            // On a half-millimetre grid, so a band of 3 mm lands exactly on many sides.
            let mut at = || Vec2::new(next(160) as f64 / 2.0 - 10.0, next(120) as f64 / 2.0 - 10.0);
            let (p, q) = (at(), at());
            let q = if i % 3 == 0 { p } else { q };
            let kernel = around.overlaps(&plate, p, q, 3.0).unwrap();
            assert_eq!(around.meets((0, 0), &plate, p, q, 3.0).unwrap(), kernel, "{p:?} to {q:?}");
            told += usize::from(sides_in_band(&plate, p, q, 3.0).is_some());
            hit += usize::from(kernel);
        }
        assert!(told > 380, "the kernel was still asked for {} of 400", 400 - told);
        assert!((50..350).contains(&hit), "{hit}");
    }

    /// A number that isn't finite is never read as a clear way: the kernel is asked, and its
    /// "undecided" counts as an overlap.
    #[test]
    fn a_move_or_side_that_is_not_finite_is_not_judged_by_distances() {
        let square =
            |far: f64| Region2 { outer: Loop2::polygon(&[Vec2::new(20.0, 0.0), Vec2::new(far, 0.0), Vec2::new(30.0, 10.0)]), holes: Vec::new() };
        let (p, q) = (Vec2::new(0.0, 0.0), Vec2::new(5.0, 0.0));
        assert_eq!(sides_in_band(&square(40.0), p, q, 3.0), Some(false));
        for bad in [f64::NAN, f64::INFINITY] {
            assert_eq!(sides_in_band(&square(40.0), Vec2::new(bad, 0.0), q, 3.0), None);
            assert_eq!(sides_in_band(&square(40.0), p, Vec2::new(0.0, bad), 3.0), None);
            assert_eq!(sides_in_band(&square(40.0), p, q, bad), None);
        }
        assert_eq!(sides_in_band(&square(f64::NAN), p, q, 3.0), None);
    }
}
