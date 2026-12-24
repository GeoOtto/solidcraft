//! Circular and helical arcs: sweep, points along them, and how finely to cut them into lines.

use cad_geom::det::DetMath;
use cad_values::Vec3;
use solidcraft_math::Vec3Geom;

/// How far the start and end may differ in radius, mm, and still be one arc.
const RADIUS_TOLERANCE: f64 = 0.002;
/// The most lines one arc becomes, so a tiny tolerance cannot make an endless program.
pub(crate) const MAX_SEGMENTS: usize = 20_000;

/// An arc from `start` about `center`, turning `sweep` radians about `normal` (positive is
/// counter-clockwise seen from +normal) while rising `rise` along it.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Arc {
    pub start: Vec3,
    pub center: Vec3,
    pub normal: Vec3,
    pub radius: f64,
    pub sweep: f64,
    pub rise: f64,
    radial: Vec3,
}

impl Arc {
    /// The arc from `start` to `end`; a start and end at the same angle make a full turn.
    pub(crate) fn new(start: Vec3, end: Vec3, center: Vec3, normal: Vec3, ccw: bool) -> Result<Self, String> {
        let n = normal.normalized().ok_or_else(|| "an arc's normal has no direction".to_string())?;
        let s = start - center;
        let e = end - center;
        let s_h = s.dot(n);
        let e_h = e.dot(n);
        let sp = s - n * s_h;
        let ep = e - n * e_h;
        let rs = sp.len();
        let re = ep.len();
        if !(rs > RADIUS_TOLERANCE) {
            return Err("an arc's start is at its centre".to_string());
        }
        if (rs - re).abs() > RADIUS_TOLERANCE.max(rs * 1.0e-7) {
            return Err(format!("an arc's start and end are {:.4} mm and {:.4} mm from its centre; they must be equal", rs, re));
        }
        let angle = n.dot(sp.cross(ep)).det_atan2(sp.dot(ep));
        let tau = std::f64::consts::TAU;
        let mut sweep = if ccw { angle.rem_euclid(tau) } else { -(-angle).rem_euclid(tau) };
        // Same angle at both ends: a full turn (a circle, or one turn of a helix).
        if (sweep.abs() * rs) < 1.0e-6 {
            sweep = if ccw { tau } else { -tau };
        }
        Ok(Self { start, center, normal: n, radius: rs, sweep, rise: e_h - s_h, radial: sp })
    }

    /// The point a fraction `t` (0 to 1) along the arc.
    pub(crate) fn point(&self, t: f64) -> Vec3 {
        let a = self.sweep * t;
        let rotated = self.radial * a.det_cos() + self.normal.cross(self.radial) * a.det_sin();
        self.center + self.normal * (self.start - self.center).dot(self.normal) + self.normal * (self.rise * t) + rotated
    }

    /// The lowest Z along the arc: its bottom where the sweep passes it, else the lower end.
    pub(crate) fn lowest_z(&self) -> f64 {
        // Height over the turn: radial.z cos(a) + side.z sin(a), least at half a turn past its peak.
        let side = self.normal.cross(self.radial);
        let bottom = (-side.z).det_atan2(-self.radial.z);
        let tau = std::f64::consts::TAU;
        let turned = if self.sweep >= 0.0 { bottom.rem_euclid(tau) } else { -(-bottom).rem_euclid(tau) };
        let ends = self.start.z.min(self.point(1.0).z);
        if turned.abs() < self.sweep.abs() { ends.min(self.point(turned / self.sweep).z) } else { ends }
    }

    /// How many lines keep every chord within `tolerance` of the arc.
    pub(crate) fn segments(&self, tolerance: f64) -> Result<usize, String> {
        let tol = if tolerance.is_finite() && tolerance > 0.0 { tolerance } else { 0.002 };
        let max_step = if tol >= self.radius { std::f64::consts::PI } else { 2.0 * (1.0 - tol / self.radius).det_acos() };
        let n = (self.sweep.abs() / max_step.max(1.0e-9)).ceil();
        if !n.is_finite() || n > MAX_SEGMENTS as f64 {
            return Err(format!("an arc would need more than {MAX_SEGMENTS} lines at this chord tolerance"));
        }
        Ok((n as usize).max(1))
    }

    /// The arc cut into `n` equal arcs (or lines' end points): the end of each piece.
    pub(crate) fn ends(&self, n: usize) -> Vec<Vec3> {
        let n = n.max(1);
        (1..=n).map(|i| self.point(i as f64 / n as f64)).collect()
    }
}
