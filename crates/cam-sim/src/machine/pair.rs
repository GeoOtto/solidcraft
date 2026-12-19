//! Step 5 of the machine simulation plan: how a pair of bodies is checked.
//!
//! - [`gap`] gives a **certified lower bound** on the distance between two convex bodies. A
//!   separating direction `u` proves `min over A − B of u·y` is a lower bound on the distance;
//!   the search only ever makes that bound tighter, so a bound it returns early (budget spent) is
//!   still a true lower bound. Never a sampled or mesh distance.
//! - [`chain_displacement`] bounds how far any point of a body moves while the axes carrying it
//!   move: a linear axis moves every point by its travel, a rotary by the angle times the point's
//!   distance from that axis (its lever arm), summed along the chain.
//! - [`certify_sweep`] proves a step between two samples clear when the gap at its start exceeds
//!   both bodies' displacement plus the margin (`g0 > d_A + d_B + margin`), halving the step where
//!   it cannot, down to a resolution. A step it cannot prove clear is reported as a contact: the
//!   safe side, never a silent pass.
//!
//! Every shape here is exact or a superset of the real one (a sphere zone of a tool is held in its
//! band's cylinder), so every bound errs toward reporting a collision.

use cad_geom::det::DetMath;
use solidcraft_cam_model::{Primitive, Vec3};
use thiserror::Error;

use crate::cutter::{Cutter, Piece};
use crate::kinematics::RigidPose;

/// A shape refused for the pair checks.
#[derive(Debug, Error, Clone, PartialEq)]
pub enum PairError {
    #[error("machine shape: {0}")]
    Shape(String),
    #[error("sweep: {0}")]
    Sweep(String),
}

/// A convex shape in its own frame (mm). Made only through its checked constructors, so every
/// axis is unit and every length a length.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Convex(Shape);

#[derive(Clone, Copy, Debug, PartialEq)]
enum Shape {
    /// An axis-aligned box.
    Box { min: Vec3, max: Vec3 },
    /// A cone frustum (a cylinder when `r0 == r1`): radius `r0` at `base`, `r1` at
    /// `base + axis · height`; `axis` is unit.
    Frustum { base: Vec3, axis: Vec3, r0: f64, r1: f64, height: f64 },
}

/// A convex shape placed in machine coordinates. The pose must be rigid (a rotation and a
/// shift), as [`crate::MachineKinematics::body_transforms`] gives it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placed {
    pub shape: Convex,
    pub pose: RigidPose,
}

/// A certified lower bound on a distance, and a distance actually reached (an upper bound). A
/// `lower` at or below zero means the bodies may touch or overlap.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Gap {
    pub lower: f64,
    pub upper: f64,
}

fn finite3(v: Vec3) -> bool {
    v.iter().all(|x| x.is_finite())
}
fn add(a: Vec3, b: Vec3) -> Vec3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
fn sub(a: Vec3, b: Vec3) -> Vec3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn scale(a: Vec3, s: f64) -> Vec3 {
    [a[0] * s, a[1] * s, a[2] * s]
}
fn dot(a: Vec3, b: Vec3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn cross(a: Vec3, b: Vec3) -> Vec3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
fn norm(a: Vec3) -> f64 {
    dot(a, a).sqrt()
}
fn neg(a: Vec3) -> Vec3 {
    [-a[0], -a[1], -a[2]]
}

fn unit(axis: Vec3, what: &str) -> Result<Vec3, PairError> {
    let n = norm(axis);
    if !(n.is_finite() && n > 1e-12) {
        return Err(PairError::Shape(format!("{what} has no direction")));
    }
    Ok(scale(axis, 1.0 / n))
}

fn length(x: f64, what: &str) -> Result<f64, PairError> {
    if x.is_finite() && x >= 0.0 { Ok(x) } else { Err(PairError::Shape(format!("{what} of {x} mm is not a length"))) }
}

impl Convex {
    /// The model's primitive as a checked convex shape.
    ///
    /// # Errors
    /// A coordinate that is not finite, a box whose `min` is above its `max`, a negative radius or
    /// height, or an axis with no direction.
    pub fn from_primitive(p: &Primitive) -> Result<Convex, PairError> {
        match *p {
            Primitive::Box { min, max } => {
                if !(finite3(min) && finite3(max)) || (0..3).any(|i| min[i] > max[i]) {
                    return Err(PairError::Shape(format!("box {min:?}..{max:?} is not a box")));
                }
                Ok(Convex(Shape::Box { min, max }))
            }
            Primitive::Cylinder { base, axis, radius, height } => Convex::frustum(base, axis, radius, radius, height),
            Primitive::Frustum { base, axis, r0, r1, height } => Convex::frustum(base, axis, r0, r1, height),
        }
    }

    fn frustum(base: Vec3, axis: Vec3, r0: f64, r1: f64, height: f64) -> Result<Convex, PairError> {
        if !finite3(base) {
            return Err(PairError::Shape("a base that is not a point".to_owned()));
        }
        Ok(Convex(Shape::Frustum {
            base,
            axis: unit(axis, "an axis")?,
            r0: length(r0, "a radius")?,
            r1: length(r1, "a radius")?,
            height: length(height, "a height")?,
        }))
    }

    /// An axis-aligned box, checked as [`Convex::from_primitive`] checks one.
    ///
    /// # Errors
    /// As [`Convex::from_primitive`].
    pub fn cuboid(min: Vec3, max: Vec3) -> Result<Convex, PairError> {
        Convex::from_primitive(&Primitive::Box { min, max })
    }

    /// The most a support value can be over-stated where a disc's centre stands in for its rim
    /// (a direction within 1e-9 of the axis): the radius times 1e-9.
    fn axial_slack(&self) -> f64 {
        match self.0 {
            Shape::Box { .. } => 0.0,
            Shape::Frustum { r0, r1, .. } => 1e-9 * r0.max(r1),
        }
    }

    /// The point of the shape farthest along `d` (its own frame).
    fn support(&self, d: Vec3) -> Vec3 {
        match self.0 {
            Shape::Box { min, max } => {
                [if d[0] >= 0.0 { max[0] } else { min[0] }, if d[1] >= 0.0 { max[1] } else { min[1] }, if d[2] >= 0.0 { max[2] } else { min[2] }]
            }
            Shape::Frustum { base, axis, r0, r1, height } => {
                // The direction across the axis, kept only when it is not rounding noise: when `d`
                // is (nearly) along the axis every rim point ties, and the disc's centre is one.
                // A noise direction would not be across the axis, and its rim point would lie off
                // the shape (a support outside it breaks the lower bound).
                let across = sub(d, scale(axis, dot(d, axis)));
                let n = norm(across);
                let u = if n > 1e-9 * norm(d) {
                    let u = scale(across, 1.0 / n);
                    let u = sub(u, scale(axis, dot(u, axis)));
                    scale(u, 1.0 / norm(u))
                } else {
                    [0.0; 3]
                };
                let c0 = add(base, scale(u, r0));
                let c1 = add(add(base, scale(axis, height)), scale(u, r1));
                if dot(d, c1) >= dot(d, c0) { c1 } else { c0 }
            }
        }
    }

    /// A sphere holding the whole shape: centre and radius, own frame.
    #[must_use]
    pub fn bounding(&self) -> (Vec3, f64) {
        match self.0 {
            Shape::Box { min, max } => (scale(add(min, max), 0.5), norm(sub(max, min)) * 0.5),
            Shape::Frustum { base, axis, r0, r1, height } => (add(base, scale(axis, height * 0.5)), (height * 0.5).det_hypot(r0.max(r1))),
        }
    }
}

fn apply(pose: &RigidPose, p: Vec3) -> Vec3 {
    let r = &pose.rotation;
    [dot(r[0], p) + pose.origin[0], dot(r[1], p) + pose.origin[1], dot(r[2], p) + pose.origin[2]]
}

fn apply_transpose(pose: &RigidPose, d: Vec3) -> Vec3 {
    let r = &pose.rotation;
    [
        r[0][0] * d[0] + r[1][0] * d[1] + r[2][0] * d[2],
        r[0][1] * d[0] + r[1][1] * d[1] + r[2][1] * d[2],
        r[0][2] * d[0] + r[1][2] * d[1] + r[2][2] * d[2],
    ]
}

impl Placed {
    fn support(&self, d: Vec3) -> Vec3 {
        apply(&self.pose, self.shape.support(apply_transpose(&self.pose, d)))
    }
}

/// A sphere holding a placed shape, in machine coordinates.
#[must_use]
pub fn bounding_sphere(p: &Placed) -> (Vec3, f64) {
    let (c, r) = p.shape.bounding();
    (apply(&p.pose, c), r)
}

/// The point of the triangle `a b c` nearest the origin (Ericson, Real-Time Collision Detection,
/// 5.1.5, with the query point at the origin).
fn nearest_on_triangle(a: Vec3, b: Vec3, c: Vec3) -> Vec3 {
    let ab = sub(b, a);
    let ac = sub(c, a);
    let ap = neg(a);
    let d1 = dot(ab, ap);
    let d2 = dot(ac, ap);
    if d1 <= 0.0 && d2 <= 0.0 {
        return a;
    }
    let bp = neg(b);
    let d3 = dot(ab, bp);
    let d4 = dot(ac, bp);
    if d3 >= 0.0 && d4 <= d3 {
        return b;
    }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
        return nearest_on_segment(a, b);
    }
    let cp = neg(c);
    let d5 = dot(ab, cp);
    let d6 = dot(ac, cp);
    if d6 >= 0.0 && d5 <= d6 {
        return c;
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        return nearest_on_segment(a, c);
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && (d4 - d3) >= 0.0 && (d5 - d6) >= 0.0 {
        return nearest_on_segment(b, c);
    }
    let denom = va + vb + vc;
    let (v, w) = (vb / denom, vc / denom);
    if v.is_finite() && w.is_finite() && v >= 0.0 && w >= 0.0 && v + w <= 1.0 {
        return add(a, add(scale(ab, v), scale(ac, w)));
    }
    // A flat or nearly flat triangle, where the division is not to be trusted: its nearest point
    // is on one of its sides, each found safely. Whatever is returned is a point of the triangle.
    [nearest_on_segment(a, b), nearest_on_segment(b, c), nearest_on_segment(a, c)]
        .into_iter()
        .fold(a, |m, p| if dot(p, p) < dot(m, m) { p } else { m })
}

/// The point of the segment `a b` nearest the origin.
fn nearest_on_segment(a: Vec3, b: Vec3) -> Vec3 {
    let ab = sub(b, a);
    let len2 = dot(ab, ab);
    if !(len2 > 0.0) {
        return a;
    }
    let t = (-dot(a, ab) / len2).clamp(0.0, 1.0);
    if t.is_finite() { add(a, scale(ab, t)) } else { a }
}

/// Taken off every lower bound for floating-point rounding, mm.
const ROUNDING: f64 = 1e-7;

/// A certified lower bound on the distance between two placed convex shapes, searched until the
/// bound is within `tol` of a distance actually reached or `budget` support steps are spent.
#[must_use]
pub fn gap(a: &Placed, b: &Placed, tol: f64, budget: usize) -> Gap {
    // Points of the difference body A − B; the distance is the nearest of them to the origin.
    let support = |d: Vec3| sub(a.support(d), b.support(neg(d)));
    let (ca, _) = bounding_sphere(a);
    let (cb, _) = bounding_sphere(b);
    let mut x = support(sub(cb, ca));
    // The last two support points: with x and a new one, the corners of up to four triangles of
    // A − B, enough to settle onto a face of it.
    let (mut p1, mut p2) = (x, x);
    let mut lower = f64::NEG_INFINITY;
    let slack = ROUNDING + a.shape.axial_slack() + b.shape.axial_slack();
    for _ in 0..budget.max(1) {
        let upper = norm(x);
        if !(upper > 1e-12) {
            // The origin is (within rounding) in A − B: touching or overlapping.
            return Gap { lower: if lower.is_finite() { lower.min(0.0) } else { 0.0 }, upper: 0.0 };
        }
        let u = scale(x, 1.0 / upper);
        let s = support(neg(u));
        // Every point y of A − B has u·y ≥ u·s, so |y| ≥ u·s; less a hair for rounding and for a
        // disc's centre standing in for its rim when `u` is within 1e-9 of its axis.
        lower = lower.max(dot(u, s) - slack);
        if upper - lower <= tol {
            return Gap { lower, upper };
        }
        // x, s and the last support points are all in A − B, so is every triangle of them.
        let next = [nearest_on_triangle(x, s, p1), nearest_on_triangle(x, s, p2), nearest_on_triangle(s, p1, p2), nearest_on_triangle(x, p1, p2)]
            .into_iter()
            .fold(x, |m, q| if dot(q, q) < dot(m, m) { q } else { m });
        p2 = p1;
        p1 = s;
        if dot(next, next) >= dot(x, x) {
            break;
        }
        x = next;
    }
    Gap { lower: lower.min(norm(x)), upper: norm(x) }
}

/// The least certified lower bound over every pair of shapes of two bodies.
#[must_use]
pub fn gap_between(a: &[Placed], b: &[Placed], tol: f64, budget: usize) -> f64 {
    let mut least = f64::INFINITY;
    for pa in a {
        for pb in b {
            let (ca, ra) = bounding_sphere(pa);
            let (cb, rb) = bounding_sphere(pb);
            // A pair whose spheres are already farther apart than the best so far cannot lower it.
            if norm(sub(ca, cb)) - ra - rb >= least {
                continue;
            }
            least = least.min(gap(pa, pb, tol, budget).lower);
        }
    }
    least
}

/// The tool, shank and holder as convex shapes in machine coordinates, tip at `tip`, pointing
/// along unit `axis` (tip to shank). A sphere zone is held in its band's cylinder, a superset.
///
/// # Errors
/// A tip or axis that is not usable.
pub fn cutter_convexes(cutter: &Cutter, tip: Vec3, axis: Vec3) -> Result<Vec<Placed>, PairError> {
    if !finite3(tip) {
        return Err(PairError::Shape("a tool tip that is not a point".to_owned()));
    }
    let axis = unit(axis, "the tool axis")?;
    let mut out = Vec::with_capacity(cutter.pieces().len());
    for &(_, piece) in cutter.pieces() {
        let (h0, h1, r0, r1) = match piece {
            Piece::Frustum { h0, h1, r0, r1 } => (h0, h1, r0, r1),
            Piece::Sphere { hc, radius, h0, h1 } => {
                let at = |h: f64| (radius * radius - (h - hc) * (h - hc)).max(0.0).sqrt();
                let r = if (h0..=h1).contains(&hc) { radius } else { at(h0).max(at(h1)) };
                (h0, h1, r, r)
            }
        };
        if h1 > h0 {
            out.push(Placed { shape: Convex::frustum(add(tip, scale(axis, h0)), axis, r0, r1, h1 - h0)?, pose: RigidPose::IDENTITY });
        }
    }
    Ok(out)
}

/// One axis carrying a body, for [`chain_displacement`]. Positions are in machine coordinates with
/// every axis outside this one at zero.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ChainAxis {
    /// Moves the body by `value · direction` (pass the reversed direction for an axis that moves
    /// the table, which carries the part the other way).
    Linear { direction: Vec3, start: f64, end: f64 },
    /// Turns the body right-handed about the line through `pivot` along unit `direction` by
    /// `value` radians.
    Rotary { pivot: Vec3, direction: Vec3, start: f64, end: f64 },
}

fn rotate_about(p: Vec3, pivot: Vec3, k: Vec3, angle: f64) -> Vec3 {
    // Rodrigues: v cosθ + (k × v) sinθ + k (k·v)(1 − cosθ).
    let v = sub(p, pivot);
    let (s, c) = angle.det_sin_cos();
    add(pivot, add(add(scale(v, c), scale(cross(k, v), s)), scale(k, dot(k, v) * (1.0 - c))))
}

fn distance_to_line(p: Vec3, pivot: Vec3, k: Vec3) -> f64 {
    norm(cross(sub(p, pivot), k))
}

/// The farthest any point of a body moves while every axis in `chain` (machine base first, the
/// axis nearest the body last) runs anywhere between its start and end values, the others held.
///
/// `body` is spheres holding the body, placed with every axis at zero. For each axis, innermost
/// first: a linear axis adds its travel, a rotary adds the angle times the farthest the body
/// reaches from that axis, measured with the axes inside it at their start values. The sum bounds
/// every point's movement (each axis's change moves a point by at most that, and the axes outside
/// it are rigid motions that keep distances), whatever order the axes run in, so it covers a
/// per-axis rapid over the whole box of joint values too.
///
/// # Errors
/// A value or position that is not finite, or an axis with no direction.
pub fn chain_displacement(body: &[(Vec3, f64)], chain: &[ChainAxis]) -> Result<f64, PairError> {
    let mut spheres = body.to_vec();
    if spheres.iter().any(|&(c, r)| !(finite3(c) && r.is_finite() && r >= 0.0)) {
        return Err(PairError::Sweep("a body sphere that is not a sphere".to_owned()));
    }
    let mut total = 0.0;
    for axis in chain.iter().rev() {
        match *axis {
            ChainAxis::Linear { direction, start, end } => {
                if !(start.is_finite() && end.is_finite() && finite3(direction)) {
                    return Err(PairError::Sweep("a linear axis value that is not a number".to_owned()));
                }
                total += (end - start).abs() * norm(direction);
                for s in &mut spheres {
                    s.0 = add(s.0, scale(direction, start));
                }
            }
            ChainAxis::Rotary { pivot, direction, start, end } => {
                if !(start.is_finite() && end.is_finite() && finite3(pivot)) {
                    return Err(PairError::Sweep("a rotary axis value that is not a number".to_owned()));
                }
                let k = unit(direction, "a rotary axis").map_err(|e| PairError::Sweep(e.to_string()))?;
                let reach = spheres.iter().map(|&(c, r)| distance_to_line(c, pivot, k) + r).fold(0.0, f64::max);
                total += (end - start).abs() * reach;
                for s in &mut spheres {
                    s.0 = rotate_about(s.0, pivot, k, start);
                }
            }
        }
    }
    Ok(total)
}

/// The sweep certificate: a step is clear when the certified gap at its start exceeds the
/// displacement of both bodies over the step plus the margin.
#[must_use]
pub fn step_is_clear(gap_at_start: f64, displacement_a: f64, displacement_b: f64, margin: f64) -> bool {
    gap_at_start > displacement_a + displacement_b + margin
}

/// What [`certify_sweep`] found.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SweepOutcome {
    /// Proved clear over the whole step.
    Clear { evaluations: usize },
    /// Not proved clear: at parameter `t` the certified gap was `lower` (at or below the margin), or
    /// the step could not be proved within the resolution or the budget (`resolved` false; the
    /// safe side, a contact to report).
    Contact { t: f64, lower: f64, resolved: bool, evaluations: usize },
}

/// Proves a step `t` in `[0, 1]` clear, halving it where the certificate fails, down to steps of
/// `min_dt`, with at most `budget` gap evaluations. `gap_at(t)` is a certified lower bound on the
/// gap at `t`; `displacement(t0, t1)` bounds how far the two bodies together move between `t0`
/// and `t1`. The first contact in `t` order is returned.
///
/// # Errors
/// A `min_dt` or `margin` that is not usable, or an error from `gap_at` or `displacement`.
pub fn certify_sweep(
    mut gap_at: impl FnMut(f64) -> Result<f64, PairError>,
    mut displacement: impl FnMut(f64, f64) -> Result<f64, PairError>,
    margin: f64,
    min_dt: f64,
    budget: usize,
) -> Result<SweepOutcome, PairError> {
    if !(min_dt.is_finite() && min_dt > 0.0 && margin.is_finite()) {
        return Err(PairError::Sweep(format!("a resolution of {min_dt} or margin of {margin} is not usable")));
    }
    let mut evaluations = 1;
    let g = gap_at(0.0)?;
    // Intervals still to prove, the earliest on top, each with the gap at its start.
    let mut open: Vec<(f64, f64, f64)> = vec![(0.0, 1.0, g)];
    while let Some((t0, t1, g0)) = open.pop() {
        if !(g0 > margin) {
            return Ok(SweepOutcome::Contact { t: t0, lower: g0, resolved: true, evaluations });
        }
        let d = displacement(t0, t1)?;
        if step_is_clear(g0, d, 0.0, margin) {
            continue;
        }
        if t1 - t0 <= min_dt || evaluations >= budget {
            return Ok(SweepOutcome::Contact { t: t0, lower: g0 - d, resolved: false, evaluations });
        }
        let m = 0.5 * (t0 + t1);
        let gm = gap_at(m)?;
        evaluations += 1;
        open.push((m, t1, gm));
        open.push((t0, m, g0));
    }
    Ok(SweepOutcome::Clear { evaluations })
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOL: f64 = 1e-6;
    const BUDGET: usize = 200;

    fn placed(p: Primitive) -> Placed {
        Placed { shape: Convex::from_primitive(&p).unwrap(), pose: RigidPose::IDENTITY }
    }
    fn cube(min: Vec3, size: f64) -> Placed {
        placed(Primitive::Box { min, max: add(min, [size; 3]) })
    }
    /// A certified bound: never above the truth, and within the tolerance of it.
    fn assert_bound(g: Gap, truth: f64) {
        assert!(g.lower <= truth + 1e-9, "lower {} above the true {truth}", g.lower);
        assert!(g.lower >= truth - 1e-4, "lower {} far below the true {truth}", g.lower);
        assert!(g.upper >= truth - 1e-9, "upper {} below the true {truth}", g.upper);
    }

    #[test]
    fn box_to_box_gap_is_the_face_gap_and_the_corner_gap() {
        // Face to face: 5 apart in X.
        assert_bound(gap(&cube([0.0; 3], 10.0), &cube([15.0, 2.0, 3.0], 10.0), TOL, BUDGET), 5.0);
        // Corner to corner: (3, 4, 12) apart, 13.
        assert_bound(gap(&cube([0.0; 3], 10.0), &cube([13.0, 14.0, 22.0], 10.0), TOL, BUDGET), 13.0);
    }

    #[test]
    fn cylinder_and_cone_gaps_match_closed_form() {
        let cyl = placed(Primitive::Cylinder { base: [0.0; 3], axis: [0.0, 0.0, 1.0], radius: 10.0, height: 50.0 });
        // A box beside it, 15 from the axis: 5.
        assert_bound(gap(&cyl, &placed(Primitive::Box { min: [15.0, -5.0, 10.0], max: [30.0, 5.0, 20.0] }), TOL, BUDGET), 5.0);
        // Two crossing cylinders, axes along X at z 0 and along Y at z 30, radius 5 each: 20.
        let along_x = placed(Primitive::Cylinder { base: [-50.0, 0.0, 0.0], axis: [1.0, 0.0, 0.0], radius: 5.0, height: 100.0 });
        let along_y = placed(Primitive::Cylinder { base: [0.0, -50.0, 30.0], axis: [0.0, 1.0, 0.0], radius: 5.0, height: 100.0 });
        assert_bound(gap(&along_x, &along_y, TOL, BUDGET), 20.0);
        // A cone, radius 10 at z 0 down to 0 at z 10 (45°), and a point-like small box at (20, 0, 0)
        // level with its rim: 10 from the rim.
        let cone = placed(Primitive::Frustum { base: [0.0; 3], axis: [0.0, 0.0, 1.0], r0: 10.0, r1: 0.0, height: 10.0 });
        assert_bound(gap(&cone, &placed(Primitive::Box { min: [20.0, 0.0, 0.0], max: [20.0, 0.0, 0.0] }), TOL, BUDGET), 10.0);
        // The same point above the slant: (10, 0, 10) is √50 from the slant line x + z = 10.
        assert_bound(gap(&cone, &placed(Primitive::Box { min: [10.0, 0.0, 10.0], max: [10.0, 0.0, 10.0] }), TOL, BUDGET), 50f64.sqrt());
    }

    #[test]
    fn a_rotated_box_is_measured_in_its_pose() {
        // A 10 cube centred on the origin, turned 45° about Z: its corner reaches √50 along X.
        let (s, c) = std::f64::consts::FRAC_PI_4.det_sin_cos();
        let turned = Placed {
            shape: Convex(Shape::Box { min: [-5.0; 3], max: [5.0; 3] }),
            pose: RigidPose { origin: [0.0; 3], rotation: [[c, -s, 0.0], [s, c, 0.0], [0.0, 0.0, 1.0]] },
        };
        let wall = placed(Primitive::Box { min: [20.0, -50.0, -50.0], max: [30.0, 50.0, 50.0] });
        assert_bound(gap(&turned, &wall, TOL, BUDGET), 20.0 - 50f64.sqrt());
    }

    #[test]
    fn overlapping_bodies_are_never_called_clear() {
        let g = gap(&cube([0.0; 3], 10.0), &cube([9.0, 9.0, 9.0], 10.0), TOL, BUDGET);
        assert!(g.lower <= 0.0, "{g:?}");
        // Even with almost no search, a bound is a bound.
        for budget in 1..6 {
            let g = gap(&cube([0.0; 3], 10.0), &cube([15.0, 2.0, 3.0], 10.0), TOL, budget);
            assert!(g.lower <= 5.0 + 1e-9, "budget {budget}: {g:?}");
        }
    }

    #[test]
    fn hostile_shapes_are_refused() {
        for p in [
            Primitive::Box { min: [1.0, 0.0, 0.0], max: [0.0, 1.0, 1.0] },
            Primitive::Box { min: [f64::NAN, 0.0, 0.0], max: [1.0; 3] },
            Primitive::Cylinder { base: [0.0; 3], axis: [0.0; 3], radius: 1.0, height: 1.0 },
            Primitive::Cylinder { base: [0.0; 3], axis: [0.0, 0.0, 1.0], radius: -1.0, height: 1.0 },
            Primitive::Frustum { base: [0.0; 3], axis: [0.0, 0.0, 1.0], r0: 1.0, r1: 1.0, height: f64::INFINITY },
        ] {
            assert!(Convex::from_primitive(&p).is_err(), "{p:?}");
        }
        assert!(chain_displacement(&[([0.0; 3], 1.0)], &[ChainAxis::Linear { direction: [1.0, 0.0, 0.0], start: f64::NAN, end: 0.0 }]).is_err());
        assert!(certify_sweep(|_| Ok(1.0), |_, _| Ok(0.0), 0.0, 0.0, 10).is_err());
    }

    #[test]
    fn displacement_counts_each_rotarys_lever_arm() {
        // A point 200 from the C axis (vertical through the origin): turning C by 0.01 moves it by
        // a chord of 2·200·sin(0.005), which the bound must cover; the bound is 200·0.01.
        let body = [([200.0, 0.0, 0.0], 0.0)];
        let c = ChainAxis::Rotary { pivot: [0.0; 3], direction: [0.0, 0.0, -1.0], start: 0.0, end: 0.01 };
        let d = chain_displacement(&body, &[c]).unwrap();
        assert!((d - 2.0).abs() < 1e-12 && d >= 400.0 * 0.005f64.det_sin(), "{d}");
        // On a trunnion: B (about −Y through z = −100) carries C. With C at 90°, the point sits at
        // (0, −200, 0) (C turns clockwise from above), 100 from B's line; a B step of 0.02 adds
        // 0.02·√(100² + 0²) — the Y offset is along B's line and adds nothing.
        let b = ChainAxis::Rotary { pivot: [0.0, 0.0, -100.0], direction: [0.0, -1.0, 0.0], start: 0.0, end: 0.02 };
        let c90 =
            ChainAxis::Rotary { pivot: [0.0; 3], direction: [0.0, 0.0, -1.0], start: std::f64::consts::FRAC_PI_2, end: std::f64::consts::FRAC_PI_2 };
        let d = chain_displacement(&body, &[b, c90]).unwrap();
        assert!((d - 2.0).abs() < 1e-9, "{d}");
        // A linear axis adds its travel whatever the body.
        let x = ChainAxis::Linear { direction: [-1.0, 0.0, 0.0], start: 10.0, end: 13.0 };
        assert!((chain_displacement(&body, &[x, b, c90]).unwrap() - 5.0).abs() < 1e-9);
    }

    /// Built to trip a check that only looks at samples: a block moves 100 mm in one step past a
    /// 1 mm plate that sits between the two sample positions. Both ends are clear; the sweep is not.
    #[test]
    fn a_fast_move_past_a_thin_plate_between_samples_is_caught() {
        let plate = placed(Primitive::Box { min: [49.5, -50.0, -50.0], max: [50.5, 50.0, 50.0] });
        let block_at = |t: f64| cube([-5.0 + 100.0 * t, -5.0, -5.0], 10.0);
        let ends = [gap(&block_at(0.0), &plate, TOL, BUDGET).lower, gap(&block_at(1.0), &plate, TOL, BUDGET).lower];
        assert!(ends.iter().all(|&g| g > 30.0), "both samples clear: {ends:?}");
        let out = certify_sweep(|t| Ok(gap(&block_at(t), &plate, TOL, BUDGET).lower), |t0, t1| Ok(100.0 * (t1 - t0)), 0.0, 1e-4, 10_000);
        match out {
            Ok(SweepOutcome::Contact { t, .. }) => assert!((0.39..=0.6).contains(&t), "contact at t {t}"),
            other => panic!("a move through the plate was passed: {other:?}"),
        }
        // Raised clear of the plate's top, the same move is proved clear.
        let high = |t: f64| cube([-5.0 + 100.0 * t, -5.0, 60.0], 10.0);
        let out = certify_sweep(|t| Ok(gap(&high(t), &plate, TOL, BUDGET).lower), |t0, t1| Ok(100.0 * (t1 - t0)), 0.0, 1e-4, 10_000);
        assert!(matches!(out, Ok(SweepOutcome::Clear { .. })), "{out:?}");
    }

    /// Built to trip a check that leaves out the lever arm: a block 300 from the C axis turns
    /// 0.2 rad (60 mm along its arc) past a post that both end positions clear.
    #[test]
    fn a_small_turn_far_from_the_axis_into_a_post_is_caught() {
        let post = placed(Primitive::Cylinder {
            base: [300.0 * 0.1f64.det_cos(), -300.0 * 0.1f64.det_sin(), -20.0],
            axis: [0.0, 0.0, 1.0],
            radius: 3.0,
            height: 40.0,
        });
        let body_at = |angle: f64| {
            // C turns clockwise from above, about (0, 0, −1).
            let (s, c) = angle.det_sin_cos();
            Placed {
                shape: Convex(Shape::Box { min: [295.0, -5.0, -5.0], max: [305.0, 5.0, 5.0] }),
                pose: RigidPose { origin: [0.0; 3], rotation: [[c, s, 0.0], [-s, c, 0.0], [0.0, 0.0, 1.0]] },
            }
        };
        let spheres = |_: f64| vec![Convex(Shape::Box { min: [295.0, -5.0, -5.0], max: [305.0, 5.0, 5.0] }).bounding()];
        let ends = [gap(&body_at(0.0), &post, TOL, BUDGET).lower, gap(&body_at(0.2), &post, TOL, BUDGET).lower];
        assert!(ends.iter().all(|&g| g > 15.0), "both samples clear: {ends:?}");
        let out = certify_sweep(
            |t| Ok(gap(&body_at(0.2 * t), &post, TOL, BUDGET).lower),
            |t0, t1| {
                chain_displacement(
                    &spheres(t0),
                    &[ChainAxis::Rotary { pivot: [0.0; 3], direction: [0.0, 0.0, -1.0], start: 0.2 * t0, end: 0.2 * t1 }],
                )
            },
            0.0,
            1e-4,
            10_000,
        );
        match out {
            Ok(SweepOutcome::Contact { t, .. }) => assert!((0.3..=0.7).contains(&t), "contact at t {t}"),
            other => panic!("a turn into the post was passed: {other:?}"),
        }
    }

    #[test]
    fn a_ball_tool_is_held_by_its_convexes() {
        // A ⌀10 ball end mill, flutes 30, stick-out 40.
        let tool = crate::tests::tool(solidcraft_cam_model::ToolKind::BallEndMill, 10.0, 5.0, 30.0, 40.0, 10.0);
        let cutter = Cutter::from_tool(&tool).unwrap();
        let parts = cutter_convexes(&cutter, [0.0, 0.0, 100.0], [0.0, 0.0, 1.0]).unwrap();
        assert!(!parts.is_empty());
        // A floor 1 below the tip is 1 away; one 1 above the tip overlaps.
        let floor = |z: f64| placed(Primitive::Box { min: [-50.0, -50.0, z - 10.0], max: [50.0, 50.0, z] });
        assert!((gap_between(&parts, &[floor(99.0)], TOL, BUDGET) - 1.0).abs() < 1e-4);
        assert!(gap_between(&parts, &[floor(101.0)], TOL, BUDGET) <= 0.0);
        // Beside a wall 2 from the ball's side at its equator: the band cylinder holds the ball,
        // so the bound is never above the true 2.
        let wall = placed(Primitive::Box { min: [7.0, -50.0, 90.0], max: [20.0, 50.0, 150.0] });
        let g = gap_between(&parts, &[wall], TOL, BUDGET);
        assert!(g <= 2.0 + 1e-9 && g > 1.9, "{g}");
    }

    /// Soundness on many placements: the bound is never above a distance between two actual
    /// points of the shapes (an upper bound on the true distance, found by sampling their surfaces).
    #[test]
    fn the_bound_never_exceeds_a_sampled_distance() {
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let rnd = std::cell::RefCell::new(move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed >> 11) as f64 / (1u64 << 53) as f64
        });
        let rnd = || (rnd.borrow_mut())();
        let v = || [rnd() * 60.0 - 30.0, rnd() * 60.0 - 30.0, rnd() * 60.0 - 30.0];
        for _ in 0..200 {
            let (base, dir) = (v(), v());
            let cyl = placed(Primitive::Frustum { base, axis: dir, r0: 2.0 + rnd() * 8.0, r1: rnd() * 8.0, height: 5.0 + rnd() * 30.0 });
            let corner = v();
            let bx = placed(Primitive::Box { min: corner, max: add(corner, [5.0 + rnd() * 20.0, 5.0 + rnd() * 20.0, 5.0 + rnd() * 20.0]) });
            let g = gap(&cyl, &bx, 1e-6, BUDGET);
            // Sample both: points along random directions' supports are points of each shape.
            let mut sampled = f64::INFINITY;
            for _ in 0..400 {
                let d = v();
                sampled = sampled.min(norm(sub(cyl.support(d), bx.support(neg(d)))));
            }
            assert!(g.lower <= sampled + 1e-9, "bound {} above a sampled distance {sampled}", g.lower);
            assert!(g.lower <= g.upper + 1e-12, "{g:?} {cyl:?} {bx:?}");
        }
    }
}
