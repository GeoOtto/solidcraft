//! Which side of a body a point is on, asked more than once where one answer can be wrong.
//!
//! The kernel tells a point's side by a line cast from it, along X first. On a body with a face
//! that does not hold together that line can slip through between two faces, and every point on it
//! then reads the wrong side of the part. No face is nearer to a point than its distance, so all
//! the points nearer to it than that lie on its side: one moved off that line must read the same,
//! and where it does not a third settles it. The two are moved opposite ways ([`WAYS`]): should a
//! face be nearer than it was said to be, a wall cannot lie on both sides of the point, so one of
//! them is still on its side and a right first answer stands. They move along Y and Z at once, to
//! leave a gap that runs along either; a move along X stays on the line and tells nothing.
//!
//! A check asks at thousands of points close together, and each ask costs the kernel the whole
//! body (SurfCAM row 39: 385,000 points, each asked twice, 11 minutes). So it is asked at the
//! middle of a small cube instead ([`Cube`]), once for all the points that surely lie on that
//! middle's side: those with no face nearer than twice the way to it.

use cad_geom::det::DetMath;
use solidcraft_kernel::PointClass;
use solidcraft_math::{Vec3, Vec3Geom};
use std::collections::HashMap;
use std::sync::Mutex;

/// Which way the second point is moved, and the third.
const WAYS: [Vec3; 2] = [Vec3::new(0.0, 0.8, 0.6), Vec3::new(0.0, -0.8, -0.6)];
/// The furthest a second point is moved, mm.
pub(crate) const FURTHEST: f64 = 0.5;
/// The furthest where how near a face can be is only the kernel's nearest point, which can miss
/// the very face that does not hold together, mm: still past a wrong line, some 0.05 mm wide.
pub(crate) const FURTHEST_SOLVED: f64 = 0.1;
/// The least it is moved, mm: a nearer face leaves the first answer to stand alone.
const LEAST: f64 = 0.001;

/// How far to move the second and third point where no face is nearer than `room`: half of it, no
/// more than `most`, and `None` where that is no further than faces may stand apart at their edges (`tolerance`).
pub(crate) fn step_in(room: f64, most: f64, tolerance: f64) -> Option<f64> {
    let step = (room / 2.0).min(most);
    (room.is_finite() && step > tolerance.max(LEAST)).then_some(step)
}

/// The sides of `points`, told `first`, each held against a point moved by its step in `steps`
/// and, where the two are at odds, one moved the other way: what two of the three say. Both
/// extra answers must say the other side to turn the first one round. Returns how many were
/// turned. `ask` tells the sides of many points, `None` for one it cannot tell.
pub(crate) fn held<E>(
    points: &[Vec3],
    steps: &[Option<f64>],
    first: &mut [PointClass],
    ask: &mut dyn FnMut(&[Vec3]) -> Result<Vec<Option<PointClass>>, E>,
) -> Result<usize, E> {
    let mut open: Vec<usize> = (0..first.len()).filter(|&i| first.get(i).is_some_and(|&c| other(c).is_some())).collect();
    for way in WAYS {
        let (at, moved): (Vec<usize>, Vec<Vec3>) = open.iter().filter_map(|&i| Some((i, *points.get(i)? + way * (*steps.get(i)?)?))).unzip();
        if moved.is_empty() {
            return Ok(0);
        }
        let said = ask(&moved)?;
        open = at.into_iter().zip(said).filter(|&(i, s)| s.is_some() && s == first.get(i).and_then(|&c| other(c))).map(|(i, _)| i).collect();
    }
    for &i in &open {
        if let Some(c) = first.get_mut(i) {
            *c = other(*c).unwrap_or(*c);
        }
    }
    Ok(open.len())
}

/// How far off its face a point told inside with no room for a second ask is asked again, mm, the
/// furthest first: each far past a wrong line, and with room there for all three asks.
const AWAY: [f64; 3] = [1.0, 0.5, 0.3];

/// Whether a point with no face nearer than `room` has too little of it for a second ask to be
/// sure to get past a wrong line: it is asked further off instead ([`further`]).
pub(crate) fn cramped(room: f64) -> bool {
    room < 2.0 * FURTHEST_SOLVED
}

/// Square to both [`WAYS`] and to the kernel's own line along X, so a point moved along it is on
/// no wrong line that holds the three asks of the one it was moved from.
const ACROSS: Vec3 = Vec3::new(0.0, -0.6, 0.8);

/// Two points on the side of `p` with room about them. The first is straight off `foot`, the nearest
/// place of the nearest face, as far as no face is nearer to it than the way back to `p` (`clear`
/// gives how near one can be at the least), so none stands between. The second is a quarter of
/// that way from the first, [`ACROSS`]. `None` in a gap or a wall too thin for that.
pub(crate) fn further(p: Vec3, foot: Vec3, clear: &dyn Fn(Vec3) -> f64) -> Option<[Vec3; 2]> {
    let off = p - foot;
    let long = off.dot(off).sqrt();
    if !(long > 1e-6) {
        return None;
    }
    AWAY.iter().find_map(|&s| {
        let q = p + off * (s / long);
        // Away from the face where it can be told.
        let across = if ACROSS.dot(off) < 0.0 { -ACROSS } else { ACROSS };
        let beside = q + across * (s / 4.0);
        (clear(q) > s && !cramped(clear(beside))).then_some([q, beside])
    })
}

/// The smallest and the largest cube asked at its middle, its side as a power of two, mm: 1/4, in
/// which a second ask still gets past a wrong line, to 8.
const CUBES: (i32, i32) = (-2, 3);
/// How far to move the second and third point off a cube's middle, as a share of its side: the
/// middle has nothing nearer than .866 of a side, as it is no further than that from a point with
/// nothing nearer than twice as far.
const OFF_MIDDLE: f64 = 0.4;

/// One cube of a fixed lattice: its side, 2 to the `level`, mm, and where it is in it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct Cube {
    level: i32,
    at: [i32; 3],
}

impl Cube {
    /// The largest cube about `p` whose middle lies on `p`'s side, no face being nearer to `p`
    /// than `room`: its middle is at most half of `room` away. `None` where even the smallest is
    /// too large, or its second and third ask would be moved no further than faces may stand apart
    /// at their edges (`tolerance`, as [`step_in`]): one middle answers for many points, so all
    /// three must count. It is the same cube for every point and in every order asked, so a check says
    /// the same on any number of cores.
    pub(crate) fn about(p: Vec3, room: f64, tolerance: f64) -> Option<Cube> {
        let level = (CUBES.0..=CUBES.1).rev().find(|&l| side_of(l) * 3.0_f64.sqrt() <= room)?;
        let at = [p.x, p.y, p.z].map(|x| (x / side_of(level)).floor());
        // Past any part, and past what an i32 holds exactly.
        if at.iter().any(|x| !(x.abs() < 1e9)) {
            return None;
        }
        #[allow(clippy::cast_possible_truncation)]
        let cube = Cube { level, at: at.map(|x| x as i32) };
        (cube.step() > tolerance).then_some(cube)
    }

    pub(crate) fn middle(self) -> Vec3 {
        let [x, y, z] = self.at.map(|i| (f64::from(i) + 0.5) * side_of(self.level));
        Vec3::new(x, y, z)
    }

    /// How far its middle's second and third ask are moved ([`held`]).
    pub(crate) fn step(self) -> f64 {
        (OFF_MIDDLE * side_of(self.level)).min(FURTHEST)
    }
}

/// The side of a cube of `level`, mm.
fn side_of(level: i32) -> f64 {
    2.0_f64.det_powi(level)
}

/// How many cubes' sides are kept: some 40 bytes each. Past that they are asked again.
const MOST_CUBES: usize = 2_000_000;

/// The cubes asked so far and the side of each one's middle; `None` where the kernel could not
/// tell it or put it on the boundary, and a point there is asked for itself.
#[derive(Default)]
pub(crate) struct Settled(Mutex<HashMap<Cube, Option<PointClass>>>);

impl Settled {
    /// What is kept of each of `cubes`; `None` of one not asked yet.
    pub(crate) fn known(&self, cubes: &[Cube]) -> Vec<Option<Option<PointClass>>> {
        match self.0.lock() {
            Ok(kept) => cubes.iter().map(|c| kept.get(c).copied()).collect(),
            Err(_) => vec![None; cubes.len()],
        }
    }

    #[cfg(test)]
    pub(crate) fn count(&self) -> usize {
        self.0.lock().unwrap().len()
    }

    pub(crate) fn keep(&self, told: impl Iterator<Item = (Cube, Option<PointClass>)>) {
        if let Ok(mut kept) = self.0.lock() {
            for (cube, side) in told {
                if kept.len() < MOST_CUBES {
                    kept.insert(cube, side);
                }
            }
        }
    }
}

/// The other side; none for a point on the boundary.
fn other(c: PointClass) -> Option<PointClass> {
    match c {
        PointClass::Inside => Some(PointClass::Outside),
        PointClass::Outside => Some(PointClass::Inside),
        PointClass::OnBoundary => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A ball of 10 about the origin whose kernel answers wrong all along the X line at `y`, `z`
    /// and a hair to either side of it.
    fn told(p: Vec3, y: f64, z: f64) -> PointClass {
        let inside = p.length() < 10.0;
        let wrong = (p.y - y).abs() < 0.02 && (p.z - z).abs() < 0.02;
        if inside == wrong { PointClass::Outside } else { PointClass::Inside }
    }

    fn sides(points: &[Vec3], y: f64, z: f64) -> (Vec<PointClass>, usize, usize) {
        let mut first: Vec<_> = points.iter().map(|&p| told(p, y, z)).collect();
        let steps: Vec<_> = points.iter().map(|p| step_in((p.length() - 10.0).abs(), FURTHEST, 0.01)).collect();
        let mut asked = 0;
        let turned = held::<()>(points, &steps, &mut first, &mut |at| {
            asked += at.len();
            Ok(at.iter().map(|&p| Some(told(p, y, z))).collect())
        });
        (first, turned.unwrap(), asked)
    }

    #[test]
    fn a_kernel_wrong_along_one_x_line_is_not_believed() {
        let truth = |p: &Vec3| if p.length() < 10.0 { PointClass::Inside } else { PointClass::Outside };
        // All along the line, either side of the ball's surface.
        let on: Vec<Vec3> = (-150..=150).map(|k| Vec3::new(f64::from(k) * 0.1, 3.0, -2.0)).filter(|p| (p.length() - 10.0).abs() > 0.05).collect();
        assert!(on.iter().all(|p| told(*p, 3.0, -2.0) != truth(p)), "the made-up kernel is wrong on every one");
        let (got, turned, asked) = sides(&on, 3.0, -2.0);
        assert_eq!(got, on.iter().map(truth).collect::<Vec<_>>());
        assert_eq!((turned, asked), (on.len(), 2 * on.len()));
        // Points beside it whose second ask falls on the line: right at first, and they stay so.
        let beside: Vec<Vec3> = on.iter().map(|p| *p - WAYS[0] * FURTHEST).filter(|p| (p.length() - 10.0).abs() > 1.1).collect();
        assert!(beside.len() > 20);
        let (got, turned, _) = sides(&beside, 3.0, -2.0);
        assert_eq!((got, turned), (beside.iter().map(truth).collect(), 0));
        // Away from it nothing is turned, for one more ask each.
        let off: Vec<Vec3> = on.iter().map(|p| *p + Vec3::new(0.0, -1.0, 4.0)).filter(|p| (p.length() - 10.0).abs() > 0.05).collect();
        let (got, turned, asked) = sides(&off, 3.0, -2.0);
        assert_eq!((got, turned, asked), (off.iter().map(truth).collect(), 0, off.len()));
    }

    #[test]
    fn a_point_beside_a_face_on_a_wrong_line_is_told_from_further_off() {
        // SurfCAM row 39: a straight move down at the stock to leave read as cutting in, by a point
        // .0017 in off the face. There a second ask stays on the wrong line and says the same.
        let clear = |p: Vec3| (p.length() - 10.0).abs();
        let mut turned = 0;
        for k in 0..400_u32 {
            let a = f64::from(k) * 0.0157;
            for off in [0.043, 0.02, -0.02, -0.043] {
                let out = Vec3::new(a.det_cos(), a.det_sin() * 0.6, a.det_sin() * 0.8);
                let p = out * (10.0 + off);
                assert!(cramped(clear(p)));
                let (class, _) = one(p, step_in(clear(p), FURTHEST, 0.001).unwrap(), &|q| told(q, p.y, p.z));
                let truth = if off > 0.0 { PointClass::Outside } else { PointClass::Inside };
                assert_ne!(class, truth, "all three asks are on the line");
                for q in further(p, out * 10.0, &clear).unwrap() {
                    // Straight up the line the point further off is on it still, and its own asks get past.
                    let (class, n) = one(q, step_in(clear(q), FURTHEST, 0.001).unwrap(), &|r| told(r, p.y, p.z));
                    assert_eq!(class, truth, "{p:?}");
                    turned += n;
                }
            }
        }
        assert!(turned > 0, "some of them needed their own second ask");
    }

    #[test]
    fn a_seam_along_the_way_the_asks_are_moved_never_turns_a_true_gouge() {
        // Wrong lines side by side along the ways, so all three asks of one point can sit on them.
        let clear = |p: Vec3| (p.length() - 10.0).abs();
        for k in 0..400_u32 {
            let a = f64::from(k) * 0.0157;
            let out = Vec3::new(a.det_cos(), a.det_sin() * 0.8, a.det_sin() * -0.6);
            let p = out * 9.93;
            let two = further(p, out * 10.0, &clear).unwrap();
            for held in two {
                let said = two.map(|q| {
                    one(q, step_in(clear(q), FURTHEST, 0.001).unwrap(), &|r| {
                        let on = (r - held).dot(ACROSS).abs() < 0.025;
                        if on { PointClass::Outside } else { PointClass::Inside }
                    })
                    .0
                });
                assert_eq!(said.iter().filter(|&&c| c == PointClass::Outside).count(), 1, "{p:?}: {said:?}");
            }
        }
    }

    #[test]
    fn nothing_is_asked_through_a_thin_wall_or_across_a_narrow_gap() {
        // A wall .4 mm thick, faces at 0 and .4; the point .02 in from the first.
        let clear = |p: Vec3| p.z.abs().min((p.z - 0.4).abs());
        assert_eq!(further(Vec3::new(0.0, 0.0, 0.02), Vec3::ZERO, &clear), None);
        // One 1.2 mm thick has room for the .5 and no more.
        let clear = |p: Vec3| p.z.abs().min((p.z - 1.2).abs());
        let [q, beside] = further(Vec3::new(0.0, 0.0, 0.02), Vec3::ZERO, &clear).unwrap();
        assert!((q.z - 0.52).abs() < 1e-9 && (beside - q - ACROSS * 0.125).length() < 1e-9, "{q:?} {beside:?}");
        // On the face there is no way off it, and with nothing known of what is near, none is taken.
        assert_eq!((further(Vec3::ZERO, Vec3::ZERO, &clear), further(Vec3::Z, Vec3::ZERO, &|_| f64::NAN)), (None, None));
    }

    #[test]
    fn a_cubes_middle_and_its_second_asks_are_on_the_side_of_every_point_it_answers_for() {
        // Any face is a point the room away or further, so nothing of the way to the middle or
        // to its second and third point may reach that far.
        let mut seen = std::collections::HashSet::new();
        for k in 0..20_000_u32 {
            let x = |a: f64| (f64::from(k) * a).det_sin() * 40.0;
            let (p, room) = (Vec3::new(x(0.71), x(1.37), x(2.11)), 0.4 + f64::from(k % 400) * 0.05);
            let Some(cube) = Cube::about(p, room, 0.01) else {
                assert!(room < 0.25 * 3.0_f64.sqrt(), "{room}");
                continue;
            };
            seen.insert(cube.level);
            let to = (cube.middle() - p).length();
            assert!(to <= room / 2.0 + 1e-12, "{to} of {room}");
            assert!(to + cube.step() < room, "{to} and {} of {room}", cube.step());
            assert!(cube.step() >= FURTHEST_SOLVED, "past a wrong line");
            // Another point of the cube with as much room asks the same one.
            assert_eq!(Cube::about(cube.middle(), room, 0.01), Some(cube));
        }
        assert_eq!(seen.len(), 6, "{seen:?}");
        assert_eq!((Cube::about(Vec3::ZERO, f64::NAN, 0.01), Cube::about(Vec3::new(1e300, 0.0, 0.0), 9.0, 0.01)), (None, None));
        // On a loose body the smallest cube's other two asks would not get past a gap at an edge.
        let level = |room: f64, tolerance: f64| Cube::about(Vec3::ZERO, room, tolerance).map(|c| c.level);
        assert_eq!((level(0.5, 0.09), level(0.5, 0.1), level(0.9, 0.1), level(0.9, 0.2)), (Some(-2), None, Some(-1), None));
    }

    #[test]
    fn a_first_answer_stands_where_nothing_can_be_held_against_it() {
        // No room beside a face, a point on it, or no answer to the second and third ask.
        assert_eq!((step_in(0.02, FURTHEST, 0.01), step_in(f64::NAN, FURTHEST, 0.01), step_in(0.0, FURTHEST, 0.0)), (None, None, None));
        assert_eq!((step_in(0.5, FURTHEST, 0.01), step_in(80.0, FURTHEST_SOLVED, 0.01)), (Some(0.25), Some(FURTHEST_SOLVED)));
        let p = [Vec3::ZERO; 3];
        let mut first = [PointClass::Inside, PointClass::OnBoundary, PointClass::Outside];
        let was = first;
        let steps = [None, Some(0.5), Some(0.5)];
        assert_eq!(held::<()>(&p, &steps, &mut first, &mut |at| Ok(vec![None; at.len()])), Ok(0));
        assert_eq!(first, was);
        // A stop is a stop.
        assert_eq!(held(&p, &steps, &mut first, &mut |_| Err("stopped")), Err("stopped"));
    }

    /// The one point `p` told by `told`, moved by `step`, and whether its first answer was turned.
    fn one(p: Vec3, step: f64, told: &dyn Fn(Vec3) -> PointClass) -> (PointClass, usize) {
        let mut first = [told(p)];
        let turned = held::<()>(&[p], &[Some(step)], &mut first, &mut |at| Ok(at.iter().map(|&p| Some(told(p))).collect()));
        (first[0], turned.unwrap())
    }

    #[test]
    fn a_right_answer_stands_though_a_wall_is_nearer_than_it_was_said_to_be() {
        // Walls through the origin leaning every way round X, the point 0.2 mm off each, either
        // side of it, told 1 mm of room: moved along Y and then along Z, both would cross the one
        // that leans 45 degrees.
        let step = step_in(1.0, FURTHEST, 0.01).unwrap();
        for k in 0..72 {
            let a = f64::from(k) * std::f64::consts::TAU / 72.0;
            let out = Vec3::new(0.0, a.det_cos(), a.det_sin());
            let told = |p: Vec3| if p.dot(out) > 0.0 { PointClass::Outside } else { PointClass::Inside };
            assert_eq!(one(out * 0.2, step, &told), (PointClass::Outside, 0), "leaning {k}");
            assert_eq!(one(out * -0.2, step, &told), (PointClass::Inside, 0), "leaning {k}");
        }
    }

    #[test]
    fn a_gap_along_y_or_z_is_left_by_the_second_point() {
        // Outside everywhere, but told inside on every X line through a gap 1 mm long.
        for along_y in [true, false] {
            let told = |p: Vec3| {
                let (long, across) = if along_y { (p.y, p.z) } else { (p.z, p.y) };
                if long.abs() < 0.5 && across.abs() < 0.025 { PointClass::Inside } else { PointClass::Outside }
            };
            for step in [FURTHEST_SOLVED, FURTHEST] {
                assert_eq!(one(Vec3::new(7.0, 0.0, 0.0), step, &told), (PointClass::Outside, 1), "along Y {along_y}, moved {step}");
            }
        }
    }
}
