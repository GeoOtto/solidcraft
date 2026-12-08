//! The 4th-axis indexed operation, checked by hand: a 40 mm square bar lying along the C axis on
//! a UMC, B at 90°, one face cut at each of four C positions.

use std::f64::consts::{FRAC_PI_2, PI};

use solidcraft_cam_kinematics::{TableTable, WorkOffset, frame, umc_750};
use solidcraft_cam_model::{
    Compensation, Coolant, DrillCycle, FindingKind, Move, MoveKind, Operation, OperationKind, Passes, RotaryLock, Strategy, Toolpath,
};
use solidcraft_cam_multiaxis::{IndexedError, Position, Unready, join_indexed, position_operation, positions};

const HALF: f64 = 20.0;

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-9
}

fn close3(a: [f64; 3], b: [f64; 3]) -> bool {
    (0..3).all(|i| (a[i] - b[i]).abs() < 1e-9)
}

/// The UMC-750 with the WCS on the C axis where it meets B (the platter's centre at the pivot),
/// as a bar on the C axis is set up.
fn kin() -> TableTable {
    let m = umc_750();
    let pivot = m.table_axes[0].pivot;
    // A 100 mm tool: with none the gauge line sits at the tip, below the lowest spindle position.
    TableTable::new(&m, WorkOffset::at(pivot)).unwrap().with_tool_length(100.0).unwrap()
}

fn face() -> Strategy {
    Strategy::Face {
        passes: Passes {
            top: HALF,
            bottom: HALF,
            stepdown: 1.0,
            stepover: 5.0,
            radial_stock_to_leave: 0.0,
            axial_stock_to_leave: 0.0,
            clearance_height: HALF + 10.0,
            retract_height: HALF + 5.0,
            ramp_angle: None,
            lead_radius: 0.0,
            helix_diameter: None,
            feed_height: None,
            height_refs: None,
            leads: None,
        },
    }
}

/// Four sides of the bar: B 90°, C 0/90/180/270, plane X along the bar (WCS Z).
fn op(b: f64, c: Vec<f64>, plane_x: [f64; 3]) -> Operation {
    Operation {
        id: "sides".into(),
        name: "Four sides".into(),
        tool: "em".into(),
        preset: None,
        spindle_rpm: 6000.0,
        cutting_feed: 800.0,
        plunge_feed: 200.0,
        coolant: Coolant::Flood,
        compensation: Compensation::default(),
        kind: OperationKind::RotaryIndexed { b, c_positions: c, plane_x, strategy: face() },
        suppressed: false,
        edits: vec![],
        feeds_source: Default::default(),
    }
}

fn four_sides() -> Operation {
    op(FRAC_PI_2, vec![0.0, FRAC_PI_2, PI, 3.0 * FRAC_PI_2], [0.0, 0.0, 1.0])
}

fn mv(kind: MoveKind, to: [f64; 3], feed: f64) -> Move {
    Move { kind, to, axis: [0.0, 0.0, 1.0], feed }
}

/// What a face strategy gives on one position's plane: down from clearance, one pass across the
/// face at the bar's half-width, an arc, and back up. Plane coordinates.
fn flat(op: &Operation, p: &Position) -> Toolpath {
    Toolpath {
        operation: op.id.clone(),
        tool: op.tool.clone(),
        spindle_rpm: op.spindle_rpm,
        coolant: op.coolant,
        work_plane: Some((p.origin, p.x_axis, p.z_axis)),
        moves: vec![
            mv(MoveKind::Section { name: "Face".into(), finishing: true }, [-30.0, 0.0, 30.0], 0.0),
            mv(MoveKind::Rapid, [-30.0, 0.0, 30.0], 0.0),
            mv(MoveKind::Linear, [-30.0, 0.0, HALF], 200.0),
            mv(MoveKind::Linear, [30.0, 0.0, HALF], 800.0),
            mv(MoveKind::Arc { center: [30.0, 5.0, HALF], normal: [0.0, 0.0, 1.0], ccw: true }, [30.0, 10.0, HALF], 800.0),
            mv(MoveKind::Rapid, [30.0, 10.0, 30.0], 0.0),
        ],
        findings: vec![],
        rotary_lock: None,
    }
}

fn joined(op: &Operation) -> Toolpath {
    let k = kin();
    let ps = positions(op, &k).unwrap();
    let parts: Vec<_> = ps.iter().map(|p| (p.clone(), flat(op, p))).collect();
    join_indexed(op, &k, &parts).unwrap()
}

#[test]
fn each_side_is_cut_on_its_own_plane_at_the_bar_half_width() {
    let o = four_sides();
    let ps = positions(&o, &kin()).unwrap();
    // B+90 brings WCS +X up at C0, then C+ turns it to +Y, -X, -Y (the shop's directions).
    let zs = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [-1.0, 0.0, 0.0], [0.0, -1.0, 0.0]];
    for (p, z) in ps.iter().zip(zs) {
        assert!(close3(p.z_axis, z), "{:?}", p.z_axis);
        assert!(close3(p.x_axis, [0.0, 0.0, 1.0]));
        assert_eq!(p.plane.angles, vec![FRAC_PI_2, p.c]);
        // Each position is an ordinary 3+2 operation on that plane.
        let pos = position_operation(&o, p);
        assert!(matches!(&pos.kind, OperationKind::Positional { z_axis, strategy, .. } if close3(*z_axis, z) && *strategy == face()));
    }
    let tp = joined(&o);
    assert_eq!(tp.work_plane, None);
    assert_eq!(tp.rotary_lock, Some(RotaryLock { address: 'B', angle: FRAC_PI_2 }));
    let names: Vec<String> = tp
        .moves
        .iter()
        .filter_map(|m| match &m.kind {
            MoveKind::Section { name, .. } if name.starts_with("C=") => Some(name.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(names, ["C=0", "C=90", "C=180", "C=270"]);
    // Split back by the C sections: every move's axis is its side's normal, and every cutting
    // move sits at the half-width along it.
    let mut side = None;
    for m in &tp.moves {
        if let MoveKind::Section { name, .. } = &m.kind
            && name.starts_with("C=")
        {
            side = names.iter().position(|n| n == name);
            continue;
        }
        let z = zs[side.unwrap()];
        assert!(close3(m.axis, z), "{m:?}");
        if !matches!(m.kind, MoveKind::Rapid | MoveKind::Section { .. }) {
            assert!(close(frame::dot(m.to, z), HALF), "{m:?}");
        }
        if let MoveKind::Arc { center, normal, .. } = m.kind {
            assert!(close3(normal, z));
            // A rigid motion keeps the arc's radius.
            assert!(close(frame::norm(frame::sub(m.to, center)), 5.0));
        }
    }
}

#[test]
fn every_move_round_trips_through_the_machine_with_b_held_exactly() {
    let o = four_sides();
    let k = kin();
    let tp = joined(&o);
    let mut c = None;
    for m in &tp.moves {
        if let MoveKind::Section { name, .. } = &m.kind
            && let Some(deg) = name.strip_prefix("C=")
        {
            c = Some(deg.parse::<f64>().unwrap().to_radians());
            continue;
        }
        if matches!(m.kind, MoveKind::Section { .. }) {
            continue;
        }
        let angles = [FRAC_PI_2, c.unwrap()];
        let joints = k.joints_at(m.to, &angles).unwrap();
        assert_eq!(joints[3], FRAC_PI_2, "B is exactly the held angle");
        let (tip, axis) = k.forward(&joints).unwrap();
        assert!(close3(tip, m.to) && close3(axis, m.axis), "{m:?}");
        // And the held-B solve gives the same C back.
        let solved = k.solve_locked(m.axis, (0, FRAC_PI_2), Some(&angles)).unwrap();
        assert!(close(solved[1], angles[1]));
    }
}

#[test]
fn travel_is_checked_per_move_and_marked_nominal_while_the_pivot_is() {
    let o = op(FRAC_PI_2, vec![0.0], [0.0, 0.0, 1.0]);
    let k = kin();
    let ps = positions(&o, &k).unwrap();
    let mut far = flat(&o, &ps[0]);
    // 2 m along the bar: past any UMC travel, twice; the worse one is reported.
    far.moves.push(mv(MoveKind::Linear, [2000.0, 0.0, HALF], 800.0));
    far.moves.push(mv(MoveKind::Linear, [3000.0, 0.0, HALF], 800.0));
    let tp = join_indexed(&o, &k, &[(ps[0].clone(), far)]).unwrap();
    let travel: Vec<_> = tp.findings.iter().filter(|f| matches!(f.kind, FindingKind::OutOfTravel { .. })).collect();
    assert!(!travel.is_empty());
    let mut seen = Vec::new();
    for f in &travel {
        let FindingKind::OutOfTravel { address, nominal, value, min, max } = f.kind else { unreachable!() };
        // Nominal exactly while the machine's pivot is (the UMCs carry their measured MRZP).
        assert_eq!(nominal, k.pivot_is_nominal());
        assert!(min.is_some_and(|lo| value < lo) || max.is_some_and(|hi| value > hi));
        assert!(!seen.contains(&address), "one finding per axis per position");
        seen.push(address);
        // The worst move is the 3 m one, placed in the WCS along +Z (the bar).
        assert!(close(f.at[2], 3000.0), "{:?}", f.at);
    }
    // The face pass itself, near the platter centre, is well inside travel: no finding.
    let near = join_indexed(&o, &k, &[(ps[0].clone(), flat(&o, &ps[0]))]).unwrap();
    assert!(near.findings.iter().all(|f| !matches!(f.kind, FindingKind::OutOfTravel { .. })), "{:?}", near.findings);
}

#[test]
fn a_cycle_keeps_its_r_plane_and_findings_move_with_their_plane() {
    let o = op(FRAC_PI_2, vec![FRAC_PI_2], [0.0, 0.0, 1.0]);
    let k = kin();
    let ps = positions(&o, &k).unwrap();
    let mut tp = flat(&o, &ps[0]);
    tp.moves.push(mv(MoveKind::Cycle { cycle: DrillCycle::Drill { dwell_s: 0.0 }, depth: 5.0, retract: HALF + 2.0 }, [10.0, 0.0, HALF], 100.0));
    tp.findings.push(solidcraft_cam_model::Finding { at: [1.0, 2.0, 3.0], kind: FindingKind::Unreached });
    let out = join_indexed(&o, &k, &[(ps[0].clone(), tp)]).unwrap();
    let Some(cycle) = out.moves.iter().find(|m| matches!(m.kind, MoveKind::Cycle { .. })) else { panic!("no cycle") };
    // C90 side: plane Z is WCS +Y and plane X is WCS +Z, so plane Y is Z × X = (0,1,0) × (0,0,1)
    // = WCS +X. The plane point (10, 0, 20) is WCS (0, 20, 10).
    assert!(close3(cycle.to, [0.0, HALF, 10.0]), "{:?}", cycle.to);
    assert!(matches!(cycle.kind, MoveKind::Cycle { retract, depth, .. } if close(retract, HALF + 2.0) && close(depth, 5.0)));
    let f = out.findings.iter().find(|f| f.kind == FindingKind::Unreached).unwrap();
    assert!(close3(f.at, [2.0, 3.0, 1.0]), "{:?}", f.at);
}

#[test]
fn what_cannot_be_indexed_is_refused_with_its_reason() {
    let k = kin();
    // B outside its -35/+120 travel; a plane X along the plane's Z; no positions; not indexed.
    assert!(matches!(positions(&op(2.5, vec![0.0], [0.0, 0.0, 1.0]), &k), Err(IndexedError::Position { .. })));
    assert!(matches!(positions(&op(FRAC_PI_2, vec![0.0], [1.0, 0.0, 0.0]), &k), Err(IndexedError::Position { .. })));
    assert_eq!(positions(&op(FRAC_PI_2, vec![], [0.0, 0.0, 1.0]), &k), Err(IndexedError::NoPositions));
    let mut three = four_sides();
    three.kind = OperationKind::ThreeAxis(face());
    assert_eq!(positions(&three, &k), Err(IndexedError::NotIndexed));
    // A toolpath that is not this position's.
    let o = four_sides();
    let ps = positions(&o, &k).unwrap();
    let mut other = flat(&o, &ps[0]);
    other.work_plane = Some((ps[1].origin, ps[1].x_axis, ps[1].z_axis));
    assert!(matches!(join_indexed(&o, &k, &[(ps[0].clone(), other)]), Err(IndexedError::Mismatch(_))));
    let mut none = flat(&o, &ps[0]);
    none.work_plane = None;
    assert!(matches!(join_indexed(&o, &k, &[(ps[0].clone(), none)]), Err(IndexedError::Mismatch(_))));
    let mut stranger = flat(&o, &ps[0]);
    stranger.operation = "other".into();
    assert!(matches!(join_indexed(&o, &k, &[(ps[0].clone(), stranger)]), Err(IndexedError::Mismatch(_))));
    assert_eq!(join_indexed(&o, &k, &[]), Err(IndexedError::NoPositions));
}

#[test]
fn hostile_params_never_panic() {
    let k = kin();
    for v in [f64::NAN, f64::INFINITY, -f64::INFINITY, 1e308] {
        let _ = positions(&op(v, vec![v], [v, 0.0, 1.0]), &k);
        let o = four_sides();
        let ps = positions(&o, &k).unwrap();
        let mut bad = flat(&o, &ps[0]);
        bad.moves.push(mv(MoveKind::Linear, [v, 0.0, v], v));
        bad.moves.push(mv(MoveKind::Cycle { cycle: DrillCycle::Drill { dwell_s: v }, depth: v, retract: v }, [0.0, v, 0.0], v));
        let _ = join_indexed(&o, &k, &[(ps[0].clone(), bad)]);
    }
}

#[test]
fn an_arc_is_checked_where_it_bulges_past_travel_not_only_at_its_ends() {
    let o = op(FRAC_PI_2, vec![0.0], [0.0, 0.0, 1.0]);
    let k = kin();
    let ps = positions(&o, &k).unwrap();
    let p = &ps[0];
    let angles = p.plane.angles.clone();
    // The UMC's head chain lists Z, Y, X: find X by its address.
    let xi = k.addresses().iter().position(|a| *a == 'X').unwrap();
    let x_of = |tip: [f64; 3]| k.joints_at(tip, &angles).unwrap()[xi];
    let x_max = umc_750().head_axes.iter().find(|a| a.address == 'X').unwrap().limits.max.unwrap();
    // The plane's own X and Y in the WCS, and the in-plane direction along which machine X grows
    // fastest (X is affine in the tip with B and C held).
    let px = p.x_axis;
    let py = frame::cross(p.z_axis, p.x_axis);
    let on = |a: f64, b: f64| frame::add(frame::add(frame::scale(px, a), frame::scale(py, b)), frame::scale(p.z_axis, HALF));
    let centre = on(0.0, 0.0);
    let gx = x_of(on(1.0, 0.0)) - x_of(centre);
    let gy = x_of(on(0.0, 1.0)) - x_of(centre);
    let g = gx.hypot(gy);
    assert!(g > 0.5, "machine X runs across this plane");
    let (dx, dy) = (gx / g, gy / g);
    // A radius putting the arc's middle 10 mm past X travel; its ends, 60° either side, sit at
    // half that rise from the centre, well inside.
    let radius = (x_max + 10.0 - x_of(centre)) / g;
    let at = |deg: f64| {
        let (s, c) = deg.to_radians().sin_cos();
        // The direction (dx, dy) turned by deg in the plane.
        [radius * (dx * c - dy * s), radius * (dx * s + dy * c), HALF]
    };
    let (start, end, middle) = (at(-60.0), at(60.0), at(0.0));
    let plane = |q: [f64; 3]| on(q[0], q[1]);
    assert!(x_of(plane(start)) < x_max && x_of(plane(end)) < x_max, "the ends are inside X travel");
    let mut tp = flat(&o, p);
    tp.moves = vec![mv(MoveKind::Rapid, start, 0.0), mv(MoveKind::Arc { center: [0.0, 0.0, HALF], normal: [0.0, 0.0, 1.0], ccw: true }, end, 800.0)];
    let out = join_indexed(&o, &k, &[(p.clone(), tp.clone())]).unwrap();
    let x = out.findings.iter().find(|f| matches!(f.kind, FindingKind::OutOfTravel { address: 'X', .. }));
    let Some(x) = x else { panic!("no X finding: {:?}", out.findings) };
    assert!(close3(x.at, plane(middle)), "found at {:?}, the middle is {:?}", x.at, plane(middle));
    assert!(matches!(x.kind, FindingKind::OutOfTravel { value, .. } if (value - (x_max + 10.0)).abs() < 1e-6));
    // The same arc the other way round (clockwise from start to end) goes round the far side,
    // where X is lower, and does not reach past X travel.
    tp.moves[1].kind = MoveKind::Arc { center: [0.0, 0.0, HALF], normal: [0.0, 0.0, 1.0], ccw: false };
    let other = join_indexed(&o, &k, &[(p.clone(), tp)]).unwrap();
    assert!(!other.findings.iter().any(|f| matches!(f.kind, FindingKind::OutOfTravel { address: 'X', max: Some(_), value, .. } if value > x_max)));
}

#[test]
fn travel_is_not_checked_without_the_tool_gauge_length() {
    let o = four_sides();
    let m = umc_750();
    let k0 = TableTable::new(&m, WorkOffset::at(m.table_axes[0].pivot)).unwrap();
    let ps = positions(&o, &k0).unwrap();
    let parts: Vec<_> = ps.iter().map(|p| (p.clone(), flat(&o, p))).collect();
    let refused = join_indexed(&o, &k0, &parts);
    assert_eq!(refused, Err(IndexedError::Machine(Unready::NoToolLength)));
    assert!(refused.unwrap_err().to_string().contains("gauge length"));
    // The same path with the 100 mm gauge length is joined.
    assert!(join_indexed(&o, &kin(), &parts).is_ok());
}
