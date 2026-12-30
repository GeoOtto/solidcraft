//! Probing: the expanded cycle every checker walks, and how probe operations and moves are
//! written. Expected points are worked by hand below each test from the cycle's definition in
//! `cam_model::probe` (manual: Renishaw H-2000-6222; Q p. 3-2, R p. 3-3, cycles pp. 7-2 to 7-10).
//! Every test uses a 6 mm stylus (r = 3), the shop's Q = 10.16 (0.4 in) and R = 5.08 (0.2 in).

use cad_geom::det::DetMath;
use solidcraft_cam_model::probe::{DEFAULT_OVERTRAVEL, DEFAULT_PROBE_CLEARANCE, DEFAULT_PROBE_FEED};
use solidcraft_cam_model::{
    DEFAULT_CORRECTION_LIMIT, Finding, FindingKind, Move, MoveKind, Probe, ProbeAxis, ProbeCycle, ProbeKind, ProbeLeftOut, ProbeUpdate, Strategy,
};

const R: f64 = 3.0;
const Q: f64 = 10.16;
const RC: f64 = 5.08;
const F: f64 = 1016.0;

fn points(c: &ProbeCycle, start: [f64; 3]) -> Vec<[f64; 3]> {
    let moves = c.expanded(start, R, Q, RC, F).unwrap();
    assert!(moves.iter().all(|m| m.kind == MoveKind::Linear && m.feed == F && m.axis == [0.0, 0.0, 1.0]));
    moves.iter().map(|m| m.to).collect()
}

fn close(a: &[[f64; 3]], b: &[[f64; 3]]) {
    assert_eq!(a.len(), b.len(), "{a:?} vs {b:?}");
    for (p, q) in a.iter().zip(b) {
        for i in 0..3 {
            assert!((p[i] - q[i]).abs() < 1e-9, "{a:?} vs {b:?}");
        }
    }
}

#[test]
fn a_surface_x_touch_runs_q_past_where_the_ball_meets_the_face() {
    // Face at X0 facing -X; the tip starts r + R off it, at X-8.08. The ball meets the face with
    // the tip at X-3 (r short of it); Q past that is X7.16. Then back to the start.
    let c = ProbeCycle::Surface { axis: ProbeAxis::X, target: 0.0 };
    close(&points(&c, [-8.08, 5.0, -4.0]), &[[7.16, 5.0, -4.0], [-8.08, 5.0, -4.0]]);
    // From the other side (face at X0 facing +X, start at X8.08) the touch runs to X-7.16.
    close(&points(&c, [8.08, 5.0, -4.0]), &[[-7.16, 5.0, -4.0], [8.08, 5.0, -4.0]]);
}

#[test]
fn a_surface_z_touch_down_meets_the_face_with_the_tip_and_up_with_the_ball_top() {
    // Down onto Z0: the tip is the ball's lowest point, so it touches at Z0; Q past is Z-10.16.
    let down = ProbeCycle::Surface { axis: ProbeAxis::Z, target: 0.0 };
    close(&points(&down, [1.0, 2.0, 8.08]), &[[1.0, 2.0, -10.16], [1.0, 2.0, 8.08]]);
    // Up under a face at Z-10: the ball's top touches with the tip a ball (6 mm) below, at Z-16;
    // Q past is Z-5.84.
    let up = ProbeCycle::Surface { axis: ProbeAxis::Z, target: -10.0 };
    close(&points(&up, [1.0, 2.0, -30.0]), &[[1.0, 2.0, -5.84], [1.0, 2.0, -30.0]]);
}

#[test]
fn a_surface_start_already_at_the_touch_is_refused() {
    // Tip at X-3 with the face at X0: the ball is already on the face.
    let c = ProbeCycle::Surface { axis: ProbeAxis::X, target: 0.0 };
    assert!(c.expanded([-3.0, 0.0, 0.0], R, Q, RC, F).is_err());
    let down = ProbeCycle::Surface { axis: ProbeAxis::Z, target: 0.0 };
    assert!(down.expanded([0.0, 0.0, 0.0], R, Q, RC, F).is_err());
}

#[test]
fn a_web_goes_out_past_each_side_drops_and_touches_inward() {
    // A web 20 wide on X0, start above it at Z10, measured at Z-4. Out: 10 + R 5.08 + r 3 =
    // 18.08 from the centre. The ball meets the wall at X-10 with the tip at X-13; Q in from that
    // is X-2.84. Mirror for +X.
    let c = ProbeCycle::Web { axis: ProbeAxis::X, width: 20.0, z: -4.0 };
    close(
        &points(&c, [0.0, 7.0, 10.0]),
        &[
            [-18.08, 7.0, 10.0],
            [-18.08, 7.0, -4.0],
            [-2.84, 7.0, -4.0],
            [-18.08, 7.0, -4.0],
            [-18.08, 7.0, 10.0],
            [18.08, 7.0, 10.0],
            [18.08, 7.0, -4.0],
            [2.84, 7.0, -4.0],
            [18.08, 7.0, -4.0],
            [18.08, 7.0, 10.0],
            [0.0, 7.0, 10.0],
        ],
    );
}

#[test]
fn a_boss_is_a_web_on_all_four_sides() {
    // A 20 mm boss at (0, 0): -X, +X as the web above, then -Y, +Y the same on Y.
    let c = ProbeCycle::Boss { diameter: 20.0, z: -4.0 };
    let p = points(&c, [0.0, 0.0, 10.0]);
    assert_eq!(p.len(), 21);
    close(&p[10..15], &[[0.0, -18.08, 10.0], [0.0, -18.08, -4.0], [0.0, -2.84, -4.0], [0.0, -18.08, -4.0], [0.0, -18.08, 10.0]]);
    close(&p[20..], &[[0.0, 0.0, 10.0]]);
}

#[test]
fn a_pocket_and_a_bore_touch_outward_from_the_centre() {
    // A pocket 20 wide: the ball meets the wall at X10 with the tip at X7; Q past is X17.16.
    let c = ProbeCycle::Pocket { axis: ProbeAxis::Y, width: 20.0 };
    close(&points(&c, [1.0, 0.0, -4.0]), &[[1.0, -17.16, -4.0], [1.0, 0.0, -4.0], [1.0, 17.16, -4.0], [1.0, 0.0, -4.0]]);
    // A 30 mm bore: 15 - 3 + 10.16 = 22.16 each way, X then Y.
    let b = ProbeCycle::Bore { diameter: 30.0 };
    close(
        &points(&b, [0.0, 0.0, -4.0]),
        &[
            [-22.16, 0.0, -4.0],
            [0.0, 0.0, -4.0],
            [22.16, 0.0, -4.0],
            [0.0, 0.0, -4.0],
            [0.0, -22.16, -4.0],
            [0.0, 0.0, -4.0],
            [0.0, 22.16, -4.0],
            [0.0, 0.0, -4.0],
        ],
    );
}

#[test]
fn impossible_cycles_are_refused() {
    let start = [0.0, 0.0, 10.0];
    // A 6 mm bore has no room for a 6 mm stylus.
    assert!(ProbeCycle::Bore { diameter: 6.0 }.expanded(start, R, Q, RC, F).is_err());
    // A web measured above where it starts, or on Z.
    assert!(ProbeCycle::Web { axis: ProbeAxis::X, width: 20.0, z: 10.0 }.expanded(start, R, Q, RC, F).is_err());
    assert!(ProbeCycle::Web { axis: ProbeAxis::Z, width: 20.0, z: -4.0 }.expanded(start, R, Q, RC, F).is_err());
    assert!(ProbeCycle::Pocket { axis: ProbeAxis::Z, width: 20.0 }.expanded(start, R, Q, RC, F).is_err());
    // Values that are not positive numbers.
    let s = ProbeCycle::Surface { axis: ProbeAxis::X, target: 50.0 };
    for (r, q, rc, f) in [(0.0, Q, RC, F), (R, -1.0, RC, F), (R, Q, f64::NAN, F), (R, Q, RC, 0.0)] {
        assert!(s.expanded(start, r, q, rc, f).is_err());
    }
    assert!(s.expanded([f64::INFINITY, 0.0, 0.0], R, Q, RC, F).is_err());
}

#[test]
fn a_probe_move_gives_its_expanded_path_and_other_moves_none() {
    let m = Move {
        role: solidcraft_cam_model::MoveRole::Auto,
        kind: MoveKind::Probe {
            cycle: ProbeCycle::Surface { axis: ProbeAxis::X, target: 0.0 },
            overtravel: Q,
            clearance: RC,
            stylus_radius: R,
            update: Default::default(),
        },
        to: [-8.08, 0.0, -4.0],
        axis: [0.0, 0.0, 1.0],
        feed: F,
    };
    let path = m.probe_path().unwrap().unwrap();
    close(&path.iter().map(|m| m.to).collect::<Vec<_>>(), &[[7.16, 0.0, -4.0], [-8.08, 0.0, -4.0]]);
    let line = Move { kind: MoveKind::ProbeMove, ..m };
    assert!(line.probe_path().is_none());
}

#[test]
fn a_probe_operation_reads_with_the_shops_defaults() {
    let json = r#"{"strategy":"probe","probe":"rect_boss","target":["part::top_boss"]}"#;
    let s: Strategy = serde_json::from_str(json).unwrap();
    let Strategy::Probe(p) = &s else { panic!("{s:?}") };
    assert_eq!(
        p,
        &Probe {
            probe: ProbeKind::RectBoss,
            target: vec!["part::top_boss".into()],
            overtravel: 10.16,
            feed: 1016.0,
            clearance: 5.08,
            from_stock: false,
            picks: Vec::new(),
            stock_left: 0.0,
            update: ProbeUpdate::WorkOffset,
            angle: Default::default(),
            print: Default::default(),
            depth: None,
        }
    );
    assert_eq!((DEFAULT_OVERTRAVEL, DEFAULT_PROBE_FEED, DEFAULT_PROBE_CLEARANCE), (0.4 * 25.4, 40.0 * 25.4, 0.2 * 25.4));
    let back: Strategy = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
    assert_eq!(back, s);
}

/// Printing is left out of the file when off (older files read and write unchanged), and W2's
/// choice reads back.
#[test]
fn a_probe_that_prints_writes_print_only_when_on() {
    let json = r#"{"strategy":"probe","probe":"bore","target":["part::bore"]}"#;
    let mut s: Strategy = serde_json::from_str(json).unwrap();
    assert!(!serde_json::to_string(&s).unwrap().contains("print"));
    if let Strategy::Probe(p) = &mut s {
        p.print = solidcraft_cam_model::ProbePrint::NextComponent;
    }
    let text = serde_json::to_string(&s).unwrap();
    assert!(text.contains(r#""print":"next_component""#), "{text}");
    assert_eq!(serde_json::from_str::<Strategy>(&text).unwrap(), s);
}

#[test]
fn probe_moves_and_the_left_out_finding_round_trip() {
    let m = Move {
        role: solidcraft_cam_model::MoveRole::Auto,
        kind: MoveKind::Probe {
            cycle: ProbeCycle::Web { axis: ProbeAxis::Y, width: 20.0, z: -4.0 },
            overtravel: Q,
            clearance: RC,
            stylus_radius: R,
            update: Default::default(),
        },
        to: [0.0, 0.0, 10.0],
        axis: [0.0, 0.0, 1.0],
        feed: F,
    };
    let text = serde_json::to_string(&m).unwrap();
    assert!(text.contains(r#""kind":"probe""#) && text.contains(r#""cycle":"web""#), "{text}");
    assert_eq!(serde_json::from_str::<Move>(&text).unwrap(), m);
    let f = Finding {
        at: [0.0, 0.0, -4.0],
        kind: FindingKind::ProbeCycleLeftOut { cycle: ProbeKind::RectBoss, feature: "part::top_boss".into(), why: ProbeLeftOut::Collision },
    };
    let text = serde_json::to_string(&f).unwrap();
    assert!(text.contains(r#""kind":"probe_cycle_left_out""#), "{text}");
    assert_eq!(serde_json::from_str::<Finding>(&text).unwrap(), f);
}

#[test]
fn a_probe_operation_round_trips_inside_an_operation() {
    // The operation kind's own tag `kind` (three_axis) sits beside the strategy's fields in JSON,
    // so the probe's type must not be called `kind` too.
    let json = r#"{"id":"o","name":"Probe top","tool":"probe","preset":null,"spindle_rpm":0.0,"cutting_feed":1016.0,
        "plunge_feed":1016.0,"coolant":"off",
        "kind":{"kind":"three_axis","strategy":"probe","probe":"surface_z","target":["part::top"]},"suppressed":false}"#;
    let op: solidcraft_cam_model::Operation = serde_json::from_str(json).unwrap();
    let solidcraft_cam_model::OperationKind::ThreeAxis(Strategy::Probe(p)) = &op.kind else { panic!("{op:?}") };
    assert_eq!((p.probe, p.overtravel), (ProbeKind::SurfaceZ, DEFAULT_OVERTRAVEL));
    let back: solidcraft_cam_model::Operation = serde_json::from_str(&serde_json::to_string(&op).unwrap()).unwrap();
    assert_eq!(back, op);
}

#[test]
fn an_external_corner_touches_the_y_face_then_the_x_face_each_as_far_past_the_corner_as_the_start_is_short() {
    // The part fills X >= 0, Y >= 0; its corner is at X0 Y0. The tip starts 10 short in X and 8
    // short in Y, at the measuring height (manual p. 7-20: down first with a protected move).
    // Y face first (p. 7-17): along X to 10 past the corner ("a and b are equal"), in at the face:
    // the ball meets Y0 with the tip at Y-3, Q past is Y7.16; out, back to the start. Then along
    // Y to 8 past the corner, in at the X face to X7.16, out, back to the start.
    let c = ProbeCycle::Corner { internal: false, x: 0.0, y: 0.0 };
    close(
        &points(&c, [-10.0, -8.0, -5.0]),
        &[
            [10.0, -8.0, -5.0],
            [10.0, 7.16, -5.0],
            [10.0, -8.0, -5.0],
            [-10.0, -8.0, -5.0],
            [-10.0, 8.0, -5.0],
            [7.16, 8.0, -5.0],
            [-10.0, 8.0, -5.0],
            [-10.0, -8.0, -5.0],
        ],
    );
    // The opposite corner of a part that ends at X50 Y40, from 6 and 5 outside it: everything
    // mirrors. 50 - 6 = 44; the ball meets Y40 with the tip at Y43, Q past is Y32.84; 40 - 5 = 35;
    // X50 is met at X53, Q past is X42.84.
    let c = ProbeCycle::Corner { internal: false, x: 50.0, y: 40.0 };
    close(
        &points(&c, [56.0, 45.0, -5.0]),
        &[
            [44.0, 45.0, -5.0],
            [44.0, 32.84, -5.0],
            [44.0, 45.0, -5.0],
            [56.0, 45.0, -5.0],
            [56.0, 35.0, -5.0],
            [42.84, 35.0, -5.0],
            [56.0, 35.0, -5.0],
            [56.0, 45.0, -5.0],
        ],
    );
}

#[test]
fn an_internal_corner_touches_each_face_straight_from_the_start() {
    // The manual's own example (p. 7-16): corner at X20 Y20, start at X10 Y10. Y face first: the
    // ball meets Y20 with the tip at Y17, Q past is Y27.16; back; then the X face the same.
    let c = ProbeCycle::Corner { internal: true, x: 20.0, y: 20.0 };
    close(&points(&c, [10.0, 10.0, -5.0]), &[[10.0, 27.16, -5.0], [10.0, 10.0, -5.0], [27.16, 10.0, -5.0], [10.0, 10.0, -5.0]]);
}

#[test]
fn a_corner_start_not_clear_of_both_faces_is_refused() {
    // 3 mm short in X with a 3 mm stylus radius: the ball is on the face's plane already.
    for internal in [false, true] {
        let c = ProbeCycle::Corner { internal, x: 0.0, y: 0.0 };
        assert!(c.expanded([-3.0, -8.0, -5.0], R, Q, RC, F).is_err());
        assert!(c.expanded([-10.0, 2.0, -5.0], R, Q, RC, F).is_err());
        assert!(c.expanded([-10.0, -8.0, -5.0], R, Q, RC, F).is_ok());
    }
    assert!(ProbeCycle::Corner { internal: false, x: f64::NAN, y: 0.0 }.expanded([-10.0, -8.0, -5.0], R, Q, RC, F).is_err());
}

#[test]
fn a_tool_offset_update_is_for_one_measured_size_and_names_a_tool() {
    let tool = |tool: &str, null_band: f64| ProbeUpdate::ToolOffset { tool: tool.into(), null_band, limit: 0.127 };
    assert!(tool("t6", 0.0).check(ProbeKind::Bore).is_ok());
    assert!(tool("t6", 0.0127).check(ProbeKind::Boss).is_ok());
    assert!(tool("t6", 0.0).check(ProbeKind::WebX).is_ok());
    assert!(tool("t6", 0.0).check(ProbeKind::PocketY).is_ok());
    // A rectangle is two cycles: each would add the same tool error.
    let why = tool("t6", 0.0).check(ProbeKind::RectBoss).unwrap_err();
    assert!(why.contains("twice"), "{why}");
    for kind in [ProbeKind::SurfaceZ, ProbeKind::SurfaceX, ProbeKind::RectPocket, ProbeKind::CornerExternal, ProbeKind::AngleX] {
        assert!(tool("t6", 0.0).check(kind).is_err(), "{kind:?}");
        assert!(ProbeUpdate::WorkOffset.check(kind).is_ok());
    }
    assert!(tool(" ", 0.0).check(ProbeKind::Bore).is_err());
    assert!(tool("t6", -0.01).check(ProbeKind::Bore).is_err());
    assert!(tool("t6", f64::NAN).check(ProbeKind::Bore).is_err());
    // The limit is past the null band, or no error is ever corrected, and under the straight that
    // cutter comp comes on over.
    for limit in [0.0, 0.01, -1.0, f64::NAN, f64::INFINITY, 2.54, 25.4] {
        let u = ProbeUpdate::ToolOffset { tool: "t6".into(), null_band: 0.01, limit };
        assert!(u.check(ProbeKind::Bore).is_err(), "{limit}");
    }
}

#[test]
fn a_size_check_is_for_a_size_and_has_a_tolerance() {
    let check = |tolerance: f64| ProbeUpdate::CheckSize { tolerance };
    for kind in [ProbeKind::Bore, ProbeKind::Boss, ProbeKind::WebY, ProbeKind::PocketX, ProbeKind::RectBoss, ProbeKind::RectPocket] {
        assert!(check(0.127).check(kind).is_ok(), "{kind:?}");
    }
    for kind in [ProbeKind::SurfaceZ, ProbeKind::SurfaceY, ProbeKind::CornerInternal, ProbeKind::AngleY] {
        assert!(check(0.127).check(kind).is_err(), "{kind:?}");
    }
    for bad in [0.0, -0.1, f64::NAN, f64::INFINITY] {
        assert!(check(bad).check(ProbeKind::Bore).is_err(), "{bad}");
    }
    let text = r#"{"probe":"bore","target":["part::hole"],"stock_left":0.254,"update":{"set":"check_size","tolerance":0.0254}}"#;
    let p: Probe = serde_json::from_str(text).unwrap();
    assert_eq!((p.stock_left, &p.update), (0.254, &check(0.0254)));
    assert_eq!(serde_json::from_str::<Probe>(&serde_json::to_string(&p).unwrap()).unwrap(), p);
}

#[test]
fn the_update_is_left_out_of_the_file_when_it_is_the_work_offset() {
    // A file saved before the choice existed reads as the work offset, and writes back the same.
    let old = r#"{"probe":"bore","target":["part::hole"]}"#;
    let p: Probe = serde_json::from_str(old).unwrap();
    assert_eq!(p.update, ProbeUpdate::WorkOffset);
    let text = serde_json::to_string(&p).unwrap();
    assert!(!text.contains("update") && !text.contains("stock_left"), "{text}");
    let new = r#"{"probe":"bore","target":["part::hole"],"update":{"set":"tool_offset","tool":"t6"}}"#;
    let p: Probe = serde_json::from_str(new).unwrap();
    assert_eq!(p.update, ProbeUpdate::ToolOffset { tool: "t6".into(), null_band: 0.0, limit: DEFAULT_CORRECTION_LIMIT });
    let text = serde_json::to_string(&p).unwrap();
    assert!(text.contains(r#""update":{"set":"tool_offset","tool":"t6","null_band":0.0,"limit":0.254}"#), "{text}");
    // A null band saved before the limit existed may reach the built-in limit: the limit is then
    // just past it, so the operation is not refused. A limit in the file is kept as it is.
    for (saved, limit) in
        [(r#""null_band":0.1"#, 0.254), (r#""null_band":0.254"#, 0.2794), (r#""null_band":0.5"#, 0.5254), (r#""null_band":0.1,"limit":0.2"#, 0.2)]
    {
        let p: Probe =
            serde_json::from_str(&format!(r#"{{"probe":"bore","target":["part::hole"],"update":{{"set":"tool_offset","tool":"t6",{saved}}}}}"#))
                .unwrap();
        let ProbeUpdate::ToolOffset { limit: got, .. } = p.update else { panic!("{:?}", p.update) };
        assert!((got - limit).abs() < 1e-9, "{saved}: {got}");
        p.update.check(p.probe).unwrap();
    }
    // The same on a toolpath's probe move.
    let old = r#"{"kind":"probe","cycle":{"cycle":"bore","diameter":20.0},"overtravel":10.16,"clearance":5.08,"stylus_radius":3.0}"#;
    let k: MoveKind = serde_json::from_str(old).unwrap();
    assert!(matches!(&k, MoveKind::Probe { update: ProbeUpdate::WorkOffset, .. }));
    assert!(!serde_json::to_string(&k).unwrap().contains("update"));
    // The corner types and cycle, by their file names.
    assert_eq!(serde_json::to_string(&ProbeKind::CornerExternal).unwrap(), r#""corner_external""#);
    assert_eq!(serde_json::to_string(&ProbeKind::CornerInternal).unwrap(), r#""corner_internal""#);
    let c: ProbeCycle = serde_json::from_str(r#"{"cycle":"corner","internal":false,"x":0.0,"y":0.0}"#).unwrap();
    assert_eq!(c, ProbeCycle::Corner { internal: false, x: 0.0, y: 0.0 });
}

/// Angle plan step 2: the angle cycle's moves, its settings' defaults and what it refuses.
#[test]
fn an_angle_cycle_touches_the_face_twice_and_returns() {
    use solidcraft_cam_model::{AngleSettings, AngleUse, DEFAULT_ANGLE_TOLERANCE};
    let set = AngleSettings::default();
    assert_eq!((set.apply, set.tolerance_deg), (AngleUse::CheckOnly, DEFAULT_ANGLE_TOLERANCE));
    assert_eq!(AngleSettings::for_machine(true).apply, AngleUse::TurnC);
    assert_eq!(AngleSettings::for_machine(false).apply, AngleUse::Rotate);
    let angle = |axis, target, nominal_deg| ProbeCycle::Angle { axis, target, spacing: 40.0, nominal_deg, angle: set };
    // A face along Y (90 degrees from +X) at X 0, start 10 mm off it on -X, touches 40 mm apart.
    let m = angle(ProbeAxis::X, 0.0, 90.0).expanded([-10.0, 5.0, -5.0], R, Q, RC, F).unwrap();
    let to: Vec<[f64; 3]> = m.iter().map(|m| m.to).collect();
    let touch = -R + Q;
    assert_eq!(
        to,
        vec![
            [-10.0, -15.0, -5.0],
            [touch, -15.0, -5.0],
            [-10.0, -15.0, -5.0],
            [-10.0, 25.0, -5.0],
            [touch, 25.0, -5.0],
            [-10.0, 25.0, -5.0],
            [-10.0, 5.0, -5.0],
        ]
    );
    // A face along X turned 30 degrees counterclockwise, probed in Y from above: its place moves
    // tan 30 per mm in X, and the ball's centre touches r / cos 30 above the face line.
    let m = angle(ProbeAxis::Y, 0.0, 30.0).expanded([0.0, 30.0, -5.0], R, Q, RC, F).unwrap();
    let (t, reach) = (20.0 * 30.0_f64.to_radians().det_tan(), R / 30.0_f64.to_radians().det_cos());
    assert!((m[1].to[1] - (-t + reach - Q)).abs() < 1e-9 && (m[4].to[1] - (t + reach - Q)).abs() < 1e-9, "{m:?}");
    // Refused: on Z, too close together, a face 45 degrees off square, a bad tolerance, and a
    // start that straddles a turned face.
    let bad = [
        (angle(ProbeAxis::Z, 0.0, 90.0), [-10.0, 5.0, -5.0]),
        (ProbeCycle::Angle { axis: ProbeAxis::X, target: 0.0, spacing: 2.0 * R, nominal_deg: 90.0, angle: set }, [-10.0, 5.0, -5.0]),
        (angle(ProbeAxis::X, 0.0, 135.0), [-10.0, 5.0, -5.0]),
        (angle(ProbeAxis::Y, 0.0, 45.0), [0.0, 30.0, -5.0]),
        (
            ProbeCycle::Angle {
                axis: ProbeAxis::X,
                target: 0.0,
                spacing: 40.0,
                nominal_deg: 90.0,
                angle: AngleSettings { tolerance_deg: 0.0, ..set },
            },
            [-10.0, 5.0, -5.0],
        ),
        (angle(ProbeAxis::Y, 0.0, 30.0), [0.0, 0.0, -5.0]),
    ];
    for (c, start) in bad {
        assert!(c.expanded(start, R, Q, RC, F).is_err(), "{c:?}");
    }
    // At 30 degrees a start 3.2 mm off the face line (more than r, less than r / cos 30 = 3.46)
    // is refused; square to the axis, the same 3.2 mm is clear.
    let near = ProbeCycle::Angle { axis: ProbeAxis::Y, target: 0.0, spacing: 7.0, nominal_deg: 30.0, angle: set };
    assert!(near.expanded([0.0, 3.2 + 3.5 * 30.0_f64.to_radians().det_tan(), -5.0], R, Q, RC, F).is_err());
    let square = ProbeCycle::Angle { axis: ProbeAxis::Y, target: 0.0, spacing: 7.0, nominal_deg: 0.0, angle: set };
    assert!(square.expanded([0.0, 3.2, -5.0], R, Q, RC, F).is_ok());
    // Round trip with the units in the names, and a probe saved before the angle settings existed
    // reads as check only.
    let json = serde_json::to_string(&ProbeCycle::Angle {
        axis: ProbeAxis::X,
        target: 1.0,
        spacing: 30.0,
        nominal_deg: 90.0,
        angle: AngleSettings::for_machine(true),
    })
    .unwrap();
    assert!(
        json.contains("\"cycle\":\"angle\"")
            && json.contains("\"use\":\"turn_c\"")
            && json.contains("\"nominal_deg\":90.0")
            && json.contains("\"tolerance_deg\":0.5"),
        "{json}"
    );
    let back: ProbeCycle = serde_json::from_str(&json).unwrap();
    assert!(matches!(back, ProbeCycle::Angle { angle: AngleSettings { apply: AngleUse::TurnC, .. }, .. }));
    let old: Probe = serde_json::from_str(r#"{"probe":"angle_x","target":["part::east"]}"#).unwrap();
    assert_eq!(old.angle, AngleSettings::default());
    assert!(!serde_json::to_string(&old).unwrap().contains("angle\":{"));
}

#[test]
fn an_angle_probe_must_be_the_first_operation_its_setup_runs() {
    use solidcraft_cam_model::{Operation, Setup, Stock, Wcs, WorkOffset, angle_probe_not_first};
    let op = |id: &str, probe: &str| -> Operation {
        serde_json::from_value(serde_json::json!({
            "id": id, "name": format!("Probe {id}"), "tool": "probe", "spindle_rpm": 0.0, "cutting_feed": 1016.0,
            "plunge_feed": 1016.0, "coolant": "off", "suppressed": false,
            "kind": {"kind": "three_axis", "strategy": "probe", "probe": probe, "target": ["Part::F1"]}
        }))
        .unwrap()
    };
    let mut s = Setup {
        id: "s1".into(),
        name: "OP10".into(),
        op_number: Some(10),
        machine: None,
        wcs: Wcs { origin: [0.0; 3], x_axis: [1.0, 0.0, 0.0], z_axis: [0.0, 0.0, 1.0], offset: WorkOffset::G54 },
        stock: Stock::Box { min: [-50.0, -25.0, -20.0], max: [50.0, 25.0, 0.0], tenon: None },
        fixture_avoid: None,
        fixture_bodies: vec![],
        zero_from: None,
        made_by: None,
        offset_place: None,
        run_on: Vec::new(),
        run_order: Default::default(),
        workholding: vec![],
        fixture_links: vec![],
        findings: vec![],
        stock_rule: None,
        stock_piece: None,
        stock_typed: None,
        copy_of: None,
        part_bodies: vec!["Part".into()],
        operations: vec![op("z", "surface_z"), op("a", "angle_x"), op("w", "web_x")],
        material: None,
        material_text: None,
    };
    // Second: the Z probe ran on the part unturned before it.
    assert_eq!(angle_probe_not_first(&s, "a").as_deref(), Some("Probe z"));
    // Other kinds of probe, and an operation not in the setup, are never named.
    assert_eq!(angle_probe_not_first(&s, "w"), None);
    assert_eq!(angle_probe_not_first(&s, "z"), None);
    assert_eq!(angle_probe_not_first(&s, "gone"), None);
    // A suppressed operation doesn't run: with the Z probe suppressed the angle probe is first.
    s.operations[0].suppressed = true;
    assert_eq!(angle_probe_not_first(&s, "a"), None);
    // First of the setup: nothing to say. Angle Y counts the same.
    s.operations = vec![op("b", "angle_y"), op("z", "surface_z")];
    assert_eq!(angle_probe_not_first(&s, "b"), None);
    s.operations.swap(0, 1);
    assert_eq!(angle_probe_not_first(&s, "b").as_deref(), Some("Probe z"));
    // A suppressed angle probe runs nothing, so nothing is said about it.
    s.operations[1].suppressed = true;
    assert_eq!(angle_probe_not_first(&s, "b"), None);
    // A Manual NC note, stop, optional stop or dwell before it measures and cuts nothing: the
    // angle probe still runs first (Verify Vera on #494). Typed lines can move the machine: they count.
    let manual = |id: &str, action: serde_json::Value| -> Operation {
        let mut kind = serde_json::json!({"kind": "three_axis", "strategy": "manual_nc"});
        for (k, v) in action.as_object().unwrap() {
            kind[k] = v.clone();
        }
        serde_json::from_value(serde_json::json!({
            "id": id, "name": format!("Manual {id}"), "tool": "", "spindle_rpm": 0.0, "cutting_feed": 0.0,
            "plunge_feed": 0.0, "coolant": "off", "suppressed": false, "kind": kind
        }))
        .unwrap()
    };
    let quiet = [
        serde_json::json!({"action": "comment", "text": "LOAD PART"}),
        serde_json::json!({"action": "stop", "text": "LOAD PART"}),
        serde_json::json!({"action": "optional_stop"}),
        serde_json::json!({"action": "dwell", "seconds": 2.0}),
    ];
    for (i, a) in quiet.into_iter().enumerate() {
        s.operations = vec![manual(&format!("m{i}"), a), op("b", "angle_y"), op("z", "surface_z")];
        assert_eq!(angle_probe_not_first(&s, "b"), None, "{:?}", s.operations[0].kind);
    }
    s.operations = vec![manual("t", serde_json::json!({"action": "pass_through", "lines": ["G00 G91 G28 Z0."]})), op("b", "angle_y")];
    assert_eq!(angle_probe_not_first(&s, "b").as_deref(), Some("Manual t"));
}
