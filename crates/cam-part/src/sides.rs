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

use solidcraft_kernel::PointClass;
use solidcraft_math::Vec3;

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
    use solidcraft_math::Vec3Geom;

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
            let out = Vec3::new(0.0, a.cos(), a.sin());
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
