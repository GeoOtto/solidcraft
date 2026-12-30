//! A fixture joined by a point of its own to the part, the stock or another fixture (George,
//! 2026-12-30: "I need to be able to joint the fixtures to the stock or to the model or to other
//! fixture components"): what a click joins it to, and where that is now.

use std::path::Path;

use solidcraft_cam_fixture::joint::{looking_out, nearest_turn, settle};
use solidcraft_cam_fixture::place::{frame_of, rigid};
use solidcraft_cam_fixture::{Placement, StockBox, place};
use solidcraft_doc::manufacture::model::zero::{ZeroGeometry, ZeroPick, ZeroRule};
use solidcraft_doc::manufacture::model::{Frame, PartPoint, PieceJoint, Setup, SetupFinding, Stock, Vec3 as Point, Wcs};
use solidcraft_doc::{ModelBody, ModelState};
use solidcraft_kernel::api::record::Vec3;
use solidcraft_kernel::query::Query;
use solidcraft_math::Vec3Geom;

use super::manufacture::{from_wcs, to_wcs};
use super::manufacture_joint_point::{NewJoint, how_far, joint_from_click_past};
use super::manufacture_probe_picks::stock_from_click;
use super::manufacture_stock_joint::{Click, JointTarget, context, in_air, joint_target, point_of};
use super::manufacture_true_shape::{direction_surface, edge_circle, face_surface};
use super::manufacture_zero::{ZeroContext, design_rules, on_typed, rule};
use crate::Session;

/// What a click joins a fixture to.
#[derive(Clone, Debug, PartialEq)]
pub enum Meets {
    /// A place on another fixture of the setup.
    Fixture(Box<NewJoint>),
    /// A place on the part or stock, and where it is in the setup's WCS.
    Part { to: Box<PartPoint>, target: Frame },
}

/// What a click joins fixture `id` of `setup` to: the first thing along it but that fixture itself.
/// `None` where it meets nothing. `stock_box` as for `fixture_solids`.
///
/// # Errors
/// In words, when nothing there can be kept hold of.
pub fn meets(s: &Session, setup: &Setup, stock_box: Option<StockBox>, folder: &Path, click: &Click, id: &str) -> Result<Option<Meets>, String> {
    let on_part = joint_target(s, setup, click);
    let far = how_far(setup, stock_box, folder, click.origin, click.direction, id)?;
    let along = v(click.direction);
    let to_part = |t: &JointTarget| (v(t.near) - v(click.origin)).dot(along) / along.dot(along);
    let first = match (far, &on_part) {
        (Some(far), Ok(Some(t))) => far <= to_part(t),
        (far, _) => far.is_some(),
    };
    if first {
        let met = joint_from_click_past(setup, stock_box, folder, click.origin, click.direction, Some(id))?;
        return Ok(met.map(|new| Meets::Fixture(Box::new(new))));
    }
    let Some(target) = on_part? else { return Ok(None) };
    let (to, target) = with_a_direction(s, setup, target, click)?;
    Ok(Some(Meets::Part { to: Box::new(to), target }))
}

/// Joint of fixture `id`, by its point `own`, to what [`meets`] gave: `target` is the place on a
/// fixture `on` in that one's model, or with `to` one in the WCS. It keeps the way it stands now as
/// near as a quarter turn allows.
///
/// # Errors
/// The fixtures can't be placed, in words.
pub fn joined(
    setup: &Setup,
    stock_box: Option<StockBox>,
    id: &str,
    own: Frame,
    target: Frame,
    to: Option<PartPoint>,
    on: Option<&str>,
) -> Result<PieceJoint, String> {
    let placed = place(&setup.workholding, &setup.stock, stock_box).map_err(|e| e.to_string())?;
    let stands = |id: &str| {
        let f = placed.fixtures.iter().find(|f| f.id == id).ok_or_else(|| format!("fixture {id:?} is not placed"))?;
        rigid(&f.frame, "place").map_err(|e| e.to_string())
    };
    let mut now = stands(id)?;
    if let Some(on) = on {
        now = now.then(&stands(on)?.inverse());
    }
    let mut j = PieceJoint { own, to, target, offset: [0.0; 3], angle: 0.0, flip: false };
    j.angle = nearest_turn(&j, &frame_of(&now)).map_err(|e| e.to_string())?;
    Ok(j)
}

/// Where fixtures of `setup` are joined by a point of their own, in design coordinates, to mark in
/// the view.
#[must_use]
pub(super) fn points(setup: &Setup, placed: &Placement) -> Vec<(String, Point)> {
    let of = |u: &solidcraft_doc::manufacture::model::FixtureUse| {
        let j = u.joint.as_ref()?;
        let f = placed.fixtures.iter().find(|f| f.id == u.use_id())?;
        let at = rigid(&j.own, "joint").ok()?.then(&rigid(&f.frame, "place").ok()?);
        Some((u.use_id().to_string(), from_wcs(&setup.wcs, frame_of(&at).origin)))
    };
    setup.workholding.iter().filter_map(of).collect()
}

/// Reads again where fixtures joined by a point of their own are joined to the part or stock, puts
/// every jointed one there, and gives what can't be read.
pub(super) fn refresh(s: &Session, setup: &mut Setup) -> Vec<SetupFinding> {
    if setup.workholding.iter().all(|u| u.joint.is_none()) {
        return Vec::new();
    }
    let to_part: Vec<(usize, PartPoint, Point)> = setup
        .workholding
        .iter()
        .enumerate()
        .filter_map(|(i, u)| {
            let j = u.joint.as_ref()?;
            let to = j.to.clone()?;
            let near = to.near.unwrap_or_else(|| from_wcs(&setup.wcs, j.target.origin));
            Some((i, to, near))
        })
        .collect();
    let mut lost = Vec::new();
    if !to_part.is_empty() {
        let picks: Vec<ZeroPick> = to_part.iter().flat_map(|(_, to, _)| [to.to.clone(), to.facing.clone()]).collect();
        let read = match s.world_state() {
            Ok(st) => {
                let design = design_rules(s, None, &picks);
                let c = context(s, setup, &design);
                let one = |(_, to, near): &(usize, PartPoint, Point)| {
                    let at = point_of(&st, &c, &to.to, *near)?;
                    let gone = on_typed(&st, &c, &to.to).is_some() && in_air(&st, setup, &to.to, at);
                    let out = direction(&st, &c, to)?;
                    Ok((looking_out(at, out, in_wcs(&st, &c, to, to.along))?, back(&st, &c, to, out), gone))
                };
                to_part.iter().map(one).collect()
            }
            Err(e) => vec![Err(e.to_string()); to_part.len()],
        };
        for ((i, ..), read) in to_part.iter().zip(read) {
            let Some(u) = setup.workholding.get_mut(*i) else { continue };
            let fixture = u.use_id().to_string();
            match read {
                Ok((target, out, gone)) => {
                    if let Some(j) = u.joint.as_mut() {
                        j.target = target;
                        if let Some(to) = j.to.as_mut() {
                            to.out = out;
                        }
                    }
                    if gone {
                        lost.push(SetupFinding::JointLost { fixture, why: "the stock was cut away there in Design".into() });
                    }
                }
                Err(why) => lost.push(SetupFinding::JointLost { fixture, why }),
            }
        }
    }
    settle(&mut setup.workholding);
    lost
}

/// The way `to` looks now, in the WCS: out of its flat face, or along its middle line on the side it
/// looked before.
fn direction(st: &ModelState, c: &ZeroContext, to: &PartPoint) -> Result<Point, String> {
    let turned = |d: Point| to_wcs(c.wcs, plus(c.wcs, d));
    match rule(st, c, &to.facing)? {
        ZeroRule::Plane { normal, .. } => {
            // A typed stock's sides are given by the axis they are square to.
            let low =
                matches!(&to.facing, ZeroPick::Stock { geometry: ZeroGeometry::Face { name } } if name.starts_with('-')) && goes_with_wcs(st, c, to);
            let n = turned(normal);
            Ok(if low { n.map(|v| -v) } else { n })
        }
        ZeroRule::Line { direction, .. } => {
            let d = turned(direction);
            let was = in_wcs(st, c, to, to.out);
            Ok(if v(d).dot(v(was)) < 0.0 { d.map(|v| -v) } else { d })
        }
        ZeroRule::Point(_) => Err("a point has no direction: pick a flat face or a hole".into()),
    }
}

/// `to`'s directions are in the WCS: it is on a stock given by its sizes, which goes with that.
fn goes_with_wcs(st: &ModelState, c: &ZeroContext, to: &PartPoint) -> bool {
    matches!(to.to, ZeroPick::Stock { .. }) && (!matches!(c.stock, Stock::Body { .. }) || on_typed(st, c, &to.to).is_some())
}

/// Direction `d` of `to` as it is kept, in the WCS.
fn in_wcs(st: &ModelState, c: &ZeroContext, to: &PartPoint, d: Point) -> Point {
    if goes_with_wcs(st, c, to) { d } else { to_wcs(c.wcs, plus(c.wcs, d)) }
}

/// Direction `d` of the WCS as `to` keeps it.
fn back(st: &ModelState, c: &ZeroContext, to: &PartPoint, d: Point) -> Point {
    if goes_with_wcs(st, c, to) { d } else { p(v(from_wcs(c.wcs, d)) - v(c.wcs.origin)) }
}

/// The point `d` from the WCS's origin, in the design.
fn plus(w: &Wcs, d: Point) -> Point {
    p(v(w.origin) + v(d))
}

/// `target` with the direction it looks in, read off the face clicked: a flat one looks out, a hole
/// or boss toward the person, from its near end.
fn with_a_direction(s: &Session, setup: &Setup, target: JointTarget, click: &Click) -> Result<(PartPoint, Frame), String> {
    let st = s.world_state().map_err(|e| e.to_string())?;
    let (to, facing) = match target.to {
        ZeroPick::Part { body, geometry } => {
            let b = st.body(&body).ok_or_else(|| format!("no body named {body:?}"))?;
            let (geometry, face) = on_body(b, geometry, click)?;
            (ZeroPick::Part { body: body.clone(), geometry }, ZeroPick::Part { body, geometry: face })
        }
        ZeroPick::Stock { geometry } => {
            let own = match &setup.stock {
                Stock::Body { body, also, .. } if also.is_empty() => st.body(body),
                _ => None,
            };
            let (geometry, face) = match own {
                Some(b) => on_body(b, geometry, click)?,
                None => on_typed_stock(&st, setup, geometry, click)?,
            };
            (ZeroPick::Stock { geometry }, ZeroPick::Stock { geometry: face })
        }
        _ => return Err("pick a place of the part or the stock".into()),
    };
    let picks = [to.clone(), facing.clone()];
    let design = design_rules(s, None, &picks);
    let c = context(s, setup, &design);
    let at = point_of(&st, &c, &to, target.near)?;
    // A middle line looks back at the person.
    let mut point = PartPoint { to, facing, near: Some(target.near), along: [0.0; 3], out: [0.0; 3] };
    let toward = to_wcs(c.wcs, plus(c.wcs, p(-v(click.direction))));
    point.out = back(&st, &c, &point, toward);
    let out = direction(&st, &c, &point)?;
    let frame = looking_out(at, out, [1.0, 0.0, 0.0])?;
    (point.along, point.out) = (back(&st, &c, &point, frame.x_axis), back(&st, &c, &point, out));
    Ok((point, frame))
}

/// The point of body `b` that `geometry`, a click there, joins by, and the face that says which way
/// it looks.
fn on_body(b: &ModelBody, geometry: ZeroGeometry, click: &Click) -> Result<(ZeroGeometry, ZeroGeometry), String> {
    let faces = solidcraft_doc::naming::face_names(b);
    let edges = solidcraft_doc::naming::edge_names(b);
    let q = Query::of(&b.body);
    let toward = -v(click.direction);
    // The flat one of `among` looking most toward the person: of the faces round a corner, the one
    // clicked before any other.
    let flat = |among: Vec<usize>| -> Option<ZeroGeometry> {
        let hit = b.body.fire_ray(v(click.origin), v(click.direction)).ok().flatten().map(|h| h.face);
        let looks = |f: &usize| match direction_surface(&b.body, *f) {
            Ok(Some(solidcraft_kernel::FaceSurface::Plane { normal, .. })) => {
                Some(if Some(*f) == hit { f64::INFINITY } else { normal.vec().dot(toward) })
            }
            _ => None,
        };
        let named = among.into_iter().filter(|f| faces.get(*f).is_some_and(|n| !n.is_empty()));
        let best = named.filter_map(|f| looks(&f).map(|by| (f, by))).max_by(|a, b| a.1.total_cmp(&b.1));
        best.and_then(|(f, _)| faces.get(f).cloned()).map(|name| ZeroGeometry::Face { name })
    };
    let none = || "pick a flat face, a corner, or a hole".to_string();
    match geometry {
        ZeroGeometry::OnFace { name, at } => {
            let i = faces.iter().position(|n| *n == name).ok_or_else(none)?;
            let facing = flat(vec![i]).ok_or_else(none)?;
            Ok((ZeroGeometry::OnFace { name, at }, facing))
        }
        ZeroGeometry::Axis { name } => {
            // The wall's end toward the person: the mouth of a hole, the top of a boss.
            let wall = faces.iter().position(|n| *n == name);
            let rims = (0..edges.len()).filter(|e| wall.is_some_and(|w| q.edge_faces(*e).contains(&w)));
            let ends = rims.filter_map(|e| edge_circle(&b.body, e).map(|c| (e, c.center.dot(toward))));
            let near = ends.max_by(|a, b| a.1.total_cmp(&b.1)).and_then(|(e, _)| edges.get(e)).filter(|n| !n.is_empty());
            let to = near.map_or_else(|| ZeroGeometry::Axis { name: name.clone() }, |n| ZeroGeometry::Point { name: n.clone() });
            Ok((to, ZeroGeometry::Axis { name }))
        }
        ZeroGeometry::Point { name } => {
            let round = edges.iter().position(|n| *n == name).filter(|e| edge_circle(&b.body, *e).is_some());
            if let Some(e) = round {
                let beside = q.edge_faces(e);
                let wall = beside.iter().find(|f| matches!(face_surface(&b.body, **f), Some(solidcraft_kernel::FaceSurface::Cylinder { .. })));
                let wall = wall.and_then(|f| faces.get(*f)).filter(|n| !n.is_empty()).cloned();
                let facing = flat(beside).or_else(|| wall.map(|name| ZeroGeometry::Axis { name })).ok_or_else(none)?;
                return Ok((ZeroGeometry::Point { name }, facing));
            }
            let corner = solidcraft_doc::naming::vertex_names(b).iter().position(|n| *n == name).ok_or_else(none)?;
            let topo = b.body.topology();
            let at = |e: &usize| topo.edge_vertices(*e).is_some_and(|[a, z]| [a, z].iter().any(|v| usize::try_from(*v) == Ok(corner)));
            let round_it = (0..b.body.edge_count()).filter(at).flat_map(|e| q.edge_faces(e)).collect();
            Ok((ZeroGeometry::Point { name }, flat(round_it).ok_or_else(none)?))
        }
        _ => Err(none()),
    }
}

/// [`on_body`] for a stock given by its sizes, by the names its sides have.
fn on_typed_stock(st: &ModelState, setup: &Setup, geometry: ZeroGeometry, click: &Click) -> Result<(ZeroGeometry, ZeroGeometry), String> {
    let none = || "pick a flat side or a corner of the stock".to_string();
    match geometry {
        ZeroGeometry::OnFace { name, at } => Ok((ZeroGeometry::OnFace { name: name.clone(), at }, ZeroGeometry::Face { name })),
        ZeroGeometry::Point { name } if name.len() == 6 => {
            let hit = stock_from_click(st, &setup.stock, &setup.wcs, click.origin, click.direction).ok().flatten();
            let hit = hit.and_then(|h| if let ZeroGeometry::Face { name } = h.geometry { Some(name) } else { None });
            let toward = to_wcs(&setup.wcs, plus(&setup.wcs, p(-v(click.direction))));
            // Its three sides are its name's letters, two and two.
            let looks = |k: usize| {
                let side = name.get(2 * k..2 * k + 2)?;
                let by = if side.starts_with('-') { -toward[k] } else { toward[k] };
                Some((side.to_string(), if hit.as_deref() == Some(side) { f64::INFINITY } else { by }))
            };
            let side = (0..3).filter_map(looks).max_by(|a, b| a.1.total_cmp(&b.1)).ok_or_else(none)?.0;
            Ok((ZeroGeometry::Point { name }, ZeroGeometry::Face { name: side }))
        }
        ZeroGeometry::Point { name } => Ok((ZeroGeometry::Point { name: name.clone() }, ZeroGeometry::Face { name })),
        _ => Err(none()),
    }
}

fn v(q: Point) -> Vec3 {
    Vec3::new(q[0], q[1], q[2])
}

fn p(q: Vec3) -> Point {
    [q.x, q.y, q.z]
}

#[cfg(test)]
#[path = "manufacture_piece_joint_tests.rs"]
mod tests;
