//! Which side of a body a point is on by the faces nearest it, beside the kernel's own word.
//!
//! The kernel tells a side by a line cast through the whole body, which a corner or an edge
//! anywhere along it can lead astray. This is a second way that shares nothing with it: how the
//! point lies off its nearest place on the body, against the way the faces there face.
//!
//! Well inside one face, that face's direction says it. On an edge or a corner the nearest place
//! of a point in the air is on an outside edge, and it lies off it within the fan its faces'
//! directions span; of a point in the metal it is on an inside edge, and it lies the opposite
//! way within that fan (one face's direction alone says the wrong side at a thin fin's edge or
//! a narrow slot's). A point that lies neither way off the faces there, as where they do not
//! meet, is not told.

use solidcraft_kernel::Body;
use solidcraft_math::{Vec3, Vec3Geom};

/// How far a point may lie outside the fan and still count as in it, as a share of its distance:
/// the nearest place is solved, and the faces meet at an edge only so closely.
const FAN: f64 = 0.02;

/// Two faces whose directions differ by less than this count as one: a smooth edge.
const SAME_WAY: f64 = 1e-3;

/// Whether a point `off` its nearest place on a body is in it, by the outward directions (unit) of
/// the faces there: `None` where they do not say. That place is stated to `loosely` (mm, 0 for one
/// solved on a face): a corner standing that far out of its faces is the nearest place of points
/// beside it too, to the side of it by up to the root of twice that times their distance.
pub(crate) fn inside(off: Vec3, outward: &[Vec3], loosely: f64) -> Option<bool> {
    let u = off.normalized()?;
    let slack = FAN + (2.0 * loosely / off.length()).sqrt();
    let mut ways: Vec<Vec3> = Vec::new();
    for &n in outward {
        if n.is_finite() && !ways.iter().any(|w| (*w - n).length() < SAME_WAY) {
            ways.push(n);
        }
    }
    match (in_fan(u, &ways, slack), in_fan(-u, &ways, slack)) {
        (true, false) => Some(false),
        (false, true) => Some(true),
        // Neither, or faces back to back that could be a sheet's or a slit's.
        _ => None,
    }
}

/// Whether the unit `u` is a sum of the unit `ways`, none of them taken backward, to within `slack`:
/// of one, two or three of them, as any such sum in space can be made of three.
fn in_fan(u: Vec3, ways: &[Vec3], slack: f64) -> bool {
    let close = |v: Vec3| (u - v).length() <= slack;
    ways.iter().enumerate().any(|(i, &a)| {
        close(a)
            || ways
                .iter()
                .enumerate()
                .skip(i + 1)
                .any(|(j, &b)| of_two(u, a, b).is_some_and(close) || ways.iter().skip(j + 1).any(|&c| of_three(u, a, b, c)))
    })
}

/// The part of `u` in the plane of `a` and `b`, where it is a sum of the two, neither backward.
fn of_two(u: Vec3, a: Vec3, b: Vec3) -> Option<Vec3> {
    let ab = a.dot(b);
    let det = 1.0 - ab * ab;
    if det < 1e-9 {
        return None;
    }
    let (ua, ub) = (u.dot(a), u.dot(b));
    let (s, t) = ((ua - ab * ub) / det, (ub - ab * ua) / det);
    (s >= 0.0 && t >= 0.0).then(|| a * s + b * t)
}

/// Whether `u` is a sum of `a`, `b` and `c`, none backward.
fn of_three(u: Vec3, a: Vec3, b: Vec3, c: Vec3) -> bool {
    let det = a.dot(b.cross(c));
    det.abs() > 1e-9 && [u.dot(b.cross(c)), a.dot(u.cross(c)), a.dot(b.cross(u))].iter().all(|d| d / det >= 0.0)
}

/// The outward directions of `faces` at each of `feet` (a place of the body and the faces that may
/// hold it): only of those that do.
pub(crate) fn outward(body: &Body, feet: &[(Vec3, Vec<usize>)]) -> Vec<Vec<Vec3>> {
    solidcraft_kernel::probe::probe(body, "the faces beside a point", |b| {
        feet.iter()
            .map(|(foot, faces)| {
                let at = [foot.x, foot.y, foot.z];
                faces.iter().filter_map(|&f| b.outward_normal(f, at).and_then(|n| Vec3::new(n[0], n[1], n[2]).normalized())).collect()
            })
            .collect()
    })
    .unwrap_or_else(|_| vec![Vec::new(); feet.len()])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(x: f64, y: f64, z: f64) -> Vec3 {
        Vec3::new(x, y, z)
    }

    #[test]
    fn one_face_says_it_by_the_way_it_faces() {
        assert_eq!(inside(v(0.0, 0.0, 0.01), &[Vec3::Z], 0.0), Some(false));
        assert_eq!(inside(v(0.0, 0.0, -0.01), &[Vec3::Z], 0.0), Some(true));
        // Past the end of a face with none there to meet it: not known.
        assert_eq!(inside(v(0.01, 0.0, 0.01), &[Vec3::Z], 0.0), None);
        assert_eq!((inside(Vec3::ZERO, &[Vec3::Z], 0.0), inside(Vec3::Z, &[], 0.0)), (None, None));
    }

    #[test]
    fn a_loose_corner_says_it_only_from_further_off_than_it_is_loose() {
        let corner = [Vec3::Z, Vec3::X, Vec3::Y];
        // Off a corner that stands .4 out of its place, past the end of one of its faces.
        let past = v(7.0, -0.4, 0.0);
        assert_eq!((inside(past, &corner, 0.0), inside(past, &corner, 0.87)), (None, Some(false)));
        assert_eq!(inside(-past, &corner, 0.87), Some(true));
        assert_eq!(inside(v(0.3, -0.4, 0.0), &corner, 0.87), None);
    }

    #[test]
    fn at_an_edge_all_the_faces_say_it_together() {
        // A block's top and side, and a floor and a wall.
        assert_eq!(inside(v(0.01, 0.0, 0.02), &[Vec3::Z, Vec3::X], 0.0), Some(false));
        assert_eq!(inside(v(-0.01, 0.0, -0.02), &[Vec3::Z, Vec3::X], 0.0), Some(true));
        assert_eq!(inside(v(-0.01, 0.0, 0.02), &[Vec3::Z, Vec3::X], 0.0), None);
        // Three at a corner.
        assert_eq!(inside(v(0.01, 0.02, 0.01), &[Vec3::Z, Vec3::X, Vec3::Y], 0.0), Some(false));
        assert_eq!(inside(v(-0.01, -0.02, -0.01), &[Vec3::Z, Vec3::X, Vec3::Y], 0.0), Some(true));
        // The edge of a face that goes on smoothly into the next.
        assert_eq!(inside(v(0.0, 0.0, 0.02), &[Vec3::Z, v(1e-5, 0.0, 1.0)], 0.0), Some(false));
    }

    #[test]
    fn one_face_alone_would_have_said_it_wrong_at_a_thin_fin_or_slot() {
        // A knife edge up along Z, its two sides 5 degrees apart: right beside its tip a point in
        // the air is behind one of the two.
        let (s, c) = (0.043_619_387_365_336, 0.999_048_221_581_858);
        let (left, right) = (v(-c, 0.0, s), v(c, 0.0, s));
        for off in [v(0.01, 0.0, 0.002), v(-0.01, 0.0, 0.002), v(0.0, 0.0, 0.01)] {
            assert_eq!(inside(off, &[left, right], 0.0), Some(false), "{off:?}");
            assert_eq!(inside(-off, &[left, right], 0.0), Some(true), "{off:?}");
        }
        assert!(v(0.01, 0.0, 0.0001).dot(left) < 0.0);
        // Back to back, as a sheet's two sides: either could be.
        assert_eq!(inside(v(0.01, 0.0, 0.0), &[Vec3::X, -Vec3::X], 0.0), None);
    }
}
