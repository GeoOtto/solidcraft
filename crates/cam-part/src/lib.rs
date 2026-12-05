//! SolidCraft CAM: the design's bodies as solids the simulation checks toolpaths against.
//!
//! [`PartSolid`] is a cam-sim [`Obstacle`] made from kernel [`Body`]s: the part, so a gouge
//! check measures the real model, and fixtures, so a collision check measures the real vise.
//! Its signed distance is the kernel's, on the exact geometry:
//! - **the sign** is the kernel's point classification (inside, outside, or on the boundary
//!   within the body's tolerance, which counts as 0);
//! - **the size** is the distance to the nearest point of the body's faces (as trimmed), by the
//!   kernel's minimum-distance solve.
//!
//! Far from a body (further than [`PartSolid::exact_within`] outside its exact box) the distance
//! to that box is given instead. It is never more than the true distance, so the check still
//! never misses anything and stays cheap where nothing is near; a clearance that far is past
//! what a check reports anyway (its `clearance_limit`).
//!
//! Taken away from another solid ([`solidcraft_cam_sim::Difference`] with this second), a
//! point more than `exact_within` from these bodies keeps its sign, and a depth deeper than
//! `exact_within` may be given as only that deep: still a gouge, never a miss.
//!
//! What it rests on: the kernel's minimum-distance solve is a solve, not a certified bound. A
//! solve that stopped at a point that is not the nearest would give a distance too large, and a
//! gouge shallower by that much. The tests here measure it against analytic distances.

#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]
#![forbid(unsafe_code)]

use solidcraft_cam_sim::{Obstacle, ObstacleError};
use solidcraft_kernel::{Body, PointClass};
use solidcraft_math::{Vec3, Vec3Geom};

#[cfg(test)]
mod tests;

/// The default reach of the exact measure outside a body's box, mm: cam-sim's default
/// `clearance_limit` of 5 mm, so every clearance a default check reports is exact.
pub const EXACT_WITHIN: f64 = 5.0;

/// One body and what is measured of it once.
struct Member {
    body: Body,
    faces: Vec<usize>,
    lo: Vec3,
    hi: Vec3,
}

/// The design's bodies (a part of one or more bodies, or a fixture) as one solid: their union.
pub struct PartSolid {
    members: Vec<Member>,
    lo: Vec3,
    hi: Vec3,
    exact_within: f64,
}

impl std::fmt::Debug for PartSolid {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PartSolid").field("bodies", &self.members.len()).field("lo", &self.lo).field("hi", &self.hi).finish()
    }
}

/// How far `p` is outside the box `lo..hi` (0 inside it).
fn box_gap(p: Vec3, lo: Vec3, hi: Vec3) -> f64 {
    let g = |v: f64, a: f64, b: f64| (a - v).max(v - b).max(0.0);
    let (x, y, z) = (g(p.x, lo.x, hi.x), g(p.y, lo.y, hi.y), g(p.z, lo.z, hi.z));
    (x * x + y * y + z * z).sqrt()
}

fn failed(what: &str, e: impl std::fmt::Display) -> ObstacleError {
    ObstacleError::Failed(format!("{what}: {e}"))
}

impl PartSolid {
    /// The solid of `bodies` (each a solid body of the design, in the design's coordinates).
    ///
    /// # Errors
    /// [`ObstacleError::Failed`] for no bodies, a body that is a sheet or a mesh the kernel cannot
    /// measure, or a body whose box the kernel cannot give.
    pub fn new(bodies: Vec<Body>) -> Result<PartSolid, ObstacleError> {
        if bodies.is_empty() {
            return Err(ObstacleError::Failed("a part solid needs at least one body".into()));
        }
        let mut members = Vec::with_capacity(bodies.len());
        let mut lo = Vec3::new(f64::INFINITY, f64::INFINITY, f64::INFINITY);
        let mut hi = -lo;
        for body in bodies {
            let b = body.exact_bounds().map_err(|e| failed("the body's box", e))?;
            let (blo, bhi) = (Vec3::new(b.min.x, b.min.y, b.min.z), Vec3::new(b.max.x, b.max.y, b.max.z));
            if !(blo.is_finite() && bhi.is_finite()) {
                return Err(ObstacleError::Failed("the body's box is not finite".into()));
            }
            lo = lo.min(blo);
            hi = hi.max(bhi);
            let faces = (0..body.face_count()).collect();
            members.push(Member { body, faces, lo: blo, hi: bhi });
        }
        Ok(PartSolid { members, lo, hi, exact_within: EXACT_WITHIN })
    }

    /// How far outside a body's box the exact measure reaches, mm; further out the distance to
    /// the box is given (never more than the true distance).
    #[must_use]
    pub fn exact_within(&self) -> f64 {
        self.exact_within
    }

    /// The same solid with the exact measure reaching `mm` outside each body's box: set it to at
    /// least the check's `clearance_limit` for every clearance it reports to be exact.
    #[must_use]
    pub fn with_exact_within(mut self, mm: f64) -> PartSolid {
        if mm.is_finite() && mm >= 0.0 {
            self.exact_within = mm;
        }
        self
    }

    /// One body's signed distance at `p`, exactly.
    fn exact(&self, m: &Member, p: Vec3) -> Result<f64, ObstacleError> {
        let class = m.body.classify_point(p).map_err(|e| failed("point classification", e))?;
        if class == PointClass::OnBoundary {
            return Ok(0.0);
        }
        let near = m.body.closest_to_point(&m.faces, &[], [p.x, p.y, p.z]).map_err(|e| failed("nearest point", e))?;
        let d = near.map(|c| c.distance).ok_or_else(|| ObstacleError::Failed(format!("the kernel found no nearest point to {p:?}")))?;
        if !(d.is_finite() && d >= 0.0) {
            return Err(ObstacleError::Failed(format!("the kernel's distance {d} at {p:?}")));
        }
        Ok(if class == PointClass::Inside { -d } else { d })
    }
}

impl Obstacle for PartSolid {
    fn signed_distance(&self, p: Vec3) -> Result<f64, ObstacleError> {
        if !p.is_finite() {
            return Err(ObstacleError::Failed(format!("the point {p:?} is not finite")));
        }
        let mut best = f64::INFINITY;
        for m in &self.members {
            let gap = box_gap(p, m.lo, m.hi);
            // Not nearer than the best so far, or far enough that its box will do.
            if gap >= best {
                continue;
            }
            let d = if gap > self.exact_within { gap } else { self.exact(m, p)? };
            best = best.min(d);
        }
        Ok(best)
    }

    fn box_bounds(&self, min: Vec3, max: Vec3) -> Option<Result<(f64, f64), ObstacleError>> {
        // Without asking the kernel: a box clear of every body's box is at least that far from
        // the bodies; anything else may reach inside one. No upper bound is claimed (far away
        // the distance given is only a lower one).
        let mut lo = f64::INFINITY;
        for m in &self.members {
            let g = box_box_gap((min, max), (m.lo, m.hi));
            if g <= 0.0 {
                return Some(Ok((f64::NEG_INFINITY, f64::INFINITY)));
            }
            lo = lo.min(g);
        }
        Some(Ok((lo, f64::INFINITY)))
    }

    fn bounds(&self) -> (Vec3, Vec3) {
        (self.lo, self.hi)
    }
}

/// How far apart two boxes are (0 when they touch or overlap).
fn box_box_gap(a: (Vec3, Vec3), b: (Vec3, Vec3)) -> f64 {
    let g = |lo0: f64, hi0: f64, lo1: f64, hi1: f64| (lo1 - hi0).max(lo0 - hi1).max(0.0);
    let (x, y, z) = (g(a.0.x, a.1.x, b.0.x, b.1.x), g(a.0.y, a.1.y, b.0.y, b.1.y), g(a.0.z, a.1.z, b.0.z, b.1.z));
    (x * x + y * y + z * z).sqrt()
}
