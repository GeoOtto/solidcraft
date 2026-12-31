//! Kinematics of the shop's UMCs: known angles worked out by hand from the axis directions,
//! analytic round trips, limits, the B = 0 singularity, unwinding and hostile input.

use std::f64::consts::{FRAC_PI_2, PI};

use solidcraft_cam_kinematics::{
    KinematicsError, Pose, TableTable, TiltPreference, WorkOffset, frame, haas_verticals, mazak_vc_ez_16x, pivot_is_nominal, umc_500, umc_750,
    vf_2ss, vf_9, with_mrzp,
};
use solidcraft_cam_model::{AxisKind, BodyShape, Machine, Primitive};

const EPS: f64 = 1e-9;

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < EPS
}

fn close3(a: [f64; 3], b: [f64; 3]) -> bool {
    (0..3).all(|i| (a[i] - b[i]).abs() < 1e-7)
}

fn umc() -> TableTable {
    TableTable::new(&umc_750(), WorkOffset::default()).unwrap()
}

/// A small deterministic generator, so the round trips cover many directions without a crate.
struct Lcg(u64);
impl Lcg {
    fn next(&mut self) -> f64 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        ((self.0 >> 11) as f64) / ((1u64 << 53) as f64)
    }
}

/// A unit tool axis tilted `tilt` from +Z towards azimuth `azimuth` (from +X towards +Y).
fn axis(tilt: f64, azimuth: f64) -> [f64; 3] {
    [tilt.sin() * azimuth.cos(), tilt.sin() * azimuth.sin(), tilt.cos()]
}

#[test]
fn machines_are_table_table_with_the_published_ranges() {
    // B's minus limit: Haas's -35 on the 750; -30 on the shop's 500 (George, 2026-12-07).
    for (m, b_min) in [(umc_750(), -35.0f64), (umc_500(), -30.0)] {
        assert_eq!(m.head_axes.len(), 3);
        assert!(m.head_axes.iter().all(|a| a.kind == AxisKind::Linear));
        assert_eq!(m.table_axes.iter().map(|a| a.address).collect::<String>(), "BC");
        let b = &m.table_axes[0];
        assert!(close(b.limits.min.unwrap(), b_min.to_radians()), "{}", m.id);
        assert!(close(b.limits.max.unwrap(), 120.0f64.to_radians()));
        assert_eq!(m.table_axes[1].limits.min, None);
        assert!(m.tcpc && m.dynamic_work_offset);
        TableTable::new(&m, WorkOffset::default()).unwrap();
    }
    let travel = |m: &Machine, c: char| -m.head_axes.iter().find(|a| a.address == c).unwrap().limits.min.unwrap();
    assert!(close(travel(&umc_750(), 'X'), 762.0) && close(travel(&umc_750(), 'Y'), 508.0) && close(travel(&umc_750(), 'Z'), 508.0));
    assert!(close(travel(&umc_500(), 'X'), 609.6) && close(travel(&umc_500(), 'Y'), 406.4) && close(travel(&umc_500(), 'Z'), 406.4));
}

#[test]
fn the_mazak_reaches_planes_only_within_its_b_travel() {
    let m = mazak_vc_ez_16x();
    assert_eq!(m.post, "mazak-smooth");
    assert!(!m.tcpc && !m.dynamic_work_offset && pivot_is_nominal(&m));
    assert!(m.post_defaults.smoothing.is_none() && m.post_defaults.park_at_end == solidcraft_cam_model::ParkAtEnd::Stay);
    m.post_defaults.check().unwrap();
    let travel = |c: char| -m.head_axes.iter().find(|a| a.address == c).unwrap().limits.min.unwrap();
    assert!(close(travel('X'), 705.0) && close(travel('Y'), 410.0) && close(travel('Z'), 410.0));
    let k = TableTable::new(&m, WorkOffset::default()).unwrap();
    let (min, max) = ((-110.0f64).to_radians(), 40.0f64.to_radians());
    // A 30 degree plane fits either way; past +40 only the negative tilt is left, at every azimuth.
    for tilt in [30.0f64, 60.0, 90.0, 110.0] {
        for azimuth in [0.0, 1.0, 2.5, -2.0] {
            let b = k.solve(axis(tilt.to_radians(), azimuth), None).unwrap()[0];
            assert!(b >= min - EPS && b <= max + EPS, "tilt {tilt} azimuth {azimuth}: B {}", b.to_degrees());
            assert!(close(b.abs(), tilt.to_radians()), "tilt {tilt}: B {}", b.to_degrees());
            if tilt > 40.0 {
                assert!(b < 0.0, "tilt {tilt} must go negative");
            }
        }
    }
    // Past 110 degrees neither tilt is within travel: the post's reach check refuses the plane.
    for tilt in [111.0f64, 135.0, 180.0] {
        let err = k.solve(axis(tilt.to_radians(), 0.7), None).unwrap_err();
        assert!(matches!(err, KinematicsError::OutOfLimits { .. }), "tilt {tilt}: {err}");
    }
}

#[test]
fn travel_checks_say_they_are_nominal_until_the_mrzp_is_set() {
    // The shop's UMCs carry their own controls' Settings 255-257 (George's photos, 2026-12-07).
    assert!(!umc().pivot_is_nominal());
    assert!(!TableTable::new(&umc_500(), WorkOffset::default()).unwrap().pivot_is_nominal());
    let inch = |v: [f64; 3]| v.map(|x| x * 25.4);
    for (m, mrzp) in [(umc_750(), [-12.8579, -10.0501, -18.6935]), (umc_500(), [-10.3516, -8.0030, -17.0252])] {
        assert!(m.pivot_measured, "{}", m.id);
        for axis in &m.table_axes {
            assert_eq!(axis.pivot, inch(mrzp), "{} {}", m.id, axis.address);
        }
    }
    // A UMC whose pivot is not measured is nominal.
    let mut unmeasured = umc_750();
    unmeasured.pivot_measured = false;
    assert!(TableTable::new(&unmeasured, WorkOffset::default()).unwrap().pivot_is_nominal());
    let measured = with_mrzp(unmeasured, -381.2, -254.3, -600.1);
    assert!(!TableTable::new(&measured, WorkOffset::default()).unwrap().pivot_is_nominal());
    // The flag decides, not the id or the numbers: a UMC saved under the shop's own id, or with a
    // hand-typed pivot, stays nominal until it says it is measured.
    let mut renamed = umc_750();
    renamed.pivot_measured = false;
    renamed.id = "5X-01".into();
    renamed.table_axes[0].pivot = [-380.0, -250.0, -600.0];
    assert!(TableTable::new(&renamed, WorkOffset::default()).unwrap().pivot_is_nominal());
    renamed.pivot_measured = true;
    assert!(!TableTable::new(&renamed, WorkOffset::default()).unwrap().pivot_is_nominal());
    // A 3-axis mill (no rotary axis) has no pivot to measure, so it is never nominal.
    let mut three_axis = umc_750();
    three_axis.table_axes.clear();
    three_axis.pivot_measured = false;
    assert!(!pivot_is_nominal(&three_axis));
    assert!(!pivot_is_nominal(&umc_750()));
}

#[test]
fn machine_json_round_trips() {
    let m = umc_750();
    let json = serde_json::to_string(&m).unwrap();
    assert_eq!(serde_json::from_str::<Machine>(&json).unwrap(), m);
}

#[test]
fn vertical_tool_needs_no_rotation() {
    let k = umc();
    assert_eq!(k.solve([0.0, 0.0, 1.0], None).unwrap(), vec![0.0, 0.0]);
    // At the singularity C is free and keeps the previous angle.
    assert_eq!(k.solve([0.0, 0.0, 1.0], Some(&[0.2, 1.25])).unwrap(), vec![0.0, 1.25]);
    let s = k.rotary_solutions([0.0, 0.0, 1.0], None).unwrap();
    assert!(s.iter().all(|s| s.singular));
}

/// B+90 turns the platter to face -X (George, on the machine), so the WCS +X side faces the
/// spindle: tool axis +X is B 90, C 0.
#[test]
fn known_angles_from_the_axis_directions() {
    let k = umc();
    let s = k.solve([1.0, 0.0, 0.0], None).unwrap();
    assert!(close(s[0], FRAC_PI_2) && close(s[1], 0.0), "{s:?}");
    // The other solution (B -90) is outside B's -35 degree limit.
    let all = k.rotary_solutions([1.0, 0.0, 0.0], None).unwrap();
    assert_eq!(all.len(), 2);
    assert_eq!(all.iter().filter(|s| s.in_limits).count(), 1);

    // -X: B 90 after C turns half a turn.
    let s = k.solve([-1.0, 0.0, 0.0], None).unwrap();
    assert!(close(s[0], FRAC_PI_2) && close(s[1].abs(), PI), "{s:?}");

    // +Y: C+ turns the platter clockwise from above, so C 90 brings +Y to +X, then B 90.
    let s = k.solve([0.0, 1.0, 0.0], None).unwrap();
    assert!(close(s[0], FRAC_PI_2) && close(s[1], FRAC_PI_2), "{s:?}");
    let s = k.solve([0.0, -1.0, 0.0], None).unwrap();
    assert!(close(s[0], FRAC_PI_2) && close(s[1], -FRAC_PI_2), "{s:?}");
}

#[test]
fn the_two_solutions_and_the_preference() {
    let a = axis(30f64.to_radians(), 0.0);
    let k = umc();
    let s = k.solve(a, None).unwrap();
    assert!(close(s[0], 30f64.to_radians()) && close(s[1], 0.0), "{s:?}");
    let k = umc().with_preference(TiltPreference::Negative);
    let s = k.solve(a, None).unwrap();
    assert!(close(s[0], -30f64.to_radians()) && close(s[1].abs(), PI), "{s:?}");
    // 45 degrees negative is past B's -35 limit, so the preference cannot have it.
    let s = k.solve(axis(45f64.to_radians(), 0.0), None).unwrap();
    assert!(close(s[0], 45f64.to_radians()), "{s:?}");
    // With a previous position the nearer solution wins, whatever the preference.
    let k = umc();
    let s = k.solve(a, Some(&[-0.5, 3.0])).unwrap();
    assert!(close(s[0], -30f64.to_radians()) && close(s[1], PI), "{s:?}");
}

#[test]
fn tool_pointing_down_is_out_of_limits() {
    let err = umc().solve([0.0, 0.0, -1.0], None).unwrap_err();
    assert!(matches!(err, KinematicsError::OutOfLimits { .. }), "{err}");
    // 130 degrees of tilt is past B's +120.
    let err = umc().solve(axis(130f64.to_radians(), 0.3), None).unwrap_err();
    assert!(matches!(err, KinematicsError::OutOfLimits { .. }), "{err}");
}

#[test]
fn continuous_c_unwinds_to_the_nearest_turn() {
    let k = umc();
    let a = axis(0.4, 0.2); // C+ turns clockwise from above, so azimuth +0.2 needs C +0.2
    let base = k.solve(a, None).unwrap();
    assert!(close(base[1], 0.2), "{base:?}");
    let turns = 5.0 * std::f64::consts::TAU;
    let s = k.solve(a, Some(&[0.4, turns + 0.1])).unwrap();
    assert!(close(s[1], turns + 0.2), "{s:?}");
    let s = k.solve(a, Some(&[0.4, -turns])).unwrap();
    assert!(close(s[1], -turns + 0.2), "{s:?}");
}

#[test]
fn near_the_singularity_c_holds_still() {
    let k = umc();
    let s = k.solve(axis(1e-9, 1.0), Some(&[0.0, 2.0])).unwrap();
    assert!(close(s[1], 2.0) && s[0].abs() < 1e-8, "{s:?}");
    // Just outside the tolerance the geometry decides C again: of (B +1e-3, C 1) and
    // (B -1e-3, C 1 - pi), the second is nearer a previous C of -1.
    let s = k.solve(axis(1e-3, 1.0), Some(&[0.0, -1.0])).unwrap();
    assert!(close(s[0], -1e-3) && close(s[1], 1.0 - PI), "{s:?}");
}

#[test]
fn table_rotate_turns_the_tool_axis_onto_the_spindle() {
    let k = umc();
    let mut rng = Lcg(7);
    for _ in 0..500 {
        let a = axis(rng.next() * 120f64.to_radians(), rng.next() * 8.0 - 4.0);
        let angles = k.solve(a, None).unwrap();
        assert!(close3(k.table_rotate(&angles, a), [0.0, 0.0, 1.0]), "{a:?} {angles:?}");
    }
}

#[test]
fn forward_of_inverse_is_identity() {
    // A rotated, shifted work offset and a tool length, so every term of the chain is used.
    let work = WorkOffset::from_axes([-300.0, -200.0, -580.0], [0.8, 0.6, 0.0], [0.0, 0.0, 1.0]).unwrap();
    for machine in [umc_750(), with_mrzp(umc_500(), -305.0, -203.0, -480.0)] {
        let k = TableTable::new(&machine, work).unwrap().with_tool_length(120.0).unwrap();
        let mut rng = Lcg(11);
        let mut previous: Option<Vec<f64>> = None;
        for _ in 0..500 {
            let tip = [rng.next() * 100.0 - 50.0, rng.next() * 100.0 - 50.0, rng.next() * 60.0];
            let a = axis(rng.next() * 110f64.to_radians(), rng.next() * 7.0 - 3.5);
            let joints = k.joints(tip, a, previous.as_deref()).unwrap();
            assert_eq!(joints.len(), 5);
            let (tip2, a2) = k.forward(&joints).unwrap();
            assert!(close3(tip, tip2) && close3(a, a2), "{tip:?} {a:?} -> {joints:?} -> {tip2:?} {a2:?}");
            previous = Some(joints);
        }
    }
}

#[test]
fn joints_put_the_control_point_up_the_spindle() {
    // WCS at the pivot, no rotation: a vertical tool at the WCS origin puts the gauge line one
    // tool length above the pivot. Joint order is the head axes' (Z, Y, X), then B, C.
    let m = umc_750();
    let pivot = m.table_axes[0].pivot;
    let k = TableTable::new(&m, WorkOffset::at(pivot)).unwrap().with_tool_length(100.0).unwrap();
    assert_eq!(k.addresses(), vec!['Z', 'Y', 'X', 'B', 'C']);
    let j = k.joints([0.0, 0.0, 0.0], [0.0, 0.0, 1.0], None).unwrap();
    assert!(close(j[0], pivot[2] + 100.0) && close(j[1], pivot[1]) && close(j[2], pivot[0]), "{j:?}");
    // Tilted to B 90 the WCS +X side faces up: a point 10 mm along WCS +X is 10 mm above the pivot.
    let j = k.joints([10.0, 0.0, 0.0], [1.0, 0.0, 0.0], None).unwrap();
    assert!(close(j[0], pivot[2] + 110.0) && close(j[2], pivot[0]) && close(j[3], FRAC_PI_2), "{j:?}");
}

#[test]
fn body_transforms_chain_to_the_wcs() {
    let work = WorkOffset::at([-350.0, -250.0, -600.0]);
    let k = TableTable::new(&umc_750(), work).unwrap();
    let joints = k.joints([5.0, 6.0, 7.0], axis(0.7, 1.1), None).unwrap();
    let poses = k.body_transforms(&joints).unwrap();
    assert_eq!(poses.len(), 5);
    // The spindle (Z's body) moves by every linear joint; X's body only by X.
    let control = frame::add(frame::add([0.0, 0.0, joints[0]], [0.0, joints[1], 0.0]), [joints[2], 0.0, 0.0]);
    assert!(close3(poses[0].origin, control));
    assert!(close3(poses[2].origin, [joints[2], 0.0, 0.0]));
    // The platter's pose composed with the work offset is the WCS pose.
    let wcs = poses[4].compose(&Pose { origin: work.origin, rotation: work.rotation });
    let expected = k.wcs_pose(&joints[3..]);
    assert!(close3(wcs.point([1.0, 2.0, 3.0]), expected.point([1.0, 2.0, 3.0])));
    // The tip lands on the spindle line.
    assert!(close3(wcs.point([5.0, 6.0, 7.0]), control));
}

#[test]
fn tilted_plane_for_three_plus_two() {
    let k = umc();
    // A plane on the WCS +Y face: Z along +Y, X along +X.
    let t = k.tilted_plane([0.0, 25.0, 10.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], None).unwrap();
    assert!(close(t.angles[0], FRAC_PI_2) && close(t.angles[1], FRAC_PI_2), "{:?}", t.angles);
    assert!(close3(frame::column(&t.rotation, 2), [0.0, 0.0, 1.0]));
    // The columns stay a right-handed orthonormal frame.
    let (x, y, z) = (frame::column(&t.rotation, 0), frame::column(&t.rotation, 1), frame::column(&t.rotation, 2));
    assert!(close(frame::dot(x, y), 0.0) && close3(frame::cross(x, y), z));
    // The origin turns with the table about the WCS origin: its +Y offset now points up.
    assert!(close(t.origin[2], 25.0), "{:?}", t.origin);
}

#[test]
fn limit_violations_name_the_axis() {
    let k = umc();
    let j = vec![-100.0, 10.0, -400.0, 2.5, 0.0];
    let v = k.limit_violations(&j);
    assert_eq!(v.iter().map(|v| v.address).collect::<String>(), "YB");
    assert!(k.limit_violations(&[-100.0, -100.0, -100.0, 0.0, 100.0]).is_empty());
}

#[test]
fn hostile_input_is_an_error_not_a_crash() {
    let k = umc();
    assert!(k.solve([f64::NAN, 0.0, 1.0], None).is_err());
    assert!(k.solve([0.0, 0.0, 0.0], None).is_err());
    assert!(k.solve([0.0, 0.0, 1.0], Some(&[1.0])).is_err());
    assert!(k.solve([0.0, 0.0, 1.0], Some(&[f64::INFINITY, 0.0])).is_err());
    assert!(k.joints([f64::NAN, 0.0, 0.0], [0.0, 0.0, 1.0], None).is_err());
    assert!(k.forward(&[0.0; 4]).is_err());
    assert!(k.forward(&[0.0, 0.0, 0.0, f64::NAN, 0.0]).is_err());
    assert!(k.body_transforms(&[]).is_err());
    assert!(umc().with_tool_length(f64::NAN).is_err());
    assert!(umc().with_singular_tolerance(-1.0).is_err());
    assert!(k.tilted_plane([0.0; 3], [0.0, 0.0, 1.0], [0.0, 0.0, 1.0], None).is_err());
    let _ = k.table_rotate(&[], [1.0, 0.0, 0.0]);
    let _ = k.limit_violations(&[]);

    let mut m = umc_750();
    m.head_axes.pop();
    assert!(TableTable::new(&m, WorkOffset::default()).is_err());
    let mut m = umc_750();
    m.table_axes[1].direction = [0.0, 2.0, 0.0];
    assert!(TableTable::new(&m, WorkOffset::default()).is_err(), "parallel rotaries");
    let mut m = umc_750();
    m.table_axes[0].pivot = [f64::NAN, 0.0, 0.0];
    assert!(TableTable::new(&m, WorkOffset::default()).is_err());
    let mut m = umc_750();
    m.table_axes[0].limits.min = Some(3.0);
    assert!(TableTable::new(&m, WorkOffset::default()).is_err(), "min above max");
    let mirrored = WorkOffset { origin: [0.0; 3], rotation: [[-1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]] };
    assert!(TableTable::new(&umc_750(), mirrored).is_err());
}

#[test]
fn index_planes_at_b_90_face_the_way_the_shop_confirmed() {
    // The Mazak's C+ turns clockwise seen from above, like the UMCs (George at the machine,
    // proshop-project #25, 2026-12-07). Its B direction is not confirmed yet, so only C is held.
    let mazak = mazak_vc_ez_16x();
    let c = mazak.table_axes.iter().find(|a| a.address == 'C').unwrap();
    assert!(close3(c.direction, [0.0, 0.0, -1.0]), "Mazak C turns clockwise from above");
    // Cutting feed 8,000 mm/min (315 ipm), below the 32,000 mm/min rapids (manual table 1-1).
    assert!((mazak.max_feed - 8000.0).abs() < 1e-9 && mazak.max_feed < mazak.rapid_feed);
    let k = umc();
    // B+90 turns the platter to face -X and C+ turns it clockwise seen from above, so at B = 90
    // the WCS direction brought up to the spindle is +X at C0, then turns +Y, -X, -Y.
    let expected = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [-1.0, 0.0, 0.0], [0.0, -1.0, 0.0]];
    for (i, z) in expected.iter().enumerate() {
        let c = i as f64 * FRAC_PI_2;
        assert!(close3(k.tool_axis_at(&[FRAC_PI_2, c]).unwrap(), *z), "C {}", c.to_degrees());
        let plane = k.index_plane(&[FRAC_PI_2, c], [0.0; 3], [0.0, 0.0, 1.0]).unwrap();
        assert_eq!(plane.angles, vec![FRAC_PI_2, c]);
        // The plane's Z turns onto the spindle, and its X is the WCS +Z made square: still +Z.
        assert!(close3(frame::column(&plane.rotation, 2), [0.0, 0.0, 1.0]));
        assert!(close3(frame::column(&plane.rotation, 0), k.table_rotate(&plane.angles, [0.0, 0.0, 1.0])));
        // And it agrees with the 3+2 solve run forwards.
        let forward = k.tilted_plane([0.0; 3], [0.0, 0.0, 1.0], *z, Some(&[FRAC_PI_2, c])).unwrap();
        assert!(close(forward.angles[0], FRAC_PI_2) && close(forward.angles[1], c), "{:?}", forward.angles);
    }
}

#[test]
fn the_tool_axis_makes_the_b_angle_with_the_wcs_z() {
    let k = umc();
    let mut r = Lcg(7);
    for _ in 0..500 {
        let b = (-35.0f64).to_radians() + r.next() * 155.0f64.to_radians();
        let c = (r.next() - 0.5) * 4.0 * PI;
        let a = k.tool_axis_at(&[b, c]).unwrap();
        assert!(close(frame::norm(a), 1.0));
        assert!((a[2].clamp(-1.0, 1.0).acos() - b.abs()).abs() < 1e-9, "B {b} C {c}: {a:?}");
    }
}

#[test]
fn solve_locked_round_trips_and_holds_the_locked_rotary_exactly() {
    let k = umc();
    let mut r = Lcg(11);
    for _ in 0..500 {
        let b = (-35.0f64).to_radians() + r.next() * 155.0f64.to_radians();
        let c = (r.next() - 0.5) * 6.0 * PI;
        let a = k.tool_axis_at(&[b, c]).unwrap();
        // B held: C comes back on the turn nearest the previous C.
        let near = [b, c + 0.2];
        let got = k.solve_locked(a, (0, b), Some(&near)).unwrap();
        assert_eq!(got[0], b, "B is held exactly");
        if b.abs() > 1e-3 {
            assert!((got[1] - c).abs() < 1e-7, "B {b} C {c}: {got:?}");
        }
        assert!(close3(k.tool_axis_at(&got).unwrap(), a));
        // C held: the one B that reaches it.
        let got = k.solve_locked(a, (1, c), None).unwrap();
        assert_eq!(got[1], c, "C is held exactly");
        assert!(close3(k.tool_axis_at(&got).unwrap(), a), "B {b} C {c}: {got:?}");
    }
}

#[test]
fn solve_locked_refuses_what_the_free_rotary_alone_cannot_reach() {
    let k = umc();
    let b = 0.6;
    // Off the cone: the axis needs B = 0.61, not the held 0.6.
    let off = k.tool_axis_at(&[b + 0.01, 1.0]).unwrap();
    assert!(matches!(k.solve_locked(off, (0, b), None), Err(KinematicsError::Unreachable { .. })));
    // A held B outside travel, and a C turn that would need B outside travel.
    let a = k.tool_axis_at(&[b, 1.0]).unwrap();
    assert!(matches!(k.solve_locked(a, (0, 2.5), None), Err(KinematicsError::OutOfLimits { .. } | KinematicsError::Unreachable { .. })));
    let steep = axis(130.0f64.to_radians(), 0.3);
    assert!(matches!(k.solve_locked(steep, (1, 0.0), None), Err(KinematicsError::OutOfLimits { .. } | KinematicsError::Unreachable { .. })));
    assert!(matches!(k.index_plane(&[2.5, 0.0], [0.0; 3], [1.0, 0.0, 0.0]), Err(KinematicsError::OutOfLimits { .. })));
    // At B = 0 the axis is along C: C has no say, so it keeps the previous angle.
    let up = k.solve_locked([0.0, 0.0, 1.0], (0, 0.0), Some(&[0.0, 1.3])).unwrap();
    assert_eq!(up, vec![0.0, 1.3]);
}

#[test]
fn index_plane_x_is_projected_and_refused_when_it_projects_to_nothing() {
    let k = umc();
    // At B90 C0 the plane's Z is WCS +X: an X along it has no part square to Z.
    let err = k.index_plane(&[FRAC_PI_2, 0.0], [0.0; 3], [2.0, 0.0, 0.0]).unwrap_err();
    assert!(matches!(err, KinematicsError::InvalidInput(_)), "{err}");
    let plane = k.index_plane(&[FRAC_PI_2, 0.0], [10.0, 0.0, 0.0], [1.0, 1.0, 0.0]).unwrap();
    assert!(close3(frame::column(&plane.rotation, 0), k.table_rotate(&plane.angles, [0.0, 1.0, 0.0])));
    assert!(close3(plane.origin, k.table_rotate(&plane.angles, [10.0, 0.0, 0.0])));
}

#[test]
fn locked_and_indexed_inputs_never_panic() {
    let k = umc();
    let bad = [f64::NAN, f64::INFINITY, -f64::INFINITY, 1e308, -0.0];
    for v in bad {
        let _ = k.tool_axis_at(&[v, 0.0]);
        let _ = k.tool_axis_at(&[0.0, v]);
        let _ = k.index_plane(&[v, v], [v; 3], [v, 0.0, 1.0]);
        let _ = k.solve_locked([v, 0.0, 1.0], (0, v), Some(&[v, v]));
        let _ = k.solve_locked([0.0, 0.0, 1.0], (1, v), None);
    }
    assert!(k.tool_axis_at(&[]).is_err() && k.tool_axis_at(&[0.0, 0.0, 0.0]).is_err());
    assert!(k.tool_axis_at(&[f64::NAN, 0.0]).is_err());
    assert!(k.solve_locked([0.0, 0.0, 1.0], (2, 0.0), None).is_err());
    assert!(k.solve_locked([0.0, 0.0, 0.0], (0, 0.0), None).is_err());
    assert!(k.solve_locked([0.0, 0.0, 1.0], (0, f64::NAN), None).is_err());
}

#[test]
fn the_verticals_carry_their_published_travel_and_feeds() {
    let all = haas_verticals();
    assert_eq!(all.len(), 6);
    assert_eq!(all[0].id, "haas-vf-2ss");
    let mut ids: Vec<_> = all.iter().map(|m| m.id.clone()).collect();
    ids.sort();
    ids.dedup();
    assert_eq!(ids.len(), 6);
    for m in &all {
        assert_eq!(m.post, "haas-ngc");
        assert!(!m.tcpc && !m.dynamic_work_offset);
        assert!(!solidcraft_cam_kinematics::pivot_is_nominal(m), "{}: no rotary, nothing nominal", m.id);
        // On a vertical the head carries Z and the table X and Y (saddle Y on the base first).
        assert_eq!(m.head_axes.iter().map(|a| a.address).collect::<String>(), "Z");
        assert_eq!(m.table_axes.iter().map(|a| a.address).collect::<String>(), "YX");
        assert!(m.head_axes.iter().chain(&m.table_axes).all(|a| a.kind == AxisKind::Linear));
        assert!(m.max_feed <= m.rapid_feed && m.max_spindle_rpm > 0.0);
        assert!(m.proshop_resources.is_empty(), "the shop's own file names its work cells");
    }
    // Only these have a tool setter on the table (George, 2026-12-22); both UMCs do too.
    let with: Vec<&str> = all.iter().filter(|m| m.tool_setter == Some(true)).map(|m| m.id.as_str()).collect();
    assert_eq!(with, ["haas-vf-2ss", "haas-vm-6", "haas-smm2"]);
    assert!(all.iter().all(|m| m.tool_setter.is_some()));
    let vf2 = vf_2ss();
    let travel = |m: &Machine, a: char| m.head_axes.iter().chain(&m.table_axes).find(|x| x.address == a).and_then(|x| x.limits.min).unwrap();
    assert!((travel(&vf2, 'X') + 762.0).abs() < 1e-9);
    assert!((travel(&vf2, 'Y') + 406.4).abs() < 1e-9);
    assert!((travel(&vf2, 'Z') + 508.0).abs() < 1e-9);
    assert!((vf2.rapid_feed - 1400.0 * 25.4).abs() < 1e-9);
    assert!((travel(&vf_9(), 'X') + 84.0 * 25.4).abs() < 1e-9);
}

#[test]
fn the_shop_machines_carry_haass_published_times_and_only_those() {
    use solidcraft_cam_kinematics::timing;
    let change = |id: &str| {
        let m = haas_verticals().into_iter().chain([umc_750(), umc_500()]).find(|m| m.id == id).unwrap();
        m.timing.tool_change_s
    };
    assert_eq!(change("haas-vf-2ss"), Some(1.6));
    for id in ["haas-vm-3-2013", "haas-vm-3-2017", "haas-vm-6", "haas-vf-9", "haas-umc-750", "haas-umc-500"] {
        assert_eq!(change(id), Some(2.8), "{id}");
    }
    // Haas publishes none for the Super Mini Mill 2 with its tool changer, so nothing is claimed.
    assert_eq!(change("haas-smm2"), None);
    assert!((umc_750().timing.rotary_rate.unwrap().to_degrees() - 50.0).abs() < 1e-9);
    assert_eq!(haas_verticals()[0].timing.rotary_rate, None);
    // A job saved before the times were kept carries a copy with none: the shop's machine says.
    let mut old = umc_750();
    old.timing = Default::default();
    assert_eq!(timing(&old), umc_750().timing);
    // Its tool change time is today's model's; one timed at the machine, or none, isn't.
    use solidcraft_cam_kinematics::published_tool_change;
    assert!(published_tool_change(&old) && published_tool_change(&umc_750()));
    let mut timed = umc_750();
    timed.timing.tool_change_s = Some(4.5);
    assert!(!published_tool_change(&timed) && !published_tool_change(&solidcraft_cam_kinematics::super_mini_mill_2()));
    old.id = "someone-elses".into();
    assert!(timing(&old).is_empty());
}

/// The table's middle, in inches from home: the C centerline and the platter's top on a UMC, the
/// middle of travel and Haas's home nose-to-table distance on a vertical. Nothing here is measured,
/// and the Mazak's is not known.
#[test]
fn every_haas_says_where_its_table_is_and_that_it_is_not_measured() {
    let inches = |m: &Machine| {
        let t = m.table.as_ref().unwrap();
        assert!(!t.measured && !t.source.is_empty(), "{}", m.id);
        (t.middle.map(|v| v / 25.4), t.size.map(|v| v / 25.4), t.round)
    };
    let near = |a: &[f64], b: &[f64]| a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-9);
    let platter_agrees = |m: &Machine| {
        let platter = m.models.iter().find(|b| b.id == "platter").unwrap();
        let BodyShape::Primitives { shapes } = &platter.shape else { panic!("{}", m.id) };
        let Primitive::Cylinder { base, radius, height, .. } = shapes[0] else { panic!("{}", m.id) };
        let t = m.table.as_ref().unwrap();
        near(&t.middle, &[base[0], base[1], base[2] + height]) && near(&t.size, &[radius * 2.0; 2])
    };
    for (m, middle) in [(umc_750(), [-12.8579, -10.0501, -20.6935]), (umc_500(), [-10.3516, -8.0030, -19.0252])] {
        let (at, _, round) = inches(&m);
        assert!(near(&at, &middle) && round, "{} {at:?}", m.id);
        // The platter the machine check uses has the same top and middle.
        assert!(platter_agrees(&m), "{}", m.id);
    }
    for m in haas_verticals() {
        let (at, size, round) = inches(&m);
        let travel = |c: char| m.head_axes.iter().chain(&m.table_axes).find(|a| a.address == c).unwrap().limits.min.unwrap() / 25.4;
        assert!(near(&at[..2], &[travel('X') / 2.0, travel('Y') / 2.0]) && !round, "{} {at:?}", m.id);
        // Haas's nearest is about 4 in over the table with Z all the way down.
        let nearest = travel('Z') - at[2];
        assert!((3.9..=4.3).contains(&nearest), "{} {nearest}", m.id);
        assert!(size[0] >= size[1], "{}", m.id);
    }
    assert!(mazak_vc_ez_16x().table.is_none());
    // Better settings take the platter with them, table and drawn body alike.
    let moved = with_mrzp(umc_750(), -12.0 * 25.4, -10.0 * 25.4, -18.0 * 25.4);
    assert!(near(&inches(&moved).0, &[-12.0, -10.0, -20.0]) && platter_agrees(&moved));
    let BodyShape::Primitives { shapes } = &moved.models.iter().find(|b| b.id == "cradle").unwrap().shape else { panic!() };
    let Primitive::Box { min, max } = shapes[0] else { panic!() };
    assert!(near(&[(min[0] + max[0]) / 2.0, (min[1] + max[1]) / 2.0], &[-12.0 * 25.4, -10.0 * 25.4]));
}

/// The settings say where the pivot is; they don't move a table somebody read off the machine.
#[test]
fn better_settings_leave_a_measured_table_where_it_is() {
    let mut m = umc_750();
    m.table.as_mut().unwrap().measured = true;
    let moved = with_mrzp(m.clone(), -12.0 * 25.4, -10.0 * 25.4, -18.0 * 25.4);
    assert_eq!(moved.table, m.table);
    assert_eq!(moved.models, m.models);
    assert_eq!(moved.table_axes[0].pivot[0], -12.0 * 25.4);
}

/// The two VM-3s are shown by their letters; what a job saves, and posts, is as it was.
#[test]
fn the_two_vm_3s_are_shown_by_their_letters() {
    use solidcraft_cam_kinematics::{shown_name, vf_2ss, vm_3_2013, vm_3_2017};
    let shown = [vm_3_2013(), vm_3_2017(), vf_2ss()].map(|m| shown_name(&m.id, &m.name).to_owned());
    assert_eq!(shown, ["Haas VM3-A", "Haas VM3-B", "Haas VF-2SS"]);
    assert_eq!(vm_3_2013().name, "Haas VM-3 (2013)");
    assert_eq!(shown_name("haas-vm-3-2013", "Back corner"), "Back corner");
}
