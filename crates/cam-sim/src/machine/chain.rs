//! The machine's own record as kinematics for its bodies: where each axis carries what is
//! mounted on it, for any joint values, read straight off [`Machine`]'s axes (plan "Machine
//! simulation from the posted program", step 3).
//!
//! - Head axes are listed from the spindle back to the frame. A head axis moves the head by
//!   `j · direction` (machine coordinates are the gauge line's position), and a body on head axis
//!   `i` is moved by that axis and every one after it in the list.
//! - Table axes are listed from the frame out to the platter. A rotary turns what it carries by
//!   `j` right-handed about its line (`pivot`, `direction`, as placed at zero joints), the same
//!   turn [`super::replay`] uses. A linear table axis moves the table by `−j · direction`: a
//!   Haas machine coordinate is where the tool is over the table, so the table runs the other
//!   way. A body on table axis `i` is carried by every table axis up to and including it, the
//!   base axis outermost.
//! - A frame body never moves.
//!
//! This is the same chain [`super::check_path`] bounds its sweeps with, so the poses and the
//! certificates agree. Solving joints for a tool pose is the post's and `cam-kinematics`' work,
//! not this: [`MachineChain::joints`] refuses.

use cad_geom::det::DetMath;
use solidcraft_cam_model::{AxisKind, BodyMount, BodyRole, BodyShape, Machine, Primitive, Vec3};

use crate::kinematics::{KinematicsError, MachineKinematics, RigidPose};

/// A machine's bodies placed by its own axes.
#[derive(Clone, Debug)]
pub struct MachineChain {
    /// Per axis (head axes then table axes): kind, unit direction, pivot.
    axes: Vec<(AxisKind, Vec3, Vec3)>,
    heads: usize,
}

impl MachineChain {
    /// # Errors
    /// An axis with no usable direction or pivot, or a rotary head axis (not placed yet), so a
    /// caller names the bodies not placed and still checks travel.
    pub fn new(m: &Machine) -> Result<Self, KinematicsError> {
        let heads = m.head_axes.len();
        if let Some(a) = m.head_axes.iter().find(|a| a.kind == AxisKind::Rotary) {
            return Err(KinematicsError::Machine(format!("{}: a rotary head axis ({}) is not placed yet", m.name, a.address)));
        }
        let mut axes = Vec::new();
        for a in m.head_axes.iter().chain(&m.table_axes) {
            let n = norm(a.direction);
            if !(n.is_finite() && n > 1e-12 && a.pivot.iter().all(|v| v.is_finite())) {
                return Err(KinematicsError::Machine(format!("{}: axis {} has no usable direction or pivot", m.name, a.address)));
            }
            axes.push((a.kind, scale(a.direction, 1.0 / n), a.pivot));
        }
        Ok(MachineChain { axes, heads })
    }
}

impl MachineKinematics for MachineChain {
    fn joints(&self, _: [f64; 3], _: [f64; 3], _: Option<&[f64]>) -> Result<Vec<f64>, KinematicsError> {
        Err(KinematicsError::Unreachable("the machine's own chain places bodies; it does not solve tool poses".into()))
    }

    fn body_transforms(&self, joints: &[f64]) -> Result<Vec<RigidPose>, KinematicsError> {
        if joints.len() != self.axes.len() || joints.iter().any(|v| !v.is_finite()) {
            return Err(KinematicsError::Machine(format!(
                "{} joint values for a machine with {} axes, or one not a number",
                joints.len(),
                self.axes.len()
            )));
        }
        let mut out = vec![RigidPose::IDENTITY; self.axes.len()];
        // Head: from the frame inwards, each axis adds its move.
        let mut shift = [0.0; 3];
        for i in (0..self.heads).rev() {
            let (kind, d, pivot) = self.axes[i];
            match kind {
                AxisKind::Linear => shift = add(shift, scale(d, joints[i])),
                AxisKind::Rotary => {
                    return Err(KinematicsError::Machine(format!("a rotary head axis (at {pivot:?}) is not placed yet")));
                }
            }
            out[i] = RigidPose { origin: shift, ..RigidPose::IDENTITY };
        }
        // Table: from the frame outwards, each axis's own move applied inside the one before.
        let mut pose = RigidPose::IDENTITY;
        for i in self.heads..self.axes.len() {
            let (kind, d, pivot) = self.axes[i];
            let own = match kind {
                AxisKind::Linear => RigidPose { origin: scale(d, -joints[i]), ..RigidPose::IDENTITY },
                AxisKind::Rotary => {
                    let r = rotation(d, joints[i]);
                    // p' = R (p − pivot) + pivot
                    RigidPose { origin: sub(pivot, mul(&r, pivot)), rotation: r }
                }
            };
            pose = compose(&pose, &own);
            out[i] = pose;
        }
        Ok(out)
    }
}

/// `a ∘ b`: apply `b`, then `a`.
fn compose(a: &RigidPose, b: &RigidPose) -> RigidPose {
    let mut r = [[0.0; 3]; 3];
    for (i, row) in r.iter_mut().enumerate() {
        for (j, v) in row.iter_mut().enumerate() {
            *v = (0..3).map(|k| a.rotation[i][k] * b.rotation[k][j]).sum();
        }
    }
    RigidPose { origin: add(mul(&a.rotation, b.origin), a.origin), rotation: r }
}

/// The right-handed turn by `angle` about unit `k` (Rodrigues), row-major.
fn rotation(k: Vec3, angle: f64) -> [[f64; 3]; 3] {
    let (s, c) = angle.det_sin_cos();
    let t = 1.0 - c;
    let [x, y, z] = k;
    [
        [c + x * x * t, x * y * t - z * s, x * z * t + y * s],
        [y * x * t + z * s, c + y * y * t, y * z * t - x * s],
        [z * x * t - y * s, z * y * t + x * s, c + z * z * t],
    ]
}

fn mul(r: &[[f64; 3]; 3], p: Vec3) -> Vec3 {
    [0, 1, 2].map(|i| r[i][0] * p[0] + r[i][1] * p[1] + r[i][2] * p[2])
}
fn norm(v: Vec3) -> f64 {
    (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt()
}
fn scale(v: Vec3, s: f64) -> Vec3 {
    [v[0] * s, v[1] * s, v[2] * s]
}
fn add(a: Vec3, b: Vec3) -> Vec3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
fn sub(a: Vec3, b: Vec3) -> Vec3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

/// One of the machine's bodies placed at a set of joint values, for drawing the machine moving
/// (playback): its primitives at zero joints, and the pose that carries them there
/// (`p = pose.rotation · p0 + pose.origin`).
#[derive(Clone, Debug, PartialEq)]
pub struct PlacedBody {
    pub id: String,
    pub name: String,
    pub role: BodyRole,
    pub shapes: Vec<Primitive>,
    pub pose: RigidPose,
}

/// The machine's bodies at `joints` (head axes then table axes, mm and radians), placed by
/// `kinematics` ([`MachineChain`] for the machine's own axes). A body with no primitives yet (a
/// model file not read) or on no known axis is left out and named in the second list.
///
/// # Errors
/// Joint values the kinematics refuses.
pub fn bodies_at(machine: &Machine, kinematics: &dyn MachineKinematics, joints: &[f64]) -> Result<(Vec<PlacedBody>, Vec<String>), KinematicsError> {
    let poses = kinematics.body_transforms(joints)?;
    let axes: Vec<char> = machine.head_axes.iter().chain(&machine.table_axes).map(|a| a.address).collect();
    let mut placed = Vec::new();
    let mut left_out = Vec::new();
    for b in &machine.models {
        let pose = match b.on {
            BodyMount::Frame => Some(RigidPose::IDENTITY),
            BodyMount::Unassigned => None,
            BodyMount::Axis { address } => axes.iter().position(|a| *a == address).and_then(|i| poses.get(i).copied()),
        };
        let shapes = match &b.shape {
            BodyShape::Primitives { shapes } if !shapes.is_empty() => shapes.clone(),
            _ => b.envelope.clone(),
        };
        match pose {
            Some(pose) if !shapes.is_empty() => placed.push(PlacedBody { id: b.id.clone(), name: b.name.clone(), role: b.role, shapes, pose }),
            _ => left_out.push(b.name.clone()),
        }
    }
    Ok((placed, left_out))
}

#[cfg(test)]
mod tests {
    use std::f64::consts::FRAC_PI_2;

    use solidcraft_cam_model::{Axis, RotaryLimits};

    use super::*;

    const P: Vec3 = [-300.0, -250.0, -450.0];

    fn axis(address: char, kind: AxisKind, direction: Vec3, pivot: Vec3) -> Axis {
        Axis { address, kind, direction, pivot, limits: RotaryLimits { min: None, max: None }, model: None, near_limit: None }
    }

    fn umc() -> Machine {
        Machine {
            id: "u".into(),
            name: "umc".into(),
            post: "haas-ngc".into(),
            head_axes: vec![
                axis('Z', AxisKind::Linear, [0.0, 0.0, 1.0], [0.0; 3]),
                axis('Y', AxisKind::Linear, [0.0, 1.0, 0.0], [0.0; 3]),
                axis('X', AxisKind::Linear, [1.0, 0.0, 0.0], [0.0; 3]),
            ],
            table_axes: vec![axis('B', AxisKind::Rotary, [0.0, -1.0, 0.0], P), axis('C', AxisKind::Rotary, [0.0, 0.0, -1.0], P)],
            max_spindle_rpm: 8100.0,
            max_feed: 16510.0,
            rapid_feed: 25400.0,
            tool_change_position: None,
            tcpc: true,
            dynamic_work_offset: true,
            models: Vec::new(),
            rapid: Default::default(),
            spindle_gauge: [0.0; 3],
            pivot_measured: false,
            post_defaults: solidcraft_cam_model::PostOptions::default(),
            home_centre: None,
            proshop_resources: Vec::new(),
            tool_library: None,
            table: None,
            tool_setter: None,
            timing: Default::default(),
        }
    }

    fn at(p: &RigidPose, x: Vec3) -> Vec3 {
        add(mul(&p.rotation, x), p.origin)
    }

    fn close(a: Vec3, b: Vec3) -> bool {
        (0..3).all(|k| (a[k] - b[k]).abs() < 1e-9)
    }

    #[test]
    fn the_head_moves_by_its_joints_each_body_with_the_axes_that_carry_it() {
        let k = MachineChain::new(&umc()).unwrap();
        let p = k.body_transforms(&[-100.0, -50.0, -200.0, 0.0, 0.0]).unwrap();
        // On Z: moved by Z, Y and X. On Y: by Y and X. On X: by X alone.
        assert!(close(at(&p[0], [0.0; 3]), [-200.0, -50.0, -100.0]));
        assert!(close(at(&p[1], [0.0; 3]), [-200.0, -50.0, 0.0]));
        assert!(close(at(&p[2], [0.0; 3]), [-200.0, 0.0, 0.0]));
    }

    #[test]
    fn the_platter_turns_as_george_saw_it_c_first_then_b() {
        let k = MachineChain::new(&umc()).unwrap();
        // A point on the platter 100 mm along +X from the pivot and 50 mm up.
        let q = [P[0] + 100.0, P[1], P[2] + 50.0];
        let on_c = |b: f64, c: f64| at(&k.body_transforms(&[0.0, 0.0, 0.0, b, c]).unwrap()[4], q);
        let on_b = |b: f64, c: f64| at(&k.body_transforms(&[0.0, 0.0, 0.0, b, c]).unwrap()[3], q);
        // C+90 clockwise from above: +X to −Y. B+90 faces the platter to −X: up to −X, +X up.
        assert!(close(on_c(0.0, FRAC_PI_2), [P[0], P[1] - 100.0, P[2] + 50.0]));
        assert!(close(on_c(FRAC_PI_2, 0.0), [P[0] - 50.0, P[1], P[2] + 100.0]));
        assert!(close(on_c(FRAC_PI_2, FRAC_PI_2), [P[0] - 50.0, P[1] - 100.0, P[2]]));
        // The trunnion (on B) does not turn with C.
        assert!(close(on_b(0.0, FRAC_PI_2), q));
        assert!(close(on_b(FRAC_PI_2, FRAC_PI_2), [P[0] - 50.0, P[1], P[2] + 100.0]));
    }

    #[test]
    fn a_linear_table_axis_moves_the_table_against_its_joint() {
        let mut m = umc();
        m.head_axes.truncate(1);
        m.table_axes = vec![axis('X', AxisKind::Linear, [1.0, 0.0, 0.0], [0.0; 3])];
        let k = MachineChain::new(&m).unwrap();
        // The tool at machine X −200 over the table: the table has moved +200.
        assert!(close(at(&k.body_transforms(&[0.0, -200.0]).unwrap()[1], [0.0; 3]), [200.0, 0.0, 0.0]));
    }

    #[test]
    fn bad_joints_and_axes_are_refused() {
        let k = MachineChain::new(&umc()).unwrap();
        assert!(k.body_transforms(&[0.0; 4]).is_err());
        assert!(k.body_transforms(&[0.0, 0.0, 0.0, f64::NAN, 0.0]).is_err());
        let mut m = umc();
        m.table_axes[0].direction = [0.0; 3];
        assert!(MachineChain::new(&m).is_err());
        // A rotary head axis is refused when the chain is built, so callers name the bodies.
        let mut m = umc();
        m.head_axes[0].kind = AxisKind::Rotary;
        assert!(MachineChain::new(&m).is_err_and(|e| e.to_string().contains("rotary head axis (Z)")));
    }

    #[test]
    fn the_platter_tipping_up_into_the_head_is_found_by_the_machine_check() {
        use solidcraft_cam_model::{BodyMount, BodyRole, BodyShape, MachineBody, Primitive};

        use crate::machine::{JointSample, MachineFinding, SceneOptions, check_path};
        // A 500 mm platter, 20 mm thick, its top 100 mm above the pivot, on C. The head's bottom
        // is 50 mm above the gauge line, 120 mm square. Head at X P−90, Z P+100: at B0 the platter
        // top (P+100) is 50 mm under the head; tipped to B90 it stands up at X P−100..P−80, right
        // through the head's footprint (P−150..P−30), from P−250 to P+250 in Z.
        let mut m = umc();
        let body = |id: &str, on, role, min: Vec3, max: Vec3| MachineBody {
            id: id.into(),
            name: id.into(),
            source: String::new(),
            on,
            role,
            shape: BodyShape::Primitives { shapes: vec![Primitive::Box { min, max }] },
            envelope: Vec::new(),
        };
        m.models = vec![
            body("head", BodyMount::Axis { address: 'Z' }, BodyRole::Head, [-60.0, -60.0, 50.0], [60.0, 60.0, 400.0]),
            body(
                "platter",
                BodyMount::Axis { address: 'C' },
                BodyRole::Platter,
                [P[0] - 250.0, P[1] - 250.0, P[2] + 80.0],
                [P[0] + 250.0, P[1] + 250.0, P[2] + 100.0],
            ),
        ];
        let k = MachineChain::new(&m).unwrap();
        let at = |x: f64, b: f64, line: usize| JointSample {
            joints: vec![P[2] + 100.0, P[1], P[0] + x, b, 0.0],
            line,
            rapid: false,
            straight: false,
            starts_run: false,
        };
        let c = check_path(&m, &k, &[at(-90.0, 0.0, 1), at(-90.0, FRAC_PI_2, 2)], None, SceneOptions::default(), &|| false).unwrap();
        let hits: Vec<usize> =
            c.findings.iter().filter_map(|f| if let MachineFinding::Collision { line, .. } = f { Some(*line) } else { None }).collect();
        assert_eq!(hits, vec![2], "{:?}", c.findings);
        // B−30 raises the −X edge and lowers the +X edge. With the head over the +X side
        // (X P+90, footprint P+30..P+150) the platter top there falls to at most
        // 100·cos30 − 30·sin30 = 71.6 above the pivot, 78 mm under the head's bottom (P+150): clear.
        let c = check_path(&m, &k, &[at(90.0, 0.0, 1), at(90.0, -30f64.to_radians(), 2)], None, SceneOptions::default(), &|| false).unwrap();
        assert!(!c.findings.iter().any(|f| matches!(f, MachineFinding::Collision { .. })), "{:?}", c.findings);
    }

    #[test]
    fn bodies_are_placed_at_the_joints_for_drawing_and_a_body_with_no_shape_yet_is_named() {
        use solidcraft_cam_model::{MachineBody, Primitive};
        let mut m = umc();
        let b = |id: &str, on, shape| MachineBody {
            id: id.into(),
            name: id.into(),
            source: String::new(),
            on,
            role: BodyRole::Other,
            shape,
            envelope: Vec::new(),
        };
        let cube = || BodyShape::Primitives { shapes: vec![Primitive::Box { min: [0.0; 3], max: [1.0; 3] }] };
        m.models = vec![
            b("head", BodyMount::Axis { address: 'Z' }, cube()),
            b("platter", BodyMount::Axis { address: 'C' }, cube()),
            b("guard", BodyMount::Frame, cube()),
            b("casting", BodyMount::Frame, BodyShape::File { path: "m.step".into(), sha256: None, component: None }),
        ];
        let k = MachineChain::new(&m).unwrap();
        let (placed, left_out) = bodies_at(&m, &k, &[10.0, 20.0, 30.0, FRAC_PI_2, 0.0]).unwrap();
        assert_eq!(placed.iter().map(|p| p.id.as_str()).collect::<Vec<_>>(), ["head", "platter", "guard"]);
        assert_eq!(left_out, ["casting"]);
        // The head rides X, Y and Z.
        assert_eq!(placed[0].pose.origin, [30.0, 20.0, 10.0]);
        // B90 takes the point 100 over the pivot to 100 on its −X side.
        let pose = placed[1].pose;
        let q = [P[0], P[1], P[2] + 100.0];
        let r = &pose.rotation;
        let at: Vec<f64> = (0..3).map(|i| r[i][0] * q[0] + r[i][1] * q[1] + r[i][2] * q[2] + pose.origin[i]).collect();
        for (a, e) in at.iter().zip([P[0] - 100.0, P[1], P[2]]) {
            assert!((a - e).abs() < 1e-9, "{at:?}");
        }
        assert_eq!(placed[2].pose, RigidPose::IDENTITY);
    }
}
