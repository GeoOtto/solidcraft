//! The machine placed for a tool pose in the part, for drawing the machine moving in playback
//! (plan "Machine simulation from the posted program", the machine in playback).
//!
//! Playback knows where the tool is in the setup's WCS, not the joint values. This solves them
//! the way the control would under TCPC (G234, see [`super::replay`]): the table turns the tool
//! axis onto the spindle's +Z, and the gauge line sits at `T(b, c)·(O + tip) + L·Z`, where `O` is
//! the work offset in machine coordinates probed at B0 C0 and `L` the tool length. On a machine
//! with no rotary table, the axis must already be +Z and the joints are `O + tip + L·Z`.
//!
//! Of the two tilts that put the axis up, the one nearest the last joints is taken (the start:
//! the one inside travel with the smaller base tilt), and each rotary is wound to the turn
//! nearest its last value, so C keeps counting past a turn as the control's does. Joints past
//! travel are still answered: the travel check is [`super::check_path`]'s, and the drawing
//! shows where the machine would have to be.

use cad_geom::det::DetMath;
use solidcraft_cam_model::{AxisKind, Machine, Vec3};

use solidcraft_math::Rigid3;

use super::chain::{MachineChain, PlacedBody, bodies_at};
use super::replay::{Axes, axes};
use crate::kinematics::{MachineKinematics, RigidPose};

/// How far off the axis may be from one a rotary can reach, as a cosine difference.
const REACH_TOL: f64 = 1e-9;

/// The machine for one tool pose.
#[derive(Clone, Debug, PartialEq)]
pub struct MachinePose {
    /// Head axes, then table axes, as the [`Machine`] lists them; mm and radians.
    pub joints: Vec<f64>,
    /// Machine coordinates (at these joints) to the setup's WCS: draw a machine body placed by
    /// [`super::bodies_at`] through this to see it around the part.
    pub to_wcs: RigidPose,
}

/// The joints that put the tip at `tip` with axis `axis` (unit, tip to shank), both in the
/// setup's WCS, with the work offset at `offset` (machine coordinates of the WCS origin at B0
/// C0, gauge line) and a tool `length` long (gauge line to tip). `previous` is the last pose's
/// joints, for choosing between the two tilts and for winding.
///
/// # Errors
/// A machine whose axes the replay cannot take (named), or an axis no rotary can turn up
/// (a 4th-axis job tilted the other way, or a tilted tool on a 3-axis machine).
pub fn pose_for_tip(machine: &Machine, offset: Vec3, length: f64, tip: Vec3, axis: Vec3, previous: Option<&[f64]>) -> Result<MachinePose, String> {
    let ax = axes(machine)?;
    let n = norm(axis);
    if !(n.is_finite() && n > 1e-12) || !finite(tip) || !finite(offset) || !length.is_finite() {
        return Err("the tool pose is not a number".into());
    }
    let a = scale(axis, 1.0 / n);
    let prev_rot: Vec<Option<f64>> = ax.rotary.iter().map(|(i, ..)| previous.and_then(|p| p.get(*i)).copied().filter(|v| v.is_finite())).collect();
    let angles = tilt(machine, &ax, a, &prev_rot)?;
    let gauge = add(ax.table(add(offset, tip), &angles), [0.0, 0.0, length]);
    let mut joints = vec![0.0; ax.count];
    for (i, _, d) in &ax.linear {
        if let Some(j) = joints.get_mut(*i) {
            *j = dot(gauge, *d);
        }
    }
    for ((i, ..), v) in ax.rotary.iter().zip(&angles) {
        if let Some(j) = joints.get_mut(*i) {
            *j = *v;
        }
    }
    // A linear table axis (a vertical's X and Y since #429) moves the table, and the part on it,
    // by −j·d (MachineChain); the head stays. Take that shift back out so the table stays with
    // the part. (No rotary table carries one: the replay refuses that machine.)
    let heads = machine.head_axes.len();
    let table_shift =
        ax.linear.iter().filter(|(i, ..)| *i >= heads).fold([0.0; 3], |t, (i, _, d)| sub(t, scale(*d, joints.get(*i).copied().unwrap_or(0.0))));
    // T(x) = R·x + s, then the table's shift; machine y to WCS p: p = Rᵀ·(y − shift − s) − O.
    let s0 = ax.table([0.0; 3], &angles);
    let cols: Vec<Vec3> = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]].iter().map(|e| sub(ax.table(*e, &angles), s0)).collect();
    let s = add(s0, table_shift);
    let mut rt = [[0.0; 3]; 3];
    for (r, c) in rt.iter_mut().zip(&cols) {
        *r = *c;
    }
    let origin = sub(scale(mul(&rt, s), -1.0), offset);
    Ok(MachinePose { joints, to_wcs: RigidPose { origin, rotation: rt } })
}

/// The machine drawn around the part at one moment of playback.
#[derive(Clone, Debug, PartialEq)]
pub struct MachineAt {
    /// The joints (head axes, then table axes; mm and radians): hand them back as `previous`
    /// for the next moment.
    pub joints: Vec<f64>,
    /// The machine's bodies, each placed in the design's coordinates.
    pub bodies: Vec<PlacedBody>,
    /// Bodies that have no shape yet or sit on no known axis, by name.
    pub left_out: Vec<String>,
}

/// The machine's bodies for a tool at `tip` with axis `axis`, both in the design's coordinates
/// (as playback gives them), for a setup whose WCS is `wcs` (the WCS's motion into the design).
/// See [`pose_for_tip`] for `offset`, `length` and `previous`.
///
/// # Errors
/// As [`pose_for_tip`], and a machine whose bodies cannot be placed by its own axes.
pub fn machine_at(
    machine: &Machine,
    wcs: &Rigid3,
    offset: Vec3,
    length: f64,
    tip: solidcraft_math::Vec3,
    axis: solidcraft_math::Vec3,
    previous: Option<&[f64]>,
) -> Result<MachineAt, String> {
    let back = wcs.inverse();
    let (t, a) = (back.point(tip), back.vector(axis));
    let pose = pose_for_tip(machine, offset, length, [t.x, t.y, t.z], [a.x, a.y, a.z], previous)?;
    let chain = MachineChain::new(machine).map_err(|e| e.to_string())?;
    // Machine coordinates into the design: to_wcs, then the WCS's own motion.
    let to_design = compose(&from_rigid(wcs), &pose.to_wcs);
    let (placed, left_out) = bodies_at(machine, &chain as &dyn MachineKinematics, &pose.joints).map_err(|e| e.to_string())?;
    let bodies = placed.into_iter().map(|b| PlacedBody { pose: compose(&to_design, &b.pose), ..b }).collect();
    Ok(MachineAt { joints: pose.joints, bodies, left_out })
}

/// Where to draw the work offset when the setup does not say (`Setup.offset_place` unset): on
/// a rotary table, where its rotaries' lines meet (the innermost's pivot); else the middle of
/// each linear axis's travel. Only for the drawing; say that it is made up.
#[must_use]
pub fn nominal_offset(machine: &Machine) -> Vec3 {
    if let Some(a) = machine.table_axes.iter().rev().find(|a| a.kind == AxisKind::Rotary) {
        return a.pivot;
    }
    let mut at = [0.0; 3];
    for a in machine.head_axes.iter().chain(&machine.table_axes).filter(|a| a.kind == AxisKind::Linear) {
        let mid = match (a.limits.min, a.limits.max) {
            (Some(lo), Some(hi)) if lo.is_finite() && hi.is_finite() => 0.5 * (lo + hi),
            _ => 0.0,
        };
        for (v, d) in at.iter_mut().zip(a.direction) {
            *v += mid * d;
        }
    }
    at
}

fn from_rigid(r: &Rigid3) -> RigidPose {
    let c = [r.x, r.y, r.z];
    let mut rotation = [[0.0; 3]; 3];
    for (i, row) in rotation.iter_mut().enumerate() {
        for (j, v) in row.iter_mut().enumerate() {
            *v = [c[j].x, c[j].y, c[j].z][i];
        }
    }
    RigidPose { origin: [r.shift.x, r.shift.y, r.shift.z], rotation }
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

/// The rotary angles (base first) that turn `a` onto +Z.
fn tilt(machine: &Machine, ax: &Axes, a: Vec3, prev: &[Option<f64>]) -> Result<Vec<f64>, String> {
    let z = [0.0, 0.0, 1.0];
    match ax.rotary.as_slice() {
        [] => {
            if dot(a, z) < 1.0 - REACH_TOL {
                return Err(format!("{} has no rotary table, and the tool is tilted", machine.name));
            }
            Ok(Vec::new())
        }
        [(_, l, _, k)] => {
            if (dot(*k, a) - dot(*k, z)).abs() > REACH_TOL.sqrt() {
                return Err(format!("{}: turning {l} cannot stand the tool upright", machine.name));
            }
            let t = angle_between(a, z, *k, prev.first().copied().flatten().unwrap_or(0.0));
            Ok(vec![wind(t, prev.first().copied().flatten())])
        }
        [(_, l1, _, u1), (_, l2, _, u2)] => {
            // T = R1 ∘ R2 (the inner turn first): find v = R2·a with u1·v = u1·Z and u2·v = u2·a.
            let (alpha, beta, g) = (dot(*u1, z), dot(*u2, a), dot(*u1, *u2));
            let w = cross(*u1, *u2);
            let ww = dot(w, w);
            if ww < 1e-18 {
                return Err(format!("{}: {l1} and {l2} turn about the same line", machine.name));
            }
            let den = 1.0 - g * g;
            let (c1, c2) = ((alpha - beta * g) / den, (beta - alpha * g) / den);
            let t2 = (1.0 - (c1 * alpha + c2 * beta)) / ww;
            if t2 < -REACH_TOL.sqrt() {
                return Err(format!("{}: no turn of {l1} and {l2} stands the tool upright", machine.name));
            }
            let t = t2.max(0.0).sqrt();
            let base = add(scale(*u1, c1), scale(*u2, c2));
            let lim = |idx: usize| -> (Option<f64>, Option<f64>) {
                let addr = ax.rotary.get(idx).map(|r| r.1);
                machine
                    .table_axes
                    .iter()
                    .find(|x| Some(x.address) == addr && x.kind == AxisKind::Rotary)
                    .map_or((None, None), |x| (x.limits.min, x.limits.max))
            };
            let inside = |v: f64, (lo, hi): (Option<f64>, Option<f64>)| lo.is_none_or(|m| v >= m - 1e-9) && hi.is_none_or(|m| v <= m + 1e-9);
            let mut best: Option<(bool, f64, [f64; 2])> = None;
            for sign in [1.0, -1.0] {
                let v = add(base, scale(w, sign * t));
                let th1 = wind(angle_between(v, z, *u1, prev.first().copied().flatten().unwrap_or(0.0)), prev.first().copied().flatten());
                let th2 = wind(angle_between(a, v, *u2, prev.get(1).copied().flatten().unwrap_or(0.0)), prev.get(1).copied().flatten());
                let ok = inside(th1, lim(0)) && inside(th2, lim(1));
                let cost = match (prev.first().copied().flatten(), prev.get(1).copied().flatten()) {
                    (Some(p1), Some(p2)) => (th1 - p1).abs() + (th2 - p2).abs(),
                    _ => th1.abs(),
                };
                let better = match best {
                    None => true,
                    Some((bok, bcost, _)) => (ok && !bok) || (ok == bok && cost < bcost - 1e-12),
                };
                if better {
                    best = Some((ok, cost, [th1, th2]));
                }
            }
            Ok(best.map(|(_, _, t)| t.to_vec()).unwrap_or_default())
        }
        _ => Err(format!("{}: more than two table rotaries are not placed", machine.name)),
    }
}

/// The right-handed angle about unit `k` that takes `from` to `to` (both off `k` by the same
/// amount); `free` when they lie along `k` (any angle does).
fn angle_between(from: Vec3, to: Vec3, k: Vec3, free: f64) -> f64 {
    let f = sub(from, scale(k, dot(k, from)));
    let t = sub(to, scale(k, dot(k, to)));
    if dot(f, f) < 1e-18 || dot(t, t) < 1e-18 {
        return free;
    }
    dot(k, cross(f, t)).det_atan2(dot(f, t))
}

/// `t` plus the whole turns that bring it nearest `prev`.
fn wind(t: f64, prev: Option<f64>) -> f64 {
    let tau = std::f64::consts::TAU;
    prev.map_or(t, |p| t + ((p - t) / tau).round() * tau)
}

fn finite(v: Vec3) -> bool {
    v.iter().all(|x| x.is_finite())
}
fn norm(v: Vec3) -> f64 {
    dot(v, v).sqrt()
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
fn dot(a: Vec3, b: Vec3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn cross(a: Vec3, b: Vec3) -> Vec3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
fn mul(m: &[[f64; 3]; 3], v: Vec3) -> Vec3 {
    [dot(m[0], v), dot(m[1], v), dot(m[2], v)]
}

#[cfg(test)]
mod tests {
    use std::f64::consts::{FRAC_PI_2, PI, TAU};

    use solidcraft_cam_model::{Axis, NcAxes, NcMode, NcMotion, NcMotionKind, NcReadBack, RotaryLimits, WorkOffset};

    use super::*;
    use crate::kinematics::MachineKinematics;
    use crate::machine::{MachineChain, ReplayOptions, replay};

    const P: Vec3 = [-300.0, -250.0, -450.0];
    const O: Vec3 = [-420.0, -210.0, -520.0];
    const L: f64 = 110.0;
    const G54: WorkOffset = WorkOffset::Standard { number: 54 };

    fn axis(address: char, kind: AxisKind, direction: Vec3, pivot: Vec3, min: Option<f64>, max: Option<f64>) -> Axis {
        Axis { address, kind, direction, pivot, limits: RotaryLimits { min, max }, model: None, near_limit: None }
    }

    fn vertical() -> Machine {
        let lin = |l, d, t: f64| axis(l, AxisKind::Linear, d, [0.0; 3], Some(-t), Some(0.0));
        Machine {
            id: "v".into(),
            name: "vertical".into(),
            post: "haas-ngc".into(),
            head_axes: vec![lin('Z', [0.0, 0.0, 1.0], 508.0), lin('Y', [0.0, 1.0, 0.0], 508.0), lin('X', [1.0, 0.0, 0.0], 762.0)],
            table_axes: Vec::new(),
            max_spindle_rpm: 8100.0,
            max_feed: 16510.0,
            rapid_feed: 25400.0,
            tool_change_position: None,
            tcpc: false,
            dynamic_work_offset: false,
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

    /// B about (0, −1, 0), C about (0, 0, −1), both through [`P`], as on the UMCs.
    fn umc() -> Machine {
        let mut m = vertical();
        m.table_axes = vec![
            axis('B', AxisKind::Rotary, [0.0, -1.0, 0.0], P, Some(-35f64.to_radians()), Some(120f64.to_radians())),
            axis('C', AxisKind::Rotary, [0.0, 0.0, -1.0], P, None, None),
        ];
        m.tcpc = true;
        m.dynamic_work_offset = true;
        m
    }

    fn unit(v: Vec3) -> Vec3 {
        scale(v, 1.0 / norm(v))
    }

    fn apply(p: &RigidPose, v: Vec3) -> Vec3 {
        add(mul(&p.rotation, v), p.origin)
    }

    fn near(a: Vec3, b: Vec3, tol: f64) -> bool {
        norm(sub(a, b)) < tol
    }

    /// The control's own answer for the tip at `tip` under G234 at the solved B and C: the
    /// replay's joints must be the solved ones.
    fn replayed(m: &Machine, tip: Vec3, b: f64, c: f64) -> Vec<f64> {
        let target = NcAxes { x: Some(tip[0]), y: Some(tip[1]), z: Some(tip[2]), b: Some(b), c: Some(c) };
        let mv = NcMotion {
            line: 1,
            section: None,
            kind: NcMotionKind::Rapid,
            target,
            mode: NcMode::Tcpc { offset: G54 },
            h: Some(1),
            feed: 0.0,
            spindle: 0.0,
            spindle_on: false,
            tool: Some(1),
            unknown: Vec::new(),
        };
        let opts = ReplayOptions { offsets: vec![(G54, O)], tool_lengths: vec![(1, L)], ..ReplayOptions::default() };
        let r = replay(&NcReadBack { motions: vec![mv], findings: Vec::new(), resolution: 0.0, sections: Vec::new() }, m, &opts, &|| false).unwrap();
        r.samples.last().unwrap().joints.clone()
    }

    #[test]
    fn an_upright_tool_on_a_vertical_is_the_offset_plus_the_tip_plus_the_length() {
        let p = pose_for_tip(&vertical(), O, L, [10.0, 20.0, 5.0], [0.0, 0.0, 1.0], None).unwrap();
        assert_eq!(p.joints, vec![O[2] + 5.0 + L, O[1] + 20.0, O[0] + 10.0]);
        // The tip on the machine (gauge line less the length) is the tip in the WCS.
        assert!(near(apply(&p.to_wcs, [p.joints[2], p.joints[1], p.joints[0] - L]), [10.0, 20.0, 5.0], 1e-9));
    }

    #[test]
    fn a_tilted_tool_is_refused_on_a_vertical_and_a_bad_number_everywhere() {
        assert!(pose_for_tip(&vertical(), O, L, [0.0; 3], unit([0.0, 1.0, 1.0]), None).is_err());
        assert!(pose_for_tip(&umc(), O, L, [f64::NAN, 0.0, 0.0], [0.0, 0.0, 1.0], None).is_err());
        assert!(pose_for_tip(&umc(), O, L, [0.0; 3], [0.0; 3], None).is_err());
    }

    #[test]
    fn every_tilt_the_umc_reaches_agrees_with_the_replay_of_the_same_pose() {
        // Tool axes all round, up to 110 degrees off upright, and tips over the part.
        let m = umc();
        let mut previous: Option<Vec<f64>> = None;
        for i in 0..48 {
            let polar = (i as f64 / 47.0) * 110f64.to_radians();
            let az = i as f64 * 0.77;
            let a = [polar.det_sin() * az.det_cos(), polar.det_sin() * az.det_sin(), polar.det_cos()];
            let tip = [30.0 * az.det_sin(), -20.0 + i as f64, 12.0 - 0.5 * i as f64];
            let p = pose_for_tip(&m, O, L, tip, a, previous.as_deref()).unwrap();
            let (b, c) = (p.joints[3], p.joints[4]);
            let want = replayed(&m, tip, b, c);
            assert!(p.joints.iter().zip(&want).all(|(x, y)| (x - y).abs() < 1e-7), "{i}: {:?} vs replay {want:?}", p.joints);
            // The spindle's +Z is the tool axis in the part, and the tip is where it was asked.
            let up = sub(apply(&p.to_wcs, [0.0, 0.0, 1.0]), apply(&p.to_wcs, [0.0; 3]));
            assert!(near(up, a, 1e-9), "{i}: {up:?} vs {a:?}");
            assert!(near(apply(&p.to_wcs, [p.joints[2], p.joints[1], p.joints[0] - L]), tip, 1e-7), "{i}");
            // Continuity: no joint jumps half a turn between neighbours.
            if let Some(q) = &previous {
                assert!((p.joints[4] - q[4]).abs() < PI, "{i}: C jumped from {} to {}", q[4], p.joints[4]);
            }
            previous = Some(p.joints);
        }
    }

    #[test]
    fn the_tilt_inside_b_travel_is_taken_and_c_keeps_counting() {
        let m = umc();
        // Tilted 60 degrees toward −X: B +60 with the table as it is, or B −60 (past −35) with C
        // half a turn round. The one inside travel wins.
        let a = [-(60f64.to_radians().det_sin()), 0.0, 60f64.to_radians().det_cos()];
        let p = pose_for_tip(&m, O, L, [0.0; 3], a, None).unwrap();
        assert!(p.joints[3] > 0.0 && p.joints[3] < 120f64.to_radians(), "{:?}", p.joints);
        // With C already wound two turns on, the same pose stays two turns on.
        let mut wound = p.joints.clone();
        wound[4] += 2.0 * TAU + 0.1;
        let q = pose_for_tip(&m, O, L, [0.0; 3], a, Some(&wound)).unwrap();
        assert!((q.joints[4] - (p.joints[4] + 2.0 * TAU)).abs() < 1e-9, "{} vs {}", q.joints[4], p.joints[4]);
        assert!((q.joints[3] - p.joints[3]).abs() < 1e-9);
    }

    #[test]
    fn upright_keeps_the_last_c_and_b_ninety_faces_the_platter_left() {
        let m = umc();
        let prev = [0.0, 0.0, 0.0, 0.0, 1.3];
        let p = pose_for_tip(&m, O, L, [0.0; 3], [0.0, 0.0, 1.0], Some(&prev)).unwrap();
        assert!(p.joints[3].abs() < 1e-12 && (p.joints[4] - 1.3).abs() < 1e-12, "{:?}", p.joints);
        // B+90 faces the platter (the part's +Z) to −X, so the part's +X is then up: a tool along
        // the part's +X stands up at B+90 with C 0.
        let q = pose_for_tip(&m, O, L, [0.0; 3], [1.0, 0.0, 0.0], Some(&[0.0; 5])).unwrap();
        assert!((q.joints[3] - FRAC_PI_2).abs() < 1e-9 && q.joints[4].abs() < 1e-9, "{:?}", q.joints);
    }

    #[test]
    fn a_point_on_the_table_stays_put_in_the_part_whatever_the_joints() {
        // MachineChain places the platter (on C) by the joints; through to_wcs it must land where
        // it was at B0 C0, so the drawn machine and the drawn part agree.
        let m = umc();
        let chain = MachineChain::new(&m).unwrap();
        let platter = [-260.0, -300.0, -480.0];
        let rest = pose_for_tip(&m, O, L, [0.0; 3], [0.0, 0.0, 1.0], Some(&[0.0; 5])).unwrap();
        let at_rest = apply(&rest.to_wcs, apply(&chain.body_transforms(&rest.joints).unwrap()[4], platter));
        for a in [unit([-1.0, 0.2, 0.5]), unit([0.3, -0.4, 0.8]), [0.0, 1.0, 0.0]] {
            let p = pose_for_tip(&m, O, L, [5.0, 6.0, 7.0], a, None).unwrap();
            let on_c = chain.body_transforms(&p.joints).unwrap()[4];
            assert!(near(apply(&p.to_wcs, apply(&on_c, platter)), at_rest, 1e-7), "{a:?}");
        }
    }

    #[test]
    fn the_machine_in_the_design_carries_the_platter_with_the_part_and_puts_the_nose_on_the_tool() {
        use solidcraft_cam_model::{BodyMount, BodyRole, BodyShape, MachineBody, Primitive};
        use solidcraft_math::Vec3 as V;
        let mut m = umc();
        let body = |id: &str, on: BodyMount, p: Primitive| MachineBody {
            id: id.into(),
            name: id.into(),
            source: String::new(),
            role: BodyRole::Table,
            on,
            shape: BodyShape::Primitives { shapes: vec![p] },
            envelope: Vec::new(),
        };
        m.models = vec![
            body("platter", BodyMount::Axis { address: 'C' }, Primitive::Box { min: [-310.0, -260.0, -500.0], max: [-290.0, -240.0, -490.0] }),
            body("nose", BodyMount::Axis { address: 'Z' }, Primitive::Box { min: [-1.0, -1.0, 0.0], max: [1.0, 1.0, 2.0] }),
        ];
        // A WCS turned a quarter about Z and moved, as a setup's may be.
        let wcs = Rigid3 { x: V::new(0.0, 1.0, 0.0), y: V::new(-1.0, 0.0, 0.0), z: V::new(0.0, 0.0, 1.0), shift: V::new(5.0, -7.0, 3.0) };
        let point = |b: &PlacedBody, p: Vec3| apply(&b.pose, p);
        let rest = machine_at(&m, &wcs, O, L, wcs.point(V::new(1.0, 2.0, 3.0)), wcs.vector(V::new(0.0, 0.0, 1.0)), None).unwrap();
        let platter0 = point(&rest.bodies[0], [-300.0, -250.0, -495.0]);
        for a in [unit([-1.0, 0.2, 0.5]), unit([0.3, -0.4, 0.8])] {
            let tip = V::new(4.0, -3.0, 9.0);
            let (td, ad) = (wcs.point(tip), wcs.vector(V::new(a[0], a[1], a[2])));
            let at = machine_at(&m, &wcs, O, L, td, ad, None).unwrap();
            assert!(at.left_out.is_empty());
            assert!(near(point(&at.bodies[0], [-300.0, -250.0, -495.0]), platter0, 1e-7), "{a:?}");
            // The nose's gauge-line point sits L up the tool axis from the tip, in the design.
            let gauge = point(&at.bodies[1], [0.0, 0.0, 0.0]);
            let want = [td.x + L * ad.x, td.y + L * ad.y, td.z + L * ad.z];
            assert!(near(gauge, want, 1e-7), "{a:?}: {gauge:?} vs {want:?}");
        }
    }

    #[test]
    fn on_a_vertical_whose_table_carries_x_and_y_the_table_stays_with_the_part_and_the_nose_follows_the_tool() {
        // Since #429 a Haas vertical's X and Y move the table and only Z moves the head (Vera,
        // #474): drawn around the part, the table must stay put and the spindle nose must move.
        use solidcraft_cam_model::{BodyMount, BodyRole, BodyShape, MachineBody, Primitive};
        use solidcraft_math::Vec3 as V;
        let mut m = vertical();
        let lin = |l, d, t: f64| axis(l, AxisKind::Linear, d, [0.0; 3], Some(-t), Some(0.0));
        m.head_axes = vec![lin('Z', [0.0, 0.0, 1.0], 508.0)];
        m.table_axes = vec![lin('Y', [0.0, 1.0, 0.0], 406.0), lin('X', [1.0, 0.0, 0.0], 762.0)];
        let body = |id: &str, on: BodyMount, p: Primitive| MachineBody {
            id: id.into(),
            name: id.into(),
            source: String::new(),
            role: BodyRole::Table,
            on,
            shape: BodyShape::Primitives { shapes: vec![p] },
            envelope: Vec::new(),
        };
        m.models = vec![
            body("table", BodyMount::Axis { address: 'X' }, Primitive::Box { min: [-500.0, -300.0, -560.0], max: [-200.0, -100.0, -540.0] }),
            body("nose", BodyMount::Axis { address: 'Z' }, Primitive::Box { min: [-1.0, -1.0, 0.0], max: [1.0, 1.0, 2.0] }),
        ];
        let wcs = Rigid3 { x: V::new(0.0, 1.0, 0.0), y: V::new(-1.0, 0.0, 0.0), z: V::new(0.0, 0.0, 1.0), shift: V::new(5.0, -7.0, 3.0) };
        let up = wcs.vector(V::new(0.0, 0.0, 1.0));
        let corner = [-350.0, -200.0, -550.0];
        let first = machine_at(&m, &wcs, O, L, wcs.point(V::new(0.0, 0.0, 0.0)), up, None).unwrap();
        let table0 = apply(&first.bodies[0].pose, corner);
        for tip in [V::new(40.0, -25.0, 3.0), V::new(-60.0, 80.0, -10.0)] {
            let td = wcs.point(tip);
            let at = machine_at(&m, &wcs, O, L, td, up, None).unwrap();
            // The joints are the machine coordinates of the tool over the table, as the replay's.
            assert!(near([at.joints[2], at.joints[1], at.joints[0]], [O[0] + tip.x, O[1] + tip.y, O[2] + tip.z + L], 1e-9), "{:?}", at.joints);
            assert!(near(apply(&at.bodies[0].pose, corner), table0, 1e-9), "the table moved off the part at {tip:?}");
            let gauge = apply(&at.bodies[1].pose, [0.0; 3]);
            assert!(near(gauge, [td.x, td.y, td.z + L], 1e-9), "{gauge:?} vs {td:?}");
        }
    }

    #[test]
    fn the_made_up_offset_is_the_tables_pivot_or_the_middle_of_travel() {
        assert_eq!(nominal_offset(&umc()), P);
        assert_eq!(nominal_offset(&vertical()), [-381.0, -254.0, -254.0]);
    }

    #[test]
    fn an_axis_the_table_cannot_turn_up_is_named() {
        // One rotary (a 4th axis about X): a tool tilted along X cannot be stood up.
        let mut m = vertical();
        m.table_axes = vec![axis('B', AxisKind::Rotary, [1.0, 0.0, 0.0], [0.0; 3], None, None)];
        let e = pose_for_tip(&m, O, L, [0.0; 3], unit([1.0, 0.0, 1.0]), None).unwrap_err();
        assert!(e.contains("cannot stand the tool upright"), "{e}");
        assert!(pose_for_tip(&m, O, L, [0.0; 3], unit([0.0, 1.0, 1.0]), None).is_ok());
    }
}
