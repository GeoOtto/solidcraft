//! A vise joined to a point on the part or stock (George, 2026-12-23: "we should be able to joint
//! it to wherever we want if I need more control over the location, but automatically work how it
//! currently does"): what a click joins it to, and where that point is now, so the vise stays
//! joined when the part or the stock changes.

use std::borrow::Cow;

pub use solidcraft_cam_fixture::along_line;
use solidcraft_cam_fixture::{StockBox, place};
use solidcraft_doc::manufacture::model::zero::{ZeroGeometry, ZeroPick, ZeroRule};
use solidcraft_doc::manufacture::model::{JawPoint, JointMiss, Setup, SetupFinding, Stock, StockJoint, Vec3 as Point};
use solidcraft_doc::{ModelBody, ModelState};
use solidcraft_kernel::PointClass;
use solidcraft_kernel::api::record::Vec3;
use solidcraft_kernel::query::Query;
use solidcraft_math::Vec3Geom;

use super::manufacture::{from_wcs, to_wcs};
use super::manufacture_pick::Clicked;
use super::manufacture_probe_picks::{nearest, stock_from_click};
use super::manufacture_zero::{ZeroContext, design_rules, on_typed, round_edge_center, rule, spot};
use crate::Session;

/// Why nothing can be joined to what an earlier setup left of the stock.
const NO_FACES_LEFT: &str = "nothing can be joined to the stock an earlier setup left: click a corner, a face or a hole of the part";

/// What a click joins a vise to.
#[derive(Clone, Debug, PartialEq)]
pub struct JointTarget {
    pub to: ZeroPick,
    /// Where it is, in the setup's WCS, mm.
    pub at: Point,
    /// The click, in design coordinates.
    pub near: Point,
    /// A hole's or a round stock's middle was clicked: that says where along the jaws, but not how
    /// high, so the height stays with the grip.
    pub keep_grip: bool,
}

/// The points of the jaws of fixture `use_id` a joint can take, in design coordinates, where the
/// fixture stands now; none while it can't be placed.
#[must_use]
pub fn jaw_points(setup: &Setup, stock_box: Option<StockBox>, use_id: &str) -> Vec<(JawPoint, Point)> {
    let Ok(placed) = place(&setup.workholding, &setup.stock, stock_box) else { return Vec::new() };
    let points = solidcraft_cam_fixture::jaw_points(&setup.workholding, &placed, use_id);
    points.into_iter().map(|(point, at)| (point, from_wcs(&setup.wcs, at))).collect()
}

/// The line a vise slides on along its jaws, in design coordinates: a point of it, and the unit
/// direction its joint's distance along them counts in.
pub type JawLine = (Point, Point);

/// The line fixture `use_id` slides on, where it stands now.
#[must_use]
pub fn jaw_line(setup: &Setup, stock_box: Option<StockBox>, use_id: &str) -> Option<JawLine> {
    let placed = place(&setup.workholding, &setup.stock, stock_box).ok()?;
    let (point, along) = solidcraft_cam_fixture::jaw_line(&setup.workholding, &placed, use_id)?;
    let (from, zero, ahead) = (from_wcs(&setup.wcs, point), v(from_wcs(&setup.wcs, [0.0; 3])), v(from_wcs(&setup.wcs, along)));
    Some((from, p(ahead - zero)))
}

/// What joins a vise placed by itself right where it is, for a drag to start from: the spot of a
/// box stock's top over the middle of the jaws. `None` for other stock. `stock_box`: the box round a
/// stock that is a body, or what an earlier setup left.
#[must_use]
pub fn joint_where_it_stands(setup: &Setup, stock_box: Option<StockBox>, use_id: &str) -> Option<JointTarget> {
    let named = stock_box.and_then(|b| setup.named_stock(b));
    let Stock::Box { min, max, .. } = named.as_ref().unwrap_or(&setup.stock) else { return None };
    let placed = place(&setup.workholding, &setup.stock, stock_box).ok()?;
    let (middle, _) = solidcraft_cam_fixture::jaw_line(&setup.workholding, &placed, use_id)?;
    let at = on_box_side("+z", middle, *min, *max)?;
    let near = from_wcs(&setup.wcs, at);
    let to = ZeroPick::Stock { geometry: ZeroGeometry::OnFace { name: "+z".into(), at: near } };
    Some(JointTarget { to, at, near, keep_grip: true })
}

/// `to`, with the height left to the grip when joining vise `use_id` by `point` there would lift
/// the stock off its jaws or push it into its bed: a corner of the part's top clicked for the jaws'
/// top says where along the part, not that the jaws reach all the way up it.
#[must_use]
pub fn at_a_height_that_holds(setup: &Setup, stock_box: Option<StockBox>, use_id: &str, point: JawPoint, mut to: JointTarget) -> JointTarget {
    let mut workholding = setup.workholding.clone();
    let Some(u) = workholding.iter_mut().find(|u| u.use_id() == use_id) else { return to };
    u.joined = Some(StockJoint { point, to: to.to.clone(), at: to.at, near: Some(to.near), offset: [0.0; 2], keep_grip: to.keep_grip, across: None });
    (u.idle, u.at) = (false, None);
    let found = place(&workholding, &setup.stock, stock_box).map(|p| p.findings).unwrap_or_default();
    let misses = |f: &SetupFinding| matches!(f, SetupFinding::JointMisses { fixture, miss: JointMiss::Above { .. } | JointMiss::UnderFloor { .. } } if fixture == use_id);
    to.keep_grip |= found.iter().any(misses);
    to
}

/// Where the vises of `setup` are joined, in design coordinates, to mark in the view.
#[must_use]
pub fn joined_at(setup: &Setup) -> Vec<(String, Point)> {
    setup.workholding.iter().filter_map(|u| u.joined.as_ref().map(|j| (u.use_id().to_string(), from_wcs(&setup.wcs, j.at)))).collect()
}

/// `setup` with its joined vises where the points they are joined to are now, for everything that
/// places its fixtures. One that can't be read stays where it last was, said in the findings
/// ([`SetupFinding::JointLost`]). The ones that are components of the design are read from it
/// ([`super::manufacture_fixture_piece`]). Read-only copy, never stored; a setup with neither is
/// handed back as it is.
#[must_use]
pub fn follow<'a>(s: &Session, setup: &'a Setup) -> Cow<'a, Setup> {
    if setup.fixture_links.is_empty()
        && setup.workholding.iter().all(|u| u.joined.is_none() && u.joint.is_none() && u.piece.is_none() && u.jaws.is_none())
    {
        return Cow::Borrowed(setup);
    }
    let mut now = setup.clone();
    super::manufacture_fixture_piece::follow(s, &mut now);
    let lost = refresh(s, &mut now);
    now.findings.retain(|f| !matches!(f, SetupFinding::JointLost { .. }));
    now.findings.extend(lost);
    Cow::Owned(now)
}

/// [`follow`] with the box its fixtures are placed round when the stock has none of its own: a
/// body, or what an earlier setup left. `None` for any other stock, or when it can't be measured.
#[must_use]
pub fn follow_boxed<'a>(s: &Session, setup: &'a Setup) -> (Cow<'a, Setup>, Option<StockBox>) {
    let now = follow(s, setup);
    let stock_box = super::manufacture_toolpath::fixture_stock_box(s, &now);
    (now, stock_box)
}

/// Reads again where the points the vises and other fixtures of `setup` are joined to are, puts the
/// others there, and gives what can't be read.
pub(crate) fn refresh(s: &Session, setup: &mut Setup) -> Vec<SetupFinding> {
    let mut lost = refresh_jaws(s, setup);
    lost.extend(super::manufacture_piece_joint::refresh(s, setup));
    lost
}

/// [`refresh`] for the vises joined by their jaws.
fn refresh_jaws(s: &Session, setup: &mut Setup) -> Vec<SetupFinding> {
    let joined: Vec<(usize, ZeroPick, Point)> = setup
        .workholding
        .iter()
        .enumerate()
        .filter_map(|(i, u)| u.joined.as_ref().map(|j| (i, j.to.clone(), j.near.unwrap_or_else(|| from_wcs(&setup.wcs, j.at)))))
        .collect();
    if joined.is_empty() {
        return Vec::new();
    }
    let picks: Vec<ZeroPick> = joined.iter().map(|(_, to, _)| to.clone()).collect();
    // Which of them are on a side the stock was typed with, where a person cut the metal away since.
    let mut cut_away = vec![false; joined.len()];
    let read = match s.world_state() {
        Ok(st) => {
            let design = design_rules(s, None, &picks);
            let c = context(s, setup, &design);
            let read: Vec<_> = joined.iter().map(|(_, to, near)| point_of(&st, &c, to, *near)).collect();
            for (((_, to, _), at), gone) in joined.iter().zip(&read).zip(&mut cut_away) {
                *gone = on_typed(&st, &c, to).is_some() && at.as_ref().is_ok_and(|at| in_air(&st, setup, to, *at));
            }
            read
        }
        Err(e) => vec![Err(e.to_string()); joined.len()],
    };
    let mut lost = Vec::new();
    for (((i, ..), at), gone) in joined.iter().zip(read).zip(cut_away) {
        let Some(u) = setup.workholding.get_mut(*i) else { continue };
        match at {
            Ok(at) => {
                if let Some(j) = u.joined.as_mut() {
                    j.at = at;
                }
                if gone {
                    lost.push(SetupFinding::JointLost { fixture: u.use_id().to_string(), why: "the stock was cut away there in Design".into() });
                }
            }
            Err(why) => lost.push(SetupFinding::JointLost { fixture: u.use_id().to_string(), why }),
        }
    }
    lost
}

/// Whether no metal of `setup`'s stock is at `at`, a spot of its WCS picked on a flat side or a corner.
/// The middle of a round one is no spot on it.
pub(super) fn in_air(st: &ModelState, setup: &Setup, to: &ZeroPick, at: Point) -> bool {
    if !matches!(to, ZeroPick::Stock { geometry: ZeroGeometry::OnFace { .. } | ZeroGeometry::Point { .. } }) {
        return false;
    }
    let at = v(from_wcs(&setup.wcs, at));
    let away = |n: &String| st.body(n).is_none_or(|b| matches!(b.body.classify_point(at), Ok(PointClass::Outside)));
    setup.stock.bodies().iter().all(away)
}

/// `setup` with what is wrong with its joints said in its findings, when only its stock's measured
/// box shows it: a body or an earlier setup's result has none for whoever places the setup without
/// the session.
pub(crate) fn with_misses(s: &Session, mut setup: Setup) -> Setup {
    let measured = matches!(setup.stock, Stock::Body { .. } | Stock::FromSetup { .. });
    if !measured || setup.workholding.iter().all(|u| u.joined.is_none() && u.joint.is_none()) {
        return setup;
    }
    let Ok(stock_box) = super::manufacture::held_box("cam.setup.placement", s, &setup) else { return setup };
    let placed = place(&setup.workholding, &setup.stock, Some(stock_box)).map(|p| p.findings).unwrap_or_default();
    let of_joints = placed
        .into_iter()
        .filter(|f| matches!(f, SetupFinding::JointMisses { .. } | SetupFinding::JointOffStation { .. } | SetupFinding::JointTiltsTable { .. }));
    setup.findings.extend(of_joints);
    setup
}

/// What a joint is read against. No box of a body stock: only a fixture's own places need it, and
/// nothing is joined to those.
pub(super) fn context<'a>(s: &'a Session, setup: &'a Setup, design: &'a [(ZeroPick, Result<ZeroRule, String>)]) -> ZeroContext<'a> {
    ZeroContext {
        wcs: &setup.wcs,
        stock: &setup.stock,
        typed: setup.stock_typed.as_ref(),
        stock_box: None,
        part_bodies: &setup.part_bodies,
        fixture_bodies: &setup.fixture_bodies,
        workholding: &setup.workholding,
        setups: &s.doc.manufacture.setups,
        this: &setup.id,
        design,
        placed: std::cell::OnceCell::new(),
    }
}

/// Where `to` is now, in the setup's WCS. `near`: the click, in the design, which says how high on
/// a hole's middle line. A spot on a face goes with the face: to the nearest place still on it.
pub(super) fn point_of(st: &ModelState, c: &ZeroContext, to: &ZeroPick, near: Point) -> Result<Point, String> {
    let named = on_typed(st, c, to);
    let at = match (to, named.as_ref().unwrap_or(c.stock)) {
        (ZeroPick::Stock { geometry: ZeroGeometry::OnFace { name, at } }, Stock::Box { min, max, .. }) => {
            return on_box_side(name, to_wcs(c.wcs, *at), *min, *max).ok_or_else(|| format!("the stock has no {name} side"));
        }
        (ZeroPick::Part { body, geometry: ZeroGeometry::OnFace { name, at } }, _) if c.part_bodies.contains(body) => {
            still_on_face(st, body, name, *at)?
        }
        (ZeroPick::Stock { geometry: ZeroGeometry::OnFace { name, at } }, Stock::Body { body, also, .. }) if also.is_empty() => {
            still_on_face(st, body, name, *at)?
        }
        _ => match rule(st, c, to)? {
            ZeroRule::Point(p) => p,
            ZeroRule::Line { point, direction } => nearest_on_line(point, direction, near).ok_or("that hole has no usable middle line")?,
            ZeroRule::Plane { .. } => return Err("a whole face is not one point: click a spot, a corner or a hole".into()),
        },
    };
    let at = to_wcs(c.wcs, at);
    if at.iter().all(|v| v.is_finite()) { Ok(at) } else { Err("it has no usable place".into()) }
}

/// The place nearest `at` still on face `name` of design body `body`.
fn still_on_face(st: &ModelState, body: &str, name: &str, at: Point) -> Result<Point, String> {
    let b = st.body(body).ok_or_else(|| format!("no body named {body:?}"))?;
    let face =
        solidcraft_doc::naming::face_names(b).iter().position(|n| n == name).ok_or_else(|| format!("the face it was on is gone from {body:?}"))?;
    let p = Vec3::new(at[0], at[1], at[2]);
    match solidcraft_kernel::point_closest(p, &b.body, solidcraft_kernel::Members::Faces(&[face])) {
        Ok(Some(d)) if d.exact => Ok([d.to.x, d.to.y, d.to.z]),
        _ => Err(format!("the face it was on, on {body:?}, can't be measured")),
    }
}

/// `at` (in the WCS) moved onto side `name` ("+x") of the box, and kept within it.
fn on_box_side(name: &str, at: Point, min: Point, max: Point) -> Option<Point> {
    let mut out: Point = std::array::from_fn(|k| at[k].max(min[k]).min(max[k]));
    let (high, axis) = match name.as_bytes() {
        [sign @ (b'+' | b'-'), axis @ b'x'..=b'z'] => (*sign == b'+', usize::from(axis - b'x')),
        _ => return None,
    };
    out[axis] = if high { max[axis] } else { min[axis] };
    Some(out)
}

/// The point of the line through `point` along `direction` nearest `to`.
fn nearest_on_line(point: Point, direction: Point, to: Point) -> Option<Point> {
    let (p, d, t) = (v(point), v(direction), v(to));
    let long = d.dot(d);
    let at = p + d * ((t - p).dot(d) / long);
    (long > 0.0 && at.is_finite()).then_some([at.x, at.y, at.z])
}

fn v(p: Point) -> Vec3 {
    Vec3::new(p[0], p[1], p[2])
}

/// A click in the view.
pub struct Click<'a> {
    /// Its ray, in design coordinates.
    pub origin: Point,
    pub direction: Point,
    /// Whether a point in design coordinates is drawn under it, near enough to be meant.
    pub near: &'a dyn Fn(Point) -> bool,
}

/// What a click joins a vise of `setup` to. On the part: a corner or a round edge's center under
/// the click, a hole's middle from its wall, else the spot on the face. Past the part, or on a
/// corner of the stock in front of a bare face of it: the stock's corner, its middle from a round
/// side, else the spot. `None` where the click meets neither.
///
/// # Errors
/// In words, when nothing there can be kept hold of.
pub fn joint_target(s: &Session, setup: &Setup, click: &Click) -> Result<Option<JointTarget>, String> {
    let st = s.world_state().map_err(|e| e.to_string())?;
    let (o, d) = (v(click.origin), v(click.direction));
    let long = d.len();
    if !(o.is_finite() && long.is_finite() && long > 0.0) {
        return Err("the click has no usable direction".into());
    }
    let ray = (o, d * (1.0 / long));
    // The part's first face under the click, as the part is drawn inside the stock; else the stock's
    // own body, when that is a body of the design.
    let own = match &setup.stock {
        Stock::Body { body, also, .. } if also.is_empty() => Some(body),
        _ => None,
    };
    let first = |b: &ModelBody| nearest(&b.body, ray.0, ray.1);
    let solid = |n: &String| st.body(n).filter(|b| !b.body.is_mesh());
    let on_part = setup.part_bodies.iter().filter_map(solid).filter_map(|b| first(b).map(|(far, face, at)| (far, b, face, at)));
    let hit = on_part.min_by(|a, b| a.0.total_cmp(&b.0));
    let hit = hit.or_else(|| own.and_then(solid).and_then(|b| first(b).map(|(far, face, at)| (far, b, face, at))));
    let of = |body: &str, geometry: ZeroGeometry| {
        if setup.part_bodies.iter().any(|p| p == body) { ZeroPick::Part { body: body.to_string(), geometry } } else { ZeroPick::Stock { geometry } }
    };
    let (to, near) = match &hit {
        Some((far, b, _, at)) if let Some(name) = snapped(b, (*far, *at), ray, click.near) => (of(&b.name, ZeroGeometry::Point { name }), *at),
        _ => {
            let corner = stock_corner(setup, hit.as_ref().map(|h| h.0), ray, click.near);
            match (corner, &hit) {
                (Some((name, at)), _) => (ZeroPick::Stock { geometry: ZeroGeometry::Point { name } }, v(at)),
                (None, Some((_, b, face, at))) => {
                    let y = v(setup.wcs.z_axis).cross(v(setup.wcs.x_axis));
                    let axes = [setup.wcs.x_axis, p(y)];
                    let (body, geometry) = spot(&st, Clicked::Face { body: &b.name, index: *face }, p(*at), &axes)?;
                    (of(&body, geometry), *at)
                }
                (None, None) => {
                    // Only its box is known, and what is drawn stands inside that.
                    if matches!(setup.stock, Stock::FromSetup { .. }) {
                        let parts = setup.part_bodies.iter().filter_map(solid);
                        return beside(&st, s, setup, parts, ray, click.near)?.map(Some).ok_or_else(|| NO_FACES_LEFT.into());
                    }
                    let Some(hit) = stock_from_click(&st, &setup.stock, &setup.wcs, click.origin, click.direction)? else { return Ok(None) };
                    let geometry = match hit.geometry {
                        ZeroGeometry::Face { name } => ZeroGeometry::OnFace { name, at: hit.at },
                        round => round,
                    };
                    (ZeroPick::Stock { geometry }, v(hit.at))
                }
            }
        }
    };
    let keep_grip =
        matches!(&to, ZeroPick::Part { geometry: ZeroGeometry::Axis { .. }, .. } | ZeroPick::Stock { geometry: ZeroGeometry::Axis { .. } });
    let at = point_of(&st, &context(s, setup, &[]), &to, p(near))?;
    Ok(Some(JointTarget { to, at, near: p(near), keep_grip }))
}

/// What a click just past `parts` means, as from the side, where the face it is on is edge-on: the
/// first edge of theirs under it, by its corner, its center when it is round, else the spot on a
/// face beside it.
fn beside<'a>(
    st: &ModelState,
    s: &Session,
    setup: &Setup,
    parts: impl Iterator<Item = &'a ModelBody>,
    ray: (Vec3, Vec3),
    near: &dyn Fn(Point) -> bool,
) -> Result<Option<JointTarget>, String> {
    let (o, d) = ray;
    let parts: Vec<(&ModelBody, Query<'_>)> = parts.map(|b| (b, Query::of(&b.body))).collect();
    let edges = parts.iter().flat_map(|(b, q)| (0..b.body.edge_count()).map(move |i| (*b, q, i)));
    let under = edges.filter_map(|(b, query, i)| {
        let points = query.edge_points(i, EDGE_SAG)?;
        let on = points.windows(2).filter_map(|w| {
            let far = (w[0].1 - o).len().max((w[1].1 - o).len());
            let (at, q) = solidcraft_geom::mesh_distance::closest_on_segments(o, o + d * far, w[0].1, w[1].1);
            near(p(q)).then_some(((q - at).len(), q))
        });
        let (_, q) = on.min_by(|a, b| a.0.total_cmp(&b.0))?;
        let exact = solidcraft_kernel::point_closest(q, &b.body, solidcraft_kernel::Members::Edges(&[i])).ok().flatten().filter(|d| d.exact)?;
        Some(((exact.to - o).dot(d), b, query.edge_faces(i), exact.to))
    });
    let Some((far, b, faces, at)) = under.min_by(|a, b| a.0.total_cmp(&b.0)) else { return Ok(None) };
    let of = |geometry| ZeroPick::Part { body: b.name.clone(), geometry };
    let to = if let Some(name) = snapped(b, (far, at), ray, near) {
        of(ZeroGeometry::Point { name })
    } else {
        let names = solidcraft_doc::naming::face_names(b);
        let Some(name) = faces.into_iter().find_map(|f| names.get(f).filter(|n| !n.is_empty())) else { return Ok(None) };
        of(ZeroGeometry::OnFace { name: name.clone(), at: p(at) })
    };
    let at_wcs = point_of(st, &context(s, setup, &[]), &to, p(at))?;
    Ok(Some(JointTarget { to, at: at_wcs, near: p(at), keep_grip: false }))
}

/// How far the chords an edge is looked for along may stand off it, mm.
const EDGE_SAG: f64 = 0.05;

/// The name of the corner of `b` under the click, else of its round edge there (for its center);
/// neither from behind the face met `far` along the ray, at `at`.
fn snapped(b: &ModelBody, (far, at): (f64, Vec3), (o, d): (Vec3, Vec3), near: &dyn Fn(Point) -> bool) -> Option<String> {
    let names = solidcraft_doc::naming::vertex_names(b);
    let depth = |q: Vec3| (q - o).dot(d);
    // Where a full circle closes on itself is no corner: its name is the round edge's own.
    let corners = names.into_iter().enumerate().filter_map(|(i, n)| b.body.vertex_point(i).map(|q| (q, n)));
    let corners = corners.filter(|(q, n)| !n.is_empty() && depth(*q) <= far + BEHIND && near(p(*q)) && round_edge_center(b, n).is_none());
    if let Some((_, name)) = corners.min_by(|a, b| (a.0 - at).len().total_cmp(&(b.0 - at).len())) {
        return Some(name);
    }
    let on_edge = |i: usize| {
        solidcraft_kernel::edge_circle(&b.body, i)?;
        let edge = solidcraft_kernel::point_closest(at, &b.body, solidcraft_kernel::Members::Edges(&[i])).ok().flatten().filter(|d| d.exact)?;
        near(p(edge.to)).then_some(edge.distance)
    };
    let edges = solidcraft_doc::naming::edge_names(b).into_iter().enumerate().filter(|(_, n)| !n.is_empty());
    edges.filter_map(|(i, n)| on_edge(i).map(|far| (far, n))).min_by(|a, b| a.0.total_cmp(&b.0)).map(|(_, n)| n)
}

/// How far behind the face clicked a corner may be and still count as on it, mm.
const BEHIND: f64 = 0.01;

/// The corner of a box stock under the click and its name: the first along the ray, and never one
/// behind the part's face, met `far` along it.
fn stock_corner(setup: &Setup, far: Option<f64>, (o, d): (Vec3, Vec3), near: &dyn Fn(Point) -> bool) -> Option<(String, Point)> {
    let Stock::Box { min, max, .. } = &setup.stock else { return None };
    let along = |q: Point| (v(q) - o).dot(d);
    let corners = (0..8).map(|i: usize| {
        let high = [i & 1 != 0, i & 2 != 0, i & 4 != 0];
        let sign = high.map(|h| if h { '+' } else { '-' });
        let at = from_wcs(&setup.wcs, std::array::from_fn(|k| if high[k] { max[k] } else { min[k] }));
        (format!("{}x{}y{}z", sign[0], sign[1], sign[2]), at)
    });
    let seen = corners.filter(|(_, q)| near(*q) && far.is_none_or(|f| along(*q) <= f + BEHIND));
    seen.min_by(|a, b| along(a.1).total_cmp(&along(b.1)))
}

fn p(q: Vec3) -> Point {
    [q.x, q.y, q.z]
}

#[cfg(test)]
#[path = "manufacture_stock_joint_tests.rs"]
mod tests;
