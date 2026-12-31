//! Rebuilding an imported operation as a live one (plan `cam-plan/Plan - Rebuilt SurfCAM
//! operations (2026-12-09).md`, step B1): the exporter's neutral `rebuild` block
//! ([`solidcraft_cam_import::Rebuild`]) becomes one of our 2.5D strategies, its picks found on
//! the design's exact edges, faces and holes.
//!
//! A pick is named only when the exported geometry lies on the design's own exact geometry within
//! [`MATCH_TOL`], never by nearness on a mesh. What does not match, and every setting that takes
//! Millmold's default, becomes a gap line (a red finding on the toolpath). An operation nothing
//! it was picked on matches stays a locked toolpath only, with the reason in the report.

use std::collections::HashMap;

use cad_geom::det::DetMath;
use solidcraft_cam_import::{Boundary, BoundaryTool, HeightLevel, HeightSource, PickCurve, PickHole, Rebuild, RebuildKind, StepoverAt, SurfaceMode};
use solidcraft_cam_surface::region::{MAX_REGION_LINES, area2, check_region, inside};
use solidcraft_cam_toolpath::{chamfer, offset, resolve};
use solidcraft_doc::ModelState;
use solidcraft_doc::manufacture::model::{
    BlendCurves, Boundary3d, BoundaryBy, CutDirection, DEFAULT_CHAMFER_CUSP, DrillCycle, EdgeProfile, FaceDirection, FlowLines, HeightFrom,
    HeightRefs, HoleChamfer, Leads, LoopSide, Move, MoveKind, Operation, OperationKind, Passes, ResolvedHeights, Setup, Side, Stock, Strategy,
    SurfaceGroup, SurfaceRole, Tool, ToolKind, Wcs, WorkOffset, operation,
};
use solidcraft_kernel::{BoolOp, FaceSurface, Solidcore};
use solidcraft_kernel_api::regions::{RegionPlace, Regions};
use solidcraft_kernel_api::{Loop2, Region2, Seg2, Vec2, Vec3};

use super::manufacture_heights;
use super::manufacture_toolpath::{self, format_geometry_ref};
use super::manufacture_true_shape as true_shape;

#[path = "manufacture_rebuild_trace.rs"]
mod trace;
pub(super) use trace::NewSketch;

/// How far exported geometry may be from the design's and still be the same, mm (0.0005 in).
pub(super) const MATCH_TOL: f64 = 0.0127;
/// A top or a bottom this near a flat face of the part is that face's own height, mm (.0001 in):
/// an exported number is off by its rounding, and a cut a hair under a floor meets that floor.
const ON_FACE: f64 = 0.00254;
/// Points taken along each curve, both ends included.
const CURVE_SAMPLES: usize = 9;
/// Clearance and retract above the top when the job gave none, mm (as a new operation's form).
const CLEARANCE_ABOVE: f64 = 10.0;
const RETRACT_ABOVE: f64 = 5.0;
/// A chamfer's tip offset when the job gave none, mm (as a new chamfer's form).
const TIP_OFFSET: f64 = 0.5;
/// How far a drill's diameter may be from its hole's before it is named, mm (0.001 in).
const DRILL_FIT: f64 = 0.0254;
/// How far the original's tool centre may be from a tool radius (plus wall stock) off the picked
/// edges and still be running along them, mm (0.002 in).
const SIDE_TOL: f64 = 0.0508;
/// A loop's length is split into this many parts; the points read for its side must fall in at
/// least half of them.
const SIDE_BINS: usize = 64;
/// At least this many points must run along each loop for its side to be read.
const SIDE_MIN_POINTS: usize = 8;

type P = [f64; 3];

fn sub(a: P, b: P) -> P {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn add(a: P, b: P) -> P {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
fn mul(a: P, k: f64) -> P {
    [a[0] * k, a[1] * k, a[2] * k]
}
fn dot(a: P, b: P) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn cross(a: P, b: P) -> P {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
fn len(a: P) -> f64 {
    dot(a, a).sqrt()
}
fn of(v: Vec3) -> P {
    [v.x, v.y, v.z]
}
fn vec3(p: P) -> Vec3 {
    Vec3::new(p[0], p[1], p[2])
}

/// A unit vector square to unit `a`.
fn square_to(a: P) -> P {
    let helper = if a[0].abs() < 0.9 { [1.0, 0.0, 0.0] } else { [0.0, 1.0, 0.0] };
    let c = cross(a, helper);
    mul(c, 1.0 / len(c))
}

/// An arc's sweep (radians, anticlockwise about `normal` from `from` to `to`); a whole turn when
/// they meet.
fn sweep(from: P, to: P, center: P, normal: P) -> f64 {
    let (a, b) = (sub(from, center), sub(to, center));
    let s = dot(cross(a, b), normal).atan2(dot(a, b));
    if s.abs() < 1e-12 && len(sub(from, to)) <= MATCH_TOL {
        std::f64::consts::TAU
    } else if s <= 0.0 {
        s + std::f64::consts::TAU
    } else {
        s
    }
}

/// `CURVE_SAMPLES` points along a picked curve.
fn samples(c: &PickCurve) -> Vec<P> {
    let n = CURVE_SAMPLES - 1;
    match *c {
        PickCurve::Line { from, to } => (0..=n).map(|i| add(from, mul(sub(to, from), i as f64 / n as f64))).collect(),
        PickCurve::Arc { from, to, center, normal } => {
            let a = sub(from, center);
            let b = cross(normal, a);
            let total = sweep(from, to, center, normal);
            (0..=n)
                .map(|i| {
                    let t = total * i as f64 / n as f64;
                    add(center, add(mul(a, t.cos()), mul(b, t.sin())))
                })
                .collect()
        }
        PickCurve::Points(ref points) => points.clone(),
    }
}

/// Exact distance from `p` to a picked curve.
fn distance(p: P, c: &PickCurve) -> f64 {
    let from_line = |from: P, to: P| {
        let d = sub(to, from);
        let t = (dot(sub(p, from), d) / dot(d, d)).clamp(0.0, 1.0);
        len(sub(p, add(from, mul(d, t))))
    };
    match *c {
        PickCurve::Line { from, to } => from_line(from, to),
        PickCurve::Points(ref points) => points.windows(2).map(|w| from_line(w[0], w[1])).fold(f64::INFINITY, f64::min),
        PickCurve::Arc { from, to, center, normal } => {
            let r = len(sub(from, center));
            let v = sub(p, center);
            let h = dot(v, normal);
            let flat = sub(v, mul(normal, h));
            let ends = len(sub(p, from)).min(len(sub(p, to)));
            if len(flat) <= 1e-12 {
                return (r * r + h * h).sqrt().min(ends);
            }
            let at = sweep(from, add(center, flat), center, normal);
            if at <= sweep(from, to, center, normal) + 1e-12 { ((len(flat) - r).powi(2) + h * h).sqrt().min(ends) } else { ends }
        }
    }
}

/// How many ends of the picked curves meet no other end (within [`MATCH_TOL`]): an open chain
/// has two, a closed loop none. A curve that closes on itself (a full circle) meets itself.
pub(super) fn open_ends(picks: &[PickCurve]) -> usize {
    let ends: Vec<P> = picks.iter().flat_map(PickCurve::ends).collect();
    // An end is open when an odd number of ends (itself among them) sit on it.
    ends.iter().filter(|e| ends.iter().filter(|o| len(sub(**e, **o)) <= MATCH_TOL).count() % 2 == 1).count()
}

/// One chain of a boundary seen along `frame`'s tool axis, anticlockwise; `None` when its curves
/// don't close. An arc that isn't level becomes lines within `tolerance` of it.
fn chain_loop(frame: &manufacture_toolpath::Frame, chain: &[PickCurve], tolerance: f64) -> Option<Loop2> {
    let meet = |a: P, b: P| len(sub(a, b)) <= MATCH_TOL;
    let flat = |p: P| {
        let q = frame.point_in(p);
        Vec2::new(q[0], q[1])
    };
    let [first, last] = chain.first()?.ends();
    let start = match chain.get(1).map(PickCurve::ends) {
        Some([a, b]) if !meet(last, a) && !meet(last, b) => last,
        _ => first,
    };
    let mut at = start;
    let mut segs = Vec::new();
    for c in chain {
        let [from, to] = c.ends();
        let forward = meet(at, from);
        if !forward && !meet(at, to) {
            return None;
        }
        at = if forward { to } else { from };
        match *c {
            PickCurve::Line { .. } => {
                let (a, b) = if forward { (flat(from), flat(to)) } else { (flat(to), flat(from)) };
                segs.push(Seg2::Line { a, b });
            }
            PickCurve::Points(ref points) => {
                let mut points: Vec<Vec2> = points.iter().map(|p| flat(*p)).collect();
                if !forward {
                    points.reverse();
                }
                segs.extend(points.windows(2).map(|w| Seg2::Line { a: w[0], b: w[1] }));
            }
            PickCurve::Arc { center, normal, .. } => {
                let (arm, up) = (sub(from, center), dot(normal, frame.z));
                let (radius, turn) = (len(arm), sweep(from, to, center, normal));
                if up.abs() > 1.0 - 1e-9 {
                    let (middle, begin) = (flat(center), flat(if forward { from } else { to }));
                    let start = (begin.y - middle.y).det_atan2(begin.x - middle.x);
                    let sweep = if forward == (up > 0.0) { turn } else { -turn };
                    segs.push(Seg2::Arc { center: middle, radius, start, sweep });
                    continue;
                }
                let n = ((turn / (8.0 * tolerance / radius).sqrt()).ceil() as usize).clamp(4, 2000);
                let side = cross(normal, arm);
                let mut points: Vec<Vec2> = (0..=n)
                    .map(|i| turn * i as f64 / n as f64)
                    .map(|t| flat(add(center, add(mul(arm, t.det_cos()), mul(side, t.det_sin())))))
                    .collect();
                if !forward {
                    points.reverse();
                }
                segs.extend(points.windows(2).map(|w| Seg2::Line { a: w[0], b: w[1] }));
            }
        }
    }
    if !meet(at, start) {
        return None;
    }
    // A line along the tool axis is a point from above.
    segs.retain(|s| seg_length(s).is_none_or(|l| l > 1e-9));
    let around = Loop2 { segs };
    if area2(&as_lines(&around, tolerance)?) > 0.0 {
        return Some(around);
    }
    let back = |s: &Seg2| match *s {
        Seg2::Line { a, b } => Some(Seg2::Line { a: b, b: a }),
        Seg2::Arc { center, radius, start, sweep } => Some(Seg2::Arc { center, radius, start: start + sweep, sweep: -sweep }),
        _ => None,
    };
    Some(Loop2 { segs: around.segs.iter().rev().map(back).collect::<Option<_>>()? })
}

/// A loop's points, its arcs as lines within `tolerance` of them; the first isn't repeated.
pub(super) fn as_lines(l: &Loop2, tolerance: f64) -> Option<Vec<[f64; 2]>> {
    let mut out: Vec<[f64; 2]> = Vec::new();
    for seg in &l.segs {
        let step = match seg {
            Seg2::Arc { radius, .. } => (8.0 * tolerance * radius).sqrt(),
            _ => f64::INFINITY,
        };
        let points = along(seg, step.max(1e-3))?;
        out.extend(points.iter().take(points.len().saturating_sub(1)).map(|p| p.0));
    }
    Some(out)
}

/// The same places as `regions`, whose loops share an edge, held by loops that don't: a hole along
/// the edge of its region takes a bite out of it, and regions side by side are one.
fn apart(regions: &[Region2]) -> Result<Vec<Region2>, String> {
    const JOINED: f64 = 1e-6;
    let mut all: Vec<Region2> = Vec::new();
    for r in regions {
        let mut own = vec![Region2 { outer: r.outer.clone(), holes: Vec::new() }];
        for hole in &r.holes {
            let hole = [Region2 { outer: hole.clone(), holes: Vec::new() }];
            own = Solidcore.region_boolean(&own, &hole, BoolOp::Cut, JOINED).map_err(|e| e.to_string())?;
        }
        all = if all.is_empty() { own } else { Solidcore.region_boolean(&all, &own, BoolOp::Union, JOINED).map_err(|e| e.to_string())? };
    }
    Ok(all)
}

/// Whether `p` is within `tolerance` of the line from `a` to `b`.
fn near_line(a: [f64; 2], b: [f64; 2], p: [f64; 2], tolerance: f64) -> bool {
    let (dx, dy, px, py) = (b[0] - a[0], b[1] - a[1], p[0] - a[0], p[1] - a[1]);
    let long = dx * dx + dy * dy;
    let t = if long > 0.0 { ((px * dx + py * dy) / long).clamp(0.0, 1.0) } else { 0.0 };
    let (x, y) = (px - t * dx, py - t * dy);
    x * x + y * y <= tolerance * tolerance
}

/// The areas `loops` draw, each loop anticlockwise and with itself as lines: a loop in an odd number of
/// others is a hole in the smallest of them. Loops that share an edge are joined. And whether any loops touch.
pub(super) fn nested(loops: &[(Loop2, Vec<[f64; 2]>)]) -> Result<(Vec<Region2>, bool), String> {
    // Loops may share an edge: which holds which is asked of a place that isn't on both.
    let on = |k: usize, p: [f64; 2]| {
        let l = &loops[k].1;
        l.iter().zip(l.iter().cycle().skip(1)).any(|(a, b)| near_line(*a, *b, p, MATCH_TOL))
    };
    let places = |i: usize| {
        let l = &loops[i].1;
        l.iter().zip(l.iter().cycle().skip(1)).flat_map(|(a, b)| [*a, [0.5 * (a[0] + b[0]), 0.5 * (a[1] + b[1])]])
    };
    let touching = (0..loops.len()).any(|i| (0..loops.len()).any(|k| k != i && loops[i].1.iter().any(|p| on(k, *p))));
    // A loop in an odd number of others is a hole in the smallest of them.
    let holders = |i: usize| -> Vec<usize> {
        let within = |k: usize| match touching {
            true => places(i).find(|p| !on(k, *p)).is_some_and(|p| inside(&loops[k].1, p)),
            false => inside(&loops[k].1, loops[i].1[0]),
        };
        (0..loops.len()).filter(|&k| k != i && within(k)).collect()
    };
    let area = |i: usize| area2(&loops[i].1);
    let mut regions: Vec<(usize, Region2)> =
        (0..loops.len()).filter(|&i| holders(i).len() % 2 == 0).map(|i| (i, Region2 { outer: loops[i].0.clone(), holes: Vec::new() })).collect();
    for (i, (own, _)) in loops.iter().enumerate() {
        let held = holders(i);
        if held.len() % 2 == 1
            && let Some(outer) = held.into_iter().min_by(|a, b| area(*a).total_cmp(&area(*b)))
            && let Some((_, region)) = regions.iter_mut().find(|(k, _)| *k == outer)
        {
            region.holes.push(own.clone());
        }
    }
    let mut regions: Vec<Region2> = regions.into_iter().map(|(_, r)| r).collect();
    // Only loops that share an edge can be joined.
    let edge_shared = (0..loops.len()).any(|i| {
        (0..i).any(|k| {
            let met: Vec<[f64; 2]> = loops[i].1.iter().filter(|p| on(k, **p)).chain(loops[k].1.iter().filter(|p| on(i, **p))).copied().collect();
            met.iter().enumerate().any(|(n, a)| {
                met.iter().skip(n + 1).any(|b| {
                    let half = [0.5 * (a[0] + b[0]), 0.5 * (a[1] + b[1])];
                    (a[0] - b[0]).abs().max((a[1] - b[1]).abs()) > MATCH_TOL && on(i, half) && on(k, half)
                })
            })
        })
    });
    if edge_shared {
        regions = apart(&regions)?;
    }
    Ok((regions, touching))
}

/// `regions` as loops of lines within `tolerance` of them, outer ones anticlockwise and holes clockwise;
/// `None` for a curve that is neither a line nor an arc.
pub(super) fn drawn(regions: &[Region2], tolerance: f64) -> Option<Vec<Vec<[f64; 2]>>> {
    let mut loops = Vec::new();
    for region in regions {
        for (l, hole) in std::iter::once((&region.outer, false)).chain(region.holes.iter().map(|h| (h, true))) {
            let mut points = as_lines(l, tolerance)?;
            if (area2(&points) > 0.0) == hole {
                points.reverse();
            }
            loops.push(points);
        }
    }
    Some(loops)
}

/// Where a job's boundary lets the center of a tool of `radius` go.
fn boundary_of(frame: &manufacture_toolpath::Frame, b: &Boundary, radius: f64, tolerance: f64) -> Result<Boundary3d, String> {
    let tolerance = (0.1 * tolerance).max(1e-4);
    let too_many =
        |n: usize| if n > MAX_REGION_LINES { Err(format!("the boundary it was held to has over {MAX_REGION_LINES} lines")) } else { Ok(()) };
    let points = |c: &PickCurve| if let PickCurve::Points(p) = c { p.len().saturating_sub(1) } else { 1 };
    too_many(b.chains.iter().flatten().map(points).sum())?;
    let loops: Vec<(Loop2, Vec<[f64; 2]>)> = b
        .chains
        .iter()
        .map(|chain| {
            let found = chain_loop(frame, chain, tolerance)?;
            let lines = as_lines(&found, tolerance)?;
            Some((found, lines))
        })
        .collect::<Option<_>>()
        .ok_or("the boundary it was held to doesn't close into loops")?;
    if loops.iter().any(|(_, l)| l.len() < 3 || area2(l) <= 2.0 * MATCH_TOL * MATCH_TOL) {
        return Err("a loop of the boundary it was held to has no area".into());
    }
    too_many(loops.iter().map(|(_, l)| l.len()).sum())?;
    let (regions, touching) =
        nested(&loops).map_err(|e| format!("the boundary it was held to has loops that touch, and they can't be joined: {e}"))?;
    // Held by where the tool touches, its center may be up to a radius outside.
    let out = b.offset
        + match b.tool {
            _ if b.contact => radius,
            BoundaryTool::Inside => -radius,
            BoundaryTool::Center => 0.0,
            BoundaryTool::Outside => radius,
        };
    let unusable = |e: String| match touching {
        true => "the boundary it was held to has loops that touch at a corner, which Millmold can't use".to_string(),
        false => format!("the boundary it was held to can't be used: {e}"),
    };
    let moved = offset::offset_regions(&Solidcore, &regions, out).map_err(|e| unusable(e.to_string()))?;
    let loops = drawn(&moved, tolerance).ok_or("the boundary it was held to holds curves Millmold can't use yet")?;
    if loops.is_empty() {
        return Err("the tool does not fit inside the boundary it was held to".into());
    }
    check_region(&loops).map_err(|e| unusable(e.to_string()))?;
    Ok(Boundary3d::Region { loops })
}

/// The design edges lying on the picked curves, and how many curves are not all on them.
fn match_edges(st: &ModelState, bodies: &[String], picks: &[PickCurve]) -> (Vec<String>, usize) {
    let pick_points: Vec<Vec<P>> = picks.iter().map(samples).collect();
    let mut covered: Vec<Vec<bool>> = pick_points.iter().map(|s| vec![false; s.len()]).collect();
    let mut refs = Vec::new();
    for name in bodies {
        let Some(b) = st.body(name) else { continue };
        let names = solidcraft_doc::naming::edge_names(b);
        let mut on: Vec<usize> = Vec::new();
        for e in 0..b.body.edge_count() {
            let Some(curve) = b.body.edge_curve(e) else { continue };
            let [t0, t1] = curve.interval();
            let n = CURVE_SAMPLES - 1;
            let lies = (0..=n)
                .all(|i| curve.point(t0 + (t1 - t0) * i as f64 / n as f64).is_some_and(|q| picks.iter().any(|c| distance(of(q), c) <= MATCH_TOL)));
            if lies {
                on.push(e);
                if let Some(n) = names.get(e) {
                    refs.push(format_geometry_ref(name, n));
                }
            }
        }
        if on.is_empty() {
            continue;
        }
        let flat: Vec<P> = pick_points.iter().flatten().copied().collect();
        if let Ok(near) = b.body.closest_to_points(&[], &on, &flat) {
            let mut k = 0;
            for c in &mut covered {
                for hit in c.iter_mut() {
                    *hit |= near.get(k).and_then(|n| n.as_ref()).is_some_and(|n| n.distance <= MATCH_TOL);
                    k += 1;
                }
            }
        }
    }
    (refs, covered.iter().filter(|c| !c.iter().all(|h| *h)).count())
}

/// The edges of `bodies` that lie on each one of `picks`, where they cover it from end to end; none
/// where they don't. Each edge is read once, however many picks there are.
fn edges_of_each(st: &ModelState, bodies: &[String], picks: &[PickCurve]) -> Vec<Vec<String>> {
    let points: Vec<Vec<P>> = picks.iter().map(samples).collect();
    let boxes: Vec<(P, P)> = picks.iter().zip(&points).map(|(c, p)| box_of(c, p)).collect();
    let mut found = vec![Vec::new(); picks.len()];
    let mut covered: Vec<Vec<bool>> = points.iter().map(|p| vec![false; p.len()]).collect();
    for name in bodies {
        let Some(b) = st.body(name) else { continue };
        let names = solidcraft_doc::naming::edge_names(b);
        let mut on: Vec<Vec<usize>> = vec![Vec::new(); picks.len()];
        for e in 0..b.body.edge_count() {
            let Some(curve) = b.body.edge_curve(e) else { continue };
            let [t0, t1] = curve.interval();
            let n = CURVE_SAMPLES - 1;
            let Some(read) = (0..=n).map(|i| curve.point(t0 + (t1 - t0) * i as f64 / n as f64).map(of)).collect::<Option<Vec<P>>>() else { continue };
            for (k, c) in picks.iter().enumerate() {
                let (lo, hi) = boxes[k];
                if read.iter().all(|q| (0..3).all(|i| (lo[i]..=hi[i]).contains(&q[i])) && distance(*q, c) <= MATCH_TOL) {
                    on[k].push(e);
                }
            }
        }
        for (k, on) in on.iter().enumerate().filter(|(_, on)| !on.is_empty()) {
            found[k].extend(on.iter().filter_map(|e| names.get(*e)).map(|n| format_geometry_ref(name, n)));
            if let Ok(near) = b.body.closest_to_points(&[], on, &points[k]) {
                for (hit, n) in covered[k].iter_mut().zip(near) {
                    *hit |= n.is_some_and(|n| n.distance <= MATCH_TOL);
                }
            }
        }
    }
    for (found, covered) in found.iter_mut().zip(covered) {
        if !covered.into_iter().all(|h| h) {
            found.clear();
        }
    }
    found
}

/// The box round pick `c`, whose samples are `points`, with room for [`MATCH_TOL`].
fn box_of(c: &PickCurve, points: &[P]) -> (P, P) {
    let (mut lo, mut hi) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
    for p in points {
        lo = std::array::from_fn(|i| lo[i].min(p[i]));
        hi = std::array::from_fn(|i| hi[i].max(p[i]));
    }
    if let PickCurve::Arc { from, center, .. } = *c {
        let r = len(sub(from, center));
        (lo, hi) = (center.map(|v| v - r), center.map(|v| v + r));
    }
    (lo.map(|v| v - 2.0 * MATCH_TOL), hi.map(|v| v + 2.0 * MATCH_TOL))
}

/// One closed loop of a contour as the engine cuts it ([`manufacture_toolpath::edge_loops`]):
/// lines and arcs in the operation's XY plane.
struct LoopShape {
    region: Region2,
    length: f64,
}

/// Distance from `p` to `seg`, and how far along the segment the nearest point is.
fn seg_near(seg: &Seg2, p: [f64; 2]) -> Option<(f64, f64)> {
    match *seg {
        Seg2::Line { a, b } => {
            let (dx, dy) = (b.x - a.x, b.y - a.y);
            let l2 = dx * dx + dy * dy;
            let t = if l2 > 0.0 { (((p[0] - a.x) * dx + (p[1] - a.y) * dy) / l2).clamp(0.0, 1.0) } else { 0.0 };
            let (qx, qy) = (a.x + dx * t, a.y + dy * t);
            Some((((p[0] - qx).powi(2) + (p[1] - qy).powi(2)).sqrt(), t * l2.sqrt()))
        }
        Seg2::Arc { center, radius, start, sweep } => {
            let (vx, vy) = (p[0] - center.x, p[1] - center.y);
            let ang = vy.atan2(vx);
            // How far round from the start, in the arc's own direction.
            let turn = |a: f64| {
                let d = (a - start) * sweep.signum();
                d.rem_euclid(std::f64::consts::TAU)
            };
            let along = turn(ang);
            let r = (vx * vx + vy * vy).sqrt();
            let end = |t: f64| {
                let a = start + t * sweep;
                ((p[0] - center.x - radius * a.cos()).powi(2) + (p[1] - center.y - radius * a.sin()).powi(2)).sqrt()
            };
            if along <= sweep.abs() {
                Some(((r - radius).abs(), along * radius))
            } else {
                let (d0, d1) = (end(0.0), end(1.0));
                Some(if d0 <= d1 { (d0, 0.0) } else { (d1, sweep.abs() * radius) })
            }
        }
        _ => None,
    }
}

fn seg_length(seg: &Seg2) -> Option<f64> {
    match *seg {
        Seg2::Line { a, b } => Some(((b.x - a.x).powi(2) + (b.y - a.y).powi(2)).sqrt()),
        Seg2::Arc { radius, sweep, .. } => Some(radius * sweep.abs()),
        _ => None,
    }
}

/// Distance from `p` to the loop and how far along it (from its start) the nearest point is.
fn loop_near(l: &LoopShape, p: [f64; 2]) -> Option<(f64, f64)> {
    let mut best: Option<(f64, f64)> = None;
    let mut before = 0.0;
    for seg in &l.region.outer.segs {
        let (d, along) = seg_near(seg, p)?;
        if best.is_none_or(|(b, _)| d < b) {
            best = Some((d, before + along));
        }
        before += seg_length(seg)?;
    }
    best
}

/// Cutting points of the original, in its frame, about `step` mm apart along each feed move; it
/// stops once it has more than `most`.
fn cutting_points(moves: &[Move], step: f64, most: usize) -> Vec<P> {
    let mut out = Vec::new();
    let mut last: Option<P> = None;
    for m in moves {
        let to = m.to;
        if let Some(from) = last {
            match m.kind {
                MoveKind::Linear => {
                    let n = ((len(sub(to, from)) / step).ceil() as usize).clamp(1, 10_000);
                    out.extend((1..=n).map(|i| add(from, mul(sub(to, from), i as f64 / n as f64))));
                }
                MoveKind::Arc { center, normal, ccw } if normal[2].abs() > 1.0 - 1e-9 => {
                    let (a0, a1) = ((from[1] - center[1]).atan2(from[0] - center[0]), (to[1] - center[1]).atan2(to[0] - center[0]));
                    let turn = if (normal[2] > 0.0) == ccw { 1.0 } else { -1.0 };
                    let mut sweep = ((a1 - a0) * turn).rem_euclid(std::f64::consts::TAU);
                    if sweep < 1e-12 {
                        sweep = std::f64::consts::TAU;
                    }
                    let r = len(sub([from[0], from[1], 0.0], [center[0], center[1], 0.0]));
                    let n = ((r * sweep / step).ceil() as usize).clamp(1, 10_000);
                    out.extend((1..=n).map(|i| {
                        let part = i as f64 / n as f64;
                        let a = a0 + turn * sweep * part;
                        [center[0] + r * a.cos(), center[1] + r * a.sin(), from[2] + (to[2] - from[2]) * part]
                    }));
                }
                MoveKind::Arc { .. } => out.push(to),
                _ => {}
            }
        }
        last = Some(to);
        if out.len() > most {
            break;
        }
    }
    out
}

const CLIMBS: &str = "it cut conventional: here every pass climbs";

/// Which way the original ran along the walls of `picks`, read from its moves: with the wall on the
/// tool's right it climbs. `Both` when a tenth of its way or more is each; `None` when it ran beside
/// none of them.
fn cut_way(frame: &manufacture_toolpath::Frame, picks: &[PickCurve], tool: &Tool, moves: &[Move]) -> Option<CutDirection> {
    /// How many places of the moves are looked at, at most.
    const PLACES: usize = 4000;
    let radius = tool.diameter / 2.0;
    let walls: Vec<Vec<P>> = picks.iter().map(|c| samples(c).into_iter().map(|p| frame.point_in(p)).collect()).collect();
    let points = cutting_points(moves, radius, PLACES);
    let [mut climb, mut conventional] = [0.0; 2];
    for w in points.windows(2) {
        let run = sub(w[1], w[0]);
        let flat = run[0].det_hypot(run[1]);
        // Two places further apart than a step have a rapid between them.
        if flat < MATCH_TOL || len(run) > radius * (1.0 + 1e-6) {
            continue;
        }
        let (tx, ty) = (run[0] / flat, run[1] / flat);
        let (x, y) = (0.5 * (w[0][0] + w[1][0]), 0.5 * (w[0][1] + w[1][1]));
        // The nearest wall on the left and on the right it runs level with.
        let mut near = [f64::INFINITY; 2];
        for seg in walls.iter().flat_map(|l| l.windows(2)) {
            let (dx, dy) = (seg[1][0] - seg[0][0], seg[1][1] - seg[0][1]);
            let long = dx * dx + dy * dy;
            let along = if long > 0.0 { (((x - seg[0][0]) * dx + (y - seg[0][1]) * dy) / long).clamp(0.0, 1.0) } else { 0.0 };
            let (vx, vy) = (seg[0][0] + along * dx - x, seg[0][1] + along * dy - y);
            let d = vx.det_hypot(vy);
            if d > 0.2 * radius && (tx * vx + ty * vy).abs() < 0.2 * d {
                let side = &mut near[usize::from(tx * vy - ty * vx < 0.0)];
                *side = side.min(d);
            }
        }
        match near.map(|d| d <= 4.0 * radius) {
            [true, false] => conventional += flat,
            [false, true] => climb += flat,
            _ => {}
        }
    }
    let whole = climb + conventional;
    match (climb > 0.1 * whole, conventional > 0.1 * whole) {
        (true, true) => Some(CutDirection::Both),
        (true, false) => Some(CutDirection::Climb),
        (false, true) => Some(CutDirection::Conventional),
        (false, false) => None,
    }
}

/// Which side of each loop of `edges` the original cut on, read from its own cutting moves
/// (Verify Vera, #345: a side is never guessed), with one of the picks on that loop. The loops are
/// the ones the engine itself cuts ([`manufacture_toolpath::edge_loops`]), in its order: each
/// closed, level and judged on its own, exactly. A cutting point counts for a loop when it runs
/// `offset` (the tool radius plus the wall stock) off that loop in the plane square to the tool
/// axis; it is then inside or outside that loop. Each loop needs at least [`SIDE_MIN_POINTS`] such
/// points, spread over at least half its length, all on one side. Otherwise `Err` says why.
fn sides_from_moves(
    st: &ModelState,
    setup: &Setup,
    original: &Operation,
    edges: &[String],
    moves: &[Move],
    offset: f64,
) -> Result<Vec<(Side, String)>, &'static str> {
    let frame = manufacture_toolpath::Frame::of_operation(&setup.wcs, original).map_err(|_| "its work plane can't be read")?;
    let found =
        manufacture_toolpath::edge_loops(st, &setup.part_bodies, &frame, edges, true).map_err(|_| "its picked edges don't close into level loops")?;
    // An edge whose loop doesn't close is a finding to a contour; here every loop must close.
    if !found.findings.is_empty() {
        return Err("its picked edges don't close into level loops");
    }
    let mut loops = Vec::new();
    for ((region, _, _), picks) in found.loops.into_iter().zip(found.picks) {
        let length = region.outer.segs.iter().map(seg_length).sum::<Option<f64>>().ok_or("its loops hold curves this check can't measure yet")?;
        loops.push((LoopShape { region, length }, picks.into_iter().next().unwrap_or_default()));
    }
    let total: f64 = loops.iter().map(|(l, _)| l.length).sum();
    if loops.is_empty() || !(total > 0.0) {
        return Err("its picked edges don't close into level loops");
    }
    let points = cutting_points(moves, (total / 512.0).max(0.05), 50_000);
    let mut sides = Vec::with_capacity(loops.len());
    for (l, pick) in loops {
        let mut side: Option<Side> = None;
        let mut bins = [false; SIDE_BINS];
        let mut count = 0;
        for p in &points {
            let (d, along) = loop_near(&l, [p[0], p[1]]).ok_or("its loops hold curves this check can't measure yet")?;
            if (d - offset).abs() > SIDE_TOL {
                continue;
            }
            let here = match Solidcore.region_place(&l.region, Vec2::new(p[0], p[1])) {
                Ok(RegionPlace::Inside) => Side::Inside,
                Ok(RegionPlace::Outside) => Side::Outside,
                _ => continue,
            };
            if side.is_some_and(|s| s != here) {
                return Err("its toolpath runs on both sides of its picked edges");
            }
            side = Some(here);
            count += 1;
            let bin = ((along / l.length * SIDE_BINS as f64) as usize).min(SIDE_BINS - 1);
            bins[bin] = true;
        }
        if count < SIDE_MIN_POINTS || bins.iter().filter(|b| **b).count() * 2 < SIDE_BINS {
            return Err("its toolpath does not run along all of its picked edges");
        }
        sides.push((side.ok_or("its toolpath does not run along its picked edges")?, pick));
    }
    Ok(sides)
}

/// The design faces the picked faces' samples lie on, and how many picked faces have a sample on
/// none of them, with each face's body and number in it. A face is picked when a sample lies on it alone; a sample on an edge between
/// faces counts for each of them but picks none (Verify Vera, #338).
fn match_faces(st: &ModelState, bodies: &[String], picks: &[Vec<P>]) -> (Vec<String>, Vec<(String, usize)>, usize) {
    let mut chosen: Vec<(String, usize)> = Vec::new();
    let mut held: Vec<Vec<Vec<(String, usize)>>> = Vec::new();
    for face in picks {
        let mut per_sample = Vec::new();
        for p in face {
            let mut on = Vec::new();
            for name in bodies {
                let Some(b) = st.body(name) else { continue };
                if let Ok(faces) = b.body.faces_within(vec3(*p), MATCH_TOL) {
                    on.extend(faces.into_iter().map(|(f, _)| (name.clone(), f)));
                }
            }
            if on.len() == 1 && !chosen.contains(&on[0]) {
                chosen.push(on[0].clone());
            }
            per_sample.push(on);
        }
        held.push(per_sample);
    }
    let unmatched = held.iter().filter(|face| face.iter().any(|on| !on.iter().any(|f| chosen.contains(f)))).count();
    let refs = chosen
        .iter()
        .filter_map(|(name, f)| {
            let b = st.body(name)?;
            let names = solidcraft_doc::naming::face_names(b);
            Some(format_geometry_ref(name, names.get(*f)?))
        })
        .collect();
    (refs, chosen, unmatched)
}

/// Where down the drilled depth a hole's wall is looked for: halfway first, so a counterbore's
/// wider wall above is passed over, then nearer the top (a drill that runs on far past the part)
/// and nearer the bottom (a spot drill under a countersink).
const WALL_AT: [f64; 7] = [0.5, 0.375, 0.25, 0.125, 0.625, 0.75, 0.875];

/// The cylinder wall of a picked hole: coaxial with it, and holding a point on its wall at one of
/// [`WALL_AT`]. Away from halfway only a wall as wide as the job's hole or the drill (`across`,
/// mm) is taken, never whatever wall is there. With its radius.
fn match_hole(st: &ModelState, bodies: &[String], h: &PickHole, across: f64) -> Option<(String, f64)> {
    let side = square_to(h.axis);
    let other = cross(h.axis, side);
    let mut walls = Vec::new();
    for name in bodies {
        let Some(b) = st.body(name) else { continue };
        for f in 0..b.body.face_count() {
            let Some(FaceSurface::Cylinder { origin, axis, radius }) = true_shape::face_surface(&b.body, f) else { continue };
            let axis = of(axis.vec());
            if dot(axis, h.axis).abs() < 1.0 - 1e-9 {
                continue;
            }
            let off = sub(h.at, of(origin));
            if len(sub(off, mul(axis, dot(off, axis)))) <= MATCH_TOL {
                walls.push((name, b, f, radius));
            }
        }
    }
    let fits = |radius: f64| [h.diameter.unwrap_or(across), across].iter().any(|d| (d - 2.0 * radius).abs() <= DRILL_FIT);
    for (k, share) in WALL_AT.into_iter().enumerate() {
        let at = sub(h.at, mul(h.axis, h.depth * share));
        for (name, b, f, radius) in &walls {
            let on_wall = || {
                [side, mul(side, -1.0), other, mul(other, -1.0)]
                    .into_iter()
                    .any(|u| b.body.faces_within(vec3(add(at, mul(u, *radius))), MATCH_TOL).is_ok_and(|on| on.iter().any(|(g, _)| g == f)))
            };
            if (k == 0 || fits(*radius)) && on_wall() {
                return solidcraft_doc::naming::face_names(b).get(*f).map(|n| (format_geometry_ref(name, n), *radius));
            }
        }
    }
    None
}

/// How far past the floor of each hole the original drilled (mm, below 0 when it stopped short),
/// from `drilled`: each matched hole's name with the job's own hole. The rebuilt operation drills
/// every hole to its floor and one amount past it, so the holes must agree, or it would drill
/// some of them to a depth nobody asked for. `Err` says why it stays a locked toolpath.
fn past_the_floor(
    st: &ModelState,
    setup: &Setup,
    original: &Operation,
    drilled: &[(String, &PickHole)],
    gaps: &mut Vec<String>,
) -> Result<f64, String> {
    let frame = manufacture_toolpath::Frame::of_operation(&setup.wcs, original)?;
    let (mut least, mut most, mut above) = (f64::INFINITY, f64::NEG_INFINITY, 0.0_f64);
    for (name, h) in drilled {
        let (hole, ..) = manufacture_toolpath::drill_hole(st, &setup.part_bodies, &frame, name, false)?;
        let start = frame.height(vec3(h.at));
        let past = (hole.top - hole.depth) - (start - h.depth);
        (least, most) = (least.min(past), most.max(past));
        above = above.max(start - hole.top);
    }
    if most - least > MATCH_TOL {
        return Err(format!(
            "its holes are drilled to different depths past their floors ({} to {}), and Millmold drills them all alike",
            mm(least),
            mm(most)
        ));
    }
    if least < -MATCH_TOL {
        return Err(format!("it stops {} above the floor of its hole, and Millmold drills a hole to its floor", mm(-least)));
    }
    gaps.extend(starts_below(above));
    Ok(most)
}

/// The line for a drill that starts `above` (mm) lower than the original did.
fn starts_below(above: f64) -> Option<String> {
    (above > MATCH_TOL).then(|| {
        format!(
            "it starts at the top of the hole it is matched to, {} below where the original starts (higher where stock is still standing over it)",
            mm(above)
        )
    })
}

/// The chamfer a pointed tool left on the top edge of every hole it went into, by how deep the
/// original ran it: a spot drill or a countersink stops above the hole's floor on purpose. `None`
/// when a hole was drilled to its floor, or past the tool's point. `Err` where no chamfer Millmold
/// cuts goes as deep as the original did.
fn chamfered(
    st: &ModelState,
    setup: &Setup,
    original: &Operation,
    tool: &Tool,
    cycle: DrillCycle,
    drilled: &[(String, &PickHole)],
    gaps: &mut Vec<String>,
) -> Result<Option<HoleChamfer>, String> {
    let Some(angle) = tool.tip_angle.filter(|a| *a > 0.0 && *a < std::f64::consts::PI) else { return Ok(None) };
    if matches!(cycle, DrillCycle::Tap { .. } | DrillCycle::Bore { .. }) {
        return Ok(None);
    }
    let flat = tool.tip_diameter.unwrap_or(0.0).max(0.0);
    let frame = manufacture_toolpath::Frame::of_operation(&setup.wcs, original)?;
    let mut cut = Vec::with_capacity(drilled.len());
    let mut above = 0.0_f64;
    for (name, h) in drilled {
        let (start, tip) = (frame.height(vec3(h.at)), frame.height(vec3(h.at)) - h.depth);
        let (hole, ..) = manufacture_toolpath::drill_hole(st, &setup.part_bodies, &frame, name, false)?;
        if tip <= hole.top - hole.depth + MATCH_TOL {
            return Ok(None);
        }
        // Its top where a countersink is modelled: the face above, as the chamfer is measured there.
        let (hole, diameter, _) = manufacture_toolpath::drill_hole(st, &setup.part_bodies, &frame, name, true)?;
        let across = flat + 2.0 * (hole.top - tip) * (angle / 2.0).det_tan();
        if across > tool.diameter + MATCH_TOL {
            return Ok(None);
        }
        if across <= diameter + MATCH_TOL || flat > diameter {
            return Err("it only marks its holes (its point goes no wider than the hole), and Millmold has no toolpath for that yet".into());
        }
        above = above.max(start - hole.top);
        cut.push((across, diameter));
    }
    let Some((across, diameter)) = cut.first().copied() else { return Ok(None) };
    let width = |(a, d): (f64, f64)| (a - d) / 2.0;
    let chamfer = if cut.iter().all(|(a, _)| (a - across).abs() <= MATCH_TOL) {
        HoleChamfer::TopDiameter { diameter: across }
    } else if cut.iter().all(|c| (width(*c) - width((across, diameter))).abs() <= MATCH_TOL) {
        HoleChamfer::Width { width: width((across, diameter)) }
    } else {
        return Err("it chamfers its holes to different sizes, and Millmold cuts one size in a toolpath".into());
    };
    gaps.extend(starts_below(above));
    Ok(Some(chamfer))
}

/// [`Strategy::Drill`]'s `tip_through` and `break_through` for a drill going `past` (mm) the floor
/// of its holes: its whole point and what is left over, or that much alone when it is less than the
/// point (or the tool has none, or taps).
fn through(cycle: DrillCycle, tool: &Tool, past: f64) -> (bool, f64) {
    let past = if past <= MATCH_TOL { 0.0 } else { past };
    match solidcraft_cam_toolpath::drill::extra_depth(cycle, true, 0.0, tool) {
        Ok(point) if point > MATCH_TOL && past >= point - MATCH_TOL => (true, if past - point <= MATCH_TOL { 0.0 } else { past - point }),
        _ => (false, past),
    }
}

/// Past the tool's own reach, how far a place may be from the original's cuts and still count as
/// cut by it, in tool diameters: what its last pass or a corner leaves.
const REACH_SLACK: f64 = 0.1;
/// Places looked at over the stock or a pocket's floor, at most.
const AREA_PLACES: f64 = 400_000.0;
/// Points the original's cuts are read at, at most.
const CUT_POINTS: usize = 1_000_000;
/// Past [`AREA_PLACES`] or [`CUT_POINTS`].
const TOO_BIG: &str = "it is too big for its cutter to be held against its original everywhere";

/// Where the original cut, seen along its tool axis, to hold the rebuilt cut against: what
/// limited it in the other program (a picked area, a trimmed or partly cleared chain) is not
/// always in the job, and its own moves always show it.
struct CutPlaces {
    points: Vec<P>,
    /// Half the distance between two of `points`.
    half_step: f64,
    /// `points` by the square of the plane they are in, `cell` mm wide, so that a big job's are
    /// not all looked at for each place.
    squares: HashMap<(i64, i64), Vec<usize>>,
    cell: f64,
}

impl CutPlaces {
    /// The feed moves of `moves`; with `floor`, only those running at that height, so that a way
    /// down or a higher pass never stands for the bottom's.
    fn of(moves: &[Move], tool: &Tool, floor: Option<f64>) -> Result<CutPlaces, String> {
        let mut kept: Vec<Move> = Vec::with_capacity(moves.len());
        let mut last: Option<P> = None;
        // Where a run at `floor` starts: `cutting_points` gives only where moves go to.
        let mut starts = Vec::new();
        for m in moves {
            let at_floor = floor.is_none_or(|z| m.to[2] <= z + MATCH_TOL && last.is_some_and(|l| l[2] <= z + MATCH_TOL));
            let mut m = m.clone();
            if !at_floor {
                m.kind = MoveKind::Rapid;
            }
            let runs = |m: &Move| matches!(m.kind, MoveKind::Linear | MoveKind::Arc { .. });
            if floor.is_some() && runs(&m) && !kept.last().is_some_and(runs) {
                starts.extend(last);
            }
            last = Some(m.to);
            kept.push(m);
        }
        let step = (tool.diameter / 8.0).max(MATCH_TOL);
        let mut points = cutting_points(&kept, step, CUT_POINTS);
        if points.len() > CUT_POINTS {
            return Err(TOO_BIG.into());
        }
        points.extend(starts);
        let mut out = CutPlaces { points, half_step: step / 2.0, squares: HashMap::new(), cell: tool.diameter.max(step) };
        for (i, p) in out.points.iter().enumerate() {
            out.squares.entry(out.square([p[0], p[1]])).or_default().push(i);
        }
        Ok(out)
    }

    fn square(&self, p: [f64; 2]) -> (i64, i64) {
        ((p[0] / self.cell).floor() as i64, (p[1] / self.cell).floor() as i64)
    }

    /// Whether `is` holds for a cut within `reach` of `q`.
    fn any_near(&self, q: [f64; 2], reach: f64, is: impl Fn(&P) -> bool) -> bool {
        let r2 = reach.det_powi(2);
        let ((x0, y0), (x1, y1)) = (self.square([q[0] - reach, q[1] - reach]), self.square([q[0] + reach, q[1] + reach]));
        (x0..=x1)
            .flat_map(|x| (y0..=y1).map(move |y| (x, y)))
            .filter_map(|k| self.squares.get(&k))
            .flatten()
            .filter_map(|i| self.points.get(*i))
            .any(|p| (p[0] - q[0]).det_powi(2) + (p[1] - q[1]).det_powi(2) <= r2 && is(p))
    }

    /// Whether every one of `places` is within `reach` of a cut.
    fn reach_all(&self, places: impl IntoIterator<Item = [f64; 2]>, reach: f64) -> bool {
        places.into_iter().all(|q| self.any_near(q, reach + self.half_step, |_| true))
    }
}

/// A place on a loop: where, the way square off it to its left, and how sharply it bends that way
/// (1 / its radius; 0 for a line or one bending the other way).
type OnLoop = ([f64; 2], [f64; 2], f64, f64);

/// Places about `step` mm apart along `seg`, as [`OnLoop`]: the last two are the bend to the left
/// and to the right. `None` for a curve that can't be walked yet.
fn along(seg: &Seg2, step: f64) -> Option<Vec<OnLoop>> {
    let length = seg_length(seg)?;
    let n = ((length / step).ceil() as usize).clamp(1, 20_000);
    let part = |i: usize| i as f64 / n as f64;
    match *seg {
        Seg2::Line { a, b } if length > 0.0 => {
            let left = [(a.y - b.y) / length, (b.x - a.x) / length];
            Some((0..=n).map(|i| ([a.x + (b.x - a.x) * part(i), a.y + (b.y - a.y) * part(i)], left, 0.0, 0.0)).collect())
        }
        Seg2::Line { .. } => Some(Vec::new()),
        Seg2::Arc { center, radius, start, sweep } => Some(
            (0..=n)
                .map(|i| {
                    let t = start + sweep * part(i);
                    let (x, y) = (t.det_cos(), t.det_sin());
                    // Going round anticlockwise its middle is on the left.
                    let way = -sweep.signum();
                    let bend = 1.0 / radius.max(f64::MIN_POSITIVE);
                    let (to_left, to_right) = if way < 0.0 { (bend, 0.0) } else { (0.0, bend) };
                    ([center.x + radius * x, center.y + radius * y], [x * way, y * way], to_left, to_right)
                })
                .collect(),
        ),
        _ => None,
    }
}

/// `Err` unless the original faced all of the stock down to `low`, and nothing stands over `floor`
/// inside it: Millmold's face takes the whole of it, so one held to an area picked in the other
/// program, or led round a boss or a clamp, would cut into what stands there.
fn faced_all_of(
    st: &ModelState,
    setup: &Setup,
    original: &Operation,
    tool: &Tool,
    moves: &[Move],
    (low, floor): (f64, f64),
    stock: Option<([f64; 3], [f64; 3])>,
) -> Result<(), String> {
    let stock = stock.ok_or("its stock can't be measured, so what it faces can't be held against its original")?;
    let frame = manufacture_toolpath::Frame::of_operation(&setup.wcs, original)?;
    let (lo, hi) = stock_in(setup, original, stock)?;
    let places = grid(lo, hi, tool.diameter / 4.0)?.filter(|q| in_round_stock(setup, original, *q));
    if !CutPlaces::of(moves, tool, Some(low))?.reach_all(places, tool.diameter * (0.5 + REACH_SLACK)) {
        return Err("it faces only part of the stock (an area picked in the other program), and Millmold's Face would cut all of it, into what stands beside that area".into());
    }
    for name in setup.part_bodies.iter().chain(&setup.fixture_bodies) {
        if stands_over(st, name, &frame, floor, (lo, hi))? {
            return Err(format!("{name} stands above what it faces, and Millmold's Face would cut into it"));
        }
    }
    Ok(())
}

/// The faces and edges of the part whose outline the original faced inside of, down to `low`: all of
/// it, and nowhere well away from it. `None` where the job names none, or its moves don't fit them.
/// `Err` when something stands over `floor` beside it, where the cutter runs past the outline.
fn faced_inside(
    st: &ModelState,
    setup: &Setup,
    original: &Operation,
    tool: &Tool,
    moves: &[Move],
    (low, floor): (f64, f64),
    r: &Rebuild,
) -> Result<Option<Vec<String>>, String> {
    let bodies = &setup.part_bodies;
    let (mut picks, _, unmatched) = match_faces(st, bodies, &r.faces);
    let (edges, missing) = match_edges(st, bodies, &r.edges);
    picks.extend(edges);
    if picks.is_empty() || unmatched + missing > 0 {
        return Ok(None);
    }
    let frame = manufacture_toolpath::Frame::of_operation(&setup.wcs, original)?;
    let mut regions = Vec::new();
    for pick in &picks {
        regions.extend(manufacture_toolpath::face_outline(st, bodies, &frame, pick)?.0);
    }
    let cuts = CutPlaces::of(moves, tool, Some(low))?;
    let reach = tool.diameter * (0.5 + REACH_SLACK);
    let (mut lo, mut hi) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
    for region in &regions {
        let (mut from, mut to) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
        for seg in &region.outer.segs {
            for (p, ..) in along(seg, tool_step(seg)).ok_or(AREA_UNREAD)? {
                from = std::array::from_fn(|i| from[i].min(p[i]));
                to = std::array::from_fn(|i| to[i].max(p[i]));
            }
        }
        let inside = |q: &[f64; 2]| Solidcore.region_place(region, Vec2::new(q[0], q[1])) == Ok(RegionPlace::Inside);
        if !cuts.reach_all(grid(from, to, tool.diameter / 4.0)?.filter(inside), reach) {
            return Ok(None);
        }
        lo = std::array::from_fn(|i| lo[i].min(from[i]));
        hi = std::array::from_fn(|i| hi[i].max(to[i]));
    }
    let outlines: Vec<LoopShape> = regions.into_iter().map(|region| LoopShape { region, length: 0.0 }).collect();
    if outlines.is_empty() || cuts_elsewhere(&outlines, true, tool, &cuts, 2.0 * tool.diameter).is_err() {
        return Ok(None);
    }
    let beside = (lo.map(|v| v - tool.diameter), hi.map(|v| v + tool.diameter));
    for name in bodies.iter().chain(&setup.fixture_bodies) {
        if stands_over(st, name, &frame, floor, beside)? {
            return Err(format!(
                "{name} stands above what it faces, right beside its picked outline, and Millmold's Face runs past the outline there"
            ));
        }
    }
    Ok(Some(picks))
}

/// Which way most of a face's cutting at its bottom `low` runs, in its own frame. `None` for one
/// that runs neither along X nor along Y, or has no toolpath to look at.
fn faced_along(moves: &[Move], low: f64) -> Option<FaceDirection> {
    let (mut x, mut y, mut all) = (0.0, 0.0, 0.0);
    for (from, m) in moves.iter().map(|m| m.to).zip(moves.iter().skip(1)) {
        if m.kind != MoveKind::Linear || from[2] > low + MATCH_TOL || m.to[2] > low + MATCH_TOL {
            continue;
        }
        let d = sub(m.to, from);
        let l = len(d);
        all += l;
        x += if d[1].abs() <= MATCH_TOL { l } else { 0.0 };
        y += if d[0].abs() <= MATCH_TOL { l } else { 0.0 };
    }
    match (x > all / 2.0, y > all / 2.0) {
        (true, _) => Some(FaceDirection::AlongX),
        (_, true) => Some(FaceDirection::AlongY),
        _ => None,
    }
}

/// `Err` when the original also cut well away from `loops`, the outlines of its picks: a pattern in
/// the other program makes its copies from one pick, and Millmold would cut that one alone.
/// `reach` is how far off them a cut of the picks themselves may be; inside one with `filled` is not
/// away from it. A loop that can't be measured is not looked at.
fn cuts_elsewhere(loops: &[LoopShape], filled: bool, tool: &Tool, cuts: &CutPlaces, reach: f64) -> Result<(), String> {
    let away = cuts.points.iter().filter(|p| {
        let q = [p[0], p[1]];
        loops.iter().all(|l| {
            loop_near(l, q).is_some_and(|(d, _)| d > reach)
                && !(filled && Solidcore.region_place(&l.region, Vec2::new(q[0], q[1])) == Ok(RegionPlace::Inside))
        })
    });
    if away.count() as f64 * 2.0 * cuts.half_step > 2.0 * tool.diameter {
        return Err(ELSEWHERE.into());
    }
    Ok(())
}

/// The loops the picked `edges` are on, in the operation's plane.
fn loops_of(st: &ModelState, setup: &Setup, original: &Operation, edges: &[String]) -> Result<Vec<LoopShape>, String> {
    let frame = manufacture_toolpath::Frame::of_operation(&setup.wcs, original)?;
    let found = manufacture_toolpath::edge_loops(st, &setup.part_bodies, &frame, edges, true)?;
    Ok(found.loops.into_iter().map(|(region, ..)| LoopShape { region, length: 0.0 }).collect())
}

/// Said of an original with more places to cut than its picks name.
const ELSEWHERE: &str = "it also cuts places its picks don't name (copies in a pattern), and Millmold would leave those out";

/// Whether `q` is over the setup's round stock: a round bar's corners are air. True for any other
/// stock, and for a tilted operation, which sees a round bar as its box.
fn in_round_stock(setup: &Setup, original: &Operation, q: [f64; 2]) -> bool {
    match (&setup.stock, &original.kind) {
        (Stock::Cylinder { center, radius, .. } | Stock::Tube { center, outer_radius: radius, .. }, OperationKind::ThreeAxis(_)) => {
            (q[0] - center[0]).det_powi(2) + (q[1] - center[1]).det_powi(2) <= radius * radius
        }
        _ => true,
    }
}

/// Places at most `step` mm apart over a rectangle, its edges among them; `Err` when that is more
/// than [`AREA_PLACES`], since wider apart a strip could lie between two of them.
fn grid(lo: [f64; 2], hi: [f64; 2], step: f64) -> Result<impl Iterator<Item = [f64; 2]>, String> {
    let count = |i: usize| ((hi[i] - lo[i]) / step).ceil().max(1.0);
    let (nx, ny) = (count(0), count(1));
    let places = (nx + 1.0) * (ny + 1.0);
    if !places.is_finite() || places > AREA_PLACES {
        return Err(TOO_BIG.into());
    }
    Ok((0..=nx as usize)
        .flat_map(move |i| (0..=ny as usize).map(move |j| (i as f64 / nx, j as f64 / ny)))
        .map(move |(u, v)| [lo[0] + (hi[0] - lo[0]) * u, lo[1] + (hi[1] - lo[1]) * v]))
}

/// Whether some of body `name` is higher than `floor` (along the frame's Z) within the rectangle
/// `lo` to `hi` of the frame: what it has in common with all of the room above there, so a clamp
/// that reaches in from beside it counts at whatever height it does.
fn stands_over(st: &ModelState, name: &str, frame: &manufacture_toolpath::Frame, floor: f64, (lo, hi): ([f64; 2], [f64; 2])) -> Result<bool, String> {
    let unread = || format!("{name} can't be measured, so whether it stands above what is faced isn't known");
    let Some(b) = st.body(name) else { return Ok(false) };
    let as_wcs = Wcs { origin: frame.origin, x_axis: frame.x, z_axis: frame.z, offset: WorkOffset::Standard { number: 54 } };
    let (min, max) = super::manufacture::part_bounds_in("cam.job.import", st, &as_wcs, &[name.to_string()]).map_err(|_| unread())?;
    let at = floor + MATCH_TOL;
    let (from, to): ([f64; 2], [f64; 2]) = (lo.map(|v| v + MATCH_TOL), hi.map(|v| v - MATCH_TOL));
    if max[2] <= at || (0..2).any(|i| min[i] >= to[i] || max[i] <= from[i]) {
        return Ok(false);
    }
    let room = [manufacture_toolpath::rectangle([from[0], from[1], at], [to[0], to[1], at])];
    let above = solidcraft_kernel::extrude(&frame.plane_at(at)?, &room, 0.0, max[2] - at + 1.0).map_err(|_| unread())?;
    for room in &above {
        if solidcraft_kernel::boolean(&b.body, room, BoolOp::Intersect).map_err(|_| unread())?.is_some() {
            return Ok(true);
        }
    }
    Ok(false)
}

/// A step that walks `seg` in 32 pieces.
fn tool_step(seg: &Seg2) -> f64 {
    seg_length(seg).map_or(1.0, |l| (l / 32.0).max(MATCH_TOL))
}

/// Whether the original cleared all of the floors `faces` (a body and its face's number), as
/// [`cleared_beside`] says. `Err` when one can't be read.
fn cleared_all_of(
    st: &ModelState,
    setup: &Setup,
    original: &Operation,
    tool: &Tool,
    faces: &[(String, usize)],
    cuts: &CutPlaces,
    wall_stock: f64,
) -> Result<bool, String> {
    let frame = manufacture_toolpath::Frame::of_operation(&setup.wcs, original)?;
    let unread = AREA_UNREAD;
    let mut outlines = Vec::with_capacity(faces.len());
    for (name, face) in faces {
        let b = st.body(name).ok_or(unread)?;
        let Some(FaceSurface::Plane { point, .. }) = true_shape::face_surface(&b.body, *face) else { return Err(unread.into()) };
        let plane = frame.plane_at(frame.height(point))?;
        let on = Solidcore.planar_faces_on(&b.body, &plane, resolve::ON_PLANE).map_err(|_| unread)?;
        let regions: Vec<Region2> = on.into_iter().filter(|f| f.face == *face).flat_map(|f| f.regions).collect();
        let regions = resolve::lines_and_arcs(regions, resolve::TRUE_SHAPE);
        if regions.is_empty() {
            return Err(unread.into());
        }
        if !cleared_inside(&regions, tool, cuts, wall_stock)? {
            return Ok(false);
        }
        outlines.extend(regions.into_iter().map(|r| LoopShape { region: r, length: 0.0 }));
    }
    cuts_elsewhere(&outlines, true, tool, cuts, 2.0 * tool.diameter + wall_stock)?;
    Ok(true)
}

/// Said of an area whose outline can't be walked.
const AREA_UNREAD: &str = "its floor can't be read here, so what it clears can't be held against its original";

/// Whether `cuts` cleared all of `regions` (in the operation's plane), up to their walls.
fn cleared_inside(regions: &[Region2], tool: &Tool, cuts: &CutPlaces, wall_stock: f64) -> Result<bool, String> {
    for region in regions {
        let walls: Vec<LoopShape> = std::iter::once(&region.outer)
            .chain(&region.holes)
            .map(|l| LoopShape { region: Region2 { outer: l.clone(), holes: Vec::new() }, length: 0.0 })
            .collect();
        let (mut lo, mut hi) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
        for seg in &region.outer.segs {
            for (p, ..) in along(seg, tool_step(seg)).ok_or(AREA_UNREAD)? {
                lo = std::array::from_fn(|i| lo[i].min(p[i]));
                hi = std::array::from_fn(|i| hi[i].max(p[i]));
            }
        }
        let within = |q: [f64; 2]| Solidcore.region_place(region, Vec2::new(q[0], q[1])) == Ok(RegionPlace::Inside);
        if !cleared_beside(&walls, (lo, hi), &within, tool, cuts, wall_stock)? {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Whether `cuts` cleared every place of the rectangle `lo` to `hi` that is `within`, up to `walls`:
/// a place is cut when the tool's middle came within its radius of it. In a corner, where the tool
/// doesn't get, half again as far is enough.
fn cleared_beside(
    walls: &[LoopShape],
    (lo, hi): ([f64; 2], [f64; 2]),
    within: &dyn Fn([f64; 2]) -> bool,
    tool: &Tool,
    cuts: &CutPlaces,
    wall_stock: f64,
) -> Result<bool, String> {
    /// How far apart the distances to a wall are read to tell which way it lies (mm).
    const H: f64 = 1e-4;
    let off = tool.diameter / 2.0 + wall_stock;
    let slack = tool.diameter * REACH_SLACK;
    // Beside every wall too, just off it: a strip left along one is narrower than the grid.
    let mut places: Vec<[f64; 2]> = grid(lo, hi, tool.diameter / 4.0)?.collect();
    for seg in walls.iter().flat_map(|l| &l.region.outer.segs) {
        for (p, n, ..) in along(seg, tool.diameter / 4.0).ok_or(AREA_UNREAD)? {
            places.extend([-3.0 * H, 3.0 * H].map(|by| [p[0] + n[0] * by, p[1] + n[1] * by]));
        }
    }
    let to_wall = |p: [f64; 2]| walls.iter().try_fold(f64::INFINITY, |least, l| Some(least.min(loop_near(l, p)?.0)));
    for q in places.into_iter().filter(|q| within(*q)) {
        let wall = to_wall(q).ok_or(AREA_UNREAD)?;
        // Straight away from the nearest wall, where the tool's middle would run by it.
        if wall < 2.0 * H {
            continue;
        }
        let slope = |i: usize| {
            let mut by = [0.0; 2];
            by[i] = H;
            Some((to_wall([q[0] + by[0], q[1] + by[1]])? - to_wall([q[0] - by[0], q[1] - by[1]])?) / (2.0 * H))
        };
        let (Some(x), Some(y)) = (slope(0), slope(1)) else { return Err(AREA_UNREAD.into()) };
        let by = (off - wall).max(0.0);
        let corner = to_wall([q[0] + x * by, q[1] + y * by]).ok_or(AREA_UNREAD)? < off - SIDE_TOL && wall < off;
        let reach = if corner { off * 1.5 + slack } else { off + slack };
        if !cuts.reach_all([q], reach) {
            return Ok(false);
        }
    }
    Ok(true)
}

/// What a pocket or a 2D adaptive picked by its edge loops clears.
struct LoopsCleared {
    /// One edge of each loop it clears inside, or round.
    picks: Vec<String>,
    /// It clears the stock round them, not what is inside.
    round: bool,
    /// The original cleared all of it.
    whole: bool,
}

/// What `edges` (closed loops) are to a pocket or a 2D adaptive: the job doesn't say whether the
/// inside of a loop is cleared or the stock round it, and the original's moves at its bottom always
/// show it. `Err` when they show neither. A loop with no
/// moves in it, inside one that is cleared, is an island: the part standing there keeps itself.
#[allow(clippy::too_many_arguments)]
fn loops_cleared(
    st: &ModelState,
    setup: &Setup,
    original: &Operation,
    tool: &Tool,
    edges: &[String],
    cuts: Option<&CutPlaces>,
    side: Option<Side>,
    passes: &Passes,
    stock: Option<([f64; 3], [f64; 3])>,
) -> Result<LoopsCleared, String> {
    const OPEN: &str = "its picked edges don't close into level loops, so there is no area to clear";
    let frame = manufacture_toolpath::Frame::of_operation(&setup.wcs, original)?;
    let found = manufacture_toolpath::edge_loops(st, &setup.part_bodies, &frame, edges, true).map_err(|_| OPEN)?;
    let picks: Vec<String> = found.picks.iter().filter_map(|p| p.first().cloned()).collect();
    if !found.findings.is_empty() || found.loops.is_empty() || picks.len() != found.loops.len() {
        return Err(OPEN.into());
    }
    let loops: Vec<LoopShape> = found.loops.into_iter().map(|(region, ..)| LoopShape { region, length: 0.0 }).collect();
    let in_loop = |l: &LoopShape, q: [f64; 2]| Solidcore.region_place(&l.region, Vec2::new(q[0], q[1])) == Ok(RegionPlace::Inside);
    let Some(cuts) = cuts else {
        return match side {
            Some(Side::Inside) => Ok(LoopsCleared { picks, round: false, whole: true }),
            Some(Side::Outside) => Ok(LoopsCleared { picks, round: true, whole: true }),
            _ => Err("with no toolpath to look at, whether it clears inside its picked edges or round them isn't known".into()),
        };
    };
    if cuts.points.is_empty() {
        return Err("it makes no level moves at its bottom, so what it clears can't be read".into());
    }
    let mut cut_in = vec![false; loops.len()];
    let mut outside = false;
    for p in &cuts.points {
        let mut any = false;
        for (l, cut) in loops.iter().zip(&mut cut_in) {
            if in_loop(l, [p[0], p[1]]) {
                (*cut, any) = (true, true);
            }
        }
        outside |= !any;
    }
    let wall_stock = passes.radial_stock_to_leave.max(0.0);
    if !cut_in.contains(&true) {
        let stock = stock.ok_or("its stock can't be measured, so what it clears round its picked edges can't be held against its original")?;
        let (lo, hi) = stock_in(setup, original, stock)?;
        let within = |q: [f64; 2]| {
            (0..2).all(|i| (lo[i]..=hi[i]).contains(&q[i])) && in_round_stock(setup, original, q) && !loops.iter().any(|l| in_loop(l, q))
        };
        let whole = cleared_beside(&loops, (lo, hi), &within, tool, cuts, wall_stock)?;
        return Ok(LoopsCleared { picks, round: true, whole });
    }
    if outside {
        return Err("at its bottom it runs both inside its picked edges and outside them, and Millmold clears one or the other".into());
    }
    let mut cleared = Vec::with_capacity(picks.len());
    for (i, pick) in picks.into_iter().enumerate() {
        let start = loops.get(i).and_then(|l| end_of(l.region.outer.segs.first()?, false)).map(|(at, _)| at);
        let island = |at: [f64; 2]| loops.iter().zip(&cut_in).enumerate().any(|(j, (l, cut))| j != i && *cut && in_loop(l, at));
        if cut_in.get(i) == Some(&true) {
            cleared.push(pick);
        } else if !start.is_some_and(island) {
            return Err("it never cuts inside one of its picked loops, and Millmold would clear it".into());
        }
    }
    let read = manufacture_toolpath::floor_picks(st, &setup.part_bodies, &frame, tool, &cleared, false, passes);
    if let Some((_, why)) = read.left_out.first() {
        return Err(why.clone());
    }
    let whole = cleared_inside(&resolve::lines_and_arcs(read.regions, resolve::TRUE_SHAPE), tool, cuts, wall_stock)?;
    Ok(LoopsCleared { picks: cleared, round: false, whole })
}

/// Where the rebuilt tool's middle runs beside the loops it cuts along.
enum Beside<'a> {
    /// A wall cut: a tool radius and the `stock` left on the wall off it, each loop on its own of
    /// `sides` (index for index as the engine reads the loops).
    Wall { sides: &'a [Side], stock: f64 },
    /// A chamfer: where its width and tip offset put it beside its edge and below it. An open
    /// `chain` is cut only where it was picked.
    Edge { width: f64, tip_offset: f64, chain: Option<&'a [PickCurve]> },
}

/// A stretch of outline the rebuilt tool runs along, in the operation's plane.
struct Walk {
    segs: Vec<Seg2>,
    /// The loop it is on, whole: another side of it may be nearer in an inside corner.
    on: LoopShape,
    /// 1 when the tool runs on the left of `segs`, -1 on the right.
    left: f64,
    /// How far off them its middle runs, and how low its tip when that is looked at.
    off: f64,
    tip: Option<f64>,
    top: f64,
}

/// Said of an outline whose curves can't be walked yet.
const CURVES: &str = "its loops hold curves that can't be held against its original yet";

/// 1 when the closed loop `segs` goes round anticlockwise (its inside is on the left), else -1.
fn turns(segs: &[Seg2], step: f64) -> Result<f64, String> {
    let mut places = Vec::new();
    for seg in segs {
        places.extend(along(seg, step).ok_or(CURVES)?);
    }
    let ends = places.iter().zip(places.iter().cycle().skip(1));
    Ok(ends.map(|((a, ..), (b, ..))| a[0] * b[1] - b[0] * a[1]).sum::<f64>().signum())
}

/// How the original ran beside some [`Walk`]s.
struct Ran {
    /// Beside every place of them.
    along_all: bool,
    /// No further off than the rebuilt tool would be.
    as_near: bool,
    /// As low as the rebuilt tip.
    as_deep: bool,
}

/// `Err` unless the original's tool ran where Millmold's would, all along the loops it cuts for
/// `edges`: beside each place its middle came as near the loop, on the same side of it, give or
/// take [`REACH_SLACK`] along it. Only by an inside corner, where the tool can't stand square
/// off the place, may it be further off: up to half again as far, a square corner and a little.
fn ran_along_all(
    st: &ModelState,
    setup: &Setup,
    original: &Operation,
    tool: &Tool,
    edges: &[String],
    cuts: &CutPlaces,
    beside: &Beside,
) -> Result<(), String> {
    let frame = manufacture_toolpath::Frame::of_operation(&setup.wcs, original)?;
    let r = tool.diameter / 2.0;
    let found = manufacture_toolpath::edge_loops(st, &setup.part_bodies, &frame, edges, matches!(beside, Beside::Wall { .. }))?;
    if !found.findings.is_empty() || found.loops.is_empty() {
        return Err("its picked edges don't join into a closed loop here (a spline edge can't be used yet), so it would make no passes".into());
    }
    let picked = |q: [f64; 2], z: f64| match beside {
        Beside::Edge { chain: Some(chain), .. } => {
            // Under a chamfer already modelled the edge is lower than the loop's height.
            chain.iter().any(|c| {
                let ends = samples(c);
                let height = ends.first().map_or(z, |p| frame.height(vec3(*p)));
                distance(frame.point_out([q[0], q[1], height]), c) <= SIDE_TOL
            })
        }
        _ => true,
    };
    let mut walks = Vec::with_capacity(found.loops.len());
    for (i, (region, hole, top)) in found.loops.iter().enumerate() {
        // How far off the loop the tool's middle runs, on which side, and how low its tip.
        let (off, inside, tip) = match beside {
            Beside::Wall { sides, stock } => (r + stock, sides.get(i).ok_or(CURVES)? == &Side::Inside, None),
            Beside::Edge { width, tip_offset, .. } => {
                let modelled = found.modelled.get(i).copied().unwrap_or(0.0);
                let whole = solidcraft_doc::manufacture::model::chamfer_whole_width(*width, modelled, true);
                let half = tool.tip_angle.unwrap_or(0.0) / 2.0;
                let (depth, off) = chamfer::chamfer_geometry(whole, *tip_offset, half, r, chamfer::tip_flat(tool)).map_err(|e| e.to_string())?;
                (off, *hole, Some(top - depth))
            }
        };
        let left = turns(&region.outer.segs, tool.diameter / 4.0)? * if inside { 1.0 } else { -1.0 };
        let on = LoopShape { region: region.clone(), length: 0.0 };
        walks.push(Walk { segs: region.outer.segs.clone(), on, left, off, tip, top: *top });
    }
    let ran = ran_beside(&walks, tool, cuts, &picked)?;
    if !ran.as_deep {
        return Err("Millmold would cut its chamfer deeper than the original did".into());
    }
    if !ran.along_all {
        return Err(ONLY_PART.into());
    }
    if !ran.as_near && matches!(beside, Beside::Edge { .. }) {
        return Err("it stays further from the picked edges than Millmold's chamfer would, and Millmold would cut into what it left there".into());
    }
    if !ran.as_near {
        return Err(FURTHER_OFF.into());
    }
    Ok(())
}

/// Said of an original that left some of its picked edges alone.
const ONLY_PART: &str = "it runs along only part of its picked edges (trimmed in the other program), and Millmold would cut along all of them";
/// Said of one that ran further off a wall.
const FURTHER_OFF: &str = "at its bottom it stays further from the picked edges than Millmold would (a tapered wall, or an offset set in the other program), and Millmold would cut into what it left there";

/// How the original ran beside `walks`, looked at every quarter of the tool's width where `picked`
/// (a place and the height of its outline) holds.
fn ran_beside(walks: &[Walk], tool: &Tool, cuts: &CutPlaces, picked: &dyn Fn([f64; 2], f64) -> bool) -> Result<Ran, String> {
    let slack = tool.diameter * REACH_SLACK;
    let mut ran = Ran { along_all: true, as_near: true, as_deep: true };
    for walk in walks {
        let (off, tip, left) = (walk.off, walk.tip, walk.left);
        let mut places = Vec::new();
        for seg in &walk.segs {
            places.extend(along(seg, tool.diameter / 4.0).ok_or(CURVES)?);
        }
        for (q, n, to_left, to_right) in places.into_iter().filter(|(q, ..)| picked(*q, walk.top)) {
            let n = [n[0] * left, n[1] * left];
            // At the rebuilt tip's depth: not a way on or over above it, nor another edge's pass.
            let level = |p: &P| tip.is_none_or(|z| (z - slack..=z + MATCH_TOL).contains(&p[2]));
            // Square off a place in an inside corner another side of the loop is nearer.
            // Only just past the tool's middle: further on, a round wall little wider than the tool
            // would be nearer too, all the way round it.
            let room = off + SIDE_TOL;
            let square = [q[0] + n[0] * room, q[1] + n[1] * room];
            let mut corner = false;
            for l in walks {
                corner |= loop_near(&l.on, square).ok_or(CURVES)?.0 < room - MATCH_TOL;
            }
            let wide = off * 1.5 + slack + cuts.half_step;
            if !cuts.any_near(q, wide, level) {
                ran.along_all = false;
                ran.as_deep &= tip.is_none_or(|z| !cuts.any_near(q, wide, |p| p[2] > z + MATCH_TOL && p[2] < walk.top));
                continue;
            }
            if corner {
                continue;
            }
            // Between two points read on a round wall's inside the path is nearer than either.
            let bend = if left > 0.0 { to_left } else { to_right };
            let between = if bend > 0.0 { (cuts.half_step.det_powi(2) / (2.0 * (1.0 / bend - off).max(cuts.half_step))).min(slack) } else { 0.0 };
            let beside_it = |far: f64| {
                cuts.any_near(q, off + 2.0 * slack + cuts.half_step, |p| {
                    let d = [p[0] - q[0], p[1] - q[1]];
                    let out = d[0] * n[0] + d[1] * n[1];
                    let on = (d[0] * n[1] - d[1] * n[0]).abs();
                    level(p) && on <= slack + cuts.half_step && out >= off - slack && out <= far
                })
            };
            if !beside_it(off + SIDE_TOL + between) {
                // Beside it but further off, or not there at all.
                if beside_it(f64::INFINITY) { ran.as_near = false } else { ran.along_all = false }
            }
        }
    }
    Ok(ran)
}

/// An open contour's runs of `edges`, held against the original: the side the operation cuts them
/// on (`Outside`, the air, or `On` the line), and the runs that differ from it. The engine reads
/// which side of a run is air; the original must have run there, all along it, or on the line.
/// Where it cut on the metal's side, or left some of a run alone, `Err` says so. Picks that close
/// a loop are cut round as one, from the side of it that is air.
#[allow(clippy::too_many_arguments)]
fn open_contour(
    st: &ModelState,
    setup: &Setup,
    original: &Operation,
    tool: &Tool,
    edges: &[String],
    cuts: &CutPlaces,
    wall_stock: f64,
    over: bool,
    stock: Option<([f64; 3], [f64; 3])>,
    gaps: &mut Vec<String>,
) -> Result<(Side, Vec<LoopSide>), String> {
    let frame = manufacture_toolpath::Frame::of_operation(&setup.wcs, original)?;
    let everywhere = |_: [f64; 2], _: f64| true;
    let step = tool.diameter / 4.0;
    let chains = |side: Side, edges: &[String]| manufacture_toolpath::edge_chains(st, &setup.part_bodies, &frame, edges, side, None);
    let walk = |segs: &[Seg2], area: &Region2, left: f64, off: f64| Walk {
        segs: segs.to_vec(),
        on: LoopShape { region: area.clone(), length: 0.0 },
        left,
        off,
        tip: None,
        top: 0.0,
    };
    let well = |ran: &Ran| ran.along_all && ran.as_near;
    // On the line no side is asked for, so every run is read here: which of them the original ran on.
    let lines = chains(Side::On, edges)?;
    if let Some((_, why)) = lines.left_out.first() {
        return Err(why.clone());
    }
    let mut on_line: Vec<&Vec<String>> = Vec::new();
    for (_, picks) in &lines.runs {
        let one = chains(Side::On, picks)?;
        let (Some(run), true) = (one.chains.first(), one.closed.is_empty() && one.closed_openings.is_empty()) else { continue };
        // Its middle on the line, seen from either side of it.
        if [1.0, -1.0]
            .into_iter()
            .map(|left| ran_beside(&[walk(&run.chain, &run.area, left, 0.0)], tool, cuts, &everywhere))
            .all(|r| r.is_ok_and(|r| well(&r)))
        {
            on_line.push(picks);
        }
    }
    let beside: Vec<String> = edges.iter().filter(|e| !on_line.iter().any(|picks| picks.contains(e))).cloned().collect();
    if beside.is_empty() {
        return Ok((Side::On, Vec::new()));
    }
    let mut side = Side::Outside;
    let mut read = chains(side, &beside)?;
    if let Some((_, why)) = read.left_out.first() {
        return Err(why.clone());
    }
    let off = tool.diameter / 2.0 + wall_stock;
    // The area is on a run's left.
    let of_runs = |read: &manufacture_toolpath::EdgeChains| -> Vec<Walk> {
        read.chains.iter().map(|c| walk(&c.chain, &c.area, if c.outside_area { -1.0 } else { 1.0 }, off)).collect()
    };
    let mut walks = of_runs(&read);
    for (areas, inside) in [(&read.closed, -1.0), (&read.closed_openings, 1.0)] {
        for area in areas {
            walks.push(walk(&area.outer.segs, area, turns(&area.outer.segs, step)? * inside, off));
        }
    }
    let ran = ran_beside(&walks, tool, cuts, &everywhere)?;
    if !well(&ran) {
        for w in &mut walks {
            w.left = -w.left;
        }
        let other = ran_beside(&walks, tool, cuts, &everywhere)?;
        if !well(&other) {
            return Err(if ran.along_all || other.along_all { FURTHER_OFF } else { ONLY_PART }.into());
        }
        // Over the flat beside them, which a contour set to Inside cuts. Lower it is in the part.
        let inside = over.then(|| chains(Side::Inside, &beside)).transpose()?.filter(|i| i.left_out.is_empty() && !i.chains.is_empty());
        let inside = inside.filter(|i| i.closed.is_empty() && i.closed_openings.is_empty());
        let as_original = |i: &manufacture_toolpath::EdgeChains| ran_beside(&of_runs(i), tool, cuts, &everywhere).is_ok_and(|r| well(&r));
        let Some(inside) = inside.filter(as_original) else {
            return Err("it cuts on the metal's side of its picked edges: a 2D Contour set to Inside does that, if it is what you want".into());
        };
        (side, read) = (Side::Inside, inside);
    }
    let mut furthest = 0.0_f64;
    for c in &read.chains {
        furthest = furthest.max(runs_on(setup, original, tool, cuts, c, off, stock)?);
    }
    if furthest > 0.0 {
        gaps.push(format!(
            "past the ends of its picked edges it runs on until it is out of the stock, up to {} further than the original did: look at what stands there",
            mm(furthest)
        ));
    }
    let sides = on_line.iter().filter_map(|picks| Some(LoopSide { edge: picks.first()?.clone(), side: Side::On })).collect();
    Ok((side, sides))
}

/// The corners of the setup's stock box `stock` (in its WCS), as the least and the most in the
/// operation's own plane.
fn stock_in(setup: &Setup, original: &Operation, (min, max): ([f64; 3], [f64; 3])) -> Result<([f64; 2], [f64; 2]), String> {
    let (wcs, frame) = (manufacture_toolpath::Frame::of_wcs(&setup.wcs)?, manufacture_toolpath::Frame::of_operation(&setup.wcs, original)?);
    let (mut lo, mut hi) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
    for corner in 0..8 {
        let p = frame.point_in(wcs.point_out(std::array::from_fn(|i| if corner & (1 << i) == 0 { min[i] } else { max[i] })));
        lo = std::array::from_fn(|i| lo[i].min(p[i]));
        hi = std::array::from_fn(|i| hi[i].max(p[i]));
    }
    Ok((lo, hi))
}

/// Where `seg` starts, or ends with `last`, and the unit way it runs there. `None` for a curve that
/// is neither a line nor an arc, or a line of no length.
fn end_of(seg: &Seg2, last: bool) -> Option<([f64; 2], [f64; 2])> {
    match seg {
        Seg2::Line { a, b } => {
            let (x, y) = (b.x - a.x, b.y - a.y);
            let l = (x * x + y * y).sqrt();
            let at = if last { b } else { a };
            (l > 0.0).then(|| ([at.x, at.y], [x / l, y / l]))
        }
        Seg2::Arc { center, radius, start, sweep } => {
            let angle = if last { start + sweep } else { *start };
            let (sin, cos) = (angle.det_sin(), angle.det_cos());
            Some(([center.x + radius * cos, center.y + radius * sin], [-sin * sweep.signum(), cos * sweep.signum()]))
        }
        _ => None,
    }
}

/// How far past the ends of the open run `c` the rebuilt tool cuts on through the stock box where
/// the original never came (mm, 0 for not at all). Read straight on until it is out of the
/// stock, or up to where the outline itself stands in its way: the toolpath may curve off sooner,
/// so this can say too much, never too little.
fn runs_on(
    setup: &Setup,
    original: &Operation,
    tool: &Tool,
    cuts: &CutPlaces,
    c: &solidcraft_cam_toolpath::open_chain::OpenChain,
    off: f64,
    stock: Option<([f64; 3], [f64; 3])>,
) -> Result<f64, String> {
    // No stock box: the toolpath says what it ran out of instead.
    let (Some(stock), Some(first), Some(last)) = (stock, c.chain.first(), c.chain.last()) else { return Ok(0.0) };
    let (from, to) = (end_of(first, false).ok_or(CURVES)?, end_of(last, true).ok_or(CURVES)?);
    let (lo, hi) = stock_in(setup, original, stock)?;
    let r = tool.diameter / 2.0;
    let step = tool.diameter / 8.0;
    let area = LoopShape { region: c.area.clone(), length: 0.0 };
    let side = if c.outside_area { -1.0 } else { 1.0 };
    let mut furthest = 0.0_f64;
    for ((at, t), way) in [(from, -1.0), (to, 1.0)] {
        let from = [at[0] - t[1] * off * side, at[1] + t[0] * off * side];
        let mut reached = 0.0;
        for i in 1..=AREA_PLACES as usize {
            let far = i as f64 * step;
            let q = [from[0] + t[0] * way * far, from[1] + t[1] * way * far];
            let outside = (0..2).any(|k| q[k] < lo[k] - r || q[k] > hi[k] + r);
            if outside || loop_near(&area, q).ok_or(CURVES)?.0 < off - SIDE_TOL {
                break;
            }
            if cuts.any_near(q, r + cuts.half_step, |_| true) {
                reached = far;
            }
            furthest = furthest.max(far - reached);
        }
    }
    Ok(if furthest > r { furthest } else { 0.0 })
}

/// Where the original drilled, in its frame: each cycle's hole or straight way down, and how low.
fn drilled_at(moves: &[Move]) -> Vec<P> {
    moves
        .iter()
        .filter_map(|m| match &m.kind {
            MoveKind::Rapid => None,
            MoveKind::Cycle { depth, .. } => Some([m.to[0], m.to[1], m.to[2] - depth]),
            _ => Some(m.to),
        })
        .collect()
}

/// Whether one of `drilled` is at the hole that starts at `start`, at least `depth` down it.
fn reached(drilled: &[P], start: P, depth: f64) -> bool {
    drilled.iter().any(|p| len([p[0] - start[0], p[1] - start[1], 0.0]) <= SIDE_TOL && p[2] <= start[2] - depth + MATCH_TOL)
}

/// `z`, or the height of the part's flat face square to the tool axis that it stands for.
fn on_face(st: &ModelState, setup: &Setup, original: &Operation, z: f64) -> f64 {
    let Ok(frame) = manufacture_toolpath::Frame::of_operation(&setup.wcs, original) else { return z };
    let bodies = setup.part_bodies.iter().filter_map(|name| st.body(name));
    let levels = bodies.flat_map(|b| {
        (0..b.body.face_count()).filter_map(|f| match true_shape::face_surface(&b.body, f) {
            Some(FaceSurface::Plane { point, .. }) if (frame.height(point) - z).abs() <= ON_FACE => {
                let plane = frame.plane_at(frame.height(point)).ok()?;
                let on = Solidcore.planar_faces_on(&b.body, &plane, resolve::ON_PLANE).ok()?;
                on.iter().any(|on| on.face == f).then(|| frame.height(point))
            }
            _ => None,
        })
    });
    levels.min_by(|a, b| (a - z).abs().total_cmp(&(b - z).abs())).unwrap_or(z)
}

/// The heights of `passes` as references to what each was measured from in the source, where that
/// reads the same here: each still gives exactly the number it had. One that doesn't stays that
/// number, and a gap line names it. `None`: all four are plain numbers.
fn height_refs(st: &ModelState, setup: &Setup, original: &Operation, r: &Rebuild, passes: &Passes, gaps: &mut Vec<String>) -> Option<HeightRefs> {
    let source = [&r.heights_from.top, &r.heights_from.bottom, &r.heights_from.clearance, &r.heights_from.retract].map(Option::as_ref);
    // A clearance measured from the retract is measured from what that is measured from.
    let base = |mut i: usize| -> Option<(&HeightSource, HeightLevel, f64)> {
        let mut offset = 0.0;
        for _ in 0..source.len() {
            let h = source[i]?;
            offset += h.offset;
            i = match h.from {
                HeightLevel::Bottom => 1,
                HeightLevel::Clearance => 2,
                HeightLevel::Retract => 3,
                from => return Some((h, from, offset)),
            };
        }
        None
    };
    let based: [_; 4] = std::array::from_fn(base);
    let from = based.map(|b| match b {
        Some((_, HeightLevel::StockTop, _)) => HeightFrom::StockTop,
        Some((_, HeightLevel::StockBottom, _)) => HeightFrom::StockBottom,
        Some((_, HeightLevel::ModelTop, _)) => HeightFrom::ModelTop,
        Some((_, HeightLevel::ModelBottom, _)) => HeightFrom::ModelBottom,
        Some((_, HeightLevel::Top, _)) => HeightFrom::Top,
        Some((h, HeightLevel::Pick, _)) if !h.face.is_empty() => {
            match match_faces(st, &setup.part_bodies, std::slice::from_ref(&h.face)).0.as_slice() {
                [face] => HeightFrom::Face { face: face.clone() },
                _ => HeightFrom::Absolute,
            }
        }
        // A contour's or a hole's own height, and a picked point, are no level Millmold measures from.
        _ => HeightFrom::Absolute,
    });
    let last = ResolvedHeights { top: passes.top, bottom: passes.bottom, clearance: passes.clearance_height, retract: passes.retract_height };
    let mut refs = manufacture_heights::measured_from(st, setup, original, from, last);
    let given = [r.heights.top, r.heights.bottom, r.heights.clearance, r.heights.retract];
    let heights = [
        ("top", &mut refs.top, last.top),
        ("bottom", &mut refs.bottom, last.bottom),
        ("clearance height", &mut refs.clearance, last.clearance),
        ("retract height", &mut refs.retract, last.retract),
    ];
    for (i, (what, h, z)) in heights.into_iter().enumerate() {
        let Some((_, level, offset)) = based[i] else {
            (h.from, h.offset) = (HeightFrom::Absolute, z);
            continue;
        };
        // The level read here has to be the source's own, or the height would follow another.
        if h.from != HeightFrom::Absolute && given[i].is_some() && (h.offset - offset).abs() <= MATCH_TOL {
            continue;
        }
        (h.from, h.offset) = (HeightFrom::Absolute, z);
        if level != HeightLevel::Origin {
            gaps.push(format!("its {what} is the number it had: what it was measured from isn't carried over"));
        }
    }
    let all = [&refs.top, &refs.bottom, &refs.clearance, &refs.retract];
    all.iter().any(|h| h.from != HeightFrom::Absolute).then_some(refs)
}

/// What an imported operation is rebuilt as.
pub(super) struct Rebuilt {
    pub kind: OperationKind,
    /// Its picks alone don't show that it cuts as its original does: it comes in switched off, and
    /// its original stays on until the two are compared.
    pub waits: bool,
    /// Its passes are cut both ways, as its original's were.
    pub both_ways: bool,
    /// Lines it follows that are no edge of the part: its strategy names this sketch as number 0.
    pub sketch: Option<NewSketch>,
    /// The lines of what did not carry over, the exporter's first.
    pub gaps: Vec<String>,
}

fn mm(v: f64) -> String {
    format!("{:.4} in", v / 25.4)
}

/// Rebuilds `original` (an imported locked operation of `setup`) from the exporter's block `r`:
/// the strategy, and the gaps. `moves` are the original's own, in its frame. `Err` says why it
/// stays a locked toolpath only. `stock` is the setup's stock box in its WCS. A rebuilt cut never
/// goes deeper than the original's, nor to a place the original kept off.
pub(super) fn rebuild(
    st: &ModelState,
    setup: &Setup,
    stock: Option<([f64; 3], [f64; 3])>,
    original: &Operation,
    tool: &Tool,
    moves: &[Move],
    r: &Rebuild,
) -> Result<Rebuilt, String> {
    let bodies = &setup.part_bodies;
    let mut gaps = r.gaps.clone();
    let mut defaults: Vec<&str> = Vec::new();
    // The original's cutting depth range, along its tool axis in its frame.
    let mut low = f64::INFINITY;
    let mut high = f64::NEG_INFINITY;
    for m in moves {
        let z = m.to[2];
        match &m.kind {
            MoveKind::Rapid => continue,
            MoveKind::Cycle { depth, .. } => low = low.min(z - depth),
            _ => low = low.min(z),
        }
        high = high.max(z);
    }
    // No moves at all (the source's toolpath was out of date): the block's own top and bottom
    // stand in for the original's depth range.
    if moves.is_empty() {
        match (r.heights.top, r.heights.bottom) {
            (Some(t), Some(b)) => (low, high) = (b, t),
            _ => return Err("its toolpath was out of date and the job gave no top and bottom to rebuild it from".into()),
        }
        if r.kind != RebuildKind::Drill {
            gaps.push(
                "whatever held it to part of the job in the other program (a picked area, a trimmed chain) is not known here: look at where it cuts"
                    .into(),
            );
        }
    }
    if !(low.is_finite() && high.is_finite()) {
        return Err("its original toolpath has no cutting moves to rebuild from".into());
    }
    if r.kind == RebuildKind::Chamfer2d {
        return chamfer(st, setup, original, tool, moves, r, gaps);
    }
    let top = r.heights.top.unwrap_or_else(|| {
        defaults.push("top");
        high
    });
    let bottom = r.heights.bottom.unwrap_or_else(|| {
        defaults.push("bottom");
        low
    });
    let [top, bottom] = [top, bottom].map(|z| on_face(st, setup, original, z));
    // The rebuilt cut must not go deeper than the original did (Verify Vera, #338): it stays the
    // imported toolpath then. One that stops short leaves metal, and says how much.
    // A 3D one stays on the part's faces, whatever its bottom, and a compare holds it to its original.
    if r.kind != RebuildKind::Drill && !r.kind.is_3d() {
        let floor = bottom + r.floor_stock.unwrap_or(0.0);
        if floor < low - MATCH_TOL {
            return Err(format!("it would cut {} below the original's deepest cut", mm(low - floor)));
        }
        if floor > low + MATCH_TOL {
            gaps.push(format!("it stops {} above the original's deepest cut, and leaves that much there", mm(floor - low)));
        }
    }
    // One of those may be switched on without a compare, so a bottom under the original's is said.
    if r.kind.is_3d() {
        let floor = bottom + r.floor_stock.unwrap_or(0.0);
        if floor < low - MATCH_TOL {
            gaps.push(format!("its bottom is {} below the original's deepest cut", mm(low - floor)));
        }
    }
    let d = tool.diameter;
    let preset = tool.presets.first();
    let mut take = |v: Option<f64>, what: &'static str, default: f64| {
        v.unwrap_or_else(|| {
            defaults.push(what);
            default
        })
    };
    let full_depth = (top - bottom).max(MATCH_TOL);
    let stepdown_default = match r.kind {
        // One full-depth pass for a contour or a face unless the tool says otherwise (George, 2026-12-07).
        // A contour's is left alone (0), so it is held to the flutes and never read as typed.
        RebuildKind::Contour2d => preset.and_then(|p| p.stepdown).unwrap_or(0.0),
        // One layer.
        RebuildKind::Flow3d | RebuildKind::Blend3d | RebuildKind::Parallel3d => full_depth,
        RebuildKind::Face | RebuildKind::Trace => preset.and_then(|p| p.stepdown).unwrap_or(full_depth),
        _ => preset.and_then(|p| p.stepdown).unwrap_or(d * 0.5),
    };
    let share = if r.kind == RebuildKind::Face { 0.7 } else { 0.4 };
    let load = preset.and_then(|p| p.stepover).unwrap_or(d * share);
    let mut passes = Passes {
        top,
        bottom,
        stepdown: match r.kind {
            RebuildKind::Flow3d | RebuildKind::Blend3d | RebuildKind::Parallel3d => stepdown_default,
            RebuildKind::SteepShallow3d | RebuildKind::Contour3d if r.cusp.is_some() => r.stepdown.unwrap_or(stepdown_default),
            _ => take(r.stepdown, "step-down", stepdown_default),
        },
        stepover: match r.kind {
            // An adaptive's width of cut is its optimal load.
            RebuildKind::Adaptive2d | RebuildKind::Adaptive3d => load,
            // Spaced by its scallop height.
            RebuildKind::Flow3d | RebuildKind::Blend3d | RebuildKind::SteepShallow3d if r.cusp.is_some() => r.stepover.unwrap_or(load),
            // It steps down, not over.
            RebuildKind::Contour3d => r.stepover.unwrap_or(load),
            _ => take(r.stepover, "step-over", load),
        },
        radial_stock_to_leave: take(r.wall_stock, "wall stock to leave", 0.0),
        axial_stock_to_leave: take(r.floor_stock, "floor stock to leave", 0.0),
        // A default never sits below a height the job gave.
        clearance_height: take(r.heights.clearance, "clearance height", (top + CLEARANCE_ABOVE).max(r.heights.retract.unwrap_or(f64::NEG_INFINITY))),
        retract_height: take(r.heights.retract, "retract height", (top + RETRACT_ABOVE).min(r.heights.clearance.unwrap_or(f64::INFINITY))),
        // No ramp unless the source had one (George, 2026-12-08).
        ramp_angle: r.ramp_angle,
        lead_radius: d * 0.25,
        helix_diameter: None,
        // The 2.5D strategies refuse a set feed height until they are built for it, so it would
        // leave the rebuilt operation empty: it is left out and named. Without it the tool comes
        // down from the retract height at the plunge feed.
        feed_height: None,
        height_refs: None,
        leads: Some(Leads::for_tool(d)),
        // As the source ran it: it gives none.
        overlap: 0.0,
    };
    passes.height_refs = height_refs(st, setup, original, r, &passes, &mut gaps).map(Box::new);
    if let Some(f) = r.heights.feed_height {
        gaps.push(format!("its feed height ({} above the top) was left out: Millmold feeds down from the retract height", mm(f)));
    }
    if r.kind.is_3d() {
        let slopes = r.slope_limits && matches!(r.kind, RebuildKind::Flow3d | RebuildKind::Blend3d | RebuildKind::Adaptive3d);
        for (held, by) in [(slopes, "a range of slopes"), (r.layers, "several layers")] {
            if held {
                return Err(format!("it is held to {by} in the other program, which Millmold doesn't have for it yet"));
            }
        }
    }
    let mut both_ways = matches!(r.kind, RebuildKind::Adaptive2d | RebuildKind::Adaptive3d) && r.direction == Some(CutDirection::Both);
    match (r.kind, r.direction) {
        (RebuildKind::Contour2d, said) => {
            let way = match said {
                Some(way) => Some(way),
                None => cut_way(&manufacture_toolpath::Frame::of_operation(&setup.wcs, original)?, &r.edges, tool, moves),
            };
            match way {
                Some(CutDirection::Both) if open_ends(&r.edges) > 0 => {
                    both_ways = true;
                    gaps.push("it cut both ways: here the roughing passes along open edges do, and the rest climb".into());
                }
                Some(CutDirection::Both) => return Err("it cuts both ways round a closed loop, and Millmold's 2D Contour goes round one way".into()),
                Some(CutDirection::Conventional) => gaps.push(CLIMBS.into()),
                Some(CutDirection::Climb) | None => {}
            }
        }
        (RebuildKind::Adaptive2d | RebuildKind::Adaptive3d, None) => defaults.push("cutting one way"),
        (RebuildKind::Adaptive2d | RebuildKind::Adaptive3d | RebuildKind::Pocket2d, Some(CutDirection::Conventional)) => gaps.push(CLIMBS.into()),
        (RebuildKind::Pocket2d, Some(CutDirection::Both)) => gaps.push("it cut both ways: here every pass climbs".into()),
        _ => {}
    }
    let mut left_over = false;
    let mut sketch = None;
    let strategy = match r.kind {
        RebuildKind::Face => {
            let mut outline = Vec::new();
            if !moves.is_empty() {
                let levels = (low, bottom + passes.axial_stock_to_leave);
                if let Err(why) = faced_all_of(st, setup, original, tool, moves, levels, stock) {
                    outline = faced_inside(st, setup, original, tool, moves, levels, r)?.ok_or(why)?;
                }
            } else if !(r.faces.is_empty() && r.edges.is_empty()) {
                return Err("it was held to picked faces or edges, and with no toolpath to look at whether it stayed inside them isn't known".into());
            }
            let direction = faced_along(moves, low).unwrap_or_else(|| {
                defaults.push("pass direction");
                FaceDirection::default()
            });
            Strategy::Face { passes, ends: None, finish_depth: 0.0, direction, outline, boundary: None }
        }
        RebuildKind::Trace => {
            // It has no passes to the side.
            defaults.retain(|d| !["step-over", "wall stock to leave"].contains(d));
            let (strategy, drawn) = trace::trace(st, setup, original, tool, moves, &r.edges, passes, low)?;
            sketch = drawn;
            strategy
        }
        RebuildKind::Contour2d => {
            if r.edges.is_empty() {
                return Err("the job gave no picked edges for its contour".into());
            }
            let (edges, unmatched) = match_edges(st, bodies, &r.edges);
            if edges.is_empty() {
                return Err("none of its picked edges are on this model".into());
            }
            if unmatched > 0 {
                gaps.push(format!("{unmatched} of {} picked curves are not on this model", r.edges.len()));
            }
            let open_chain = open_ends(&r.edges) > 0;
            let wall_stock = passes.radial_stock_to_leave;
            // Never guessed: a wrong side cuts into the part (Verify Vera, #345).
            let (side, sides) = if open_chain {
                match (moves.is_empty(), r.side) {
                    (false, _) => {
                        let cuts = CutPlaces::of(moves, tool, Some(low))?;
                        let frame = manufacture_toolpath::Frame::of_operation(&setup.wcs, original)?;
                        let over = r.edges.iter().flat_map(samples).all(|p| frame.point_in(p)[2] <= low + MATCH_TOL);
                        open_contour(st, setup, original, tool, &edges, &cuts, wall_stock, over, stock, &mut gaps)?
                    }
                    (true, Some(side @ (Side::Outside | Side::On))) => (side, Vec::new()),
                    (true, _) => return Err("its picked edges are open, and with no toolpath to look at the side it cuts them on isn't known".into()),
                }
            } else {
                // Each loop's own side, as its toolpath shows it; else the job's for all of them.
                let shown = sides_from_moves(st, setup, original, &edges, moves, tool.diameter / 2.0 + wall_stock);
                let (side, sides, all) = match (shown, r.side) {
                    (Ok(shown), _) => {
                        let side = shown.first().map_or(Side::Outside, |(side, _)| *side);
                        let all: Vec<Side> = shown.iter().map(|(side, _)| *side).collect();
                        let others = shown.into_iter().filter(|(own, _)| *own != side);
                        (side, others.map(|(side, edge)| LoopSide { edge, side }).collect(), all)
                    }
                    (Err(_), Some(side)) => (side, Vec::new(), vec![side; edges.len()]),
                    (Err(why), None) => return Err(format!("the job did not say which side to cut, and {why}")),
                };
                if !moves.is_empty() {
                    let cuts = CutPlaces::of(moves, tool, Some(low))?;
                    ran_along_all(st, setup, original, tool, &edges, &cuts, &Beside::Wall { sides: &all, stock: wall_stock })?;
                }
                (side, sides)
            };
            defaults.push("leads");
            let stepovers = r.roughing_passes.unwrap_or(1);
            if !moves.is_empty() {
                let cuts = CutPlaces::of(moves, tool, Some(low))?;
                let across = f64::from(stepovers) * passes.stepover + f64::from(r.finish_passes.unwrap_or(0)) * r.finish_stepover.unwrap_or(0.0);
                cuts_elsewhere(&loops_of(st, setup, original, &edges)?, false, tool, &cuts, 2.0 * d + wall_stock.max(0.0) + across)?;
            }
            // One pass is cut its whole length either way.
            let full_passes = !r.take_stock.unwrap_or(stepovers == 1);
            if stepovers > 1 && r.take_stock.is_none() {
                gaps.push("the job doesn't say if its passes take the stock into account: each is cut its whole length".into());
            }
            Strategy::Contour2d {
                edges,
                passes,
                side,
                stepovers,
                finish_passes: r.finish_passes.unwrap_or(0),
                finish_stepover: r.finish_stepover.unwrap_or(0.0),
                spring_pass: r.repeat_finish,
                tabs: None,
                entry: None,
                open_chain,
                sides,
                full_passes,
                silhouette: None,
            }
        }
        RebuildKind::Pocket2d | RebuildKind::Adaptive2d => {
            let cuts = if moves.is_empty() { None } else { Some(CutPlaces::of(moves, tool, Some(low))?) };
            let (faces, from_outside, whole) = if r.faces.is_empty() && !r.edges.is_empty() {
                let (edges, unmatched) = match_edges(st, bodies, &r.edges);
                if edges.is_empty() {
                    return Err("none of its picked edges are on this model".into());
                }
                if unmatched > 0 {
                    gaps.push(format!("{unmatched} of {} picked curves are not on this model", r.edges.len()));
                }
                let cleared = loops_cleared(st, setup, original, tool, &edges, cuts.as_ref(), r.side, &passes, stock)?;
                if cleared.round && r.kind == RebuildKind::Pocket2d {
                    return Err("it clears the stock round its picked edges, and Millmold's 2D Pocket only clears inside them".into());
                }
                (cleared.picks, cleared.round, cleared.whole)
            } else {
                if r.faces.is_empty() {
                    return Err("the job gave no picked faces or edges for its pocket".into());
                }
                let (faces, on, unmatched) = match_faces(st, bodies, &r.faces);
                if faces.is_empty() {
                    return Err("none of its picked faces are on this model".into());
                }
                if unmatched > 0 {
                    gaps.push(format!("{unmatched} of {} picked faces are not all on this model", r.faces.len()));
                }
                let whole = match &cuts {
                    Some(cuts) => cleared_all_of(st, setup, original, tool, &on, cuts, passes.radial_stock_to_leave.max(0.0))?,
                    None => true,
                };
                (faces, false, whole)
            };
            // One that only cuts what is left never clears all of its area: whether that is all that
            // held it, a compare shows, against the stock the toolpaths before it leave.
            left_over = !whole && r.rest && r.kind == RebuildKind::Adaptive2d;
            if !whole && !left_over {
                let area = match (from_outside, r.faces.is_empty()) {
                    (true, _) => "the stock round its picked edges",
                    (_, true) => "the area inside its picked edges",
                    _ => "its picked floor",
                };
                return Err(format!("it clears only part of {area} (held to an area in the other program), and Millmold would clear all of it"));
            }
            if r.kind == RebuildKind::Adaptive2d {
                let optimal_load = r.optimal_load.unwrap_or_else(|| {
                    defaults.push("optimal load");
                    load
                });
                Strategy::Adaptive2d {
                    faces,
                    passes,
                    optimal_load,
                    from_outside,
                    heavy_bite: Default::default(),
                    rest: r.rest,
                    new_passes: false,
                    corner_to_leave: None,
                }
            } else {
                defaults.push("leads");
                Strategy::Pocket2d { faces, passes, rest: false }
            }
        }
        RebuildKind::Flow3d => {
            let (faces, _, unmatched) = match_faces(st, bodies, &r.faces);
            if faces.is_empty() {
                return Err(if r.faces.is_empty() {
                    "the job gave no picked faces for its flow"
                } else {
                    "none of its picked faces are on this model"
                }
                .into());
            }
            if unmatched > 0 {
                gaps.push(format!("{unmatched} of {} picked faces are not all on this model", r.faces.len()));
            }
            let frame = manufacture_toolpath::Frame::of_operation(&setup.wcs, original)?;
            let along = super::manufacture_surface::flow_lines(st, setup, &frame, &faces, d / 2.0, moves).unwrap_or_else(|| {
                gaps.push("which way its passes run can't be read from its original: they follow the faces' longer lines".into());
                FlowLines::Longer
            });
            let direction = r.direction.unwrap_or_else(|| {
                defaults.push("cut direction");
                Default::default()
            });
            Strategy::Flow3d {
                faces,
                passes,
                along,
                cusp: r.cusp,
                extension: r.extension.unwrap_or(0.0),
                tolerance: r.tolerance.unwrap_or_else(|| {
                    defaults.push("tolerance");
                    operation::finish_tolerance()
                }),
                surfaces: Vec::new(),
                direction,
            }
        }
        RebuildKind::Blend3d => {
            let (faces, _, unmatched) = match_faces(st, bodies, &r.faces);
            if faces.is_empty() {
                return Err(if r.faces.is_empty() {
                    "the job gave no picked faces for its blend"
                } else {
                    "none of its picked faces are on this model"
                }
                .into());
            }
            if unmatched > 0 {
                gaps.push(format!("{unmatched} of {} picked faces are not all on this model", r.faces.len()));
            }
            let curves = match r.curves.as_slice() {
                [] => {
                    gaps.push(
                        "its passes stepped in from the outline of its faces: here they go from one edge of the faces to the opposite one".into(),
                    );
                    None
                }
                [start, end] => {
                    let [start, end] = [start, end].map(|run| match_edges(st, bodies, run));
                    if start.1 + end.1 > 0 {
                        return Err("it runs between curves that are not edges of this model".into());
                    }
                    Some(BlendCurves { start: start.0, end: end.0 })
                }
                more => return Err(format!("it runs through {} picked curves, and Millmold's Blend runs from one to another", more.len())),
            };
            if let (Some(at_tip), None) = (r.stepover, r.cusp) {
                match r.stepover_at {
                    Some(StepoverAt::Face) => {}
                    Some(StepoverAt::Tip) => {
                        let frame = manufacture_toolpath::Frame::of_operation(&setup.wcs, original)?;
                        match super::manufacture_surface::face_for_tip(st, setup, &frame, &faces, tool, moves) {
                            Some(k) => {
                                passes.stepover = at_tip * k;
                                if (passes.stepover - at_tip).abs() > MATCH_TOL {
                                    gaps.push(format!(
                                        "its step-over of {} was measured at the tool's tip: here it is {} on the faces, for as many passes",
                                        mm(at_tip),
                                        mm(passes.stepover)
                                    ));
                                }
                            }
                            None => gaps.push("its step-over was measured at the tool's tip: here the same number is measured on the faces".into()),
                        }
                    }
                    None => {
                        gaps.push("the job doesn't say if its step-over is measured at the tool's tip or on the faces: on the faces was taken".into())
                    }
                }
            }
            let direction = r.direction.unwrap_or_else(|| {
                defaults.push("cut direction");
                Default::default()
            });
            Strategy::Blend3d {
                faces,
                passes,
                extension: r.extension.unwrap_or(0.0),
                curves,
                order: Default::default(),
                turned: false,
                cusp: r.cusp,
                tolerance: r.tolerance.unwrap_or_else(|| {
                    defaults.push("tolerance");
                    operation::finish_tolerance()
                }),
                surfaces: Vec::new(),
                direction,
            }
        }
        RebuildKind::Adaptive3d => {
            let frame = manufacture_toolpath::Frame::of_operation(&setup.wcs, original)?;
            let tolerance = r.tolerance.unwrap_or_else(|| {
                defaults.push("tolerance");
                operation::rough_tolerance()
            });
            let boundary = match &r.boundary {
                Some(b) => {
                    if b.contact {
                        gaps.push(format!(
                            "its boundary limits where the tool touches the part, which Millmold doesn't have yet: here the tool's center goes up to {} past it",
                            mm(d / 2.0)
                        ));
                    }
                    boundary_of(&frame, b, d / 2.0, tolerance)?
                }
                None => {
                    defaults.push("boundary");
                    Boundary3d::Stock
                }
            };
            let (faces, surfaces) = surface_groups(st, bodies, r, &mut gaps)?;
            Strategy::Adaptive3d {
                faces,
                passes,
                optimal_load: r.optimal_load.unwrap_or_else(|| {
                    defaults.push("optimal load");
                    load
                }),
                tolerance,
                boundary,
                surfaces,
                rest: r.rest,
                fine_stepdown: r.fine_stepdown,
                flats: r.flats,
                new_passes: false,
                between_passes: Default::default(),
                corner_to_leave: None,
                past_part: None,
                cap_openings: None,
                cover_undrilled: false,
            }
        }
        RebuildKind::Parallel3d | RebuildKind::SteepShallow3d | RebuildKind::Contour3d => {
            let frame = manufacture_toolpath::Frame::of_operation(&setup.wcs, original)?;
            let tolerance = r.tolerance.unwrap_or_else(|| {
                defaults.push("tolerance");
                operation::finish_tolerance()
            });
            let (boundary, boundary_by) = match &r.boundary {
                Some(b) if b.contact => {
                    if b.tool != BoundaryTool::Center {
                        gaps.push(
                            "its boundary holds where the tool touches the part: that it also kept the tool to one side of it was left out".into(),
                        );
                    }
                    let touched = Boundary { contact: false, tool: BoundaryTool::Center, ..b.clone() };
                    (boundary_of(&frame, &touched, d / 2.0, tolerance)?, BoundaryBy::Contact)
                }
                Some(b) => (boundary_of(&frame, b, d / 2.0, tolerance)?, BoundaryBy::Center),
                None => {
                    defaults.push("boundary");
                    (Boundary3d::Stock, BoundaryBy::Center)
                }
            };
            let (faces, surfaces) = surface_groups(st, bodies, r, &mut gaps)?;
            let direction = r.direction.unwrap_or_else(|| {
                defaults.push("cut direction");
                Default::default()
            });
            let [slope_from, slope_to] = r.slopes;
            if r.kind == RebuildKind::Parallel3d && r.cusp.is_some() {
                gaps.push("its rows were set by the ridge height they leave, and Millmold's Parallel goes by step-over: check it".into());
            }
            if r.kind == RebuildKind::SteepShallow3d && r.angle.is_none() {
                defaults.push("straight shallow rows and their angle");
            }
            match r.kind {
                RebuildKind::Parallel3d => Strategy::Parallel3d {
                    faces,
                    passes,
                    angle: r.angle.or_else(|| rows_along(moves)).unwrap_or_else(|| {
                        defaults.push("pass angle");
                        0.0
                    }),
                    tolerance,
                    boundary,
                    boundary_by,
                    slope_from,
                    slope_to,
                    surfaces,
                    direction,
                    cap_openings: None,
                    cover_undrilled: false,
                },
                RebuildKind::Contour3d => Strategy::Contour3d {
                    faces,
                    passes,
                    tolerance,
                    boundary,
                    boundary_by,
                    slope_to,
                    surfaces,
                    direction,
                    slope: slope_from,
                    cusp: r.cusp,
                    spiral: r.spiral,
                    past_part: None,
                },
                _ => Strategy::SteepShallow3d {
                    faces,
                    passes,
                    slope: r.steep_angle.unwrap_or_else(|| {
                        defaults.push("steep angle");
                        operation::steep_slope()
                    }),
                    tolerance,
                    boundary,
                    boundary_by,
                    slope_from,
                    slope_to,
                    shallow_passes: Default::default(),
                    surfaces,
                    direction,
                    cusp: r.cusp,
                    overlap: None,
                    shallow_angle: r.angle,
                    edge_band: 0.0,
                    cap_openings: None,
                    cover_undrilled: false,
                    spiral: r.spiral,
                    past_part: None,
                },
            }
        }
        RebuildKind::Chamfer2d => return chamfer(st, setup, original, tool, moves, r, gaps),
        RebuildKind::Drill => {
            if r.holes.is_empty() {
                return Err("the job gave no holes for its drilling".into());
            }
            let cycle = r.cycle.unwrap_or_else(|| {
                defaults.push("cycle");
                DrillCycle::Drill { dwell_s: 0.0 }
            });
            let mut holes = Vec::new();
            let mut drilled = Vec::new();
            let mut missing = 0;
            let mut not_drilled = 0;
            let cycles = drilled_at(moves);
            let frame = manufacture_toolpath::Frame::of_operation(&setup.wcs, original)?;
            let picked: Vec<P> = r.holes.iter().map(|h| frame.point_in(h.at)).collect();
            let named = |at: P| picked.iter().any(|p| len([p[0] - at[0], p[1] - at[1], 0.0]) <= SIDE_TOL);
            if moves.iter().any(|m| matches!(m.kind, MoveKind::Cycle { .. }) && !named(m.to)) {
                return Err(ELSEWHERE.into());
            }
            for h in &r.holes {
                // One the original never drilled, or not as deep, is not drilled here either.
                if !moves.is_empty() && !reached(&cycles, frame.point_in(h.at), h.depth) {
                    not_drilled += 1;
                    let at = frame.point_in(h.at);
                    gaps.push(format!("the hole at X{} Y{} was left out: the original doesn't drill it that deep", mm(at[0]), mm(at[1])));
                    continue;
                }
                match match_hole(st, bodies, h, tool.diameter) {
                    None => missing += 1,
                    Some((name, radius)) => {
                        if let Some(dia) = h.diameter
                            && (dia - 2.0 * radius).abs() > MATCH_TOL
                        {
                            gaps.push(format!("the hole {name} is {} across here, {} in the job", mm(2.0 * radius), mm(dia)));
                        }
                        // A drill must fit its hole (Verify Vera, #338); a boring bar or tap need not.
                        let drilling = matches!(cycle, DrillCycle::Drill { .. } | DrillCycle::Peck { .. } | DrillCycle::ChipBreak { .. });
                        if drilling && tool.kind == ToolKind::Drill && (tool.diameter - 2.0 * radius).abs() > DRILL_FIT {
                            gaps.push(format!("the {} drill does not fit the hole {name}, {} across", mm(tool.diameter), mm(2.0 * radius)));
                        }
                        drilled.push((name.clone(), h));
                        if !holes.contains(&name) {
                            holes.push(name);
                        }
                    }
                }
            }
            if holes.is_empty() {
                let why = if not_drilled > 0 {
                    "its original drills none of its picked holes as deep as the job says"
                } else {
                    "none of its holes are on this model"
                };
                return Err(why.into());
            }
            if missing > 0 {
                gaps.push(format!("{missing} of {} holes are not on this model", r.holes.len()));
            }
            // A tap's feed is its speed times its pitch, or it strips the thread (Verify Vera, #338).
            if let DrillCycle::Tap { .. } = cycle {
                match tool.thread_pitch {
                    Some(pitch) if (original.cutting_feed - original.spindle_rpm * pitch).abs() <= 1e-3 * original.cutting_feed.max(1.0) => {}
                    Some(pitch) => gaps.push(format!(
                        "the tapping feed {}/min is not the speed times the tap's pitch ({}/min)",
                        mm(original.cutting_feed),
                        mm(original.spindle_rpm * pitch)
                    )),
                    None => gaps.push("the tap has no pitch, so its feed can't be checked".into()),
                }
            }
            if r.same_diameter {
                gaps.push(
                    "its holes were picked by their diameter: here each is picked by itself, so a hole added to the part later is not drilled".into(),
                );
            }
            let chamfer = chamfered(st, setup, original, tool, cycle, &drilled, &mut gaps)?;
            let (tip_through, break_through) = match chamfer {
                Some(_) => (false, 0.0),
                None => through(cycle, tool, past_the_floor(st, setup, original, &drilled, &mut gaps)?),
            };
            // A drill has no heights, step-downs or stock to leave: only the cycle can be a default.
            defaults.retain(|d| *d == "cycle");
            Strategy::Drill { holes, cycle, chamfer, tip_through, break_through, through_only: false, to_stock_bottom: false, bottom_face: None, feed_height: None, top: None }
        }
    };
    let waits = left_over || (r.kind.is_3d() && !moves.is_empty());
    Ok(Rebuilt { waits, both_ways, sketch, ..finish(original, strategy, gaps, &defaults)? })
}

/// The faces a 3D operation was picked to cut, and those it treats their own way.
fn surface_groups(st: &ModelState, bodies: &[String], r: &Rebuild, gaps: &mut Vec<String>) -> Result<(Vec<String>, Vec<SurfaceGroup>), String> {
    let (mut faces, mut surfaces) = (Vec::new(), Vec::new());
    for group in &r.surfaces {
        let off = group.wall_clearance.max(group.floor_clearance);
        let (mut found, _, unmatched) = match_faces(st, bodies, &group.faces);
        if unmatched > 0 {
            gaps.push(format!("{unmatched} of {} faces picked to cut or keep off are not all on this model", group.faces.len()));
        }
        // A face in two groups stays in the first.
        found.retain(|f| !faces.contains(f) && !surfaces.iter().any(|g: &SurfaceGroup| g.faces.contains(f)));
        match group.mode {
            SurfaceMode::Machine if !group.whole_model && found.is_empty() => {
                return Err("none of the faces it was picked to cut are on this model".into());
            }
            SurfaceMode::Machine => faces.extend(found),
            SurfaceMode::Avoid if !found.is_empty() => {
                surfaces.push(SurfaceGroup { faces: found, role: SurfaceRole::Avoid { clearance: off } });
                continue;
            }
            SurfaceMode::Avoid | SurfaceMode::Fixtures => {}
        }
        if off > 0.0 {
            let what = if group.mode == SurfaceMode::Fixtures { "the fixtures" } else { "the part" };
            gaps.push(format!("the {} it keeps clear of {what} was left out", mm(off)));
        }
    }
    Ok((faces, surfaces))
}

/// The way most of the feed moves run seen along the tool, radians from +X in [0, pi); `None` when
/// no one way has more than half of them.
fn rows_along(moves: &[Move]) -> Option<f64> {
    use std::f64::consts::PI;
    /// One slot a degree, and this many beside it count as the same way.
    const SLOTS: usize = 180;
    const NEAR: usize = 2;
    let mut slots = vec![[0.0f64; 2]; SLOTS];
    let mut whole = 0.0;
    for w in moves.windows(2).filter(|w| !matches!(w[1].kind, MoveKind::Rapid)) {
        let (dx, dy) = (w[1].to[0] - w[0].to[0], w[1].to[1] - w[0].to[1]);
        let run = dx.det_hypot(dy);
        if !run.is_finite() || run < MATCH_TOL {
            continue;
        }
        whole += run;
        let way = dy.det_atan2(dx).rem_euclid(PI);
        if let Some(slot) = slots.get_mut((way / PI * SLOTS as f64) as usize % SLOTS) {
            // The way doubled, so one that wraps past half a turn is still beside its neighbours.
            *slot = [slot[0] + run * (2.0 * way).det_cos(), slot[1] + run * (2.0 * way).det_sin()];
        }
    }
    let about = |i: usize| {
        (0..=2 * NEAR).fold([0.0; 2], |sum, k| {
            let s = slots[(i + SLOTS + k - NEAR) % SLOTS];
            [sum[0] + s[0], sum[1] + s[1]]
        })
    };
    let size = |v: &[f64; 2]| v[0].det_hypot(v[1]);
    let best = (0..SLOTS).map(about).max_by(|a, b| size(a).total_cmp(&size(b)))?;
    (size(&best) > 0.5 * whole).then(|| (0.5 * best[1].det_atan2(best[0])).rem_euclid(PI))
}

/// The rebuilt operation in `original`'s frame, with the defaults it took named once.
fn finish(original: &Operation, strategy: Strategy, mut gaps: Vec<String>, defaults: &[&str]) -> Result<Rebuilt, String> {
    if !defaults.is_empty() {
        gaps.push(format!("Millmold's default was used for: {}", defaults.join(", ")));
    }
    let kind = match &original.kind {
        OperationKind::ThreeAxis(_) => OperationKind::ThreeAxis(strategy),
        OperationKind::Positional { origin, x_axis, z_axis, .. } => {
            OperationKind::Positional { origin: *origin, x_axis: *x_axis, z_axis: *z_axis, strategy }
        }
        OperationKind::MultiAxis(_) => return Err("a multi-axis toolpath is not rebuilt yet".into()),
    };
    Ok(Rebuilt { kind, gaps, waits: false, both_ways: false, sketch: None })
}

/// A chamfer on the picked edges. It takes no passes: its depth comes from its width, its tip
/// offset and the tool's tip angle, from the top of the edges it is on, so the job's heights
/// and step-downs don't apply. The cut is compared with the original's like any other.
fn chamfer(
    st: &ModelState,
    setup: &Setup,
    original: &Operation,
    tool: &Tool,
    moves: &[Move],
    r: &Rebuild,
    mut gaps: Vec<String>,
) -> Result<Rebuilt, String> {
    let Some(width) = r.chamfer_width else {
        return Err("the job gave no chamfer width".into());
    };
    // Only a pointed tool cuts a chamfer of a known width.
    if !tool.tip_angle.is_some_and(|a| a > 0.0 && a < std::f64::consts::PI) {
        return Err("its tool has no tip angle, so it can't cut a chamfer".into());
    }
    if r.edges.is_empty() {
        return Err("the job gave no picked edges for its chamfer".into());
    }
    let (edges, unmatched) = match_edges(st, &setup.part_bodies, &r.edges);
    if edges.is_empty() {
        return Err("none of its picked edges are on this model".into());
    }
    if unmatched > 0 {
        gaps.push(format!("{unmatched} of {} picked curves are not on this model", r.edges.len()));
    }
    let open_chain = open_ends(&r.edges) > 0;
    let mut defaults = vec!["leads"];
    let tip_offset = r.tip_offset.unwrap_or_else(|| {
        defaults.push("tip offset");
        TIP_OFFSET
    });
    // Its edges may lie at different heights, so every feed move is read, each against the edge it
    // runs beside.
    if !moves.is_empty() {
        let cuts = CutPlaces::of(moves, tool, None)?;
        let chain = open_chain.then_some(r.edges.as_slice());
        ran_along_all(st, setup, original, tool, &edges, &cuts, &Beside::Edge { width, tip_offset, chain })?;
        cuts_elsewhere(&loops_of(st, setup, original, &edges)?, false, tool, &cuts, 2.0 * tool.diameter + width)?;
    }
    let strategy = Strategy::Chamfer2d {
        edges,
        width,
        tip_offset,
        profile: EdgeProfile::Chamfer,
        cusp: DEFAULT_CHAMFER_CUSP,
        leads: Some(Leads::for_tool(tool.diameter)),
        // The job's width is what is cut past a chamfer already modelled, as this field's is.
        past_model: true,
        // An open chain is chamfered only where it was picked, never all round its loop.
        open_chain,
    };
    finish(original, strategy, gaps, &defaults)
}
