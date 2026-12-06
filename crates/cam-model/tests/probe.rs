//! Probing: the expanded cycle every checker walks, and how probe operations and moves are
//! written. Expected points are worked by hand below each test from the cycle's definition in
//! `cam_model::probe` (manual: Renishaw H-2000-6222; Q p. 3-2, R p. 3-3, cycles pp. 7-2 to 7-10).
//! Every test uses a 6 mm stylus (r = 3), the shop's Q = 10.16 (0.4 in) and R = 5.08 (0.2 in).

use solidcraft_cam_model::probe::{DEFAULT_OVERTRAVEL, DEFAULT_PROBE_CLEARANCE, DEFAULT_PROBE_FEED};
use solidcraft_cam_model::{Finding, FindingKind, Move, MoveKind, Probe, ProbeAxis, ProbeCycle, ProbeKind, ProbeLeftOut, Strategy};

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
        kind: MoveKind::Probe { cycle: ProbeCycle::Surface { axis: ProbeAxis::X, target: 0.0 }, overtravel: Q, clearance: RC, stylus_radius: R },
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
            from_stock: false
        }
    );
    assert_eq!((DEFAULT_OVERTRAVEL, DEFAULT_PROBE_FEED, DEFAULT_PROBE_CLEARANCE), (0.4 * 25.4, 40.0 * 25.4, 0.2 * 25.4));
    let back: Strategy = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
    assert_eq!(back, s);
}

#[test]
fn probe_moves_and_the_left_out_finding_round_trip() {
    let m = Move {
        kind: MoveKind::Probe { cycle: ProbeCycle::Web { axis: ProbeAxis::Y, width: 20.0, z: -4.0 }, overtravel: Q, clearance: RC, stylus_radius: R },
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
fn the_touch_moves_are_marked_and_split_at_the_expected_contact() {
    use solidcraft_cam_model::probe::TOUCH_TOL;
    let marked = |c: &ProbeCycle, start: [f64; 3]| c.expanded_touches(start, R, Q, RC, F).unwrap();
    let flags = |c: ProbeCycle, start: [f64; 3]| -> Vec<bool> {
        let m = marked(&c, start);
        // `expanded`'s moves, in order, with only the split points added: dropping each `false`
        // move that a touch in and its way back follow gives `expanded` back.
        let plain = c.expanded(start, R, Q, RC, F).unwrap();
        let kept: Vec<Move> = m
            .iter()
            .enumerate()
            .filter(|(i, (_, t))| *t || !(m.get(i + 1).is_some_and(|(_, n)| *n) && m.get(i + 2).is_some_and(|(_, n)| *n)))
            .map(|(_, (mv, _))| mv.clone())
            .collect();
        assert_eq!(kept, plain);
        m.into_iter().map(|(_, t)| t).collect()
    };
    // A surface in X from X−8.08 toward a face at X0: the ball meets it with the tip at X−3, so
    // the stretch to X−3 − 0.1 is checked like any protected move, then in to X7.16 and back.
    let surface = ProbeCycle::Surface { axis: ProbeAxis::X, target: 0.0 };
    let m = marked(&surface, [-8.08, 0.0, -4.0]);
    close(&m.iter().map(|(mv, _)| mv.to).collect::<Vec<_>>(), &[[-3.0 - TOUCH_TOL, 0.0, -4.0], [7.16, 0.0, -4.0], [-8.08, 0.0, -4.0]]);
    assert_eq!(flags(surface, [-8.08, 0.0, -4.0]), vec![false, true, true]);
    // A web: per side out, down, the stretch before contact, in (touch), back (touch), up; home.
    let side = [false, false, false, true, true, false];
    let mut web = side.repeat(2);
    web.push(false);
    assert_eq!(flags(ProbeCycle::Web { axis: ProbeAxis::Y, width: 20.0, z: -5.0 }, [0.0, 0.0, 10.0]), web);
    // The web's split points: a wall at Y±10 is met with the tip at ±13.
    let m = marked(&ProbeCycle::Web { axis: ProbeAxis::Y, width: 20.0, z: -5.0 }, [0.0, 0.0, 10.0]);
    close(&[m[2].0.to, m[8].0.to], &[[0.0, -13.0 - TOUCH_TOL, -5.0], [0.0, 13.0 + TOUCH_TOL, -5.0]]);
    // A boss: the same on four sides.
    let mut boss = side.repeat(4);
    boss.push(false);
    assert_eq!(flags(ProbeCycle::Boss { diameter: 20.0, z: -5.0 }, [0.0, 0.0, 10.0]), boss);
    // A bore 30 across: from the centre the ball meets the wall with the tip at 12, so each
    // direction is the stretch to 11.9, the touch to 22.16, and back.
    assert_eq!(flags(ProbeCycle::Bore { diameter: 30.0 }, [0.0, 0.0, -5.0]), [false, true, true].repeat(4));
    let m = marked(&ProbeCycle::Bore { diameter: 30.0 }, [0.0, 0.0, -5.0]);
    close(&[m[0].0.to, m[1].0.to], &[[-12.0 + TOUCH_TOL, 0.0, -5.0], [-22.16, 0.0, -5.0]]);
}
