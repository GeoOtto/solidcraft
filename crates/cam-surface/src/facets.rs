//! The fast part: a body's faces as small flat pieces (facets) that stand no further than a stated
//! `bound` from the true faces, with the three questions of [`crate::search`] answered on them in
//! closed form (`cam-plan/Plan - CAM speed (2026-12-08).md`).
//!
//! **Why it is still safe.** Every point of a true face is within `bound` of some facet. Each tool
//! piece is grown by a ball of radius `bound` ([`Piece::grown`]) before it is asked anything. If
//! the grown tool is clear of every facet, the tool itself is at least `bound` from every facet,
//! so it is clear of every true face. A drop here is therefore **never below** the true height,
//! and a move called clear is clear of the true part. What is given up is height, not safety: the
//! tool may stand up to about twice `bound` further from a face than it need (once for the facets
//! lying inside a bulging face, once for the growth).
//!
//! **Why it is exact on the facets.** A tool piece is `{ z >= tip + h(ρ) }` with `h` convex and
//! never decreasing ([`crate::stack`]). On one triangle the tip height the triangle asks for is
//! the largest `q.z - h(ρ(q))` over its points `q`: a concave function on a convex set, so its
//! largest value is at the one place in the triangle's plane where the profile's slope equals the
//! plane's, when that place is in the triangle, and else on an edge, where it is found in one
//! variable. A straight move is checked the same way against the triangle swept back along the
//! move (the convex hull of the triangle and its copy moved by minus the move): the tool at the
//! move's start meets that hull exactly when it meets the triangle somewhere along the move, and
//! the hull's skin is the triangle, its copy and the three bands between their edges.
//!
//! The answers depend only on the facets, the tool and the point: the same on any thread.

use crate::search::{Drop, Fit, MoveCheck};
use crate::stack::{Part, Piece, Stack};
use crate::{Box3, SurfaceError};

/// Most grid cells the index may have.
const MAX_CELLS: usize = 4_000_000;
/// Cells along a side of a block (see `Facets::block_top`).
const BLOCK: usize = 8;
/// A tool this far (mm) into a facet is in it: far above rounding, far below any tolerance.
const TOUCH: f64 = 1e-9;

type P3 = [f64; 3];

#[derive(Clone, Copy, Debug)]
struct Tri {
    p: [P3; 3],
    /// Unit normal, turned to point up (z >= 0).
    n: P3,
    lo: [f64; 2],
    hi: [f64; 2],
    zmax: f64,
    group: u32,
    /// The index cells (i, j) its box starts and ends in: a triangle in several cells is taken
    /// only in the one nearest the tool (worked out once here, not on every look).
    first: [u32; 2],
    last: [u32; 2],
}

/// A body's faces as facets, indexed by a grid in the toolpath frame's XY.
#[derive(Clone, Debug)]
pub struct Facets {
    tris: Vec<Tri>,
    bound: f64,
    origin: [f64; 2],
    cell: f64,
    nx: usize,
    ny: usize,
    /// Per cell: where its triangles start in `items` (one more entry than cells).
    starts: Vec<u32>,
    items: Vec<u32>,
    /// Per cell: the highest point of its triangles.
    top: Vec<f64>,
    /// Per block of `BLOCK` x `BLOCK` cells: the highest point of its cells.
    block_top: Vec<f64>,
    bounds: Option<Box3>,
}

fn sub(a: P3, b: P3) -> P3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn normal(p: &[P3; 3]) -> Option<P3> {
    let (e1, e2) = (sub(p[1], p[0]), sub(p[2], p[0]));
    let n = [e1[1] * e2[2] - e1[2] * e2[1], e1[2] * e2[0] - e1[0] * e2[2], e1[0] * e2[1] - e1[1] * e2[0]];
    let l = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
    if !(l.is_finite() && l > 0.0) {
        return None;
    }
    let s = if n[2] < 0.0 { -1.0 / l } else { 1.0 / l };
    Some([n[0] * s, n[1] * s, n[2] * s])
}

/// The radius at which a piece's profile has slope `s` (where a plane of that slope touches it).
fn touch_radius(pc: &Piece, s: f64) -> f64 {
    if !(s > 0.0) {
        0.0
    } else if pc.corner > 0.0 {
        pc.flat + pc.corner * s / (1.0 + s * s).sqrt()
    } else if pc.slope > 0.0 && s < pc.slope {
        pc.flat
    } else {
        pc.radius
    }
}

fn inside_xy(p: &[P3; 3], x: f64, y: f64) -> bool {
    let side = |a: P3, b: P3| (b[0] - a[0]) * (y - a[1]) - (b[1] - a[1]) * (x - a[0]);
    let (d0, d1, d2) = (side(p[0], p[1]), side(p[1], p[2]), side(p[2], p[0]));
    (d0 >= 0.0 && d1 >= 0.0 && d2 >= 0.0) || (d0 <= 0.0 && d1 <= 0.0 && d2 <= 0.0)
}

/// The nearest the segment from `a` to `b` comes to triangle `p`, in XY (0 when they meet). A
/// point is a segment with both ends the same.
fn reach_xy(p: &[P3; 3], a: [f64; 2], b: [f64; 2]) -> f64 {
    let side = |o: [f64; 2], u: [f64; 2], q: [f64; 2]| (u[0] - o[0]) * (q[1] - o[1]) - (u[1] - o[1]) * (q[0] - o[0]);
    let v = [[p[0][0], p[0][1]], [p[1][0], p[1][1]], [p[2][0], p[2][1]]];
    let inside = |q: [f64; 2]| {
        let (d0, d1, d2) = (side(v[0], v[1], q), side(v[1], v[2], q), side(v[2], v[0], q));
        (d0 >= 0.0 && d1 >= 0.0 && d2 >= 0.0) || (d0 <= 0.0 && d1 <= 0.0 && d2 <= 0.0)
    };
    if inside(a) || inside(b) {
        return 0.0;
    }
    let to_seg = |q: [f64; 2], s0: [f64; 2], s1: [f64; 2]| {
        let (ux, uy) = (s1[0] - s0[0], s1[1] - s0[1]);
        let l = ux * ux + uy * uy;
        let t = if l > 0.0 { (((q[0] - s0[0]) * ux + (q[1] - s0[1]) * uy) / l).clamp(0.0, 1.0) } else { 0.0 };
        let (dx, dy) = (q[0] - s0[0] - t * ux, q[1] - s0[1] - t * uy);
        // Plain square root, not `hypot`: no overflow at part sizes, and this is the hot path.
        (dx * dx + dy * dy).sqrt()
    };
    let mut best = f64::INFINITY;
    for k in 0..3 {
        let (c, d) = (v[k], v[(k + 1) % 3]);
        // Crossing (or touching) an edge: they meet.
        let (s1, s2, s3, s4) = (side(a, b, c), side(a, b, d), side(c, d, a), side(c, d, b));
        if ((s1 <= 0.0 && s2 >= 0.0) || (s1 >= 0.0 && s2 <= 0.0)) && ((s3 <= 0.0 && s4 >= 0.0) || (s3 >= 0.0 && s4 <= 0.0)) {
            return 0.0;
        }
        best = best.min(to_seg(a, c, d)).min(to_seg(b, c, d)).min(to_seg(c, a, b));
    }
    best
}

/// Where the falling `slope` crosses zero between `lo` (slope `slo` > 0) and `hi` (`shi` < 0):
/// the highest point of a concave height along an edge `len` long (in XY). Regula falsi with the
/// Illinois step, the root kept bracketed, so it settles in a handful of looks where halving took
/// 48. The slope can be very lopsided (huge where the edge runs under a bull's corner, flat under
/// its bottom), where false position creeps from one side: so a look that keeps the same side as
/// the look before is followed by a halving, and the bracket at least halves every second look.
/// It stops once the bracket is under [`PEAK_SPAN`] mm along the edge (the height there is flat to
/// second order: well inside a nanometre), or after [`PEAK_LOOKS`] looks.
fn peak_on_edge(slope: &dyn Fn(f64) -> f64, lo: f64, hi: f64, slo: f64, shi: f64, len: f64) -> f64 {
    let (mut lo, mut hi, mut slo, mut shi) = (lo, hi, slo, shi);
    let span = if len > 0.0 { PEAK_SPAN / len } else { 0.0 };
    let mut side = 0i8;
    let mut halve = false;
    for _ in 0..PEAK_LOOKS {
        if hi - lo <= span {
            break;
        }
        let mut m = (lo * shi - hi * slo) / (shi - slo);
        if halve || !(m > lo && m < hi) {
            m = 0.5 * (lo + hi);
        }
        let sm = slope(m);
        let now = if sm > 0.0 { 1 } else { -1 };
        // A halving after every look that kept the same side as the one before it.
        halve = !halve && now == side;
        if now == 1 {
            lo = m;
            slo = sm;
            if side == 1 {
                shi *= 0.5;
            }
        } else {
            hi = m;
            shi = sm;
            if side == -1 {
                slo *= 0.5;
            }
        }
        side = now;
    }
    0.5 * (lo + hi)
}

/// The most looks [`peak_on_edge`] takes: the bracket at least halves every second look, so this
/// reaches what 48 halvings reached.
const PEAK_LOOKS: usize = 96;

/// How short (mm along the edge) the bracket round an edge's highest point gets before
/// [`peak_on_edge`] stops.
const PEAK_SPAN: f64 = 1e-9;

/// Under the move's tip by this much (mm) is surely clear, whatever the rounding.
const SURE: f64 = 1e-6;

/// The steepest touch [`climb`] trusts: nearer upright, the touched point (found to a nanometre)
/// no longer fixes the slope there well.
const STEEPEST: f64 = 10.0;

/// How fast the height a triangle holds `pc` at rises along the move `m` (over the whole of it,
/// less the move's own rise), where the tool at `c` touches it at `at`.
///
/// The placements in which a convex tool open upward meets a convex triangle make a convex solid,
/// so along a straight move that height is a concave curve: it lies under its tangent at any point
/// of it, and one tangent, or two, often shows a whole move clear with no swept shape to try. The
/// curve is no lower than the touched point alone would hold the tool, and meets it here, so where
/// that has a slope it is the tangent. `None` where the profile has a corner of its own.
fn climb(pc: &Piece, at: P3, c: [f64; 2], m: P3) -> Option<f64> {
    if !(pc.slope >= 0.0 && pc.corner >= 0.0) {
        return None;
    }
    let (dx, dy) = (at[0] - c[0], at[1] - c[1]);
    let d = (dx * dx + dy * dy).sqrt();
    if d > pc.radius - SURE || (pc.corner <= 0.0 && pc.slope > 0.0 && (d - pc.flat).abs() <= SURE) {
        return None;
    }
    let s = pc.rate(d);
    if s > STEEPEST {
        return None;
    }
    let along = if d > 0.0 { s * (dx * m[0] + dy * m[1]) / d } else { 0.0 };
    along.is_finite().then_some(along - m[2])
}

/// The most triangle `t` can hold `pc`'s tip above the line from `a` to `a + m`, anywhere along it
/// (`m` nought: at `a`), from one look: with the least it holds it at `a` when `m` is nought.
/// `None` when one look can't say.
///
/// The height a point of the triangle holds the tip at, over the line, is a concave function of
/// the point and of the way along together (the profile rises ever faster as it goes out, and the
/// rest is linear), so it lies under its tangent plane at any one place: here the middle of the
/// triangle half way along. The tangent plane is highest at a corner. Facets are small beside the
/// tool, so it is seldom more than a hair too high.
fn most(pc: &Piece, t: &Tri, a: P3, m: P3) -> Option<(f64, f64)> {
    if !(pc.slope >= 0.0 && pc.corner >= 0.0) {
        return None;
    }
    let third = |k: usize| (t.p[0][k] + t.p[1][k] + t.p[2][k]) / 3.0;
    let q = [third(0), third(1), third(2)];
    let (dx, dy) = (q[0] - a[0] - 0.5 * m[0], q[1] - a[1] - 0.5 * m[1]);
    let d = (dx * dx + dy * dy).sqrt();
    let here = q[2] - pc.height(d)? - a[2] - 0.5 * m[2];
    let rate = pc.rate(d);
    if !rate.is_finite() {
        return None;
    }
    let (gx, gy) = if d > 0.0 { (rate * dx / d, rate * dy / d) } else { (0.0, 0.0) };
    let corner = t.p.iter().map(|v| v[2] - q[2] - gx * (v[0] - q[0]) - gy * (v[1] - q[1])).fold(f64::NEG_INFINITY, f64::max);
    let ends = 0.5 * (gx * m[0] + gy * m[1] - m[2]).abs();
    Some((here, here + corner + ends))
}

/// Whether nothing up to height `top` that comes no nearer than `near` (XY) to the tool's axis can
/// hold `pc`'s tip above `z`.
fn too_low(pc: &Piece, top: f64, near: f64, z: f64) -> bool {
    // As in [`out_of_reach`]: only a profile that never falls as it goes out is higher further off.
    if !(pc.slope >= 0.0 && pc.corner >= 0.0) {
        return top - pc.lift <= z;
    }
    pc.height(near).is_none_or(|h| top - h <= z)
}

/// Whether no placement of `pc` with its tip on the segment from `a` to `b` (XY) can stand on
/// triangle `t` higher than `z`: the triangle is out of the piece's reach, or its highest point
/// less the profile's height at the nearest it comes is no higher. Never true when a
/// [`tri_drop`] there could be.
fn out_of_reach(pc: &Piece, t: &Tri, a: [f64; 2], b: [f64; 2], z: f64) -> bool {
    // The bound leans on the profile never falling as it goes out (flat, round corner, rising
    // cone): any other piece keeps every triangle (Sam on the Preview branch).
    if !(pc.slope >= 0.0 && pc.corner >= 0.0) {
        return false;
    }
    // A hair nearer than measured, so rounding never leaves out a triangle that touches.
    let near = (reach_xy(&t.p, a, b) - 1e-7 * (1.0 + pc.radius)).max(0.0);
    match pc.height(near) {
        None => true,
        Some(h) => t.zmax - h <= z,
    }
}

/// The tip height a tool piece at `(x, y)` needs to clear the triangle `p` with upward unit
/// normal `n`, and the triangle's point that sets it; `None` when the piece is not over it.
fn tri_drop(pc: &Piece, p: &[P3; 3], n: P3, x: f64, y: f64) -> Option<(f64, P3)> {
    tri_drop_with(pc, p, n, x, y, peak_on_edge)
}

/// [`tri_drop`] with the search for an edge's highest point given (tests compare
/// [`peak_on_edge`] with plain halving through it).
#[inline(always)]
fn tri_drop_with(
    pc: &Piece,
    p: &[P3; 3],
    n: P3,
    x: f64,
    y: f64,
    peak: impl Fn(&dyn Fn(f64) -> f64, f64, f64, f64, f64, f64) -> f64,
) -> Option<(f64, P3)> {
    // The one place in the triangle's plane where the profile's slope is the plane's.
    if n[2] > 1e-12 {
        let nxy = (n[0] * n[0] + n[1] * n[1]).sqrt();
        let rho = touch_radius(pc, nxy / n[2]);
        let (qx, qy) = if rho > 0.0 && nxy > 0.0 { (x - rho * n[0] / nxy, y - rho * n[1] / nxy) } else { (x, y) };
        if inside_xy(p, qx, qy) {
            let qz = p[0][2] - (n[0] * (qx - p[0][0]) + n[1] * (qy - p[0][1])) / n[2];
            return pc.height(rho.min(pc.radius)).map(|h| (qz - h, [qx, qy, qz]));
        }
    }
    let r = pc.radius;
    let mut best: Option<(f64, P3)> = None;
    for k in 0..3 {
        let (a, b) = (p[k], p[(k + 1) % 3]);
        let u = sub(b, a);
        let (wx, wy) = (a[0] - x, a[1] - y);
        // The stretch of the edge under the piece: |w + t u| <= r.
        let qa = u[0] * u[0] + u[1] * u[1];
        let qb = wx * u[0] + wy * u[1];
        let qc = wx * wx + wy * wy - r * r;
        let (t0, t1) = if qa <= 1e-24 {
            if qc > 0.0 {
                continue;
            }
            (0.0, 1.0)
        } else {
            let disc = qb * qb - qa * qc;
            if disc < 0.0 {
                continue;
            }
            let root = disc.sqrt();
            (((-qb - root) / qa).max(0.0), ((-qb + root) / qa).min(1.0))
        };
        if !(t0 <= t1) {
            continue;
        }
        let rho_at = |t: f64| {
            let (dx, dy) = (wx + t * u[0], wy + t * u[1]);
            (dx * dx + dy * dy).sqrt()
        };
        let t = if pc.corner > 0.0 && pc.flat == 0.0 && qa > 1e-24 {
            // A ball: where the sphere touches the edge's line, kept to the stretch. With the
            // sphere's centre at height s above `a`: |w|² - (w·u)²/|u|² = c², w = (wx, wy, -s).
            let c = pc.corner;
            let l2 = qa + u[2] * u[2];
            let fa = 1.0 - u[2] * u[2] / l2;
            let fb = qb * u[2] / l2;
            let fc = wx * wx + wy * wy - qb * qb / l2 - c * c;
            let disc = fb * fb - fa * fc;
            if fa > 1e-12 && disc >= 0.0 {
                let s = (-fb + disc.sqrt()) / fa;
                ((s * u[2] - qb) / l2).clamp(t0, t1)
            } else {
                // The line passes the sphere's axis reach only at an end.
                if u[2] > 0.0 { t1 } else { t0 }
            }
        } else if pc.corner == 0.0 && pc.slope == 0.0 {
            // A flat bottom: the higher end of the stretch.
            if u[2] > 0.0 { t1 } else { t0 }
        } else {
            // The height along the edge is concave: its slope falls from one end to the other.
            let slope = |t: f64| {
                let rho = rho_at(t);
                let pull = if rho > 1e-14 { pc.rate(rho) * (qb + t * qa) / rho } else { 0.0 };
                let v = u[2] - pull;
                if v.is_nan() { 0.0 } else { v }
            };
            let (s0, s1) = (slope(t0), slope(t1));
            if s0 <= 0.0 {
                t0
            } else if s1 >= 0.0 {
                t1
            } else {
                peak(&slope, t0, t1, s0, s1, qa.sqrt())
            }
        };
        let Some(h) = pc.height(rho_at(t).min(r)) else { continue };
        let q = [a[0] + t * u[0], a[1] + t * u[1], a[2] + t * u[2]];
        let z = q[2] - h;
        if best.is_none_or(|b| z > b.0) {
            best = Some((z, q));
        }
    }
    best
}

/// What a search over the facets found.
struct Found {
    z: f64,
    at: P3,
    /// The touched facet's unit normal.
    n: P3,
    group: usize,
    by: Part,
}

impl Facets {
    /// The facets `triangles` (corners in the toolpath frame, mm, with each one's surface group),
    /// which stand no further than `bound` (mm, not negative) from the true faces: every point of
    /// a true face is within `bound` of a facet. Triangles with no area or a corner that is not
    /// finite are left out.
    pub fn new(triangles: impl IntoIterator<Item = ([P3; 3], usize)>, bound: f64) -> Result<Facets, SurfaceError> {
        if !(bound.is_finite() && bound >= 0.0) {
            return Err(SurfaceError::Parameter { name: "facet bound", value: bound });
        }
        let mut tris = Vec::new();
        let mut bounds: Option<Box3> = None;
        for (p, group) in triangles {
            if !p.iter().flatten().all(|v| v.is_finite()) {
                continue;
            }
            let Some(n) = normal(&p) else { continue };
            let lo = [p[0][0].min(p[1][0]).min(p[2][0]), p[0][1].min(p[1][1]).min(p[2][1])];
            let hi = [p[0][0].max(p[1][0]).max(p[2][0]), p[0][1].max(p[1][1]).max(p[2][1])];
            let zmax = p[0][2].max(p[1][2]).max(p[2][2]);
            let zmin = p[0][2].min(p[1][2]).min(p[2][2]);
            let b = Box3 { min: [lo[0], lo[1], zmin], max: [hi[0], hi[1], zmax] };
            bounds = Some(bounds.map_or(b, |o| o.union(&b)));
            tris.push(Tri { p, n, lo, hi, zmax, group: u32::try_from(group).unwrap_or(0), first: [0, 0], last: [0, 0] });
        }
        if tris.len() > u32::MAX as usize / 2 {
            return Err(SurfaceError::Parameter { name: "facet count", value: tris.len() as f64 });
        }
        let (origin, w, h) = match bounds {
            Some(b) => ([b.min[0], b.min[1]], b.max[0] - b.min[0], b.max[1] - b.min[1]),
            None => ([0.0, 0.0], 0.0, 0.0),
        };
        // About one cell per triangle, never more than the cap.
        let want = tris.len().clamp(1, MAX_CELLS) as f64;
        let cell = ((w * h / want).sqrt()).max(w.max(h) / 2048.0).max(1e-6);
        let nx = ((w / cell).floor() as usize + 1).max(1);
        let ny = ((h / cell).floor() as usize + 1).max(1);
        let ix = |v: f64, o: f64, n: usize| (((v - o) / cell).floor().max(0.0) as usize).min(n - 1);
        for t in &mut tris {
            t.first = [ix(t.lo[0], origin[0], nx) as u32, ix(t.lo[1], origin[1], ny) as u32];
            t.last = [ix(t.hi[0], origin[0], nx) as u32, ix(t.hi[1], origin[1], ny) as u32];
        }
        let mut counts = vec![0u32; nx * ny + 1];
        let span = |t: &Tri| (ix(t.lo[0], origin[0], nx), ix(t.hi[0], origin[0], nx), ix(t.lo[1], origin[1], ny), ix(t.hi[1], origin[1], ny));
        for t in &tris {
            let (i0, i1, j0, j1) = span(t);
            for i in i0..=i1 {
                for j in j0..=j1 {
                    counts[i * ny + j + 1] += 1;
                }
            }
        }
        for k in 1..counts.len() {
            counts[k] += counts[k - 1];
        }
        let starts = counts;
        let mut fill = starts.clone();
        let mut items = vec![0u32; starts.last().copied().unwrap_or(0) as usize];
        let mut top = vec![f64::NEG_INFINITY; nx * ny];
        for (k, t) in tris.iter().enumerate() {
            let (i0, i1, j0, j1) = span(t);
            for i in i0..=i1 {
                for j in j0..=j1 {
                    let c = i * ny + j;
                    items[fill[c] as usize] = k as u32;
                    fill[c] += 1;
                    top[c] = top[c].max(t.zmax);
                }
            }
        }
        let (bx, by) = (nx.div_ceil(BLOCK), ny.div_ceil(BLOCK));
        let mut block_top = vec![f64::NEG_INFINITY; bx * by];
        for i in 0..nx {
            for j in 0..ny {
                let b = (i / BLOCK) * by + j / BLOCK;
                block_top[b] = block_top[b].max(top[i * ny + j]);
            }
        }
        Ok(Facets { tris, bound, origin, cell, nx, ny, starts, items, top, block_top, bounds })
    }

    /// The cells of a level's grid (`n × m` of side `cell` from `origin`, cell `(i, j)` at
    /// `i * m + j`) where `stack` may stand with its tip at `z` anywhere in the cell: see
    /// [`crate::cells`]. `None` when the grid is too large for it.
    pub fn level_cells(&self, stack: &Stack, z: f64, origin: [f64; 2], cell: f64, n: usize, m: usize) -> Option<Vec<bool>> {
        crate::cells::allowed(self.tris.iter().map(|t| (&t.p, t.zmax, t.group)), self.bound, stack, z, origin, cell, n, m)
    }

    /// How far the facets may stand from the true faces (mm).
    pub fn bound(&self) -> f64 {
        self.bound
    }

    /// How many facets there are.
    pub fn len(&self) -> usize {
        self.tris.len()
    }

    pub fn is_empty(&self) -> bool {
        self.tris.is_empty()
    }

    /// The box round every facet, grown by the bound (the true faces lie in it).
    pub fn bounds(&self) -> Option<Box3> {
        let e = self.bound;
        self.bounds.map(|b| Box3 { min: [b.min[0] - e, b.min[1] - e, b.min[2] - e], max: [b.max[0] + e, b.max[1] + e, b.max[2] + e] })
    }

    fn cells(&self, lo: [f64; 2], hi: [f64; 2]) -> Option<(usize, usize, usize, usize)> {
        let b = self.bounds?;
        if hi[0] < b.min[0] || hi[1] < b.min[1] || lo[0] > b.max[0] || lo[1] > b.max[1] {
            return None;
        }
        let ix = |v: f64, o: f64, n: usize| (((v - o) / self.cell).floor().max(0.0) as usize).min(n - 1);
        Some((
            ix(lo[0], self.origin[0], self.nx),
            ix(hi[0], self.origin[0], self.nx),
            ix(lo[1], self.origin[1], self.ny),
            ix(hi[1], self.origin[1], self.ny),
        ))
    }

    /// Every triangle within `reach` (in x and in y) of the box `lo..hi`, where a tool's axis is or
    /// moves, each once; `f` answers false to stop (and so does this). `skip` is asked with a
    /// height and how near (XY, never more than the truth) anything up to it comes to the box: a
    /// triangle, a cell or a block of cells it turns down is passed over whole. So a tool piece
    /// high above the part (a holder) costs a few looks, however wide it is, and so do low facets
    /// out under a round corner or a taper. It must turn down whatever is lower and further off
    /// than something it turns down.
    fn scan(&self, lo: [f64; 2], hi: [f64; 2], reach: f64, skip: &dyn Fn(f64, f64) -> bool, f: &mut dyn FnMut(&Tri) -> bool) -> bool {
        let (out_lo, out_hi) = ([lo[0] - reach, lo[1] - reach], [hi[0] + reach, hi[1] + reach]);
        let Some((i0, i1, j0, j1)) = self.cells(out_lo, out_hi) else { return true };
        // The cells the box itself is in: each triangle is taken in its cell nearest them, which is
        // no further off, and has no lower a top, than the triangle, so it is passed over only
        // when the triangle would be.
        let at = |v: f64, k: usize, n: usize| (((v - self.origin[k]) / self.cell).floor().max(0.0) as usize).min(n - 1);
        let own = [at(lo[0], 0, self.nx), at(lo[1], 1, self.ny)];
        // How far apart the box and `a..b` are, a hair less so rounding never says too far.
        let slack = 1e-7 * (1.0 + reach + self.cell);
        let gap = |a: [f64; 2], b: [f64; 2]| {
            let d = |k: usize| (a[k] - hi[k]).max(lo[k] - b[k]).max(0.0);
            let (x, y) = (d(0), d(1));
            // Plain square root, not `hypot`: no overflow at part sizes, and this is the hot path.
            ((x * x + y * y).sqrt() - slack).max(0.0)
        };
        let corner = |i: usize, j: usize| [self.origin[0] + i as f64 * self.cell, self.origin[1] + j as f64 * self.cell];
        let by = self.ny.div_ceil(BLOCK);
        for bi in i0 / BLOCK..=i1 / BLOCK {
            for bj in j0 / BLOCK..=j1 / BLOCK {
                if skip(self.block_top[bi * by + bj], gap(corner(bi * BLOCK, bj * BLOCK), corner((bi + 1) * BLOCK, (bj + 1) * BLOCK))) {
                    continue;
                }
                for i in i0.max(bi * BLOCK)..=i1.min(bi * BLOCK + BLOCK - 1) {
                    for j in j0.max(bj * BLOCK)..=j1.min(bj * BLOCK + BLOCK - 1) {
                        let c = i * self.ny + j;
                        if skip(self.top[c], gap(corner(i, j), corner(i + 1, j + 1))) {
                            continue;
                        }
                        for &k in &self.items[self.starts[c] as usize..self.starts[c + 1] as usize] {
                            let t = &self.tris[k as usize];
                            let nearest = |k: usize| own[k].max(t.first[k] as usize).min(t.last[k] as usize);
                            if nearest(0) != i || nearest(1) != j {
                                continue;
                            }
                            if t.hi[0] < out_lo[0] || t.hi[1] < out_lo[1] || t.lo[0] > out_hi[0] || t.lo[1] > out_hi[1] {
                                continue;
                            }
                            if skip(t.zmax, gap(t.lo, t.hi)) {
                                continue;
                            }
                            if !f(t) {
                                return false;
                            }
                        }
                    }
                }
            }
        }
        true
    }

    /// The highest tip height any facet asks for at `(x, y)`; with a `ceiling`, the first found
    /// above it. Each group's pieces in turn, the flutes first, each grown by the bound and
    /// looking only where the facets are high enough to reach it.
    ///
    /// With `from`, facets that can only ask for less than it are passed over: an answer above
    /// `from` is the same one the whole search gives; one at or below it says nothing.
    fn search(&self, stack: &Stack, x: f64, y: f64, ceiling: Option<f64>, from: f64) -> Option<Found> {
        let mut best: Option<Found> = None;
        let floor = std::cell::Cell::new(ceiling.unwrap_or(from));
        let groups = stack.groups.len() + 1;
        for group in 0..groups {
            for raw in stack.group(group) {
                let pc = raw.grown(self.bound, self.bound);
                let go_on = self.scan([x, y], [x, y], pc.radius, &|top, near| too_low(&pc, top, near, floor.get()), &mut |t| {
                    // A triangle of a group the stack does not name meets the tool as group 0.
                    let its = if (t.group as usize) < groups { t.group as usize } else { 0 };
                    if its != group {
                        return true;
                    }
                    if let Some((least, most)) = most(&pc, t, [x, y, 0.0], [0.0; 3]) {
                        if most <= floor.get() {
                            return true;
                        }
                        // It holds the tip at least this high, so a hair under that nothing else
                        // matters (this triangle itself is still looked at).
                        if ceiling.is_none() {
                            floor.set(floor.get().max(least - TOUCH));
                        }
                    }
                    if out_of_reach(&pc, t, [x, y], [x, y], floor.get()) {
                        return true;
                    }
                    if let Some((z, at)) = tri_drop(&pc, &t.p, t.n, x, y)
                        && best.as_ref().is_none_or(|b| z > b.z)
                    {
                        floor.set(floor.get().max(z));
                        best = Some(Found { z, at, n: t.n, group, by: pc.part });
                    }
                    !matches!((&best, ceiling), (Some(b), Some(c)) if b.z > c + TOUCH)
                });
                if !go_on {
                    return best;
                }
            }
        }
        best
    }

    /// The lowest tip height at `(x, y)` with the tool, grown by the bound, out of every facet:
    /// never below the true height (see the module docs).
    pub fn drop_at(&self, stack: &Stack, x: f64, y: f64) -> Result<Drop, SurfaceError> {
        if !(x.is_finite() && y.is_finite()) {
            return Err(SurfaceError::Parameter { name: "point", value: if x.is_finite() { y } else { x } });
        }
        let f = self.search(stack, x, y, None, f64::NEG_INFINITY);
        Ok(Drop { z: f.as_ref().map(|f| f.z), settled: true, by: f.map_or(Part::Flutes, |f| f.by) })
    }

    /// [`Facets::drop_at`], the same answer, found sooner when the height is about `near`: only
    /// what reaches a little under it is looked at first, then further down until something holds
    /// the tool.
    pub fn drop_near_at(&self, stack: &Stack, x: f64, y: f64, near: f64, step: f64) -> Result<Drop, SurfaceError> {
        if x.is_finite() && y.is_finite() && near.is_finite() && step.is_finite() && step > 0.0 {
            let mut down = step;
            for _ in 0..4 {
                let from = near - down;
                if let Some(f) = self.search(stack, x, y, None, from)
                    && f.z > from
                {
                    return Ok(Drop { z: Some(f.z), settled: true, by: f.by });
                }
                down *= 8.0;
            }
        }
        self.drop_at(stack, x, y)
    }

    /// [`Facets::drop_at`] with where the tool touches and the touched facet's normal (a facet
    /// stands within the bound of the true face, so its normal is the face's within the turn the
    /// chord allows; at a sharp edge the two facets either side differ as the faces do).
    pub fn touching(&self, stack: &Stack, x: f64, y: f64) -> Result<crate::search::Touching, SurfaceError> {
        if !(x.is_finite() && y.is_finite()) {
            return Err(SurfaceError::Parameter { name: "point", value: if x.is_finite() { y } else { x } });
        }
        let f = self.search(stack, x, y, None, f64::NEG_INFINITY);
        let drop = Drop { z: f.as_ref().map(|f| f.z), settled: true, by: f.as_ref().map_or(Part::Flutes, |f| f.by) };
        Ok(crate::search::Touching { drop, at: f.as_ref().map(|f| f.at), normal: f.map(|f| f.n) })
    }

    /// Whether the tip may stand at `(x, y, z)`: proved, or the facet point that holds it above.
    pub fn fits_at(&self, stack: &Stack, x: f64, y: f64, z: f64) -> Result<Fit, SurfaceError> {
        if !(x.is_finite() && y.is_finite()) {
            return Err(SurfaceError::Parameter { name: "point", value: if x.is_finite() { y } else { x } });
        }
        if !z.is_finite() {
            return Err(SurfaceError::Parameter { name: "height", value: z });
        }
        Ok(match self.search(stack, x, y, Some(z), f64::NEG_INFINITY) {
            Some(f) if f.z > z + TOUCH => Fit::Above { at: f.at, group: f.group },
            _ => Fit::Proved,
        })
    }

    /// Whether the tip moving straight from `a` to `b` keeps the tool, grown by the bound, out of
    /// every facet.
    pub fn move_clear(&self, stack: &Stack, a: P3, b: P3) -> Result<MoveCheck, SurfaceError> {
        if !a.iter().chain(b.iter()).all(|v| v.is_finite()) {
            return Err(SurfaceError::Parameter { name: "move end", value: f64::NAN });
        }
        let m = sub(b, a);
        let still = m == [0.0; 3];
        let low = a[2].min(b[2]);
        let (min, max) = ([a[0].min(b[0]), a[1].min(b[1])], [a[0].max(b[0]), a[1].max(b[1])]);
        let back = |p: P3| sub(p, m);
        let over = |z: Option<(f64, P3)>| z.is_some_and(|z| z.0 > a[2] + TOUCH);
        let groups = stack.groups.len() + 1;
        let mut hit = false;
        'all: for group in 0..groups {
            for raw in stack.group(group) {
                let pc = raw.grown(self.bound, self.bound);
                let clear = self.scan(min, max, pc.radius, &|top, near| too_low(&pc, top, near, low + TOUCH), &mut |t| {
                    let its = if (t.group as usize) < groups { t.group as usize } else { 0 };
                    if its != group
                        || most(&pc, t, a, m).is_some_and(|(_, h)| h <= TOUCH)
                        || out_of_reach(&pc, t, [a[0], a[1]], [b[0], b[1]], low + TOUCH)
                    {
                        return true;
                    }
                    let first = tri_drop(&pc, &t.p, t.n, a[0], a[1]);
                    if over(first) {
                        return false;
                    }
                    if still {
                        return true;
                    }
                    let rise = first.and_then(|f| climb(&pc, f.1, [a[0], a[1]], m));
                    if first.zip(rise).is_some_and(|(f, r)| f.0 - a[2] + r.max(0.0) < -SURE) {
                        return true;
                    }
                    let moved = [back(t.p[0]), back(t.p[1]), back(t.p[2])];
                    let last = tri_drop(&pc, &moved, t.n, a[0], a[1]);
                    if over(last) {
                        return false;
                    }
                    if let (Some(f), Some(r), Some(l)) = (first, rise, last)
                        && let Some(fall) = climb(&pc, l.1, [a[0], a[1]], m)
                    {
                        // Under both ends' lines: highest where they cross, when they do between.
                        let (g0, g1) = (f.0 - a[2], l.0 - a[2]);
                        let top = if r <= 0.0 || fall >= 0.0 { g0.max(g1) } else { g0 + r * ((g1 - g0 - fall) / (r - fall)).clamp(0.0, 1.0) };
                        if top < -SURE {
                            return true;
                        }
                    }
                    for k in 0..3 {
                        let (i, j) = (k, (k + 1) % 3);
                        for band in [[t.p[i], t.p[j], moved[j]], [t.p[i], moved[j], moved[i]]] {
                            if let Some(n) = normal(&band)
                                && over(tri_drop(&pc, &band, n, a[0], a[1]))
                            {
                                return false;
                            }
                        }
                    }
                    true
                });
                if !clear {
                    hit = true;
                    break 'all;
                }
            }
        }
        Ok(if hit { MoveCheck::Hit } else { MoveCheck::Clear })
    }
}

/// The fast part with the few faces that would not facet kept as exact faces beside it: a
/// question is asked of both, and the higher (or the hit) is the answer. A face left out of both
/// would be cut through, so every face is in one or the other.
#[derive(Clone, Debug)]
pub struct Mixed {
    pub facets: Facets,
    /// The faces with no facets, exact.
    pub rest: crate::Part3d,
}

/// How far under the expected height [`Facets::drop_near_at`] looks first, in tolerances.
pub(crate) const NEAR: f64 = 4.0;

/// The higher of a drop on the facets and one on the exact faces beside them.
fn higher(a: Drop, b: impl FnOnce() -> Result<Drop, SurfaceError>) -> Result<Drop, SurfaceError> {
    let b = b()?;
    Ok(match (a.z, b.z) {
        (Some(za), Some(zb)) if zb > za => b,
        (None, Some(_)) => b,
        _ => Drop { settled: a.settled && b.settled, ..a },
    })
}

impl crate::search::Surface for Mixed {
    fn drop(&self, stack: &Stack, x: f64, y: f64, tolerance: f64, stop: crate::Stop) -> Result<Drop, SurfaceError> {
        stop.check()?;
        let a = self.facets.drop_at(stack, x, y)?;
        higher(a, || crate::search::drop(&self.rest, stack, x, y, tolerance, stop))
    }
    fn drop_near(&self, stack: &Stack, x: f64, y: f64, near: f64, tolerance: f64, stop: crate::Stop) -> Result<Drop, SurfaceError> {
        stop.check()?;
        let a = self.facets.drop_near_at(stack, x, y, near, NEAR * tolerance)?;
        higher(a, || crate::search::drop(&self.rest, stack, x, y, tolerance, stop))
    }
    fn fits(&self, stack: &Stack, x: f64, y: f64, z: f64, tolerance: f64, stop: crate::Stop) -> Result<Fit, SurfaceError> {
        stop.check()?;
        match self.facets.fits_at(stack, x, y, z)? {
            Fit::Proved => crate::search::fits(&self.rest, stack, x, y, z, tolerance, stop),
            held => Ok(held),
        }
    }
    fn check_move(&self, stack: &Stack, a: P3, b: P3, resolve: f64, stop: crate::Stop) -> Result<MoveCheck, SurfaceError> {
        stop.check()?;
        match self.facets.move_clear(stack, a, b)? {
            MoveCheck::Clear => crate::search::check_move(&self.rest, stack, a, b, resolve, stop),
            hit => Ok(hit),
        }
    }
    fn drop_touching(&self, stack: &Stack, x: f64, y: f64, tolerance: f64, stop: crate::Stop) -> Result<crate::search::Touching, SurfaceError> {
        stop.check()?;
        let a = self.facets.touching(stack, x, y)?;
        let b = crate::search::drop_touching(&self.rest, stack, x, y, tolerance, stop)?;
        Ok(match (a.drop.z, b.drop.z) {
            (Some(za), Some(zb)) if zb > za => b,
            (None, Some(_)) => b,
            _ => a,
        })
    }
    fn level_cells(&self, stack: &Stack, z: f64, origin: [f64; 2], cell: f64, n: usize, m: usize) -> Option<Vec<bool>> {
        // Only when every face is a facet: an exact face beside them is asked place by place.
        if self.rest.bounds().is_some() {
            return None;
        }
        self.facets.level_cells(stack, z, origin, cell, n, m)
    }
    fn bounds(&self) -> Option<Box3> {
        match (self.facets.bounds(), self.rest.bounds()) {
            (Some(a), Some(b)) => Some(a.union(&b)),
            (a, b) => a.or(b),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A triangle the reach test leaves out is one no placement along the move stands on higher:
    /// random triangles, pieces (ball, bull, flat, cone) and moves, the drop sampled along each.
    #[test]
    fn a_triangle_left_out_as_out_of_reach_never_holds_the_tool_up() {
        let mut seed = 0x5eed_2026_1210_u64;
        let mut next = move || {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            ((seed >> 11) as f64) / ((1u64 << 53) as f64)
        };
        let (mut left_out, mut kept) = (0, 0);
        for case in 0..4000 {
            let pc = match case % 4 {
                0 => Piece { lift: 0.0, flat: 0.0, corner: 3.0, slope: 0.0, radius: 3.0, part: Part::Flutes },
                1 => Piece { lift: 0.0, flat: 2.0, corner: 1.0, slope: 0.0, radius: 3.0, part: Part::Flutes },
                2 => Piece { lift: 0.5, flat: 3.0, corner: 0.0, slope: 0.0, radius: 3.0, part: Part::Flutes },
                _ => Piece { lift: 0.0, flat: 0.2, corner: 0.0, slope: 1.0, radius: 3.0, part: Part::Flutes },
            };
            let mut v = || [12.0 * next() - 6.0, 12.0 * next() - 6.0, 4.0 * next() - 2.0];
            let p = [v(), v(), v()];
            let Some(n) = normal(&p) else { continue };
            let lo = [p[0][0].min(p[1][0]).min(p[2][0]), p[0][1].min(p[1][1]).min(p[2][1])];
            let hi = [p[0][0].max(p[1][0]).max(p[2][0]), p[0][1].max(p[1][1]).max(p[2][1])];
            let zmax = p[0][2].max(p[1][2]).max(p[2][2]);
            let t = Tri { p, n, lo, hi, zmax, group: 0, first: [0, 0], last: [0, 0] };
            let a = [12.0 * next() - 6.0, 12.0 * next() - 6.0];
            let b = if case % 3 == 0 { a } else { [12.0 * next() - 6.0, 12.0 * next() - 6.0] };
            let z = 4.0 * next() - 2.0;
            if !out_of_reach(&pc, &t, a, b, z) {
                kept += 1;
                continue;
            }
            left_out += 1;
            for k in 0..=64 {
                let s = k as f64 / 64.0;
                let (x, y) = (a[0] + s * (b[0] - a[0]), a[1] + s * (b[1] - a[1]));
                if let Some((d, _)) = tri_drop(&pc, &t.p, t.n, x, y) {
                    assert!(d <= z + 1e-9, "case {case}: left out, but the tool stands at {d} > {z} at ({x}, {y})");
                }
            }
        }
        assert!(left_out > 500 && kept > 500, "{left_out} left out, {kept} kept");
    }

    /// What [`most`] gives is never under the height the triangle holds the tool at, anywhere along
    /// the move: random triangles, pieces and moves.
    #[test]
    fn one_look_at_a_triangle_never_says_too_little() {
        let mut seed = 0xc11b_2026_1222_u64;
        let mut next = move || {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            ((seed >> 11) as f64) / ((1u64 << 53) as f64)
        };
        let (mut tried, mut looked) = (0, 0);
        for case in 0..20_000 {
            let pc = match case % 4 {
                0 => Piece { lift: 0.0, flat: 0.0, corner: 3.0, slope: 0.0, radius: 3.0, part: Part::Flutes },
                1 => Piece { lift: 0.0, flat: 2.0, corner: 1.0, slope: 0.0, radius: 3.0, part: Part::Flutes },
                2 => Piece { lift: 0.5, flat: 3.0, corner: 0.0, slope: 0.0, radius: 3.0, part: Part::Flutes },
                _ => Piece { lift: 0.0, flat: 0.2, corner: 0.0, slope: 1.0, radius: 3.0, part: Part::Flutes },
            };
            let mut v = |w: f64| [w * (next() - 0.5), w * (next() - 0.5), 0.5 * w * (next() - 0.5)];
            let wide = if case % 3 == 0 { 12.0 } else { 1.0 };
            let (o, a) = (v(5.0), v(5.0));
            let m = if case % 5 == 0 { [0.0; 3] } else { v(6.0) };
            let p = [v(wide), v(wide), v(wide)].map(|q| [q[0] + o[0], q[1] + o[1], q[2] + o[2]]);
            let Some(n) = normal(&p) else { continue };
            let t = Tri { p, n, lo: [0.0; 2], hi: [0.0; 2], zmax: 0.0, group: 0, first: [0, 0], last: [0, 0] };
            let one = most(&pc, &t, a, m);
            // The tangent at the move's start, by the place touched there.
            let line = tri_drop(&pc, &p, n, a[0], a[1]).and_then(|(z, at)| Some((z, climb(&pc, at, [a[0], a[1]], m)?)));
            let (Some((least, most)), Some((z, up))) = (one, line) else { continue };
            tried += 1;
            for k in 0..=32 {
                let s = k as f64 / 32.0;
                if let Some((h, _)) = tri_drop(&pc, &p, n, a[0] + s * m[0], a[1] + s * m[1]) {
                    looked += 1;
                    let over = h - a[2] - s * m[2];
                    assert!(over <= most + 1e-9, "case {case}: {over} over the line at {s}, {most} said");
                    let past = h - s * m[2] - (z + s * up);
                    assert!(past <= SURE, "case {case}: {past} over the tangent at {s}");
                    assert!(k != 16 || over >= least - 1e-9, "case {case}: {over} over the line half way, {least} said");
                }
            }
        }
        assert!(tried > 5_000 && looked > 50_000, "{tried} tried, {looked} looked at");
    }

    /// [`peak_on_edge`] finds the same height as the plain 48-step halving it replaced, within a
    /// nanometre: random triangles under bull, cone-tipped and ball pieces (a ball's edge peak is in
    /// closed form, so it checks the rest of the drop is unchanged).
    #[test]
    fn an_edge_peak_found_in_a_few_looks_is_as_high_as_halving_finds() {
        let searched = std::cell::Cell::new(0usize);
        let halving = |slope: &dyn Fn(f64) -> f64, lo: f64, hi: f64, _: f64, _: f64, _: f64| {
            searched.set(searched.get() + 1);
            let (mut lo, mut hi) = (lo, hi);
            for _ in 0..48 {
                let m = 0.5 * (lo + hi);
                if slope(m) > 0.0 { lo = m } else { hi = m }
            }
            0.5 * (lo + hi)
        };
        let mut seed = 0x9ea6_2026_1220_u64;
        let mut next = move || {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            ((seed >> 11) as f64) / ((1u64 << 53) as f64)
        };
        for case in 0..6000 {
            let r = 0.5 + 6.0 * next();
            let pc = match case % 3 {
                0 => {
                    let corner = r * (0.05 + 0.9 * next());
                    Piece { lift: 0.0, flat: r - corner, corner, slope: 0.0, radius: r, part: Part::Flutes }
                }
                1 => Piece { lift: 0.0, flat: 0.3 * r * next(), corner: 0.0, slope: 0.2 + 2.0 * next(), radius: r, part: Part::Flutes },
                _ => Piece { lift: 0.0, flat: 0.0, corner: r, slope: 0.0, radius: r, part: Part::Flutes },
            };
            let mut v = || [16.0 * next() - 8.0, 16.0 * next() - 8.0, 6.0 * next() - 3.0];
            let p = [v(), v(), v()];
            let Some(n) = normal(&p) else { continue };
            let (x, y) = (16.0 * next() - 8.0, 16.0 * next() - 8.0);
            let fast = tri_drop(&pc, &p, n, x, y);
            let slow = tri_drop_with(&pc, &p, n, x, y, halving);
            match (fast, slow) {
                (Some((a, qa)), Some((b, qb))) => {
                    assert!((a - b).abs() <= 1e-9, "case {case}: {a} vs halving {b} (at {qa:?} / {qb:?})");
                }
                (None, None) => {}
                _ => panic!("case {case}: {fast:?} vs halving {slow:?}"),
            }
        }
        assert!(searched.get() > 1000, "only {} edge peaks were searched", searched.get());
    }

    #[test]
    fn a_move_across_a_triangle_or_onto_it_reaches_it() {
        let p = [[0.0, 0.0, 0.0], [4.0, 0.0, 0.0], [0.0, 4.0, 0.0]];
        assert_eq!(reach_xy(&p, [1.0, 1.0], [1.0, 1.0]), 0.0);
        assert_eq!(reach_xy(&p, [-1.0, 1.0], [5.0, 1.0]), 0.0);
        assert!((reach_xy(&p, [-2.0, 1.0], [-2.0, 3.0]) - 2.0).abs() < 1e-12);
        assert!((reach_xy(&p, [3.0, 3.0], [3.0, 3.0]) - 2.0_f64.sqrt()).abs() < 1e-12);
    }
}
