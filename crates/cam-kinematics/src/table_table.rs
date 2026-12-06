//! Kinematics of a table-table five-axis machine: three linear axes carry the spindle, two rotary
//! axes carry the part (the Haas UMC's B tilt and C rotary).
//!
//! The model. The spindle points along machine +Z and only translates. The table chain is
//! `table_axes[0]` (nearer the frame, B on a UMC) carrying `table_axes[1]` (C), carrying the part.
//! Each rotary axis is given at the all-zero pose by a unit `direction` and a `pivot` point, and a
//! positive angle turns the table right-handed about `direction`. So the sign convention of a real
//! machine is data in its [`Machine`], never code here.
//!
//! A point `w` of the WCS sits, with the rotaries at `angles`, at
//! `T(angles) * (work.origin + work.rotation * w)` in machine coordinates, where
//! `T = A0(angles[0]) * A1(angles[1])` and `Ai` turns about rotary axis `i`'s line. The tool
//! axis (tip to shank) is machine +Z, so a tool axis `a` given in the WCS is reached when
//! `R(angles) * work.rotation * a = +Z`; that is the inverse problem [`TableTable::solve`] answers,
//! exactly (Paden-Kahan subproblem 2), with both solutions, unwinding and limits.

use std::f64::consts::TAU;

use serde::{Deserialize, Serialize};
use solidcraft_cam_model::{Axis, AxisKind, Machine, RotaryLimits};

use crate::frame::{self, IDENTITY, Mat3, Pose, Vec3, add, angle_about, cross, dot, from_columns, mat_mul, mat_vec, norm, scale, sub, unit, wrap_pi};

/// How short a direction may be before it counts as no direction at all.
const MIN_DIR: f64 = 1e-9;
/// How far from parallel two rotary axes must be (1 - |cos|) for a table-table machine.
const PARALLEL_TOL: f64 = 1e-9;
/// Default angle, radians, within which the tool axis counts as along the last rotary axis, where
/// that axis's angle is free (the B = 0 singularity on a B/C machine). 1e-6 rad moves the tool
/// axis by at most 2e-6 rad, far below any machine's resolution.
pub const DEFAULT_SINGULAR_TOLERANCE: f64 = 1e-6;

/// Where the work coordinate system sits on the table with every rotary at zero: the probed work
/// offset (G54 and so on) in machine coordinates. `rotation`'s columns are the WCS X, Y and Z axes
/// in machine coordinates (row-major storage).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct WorkOffset {
    pub origin: Vec3,
    pub rotation: Mat3,
}

impl Default for WorkOffset {
    fn default() -> Self {
        WorkOffset { origin: [0.0; 3], rotation: IDENTITY }
    }
}

impl WorkOffset {
    /// A work offset at `origin` with no rotation (the usual probed G54).
    #[must_use]
    pub fn at(origin: Vec3) -> Self {
        WorkOffset { origin, rotation: IDENTITY }
    }

    /// A work offset from its origin and its X and Z axes in machine coordinates (Y = Z x X).
    pub fn from_axes(origin: Vec3, x_axis: Vec3, z_axis: Vec3) -> Result<Self, KinematicsError> {
        let (x, z) = orthonormal_xz(x_axis, z_axis)?;
        if !frame::is_finite(origin) {
            return Err(KinematicsError::InvalidInput("work offset origin is not finite".into()));
        }
        Ok(WorkOffset { origin, rotation: from_columns(x, cross(z, x), z) })
    }

    fn pose(&self) -> Pose {
        Pose { origin: self.origin, rotation: self.rotation }
    }
}

/// Which of the two inverse solutions to take when nothing earlier decides.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TiltPreference {
    /// The first rotary (B) at zero or positive: the UMC's larger range.
    #[default]
    Positive,
    /// The first rotary at zero or negative.
    Negative,
    /// The smaller tilt, whatever its sign.
    Smallest,
}

/// One answer of the inverse problem: rotary angles in `table_axes` order (radians).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RotarySolution {
    pub angles: Vec<f64>,
    /// Every angle inside its axis's limits.
    pub in_limits: bool,
    /// The tool axis is along the last rotary axis, so that axis's angle was free and was kept at
    /// the previous value (or 0).
    pub singular: bool,
}

/// A tilted work plane for 3+2 machining, after the table has turned to `angles`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TiltedPlane {
    /// Rotary angles in `table_axes` order (radians).
    pub angles: Vec<f64>,
    /// The plane's X, Y and Z axes as columns, in machine-aligned axes after the turn. Z is +Z.
    pub rotation: Mat3,
    /// The plane's origin after the turn, about the WCS origin, in machine-aligned axes (the
    /// coordinates Haas DWO, G254, expects for it).
    pub origin: Vec3,
}

/// A joint outside its travel.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LimitViolation {
    /// Index in the joint vector (head axes, then table axes).
    pub index: usize,
    pub address: char,
    pub value: f64,
    pub min: Option<f64>,
    pub max: Option<f64>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum KinematicsError {
    /// The machine is not a table-table machine this solver handles, or its data is unusable.
    UnsupportedMachine(String),
    /// An input (point, axis, angles) is not finite, has no length, or has the wrong size.
    InvalidInput(String),
    /// No rotary angles turn this tool axis onto the spindle at all.
    Unreachable { axis: Vec3 },
    /// Every solution has a rotary outside its limits. `solutions` are the candidates found.
    OutOfLimits { axis: Vec3, solutions: Vec<Vec<f64>> },
}

impl std::fmt::Display for KinematicsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            KinematicsError::UnsupportedMachine(why) => write!(f, "unsupported machine: {why}"),
            KinematicsError::InvalidInput(why) => write!(f, "invalid input: {why}"),
            KinematicsError::Unreachable { axis } => write!(f, "no rotary angles reach tool axis {axis:?}"),
            KinematicsError::OutOfLimits { axis, solutions } => {
                write!(f, "tool axis {axis:?} needs rotary angles outside the limits: {solutions:?} (radians)")
            }
        }
    }
}

impl std::error::Error for KinematicsError {}

#[derive(Clone, Debug)]
struct Linear {
    address: char,
    direction: Vec3,
    limits: RotaryLimits,
}

#[derive(Clone, Debug)]
struct Rotary {
    address: char,
    direction: Vec3,
    pivot: Vec3,
    limits: RotaryLimits,
}

/// A table-table five-axis machine with a work offset and a tool length, ready to solve.
#[derive(Clone, Debug)]
pub struct TableTable {
    head: Vec<Linear>,
    /// Maps a control-point position (machine coordinates) to the linear joint values.
    head_inverse: Mat3,
    rotary: [Rotary; 2],
    work: WorkOffset,
    spindle: Vec3,
    tool_length: f64,
    preference: TiltPreference,
    singular_tolerance: f64,
    nominal_pivot: bool,
}

impl TableTable {
    /// The kinematics of `machine` with the WCS at `work`. The machine needs exactly three linear
    /// head axes (independent directions) and exactly two rotary table axes (not parallel).
    pub fn new(machine: &Machine, work: WorkOffset) -> Result<Self, KinematicsError> {
        let unsupported = |why: String| KinematicsError::UnsupportedMachine(format!("{}: {why}", machine.id));
        if machine.head_axes.len() != 3 {
            return Err(unsupported(format!("expected 3 head axes, found {}", machine.head_axes.len())));
        }
        let mut head = Vec::with_capacity(3);
        for axis in &machine.head_axes {
            if axis.kind != AxisKind::Linear {
                return Err(unsupported(format!("head axis {} is rotary; only table-table machines are handled", axis.address)));
            }
            check_limits(axis).map_err(unsupported)?;
            let direction = unit(axis.direction, MIN_DIR).ok_or_else(|| unsupported(format!("axis {} has no direction", axis.address)))?;
            head.push(Linear { address: axis.address, direction, limits: axis.limits });
        }
        let dirs = match head.as_slice() {
            [a, b, c] => from_columns(a.direction, b.direction, c.direction),
            _ => return Err(unsupported("expected 3 head axes".into())),
        };
        let head_inverse = frame::inverse(&dirs).ok_or_else(|| unsupported("the head axes do not span space".into()))?;

        let rotary = match machine.table_axes.as_slice() {
            [first, second] => [rotary_of(first).map_err(unsupported)?, rotary_of(second).map_err(unsupported)?],
            other => return Err(unsupported(format!("expected 2 table axes, found {}", other.len()))),
        };
        if 1.0 - dot(rotary[0].direction, rotary[1].direction).abs() < PARALLEL_TOL {
            return Err(unsupported("the two rotary axes are parallel".into()));
        }
        check_work(&work)?;
        Ok(TableTable {
            head,
            head_inverse,
            rotary,
            work,
            spindle: [0.0, 0.0, 1.0],
            tool_length: 0.0,
            preference: TiltPreference::default(),
            singular_tolerance: DEFAULT_SINGULAR_TOLERANCE,
            nominal_pivot: crate::umc::pivot_is_nominal(machine),
        })
    }

    /// The same machine with the control point `length` mm up the spindle from the tool tip, so
    /// linear joints are gauge-line positions (what machine travel limits are measured on).
    pub fn with_tool_length(mut self, length: f64) -> Result<Self, KinematicsError> {
        if !length.is_finite() {
            return Err(KinematicsError::InvalidInput("tool length is not finite".into()));
        }
        self.tool_length = length;
        Ok(self)
    }

    #[must_use]
    pub fn with_preference(mut self, preference: TiltPreference) -> Self {
        self.preference = preference;
        self
    }

    /// The angle (radians) within which the tool axis counts as along the last rotary axis.
    pub fn with_singular_tolerance(mut self, tolerance: f64) -> Result<Self, KinematicsError> {
        if !(tolerance >= 0.0) || !tolerance.is_finite() {
            return Err(KinematicsError::InvalidInput("singular tolerance must be finite and not negative".into()));
        }
        self.singular_tolerance = tolerance;
        Ok(self)
    }

    /// True while the rotary pivot is a placeholder, not the machine's measured MRZP (see
    /// [`crate::umc::with_mrzp`]). Travel checks and machine simulation are then nominal: say so
    /// wherever they are shown, and never report them as a pass.
    #[must_use]
    pub fn pivot_is_nominal(&self) -> bool {
        self.nominal_pivot
    }

    #[must_use]
    pub fn work_offset(&self) -> WorkOffset {
        self.work
    }

    #[must_use]
    pub fn tool_length(&self) -> f64 {
        self.tool_length
    }

    /// Joints in a full joint vector: head axes, then table axes.
    #[must_use]
    pub fn joint_count(&self) -> usize {
        self.head.len() + self.rotary.len()
    }

    /// The posted addresses in joint order, for example `['X', 'Y', 'Z', 'B', 'C']`.
    #[must_use]
    pub fn addresses(&self) -> Vec<char> {
        self.head.iter().map(|a| a.address).chain(self.rotary.iter().map(|r| r.address)).collect()
    }

    /// The rotary (table) axes' posted addresses in joint order, for example `['B', 'C']`.
    #[must_use]
    pub fn rotary_addresses(&self) -> Vec<char> {
        self.rotary.iter().map(|r| r.address).collect()
    }

    /// Every rotary solution for a tool axis given in the WCS (unit, tip to shank), in limits or
    /// not, each unwound towards `previous` (rotary angles in `table_axes` order). At most two.
    pub fn rotary_solutions(&self, tool_axis_wcs: Vec3, previous: Option<&[f64]>) -> Result<Vec<RotarySolution>, KinematicsError> {
        let previous = rotary_previous(previous)?;
        let a = unit(tool_axis_wcs, MIN_DIR).ok_or_else(|| KinematicsError::InvalidInput(format!("tool axis {tool_axis_wcs:?} has no direction")))?;
        // The tool axis on the table at the all-zero pose, and where it must end up.
        let u = mat_vec(&self.work.rotation, a);
        let q = self.spindle;
        let (w1, w2) = (self.rotary[0].direction, self.rotary[1].direction);

        // Paden-Kahan subproblem 2: R1(t1) R2(t2) u = q. The middle vector z = R2(t2) u keeps its
        // component along w2 (that of u) and z = R1(-t1) q keeps its component along w1 (that of q).
        let cw = dot(w1, w2);
        let denom = 1.0 - cw * cw;
        let alpha = (dot(w1, q) - cw * dot(w2, u)) / denom;
        let beta = (dot(w2, u) - cw * dot(w1, q)) / denom;
        let n = cross(w1, w2);
        let g2 = (1.0 - alpha * alpha - beta * beta - 2.0 * alpha * beta * cw) / dot(n, n);
        if !g2.is_finite() || g2 < -1e-12 {
            return Err(KinematicsError::Unreachable { axis: tool_axis_wcs });
        }
        let g = g2.max(0.0).sqrt();
        let gammas: &[f64] = if g < 1e-12 { &[0.0] } else { &[g, -g] };

        let min_len = self.singular_tolerance.sin().max(1e-15);
        let mut out = Vec::with_capacity(2);
        for &gamma in gammas {
            let z = add(add(scale(w1, alpha), scale(w2, beta)), scale(n, gamma));
            let (t2, singular2) = match angle_about(w2, u, z, min_len) {
                Some(t) => (Some(t), false),
                None => (None, true),
            };
            let (t1, singular1) = match angle_about(w1, z, q, min_len) {
                Some(t) => (Some(t), false),
                None => (None, true),
            };
            let t1 = self.place(0, t1, previous.map(|p| p[0]));
            let t2 = self.place(1, t2, previous.map(|p| p[1]));
            let in_limits = within(self.rotary[0].limits, t1) && within(self.rotary[1].limits, t2);
            out.push(RotarySolution { angles: vec![t1, t2], in_limits, singular: singular1 || singular2 });
        }
        Ok(out)
    }

    /// The rotary angles (radians, `table_axes` order: B then C on a UMC) that turn the tool axis
    /// given in the WCS onto the spindle, inside the limits. `previous` (rotary angles) picks the
    /// solution nearest to it and unwinds a continuous axis to the nearest turn; without it the
    /// [`TiltPreference`] decides. At the singularity (tool axis along C) C keeps `previous`.
    ///
    /// Wind-up: a continuous axis is kept on the turn nearest `previous` with no bound, so over a
    /// long simultaneous program C can run to many turns. That is the true motion; how it is
    /// posted (Haas rotary rollover, shortest-path or wrapped output) is the post's decision.
    /// Near the singularity but outside the tolerance, C still turns fast for a small change of
    /// tool axis; simultaneous strategies must smooth there.
    pub fn solve(&self, tool_axis_wcs: Vec3, previous: Option<&[f64]>) -> Result<Vec<f64>, KinematicsError> {
        let solutions = self.rotary_solutions(tool_axis_wcs, previous)?;
        let prev = rotary_previous(previous)?;
        let best = solutions
            .iter()
            .filter(|s| s.in_limits)
            .min_by(|a, b| self.rank(a, prev).total_cmp(&self.rank(b, prev)).then_with(|| tie(a).total_cmp(&tie(b))));
        match best {
            Some(s) => Ok(s.angles.clone()),
            None => Err(KinematicsError::OutOfLimits { axis: tool_axis_wcs, solutions: solutions.into_iter().map(|s| s.angles).collect() }),
        }
    }

    /// The table's placement (the body the last rotary carries) at `angles`, in machine coordinates.
    #[must_use]
    pub fn table_pose(&self, angles: &[f64]) -> Pose {
        let (t1, t2) = (angle_at(angles, 0), angle_at(angles, 1));
        self.rotary_pose(0, t1).compose(&self.rotary_pose(1, t2))
    }

    /// Where the WCS is at `angles`: a WCS point `w` is at `pose.point(w)` in machine coordinates.
    #[must_use]
    pub fn wcs_pose(&self, angles: &[f64]) -> Pose {
        self.table_pose(angles).compose(&self.work.pose())
    }

    /// Where a point or direction fixed to the table, given in the WCS at the all-zero pose, ends
    /// up in machine-aligned axes after the table turns to `angles`, turning about the WCS origin
    /// only (the pivot's shift is the control's job under DWO and TCPC). About the WCS origin a
    /// point and a direction move by the same linear map, so one function serves both.
    #[must_use]
    pub fn table_rotate(&self, angles: &[f64], v: Vec3) -> Vec3 {
        let r = mat_mul(&self.table_pose(angles).rotation, &self.work.rotation);
        mat_vec(&r, v)
    }

    /// The 3+2 answer for a work plane given in the WCS by its origin and its X and Z axes: the
    /// rotary angles that put its Z along the spindle and the plane's frame after the turn.
    pub fn tilted_plane(&self, origin: Vec3, x_axis: Vec3, z_axis: Vec3, previous: Option<&[f64]>) -> Result<TiltedPlane, KinematicsError> {
        if !frame::is_finite(origin) {
            return Err(KinematicsError::InvalidInput("plane origin is not finite".into()));
        }
        let (x, z) = orthonormal_xz(x_axis, z_axis)?;
        let angles = self.solve(z, previous)?;
        let y = cross(z, x);
        let rotation = from_columns(self.table_rotate(&angles, x), self.table_rotate(&angles, y), self.table_rotate(&angles, z));
        let origin = self.table_rotate(&angles, origin);
        Ok(TiltedPlane { angles, rotation, origin })
    }

    /// The tool axis in the WCS (unit, tip to shank) when the rotaries are at `angles`
    /// (`table_axes` order, radians): the spindle direction carried back through the table's
    /// turn. The axis only; [`TableTable::forward`] gives the tip too.
    pub fn tool_axis_at(&self, angles: &[f64]) -> Result<Vec3, KinematicsError> {
        let angles = rotary_angles(angles)?;
        Ok(self.wcs_pose(&angles).inverse().vector(self.spindle))
    }

    /// The 3+2 plane for rotaries set at `angles` (`table_axes` order, radians), [`TableTable::tilted_plane`]
    /// run backwards: its Z is the WCS direction the table turns onto the spindle there
    /// ([`TableTable::tool_axis_at`]), its X `plane_x` made square to that Z, its origin `origin`
    /// (WCS). The 4th-axis indexed operation runs one of these per C position.
    ///
    /// # Errors
    /// [`KinematicsError::OutOfLimits`] for an angle outside its rotary's travel;
    /// [`KinematicsError::InvalidInput`] for a value that is not finite, or a `plane_x` along the
    /// plane's Z (it projects to nothing, so the plane has no X).
    pub fn index_plane(&self, angles: &[f64], origin: Vec3, plane_x: Vec3) -> Result<TiltedPlane, KinematicsError> {
        let z = self.tool_axis_at(angles)?;
        let angles = rotary_angles(angles)?.to_vec();
        if !frame::is_finite(origin) {
            return Err(KinematicsError::InvalidInput("plane origin is not finite".into()));
        }
        if !self.rotary.iter().zip(&angles).all(|(r, a)| within(r.limits, *a)) {
            return Err(KinematicsError::OutOfLimits { axis: z, solutions: vec![angles] });
        }
        let (x, z) = orthonormal_xz(plane_x, z)?;
        let y = cross(z, x);
        let rotation = from_columns(self.table_rotate(&angles, x), self.table_rotate(&angles, y), self.table_rotate(&angles, z));
        let origin = self.table_rotate(&angles, origin);
        Ok(TiltedPlane { angles, rotation, origin })
    }

    /// The rotary angles for a tool axis given in the WCS with one rotary held: `lock` is
    /// (index in `table_axes`, angle in radians), so `(0, b)` holds B at `b` on a UMC, as the
    /// 4th-axis operations do. The held rotary comes back exactly at its angle; the other is the
    /// one angle that turns the axis onto the spindle (Paden-Kahan subproblem 1), unwound towards
    /// `previous` like [`TableTable::solve`]. Where the free rotary has no say (the axis along it,
    /// within `singular_tolerance`), it keeps `previous`, or 0.
    ///
    /// # Errors
    /// [`KinematicsError::Unreachable`] when the axis is not on the cone the free rotary sweeps
    /// with the held one at its angle (their angles to the free rotary's axis differ by more than
    /// `singular_tolerance`): no turn of the free rotary alone reaches it.
    /// [`KinematicsError::OutOfLimits`] when an angle is outside its travel.
    /// [`KinematicsError::InvalidInput`] for a lock index other than 0 or 1, or a value that is
    /// not finite.
    pub fn solve_locked(&self, tool_axis_wcs: Vec3, lock: (usize, f64), previous: Option<&[f64]>) -> Result<Vec<f64>, KinematicsError> {
        let (held, angle) = lock;
        if held > 1 {
            return Err(KinematicsError::InvalidInput(format!("lock names rotary {held}; a table-table machine has rotaries 0 and 1")));
        }
        if !angle.is_finite() {
            return Err(KinematicsError::InvalidInput(format!("the held angle {angle} is not finite")));
        }
        let prev = rotary_previous(previous)?;
        let a = unit(tool_axis_wcs, MIN_DIR).ok_or_else(|| KinematicsError::InvalidInput(format!("tool axis {tool_axis_wcs:?} has no direction")))?;
        let u = mat_vec(&self.work.rotation, a);
        let q = self.spindle;
        let (w1, w2) = (self.rotary[0].direction, self.rotary[1].direction);
        // R1(t1) R2(t2) u = q with one of t1, t2 known: the free rotary turns `from` onto `to`.
        let (free, w, from, to) =
            if held == 0 { (1, w2, u, mat_vec(&frame::rotation(w1, -angle), q)) } else { (0, w1, mat_vec(&frame::rotation(w2, angle), u), q) };
        let cone = |v: Vec3| dot(w, v).clamp(-1.0, 1.0).acos();
        if (cone(from) - cone(to)).abs() > self.singular_tolerance {
            return Err(KinematicsError::Unreachable { axis: tool_axis_wcs });
        }
        let min_len = self.singular_tolerance.sin().max(1e-15);
        let t = self.place(free, angle_about(w, from, to, min_len), prev.map(|p| p[free]));
        let angles = if held == 0 { vec![angle, t] } else { vec![t, angle] };
        if !self.rotary.iter().zip(&angles).all(|(r, v)| within(r.limits, *v)) {
            return Err(KinematicsError::OutOfLimits { axis: tool_axis_wcs, solutions: vec![angles] });
        }
        Ok(angles)
    }

    /// Full joints (head axes then table axes) that put the tool tip at `tip` (WCS, mm) with the
    /// tool axis `axis` (WCS, tip to shank). Linear joints are the control point (tip, plus the
    /// tool length up the spindle) in machine coordinates and may be outside travel: check them
    /// with [`TableTable::limit_violations`]. Errors only when no rotary solution is in limits.
    /// `previous` is either rotary angles or a full joint vector.
    pub fn joints(&self, tip: Vec3, axis: Vec3, previous: Option<&[f64]>) -> Result<Vec<f64>, KinematicsError> {
        if !frame::is_finite(tip) {
            return Err(KinematicsError::InvalidInput(format!("tool tip {tip:?} is not finite")));
        }
        let previous = match previous {
            Some(p) if p.len() == self.joint_count() => p.get(self.head.len()..),
            other => other,
        };
        let angles = self.solve(axis, previous)?;
        let tip_m = self.wcs_pose(&angles).point(tip);
        let control = add(tip_m, scale(self.spindle, self.tool_length));
        let linear = mat_vec(&self.head_inverse, control);
        Ok(linear.into_iter().chain(angles).collect())
    }

    /// Full joints (head axes then table axes) that put the tool tip at `tip` (WCS, mm) with the
    /// rotaries at `angles` as given, never re-solved: for toolpaths that set the rotaries
    /// themselves (a 4th-axis index or wrap). The tool axis is then
    /// [`TableTable::tool_axis_at`]`(angles)`. Linear joints may be outside travel: check them
    /// with [`TableTable::limit_violations`].
    pub fn joints_at(&self, tip: Vec3, angles: &[f64]) -> Result<Vec<f64>, KinematicsError> {
        if !frame::is_finite(tip) {
            return Err(KinematicsError::InvalidInput(format!("tool tip {tip:?} is not finite")));
        }
        let angles = rotary_angles(angles)?;
        let tip_m = self.wcs_pose(&angles).point(tip);
        let control = add(tip_m, scale(self.spindle, self.tool_length));
        let linear = mat_vec(&self.head_inverse, control);
        Ok(linear.into_iter().chain(angles).collect())
    }

    /// Where the tool tip and tool axis are in the WCS for a full joint vector.
    pub fn forward(&self, joints: &[f64]) -> Result<(Vec3, Vec3), KinematicsError> {
        self.check_joints(joints)?;
        let (linear, angles) = joints.split_at(self.head.len());
        let control = self.head.iter().zip(linear).fold([0.0; 3], |acc, (a, j)| add(acc, scale(a.direction, *j)));
        let tip_m = sub(control, scale(self.spindle, self.tool_length));
        let to_wcs = self.wcs_pose(angles).inverse();
        Ok((to_wcs.point(tip_m), to_wcs.vector(self.spindle)))
    }

    /// One placement per joint, in joint order: the body each axis carries, in machine
    /// coordinates. Head axes are listed from the spindle back to the frame, so a head axis's body
    /// moves by itself and every head axis after it; a table axis's body moves by every table
    /// axis up to and including it. The last one carries the part: compose it with the
    /// [`WorkOffset`] (or use [`TableTable::wcs_pose`]) for the WCS.
    pub fn body_transforms(&self, joints: &[f64]) -> Result<Vec<Pose>, KinematicsError> {
        self.check_joints(joints)?;
        let (linear, angles) = joints.split_at(self.head.len());
        let mut out = Vec::with_capacity(joints.len());
        for i in 0..self.head.len() {
            let shift = self.head.iter().zip(linear).skip(i).fold([0.0; 3], |acc, (a, j)| add(acc, scale(a.direction, *j)));
            out.push(Pose::translation(shift));
        }
        let mut chain = Pose::IDENTITY;
        for (i, t) in angles.iter().enumerate() {
            chain = chain.compose(&self.rotary_pose(i, *t));
            out.push(chain);
        }
        Ok(out)
    }

    /// Every joint outside its axis's travel. Linear joints depend on the pivot: while
    /// [`TableTable::pivot_is_nominal`] the answer is nominal, not a real travel check.
    #[must_use]
    pub fn limit_violations(&self, joints: &[f64]) -> Vec<LimitViolation> {
        let limits = self.head.iter().map(|a| (a.address, a.limits)).chain(self.rotary.iter().map(|r| (r.address, r.limits)));
        limits
            .zip(joints)
            .enumerate()
            .filter(|(_, ((_, l), v))| !within(*l, **v))
            .map(|(index, ((address, l), v))| LimitViolation { index, address, value: *v, min: l.min, max: l.max })
            .collect()
    }

    fn check_joints(&self, joints: &[f64]) -> Result<(), KinematicsError> {
        if joints.len() != self.joint_count() {
            return Err(KinematicsError::InvalidInput(format!("expected {} joints, got {}", self.joint_count(), joints.len())));
        }
        if !joints.iter().all(|j| j.is_finite()) {
            return Err(KinematicsError::InvalidInput("a joint is not finite".into()));
        }
        Ok(())
    }

    fn rotary_pose(&self, i: usize, angle: f64) -> Pose {
        match self.rotary.get(i) {
            Some(r) => Pose::about_line(r.pivot, r.direction, angle),
            None => Pose::IDENTITY,
        }
    }

    /// The angle of rotary `i` from the geometry (`None` when free), placed on the turn nearest the
    /// previous angle (or zero) and, for a limited axis, inside its limits where a turn fits.
    fn place(&self, i: usize, angle: Option<f64>, previous: Option<f64>) -> f64 {
        let Some(angle) = angle else {
            return previous.unwrap_or(0.0);
        };
        let limits = self.rotary.get(i).map_or(RotaryLimits { min: None, max: None }, |r| r.limits);
        let reference = previous.unwrap_or(0.0);
        let nearest = angle + TAU * ((reference - angle) / TAU).round();
        if within(limits, nearest) {
            return nearest;
        }
        // A limited axis: the turn nearest the reference that fits, if any (a turn either side).
        [nearest - TAU, nearest + TAU]
            .into_iter()
            .filter(|a| within(limits, *a))
            .min_by(|a, b| (a - reference).abs().total_cmp(&(b - reference).abs()))
            .unwrap_or_else(|| if previous.is_some() { nearest } else { wrap_pi(angle) })
    }

    /// Smaller is better: distance from the previous angles, else the tilt preference.
    fn rank(&self, s: &RotarySolution, previous: Option<[f64; 2]>) -> f64 {
        let t1 = s.angles.first().copied().unwrap_or(0.0);
        match previous {
            Some(p) => s.angles.iter().zip(p).map(|(a, b)| (a - b).abs()).sum(),
            None => match self.preference {
                // Zero counts as positive; a negative tilt ranks after every positive one.
                TiltPreference::Positive => {
                    if t1 >= -1e-12 {
                        t1.abs()
                    } else {
                        10.0 + t1.abs()
                    }
                }
                TiltPreference::Negative => {
                    if t1 <= 1e-12 {
                        t1.abs()
                    } else {
                        10.0 + t1.abs()
                    }
                }
                TiltPreference::Smallest => t1.abs(),
            },
        }
    }
}

/// Tie-break between equally ranked solutions: the smaller last rotary angle.
fn tie(s: &RotarySolution) -> f64 {
    s.angles.last().copied().unwrap_or(0.0).abs()
}

fn angle_at(angles: &[f64], i: usize) -> f64 {
    angles.get(i).copied().filter(|a| a.is_finite()).unwrap_or(0.0)
}

/// Two finite rotary angles, or an error naming what is wrong.
fn rotary_angles(angles: &[f64]) -> Result<[f64; 2], KinematicsError> {
    match angles {
        [a, b] if a.is_finite() && b.is_finite() => Ok([*a, *b]),
        other => Err(KinematicsError::InvalidInput(format!("rotary angles must be 2 finite values, got {other:?}"))),
    }
}

fn rotary_previous(previous: Option<&[f64]>) -> Result<Option<[f64; 2]>, KinematicsError> {
    match previous {
        None => Ok(None),
        Some([a, b]) if a.is_finite() && b.is_finite() => Ok(Some([*a, *b])),
        Some(p) => Err(KinematicsError::InvalidInput(format!("previous rotary angles must be 2 finite values, got {p:?}"))),
    }
}

fn within(limits: RotaryLimits, value: f64) -> bool {
    const TOL: f64 = 1e-9;
    value.is_finite() && limits.min.is_none_or(|m| value >= m - TOL) && limits.max.is_none_or(|m| value <= m + TOL)
}

fn check_limits(axis: &Axis) -> Result<(), String> {
    let RotaryLimits { min, max } = axis.limits;
    if min.is_some_and(|m| !m.is_finite()) || max.is_some_and(|m| !m.is_finite()) {
        return Err(format!("axis {} has a limit that is not finite", axis.address));
    }
    if let (Some(lo), Some(hi)) = (min, max)
        && lo > hi
    {
        return Err(format!("axis {} has its minimum above its maximum", axis.address));
    }
    Ok(())
}

fn rotary_of(axis: &Axis) -> Result<Rotary, String> {
    if axis.kind != AxisKind::Rotary {
        return Err(format!("table axis {} is linear; expected two rotary table axes", axis.address));
    }
    check_limits(axis)?;
    let direction = unit(axis.direction, MIN_DIR).ok_or_else(|| format!("axis {} has no direction", axis.address))?;
    if !frame::is_finite(axis.pivot) {
        return Err(format!("axis {} pivot is not finite", axis.address));
    }
    Ok(Rotary { address: axis.address, direction, pivot: axis.pivot, limits: axis.limits })
}

fn check_work(work: &WorkOffset) -> Result<(), KinematicsError> {
    let bad = || KinematicsError::InvalidInput("work offset rotation is not a rotation".into());
    if !frame::is_finite(work.origin) {
        return Err(KinematicsError::InvalidInput("work offset origin is not finite".into()));
    }
    let r = &work.rotation;
    let rt_r = mat_mul(&frame::transpose(r), r);
    let off = (0..3).flat_map(|i| (0..3).map(move |j| (i, j))).map(|(i, j)| (rt_r[i][j] - if i == j { 1.0 } else { 0.0 }).abs()).fold(0.0, f64::max);
    if !(off < 1e-6) || !(frame::determinant(r) > 0.0) {
        return Err(bad());
    }
    Ok(())
}

/// Unit X and Z from a given X and Z: Z normalized, X made square to it.
fn orthonormal_xz(x_axis: Vec3, z_axis: Vec3) -> Result<(Vec3, Vec3), KinematicsError> {
    let z = unit(z_axis, MIN_DIR).ok_or_else(|| KinematicsError::InvalidInput(format!("Z axis {z_axis:?} has no direction")))?;
    let x_raw = sub(x_axis, scale(z, dot(z, x_axis)));
    let x = unit(x_raw, 1e-6 * norm(x_axis).max(MIN_DIR))
        .ok_or_else(|| KinematicsError::InvalidInput(format!("X axis {x_axis:?} is along Z or has no direction")))?;
    Ok((x, z))
}
