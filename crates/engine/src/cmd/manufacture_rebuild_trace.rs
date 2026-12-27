//! An imported trace: its picks found on the part's edges, and a sketch made of the rest.

use std::collections::HashMap;

use solidcraft_cam_import::PickCurve;
use solidcraft_doc::ModelState;
use solidcraft_doc::manufacture::model::{Move, Operation, Passes, Setup, SketchCurves, Strategy, Tool};
use solidcraft_kernel_api::{Vec2, Vec3};
use solidcraft_sketch::{CurveKind, Sketch, SketchError};

use super::{CutPlaces, ELSEWHERE, MATCH_TOL, ONLY_PART, P, SIDE_TOL, TOO_BIG, distance, len, match_edges, samples, sub, vec3};
use crate::cmd::manufacture_toolpath::Frame;

/// Cuts times lines looked at, at most.
const MOST_LOOKS: usize = 200_000_000;

/// Ends of lines this near are one point of the sketch, mm.
const SAME_POINT: f64 = 0.001;

/// A sketch an imported operation follows, to be added to the design with it: the plane it lies in
/// and its lines.
pub(in crate::cmd) struct NewSketch {
    pub plane: cad_values::Plane,
    pub sketch: Sketch,
}

/// The trace along `picks`, and the sketch of those that are no edge of the part. The tool's tip
/// runs on the lines themselves in Millmold, so an original that ran beside them, along only part
/// of them, or down each at a height of its own stays as it is.
pub(super) fn trace(
    st: &ModelState,
    setup: &Setup,
    original: &Operation,
    tool: &Tool,
    moves: &[Move],
    picks: &[PickCurve],
    passes: Passes,
    low: f64,
) -> Result<(Strategy, Option<NewSketch>), String> {
    if picks.is_empty() {
        return Err("the job gave no picked lines for its trace".into());
    }
    let frame = Frame::of_operation(&setup.wcs, original)?;
    let points: Vec<Vec<P>> = picks.iter().map(samples).collect();
    let heights = points.iter().flatten().map(|p| frame.height(vec3(*p)));
    let (least, most) = heights.fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), z| (a.min(z), b.max(z)));
    if !(most - least <= MATCH_TOL) {
        return Err("its lines aren't all at one height, and Millmold's Trace cuts them all to one depth".into());
    }
    if !moves.is_empty() {
        runs_on_lines(&frame, tool, &CutPlaces::of(moves, tool, Some(low))?, picks, &points, most)?;
    }
    let (mut curves, mut drawn) = (Vec::new(), Vec::new());
    for pick in picks {
        let (found, unmatched) = match_edges(st, &setup.part_bodies, std::slice::from_ref(pick));
        if unmatched > 0 || found.is_empty() {
            drawn.push(pick);
        } else {
            curves.extend(found.into_iter().filter(|e| !curves.contains(e)).collect::<Vec<_>>());
        }
    }
    let sketch = if drawn.is_empty() { None } else { Some(sketch_of(&frame, &drawn, most)?) };
    // Its sketch has no id until it is in the design.
    let sketch_curves = if sketch.is_some() { vec![SketchCurves::default()] } else { Vec::new() };
    Ok((Strategy::Trace { curves, sketch_curves, passes, axial_offset: 0.0, chamfer: None }, sketch))
}

/// `Err` unless the original's tip ran along all of `picks` at its depth, and nowhere else.
fn runs_on_lines(frame: &Frame, tool: &Tool, cuts: &CutPlaces, picks: &[PickCurve], points: &[Vec<P>], height: f64) -> Result<(), String> {
    if cuts.points.len().saturating_mul(points.iter().map(Vec::len).sum()) > MOST_LOOKS {
        return Err(TOO_BIG.into());
    }
    // The way in and out is off the lines.
    let some = |far: f64| {
        let off = cuts.points.iter().filter(|p| {
            let at = frame.point_out([p[0], p[1], height]);
            picks.iter().all(|c| distance(at, c) > far)
        });
        off.count() as f64 * 2.0 * cuts.half_step > 2.0 * tool.diameter
    };
    if some(2.0 * tool.diameter) {
        return Err(ELSEWHERE.into());
    }
    if some(SIDE_TOL) {
        return Err("it runs beside its lines, and Millmold's Trace runs on them".into());
    }
    let places = points.iter().flat_map(|line| {
        line.windows(2).flat_map(|w| {
            let n = ((len(sub(w[1], w[0])) / (2.0 * cuts.half_step)).ceil() as usize).clamp(1, 20_000);
            (0..=n).map(move |i| super::add(w[0], super::mul(sub(w[1], w[0]), i as f64 / n as f64)))
        })
    });
    // A place read off an arc's chords is off the arc by its bow.
    let bow = picks
        .iter()
        .zip(points)
        .map(|(c, p)| p.windows(2).map(|w| distance(super::mul(super::add(w[0], w[1]), 0.5), c)).fold(0.0, f64::max))
        .fold(0.0, f64::max);
    let flat = places.map(|p| {
        let q = frame.point_in(p);
        [q[0], q[1]]
    });
    if !cuts.reach_all(flat, SIDE_TOL + bow) {
        return Err(ONLY_PART.into());
    }
    Ok(())
}

/// The sketch of `picks`, level at `height`, looked at down the tool.
fn sketch_of(frame: &Frame, picks: &[&PickCurve], height: f64) -> Result<NewSketch, String> {
    let bad = |e: SketchError| format!("its lines can't be drawn as a sketch: {e}");
    let mut sketch = Sketch::new();
    let mut batch = sketch.batch();
    let flat = |p: P| {
        let q = frame.point_in(p);
        Vec2::new(q[0], q[1])
    };
    // Lines that meet share the point they meet at.
    let mut held: HashMap<(i64, i64), usize> = HashMap::new();
    for pick in picks {
        let mut point = |p: P| -> Result<usize, String> {
            let q = flat(p);
            let key = [q.x, q.y].map(|v| (v / SAME_POINT).round() as i64);
            if let Some(i) = held.get(&(key[0], key[1])) {
                return Ok(*i);
            }
            let i = batch.add_point(q, None).map_err(bad)?;
            held.insert((key[0], key[1]), i);
            Ok(i)
        };
        let kinds = match pick {
            PickCurve::Line { from, to } => vec![CurveKind::Line { a: point(*from)?, b: point(*to)? }],
            PickCurve::Points(points) => {
                let ends = points.iter().map(|p| point(*p)).collect::<Result<Vec<_>, _>>()?;
                // Two so near that they are one point give no line.
                ends.windows(2).filter(|w| w[0] != w[1]).map(|w| CurveKind::Line { a: w[0], b: w[1] }).collect()
            }
            PickCurve::Arc { from, to, center, normal } => {
                let c = point(*center)?;
                if len(sub(*from, *to)) <= MATCH_TOL {
                    let (rim, mid) = (flat(*from), flat(*center));
                    let (dx, dy) = (rim.x - mid.x, rim.y - mid.y);
                    let r = (dx * dx + dy * dy).sqrt();
                    vec![CurveKind::Circle { c, r }]
                } else {
                    // Anticlockwise looking down the tool.
                    let (a, b) = if super::dot(*normal, frame.z) > 0.0 { (from, to) } else { (to, from) };
                    vec![CurveKind::Arc { c, a: point(*a)?, b: point(*b)? }]
                }
            }
        };
        for kind in kinds {
            batch.add_curve(kind, None).map_err(bad)?;
        }
    }
    if sketch.curves.is_empty() {
        return Err("its lines are too short to follow".into());
    }
    let out = |p: P| Vec3::new(p[0], p[1], p[2]);
    let plane = cad_values::Plane { origin: out(frame.point_out([0.0, 0.0, height])), x: out(frame.x), y: out(frame.y) };
    Ok(NewSketch { plane, sketch })
}
