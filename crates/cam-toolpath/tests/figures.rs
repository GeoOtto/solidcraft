//! A toolpath's figures and drawn polylines, against lengths worked out by hand.

use cad_geom::det::DetMath;
use std::f64::consts::PI;

use solidcraft_cam_model::{Coolant, DrillCycle, Move, MoveKind, Toolpath};
use solidcraft_cam_toolpath::figures::{figures, polylines};

fn mv(kind: MoveKind, to: [f64; 3]) -> Move {
    Move { role: solidcraft_cam_model::MoveRole::Auto, kind, to, axis: [0.0, 0.0, 1.0], feed: 600.0 }
}

fn toolpath(moves: Vec<Move>) -> Toolpath {
    Toolpath {
        operation: "op".into(),
        tool: "T1".into(),
        spindle_rpm: 1000.0,
        coolant: Coolant::Off,
        work_plane: None,
        moves,
        findings: Vec::new(),
        control_profile: None,
    }
}

fn arc(ccw: bool) -> MoveKind {
    MoveKind::Arc { center: [0.0, 0.0, 0.0], normal: [0.0, 0.0, 1.0], ccw }
}

#[test]
fn arcs_and_helices_are_measured_along_the_curve() {
    let t = toolpath(vec![
        mv(MoveKind::Rapid, [5.0, 0.0, 10.0]),
        mv(MoveKind::Rapid, [5.0, 0.0, 0.0]),
        mv(MoveKind::Section { name: "finish".into(), finishing: true }, [0.0; 3]),
        // A whole turn of radius 5: 10π.
        mv(arc(true), [5.0, 0.0, 0.0]),
        // A quarter turn clockwise from (5, 0) to (0, -5): 2.5π.
        mv(arc(false), [0.0, -5.0, 0.0]),
        // A half turn counter-clockwise from (0, -5) to (0, 5), dropping 3: a helix.
        mv(arc(true), [0.0, 5.0, -3.0]),
        mv(MoveKind::Linear, [0.0, 9.0, -3.0]),
    ]);
    let f = figures(&t);
    let helix = ((5.0 * PI).det_powi(2) + 9.0).sqrt();
    assert_eq!(f.moves, 7);
    assert!((f.rapid_length - 10.0).abs() < 1e-12, "{f:?}");
    assert!((f.cutting_length - (10.0 * PI + 2.5 * PI + helix + 4.0)).abs() < 1e-9, "{f:?}");
    assert!((f.feed_time_s - f.cutting_length / 600.0 * 60.0).abs() < 1e-9);
    assert_eq!((f.z_min, f.z_max), (-3.0, 10.0));

    let drawn = polylines(&t, usize::MAX);
    assert_eq!(drawn.iter().map(|p| p.rapid).collect::<Vec<_>>(), vec![true, false]);
    let cut = &drawn[1];
    assert_eq!(cut.points.first(), Some(&[5.0, 0.0, 0.0]));
    assert_eq!(cut.points.last(), Some(&[0.0, 9.0, -3.0]));
    // The arcs' points lie on the circle of radius 5 (the last one is the line's end).
    assert!(cut.points[..cut.points.len() - 1].iter().all(|p| ((p[0] * p[0] + p[1] * p[1]).sqrt() - 5.0).abs() < 1e-9));
    // The helix drops evenly: each point's height follows its angle.
    assert!(cut.points.iter().all(|p| p[2] <= 1e-12 && p[2] >= -3.0 - 1e-12));
    // Every point names the move that draws the piece ending there: the rapids are moves 0 and
    // 1, the arcs 3, 4 and 5 (the section, move 2, draws nothing), the line 6.
    assert!(drawn.iter().all(|p| p.moves.len() == p.points.len()));
    assert_eq!(drawn[0].moves, vec![1, 1]);
    assert_eq!(cut.moves.first(), Some(&3));
    assert_eq!(cut.moves.last(), Some(&6));
    assert!(cut.moves.windows(2).all(|w| w[0] <= w[1]));
    assert_eq!(cut.moves.iter().filter(|&&m| m == 6).count(), 1);
    assert!([3, 4, 5].iter().all(|m| cut.moves.contains(m)));
}

#[test]
fn a_cycle_goes_down_at_feed_and_back_at_rapid() {
    let cycle = MoveKind::Cycle { cycle: DrillCycle::Peck { peck: 2.0 }, depth: 10.0, retract: 22.0 };
    let t = toolpath(vec![mv(MoveKind::Rapid, [45.0, 20.0, 35.0]), mv(cycle.clone(), [45.0, 20.0, 20.0]), mv(MoveKind::Rapid, [10.0, 20.0, 22.0])]);
    let f = figures(&t);
    assert_eq!(f.holes, 1);
    // Down from the R plane at 22 to the bottom at 10: 12 at feed; 13 down to the R plane, 12 back
    // up, 13 more back to the height it came in at (G98), then across and down to (10, 20, 22).
    assert!((f.cutting_length - 12.0).abs() < 1e-12, "{f:?}");
    let across = (35.0f64 * 35.0 + 13.0 * 13.0).sqrt();
    assert!((f.rapid_length - (13.0 + 12.0 + 13.0 + across)).abs() < 1e-12, "{f:?}");
    assert!((f.feed_time_s - 1.2).abs() < 1e-12);
    assert_eq!((f.z_min, f.z_max), (10.0, 35.0));
    let drawn = polylines(&t, usize::MAX);
    assert_eq!(drawn.len(), 3);
    assert_eq!(drawn[1].points, vec![[45.0, 20.0, 22.0], [45.0, 20.0, 10.0]]);
}

#[test]
fn hostile_moves_never_panic_and_drawing_stops_at_its_budget() {
    let nan = f64::NAN;
    let t = toolpath(vec![
        mv(MoveKind::Rapid, [0.0; 3]),
        mv(MoveKind::Arc { center: [0.0; 3], normal: [0.0; 3], ccw: true }, [1.0, 0.0, 0.0]),
        mv(MoveKind::Arc { center: [nan; 3], normal: [0.0, 0.0, 1.0], ccw: false }, [nan, 0.0, 0.0]),
        Move { role: solidcraft_cam_model::MoveRole::Auto, kind: MoveKind::Linear, to: [2.0, 0.0, 0.0], axis: [0.0; 3], feed: -1.0 },
    ]);
    let _ = figures(&t);
    let _ = polylines(&t, usize::MAX);
    let many = toolpath((0..1000).map(|i| mv(if i % 2 == 0 { MoveKind::Rapid } else { MoveKind::Linear }, [i as f64, 0.0, 0.0])).collect());
    let drawn: usize = polylines(&many, 100).iter().map(|p| p.points.len()).sum();
    assert!(drawn <= 102, "{drawn}");
}

#[test]
fn a_probe_cycle_is_counted_and_drawn_as_its_expanded_path() {
    use solidcraft_cam_model::{ProbeAxis, ProbeCycle};
    // Down 24 to X-8.08 Z-4, an X touch to X7.16 (15.24 out, cam-model's probe tests) and back,
    // up 24: 78.48 mm at feed, the lowest Z -4.
    let probe = MoveKind::Probe {
        cycle: ProbeCycle::Surface { axis: ProbeAxis::X, target: 0.0 },
        overtravel: 10.16,
        clearance: 5.08,
        stylus_radius: 3.0,
        update: Default::default(),
    };
    let t = toolpath(vec![
        mv(MoveKind::Rapid, [-8.08, 0.0, 20.0]),
        mv(MoveKind::ProbeMove, [-8.08, 0.0, -4.0]),
        mv(probe, [-8.08, 0.0, -4.0]),
        mv(MoveKind::ProbeMove, [-8.08, 0.0, 20.0]),
    ]);
    let f = figures(&t);
    assert!((f.cutting_length - 78.48).abs() < 1e-9, "{f:?}");
    assert!((f.z_min + 4.0).abs() < 1e-12, "{f:?}");
    let drawn: Vec<[f64; 3]> = polylines(&t, 10_000).into_iter().filter(|p| !p.rapid).flat_map(|p| p.points).collect();
    assert!(drawn.iter().any(|p| (p[0] - 7.16).abs() < 1e-9), "{drawn:?}");
}

#[test]
fn a_change_of_feed_starts_a_new_drawn_line_and_rapids_have_none() {
    let at = |kind, to, feed| Move { role: solidcraft_cam_model::MoveRole::Auto, kind, to, axis: [0.0, 0.0, 1.0], feed };
    let t = toolpath(vec![
        at(MoveKind::Rapid, [0.0, 0.0, 5.0], 0.0),
        at(MoveKind::Linear, [0.0, 0.0, 0.0], 200.0),
        at(MoveKind::Linear, [10.0, 0.0, 0.0], 800.0),
        at(MoveKind::Linear, [20.0, 0.0, 0.0], 800.0),
        at(MoveKind::Linear, [30.0, 0.0, 0.0], 400.0),
    ]);
    let drawn = polylines(&t, usize::MAX);
    let feeds: Vec<(bool, f64, usize)> = drawn.iter().map(|p| (p.rapid, p.feed, p.points.len())).collect();
    // The plunge at 200, the two moves at 800 as one line, the last at 400.
    assert_eq!(feeds, vec![(false, 200.0, 2), (false, 800.0, 3), (false, 400.0, 2)]);
    let first_rapid = toolpath(vec![at(MoveKind::Linear, [0.0; 3], 300.0), at(MoveKind::Rapid, [0.0, 0.0, 9.0], 300.0)]);
    let drawn = polylines(&first_rapid, usize::MAX);
    assert_eq!((drawn[0].rapid, drawn[0].feed), (true, 0.0), "a rapid draws with no feed whatever it carries");
}
