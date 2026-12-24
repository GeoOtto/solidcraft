//! The boxes a stepped jaw keeps a toolpath out of. One box around a jaw with a step takes the
//! room over the step for metal, which is where the stock sits, so a 2.5D toolpath would be cut
//! away over the part. The jaw is read level by level instead, one box per piece of it between
//! two flat steps. Each box is around the metal there, so together they still hold all of it.

use solidcraft_kernel::Body;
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

/// The boxes of `body`, whose box is `whole`: one per level and piece of a stepped body, `whole`
/// alone for a plain block, for one that can't be split, and once stopped.
pub(super) fn boxes(body: &Body, whole: Corners, cancel: &dyn Fn() -> bool) -> Vec<Corners> {
    split(body, whole, cancel).filter(|b| b.len() > 1).unwrap_or_else(|| vec![whole])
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

/// The heights of `body`'s flat level faces inside `whole`, going up.
fn levels(body: &Body, whole: Corners) -> Vec<f64> {
    let inside = whole.0[2] + LEAST_STEP..whole.1[2] - LEAST_STEP;
    let level = |i: usize| {
        let plane = body.planar_face(i)?;
        let up = plane.x.cross(plane.y);
        (up.x.abs() < 1e-9 && up.y.abs() < 1e-9 && inside.contains(&plane.origin.z)).then_some(plane.origin.z)
    };
    let mut all: Vec<f64> = (0..body.face_count()).filter_map(level).collect();
    all.sort_by(|a, b| b.total_cmp(a));
    all.dedup_by(|low, high| *high - *low < LEAST_STEP);
    all.truncate(MOST_LEVELS);
    all.reverse();
    all
}

#[cfg(test)]
#[path = "manufacture_fixture_steps_tests.rs"]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests;
