//! The wrap onto a cylinder, checked by hand on r = 25 mm about the UMC's C axis with B at 90°:
//! every tip and every chord against the radius asked for, a helix's lead, the side offset at
//! every radius, and the machine round trip.

use std::f64::consts::{FRAC_PI_2, PI, TAU};

use solidcraft_cam_kinematics::frame::{add, cross, dot, norm, scale, sub};
use solidcraft_cam_kinematics::{TableTable, WorkOffset, umc_750};
use solidcraft_cam_model::{Coolant, FindingKind, Move, MoveKind, Toolpath, Vec3};
use solidcraft_cam_multiaxis::{Cylinder, Unready, WrapError, flat_tool_radius, wall_stock, wrap};

const R: f64 = 25.0;
const TOL: f64 = 0.01;

fn kin() -> TableTable {
    let m = umc_750();
    let pivot = m.table_axes[0].pivot;
    TableTable::new(&m, WorkOffset::at(pivot)).unwrap().with_tool_length(100.0).unwrap()
}

/// The cylinder on the C axis (WCS Z at B0), s = 0 along +X, 50 mm up from the platter.
fn cylinder() -> Cylinder {
    Cylinder { axis_point: [0.0, 0.0, 50.0], axis: [0.0, 0.0, 1.0], zero: [1.0, 0.0, 0.0], radius: R }
}

fn mv(kind: MoveKind, to: Vec3, feed: f64) -> Move {
    Move { kind, to, axis: [0.0, 0.0, 1.0], feed }
}

fn flat(moves: Vec<Move>) -> Toolpath {
    Toolpath {
        operation: "wrap".into(),
        tool: "em".into(),
        spindle_rpm: 6000.0,
        coolant: Coolant::Flood,
        work_plane: None,
        moves,
        findings: vec![],
        rotary_lock: None,
    }
}

/// Distance of `p` from the cylinder's axis, and its height along it.
fn radial(c: &Cylinder, p: Vec3) -> (f64, f64) {
    let d = sub(p, c.axis_point);
    let h = dot(d, c.axis);
    (norm(sub(d, scale(c.axis, h))), h)
}

/// Every chord of `tp` (consecutive cutting tips) sampled: never inside `floor`, never more than
/// `TOL` outside it at a vertex.
fn chords_one_sided(c: &Cylinder, tp: &Toolpath, floor: f64) {
    let tips: Vec<Vec3> = tp.moves.iter().filter(|m| m.kind == MoveKind::Linear).map(|m| m.to).collect();
    for p in &tips {
        let (rho, _) = radial(c, *p);
        assert!(rho >= floor - 1e-9 && rho <= floor + TOL + 1e-9, "vertex at {rho}, floor {floor}");
    }
    for w in tips.windows(2) {
        for k in 0..=20 {
            let p = add(w[0], scale(sub(w[1], w[0]), k as f64 / 20.0));
            assert!(radial(c, p).0 >= floor - 1e-9, "a chord dips to {} under the floor {floor}", radial(c, p).0);
        }
    }
}

#[test]
fn a_straight_slot_once_round_is_a_circle_at_the_floor_and_never_under_it() {
    let c = cylinder();
    let d = 1.0;
    let tp = wrap(
        &kin(),
        &c,
        FRAC_PI_2,
        &flat(vec![
            mv(MoveKind::Rapid, [0.0, 10.0, 5.0], 0.0),
            mv(MoveKind::Linear, [0.0, 10.0, -d], 100.0),
            mv(MoveKind::Linear, [TAU * R, 10.0, -d], 400.0),
        ]),
        TOL,
    )
    .unwrap();
    assert_eq!(tp.work_plane, None);
    assert!(tp.rotary_lock.is_some_and(|l| l.address == 'B' && l.angle == FRAC_PI_2));
    for m in &tp.moves {
        // The tool is radial: its axis is the unit radial direction at its tip.
        let (rho, h) = radial(&c, m.to);
        let out = scale(sub(sub(m.to, c.axis_point), scale(c.axis, h)), 1.0 / rho);
        assert!(norm(sub(m.axis, out)) < 1e-9, "{m:?}");
        assert!((h - 10.0).abs() < 1e-9);
    }
    chords_one_sided(&c, &tp, R - d);
    // Back where it started, a whole turn round.
    let last = tp.moves.last().unwrap().to;
    let first_cut = tp.moves[1].to;
    assert!(norm(sub(last, first_cut)) < 1e-9);
    // Enough chords for the tolerance, and not many more.
    let step = 2.0 * ((R - d) / (R - d + TOL)).acos();
    let cuts = tp.moves.iter().filter(|m| m.kind == MoveKind::Linear).count() - 1;
    assert_eq!(cuts, (TAU / step).ceil() as usize);
}

#[test]
fn a_diagonal_line_wraps_into_a_helix_of_its_lead() {
    let c = cylinder();
    let lead = 5.0;
    let tp = wrap(
        &kin(),
        &c,
        FRAC_PI_2,
        &flat(vec![mv(MoveKind::Rapid, [0.0, 0.0, -0.5], 0.0), mv(MoveKind::Linear, [2.0 * TAU * R, 2.0 * lead, -0.5], 300.0)]),
        TOL,
    )
    .unwrap();
    // Each tip's height is the lead times the turns its angle has made.
    let mut turned = 0.0;
    let mut last = None;
    for m in tp.moves.iter().filter(|m| matches!(m.kind, MoveKind::Linear | MoveKind::Rapid)) {
        let (_, h) = radial(&c, m.to);
        let d = sub(m.to, c.axis_point);
        let angle = d[1].atan2(d[0]);
        if let Some(prev) = last {
            let mut delta: f64 = angle - prev;
            if delta < -PI {
                delta += TAU;
            }
            turned += delta;
        }
        last = Some(angle);
        assert!((h - lead * turned / TAU).abs() < 1e-6, "h {h} after {turned} rad");
    }
    assert!((turned - 2.0 * TAU).abs() < 1e-9);
    chords_one_sided(&c, &tp, R - 0.5);
}

#[test]
fn the_side_offset_clears_a_radial_wall_at_every_radius() {
    let (rt, d) = (3.0, 2.0);
    let floor = R - d;
    let flat_r = flat_tool_radius(R, rt, d).unwrap();
    assert!((flat_r - R * (rt / floor).asin()).abs() < 1e-12);
    // The tool's axis is turned flat_r / R from the wall's radial plane. A point of it at radius
    // rho is rho sin(that) from the plane: at least R_t from the floor to the face, R_t at the floor.
    let turn = flat_r / R;
    for k in 0..=50 {
        let rho = floor + (R - floor) * k as f64 / 50.0;
        let gap = rho * turn.sin();
        assert!(gap >= rt - 1e-12, "{gap} at radius {rho}");
        if k == 0 {
            assert!((gap - rt).abs() < 1e-12);
        }
    }
    // The stock that leaves on the wall at the face.
    assert!((wall_stock(R, rt, d).unwrap() - (R * turn.sin() - rt)).abs() < 1e-12);
    // A tool as wide as the floor is round cannot keep off a radial wall.
    assert!(matches!(flat_tool_radius(R, 23.0, 2.0), Err(WrapError::ToolTooWide { .. })));
    assert!(flat_tool_radius(R, 1.0, 25.0).is_err());
}

#[test]
fn every_wrapped_move_round_trips_through_the_machine_with_b_held() {
    let c = cylinder();
    let k = kin();
    let tp = wrap(
        &k,
        &c,
        FRAC_PI_2,
        &flat(vec![
            mv(MoveKind::Rapid, [0.0, 5.0, 3.0], 0.0),
            mv(MoveKind::Linear, [0.0, 5.0, -1.0], 100.0),
            mv(MoveKind::Linear, [40.0, 5.0, -1.0], 400.0),
            mv(MoveKind::Arc { center: [40.0, 10.0, -1.0], normal: [0.0, 0.0, 1.0], ccw: true }, [40.0, 15.0, -1.0], 400.0),
            mv(MoveKind::Linear, [-30.0, 15.0, -1.0], 400.0),
        ]),
        TOL,
    )
    .unwrap();
    let mut previous: Option<Vec<f64>> = None;
    for m in tp.moves.iter() {
        let angles = k.solve_locked(m.axis, (0, FRAC_PI_2), previous.as_deref()).unwrap();
        assert_eq!(angles[0], FRAC_PI_2);
        if let Some(p) = &previous {
            // C never jumps a turn between neighbouring moves.
            assert!((angles[1] - p[1]).abs() < 0.5, "{p:?} -> {angles:?}");
        }
        let (tip, axis) = k.forward(&k.joints_at(m.to, &angles).unwrap()).unwrap();
        assert!(norm(sub(tip, m.to)) < 1e-7 && norm(sub(axis, m.axis)) < 1e-9);
        previous = Some(angles);
    }
    // Inside the UMC-750 near the platter: no travel finding.
    assert!(tp.findings.iter().all(|f| !matches!(f.kind, FindingKind::OutOfTravel { .. })), "{:?}", tp.findings);
}

#[test]
fn what_cannot_be_wrapped_is_refused_with_its_reason() {
    let k = kin();
    let c = cylinder();
    let ok = flat(vec![mv(MoveKind::Linear, [0.0, 0.0, -1.0], 100.0)]);
    // A leaning tool, a cylinder off the C axis, a flat path with a plane, a cycle.
    assert!(matches!(wrap(&k, &c, 1.0, &ok, TOL), Err(WrapError::Unsupported(_))));
    let tilted = Cylinder { axis: [0.0, 1.0, 0.0], zero: [1.0, 0.0, 0.0], ..c };
    assert!(matches!(wrap(&k, &tilted, FRAC_PI_2, &ok, TOL), Err(WrapError::Machine(_))));
    let mut planed = ok.clone();
    planed.work_plane = Some(([0.0; 3], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]));
    assert!(matches!(wrap(&k, &c, FRAC_PI_2, &planed, TOL), Err(WrapError::Unsupported(_))));
    let cycle = flat(vec![mv(
        MoveKind::Cycle { cycle: solidcraft_cam_model::DrillCycle::Drill { dwell_s: 0.0 }, depth: 2.0, retract: 2.0 },
        [0.0, 0.0, 0.0],
        100.0,
    )]);
    assert!(matches!(wrap(&k, &c, FRAC_PI_2, &cycle, TOL), Err(WrapError::Unsupported(_))));
    // Through the axis, a zero tolerance, a zero radius.
    assert!(matches!(wrap(&k, &c, FRAC_PI_2, &flat(vec![mv(MoveKind::Linear, [0.0, 0.0, -R], 100.0)]), TOL), Err(WrapError::Invalid(_))));
    assert!(matches!(wrap(&k, &c, FRAC_PI_2, &ok, 0.0), Err(WrapError::Invalid(_))));
    assert!(matches!(wrap(&k, &Cylinder { radius: 0.0, ..c }, FRAC_PI_2, &ok, TOL), Err(WrapError::Invalid(_))));
    // A long way round at a fine tolerance is capped, not ground through.
    let long = flat(vec![mv(MoveKind::Rapid, [0.0, 0.0, -1.0], 0.0), mv(MoveKind::Linear, [1e9, 0.0, -1.0], 100.0)]);
    assert!(matches!(wrap(&k, &c, FRAC_PI_2, &long, 1e-6), Err(WrapError::TooMuchWork(_))));
}

#[test]
fn hostile_params_never_panic() {
    let k = kin();
    let c = cylinder();
    for v in [f64::NAN, f64::INFINITY, -f64::INFINITY, 1e308, -1e308, 0.0] {
        let _ = wrap(&k, &Cylinder { radius: v, ..c }, FRAC_PI_2, &flat(vec![mv(MoveKind::Linear, [v, v, v], v)]), TOL);
        let _ = wrap(&k, &Cylinder { axis_point: [v; 3], ..c }, v, &flat(vec![]), v);
        let arc = mv(MoveKind::Arc { center: [v, 0.0, 0.0], normal: [0.0, 0.0, v], ccw: true }, [1.0, v, -1.0], 100.0);
        let _ = wrap(&k, &c, FRAC_PI_2, &flat(vec![mv(MoveKind::Linear, [0.0, 0.0, -1.0], 1.0), arc]), TOL);
        let _ = flat_tool_radius(v, v, v);
        let _ = wall_stock(R, v, 1.0);
    }
    let _ = cross([0.0; 3], [0.0; 3]);
}

#[test]
fn a_wrapped_arc_stays_within_the_tolerance_of_the_flat_arc_across_the_face() {
    let c = cylinder();
    // A half circle of radius 10 in (s, v), from s 30 to s 50 round v 10.
    let (centre, rad) = ([40.0, 10.0], 10.0);
    let tp = wrap(
        &kin(),
        &c,
        FRAC_PI_2,
        &flat(vec![
            mv(MoveKind::Rapid, [30.0, 10.0, -1.0], 0.0),
            mv(MoveKind::Arc { center: [40.0, 10.0, -1.0], normal: [0.0, 0.0, 1.0], ccw: false }, [50.0, 10.0, -1.0], 400.0),
        ]),
        TOL,
    )
    .unwrap();
    // Each tip back in (s, v): s from its angle round the axis (all inside one turn here).
    let flat_of = |p: Vec3| {
        let (_, h) = radial(&c, p);
        let d = sub(p, c.axis_point);
        [R * d[1].atan2(d[0]), h]
    };
    let pts: Vec<[f64; 2]> = tp.moves.iter().filter(|m| m.kind != MoveKind::Rapid).map(|m| flat_of(m.to)).collect();
    assert!(pts.len() > 10);
    let off = |q: [f64; 2]| (q[0] - centre[0]).hypot(q[1] - centre[1]);
    for q in &pts {
        assert!((off(*q) - rad).abs() < 1e-9, "a vertex off the arc: {}", off(*q));
    }
    // Between vertices the path is a chord: inside the arc by no more than the tolerance.
    for w in pts.windows(2) {
        let mid = [(w[0][0] + w[1][0]) / 2.0, (w[0][1] + w[1][1]) / 2.0];
        assert!(off(mid) >= rad - TOL - 1e-9 && off(mid) <= rad + 1e-9, "a chord {} inside", rad - off(mid));
    }
}

#[test]
fn a_section_before_the_first_move_takes_that_moves_tip() {
    let c = cylinder();
    let tp = wrap(
        &kin(),
        &c,
        FRAC_PI_2,
        &flat(vec![
            mv(MoveKind::Section { name: "Slot".into(), finishing: false }, [7.0, 7.0, 7.0], 0.0),
            mv(MoveKind::Rapid, [10.0, 5.0, 3.0], 0.0),
            mv(MoveKind::Linear, [10.0, 5.0, -1.0], 100.0),
        ]),
        TOL,
    )
    .unwrap();
    assert!(matches!(tp.moves[0].kind, MoveKind::Section { .. }));
    assert_eq!(tp.moves[0].to, tp.moves[1].to, "the section sits where the first move goes, not at its flat point");
    assert_eq!(tp.moves[0].axis, tp.moves[1].axis);
}

#[test]
fn the_wrap_needs_the_tool_gauge_length_to_check_travel() {
    let m = umc_750();
    let k0 = TableTable::new(&m, WorkOffset::at(m.table_axes[0].pivot)).unwrap();
    let ok = flat(vec![mv(MoveKind::Linear, [0.0, 0.0, -1.0], 100.0)]);
    let refused = wrap(&k0, &cylinder(), FRAC_PI_2, &ok, TOL);
    assert_eq!(refused, Err(WrapError::Unready(Unready::NoToolLength)));
    assert!(refused.unwrap_err().to_string().contains("gauge length"));
    assert!(wrap(&kin(), &cylinder(), FRAC_PI_2, &ok, TOL).is_ok());
}
