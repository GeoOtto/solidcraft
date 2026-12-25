//! The boxes a stepped solid stands in, one or more per level, off its faces' boxes alone.
//!
//! One box around a whole vise body takes the open room between the jaws for metal, up to the
//! highest point of the housing behind the fixed jaw. Cut at its flat level faces, the solid is
//! boxed level by level.
//!
//! Why the boxes hold all the metal: at any height the metal lies inside the outlines of the
//! section there. An outline is one closed line running from face to face, each meeting the next in
//! a point, so all its faces' boxes touch and end in one group. The group's box holds the outline,
//! and so all that is inside it. A hole's faces only add a box inside that one, which is dropped.

/// A box's lowest and highest corner, mm.
pub type Corners = ([f64; 3], [f64; 3]);

/// The most boxes one solid is told in: every one is a region to keep out of at every height.
pub const MOST_BOXES: usize = 16;
/// The most faces looked at. A solid with more is one box.
const MOST_FACES: usize = 4_000;
/// Two faces this close touch, mm (.001 in): the edges of a STEP file don't meet to the last digit.
const TOUCH: f64 = 0.0254;
/// A face must reach this far into a level to count, mm: its box is told a hair large, by the
/// face's own tolerance, so one that ends at a cut reads a little past it. The boxes reach this far
/// past the cut and cover what that leaves.
const PAST: f64 = 0.01;
/// Two level faces closer than this are one height, the upper one's, mm.
const THIN: f64 = 0.02;
/// Two sides this close are the same side, mm.
const SAME: f64 = 1e-6;

/// The boxes of a solid with these `faces`' boxes, cut at the heights `levels`. As many levels
/// are used, from the top down, as give no more than [`MOST_BOXES`]; what is under the last is one
/// level. No boxes when the faces say nothing (none, too many,
/// or one without a size), leave a height or a lip out, or the solid stands in more pieces than that.
pub fn boxes_by_level(faces: &[Corners], levels: &[f64]) -> Vec<Corners> {
    let sound = |f: &Corners| (0..3).all(|k| f.0[k].is_finite() && f.1[k].is_finite() && f.0[k] <= f.1[k]);
    if faces.is_empty() || faces.len() > MOST_FACES || !faces.iter().all(sound) {
        return Vec::new();
    }
    let low = faces.iter().map(|f| f.0[2]).fold(f64::INFINITY, f64::min);
    let high = faces.iter().map(|f| f.1[2]).fold(f64::NEG_INFINITY, f64::max);
    let mut cuts: Vec<f64> = levels.iter().copied().filter(|z| *z > low + PAST && *z < high - PAST).collect();
    cuts.sort_by(|a, b| b.total_cmp(a));
    cuts.dedup_by(|below, above| *above - *below < THIN);
    loop {
        let boxes = cut_at(faces, low, high, &cuts);
        if boxes.len() <= MOST_BOXES {
            return boxes;
        }
        if cuts.is_empty() {
            return Vec::new();
        }
        cuts.truncate(cuts.len() / 2);
    }
}

/// The boxes between the heights `cuts` (going down), from the bottom up.
fn cut_at(faces: &[Corners], low: f64, high: f64, cuts: &[f64]) -> Vec<Corners> {
    let heights: Vec<f64> = std::iter::once(low).chain(cuts.iter().rev().copied()).chain([high]).collect();
    let mut out: Vec<Corners> = Vec::new();
    let mut under: Vec<Corners> = Vec::new();
    for h in heights.windows(2) {
        let mut here = groups(faces, h[0], h[1]);
        // No face between two heights the solid stands in: they don't tell the whole of it.
        if here.is_empty() {
            return Vec::new();
        }
        // What ends just short of the cut stands up to it: a step too thin for a level of its own.
        for b in &mut here {
            if b.1[2] > h[1] - THIN - PAST {
                b.1[2] = b.1[2].max(h[1]);
            }
            if b.0[2] < h[0] + THIN + PAST {
                b.0[2] = b.0[2].min(h[0]);
            }
        }
        // The same sides as the level under it: one box, no step there.
        for b in &mut here {
            if let Some(i) = under.iter().position(|u| same_sides(u, b)) {
                b.0[2] = under.swap_remove(i).0[2];
            }
        }
        out.append(&mut under);
        under = here;
    }
    out.append(&mut under);
    // A face too thin to count at any level lies over or under metal that a box holds. One that
    // doesn't is metal of its own (a lip a hair thick): the boxes would leave it out.
    let counted = |f: &Corners| heights.windows(2).any(|h| reaches(f, h[0], h[1]));
    if !faces.iter().filter(|f| !counted(f)).all(|f| out.iter().any(|b| (0..3).all(|k| f.0[k] >= b.0[k] - TOUCH && f.1[k] <= b.1[k] + TOUCH))) {
        return Vec::new();
    }
    let all = out.clone();
    let mut i = 0;
    out.retain(|b| {
        i += 1;
        // Of two alike the first stays.
        !all.iter().enumerate().any(|(j, a)| j + 1 != i && holds(a, b) && (!holds(b, a) || j + 1 < i))
    });
    // The same answer whatever order the faces came in.
    out.sort_by(|a, b| {
        a.0.iter().chain(&a.1).zip(b.0.iter().chain(&b.1)).map(|(a, b)| a.total_cmp(b)).find(|o| o.is_ne()).unwrap_or(std::cmp::Ordering::Equal)
    });
    out
}

/// The boxes of the groups of `faces` that touch between the heights `low` and `high`.
fn groups(faces: &[Corners], low: f64, high: f64) -> Vec<Corners> {
    let mut left: Vec<Corners> = faces
        .iter()
        .filter(|f| reaches(f, low, high))
        .map(|f| ([f.0[0], f.0[1], f.0[2].max(low - PAST)], [f.1[0], f.1[1], f.1[2].min(high + PAST)]))
        .collect();
    let mut out = Vec::new();
    while let Some(first) = left.pop() {
        let mut whole = first;
        let mut next = vec![first];
        while let Some(f) = next.pop() {
            let mut i = 0;
            while i < left.len() {
                if touch(&f, &left[i]) {
                    let g = left.swap_remove(i);
                    for k in 0..3 {
                        whole.0[k] = whole.0[k].min(g.0[k]);
                        whole.1[k] = whole.1[k].max(g.1[k]);
                    }
                    next.push(g);
                } else {
                    i += 1;
                }
            }
        }
        out.push(whole);
    }
    out
}

fn reaches(f: &Corners, low: f64, high: f64) -> bool {
    f.1[2] > low + PAST && f.0[2] < high - PAST
}

fn touch(a: &Corners, b: &Corners) -> bool {
    (0..3).all(|k| a.0[k] <= b.1[k] + TOUCH && b.0[k] <= a.1[k] + TOUCH)
}

fn holds(a: &Corners, b: &Corners) -> bool {
    (0..3).all(|k| a.0[k] <= b.0[k] + SAME && a.1[k] >= b.1[k] - SAME)
}

fn same_sides(a: &Corners, b: &Corners) -> bool {
    (0..2).all(|k| (a.0[k] - b.0[k]).abs() < SAME && (a.1[k] - b.1[k]).abs() < SAME)
}

#[cfg(test)]
#[path = "levels_tests.rs"]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests;
