//! A vise joined to a point on the part or stock (George, 2026-12-23: "we should be able to joint
//! it to wherever we want if I need more control over the location, but automatically work how it
//! currently does"): what a click joins it to, and where that point is now, so the vise stays
//! joined when the part or the stock changes.

use std::borrow::Cow;

use solidcraft_doc::ModelState;
use solidcraft_doc::manufacture::model::zero::{ZeroGeometry, ZeroPick, ZeroRule};
use solidcraft_doc::manufacture::model::{Setup, SetupFinding, Stock, Vec3 as Point};
use solidcraft_kernel::api::record::Vec3;
use solidcraft_math::Vec3Geom;

use super::manufacture::{from_wcs, to_wcs};
use super::manufacture_pick::Clicked;
use super::manufacture_probe_picks::{StockClick, stock_from_click};
use super::manufacture_zero::{ZeroContext, design_rules, rule, spot};
use crate::Session;

/// What a click joins a vise to.
#[derive(Clone, Debug, PartialEq)]
pub struct JointTarget {
    pub to: ZeroPick,
    /// Where it is, in the setup's WCS, mm.
    pub at: Point,
    /// A hole's or a round stock's middle was clicked: that says where along the jaws, but not how
    /// high, so the height stays with the grip.
    pub keep_grip: bool,
}

/// `setup` with its joined vises where the points they are joined to are now, for everything that
/// places its fixtures. One that can't be read stays where it last was, said in the findings
/// ([`SetupFinding::JointLost`]). Read-only copy, never stored; a setup with nothing joined is
/// handed back as it is.
#[must_use]
pub fn follow<'a>(s: &Session, setup: &'a Setup) -> Cow<'a, Setup> {
    if setup.workholding.iter().all(|u| u.joined.is_none()) {
        return Cow::Borrowed(setup);
    }
    let mut now = setup.clone();
    let lost = refresh(s, &mut now);
    now.findings.retain(|f| !matches!(f, SetupFinding::JointLost { .. }));
    now.findings.extend(lost);
    Cow::Owned(now)
}

/// Reads again where the points the vises of `setup` are joined to are, and gives what can't be
/// read.
pub(crate) fn refresh(s: &Session, setup: &mut Setup) -> Vec<SetupFinding> {
    let joined: Vec<(usize, ZeroPick, Point)> =
        setup.workholding.iter().enumerate().filter_map(|(i, u)| u.joined.as_ref().map(|j| (i, j.to.clone(), j.at))).collect();
    if joined.is_empty() {
        return Vec::new();
    }
    let picks: Vec<ZeroPick> = joined.iter().map(|(_, to, _)| to.clone()).collect();
    let read = match s.world_state() {
        Ok(st) => {
            let design = design_rules(s, &picks);
            let c = context(s, setup, &design);
            joined.iter().map(|(_, to, was)| point_of(&st, &c, to, *was)).collect()
        }
        Err(e) => vec![Err(e.to_string()); joined.len()],
    };
    let mut lost = Vec::new();
    for ((i, ..), at) in joined.iter().zip(read) {
        let Some(u) = setup.workholding.get_mut(*i) else { continue };
        match at {
            Ok(at) => {
                if let Some(j) = u.joined.as_mut() {
                    j.at = at;
                }
            }
            Err(why) => lost.push(SetupFinding::JointLost { fixture: u.use_id().to_string(), why }),
        }
    }
    lost
}

/// What a joint is read against. No box of a body stock: only a fixture's own places need it, and
/// nothing is joined to those.
fn context<'a>(s: &'a Session, setup: &'a Setup, design: &'a [(ZeroPick, Result<ZeroRule, String>)]) -> ZeroContext<'a> {
    ZeroContext {
        wcs: &setup.wcs,
        stock: &setup.stock,
        stock_box: None,
        part_bodies: &setup.part_bodies,
        fixture_bodies: &setup.fixture_bodies,
        workholding: &setup.workholding,
        setups: &s.doc.manufacture.setups,
        this: &setup.id,
        design,
    }
}

/// Where `to` is now, in the setup's WCS. `was`: where it was last, which says how high on a
/// hole's middle line. A spot on a face goes with the face: to the nearest place still on it.
fn point_of(st: &ModelState, c: &ZeroContext, to: &ZeroPick, was: Point) -> Result<Point, String> {
    let at = match (to, c.stock) {
        (ZeroPick::Stock { geometry: ZeroGeometry::OnFace { name, at } }, Stock::Box { min, max, .. }) => {
            return on_box_side(name, to_wcs(c.wcs, *at), *min, *max).ok_or_else(|| format!("the stock has no {name} side"));
        }
        (ZeroPick::Part { body, geometry: ZeroGeometry::OnFace { name, at } }, _) if c.part_bodies.contains(body) => {
            still_on_face(st, body, name, *at)?
        }
        (ZeroPick::Stock { geometry: ZeroGeometry::OnFace { name, at } }, Stock::Body { body, also }) if also.is_empty() => {
            still_on_face(st, body, name, *at)?
        }
        _ => match rule(st, c, to)? {
            ZeroRule::Point(p) => p,
            ZeroRule::Line { point, direction } => nearest_on_line(point, direction, from_wcs(c.wcs, was)).ok_or("that hole has no usable middle line")?,
            ZeroRule::Plane { .. } => return Err("a whole face is not one point: click a spot, a corner or a hole".into()),
        },
    };
    let at = to_wcs(c.wcs, at);
    if at.iter().all(|v| v.is_finite()) { Ok(at) } else { Err("it has no usable place".into()) }
}

/// The place nearest `at` still on face `name` of design body `body`.
fn still_on_face(st: &ModelState, body: &str, name: &str, at: Point) -> Result<Point, String> {
    let b = st.body(body).ok_or_else(|| format!("no body named {body:?}"))?;
    let face = solidcraft_doc::naming::face_names(b).iter().position(|n| n == name).ok_or_else(|| format!("the face it was on is gone from {body:?}"))?;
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

/// What a click in the view joins a vise of `setup` to: a corner, a round edge's center or a hole's
/// middle on the part (`clicked`, with where the click met it), else a spot on the part's face,
/// else a corner or spot of the stock where the ray `origin`, `direction` meets it. All in design
/// coordinates. `snap`: how near a stock corner a click takes the corner, mm. `None` where the
/// click meets neither.
///
/// # Errors
/// In words, when nothing there can be kept hold of.
pub fn joint_target(s: &Session, setup: &Setup, clicked: Option<(Clicked, Point)>, ray: (Point, Point), snap: f64) -> Result<Option<JointTarget>, String> {
    let st = s.world_state().map_err(|e| e.to_string())?;
    let w = &setup.wcs;
    let y = v(w.z_axis).cross(v(w.x_axis));
    let axes = [w.x_axis, [y.x, y.y, y.z]];
    let (to, near) = match clicked {
        Some((c, at)) => {
            let (body, geometry) = spot(&st, c, at, &axes)?;
            let of_stock = matches!(&setup.stock, Stock::Body { body: b, also } if *b == body && also.is_empty());
            let to = if setup.part_bodies.contains(&body) {
                ZeroPick::Part { body, geometry }
            } else if of_stock {
                ZeroPick::Stock { geometry }
            } else {
                return Err(format!("{body} is not the part or the stock of this setup"));
            };
            (to, at)
        }
        None => {
            let Some(hit) = stock_from_click(&st, &setup.stock, w, ray.0, ray.1)? else { return Ok(None) };
            (ZeroPick::Stock { geometry: on_stock(setup, &hit, snap) }, hit.at)
        }
    };
    let keep_grip = matches!(&to, ZeroPick::Part { geometry: ZeroGeometry::Axis { .. }, .. } | ZeroPick::Stock { geometry: ZeroGeometry::Axis { .. } });
    let was = to_wcs(w, near);
    let at = point_of(&st, &context(s, setup, &[]), &to, was)?;
    Ok(Some(JointTarget { to, at, keep_grip }))
}

/// What a click on the stock takes hold of: a box's corner within `snap` of it, a round stock's
/// middle from its side, else the spot itself.
fn on_stock(setup: &Setup, hit: &StockClick, snap: f64) -> ZeroGeometry {
    let name = match &hit.geometry {
        ZeroGeometry::Face { name } => name.clone(),
        other => return other.clone(),
    };
    if let Stock::Box { min, max, .. } = &setup.stock {
        let at = to_wcs(&setup.wcs, hit.at);
        let high: [bool; 3] = std::array::from_fn(|k| (at[k] - min[k]).abs() > (at[k] - max[k]).abs());
        let corner: Point = std::array::from_fn(|k| if high[k] { max[k] } else { min[k] });
        if (v(at) - v(corner)).len() <= snap {
            let sign = |k: usize| if high[k] { '+' } else { '-' };
            return ZeroGeometry::Point { name: format!("{}x{}y{}z", sign(0), sign(1), sign(2)) };
        }
    }
    ZeroGeometry::OnFace { name, at: hit.at }
}

#[cfg(test)]
#[path = "manufacture_stock_joint_tests.rs"]
mod tests;
