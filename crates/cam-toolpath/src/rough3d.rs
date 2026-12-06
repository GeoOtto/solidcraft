//! 3D adaptive roughing (George, 2026-12-05: "3D adaptive roughing first"): the part is sliced at
//! levels a stepdown apart, and each level is cleared with the 2D adaptive clearing
//! ([`crate::adaptive::clear_level`]) inside the region where the whole tool, holder included,
//! may stand at that height ([`waterline::level`]), held off the part by its stock to leave.
//!
//! Every level's area is proved on the exact faces with the tool grown by a margin, so each move
//! the clearing makes in it stands at least that margin off the part; a level's area lies inside
//! the one above it, so its entry from the level above is clear too. Links rise above the whole
//! part. Last, every move is proved again ([`verify`]): an avoided face is a hard rule (George,
//! 2026-12-06). A level that can't be cleared is named as a finding and the rest is still made.

use std::sync::atomic::AtomicBool;

use solidcraft_cam_model::{Finding, FindingKind, Move};
use solidcraft_cam_surface::{Part3d, Stack, SurfaceError, verify::verify, waterline};
use solidcraft_kernel_api::BoolOp;
use solidcraft_kernel_api::regions::Regions;
use solidcraft_math::prelude::*;

use crate::adaptive::{Area, Entry, FrontStyle, clear_level};
use crate::remaining::{Remaining, section_of, to_clear};
use crate::{Cutter, Feeds, Loop2, Region2, Seg2, Stop, ToolpathError, Vec2};

/// How far a level's outline stands in from the exact one, in cells: it is traced along the cells
/// and straightened inside them ([`waterline::level`]), so it steps in and out by up to a cell's
/// diagonal. The fit may leave out that much more.
const STEPS: f64 = 1.5;

/// Most levels one operation may make.
pub const MAX_LEVELS: usize = 2000;

/// What a 3D adaptive roughing asks for, in the toolpath frame (mm, radians).
#[derive(Clone, Debug, PartialEq)]
pub struct Rough3d {
    /// The stock's top: the first level's entry comes down from here.
    pub top: f64,
    /// The lowest level.
    pub bottom: f64,
    pub stepdown: f64,
    /// Radial width of cut (at most the tool's radius).
    pub ae: f64,
    /// How far a level's area may stand inside the exact one (never outside it).
    pub tolerance: f64,
    pub ramp_angle: Option<f64>,
    pub helix_diameter: Option<f64>,
    /// Asked link heights: links rise to these or above the whole part, whichever is higher.
    pub retract_height: f64,
    pub clearance_height: f64,
    pub style: FrontStyle,
}

/// The moves and what the strategy has to say about them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Roughed {
    pub moves: Vec<Move>,
    pub findings: Vec<Finding>,
}

/// Why no toolpath was made.
#[derive(Debug, thiserror::Error)]
pub enum Rough3dError {
    #[error(transparent)]
    Surface(#[from] SurfaceError),
    #[error(transparent)]
    Toolpath(#[from] ToolpathError),
}

/// The level heights from the top down: a stepdown apart, the last at `bottom`.
pub fn levels(top: f64, bottom: f64, stepdown: f64) -> Result<Vec<f64>, Rough3dError> {
    for (name, v) in [("top", top), ("bottom", bottom), ("stepdown", stepdown)] {
        if !v.is_finite() {
            return Err(ToolpathError::Parameter { name, value: v }.into());
        }
    }
    if !(stepdown > 0.0) {
        return Err(ToolpathError::Parameter { name: "stepdown", value: stepdown }.into());
    }
    if !(bottom < top) {
        return Err(ToolpathError::Parameter { name: "bottom (below the top)", value: bottom }.into());
    }
    let n = ((top - bottom) / stepdown).ceil();
    if !(n <= MAX_LEVELS as f64) {
        return Err(ToolpathError::TooManyPasses.into());
    }
    let n = (n as usize).max(1);
    // Within a micron of the bottom, the last level is the bottom itself.
    Ok((1..=n).map(|k| if k == n { bottom } else { top - stepdown * k as f64 }).filter(|z| *z >= bottom).collect())
}

fn area2(lp: &[[f64; 2]]) -> f64 {
    (0..lp.len())
        .map(|k| {
            let (a, b) = (lp[k], lp[(k + 1) % lp.len()]);
            a[0] * b[1] - b[0] * a[1]
        })
        .sum()
}

fn inside(lp: &[[f64; 2]], p: [f64; 2]) -> bool {
    let mut odd = false;
    for k in 0..lp.len() {
        let (a, b) = (lp[k], lp[(k + 1) % lp.len()]);
        if (a[1] > p[1]) != (b[1] > p[1]) && p[0] < a[0] + (b[0] - a[0]) * (p[1] - a[1]) / (b[1] - a[1]) {
            odd = !odd;
        }
    }
    odd
}

/// Distance from `p` to the segment `a`-`b`, and where along it (0..1) the nearest point is.
fn to_segment(p: [f64; 2], a: [f64; 2], b: [f64; 2]) -> (f64, f64) {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let len2 = dx * dx + dy * dy;
    let raw = if len2 > 0.0 { ((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / len2 } else { 0.0 };
    let t = raw.clamp(0.0, 1.0);
    ((p[0] - a[0] - t * dx).hypot(p[1] - a[1] - t * dy), raw)
}

fn dist(a: [f64; 2], b: [f64; 2]) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

/// Smallest and largest radius an outline arc is given; outside them a line is used, or the
/// corners are kept.
const MIN_FIT_RADIUS: f64 = 0.1;
const MAX_FIT_RADIUS: f64 = 1.0e4;
/// Corners in a row an outline arc may miss before the fit stops reaching further.
const FIT_MISSES: usize = 12;
/// Smallest sweep an outline arc is given (radians); the kernel refuses slivers of arcs.
const MIN_FIT_SWEEP: f64 = 1.0e-3;

/// Whether the line from corner `i` to corner `j` (indices along the loop, `j` may wrap past the
/// end) takes in no more than `e` past the corners between (the area lies on the loop's left), and
/// leaves out no more than `inner`, with the corners in order along it.
fn line_fits(lp: &[[f64; 2]], i: usize, j: usize, e: f64, inner: f64) -> bool {
    let n = lp.len();
    let (a, b) = (lp[i % n], lp[j % n]);
    let len = dist(a, b);
    if !(len > 0.0) {
        return false;
    }
    let (ux, uy) = ((b[0] - a[0]) / len, (b[1] - a[1]) / len);
    let mut last = 0.0;
    for k in i + 1..j {
        let p = lp[k % n];
        let (dx, dy) = (p[0] - a[0], p[1] - a[1]);
        let t = (dx * ux + dy * uy) / len;
        let left = ux * dy - uy * dx;
        if left > e || left < -inner || t < last - 1e-9 || t > 1.0 + 1e-9 {
            return false;
        }
        last = t;
    }
    true
}

/// The circle through `a`, `m` and `b`: centre, radius.
fn circle3(a: [f64; 2], m: [f64; 2], b: [f64; 2]) -> Option<([f64; 2], f64)> {
    let d = 2.0 * (a[0] * (m[1] - b[1]) + m[0] * (b[1] - a[1]) + b[0] * (a[1] - m[1]));
    if d.abs() < 1e-12 {
        return None;
    }
    let (aa, mm, bb) = (a[0] * a[0] + a[1] * a[1], m[0] * m[0] + m[1] * m[1], b[0] * b[0] + b[1] * b[1]);
    let c = [(aa * (m[1] - b[1]) + mm * (b[1] - a[1]) + bb * (a[1] - m[1])) / d, (aa * (b[0] - m[0]) + mm * (a[0] - b[0]) + bb * (m[0] - a[0])) / d];
    let r = dist(c, a);
    (r.is_finite() && c[0].is_finite() && c[1].is_finite()).then_some((c, r))
}

/// The arc from corner `i` to corner `j` through the corner between them, when it takes in no
/// more than `2e` past the corners and sides between (`e` past the corners and sides, `e` more
/// where it bulges between two corners) and leaves out no more than `inner`, with the corners in
/// order along it: `Seg2::Arc` starting exactly at corner `i`.
fn arc_fits(lp: &[[f64; 2]], i: usize, j: usize, e: f64, inner: f64) -> Option<Seg2> {
    if j < i + 2 {
        return None;
    }
    // The circle through the two ends and a corner near the middle. The corners are stair steps,
    // so the middles standing farthest out from the area (right of the line from end to end) are
    // tried first: that circle runs along the steps' outer corners, with the rest on the area's
    // side, where the fit may leave more out.
    let n = lp.len();
    let (a, b) = (lp[i % n], lp[j % n]);
    let half = (j - i) / 2;
    let spread = (half / 2).min(20);
    let right = |k: usize| {
        let p = lp[k % n];
        (b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0])
    };
    let mut mids: Vec<usize> = (i + half - spread..=i + half + spread).filter(|&m| m > i && m < j).collect();
    mids.sort_by(|&x, &y| right(x).total_cmp(&right(y)));
    mids.into_iter().take(3).find_map(|mid| arc_through(lp, i, mid, j, e, inner))
}

fn arc_through(lp: &[[f64; 2]], i: usize, mid: usize, j: usize, e: f64, inner: f64) -> Option<Seg2> {
    let n = lp.len();
    let (a, m, b) = (lp[i % n], lp[mid % n], lp[j % n]);
    let (c, r) = circle3(a, m, b)?;
    if !(MIN_FIT_RADIUS..=MAX_FIT_RADIUS).contains(&r) {
        return None;
    }
    let ccw = (m[0] - a[0]) * (b[1] - m[1]) - (m[1] - a[1]) * (b[0] - m[0]) > 0.0;
    let ang = |p: [f64; 2]| (p[1] - c[1]).atan2(p[0] - c[0]);
    let start = ang(a);
    // Angle from the start, along the arc's direction, in [0, 2pi).
    let along = |p: [f64; 2]| {
        let d = if ccw { ang(p) - start } else { start - ang(p) };
        d.rem_euclid(std::f64::consts::TAU)
    };
    let sweep = along(b);
    if !(MIN_FIT_SWEEP..=1.5 * std::f64::consts::PI).contains(&sweep) {
        return None;
    }
    // How far a point lies on the side the arc leaves out (the area is on the loop's left: inside
    // a counter-clockwise arc, outside a clockwise one); below zero, the arc takes it in.
    let side = if ccw { 1.0 } else { -1.0 };
    let out = |d: f64| side * (d - r);
    let mut last = 0.0;
    for k in i..j {
        let (p, q) = (lp[k % n], lp[(k + 1) % n]);
        let t = if k + 1 == j { sweep } else { along(q) };
        let uq = out(dist(q, c));
        if t < last - 1e-12 || t > sweep + 1e-12 || uq < -e || uq > inner {
            return None;
        }
        // Along a side the distance from the centre is largest at an end and smallest nearest
        // the centre.
        let (dc, _) = to_segment(c, p, q);
        if (ccw && out(dc) < -e) || (!ccw && out(dc) > inner) {
            return None;
        }
        // The arc between the two corners' places on it bulges from the side by at most its sagitta.
        if r * (1.0 - (0.5 * (t - last)).cos()) > e {
            return None;
        }
        last = t;
    }
    Some(Seg2::Arc { center: Vec2::new(c[0], c[1]), radius: r, start, sweep: if ccw { sweep } else { -sweep } })
}

/// A closed loop of corners as lines and arcs that take in at most `slack` past the loop (the
/// area is on its left) and leave out at most half of it plus `steps`, the size of the loop's
/// stair steps. A level's loops come from cells, so they have many short sides with tiny turns:
/// the 2D clearing takes several times longer for each side, and the kernel refuses some such
/// loops.
pub fn fit_outline(lp: &[[f64; 2]], slack: f64, steps: f64) -> Loop2 {
    let v = |p: [f64; 2]| Vec2::new(p[0], p[1]);
    let n = lp.len();
    let e = 0.5 * slack;
    let inner = e + steps;
    // Start at the sharpest corner, so the loop's seam falls where a piece ends anyway.
    let turn = |k: usize| {
        let (a, b, c) = (lp[(k + n - 1) % n], lp[k], lp[(k + 1) % n]);
        let (u, w) = ([b[0] - a[0], b[1] - a[1]], [c[0] - b[0], c[1] - b[1]]);
        (u[0] * w[1] - u[1] * w[0]).atan2(u[0] * w[0] + u[1] * w[1]).abs()
    };
    let first = (0..n).max_by(|&x, &y| turn(x).total_cmp(&turn(y))).unwrap_or(0);
    let mut segs = Vec::new();
    let mut i = first;
    let end = first + n;
    while i < end {
        // The farthest corner a line reaches, then the farthest an arc reaches past it.
        let mut j = i + 1;
        while j < end && line_fits(lp, i, j + 1, e, inner) {
            j += 1;
        }
        // Stair steps make the reach uneven: a corner past one the arc misses may still be
        // reached, so a few misses in a row are allowed before giving up.
        let mut arc = None;
        let mut misses = 0;
        for k in j + 1..=end {
            match arc_fits(lp, i, k, e, inner) {
                Some(a) => {
                    arc = Some((k, a));
                    misses = 0;
                }
                None => {
                    misses += 1;
                    if misses > FIT_MISSES {
                        break;
                    }
                }
            }
        }
        match arc {
            Some((k, a)) if k > j => {
                segs.push(a);
                i = k;
            }
            _ => {
                segs.push(Seg2::Line { a: v(lp[i % n]), b: v(lp[j % n]) });
                i = j;
            }
        }
    }
    // Every piece ends on a corner of the loop; arcs end there to rounding, so their neighbours
    // start where they end.
    let ends: Vec<Vec2> = segs.iter().map(|s| s.end()).collect();
    for k in 0..segs.len() {
        let prev = ends[(k + segs.len() - 1) % segs.len()];
        if let Seg2::Line { a, .. } = &mut segs[k] {
            *a = prev;
        }
    }
    Loop2 { segs }
}

/// Loops (outer counter-clockwise, holes clockwise, as [`waterline::level`] gives them) as regions:
/// each hole in the smallest outer loop holding it.
pub fn regions_of(loops: &[Vec<[f64; 2]>], slack: f64, steps: f64) -> Vec<Region2> {
    let outers: Vec<usize> = (0..loops.len()).filter(|&i| loops[i].len() >= 3 && area2(&loops[i]) > 0.0).collect();
    let mut holes: Vec<Vec<Loop2>> = vec![Vec::new(); outers.len()];
    for lp in loops {
        if lp.len() < 3 || area2(lp) >= 0.0 {
            continue;
        }
        let holder =
            outers.iter().enumerate().filter(|(_, o)| inside(&loops[**o], lp[0])).min_by(|a, b| area2(&loops[*a.1]).total_cmp(&area2(&loops[*b.1])));
        if let Some((k, _)) = holder {
            holes[k].push(fit_outline(lp, slack, steps));
        }
    }
    outers.iter().zip(holes).map(|(&o, h)| Region2 { outer: fit_outline(&loops[o], slack, steps), holes: h }).collect()
}

/// The XY box of the regions (arcs by their whole circle).
fn extent(regions: &[Region2]) -> Option<([f64; 2], [f64; 2])> {
    let mut lo = [f64::INFINITY; 2];
    let mut hi = [f64::NEG_INFINITY; 2];
    let mut add = |x: f64, y: f64, r: f64| {
        lo = [lo[0].min(x - r), lo[1].min(y - r)];
        hi = [hi[0].max(x + r), hi[1].max(y + r)];
    };
    for reg in regions {
        for lp in reg.loops() {
            for s in &lp.segs {
                match s {
                    Seg2::Line { a, b } => {
                        add(a.x, a.y, 0.0);
                        add(b.x, b.y, 0.0);
                    }
                    Seg2::Arc { center, radius, .. } => add(center.x, center.y, *radius),
                    _ => return None,
                }
            }
        }
    }
    (lo[0] <= hi[0] && lo[1] <= hi[1] && lo.iter().chain(&hi).all(|v| v.is_finite())).then_some((lo, hi))
}

/// 3D adaptive roughing of `part` with `stack` (the tool and its stock to leave, groups included)
/// inside `boundary` (regions the tool's centre may be in, in the toolpath frame's XY).
///
/// `remaining`: the material the operations before left (rest roughing), or `None` to clear
/// everything inside the stock. With it, each level clears only where the cutter could touch
/// that material ([`crate::remaining::to_clear`]) and measures engagement against it; levels
/// above its top are skipped. It never turns a feed into a rapid or keeps the tool down.
#[allow(clippy::too_many_arguments)]
pub fn rough<K: Regions>(
    kernel: &K,
    part: &Part3d,
    stack: &Stack,
    cutter: Cutter,
    boundary: &[Region2],
    s: &Rough3d,
    feeds: &Feeds,
    remaining: Option<&dyn Remaining>,
    flag: Option<&AtomicBool>,
) -> Result<Roughed, Rough3dError> {
    if !(s.tolerance.is_finite() && s.tolerance > 0.0) {
        return Err(ToolpathError::Parameter { name: "tolerance", value: s.tolerance }.into());
    }
    for (name, v) in [("retract height", s.retract_height), ("clearance height", s.clearance_height)] {
        if !v.is_finite() {
            return Err(ToolpathError::Parameter { name, value: v }.into());
        }
    }
    let zs = levels(s.top, s.bottom, s.stepdown)?;
    let Some((lo, hi)) = extent(boundary) else {
        return Err(ToolpathError::NoGeometry.into());
    };
    let surface_stop = match flag {
        Some(f) => solidcraft_cam_surface::Stop::on(f),
        None => solidcraft_cam_surface::Stop::NEVER,
    };
    let stop = match flag {
        Some(f) => Stop::on(f),
        None => Stop::NEVER,
    };
    // Every move in a level's area stands at least `margin` off the part, so the last check, which
    // resolves to a quarter of the tolerance, can prove it.
    let margin = 0.5 * s.tolerance;
    // The level's outline is fitted with lines and arcs that may take in up to `slack` past it,
    // so it is worked out for the tool widened by that as well: any point within `slack` of a
    // proved one is still `margin` off the part. The kernel's fronts refuse some outlines; a
    // coarser fit, on an outline worked out for a tool widened by more, is then tried.
    let slacks = [s.tolerance, 2.0 * s.tolerance];
    // Cells no finer than the kernel takes, and fine enough that the area stands within about the
    // tolerance of the exact one.
    let cell = s.tolerance.max(waterline::MIN_SEGMENT);
    // Links above the whole part, with room for the tool grown by its stock below the tip.
    let above = part.bounds().map_or(f64::NEG_INFINITY, |b| b.max[2] + stack.below_tip() + s.tolerance);
    let retract = s.retract_height.max(above).max(s.top + s.tolerance);
    let clearance = s.clearance_height.max(retract);

    let mut out = Roughed::default();
    let mut from = s.top;
    for z in zs {
        stop.check()?;
        // Rest roughing: only where the cutter could touch the material left at this level.
        let (rest, material) = match remaining {
            None => (None, None),
            Some(r) => {
                if r.top().is_none_or(|t| z > t + s.tolerance) {
                    continue;
                }
                let section = section_of(r, z, s.tolerance)?;
                let rest = to_clear(kernel, boundary, &section, cutter.radius)?;
                if rest.is_empty() {
                    continue;
                }
                (Some(rest), Some(section))
            }
        };
        let bounds = rest.as_deref().unwrap_or(boundary);
        let (at_lo, at_hi) = extent(bounds).unwrap_or((lo, hi));
        let entry = Entry {
            from,
            ramp_angle: s.ramp_angle,
            helix_diameter: s.helix_diameter,
            retract_height: retract,
            clearance_height: clearance,
            radial_stock: 0.0,
        };
        let mut left_at = None;
        let mut cleared = false;
        for (k, &slack) in slacks.iter().enumerate() {
            let grown = stack.widened(margin + slack);
            let level = waterline::level(part, &grown, z - margin - slack, at_lo, at_hi, cell, s.tolerance, surface_stop)?;
            if k == 0
                && let Some(&p) = level.unsettled.first()
            {
                out.findings.push(Finding { at: [p[0], p[1], z], kind: FindingKind::Unreached });
            }
            let Some(first) = level.loops.iter().find(|lp| !lp.is_empty()).map(|lp| lp[0]) else {
                // No room for the tool at this height: nothing to cut here.
                cleared = true;
                break;
            };
            left_at = Some(first);
            let here = regions_of(&level.loops, slack, STEPS * cell);
            let Ok(area) = kernel.region_boolean(&here, bounds, BoolOp::Intersect, crate::offset::BOOLEAN_TOLERANCE) else { continue };
            if area.is_empty() {
                cleared = true;
                break;
            }
            match clear_level(kernel, Area::ToolCentre(&area), material.as_deref(), cutter, z, s.ae, feeds, &entry, s.style, stop) {
                Ok((moves, findings)) => {
                    out.moves.extend(moves);
                    out.findings.extend(findings);
                    from = z;
                    cleared = true;
                    break;
                }
                Err(ToolpathError::Cancelled) => return Err(ToolpathError::Cancelled.into()),
                Err(e @ ToolpathError::Parameter { .. }) => return Err(e.into()),
                // A kernel refusal or a piece too small: try a coarser outline.
                Err(_) => {}
            }
        }
        // A level no outline could clear is left and named; the levels below still come down
        // from the last one cleared.
        if !cleared && let Some(p) = left_at {
            out.findings.push(Finding { at: [p[0], p[1], z], kind: FindingKind::Unreached });
        }
    }
    verify(part, stack, None, &out.moves, None, s.tolerance, surface_stop)?;
    Ok(out)
}
