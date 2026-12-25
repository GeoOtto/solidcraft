//! How near a point comes to a flat face without facets, by the face's own edges.
//!
//! Its plane alone says too little: it runs on over every pocket and step beside the face, so a
//! tool roughing next to a big face left bare crosses the plane at every move, and each of those
//! points was left to the exact part (a Fusion job's Adaptive rough, 11 million points in an hour,
//! 2026-12-25). Inside its edges a flat face is its plane, so the edges, walked, say how near it is.

use solidcraft_math::{Vec3, Vec3Geom};

use crate::Member;
use crate::bound::SurfaceBound;
use crate::whole::EDGE_CHORD;

/// A place in the face's plane.
type At = [f64; 2];

/// A flat face and its edges in its plane.
pub(crate) struct Flat {
    origin: Vec3,
    /// Two directions along the plane, and the one square to it.
    axes: [Vec3; 3],
    runs: Vec<Run>,
}

/// Some lines of one edge, one after another.
struct Run {
    lo: At,
    hi: At,
    points: Vec<At>,
    /// How far the face may end from them.
    off: f64,
}

/// How many lines go in one run.
const RUN: usize = 16;

/// How near a point is to a face: no nearer than `least`, no further than `most`.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Near {
    pub(crate) least: f64,
    pub(crate) most: f64,
}

/// The long side over `a` and `b`.
fn length(a: f64, b: f64) -> f64 {
    (a * a + b * b).sqrt()
}

fn across(a: At, b: At) -> f64 {
    length(a[0] - b[0], a[1] - b[1])
}

fn off_line(p: At, a: At, b: At) -> f64 {
    let d = [b[0] - a[0], b[1] - a[1]];
    let long = d[0] * d[0] + d[1] * d[1];
    let at = if long > 0.0 { (((p[0] - a[0]) * d[0] + (p[1] - a[1]) * d[1]) / long).clamp(0.0, 1.0) } else { 0.0 };
    across(p, [a[0] + d[0] * at, a[1] + d[1] * at])
}

impl Flat {
    /// Every flat face of `faces` of `m`, by its number; one whose edges do not close is left out.
    pub(crate) fn of(m: &Member, faces: &[usize]) -> Vec<(usize, Flat)> {
        let flat: Vec<(usize, Vec3, Vec3)> = faces
            .iter()
            .filter_map(|&f| match &m.bounds.get(f)?.surface {
                SurfaceBound::Plane { origin, normal } => Some((f, *origin, normal.normalized()?)),
                _ => None,
            })
            .collect();
        if flat.is_empty() {
            return Vec::new();
        }
        let Ok(lines) = m.body.edge_polylines(EDGE_CHORD) else { return Vec::new() };
        flat.into_iter().filter_map(|(f, origin, normal)| Some((f, Flat::new(m, f, origin, normal, &lines)?))).collect()
    }

    fn new(m: &Member, face: usize, origin: Vec3, normal: Vec3, lines: &[Vec<Vec3>]) -> Option<Flat> {
        let least = if normal.x.abs() < 0.6 { Vec3::X } else { Vec3::Y };
        let u = normal.cross(least).normalized()?;
        let axes = [u, normal.cross(u), normal];
        let mut flat = Flat { origin, axes, runs: Vec::new() };
        let record = m.body.record();
        if record.edges.len() != lines.len() {
            return None;
        }
        for (edge, line) in record.edges.iter().zip(lines) {
            // One both of whose sides are this face's bounds nothing of it.
            let uses = edge.uses.iter().filter(|u| u.face as usize == face).count();
            if uses == 0 {
                continue;
            }
            let [first, .., last] = line.as_slice() else { return None };
            // Its lines from corner to corner, so that every loop closes: a curve may end short of
            // its corner by the corner's tolerance.
            let mut ends = Vec::with_capacity(2);
            for v in edge.vertices {
                let v = record.vertices.get(v as usize)?;
                ends.push((Vec3::new(v.point[0], v.point[1], v.point[2]), v.tolerance));
            }
            let [mut a, mut b] = <[(Vec3, f64); 2]>::try_from(ends).ok()?;
            if first.dist(a.0) + last.dist(b.0) > first.dist(b.0) + last.dist(a.0) {
                std::mem::swap(&mut a, &mut b);
            }
            let allowed = |t: f64| m.tolerance + edge.tolerance.max(t) + 2.0 * EDGE_CHORD;
            let (at_a, at_b) = (allowed(a.1), allowed(b.1));
            if !(first.dist(a.0) <= 2.0 * at_a && last.dist(b.0) <= 2.0 * at_b) {
                return None;
            }
            let points: Vec<At> = std::iter::once(&a.0).chain(line).chain([&b.0]).map(|p| flat.at(*p).0).collect();
            // A loose corner is said of its own edges, all along: the lines between are straight
            // from one to the other.
            let off = at_a.max(at_b);
            if !points.iter().flatten().all(|x| x.is_finite()) || !off.is_finite() {
                return None;
            }
            for i in (0..points.len() - 1).step_by(RUN) {
                let some = points.get(i..(i + RUN + 1).min(points.len()))?.to_vec();
                let (mut lo, mut hi) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
                for p in &some {
                    for k in 0..2 {
                        lo[k] = lo[k].min(p[k]);
                        hi[k] = hi[k].max(p[k]);
                    }
                }
                // Twice for one with the face on both sides, which leaves the count as it was.
                for _ in 0..uses {
                    flat.runs.push(Run { lo, hi, points: some.clone(), off });
                }
            }
        }
        (!flat.runs.is_empty()).then_some(flat)
    }

    /// Where `p` is over the plane, and how high.
    fn at(&self, p: Vec3) -> (At, f64) {
        let d = p - self.origin;
        ([d.dot(self.axes[0]), d.dot(self.axes[1])], d.dot(self.axes[2]))
    }

    pub(crate) fn normal(&self) -> Vec3 {
        self.axes[2]
    }

    /// How high `p` is over the plane, along [`Flat::normal`].
    pub(crate) fn height(&self, p: Vec3) -> f64 {
        self.at(p).1
    }

    /// How near `p` is to the face.
    pub(crate) fn near(&self, p: Vec3) -> Near {
        let (at, height) = self.at(p);
        let mut within = false;
        // The nearest of its edges in the plane, less and more what each may be off.
        let (mut least, mut most) = (f64::INFINITY, f64::INFINITY);
        for run in &self.runs {
            let gap = |k: usize| (run.lo[k] - at[k]).max(at[k] - run.hi[k]).max(0.0);
            let gap = length(gap(0), gap(1));
            let nearer = gap - run.off < least || gap + run.off < most;
            let beside = run.lo[1] <= at[1] && at[1] < run.hi[1] && at[0] <= run.hi[0];
            if !(nearer || beside) {
                continue;
            }
            for w in run.points.windows(2) {
                let &[a, b] = w else { continue };
                // The line from the point along the first axis: in the face where it crosses the
                // edges an odd number of times.
                if (a[1] <= at[1]) != (b[1] <= at[1]) && at[0] < a[0] + (at[1] - a[1]) / (b[1] - a[1]) * (b[0] - a[0]) {
                    within = !within;
                }
                if nearer {
                    let d = off_line(at, a, b);
                    least = least.min(d - run.off);
                    most = most.min(d + run.off);
                }
            }
        }
        let up = height.abs();
        if within {
            // Beside an edge the face may end this side of the point.
            return Near { least: up, most: if least > 0.0 { up } else { length(up, most) } };
        }
        Near { least: length(up, least.max(0.0)), most: length(up, most) }
    }

    /// Whether the ray from `p` along the unit `dir` keeps further than `by` from the face; `None`
    /// where it runs too flat to say.
    pub(crate) fn passed(&self, p: Vec3, dir: Vec3, by: f64) -> Option<bool> {
        let (height, climbs) = (self.height(p), dir.dot(self.normal()));
        let steep = climbs.abs();
        if steep < 0.02 {
            return None;
        }
        let away = height * climbs >= 0.0;
        if away && height.abs() > by {
            return Some(true);
        }
        // Only where the ray is within `by` of the plane can it be that near the face: no further
        // along it than this from where it meets the plane, or from its start.
        let from = if away { p } else { p - dir * (height / climbs) };
        Some(self.near(from).least > by * (1.0 + 1.0 / steep))
    }

    /// Whether the face surely keeps out of the cylinder about the line through `base` along unit
    /// `axis`, `radius` round, whatever its length; only said of one square to the plane.
    pub(crate) fn beside_cylinder(&self, base: Vec3, axis: Vec3, radius: f64) -> bool {
        // Square within rounding: over the length of any tool the axis then stays in place.
        if !(axis.dot(self.normal()).abs() > 1.0 - 1e-15) {
            return false;
        }
        let on = base - self.normal() * self.height(base);
        self.near(on).least > radius + 1e-6
    }
}
