//! Whether a whole cylinder (a tool's flutes at one pose) holds no point of a face, said from
//! the face's own surface.
//!
//! The facets say it only for a cylinder further than their slack from every triangle, and the
//! slack carries the body's tolerance: on an imported part modelled to 0.01 mm it is above
//! anything a tool may be shrunk by at a 0.01 mm check, so a tool standing on a wall was never
//! cleared whole and every pose went to the cell search (the shop's big plate: 6.26 M cells for a
//! contour of 37 moves). A face lies on its surface and inside its box, so a cylinder that
//! holds no point of the untrimmed surface inside that box holds no point of the face:
//! - a plane: the cylinder is all on one side of it;
//! - a cylinder or cone about an axis along the tool's: the tool's disc is all inside or all
//!   outside the surface's circles at its heights.
//!
//! A surface the cylinder does cross may still carry a face that it does not reach (the top of
//! a boss beside the tool, a wall's plane carried on past its corner). A face ends at its
//! edges, and what of its surface is in the cylinder is in one piece (a plane's is convex, a
//! cylinder's or cone's an arc over the heights): so where no edge comes near the cylinder the
//! face holds all of that piece or none, and one point of it says which. The caller asks the
//! facets whether that point is on the body ([`Crossing::Maybe`]).
//!
//! Edges ([`Seams`]): two faces meet at an edge only to within the edge's tolerance, and a
//! face's boundary may stand that far off the edge's curve. A cylinder that comes within it of
//! any edge (as walked here, a chord off the curve) is not said: a tool 0.005 into the 0.01 gap
//! between two planes holds no point of either, and is in the part.
//!
//! Any other face (and an axis not along the tool's) is not said here: the facets are asked.

use solidcraft_math::{Vec3, Vec3Geom};

use crate::bound::{Profile, SurfaceBound, box_gap};

/// Lengths are compared with this much to spare, so rounding never calls a touch a miss.
const SPARE: f64 = 1e-9;

/// The solid cylinder of `radius` about the line from `p0` to `p1` (unit `axis` from `p0`),
/// with its box.
pub(crate) struct Cylinder {
    p0: Vec3,
    p1: Vec3,
    axis: Vec3,
    radius: f64,
    lo: Vec3,
    hi: Vec3,
}

impl Cylinder {
    /// The cylinder about the line through `base` along unit `axis`, between heights `h0` and
    /// `h1` (`h0` ≤ `h1`) along it.
    pub(crate) fn new(base: Vec3, axis: Vec3, h0: f64, h1: f64, radius: f64) -> Cylinder {
        let (p0, p1) = (base + axis * h0, base + axis * h1);
        // Its box: the two end discs, each `radius` × √(1 − axisᵢ²) wide along axis i.
        let half = |a: f64| radius * (1.0 - a * a).max(0.0).sqrt();
        let w = Vec3::new(half(axis.x), half(axis.y), half(axis.z));
        Cylinder { p0, p1, axis, radius, lo: p0.min(p1) - w, hi: p0.max(p1) + w }
    }

    /// Whether no point of the line from `a` to `b` is within `by` of the cylinder (as the
    /// cylinder `by` wider and longer either way, which holds every such point).
    fn clear_of_line(&self, a: Vec3, b: Vec3, by: f64) -> bool {
        let length = (self.p1 - self.p0).dot(self.axis);
        let (wa, wb) = (a - self.p0, b - self.p0);
        let (ha, hb) = (wa.dot(self.axis), wb.dot(self.axis));
        // The part of the line between the grown ends' heights, as shares of it.
        let (low, high) = (-by, length + by);
        let (mut s0, mut s1) = (0.0_f64, 1.0_f64);
        if (hb - ha).abs() > 1e-300 {
            let (t0, t1) = ((low - ha) / (hb - ha), (high - ha) / (hb - ha));
            s0 = s0.max(t0.min(t1));
            s1 = s1.min(t0.max(t1));
        } else if ha < low || ha > high {
            return true;
        }
        if s0 > s1 {
            return true;
        }
        // Its least distance from the axis there.
        let (qa, qb) = (wa - self.axis * ha, wb - self.axis * hb);
        let d = qb - qa;
        let at = if d.len2() > 1e-300 { (-qa.dot(d) / d.len2()).clamp(s0, s1) } else { s0 };
        (qa + d * at).len() > self.radius + by + SPARE
    }

    /// Whether the cylinder's box is clear of the box `lo..hi`.
    pub(crate) fn box_clear_of(&self, lo: Vec3, hi: Vec3) -> bool {
        apart((self.lo, self.hi), (lo, hi))
    }
}

/// Whether two boxes are surely apart.
fn apart(a: (Vec3, Vec3), b: (Vec3, Vec3)) -> bool {
    let gap = |alo: f64, ahi: f64, blo: f64, bhi: f64| alo > bhi + SPARE || blo > ahi + SPARE;
    gap(a.0.x, a.1.x, b.0.x, b.1.x) || gap(a.0.y, a.1.y, b.0.y, b.1.y) || gap(a.0.z, a.1.z, b.0.z, b.1.z)
}

/// What a face's surface says of a cylinder.
pub(crate) enum Crossing {
    /// The cylinder holds no point of the surface inside the face's box.
    Misses,
    /// It holds a piece of the surface, all in one, with this point in it: the face holds all
    /// of the piece or none where no edge comes near the cylinder.
    Maybe(Vec3),
    /// Not said here.
    Unknown,
}

impl SurfaceBound {
    /// The origin and axis of a cylinder or cone, unless the box `lo..hi` (a face on it) reaches
    /// a cone's apex.
    pub(crate) fn straight_sided(&self, lo: Vec3, hi: Vec3) -> Option<(Vec3, Vec3)> {
        let SurfaceBound::Revolved { origin, axis, profile: Profile::Line { r0, slope } } = self else { return None };
        let (from, to) = heights(*origin, *axis, lo, hi);
        let (ra, rb) = (r0 + from * slope, r0 + to * slope);
        ((ra > 0.0 && rb > 0.0) || (ra < 0.0 && rb < 0.0)).then_some((*origin, *axis))
    }

    /// What this surface, inside the box `lo..hi` (a face on it) and, where known, the heights
    /// `along` its axis, says of the cylinder.
    pub(crate) fn crossing(&self, c: &Cylinder, lo: Vec3, hi: Vec3, along: Option<(f64, f64)>) -> Crossing {
        if c.box_clear_of(lo, hi) {
            return Crossing::Misses;
        }
        match self {
            SurfaceBound::Plane { origin, normal } => plane_crossing(c, *origin, *normal),
            SurfaceBound::Revolved { origin, axis, profile: Profile::Line { r0, slope } } => {
                let (from, to) = heights(*origin, *axis, lo, hi);
                let (a, b) = along.unwrap_or((from, to));
                line_crossing(c, *origin, *axis, *r0, *slope, (from.max(a), to.min(b)))
            }
            SurfaceBound::Revolved { origin, axis, profile: Profile::Circle { centre, radius } } => {
                ring_crossing(c, *origin, *axis, *centre, *radius)
            }
            _ => Crossing::Unknown,
        }
    }
}

/// A torus of tube `radius` at `centre` from unit `axis` through `origin` (a ball at 0), about an
/// axis along the tool's: [`Crossing::Misses`] when the tool's cylinder is all outside the tube or
/// all inside it, else [`Crossing::Unknown`].
fn ring_crossing(c: &Cylinder, origin: Vec3, axis: Vec3, centre: f64, radius: f64) -> Crossing {
    let sine = axis.cross(c.axis).len();
    // A tube wider than its ring crosses itself: some of it is inside the rest.
    let plain = centre == 0.0 || centre > radius;
    if !(plain && sine <= 1e-6) {
        return Crossing::Unknown;
    }
    let lean = ((c.p1 - c.p0).len() + c.radius) * sine + SPARE;
    let from_axis = |p: Vec3| {
        let w = p - origin;
        let h = w.dot(axis);
        ((w - axis * h).len(), h)
    };
    let ((d0, h0), (d1, h1)) = (from_axis(c.p0), from_axis(c.p1));
    // Every point of the cylinder is between these distances off the axis, and these heights.
    let wide = ((d0.min(d1) - c.radius - lean).max(0.0) - centre, d0.max(d1) + c.radius + lean - centre);
    let high = (h0.min(h1) - lean, h0.max(h1) + lean);
    let least = |(a, b): (f64, f64)| if a > 0.0 { a } else { (-b).max(0.0) };
    let most = |(a, b): (f64, f64)| a.abs().max(b.abs());
    let size = |x: f64, y: f64| (x * x + y * y).sqrt();
    if size(least(wide), least(high)) > radius + SPARE || size(most(wide), most(high)) < radius - SPARE {
        return Crossing::Misses;
    }
    Crossing::Unknown
}

/// The heights along unit `axis` from `origin` the box `lo..hi` lies between.
fn heights(origin: Vec3, axis: Vec3, lo: Vec3, hi: Vec3) -> (f64, f64) {
    let (mid, half) = ((lo + hi) * 0.5 - origin, (hi - lo) * 0.5);
    let (at, reach) = (mid.dot(axis), half.x * axis.x.abs() + half.y * axis.y.abs() + half.z * axis.z.abs() + SPARE);
    (at - reach, at + reach)
}

fn plane_crossing(c: &Cylinder, origin: Vec3, normal: Vec3) -> Crossing {
    // The cylinder's reach either way of its axis along the normal: that of its end discs.
    let along = normal.dot(c.axis);
    let reach = c.radius * (1.0 - along * along).max(0.0).sqrt() + SPARE;
    let (s0, s1) = (normal.dot(c.p0 - origin), normal.dot(c.p1 - origin));
    if s0.min(s1) > reach || s0.max(s1) < -reach {
        return Crossing::Misses;
    }
    // A point of the plane in the cylinder: where the axis goes through it between the ends,
    // or (a plane along the axis) the nearest to the middle of the axis.
    if (s0 < -SPARE && s1 > SPARE) || (s0 > SPARE && s1 < -SPARE) {
        return Crossing::Maybe(c.p0 + (c.p1 - c.p0) * (s0 / (s0 - s1)));
    }
    let mid = (c.p0 + c.p1) * 0.5;
    let s = normal.dot(mid - origin);
    if along.abs() <= 1e-9 && s.abs() < c.radius - SPARE {
        return Crossing::Maybe(mid - normal * s);
    }
    Crossing::Unknown
}

/// A cylinder (`slope` 0) or cone of radius `r0` + h × `slope` at height h along unit `axis`
/// from `origin`, the face on it between the heights `span`.
fn line_crossing(c: &Cylinder, origin: Vec3, axis: Vec3, r0: f64, slope: f64, span: (f64, f64)) -> Crossing {
    // A cylinder lying across the tool (a fillet along the top of a wall the tool runs beside).
    if slope == 0.0 && axis.dot(c.axis).abs() <= 1e-6 {
        return across_crossing(c, origin, axis, r0.abs());
    }
    // Only about an axis along the tool's. What little the two lean apart moves a point of the
    // cylinder at most `lean` across the surface's axis and along it: given up below.
    let sine = axis.cross(c.axis).len();
    if !(sine <= 1e-6) {
        return Crossing::Unknown;
    }
    let lean = ((c.p1 - c.p0).len() + c.radius) * sine + SPARE;
    let from_axis = |p: Vec3| {
        let w = p - origin;
        let h = w.dot(axis);
        (w - axis * h, h)
    };
    let ((q0, h0), (q1, h1)) = (from_axis(c.p0), from_axis(c.p1));
    let (d_lo, d_hi) = (q0.len().min(q1.len()) - lean, q0.len().max(q1.len()) + lean);
    let (h_lo, h_hi) = (h0.min(h1) - lean, h0.max(h1) + lean);
    // The surface's radii over heights `a` to `b` (both sheets of a cone: through its apex, 0).
    let radii = |a: f64, b: f64| {
        let (ra, rb) = (r0 + a * slope, r0 + b * slope);
        (if (ra < 0.0) == (rb < 0.0) { ra.abs().min(rb.abs()) } else { 0.0 }, ra.abs().max(rb.abs()))
    };
    // Only what of it the face can hold counts: a cone carried on below a hole's chamfer closes in on
    // a tool that stands in the hole, where the face does not go.
    let (b_lo, b_hi) = (h_lo.max(span.0), h_hi.min(span.1));
    if b_lo > b_hi {
        return Crossing::Misses;
    }
    let (r_lo, r_hi) = radii(b_lo, b_hi);
    if !(d_lo.is_finite() && d_hi.is_finite() && r_hi.is_finite()) {
        return Crossing::Unknown;
    }
    // The tool's disc all inside the least circle, or all outside the largest.
    if d_hi + c.radius + SPARE < r_lo || d_lo - c.radius > r_hi + SPARE {
        return Crossing::Misses;
    }
    // A point of the surface in the cylinder: at the height between those the face can be at where
    // the surface is nearest the tool's axis, on the side of its own axis the tool's is (any
    // side, about the same axis). Between those heights and off the apex, what of it is in the
    // cylinder is in one piece: an arc about that side at each height from one to another.
    let centre = (q0 + q1) * 0.5;
    let d = centre.len();
    let toward = if d > 1e-9 { centre * (1.0 / d) } else { across(axis) };
    let (ra, rb) = (r0 + b_lo * slope, r0 + b_hi * slope);
    let sheet = if ra < 0.0 { -1.0 } else { 1.0 };
    // Within the cylinder's own ends, not the grown ones.
    let (from, to) = (b_lo.max(h0.min(h1)), b_hi.min(h0.max(h1)));
    let h = if slope == 0.0 { (from + to) * 0.5 } else { ((d * sheet - r0) / slope).clamp(from.min(to), to.max(from)) };
    let radius = (r0 + h * slope).abs();
    if from <= to && (ra < 0.0) == (rb < 0.0) && (d - radius).abs() < c.radius - lean - (q1 - q0).len() {
        return Crossing::Maybe(origin + axis * h + toward * radius);
    }
    Crossing::Unknown
}

/// A cylinder of radius `rho` about unit `axis` through `origin`, square to the tool's axis:
/// [`Crossing::Misses`] when the whole infinite surface misses the tool's cylinder, else
/// [`Crossing::Unknown`]. Each line of the surface along its axis (at angle θ about it) runs
/// square to the tool's axis at one height, `e + rho sin θ`, and passes it at `|c + rho cos θ|`,
/// `c` the surface's axis off the tool's across both; the surface misses when every line at a
/// height in the cylinder passes it further than its radius.
fn across_crossing(c: &Cylinder, origin: Vec3, axis: Vec3, rho: f64) -> Crossing {
    let up = c.axis;
    // Square to both: the side the lines pass the tool's axis on.
    let Some(side) = up.cross(axis).normalized() else { return Crossing::Unknown };
    let length = (c.p1 - c.p0).len();
    // What little the axes lean off square tilts a line by at most `lean` over the cylinder.
    let lean = (length + c.radius) * axis.dot(up).abs() + SPARE;
    let w = origin - c.p0;
    let (e, off) = (w.dot(up), w.dot(side));
    if !(rho > 0.0 && e.is_finite() && off.is_finite() && length.is_finite()) {
        return Crossing::Unknown;
    }
    // The sines of the lines at heights in the cylinder (grown by the lean).
    let (s_lo, s_hi) = (((-lean - e) / rho).max(-1.0), ((length + lean - e) / rho).min(1.0));
    if s_lo > s_hi {
        return Crossing::Misses;
    }
    // Their cosines: one band each way, from the sine furthest from zero to the nearest.
    let cos_of = |s: f64| (1.0 - s * s).max(0.0).sqrt();
    let k_lo = cos_of(s_lo.abs().max(s_hi.abs()));
    let k_hi = if s_lo <= 0.0 && s_hi >= 0.0 { 1.0 } else { cos_of(s_lo.abs().min(s_hi.abs())) };
    let reach = c.radius + lean;
    let clear = |a: f64, b: f64| a > reach || b < -reach;
    if clear(off + rho * k_lo, off + rho * k_hi) && clear(off - rho * k_hi, off - rho * k_lo) {
        return Crossing::Misses;
    }
    Crossing::Unknown
}

/// A unit direction square to unit `axis`.
fn across(axis: Vec3) -> Vec3 {
    let pick = if axis.x.abs() <= axis.y.abs() && axis.x.abs() <= axis.z.abs() {
        Vec3::new(1.0, 0.0, 0.0)
    } else if axis.y.abs() <= axis.z.abs() {
        Vec3::new(0.0, 1.0, 0.0)
    } else {
        Vec3::new(0.0, 0.0, 1.0)
    };
    (pick - axis * pick.dot(axis)).normalized().unwrap_or(Vec3::new(1.0, 0.0, 0.0))
}

/// How fine a body's edges are walked for [`Seams`] (mm off the curve): a small share of a check's
/// tolerance (0.01), since a tool nearer an edge than a few of these is not cleared whole.
pub(crate) const EDGE_CHORD: f64 = 0.0002;

/// How near a walked edge's line a boundary of a face on it may be, its curve `off` the faces (the
/// curve is within the chord of the line, a face's boundary within `off` of the curve; `off` is
/// measured on the line: the chord again).
pub(crate) fn allowance(off: f64) -> f64 {
    off + 2.0 * EDGE_CHORD + SPARE
}

/// How many of an edge's lines go in one box of [`Seam::runs`].
const RUN: usize = 16;

/// A body's edges, walked: where its faces meet.
pub(crate) struct Seams {
    edges: Vec<Seam>,
    /// Its corners of a looser tolerance than its own ([`Seams::with_corners`]).
    corners: Vec<Seam>,
}

struct Seam {
    lo: Vec3,
    hi: Vec3,
    points: Vec<Vec3>,
    /// The boxes of its lines, [`RUN`] at a time: a tool inside a flange's edge is in that edge's
    /// box all the way round and near only a few of its thousands of lines.
    runs: Vec<(Vec3, Vec3)>,
    /// How near this edge's line a boundary of a face on it may be.
    allow: f64,
}

impl Seam {
    /// Whether no boundary of a face on it can be in the cylinder.
    fn clear_of(&self, c: &Cylinder) -> bool {
        let by = Vec3::new(self.allow, self.allow, self.allow);
        if c.box_clear_of(self.lo - by, self.hi + by) {
            return true;
        }
        match self.points.as_slice() {
            [only] => c.clear_of_line(*only, *only, self.allow),
            points => {
                // Twice the allowance: a box that far clear holds no line `clear_of_line`
                // refuses, whichever way the tool leans, so this answers as every line would.
                let by = by * 2.0;
                self.runs.iter().enumerate().all(|(k, &(lo, hi))| {
                    c.box_clear_of(lo - by, hi + by)
                        || points
                            .get(k * RUN..(k * RUN + RUN + 1).min(points.len()))
                            .is_some_and(|run| run.windows(2).all(|w| matches!(w, [a, b] if c.clear_of_line(*a, *b, self.allow))))
                })
            }
        }
    }
}

/// How far along the unit `dir` from `p` the ray stays more than `r` from the boxes of `seams`.
fn ray_off(seams: &[Seam], p: Vec3, dir: Vec3, r: f64) -> f64 {
    let off = |e: &Seam| {
        let by = Vec3::new(e.allow + r, e.allow + r, e.allow + r);
        crate::bound::ray_to_box(p, dir, e.lo - by, e.hi + by)
    };
    seams.iter().map(off).fold(f64::INFINITY, f64::min)
}

/// How far `p` is from the line from `a` to `b`.
fn off_line(p: Vec3, a: Vec3, b: Vec3) -> f64 {
    let (d, w) = (b - a, p - a);
    let at = if d.len2() > 1e-300 { (w.dot(d) / d.len2()).clamp(0.0, 1.0) } else { 0.0 };
    (w - d * at).len()
}

/// The box round `points`; `None` for none.
fn box_of(points: &[Vec3]) -> Option<(Vec3, Vec3)> {
    let first = *points.first()?;
    Some(points.iter().fold((first, first), |(lo, hi), &p| (lo.min(p), hi.max(p))))
}

impl Seams {
    /// The edges `lines` (each walked within [`EDGE_CHORD`] of its curve). `off` gives, for
    /// each, how far its curve stands off the faces it bounds: measured where every one of
    /// them is on a surface in closed form (`Some`), else the tolerance the body states for it.
    pub(crate) fn new(lines: Vec<Vec<Vec3>>, off: &[f64]) -> Option<Seams> {
        if lines.len() != off.len() {
            return None;
        }
        let mut edges = Vec::with_capacity(lines.len());
        for (points, &off) in lines.into_iter().zip(off) {
            let (lo, hi) = box_of(&points)?;
            if !(lo.is_finite() && hi.is_finite() && off.is_finite() && off >= 0.0) {
                return None;
            }
            let runs =
                (0..points.len().saturating_sub(1)).step_by(RUN).filter_map(|i| box_of(points.get(i..(i + RUN + 1).min(points.len()))?)).collect();
            edges.push(Seam { lo, hi, points, runs, allow: allowance(off) });
        }
        Some(Seams { edges, corners: Vec::new() })
    }

    /// The same edges, and the body's corners of a looser tolerance than its own, each with that
    /// tolerance: the edges that meet at one may end that far apart, however well their own lines
    /// are measured ([`crate::open_corners`]).
    pub(crate) fn with_corners(mut self, corners: &[(Vec3, f64)]) -> Option<Seams> {
        let (points, off): (Vec<Vec<Vec3>>, Vec<f64>) = corners.iter().map(|&(p, off)| (vec![p], off)).unzip();
        self.corners = Seams::new(points, &off)?.edges;
        Some(self)
    }

    /// The same edges, each standing `off` from its faces.
    #[cfg(test)]
    pub(crate) fn met_within(&mut self, off: f64) {
        for e in &mut self.edges {
            e.allow = allowance(off);
        }
    }

    /// How far along the unit `dir` from `p` the ray stays more than `r` from every edge and loose
    /// corner (each one's box, grown by how far a face's boundary may be from it): 0 when it starts
    /// that near one.
    pub(crate) fn ray_clear(&self, p: Vec3, dir: Vec3, r: f64) -> f64 {
        ray_off(&self.edges, p, dir, r).min(self.ray_clear_of_corners(p, dir, r))
    }

    /// [`Seams::ray_clear`] of the loose corners alone. The faces may go on past their edges' ends
    /// there, and so out of the boxes the kernel gives them.
    pub(crate) fn ray_clear_of_corners(&self, p: Vec3, dir: Vec3, r: f64) -> f64 {
        ray_off(&self.corners, p, dir, r)
    }

    /// Whether no boundary of a face can be within `r` of `p`.
    pub(crate) fn none_within(&self, p: Vec3, r: f64) -> bool {
        self.edges.iter().all(|e| {
            let far = r + e.allow;
            if box_gap(p, e.lo, e.hi) > far {
                return true;
            }
            match e.points.as_slice() {
                [only] => (p - *only).len() > far,
                points => e.runs.iter().enumerate().all(|(k, &(lo, hi))| {
                    box_gap(p, lo, hi) > far
                        || points
                            .get(k * RUN..(k * RUN + RUN + 1).min(points.len()))
                            .is_some_and(|run| run.windows(2).all(|w| matches!(w, [a, b] if off_line(p, *a, *b) > far)))
                }),
            }
        })
    }

    /// The most any edge's line may be from a boundary of a face on it, but at a loose corner.
    pub(crate) fn most(&self) -> f64 {
        self.edges.iter().map(|e| e.allow).fold(0.0, f64::max)
    }

    /// The first edge a boundary of a face on which may be in the cylinder, a loose corner counted
    /// after the last edge; `None` where all of them stay further from it than that.
    pub(crate) fn beside(&self, c: &Cylinder) -> Option<usize> {
        self.edges.iter().chain(&self.corners).position(|e| !e.clear_of(c))
    }

    /// Whether a loose corner may be in the cylinder.
    pub(crate) fn beside_a_corner(&self, c: &Cylinder) -> bool {
        self.corners.iter().any(|e| !e.clear_of(c))
    }

    /// The length of edge `e` and how far it may stand off its faces, for the log.
    pub(crate) fn words(&self, e: usize) -> Option<String> {
        let e = self.edges.get(e)?;
        let long: f64 = e.points.windows(2).map(|w| if let [a, b] = w { (*b - *a).len() } else { 0.0 }).sum();
        Some(format!("an edge {long:.3} mm long, up to {:.4} mm off its faces", e.allow))
    }
}

impl SurfaceBound {
    /// No point of the line from `a` to `b` is further than this from the whole surface, where
    /// that is known in closed form: a plane (the further end), a cylinder, cone or sphere (the
    /// distance less the radius is convex along the line: its ends, and what its middle says
    /// of how far it can dip between them). `None` for any other surface.
    pub(crate) fn off_along(&self, a: Vec3, b: Vec3) -> Option<f64> {
        let mid = (a + b) * 0.5;
        // The most of |f| on the line, f convex: its ends, or as far below zero as it can go
        // (a convex f is nowhere below 2 f(middle) − the larger end).
        let most = |f: &dyn Fn(Vec3) -> f64| {
            let (fa, fb, fm) = (f(a), f(b), f(mid));
            fa.abs().max(fb.abs()).max(fa.max(fb) - 2.0 * fm)
        };
        let d = match self {
            SurfaceBound::Plane { origin, normal } => normal.dot(a - *origin).abs().max(normal.dot(b - *origin).abs()),
            SurfaceBound::Revolved { origin, axis, profile } => {
                let polar = |p: Vec3| {
                    let w = p - *origin;
                    let h = w.dot(*axis);
                    ((w.len2() - h * h).max(0.0).sqrt(), h)
                };
                match *profile {
                    // Either sheet's distance is at least the surface's.
                    Profile::Line { r0, slope } => {
                        let sheet = |sign: f64| {
                            most(&|p| {
                                let (rho, h) = polar(p);
                                rho - sign * (r0 + slope * h)
                            })
                        };
                        sheet(1.0).min(sheet(-1.0)) / (1.0 + slope * slope).sqrt()
                    }
                    // A sphere; a torus's is not convex along a line.
                    Profile::Circle { centre, radius } => {
                        if centre != 0.0 {
                            return None;
                        }
                        most(&|p| (p - *origin).len() - radius)
                    }
                }
            }
            SurfaceBound::Patches(_) | SurfaceBound::BoxOnly => return None,
        };
        d.is_finite().then_some(d)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cad_geom::det::DetMath;

    #[test]
    fn an_edge_in_runs_answers_as_every_line_of_it_would() {
        // Two circles walked finely, one the edge of a flange and one of a hole in it, and a
        // slanted one; tools upright and leaning, near and far, just touching and just clear.
        let ring = |centre: Vec3, r: f64, n: usize, tilt: f64| -> Vec<Vec3> {
            (0..=n)
                .map(|k| {
                    let a = std::f64::consts::TAU * k as f64 / n as f64;
                    centre + Vec3::new(r * a.det_cos(), r * a.det_sin(), tilt * r * a.det_sin())
                })
                .collect()
        };
        let lines = vec![
            ring(Vec3::new(0.0, 0.0, 0.0), 170.0, 2050, 0.0),
            ring(Vec3::new(140.0, 0.0, 0.0), 8.0, 451, 0.0),
            ring(Vec3::new(0.0, 60.0, 5.0), 30.0, 16, 0.4),
            vec![Vec3::new(5.0, 5.0, 0.0)],
        ];
        for off in [0.0, 0.01, 2.0] {
            let seams = Seams::new(lines.clone(), &[off; 4]).unwrap();
            let (mut clear, mut near) = (0, 0);
            for i in 0..4000_u32 {
                let at = |k: u32| f64::from((i * 7919 + k * 104_729) % 10_007) / 10_007.0;
                let axis = if i % 3 == 0 { Vec3::new(at(1) - 0.5, at(2) - 0.5, 1.0).normalized().unwrap() } else { Vec3::new(0.0, 0.0, 1.0) };
                let mut base = Vec3::new(at(3) * 380.0 - 190.0, at(4) * 380.0 - 190.0, at(5) * 6.0 - 3.0);
                if i % 5 == 0 {
                    // Beside the flange's edge, within a hair of touching it either way.
                    let a = at(3) * std::f64::consts::TAU;
                    let r = 170.0 - 12.7 - off + (at(4) - 0.5) * 0.002;
                    base = Vec3::new(r * a.det_cos(), r * a.det_sin(), -1.0);
                }
                let c = Cylinder::new(base, axis, 0.0, 30.0, 12.7);
                let every = lines.iter().all(|points| match points.as_slice() {
                    [only] => c.clear_of_line(*only, *only, allowance(off)),
                    points => points.windows(2).all(|w| c.clear_of_line(w[0], w[1], allowance(off))),
                });
                assert_eq!(seams.beside(&c).is_none(), every, "off {off}, tool {i}");
                *if every { &mut clear } else { &mut near } += 1;
            }
            assert!(clear > 300 && near > 300, "{clear} clear, {near} near");
        }
    }

    /// A small part of the ring's own surface at `u` round the axis z and `v` round the tube.
    fn on_ring(centre: f64, radius: f64, u: f64, v: f64) -> Vec3 {
        let rho = centre + radius * v.det_cos();
        Vec3::new(rho * u.det_cos(), rho * u.det_sin(), radius * v.det_sin())
    }

    #[test]
    fn a_ring_is_missed_only_by_a_tool_that_holds_none_of_it() {
        let (centre, radius) = (100.5, 0.5);
        let (mut missed, mut inside) = (0, 0);
        for i in 0..6000_u32 {
            let at = |k: u32| {
                let mixed = (u64::from(i) * 8 + u64::from(k) + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15);
                ((mixed ^ (mixed >> 29)).wrapping_mul(0xBF58_476D_1CE4_E5B9) >> 32) as f64 / 4_294_967_296.0
            };
            // Small tools about the tube, in it, over it, and round the whole ring.
            let wide = if i % 4 == 0 { 95.0 + at(1) * 10.0 } else { at(1) * 0.4 };
            let off = if i % 4 == 0 { at(2) * 0.5 } else { 99.5 + at(2) * 2.0 };
            let lean = if i % 7 == 0 { 1e-7 } else { 0.0 };
            let axis = Vec3::new(lean, 0.0, 1.0).normalized().unwrap();
            let from = at(3) * 1.6 - 0.9;
            let c = Cylinder::new(Vec3::new(off, 0.0, 0.0), axis, from, from + at(4) * 0.5, wide);
            if !matches!(ring_crossing(&c, Vec3::ZERO, Vec3::Z, centre, radius), Crossing::Misses) {
                continue;
            }
            missed += 1;
            let tube = |p: Vec3| (((p.x * p.x + p.y * p.y).sqrt() - centre).det_powi(2) + p.z * p.z).sqrt();
            inside += usize::from(tube(c.p0) < radius);
            for k in 0..60 {
                for j in 0..60 {
                    // Finely round the near side, where a small tool is, else all the way round.
                    let u = if i % 4 == 0 { f64::from(k) * 0.105 } else { (f64::from(k) - 30.0) * 0.0002 };
                    let p = on_ring(centre, radius, u, f64::from(j) * 0.105);
                    let h = (p - c.p0).dot(c.axis);
                    let held = h >= 0.0 && h <= (c.p1 - c.p0).len() && (p - c.p0 - c.axis * h).len() <= c.radius;
                    assert!(!held, "tool {i} holds {p:?}");
                }
            }
        }
        assert!(missed > 1000 && inside > 200, "{missed} missed, {inside} of them inside the tube");
        // A tube wider than its ring is inside itself about the axis, where this tool stands on it.
        let c = Cylinder::new(Vec3::ZERO, Vec3::Z, 0.35, 0.45, 0.05);
        assert!(matches!(ring_crossing(&c, Vec3::ZERO, Vec3::Z, 0.3, 0.5), Crossing::Unknown));
    }

    /// A long tool standing in a bore with a chamfer at its top: the cone, carried on past the
    /// chamfer, closes to a point within the tool's length, but the face ends long before.
    #[test]
    fn a_long_tool_beside_a_chamfer_is_told_a_point_of_it() {
        // 45 degrees, 52 across at z = 0 and 51 at z = -1, where the bore's wall starts.
        let point = |d: f64, from: f64, wide: f64| {
            let c = Cylinder::new(Vec3::new(d, 0.0, 0.0), Vec3::Z, from, from + 64.0, wide);
            match line_crossing(&c, Vec3::ZERO, Vec3::Z, 52.0, 1.0, (-1.0, 0.0)) {
                Crossing::Misses => None,
                Crossing::Maybe(p) => {
                    let (h, r) = (p.z, (p.x * p.x + p.y * p.y).sqrt());
                    assert!((-1.0 - 1e-6..=1e-6).contains(&h) && (r - 52.0 - h).abs() < 1e-9, "{p:?} is on the chamfer");
                    assert!((p.x - d).det_hypot(p.y) <= wide && h >= from && h <= from + 64.0, "{p:?} is in the tool");
                    Some(Some(p))
                }
                Crossing::Unknown => Some(None),
            }
        };
        assert_eq!(point(38.0, -60.0, 12.7), None, "clear of it by 0.3");
        assert!(matches!(point(38.0, -60.0, 13.6), Some(Some(_))), "0.6 into it");
        assert!(matches!(point(38.0, -0.5, 13.8), Some(Some(_))), "its end half way up the chamfer");
        assert_eq!(point(38.0, 0.1, 20.0), None, "over it");
    }
}
