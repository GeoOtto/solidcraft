//! A setup's zero from picks (George, 2026-12-07: "sometimes a part of the fixture is the zero";
//! "select the origin as 3 planes or 2 axis or whatever combo"). Each pick is read here as exact
//! geometry in design coordinates, never from a display mesh, and `cam_model::zero::solve` says
//! where zero is. Plan: `cam-plan/Plan - Zero from picks on part, stock and fixture
//! (2026-12-07).md`, with Verify Vera's rulings.

use cad_geom::det::DetMath;
use solidcraft_cam_fixture::place::Placement;
use solidcraft_cam_fixture::zero_places::{self, VisePlace};
use solidcraft_doc::manufacture::model::zero::{self, BoxOf, BoxSide, SetupAxis, ZeroGeometry, ZeroPick, ZeroRule, ZeroSolve};
use solidcraft_doc::manufacture::model::{
    DatumKind, Finding, FindingKind, FixtureDatum, FixtureDef, FixtureUse, PartRole, Setup, Stock, TypedStock, Wcs,
};
use solidcraft_doc::{ModelBody, ModelState};
use solidcraft_kernel::FaceSurface;
use solidcraft_kernel::api::eval::CurveEval as _;
use solidcraft_kernel::api::record::brep::Curve;
use solidcraft_math::{Vec3, Vec3Geom};

/// Said for a kind of geometry a newer version wrote.
const NEWER_GEOMETRY: &str = "this pick was made by a newer version and can not be read here";

use super::manufacture::{body_box_in_wcs, from_wcs, held_box, to_wcs};
use super::manufacture_probe_picks::{ROUND_SIDE, TUBE_HOLE};
use super::manufacture_true_shape as true_shape;
use crate::Session;

/// What a setup's picks are resolved against: the setup as it stands (or as the form would make
/// it), before zero moves.
pub struct ZeroContext<'a> {
    pub wcs: &'a Wcs,
    pub stock: &'a Stock,
    /// The stock as typed, when `stock` is what a person made of it in Design.
    pub typed: Option<&'a TypedStock>,
    /// The stock's box in the WCS when the stock is a body (the caller measures it); placing the
    /// fixtures needs it.
    pub stock_box: Option<([f64; 3], [f64; 3])>,
    pub part_bodies: &'a [String],
    pub fixture_bodies: &'a [String],
    pub workholding: &'a [FixtureUse],
    /// The program's setups as they stand, and this setup's id (not among them yet while it is
    /// being made): a pick of an earlier setup's zero reads them.
    pub setups: &'a [Setup],
    pub this: &'a str,
    /// The picks on the design's own reference geometry (construction points, axes and planes,
    /// sketch points and circle centers) as [`design_rules`] read them from the session: the
    /// solver works on the model state, which does not hold that geometry in a form it can read.
    pub design: &'a [(ZeroPick, Result<ZeroRule, String>)],
    /// Where the fixtures stand, worked out once for all the picks that read it.
    pub placed: std::cell::OnceCell<Result<Placement, String>>,
}

impl ZeroContext<'_> {
    fn placed(&self) -> Result<&Placement, String> {
        let place = || solidcraft_cam_fixture::place(self.workholding, self.stock, self.stock_box).map_err(|e| e.to_string());
        self.placed.get_or_init(place).as_ref().map_err(Clone::clone)
    }
}

/// Where a zero pick's library fixture is read from.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Models {
    /// Its file, unless that is unchanged since it was read.
    Files,
    /// Memory only, for the window's thread.
    InMemory,
}

/// The picks of `picks` (inside axes picks too) that are on the design's own reference geometry,
/// each read from the open design as it stands: a construction point is a corner, an axis a line,
/// a plane a face; a sketch point, or a sketch circle's or arc's center, is a point. A feature,
/// sketch or id that is gone is said in words. With the `setup` whose fixtures they may be on, the
/// faces and holes of library fixtures too, where the fixtures stand now.
pub(crate) fn design_rules(s: &Session, setup: Option<(&Setup, Models)>, picks: &[ZeroPick]) -> Vec<(ZeroPick, Result<ZeroRule, String>)> {
    let mut out: Vec<(ZeroPick, Result<ZeroRule, String>)> = Vec::new();
    let mut on_fixtures: Vec<ZeroPick> = Vec::new();
    let mut walk: Vec<&ZeroPick> = picks.iter().collect();
    while let Some(p) = walk.pop() {
        let read = match p {
            ZeroPick::Axes { pick, .. } | ZeroPick::Away { pick, .. } => {
                walk.push(pick);
                continue;
            }
            ZeroPick::Construction { feature, name } => on_construction(s, *feature, name),
            ZeroPick::Sketch { sketch, id } => on_sketch(s, *sketch, id),
            ZeroPick::Fixture { .. } if !on_fixtures.contains(p) => {
                on_fixtures.push(p.clone());
                continue;
            }
            _ => continue,
        };
        if !out.iter().any(|(q, _)| q == p) {
            out.push((p.clone(), read));
        }
    }
    if let Some(setup) = setup.filter(|_| !on_fixtures.is_empty()) {
        out.extend(on_library_fixtures(s, setup, on_fixtures));
    }
    out
}

/// Each of `picks`, all on library fixtures of `setup`, from the fixture's exact model as it stands
/// in the setup now (George, 2026-12-29: zero on any part of a fixture).
fn on_library_fixtures(s: &Session, (setup, models): (&Setup, Models), picks: Vec<ZeroPick>) -> Vec<(ZeroPick, Result<ZeroRule, String>)> {
    let picked = |u: &FixtureUse, def: &FixtureDef| {
        let named = |name: &String| def.parts.iter().any(|p| p.bodies.contains(name));
        picks.iter().any(|p| matches!(p, ZeroPick::Fixture { fixture, body, .. } if fixture == u.use_id() && named(body)))
    };
    let setup = &*super::manufacture_fixture_piece::by_library_names(setup, &picked);
    let bodies = match super::manufacture_probe_picks::begin_probe_look(s, setup, true) {
        Ok(look) => look.bodies_of(&picks, models == Models::InMemory),
        Err(why) => picks.iter().map(|_| Err(why.clone())).collect(),
    };
    let read = |pick: &ZeroPick, body: Result<ModelBody, String>| match pick {
        ZeroPick::Fixture { geometry, .. } => on_body(&body?, geometry),
        _ => Err("this pick is not on a fixture".into()),
    };
    picks
        .into_iter()
        .zip(bodies)
        .map(|(pick, body)| {
            let rule = read(&pick, body);
            (pick, rule)
        })
        .collect()
}

/// A construction point, axis or plane by its feature id, as it is now.
fn on_construction(s: &Session, feature: u64, name: &str) -> Result<ZeroRule, String> {
    let finite = |v: Vec3| v.is_finite();
    if let Some((.., p)) = crate::view::construction_points(s).into_iter().find(|(f, ..)| *f == feature) {
        return if finite(p) { Ok(ZeroRule::Point(arr(p))) } else { Err(format!("construction point {name:?} has no usable place")) };
    }
    if let Some((.., origin, dir)) = crate::view::construction_axes(s).into_iter().find(|(f, ..)| *f == feature) {
        return if finite(origin) && finite(dir) && dir.len() > 0.0 {
            Ok(ZeroRule::Line { point: arr(origin), direction: arr(dir) })
        } else {
            Err(format!("construction axis {name:?} has no usable line"))
        };
    }
    if let Some((.., plane)) = crate::view::construction_planes(s).into_iter().find(|(f, ..)| *f == feature) {
        let normal = plane.x.cross(plane.y);
        return if finite(plane.origin) && finite(normal) && normal.len() > 0.0 {
            Ok(ZeroRule::Plane { point: arr(plane.origin), normal: arr(normal) })
        } else {
            Err(format!("construction plane {name:?} has no usable plane"))
        };
    }
    Err(format!("construction {name:?} is no longer in the design (or is suppressed)"))
}

/// A sketch point, or the center of a sketch circle or arc, as it is now.
fn on_sketch(s: &Session, sketch: u64, id: &str) -> Result<ZeroRule, String> {
    let at = super::selection::sketch_point(s, Some(sketch), id).or_else(|| super::selection::sketch_center(s, sketch, id));
    match at {
        Some(p) if p.is_finite() => Ok(ZeroRule::Point(arr(p))),
        _ => Err("the sketch point or circle it was on is no longer in the design".into()),
    }
}

fn arr(v: Vec3) -> [f64; 3] {
    [v.x, v.y, v.z]
}

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

/// A direction given in the WCS axes, in design coordinates.
fn wcs_vector(w: &Wcs, v: [f64; 3]) -> [f64; 3] {
    let y = cross(w.z_axis, w.x_axis);
    std::array::from_fn(|i| v[0] * w.x_axis[i] + v[1] * y[i] + v[2] * w.z_axis[i])
}

fn plane_of(b: &ModelBody, name: &str) -> Result<([f64; 3], [f64; 3]), String> {
    let i = solidcraft_doc::naming::face_names(b).iter().position(|n| n == name).ok_or_else(|| format!("no face {name:?} on body {:?}", b.name))?;
    match true_shape::direction_surface(&b.body, i)? {
        Some(FaceSurface::Plane { normal, point }) => Ok((arr(point), arr(normal.vec()))),
        _ => Err("pick a flat face: a curved face does not pin zero".into()),
    }
}

/// The exact geometry of `geometry` on design body `b`.
fn on_body(b: &ModelBody, geometry: &ZeroGeometry) -> Result<ZeroRule, String> {
    let edge = |name: &str| solidcraft_doc::naming::edge_names(b).iter().position(|n| n == name);
    match geometry {
        ZeroGeometry::Face { name } => plane_of(b, name).map(|(point, normal)| ZeroRule::Plane { point, normal }),
        ZeroGeometry::MidFaces { a, b: other } => {
            let (pa, na) = plane_of(b, a)?;
            let (pb, nb) = plane_of(b, other)?;
            let c = cross(na, nb);
            if dot(c, c).sqrt() > zero::ZERO_SAME_DIRECTION.sin() {
                return Err("the two faces are not parallel: the middle is taken between two parallel faces".into());
            }
            Ok(ZeroRule::Plane { point: std::array::from_fn(|i| (pa[i] + pb[i]) / 2.0), normal: na })
        }
        ZeroGeometry::Edge { name } => {
            let i = edge(name).ok_or_else(|| format!("no edge {name:?} on body {:?}", b.name))?;
            // The edge's own exact curve, never points sampled along it.
            let exact = true_shape::direction_edge(&b.body, i)?;
            if !matches!(exact.curve, Curve::Line { .. }) {
                return Err("pick a straight edge, or pick a round edge as an axis or its centre".into());
            }
            let c = solidcraft_kernel::record_curve(exact.parameters()).map_err(|_| "the edge could not be read".to_string())?;
            let [t0, t1] = exact.interval;
            let (Some(p), Some(q)) = (c.point(t0), c.point(t1)) else { return Err("the edge could not be read".into()) };
            Ok(ZeroRule::Line { point: arr(p), direction: arr(q - p) })
        }
        ZeroGeometry::Axis { name } => {
            if let Some(i) = solidcraft_doc::naming::face_names(b).iter().position(|n| n == name) {
                return match true_shape::face_surface(&b.body, i) {
                    Some(FaceSurface::Cylinder { origin, axis, .. }) => Ok(ZeroRule::Line { point: arr(origin), direction: arr(axis.vec()) }),
                    Some(FaceSurface::Cone { apex, axis, .. }) => Ok(ZeroRule::Line { point: arr(apex), direction: arr(axis.vec()) }),
                    _ => Err("that face has no axis: pick the wall of a bore, boss or dowel".into()),
                };
            }
            let i = edge(name).ok_or_else(|| format!("no face or edge {name:?} on body {:?}", b.name))?;
            let circle =
                true_shape::edge_circle(&b.body, i).ok_or_else(|| "that edge is not round: an axis is taken from a round edge".to_string())?;
            Ok(ZeroRule::Line { point: arr(circle.center), direction: arr(circle.axis.vec()) })
        }
        ZeroGeometry::Point { name } => {
            // The round edge first: where a full circle closes on itself is a vertex between the
            // same two faces, so it carries the edge's own name and would win over the center.
            if let Some(center) = round_edge_center(b, name) {
                return Ok(ZeroRule::Point(center));
            }
            if let Some(i) = solidcraft_doc::naming::vertex_names(b).iter().position(|n| n == name) {
                return b.body.vertex_point(i).map(|p| ZeroRule::Point(arr(p))).ok_or_else(|| format!("corner {name:?} has no point"));
            }
            if edge(name).is_some() {
                return Err("pick a corner or a round edge: a straight edge has no one point".into());
            }
            Err(format!("no corner or round edge {name:?} on body {:?}", b.name))
        }
        ZeroGeometry::OnFace { name, at } => {
            let i = solidcraft_doc::naming::face_names(b)
                .iter()
                .position(|n| n == name)
                .ok_or_else(|| format!("no face {name:?} on body {:?}", b.name))?;
            spot_on_face(b, i, *at).map(ZeroRule::Point)
        }
        ZeroGeometry::Unknown => Err(NEWER_GEOMETRY.into()),
    }
}

/// The center of the round edge named `name` on `b`; `None` when that name is no round edge's.
pub(super) fn round_edge_center(b: &ModelBody, name: &str) -> Option<[f64; 3]> {
    let i = solidcraft_doc::naming::edge_names(b).iter().position(|n| n == name)?;
    true_shape::edge_circle(&b.body, i).map(|c| arr(c.center))
}

/// A spot clicked on face `face` of `b`, while it still lies on that face: measured to the
/// face's exact surface and edges, within [`zero::ZERO_AGREE_TOL`]. A face that grew or shrank but
/// still holds the spot keeps it where it was.
fn spot_on_face(b: &ModelBody, face: usize, at: [f64; 3]) -> Result<[f64; 3], String> {
    if !at.iter().all(|v| v.is_finite()) {
        return Err("the spot on the face has no usable point".into());
    }
    let p = Vec3::new(at[0], at[1], at[2]);
    match solidcraft_kernel::point_closest(p, &b.body, solidcraft_kernel::Members::Faces(&[face])) {
        Ok(Some(d)) if d.exact && d.distance <= zero::ZERO_AGREE_TOL => Ok(at),
        Ok(Some(d)) if d.exact => Err(format!("the spot is no longer on that face: it is {:.4} mm off it", d.distance)),
        _ => Err("the face could not be measured exactly: pick a corner, a round edge or the face".into()),
    }
}

/// A box stock's own names: a face is one side (`+x`, `-z`), an edge two (`-x+y`), a corner
/// three (`-x-y+z`). Each letter once, in any order.
fn box_sides(name: &str) -> Option<[Option<bool>; 3]> {
    let mut sides = [None; 3];
    let bytes = name.as_bytes();
    if bytes.is_empty() || bytes.len() > 6 || !bytes.len().is_multiple_of(2) {
        return None;
    }
    for pair in bytes.chunks(2) {
        let high = match pair[0] {
            b'+' => true,
            b'-' => false,
            _ => return None,
        };
        let axis = match pair[1] {
            b'x' => 0,
            b'y' => 1,
            b'z' => 2,
            _ => return None,
        };
        if sides[axis].replace(high).is_some() {
            return None;
        }
    }
    Some(sides)
}

/// The exact geometry of `geometry` on a box stock, in design coordinates.
fn on_box(w: &Wcs, min: [f64; 3], max: [f64; 3], geometry: &ZeroGeometry) -> Result<ZeroRule, String> {
    let bad = |name: &str| {
        format!("the stock has no {name:?}: its faces are +x, -x, +y, -y, +z, -z, its edges two of them (\"-x+y\") and its corners three")
    };
    let sides = |name: &str, count: usize| box_sides(name).filter(|s| s.iter().flatten().count() == count).ok_or_else(|| bad(name));
    // A point of the box with each named side on it and the rest in the middle.
    let at = |s: [Option<bool>; 3]| -> [f64; 3] {
        from_wcs(
            w,
            std::array::from_fn(|i| match s[i] {
                Some(true) => max[i],
                Some(false) => min[i],
                None => (min[i] + max[i]) / 2.0,
            }),
        )
    };
    let axis = |i: usize| wcs_vector(w, std::array::from_fn(|k| f64::from(u8::from(k == i))));
    let face = |name: &str| -> Result<([f64; 3], [f64; 3]), String> {
        let s = sides(name, 1)?;
        let i = s.iter().position(Option::is_some).ok_or_else(|| bad(name))?;
        Ok((at(s), axis(i)))
    };
    match geometry {
        ZeroGeometry::Face { name } => face(name).map(|(point, normal)| ZeroRule::Plane { point, normal }),
        ZeroGeometry::MidFaces { a, b } => {
            let ((pa, na), (pb, nb)) = (face(a)?, face(b)?);
            if dot(na, nb).abs() < 0.5 {
                return Err("the two faces are not parallel: the middle is taken between two parallel faces".into());
            }
            Ok(ZeroRule::Plane { point: std::array::from_fn(|i| (pa[i] + pb[i]) / 2.0), normal: na })
        }
        ZeroGeometry::Edge { name } => {
            let s = sides(name, 2)?;
            let i = s.iter().position(Option::is_none).ok_or_else(|| bad(name))?;
            Ok(ZeroRule::Line { point: at(s), direction: axis(i) })
        }
        ZeroGeometry::Point { name } => sides(name, 3).map(|s| ZeroRule::Point(at(s))),
        ZeroGeometry::Axis { .. } => Err("a box stock has no axis: pick its faces, edges or corners".into()),
        ZeroGeometry::OnFace { name, at } => {
            let s = sides(name, 1)?;
            let q = to_wcs(w, *at);
            let tol = zero::ZERO_AGREE_TOL;
            let on = (0..3).all(|i| match s[i] {
                Some(true) => (q[i] - max[i]).abs() <= tol,
                Some(false) => (q[i] - min[i]).abs() <= tol,
                None => q[i] >= min[i] - tol && q[i] <= max[i] + tol,
            });
            if on { Ok(ZeroRule::Point(*at)) } else { Err(format!("the spot is no longer on the stock's {name} face")) }
        }
        ZeroGeometry::Unknown => Err(NEWER_GEOMETRY.into()),
    }
}

/// Whether `geometry` goes by a name only a typed stock has: the sides, edges and corners of a box,
/// the ends and the middle of a round one.
pub fn by_typed_name(geometry: &ZeroGeometry, typed: &Stock) -> bool {
    match geometry {
        ZeroGeometry::Face { name } | ZeroGeometry::Edge { name } | ZeroGeometry::Point { name } | ZeroGeometry::OnFace { name, .. } => {
            box_sides(name).is_some()
        }
        ZeroGeometry::MidFaces { a, b } => box_sides(a).is_some() && box_sides(b).is_some(),
        ZeroGeometry::Axis { name } => !matches!(typed, Stock::Box { .. }) && [ROUND_SIDE, TUBE_HOLE].contains(&name.as_str()),
        ZeroGeometry::Unknown => false,
    }
}

/// What `pick` was made on, when that is a typed stock changed in Design since
/// ([`solidcraft_cam_model::Setup::named_stock`]): its kind with the changed one's reach.
pub(super) fn on_typed(st: &ModelState, c: &ZeroContext, pick: &ZeroPick) -> Option<Stock> {
    let (ZeroPick::Stock { geometry }, Some(typed)) = (pick, c.typed) else { return None };
    by_typed_name(geometry, &typed.stock).then(|| typed_reach(st, typed, c.stock, c.wcs)).flatten()
}

/// `typed` with the reach of `stock`, the bodies a person made of it, both in `wcs`.
pub(super) fn typed_reach(st: &ModelState, typed: &TypedStock, stock: &Stock, wcs: &Wcs) -> Option<Stock> {
    typed.reaching(bodies_box(st, &stock.bodies(), wcs).ok()?)
}

/// The exact geometry of a pick on the setup's stock.
fn on_stock(st: &ModelState, c: &ZeroContext, geometry: &ZeroGeometry) -> Result<ZeroRule, String> {
    let named = on_typed(st, c, &ZeroPick::Stock { geometry: geometry.clone() });
    match named.as_ref().unwrap_or(c.stock) {
        // What an earlier setup left is only known as a box that is deliberately too big: a
        // zero on it would be a guess.
        Stock::FromSetup { .. } => Err("the stock from an earlier setup has no exact faces to put zero on: pick the part or the fixture".into()),
        Stock::Box { min, max, .. } => on_box(c.wcs, *min, *max, geometry),
        Stock::Body { body, also, .. } if also.is_empty() => on_body(st.body(body).ok_or_else(|| format!("no body named {body:?}"))?, geometry),
        // The pick names a face or edge but not which of the stock's bodies has it: it holds only
        // when just one of them does.
        stock @ Stock::Body { .. } => {
            let mut found = stock.bodies().into_iter().filter_map(|b| st.body(&b).and_then(|b| on_body(b, geometry).ok()));
            match (found.next(), found.next()) {
                (Some(rule), None) => Ok(rule),
                (Some(_), Some(_)) => Err("more than one of the stock's bodies has this place: pick it as a place of the part or the design".into()),
                (None, _) => Err("none of the stock's bodies has this place any more".into()),
            }
        }
        Stock::Cylinder { center, z_min, z_max, radius: outer } | Stock::Tube { center, z_min, z_max, outer_radius: outer, .. } => {
            let end = |high: bool| from_wcs(c.wcs, [center[0], center[1], if high { *z_max } else { *z_min }]);
            let z = wcs_vector(c.wcs, [0.0, 0.0, 1.0]);
            let face = |name: &str| match name {
                "+z" => Ok(end(true)),
                "-z" => Ok(end(false)),
                _ => Err(format!("a round stock has no {name:?}: its flat ends are +z and -z")),
            };
            match geometry {
                ZeroGeometry::Face { name } => Ok(ZeroRule::Plane { point: face(name)?, normal: z }),
                ZeroGeometry::MidFaces { a, b } => {
                    let (pa, pb) = (face(a)?, face(b)?);
                    Ok(ZeroRule::Plane { point: std::array::from_fn(|i| (pa[i] + pb[i]) / 2.0), normal: z })
                }
                ZeroGeometry::Axis { .. } => Ok(ZeroRule::Line { point: end(false), direction: z }),
                ZeroGeometry::Point { name } => face(name).map(ZeroRule::Point),
                ZeroGeometry::Edge { .. } => Err("a round stock has no straight edge: pick its axis or a flat end".into()),
                ZeroGeometry::OnFace { name, at } => {
                    let e = face(name)?;
                    let q = to_wcs(c.wcs, *at);
                    let tol = zero::ZERO_AGREE_TOL;
                    let r = (q[0] - center[0]).hypot(q[1] - center[1]);
                    let inner = if let Stock::Tube { inner_radius, .. } = named.as_ref().unwrap_or(c.stock) { *inner_radius } else { 0.0 };
                    if (q[2] - to_wcs(c.wcs, e)[2]).abs() <= tol && r <= outer + tol && r >= inner - tol {
                        Ok(ZeroRule::Point(*at))
                    } else {
                        Err(format!("the spot is no longer on the stock's {name} end"))
                    }
                }
                ZeroGeometry::Unknown => Err(NEWER_GEOMETRY.into()),
            }
        }
    }
}

/// The exact geometry of a library fixture's datum, in design coordinates: the datum's frame in
/// the fixture's model, carried by where the fixture (or its moving jaw) is placed. Or that of a
/// place every vise has ([`VisePlace`]), by its id.
fn on_datum(c: &ZeroContext, fixture: &str, datum: &str) -> Result<ZeroRule, String> {
    let gone = || format!("fixture {fixture:?} is no longer in this setup");
    // By the fixture's own id in the setup, never its place in the list.
    let at = c.workholding.iter().position(|u| u.use_id() == fixture).ok_or_else(gone)?;
    let u = &c.workholding[at];
    // A place worked out from the vise itself: the library need not name it.
    if let Some(which) = VisePlace::of_id(datum) {
        let placed = c.placed()?;
        let found =
            zero_places::at(c.workholding, placed, fixture, which).ok_or_else(|| format!("fixture {:?} has no place {datum:?}", u.def.name))?;
        return Ok(ZeroRule::Plane { point: from_wcs(c.wcs, found.point), normal: wcs_vector(c.wcs, found.normal) });
    }
    let d = u.def.datums.iter().find(|d| d.id == datum).ok_or_else(|| format!("fixture {:?} has no datum {datum:?}", u.def.name))?;
    let (point, along) = datum_stands(c.workholding, at, d, c.placed()?)?;
    let (point, z) = (from_wcs(c.wcs, point), wcs_vector(c.wcs, along));
    Ok(match d.kind {
        DatumKind::Plane => ZeroRule::Plane { point, normal: z },
        DatumKind::Axis => ZeroRule::Line { point, direction: z },
        DatumKind::Point => ZeroRule::Point(point),
    })
}

/// Where datum `d` of fixture `at` of the workholding stands in the setup as `placed` has it, and
/// which way it points: the place and the direction of its frame's Z, in the WCS.
pub(super) fn datum_stands(workholding: &[FixtureUse], at: usize, d: &FixtureDatum, placed: &Placement) -> Result<([f64; 3], [f64; 3]), String> {
    let u = workholding.get(at).ok_or("the fixture is no longer in this setup")?;
    let gone = || format!("fixture {:?} is no longer in this setup", u.use_id());
    if let Some(jaw) = solidcraft_cam_fixture::reversed::turned_away(u, d) {
        return Err(format!(
            "{:?} is on the {jaw} jaw of {:?}, and that jaw is reversed: another face holds the stock now. Pick the zero again, on the stock, the vise's bed or its center",
            d.name, u.def.name
        ));
    }
    let frame = if d.moves_with_jaw || d.on_fixed_jaw {
        // A body of its jaw carries the datum (the fixed jaw moves too on a centering vise).
        let (role, which) = if d.moves_with_jaw { (PartRole::MovingJaw, "moving") } else { (PartRole::FixedJaw, "fixed") };
        let jaw = u.def.parts.iter().filter(|p| p.role == role).flat_map(|p| p.bodies.iter()).next();
        let body = jaw.ok_or_else(|| format!("fixture {:?} has no {which} jaw to carry datum {:?}", u.def.name, d.name))?;
        // Placed bodies carry their fixture's name. Until placing names them by the use id, a
        // fixture whose definition stands in the setup once is still known by the definition's
        // id; one of several like fixtures is never guessed at.
        let alone = workholding.iter().filter(|o| o.def.id == u.def.id).count() == 1;
        let of_this = |b: &&solidcraft_cam_fixture::place::PlacedBody| b.fixture == u.use_id() || (alone && b.fixture == u.def.id);
        placed.bodies.iter().filter(of_this).find(|b| &b.body == body).map(|b| b.frame).ok_or_else(gone)?
    } else {
        // Placed fixtures come in the workholding's order.
        placed.fixtures.get(at).map(|f| f.frame).ok_or_else(gone)?
    };
    let to_wcs = solidcraft_cam_fixture::place::rigid(&frame, "fixture").map_err(|e| e.0)?;
    let own = solidcraft_cam_fixture::place::rigid(&d.frame, "datum").map_err(|e| e.0)?;
    Ok((arr(to_wcs.point(own.shift)), arr(to_wcs.vector(own.z))))
}

/// Whether `picks` take a zero from datum `datum` of fixture `fixture`, inside an axes pick too.
pub(super) fn names_datum(picks: &[ZeroPick], fixture: &str, datum: &str) -> bool {
    picks.iter().any(|p| match p {
        ZeroPick::Datum { fixture: f, datum: d } => f == fixture && d == datum,
        ZeroPick::Axes { pick, .. } | ZeroPick::Away { pick, .. } => names_datum(std::slice::from_ref(&**pick), fixture, datum),
        _ => false,
    })
}

/// The setups whose stored zero `picks` read ([`ZeroPick::Setup`], inside an axes pick too).
pub fn setups_named(picks: &[ZeroPick]) -> Vec<&str> {
    let mut out = Vec::new();
    for p in picks {
        match p {
            ZeroPick::Setup { setup } => out.push(setup.as_str()),
            ZeroPick::Axes { pick, .. } | ZeroPick::Away { pick, .. } => out.extend(setups_named(std::slice::from_ref(&**pick))),
            _ => {}
        }
    }
    out
}

/// How a machinist names a setup: its OP number, else its name.
fn setup_words(setup: &Setup) -> String {
    setup.op_number.map_or_else(|| format!("setup {:?}", setup.name), |n| format!("OP {n}"))
}

/// An earlier setup's stored zero, read as a spot in design coordinates (George, 2026-12-21:
/// "same origin as previous setup"). Never its picks. When `cam.setup.update` moves that zero,
/// `follow_zero` moves this setup's with it in the same step (George, 2026-12-21: "i would like it
/// to follow"); moved any other way, this pick stops agreeing and is reported. This setup, one
/// that is gone, or one a reorder put later does not resolve (Verify Vera's ruling on #630).
fn on_setup(c: &ZeroContext, id: &str) -> Result<ZeroRule, String> {
    if id == c.this {
        return Err("a setup can not take its zero from itself: pick an earlier setup".into());
    }
    let (at, other) = c
        .setups
        .iter()
        .enumerate()
        .find(|(_, s)| s.id == id)
        .ok_or_else(|| "the setup it took its zero from is no longer in the program".to_string())?;
    let here = c.setups.iter().position(|s| s.id == c.this).unwrap_or(c.setups.len());
    if at > here {
        return Err(format!("{} now comes after this setup: pick an earlier setup's zero", setup_words(other)));
    }
    let o = other.wcs.origin;
    if !o.iter().all(|v| v.is_finite()) {
        return Err(format!("{} has no usable zero", setup_words(other)));
    }
    Ok(ZeroRule::Point(o))
}

/// One pick as exact geometry in design coordinates, or why it does not resolve, in words.
pub fn rule(st: &ModelState, c: &ZeroContext, pick: &ZeroPick) -> Result<ZeroRule, String> {
    let body = |name: &str, among: &[String], what: &str| -> Result<&ModelBody, String> {
        if !among.iter().any(|b| b == name) {
            return Err(format!("body {name:?} is not {what} of this setup"));
        }
        st.body(name).ok_or_else(|| format!("no body named {name:?}"))
    };
    match pick {
        ZeroPick::Part { body: b, geometry } => on_body(body(b, c.part_bodies, "a part body")?, geometry),
        ZeroPick::DesignFixture { body: b, geometry } => on_body(body(b, c.fixture_bodies, "a fixture body")?, geometry),
        ZeroPick::Stock { geometry } => on_stock(st, c, geometry),
        ZeroPick::Datum { fixture, datum } => on_datum(c, fixture, datum),
        // Read from the fixture's exact model by whoever has the session ([`design_rules`]).
        ZeroPick::Fixture { fixture, .. } => match c.design.iter().find(|(q, _)| q == pick) {
            _ if !c.workholding.iter().any(|u| u.use_id() == fixture) => Err(format!("fixture {fixture:?} is no longer in this setup")),
            Some((_, rule)) => rule.clone(),
            None => Err("the fixture's model was not read for this pick".into()),
        },
        // Each is one or more planes, not one rule: read through [`rules`].
        ZeroPick::Axes { .. } | ZeroPick::Away { .. } | ZeroPick::Side { .. } => {
            Err("a pick for some axes gives one plane per axis: read it with `rules`".into())
        }
        ZeroPick::Setup { setup } => on_setup(c, setup),
        ZeroPick::Construction { .. } | ZeroPick::Sketch { .. } => c
            .design
            .iter()
            .find(|(q, _)| q == pick)
            .map_or_else(|| Err("the design's reference geometry was not read for this pick".into()), |(_, r)| r.clone()),
        ZeroPick::Unknown => Err("this pick was made by a newer version and can not be read here".into()),
    }
}

/// The setup axis `a` as a direction in design coordinates.
fn setup_axis(w: &Wcs, a: SetupAxis) -> [f64; 3] {
    match a {
        SetupAxis::X => w.x_axis,
        SetupAxis::Y => cross(w.z_axis, w.x_axis),
        SetupAxis::Z => w.z_axis,
    }
}

/// The setup axis's letter, as the form and the sheet name it.
pub fn axis_name(a: SetupAxis) -> &'static str {
    match a {
        SetupAxis::X => "X",
        SetupAxis::Y => "Y",
        SetupAxis::Z => "Z",
    }
}

/// What a carried stock's box pick is refused with (Verify Vera on #630): the box of what an
/// earlier setup left is deliberately too big, so a zero on any of its sides would be off by that much.
pub const CARRIED_STOCK_BOX: &str =
    "This stock is carried from the setup before, so its exact size isn't known. Pick a face of the part, or of the stock as modelled, instead.";

/// The exact reach of all of `names` along each setup axis.
fn bodies_box(st: &ModelState, names: &[String], wcs: &Wcs) -> Result<([f64; 3], [f64; 3]), String> {
    let mut min = [f64::INFINITY; 3];
    let mut max = [f64::NEG_INFINITY; 3];
    for name in names {
        let b = st.body(name).ok_or_else(|| format!("no body named {name:?}"))?;
        let (lo, hi) = body_box_in_wcs(&b.body, wcs).map_err(|e| format!("body {name:?} could not be measured: {e}"))?;
        for i in 0..3 {
            min[i] = min[i].min(lo[i]);
            max[i] = max[i].max(hi[i]);
        }
    }
    Ok((min, max))
}

/// The box a [`ZeroPick::Side`] reads, in the WCS axes: the stock's own box, or the part bodies'
/// exact reach along each setup axis.
fn side_box(st: &ModelState, c: &ZeroContext, of: BoxOf) -> Result<([f64; 3], [f64; 3]), String> {
    match of {
        BoxOf::Stock => match c.stock {
            Stock::FromSetup { .. } => Err(CARRIED_STOCK_BOX.into()),
            Stock::Box { min, max, .. } => Ok((*min, *max)),
            Stock::Cylinder { center, radius: r, z_min, z_max } | Stock::Tube { center, outer_radius: r, z_min, z_max, .. } => {
                Ok(([center[0] - r, center[1] - r, *z_min], [center[0] + r, center[1] + r, *z_max]))
            }
            stock @ Stock::Body { .. } => bodies_box(st, &stock.bodies(), c.wcs),
        },
        BoxOf::Part => {
            if c.part_bodies.is_empty() {
                return Err("the setup has no part bodies to take a side from".into());
            }
            bodies_box(st, c.part_bodies, c.wcs)
        }
    }
}

/// One pick as the exact planes, lines and points it pins, in design coordinates: one rule for
/// a whole pick, one plane per axis for a pick that sets only some axes or a box side. Why it does
/// not resolve, in words, names the axes it was to set.
pub fn rules(st: &ModelState, c: &ZeroContext, pick: &ZeroPick) -> Result<Vec<ZeroRule>, String> {
    pick.check()?;
    match pick {
        ZeroPick::Axes { axes, pick: inner } => {
            let letters: Vec<&str> = axes.iter().map(|a| axis_name(*a)).collect();
            let named = |e: String| format!("{}: {e}", letters.join(", "));
            let one = rule(st, c, inner).map_err(named)?;
            let dirs: Vec<[f64; 3]> = axes.iter().map(|a| setup_axis(c.wcs, *a)).collect();
            zero::on_axes(one, &dirs).map_err(named)
        }
        ZeroPick::Away { axis, by, pick: inner } => {
            let named = |e: String| format!("{}: {e}", axis_name(*axis));
            let along = setup_axis(c.wcs, *axis);
            let from = match &**inner {
                side @ ZeroPick::Side { .. } => rules(st, c, side)?,
                other => zero::on_axes(rule(st, c, other).map_err(named)?, &[along]).map_err(named)?,
            };
            from.into_iter().map(|r| zero::moved_along(r, along, *by).map_err(named)).collect()
        }
        ZeroPick::Side { of, axis, side } => {
            let named = |e: String| format!("{}: {e}", axis_name(*axis));
            let (min, max) = side_box(st, c, *of).map_err(named)?;
            let i = match axis {
                SetupAxis::X => 0,
                SetupAxis::Y => 1,
                SetupAxis::Z => 2,
            };
            let level = match side {
                BoxSide::Min => min[i],
                BoxSide::Max => max[i],
                BoxSide::Mid => (min[i] + max[i]) / 2.0,
            };
            if !level.is_finite() {
                return Err(named("the box has no usable side".into()));
            }
            let mut p = [0.0; 3];
            p[i] = level;
            Ok(vec![ZeroRule::Plane { point: from_wcs(c.wcs, p), normal: setup_axis(c.wcs, *axis) }])
        }
        _ => rule(st, c, pick).map(|r| vec![r]),
    }
}

/// The WCS axis a direction runs along, as the letter a machinist reads; `None` when it runs
/// along none of them.
fn axis_letter(w: &Wcs, d: [f64; 3]) -> Option<&'static str> {
    let y = cross(w.z_axis, w.x_axis);
    let long = dot(d, d).sqrt();
    if !(long.is_finite() && long > 0.0) {
        return None;
    }
    [(w.x_axis, "X"), (y, "Y"), (w.z_axis, "Z")]
        .into_iter()
        .find(|(a, _)| dot(*a, d).abs() > long * zero::ZERO_SAME_DIRECTION.det_cos())
        .map(|(_, l)| l)
}

/// The solver's words name a rule by its place from 1 ("pick 4"); a pick that sets several axes
/// gives several rules, so say it again with the pick's own place.
fn renumber(why: &str, of_pick: &[usize]) -> String {
    let Some(at) = why.find("pick ") else { return why.to_string() };
    let rest = &why[at + 5..];
    let digits = rest.chars().take_while(char::is_ascii_digit).count();
    match rest[..digits].parse::<usize>().ok().and_then(|n| n.checked_sub(1)).and_then(|r| of_pick.get(r)) {
        Some(p) => format!("{}pick {}{}", &why[..at], p + 1, &rest[digits..]),
        None => why.to_string(),
    }
}

/// Where `picks` put zero, in design coordinates, or why they do not, in words a machinist reads
/// at the form.
pub fn solve(st: &ModelState, c: &ZeroContext, picks: &[ZeroPick]) -> Result<[f64; 3], String> {
    if picks.len() > zero::MAX_ZERO_PICKS {
        return Err(format!("a zero takes at most {} picks", zero::MAX_ZERO_PICKS));
    }
    // Each rule remembers its pick, so what is said names the picks the form shows.
    let mut all = Vec::with_capacity(picks.len());
    let mut of_pick = Vec::with_capacity(picks.len());
    for (i, p) in picks.iter().enumerate() {
        for r in rules(st, c, p).map_err(|e| format!("zero pick {}: {e}", i + 1))? {
            all.push(r);
            of_pick.push(i);
        }
    }
    let pick_of = |r: usize| of_pick.get(r).copied().unwrap_or(r);
    match zero::solve(&all).map_err(|e| renumber(&e, &of_pick))? {
        ZeroSolve::Pinned(p) if p.iter().all(|v| v.is_finite()) => Ok(p),
        ZeroSolve::Pinned(_) => Err("the picks give no usable point".into()),
        ZeroSolve::Free(free) => {
            let mut letters: Vec<&str> = free.iter().filter_map(|d| axis_letter(c.wcs, *d)).collect();
            letters.sort_unstable();
            let ways = match (free.len(), letters.len()) {
                (3, _) => "anywhere".to_string(),
                (1, 1) => format!("along {}", letters[0]),
                (2, 2) => format!("along {} and {}", letters[0], letters[1]),
                (1, _) => "along one direction".to_string(),
                _ => "in two directions".to_string(),
            };
            Err(format!("zero can still slide {ways}: pick one more face, edge or corner"))
        }
        ZeroSolve::Clash { first, second, by } => {
            let (first, second) = (pick_of(first), pick_of(second));
            Err(format!("zero picks {} and {} do not agree: they are {by:.4} mm apart. Remove one of them", first + 1, second + 1))
        }
        ZeroSolve::NearlyParallel { first, second } => {
            let (first, second) = (pick_of(first), pick_of(second));
            Err(format!("zero picks {} and {} are nearly parallel: pick a face square to them", first + 1, second + 1))
        }
    }
}

/// How a setup's stored zero stands against its picks.
#[derive(Clone, Debug, PartialEq)]
pub enum ZeroCheck {
    /// No picks, or they still solve to the stored zero.
    Holds,
    /// The picks now solve `by` mm from the stored zero.
    Moved { by: f64 },
    /// The picks no longer give a point: the reason, in words.
    Unresolved(String),
}

/// Solve a setup's picks again and compare with its stored zero. Nothing is changed: a zero never
/// moves by itself.
pub fn check(st: &ModelState, c: &ZeroContext, picks: Option<&[ZeroPick]>) -> ZeroCheck {
    let Some(picks) = picks else { return ZeroCheck::Holds };
    match solve(st, c, picks) {
        Ok(p) => zero::zero_moved(c.wcs.origin, p).map_or(ZeroCheck::Holds, |by| ZeroCheck::Moved { by }),
        Err(why) => ZeroCheck::Unresolved(why),
    }
}

/// Run `f` with what `setup`'s picks are resolved against, in the open design as it stands.
fn with_context<R>(
    s: &Session,
    (setup, models): (&Setup, Models),
    picks: &[ZeroPick],
    f: impl FnOnce(&ModelState, &ZeroContext) -> R,
) -> Result<R, String> {
    let st = s.world_state().map_err(|e| e.to_string())?;
    let measured = match &setup.stock {
        Stock::Body { .. } | Stock::FromSetup { .. } => held_box("cam.setup.zero", s, setup).ok(),
        _ => None,
    };
    // A named place of a vise joined to the part is where the vise stands now.
    let setup = &*super::manufacture_stock_joint::follow(s, setup);
    let context = ZeroContext {
        wcs: &setup.wcs,
        stock: &setup.stock,
        typed: setup.stock_typed.as_ref(),
        stock_box: measured,
        part_bodies: &setup.part_bodies,
        fixture_bodies: &setup.fixture_bodies,
        workholding: &setup.workholding,
        setups: &s.doc.manufacture.setups,
        this: &setup.id,
        design: &design_rules(s, Some((setup, models)), picks),
        placed: std::cell::OnceCell::new(),
    };
    Ok(f(&st, &context))
}

/// [`check`] for a setup of the open design as it stands.
pub fn check_setup(s: &Session, setup: &Setup) -> ZeroCheck {
    check_reading(s, setup, Models::Files)
}

fn check_reading(s: &Session, setup: &Setup, models: Models) -> ZeroCheck {
    let Some(picks) = setup.zero_from.as_deref() else { return ZeroCheck::Holds };
    with_context(s, (setup, models), picks, |st, c| check(st, c, Some(picks))).unwrap_or_else(ZeroCheck::Unresolved)
}

/// What the window's thread reads a zero pick's fixture from: memory, where there is a thread to
/// read the files beside it.
pub(super) fn for_the_window(s: &Session) -> Models {
    if s.cam_fixture_files_beside { Models::InMemory } else { Models::Files }
}

/// Whether `why` is that a fixture's model is still being read beside the window.
fn waits(why: &str) -> bool {
    why.contains(super::manufacture_fixture_solids::NOT_READ)
}

/// [`check_setup`] for the window's thread, which never waits for the shop's folder. `None` while
/// the model of a fixture the zero is on is read beside it.
pub fn check_setup_in_window(s: &Session, setup: &Setup) -> Option<ZeroCheck> {
    match check_reading(s, setup, for_the_window(s)) {
        ZeroCheck::Unresolved(why) if waits(&why) => None,
        now => Some(now),
    }
}

/// Each of `picks` in `setup` as it stands in the open design ([`rule`]); none when the design
/// can't be read.
pub(super) fn setup_rules(s: &Session, setup: &Setup, picks: &[ZeroPick]) -> Vec<Result<ZeroRule, String>> {
    with_context(s, (setup, Models::Files), picks, |st, c| picks.iter().map(|p| rule(st, c, p)).collect()).unwrap_or_default()
}

/// What a click on a design body picks for zero, read from the exact face or edge: a flat face
/// is a plane, the wall of a bore or boss its axis, a straight edge a line, a round edge its
/// center. Returns the body and the pick's geometry by persistent name.
///
/// # Errors
/// In words, when the face or edge is none of those.
pub fn clicked(st: &ModelState, clicked: super::manufacture_pick::Clicked) -> Result<(String, ZeroGeometry), String> {
    use super::manufacture_pick::Clicked;
    let (Clicked::Face { body, .. } | Clicked::Edge { body, .. }) = clicked;
    let b = st.body(body).ok_or_else(|| format!("no body named {body:?}"))?;
    let geometry = match clicked {
        Clicked::Face { index, .. } => {
            let name = solidcraft_doc::naming::face_names(b).get(index).cloned().ok_or("that face has no name to keep the pick by")?;
            match true_shape::direction_surface(&b.body, index)? {
                Some(FaceSurface::Plane { .. }) => ZeroGeometry::Face { name },
                Some(FaceSurface::Cylinder { .. } | FaceSurface::Cone { .. }) => ZeroGeometry::Axis { name },
                _ => return Err("pick a flat face, or the wall of a bore or boss for its axis".into()),
            }
        }
        Clicked::Edge { index, .. } => {
            let name = solidcraft_doc::naming::edge_names(b).get(index).cloned().ok_or("that edge has no name to keep the pick by")?;
            if matches!(true_shape::direction_edge(&b.body, index)?.curve, Curve::Line { .. }) {
                ZeroGeometry::Edge { name }
            } else if true_shape::edge_circle(&b.body, index).is_some() {
                ZeroGeometry::Point { name }
            } else {
                return Err("pick a straight edge, or a round edge for its center".into());
            }
        }
    };
    Ok((body.to_string(), geometry))
}

/// What a click for a zero spot gives, snapped as the shop expects (Verify Vera on #630): on an
/// edge, a round edge gives its center and a straight edge the end nearer the click (a corner);
/// on the wall of a bore or boss, its axis (the hole's center: George, 2026-12-22) when that runs
/// square to every one of `axes`, the setup axes the click sets; on any other face, and on a wall
/// that can not set them (a fillet along X for X, a cross hole), the spot clicked, kept while it
/// stays on that face. The body and the geometry, by names that survive edits.
///
/// # Errors
/// In words, when the click is on nothing a spot can be kept by.
pub fn spot(st: &ModelState, clicked: super::manufacture_pick::Clicked, at: [f64; 3], axes: &[[f64; 3]]) -> Result<(String, ZeroGeometry), String> {
    use super::manufacture_pick::Clicked;
    let (Clicked::Face { body, .. } | Clicked::Edge { body, .. }) = clicked;
    let b = st.body(body).ok_or_else(|| format!("no body named {body:?}"))?;
    let geometry = match clicked {
        Clicked::Face { index, .. } => {
            let name = solidcraft_doc::naming::face_names(b).get(index).cloned().ok_or("that face has no name to keep the spot by")?;
            if !at.iter().all(|v| v.is_finite()) {
                return Err("the click has no usable point".into());
            }
            let wall = ZeroGeometry::Axis { name: name.clone() };
            if on_body(b, &wall).is_ok_and(|rule| axes.is_empty() || zero::on_axes(rule, axes).is_ok()) {
                wall
            } else {
                ZeroGeometry::OnFace { name, at }
            }
        }
        Clicked::Edge { index, near, .. } => {
            let name = solidcraft_doc::naming::edge_names(b).get(index).cloned().ok_or("that edge has no name to keep the spot by")?;
            if true_shape::edge_circle(&b.body, index).is_some() {
                ZeroGeometry::Point { name }
            } else {
                let exact = true_shape::edge_exact(&b.body, index).ok_or("the edge could not be read")?;
                let c = solidcraft_kernel::record_curve(exact.parameters()).map_err(|_| "the edge could not be read".to_string())?;
                let [t0, t1] = exact.interval;
                let (Some(p), Some(q)) = (c.point(t0), c.point(t1)) else { return Err("the edge could not be read".into()) };
                let far_apart = |a: [f64; 3], b: [f64; 3]| {
                    let d = [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
                    dot(d, d).sqrt()
                };
                let far = |e: Vec3| {
                    let d = [e.x - near[0], e.y - near[1], e.z - near[2]];
                    dot(d, d)
                };
                let end = if far(p) <= far(q) { p } else { q };
                let names = solidcraft_doc::naming::vertex_names(b);
                let corner = (0..names.len()).find(|&i| b.body.vertex_point(i).is_some_and(|v| far_apart(arr(v), arr(end)) <= 1e-9));
                ZeroGeometry::Point { name: corner.and_then(|i| names.get(i).cloned()).ok_or("that corner has no name to keep the spot by")? }
            }
        }
    };
    Ok((body.to_string(), geometry))
}

/// What `pick`, on a design body or on the design's own reference geometry, gives as it stands.
///
/// # Errors
/// In words, when it is gone, or on something else (the stock, a fixture, another setup).
pub fn click_rule(s: &Session, pick: &ZeroPick) -> Result<ZeroRule, String> {
    if let Some((_, rule)) = design_rules(s, None, std::slice::from_ref(pick)).pop() {
        return rule;
    }
    Err("pick a construction point, axis or plane, or a sketch point or circle".into())
}

/// Whether `rule` sets every one of the setup axes `axes`.
///
/// # Errors
/// In words, when it can not.
pub fn sets_axes(rule: &ZeroRule, axes: &[[f64; 3]]) -> Result<(), String> {
    axes.iter().try_for_each(|a| zero::on_axes(*rule, &[*a]).map(|_| ()))
}

/// Which of the setup's X, Y and Z (`axes`) one plain origin click on `rule` sets: a point all
/// three, a line along the tool axis (a hole's) X and Y, a plane square to it Z.
///
/// # Errors
/// In words, for a line or plane that lies any other way: it would leave zero half set.
pub fn origin_axes(rule: &ZeroRule, axes: &[[f64; 3]; 3]) -> Result<[bool; 3], String> {
    match axes.map(|a| zero::on_axes(*rule, &[a]).is_ok()) {
        set @ ([true, true, _] | [false, false, true]) => Ok(set),
        _ if matches!(rule, ZeroRule::Line { .. }) => {
            Err("that hole, boss or axis does not run along the tool axis: pick one that does to put zero at its center".into())
        }
        _ => Err("that plane is not square to the tool axis: pick one that is to put zero on its height".into()),
    }
}

/// What a click on the wall of a bore or boss gives, its axis; `None` for any other face.
pub fn wall_axis(st: &ModelState, body: &str, face: usize) -> Option<(ZeroGeometry, ZeroRule)> {
    let b = st.body(body)?;
    let geometry = ZeroGeometry::Axis { name: solidcraft_doc::naming::face_names(b).get(face)?.clone() };
    on_body(b, &geometry).ok().map(|rule| (geometry, rule))
}

/// How far, mm, a clicked corner's drawn point may be from the exact vertex it stands for.
const CORNER_CLICK_TOL: f64 = 1e-3;

/// What a click on a body's corner picks for zero: the exact vertex at `at`, by its name.
///
/// # Errors
/// In words, when the body is gone or has no named corner there.
pub fn corner(st: &ModelState, body: &str, at: [f64; 3]) -> Result<ZeroGeometry, String> {
    let b = st.body(body).ok_or_else(|| format!("no body named {body:?}"))?;
    let away = |p: Vec3| {
        let d = [p.x - at[0], p.y - at[1], p.z - at[2]];
        dot(d, d).sqrt()
    };
    solidcraft_doc::naming::vertex_names(b)
        .into_iter()
        .enumerate()
        .filter_map(|(i, name)| b.body.vertex_point(i).map(|p| (away(p), name)))
        .filter(|(d, name)| *d <= CORNER_CLICK_TOL && !name.is_empty())
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, name)| ZeroGeometry::Point { name })
        .ok_or_else(|| "that corner has no name to keep the pick by".into())
}

/// What a click on the design's own reference geometry picks for zero: a construction point,
/// axis or plane, a sketch point, or a sketch circle or arc for its center. `None` when `item` is
/// none of these (the origin's own axes and planes too: they are no feature of the design).
pub fn reference(st: &ModelState, item: &crate::Sel) -> Option<Result<ZeroPick, String>> {
    use crate::Sel;
    match item {
        Sel::ConstructionPoint { name, feature: Some(feature) }
        | Sel::Axis { name, feature: Some(feature) }
        | Sel::Plane { name, feature: Some(feature) } => Some(Ok(ZeroPick::Construction { feature: *feature, name: name.clone() })),
        Sel::ExternalSketchPoint { sketch, id } => Some(Ok(ZeroPick::Sketch { sketch: *sketch, id: id.clone() })),
        Sel::ExternalSketchCurve { sketch, id } => {
            use solidcraft_sketch::CurveKind;
            let round = st.sketch(*sketch).is_some_and(|ss| {
                let curve = ss.sketch.curve_index(id).and_then(|i| ss.sketch.curves.get(i));
                curve.is_some_and(|c| matches!(c.kind, CurveKind::Circle { .. } | CurveKind::Arc { .. } | CurveKind::Ellipse { .. }))
            });
            Some(if round {
                Ok(ZeroPick::Sketch { sketch: *sketch, id: id.clone() })
            } else {
                Err("pick a sketch circle or arc for its center, or a sketch point".into())
            })
        }
        _ => None,
    }
}

/// What a form's picks give, before anything is saved.
#[derive(Clone, Debug, PartialEq)]
pub struct ZeroRead {
    /// For each pick, the WCS axes it pins zero along ("Y", "X Z", "X Y Z"; empty when it runs
    /// along none of them), or why it can not be read, in words.
    pub pins: Vec<Result<String, String>>,
    /// Where the picks put zero, in design coordinates, or what is still missing, in words.
    pub zero: Result<[f64; 3], String>,
}

/// The axes a rule pins zero along, as letters.
fn pins(w: &Wcs, rule: &ZeroRule) -> String {
    match rule {
        ZeroRule::Plane { normal, .. } => axis_letter(w, *normal).unwrap_or_default().to_string(),
        ZeroRule::Line { direction, .. } => axis_letter(w, *direction)
            .map_or_else(String::new, |along| ["X", "Y", "Z"].into_iter().filter(|l| *l != along).collect::<Vec<_>>().join(" ")),
        ZeroRule::Point(_) => "X Y Z".to_string(),
    }
}

/// Read `picks` against the setup the form's `cam.setup.create` or `cam.setup.update` parameters
/// `params` would make (sent without the picks, so the setup can be made while they are still
/// being gathered). Nothing changes.
///
/// # Errors
/// The command's own words when the parameters make no setup.
pub fn read(s: &Session, params: &serde_json::Value, picks: &[ZeroPick]) -> Result<ZeroRead, String> {
    read_from(s, params, picks, Models::Files)
}

/// [`read`] for the window's thread, which never waits for the shop's folder. `None` while the
/// model of a fixture picked on is read beside it.
///
/// # Errors
/// As there.
pub fn read_in_window(s: &Session, params: &serde_json::Value, picks: &[ZeroPick]) -> Result<Option<ZeroRead>, String> {
    let read = read_from(s, params, picks, for_the_window(s))?;
    let waiting = read.zero.as_ref().is_err_and(|why| waits(why)) || read.pins.iter().any(|p| p.as_ref().is_err_and(|why| waits(why)));
    Ok((!waiting).then_some(read))
}

fn read_from(s: &Session, params: &serde_json::Value, picks: &[ZeroPick], models: Models) -> Result<ZeroRead, String> {
    let setup = super::manufacture::setup_preview(s, params).map_err(|e| e.to_string())?;
    with_context(s, (&setup, models), picks, |st, c| ZeroRead {
        // Through `rules`, so a pick for some axes reads as the axes it sets (Verify Vera on #656).
        pins: picks
            .iter()
            .map(|p| {
                rules(st, c, p).map(|rs| {
                    let set: Vec<String> = rs.iter().map(|r| pins(c.wcs, r)).collect();
                    ["X", "Y", "Z"].into_iter().filter(|l| set.iter().any(|p| p.split(' ').any(|x| x == *l))).collect::<Vec<_>>().join(" ")
                })
            })
            .collect(),
        zero: solve(st, c, picks),
    })
}

/// The finding that holds Post for a setup whose zero picks no longer give its stored zero
/// ([`check_setup`]), placed at the origin of the toolpath it joins; `None` while the
/// picks hold or the setup has none. Generate adds it to every toolpath of the setup it hands
/// out, and Post must ask again itself before it writes a program: a kept toolpath says nothing
/// about a fixture or stock that changed after it was made.
pub fn finding(s: &Session, setup: &Setup) -> Option<Finding> {
    let kind = match check_setup(s, setup) {
        ZeroCheck::Holds => return None,
        ZeroCheck::Moved { by } => FindingKind::ZeroPicksMoved { by, why: String::new() },
        ZeroCheck::Unresolved(why) => FindingKind::ZeroPicksMoved { by: 0.0, why },
    };
    Some(Finding { at: [0.0; 3], kind })
}
