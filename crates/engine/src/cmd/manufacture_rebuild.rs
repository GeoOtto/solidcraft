//! Rebuilding an imported operation as a live one (plan `cam-plan/Plan - Rebuilt SurfCAM
//! operations (2026-12-09).md`, step B1): the exporter's neutral `rebuild` block
//! ([`solidcraft_cam_import::Rebuild`]) becomes one of our 2.5D strategies, its picks found on
//! the design's exact edges, faces and holes.
//!
//! A pick is named only when the exported geometry lies on the design's own exact geometry within
//! [`MATCH_TOL`], never by nearness on a mesh. What does not match, and every setting that takes
//! Millmold's default, becomes a gap line (a red finding on the toolpath). An operation nothing
//! it was picked on matches stays a locked toolpath only, with the reason in the report.

use solidcraft_cam_import::{PickCurve, PickHole, Rebuild, RebuildKind};
use solidcraft_doc::ModelState;
use solidcraft_doc::manufacture::model::{DrillCycle, Leads, Move, MoveKind, Operation, OperationKind, Passes, Setup, Side, Strategy, Tool, ToolKind};
use solidcraft_kernel::FaceSurface;
use solidcraft_kernel_api::Vec3;

use super::manufacture_toolpath::format_geometry_ref;

/// How far exported geometry may be from the design's and still be the same, mm (0.0005 in).
pub(super) const MATCH_TOL: f64 = 0.0127;
/// Points taken along each curve, both ends included.
const CURVE_SAMPLES: usize = 9;
/// Clearance and retract above the top when the job gave none, mm (as a new operation's form).
const CLEARANCE_ABOVE: f64 = 10.0;
const RETRACT_ABOVE: f64 = 5.0;
/// How far a drill's diameter may be from its hole's before it is named, mm (0.001 in).
const DRILL_FIT: f64 = 0.0254;
/// How far the original's tool centre may be from a tool radius (plus wall stock) off the picked
/// edges and still be running along them, mm (0.002 in).
const SIDE_TOL: f64 = 0.0508;
/// Points taken along each matched edge for the inside test.
const LOOP_SAMPLES: usize = 65;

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
            if at <= sweep(from, to, center, normal) + 1e-12 { ((len(flat) - r).powi(2) + h * h).sqrt().min(ends) } else { ends }
        }
    }
}

/// The design edges lying on the picked curves (as references, and as each body's edge indices),
/// and how many curves are not all on them.
#[allow(clippy::type_complexity)]
fn match_edges(st: &ModelState, bodies: &[String], picks: &[PickCurve]) -> (Vec<String>, Vec<(String, Vec<usize>)>, usize) {
    let pick_points: Vec<Vec<P>> = picks.iter().map(samples).collect();
    let mut covered: Vec<Vec<bool>> = pick_points.iter().map(|s| vec![false; s.len()]).collect();
    let mut refs = Vec::new();
    let mut found = Vec::new();
    for name in bodies {
        let Some(b) = st.body(name) else { continue };
        let names = solidcraft_doc::naming::edge_names(b);
        let mut on: Vec<usize> = Vec::new();
        for e in 0..b.body.edge_count() {
            let Some(curve) = b.body.edge_curve(e) else { continue };
            let [t0, t1] = curve.interval();
            let n = CURVE_SAMPLES - 1;
            let lies = (0..=n).all(|i| {
                curve.point(t0 + (t1 - t0) * i as f64 / n as f64).is_some_and(|q| picks.iter().any(|c| distance(of(q), c) <= MATCH_TOL))
            });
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
        found.push((name.clone(), on));
    }
    (refs, found, covered.iter().filter(|c| !c.iter().all(|h| *h)).count())
}

/// The operation's frame in model coordinates: where its points go, and its tool axis.
struct Frame {
    origin: P,
    x: P,
    y: P,
    z: P,
}

impl Frame {
    fn of(setup: &Setup, kind: &OperationKind) -> Self {
        let w = &setup.wcs;
        let wy = cross(w.z_axis, w.x_axis);
        let wcs = Frame { origin: w.origin, x: w.x_axis, y: wy, z: w.z_axis };
        match kind {
            OperationKind::Positional { origin, x_axis, z_axis, .. } => {
                let y = cross(*z_axis, *x_axis);
                Frame { origin: wcs.point(*origin), x: wcs.dir(*x_axis), y: wcs.dir(y), z: wcs.dir(*z_axis) }
            }
            _ => wcs,
        }
    }
    fn dir(&self, d: P) -> P {
        add(add(mul(self.x, d[0]), mul(self.y, d[1])), mul(self.z, d[2]))
    }
    fn point(&self, p: P) -> P {
        add(self.origin, self.dir(p))
    }
}

/// Whether `q` is inside the loops drawn by `segs` (2D), by the crossing count of a ray along +X:
/// the matched edges need not be in order.
fn inside(q: [f64; 2], segs: &[([f64; 2], [f64; 2])]) -> bool {
    let mut odd = false;
    for (a, b) in segs {
        if (a[1] > q[1]) != (b[1] > q[1]) {
            let x = a[0] + (q[1] - a[1]) / (b[1] - a[1]) * (b[0] - a[0]);
            if x > q[0] {
                odd = !odd;
            }
        }
    }
    odd
}

/// Which side of the matched edges `found` the original cut on, read from its own cutting moves
/// (Verify Vera, #345: a side is never guessed). Every cutting point that runs `offset` (the tool
/// radius plus the wall stock) off the edges in the plane square to the tool axis, measured on the
/// exact edges, is inside or outside the loops they close; all must agree. `None` when no point
/// runs along the edges, or they disagree.
fn side_from_moves(st: &ModelState, found: &[(String, Vec<usize>)], frame: &Frame, moves: &[Move], offset: f64) -> Option<Side> {
    let mut points: Vec<P> = Vec::new();
    let mut last: Option<P> = None;
    for m in moves {
        let to = frame.point(m.to);
        match m.kind {
            MoveKind::Linear | MoveKind::Arc { .. } => {
                if let (Some(from), MoveKind::Linear) = (last, &m.kind) {
                    points.push(mul(add(from, to), 0.5));
                }
                points.push(to);
            }
            _ => {}
        }
        last = Some(to);
    }
    let (u, v, a) = (frame.x, frame.y, frame.z);
    let flat = |p: P| [dot(p, u), dot(p, v)];
    let mut segs = Vec::new();
    for (name, edges) in found {
        let Some(b) = st.body(name) else { continue };
        for e in edges {
            let Some(curve) = b.body.edge_curve(*e) else { continue };
            let [t0, t1] = curve.interval();
            let n = LOOP_SAMPLES - 1;
            let pts: Vec<[f64; 2]> = (0..=n).filter_map(|i| curve.point(t0 + (t1 - t0) * i as f64 / n as f64)).map(|q| flat(of(q))).collect();
            segs.extend(pts.windows(2).map(|w| (w[0], w[1])));
        }
    }
    let mut seen: Option<Side> = None;
    for (name, edges) in found {
        let Some(b) = st.body(name) else { continue };
        let Ok(near) = b.body.closest_to_points(&[], edges, &points) else { continue };
        for (p, c) in points.iter().zip(near) {
            let Some(c) = c else { continue };
            // In the plane: the edges are level, so the height apart is the same along them.
            let up = dot(sub(*p, c.to), a);
            let across = (c.distance * c.distance - up * up).max(0.0).sqrt();
            if (across - offset).abs() > SIDE_TOL {
                continue;
            }
            let side = if inside(flat(*p), &segs) { Side::Inside } else { Side::Outside };
            match seen {
                None => seen = Some(side),
                Some(s) if s == side => {}
                Some(_) => return None,
            }
        }
    }
    seen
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

/// The cylinder wall of each picked hole: coaxial with it, and holding a point on its wall halfway
/// down the drilled depth (so a counterbore's wider wall above is passed over). With its radius.
fn match_hole(st: &ModelState, bodies: &[String], h: &PickHole) -> Option<(String, f64)> {
    let side = square_to(h.axis);
    let other = cross(h.axis, side);
    for name in bodies {
        let Some(b) = st.body(name) else { continue };
        let names = solidcraft_doc::naming::face_names(b);
        for f in 0..b.body.face_count() {
            let Some(FaceSurface::Cylinder { origin, axis, radius }) = solidcraft_kernel::face_surface(&b.body, f) else { continue };
            let axis = of(axis.vec());
            if dot(axis, h.axis).abs() < 1.0 - 1e-9 {
                continue;
            }
            let off = sub(h.at, of(origin));
            if len(sub(off, mul(axis, dot(off, axis)))) > MATCH_TOL {
                continue;
            }
            let mid = sub(h.at, mul(h.axis, h.depth / 2.0));
            let on_wall = [side, mul(side, -1.0), other, mul(other, -1.0)].into_iter().any(|u| {
                b.body.faces_within(vec3(add(mid, mul(u, radius))), MATCH_TOL).is_ok_and(|on| on.iter().any(|(g, _)| *g == f))
            });
            if on_wall {
                return names.get(f).map(|n| (format_geometry_ref(name, n), radius));
            }
        }
    }
    None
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
/// stays a locked toolpath only.
pub(super) fn rebuild(st: &ModelState, setup: &Setup, original: &Operation, tool: &Tool, moves: &[Move], r: &Rebuild) -> Result<Rebuilt, String> {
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
    if !(low.is_finite() && high.is_finite()) {
        return Err("its original toolpath has no cutting moves to rebuild from".into());
    }
    let top = r.heights.top.unwrap_or_else(|| {
        defaults.push("top");
        high
    });
    let bottom = r.heights.bottom.unwrap_or_else(|| {
        defaults.push("bottom");
        low
    });
    // The rebuilt cut must not go deeper than the original did (Verify Vera, #338).
    if r.kind != RebuildKind::Drill && bottom < low - MATCH_TOL {
        gaps.push(format!("its bottom is {} below the original's deepest cut", mm(low - bottom)));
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
        RebuildKind::Contour2d | RebuildKind::Face => preset.and_then(|p| p.stepdown).unwrap_or(full_depth),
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
        feed_height: r.heights.feed_height,
        height_refs: None,
        leads: Some(Leads::for_tool(d)),
    };
    let strategy = match r.kind {
        RebuildKind::Face => Strategy::Face { passes },
        RebuildKind::Contour2d => {
            if r.edges.is_empty() {
                return Err("the job gave no picked edges for its contour".into());
            }
            let (edges, found, unmatched) = match_edges(st, bodies, &r.edges);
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
                    side_from_moves(st, &found, &Frame::of(setup, &original.kind), moves, offset)
                        .ok_or("the job did not say which side to cut, and its toolpath does not show it")?
                }
            };
            defaults.push("leads");
            Strategy::Contour2d { edges, passes, side }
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
            defaults.push("leads");
            Strategy::Pocket2d { faces, passes }
        }
        RebuildKind::Drill => {
            if r.holes.is_empty() {
                return Err("the job gave no holes for its drilling".into());
            }
            let cycle = r.cycle.unwrap_or_else(|| {
                defaults.push("cycle");
                DrillCycle::Drill { dwell_s: 0.0 }
            });
            let mut holes = Vec::new();
            let mut missing = 0;
            for h in &r.holes {
                match match_hole(st, bodies, h) {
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
            Strategy::Drill { holes, cycle, chamfer: None }
        }
    };
    if !defaults.is_empty() {
        gaps.push(format!("Millmold's default was used for: {}", defaults.join(", ")));
    }
    let kind = match &original.kind {
        OperationKind::ThreeAxis(_) => OperationKind::ThreeAxis(strategy),
        OperationKind::Positional { origin, x_axis, z_axis, .. } => OperationKind::Positional { origin: *origin, x_axis: *x_axis, z_axis: *z_axis, strategy },
        OperationKind::MultiAxis(_) => return Err("a multi-axis operation is not rebuilt yet".into()),
    };
    Ok(Rebuilt { kind, gaps })
}
