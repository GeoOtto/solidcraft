//! The columns of a stock read straight off a solid's facets ([`ClosedFacets`]).
//!
//! Asking the signed distance finds a column's surface by halving, and each look is a search for
//! the nearest facet: a casting's took seconds (George, 2026-12-24). Here each facet is laid over
//! the columns it is near, once.
//!
//! What is read is the solid grown by `r`, the points inside it or within `r` of its surface: the
//! solid is no smaller than its body for the `r` its facets may stand off it, and a stock that
//! must not be read small is grown further. Within `r` of one facet lie the points of a convex
//! solid (the facet rolled round with a ball), so a column meets it in one length, known exactly
//! ([`Rolled::along`]). Those lengths joined are the column's **skin**. What is between two lengths
//! of skin is further than `r` from the surface all along, so it is material as a whole or not at
//! all: the facets passed on the way up say which, each turned up or down. A column they do not say
//! it of plainly is left to the signed distance, as every column was.

use cad_geom::det::DetMath;
use solidcraft_math::{Rigid3, Vec3, Vec3Geom};

/// One body's facets: a closed surface, each facet's corners turning left seen from outside.
#[derive(Clone, Debug)]
pub struct ClosedFacets<'a> {
    pub nodes: &'a [Vec3],
    /// Each facet's corners, by their index in `nodes`.
    pub facets: &'a [[u32; 3]],
    /// How far outside each facet the solid still is, mm: above 0, one for every facet. At a corner
    /// looser than the rest a facet's is the most of its corners'.
    pub proud: Vec<f64>,
}

impl ClosedFacets<'_> {
    /// The same solid, `by` mm bigger all round.
    #[must_use]
    pub fn grown(self, by: f64) -> Self {
        ClosedFacets { proud: self.proud.iter().map(|r| r + by).collect(), ..self }
    }
}

/// The grid of columns: `count` of them along each axis, the first at `first`, `cell` apart.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Grid {
    pub first: [f64; 2],
    pub cell: f64,
    pub count: [usize; 2],
}

impl Grid {
    /// The columns along `axis` from `lo` to `hi`.
    fn between(&self, axis: usize, lo: f64, hi: f64) -> std::ops::Range<usize> {
        let (Some(&first), Some(&count)) = (self.first.get(axis), self.count.get(axis)) else { return 0..0 };
        // A cast takes what is under 0 to 0. One more at either end, for the rounding.
        let at = |v: f64| (v - first) / self.cell;
        let (from, to) = ((at(lo).ceil() - 1.0).max(0.0) as usize, (at(hi).floor() + 2.0).max(0.0) as usize);
        from.min(count)..to.min(count)
    }
}

/// A facet in the columns' frame, and how far off it the solid still is.
#[derive(Clone, Copy, Debug)]
struct Rolled {
    corners: [Vec3; 3],
    names: [u32; 3],
    /// Its unit normal; 0 where it has none.
    normal: Vec3,
    r: f64,
}

impl Rolled {
    /// The length of the column at `(x, y)` within `r` of the facet, or `None`.
    fn along(&self, x: f64, y: f64) -> Option<(f64, f64)> {
        let mut out: Option<(f64, f64)> = None;
        let mut take = |lo: f64, hi: f64| out = Some(out.map_or((lo, hi), |(a, b)| (a.min(lo), b.max(hi))));
        let [a, b, c] = self.corners;
        // The highest (and lowest) point rolled off the inside of the facet, where the ball
        // touching it there is over (under) this column; else it is rolled off a side.
        let n = if self.normal.z < 0.0 { -self.normal } else { self.normal };
        if n.z > 1e-9 {
            for up in [1.0, -1.0] {
                let q = [x - up * self.r * n.x, y - up * self.r * n.y];
                if let Some(z) = self.height(q) {
                    take(z + up * self.r * n.z, z + up * self.r * n.z);
                }
            }
        }
        for (p, q) in [(a, b), (b, c), (c, a)] {
            if let Some((lo, hi)) = side_along(p, q, self.r, x, y) {
                take(lo, hi);
            }
        }
        out
    }

    /// The facet's height at `q`, where it is over it.
    fn height(&self, q: [f64; 2]) -> Option<f64> {
        let [a, b, c] = self.corners;
        let cross = |p: Vec3, o: Vec3| (o.x - p.x) * (q[1] - p.y) - (o.y - p.y) * (q[0] - p.x);
        let (wa, wb, wc) = (cross(b, c), cross(c, a), cross(a, b));
        let whole = wa + wb + wc;
        let within = (wa >= 0.0 && wb >= 0.0 && wc >= 0.0) || (wa <= 0.0 && wb <= 0.0 && wc <= 0.0);
        (within && whole != 0.0).then(|| (wa * a.z + wb * b.z + wc * c.z) / whole)
    }

    /// Whether the column at `(x, y)` goes through the facet, and which way it is turned there: 1
    /// into the solid from below, −1 out of it. Of the two facets on a side the column passes
    /// through, one has it: which side of it the column is on is asked with its corners in one
    /// order for both, and a column right on it is taken as standing a hair beside it.
    fn through(&self, x: f64, y: f64) -> i32 {
        let [a, b, c] = self.corners;
        let [i, j, k] = self.names;
        let left = |p: Vec3, pi: u32, q: Vec3, qi: u32| {
            let ((p, q), turned) = if pi < qi { ((p, q), false) } else { ((q, p), true) };
            let (dx, dy) = (q.x - p.x, q.y - p.y);
            let over = dx * (y - p.y) - dy * (x - p.x);
            // Right on it: as if the column stood a hair on in x, and a hair of that on in y.
            let is = if over == 0.0 { dy < 0.0 || (dy == 0.0 && dx > 0.0) } else { over > 0.0 };
            is != turned
        };
        match (left(a, i, b, j), left(b, j, c, k), left(c, k, a, i)) {
            (true, true, true) => -1,
            (false, false, false) => 1,
            _ => 0,
        }
    }
}

/// The length of the column at `(x, y)` within `r` of the line from `p` to `q`, or `None`.
fn side_along(p: Vec3, q: Vec3, r: f64, x: f64, y: f64) -> Option<(f64, f64)> {
    let (dx, dy, dz) = (q.x - p.x, q.y - p.y, q.z - p.z);
    let long = dx.det_hypot(dy);
    // Seen from above: how far along the line the column is, and how far beside it.
    if long <= 1e-12 * r {
        let left = r * r - (x - p.x) * (x - p.x) - (y - p.y) * (y - p.y);
        return (left >= 0.0).then(|| (p.z.min(q.z) - left.sqrt(), p.z.max(q.z) + left.sqrt()));
    }
    let (ux, uy) = (dx / long, dy / long);
    let along = (x - p.x) * ux + (y - p.y) * uy;
    let beside = (x - p.x) * uy - (y - p.y) * ux;
    let left = r * r - beside * beside;
    if left < 0.0 {
        return None;
    }
    // The ball's centers over which it still reaches the column, from the column's own foot.
    let half = left.sqrt();
    let (from, to) = ((-along).max(-half), (long - along).min(half));
    if from > to {
        return None;
    }
    let slope = dz / long;
    let at = |s: f64| p.z + slope * (along + s);
    let reach = |s: f64| (left - s * s).max(0.0).sqrt();
    // The top of the ball over the column is highest where the line's slope meets the ball's.
    let best = half * slope / (1.0 + slope * slope).sqrt();
    let (high, low) = (best.clamp(from, to), (-best).clamp(from, to));
    Some((at(low) - reach(low), at(high) + reach(high)))
}

/// The facets of each body over each row of the grid.
#[derive(Debug)]
pub(crate) struct FacetRows {
    grid: Grid,
    bodies: Vec<(Vec<Rolled>, Vec<Vec<u32>>)>,
}

/// One facet over one column.
#[derive(Clone, Copy, Debug)]
struct Over {
    column: usize,
    lo: f64,
    hi: f64,
    through: i32,
}

/// What a row is worked out in, kept from one body to the next.
type Lengths = Vec<(f64, f64)>;

impl FacetRows {
    /// The facets of `bodies` in the frame `to_solid` brings into theirs; `None` where one of them
    /// can't be read so (a facet without its corners, or not one growth above 0 for every facet).
    pub(crate) fn new(bodies: &[ClosedFacets<'_>], to_solid: &Rigid3, grid: Grid) -> Option<FacetRows> {
        let back = to_solid.inverse();
        let mut out = Vec::with_capacity(bodies.len());
        for body in bodies {
            if body.proud.len() != body.facets.len() || !body.proud.iter().all(|r| *r > 0.0 && r.is_finite()) {
                return None;
            }
            let nodes: Vec<Vec3> = body.nodes.iter().map(|p| back.point(*p)).collect();
            let mut rolled = Vec::with_capacity(body.facets.len());
            let mut rows = vec![Vec::new(); grid.count[1]];
            for (n, (names, &r)) in body.facets.iter().zip(&body.proud).enumerate() {
                let [a, b, c] = names.map(|i| nodes.get(i as usize).copied().filter(|p| p.is_finite()));
                let corners = [a?, b?, c?];
                let across = (corners[1] - corners[0]).cross(corners[2] - corners[0]);
                let normal = if across.len() > 0.0 { across * (1.0 / across.len()) } else { Vec3::ZERO };
                let ys = corners.map(|p| p.y);
                let (lo, hi) = (ys[0].min(ys[1]).min(ys[2]) - r, ys[0].max(ys[1]).max(ys[2]) + r);
                let at = u32::try_from(n).ok()?;
                for row in rows.get_mut(grid.between(1, lo, hi))? {
                    row.push(at);
                }
                rolled.push(Rolled { corners, names: *names, normal, r });
            }
            out.push((rolled, rows));
        }
        Some(FacetRows { grid, bodies: out })
    }

    /// The material of each column of row `j`, lowest first, not joined; `None` for a column the
    /// facets do not say it of.
    pub(crate) fn row(&self, j: usize) -> Vec<Option<Lengths>> {
        let mut out = vec![Some(Vec::new()); self.grid.count[0]];
        let y = self.grid.first[1] + j as f64 * self.grid.cell;
        let mut over = Vec::new();
        for (rolled, rows) in &self.bodies {
            over.clear();
            for f in rows.get(j).into_iter().flatten().filter_map(|&f| rolled.get(f as usize)) {
                let xs = f.corners.map(|p| p.x);
                let (lo, hi) = (xs[0].min(xs[1]).min(xs[2]) - f.r, xs[0].max(xs[1]).max(xs[2]) + f.r);
                for column in self.grid.between(0, lo, hi) {
                    let x = self.grid.first[0] + column as f64 * self.grid.cell;
                    if let Some((lo, hi)) = f.along(x, y) {
                        over.push(Over { column, lo, hi, through: f.through(x, y) });
                    }
                }
            }
            over.sort_by(|a, b| a.column.cmp(&b.column).then(a.lo.total_cmp(&b.lo)));
            for at in over.chunk_by(|a, b| a.column == b.column) {
                let Some(column) = at.first().and_then(|o| out.get_mut(o.column)) else { continue };
                match (column.as_mut(), one_column(at)) {
                    (Some(lengths), Some(more)) => lengths.extend(more),
                    _ => *column = None,
                }
            }
        }
        for lengths in out.iter_mut().flatten() {
            lengths.sort_by(|a, b| a.0.total_cmp(&b.0));
        }
        out
    }
}

/// The material of one column of one body from the facets over it, lowest first: their skins, and
/// what is between two of them where it is inside. `None` where it can't be told which it is.
fn one_column(over: &[Over]) -> Option<Lengths> {
    let mut out: Lengths = Vec::new();
    let mut inside = 0;
    for o in over {
        match out.last_mut() {
            // The next skin begins inside this one, or all between is material.
            Some(last) if o.lo <= last.1 || inside == 1 => last.1 = last.1.max(o.hi),
            // Neither in nor out: the facets cross each other, or the rounding does.
            Some(_) if inside != 0 => return None,
            _ => out.push((o.lo, o.hi)),
        }
        inside += o.through;
    }
    (inside == 0).then_some(out)
}
