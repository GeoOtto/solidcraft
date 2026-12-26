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

use cad_geom::det::DetMath;
use std::collections::BTreeMap;

use cad_values::{Region2, Seg2, Vec2};
use solidcraft_cam_model::{Finding, FindingKind, Move, MoveKind, MoveRole, Tool, Vec3};
use solidcraft_cam_surface::hop;
use solidcraft_kernel_api::regions::{RegionPlace, Regions};

use crate::fixtures::{Fixtures, KeepOut};
use crate::geom2::seg_meets_seg;
use crate::{Stop, ToolpathError};
use solidcraft_math::prelude::*;

/// How far apart the heights the keep-out is read at are (mm).
pub const LEVEL_STEP: f64 = 0.5;

/// How far a tilted arc's chords may stand off the arc (mm): the chords are checked against
/// the keep-out grown by this much, so the arc between them is held too (Verify Vera on #549).
const TILTED_SAG: f64 = 0.01;

/// The most chords a tilted arc is checked by; past this it is dropped whole (always safe).
const MAX_CHORDS: usize = 4096;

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
    read: BTreeMap<i64, Vec<Fence>>,
    /// The same keep-outs grown by [`TILTED_SAG`], for tilted arcs' chords.
    grown: BTreeMap<i64, Vec<Fence>>,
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
            for (name, regions) in self.keep.at(kernel, level)? {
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

    /// As [`Levels::at`], each keep-out grown by [`TILTED_SAG`].
    fn grown_at<K: Regions>(&mut self, kernel: &K, z: f64) -> Result<Option<&[Fence]>, ToolpathError> {
        if self.at(kernel, z)?.is_none() {
            return Ok(None);
        }
        let k = ((self.top - z) / LEVEL_STEP).ceil().max(1.0) as i64;
        if !self.grown.contains_key(&k) {
            let mut grown = Vec::new();
            for f in self.read.get(&k).into_iter().flatten() {
                let regions = crate::offset::offset_regions(kernel, &f.regions, TILTED_SAG)?;
                grown.push(Fence {
                    name: f.name.clone(),
                    regions,
                    lo: [f.lo[0] - TILTED_SAG, f.lo[1] - TILTED_SAG],
                    hi: [f.hi[0] + TILTED_SAG, f.hi[1] + TILTED_SAG],
                });
            }
            self.grown.insert(k, grown);
        }
        Ok(self.grown.get(&k).map(|f| f.as_slice()).filter(|f| !f.is_empty()))
    }
}

/// Where the segment `seg` (seen from above, its parameter `t` from 0 to 1 by `param`) crosses
/// a keep-out boundary, and for each stretch between crossings the fixture whose keep-out holds
/// it (`None`: clear), as `(t0, t1, holder)`.
fn split<K: Regions>(
    kernel: &K,
    fences: &[Fence],
    seg: &Seg2,
    param: &dyn Fn(Vec2) -> f64,
    at: &dyn Fn(f64) -> Vec2,
) -> Result<Vec<(f64, f64, Option<String>)>, ToolpathError> {
    let b = seg.bounds();
    if fences.iter().all(|f| b.max.x < f.lo[0] || b.min.x > f.hi[0] || b.max.y < f.lo[1] || b.min.y > f.hi[1]) {
        return Ok(vec![(0.0, 1.0, None)]);
    }
    let mut ts = vec![0.0, 1.0];
    for f in fences {
        for r in &f.regions {
            for lp in r.loops() {
                for e in &lp.segs {
                    ts.extend(seg_meets_seg(seg, e).into_iter().map(|p| param(p).clamp(0.0, 1.0)));
                }
            }
        }
    }
    ts.sort_by(f64::total_cmp);
    ts.dedup_by(|x, y| (*x - *y).abs() < 1e-9);
    // Neighbouring stretches with the same holder are one (a segment that only touches a
    // keep-out, or crosses a corner of one fence inside another, is not cut there).
    let mut out: Vec<(f64, f64, Option<String>)> = Vec::new();
    for w in ts.windows(2) {
        let h = holder(kernel, fences, at(0.5 * (w[0] + w[1])))?;
        match out.last_mut() {
            Some(last) if last.2 == h => last.1 = w[1],
            _ => out.push((w[0], w[1], h)),
        }
    }
    Ok(out)
}

/// An arc move seen from above: a level arc (its axis along Z, a helix included) is a circular
/// arc in XY; `None` for a tilted one.
struct LevelArc {
    seg: Seg2,
    /// The angle swept in XY, signed (counter-clockwise positive).
    sweep: f64,
}

fn level_arc(from: Vec3, to: Vec3, center: Vec3, normal: Vec3, ccw: bool) -> Option<LevelArc> {
    let n_len = (normal[0].det_powi(2) + normal[1].det_powi(2) + normal[2].det_powi(2)).sqrt();
    if !(n_len > 0.0) || normal[0].det_hypot(normal[1]) > 1e-9 * n_len {
        return None;
    }
    let c = Vec2::new(center[0], center[1]);
    let (a, b) = (Vec2::new(from[0], from[1]) - c, Vec2::new(to[0], to[1]) - c);
    let radius = a.len();
    if !(radius > 1e-9) {
        return None;
    }
    // Counter-clockwise about the normal: seen from above, about +Z when the normal is up.
    let up = (normal[2] > 0.0) == ccw;
    let mut sweep = a.cross(b).det_atan2(a.dot(b));
    if up && sweep <= 1e-12 {
        sweep += std::f64::consts::TAU;
    } else if !up && sweep >= -1e-12 {
        sweep -= std::f64::consts::TAU;
    }
    Some(LevelArc { seg: Seg2::Arc { center: c, radius, start: a.y.det_atan2(a.x), sweep }, sweep })
}

/// The fixture whose keep-out holds `p` (on its boundary counts as clear: that is exactly the
/// avoid distance off the fixture).
fn holder<K: Regions>(kernel: &K, fences: &[Fence], p: Vec2) -> Result<Option<String>, ToolpathError> {
    for f in fences {
        if p.x < f.lo[0] || p.x > f.hi[0] || p.y < f.lo[1] || p.y > f.hi[1] {
            continue;
        }
        for r in &f.regions {
            if kernel.region_place(r, p).map_err(ToolpathError::kernel)? == RegionPlace::Inside {
                return Ok(Some(f.name.clone()));
            }
        }
    }
    Ok(None)
}

fn lerp(a: Vec3, b: Vec3, t: f64) -> Vec3 {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t]
}

fn dist(a: Vec3, b: Vec3) -> f64 {
    ((a[0] - b[0]).det_powi(2) + (a[1] - b[1]).det_powi(2) + (a[2] - b[2]).det_powi(2)).sqrt()
}

/// Points along the arc move from `from` to `m.to` about `center` in the plane normal to
/// `normal`, the ends included.
pub(crate) fn arc_points(from: Vec3, m: &Move, center: Vec3, normal: Vec3, ccw: bool) -> Vec<Vec3> {
    let n_len = (normal[0].det_powi(2) + normal[1].det_powi(2) + normal[2].det_powi(2)).sqrt();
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
    let mut sweep = dot(cross(u0, u1), n).det_atan2(dot(u0, u1));
    if ccw && sweep <= 1e-12 {
        sweep += std::f64::consts::TAU;
    } else if !ccw && sweep >= -1e-12 {
        sweep -= std::f64::consts::TAU;
    }
    // Enough chords that each stands within TILTED_SAG of the arc (one more than the cap means
    // "too many": the caller drops the arc).
    let r = (u0[0].det_powi(2) + u0[1].det_powi(2) + u0[2].det_powi(2)).sqrt();
    let chords = if r > TILTED_SAG {
        let step = 2.0 * (1.0 - TILTED_SAG / r).det_acos();
        ((sweep.abs() / step).ceil() as usize).clamp(1, MAX_CHORDS + 1)
    } else {
        1
    };
    let mut out = vec![from];
    for i in 1..chords {
        let t = i as f64 / chords as f64;
        let (s, c) = (sweep * t).det_sin_cos();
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

/// `moves` with each low hop ([`hop`]) that comes near a fixture taken up to `link_z`: one where the
/// tool's center, at the lowest the hop starts or ends, is in a fixture's keep-out or crosses it.
/// To be asked before [`keep_moves_clear`], which would cut such a hop short at the fixture and lift
/// from there. `plunge_from`: how far over a pass's start the rapid down stops.
///
/// # Errors
/// As [`keep_moves_clear`], and [`ToolpathError::Cancelled`] once `stop` is set.
pub fn raise_low_hops<K: Regions>(
    kernel: &K,
    fixtures: &dyn Fixtures,
    tool: &Tool,
    moves: Vec<Move>,
    link_z: f64,
    plunge_from: f64,
    stop: Stop<'_>,
) -> Result<Vec<Move>, ToolpathError> {
    let unread = !fixtures.unchecked().is_empty();
    let top = fixtures.top().filter(|t| t.is_finite());
    let link_z = KeepOut::clearance_over(fixtures, link_z);
    let mut levels = Levels {
        keep: KeepOut::for_holes(fixtures, tool, link_z),
        top: top.map_or(f64::NEG_INFINITY, |t| t + crate::fixtures::avoid_of(fixtures).axial),
        read: BTreeMap::new(),
        grown: BTreeMap::new(),
    };
    hop::settle(moves, link_z, plunge_from, |h| {
        stop.check()?;
        if unread {
            return Ok(None);
        }
        let Some(fences) = levels.at(kernel, h.from[2].min(h.to[2]))? else { return Ok(Some(h.low)) };
        let (a, b) = (Vec2::new(h.from[0], h.from[1]), Vec2::new(h.to[0], h.to[1]));
        let span = (b.x - a.x).det_hypot(b.y - a.y);
        let near = if span > 1e-9 {
            let param = |p: Vec2| (p.x - a.x).det_hypot(p.y - a.y) / span;
            let at = |t: f64| Vec2::new(a.x + (b.x - a.x) * t, a.y + (b.y - a.y) * t);
            split(kernel, fences, &Seg2::Line { a, b }, &param, &at)?.iter().any(|(_, _, name)| name.is_some())
        } else {
            holder(kernel, fences, a)?.is_some()
        };
        Ok((!near).then_some(h.low))
    })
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
/// A section the fixtures refuse, or a kernel refusal.
#[allow(clippy::too_many_arguments)]
pub fn keep_moves_clear<K: Regions>(
    kernel: &K,
    fixtures: &dyn Fixtures,
    tool: &Tool,
    moves: Vec<Move>,
    link_z: f64,
    plunge_from: f64,
    plunge_feed: f64,
) -> Result<(Vec<Move>, Vec<Finding>), ToolpathError> {
    let Some(top) = fixtures.top().filter(|t| t.is_finite()) else {
        return Ok((moves, Vec::new()));
    };
    let link_z = KeepOut::clearance_over(fixtures, link_z);
    let keep = KeepOut::for_holes(fixtures, tool, link_z);
    let mut levels = Levels { keep, top: top + crate::fixtures::avoid_of(fixtures).axial, read: BTreeMap::new(), grown: BTreeMap::new() };

    // (fixture, first point taken, cutting length taken)
    let mut taken: Vec<(String, Vec3, f64)> = Vec::new();

    let mut pieces: Vec<Option<Piece>> = Vec::new(); // None marks a dropped stretch
    let mut prev: Option<Vec3> = None;
    for m in moves {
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
                let a = Vec2::new(from[0], from[1]);
                let b = Vec2::new(m.to[0], m.to[1]);
                let span = (b.x - a.x).det_hypot(b.y - a.y);
                let parts = if span > 1e-9 {
                    let param = |p: Vec2| (p.x - a.x).det_hypot(p.y - a.y) / span;
                    let at = |t: f64| Vec2::new(a.x + (b.x - a.x) * t, a.y + (b.y - a.y) * t);
                    split(kernel, fences, &Seg2::Line { a, b }, &param, &at)?
                } else {
                    vec![(0.0, 1.0, holder(kernel, fences, a)?)]
                };
                for (t0, t1, inside) in parts {
                    let (p, q) = (lerp(from, m.to, t0), lerp(from, m.to, t1));
                    match inside {
                        Some(name) => {
                            add_taken(&mut taken, name, p, if cutting { dist(p, q) } else { 0.0 });
                            pieces.push(None);
                        }
                        None => pieces.push(Some(Piece { from: p, mv: Move { to: q, ..m.clone() } })),
                    }
                }
            }
            MoveKind::Arc { center, normal, ccw } => {
                let low = from[2].min(m.to[2]);
                if let Some(arc) = level_arc(from, m.to, center, normal, ccw) {
                    // Level (or a helix about Z): split exactly where it crosses a keep-out, as a
                    // line is.
                    let fences = match levels.at(kernel, low)? {
                        Some(f) => f,
                        None => {
                            pieces.push(Some(Piece { from, mv: m }));
                            continue;
                        }
                    };
                    let Seg2::Arc { center: c, radius, start, .. } = arc.seg else { continue };
                    let sweep = arc.sweep;
                    let param = |p: Vec2| {
                        // The angle from the start, the way the arc turns, in [0, |sweep|].
                        let d = (p - c).angle() - start;
                        let d = if sweep >= 0.0 { d.rem_euclid(std::f64::consts::TAU) } else { (-d).rem_euclid(std::f64::consts::TAU) };
                        d / sweep.abs()
                    };
                    let at = |t: f64| {
                        let (sn, cs) = (start + sweep * t).det_sin_cos();
                        Vec2::new(c.x + radius * cs, c.y + radius * sn)
                    };
                    let point = |t: f64| -> Vec3 {
                        if t >= 1.0 {
                            return m.to;
                        }
                        let q = at(t);
                        [q.x, q.y, from[2] + (m.to[2] - from[2]) * t]
                    };
                    for (t0, t1, inside) in split(kernel, fences, &arc.seg, &param, &at)? {
                        let (p, q) = (if t0 <= 0.0 { from } else { point(t0) }, point(t1));
                        match inside {
                            Some(name) => {
                                let len = (radius * sweep.abs() * (t1 - t0)).det_hypot(q[2] - p[2]);
                                add_taken(&mut taken, name, p, if cutting { len } else { 0.0 });
                                pieces.push(None);
                            }
                            None => pieces.push(Some(Piece { from: p, mv: Move { to: q, ..m.clone() } })),
                        }
                    }
                    continue;
                }
                // Tilted: its chords against the keep-out grown by their sag; any touch drops
                // the whole arc (it stands within the sag of a chord).
                let points = arc_points(from, &m, center, normal, ccw);
                // The chords stand up to the sag off the arc, below it too.
                let low = points.iter().map(|p| p[2]).fold(low, f64::min) - TILTED_SAG;
                let mut hit = None;
                if points.len() > MAX_CHORDS {
                    hit = levels.at(kernel, low)?.and_then(|f| f.first()).map(|f| (f.name.clone(), from));
                } else if let Some(fences) = levels.grown_at(kernel, low)? {
                    'chords: for w in points.windows(2) {
                        let (a, b) = (Vec2::new(w[0][0], w[0][1]), Vec2::new(w[1][0], w[1][1]));
                        let span = (b.x - a.x).det_hypot(b.y - a.y);
                        let parts = if span > 1e-9 {
                            let param = |p: Vec2| (p.x - a.x).det_hypot(p.y - a.y) / span;
                            let at = |t: f64| Vec2::new(a.x + (b.x - a.x) * t, a.y + (b.y - a.y) * t);
                            split(kernel, fences, &Seg2::Line { a, b }, &param, &at)?
                        } else {
                            vec![(0.0, 1.0, holder(kernel, fences, a)?)]
                        };
                        if let Some(name) = parts.into_iter().find_map(|(_, _, h)| h) {
                            hit = Some((name, w[0]));
                            break 'chords;
                        }
                    }
                }
                match hit {
                    Some((name, p)) => {
                        let len = points.windows(2).map(|w| dist(w[0], w[1])).sum::<f64>();
                        add_taken(&mut taken, name, p, if cutting { len } else { 0.0 });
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
    let findings = taken.into_iter().map(|(fixture, p, length)| Finding { at: p, kind: FindingKind::FixtureBlocked { fixture, length } }).collect();
    Ok((out, findings))
}
