//! The Manufacture tab's part checks (George, 2026-12-09: "I want the minimum radius to just
//! tell me the size the minimum is"; "Fusion makes you type numbers in to see if it is smaller or
//! bigger"). Plan: `cam-plan/Plan - Minimum radius and accessibility (2026-12-09).md`.
//!
//! - `cam.inspect.min_radius`: the smallest inside (concave) radius of the part, the biggest
//!   round cutter that fits everywhere, with nothing to type. Every radius is read from the exact
//!   surface ([`solidcraft_kernel::body::Body::face_principal_curvatures_at`]) at points on the
//!   exact geometry, never a mesh: a cylinder or a sphere at one point (its radius is the same
//!   everywhere); a cone, torus, spline or blend at its edges' exact samples and on a grid over
//!   its surface's parameters, kept where the face holds the point (so a spline's tightest spot
//!   between grid points can read a little larger than it is). Concave cylinders or cones on one
//!   axis that together go all the way round are a hole (a drill or a boring bar makes it): listed
//!   on their own, they are not the minimum.
//!   Sharp inside corners along the tool axis (radius 0) come from
//!   `inspect.machinability`'s corner finder, run along the setup's tool axis alone.
//! - `cam.inspect.accessibility`: upstream's Accessibility analysis (`inspect.accessibility`, a
//!   depth map seen from a direction) turned on from the setup's tool axis.
//!
//! Read-only: the design is not touched, and neither makes an undo step.

use std::collections::BTreeMap;

use serde_json::Value;
use solidcraft_doc::ModelBody;
use solidcraft_feature_fabrication::machinability_body;
use solidcraft_geom::prelude::*;
use solidcraft_kernel::FaceSurface;
use solidcraft_math::Vec3;

use super::CommandSpec;
use crate::params::bad;
use crate::schema::manufacture_inspect::*;
use crate::schema::{TypedContract, output_schema_for};
use crate::{Result, Session, SurfaceAnalysis};

const MIN_RADIUS: TypedContract<MinRadiusParams> = TypedContract::new();
const ACCESSIBILITY: TypedContract<AccessibilityParams> = TypedContract::new();

pub const MIN_RADIUS_COMMAND: &str = "cam.inspect.min_radius";
pub const ACCESSIBILITY_COMMAND: &str = "cam.inspect.accessibility";

pub static COMMANDS: &[CommandSpec] = &[
    CommandSpec::new(MIN_RADIUS_COMMAND, "Min Radius", crate::checked!("cam.inspect.min_radius", min_radius))
        .contract(&MIN_RADIUS)
        .output(output_schema_for::<MinRadius>)
        .icon("fillet")
        .noundo()
        .read_only()
        .params(
            "setup?: a setup id (its part bodies, read along its tool axis; default: the shown solid bodies along +Z); sizes?: how many \
             sizes to list (default 6, at most 50) → minimum {radius_mm, faces [{body, face, at}]} | null (holes left out), sizes \
             smallest first, smallest_hole, tool_axis, sharp_corners [{body, edge, at, length_mm}] along the tool axis, \
             sharp_corners_checked, faces_measured, points_measured, unchecked [{body, face?, why}]",
        ),
    CommandSpec::new(ACCESSIBILITY_COMMAND, "Accessibility", crate::checked!("cam.inspect.accessibility", accessibility))
        .contract(&ACCESSIBILITY)
        .output(output_schema_for::<Accessibility>)
        .icon("accessibility")
        .noundo()
        .params(
            "setup?: a setup id: the part is seen from its tool axis (its WCS Z; default +Z); clear?: true turns the analysis off → on, direction",
        ),
];

/// Most bodies one call measures.
const MAX_BODIES: usize = 64;
/// Most sizes listed.
const MAX_SIZES: usize = 50;
/// Sizes listed when none is asked for.
const DEFAULT_SIZES: usize = 6;
/// A curvature (1/mm) under this, in size, is flat: a radius past a kilometre.
const FLAT: f64 = 1e-6;
/// Radii are one size to this many to the millimetre: a thousandth of a millimeter.
const SIZE_SCALE: f64 = 1000.0;
/// Concave cylinders or cones on one axis that together cover every one of these slices of a
/// turn go all the way round: a hole.
const TURN_SLICES: usize = 12;

/// One body's faces as the measuring reads them.
struct FaceMin {
    radius: f64,
    at: [f64; 3],
}

fn arr(v: Vec3) -> [f64; 3] {
    [v.x, v.y, v.z]
}

/// The bodies a call measures and the tool axis, from `setup` (or the shown solids, +Z).
fn part_of<'a>(s: &Session, st: &'a solidcraft_doc::ModelState, cmd: &str, setup: Option<&str>) -> Result<(Vec<&'a ModelBody>, Vec3)> {
    let solid = |b: &&ModelBody| !b.body.is_mesh() && !b.is_surface();
    let (bodies, axis): (Vec<&ModelBody>, Vec3) = match setup {
        Some(id) => {
            let su = s.doc.manufacture.setup(id).ok_or_else(|| bad(cmd, format!("no setup {id:?}")))?;
            let z = su.wcs.z_axis;
            let axis = Vec3::new(z[0], z[1], z[2]).normalized().ok_or_else(|| bad(cmd, "the setup's tool axis has no direction"))?;
            let mut v = Vec::new();
            for name in &su.part_bodies {
                if let Some(b) = st.body(name) {
                    v.push(b);
                }
            }
            if v.is_empty() {
                v.extend(st.bodies.iter().filter(|b| s.body_visible(&b.name)).filter(solid));
            }
            (v, axis)
        }
        None => (st.bodies.iter().filter(|b| s.body_visible(&b.name)).filter(solid).collect(), Vec3::Z),
    };
    if bodies.is_empty() {
        return Err(bad(cmd, "there is no part to check: show a solid body, or pick the setup's part"));
    }
    if bodies.len() > MAX_BODIES {
        return Err(bad(cmd, format!("more than {MAX_BODIES} bodies: hide some, or pick the setup's part")));
    }
    Ok((bodies, axis))
}

fn min_radius(s: &mut Session, p: &Value) -> Result<Value> {
    let cmd = MIN_RADIUS_COMMAND;
    let raw = if p.is_null() { serde_json::json!({}) } else { p.clone() };
    let params: MinRadiusParams = crate::schema::read(cmd, &raw)?;
    let keep = match params.sizes {
        None => DEFAULT_SIZES,
        Some(n) if (1..=MAX_SIZES).contains(&n) => n,
        Some(_) => return Err(bad(cmd, format!("`sizes` is 1 to {MAX_SIZES}"))),
    };
    let st = s.world_state()?;
    let (bodies, axis) = part_of(s, &st, cmd, params.setup.as_deref())?;
    let out = measure(&bodies, axis, keep);
    serde_json::to_value(out).map_err(|e| bad(cmd, e.to_string()))
}

/// The smallest inside radii of `bodies`, listing `keep` sizes, sharp corners read along `axis`.
pub(crate) fn measure(bodies: &[&ModelBody], axis: Vec3, keep: usize) -> MinRadius {
    let mut sizes: BTreeMap<i64, RadiusSize> = BTreeMap::new();
    let mut holes: BTreeMap<i64, RadiusSize> = BTreeMap::new();
    let mut sharp_corners = Vec::new();
    let mut sharp_corners_checked = true;
    let mut unchecked = Vec::new();
    let mut faces_measured = 0;
    let mut points_measured = 0;
    let put = |into: &mut BTreeMap<i64, RadiusSize>, body: &str, face: usize, m: &FaceMin| {
        let key = (m.radius * SIZE_SCALE).round() as i64;
        let row = into.entry(key).or_insert_with(|| RadiusSize { radius_mm: m.radius, faces: Vec::new() });
        row.radius_mm = row.radius_mm.min(m.radius);
        row.faces.push(FaceAt { body: body.to_string(), face, at: m.at });
    };
    for b in bodies {
        let q = solidcraft_kernel::query::Query::of(&b.body);
        let accept = (b.body.ray_tolerance().max(b.body.size() * 1e-9) * 10.0).max(1e-9);
        // Concave cylinders and cones, by their axis line and radius: the slices of a turn each
        // face covers, so a hole kept as two half faces still reads as one that goes round.
        let mut rounds: Vec<Round> = Vec::new();
        let mut found: Vec<(usize, FaceMin)> = Vec::new();
        for f in 0..b.body.face_count() {
            let surface = solidcraft_kernel::face_surface(&b.body, f);
            let one_point = match surface {
                Some(FaceSurface::Plane { .. }) => continue,
                Some(FaceSurface::Cylinder { .. } | FaceSurface::Sphere { .. }) => true,
                _ => false,
            };
            let points = samples(b, &q, f, one_point, accept);
            if points.is_empty() {
                unchecked.push(Unchecked { body: b.name.clone(), face: Some(f), why: "no point of the face could be read".into() });
                continue;
            }
            faces_measured += 1;
            let mut best: Option<FaceMin> = None;
            let mut failed: Option<String> = None;
            for &at in &points {
                points_measured += 1;
                match b.body.face_principal_curvatures_at(f, at) {
                    Ok(Some([k1, k2])) => {
                        // Signed by the outward normal: negative bends toward it, the cutter's side.
                        let k = k1.min(k2);
                        if k < -FLAT {
                            let radius = 1.0 / -k;
                            if best.as_ref().is_none_or(|m| radius < m.radius) {
                                best = Some(FaceMin { radius, at: arr(at) });
                            }
                        }
                        if one_point {
                            break;
                        }
                    }
                    Ok(None) => {}
                    Err(e) => {
                        failed = Some(e.to_string());
                        break;
                    }
                }
            }
            if let Some(why) = failed {
                unchecked.push(Unchecked { body: b.name.clone(), face: Some(f), why });
                continue;
            }
            let Some(m) = best else { continue };
            let line = match surface {
                Some(FaceSurface::Cylinder { origin, axis: a, radius }) => Some((origin, a.vec(), radius)),
                Some(FaceSurface::Cone { apex, axis: a, .. }) => Some((apex, a.vec(), f64::NAN)),
                _ => None,
            };
            if let Some((origin, dir, radius)) = line {
                let turn = turn_slices(&boundary(b, f), origin, dir);
                let same = |r: &Round| {
                    let along = r.dir.dot(dir).abs() >= 1.0 - 1e-9;
                    let d = origin - r.origin;
                    let off = (d - r.dir * d.dot(r.dir)).length();
                    let radius_same = (r.radius.is_nan() && radius.is_nan()) || (r.radius - radius).abs() <= 1e-6;
                    along && off <= 1e-6 && radius_same
                };
                match rounds.iter_mut().find(|r| same(r)) {
                    Some(r) => {
                        r.turn |= turn;
                        r.faces.push(found.len());
                    }
                    None => rounds.push(Round { origin, dir, radius, turn, faces: vec![found.len()] }),
                }
            }
            found.push((f, m));
        }
        let mut hole = vec![false; found.len()];
        for r in &rounds {
            if r.turn == FULL_TURN {
                for &i in &r.faces {
                    if let Some(h) = hole.get_mut(i) {
                        *h = true;
                    }
                }
            }
        }
        for ((f, m), is_hole) in found.iter().zip(hole) {
            put(if is_hole { &mut holes } else { &mut sizes }, &b.name, *f, m);
        }
        match machinability_body::analyse(&b.body, &[arr(axis)], 0.0, 0.0) {
            Ok(r) => {
                sharp_corners.extend(r.corners.iter().map(|c| SharpCorner { body: b.name.clone(), edge: c.edge, at: c.at, length_mm: c.length }));
            }
            Err(e) => {
                sharp_corners_checked = false;
                unchecked.push(Unchecked { body: b.name.clone(), face: None, why: format!("sharp corners: {e}") });
            }
        }
    }
    let sizes: Vec<RadiusSize> = sizes.into_values().take(keep).collect();
    MinRadius {
        bodies: bodies.iter().map(|b| b.name.clone()).collect(),
        minimum: sizes.first().cloned(),
        sizes,
        smallest_hole: holes.into_values().next(),
        tool_axis: arr(axis),
        sharp_corners,
        sharp_corners_checked,
        faces_measured,
        points_measured,
        unchecked,
    }
}

/// Concave faces on one axis line with one radius (a cone's radius is `NAN`: cones on one line
/// are one), and the slices of a turn round it they cover together.
struct Round {
    origin: Vec3,
    dir: Vec3,
    radius: f64,
    turn: u32,
    /// Indices into the body's measured faces.
    faces: Vec<usize>,
}

/// Every slice of [`TURN_SLICES`] covered.
const FULL_TURN: u32 = (1 << TURN_SLICES) - 1;

/// The points face `f`'s edges are sampled at, on the exact edge curves.
fn boundary(b: &ModelBody, f: usize) -> Vec<Vec3> {
    b.body.face_edge_polylines(f).into_iter().flatten().collect()
}

/// Where on face `f` to read its curvature, all on the exact geometry: its edges' samples, and
/// for a face whose curvature changes inside it (a spline, a blend, a torus), a grid over its
/// surface's parameters kept where the face holds the point. A cylinder or a sphere is the same
/// everywhere: one point.
fn samples(b: &ModelBody, q: &solidcraft_kernel::query::Query<'_>, f: usize, one_point: bool, accept: f64) -> Vec<Vec3> {
    let mut points = boundary(b, f);
    if one_point {
        points.truncate(1);
        return points;
    }
    let Some(exact) = b.body.face_exact(f) else { return points };
    let Ok(eval) = solidcraft_geom::brep::eval::SurfaceEval::new(exact.form.as_ref().unwrap_or(&exact.surface)) else { return points };
    let [Some((u0, u1)), Some((v0, v1))] = eval.domain().range else { return points };
    if !(u0.is_finite() && u1.is_finite() && v0.is_finite() && v1.is_finite()) {
        return points;
    }
    let step = |a: f64, z: f64, i: usize| a + (z - a) * (i as f64 + 0.5) / GRID as f64;
    for i in 0..GRID {
        for j in 0..GRID {
            if let Some(p) = eval.point([step(u0, u1, i), step(v0, v1, j)])
                && q.face_contains(f, p, accept)
            {
                points.push(p);
            }
        }
    }
    points
}

/// Points per side of the parameter grid a curved face is read on.
const GRID: usize = 12;

/// The slices of a turn round the line through `origin` along `axis` that `points` fall in.
fn turn_slices(points: &[Vec3], origin: Vec3, axis: Vec3) -> u32 {
    let Some(a) = axis.normalized() else { return 0 };
    let Some(u) = (if a.x.abs() < 0.9 { Vec3::X } else { Vec3::Y }).cross(a).normalized() else { return 0 };
    let w = a.cross(u);
    let mut filled = 0u32;
    // Consecutive edge samples on a circle can sit more than a slice apart: the slices between
    // two neighbors are covered too, the short way round.
    let mut last: Option<f64> = None;
    for &p in points {
        let d = p - origin;
        let (x, y) = (d.dot(u), d.dot(w));
        if x.hypot(y) <= f64::EPSILON {
            continue;
        }
        let turn = (y.atan2(x) / std::f64::consts::TAU).rem_euclid(1.0);
        filled |= slice_bit(turn);
        if let Some(prev) = last {
            let mut gap = turn - prev;
            if gap > 0.5 {
                gap -= 1.0;
            } else if gap < -0.5 {
                gap += 1.0;
            }
            if gap.abs() < 0.25 {
                let n = (gap.abs() * TURN_SLICES as f64).ceil() as usize;
                for k in 1..n {
                    filled |= slice_bit((prev + gap * k as f64 / n as f64).rem_euclid(1.0));
                }
            }
        }
        last = Some(turn);
    }
    filled
}

fn slice_bit(turn: f64) -> u32 {
    let i = ((turn * TURN_SLICES as f64) as usize).min(TURN_SLICES - 1);
    1 << i
}

fn accessibility(s: &mut Session, p: &Value) -> Result<Value> {
    let cmd = ACCESSIBILITY_COMMAND;
    let raw = if p.is_null() { serde_json::json!({}) } else { p.clone() };
    let params: AccessibilityParams = crate::schema::read(cmd, &raw)?;
    let direction = match params.setup.as_deref() {
        Some(id) => {
            let su = s.doc.manufacture.setup(id).ok_or_else(|| bad(cmd, format!("no setup {id:?}")))?;
            let z = su.wcs.z_axis;
            Vec3::new(z[0], z[1], z[2]).normalized().ok_or_else(|| bad(cmd, "the setup's tool axis has no direction"))?
        }
        None => Vec3::Z,
    };
    let on = super::surface_analysis::turn_on(s, &serde_json::json!({"clear": params.clear}), SurfaceAnalysis::Access { dir: direction }).is_some();
    serde_json::to_value(Accessibility { on, direction: arr(direction) }).map_err(|e| bad(cmd, e.to_string()))
}

#[cfg(test)]
#[path = "manufacture_inspect_tests.rs"]
mod tests;
