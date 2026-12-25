//! How far a point is from a straight or round edge, written out: the comparison of two versions
//! of a part ([`crate::rev_match`]) asks it a hundred thousand times.
//!
//! Not upstream (Millmold's comparison of a customer's new revision). No recursion.

use crate::vec_geom::Vec3Geom;
use cad_values::Vec3;

/// The edge's own points must lie this close to the line or circle it is taken for (mm).
const FITS: f64 = 1e-6;

/// An edge that is a piece of a line or a circle.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Track {
    /// From one end to the other.
    Line(Vec3, Vec3),
    /// A circle or an arc of it.
    Round {
        /// Its middle.
        center: Vec3,
        /// Its unit axis.
        axis: Vec3,
        /// Its radius.
        radius: f64,
        /// An arc's two ends, and the way from the chord between them to its middle. `None` for
        /// the whole circle.
        arc: Option<[Vec3; 3]>,
    },
}

impl Track {
    /// The straight edge along `points`, `None` when it is not one.
    #[must_use]
    pub fn line(points: &[Vec3]) -> Option<Track> {
        let (a, b) = (*points.first()?, *points.last()?);
        let out = Track::Line(a, b);
        ((b - a).len() > FITS && out.fits(points)).then_some(out)
    }

    /// The round edge along `points`, from the first to the last, `None` when it is not on that
    /// circle.
    #[must_use]
    pub fn round(center: Vec3, axis: Vec3, radius: f64, points: &[Vec3]) -> Option<Track> {
        let axis = axis.normalized()?;
        let (a, b) = (*points.first()?, *points.last()?);
        let middle = *points.get(points.len() / 2)?;
        let chord = b - a;
        let arc = if chord.len() <= FITS {
            None
        } else {
            let way = axis.cross(chord).normalized()?;
            let off = (middle - a).dot(way);
            // An arc all but closed, or all but straight: which side is its own is not sure.
            if off.abs() <= 1e-3 * radius || chord.len() <= 1e-3 * radius {
                return None;
            }
            Some([a, b, if off < 0.0 { -way } else { way }])
        };
        let out = Track::Round {
            center,
            axis,
            radius,
            arc,
        };
        (radius > FITS && points.len() > 2 && out.fits(points)).then_some(out)
    }

    fn fits(&self, points: &[Vec3]) -> bool {
        points.iter().all(|p| self.distance(*p) <= FITS)
    }

    /// How far `p` is from the edge.
    #[must_use]
    pub fn distance(&self, p: Vec3) -> f64 {
        match *self {
            Track::Line(a, b) => {
                let along = b - a;
                let t = ((p - a).dot(along) / along.len2()).clamp(0.0, 1.0);
                (p - a - along * t).len()
            }
            Track::Round {
                center,
                axis,
                radius,
                arc,
            } => {
                let up = (p - center).dot(axis);
                let flat = p - center - axis * up;
                let near = flat.normalized().map(|d| center + d * radius);
                let to_circle = Vec3::new(flat.len() - radius, up, 0.0).len();
                match (arc, near) {
                    (Some([a, b, way]), Some(q)) if (q - a).dot(way) < 0.0 => {
                        (p - a).len().min((p - b).len())
                    }
                    _ => to_circle,
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::det;

    fn turn(from: f64, by: f64, n: usize) -> Vec<Vec3> {
        let at = |i: usize| det::sin_cos(from + by * i as f64 / n as f64);
        let point = |(s, c): (f64, f64)| Vec3::new(3.0 + 5.0 * c, 4.0 + 5.0 * s, 7.0);
        (0..=n).map(|i| point(at(i))).collect()
    }

    /// Against the nearest of many points on the edge itself, all round it, near it and far off.
    #[test]
    fn a_round_edge_is_as_far_as_the_nearest_of_its_points() {
        let whole = std::f64::consts::TAU;
        for (from, by) in [(0.3, 1.1), (2.0, 3.0), (5.0, 4.4), (1.0, 6.0), (0.0, whole)] {
            let edge = turn(from, by, 12);
            let t = Track::round(Vec3::new(3.0, 4.0, 7.0), Vec3::Z, 5.0, &edge).unwrap();
            let fine = turn(from, by, 20_000);
            for p in turn(0.1, whole, 37) {
                for (off, up) in [(0.6, 0.0), (0.999, 0.02), (1.7, -3.0)] {
                    let c = Vec3::new(3.0, 4.0, 7.0);
                    let p = c + (p - c) * off + Vec3::Z * up;
                    let near = fine
                        .iter()
                        .map(|q| (*q - p).len())
                        .fold(f64::INFINITY, f64::min);
                    let told = t.distance(p);
                    assert!(told <= near + 1e-9 && near - told < 1e-3, "{told} {near}");
                }
            }
        }
    }

    #[test]
    fn a_straight_edge_ends_at_its_ends() {
        let t = Track::line(&[Vec3::ZERO, Vec3::X * 4.0, Vec3::X * 10.0]).unwrap();
        assert!((t.distance(Vec3::new(5.0, 2.0, 0.0)) - 2.0).abs() < 1e-12);
        assert!((t.distance(Vec3::new(13.0, 4.0, 0.0)) - 5.0).abs() < 1e-12);
        assert!((t.distance(Vec3::new(-3.0, 0.0, 4.0)) - 5.0).abs() < 1e-12);
    }

    /// What is nearly a line or that circle is not taken for one.
    #[test]
    fn an_edge_that_only_comes_near_is_not_taken_for_one() {
        let bowed = [Vec3::ZERO, Vec3::new(5.0, 1e-3, 0.0), Vec3::X * 10.0];
        assert_eq!(Track::line(&bowed), None);
        let mut edge = turn(0.0, 2.0, 12);
        if let Some(p) = edge.get_mut(5) {
            p.z += 1e-3;
        }
        assert_eq!(
            Track::round(Vec3::new(3.0, 4.0, 7.0), Vec3::Z, 5.0, &edge),
            None
        );
    }
}
