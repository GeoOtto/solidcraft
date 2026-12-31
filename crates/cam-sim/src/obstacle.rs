//! Solids the tool must not enter: the part (a gouge) and the fixtures (a collision).
//!
//! An [`Obstacle`] answers a signed distance: negative inside, positive outside, zero on its
//! surface, in mm, in the toolpath's frame. Checks rely on two properties of it: its sign is
//! exact, and it changes by at most the distance moved (it is 1-Lipschitz). The true distance meets
//! both; so do the analytic solids here, and their unions and differences, whose magnitude is a
//! bound (never more than the true distance) rather than the distance itself. The app's
//! kernel-backed obstacle for design bodies answers the exact distance through `kernel-api`.

use solidcraft_math::{Region2, Seg2Geom};
use solidcraft_math::{Seg2, Vec2, Vec2Geom, Vec3, Vec3Geom};

/// Why an obstacle could not answer.
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum ObstacleError {
    /// The solid's shape is not one this obstacle can measure.
    #[error("{0}")]
    Unsupported(String),
    /// The kernel behind the obstacle refused or failed.
    #[error("{0}")]
    Failed(String),
}

/// A solid with a signed distance.
pub trait Obstacle {
    /// The signed distance from `p` to the solid's surface: negative inside, mm. Must be exact in
    /// sign and change by at most the distance `p` moves.
    ///
    /// # Errors
    /// [`ObstacleError`] when the solid cannot answer at `p`.
    fn signed_distance(&self, p: Vec3) -> Result<f64, ObstacleError>;

    /// [`Obstacle::signed_distance`] of each of `points`, in order. A solid whose every query has
    /// a costly set-up (a kernel classification copies the body and builds its search tree each
    /// call) answers them together; the default asks one at a time.
    ///
    /// # Errors
    /// As [`Obstacle::signed_distance`].
    fn signed_distances(&self, points: &[Vec3]) -> Result<Vec<f64>, ObstacleError> {
        points.iter().map(|&p| self.signed_distance(p)).collect()
    }

    /// [`Obstacle::signed_distances`] for one that has no use for a distance of no more than
    /// `least`, one for each of `points`: at such a point any value no more than `least` may be
    /// given in its place. A solid that knows a distance roughly at once and exactly only by much
    /// work ([`Less`], where most of the tool stands in what is taken away) spares that work. The
    /// default asks [`Obstacle::signed_distances`].
    ///
    /// # Errors
    /// As [`Obstacle::signed_distance`].
    fn signed_distances_above(&self, points: &[Vec3], _least: &[f64]) -> Result<Vec<f64>, ObstacleError> {
        self.signed_distances(points)
    }

    /// [`Obstacle::signed_distance`] at `p`, asked by a test that clears the tool when the
    /// distance is above `want`. A solid whose answer may sit below the true one by a margin (a
    /// part on facets) answers exactly where its own value is not above `want` but the true one
    /// may be, so a tool running at the tolerance beside the part is still cleared at once. The
    /// default asks [`Obstacle::signed_distance`].
    ///
    /// # Errors
    /// As [`Obstacle::signed_distance`].
    fn signed_distance_over(&self, p: Vec3, _want: f64) -> Result<f64, ObstacleError> {
        self.signed_distance(p)
    }

    /// A lower bound on how far `p` is from the solid's surface (on either side), for each of
    /// `points`, cheaper than the signed distance: a solid that can bound it without classifying
    /// the point (a kernel body, from its faces' boxes and surfaces) lets a walk up a column step
    /// past a wall without asking the kernel at every step. Never above the true distance; 0
    /// says nothing. The default asks [`Obstacle::signed_distances`].
    ///
    /// # Errors
    /// As [`Obstacle::signed_distance`].
    fn distance_bounds(&self, points: &[Vec3]) -> Result<Vec<f64>, ObstacleError> {
        Ok(self.signed_distances(points)?.into_iter().map(f64::abs).collect())
    }

    /// For each of `points`, a length `L ≥ 0` along the unit vector `dir` over which the
    /// segment from the point keeps its distance from the solid's surface more than `margin`
    /// from `level` (0 says nothing; it may be infinite). With `level` 0 the point's side cannot
    /// change along it: a walk up a column jumps with it, and a wall the column runs beside,
    /// never crossing it, stops a sphere's step but not this one. The default is the sphere of
    /// [`Obstacle::distance_bounds`].
    ///
    /// # Errors
    /// As [`Obstacle::signed_distance`].
    fn clear_along(&self, points: &[Vec3], _dir: Vec3, level: f64, margin: f64) -> Result<Vec<f64>, ObstacleError> {
        Ok(self.distance_bounds(points)?.into_iter().map(|b| (b - level - margin).max(0.0)).collect())
    }

    /// A box (min, max) containing the solid.
    fn bounds(&self) -> (Vec3, Vec3);

    /// The solid as closed facets grown outward, one entry a body, where that is just what
    /// [`Obstacle::signed_distance`] measures: a stock's columns are read straight off them. The
    /// default has none.
    fn closed_facets(&self) -> Option<Vec<crate::ClosedFacets<'_>>> {
        None
    }

    /// The least signed distance over the flat disc at `center` with unit `normal` and `radius`,
    /// exactly, or `None` when this solid cannot say exactly (the check then searches the disc
    /// point by point). A flat of the tool lying on a flat of the part (a face mill on a face, an
    /// end mill on a floor) is a plateau a point search cannot prune, so a solid that can answer
    /// this keeps those checks fast.
    ///
    /// # Errors
    /// As [`Obstacle::signed_distance`].
    fn min_over_disc(&self, _center: Vec3, _normal: Vec3, _radius: f64) -> Option<Result<f64, ObstacleError>> {
        None
    }

    /// Bounds (least, greatest) on the signed distance over the axis-aligned box `min..max`, or
    /// `None` for the plain bounds (the distance at the box's centre, ∓ half its diagonal).
    /// Tighter bounds let a search of the tool's surface prune where the solid is level over a
    /// whole cell: a flat of the tool on a pocket's floor, or the side of the tool along a wall,
    /// where every point is about 0 away and the plain bounds never prune. Every value in the box
    /// must lie within them.
    ///
    /// # Errors
    /// As [`Obstacle::signed_distance`].
    fn box_bounds(&self, _min: Vec3, _max: Vec3) -> Option<Result<(f64, f64), ObstacleError>> {
        None
    }

    /// [`Obstacle::box_bounds`] for one that has no use for a low end of no more than `least`: where
    /// the one it gives is no more than that, any other that is no more may be given in its place.
    /// The default asks [`Obstacle::box_bounds`].
    ///
    /// # Errors
    /// As [`Obstacle::signed_distance`].
    fn box_bounds_above(&self, min: Vec3, max: Vec3, _least: f64) -> Option<Result<(f64, f64), ObstacleError>> {
        self.box_bounds(min, max)
    }

    /// Why a gouge of `depth` is there, where the solid can say: the radius of an inside corner
    /// radius of its own that the tool's bottom corner, at `tip` and of `corner` on a tool of
    /// `radius` along unit `axis`, is just that far into, being the smaller of the two. `None`
    /// anywhere else, and from a solid that cannot say.
    fn corner_radius_cut(&self, _tip: Vec3, _axis: Vec3, _radius: f64, _corner: f64, _depth: f64) -> Option<f64> {
        None
    }

    /// How the solid came by its signed distance at `p`, for the log beside a hit: `None` from
    /// one that has only one way to it.
    fn words_at(&self, _p: Vec3) -> Option<String> {
        None
    }

    /// Whether no point of the solid lies in the round cylinder of `radius` about the line
    /// through `base` along unit `axis`, between `h0` and `h1` along it: `Some(Ok(true))` only
    /// when that is sure, `Some(Ok(false))` when it may not be, `None` when this solid cannot
    /// say (the check then asks points). A tool standing on a floor beside a wall touches both,
    /// so neither a point nor a ball up its axis shows it clear; a solid that can answer this
    /// clears the whole of it at once.
    ///
    /// # Errors
    /// As [`Obstacle::signed_distance`].
    fn misses_cylinder(&self, _base: Vec3, _axis: Vec3, _h0: f64, _h1: f64, _radius: f64) -> Option<Result<bool, ObstacleError>> {
        None
    }

    /// The heights, within `h0..h1`, over which this solid surely holds the whole of the round
    /// cylinder [`Obstacle::misses_cylinder`] names; `None` for none, or when it cannot say. Asked
    /// of what [`Less`] takes away: there the rest of the part has nothing the tool could meet.
    fn holds_cylinder(&self, _base: Vec3, _axis: Vec3, _h0: f64, _h1: f64, _radius: f64) -> Option<(f64, f64)> {
        None
    }
}

/// The range of `|v − c| − h` for `v` in `lo..hi`.
fn abs_range(lo: f64, hi: f64, c: f64, h: f64) -> (f64, f64) {
    let near = if lo <= c && c <= hi { 0.0 } else { (lo - c).abs().min((hi - c).abs()) };
    let far = (lo - c).abs().max((hi - c).abs());
    (near - h, far - h)
}

/// Bounds over a box of a Z-prism's distance `box_distance([sd2, qz])`, from the ranges of `sd2`
/// over the box's XY rectangle and of `qz` over its Z range: the distance never decreases as
/// either does not.
fn slab_bounds(sd2: (f64, f64), qz: (f64, f64)) -> (f64, f64) {
    (box_distance(&[sd2.0, qz.0]), box_distance(&[sd2.1, qz.1]))
}

/// The plain bounds over a box: the distance at its centre ∓ half its diagonal.
fn plain_bounds(o: &dyn Obstacle, min: Vec3, max: Vec3) -> Result<(f64, f64), ObstacleError> {
    let d = o.signed_distance((min + max) / 2.0)?;
    let r = (max - min).len() / 2.0;
    Ok((d - r, d + r))
}

/// How far apart two boxes are (0 when they touch or overlap): no point of a solid inside the
/// second is nearer than this to any point of the first.
fn box_gap(a: (Vec3, Vec3), b: (Vec3, Vec3)) -> f64 {
    let gap = |lo0: f64, hi0: f64, lo1: f64, hi1: f64| (lo1 - hi0).max(lo0 - hi1).max(0.0);
    let (x, y, z) = (gap(a.0.x, a.1.x, b.0.x, b.1.x), gap(a.0.y, a.1.y, b.0.y, b.1.y), gap(a.0.z, a.1.z, b.0.z, b.1.z));
    (x * x + y * y + z * z).sqrt()
}

/// A member's bounds, its own or the plain ones.
fn member_bounds(o: &dyn Obstacle, min: Vec3, max: Vec3) -> Result<(f64, f64), ObstacleError> {
    o.box_bounds(min, max).unwrap_or_else(|| plain_bounds(o, min, max))
}

/// The least of a Z-prism's signed distance over a horizontal disc of `radius` centred at `c`,
/// given the section's signed distance `sd2` and `qz`, the distance of the disc's plane outside
/// the prism's Z slab (negative inside it). A point's distance is `box_distance([sd2, qz])`, which
/// never decreases as `sd2` does not, so its least is at the disc's least `sd2`, `m`:
/// - the disc misses the section (`sd2(c) ≥ radius`): `m = sd2(c) − radius`, exactly;
/// - it overlaps and the plane is outside the slab (`qz ≥ 0`): `m ≤ 0` gives `qz`;
/// - it overlaps, the plane is inside the slab, and some point of the disc is at least `−qz`
///   deep in the section (`m ≤ qz`): `qz`. Points are tried at the centre and on two rings.
///
/// Otherwise (a disc only grazing the section's edge from inside the slab) it is not exact here.
fn slab_disc(sd2: impl Fn(Vec2) -> f64, c: Vec2, radius: f64, qz: f64) -> Option<f64> {
    let at_centre = sd2(c);
    if at_centre >= radius {
        return Some(box_distance(&[at_centre - radius, qz]));
    }
    if qz >= 0.0 || at_centre <= qz {
        return Some(qz);
    }
    const SPOKES: usize = 32;
    for ring in [radius, radius / 2.0] {
        for k in 0..SPOKES {
            let a = std::f64::consts::TAU * k as f64 / SPOKES as f64;
            if sd2(Vec2::new(c.x + ring * a.cos(), c.y + ring * a.sin())) <= qz {
                return Some(qz);
            }
        }
    }
    None
}

/// Whether a disc's normal is along Z.
fn along_z(normal: Vec3) -> bool {
    normal.x.abs() < 1e-12 && normal.y.abs() < 1e-12
}

/// The signed distance of a point to a box given by its centre's offset `q = |p − c| − half`.
fn box_distance(q: &[f64]) -> f64 {
    let outside: f64 = q.iter().map(|v| v.max(0.0).powi(2)).sum::<f64>().sqrt();
    let inside = q.iter().copied().fold(f64::NEG_INFINITY, f64::max).min(0.0);
    outside + inside
}

/// An axis-aligned box.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BoxSolid {
    pub min: Vec3,
    pub max: Vec3,
}

impl Obstacle for BoxSolid {
    fn signed_distance(&self, p: Vec3) -> Result<f64, ObstacleError> {
        let c = (self.min + self.max) / 2.0;
        let h = (self.max - self.min) / 2.0;
        Ok(box_distance(&[(p.x - c.x).abs() - h.x, (p.y - c.y).abs() - h.y, (p.z - c.z).abs() - h.z]))
    }
    fn box_bounds(&self, min: Vec3, max: Vec3) -> Option<Result<(f64, f64), ObstacleError>> {
        let c = (self.min + self.max) / 2.0;
        let h = (self.max - self.min) / 2.0;
        let (x, y, z) = (abs_range(min.x, max.x, c.x, h.x), abs_range(min.y, max.y, c.y, h.y), abs_range(min.z, max.z, c.z, h.z));
        Some(Ok((box_distance(&[x.0, y.0, z.0]), box_distance(&[x.1, y.1, z.1]))))
    }
    fn bounds(&self) -> (Vec3, Vec3) {
        (self.min, self.max)
    }
    fn min_over_disc(&self, center: Vec3, normal: Vec3, radius: f64) -> Option<Result<f64, ObstacleError>> {
        if !along_z(normal) {
            return None;
        }
        let c = (self.min + self.max) / 2.0;
        let h = (self.max - self.min) / 2.0;
        let sd2 = |p: Vec2| box_distance(&[(p.x - c.x).abs() - h.x, (p.y - c.y).abs() - h.y]);
        slab_disc(sd2, Vec2::new(center.x, center.y), radius, (center.z - c.z).abs() - h.z).map(Ok)
    }
}

/// A cylinder along Z.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CylinderSolid {
    pub center: Vec2,
    pub radius: f64,
    pub z_min: f64,
    pub z_max: f64,
}

impl Obstacle for CylinderSolid {
    fn signed_distance(&self, p: Vec3) -> Result<f64, ObstacleError> {
        let rho = Vec2::new(p.x, p.y).dist(self.center);
        let (zc, hz) = ((self.z_min + self.z_max) / 2.0, (self.z_max - self.z_min) / 2.0);
        Ok(box_distance(&[rho - self.radius, (p.z - zc).abs() - hz]))
    }
    fn min_over_disc(&self, center: Vec3, normal: Vec3, radius: f64) -> Option<Result<f64, ObstacleError>> {
        if !along_z(normal) {
            return None;
        }
        let (zc, hz) = ((self.z_min + self.z_max) / 2.0, (self.z_max - self.z_min) / 2.0);
        let sd2 = |p: Vec2| p.dist(self.center) - self.radius;
        slab_disc(sd2, Vec2::new(center.x, center.y), radius, (center.z - zc).abs() - hz).map(Ok)
    }
    fn box_bounds(&self, min: Vec3, max: Vec3) -> Option<Result<(f64, f64), ObstacleError>> {
        let (zc, hz) = ((self.z_min + self.z_max) / 2.0, (self.z_max - self.z_min) / 2.0);
        // The nearest and furthest of the XY rectangle from the axis.
        let near = Vec2::new(self.center.x.clamp(min.x, max.x), self.center.y.clamp(min.y, max.y)).dist(self.center);
        let far = Vec2::new(
            (min.x - self.center.x).abs().max((max.x - self.center.x).abs()),
            (min.y - self.center.y).abs().max((max.y - self.center.y).abs()),
        )
        .len();
        Some(Ok(slab_bounds((near - self.radius, far - self.radius), abs_range(min.z, max.z, zc, hz))))
    }
    fn bounds(&self) -> (Vec3, Vec3) {
        let r = self.radius;
        (Vec3::new(self.center.x - r, self.center.y - r, self.z_min), Vec3::new(self.center.x + r, self.center.y + r, self.z_max))
    }
}

/// The half-space behind a plane, clipped to a box: material where `(p − origin)·normal ≤ 0`
/// (`normal` unit, pointing out of the material) inside `extent`. A machine table, for example:
/// past its edge there is no table. Its distance is the larger of the plane's and the box's,
/// exact in sign and 1-Lipschitz like every solid's, and its bounds are the box.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HalfSpace {
    pub origin: Vec3,
    pub normal: Vec3,
    /// The box the half-space is clipped to.
    pub extent: (Vec3, Vec3),
}

impl HalfSpace {
    fn plane(&self, p: Vec3) -> f64 {
        (p - self.origin).dot(self.normal)
    }
    fn clip(&self) -> BoxSolid {
        BoxSolid { min: self.extent.0, max: self.extent.1 }
    }
}

impl Obstacle for HalfSpace {
    fn signed_distance(&self, p: Vec3) -> Result<f64, ObstacleError> {
        Ok(self.plane(p).max(self.clip().signed_distance(p)?))
    }
    fn min_over_disc(&self, center: Vec3, normal: Vec3, radius: f64) -> Option<Result<f64, ObstacleError>> {
        // The plane alone is linear: least at the rim point furthest against the plane's normal
        // (anywhere when the disc is parallel to the plane). The clipped solid is never nearer
        // than the plane, so where the box is no further than the plane at that point, its
        // value there is the least; otherwise this does not say.
        let along = self.normal.dot(normal);
        let across = self.normal - normal * along;
        let q = match across.normalized() {
            Some(u) if across.len() > 1e-12 => center - u * radius,
            _ => center,
        };
        let least = self.plane(q);
        match self.clip().signed_distance(q) {
            // (Within rounding: a box level with the plane there, as a table's top is.)
            Ok(b) if b <= least + 1e-9 => Some(Ok(least)),
            Ok(_) => None,
            Err(e) => Some(Err(e)),
        }
    }
    fn box_bounds(&self, min: Vec3, max: Vec3) -> Option<Result<(f64, f64), ObstacleError>> {
        let d = self.plane((min + max) / 2.0);
        let h = (max - min) / 2.0;
        let spread = (self.normal.x * h.x).abs() + (self.normal.y * h.y).abs() + (self.normal.z * h.z).abs();
        match self.clip().box_bounds(min, max)? {
            Ok((lo, hi)) => Some(Ok(((d - spread).max(lo), (d + spread).max(hi)))),
            Err(e) => Some(Err(e)),
        }
    }
    fn bounds(&self) -> (Vec3, Vec3) {
        self.extent
    }
}

/// A region of lines and arcs (holes allowed) extruded along Z from `z_min` to `z_max`: every
/// 2.5D part (a pocket with islands, a slot, a boss). Exact.
#[derive(Clone, Debug, PartialEq)]
pub struct Prism {
    segs: Vec<Seg2>,
    lo: Vec2,
    hi: Vec2,
    z_min: f64,
    z_max: f64,
}

impl Prism {
    /// # Errors
    /// [`ObstacleError::Unsupported`] for a segment other than a line or an arc, a non-finite
    /// coordinate, or an empty Z range.
    pub fn new(region: &Region2, z_min: f64, z_max: f64) -> Result<Prism, ObstacleError> {
        if !(z_min.is_finite() && z_max.is_finite() && z_max > z_min) {
            return Err(ObstacleError::Unsupported(format!("the prism's Z range {z_min} to {z_max} is empty")));
        }
        let segs: Vec<Seg2> = region.loops().flat_map(|l| l.segs.iter().copied()).collect();
        if segs.is_empty() {
            return Err(ObstacleError::Unsupported("the region has no boundary".into()));
        }
        let (mut lo, mut hi) = (Vec2::new(f64::INFINITY, f64::INFINITY), Vec2::new(f64::NEG_INFINITY, f64::NEG_INFINITY));
        for s in &segs {
            let ok = match *s {
                Seg2::Line { a, b } => a.x.is_finite() && a.y.is_finite() && b.x.is_finite() && b.y.is_finite(),
                Seg2::Arc { center, radius, start, sweep } => {
                    center.x.is_finite() && center.y.is_finite() && radius.is_finite() && radius > 0.0 && start.is_finite() && sweep.is_finite()
                }
                _ => return Err(ObstacleError::Unsupported("a prism takes lines and arcs only".into())),
            };
            if !ok {
                return Err(ObstacleError::Unsupported("a segment has a coordinate that is not a finite number".into()));
            }
            let b = s.bounds();
            lo = Vec2::new(lo.x.min(b.min.x), lo.y.min(b.min.y));
            hi = Vec2::new(hi.x.max(b.max.x), hi.y.max(b.max.y));
        }
        Ok(Prism { segs, lo, hi, z_min, z_max })
    }

    /// Whether `p` is inside the region (even-odd over every loop).
    fn inside(&self, p: Vec2) -> bool {
        let mut crossings = 0usize;
        for s in &self.segs {
            match *s {
                Seg2::Line { a, b } => {
                    if (a.y > p.y) != (b.y > p.y) {
                        let x = a.x + (p.y - a.y) * (b.x - a.x) / (b.y - a.y);
                        if x > p.x {
                            crossings += 1;
                        }
                    }
                }
                Seg2::Arc { center, radius, start, sweep } => {
                    // The circle meets the ray's line at two x; each counts when on the arc
                    // (half-open at the arc's end) and right of p.
                    let dy = p.y - center.y;
                    let h2 = radius * radius - dy * dy;
                    if h2 <= 0.0 {
                        continue;
                    }
                    let h = h2.sqrt();
                    for x in [center.x - h, center.x + h] {
                        if x <= p.x {
                            continue;
                        }
                        let angle = dy.atan2(x - center.x);
                        let along = if sweep >= 0.0 {
                            (angle - start).rem_euclid(std::f64::consts::TAU)
                        } else {
                            (start - angle).rem_euclid(std::f64::consts::TAU)
                        };
                        if along < sweep.abs() {
                            crossings += 1;
                        }
                    }
                }
                _ => {}
            }
        }
        crossings % 2 == 1
    }

    /// The signed distance in the plane.
    fn distance_2d(&self, p: Vec2) -> f64 {
        let d = self.segs.iter().map(|s| s.distance_to(p)).fold(f64::INFINITY, f64::min);
        if self.inside(p) { -d } else { d }
    }
}

impl Obstacle for Prism {
    fn signed_distance(&self, p: Vec3) -> Result<f64, ObstacleError> {
        let d2 = self.distance_2d(Vec2::new(p.x, p.y));
        let (zc, hz) = ((self.z_min + self.z_max) / 2.0, (self.z_max - self.z_min) / 2.0);
        Ok(box_distance(&[d2, (p.z - zc).abs() - hz]))
    }
    fn min_over_disc(&self, center: Vec3, normal: Vec3, radius: f64) -> Option<Result<f64, ObstacleError>> {
        if !along_z(normal) {
            return None;
        }
        let (zc, hz) = ((self.z_min + self.z_max) / 2.0, (self.z_max - self.z_min) / 2.0);
        slab_disc(|p| self.distance_2d(p), Vec2::new(center.x, center.y), radius, (center.z - zc).abs() - hz).map(Ok)
    }
    fn box_bounds(&self, min: Vec3, max: Vec3) -> Option<Result<(f64, f64), ObstacleError>> {
        let (zc, hz) = ((self.z_min + self.z_max) / 2.0, (self.z_max - self.z_min) / 2.0);
        let sd2 = self.distance_2d(Vec2::new((min.x + max.x) / 2.0, (min.y + max.y) / 2.0));
        let r = (max.x - min.x).hypot(max.y - min.y) / 2.0;
        Some(Ok(slab_bounds((sd2 - r, sd2 + r), abs_range(min.z, max.z, zc, hz))))
    }
    fn bounds(&self) -> (Vec3, Vec3) {
        (Vec3::new(self.lo.x, self.lo.y, self.z_min), Vec3::new(self.hi.x, self.hi.y, self.z_max))
    }
}

/// Several solids as one (a part made of bodies, a vise of two jaws). Each member's
/// [`Obstacle::bounds`] is taken as its extent, as [`crate::check_part`] takes it: a member whose
/// box is further away than the nearest found so far is not measured.
pub struct Union(pub Vec<Box<dyn Obstacle>>);

impl Obstacle for Union {
    fn signed_distance(&self, p: Vec3) -> Result<f64, ObstacleError> {
        let mut d = f64::INFINITY;
        for o in &self.0 {
            // A member whose box is no nearer than the best so far cannot lower it.
            if box_gap((p, p), o.bounds()) >= d {
                continue;
            }
            d = d.min(o.signed_distance(p)?);
        }
        Ok(d)
    }
    fn signed_distance_over(&self, p: Vec3, want: f64) -> Result<f64, ObstacleError> {
        let mut d = f64::INFINITY;
        for o in &self.0 {
            if box_gap((p, p), o.bounds()) >= d {
                continue;
            }
            d = d.min(o.signed_distance_over(p, want)?);
        }
        Ok(d)
    }
    fn signed_distances(&self, points: &[Vec3]) -> Result<Vec<f64>, ObstacleError> {
        let mut d = vec![f64::INFINITY; points.len()];
        for o in &self.0 {
            // Each member answers together the points its box could still bring nearer.
            let (at, ps): (Vec<usize>, Vec<Vec3>) = points
                .iter()
                .enumerate()
                .filter(|&(i, &p)| box_gap((p, p), o.bounds()) < d.get(i).copied().unwrap_or(f64::INFINITY))
                .map(|(i, &p)| (i, p))
                .unzip();
            if ps.is_empty() {
                continue;
            }
            for (i, v) in at.into_iter().zip(o.signed_distances(&ps)?) {
                if let Some(slot) = d.get_mut(i) {
                    *slot = slot.min(v);
                }
            }
        }
        Ok(d)
    }
    fn min_over_disc(&self, center: Vec3, normal: Vec3, radius: f64) -> Option<Result<f64, ObstacleError>> {
        let mut d = f64::INFINITY;
        for o in &self.0 {
            match o.min_over_disc(center, normal, radius)? {
                Ok(v) => d = d.min(v),
                Err(e) => return Some(Err(e)),
            }
        }
        Some(Ok(d))
    }
    fn misses_cylinder(&self, base: Vec3, axis: Vec3, h0: f64, h1: f64, radius: f64) -> Option<Result<bool, ObstacleError>> {
        // Missed by the union only when missed by every member.
        for o in &self.0 {
            match o.misses_cylinder(base, axis, h0, h1, radius)? {
                Ok(true) => {}
                other => return Some(other),
            }
        }
        Some(Ok(true))
    }
    fn box_bounds(&self, min: Vec3, max: Vec3) -> Option<Result<(f64, f64), ObstacleError>> {
        // The least of the members: bounded by the least of their bounds.
        let (mut lo, mut hi) = (f64::INFINITY, f64::INFINITY);
        for o in &self.0 {
            // A member whose box is no nearer than the least so far changes neither bound that
            // is relied on (the upper bound only grows, and stays one).
            if box_gap((min, max), o.bounds()) >= lo {
                continue;
            }
            match member_bounds(o.as_ref(), min, max) {
                Ok((l, h)) => (lo, hi) = (lo.min(l), hi.min(h)),
                Err(e) => return Some(Err(e)),
            }
        }
        Some(Ok((lo, hi)))
    }
    fn bounds(&self) -> (Vec3, Vec3) {
        let mut it = self.0.iter().map(|o| o.bounds());
        let first = it.next().unwrap_or((Vec3::ZERO, Vec3::ZERO));
        it.fold(first, |(a, b), (c, d)| (a.min(c), b.max(d)))
    }
}

/// One solid less another (a block with a pocket).
pub struct Difference(pub Box<dyn Obstacle>, pub Box<dyn Obstacle>);

impl Obstacle for Difference {
    fn signed_distance(&self, p: Vec3) -> Result<f64, ObstacleError> {
        Ok(self.0.signed_distance(p)?.max(-self.1.signed_distance(p)?))
    }
    fn signed_distance_over(&self, p: Vec3, want: f64) -> Result<f64, ObstacleError> {
        Ok(self.0.signed_distance_over(p, want)?.max(-self.1.signed_distance(p)?))
    }
    fn signed_distances(&self, points: &[Vec3]) -> Result<Vec<f64>, ObstacleError> {
        let a = self.0.signed_distances(points)?;
        let b = self.1.signed_distances(points)?;
        Ok(a.into_iter().zip(b).map(|(a, b)| a.max(-b)).collect())
    }
    fn box_bounds(&self, min: Vec3, max: Vec3) -> Option<Result<(f64, f64), ObstacleError>> {
        // max(a, −b), through the members' bounds.
        let a = match member_bounds(self.0.as_ref(), min, max) {
            Ok(a) => a,
            Err(e) => return Some(Err(e)),
        };
        let b = match member_bounds(self.1.as_ref(), min, max) {
            Ok(b) => b,
            Err(e) => return Some(Err(e)),
        };
        Some(Ok((a.0.max(-b.1), a.1.max(-b.0))))
    }
    fn bounds(&self) -> (Vec3, Vec3) {
        self.0.bounds()
    }
}

/// One height of an [`EdgeChamfer`]: the loops of `outline` (lines and arcs, in the plane at
/// `top`) with the material on one side, and the chamfer's two legs.
#[derive(Clone, Debug, PartialEq)]
struct ChamferedLoops {
    outline: Prism,
    /// The material is inside `outline` (a profile chamfered from outside); else outside it (a
    /// hole's edge chamfered from inside).
    material_inside: bool,
    top: f64,
    /// The leg across the top face, from the edge into the material, mm.
    across: f64,
    /// The leg down the wall, from the top face, mm.
    down: f64,
    /// A round of radius `across` (= `down`) tangent to both faces instead of a straight chamfer.
    round: bool,
    /// Only along these pieces of the loop ([`EdgeChamfer::along`]); empty: all of it.
    run: Vec<RunPiece>,
    /// The tool's own round past each end of the run where the edge goes on smoothly.
    rounds: Vec<EndRound>,
}

/// The tool where it stops at the end of a run, a point and the way out past it: what its round
/// cuts beyond the end can't be left standing.
#[derive(Clone, Debug, PartialEq)]
struct EndRound {
    end: Vec2,
    out: Vec2,
    tool: RunTool,
    /// Each stop's tool axis, and its tip's depth below the top.
    stops: Vec<(Vec2, f64)>,
}

/// The tool of an edge chamfered on its own ([`EdgeChamfer::along`]).
#[derive(Clone, Debug, PartialEq)]
pub struct RunTool {
    pub radius: f64,
    /// Its corner radius (a ball: `radius`; a flat end mill: 0). A pointed tool has none.
    pub corner: f64,
    /// Half a pointed tool's included angle.
    pub half_angle: Option<f64>,
    /// The radius of the flat at a pointed tool's tip, 0 for a sharp one.
    pub flat: f64,
    /// Each pass's distance from the edge to the tool's axis (away from the part) and its tip's
    /// depth below the top.
    pub passes: Vec<(f64, f64)>,
}

impl RunTool {
    /// The signed distance to the tool, `off` its axis and `up` from its tip.
    fn signed_distance(&self, off: f64, up: f64) -> f64 {
        if let Some(half) = self.half_angle {
            let (sin, cos) = (half.sin(), half.cos());
            return ((off - self.flat) * cos - up * sin).max(off - self.radius).max(-up);
        }
        let (x, y) = (off - (self.radius - self.corner), self.corner - up);
        x.max(0.0).hypot(y.max(0.0)) + x.max(y).min(0.0) - self.corner
    }
}

/// A line, or an arc of no more than a quarter turn, of an edge chamfered on its own.
#[derive(Clone, Debug, PartialEq)]
struct RunPiece {
    seg: Seg2,
    /// Where the run stops at this piece: a point and the way out past it. Nothing beyond the line
    /// square to the run there is asked for.
    ends: Vec<(Vec2, Vec2)>,
}

impl ChamferedLoops {
    /// The signed distance to the triangle of material the chamfer takes off, swept along the
    /// loops: inside it the point is less than `across` into the material and less than `down`
    /// below the top, under the chamfer's line between the two legs' ends. Exact in sign and
    /// 1-Lipschitz (the depth below the top and the distance into the material change at right
    /// angles to each other, each by at most the distance moved).
    fn signed_distance(&self, p: Vec3) -> f64 {
        let at = Vec2::new(p.x, p.y);
        let section = self.outline.distance_2d(at);
        let into = if self.material_inside { -section } else { section };
        let below = self.top - p.z;
        if self.run.is_empty() {
            return self.corner(into, below);
        }
        // Along a run: the same corner measured from each of its pieces, on the material's side
        // of the loop and short of the run's ends, and the tool's round past them. Every term is
        // 1-Lipschitz, so the union is.
        let rounds = self.rounds.iter().map(|r| {
            let tool = r.stops.iter().map(|(axis, depth)| r.tool.signed_distance(axis.dist(at), depth - below)).fold(f64::INFINITY, f64::min);
            tool.max(-into).max(-below).max((r.end - at).dot(r.out))
        });
        self.run
            .iter()
            .map(|r| {
                let past = r.ends.iter().map(|(e, out)| (at - *e).dot(*out)).fold(-into, f64::max);
                self.corner(r.seg.distance_to(at), below).max(past)
            })
            .chain(rounds)
            .fold(f64::INFINITY, f64::min)
    }

    /// The signed distance in the edge's cross-section, `into` the material from the edge and
    /// `below` the top.
    fn corner(&self, into: f64, below: f64) -> f64 {
        let (w, v) = (self.across, self.down);
        if self.round {
            // The square of the two legs less the round's disc about its far corner: each term
            // changes by at most the distance moved, the disc's too (the two directions are at
            // right angles).
            let disc = w - (w - into).hypot(w - below);
            return (-below).max(-into).max(into - w).max(below - w).max(disc);
        }
        let face = (into * v + below * w - w * v) / w.hypot(v);
        (-below).max(-into).max(face)
    }
}

/// The material a 2D chamfer is asked to take off a part's edges: at each height, a triangle
/// (`across` into the top face, `down` the wall) swept along the picked loops. A part check of a
/// chamfer runs against the part [`Less`] this, so the chamfer asked for is not a gouge while
/// anything deeper, on another edge, or into a wall or floor still is (the coordinator,
/// 2026-12-22, a shop part: chamfers on sharp edges read as gouges).
#[derive(Clone, Debug, PartialEq)]
pub struct EdgeChamfer {
    levels: Vec<ChamferedLoops>,
    lo: Vec3,
    hi: Vec3,
}

impl EdgeChamfer {
    /// The chamfer `across` wide on the top face and `down` deep on the wall, at `top`, round
    /// every loop of `regions` (material inside each) and of `openings` (material outside each).
    /// Several calls' answers join with [`EdgeChamfer::join`].
    ///
    /// # Errors
    /// [`ObstacleError::Unsupported`] for legs that are not finite and above 0, a height that is
    /// not finite, nothing to chamfer, or a region a [`Prism`] cannot take.
    pub fn new(regions: &[Region2], openings: &[Region2], top: f64, across: f64, down: f64) -> Result<EdgeChamfer, ObstacleError> {
        EdgeChamfer::made(regions, openings, top, across, down, false)
    }

    /// [`EdgeChamfer::new`] for an edge round of `radius`, tangent to the top face and the wall:
    /// what a round takes off the corner.
    ///
    /// # Errors
    /// As [`EdgeChamfer::new`].
    pub fn rounded(regions: &[Region2], openings: &[Region2], top: f64, radius: f64) -> Result<EdgeChamfer, ObstacleError> {
        EdgeChamfer::made(regions, openings, top, radius, radius, true)
    }

    fn made(regions: &[Region2], openings: &[Region2], top: f64, across: f64, down: f64, round: bool) -> Result<EdgeChamfer, ObstacleError> {
        if !(across.is_finite() && across > 0.0 && down.is_finite() && down > 0.0 && top.is_finite()) {
            return Err(ObstacleError::Unsupported(format!("a chamfer {across} across and {down} down at {top} cannot be measured")));
        }
        let mut levels = Vec::new();
        for (r, material_inside) in regions.iter().map(|r| (r, true)).chain(openings.iter().map(|r| (r, false))) {
            let outline = Prism::new(r, top - down, top)?;
            levels.push(ChamferedLoops { outline, material_inside, top, across, down, round, run: Vec::new(), rounds: Vec::new() });
        }
        EdgeChamfer::of(levels)
    }

    /// The chamfer (or, with `round`, the round of radius `across`) along `run` alone: edges of
    /// `area`'s outline, end to end in its direction. Where the outline turns away from the
    /// material at an end of the run, the chamfer's face runs straight on until it leaves the
    /// part, as a chamfer modelled on that edge does. Where the outline goes on smoothly, `tool`'s
    /// own round past the end is part of it (Verify Vera, 2026-12-23: the tool can't stop there
    /// without it). Everywhere else it stops square at the end.
    ///
    /// # Errors
    /// As [`EdgeChamfer::new`].
    #[allow(clippy::too_many_arguments)]
    pub fn along(
        area: &Region2,
        run: &[Seg2],
        material_inside: bool,
        top: f64,
        across: f64,
        down: f64,
        round: bool,
        tool: Option<&RunTool>,
    ) -> Result<EdgeChamfer, ObstacleError> {
        let one = std::slice::from_ref(area);
        let (regions, openings) = if material_inside { (one, &[][..]) } else { (&[][..], one) };
        let mut made = EdgeChamfer::made(regions, openings, top, across, down, round)?;
        let (Some(first), Some(last)) = (run.first(), run.last()) else {
            return Err(ObstacleError::Unsupported("a chamfer with no edges".into()));
        };
        let mut pieces: Vec<RunPiece> = Vec::new();
        for s in run {
            let n = match *s {
                Seg2::Arc { sweep, .. } => (sweep.abs() / std::f64::consts::FRAC_PI_2 - 1e-9).ceil().clamp(1.0, 4.0) as usize,
                _ => 1,
            };
            for k in 0..n {
                pieces.push(RunPiece { seg: s.part(k as f64 / n as f64, (k + 1) as f64 / n as f64), ends: Vec::new() });
            }
        }
        // How far the chamfer's face runs on past an end whose run goes `along` it, where the
        // outline goes on `next`: the turn's `across / tan`, 0 with no turn or one the other way.
        let on = |along: Vec2, next: Option<Vec2>, left: bool| {
            let Some(next) = next else { return 0.0 };
            let turn = if left { along.cross(next) } else { -along.cross(next) };
            if turn < 1e-3 { 0.0 } else { (across * along.dot(next) / turn).max(0.0) }
        };
        let meets = |a: Vec2, b: Vec2| a.dist(b) < 1e-6;
        let (Some(t0), Some(t1)) = (first.start_tangent().normalized(), last.end_tangent().normalized()) else {
            return Err(ObstacleError::Unsupported("an edge with no direction".into()));
        };
        let (s, e) = (first.start(), last.end());
        let after = area.loops().flat_map(|l| l.segs.iter()).find(|g| meets(g.start(), e)).and_then(|g| g.start_tangent().normalized());
        let before = area.loops().flat_map(|l| l.segs.iter()).find(|g| meets(g.end(), s)).and_then(|g| g.end_tangent().normalized());
        // Walked backward the area is on the other hand.
        let mut rounds = Vec::new();
        let end_piece = pieces.len().saturating_sub(1);
        for (at, from, out, next, left) in [(0, s, -t0, before.map(|t| -t), !material_inside), (end_piece, e, t1, after, material_inside)] {
            let far = on(out, next, left);
            let end = from + out * far;
            if far > 1e-9 {
                pieces.push(RunPiece { seg: Seg2::Line { a: from, b: end }, ends: vec![(end, out), (from, -out)] });
            }
            if let Some(p) = pieces.get_mut(at) {
                p.ends.push((from, out));
            }
            // An end inside one of the outline's segments, or where the next goes the same way.
            let smooth = next.is_none_or(|n| out.dot(n) > 0.0 && out.cross(n).abs() < 1e-3);
            if let Some(tool) = tool.filter(|_| smooth) {
                // Away from the part, square to the edge.
                let air = if left { Vec2::new(out.y, -out.x) } else { Vec2::new(-out.y, out.x) };
                let stops = tool.passes.iter().map(|(off, depth)| (from + air * *off, *depth)).collect();
                rounds.push(EndRound { end: from, out, tool: tool.clone(), stops });
            }
        }
        for l in &mut made.levels {
            l.run.clone_from(&pieces);
            l.rounds.clone_from(&rounds);
        }
        EdgeChamfer::of(made.levels)
    }

    /// Both chamfers as one: each takes off its own material.
    ///
    /// # Errors
    /// None in practice: both are already measurable.
    pub fn join(self, other: EdgeChamfer) -> Result<EdgeChamfer, ObstacleError> {
        EdgeChamfer::of(self.levels.into_iter().chain(other.levels).collect())
    }

    fn of(levels: Vec<ChamferedLoops>) -> Result<EdgeChamfer, ObstacleError> {
        if levels.is_empty() {
            return Err(ObstacleError::Unsupported("a chamfer with no edges".into()));
        }
        let (mut lo, mut hi) =
            (Vec3::new(f64::INFINITY, f64::INFINITY, f64::INFINITY), Vec3::new(f64::NEG_INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY));
        for l in &levels {
            // A run's material is within `across` of its pieces.
            for b in l.run.iter().map(|p| p.seg.bounds()) {
                lo = lo.min(Vec3::new(b.min.x - l.across, b.min.y - l.across, l.top - l.down));
                hi = hi.max(Vec3::new(b.max.x + l.across, b.max.y + l.across, l.top));
            }
            for r in &l.rounds {
                for (axis, depth) in &r.stops {
                    let t = r.tool.radius;
                    lo = lo.min(Vec3::new(axis.x - t, axis.y - t, l.top - depth.max(l.down)));
                    hi = hi.max(Vec3::new(axis.x + t, axis.y + t, l.top));
                }
            }
            if !l.run.is_empty() {
                continue;
            }
            // A hole's material reaches `across` past its loops; a profile's stays inside them.
            let (a, b) = l.outline.bounds();
            let grow = if l.material_inside { 0.0 } else { l.across };
            lo = lo.min(Vec3::new(a.x - grow, a.y - grow, a.z));
            hi = hi.max(Vec3::new(b.x + grow, b.y + grow, b.z));
        }
        Ok(EdgeChamfer { levels, lo, hi })
    }
}

impl Obstacle for EdgeChamfer {
    fn signed_distance(&self, p: Vec3) -> Result<f64, ObstacleError> {
        Ok(self.levels.iter().map(|l| l.signed_distance(p)).fold(f64::INFINITY, f64::min))
    }
    fn bounds(&self) -> (Vec3, Vec3) {
        (self.lo, self.hi)
    }
}

/// One hole's (or boss's) material in [`HoleCuts`], turned about an upright axis.
#[derive(Clone, Copy, Debug, PartialEq)]
struct TurnedCut {
    at: Vec2,
    bottom: f64,
    top: f64,
    shape: TurnedShape,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum TurnedShape {
    /// A thread in a hole: everything within `radius` of the axis.
    Bore { radius: f64 },
    /// A thread on a boss: from `inner` out to the boss's own `outer`.
    Ring { inner: f64, outer: f64 },
    /// A countersink: `radius` at the top, its side at an angle to the axis given by its
    /// tangent `slope`.
    Cone { radius: f64, slope: f64 },
}

impl TurnedCut {
    /// Exact in sign and 1-Lipschitz: the greatest of the distances to each bounding face.
    fn signed_distance(&self, p: Vec3) -> f64 {
        let r = Vec2::new(p.x, p.y).distance(self.at);
        let side = match self.shape {
            TurnedShape::Bore { radius } => r - radius,
            TurnedShape::Ring { inner, outer } => (inner - r).max(r - outer),
            // The cone's radius falls by `slope` for each mm below the top; square to its side.
            TurnedShape::Cone { radius, slope } => (r - radius + (self.top - p.z) * slope) / (1.0 + slope * slope).sqrt(),
        };
        side.max(p.z - self.top).max(self.bottom - p.z)
    }

    /// The heights over the plane Z0 at which a disc of `radius` whose centre is `off` from the
    /// axis lies whole in the cut.
    fn holds_disc(&self, off: f64, radius: f64) -> Option<(f64, f64)> {
        let low = match self.shape {
            TurnedShape::Bore { radius: r } => (off + radius <= r).then_some(self.bottom)?,
            TurnedShape::Ring { .. } => return None,
            // Whole from where the cone has opened out to it.
            TurnedShape::Cone { radius: r, slope } => self.bottom.max(self.top - (r - off - radius) / slope),
        };
        (low < self.top).then_some((low, self.top))
    }

    fn reach(&self) -> f64 {
        match self.shape {
            TurnedShape::Bore { radius } | TurnedShape::Cone { radius, .. } => radius,
            TurnedShape::Ring { outer, .. } => outer,
        }
    }
}

/// The material a tap, a thread mill or a hole chamfer is asked to take off the part at each hole
/// (or boss) it was given: a thread out to its major diameter (down to its minor on a boss)
/// between its own top and bottom, a countersink down its own cone. The part is modelled at the
/// tap drill size, so a tap in its own hole read as a gouge along the whole thread (George's
/// comparison parts, 2026-12-22). The part check runs those operations against the part [`Less`]
/// this: past the floor, wider than the thread, or in another hole is still a gouge.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct HoleCuts {
    cuts: Vec<TurnedCut>,
}

impl HoleCuts {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.cuts.is_empty()
    }

    fn push(&mut self, at: Vec2, (bottom, top): (f64, f64), shape: TurnedShape) -> Result<(), ObstacleError> {
        let sizes = match shape {
            TurnedShape::Bore { radius } => radius > 0.0 && radius.is_finite(),
            TurnedShape::Ring { inner, outer } => inner > 0.0 && inner < outer && outer.is_finite(),
            TurnedShape::Cone { radius, slope } => radius > 0.0 && radius.is_finite() && slope > 0.0 && slope.is_finite(),
        };
        if !(sizes && at.x.is_finite() && at.y.is_finite() && bottom.is_finite() && top.is_finite() && bottom < top) {
            return Err(ObstacleError::Unsupported(format!("a cut {shape:?} from {top} down to {bottom} cannot be measured")));
        }
        self.cuts.push(TurnedCut { at, bottom, top, shape });
        Ok(())
    }

    /// A thread in the hole at `at`: out to `major_radius`, from `top` down to `bottom`.
    ///
    /// # Errors
    /// [`ObstacleError::Unsupported`] for a size that is not finite and above 0, or a top not
    /// above the bottom.
    pub fn thread(&mut self, at: Vec2, major_radius: f64, bottom: f64, top: f64) -> Result<(), ObstacleError> {
        self.push(at, (bottom, top), TurnedShape::Bore { radius: major_radius })
    }

    /// A thread on the boss at `at`, `boss_radius` as modelled, cut in to `minor_radius`.
    ///
    /// # Errors
    /// As [`HoleCuts::thread`], and a minor radius not under the boss's.
    pub fn boss_thread(&mut self, at: Vec2, minor_radius: f64, boss_radius: f64, bottom: f64, top: f64) -> Result<(), ObstacleError> {
        self.push(at, (bottom, top), TurnedShape::Ring { inner: minor_radius, outer: boss_radius })
    }

    /// A countersink at `at`: `top_radius` at `top`, narrowing by `slope` (the tangent of half
    /// the tool's point angle) for each mm down, to `bottom`.
    ///
    /// # Errors
    /// As [`HoleCuts::thread`].
    pub fn countersink(&mut self, at: Vec2, top_radius: f64, slope: f64, bottom: f64, top: f64) -> Result<(), ObstacleError> {
        self.push(at, (bottom, top), TurnedShape::Cone { radius: top_radius, slope })
    }
}

impl Obstacle for HoleCuts {
    fn signed_distance(&self, p: Vec3) -> Result<f64, ObstacleError> {
        Ok(self.cuts.iter().map(|c| c.signed_distance(p)).fold(f64::INFINITY, f64::min))
    }
    fn holds_cylinder(&self, base: Vec3, axis: Vec3, h0: f64, h1: f64, radius: f64) -> Option<(f64, f64)> {
        // Only a tool standing up in the hole: a cylinder leaning by any amount is not held.
        if axis.x != 0.0 || axis.y != 0.0 || axis.z != 1.0 {
            return None;
        }
        let at = Vec2::new(base.x, base.y);
        self.cuts.iter().find_map(|c| {
            let (low, high) = c.holds_disc(at.distance(c.at), radius)?;
            let (low, high) = ((low - base.z).max(h0), (high - base.z).min(h1));
            (low < high).then_some((low, high))
        })
    }
    fn bounds(&self) -> (Vec3, Vec3) {
        let (mut lo, mut hi) =
            (Vec3::new(f64::INFINITY, f64::INFINITY, f64::INFINITY), Vec3::new(f64::NEG_INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY));
        for c in &self.cuts {
            let r = c.reach();
            lo = lo.min(Vec3::new(c.at.x - r, c.at.y - r, c.bottom));
            hi = hi.max(Vec3::new(c.at.x + r, c.at.y + r, c.top));
        }
        (lo, hi)
    }
}

/// `solid` less `cut`, both borrowed: the part as a chamfer leaves it ([`EdgeChamfer`]). As
/// [`Difference`], and away from `cut`'s box it answers as `solid` does, so a flat of the tool on
/// a flat of the part is still measured whole there.
pub struct Less<'a, S: Obstacle + ?Sized, C: Obstacle + ?Sized> {
    pub solid: &'a S,
    pub cut: &'a C,
}

impl<S: Obstacle + ?Sized, C: Obstacle + ?Sized> Less<'_, S, C> {
    /// Whether the box `min..max` is clear of `cut`'s box, so `cut` changes nothing in it.
    fn clear_of_cut(&self, min: Vec3, max: Vec3) -> bool {
        box_gap((min, max), self.cut.bounds()) > 0.0
    }
}

impl<S: Obstacle + ?Sized, C: Obstacle + ?Sized> Obstacle for Less<'_, S, C> {
    fn signed_distance(&self, p: Vec3) -> Result<f64, ObstacleError> {
        // What stands in `cut` is that far from what is left whatever `solid` says of it, once
        // that is no more: `solid` is only asked for more than that (most of a chamfer mill on
        // its chamfer: 4,000 asks of the exact part and 800,000 cells on one toolpath).
        let gone = -self.cut.signed_distance(p)?;
        let left = self.solid.signed_distances_above(&[p], &[gone])?;
        left.first().map(|d| d.max(gone)).ok_or_else(|| ObstacleError::Failed("no distance for the point".into()))
    }
    fn signed_distance_over(&self, p: Vec3, want: f64) -> Result<f64, ObstacleError> {
        Ok(self.solid.signed_distance_over(p, want)?.max(-self.cut.signed_distance(p)?))
    }
    fn signed_distances(&self, points: &[Vec3]) -> Result<Vec<f64>, ObstacleError> {
        let gone: Vec<f64> = self.cut.signed_distances(points)?.into_iter().map(|d| -d).collect();
        let left = self.solid.signed_distances_above(points, &gone)?;
        Ok(left.into_iter().zip(gone).map(|(a, b)| a.max(b)).collect())
    }
    fn box_bounds(&self, min: Vec3, max: Vec3) -> Option<Result<(f64, f64), ObstacleError>> {
        if self.clear_of_cut(min, max) {
            return self.solid.box_bounds(min, max);
        }
        let b = match bounds_of(self.cut, min, max) {
            Ok(b) => b,
            Err(e) => return Some(Err(e)),
        };
        let a = match self.solid.box_bounds_above(min, max, -b.1).unwrap_or_else(|| bounds_of(self.solid, min, max)) {
            Ok(a) => a,
            Err(e) => return Some(Err(e)),
        };
        Some(Ok((a.0.max(-b.1), a.1.max(-b.0))))
    }
    fn min_over_disc(&self, center: Vec3, normal: Vec3, radius: f64) -> Option<Result<f64, ObstacleError>> {
        let r = Vec3::new(radius, radius, radius);
        if self.clear_of_cut(center - r, center + r) { self.solid.min_over_disc(center, normal, radius) } else { None }
    }
    fn misses_cylinder(&self, base: Vec3, axis: Vec3, h0: f64, h1: f64, radius: f64) -> Option<Result<bool, ObstacleError>> {
        // `cut` only takes material away: whatever `solid` misses, this misses.
        match self.solid.misses_cylinder(base, axis, h0, h1, radius) {
            Some(Ok(true)) => Some(Ok(true)),
            other => {
                let (a, b) = (base + axis * h0, base + axis * h1);
                let r = Vec3::new(radius, radius, radius);
                if self.clear_of_cut(a.min(b) - r, a.max(b) + r) {
                    return other;
                }
                // The heights `cut` holds whole are gone from the part: only the rest of the
                // cylinder is asked of `solid` (a tap flush in its own thread, which no point or
                // ball shows clear). An end the held heights reach leaves nothing there to ask.
                let (low, high) = self.cut.holds_cylinder(base, axis, h0, h1, radius)?;
                for (from, to) in [(h0, low), (high, h1)] {
                    if from < to {
                        match self.solid.misses_cylinder(base, axis, from, to, radius)? {
                            Ok(true) => {}
                            other => return Some(other),
                        }
                    }
                }
                Some(Ok(true))
            }
        }
    }
    fn corner_radius_cut(&self, tip: Vec3, axis: Vec3, radius: f64, corner: f64, depth: f64) -> Option<f64> {
        self.solid.corner_radius_cut(tip, axis, radius, corner, depth)
    }
    fn words_at(&self, p: Vec3) -> Option<String> {
        self.solid.words_at(p)
    }
    fn bounds(&self) -> (Vec3, Vec3) {
        self.solid.bounds()
    }
}

/// [`member_bounds`] for a solid of any type: its own bounds over the box, or the plain ones.
fn bounds_of<O: Obstacle + ?Sized>(o: &O, min: Vec3, max: Vec3) -> Result<(f64, f64), ObstacleError> {
    match o.box_bounds(min, max) {
        Some(b) => b,
        None => {
            let d = o.signed_distance((min + max) / 2.0)?;
            let r = (max - min).len() / 2.0;
            Ok((d - r, d + r))
        }
    }
}
