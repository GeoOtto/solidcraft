//! The boxes a stepped jaw keeps a toolpath out of. One box around a jaw with a step takes the
//! room over the step for metal, which is where the stock sits, so a 2.5D toolpath would be cut
//! away over the part. The jaw is read level by level instead, one box per piece of it between
//! two flat steps. Each box is around the metal there, so together they still hold all of it.
//! Every other body, a vise's bed with the housing behind its fixed jaw among them, is read off its
//! faces' boxes and edges alone ([`body_boxes`]): a vise has dozens, and most are screws.

use std::sync::Mutex;

use solidcraft_cam_fixture::levels::{Edge, Face, boxes_by_level};
use solidcraft_kernel::{Body, EdgeCurveKind};
use solidcraft_kernel_api::BoolOp;
use solidcraft_math::{Vec3, Vec3Geom};

/// A body's lowest and highest corner.
pub(super) type Corners = ([f64; 3], [f64; 3]);

/// The levels of one jaw that are looked at, from the top down. The rest is one box.
const MOST_LEVELS: usize = 6;
/// Two flat faces closer in height than this are one level, mm.
const LEAST_STEP: f64 = 0.5;
/// How far the cutting blocks reach past the body, mm.
const PAST: f64 = 1.0;
/// The part of the body's volume the levels may miss before the split is not believed.
const VOLUME_TOL: f64 = 1e-6;
/// Two sides this close are the same side, mm.
const SAME: f64 = 1e-6;

/// How many bodies' boxes are kept: a few setups of several vises, some with a hundred bodies each.
/// With too few, every vise of a setup is split again for each toolpath, never found.
const KEPT: usize = 2048;
/// Bodies split already, the oldest first: a toolpath is made again after each typed value, with
/// its fixtures where they were.
static SPLIT: Mutex<Vec<Split>> = Mutex::new(Vec::new());

/// A body as it was split, with the boxes found.
struct Split {
    /// Read as a jaw ([`boxes`]) and not as a plain body ([`body_boxes`]): the two may differ.
    jaw: bool,
    body: Body,
    whole: Corners,
    boxes: Vec<Corners>,
}

/// The boxes of `body`, whose box is `whole`: one per level and piece of a stepped body, `whole`
/// alone for a plain block, for one that can't be split, and once stopped.
pub(super) fn boxes(body: &Body, whole: Corners, cancel: &dyn Fn() -> bool) -> Vec<Corners> {
    if let Some(boxes) = kept(true, body, whole) {
        return boxes;
    }
    let boxes = split(body, whole, cancel).filter(|b| b.len() > 1).unwrap_or_else(|| vec![whole]);
    // A stopped split is no answer to keep.
    if !cancel() {
        keep(true, body, whole, &boxes);
    }
    boxes
}

/// The boxes of a fixture body that is no jaw, whose box is `whole`: level by level where it has
/// flat level faces, `whole` alone where it has none (a plain block, a body seen at an angle) or its
/// faces can't be boxed.
pub(super) fn body_boxes(body: &Body, whole: Corners) -> Vec<Corners> {
    let levels = all_levels(body, whole);
    if levels.is_empty() {
        return vec![whole];
    }
    if let Some(boxes) = kept(false, body, whole) {
        return boxes;
    }
    let began = web_time::Instant::now();
    // A mesh, an open sheet and a body in several shells stay one box.
    let sound = !body.is_mesh() && body.shell_count() == 1 && body.is_manifold_solid().unwrap_or(false);
    let faces = if sound { faces_of(body) } else { Vec::new() };
    let mut boxes = boxes_by_level(&faces, &levels);
    // A face's box may be a hair larger than the face; none of it is past the body's own.
    for (low, high) in &mut boxes {
        for k in 0..3 {
            low[k] = low[k].max(whole.0[k]);
            high[k] = high[k].min(whole.1[k]);
        }
    }
    if boxes.len() < 2 {
        boxes = vec![whole];
    }
    let took = format!("fixture body of {} faces read in {} boxes", body.face_count(), boxes.len());
    solidcraft_cam_surface::stage_times::print(&took, began.elapsed().as_secs_f64());
    keep(false, body, whole, &boxes);
    boxes
}

/// The faces of `body` with the edges of its flat ones; none where one can't be boxed.
fn faces_of(body: &Body) -> Vec<Face> {
    let Some(boxes) = body.face_boxes() else { return Vec::new() };
    let mut faces: Vec<Face> =
        boxes.iter().map(|b| Face { whole: ([b.min.x, b.min.y, b.min.z], [b.max.x, b.max.y, b.max.z]), edges: Vec::new() }).collect();
    // A flat face with an edge that isn't told keeps its whole box.
    let mut flat: Vec<bool> = (0..faces.len()).map(|i| body.planar_face(i).is_some()).collect();
    for (i, (on, _)) in body.edge_faces_and_points().iter().enumerate() {
        let on: Vec<usize> = on.iter().map(|f| *f as usize).filter(|f| flat.get(*f) == Some(&true)).collect();
        if on.is_empty() {
            continue;
        }
        let edge = body.edge_tolerance(i).and_then(|tolerance| edge_of(body, i, tolerance));
        for f in on {
            match edge {
                Some(e) => faces[f].edges.push(e),
                None => flat[f] = false,
            }
        }
    }
    for (face, flat) in faces.iter_mut().zip(flat) {
        if !flat {
            face.edges.clear();
        }
    }
    faces
}

/// Edge `i` of `body` as [`faces_of`] tells it: straight, or an arc by its circle's box.
fn edge_of(body: &Body, i: usize, tolerance: f64) -> Option<Edge> {
    if let Some(line) = body.edge_line(i) {
        let ends = [line.start, line.end].map(|p| [p.x, p.y, p.z]);
        return Some(Edge::Straight { ends, tolerance });
    }
    let EdgeCurveKind::Circle { center, radius, .. } = body.edge_curve_kind(i) else { return None };
    let (center, r) = ([center.x, center.y, center.z], radius + tolerance);
    Some(Edge::Within((center.map(|c| c - r), center.map(|c| c + r))))
}

fn keep(jaw: bool, body: &Body, whole: Corners, boxes: &[Corners]) {
    if let Ok(mut all) = SPLIT.lock() {
        all.push(Split { jaw, body: body.clone(), whole, boxes: boxes.to_vec() });
        if all.len() > KEPT {
            all.remove(0);
        }
    }
}

/// Lets go of every split, for a test that reads the same bodies twice.
#[cfg(test)]
pub(super) fn let_go() {
    SPLIT.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clear();
}

/// The boxes found before for the same body in the same place.
fn kept(jaw: bool, body: &Body, whole: Corners) -> Option<Vec<Corners>> {
    let all = SPLIT.lock().ok()?;
    all.iter().rev().find(|was| was.jaw == jaw && was.whole == whole && body.same_content(&was.body)).map(|was| was.boxes.clone())
}

fn split(body: &Body, whole: Corners, cancel: &dyn Fn() -> bool) -> Option<Vec<Corners>> {
    let levels = levels(body, whole);
    if levels.is_empty() {
        return None;
    }
    let heights: Vec<f64> = std::iter::once(whole.0[2] - PAST).chain(levels).chain([whole.1[2] + PAST]).collect();
    let mut out: Vec<Corners> = Vec::new();
    let mut found = 0.0;
    for at in heights.windows(2) {
        if cancel() {
            return None;
        }
        let low = Vec3::new(whole.0[0] - PAST, whole.0[1] - PAST, at[0]);
        let high = Vec3::new(whole.1[0] + PAST, whole.1[1] + PAST, at[1]);
        let block = solidcraft_kernel::box_solid(low, high).ok()?;
        let Some(level) = solidcraft_kernel::boolean(body, &block, BoolOp::Intersect).ok()? else { continue };
        found += level.volume_at(0.0)?;
        let lumps = level.lumps().ok()?;
        let one = lumps.len() == 1;
        for lump in lumps {
            let b = lump.exact_bounds().ok()?;
            let b: Corners = ([b.min.x, b.min.y, b.min.z], [b.max.x, b.max.y, b.max.z]);
            // The same sides as the level under it: no step there (a counterbore's floor, say).
            match out.last_mut() {
                Some(under) if one && (under.1[2] - b.0[2]).abs() < SAME && same_sides(under, &b) => under.1[2] = b.1[2],
                _ => out.push(b),
            }
        }
    }
    let all = body.volume_at(0.0)?;
    ((found - all).abs() <= VOLUME_TOL * all).then_some(out)
}

fn same_sides(a: &Corners, b: &Corners) -> bool {
    (0..2).all(|k| (a.0[k] - b.0[k]).abs() < SAME && (a.1[k] - b.1[k]).abs() < SAME)
}

/// The highest [`MOST_LEVELS`] of [`all_levels`], going up.
fn levels(body: &Body, whole: Corners) -> Vec<f64> {
    let mut all = all_levels(body, whole);
    all.truncate(MOST_LEVELS);
    all.reverse();
    all
}

/// The heights of `body`'s flat level faces inside `whole`, going down.
fn all_levels(body: &Body, whole: Corners) -> Vec<f64> {
    let inside = whole.0[2] + LEAST_STEP..whole.1[2] - LEAST_STEP;
    let level = |i: usize| {
        let plane = body.planar_face(i)?;
        let up = plane.x.cross(plane.y);
        (up.x.abs() < 1e-9 && up.y.abs() < 1e-9 && inside.contains(&plane.origin.z)).then_some(plane.origin.z)
    };
    let mut all: Vec<f64> = (0..body.face_count()).filter_map(level).collect();
    all.sort_by(|a, b| b.total_cmp(a));
    all.dedup_by(|low, high| *high - *low < LEAST_STEP);
    all
}

#[cfg(test)]
#[path = "manufacture_fixture_steps_tests.rs"]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests;
