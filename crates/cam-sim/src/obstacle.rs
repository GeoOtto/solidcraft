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

    /// A box (min, max) containing the solid.
    fn bounds(&self) -> (Vec3, Vec3);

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
    fn bounds(&self) -> (Vec3, Vec3) {
        let r = self.radius;
        (Vec3::new(self.center.x - r, self.center.y - r, self.z_min), Vec3::new(self.center.x + r, self.center.y + r, self.z_max))
    }
}

/// The half-space behind a plane: material where `(p − origin)·normal ≤ 0` (`normal` unit,
/// pointing out of the material). A machine table, for example. Its bounds are the box given.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HalfSpace {
    pub origin: Vec3,
    pub normal: Vec3,
    /// What a caller should treat as the solid's extent (a half-space has none of its own).
    pub extent: (Vec3, Vec3),
}

impl Obstacle for HalfSpace {
    fn signed_distance(&self, p: Vec3) -> Result<f64, ObstacleError> {
        Ok((p - self.origin).dot(self.normal))
    }
    fn min_over_disc(&self, center: Vec3, normal: Vec3, radius: f64) -> Option<Result<f64, ObstacleError>> {
        // Linear: least at the rim, where the disc goes furthest against the plane's normal.
        let along = self.normal.dot(normal);
        Some(Ok((center - self.origin).dot(self.normal) - radius * (1.0 - along * along).max(0.0).sqrt()))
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
    fn bounds(&self) -> (Vec3, Vec3) {
        (Vec3::new(self.lo.x, self.lo.y, self.z_min), Vec3::new(self.hi.x, self.hi.y, self.z_max))
    }
}

/// Several solids as one (a part made of bodies, a vise of two jaws).
pub struct Union(pub Vec<Box<dyn Obstacle>>);

impl Obstacle for Union {
    fn signed_distance(&self, p: Vec3) -> Result<f64, ObstacleError> {
        let mut d = f64::INFINITY;
        for o in &self.0 {
            d = d.min(o.signed_distance(p)?);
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
    fn bounds(&self) -> (Vec3, Vec3) {
        self.0.bounds()
    }
}
