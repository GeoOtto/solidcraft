//! Rebuilding an imported operation as a live one (plan `cam-plan/Plan - Rebuilt SurfCAM
//! operations (2026-12-09).md`, step B1): the exporter's neutral `rebuild` block
//! ([`solidcraft_cam_import::Rebuild`]) becomes one of our 2.5D strategies, its picks found on
//! the design's exact edges, faces and holes.
//!
//! A pick is named only when the exported geometry lies on the design's own exact geometry within
//! [`MATCH_TOL`], never by nearness on a mesh. What does not match, and every setting that takes
//! Millmold's default, becomes a gap line (a red finding on the toolpath). An operation nothing
//! it was picked on matches stays a locked toolpath only, with the reason in the report.

use cad_geom::det::DetMath;
use solidcraft_cam_import::{PickCurve, PickHole, Rebuild, RebuildKind};
use solidcraft_doc::ModelState;
use solidcraft_doc::manufacture::model::{
    DEFAULT_CHAMFER_CUSP, DrillCycle, EdgeProfile, Leads, Move, MoveKind, Operation, OperationKind, Passes, Setup, Side, Stock, Strategy, Tool,
    ToolKind,
};
use solidcraft_kernel::{FaceSurface, Solidcore};
use solidcraft_kernel_api::regions::{RegionPlace, Regions};
use solidcraft_kernel_api::{Region2, Seg2, Vec2, Vec3};

use super::manufacture_toolpath::{self, format_geometry_ref};
use super::manufacture_true_shape as true_shape;

/// How far exported geometry may be from the design's and still be the same, mm (0.0005 in).
pub(super) const MATCH_TOL: f64 = 0.0127;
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
    let s = dot(cross(a, b), normal).det_atan2(dot(a, b));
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
                    add(center, add(mul(a, t.det_cos()), mul(b, t.det_sin())))
                })
                .collect()
        }
    }
}

/// Exact distance from `p` to a picked curve.
fn distance(p: P, c: &PickCurve) -> f64 {
    match *c {
        PickCurve::Line { from, to } => {
            let d = sub(to, from);
            let t = (dot(sub(p, from), d) / dot(d, d)).clamp(0.0, 1.0);
            len(sub(p, add(from, mul(d, t))))
        }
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
            if at <= sweep(from, to, center, normal) + 1e-12 { ((len(flat) - r).det_powi(2) + h * h).sqrt().min(ends) } else { ends }
        }
    }
}

/// How many ends of the picked curves meet no other end (within [`MATCH_TOL`]): an open chain
/// has two, a closed loop none. A curve that closes on itself (a full circle) meets itself. A
/// curve listed twice, either way round, counts once, so it never closes a chain by itself.
pub(super) fn open_ends(picks: &[PickCurve]) -> usize {
    let mut once: Vec<(&PickCurve, Vec<P>)> = Vec::new();
    for c in picks {
        let at = samples(c);
        let near = |(a, b): (&P, &P)| len(sub(*a, *b)) <= MATCH_TOL;
        let same = |o: &[P]| o.len() == at.len() && (o.iter().zip(&at).all(near) || o.iter().rev().zip(&at).all(near));
        if !once.iter().any(|(_, o)| same(o)) {
            once.push((c, at));
        }
    }
    let ends: Vec<P> = once
        .iter()
        .flat_map(|(c, _)| match **c {
            PickCurve::Line { from, to } | PickCurve::Arc { from, to, .. } => [from, to],
        })
        .collect();
    // An end is open when an odd number of ends (itself among them) sit on it.
    ends.iter().filter(|e| ends.iter().filter(|o| len(sub(**e, **o)) <= MATCH_TOL).count() % 2 == 1).count()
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
            Some((((p[0] - qx).det_powi(2) + (p[1] - qy).det_powi(2)).sqrt(), t * l2.sqrt()))
        }
        Seg2::Arc { center, radius, start, sweep } => {
            let (vx, vy) = (p[0] - center.x, p[1] - center.y);
            let ang = vy.det_atan2(vx);
            // How far round from the start, in the arc's own direction.
            let turn = |a: f64| {
                let d = (a - start) * sweep.signum();
                d.rem_euclid(std::f64::consts::TAU)
            };
            let along = turn(ang);
            let r = (vx * vx + vy * vy).sqrt();
            let end = |t: f64| {
                let a = start + t * sweep;
                ((p[0] - center.x - radius * a.det_cos()).det_powi(2) + (p[1] - center.y - radius * a.det_sin()).det_powi(2)).sqrt()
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
        Seg2::Line { a, b } => Some(((b.x - a.x).det_powi(2) + (b.y - a.y).det_powi(2)).sqrt()),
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

/// Cutting points of the original, in its frame's XY, about `step` mm apart along each feed move.
fn cutting_points(moves: &[Move], step: f64) -> Vec<[f64; 2]> {
    const MAX_POINTS: usize = 50_000;
    let mut out = Vec::new();
    let mut last: Option<P> = None;
    for m in moves {
        let to = m.to;
        if let Some(from) = last {
            match m.kind {
                MoveKind::Linear => {
                    let n = ((len(sub(to, from)) / step).ceil() as usize).clamp(1, 10_000);
                    out.extend((1..=n).map(|i| {
                        let q = add(from, mul(sub(to, from), i as f64 / n as f64));
                        [q[0], q[1]]
                    }));
                }
                MoveKind::Arc { center, normal, ccw } if normal[2].abs() > 1.0 - 1e-9 => {
                    let (a0, a1) = ((from[1] - center[1]).det_atan2(from[0] - center[0]), (to[1] - center[1]).det_atan2(to[0] - center[0]));
                    let turn = if (normal[2] > 0.0) == ccw { 1.0 } else { -1.0 };
                    let mut sweep = ((a1 - a0) * turn).rem_euclid(std::f64::consts::TAU);
                    if sweep < 1e-12 {
                        sweep = std::f64::consts::TAU;
                    }
                    let r = len(sub([from[0], from[1], 0.0], [center[0], center[1], 0.0]));
                    let n = ((r * sweep / step).ceil() as usize).clamp(1, 10_000);
                    out.extend((1..=n).map(|i| {
                        let a = a0 + turn * sweep * i as f64 / n as f64;
                        [center[0] + r * a.det_cos(), center[1] + r * a.det_sin()]
                    }));
                }
                MoveKind::Arc { .. } => out.push([to[0], to[1]]),
                _ => {}
            }
        }
        last = Some(to);
        if out.len() > MAX_POINTS {
            break;
        }
    }
    out
}

/// Which side of the loops of `edges` the original cut on, read from its own cutting moves
/// (Verify Vera, #345: a side is never guessed). The loops are the ones the engine itself cuts
/// ([`manufacture_toolpath::edge_loops`]): each closed, level and judged on its own, exactly. A
/// cutting point counts for a loop when it runs `offset` (the tool radius plus the wall stock) off
/// that loop in the plane square to the tool axis; it is then inside or outside that loop. Each
/// loop needs at least [`SIDE_MIN_POINTS`] such points, spread over at least half its length, all
/// on one side, and every loop the same side. Otherwise `Err` says why.
fn side_from_moves(
    st: &ModelState,
    setup: &Setup,
    original: &Operation,
    edges: &[String],
    moves: &[Move],
    offset: f64,
) -> Result<Side, &'static str> {
    let frame = manufacture_toolpath::Frame::of_operation(&setup.wcs, original).map_err(|_| "its work plane can't be read")?;
    let found =
        manufacture_toolpath::edge_loops(st, &setup.part_bodies, &frame, edges, true).map_err(|_| "its picked edges don't close into level loops")?;
    // An edge whose loop doesn't close is a finding to a contour; here every loop must close.
    if !found.findings.is_empty() {
        return Err("its picked edges don't close into level loops");
    }
    let regions: Vec<_> = found.loops.into_iter().map(|(r, _, _)| r).collect();
    let mut loops = Vec::new();
    for region in regions {
        let length = region.outer.segs.iter().map(seg_length).sum::<Option<f64>>().ok_or("its loops hold curves this check can't measure yet")?;
        loops.push(LoopShape { region, length });
    }
    let total: f64 = loops.iter().map(|l| l.length).sum();
    if loops.is_empty() || !(total > 0.0) {
        return Err("its picked edges don't close into level loops");
    }
    let points = cutting_points(moves, (total / 512.0).max(0.05));
    let mut side: Option<Side> = None;
    for l in &loops {
        let mut bins = [false; SIDE_BINS];
        let mut count = 0;
        for p in &points {
            let (d, along) = loop_near(l, *p).ok_or("its loops hold curves this check can't measure yet")?;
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
    }
    side.ok_or("its toolpath does not run along its picked edges")
}

/// The design faces the picked faces' samples lie on, and how many picked faces have a sample on
/// none of them. A face is picked when a sample lies on it alone; a sample on an edge between
/// faces counts for each of them but picks none (Verify Vera, #338).
fn match_faces(st: &ModelState, bodies: &[String], picks: &[Vec<P>]) -> (Vec<String>, usize) {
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
        .into_iter()
        .filter_map(|(name, f)| {
            let b = st.body(&name)?;
            let names = solidcraft_doc::naming::face_names(b);
            Some(format_geometry_ref(&name, names.get(f)?))
        })
        .collect();
    (refs, unmatched)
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
    if above > MATCH_TOL {
        gaps.push(format!(
            "it starts at the top of the hole it is matched to, {} below where the original starts (higher where stock is still standing over it)",
            mm(above)
        ));
    }
    Ok(most)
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
/// Places looked at across each side of the stock, at most.
const AREA_SAMPLES: f64 = 80.0;
/// Points the original's cuts are read at, at most.
const CUT_POINTS: f64 = 40_000.0;

/// Where the original cut, seen along its tool axis, to hold the rebuilt cut against: what
/// limited it in the other program (a picked area, a trimmed or partly cleared chain) is not
/// always in the job, and its own moves always show it.
struct CutPlaces {
    points: Vec<[f64; 2]>,
    /// Half the distance between two of `points`.
    half_step: f64,
}

impl CutPlaces {
    /// The feed moves of `moves`; with `floor`, only those running at that height, so that a way
    /// down or a higher pass never stands for the bottom's.
    fn of(moves: &[Move], tool: &Tool, floor: Option<f64>) -> CutPlaces {
        let mut kept = Vec::with_capacity(moves.len());
        let mut last: Option<P> = None;
        let mut total = 0.0;
        for m in moves {
            let at_floor = floor.is_none_or(|z| m.to[2] <= z + MATCH_TOL && last.is_some_and(|l| l[2] <= z + MATCH_TOL));
            let mut m = m.clone();
            if !at_floor {
                m.kind = MoveKind::Rapid;
            } else if let (Some(l), false) = (last, matches!(m.kind, MoveKind::Rapid)) {
                total += len(sub(m.to, l));
            }
            last = Some(m.to);
            kept.push(m);
        }
        // An arc is longer than its chord: at most a whole turn, so the count stays in bounds.
        let step = (tool.diameter / 8.0).max(total / CUT_POINTS).max(MATCH_TOL);
        CutPlaces { points: cutting_points(&kept, step), half_step: step / 2.0 }
    }

    /// Whether every one of `places` is within `reach` of a cut.
    fn reach_all(&self, places: impl IntoIterator<Item = [f64; 2]>, reach: f64) -> bool {
        let r2 = (reach + self.half_step).det_powi(2);
        places.into_iter().all(|q| self.points.iter().any(|p| (p[0] - q[0]).det_powi(2) + (p[1] - q[1]).det_powi(2) <= r2))
    }

    /// Whether some cut comes within `distance` of one of `places`, with room for how far along the
    /// path the point read can stand from the one nearest the place.
    fn come_within(&self, places: &[[f64; 2]], distance: f64) -> bool {
        let far = distance.max(0.0) + MATCH_TOL;
        let r2 = far.det_powi(2) + self.half_step.det_powi(2);
        places.iter().any(|q| self.points.iter().any(|p| (p[0] - q[0]).det_powi(2) + (p[1] - q[1]).det_powi(2) <= r2))
    }
}

/// Points about `step` mm apart along `seg`; `None` for a curve that can't be walked yet.
fn along(seg: &Seg2, step: f64) -> Option<Vec<[f64; 2]>> {
    let n = ((seg_length(seg)? / step).ceil() as usize).clamp(1, 2_000);
    let part = |i: usize| i as f64 / n as f64;
    match *seg {
        Seg2::Line { a, b } => Some((0..=n).map(|i| [a.x + (b.x - a.x) * part(i), a.y + (b.y - a.y) * part(i)]).collect()),
        Seg2::Arc { center, radius, start, sweep } => Some(
            (0..=n)
                .map(|i| {
                    let t = start + sweep * part(i);
                    [center.x + radius * t.det_cos(), center.y + radius * t.det_sin()]
                })
                .collect(),
        ),
        _ => None,
    }
}

/// `Err` unless the original faced all of the stock: Millmold's face takes the whole of it, so one
/// held to an area picked in the other program would cut into what stands beside that area.
fn faced_all_of(
    setup: &Setup,
    original: &Operation,
    tool: &Tool,
    moves: &[Move],
    low: f64,
    stock: Option<([f64; 3], [f64; 3])>,
) -> Result<(), String> {
    let (min, max) = stock.ok_or("its stock can't be measured, so what it faces can't be held against its original")?;
    let (wcs, frame) = (manufacture_toolpath::Frame::of_wcs(&setup.wcs)?, manufacture_toolpath::Frame::of_operation(&setup.wcs, original)?);
    let (mut lo, mut hi) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
    for corner in 0..8 {
        let p = frame.point_in(wcs.point_out(std::array::from_fn(|i| if corner & (1 << i) == 0 { min[i] } else { max[i] })));
        lo = std::array::from_fn(|i| lo[i].min(p[i]));
        hi = std::array::from_fn(|i| hi[i].max(p[i]));
    }
    // A round bar's corners are air.
    let round = match (&setup.stock, &original.kind) {
        (Stock::Cylinder { center, radius, .. } | Stock::Tube { center, outer_radius: radius, .. }, OperationKind::ThreeAxis(_)) => {
            Some(([center[0], center[1]], *radius))
        }
        _ => None,
    };
    let count = |i: usize| ((hi[i] - lo[i]) / (tool.diameter / 4.0)).ceil().clamp(1.0, AREA_SAMPLES) as usize;
    let (nx, ny) = (count(0), count(1));
    let places = (0..=nx)
        .flat_map(|i| (0..=ny).map(move |j| (i as f64 / nx as f64, j as f64 / ny as f64)))
        .map(|(u, v)| [lo[0] + (hi[0] - lo[0]) * u, lo[1] + (hi[1] - lo[1]) * v])
        .filter(|q| round.is_none_or(|(c, r)| (q[0] - c[0]).det_powi(2) + (q[1] - c[1]).det_powi(2) <= r * r));
    if CutPlaces::of(moves, tool, Some(low)).reach_all(places, tool.diameter * (0.5 + REACH_SLACK)) {
        Ok(())
    } else {
        Err("it faces only part of the stock (an area picked in the other program), and Millmold's Face would cut all of it, into what stands beside that area".into())
    }
}

/// `Err` unless the original cut along all of the loops Millmold cuts for `edges` (or, for an open
/// chain, along all of the picked `chain`). In a corner the tool's centre stands further off than
/// its radius: up to half again as far, which is a square corner and a little more.
///
/// `wall_stock` is what a wall cut leaves on its wall, `None` for a cut that makes no wall. A wall
/// cut whose original stayed further off than that at its bottom (a tapered wall) is an `Err` too:
/// Millmold's wall is straight down from the picked edges.
#[allow(clippy::too_many_arguments)]
fn ran_along_all(
    st: &ModelState,
    setup: &Setup,
    original: &Operation,
    tool: &Tool,
    edges: &[String],
    chain: Option<&[PickCurve]>,
    any_level: bool,
    cuts: &CutPlaces,
    wall_stock: Option<f64>,
) -> Result<(), String> {
    let frame = manufacture_toolpath::Frame::of_operation(&setup.wcs, original)?;
    let step = tool.diameter / 4.0;
    let mut places = Vec::new();
    if let Some(chain) = chain {
        for c in chain {
            let ends = samples(c);
            for w in ends.windows(2) {
                let n = ((len(sub(w[1], w[0])) / step).ceil() as usize).clamp(1, 2_000);
                places.extend((0..=n).map(|i| {
                    let q = frame.point_in(add(w[0], mul(sub(w[1], w[0]), i as f64 / n as f64)));
                    [q[0], q[1]]
                }));
            }
        }
    } else {
        let found = manufacture_toolpath::edge_loops(st, &setup.part_bodies, &frame, edges, any_level)?;
        if !found.findings.is_empty() || found.loops.is_empty() {
            return Err("its picked edges don't join into a closed loop here (a spline edge can't be used yet), so it would make no passes".into());
        }
        for (region, _, _) in &found.loops {
            for seg in &region.outer.segs {
                places.extend(along(seg, step).ok_or("its loops hold curves that can't be held against its original yet")?);
            }
        }
    }
    let reach = (tool.diameter / 2.0 + wall_stock.unwrap_or(0.0).max(0.0)) * 1.5 + tool.diameter * REACH_SLACK;
    let too_far = wall_stock.is_some_and(|left| !cuts.come_within(&places, tool.diameter / 2.0 + left));
    if cuts.reach_all(places, reach) {
        if too_far {
            return Err("at its bottom it stays further from the picked edges than Millmold would (a tapered wall, or an offset set in the other program), and Millmold would cut into what it left there".into());
        }
        Ok(())
    } else {
        Err("it runs along only part of its picked edges (trimmed in the other program), and Millmold would cut along all of them".into())
    }
}

/// What an imported operation is rebuilt as.
pub(super) struct Rebuilt {
    pub kind: OperationKind,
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
    // The rebuilt cut must not go deeper than the original did (Verify Vera, #338): it stays the
    // imported toolpath then. One that stops short leaves metal, and says how much.
    if r.kind != RebuildKind::Drill {
        let floor = bottom + r.floor_stock.unwrap_or(0.0);
        if floor < low - MATCH_TOL {
            return Err(format!("it would cut {} below the original's deepest cut", mm(low - floor)));
        }
        if floor > low + MATCH_TOL {
            gaps.push(format!("it stops {} above the original's deepest cut, and leaves that much there", mm(floor - low)));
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
        RebuildKind::Face => preset.and_then(|p| p.stepdown).unwrap_or(full_depth),
        _ => preset.and_then(|p| p.stepdown).unwrap_or(d * 0.5),
    };
    let share = if r.kind == RebuildKind::Face { 0.7 } else { 0.4 };
    let passes = Passes {
        top,
        bottom,
        stepdown: take(r.stepdown, "step-down", stepdown_default),
        stepover: take(r.stepover, "step-over", preset.and_then(|p| p.stepover).unwrap_or(d * share)),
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
    };
    if let Some(f) = r.heights.feed_height {
        gaps.push(format!("its feed height ({} above the top) was left out: Millmold feeds down from the retract height", mm(f)));
    }
    let strategy = match r.kind {
        RebuildKind::Face => {
            if !moves.is_empty() {
                faced_all_of(setup, original, tool, moves, low, stock)?;
            }
            Strategy::Face { passes, ends: None }
        }
        RebuildKind::Contour2d => {
            if r.edges.is_empty() {
                return Err("the job gave no picked edges for its contour".into());
            }
            // Millmold's 2D contour cuts whole loops: an open chain would be cut all the way
            // round (integrator, 2026-12-20). Kept as the imported toolpath until an open-chain
            // contour is built; never made a Trace, which has no radius offset.
            if open_ends(&r.edges) > 0 {
                return Err("its picked edges are an open chain, and an open-chain contour is not supported yet".into());
            }
            let (edges, unmatched) = match_edges(st, bodies, &r.edges);
            if edges.is_empty() {
                return Err("none of its picked edges are on this model".into());
            }
            if unmatched > 0 {
                gaps.push(format!("{unmatched} of {} picked curves are not on this model", r.edges.len()));
            }
            // Never guessed: a wrong side cuts into the part (Verify Vera, #345).
            let side = match r.side {
                Some(side) => side,
                None => {
                    let offset = tool.diameter / 2.0 + passes.radial_stock_to_leave;
                    side_from_moves(st, setup, original, &edges, moves, offset)
                        .map_err(|why| format!("the job did not say which side to cut, and {why}"))?
                }
            };
            if !moves.is_empty() {
                let cuts = CutPlaces::of(moves, tool, Some(low));
                ran_along_all(st, setup, original, tool, &edges, None, true, &cuts, Some(passes.radial_stock_to_leave))?;
            }
            defaults.push("leads");
            Strategy::Contour2d {
                edges,
                passes,
                side,
                stepovers: 1,
                finish_passes: 0,
                finish_stepover: 0.0,
                tabs: None,
                entry: None,
                open_chain: false,
            }
        }
        RebuildKind::Pocket2d => {
            if r.faces.is_empty() {
                return Err("the job gave no picked faces for its pocket".into());
            }
            let (faces, unmatched) = match_faces(st, bodies, &r.faces);
            if faces.is_empty() {
                return Err("none of its picked faces are on this model".into());
            }
            if unmatched > 0 {
                gaps.push(format!("{unmatched} of {} picked faces are not all on this model", r.faces.len()));
            }
            // The job's own points on each floor: a corner's stands further off, as along an edge.
            if !moves.is_empty() {
                let frame = manufacture_toolpath::Frame::of_operation(&setup.wcs, original)?;
                let places = r.faces.iter().flatten().map(|p| frame.point_in(*p)).map(|p| [p[0], p[1]]);
                let reach = (d / 2.0 + passes.radial_stock_to_leave.max(0.0)) * 1.5 + d * REACH_SLACK;
                if !CutPlaces::of(moves, tool, Some(low)).reach_all(places, reach) {
                    return Err(
                        "it clears only part of its picked floor (held to an area in the other program), and Millmold would clear all of it".into()
                    );
                }
            }
            defaults.push("leads");
            Strategy::Pocket2d { faces, passes, rest: false }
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
            for h in &r.holes {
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
                return Err("none of its holes are on this model".into());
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
            let (tip_through, break_through) = through(cycle, tool, past_the_floor(st, setup, original, &drilled, &mut gaps)?);
            // A drill has no heights, step-downs or stock to leave: only the cycle can be a default.
            defaults.retain(|d| *d == "cycle");
            Strategy::Drill { holes, cycle, chamfer: None, tip_through, break_through, to_stock_bottom: false, feed_height: None }
        }
    };
    finish(original, strategy, gaps, &defaults)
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
    Ok(Rebuilt { kind, gaps })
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
    // Its edges may lie at different heights, so every feed move counts.
    if !moves.is_empty() {
        let cuts = CutPlaces::of(moves, tool, None);
        ran_along_all(st, setup, original, tool, &edges, open_chain.then_some(r.edges.as_slice()), false, &cuts, None)?;
    }
    let mut defaults = vec!["leads"];
    let tip_offset = r.tip_offset.unwrap_or_else(|| {
        defaults.push("tip offset");
        TIP_OFFSET
    });
    // As a new chamfer: the width goes past a chamfer already in the model.
    let strategy = Strategy::Chamfer2d {
        edges,
        width,
        tip_offset,
        leads: Some(Leads::for_tool(tool.diameter)),
        profile: EdgeProfile::Chamfer,
        cusp: DEFAULT_CHAMFER_CUSP,
        past_model: true,
        // Edges that don't close are cut alone, never the whole loop they are on.
        open_chain,
    };
    finish(original, strategy, gaps, &defaults)
}
