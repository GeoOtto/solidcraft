//! Placing the text on a face: the spots of the face its box lines up with, and where a drag
//! that comes near one settles.
//!
//! Points here are X and Y in the plane the text is cut in (mm). The box snaps along the text and
//! up the letters separately, so it can sit on the face's middle, or slide along an edge while it
//! stays centered on a hole. The engine reads the spots from the exact model (`face_spots`); this
//! is only the arithmetic of the flat box.

use crate::place;

/// What the box lines up with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpotKind {
    /// The middle of the face.
    FaceMiddle,
    /// The center of a round hole or boss.
    Circle,
    /// The middle of an opening or boss of any other shape.
    Shape,
    /// A sharp corner.
    Corner,
    /// The middle of a straight edge.
    EdgeMiddle,
    /// A straight edge, the text's side against it.
    Edge,
}

/// One point the box lines up with.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spot {
    pub at: [f64; 2],
    pub kind: SpotKind,
}

/// What a face offers to line the text up with.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Spots {
    /// The middle of the face (the first, when it has one), circle centers, middles of other
    /// openings, and corners.
    pub points: Vec<Spot>,
    /// Its straight edges, end to end.
    pub edges: Vec<[[f64; 2]; 2]>,
}

impl Spots {
    /// The middle of the face.
    #[must_use]
    pub fn middle(&self) -> Option<[f64; 2]> {
        self.points.iter().find(|s| s.kind == SpotKind::FaceMiddle).map(|s| s.at)
    }
}

/// A point of the box kept in place while the text changes: `part` is where on the box (0 to 1
/// along the text and up the letters), `at` where it sits.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Held {
    pub part: [f64; 2],
    pub at: [f64; 2],
}

impl Held {
    /// The middle of the box kept at `at`.
    #[must_use]
    pub fn center(at: [f64; 2]) -> Held {
        Held { part: [0.5, 0.5], at }
    }

    /// The text's start that puts a box of `size` (length and letter height) there.
    #[must_use]
    pub fn start(&self, size: [f64; 2], angle: f64) -> [f64; 2] {
        place([-self.part[0] * size[0], -self.part[1] * size[1]], self.at, angle)
    }
}

/// A box lined up with something.
#[derive(Clone, Debug, PartialEq)]
pub struct Snapped {
    /// The text's start.
    pub start: [f64; 2],
    /// The point of the box to keep there as the text changes.
    pub held: Held,
    /// What it lines up with, along the text and up the letters.
    pub on: [Option<Guide>; 2],
}

/// One thing the box lines up with, to show the person.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Guide {
    pub kind: SpotKind,
    /// The spot itself (for [`SpotKind::Edge`] the edge's middle).
    pub at: [f64; 2],
    /// The line to draw: the edge, or from the spot to the box.
    pub line: [[f64; 2]; 2],
}

/// Lengths shorter than this (mm) are no edge.
const TINY: f64 = 1e-6;

/// A candidate on one axis: how far the box moves, which part of it lands there, and on what.
#[derive(Clone, Copy)]
struct Offer {
    by: f64,
    part: f64,
    kind: SpotKind,
    at: [f64; 2],
    /// An edge's ends in the text's frame.
    edge: Option<[[f64; 2]; 2]>,
}

/// Lines a box of `size` at `start`, turned by `angle`, up with what `spots` has within `reach`
/// (mm, along the text and up the letters). Besides the face's middle, only what is within
/// `near` mm of the box counts, so a plate full of holes does not catch it from everywhere.
/// `None` when nothing is within reach.
#[must_use]
pub fn snap(spots: &Spots, start: [f64; 2], size: [f64; 2], angle: f64, reach: [f64; 2], near: f64) -> Option<Snapped> {
    let turn = |p: [f64; 2]| place(p, [0.0, 0.0], -angle);
    let back = |p: [f64; 2]| place(p, [0.0, 0.0], angle);
    let lo = turn(start);
    let gap = |i: usize, a: f64, b: f64| (a.min(b) - (lo[i] + size[i])).max(lo[i] - a.max(b)).max(0.0);
    let mut best: [Option<Offer>; 2] = [None, None];
    let mut offer = |i: usize, part: f64, to: f64, kind: SpotKind, at: [f64; 2], edge: Option<[[f64; 2]; 2]>| {
        let by = to - (lo[i] + part * size[i]);
        if by.is_finite() && by.abs() <= reach[i] && best[i].is_none_or(|b| by.abs() < b.by.abs() - 1e-9) {
            best[i] = Some(Offer { by, part, kind, at, edge });
        }
    };
    let close = |t: [f64; 2]| gap(0, t[0], t[0]).hypot(gap(1, t[1], t[1])) <= near;
    // Middles first, then edges, then corners: of two as near, the first is kept.
    for s in spots.points.iter().filter(|s| s.kind != SpotKind::Corner) {
        let t = turn(s.at);
        if s.kind == SpotKind::FaceMiddle || close(t) {
            offer(0, 0.5, t[0], s.kind, t, None);
            offer(1, 0.5, t[1], s.kind, t, None);
        }
    }
    for e in &spots.edges {
        let (a, b) = (turn(e[0]), turn(e[1]));
        let d = [b[0] - a[0], b[1] - a[1]];
        let length = d[0].hypot(d[1]);
        if length.is_nan() || length <= TINY {
            continue;
        }
        // The axis the edge runs along; an edge at any other angle to the text lines up with
        // neither.
        let Some(along) = (0..2).find(|i| d[1 - i].abs() <= TINY * length) else { continue };
        let across = 1 - along;
        let mid = [(a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0];
        if gap(along, a[along], b[along]) == 0.0 {
            offer(across, 0.0, mid[across], SpotKind::Edge, mid, Some([a, b]));
            offer(across, 1.0, mid[across], SpotKind::Edge, mid, Some([a, b]));
        }
        if gap(0, a[0], b[0]).hypot(gap(1, a[1], b[1])) <= near {
            offer(along, 0.5, mid[along], SpotKind::EdgeMiddle, mid, None);
        }
    }
    for s in spots.points.iter().filter(|s| s.kind == SpotKind::Corner) {
        let t = turn(s.at);
        if close(t) {
            for (i, part) in [(0, 0.0), (0, 1.0), (1, 0.0), (1, 1.0)] {
                offer(i, part, t[i], s.kind, t, None);
            }
        }
    }
    if best.iter().all(Option::is_none) {
        return None;
    }
    let at = |i: usize| lo[i] + best[i].map_or(0.0, |o| o.by);
    let new = [at(0), at(1)];
    let part = best.map(|o| o.map_or(0.0, |o| o.part));
    let held = back([new[0] + part[0] * size[0], new[1] + part[1] * size[1]]);
    let guide = |i: usize| {
        best[i].map(|o| {
            let line = o.edge.unwrap_or_else(|| {
                let mut to = [new[0] + size[0] / 2.0, new[1] + size[1] / 2.0];
                to[i] = o.at[i];
                [o.at, to]
            });
            Guide { kind: o.kind, at: back(o.at), line: line.map(back) }
        })
    };
    Some(Snapped { start: back(new), held: Held { part, at: held }, on: [guide(0), guide(1)] })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: [f64; 2], b: [f64; 2]) {
        assert!((a[0] - b[0]).abs() < 1e-9 && (a[1] - b[1]).abs() < 1e-9, "{a:?} is not {b:?}");
    }

    /// A 100 x 20 face with a hole at (80, 10).
    fn face() -> Spots {
        let c = [[0.0, 0.0], [100.0, 0.0], [100.0, 20.0], [0.0, 20.0]];
        let mut points = vec![Spot { at: [50.0, 10.0], kind: SpotKind::FaceMiddle }, Spot { at: [80.0, 10.0], kind: SpotKind::Circle }];
        points.extend(c.map(|at| Spot { at, kind: SpotKind::Corner }));
        Spots { points, edges: (0..4).map(|i| [c[i], c[(i + 1) % 4]]).collect() }
    }

    const SIZE: [f64; 2] = [20.0, 4.0];

    fn at(start: [f64; 2]) -> Option<Snapped> {
        snap(&face(), start, SIZE, 0.0, [1.0, 1.0], 15.0)
    }

    #[test]
    fn the_middle_of_the_box_takes_the_middle_of_the_face() {
        // Centered, the box starts at (50 - 10, 10 - 2).
        let s = at([40.7, 7.5]).unwrap();
        close(s.start, [40.0, 8.0]);
        assert_eq!(s.on.map(|g| g.map(|g| g.kind)), [Some(SpotKind::FaceMiddle); 2]);
        assert_eq!(s.held, Held::center([50.0, 10.0]));
        // Longer text stays centered.
        close(s.held.start([30.0, 4.0], 0.0), [35.0, 8.0]);
    }

    #[test]
    fn each_direction_snaps_by_itself() {
        // Up the letters it is on the middle line, along the text it is free.
        let s = at([25.0, 8.4]).unwrap();
        close(s.start, [25.0, 8.0]);
        assert!(s.on[0].is_none());
        // Centered on the hole along the text, against the top edge up the letters.
        let s = at([70.6, 15.5]).unwrap();
        close(s.start, [70.0, 16.0]);
        assert_eq!(s.on.map(|g| g.map(|g| g.kind)), [Some(SpotKind::Circle), Some(SpotKind::Edge)]);
        assert_eq!(s.held.part, [0.5, 1.0]);
        close(s.held.at, [80.0, 20.0]);
    }

    #[test]
    fn a_corner_takes_the_boxs_corner_and_open_ground_takes_nothing() {
        close(at([0.4, -0.3]).unwrap().start, [0.0, 0.0]);
        assert_eq!(at([20.0, 3.0]), None);
        // The hole is 25 mm from the box: too far to line up with.
        let far = snap(&face(), [69.5, 60.0], SIZE, 0.0, [1.0, 1.0], 15.0);
        assert_eq!(far, None);
    }

    #[test]
    fn turned_text_lines_up_along_its_own_baseline() {
        // Reading up +Y at the left edge: the letters' top is against x = 0 when the baseline is
        // at x = 4, and the face's middle line is half the text above the start.
        let up = std::f64::consts::FRAC_PI_2;
        let s = snap(&face(), [4.5, 0.3], SIZE, up, [1.0, 1.0], 15.0).unwrap();
        close(s.start, [4.0, 0.0]);
        // At an odd angle no edge is along the text, and the middle still takes the box's middle.
        let s = snap(&face(), Held::center([50.2, 10.1]).start(SIZE, 0.4), SIZE, 0.4, [1.0, 1.0], 15.0).unwrap();
        close(s.start, Held::center([50.0, 10.0]).start(SIZE, 0.4));
    }

    #[test]
    fn values_that_are_not_numbers_snap_to_nothing() {
        let mut bad = face();
        bad.points.push(Spot { at: [f64::NAN, 0.0], kind: SpotKind::Circle });
        bad.edges.push([[f64::NAN, 0.0], [1.0, f64::INFINITY]]);
        close(snap(&bad, [40.7, 7.5], SIZE, 0.0, [1.0, 1.0], 15.0).unwrap().start, [40.0, 8.0]);
        assert_eq!(snap(&bad, [f64::NAN, f64::NAN], SIZE, 0.0, [1.0, 1.0], 15.0), None);
        assert_eq!(snap(&Spots::default(), [0.0, 0.0], SIZE, 0.0, [1.0, 1.0], 15.0), None);
    }
}
