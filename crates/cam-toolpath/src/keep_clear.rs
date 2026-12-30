//! A finished path kept clear of the setup's fixtures (George, 2026-12-16: "i want the fixture
//! components to be avoided by default using avoid distances set in the setup").
//!
//! The 3D finishing strategies (parallel, steep and shallow, 3D contour) make their passes over
//! the part alone. Afterwards every move is cut where its tool centre enters a fixture's
//! keep-out `K(z)` ([`KeepOut::at`]: each fixture grown by every tool band's radius plus the
//! radial avoid distance, read from the axial avoid distance under the tip up to the link
//! height), the stretches inside are dropped, and the gaps are linked as the strategies link
//! their passes: straight up to the link height, across, down to the plunge height over the next
//! start and fed down. A point outside `K(z)` is clear for every height from `z` up to the link
//! height, so the climb and the descent are clear too; the link height is raised over the tallest
//! fixture by the axial avoid distance, so the move across is clear.
//!
//! `K` is read at heights a step [`LEVEL_STEP`] apart from the tallest fixture's top plus the
//! axial distance down, each move against the level at or below its lowest point: `K` only grows
//! as `z` drops, so the level read holds the move's own keep-out (a superset by at most the
//! step). A move wholly above the tallest fixture by the axial distance is never read.

use std::collections::BTreeMap;

use cad_values::{Region2, Seg2, Vec2};
use solidcraft_cam_model::{Finding, FindingKind, Move, MoveKind, MoveRole, Tool, Vec3};
use solidcraft_kernel_api::regions::{RegionPlace, Regions};

use crate::fixtures::{Band, Fixtures, KeepOut, ToolBody};
use crate::geom2::seg_meets_seg;
use crate::{Stop, ToolpathError};
use solidcraft_math::prelude::*;

/// How far apart the heights the keep-out is read at are (mm).
pub const LEVEL_STEP: f64 = 0.5;

/// How many points an arc is checked at, besides its ends.
const ARC_SAMPLES: usize = 24;

/// One fixture's keep-out at one level, with its extent seen from above.
struct Fence {
    name: String,
    regions: Vec<Region2>,
    lo: [f64; 2],
    hi: [f64; 2],
}

/// The keep-outs read so far, by level (steps below the top).
struct Levels<'a> {
    keep: KeepOut<'a>,
    top: f64,
    /// Only asked whether a point is inside: not joined ([`KeepOut::apart_at`]).
    apart: bool,
    read: BTreeMap<i64, Vec<Fence>>,
}

impl Levels<'_> {
    /// The keep-outs for a move whose lowest point is at `z`; `None` when it is clear of every
    /// fixture by height alone.
    fn at<K: Regions>(&mut self, kernel: &K, z: f64) -> Result<Option<&[Fence]>, ToolpathError> {
        if !z.is_finite() || z >= self.top {
            return Ok(None);
        }
        let k = ((self.top - z) / LEVEL_STEP).ceil().max(1.0) as i64;
        if !self.read.contains_key(&k) {
            let level = self.top - k as f64 * LEVEL_STEP;
            let mut fences = Vec::new();
            let read = if self.apart { self.keep.apart_at(kernel, level)? } else { self.keep.at(kernel, level)? };
            for (name, regions) in read {
                let mut lo = [f64::INFINITY; 2];
                let mut hi = [f64::NEG_INFINITY; 2];
                for r in &regions {
                    for lp in r.loops() {
                        for s in &lp.segs {
                            let b = s.bounds();
                            lo = [lo[0].min(b.min.x), lo[1].min(b.min.y)];
                            hi = [hi[0].max(b.max.x), hi[1].max(b.max.y)];
                        }
                    }
                }
                if lo[0] <= hi[0] && lo[1] <= hi[1] {
                    fences.push(Fence { name, regions, lo, hi });
                }
            }
            self.read.insert(k, fences);
        }
        Ok(self.read.get(&k).map(|f| f.as_slice()).filter(|f| !f.is_empty()))
    }
}

/// The fixture whose keep-out holds `p` (on its boundary counts as clear: that is exactly the
/// avoid distance off the fixture).
fn holder<K: Regions>(kernel: &K, fences: &[Fence], p: Vec2) -> Result<Option<String>, ToolpathError> {
    for f in fences {
        if f.holds(kernel, p)? {
            return Ok(Some(f.name.clone()));
        }
    }
    Ok(None)
}

impl Fence {
    /// Whether `p` is inside it ([`holder`]).
    fn holds<K: Regions>(&self, kernel: &K, p: Vec2) -> Result<bool, ToolpathError> {
        if p.x < self.lo[0] || p.x > self.hi[0] || p.y < self.lo[1] || p.y > self.hi[1] {
            return Ok(false);
        }
        for r in &self.regions {
            if crate::place::place_of(kernel, r, p)? == RegionPlace::Inside {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// The lowest the move is inside it from its point `a`, which is, towards `b` beside it: to `b`
    /// itself, or to where it leaves (just past it, never short of it).
    fn lowest_to<K: Regions>(&self, kernel: &K, a: Vec3, b: Vec3) -> Result<f64, ToolpathError> {
        if b[2] >= a[2] || self.holds(kernel, Vec2::new(b[0], b[1]))? {
            return Ok(a[2].min(b[2]));
        }
        let (mut inside, mut out) = (0.0, 1.0);
        for _ in 0..EDGE_HALVINGS {
            let t = 0.5 * (inside + out);
            let p = lerp(a, b, t);
            if self.holds(kernel, Vec2::new(p[0], p[1]))? { inside = t } else { out = t }
        }
        Ok(lerp(a, b, out)[2])
    }
}

/// How often the way from a point inside a fixture's keep-out to one outside is halved to find
/// where it leaves: a quarter of the tool's width down to a few thousandths of a millimetre.
const EDGE_HALVINGS: usize = 12;

fn lerp(a: Vec3, b: Vec3, t: f64) -> Vec3 {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t]
}

fn dist(a: Vec3, b: Vec3) -> f64 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

/// Points along the arc move from `from` to `m.to` about `center` in the plane normal to
/// `normal`, the ends included.
pub(crate) fn arc_points(from: Vec3, m: &Move, center: Vec3, normal: Vec3, ccw: bool) -> Vec<Vec3> {
    let n_len = (normal[0].powi(2) + normal[1].powi(2) + normal[2].powi(2)).sqrt();
    if !(n_len > 0.0) {
        return vec![from, m.to];
    }
    let n = [normal[0] / n_len, normal[1] / n_len, normal[2] / n_len];
    let dot = |a: Vec3, b: Vec3| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let cross = |a: Vec3, b: Vec3| [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
    let flat = |p: Vec3| {
        let v = [p[0] - center[0], p[1] - center[1], p[2] - center[2]];
        let h = dot(v, n);
        ([v[0] - h * n[0], v[1] - h * n[1], v[2] - h * n[2]], h)
    };
    let (u0, h0) = flat(from);
    let (u1, h1) = flat(m.to);
    let mut sweep = dot(cross(u0, u1), n).atan2(dot(u0, u1));
    if ccw && sweep <= 1e-12 {
        sweep += std::f64::consts::TAU;
    } else if !ccw && sweep >= -1e-12 {
        sweep -= std::f64::consts::TAU;
    }
    let mut out = vec![from];
    for i in 1..ARC_SAMPLES {
        let t = i as f64 / ARC_SAMPLES as f64;
        let (s, c) = (sweep * t).sin_cos();
        // Rodrigues about n (u0 is normal to n).
        let w = cross(n, u0);
        let h = h0 + (h1 - h0) * t;
        out.push([
            center[0] + u0[0] * c + w[0] * s + n[0] * h,
            center[1] + u0[1] * c + w[1] * s + n[1] * h,
            center[2] + u0[2] * c + w[2] * s + n[2] * h,
        ]);
    }
    out.push(m.to);
    out
}

/// Adds `len` of cutting taken by fixture `name`, first taken at `p`.
fn add_taken(taken: &mut Vec<(String, Vec3, f64)>, name: String, p: Vec3, len: f64) {
    match taken.iter_mut().find(|(n, _, _)| *n == name) {
        Some(t) => t.2 += len,
        None => taken.push((name, p, len)),
    }
}

/// Where the straight move `from` to `to` crosses a keep-out boundary, seen from above: shares of
/// its length in order, its ends (0 and 1) included.
fn crossings(fences: &[Fence], from: Vec3, to: Vec3) -> Vec<f64> {
    let (a, b) = (Vec2::new(from[0], from[1]), Vec2::new(to[0], to[1]));
    let span = (b.x - a.x).hypot(b.y - a.y);
    let mut ts = vec![0.0, 1.0];
    if span > 1e-9 {
        let line = Seg2::Line { a, b };
        for s in fences.iter().flat_map(|f| &f.regions).flat_map(Region2::loops).flat_map(|lp| &lp.segs) {
            ts.extend(seg_meets_seg(&line, s).into_iter().map(|p| ((p.x - a.x).hypot(p.y - a.y) / span).clamp(0.0, 1.0)));
        }
    }
    ts.sort_by(f64::total_cmp);
    ts.dedup_by(|x, y| (*x - *y).abs() < 1e-9);
    ts
}

/// `moves` with each low hop (a sideways rapid under `link_z` tagged [`MoveRole::Link`]) taken up
/// to `link_z` where a fixture may be in its way that [`keep_moves_clear`] does not keep it off
/// (Verify Vera, 2026-12-23): every one when a fixture could not be read, else one that comes
/// within the avoid distances of a fixture the operation ignores. With no fixture in the setup
/// there is nothing to call this for: the passes run beside an unchecked vise anyway.
///
/// # Errors
/// As [`keep_moves_clear`].
pub fn raise_low_hops<K: Regions>(
    kernel: &K,
    fixtures: &dyn Fixtures,
    tool: &Tool,
    moves: Vec<Move>,
    link_z: f64,
    stop: Stop,
) -> Result<Vec<Move>, ToolpathError> {
    let ignored = fixtures.ignored();
    let unread = !fixtures.unchecked().is_empty() || ignored.is_some_and(|f| !f.unchecked().is_empty());
    let mut levels = match ignored.map(|f| (f, f.top())) {
        Some((f, Some(top))) if top.is_finite() => Some(Levels {
            keep: KeepOut::for_holes(f, tool, link_z),
            top: top + crate::fixtures::avoid_of(f).axial,
            apart: false,
            read: BTreeMap::new(),
        }),
        _ if !unread => return Ok(moves),
        _ => None,
    };
    let mut out: Vec<Move> = Vec::with_capacity(moves.len());
    let mut at: Option<Vec3> = None;
    for m in moves {
        stop.check()?;
        if m.kind.is_marker() {
            out.push(m);
            continue;
        }
        let hop = at.replace(m.to).filter(|p| {
            m.kind == MoveKind::Rapid && m.role == MoveRole::Link && p[2].min(m.to[2]) < link_z && (m.to[0] - p[0]).hypot(m.to[1] - p[1]) > 1e-9
        });
        let Some(p) = hop else {
            out.push(m);
            continue;
        };
        let mut near = unread;
        if !near
            && let Some(levels) = &mut levels
            && let Some(fences) = levels.at(kernel, p[2].min(m.to[2]))?
        {
            for w in crossings(fences, p, m.to).windows(2) {
                let mid = lerp(p, m.to, 0.5 * (w[0] + w[1]));
                near |= holder(kernel, fences, Vec2::new(mid[0], mid[1]))?.is_some();
            }
        }
        if near {
            // Plain rapids: only a hop that stays down is fed.
            out.push(Move::rapid([p[0], p[1], link_z.max(p[2])]));
            out.push(Move::rapid([m.to[0], m.to[1], link_z.max(p[2])]));
            out.push(Move::rapid(m.to));
        } else {
            out.push(m);
        }
    }
    Ok(out)
}

/// A kept stretch of one move: the move with its end at `to`, starting at `from`.
struct Piece {
    from: Vec3,
    mv: Move,
}

/// `moves` with every stretch whose tool centre enters a fixture's keep-out dropped and the gaps
/// linked at `link_z` (raised over the tallest fixture by the axial avoid distance), coming down
/// rapid to `plunge_from` over the next start and fed the rest at `plunge_feed`. One
/// [`FindingKind::FixtureBlocked`] per fixture that took any cutting away, at the first point it
/// took, with the length of cutting it took.
///
/// # Errors
/// A section the fixtures refuse, a kernel refusal, or [`ToolpathError::Cancelled`].
#[allow(clippy::too_many_arguments)]
pub fn keep_moves_clear<K: Regions>(
    kernel: &K,
    fixtures: &dyn Fixtures,
    tool: &Tool,
    moves: Vec<Move>,
    link_z: f64,
    plunge_from: f64,
    plunge_feed: f64,
    stop: Stop,
) -> Result<(Vec<Move>, Vec<Finding>), ToolpathError> {
    let Some(top) = fixtures.top().filter(|t| t.is_finite()) else {
        return Ok((moves, Vec::new()));
    };
    let link_z = KeepOut::clearance_over(fixtures, link_z);
    let keep = KeepOut::for_holes(fixtures, tool, link_z);
    let mut levels = Levels { keep, top: top + crate::fixtures::avoid_of(fixtures).axial, apart: false, read: BTreeMap::new() };

    // (fixture, first point taken, cutting length taken)
    let mut taken: Vec<(String, Vec3, f64)> = Vec::new();

    let mut pieces: Vec<Option<Piece>> = Vec::new(); // None marks a dropped stretch
    let mut prev: Option<Vec3> = None;
    for m in moves {
        // A finish at a small cusp has millions of moves (George's Stop, 2026-12-24).
        stop.check()?;
        let Some(from) = prev else {
            prev = Some(m.to);
            pieces.push(Some(Piece { from: m.to, mv: m }));
            continue;
        };
        prev = Some(m.to);
        let cutting = !matches!(m.kind, MoveKind::Rapid);
        match m.kind {
            MoveKind::Rapid | MoveKind::Linear => {
                let fences = match levels.at(kernel, from[2].min(m.to[2]))? {
                    Some(f) => f,
                    None => {
                        pieces.push(Some(Piece { from, mv: m }));
                        continue;
                    }
                };
                let (lo, hi) = ([from[0].min(m.to[0]), from[1].min(m.to[1])], [from[0].max(m.to[0]), from[1].max(m.to[1])]);
                if fences.iter().all(|f| hi[0] < f.lo[0] || lo[0] > f.hi[0] || hi[1] < f.lo[1] || lo[1] > f.hi[1]) {
                    pieces.push(Some(Piece { from, mv: m }));
                    continue;
                }
                for w in crossings(fences, from, m.to).windows(2) {
                    let (p, q) = (lerp(from, m.to, w[0]), lerp(from, m.to, w[1]));
                    let mid = lerp(from, m.to, 0.5 * (w[0] + w[1]));
                    match holder(kernel, fences, Vec2::new(mid[0], mid[1]))? {
                        Some(name) => {
                            add_taken(&mut taken, name, p, if cutting { dist(p, q) } else { 0.0 });
                            pieces.push(None);
                        }
                        None => pieces.push(Some(Piece { from: p, mv: Move { to: q, ..m.clone() } })),
                    }
                }
            }
            MoveKind::Arc { center, normal, ccw } => {
                let points = arc_points(from, &m, center, normal, ccw);
                let low = points.iter().map(|p| p[2]).fold(f64::INFINITY, f64::min);
                let mut hit = None;
                if let Some(fences) = levels.at(kernel, low)? {
                    for p in &points {
                        if let Some(name) = holder(kernel, fences, Vec2::new(p[0], p[1]))? {
                            hit = Some((name, *p));
                            break;
                        }
                    }
                }
                match hit {
                    Some((name, p)) => {
                        let len = points.windows(2).map(|w| dist(w[0], w[1])).sum::<f64>();
                        add_taken(&mut taken, name, p, len);
                        pieces.push(None);
                    }
                    None => pieces.push(Some(Piece { from, mv: m })),
                }
            }
            // Cycles and engraving are never made by these strategies: kept as they are.
            _ => pieces.push(Some(Piece { from, mv: m })),
        }
    }

    if taken.is_empty() {
        return Ok((pieces.into_iter().flatten().map(|p| p.mv).collect(), Vec::new()));
    }
    let mut out: Vec<Move> = Vec::new();
    let mut at: Option<Vec3> = None;
    let mut gap = false;
    for piece in pieces {
        let Some(Piece { from, mv }) = piece else {
            gap = true;
            continue;
        };
        if gap && let Some(cur) = at {
            if dist(cur, from) > 1e-9 {
                if cur[2] < link_z {
                    out.push(Move::rapid([cur[0], cur[1], link_z]));
                }
                out.push(Move::rapid([from[0], from[1], link_z.max(from[2])]));
                if from[2] < link_z {
                    let over = from[2] + plunge_from;
                    if over < link_z {
                        out.push(Move::rapid([from[0], from[1], over]));
                    }
                    out.push(Move::linear(from, plunge_feed, MoveRole::Plunge));
                }
            }
        } else if gap && at.is_none() {
            // Everything before this was dropped: come in over the fixtures.
            out.push(Move::rapid([from[0], from[1], link_z.max(from[2])]));
            if from[2] < link_z {
                let over = from[2] + plunge_from;
                if over < link_z {
                    out.push(Move::rapid([from[0], from[1], over]));
                }
                out.push(Move::linear(from, plunge_feed, MoveRole::Plunge));
            }
        }
        gap = false;
        at = Some(mv.to);
        out.push(mv);
    }
    // A path that ends inside a keep-out leaves from its last kept point.
    if gap
        && let Some(cur) = at
        && cur[2] < link_z
    {
        out.push(Move::rapid([cur[0], cur[1], link_z]));
    }
    // A link moved over a fixture took no cutting away: nothing to say.
    let findings = taken
        .into_iter()
        .filter(|(_, _, length)| *length > 1e-9)
        .map(|(fixture, p, length)| Finding { at: p, kind: FindingKind::FixtureBlocked { fixture, length } })
        .collect();
    Ok((out, findings))
}

/// Where one part of a toolpath's tool meets a fixture: the move (its index in the list), the
/// fixture, where on the move it is deepest in it (to the nearest point looked at), which part of the tool, and how far in it is
/// there (mm, at least 0): out to the fixture's side, or up over that fixture's own top
/// ([`Fixtures::top_near`]) where that is nearer.
#[derive(Clone, Debug, PartialEq)]
pub struct FixtureHit {
    pub move_index: usize,
    pub fixture: String,
    pub at: Vec3,
    pub depth: f64,
    pub body: ToolBody,
}

/// How far `p` is from the nearest of `regions`' boundaries (mm).
fn to_boundary(regions: &[Region2], p: Vec2) -> f64 {
    let mut best = f64::INFINITY;
    for r in regions {
        for lp in r.loops() {
            for s in &lp.segs {
                let d = match *s {
                    Seg2::Line { a, b } => {
                        let (dx, dy) = (b.x - a.x, b.y - a.y);
                        let l2 = dx * dx + dy * dy;
                        let t = if l2 > 0.0 { (((p.x - a.x) * dx + (p.y - a.y) * dy) / l2).clamp(0.0, 1.0) } else { 0.0 };
                        (p.x - a.x - t * dx).hypot(p.y - a.y - t * dy)
                    }
                    Seg2::Arc { center, radius, .. } => ((p.x - center.x).hypot(p.y - center.y) - radius).abs(),
                    _ => {
                        let b = s.bounds();
                        (p.x - 0.5 * (b.min.x + b.max.x)).hypot(p.y - 0.5 * (b.min.y + b.max.y))
                    }
                };
                best = best.min(d);
            }
        }
    }
    best
}

/// Where along the move `m` from `from` the fixtures are asked about.
fn looked_at(from: Vec3, m: &Move, tool: &Tool) -> Vec<Vec3> {
    match m.kind {
        MoveKind::Rapid | MoveKind::Linear => {
            let span = (m.to[0] - from[0]).hypot(m.to[1] - from[1]);
            let n = (span / (0.25 * tool.diameter.max(0.4))).ceil().clamp(1.0, 4096.0) as usize;
            (0..=n).map(|k| lerp(from, m.to, k as f64 / n as f64)).collect()
        }
        MoveKind::Arc { center, normal, ccw } => arc_points(from, m, center, normal, ccw),
        _ => vec![m.to],
    }
}

/// How far under a fixture's top the part `band` of the tool gets at the point `k` of a move's
/// `points`, inside its keep-out `fence` (mm), and whether that is under what stands there itself
/// rather than under the tallest of all.
///
/// The fences are those at the move's lowest point, `low`. How low this part of the tool is while it
/// is over the fixture, against the top of what of it is under the tool; as low as the move goes and
/// the tallest fixture where that top isn't told.
fn under_top<K: Regions>(
    kernel: &K,
    (fixtures, top, top_k): (&dyn Fixtures, f64, f64),
    fence: &Fence,
    band: &Band,
    (points, k, low): (&[Vec3], usize, f64),
) -> Result<(f64, bool), ToolpathError> {
    let p = points[k];
    let beside = [points[k.saturating_sub(1)], points[(k + 1).min(points.len() - 1)]];
    let step = beside.iter().map(|b| (b[0] - p[0]).det_hypot(b[1] - p[1])).fold(0.0, f64::max);
    Ok(match fixtures.top_near(&fence.name, Vec2::new(p[0], p[1]), band.radius + step) {
        Some(own) => {
            let z = fence.lowest_to(kernel, p, beside[0])?.min(fence.lowest_to(kernel, p, beside[1])?);
            (own.min(top) + (top_k - top) - (z + band.low), true)
        }
        None => ((top_k - (low + band.low)).max(0.0), false),
    })
}

/// Whether `tool`'s holder meets `fixtures` anywhere on `moves`: what [`fixture_hits`] says of it,
/// without how deep and where, so it stops at the first.
///
/// # Errors
/// As [`fixture_hits`].
pub fn holder_meets<K: Regions>(kernel: &K, fixtures: &dyn Fixtures, tool: &Tool, moves: &[Move]) -> Result<bool, ToolpathError> {
    let Some(top) = fixtures.top().filter(|t| t.is_finite()) else { return Ok(false) };
    let keep = KeepOut::for_holes(fixtures, tool, f64::NEG_INFINITY);
    let top_k = top + crate::fixtures::avoid_of(fixtures).axial;
    let bands = keep.band_by_band().into_iter().filter(|(body, ..)| *body == ToolBody::Holder);
    let mut bands: Vec<(Band, Levels<'_>)> =
        bands.map(|(_, band, keep)| (band, Levels { keep, top: top_k, apart: true, read: BTreeMap::new() })).collect();
    let mut prev: Option<Vec3> = None;
    for m in moves {
        let from = prev.unwrap_or(m.to);
        prev = Some(m.to);
        let mut points: Option<(Vec<Vec3>, f64)> = None;
        for (band, levels) in &mut bands {
            // An arc can bulge under its ends: only a straight move is told by them.
            let straight = matches!(m.kind, MoveKind::Rapid | MoveKind::Linear);
            if straight && from[2].min(m.to[2]) + band.low >= top_k + LEVEL_STEP {
                continue;
            }
            let (points, low) = &*points.get_or_insert_with(|| {
                let points = looked_at(from, m, tool);
                let low = points.iter().map(|p| p[2]).fold(f64::INFINITY, f64::min);
                (points, low)
            });
            if low + band.low >= top_k + LEVEL_STEP {
                continue;
            }
            let Some(fences) = levels.at(kernel, *low)? else { continue };
            for (k, p) in points.iter().enumerate() {
                for fence in fences {
                    if !fence.holds(kernel, Vec2::new(p[0], p[1]))? {
                        continue;
                    }
                    let (under, own) = under_top(kernel, (fixtures, top, top_k), fence, band, (points, k, *low))?;
                    if under > 0.0 || !own {
                        return Ok(true);
                    }
                }
            }
        }
    }
    Ok(false)
}

/// The moves of a toolpath whose tool meets `fixtures` (their own avoid distances added: give
/// zero to find only real contact), each part of the tool that does named once per move where it is
/// deepest in one, at most `max` of them (the bool: more were found). Read as [`keep_moves_clear`] reads them: each move
/// against the keep-out at its lowest point, the tool's bands reaching up to the tallest
/// fixture, less where it passes over that fixture's own top, so a move clear here is clear.
///
/// # Errors
/// A section the fixtures refuse, or a kernel refusal.
pub fn fixture_hits<K: Regions>(
    kernel: &K,
    fixtures: &dyn Fixtures,
    tool: &Tool,
    moves: &[Move],
    max: usize,
) -> Result<(Vec<FixtureHit>, bool), ToolpathError> {
    let Some(top) = fixtures.top().filter(|t| t.is_finite()) else {
        return Ok((Vec::new(), false));
    };
    let keep = KeepOut::for_holes(fixtures, tool, f64::NEG_INFINITY);
    let top_k = top + crate::fixtures::avoid_of(fixtures).axial;
    // Which part of the tool it is, asked only of a move that meets a fixture (Bill's vise,
    // 2026-12-25: a wide holder on the jaws' tops was called the flutes, down in the pocket).
    let mut bands: Vec<(ToolBody, Band, Levels<'_>)> = keep
        .band_by_band()
        .into_iter()
        .map(|(body, band, keep)| (body, band, Levels { keep, top: top_k, apart: false, read: BTreeMap::new() }))
        .collect();
    // (Most moves meet nothing: only the levels of those that do are read joined, for how deep.)
    let mut levels = Levels { keep, top: top_k, apart: true, read: BTreeMap::new() };
    let mut hits: Vec<FixtureHit> = Vec::new();
    let mut prev: Option<Vec3> = None;
    for (i, m) in moves.iter().enumerate() {
        let from = prev.unwrap_or(m.to);
        prev = Some(m.to);
        let points = looked_at(from, m, tool);
        let low = points.iter().map(|p| p[2]).fold(f64::INFINITY, f64::min);
        let Some(fences) = levels.at(kernel, low)? else { continue };
        let mut whole = None;
        for p in &points {
            if let Some(fixture) = holder(kernel, fences, Vec2::new(p[0], p[1]))? {
                whole = Some((fixture, *p));
                break;
            }
        }
        let Some((fixture, at)) = whole else { continue };
        let mut found: Vec<FixtureHit> = Vec::new();
        let mut over = false;
        for (body, band, levels) in &mut bands {
            // Over every fixture, also at the level `low` is read at: nothing to ask.
            if low + band.low >= top_k + LEVEL_STEP {
                continue;
            }
            let Some(fences) = levels.at(kernel, low)? else { continue };
            for (k, p) in points.iter().enumerate() {
                let q = Vec2::new(p[0], p[1]);
                // Every fixture there, not the first: the tool can be over one and in the one beside it.
                for fence in fences {
                    if !fence.holds(kernel, q)? {
                        continue;
                    }
                    let (under, own) = under_top(kernel, (fixtures, top, top_k), fence, band, (&points, k, low))?;
                    if under <= 0.0 && own {
                        // Over it all the way across: no hit.
                        over = true;
                        continue;
                    }
                    let had = found.iter().position(|h| h.body == *body);
                    // No deeper than what is told already, however far off its side is.
                    if had.is_some_and(|k| found[k].depth >= under) {
                        continue;
                    }
                    let side = fences.iter().filter(|f| f.name == fence.name).map(|f| to_boundary(&f.regions, q)).fold(f64::INFINITY, f64::min);
                    // A holder just under the jaws' tops is only that far in, however wide it is.
                    let hit = FixtureHit { move_index: i, fixture: fence.name.clone(), at: *p, depth: side.min(under), body: *body };
                    match had {
                        Some(k) if found[k].depth >= hit.depth => {}
                        Some(k) => found[k] = hit,
                        None => found.push(hit),
                    }
                }
            }
        }
        // (Met by the whole tool and by no part of it alone can only be rounding: still told.)
        if found.is_empty() && !over {
            found.push(FixtureHit { move_index: i, fixture, at, depth: 0.0, body: ToolBody::Flutes });
        }
        for h in found {
            if hits.len() == max {
                return Ok((hits, true));
            }
            hits.push(h);
        }
    }
    Ok((hits, false))
}
