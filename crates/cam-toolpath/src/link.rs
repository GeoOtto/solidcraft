//! Stay-down links (cam-plan "Plan - Stay-down linking (2026-12-06)"): the shortest way from one
//! point to another inside a tool-centre region the operation has already swept, so the whole
//! tool stays in cut material, used instead of a lift when it is no slower.
//!
//! The route runs through the vertices of a polygon that lies inside the region by
//! construction, every vertex moved [`TOL_LINK`] into the region:
//! - a line of the region's boundary stays a line;
//! - an arc whose concave side faces the region (the region inside its circle) becomes chords,
//!   each no more than [`TOL_LINK`] from the arc, which lie inside the circle;
//! - an arc whose convex side faces the region (a hole's arc, a concave corner) becomes tangent
//!   lines round it, which lie outside its circle.
//!
//! Every leg of a route is then checked exactly against the true region (it crosses none of
//! its loops and its middle is inside), so the polygon only proposes; it never decides.

use cad_geom::det::DetMath;
use std::cmp::Ordering;
use std::collections::BinaryHeap;

use cad_values::{Region2, Seg2, Vec2};
use solidcraft_kernel_api::regions::{RegionPlace, Regions};
use solidcraft_math::prelude::*;

use crate::ToolpathError;
use crate::geom2::{TOL, line_hits_seg};

/// How far route vertices sit inside the region, and the most a chord strays from its arc (mm).
pub const TOL_LINK: f64 = 0.01;

/// A region whose route polygon would have more vertices than this is not routed: the tool
/// lifts, as it would without routing, so the time a link takes stays bounded.
pub const MAX_LINK_VERTICES: usize = 2000;

/// The longest route worth staying down for, against a lift that ends with a descent of `drop`
/// at the plunge feed: `route / cutting <= drop / plunge`. Rapids count as free, so a route
/// this long is never slower than lifting.
pub fn stay_down_budget(drop: f64, cutting: f64, plunge: f64) -> f64 {
    if drop > 0.0 && cutting.is_finite() && cutting > 0.0 && plunge.is_finite() && plunge > 0.0 { drop * cutting / plunge } else { 0.0 }
}

/// The points to feed through, after `a`, to reach `b` inside `region` (tool centres), the last
/// one `b`; `None` when there is no route of length at most `budget` (or the region is too
/// detailed to route, or holds a segment that is not a line or an arc). With `ends`, the legs
/// that leave `a` and reach `b` need only stay inside `ends` instead: a pocket's link crosses
/// the one stepover band from the swept rings to the next ring's start, and an adaptive link
/// the one front width between the swept front and a chain on the next.
///
/// # Errors
/// The kernel refused to place a point.
pub fn route<K: Regions>(
    kernel: &K,
    region: &[Region2],
    ends: Option<&[Region2]>,
    a: Vec2,
    b: Vec2,
    budget: f64,
) -> Result<Option<Vec<Vec2>>, ToolpathError> {
    route_legs(kernel, region, ends, a, b, budget, false)
}

/// [`route`]; with `legs_only`, `ends` holds only for a leg that leaves `a` for a vertex of
/// `region` or reaches `b` from one, never for the straight move `a`-`b` (which must then lie in
/// `region`): a banded adaptive's link leaves the band's edge for the open stock cut clear of
/// it, rather than running along the edge beside the band's uncut stock.
///
/// # Errors
/// The kernel refused to place a point.
pub fn route_legs<K: Regions>(
    kernel: &K,
    region: &[Region2],
    ends: Option<&[Region2]>,
    a: Vec2,
    b: Vec2,
    budget: f64,
    legs_only: bool,
) -> Result<Option<Vec<Vec2>>, ToolpathError> {
    if a.dist(b) > budget + TOL {
        return Ok(None);
    }
    let ends = ends.unwrap_or(region);
    if clear(kernel, if legs_only { region } else { ends }, a, b)? {
        return Ok(Some(vec![b]));
    }
    let Some(verts) = vertices(region) else { return Ok(None) };
    // A way round a rough outline asks for a clear leg tens of thousands of times.
    let (within, ends) = (Ground::new(region), Ground::new(ends));
    // Nodes: 0 = a, 1 = b, then the polygon's vertices. A* on length, edges checked lazily.
    // Legs only: then a's and b's nearest points of `region` (2 and 3), the only nodes their
    // legs reach, so a link leaves the edge it starts on square to it.
    let mut nodes = vec![a, b];
    if legs_only {
        let near = |p: Vec2| -> Result<Option<Vec2>, ToolpathError> {
            for r in region {
                if kernel.region_place(r, p).map_err(ToolpathError::kernel)? == RegionPlace::Inside {
                    return Ok(Some(p));
                }
            }
            Ok(nearest_inside(region, p))
        };
        let (Some(pa), Some(pb)) = (near(a)?, near(b)?) else { return Ok(None) };
        nodes.extend([pa, pb]);
    }
    nodes.extend(verts);
    let n = nodes.len();
    let mut g = vec![f64::INFINITY; n];
    let mut from = vec![usize::MAX; n];
    let mut done = vec![false; n];
    let mut open = BinaryHeap::new();
    g[0] = 0.0;
    open.push(Entry { f: a.dist(b), node: 0 });
    while let Some(Entry { node: u, .. }) = open.pop() {
        if done[u] {
            continue;
        }
        done[u] = true;
        if u == 1 {
            let mut pts = Vec::new();
            let mut at = 1;
            while at != 0 {
                pts.push(nodes[at]);
                at = from[at];
            }
            pts.reverse();
            return Ok(Some(pts));
        }
        for v in 1..n {
            if done[v] {
                continue;
            }
            let gv = g[u] + nodes[u].dist(nodes[v]);
            if gv >= g[v] || gv + nodes[v].dist(b) > budget + TOL {
                continue;
            }
            let leg = u == 0 || v == 1;
            if legs_only && leg && !(u == 0 && v == 2 || u == 3 && v == 1) {
                continue;
            }
            let on = if leg && !(legs_only && u == 0 && v == 1) { &ends } else { &within };
            if !on.clear(kernel, nodes[u], nodes[v])? {
                continue;
            }
            g[v] = gv;
            from[v] = u;
            open.push(Entry { f: gv + nodes[v].dist(b), node: v });
        }
    }
    Ok(None)
}

/// Whether the straight move `a`-`b` stays inside `region`: it crosses or touches none of its
/// loops (except within [`TOL`] of its ends) and its middle is inside.
pub fn clear<K: Regions>(kernel: &K, region: &[Region2], a: Vec2, b: Vec2) -> Result<bool, ToolpathError> {
    if a.dist(b) <= TOL {
        return Ok(true);
    }
    for r in region {
        for lp in r.loops() {
            if lp.segs.iter().any(|s| line_hits_seg(a, b, s)) {
                return Ok(false);
            }
        }
    }
    let mid = a.lerp(b, 0.5);
    for r in region {
        if kernel.region_place(r, mid).map_err(ToolpathError::kernel)? != RegionPlace::Outside {
            return Ok(true);
        }
    }
    Ok(false)
}

/// A region laid out to ask [`clear`] of many moves: its sides in runs of [`RUN`], each with the box
/// round it, so a move is held against the sides of the runs it comes near alone.
struct Ground<'a> {
    runs: Vec<([Vec2; 2], Vec<Seg2>)>,
    places: Vec<crate::place::Places<'a>>,
}

/// Sides in a run of a [`Ground`].
const RUN: usize = 12;

/// How far past a run's box (mm) a move still counts as near it: well over the rounding in a side's
/// box and in where a move meets it.
const RUN_SLACK: f64 = 1e-4;

impl<'a> Ground<'a> {
    fn new(region: &'a [Region2]) -> Ground<'a> {
        let everywhere = [Vec2::new(f64::NEG_INFINITY, f64::NEG_INFINITY), Vec2::new(f64::INFINITY, f64::INFINITY)];
        let round = |run: &[Seg2]| {
            // Any other kind of side counts as hit by every move ([`line_hits_seg`]).
            if run.iter().any(|s| !matches!(s, Seg2::Line { .. } | Seg2::Arc { .. })) {
                return everywhere;
            }
            run.iter().map(|s| s.bounds()).fold([everywhere[1], everywhere[0]], |[lo, hi], b| {
                [Vec2::new(lo.x.min(b.min.x), lo.y.min(b.min.y)), Vec2::new(hi.x.max(b.max.x), hi.y.max(b.max.y))]
            })
        };
        let runs = region.iter().flat_map(|r| r.loops()).flat_map(|lp| lp.segs.chunks(RUN)).map(|run| (round(run), run.to_vec())).collect();
        Ground { runs, places: region.iter().map(crate::place::Places::new).collect() }
    }

    /// [`clear`] in this region.
    fn clear<K: Regions>(&self, kernel: &K, a: Vec2, b: Vec2) -> Result<bool, ToolpathError> {
        let d = b - a;
        if d.len() <= TOL {
            return Ok(true);
        }
        let apart = |[lo, hi]: &[Vec2; 2]| {
            let beside = a.x.min(b.x) > hi.x + RUN_SLACK
                || a.x.max(b.x) < lo.x - RUN_SLACK
                || a.y.min(b.y) > hi.y + RUN_SLACK
                || a.y.max(b.y) < lo.y - RUN_SLACK;
            // All of the box on one side of the move's line.
            let (mid, half) = (lo.lerp(*hi, 0.5), (*hi - *lo) * 0.5 + Vec2::new(RUN_SLACK, RUN_SLACK));
            beside || d.cross(mid - a).abs() > d.x.abs() * half.y + d.y.abs() * half.x
        };
        if self.runs.iter().any(|(round, run)| !apart(round) && run.iter().any(|s| line_hits_seg(a, b, s))) {
            return Ok(false);
        }
        let mid = a.lerp(b, 0.5);
        for r in &self.places {
            if r.place(kernel, mid)? != RegionPlace::Outside {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

/// The route polygon's vertices (see the module doc), each moved [`TOL_LINK`] into the region,
/// or `None` past [`MAX_LINK_VERTICES`] or for a segment that is not a line or an arc.
fn vertices(region: &[Region2]) -> Option<Vec<Vec2>> {
    let mut out = Vec::new();
    for r in region {
        for lp in r.loops() {
            // The loop as a closed polyline. Every loop of a region has the region on its left
            // (outer loops counter-clockwise, holes clockwise).
            let mut pts: Vec<Vec2> = Vec::new();
            for s in &lp.segs {
                match *s {
                    Seg2::Line { a, .. } => pts.push(a),
                    Seg2::Arc { center, radius, start, sweep } => {
                        if !(radius.is_finite() && radius > 0.0 && sweep.is_finite()) {
                            return None;
                        }
                        let at = |t: f64, rr: f64| center + Vec2::new(t.det_cos(), t.det_sin()) * rr;
                        pts.push(at(start, radius));
                        // Pieces of at most 2 acos(1 - TOL_LINK / r): a chord within TOL_LINK.
                        let max_piece = 2.0 * (1.0 - (TOL_LINK / radius).min(1.0)).det_acos();
                        let pieces = (sweep.abs() / max_piece.max(1e-3)).ceil().max(1.0);
                        if pieces > MAX_LINK_VERTICES as f64 {
                            return None;
                        }
                        let pieces = pieces as usize;
                        let step = sweep / pieces as f64;
                        if sweep > 0.0 {
                            // Region on the concave side (left of a counter-clockwise arc): chords.
                            for i in 1..pieces {
                                pts.push(at(start + step * i as f64, radius));
                            }
                        } else {
                            // Region on the convex side: the corners of the tangent lines.
                            let rr = radius / (step / 2.0).det_cos();
                            for i in 0..pieces {
                                pts.push(at(start + step * (i as f64 + 0.5), rr));
                            }
                        }
                    }
                    _ => return None,
                }
                if out.len() + pts.len() > MAX_LINK_VERTICES {
                    return None;
                }
            }
            let m = pts.len();
            for i in 0..m {
                let (prev, here, next) = (pts[(i + m - 1) % m], pts[i], pts[(i + 1) % m]);
                // Inward is the left of each edge; move along the sum of the two edges' left
                // normals (the bisector), or the one there is when the other is degenerate.
                let left = |d: Vec2| d.normalized().map(|u| u.perp());
                let inward = match (left(here - prev), left(next - here)) {
                    (Some(x), Some(y)) => (x + y).normalized().or(Some(x)),
                    (Some(x), None) | (None, Some(x)) => Some(x),
                    (None, None) => None,
                };
                if let Some(d) = inward {
                    out.push(here + d * TOL_LINK);
                }
            }
        }
    }
    Some(out)
}

/// The point of `region`'s loops nearest `p` (which lies outside it), moved [`TOL_LINK`] on
/// into the region. `None` for a region with a segment that is not a line or an arc.
pub(crate) fn nearest_inside(region: &[Region2], p: Vec2) -> Option<Vec2> {
    let mut best: Option<(f64, Vec2)> = None;
    for r in region {
        for lp in r.loops() {
            for s in &lp.segs {
                let q = match *s {
                    Seg2::Line { a, b } => {
                        let d = b - a;
                        let l2 = d.dot(d);
                        let t = if l2 > 0.0 { ((p - a).dot(d) / l2).clamp(0.0, 1.0) } else { 0.0 };
                        a + d * t
                    }
                    Seg2::Arc { center: c, radius: rr, .. } => {
                        let on = (p - c).normalized().map(|u| c + u * rr);
                        match on {
                            Some(q) if s.distance_to(q) <= TOL => q,
                            _ => {
                                if s.start().dist(p) <= s.end().dist(p) {
                                    s.start()
                                } else {
                                    s.end()
                                }
                            }
                        }
                    }
                    _ => return None,
                };
                let d = q.dist(p);
                if best.is_none_or(|(bd, _)| d < bd) {
                    best = Some((d, q));
                }
            }
        }
    }
    let (_, q) = best?;
    // Outside (or on the edge): into the region, away from `p`, or along the edge's left.
    Some(q + (q - p).normalized().unwrap_or_default() * (2.0 * TOL_LINK))
}

/// An A* queue entry, ordered so the smallest estimate pops first.
struct Entry {
    f: f64,
    node: usize,
}

impl PartialEq for Entry {
    fn eq(&self, other: &Self) -> bool {
        self.f.total_cmp(&other.f) == Ordering::Equal
    }
}

impl Eq for Entry {}

impl PartialOrd for Entry {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Entry {
    fn cmp(&self, other: &Self) -> Ordering {
        other.f.total_cmp(&self.f)
    }
}

#[cfg(test)]
mod tests {
    use solidcraft_kernel::backend::Solidcore;

    use super::*;

    /// Straight moves of every length and way across a rough ring, corner to corner some of them.
    #[test]
    fn a_move_is_clear_in_a_region_laid_out_where_it_is_clear_of_every_side() {
        let region = [crate::blend::tests::rough_piece()];
        let ground = Ground::new(&region);
        let corners: Vec<Vec2> = region.iter().flat_map(|r| r.loops()).flat_map(|lp| lp.segs.iter().map(|s| s.start())).collect();
        let mut ends: Vec<Vec2> = corners.iter().step_by(11).copied().collect();
        ends.extend((0..12).flat_map(|i| (0..12).map(move |j| Vec2::new(-22.0 + 4.01 * f64::from(i), -22.0 + 4.03 * f64::from(j)))));
        let (mut open, mut shut) = (0, 0);
        for (i, a) in ends.iter().enumerate() {
            for b in ends.iter().skip(i) {
                let whole = clear(&Solidcore, &region, *a, *b).unwrap();
                assert_eq!(ground.clear(&Solidcore, *a, *b).unwrap(), whole, "{a:?} to {b:?}");
                if whole { open += 1 } else { shut += 1 }
            }
        }
        assert!(open > 500 && shut > 500, "{open} clear, {shut} not");
    }
}
