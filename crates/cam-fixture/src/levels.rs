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

/// A face of the solid: the box that holds all of it and, for a flat face whose every edge is
/// known, its edges. The part of a flat face between two heights is spanned by the parts of its
/// edges there (its section at either height runs from edge to edge), so an L-shaped side counts
/// at each level only as far as it reaches there: a housing flush with the bed's side doesn't
/// carry the bed up with it.
#[derive(Clone, Debug)]
pub struct Face {
    pub whole: Corners,
    /// No edges: the whole box counts at every level it reaches.
    pub edges: Vec<Edge>,
}

/// An edge of a flat face, with how far off its curve it may run, mm.
#[derive(Clone, Copy, Debug)]
pub enum Edge {
    /// A straight one, by its ends.
    Straight { ends: [[f64; 3]; 2], tolerance: f64 },
    /// Any other, by a box that holds it.
    Within(Corners),
}

impl Face {
    /// The box of what of the face lies between the heights `low` and `high`, reaching a hair past
    /// them up and down. An edge that lies at one of them belongs to the level beyond it.
    fn part(&self, low: f64, high: f64) -> Corners {
        let mut all: Option<Corners> = None;
        for e in &self.edges {
            let Some(b) = e.part(low + PAST, high - PAST) else { continue };
            let sum = all.get_or_insert(b);
            for k in 0..3 {
                (sum.0[k], sum.1[k]) = (sum.0[k].min(b.0[k]), sum.1[k].max(b.1[k]));
            }
        }
        let mut part = self.whole;
        if let Some(b) = all {
            for k in 0..2 {
                (part.0[k], part.1[k]) = (part.0[k].max(b.0[k]), part.1[k].min(b.1[k]));
            }
        }
        // Edges that say nothing the whole box agrees with are no answer.
        if (0..2).any(|k| part.0[k] > part.1[k]) {
            part = self.whole;
        }
        (part.0[2], part.1[2]) = (part.0[2].max(low - PAST), part.1[2].min(high + PAST));
        part
    }

    /// Whether the face's edges go as far as its box says it does, and no straight one further. One
    /// left out, or a wrong box, would show here.
    fn edges_reach_all(&self) -> bool {
        let inside = |p: &[f64; 3]| (0..3).all(|k| p[k] >= self.whole.0[k] - TOUCH && p[k] <= self.whole.1[k] + TOUCH);
        if !self.edges.iter().all(|e| if let Edge::Straight { ends, .. } = e { ends.iter().all(inside) } else { true }) {
            return false;
        }
        let all = self.edges.iter().filter_map(|e| e.part(f64::NEG_INFINITY, f64::INFINITY)).reduce(|a, b| {
            let of = |f: fn(f64, f64) -> f64, a: [f64; 3], b: [f64; 3]| [0, 1, 2].map(|k| f(a[k], b[k]));
            (of(f64::min, a.0, b.0), of(f64::max, a.1, b.1))
        });
        all.is_some_and(|b| (0..3).all(|k| b.0[k] <= self.whole.0[k] + TOUCH && b.1[k] >= self.whole.1[k] - TOUCH))
    }
}

impl Edge {
    /// The box of what of the edge lies between two heights.
    fn part(&self, low: f64, high: f64) -> Option<Corners> {
        match self {
            Self::Within(b) => (b.1[2] >= low && b.0[2] <= high).then_some(*b),
            Self::Straight { ends, tolerance } => {
                let (a, b) = if ends[0][2] <= ends[1][2] { (ends[0], ends[1]) } else { (ends[1], ends[0]) };
                let (low, high) = (low - tolerance, high + tolerance);
                if b[2] < low || a[2] > high {
                    return None;
                }
                let rise = b[2] - a[2];
                // Where the edge is at height `z`; an edge near level counts from end to end.
                let at = |z: f64| [0, 1, 2].map(|k| a[k] + (b[k] - a[k]) * ((z - a[2]) / rise));
                let from = if rise > PAST && a[2] < low { at(low) } else { a };
                let to = if rise > PAST && b[2] > high { at(high) } else { b };
                Some(([0, 1, 2].map(|k| from[k].min(to[k]) - tolerance), [0, 1, 2].map(|k| from[k].max(to[k]) + tolerance)))
            }
        }
    }
}

/// The boxes of a solid with these `faces`, cut at the heights `levels`. As many levels
/// are used, from the top down, as give no more than [`MOST_BOXES`]; what is under the last is one
/// level. No boxes when the faces say nothing (none, too many,
/// or one without a size), leave a height or a lip out, or the solid stands in more pieces than that.
pub fn boxes_by_level(faces: &[Face], levels: &[f64]) -> Vec<Corners> {
    let sound = |f: &Corners| (0..3).all(|k| f.0[k].is_finite() && f.1[k].is_finite() && f.0[k] <= f.1[k]);
    if faces.is_empty() || faces.len() > MOST_FACES || !faces.iter().all(|f| sound(&f.whole)) {
        return Vec::new();
    }
    let faces: Vec<Face> = faces.iter().map(|f| if f.edges_reach_all() { f.clone() } else { Face { whole: f.whole, edges: Vec::new() } }).collect();
    let faces = &faces;
    let low = faces.iter().map(|f| f.whole.0[2]).fold(f64::INFINITY, f64::min);
    let high = faces.iter().map(|f| f.whole.1[2]).fold(f64::NEG_INFINITY, f64::max);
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
fn cut_at(faces: &[Face], low: f64, high: f64, cuts: &[f64]) -> Vec<Corners> {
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
    // The edges' ends and middles, each at its own height, tell of metal the levels left out: the
    // tail of a wedge, or an edge a hair off level that ends at a cut.
    let held = |p: [f64; 3]| out.iter().any(|b| (0..3).all(|k| p[k] >= b.0[k] - TOUCH && p[k] <= b.1[k] + TOUCH));
    let straight = |e: &Edge| if let Edge::Straight { ends, .. } = e { Some(*ends) } else { None };
    let held_edge = |[a, b]: [[f64; 3]; 2]| held(a) && held(b) && held([0, 1, 2].map(|k| 0.5 * (a[k] + b[k])));
    if !faces.iter().flat_map(|f| &f.edges).filter_map(straight).all(held_edge) {
        return Vec::new();
    }
    // A face too thin to count at any level lies over or under metal that a box holds. One that
    // doesn't is metal of its own (a lip a hair thick): the boxes would leave it out.
    let counted = |f: &Corners| heights.windows(2).any(|h| reaches(f, h[0], h[1]));
    if !faces
        .iter()
        .map(|f| &f.whole)
        .filter(|f| !counted(f))
        .all(|f| out.iter().any(|b| (0..3).all(|k| f.0[k] >= b.0[k] - TOUCH && f.1[k] <= b.1[k] + TOUCH)))
    {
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
fn groups(faces: &[Face], low: f64, high: f64) -> Vec<Corners> {
    let mut left: Vec<Corners> = faces.iter().filter(|f| reaches(&f.whole, low, high)).map(|f| f.part(low, high)).collect();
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
