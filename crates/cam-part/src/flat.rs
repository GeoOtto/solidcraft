//! How near a point comes to a flat face without facets, by the face's own edges.
//!
//! Its plane alone says too little: it runs on over every pocket and step beside the face, so a
//! tool roughing next to a big face left bare crosses the plane at every move, and each of those
//! points was left to the exact part (a Fusion job's Adaptive rough, 11 million points in an hour,
//! 2026-12-25). Inside its edges a flat face is its plane, so the edges, walked, say how near it is.

use solidcraft_kernel::api::record::brep::{Brep, Curve, Edge, EdgeUseRef, Loop, Surface};
use solidcraft_math::{Vec3, Vec3Geom};

use crate::bound::SurfaceBound;
use crate::whole::EDGE_CHORD;
use crate::{FaceBound, Member};

/// A place in the face's plane.
type At = [f64; 2];

/// A flat face and its edges in its plane.
pub(crate) struct Flat {
    origin: Vec3,
    /// Two directions along the plane, and the one square to it.
    axes: [Vec3; 3],
    runs: Vec<Run>,
    /// What it holds.
    area: f64,
    /// How many loops its outline has.
    loops: usize,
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
    /// Every flat face of `faces` of `m`, by its number; one whose edges do not say all of its
    /// outline is left out.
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
        let face = |f: usize, origin, normal| Flat::new(m.body.record(), m.tolerance, f, [origin, normal], m.bounds.get(f)?, &lines);
        flat.into_iter().filter_map(|(f, origin, normal)| Some((f, face(f, origin, normal)?))).collect()
    }

    /// Face `face` of `record`, on the plane through `plane[0]` square to `plane[1]`; `lines` are
    /// the record's edges, walked.
    ///
    /// `None` unless its loops say all of its outline: a point counts as over the face by the edges
    /// between it and the far side, so one edge missing would turn that the wrong way round and
    /// call a gouge clear. Each loop goes from corner to corner, by their numbers, back to its
    /// start, and every edge that says it is the face's is in them. Should an edge and its loop
    /// both have lost the outer one, the rest runs the other way round and holds less than
    /// nothing. The edges reach the face's own box (`bound`), too, which was made another way;
    /// that of a curved edge may be drawn round it well wide, so only straight ones are held to it.
    ///
    /// An inner loop lost from the face and from its edges can't be seen: the face then reads as
    /// covering its hole, which keeps [`Near::least`] safe but makes [`Near::most`] too small there.
    pub(crate) fn new(record: &Brep, tolerance: f64, face: usize, plane: [Vec3; 2], bound: &FaceBound, lines: &[Vec<Vec3>]) -> Option<Flat> {
        let [origin, normal] = plane;
        let least = if normal.x.abs() < 0.6 { Vec3::X } else { Vec3::Y };
        let u = normal.cross(least).normalized()?;
        let axes = [u, normal.cross(u), normal];
        let mut flat = Flat { origin, axes, runs: Vec::new(), area: 0.0, loops: 0 };
        if record.edges.len() != lines.len() {
            return None;
        }
        let here = |u: &&EdgeUseRef| u.face as usize == face;
        let mut left = record.edges.iter().map(|e| e.uses.iter().filter(here).count()).sum::<usize>();
        let (mut lo, mut hi) =
            (Vec3::new(f64::INFINITY, f64::INFINITY, f64::INFINITY), Vec3::new(f64::NEG_INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY));
        let (mut loosest, mut straight, mut area) = (0.0_f64, true, 0.0);
        let its = record.faces.get(face)?;
        for (number, l) in its.loops.iter().enumerate() {
            // A corner alone bounds nothing of a plane.
            let Loop::Edges { edges } = l else { continue };
            flat.loops += 1;
            let corners = |k: usize| {
                let e = edges.get(k)?;
                let [start, end] = record.edges.get(e.edge as usize)?.vertices;
                Some(if e.forward { [start, end] } else { [end, start] })
            };
            for (k, oriented) in edges.iter().enumerate() {
                let edge = record.edges.get(oriented.edge as usize)?;
                if corners(k)?[1] != corners((k + 1) % edges.len())?[0] {
                    return None;
                }
                if !edge.uses.iter().filter(here).any(|u| u.r#loop as usize == number && u.position as usize == k) {
                    return None;
                }
                left = left.checked_sub(1)?;
                let line = lines.get(oriented.edge as usize)?;
                let (off, swept) = flat.walk(record, tolerance, edge, line)?;
                loosest = loosest.max(off);
                straight &= matches!(edge.curve, Curve::Line { .. });
                area += if oriented.forward { swept } else { -swept };
                for p in line {
                    lo = lo.min(*p);
                    hi = hi.max(*p);
                }
            }
        }
        let reached = |k: fn(Vec3) -> f64| k(lo) <= k(bound.lo) + loosest && k(hi) >= k(bound.hi) - loosest;
        // The outer loop runs left about the surface's own normal, the others right.
        let to = |a: [f64; 3], b: [f64; 3]| Vec3::new(b[0] - a[0], b[1] - a[1], b[2] - a[2]);
        let its_normal = match &its.surface {
            Surface::Plane { u_axis, v_axis, .. } => to([0.0; 3], *u_axis).cross(to([0.0; 3], *v_axis)),
            Surface::PlaneThrough { origin, u_point, v_point } => to(*origin, *u_point).cross(to(*origin, *v_point)),
            _ => return None,
        };
        let holds = area * its_normal.dot(normal) > 0.0;
        let whole = left == 0 && holds && (!straight || (reached(|v| v.x) && reached(|v| v.y) && reached(|v| v.z)));
        flat.area = area.abs() / 2.0;
        whole.then_some(flat)
    }

    /// Takes up one use of `edge`, walked as `line`, and says how far the face may end from it and
    /// twice what it sweeps about the plane's origin, turning left about [`Flat::normal`].
    /// Its lines go from corner to corner, so that every loop closes: a curve may end short of its
    /// corner by the corner's tolerance. One the face is on both sides of comes twice, which
    /// leaves the count of a line across it as it was.
    fn walk(&mut self, record: &Brep, tolerance: f64, edge: &Edge, line: &[Vec3]) -> Option<(f64, f64)> {
        let [first, .., last] = line else { return None };
        let corner = |v: u32| record.vertices.get(v as usize).map(|v| (Vec3::new(v.point[0], v.point[1], v.point[2]), v.tolerance));
        let (a, b) = (corner(edge.vertices[0])?, corner(edge.vertices[1])?);
        let allowed = |t: f64| tolerance + edge.tolerance.max(t) + 2.0 * EDGE_CHORD;
        let (at_a, at_b) = (allowed(a.1), allowed(b.1));
        if !(first.dist(a.0) <= 2.0 * at_a && last.dist(b.0) <= 2.0 * at_b) {
            return None;
        }
        let points: Vec<At> = std::iter::once(&a.0).chain(line).chain([&b.0]).map(|p| self.at(*p).0).collect();
        // A loose corner is said of its own edges, all along: the lines between are straight from
        // one to the other.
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
            self.runs.push(Run { lo, hi, points: some, off });
        }
        Some((off, points.windows(2).map(|w| if let &[a, b] = w { a[0] * b[1] - a[1] * b[0] } else { 0.0 }).sum()))
    }

    /// Where `p` is over the plane, and how high.
    fn at(&self, p: Vec3) -> (At, f64) {
        let d = p - self.origin;
        ([d.dot(self.axes[0]), d.dot(self.axes[1])], d.dot(self.axes[2]))
    }

    /// Where `p` is over the plane.
    pub(crate) fn over(&self, p: Vec3) -> [f64; 2] {
        self.at(p).0
    }

    /// What the face holds, by its edges.
    pub(crate) fn area(&self) -> f64 {
        self.area
    }

    /// How many loops its outline has: one round it and one round each of its holes.
    pub(crate) fn loops(&self) -> usize {
        self.loops
    }

    /// The most the face may end from any of its edges as walked.
    pub(crate) fn loosest(&self) -> f64 {
        self.runs.iter().map(|r| r.off).fold(0.0, f64::max)
    }

    /// How far `p` is from the nearest of the face's edges as walked.
    pub(crate) fn off_edges(&self, p: Vec3) -> f64 {
        let (at, height) = self.at(p);
        let mut least = f64::INFINITY;
        for run in &self.runs {
            let gap = |k: usize| (run.lo[k] - at[k]).max(at[k] - run.hi[k]).max(0.0);
            if length(gap(0), gap(1)) < least {
                let each = run.points.windows(2).map(|w| if let &[a, b] = w { off_line(at, a, b) } else { f64::INFINITY });
                least = each.fold(least, f64::min);
            }
        }
        length(height, least)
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
