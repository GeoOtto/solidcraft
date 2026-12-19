//! The small amount of linear algebra kinematics needs: vectors, 3x3 rotations and rigid poses.
//!
//! Kept here rather than taken from `solidcraft-math` so the crate depends on `cam-model` alone
//! (plain `[f64; 3]` values, as the model carries them) and builds on its own for the post and
//! the simulation.

use cad_geom::det::DetMath;
use serde::{Deserialize, Serialize};

pub use solidcraft_cam_model::Vec3;

/// A 3x3 matrix, row-major: `m[row][column]`.
pub type Mat3 = [[f64; 3]; 3];

pub const IDENTITY: Mat3 = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];

#[must_use]
pub fn add(a: Vec3, b: Vec3) -> Vec3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

#[must_use]
pub fn sub(a: Vec3, b: Vec3) -> Vec3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

#[must_use]
pub fn scale(a: Vec3, s: f64) -> Vec3 {
    [a[0] * s, a[1] * s, a[2] * s]
}

#[must_use]
pub fn dot(a: Vec3, b: Vec3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

#[must_use]
pub fn cross(a: Vec3, b: Vec3) -> Vec3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

#[must_use]
pub fn norm(a: Vec3) -> f64 {
    dot(a, a).sqrt()
}

#[must_use]
pub fn is_finite(a: Vec3) -> bool {
    a.iter().all(|v| v.is_finite())
}

/// The unit vector along `a`, or `None` when `a` is not finite or shorter than `min_len`.
#[must_use]
pub fn unit(a: Vec3, min_len: f64) -> Option<Vec3> {
    let l = norm(a);
    (is_finite(a) && l.is_finite() && l > min_len).then(|| scale(a, 1.0 / l))
}

#[must_use]
pub fn mat_vec(m: &Mat3, v: Vec3) -> Vec3 {
    [dot(m[0], v), dot(m[1], v), dot(m[2], v)]
}

#[must_use]
pub fn transpose(m: &Mat3) -> Mat3 {
    [[m[0][0], m[1][0], m[2][0]], [m[0][1], m[1][1], m[2][1]], [m[0][2], m[1][2], m[2][2]]]
}

#[must_use]
pub fn mat_mul(a: &Mat3, b: &Mat3) -> Mat3 {
    let bt = transpose(b);
    [
        [dot(a[0], bt[0]), dot(a[0], bt[1]), dot(a[0], bt[2])],
        [dot(a[1], bt[0]), dot(a[1], bt[1]), dot(a[1], bt[2])],
        [dot(a[2], bt[0]), dot(a[2], bt[1]), dot(a[2], bt[2])],
    ]
}

/// The matrix whose columns are `x`, `y`, `z`.
#[must_use]
pub fn from_columns(x: Vec3, y: Vec3, z: Vec3) -> Mat3 {
    [[x[0], y[0], z[0]], [x[1], y[1], z[1]], [x[2], y[2], z[2]]]
}

#[must_use]
pub fn column(m: &Mat3, i: usize) -> Vec3 {
    match i {
        0 => [m[0][0], m[1][0], m[2][0]],
        1 => [m[0][1], m[1][1], m[2][1]],
        _ => [m[0][2], m[1][2], m[2][2]],
    }
}

#[must_use]
pub fn determinant(m: &Mat3) -> f64 {
    dot(m[0], cross(m[1], m[2]))
}

/// The inverse of `m`, or `None` when it is singular (determinant below `1e-12`) or not finite.
#[must_use]
pub fn inverse(m: &Mat3) -> Option<Mat3> {
    let det = determinant(m);
    if !(det.abs() > 1e-12) || !det.is_finite() {
        return None;
    }
    // Rows of the inverse are the cross products of the columns, over the determinant.
    let (c0, c1, c2) = (column(m, 0), column(m, 1), column(m, 2));
    let r0 = scale(cross(c1, c2), 1.0 / det);
    let r1 = scale(cross(c2, c0), 1.0 / det);
    let r2 = scale(cross(c0, c1), 1.0 / det);
    Some([r0, r1, r2])
}

/// The rotation by `angle` radians about the unit axis `k`, right-handed (Rodrigues' formula).
#[must_use]
pub fn rotation(k: Vec3, angle: f64) -> Mat3 {
    let (s, c) = angle.det_sin_cos();
    let t = 1.0 - c;
    let [x, y, z] = k;
    [
        [c + t * x * x, t * x * y - s * z, t * x * z + s * y],
        [t * x * y + s * z, c + t * y * y, t * y * z - s * x],
        [t * x * z - s * y, t * y * z + s * x, c + t * z * z],
    ]
}

/// A rigid placement: a point `p` local to the body is at `rotation * p + origin` in the parent
/// (machine) frame. `rotation` is row-major and proper (no reflection).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Pose {
    pub origin: Vec3,
    pub rotation: Mat3,
}

impl Pose {
    pub const IDENTITY: Pose = Pose { origin: [0.0; 3], rotation: IDENTITY };

    /// Where the local point `p` is in the parent frame.
    #[must_use]
    pub fn point(&self, p: Vec3) -> Vec3 {
        add(mat_vec(&self.rotation, p), self.origin)
    }

    /// Where the local direction `v` points in the parent frame.
    #[must_use]
    pub fn vector(&self, v: Vec3) -> Vec3 {
        mat_vec(&self.rotation, v)
    }

    /// `self` after `inner`: a point local to `inner`'s body, through `inner`, then through `self`.
    #[must_use]
    pub fn compose(&self, inner: &Pose) -> Pose {
        Pose { origin: self.point(inner.origin), rotation: mat_mul(&self.rotation, &inner.rotation) }
    }

    /// The inverse placement (rotation transposed).
    #[must_use]
    pub fn inverse(&self) -> Pose {
        let rt = transpose(&self.rotation);
        Pose { origin: scale(mat_vec(&rt, self.origin), -1.0), rotation: rt }
    }

    /// The turn by `angle` about the line through `pivot` along the unit `axis`.
    #[must_use]
    pub fn about_line(pivot: Vec3, axis: Vec3, angle: f64) -> Pose {
        let r = rotation(axis, angle);
        Pose { origin: sub(pivot, mat_vec(&r, pivot)), rotation: r }
    }

    #[must_use]
    pub fn translation(t: Vec3) -> Pose {
        Pose { origin: t, rotation: IDENTITY }
    }
}

/// `angle` wrapped into `(-pi, pi]`.
#[must_use]
pub fn wrap_pi(angle: f64) -> f64 {
    use std::f64::consts::{PI, TAU};
    let a = angle.rem_euclid(TAU);
    if a > PI { a - TAU } else { a }
}

/// The angle that turns `u` onto `v` about the unit axis `k`, from their parts normal to `k`
/// (Paden-Kahan subproblem 1). `None` when either has no part normal to `k` (longer than
/// `min_len`), which is when the angle is free.
#[must_use]
pub fn angle_about(k: Vec3, u: Vec3, v: Vec3, min_len: f64) -> Option<f64> {
    let up = sub(u, scale(k, dot(k, u)));
    let vp = sub(v, scale(k, dot(k, v)));
    if !(norm(up) > min_len) || !(norm(vp) > min_len) {
        return None;
    }
    Some(dot(k, cross(up, vp)).det_atan2(dot(up, vp)))
}
