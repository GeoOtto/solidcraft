use std::sync::Arc;

use serde_json::json;
use solidcraft_cam_sim::EventKind;
use solidcraft_doc::manufacture::model::{Coolant, MoveKind, Toolpath};

use solidcraft_cam_sim::PartCheckOptions;

use super::{PartCheck, check_with, part_gouges};
use crate::cmd::manufacture_toolpath::setup_toolpaths;
use crate::cmd::manufacture_toolpath::tests::{add_op, floor_face, mv, passes, plate, run};

fn never() -> bool {
    false
}

/// The check, searched coarsely: a debug build of the exact search is slow, and these tests ask
/// only where hits are, not their depth to a hundredth.
fn coarse(s: &crate::Session, setup: &str, toolpaths: &[(String, Arc<Toolpath>)], cancel: &dyn Fn() -> bool) -> PartCheck {
    let options = PartCheckOptions { resolution: 0.5, pose_step: 2.0, tolerance: 0.05, ..PartCheckOptions::default() };
    check_with(s, setup, toolpaths, cancel, &options).unwrap()
}

/// A straight cut at feed along y = 20, z = 10 from x = -10 to 70 (WCS shifted by `dx`): through
/// the solid plate, a gouge the whole way.
fn through_the_plate(op: &str, dx: f64) -> Arc<Toolpath> {
    Arc::new(Toolpath {
        operation: op.into(),
        tool: "T1".into(),
        spindle_rpm: 8000.0,
        coolant: Coolant::Off,
        work_plane: None,
        moves: vec![
            mv(MoveKind::Rapid, [-10.0 - dx, 20.0, 40.0]),
            mv(MoveKind::Rapid, [-10.0 - dx, 20.0, 10.0]),
            mv(MoveKind::Linear, [70.0 - dx, 20.0, 10.0]),
        ],
        findings: Vec::new(),
    })
}

#[test]
fn a_pocket_inside_its_floor_meets_nothing() {
    let (mut s, setup) = plate();
    let floor = floor_face(&s);
    add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [floor], "passes": passes(20.0, 15.0)}));
    let toolpaths = setup_toolpaths(&mut s, &setup).unwrap();
    let check = coarse(&s, &setup, &toolpaths, &never);
    assert!(check.hits.is_empty(), "{:?}", check.hits);
    assert!(check.unchecked.is_empty() && !check.cancelled, "{check:?}");
}

#[test]
fn a_cut_through_the_part_is_a_gouge_placed_in_the_design() {
    let (mut s, setup) = plate();
    let floor = floor_face(&s);
    let op = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [floor], "passes": passes(20.0, 15.0)}));
    // The WCS at the design's origin (the setup's own), then 100 mm along X: the same cut, written 100 less in X, lands in the same place.
    for dx in [0.0, 100.0] {
        if dx != 0.0 {
            run(
                &mut s,
                "cam.setup.update",
                json!({"setup": setup, "wcs": {"origin": [dx, 0.0, 0.0], "x_axis": [1.0, 0.0, 0.0], "z_axis": [0.0, 0.0, 1.0]}}),
            );
        }
        let check = coarse(&s, &setup, &[(op.clone(), through_the_plate(&op, dx))], &never);
        let gouges: Vec<_> = check.hits.iter().filter(|h| h.kind == EventKind::Gouge).collect();
        assert!(!gouges.is_empty(), "{check:?}");
        for g in gouges {
            assert_eq!(g.operation, op);
            assert_eq!(g.move_index, 2);
            assert!(g.depth > 1.0, "{g:?}");
            // The tool tip where the gouge is first met: on the cut's line, within a radius (5) of
            // the plate (x 0 to 60), at the cut's height.
            assert!((-5.0 - 2.0..=65.0).contains(&g.at.x) && (g.at.y - 20.0).abs() <= 1e-6 && (g.at.z - 10.0).abs() <= 1e-6, "{g:?}");
        }
    }
}

#[test]
fn a_fixture_in_the_way_is_a_collision_and_cancel_stops_the_check() {
    let (mut s, setup) = plate();
    let floor = floor_face(&s);
    let op = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [floor], "passes": passes(20.0, 15.0)}));
    run(&mut s, "solid.box", json!({"length": 10, "width": 10, "height": 30, "corner": [-30, 15, 0], "operation": "new", "body_name": "Clamp"}));
    run(&mut s, "cam.setup.update", json!({"setup": setup, "fixture_bodies": ["Clamp"]}));
    // A rapid down through the clamp, then away.
    let t = Arc::new(Toolpath {
        moves: vec![mv(MoveKind::Rapid, [-25.0, 20.0, 50.0]), mv(MoveKind::Rapid, [-25.0, 20.0, 10.0]), mv(MoveKind::Rapid, [-25.0, 20.0, 50.0])],
        ..(*through_the_plate(&op, 0.0)).clone()
    });
    let check = coarse(&s, &setup, &[(op.clone(), t.clone())], &never);
    assert!(
        check
            .hits
            .iter()
            .any(|h| matches!(h.kind, EventKind::FixtureCollision { .. }) && (h.at.x + 25.0).abs() <= 1e-6 && (h.at.y - 20.0).abs() <= 1e-6),
        "{check:?}"
    );
    assert!(!check.hits.iter().any(|h| h.kind == EventKind::Gouge), "the part is not touched: {check:?}");
    let stopped = part_gouges(&s, &setup, &[(op, t)], &|| true).unwrap();
    assert!(stopped.cancelled && stopped.hits.is_empty());
    assert!(part_gouges(&s, "no such setup", &[], &never).is_err());
}
