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
/// Cells along a side of a quarter of a block (see `Facets::quarter_extent`).
const QUARTER: usize = BLOCK / 2;
/// Triangles in a run of the cells' lists, and runs in a long run (see `Facets::run_extent`).
const RUN: usize = 16;
/// Places [`Facets::first_look`] looks, and the most facets it looks at in each.
const FIRST_LOOKS: usize = 3;
const FIRST_LOOK_FACETS: usize = 16;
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
    /// The index cell (i, j) its box starts in: a triangle in several cells is taken only in
    /// the first of them a scan meets (worked out once here, not on every look).
    first: [u32; 2],
}

/// What a cell (or a block of cells) holds, for passing it over when a tool piece can stand on
/// none of it: the box (in XY) round its triangles, whole, and their highest point. A triangle
/// reaching over many cells (a flat floor under the whole part is two) would stretch that box over
/// the part, so those count only by their highest point.
#[derive(Clone, Copy, Debug)]
struct Extent {
    lo: [f64; 2],
    hi: [f64; 2],
    top: f64,
    /// The highest point of the triangles that reach over many cells.
    wide_top: f64,
}

impl Extent {
    const NONE: Extent = Extent { lo: [f64::INFINITY; 2], hi: [f64::NEG_INFINITY; 2], top: f64::NEG_INFINITY, wide_top: f64::NEG_INFINITY };

    fn join(&mut self, o: &Extent) {
        for k in 0..2 {
            self.lo[k] = self.lo[k].min(o.lo[k]);
            self.hi[k] = self.hi[k].max(o.hi[k]);
        }
        self.top = self.top.max(o.top);
        self.wide_top = self.wide_top.max(o.wide_top);
    }
}

/// Whether nothing in the box `lo..hi` (XY), no higher than `top`, can hold `pc` above `floor`
/// with its tip anywhere in the box round the segment `a..b`: the box is out of its reach, or
/// `top` less the profile's height at the nearest the box comes is no higher. A triangle in the box
/// that could is never missed, so passing the box over changes no answer.
#[inline]
fn misses(pc: &Piece, lo: [f64; 2], hi: [f64; 2], top: f64, a: [f64; 2], b: [f64; 2], floor: f64) -> bool {
    // The profile's lowest point is its bottom: no need for the distance.
    if top - pc.lift <= floor {
        return true;
    }
    // As `out_of_reach`: the bound leans on the profile never falling as it goes out.
    if !(pc.slope >= 0.0 && pc.corner >= 0.0) {
        return false;
    }
    let dx = (lo[0] - a[0].max(b[0])).max(a[0].min(b[0]) - hi[0]).max(0.0);
    let dy = (lo[1] - a[1].max(b[1])).max(a[1].min(b[1]) - hi[1]).max(0.0);
    // A hair nearer than measured, so rounding never leaves out a triangle that touches.
    let near = ((dx * dx + dy * dy).sqrt() - 1e-7 * (1.0 + pc.radius)).max(0.0);
    match pc.height(near) {
        None => true,
        Some(h) => top - h <= floor,
    }
}

/// How many times [`misses_move`] halves a move.
const MOVE_HALVINGS: u32 = 3;

/// [`misses`] for the tip moving straight from `a` to `b`, each part of the move held to its own
/// height: a move up a slope is well above its low end by the time it is over the higher ground.
/// Halved only where the whole stretch doesn't settle it, and given up at the first short stretch
/// that still might touch.
fn misses_move(pc: &Piece, lo: [f64; 2], hi: [f64; 2], top: f64, a: P3, b: P3, halvings: u32) -> bool {
    if misses(pc, lo, hi, top, [a[0], a[1]], [b[0], b[1]], a[2].min(b[2]) + TOUCH) {
        return true;
    }
    if halvings == 0 {
        return false;
    }
    let m = [0.5 * (a[0] + b[0]), 0.5 * (a[1] + b[1]), 0.5 * (a[2] + b[2])];
    misses_move(pc, lo, hi, top, a, m, halvings - 1) && misses_move(pc, lo, hi, top, m, b, halvings - 1)
}

/// A body's faces as facets, indexed by grids in the toolpath frame's XY.
#[derive(Clone, Debug)]
pub struct Facets {
    tris: Vec<Tri>,
    bound: f64,
    /// Each facet is in one of these: the first holds the small ones, the next, in larger cells,
    /// those that reach over many cells of the one before. In one grid a part with fine threads
    /// and a flat top had that top in every cell under it, and a holder beside it was asked about
    /// some 100 thousand of them each time (a 1/16 in ball's finish, 2026-12-25).
    grids: Vec<Grid>,
    bounds: Option<Box3>,
}

/// The most grids a part's facets are shared out over.
const MAX_GRIDS: usize = 4;
/// How many facets reaching over many cells are worth a grid of their own.
const WORTH_A_GRID: usize = 64;

/// Some of the facets by the cells they lie in.
#[derive(Clone, Debug)]
struct Grid {
    origin: [f64; 2],
    cell: f64,
    nx: usize,
    ny: usize,
    /// Per cell: where its triangles start in `items` (one more entry than cells).
    starts: Vec<u32>,
    items: Vec<u32>,
    /// Per cell: how high its triangles go and how far they reach across.
    extent: Vec<Extent>,
    /// Per block of `BLOCK` x `BLOCK` cells: the same of its cells.
    block_extent: Vec<Extent>,
    /// The same of each quarter of a block (`QUARTER` x `QUARTER` cells).
    quarter_extent: Vec<Extent>,
    /// The same of each run of `RUN` entries of `items`, and of each `RUN` runs: a small detail on
    /// a big part puts very many triangles in one cell, passed over a run at a time.
    run_extent: Vec<Extent>,
    long_run_extent: Vec<Extent>,
    /// The same of every triangle.
    all: Extent,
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

/// Whether the tool stands clear over the whole plane of triangle `t`, with its tip at `a` and at
/// `b`: then it does all along the straight move between them (its height over a plane is linear
/// along the move), and nothing on the triangle reaches it. Settles the long thin triangles of a
/// cone or a cylinder, of which very many stand near the tool and only the one it leans on is close.
#[inline]
fn over_its_plane(pc: &Piece, t: &Tri, a: P3, b: P3) -> bool {
    // As `out_of_reach`; and a near upright plane says little and rounds badly.
    if !(pc.slope >= 0.0 && pc.corner >= 0.0 && t.n[2] > 1e-3) {
        return false;
    }
    let (sx, sy) = (t.n[0] / t.n[2], t.n[1] / t.n[2]);
    let s = (sx * sx + sy * sy).sqrt();
    // The place on the profile that comes nearest the plane: where it has the plane's slope.
    let rho = touch_radius(pc, s).min(pc.radius);
    let Some(h) = pc.height(rho) else { return false };
    // Far above rounding, far below the room any move is given.
    let near = 1e-7;
    // Written so that a number that is not one keeps the triangle.
    [a, b].iter().all(|tip| t.p[0][2] - sx * (tip[0] - t.p[0][0]) - sy * (tip[1] - t.p[0][1]) + rho * s - h <= tip[2] - near)
}

/// Whether triangle `t` stays under the plane the tool's surface leans on where it comes nearest
/// to it, for the tip moving straight from `a` to `b`: then nothing on the triangle reaches the
/// tool anywhere along the move.
///
/// The profile is convex, so the plane touching it anywhere is nowhere above it: the tool at tip
/// `s` lies above `s.z + h0 + g . (q - s - d0)` at every `q`. The height of a triangle's point over
/// that plane is linear in the point and in the place along the move, so it is largest at a corner
/// and at an end: six looks settle the whole triangle over the whole move. Any touching place gives
/// a true answer; the one taken here, where a plane of the triangle's own slope would touch, gives
/// nearly the exact one for a small triangle, where the box's highest point overstates a slope.
#[inline]
fn under_the_tool(pc: &Piece, t: &Tri, a: P3, b: P3) -> bool {
    if !(pc.slope >= 0.0 && pc.corner >= 0.0) {
        return false;
    }
    let c = [(t.p[0][0] + t.p[1][0] + t.p[2][0]) / 3.0, (t.p[0][1] + t.p[1][1] + t.p[2][1]) / 3.0];
    let nxy = (t.n[0] * t.n[0] + t.n[1] * t.n[1]).sqrt();
    let rho = if t.n[2] > 1e-12 { touch_radius(pc, nxy / t.n[2]) } else { pc.radius };
    let axis = if nxy > 1e-12 { [c[0] + rho * t.n[0] / nxy, c[1] + rho * t.n[1] / nxy] } else { c };
    let m = [b[0] - a[0], b[1] - a[1]];
    let mm = m[0] * m[0] + m[1] * m[1];
    let s = if mm > 0.0 { (((axis[0] - a[0]) * m[0] + (axis[1] - a[1]) * m[1]) / mm).clamp(0.0, 1.0) } else { 0.0 };
    let d = [c[0] - a[0] - s * m[0], c[1] - a[1] - s * m[1]];
    let far = (d[0] * d[0] + d[1] * d[1]).sqrt();
    // By the tool's rim a round corner stands on end: no plane to lean on.
    if far > 0.999 * pc.radius {
        return false;
    }
    let Some(h) = pc.height(far) else { return false };
    let rate = pc.rate(far);
    let g = if far > 1e-12 { [rate * d[0] / far, rate * d[1] / far] } else { [0.0, 0.0] };
    // Rounding is far under this; a triangle this near is worked out in full.
    let near = 1e-10;
    for tip in [a, b] {
        for q in &t.p {
            let up = q[2] - h - g[0] * (q[0] - tip[0] - d[0]) - g[1] * (q[1] - tip[1] - d[1]);
            // Written so that a number that is not one keeps the triangle.
            if !(up <= tip[2] - near) {
                return false;
            }
        }
    }
    true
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

impl Grid {
    /// The grid of `these` of `tris` over the area `(origin, width, height)`, and those of them left
    /// for the next grid, when one `may_leave` some.
    fn new(tris: &mut [Tri], these: &[u32], (origin, w, h): ([f64; 2], f64, f64), may_leave: bool) -> (Grid, Vec<u32>) {
        // About one cell per triangle, never more than the cap.
        let want = these.len().clamp(1, MAX_CELLS) as f64;
        let cell = ((w * h / want).sqrt()).max(w.max(h) / 2048.0).max(1e-6);
        let nx = ((w / cell).floor() as usize + 1).max(1);
        let ny = ((h / cell).floor() as usize + 1).max(1);
        let ix = |v: f64, o: f64, n: usize| (((v - o) / cell).floor().max(0.0) as usize).min(n - 1);
        let span = |t: &Tri| (ix(t.lo[0], origin[0], nx), ix(t.hi[0], origin[0], nx), ix(t.lo[1], origin[1], ny), ix(t.hi[1], origin[1], ny));
        let over_many = |t: &Tri| {
            let (i0, i1, j0, j1) = span(t);
            (i1 - i0).max(j1 - j0) >= BLOCK
        };
        let mut wide: Vec<u32> = if may_leave { these.iter().copied().filter(|&k| over_many(&tris[k as usize])).collect() } else { Vec::new() };
        // A few stay, and so does what would only be the same grid again.
        if wide.len() < WORTH_A_GRID || 2 * wide.len() > these.len() {
            wide.clear();
        }
        let kept: Vec<u32> =
            if wide.is_empty() { these.to_vec() } else { these.iter().copied().filter(|&k| !over_many(&tris[k as usize])).collect() };
        for &k in &kept {
            let t = &mut tris[k as usize];
            t.first = [ix(t.lo[0], origin[0], nx) as u32, ix(t.lo[1], origin[1], ny) as u32];
        }
        let mut counts = vec![0u32; nx * ny + 1];
        for t in kept.iter().map(|&k| &tris[k as usize]) {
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
        let mut extent = vec![Extent::NONE; nx * ny];
        let mut run_extent = vec![Extent::NONE; items.len().div_ceil(RUN)];
        for (k, t) in kept.iter().map(|&k| (k, &tris[k as usize])) {
            let (i0, i1, j0, j1) = span(t);
            let own = if (i1 - i0).max(j1 - j0) >= BLOCK {
                Extent { wide_top: t.zmax, ..Extent::NONE }
            } else {
                Extent { lo: t.lo, hi: t.hi, top: t.zmax, ..Extent::NONE }
            };
            for i in i0..=i1 {
                for j in j0..=j1 {
                    let c = i * ny + j;
                    items[fill[c] as usize] = k;
                    run_extent[fill[c] as usize / RUN].join(&own);
                    fill[c] += 1;
                    extent[c].join(&own);
                }
            }
        }
        let (bx, by, qy) = (nx.div_ceil(BLOCK), ny.div_ceil(BLOCK), ny.div_ceil(QUARTER));
        let mut block_extent = vec![Extent::NONE; bx * by];
        let mut quarter_extent = vec![Extent::NONE; nx.div_ceil(QUARTER) * qy];
        for i in 0..nx {
            for j in 0..ny {
                let b = (i / BLOCK) * by + j / BLOCK;
                block_extent[b].join(&extent[i * ny + j]);
                quarter_extent[(i / QUARTER) * qy + j / QUARTER].join(&extent[i * ny + j]);
            }
        }
        let mut long_run_extent = vec![Extent::NONE; run_extent.len().div_ceil(RUN)];
        for (r, e) in run_extent.iter().enumerate() {
            long_run_extent[r / RUN].join(e);
        }
        let mut all = Extent::NONE;
        for e in &block_extent {
            all.join(e);
        }
        let grid = Grid { origin, cell, nx, ny, starts, items, extent, block_extent, quarter_extent, run_extent, long_run_extent, all };
        (grid, wide)
    }

    fn cells(&self, b: Box3, lo: [f64; 2], hi: [f64; 2]) -> Option<(usize, usize, usize, usize)> {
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
            tris.push(Tri { p, n, lo, hi, zmax, group: u32::try_from(group).unwrap_or(0), first: [0, 0] });
        }
        if tris.len() > u32::MAX as usize / 2 {
            return Err(SurfaceError::Parameter { name: "facet count", value: tris.len() as f64 });
        }
        let (origin, w, h) = match bounds {
            Some(b) => ([b.min[0], b.min[1]], b.max[0] - b.min[0], b.max[1] - b.min[1]),
            None => ([0.0, 0.0], 0.0, 0.0),
        };
        let mut grids = Vec::new();
        let mut left: Vec<u32> = (0..tris.len() as u32).collect();
        while grids.is_empty() || !left.is_empty() {
            let (grid, wide) = Grid::new(&mut tris, &left, (origin, w, h), grids.len() + 1 < MAX_GRIDS);
            grids.push(grid);
            left = wide;
        }
        Ok(Facets { tris, bound, grids, bounds })
    }

    /// The facets cut off at the height `z`, what lies under it kept; `None` with nothing there.
    pub(crate) fn under(&self, z: f64) -> Result<Option<Facets>, SurfaceError> {
        let mut out: Vec<([P3; 3], usize)> = Vec::new();
        for t in &self.tris {
            // Round the triangle, the corners under it and where its edges cross it.
            let mut kept: Vec<P3> = Vec::new();
            for k in 0..3 {
                let (a, b) = (t.p[k], t.p[(k + 1) % 3]);
                if a[2] <= z {
                    kept.push(a);
                }
                if (a[2] <= z) != (b[2] <= z) {
                    let s = (z - a[2]) / (b[2] - a[2]);
                    kept.push([a[0] + s * (b[0] - a[0]), a[1] + s * (b[1] - a[1]), z]);
                }
            }
            if let Some(&a) = kept.first() {
                out.extend(kept.windows(2).skip(1).filter_map(|w| Some(([a, *w.first()?, *w.last()?], 0))));
            }
        }
        if out.is_empty() { Ok(None) } else { Facets::new(out, self.bound).map(Some) }
    }

    /// Every facet whose box, seen from above, meets `lo..hi`.
    pub(crate) fn each_near(&self, lo: [f64; 2], hi: [f64; 2], mut f: impl FnMut(&[P3; 3])) {
        self.scan(lo, hi, |_| false, |t| {
            f(&t.p);
            true
        });
    }

    /// The highest the facets reach over `at`; `None` beside them all.
    pub fn top_at(&self, at: [f64; 2]) -> Option<f64> {
        let mut top: Option<f64> = None;
        self.scan(at, at, |_| false, |t| {
            if let Some(z) = crate::caps::height_at(&t.p, at) {
                top = Some(top.map_or(z, |o| o.max(z)));
            }
            true
        });
        top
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

    /// Every facet's corners, each on a face of the body.
    pub fn corners(&self) -> impl Iterator<Item = P3> + '_ {
        self.tris.iter().flat_map(|t| t.p)
    }

    /// Every facet's corners as given, with its group.
    pub fn grouped(&self) -> impl Iterator<Item = ([P3; 3], usize)> + '_ {
        self.tris.iter().map(|t| (t.p, t.group as usize))
    }

    /// The box round every facet, grown by the bound (the true faces lie in it).
    pub fn bounds(&self) -> Option<Box3> {
        let e = self.bound;
        self.bounds.map(|b| Box3 { min: [b.min[0] - e, b.min[1] - e, b.min[2] - e], max: [b.max[0] + e, b.max[1] + e, b.max[2] + e] })
    }

    /// Every triangle whose box meets `lo..hi`, each once, in the index's order; `f` answers
    /// false to stop (and so does this). A cell or a block of cells whose triangles' box and
    /// highest point `skip` turns down is passed over whole: a tool piece high above the part (a
    /// holder) then costs a few looks, however wide it is, and so does a face of very many small
    /// triangles that falls away from the tool faster than the tool's own shape.
    fn scan(&self, lo: [f64; 2], hi: [f64; 2], skip: impl Fn(&Extent) -> bool, mut f: impl FnMut(&Tri) -> bool) -> bool {
        self.grids.iter().all(|grid| self.scan_grid(grid, lo, hi, &skip, &mut f))
    }

    /// [`Self::scan`] of one of the grids.
    fn scan_grid(&self, grid: &Grid, lo: [f64; 2], hi: [f64; 2], skip: &impl Fn(&Extent) -> bool, f: &mut impl FnMut(&Tri) -> bool) -> bool {
        let Some((i0, i1, j0, j1)) = self.bounds.and_then(|b| grid.cells(b, lo, hi)) else { return true };
        let (by, qy) = (grid.ny.div_ceil(BLOCK), grid.ny.div_ceil(QUARTER));
        if skip(&grid.all) {
            return true;
        }
        for bi in i0 / BLOCK..=i1 / BLOCK {
            for bj in j0 / BLOCK..=j1 / BLOCK {
                if skip(&grid.block_extent[bi * by + bj]) {
                    continue;
                }
                // The block's quarters worth going into: asked once each, and the cells still
                // taken in the whole block's order, so which facet is met first never changes.
                let mut worth = [[false; 2]; 2];
                for (qi, row) in worth.iter_mut().enumerate() {
                    for (qj, w) in row.iter_mut().enumerate() {
                        *w = grid.quarter_extent.get((2 * bi + qi) * qy + 2 * bj + qj).is_some_and(|e| 2 * bj + qj < qy && !skip(e));
                    }
                }
                for i in i0.max(bi * BLOCK)..=i1.min(bi * BLOCK + BLOCK - 1) {
                    for j in j0.max(bj * BLOCK)..=j1.min(bj * BLOCK + BLOCK - 1) {
                        let c = i * grid.ny + j;
                        if !worth[(i % BLOCK) / QUARTER][(j % BLOCK) / QUARTER] || skip(&grid.extent[c]) {
                            continue;
                        }
                        let (mut at, end) = (grid.starts[c] as usize, grid.starts[c + 1] as usize);
                        // Few enough are asked one by one.
                        let runs = end - at > 2 * RUN;
                        let mut asked = usize::MAX;
                        while at < end {
                            if runs && at / RUN != asked {
                                asked = at / RUN;
                                if (at.is_multiple_of(RUN * RUN) || at == grid.starts[c] as usize) && skip(&grid.long_run_extent[asked / RUN]) {
                                    at = (asked / RUN + 1) * RUN * RUN;
                                    continue;
                                }
                                if skip(&grid.run_extent[asked]) {
                                    at = (asked + 1) * RUN;
                                    continue;
                                }
                            }
                            let t = &self.tris[grid.items[at] as usize];
                            at += 1;
                            // A triangle in several cells is taken in the first of them asked
                            // about (a cell passed over is no higher than its triangles).
                            if (t.first[0] as usize).max(i0) != i || (t.first[1] as usize).max(j0) != j {
                                continue;
                            }
                            if t.hi[0] < lo[0] || t.hi[1] < lo[1] || t.lo[0] > hi[0] || t.lo[1] > hi[1] {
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

    /// The tip height some facet near where the tool touches asks for at `(x, y)`, a hair lowered
    /// (`-inf` when the looks find none): never above the true answer, and close to it on a
    /// smooth face. The facets under the axis say which way the ground slopes, and the tool
    /// touches uphill of its axis, where a plane of that slope would.
    fn first_look(&self, stack: &Stack, x: f64, y: f64) -> f64 {
        let mut best = f64::NEG_INFINITY;
        let groups = stack.groups.len() + 1;
        let mut at = [x, y];
        for _ in 0..FIRST_LOOKS {
            let Some(b) = self.bounds else { break };
            let mut up: Option<(f64, [f64; 2])> = None;
            let under = self.grids.iter().filter_map(|grid| {
                let (i, _, j, _) = grid.cells(b, at, at)?;
                let c = i * grid.ny + j;
                Some(grid.items[grid.starts[c] as usize..grid.starts[c + 1] as usize].iter().take(FIRST_LOOK_FACETS))
            });
            for &k in under.flatten() {
                let t = &self.tris[k as usize];
                let group = if (t.group as usize) < groups { t.group as usize } else { 0 };
                let Some(raw) = stack.group(group).first() else { continue };
                let pc = raw.grown(self.bound, self.bound);
                if let Some((z, _)) = tri_drop(&pc, &t.p, t.n, x, y)
                    && up.is_none_or(|u| z > u.0)
                {
                    let nxy = (t.n[0] * t.n[0] + t.n[1] * t.n[1]).sqrt();
                    let rho = if t.n[2] > 1e-12 { touch_radius(&pc, nxy / t.n[2]) } else { pc.radius };
                    up = Some((z, if nxy > 0.0 { [x - rho * t.n[0] / nxy, y - rho * t.n[1] / nxy] } else { [x, y] }));
                }
            }
            let Some((z, next)) = up else { break };
            best = best.max(z);
            at = next;
        }
        best - 1e-6
    }

    /// The highest tip height any facet asks for at `(x, y)`; with a `ceiling`, the first found
    /// above it. Each group's pieces in turn, the flutes first, each grown by the bound and
    /// looking only where the facets are high enough to reach it.
    ///
    /// With `from`, facets that can only ask for less than it are passed over: an answer above
    /// `from` is the same one the whole search gives; one at or below it says nothing.
    fn search(&self, stack: &Stack, x: f64, y: f64, ceiling: Option<f64>, from: Option<f64>) -> Option<Found> {
        let mut best: Option<Found> = None;
        // A first look where the tool most likely touches gives a height to beat, so the scan
        // passes over all that can't: a hair under it, so the scan still finds the same facet.
        let floor = std::cell::Cell::new(ceiling.or(from).unwrap_or_else(|| self.first_look(stack, x, y)));
        let groups = stack.groups.len() + 1;
        for group in 0..groups {
            for raw in stack.group(group) {
                let pc = raw.grown(self.bound, self.bound);
                let r = pc.radius;
                let go_on = self.scan(
                    [x - r, y - r],
                    [x + r, y + r],
                    |e| e.wide_top - pc.lift <= floor.get() && misses(&pc, e.lo, e.hi, e.top, [x, y], [x, y], floor.get()),
                    |t| {
                        // A triangle of a group the stack does not name meets the tool as group 0.
                        let its = if (t.group as usize) < groups { t.group as usize } else { 0 };
                        if its != group
                            || misses(&pc, t.lo, t.hi, t.zmax, [x, y], [x, y], floor.get())
                            || over_its_plane(&pc, t, [x, y, floor.get()], [x, y, floor.get()])
                            || under_the_tool(&pc, t, [x, y, floor.get()], [x, y, floor.get()])
                            || out_of_reach(&pc, t, [x, y], [x, y], floor.get())
                        {
                            return true;
                        }
                        if let Some((z, at)) = tri_drop(&pc, &t.p, t.n, x, y)
                            && best.as_ref().is_none_or(|b| z > b.z)
                        {
                            floor.set(floor.get().max(z));
                            best = Some(Found { z, at, n: t.n, group, by: pc.part });
                        }
                        !matches!((&best, ceiling), (Some(b), Some(c)) if b.z > c + TOUCH)
                    },
                );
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
        let f = self.search(stack, x, y, None, None);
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
                if let Some(f) = self.search(stack, x, y, None, Some(from))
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
        let f = self.search(stack, x, y, None, None);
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
        Ok(match self.search(stack, x, y, Some(z), None) {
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
        // A level move is as high at every place along it: halving it only narrows the nearest way.
        let halvings = if still { 0 } else { MOVE_HALVINGS };
        let (min, max) = ([a[0].min(b[0]), a[1].min(b[1])], [a[0].max(b[0]), a[1].max(b[1])]);
        let back = |p: P3| sub(p, m);
        let over = |z: Option<(f64, P3)>| z.is_some_and(|z| z.0 > a[2] + TOUCH);
        let groups = stack.groups.len() + 1;
        let mut hit = false;
        'all: for group in 0..groups {
            for raw in stack.group(group) {
                let pc = raw.grown(self.bound, self.bound);
                let r = pc.radius;
                let clear = self.scan(
                    [min[0] - r, min[1] - r],
                    [max[0] + r, max[1] + r],
                    |e| e.wide_top - pc.lift <= low + TOUCH && misses_move(&pc, e.lo, e.hi, e.top, a, b, halvings),
                    |t| {
                        let its = if (t.group as usize) < groups { t.group as usize } else { 0 };
                        if its != group
                            || misses(&pc, t.lo, t.hi, t.zmax, [a[0], a[1]], [b[0], b[1]], low + TOUCH)
                            || over_its_plane(&pc, t, a, b)
                            || under_the_tool(&pc, t, a, b)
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
                    },
                );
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
        let (mut left_out, mut kept, mut under) = (0, 0, 0);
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
            let t = Tri { p, n, lo, hi, zmax, group: 0, first: [0, 0] };
            let a = [12.0 * next() - 6.0, 12.0 * next() - 6.0];
            let b = if case % 3 == 0 { a } else { [12.0 * next() - 6.0, 12.0 * next() - 6.0] };
            let z = 4.0 * next() - 2.0;
            // The same for the plane test, its move climbing or falling.
            let (pa, pb) = ([a[0], a[1], z], [b[0], b[1], z + if case % 3 == 0 { 0.0 } else { 6.0 * next() - 3.0 }]);
            if under_the_tool(&pc, &t, pa, pb) || misses_move(&pc, t.lo, t.hi, t.zmax, pa, pb, MOVE_HALVINGS) {
                under += 1;
                for k in 0..=64 {
                    let s = k as f64 / 64.0;
                    let at = [0, 1, 2].map(|i| pa[i] + s * (pb[i] - pa[i]));
                    if let Some((d, _)) = tri_drop(&pc, &t.p, t.n, at[0], at[1]) {
                        assert!(d <= at[2] + TOUCH + 1e-9, "case {case}: under the tool, but it stands at {d} at {at:?}");
                    }
                }
            }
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
        assert!(left_out > 500 && kept > 500 && under > 500, "{left_out} left out, {kept} kept, {under} under the tool");
    }

    /// What a scan passes over changes no answer, to the last bit: a fine bowl in a block with a
    /// floor and walls of a few long triangles, asked for heights, touched places and moves, and
    /// every facet asked in turn without passing any over.
    #[test]
    fn what_a_scan_passes_over_changes_no_answer() {
        let z = |i: usize, j: usize| {
            let (x, y) = (0.25 * i as f64 - 10.0, 0.25 * j as f64 - 10.0);
            0.04 * (x * x + y * y) - if (x - 4.0).abs() < 1.0 { 0.7 } else { 0.0 }
        };
        let at = |i: usize, j: usize| [0.25 * i as f64 - 10.0, 0.25 * j as f64 - 10.0, z(i, j)];
        let mut mesh = Vec::new();
        for i in 0..80 {
            for j in 0..80 {
                mesh.push(([at(i, j), at(i + 1, j), at(i + 1, j + 1)], 0));
                mesh.push(([at(i, j), at(i + 1, j + 1), at(i, j + 1)], (i / 40) % 2));
            }
        }
        let c = |x: f64, y: f64, z: f64| [12.0 * x, 12.0 * y, z];
        for z in [-3.0, 8.5] {
            // A floor under it all, and a rim on one side only.
            let y0 = if z < 0.0 { -1.0 } else { 0.9 };
            mesh.push(([c(-1.0, y0, z), c(1.0, y0, z), c(1.0, 1.0, z)], 0));
            mesh.push(([c(-1.0, y0, z), c(1.0, 1.0, z), c(-1.0, 1.0, z)], 0));
        }
        mesh.push(([c(-1.0, -1.0, -3.0), c(-1.0, 1.0, -3.0), c(-1.0, 1.0, 8.5)], 0));
        let facets = Facets::new(mesh, 0.002).unwrap();
        let p = |lift, flat, corner, slope, radius, part| Piece { lift, flat, corner, slope, radius, part };
        let holder = p(6.0, 4.0, 0.0, 1.0, 7.0, Part::Holder);
        let mut seed = 0x0b0e_2026_1222_u64;
        let mut next = move || {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            ((seed >> 11) as f64) / ((1u64 << 53) as f64)
        };
        let (mut clear, mut hit) = (0, 0);
        for flutes in [
            p(0.0, 0.0, 1.5, 0.0, 1.5, Part::Flutes),
            p(0.0, 1.0, 0.5, 0.0, 1.5, Part::Flutes),
            p(0.0, 1.5, 0.0, 0.0, 1.5, Part::Flutes),
            p(0.0, 0.2, 0.0, 1.0, 1.5, Part::Flutes),
        ] {
            let stack = Stack { pieces: vec![flutes, holder], groups: vec![vec![flutes.grown(0.3, 0.1), holder]] };
            let all = |x: f64, y: f64, moved: P3| of_every_facet(&facets, &stack, x, y, moved);
            for _ in 0..25 {
                let a = [22.0 * next() - 11.0, 22.0 * next() - 11.0];
                let want = all(a[0], a[1], [0.0; 3]);
                let got = facets.touching(&stack, a[0], a[1]).unwrap();
                assert_eq!(got.drop.z.map(f64::to_bits), want.map(|w| w.0.to_bits()), "height at {a:?}");
                let Some((za, ..)) = want else { continue };
                assert!((got.at.unwrap()[2] - want.unwrap().1[2]).abs() < 1e-9, "touched at {a:?}");
                let b = [a[0] + 3.0 * next() - 1.5, a[1] + 3.0 * next() - 1.5];
                let Some((zb, ..)) = all(b[0], b[1], [0.0; 3]) else { continue };
                // From just under to a little over both ends' heights: some clear, some not.
                let lift = 0.4 * next() - 0.01;
                let (a, b) = ([a[0], a[1], za + lift], [b[0], b[1], zb + lift]);
                let highest = (0..=20).filter_map(|k| {
                    let m = sub(b, a).map(|v| v * k as f64 / 20.0);
                    all(a[0], a[1], m).map(|w| w.0)
                });
                let over = highest.fold(f64::NEG_INFINITY, f64::max) - a[2];
                match facets.move_clear(&stack, a, b).unwrap() {
                    MoveCheck::Clear => {
                        clear += 1;
                        assert!(over <= 2.0 * TOUCH, "called clear, {over} into the part: {a:?} to {b:?}");
                    }
                    _ => {
                        hit += 1;
                        // Between the places looked at the part may stand a little higher.
                        assert!(over > -0.05, "called a hit, {over} off the part: {a:?} to {b:?}");
                    }
                }
            }
        }
        assert!(clear > 10 && hit > 10, "{clear} clear, {hit} hits");
    }

    /// The height, place and normal the tool gets at `(x, y)` asking every facet in turn, each
    /// first moved by `-moved`.
    fn of_every_facet(facets: &Facets, stack: &Stack, x: f64, y: f64, moved: P3) -> Option<(f64, P3, P3)> {
        let mut best: Option<(f64, P3, P3)> = None;
        for group in 0..=stack.groups.len() {
            for raw in stack.group(group) {
                let pc = raw.grown(facets.bound, facets.bound);
                for t in facets.tris.iter().filter(|t| t.group as usize == group) {
                    let q = t.p.map(|q| sub(q, moved));
                    if let Some((z, at)) = tri_drop(&pc, &q, t.n, x, y)
                        && best.is_none_or(|b| z > b.0)
                    {
                        best = Some((z, at, t.n));
                    }
                }
            }
        }
        best
    }

    /// Fine threads beside a flat top made of long thin triangles (a 1/16 in ball's finish that
    /// took minutes, 2026-12-25): the long ones get larger cells of their own, so no facet
    /// is listed under very many cells, and every answer is the one all the facets give.
    #[test]
    fn long_facets_over_small_ones_are_not_listed_in_every_cell() {
        let mut mesh: Vec<([P3; 3], usize)> = Vec::new();
        // Small bumps, 40 by 40.
        let at = |i: usize, j: usize| [0.25 * i as f64, 0.25 * j as f64, 0.2 * ((i * 7 + j * 3) % 5) as f64];
        for i in 0..160 {
            for j in 0..160 {
                mesh.push(([at(i, j), at(i + 1, j), at(i + 1, j + 1)], 0));
                mesh.push(([at(i, j), at(i + 1, j + 1), at(i, j + 1)], 0));
            }
        }
        let small = mesh.len();
        // A flat top 12 over them beside the bumps, in slivers right across it.
        let edge = |x: f64, k: usize| [x, 0.02 * k as f64, 12.0];
        for k in 0..2000 {
            mesh.push(([edge(40.0, k), edge(80.0, k), edge(80.0, k + 1)], 0));
            mesh.push(([edge(40.0, k), edge(80.0, k + 1), edge(40.0, k + 1)], 0));
        }
        let facets = Facets::new(mesh, 0.00125).unwrap();
        assert!(facets.grids.len() > 1);
        let listed: usize = facets.grids.iter().map(|g| g.items.len()).sum();
        let mut tris = facets.tris.clone();
        let every: Vec<u32> = (0..tris.len() as u32).collect();
        let first = &facets.grids[0];
        let (w, h) = (first.nx as f64 * first.cell, first.ny as f64 * first.cell);
        let (one, left) = Grid::new(&mut tris, &every, (first.origin, w, h), false);
        assert!(left.is_empty());
        assert!(2 * listed < one.items.len(), "listed {listed} times, {} in one grid", one.items.len());
        // Every facet is in one of the grids only, the small ones in the first.
        let mut held = vec![0; facets.len()];
        for grid in &facets.grids {
            let mut its = grid.items.clone();
            its.sort_unstable();
            its.dedup();
            its.iter().for_each(|&k| held[k as usize] += 1);
        }
        assert!(held.iter().all(|&n| n == 1));
        assert!(facets.grids[0].items.iter().all(|&k| (k as usize) < small));
        // A 1/16 ball under a shank and a holder that hangs over the top's edge.
        let piece = |lift: f64, flat: f64, corner: f64, radius: f64, part: Part| Piece { lift, flat, corner, slope: 0.0, radius, part };
        let v = vec![piece(0.0, 0.0, 0.8, 0.8, Part::Flutes), piece(5.0, 1.6, 0.0, 1.6, Part::Shank), piece(9.0, 12.0, 0.0, 12.0, Part::Holder)];
        let stack = Stack { pieces: v.clone(), groups: vec![v] };
        let mut by_holder = 0;
        for k in 0..40 {
            let p = [22.0 + 0.61 * k as f64, 3.0 + 0.83 * k as f64];
            let want = of_every_facet(&facets, &stack, p[0], p[1], [0.0; 3]).unwrap();
            let got = facets.touching(&stack, p[0], p[1]).unwrap().drop;
            assert_eq!(got.z.map(f64::to_bits), Some(want.0.to_bits()), "height at {p:?}");
            by_holder += usize::from(got.by == Part::Holder);
            for near in [want.0 - 3.0, want.0, want.0 + 0.7] {
                assert_eq!(facets.drop_near_at(&stack, p[0], p[1], near, 0.02).unwrap().z, got.z, "looked for from {near}");
            }
            for off in [-0.01, 0.01] {
                assert_eq!(facets.fits_at(&stack, p[0], p[1], want.0 + off).unwrap() == Fit::Proved, off > 0.0);
            }
        }
        assert!(by_holder > 5, "the holder was held {by_holder} times");
    }

    /// A small countersink in a big plate puts hundreds of long thin triangles in one cell of the
    /// index. What is passed over there (runs of a cell's list, triangles whose plane the tool
    /// clears) changes no height and no move, along the cone just off it, on it and in it.
    #[test]
    fn a_small_countersink_in_a_big_plate_gets_the_answers_every_facet_gives() {
        let n = 260;
        let ring = |r: f64, z: f64, i: usize| {
            let a = std::f64::consts::TAU * (i % n) as f64 / n as f64;
            [30.0 + r * a.cos(), 40.0 + r * a.sin(), z]
        };
        let mut mesh = Vec::new();
        for i in 0..n {
            for (a, b, group) in [((5.5, -12.0), (5.5, -5.0), 0), ((5.5, -5.0), (10.5, 0.0), 1), ((10.5, 0.0), (400.0, 0.0), 0)] {
                mesh.push(([ring(a.0, a.1, i), ring(b.0, b.1, i), ring(b.0, b.1, i + 1)], group));
                mesh.push(([ring(a.0, a.1, i), ring(b.0, b.1, i + 1), ring(a.0, a.1, i + 1)], group));
            }
        }
        let facets = Facets::new(mesh, 0.00125).unwrap();
        let most = facets.grids[0].starts.windows(2).map(|w| w[1] - w[0]).max().unwrap() as usize;
        assert!(most > 4 * RUN, "the fullest cell holds {most}");
        let v = vec![Piece { lift: 0.0, flat: 0.0, corner: 3.0, slope: 0.0, radius: 3.0, part: Part::Flutes }];
        let stack = Stack { pieces: v.clone(), groups: vec![v] };
        let (mut clear, mut hit) = (0, 0);
        for k in 0..60 {
            let a = 0.1 + 0.37 * k as f64;
            let r = 2.7 + 0.12 * k as f64;
            let tip = |a: f64| [30.0 + r * a.cos(), 40.0 + r * a.sin()];
            let (p, q) = (tip(a), tip(a + 0.05));
            let want = of_every_facet(&facets, &stack, p[0], p[1], [0.0; 3]).unwrap();
            let got = facets.touching(&stack, p[0], p[1]).unwrap();
            assert_eq!(got.drop.z.map(f64::to_bits), Some(want.0.to_bits()), "height at {p:?}");
            for off in [-0.01, 0.0005, 0.01] {
                let z = want.0 + off;
                let fits = facets.fits_at(&stack, p[0], p[1], z).unwrap() == Fit::Proved;
                assert_eq!(fits, off > 0.0, "{off} over the height at {p:?}");
                let (from, to) = ([p[0], p[1], z], [q[0], q[1], z]);
                let over = (0..=40)
                    .filter_map(|j| of_every_facet(&facets, &stack, p[0], p[1], sub(to, from).map(|v| v * j as f64 / 40.0)))
                    .fold(f64::NEG_INFINITY, |m, w| m.max(w.0))
                    - z;
                match facets.move_clear(&stack, from, to).unwrap() {
                    MoveCheck::Clear => {
                        clear += 1;
                        assert!(over <= 2.0 * TOUCH, "called clear, {over} into the part at {p:?}");
                    }
                    _ => {
                        hit += 1;
                        assert!(over > -1e-4, "called a hit, {over} off the part at {p:?}");
                    }
                }
            }
        }
        assert!(clear > 30 && hit > 30, "{clear} clear, {hit} hits");
    }

    /// The tool clear of a triangle's whole plane ([`over_its_plane`]) stands on the triangle
    /// nowhere along the move, and is found clear from a hair over it: random triangles, most of
    /// them long and thin, under ball, bull, flat and cone-tipped pieces.
    #[test]
    fn a_tool_clear_of_a_triangles_plane_never_stands_on_the_triangle() {
        let mut seed = 0x91a7_2026_1223_u64;
        let mut next = move || {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            ((seed >> 11) as f64) / ((1u64 << 53) as f64)
        };
        let (mut over, mut looked, mut just) = (0, 0, 0);
        for case in 0..20_000 {
            let pc = match case % 4 {
                0 => Piece { lift: 0.0, flat: 0.0, corner: 3.0, slope: 0.0, radius: 3.0, part: Part::Flutes },
                1 => Piece { lift: 0.0, flat: 2.0, corner: 1.0, slope: 0.0, radius: 3.0, part: Part::Flutes },
                2 => Piece { lift: 0.5, flat: 3.0, corner: 0.0, slope: 0.0, radius: 3.0, part: Part::Flutes },
                _ => Piece { lift: 0.0, flat: 0.2, corner: 0.0, slope: 1.0, radius: 3.0, part: Part::Flutes },
            };
            let mut v = |w: f64| [w * (next() - 0.5), w * (next() - 0.5), 0.6 * w * (next() - 0.5)];
            let (o, along) = (v(5.0), v(if case % 3 == 0 { 4.0 } else { 400.0 }));
            let p = [o, [o[0] + along[0], o[1] + along[1], o[2] + along[2]], v(5.0)];
            let Some(n) = normal(&p) else { continue };
            let t = Tri { p, n, lo: [0.0; 2], hi: [0.0; 2], zmax: 0.0, group: 0, first: [0, 0] };
            let (a, b) = (v(8.0), v(8.0));
            if over_its_plane(&pc, &t, a, b) {
                over += 1;
                for k in 0..=32 {
                    let at = [0, 1, 2].map(|i| a[i] + k as f64 / 32.0 * (b[i] - a[i]));
                    if let Some((z, _)) = tri_drop(&pc, &p, n, at[0], at[1]) {
                        looked += 1;
                        assert!(z <= at[2], "case {case}: clear of the plane, but it stands at {z} at {at:?}");
                    }
                }
            }
            // Where it touches inside the triangle, it is over the plane from a hair higher.
            if n[2] > 0.01
                && let Some((z, at)) = tri_drop(&pc, &p, n, a[0], a[1])
                && inside_xy(&p, at[0], at[1])
                && p.iter().zip(p.iter().cycle().skip(1)).all(|(u, w)| {
                    let l = (w[0] - u[0]).hypot(w[1] - u[1]);
                    ((w[0] - u[0]) * (at[1] - u[1]) - (w[1] - u[1]) * (at[0] - u[0])).abs() > 1e-6 * l
                })
            {
                just += 1;
                let (low, high) = ([a[0], a[1], z - 1e-5], [a[0], a[1], z + 1e-5]);
                assert!(!over_its_plane(&pc, &t, low, low) && over_its_plane(&pc, &t, high, high), "case {case}");
            }
        }
        assert!(over > 2_000 && looked > 5_000 && just > 200, "{over} over, {looked} looked at, {just} touching");
    }

    /// The height a triangle holds the tool at is never over its tangent ([`climb`]) anywhere along
    /// the move: random triangles, pieces and moves.
    #[test]
    fn a_triangle_never_holds_the_tool_over_its_tangent() {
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
            // The tangent at the move's start, by the place touched there.
            let line = tri_drop(&pc, &p, n, a[0], a[1]).and_then(|(z, at)| Some((z, climb(&pc, at, [a[0], a[1]], m)?)));
            let Some((z, up)) = line else { continue };
            tried += 1;
            for k in 0..=32 {
                let s = k as f64 / 32.0;
                if let Some((h, _)) = tri_drop(&pc, &p, n, a[0] + s * m[0], a[1] + s * m[1]) {
                    looked += 1;
                    let past = h - s * m[2] - (z + s * up);
                    assert!(past <= SURE, "case {case}: {past} over the tangent at {s}");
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
