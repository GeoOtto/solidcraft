use std::sync::Arc;

use serde_json::json;
use solidcraft_cam_sim::EventKind;
use solidcraft_doc::manufacture::model::{
    Coolant, FindingKind, FixtureConfig, FixtureDef, FixtureKind, FixturePart, FixtureUse, Frame, ModelRef, MoveKind, Opening, PartRole, QuarterTurn,
    Toolpath,
};

use solidcraft_cam_sim::PartCheckOptions;

use super::{PartCheck, check_with, part_gouges};
use crate::cmd::manufacture_toolpath::setup_toolpaths;
use crate::cmd::manufacture_toolpath::tests::{add_op, end_mill, floor_face, mv, passes, plate, run};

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
        control_profile: None,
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
fn a_face_mills_contour_round_a_floor_between_higher_walls_meets_nothing() {
    // George's weldment (2026-12-23): 32 contours with a 2 in face mill, .35 in of flute on a .75
    // in shank, ran and rapided into walls standing over the picked edge. A floor 126 x 60 at Z 12
    // between two walls 30 high and 12 thick, all one body; its outline followed at the floor.
    let mut s = crate::Session::default();
    let mut block = |x: f64, z: f64, length: f64, height: f64, how: &str| {
        let mut p = json!({"length": length, "width": 60, "height": height, "corner": [x, 0, z], "operation": how, "body_name": "Part"});
        if how == "join" {
            p["targets"] = json!(["Part"]);
        }
        run(&mut s, "solid.box", p);
    };
    block(0.0, 0.0, 150.0, 12.0, "new");
    block(0.0, 12.0, 12.0, 30.0, "join");
    block(138.0, 12.0, 12.0, 30.0, "join");
    let mut mill = end_mill("T1");
    for (what, value) in [("diameter", 50.8), ("flute_length", 8.89), ("shaft_diameter", 19.05)] {
        mill[what] = json!(value);
    }
    mill["kind"] = json!("face_mill");
    run(&mut s, "cam.tools.add", json!({"tools": [mill]}));
    let around = json!({"side": 2.0, "top": 1.0, "bottom": 0.0});
    let made = run(&mut s, "cam.setup.create", json!({"op_number": 10, "part_bodies": ["Part"], "stock_around": around}));
    let setup = made["setup"].as_str().unwrap().to_string();
    let foot = {
        let st = s.world_state().unwrap();
        let b = st.body("Part").unwrap();
        let names = solidcraft_doc::naming::edge_names(b);
        let foot = |pts: &[solidcraft_kernel_api::Vec3]| pts.len() >= 2 && pts.iter().all(|p| (p.z - 12.0).abs() < 1e-6 && (p.x - 12.0).abs() < 1e-6);
        let at = b.body.edge_faces_and_points().iter().position(|(_, pts)| foot(pts)).unwrap();
        crate::cmd::manufacture_toolpath::format_geometry_ref("Part", &names[at])
    };
    let kind = json!({"kind": "three_axis", "strategy": "contour2d", "edges": [foot], "passes": passes(16.0, 12.0), "side": "outside"});
    add_op(&mut s, &setup, kind);
    let toolpaths = setup_toolpaths(&mut s, &setup).unwrap();
    let cut = toolpaths[0].1.moves.iter().filter(|m| m.kind == MoveKind::Linear && (m.to[2] - 12.0).abs() < 1e-6).count();
    assert!(cut > 1, "the floor's two free sides are cut: {:?}", toolpaths[0].1);
    let check = coarse(&s, &setup, &toolpaths, &never);
    assert!(check.hits.is_empty(), "{:?}", check.hits);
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

/// A finishing cut along the plate's front wall (y = 0), 0.5 mm into it: tool centre at
/// y = -4.5, tip 1 mm below the plate (only the side cuts), in from y = -10 then x 20 to 24.
fn into_the_wall(op: &str) -> Arc<Toolpath> {
    Arc::new(Toolpath {
        moves: vec![
            mv(MoveKind::Rapid, [20.0, -10.0, 30.0]),
            mv(MoveKind::Rapid, [20.0, -10.0, -1.0]),
            mv(MoveKind::Linear, [20.0, -4.5, -1.0]),
            mv(MoveKind::Linear, [24.0, -4.5, -1.0]),
        ],
        ..(*through_the_plate(op, 0.0)).clone()
    })
}

#[test]
fn negative_finishing_stock_is_not_a_gouge() {
    let (mut s, setup) = plate();
    let floor = floor_face(&s);
    let mut finish = passes(20.0, 15.0);
    finish["radial_stock_to_leave"] = json!(-0.5);
    let under = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [floor], "passes": finish}));
    let to_size = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [floor], "passes": passes(20.0, 15.0)}));
    // The shop's -0.04 mm is the same rule; 0.5 mm keeps a debug build's search short (a depth
    // past tolerance + resolution is always found).
    let fine = PartCheckOptions { resolution: 0.1, tolerance: 0.05, pose_step: 2.0, ..PartCheckOptions::default() };
    let check = check_with(&s, &setup, &[(under.clone(), into_the_wall(&under)), (to_size.clone(), into_the_wall(&to_size))], &never, &fine).unwrap();
    assert!(!check.hits.iter().any(|h| h.operation == under), "{check:?}");
    assert!(check.hits.iter().any(|h| h.operation == to_size && h.kind == EventKind::Gouge && h.move_index == 3), "{check:?}");
}

#[test]
fn a_part_body_not_in_the_design_is_said_and_none_left_is_unchecked() {
    let (mut s, setup) = plate();
    let floor = floor_face(&s);
    let op = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [floor], "passes": passes(20.0, 15.0)}));
    run(&mut s, "solid.box", json!({"length": 10, "width": 10, "height": 10, "corner": [100, 0, 0], "operation": "new", "body_name": "Lug"}));
    run(&mut s, "cam.setup.update", json!({"setup": setup, "part_bodies": ["Part", "Lug"]}));
    run(&mut s, "body.rename", json!({"body": "Lug", "name": "Ear"}));
    let paths = [(op.clone(), through_the_plate(&op, 0.0))];
    // Still checked against the plate, and the lost body named.
    let check = coarse(&s, &setup, &paths, &never);
    assert!(check.hits.iter().any(|h| h.kind == EventKind::Gouge), "{check:?}");
    assert!(check.partly.iter().any(|(o, why)| *o == op && why.contains("Lug")), "{check:?}");
    // With no part body left, nothing reads as clear.
    run(&mut s, "body.rename", json!({"body": "Part", "name": "Plate"}));
    let check = coarse(&s, &setup, &paths, &never);
    assert!(check.hits.is_empty(), "{check:?}");
    assert_eq!(check.unchecked, vec![(op, "no part body to check against".to_string())]);
}

#[test]
fn library_fixtures_are_said_to_be_unchecked() {
    let (mut s, setup) = plate();
    let floor = floor_face(&s);
    let op = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [floor], "passes": passes(20.0, 15.0)}));
    let def = FixtureDef {
        proshop: None,
        id: "vise".into(),
        name: "vise".into(),
        kind: FixtureKind::Vise,
        source: "test".into(),
        model: ModelRef { path: "vise.step".into(), sha256: "00".repeat(32) },
        parts: vec![FixturePart { name: "body".into(), bodies: vec!["Body".into()], role: PartRole::Base }],
        slide: None,
        jaw_sets: vec![],
        seat: None,
        mounts: vec![Frame::IDENTITY],
        stations: vec![],
        min_grip: None,
        dovetail: None,
        configs: vec![],
        datums: vec![],
    };
    let config = FixtureConfig {
        name: "as is".into(),
        jaw_set: None, plain_jaws: false,
        gripper: false,
        opening: Opening::ToStock,
        grip: None,
        turn: QuarterTurn::R0,
        on: None,
        parallels: None,
    };
    let i = s.doc.manufacture.setups.iter().position(|x| x.id == setup).unwrap();
    std::sync::Arc::make_mut(&mut s.doc_mut().manufacture).setups[i].workholding.push(FixtureUse { id: String::new(), def, config, at: None, offset: None });
    let check = coarse(&s, &setup, &[(op.clone(), through_the_plate(&op, 0.0))], &never);
    assert!(check.partly.iter().any(|(o, why)| *o == op && why.contains("library fixtures")), "{check:?}");
    assert!(check.unchecked.is_empty(), "the part WAS checked, so nothing says it was not: {check:?}");
    assert!(check.hits.iter().any(|h| h.kind == EventKind::Gouge), "the part is still checked: {check:?}");
}

#[test]
fn the_stock_to_leave_is_read_from_the_passes_negative_kept() {
    let (mut s, setup) = plate();
    let floor = floor_face(&s);
    let mut finish = passes(20.0, 15.0);
    finish["radial_stock_to_leave"] = json!(-0.04);
    finish["axial_stock_to_leave"] = json!(-0.0762);
    let op = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [floor], "passes": finish}));
    let (si, oi) = s.doc.manufacture.find_operation(&op).unwrap();
    assert_eq!(super::stock_to_leave(&s.doc.manufacture.setups[si].operations[oi]), (-0.04, -0.0762));
}

#[test]
fn a_second_vise_on_the_same_stock_or_left_out_of_a_template_is_never_clear() {
    use solidcraft_doc::manufacture::model::{SetupFinding, Stock};
    let def = crate::cmd::manufacture_fixture_solids::tests::vise(&"0".repeat(64));
    let plain = crate::cmd::manufacture_fixture_solids::tests::plain();
    let mut su = crate::cmd::manufacture_fixture_solids::tests::setup(
        Stock::Box { min: [0.0, 0.0, -30.0], max: [60.0, 50.0, 0.0], tenon: None },
        def.clone(),
        plain.clone(),
    );
    assert!(super::workholding_notes(&su).is_empty());
    // Two Kurt vises, neither with a place on the table: the second is named.
    su.workholding.push(FixtureUse { id: "vise-2".into(), def: def.clone(), config: plain.clone(), at: None, offset: None });
    let notes = super::workholding_notes(&su);
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert!(notes[0].contains("vise-2") && notes[0].contains("same stock as vise"), "{notes:?}");
    // Given its place: no note.
    su.workholding[1].at = Some(Frame { origin: [240.0, 0.0, -100.0], x_axis: [1.0, 0.0, 0.0], z_axis: [0.0, 0.0, 1.0] });
    assert!(super::workholding_notes(&su).is_empty());
    // A template that named a fixture twice: said until cleared.
    su.workholding.truncate(1);
    su.findings = vec![SetupFinding::FixtureTwiceInTemplate { fixture: "vise".into() }];
    let notes = super::workholding_notes(&su);
    assert!(notes.len() == 1 && notes[0].contains("named fixture vise twice"), "{notes:?}");
}

#[test]
fn a_3d_operation_checks_with_the_least_stock_any_cut_group_leaves() {
    let (mut s, setup) = plate();
    let floor = floor_face(&s);
    let mut p = passes(20.0, 15.0);
    p["radial_stock_to_leave"] = json!(0.3);
    p["axial_stock_to_leave"] = json!(0.2);
    let op = add_op(
        &mut s,
        &setup,
        json!({"kind": "three_axis", "strategy": "parallel3d", "faces": [], "passes": p, "angle": 0.0, "surfaces": [
            {"faces": [floor], "role": {"role": "cut", "radial_stock_to_leave": 0.1, "axial_stock_to_leave": 0.25}},
            {"faces": ["part::other"], "role": {"role": "avoid", "clearance": 0.0}}
        ]}),
    );
    let (si, oi) = s.doc.manufacture.find_operation(&op).unwrap();
    // The cut group's radial 0.1 is stricter than the passes' 0.3; its axial 0.25 is not; the
    // avoid group's clearance is not a stock to leave.
    assert_eq!(super::stock_to_leave(&s.doc.manufacture.setups[si].operations[oi]), (0.1, 0.2));
}

#[test]
fn moves_the_check_left_out_are_named_one_by_one_counted_from_one_then_counted() {
    use solidcraft_cam_sim::MoveLeftOut;
    let left: Vec<MoveLeftOut> = (0..12).map(|i| MoveLeftOut { move_index: i, why: format!("why {i}") }).collect();
    let words = super::left_out_words(&left);
    assert_eq!(words.len(), 11, "{words:?}");
    assert_eq!(words[0], "move 1 was not checked: why 0");
    assert_eq!(words[9], "move 10 was not checked: why 9");
    assert_eq!(words[10], "2 more moves were not checked");
    assert!(super::left_out_words(&[]).is_empty());
}

#[test]
fn a_3d_operation_made_against_the_part_has_its_flutes_left_out_unless_every_one_is_asked() {
    // George, 2026-12-10: "We don't have to gouge check if we never gouge". A 3D strategy drops
    // the tool on the part itself; its flutes on feed moves are not checked again by default.
    let (mut s, setup) = plate();
    let op = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "parallel3d", "faces": [], "passes": passes(20.0, 15.0), "angle": 0.0}));
    let t = through_the_plate(&op, 0.0);
    let paths = [(op.clone(), t.clone())];
    let left_out = super::part_gouges_watched(&s, &setup, &paths, &never, &|_| {}, false).unwrap();
    assert!(left_out.hits.is_empty(), "{left_out:?}");
    assert_eq!(left_out.made_against_part, vec![op.clone()]);
    assert!(left_out.unchecked.is_empty() && left_out.partly.is_empty(), "{left_out:?}");
    // The Preferences switch asks every one: the cut through the plate is a gouge again.
    let every = super::part_gouges_watched(&s, &setup, &paths, &never, &|_| {}, true).unwrap();
    assert!(every.hits.iter().any(|h| h.kind == EventKind::Gouge), "{every:?}");
    assert!(every.made_against_part.is_empty());
    // A 2.5D operation is always checked (its depths are typed or picked).
    let floor = floor_face(&s);
    let pocket = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [floor], "passes": passes(20.0, 15.0)}));
    let check = super::part_gouges_watched(&s, &setup, &[(pocket.clone(), through_the_plate(&pocket, 0.0))], &never, &|_| {}, false).unwrap();
    assert!(check.hits.iter().any(|h| h.kind == EventKind::Gouge) && check.made_against_part.is_empty(), "{check:?}");
    // A toolpath edit turned on makes the 3D path one a person changed: checked.
    let (si, oi) = s.doc.manufacture.find_operation(&op).unwrap();
    let mut edited = s.doc.manufacture.setups[si].operations[oi].clone();
    assert!(super::made_against_the_part(&edited));
    edited.edits.push(serde_json::from_value(json!({"id": "e1", "edit": "delete_passes", "passes": []})).unwrap());
    assert!(!super::made_against_the_part(&edited));
    edited.edits[0].on = false;
    assert!(super::made_against_the_part(&edited));
}

/// One edge chamfered alone (Open chain): clean as asked, and .010 in deeper a gouge (Verify Vera,
/// 2026-12-23). Also where the edge runs smoothly on into a rounded corner, and the tool's own round
/// goes past its end: an orange note, no gouge (Vera on #697).
#[test]
fn a_chamfer_on_one_edge_alone_is_no_gouge_but_one_cut_deeper_is() {
    chamfer_one_edge(false);
    chamfer_one_edge(true);
}

fn chamfer_one_edge(rounded_corners: bool) {
    const INCH: f64 = 25.4;
    let (mut s, setup) = plate();
    if rounded_corners {
        run(&mut s, "solid.fillet", json!({"edges": [[0, 0, 10], [60, 0, 10]], "radius": 0.375 * INCH, "body": "Part"}));
    }
    let mut mill = crate::cmd::manufacture_toolpath::tests::end_mill("T2");
    mill["number"] = json!(2);
    mill["kind"] = json!("chamfer_mill");
    mill["tip_angle"] = json!(std::f64::consts::FRAC_PI_2);
    run(&mut s, "cam.tools.add", json!({"tools": [mill]}));
    let front = {
        let st = s.world_state().unwrap();
        let b = st.body("Part").unwrap();
        let names = solidcraft_doc::naming::edge_names(b);
        let edges = b.body.edge_faces_and_points();
        let i = edges.iter().position(|(_, pts)| pts.len() >= 2 && pts.iter().all(|p| (p.z - 20.0).abs() < 1e-9 && p.y.abs() < 1e-9)).unwrap();
        crate::cmd::manufacture_toolpath::format_geometry_ref("Part", &names[i])
    };
    let kind =
        json!({"kind": "three_axis", "strategy": "chamfer2d", "edges": [front], "width": 0.03 * INCH, "tip_offset": 0.02 * INCH, "open_chain": true});
    let op = run(
        &mut s,
        "cam.operation.create",
        json!({"setup": setup, "tool": "T2", "spindle_rpm": 8000.0, "cutting_feed": 1000.0, "plunge_feed": 300.0, "kind": kind}),
    )["operation"]
        .as_str()
        .unwrap()
        .to_string();
    let toolpaths = setup_toolpaths(&mut s, &setup).unwrap();
    let (_, t) = toolpaths.iter().find(|(o, _)| *o == op).expect("the chamfer's toolpath");
    let past_end = t.findings.iter().any(|f| matches!(&f.kind, FindingKind::Note { text, .. } if text.contains("goes on smoothly past this end")));
    assert_eq!(past_end, rounded_corners, "{:?}", t.findings);
    let gouges = |check: &PartCheck| check.hits.iter().filter(|h| h.operation == op && h.kind == EventKind::Gouge).count();
    let check = coarse(&s, &setup, &[(op.clone(), t.clone())], &never);
    assert_eq!(gouges(&check), 0, "{check:?}");
    assert!(check.partly.iter().all(|(o, why)| *o != op || !why.contains("chamfer")), "{check:?}");
    let mut lower = (**t).clone();
    for m in &mut lower.moves {
        m.to[2] -= 0.01 * INCH;
    }
    let check = coarse(&s, &setup, &[(op.clone(), Arc::new(lower))], &never);
    assert!(gouges(&check) > 0, "{check:?}");
}

/// A 2D chamfer on sharp edges cuts the corner off on purpose (the coordinator, 2026-12-22,
/// MD995101S: 0.010 in chamfers read as 0.127 mm gouges): it is checked against the part less the
/// chamfer asked for, so the chamfer is clear while the same toolpath 1 mm lower is a gouge.
#[test]
fn a_chamfer_on_sharp_edges_is_no_gouge_but_one_at_twice_the_width_is() {
    let (mut s, setup) = plate();
    let mut mill = crate::cmd::manufacture_toolpath::tests::end_mill("T2");
    mill["number"] = json!(2);
    mill["kind"] = json!("chamfer_mill");
    mill["tip_angle"] = json!(std::f64::consts::FRAC_PI_2);
    run(&mut s, "cam.tools.add", json!({"tools": [mill]}));
    // The plate's four top outside edges and the hole's top edge, all at Z20.
    let edges: Vec<String> = {
        let st = s.world_state().unwrap();
        let b = st.body("Part").unwrap();
        let names = solidcraft_doc::naming::edge_names(b);
        let outside = |x: f64, y: f64| x.abs() < 1e-9 || (x - 60.0).abs() < 1e-9 || y.abs() < 1e-9 || (y - 40.0).abs() < 1e-9;
        let rim = |x: f64, y: f64| (cad_geom::det::hypot(x - 45.0, y - 20.0) - 3.0).abs() < 1e-6;
        b.body
            .edge_faces_and_points()
            .iter()
            .enumerate()
            .filter(|(_, (_, pts))| pts.len() >= 2 && pts.iter().all(|p| (p.z - 20.0).abs() < 1e-9 && (outside(p.x, p.y) || rim(p.x, p.y))))
            .map(|(i, _)| crate::cmd::manufacture_toolpath::format_geometry_ref("Part", &names[i]))
            .collect()
    };
    assert_eq!(edges.len(), 5, "{edges:?}");
    let op = run(
        &mut s,
        "cam.operation.create",
        json!({"setup": setup, "tool": "T2", "spindle_rpm": 8000.0, "cutting_feed": 1000.0, "plunge_feed": 300.0,
               "kind": {"kind": "three_axis", "strategy": "chamfer2d", "edges": edges, "width": 2.0, "tip_offset": 0.5}}),
    )["operation"]
        .as_str()
        .unwrap()
        .to_string();
    let toolpaths = setup_toolpaths(&mut s, &setup).unwrap();
    let (_, t) = toolpaths.iter().find(|(o, _)| *o == op).expect("the chamfer's toolpath");
    let gouges = |check: &PartCheck| check.hits.iter().filter(|h| h.operation == op && h.kind == EventKind::Gouge).count();
    let check = coarse(&s, &setup, &[(op.clone(), t.clone())], &never);
    assert_eq!(gouges(&check), 0, "{check:?}");
    assert!(check.partly.iter().all(|(o, why)| *o != op || !why.contains("chamfer")), "{check:?}");
    // The same moves one width (2 mm) lower: a chamfer twice the width asked for, round every
    // edge, is a gouge (Theo, 2026-12-22).
    let mut lower = (**t).clone();
    for m in &mut lower.moves {
        m.to[2] -= 2.0;
    }
    let check = coarse(&s, &setup, &[(op.clone(), Arc::new(lower))], &never);
    assert!(gouges(&check) > 0, "{check:?}");
}

/// A 0.010 in break on sharp edges is no gouge anywhere round the part (Iggy, 2026-12-22:
/// comparison part 6 had 25 false gouges 0.0041 to 0.0051 in deep on one): on straight edges, on
/// round and rounded inside corners, in a pocket's and a notch's sharp inside corners, and round
/// a hole. The same moves 0.002 in deeper are one.
#[test]
fn a_ten_thou_break_on_sharp_edges_is_no_gouge_in_inside_corners_and_round_arcs() {
    use crate::cmd::manufacture_toolpath::tests::end_mill;
    let mut s = crate::Session::default();
    run(&mut s, "solid.box", json!({"length": 100, "width": 70, "height": 20, "corner": [0, 0, 0], "operation": "new", "body_name": "Part"}));
    // Two corner notches (inside corners at (70, 50) and (25, 50)) and a pocket 6 deep.
    for (at, size) in [([70, 50, 0], [30, 20, 20]), ([0, 50, 0], [25, 20, 20]), ([20, 10, 14], [30, 20, 6])] {
        run(
            &mut s,
            "solid.box",
            json!({"length": size[0], "width": size[1], "height": size[2], "corner": at, "operation": "cut", "targets": ["Part"]}),
        );
    }
    run(&mut s, "solid.fillet", json!({"edges": [[25, 50, 10]], "radius": 6}));
    run(&mut s, "solid.fillet", json!({"edges": [[0, 0, 10], [100, 0, 10]], "radius": 8}));
    run(
        &mut s,
        "solid.cylinder",
        json!({"radius": 5, "height": 20, "base": [75, 25, 20], "axis": [0, 0, -1], "operation": "cut", "targets": ["Part"]}),
    );
    let mut mill = end_mill("T2");
    mill["number"] = json!(2);
    mill["kind"] = json!("chamfer_mill");
    mill["diameter"] = json!(6.35);
    mill["shaft_diameter"] = json!(6.35);
    mill["tip_angle"] = json!(std::f64::consts::FRAC_PI_2);
    run(&mut s, "cam.tools.add", json!({"tools": [mill]}));
    let setup =
        run(&mut s, "cam.setup.create", json!({"op_number": 10, "part_bodies": ["Part"], "stock_around": {"side": 0.0, "top": 0.0, "bottom": 0.0}}))
            ["setup"]
            .as_str()
            .unwrap()
            .to_string();
    // Every edge of the top face.
    let edges: Vec<String> = {
        let st = s.world_state().unwrap();
        let b = st.body("Part").unwrap();
        let names = solidcraft_doc::naming::edge_names(b);
        let all = b.body.edge_faces_and_points();
        let top = all.iter().enumerate().filter(|(_, (_, pts))| pts.len() >= 2 && pts.iter().all(|p| (p.z - 20.0).abs() < 1e-9));
        top.map(|(i, _)| crate::cmd::manufacture_toolpath::format_geometry_ref("Part", &names[i])).collect()
    };
    assert!(edges.len() >= 14, "{edges:?}");
    let op = run(
        &mut s,
        "cam.operation.create",
        json!({"setup": setup, "tool": "T2", "spindle_rpm": 8000.0, "cutting_feed": 1000.0, "plunge_feed": 300.0,
               "kind": {"kind": "three_axis", "strategy": "chamfer2d", "edges": edges, "width": 0.254, "tip_offset": 1.0}}),
    )["operation"]
        .as_str()
        .unwrap()
        .to_string();
    let toolpaths = setup_toolpaths(&mut s, &setup).unwrap();
    let (_, t) = toolpaths.iter().find(|(o, _)| *o == op).expect("the chamfer's toolpath");
    let fine = PartCheckOptions { tolerance: 0.01, resolution: 0.02, pose_step: 2.0, ..PartCheckOptions::default() };
    let gouges = |check: &PartCheck| check.hits.iter().filter(|h| h.kind == EventKind::Gouge).count();
    let check = check_with(&s, &setup, &[(op.clone(), t.clone())], &never, &fine).unwrap();
    assert_eq!(gouges(&check), 0, "{check:?}");
    assert!(check.partly.is_empty(), "{check:?}");
    let mut lower = (**t).clone();
    for m in &mut lower.moves {
        m.to[2] -= 0.002 * 25.4;
    }
    let check = check_with(&s, &setup, &[(op.clone(), Arc::new(lower))], &never, &fine).unwrap();
    assert!(gouges(&check) > 0, "{check:?}");
}

/// A chamfer cut past chamfers modelled on the part (George, 2026-12-22, like Fusion) is checked
/// against the whole chamfer from the sharp edge each replaced: no gouge, the toolpath's note
/// says how far past the model it cuts, and the same cut 0.002 in deeper is a gouge (Verify
/// Vera: the picked edges exempt up to the width, with a note; deeper stays red).
#[test]
fn a_chamfer_cut_past_a_modelled_one_is_no_gouge_and_says_so_but_deeper_is() {
    use crate::cmd::manufacture_toolpath::tests::{end_mill, part_edge};
    let (mut s, setup) = plate();
    run(&mut s, "solid.chamfer", json!({"edges": [[30, 0, 20], [60, 20, 20], [30, 40, 20], [0, 20, 20]], "distance": 1, "body": "Part"}));
    run(&mut s, "solid.chamfer", json!({"edges": [[48, 20, 20]], "distance": 0.5, "body": "Part"}));
    let mut mill = end_mill("T2");
    mill["number"] = json!(2);
    mill["kind"] = json!("chamfer_mill");
    mill["tip_angle"] = json!(std::f64::consts::FRAC_PI_2);
    run(&mut s, "cam.tools.add", json!({"tools": [mill]}));
    // The modelled chamfers' bottom edges: the plate's four at Z19, the hole's at Z19.5.
    let edges: Vec<String> = [
        part_edge(&s, |p| p.y.abs() < 1e-9 && (p.z - 19.0).abs() < 1e-9),
        part_edge(&s, |p| (p.y - 40.0).abs() < 1e-9 && (p.z - 19.0).abs() < 1e-9),
        part_edge(&s, |p| p.x.abs() < 1e-9 && (p.z - 19.0).abs() < 1e-9),
        part_edge(&s, |p| (p.x - 60.0).abs() < 1e-9 && (p.z - 19.0).abs() < 1e-9),
        part_edge(&s, |p| (p.z - 19.5).abs() < 1e-9 && (cad_geom::det::hypot(p.x - 45.0, p.y - 20.0) - 3.0).abs() < 1e-6),
    ]
    .into();
    // 0.254 mm (0.010 in) past the model, as on George's MD995101S.
    let width = 0.254;
    let op = run(
        &mut s,
        "cam.operation.create",
        json!({"setup": setup, "tool": "T2", "spindle_rpm": 8000.0, "cutting_feed": 1000.0, "plunge_feed": 300.0,
               "kind": {"kind": "three_axis", "strategy": "chamfer2d", "edges": edges, "width": width, "tip_offset": 0.5,
                        "past_model": true}}),
    )["operation"]
        .as_str()
        .unwrap()
        .to_string();
    let made = run(&mut s, "cam.operation.generate", json!({"operation": op}));
    let said = made["generated"][0]["findings"].to_string();
    assert!(said.contains("past the modeled chamfer, as set"), "{said}");
    let toolpaths = setup_toolpaths(&mut s, &setup).unwrap();
    let (_, t) = toolpaths.iter().find(|(o, _)| *o == op).expect("the chamfer's toolpath");
    let gouges = |check: &PartCheck| check.hits.iter().filter(|h| h.operation == op && h.kind == EventKind::Gouge).count();
    let check = coarse(&s, &setup, &[(op.clone(), t.clone())], &never);
    assert_eq!(gouges(&check), 0, "{check:?}");
    assert!(check.partly.iter().all(|(o, why)| *o != op || !why.contains("chamfer")), "{check:?}");
    // 0.002 in deeper: past what was asked, round every edge, read with the exact check's
    // tolerance (0.01 mm; the cone is 0.0508 / √2 ≈ 0.036 mm into the chamfer) (Verify Vera).
    let fine = PartCheckOptions { tolerance: 0.01, resolution: 0.02, pose_step: 2.0, ..PartCheckOptions::default() };
    let check = check_with(&s, &setup, &[(op.clone(), t.clone())], &never, &fine).unwrap();
    assert_eq!(gouges(&check), 0, "{check:?}");
    let mut lower = (**t).clone();
    for m in &mut lower.moves {
        m.to[2] -= 0.002 * 25.4;
    }
    let check = check_with(&s, &setup, &[(op.clone(), Arc::new(lower))], &never, &fine).unwrap();
    assert!(gouges(&check) > 0, "{check:?}");
    // An operation saved before Width meant past the model (past_model false): its Width is the
    // whole chamfer from the sharp edge, 1.254 here, and that is all the check allows, so 0.002 in
    // past it is a gouge (Verify Vera on #662: an old op's real over-cut is never exempted at
    // the model's width and Width together).
    let old = run(
        &mut s,
        "cam.operation.create",
        json!({"setup": setup, "tool": "T2", "spindle_rpm": 8000.0, "cutting_feed": 1000.0, "plunge_feed": 300.0,
               "kind": {"kind": "three_axis", "strategy": "chamfer2d", "edges": edges, "width": 1.0 + width, "tip_offset": 0.5,
                        "past_model": false}}),
    )["operation"]
        .as_str()
        .unwrap()
        .to_string();
    let toolpaths = setup_toolpaths(&mut s, &setup).unwrap();
    let (_, t) = toolpaths.iter().find(|(o, _)| *o == old).expect("the old chamfer's toolpath");
    let old_gouges = |check: &PartCheck| check.hits.iter().filter(|h| h.operation == old && h.kind == EventKind::Gouge).count();
    let check = check_with(&s, &setup, &[(old.clone(), t.clone())], &never, &fine).unwrap();
    assert_eq!(old_gouges(&check), 0, "{check:?}");
    let mut lower = (**t).clone();
    for m in &mut lower.moves {
        m.to[2] -= 0.002 * 25.4;
    }
    let check = check_with(&s, &setup, &[(old.clone(), Arc::new(lower))], &never, &fine).unwrap();
    assert!(old_gouges(&check) > 0, "{check:?}");
}

/// One long edge of a slot closed at one end, chamfered .005 in with the tip .05 in below: the
/// tool stops short of the end wall, whose own edge it nicked .0018 in (Fusion comparison part 9's
/// small hits at the ends of the picked edges, 2026-12-24).
#[test]
fn a_chamfer_ending_at_an_inside_corner_leaves_the_next_edge_sharp() {
    const INCH: f64 = 25.4;
    let mut s = crate::Session::default();
    run(&mut s, "solid.box", json!({"length": 60, "width": 40, "height": 20, "corner": [0, 0, 0], "operation": "new", "body_name": "Part"}));
    run(&mut s, "solid.box", json!({"length": 41, "width": 10, "height": 6, "corner": [-1, 15, 15], "operation": "cut", "targets": ["Part"]}));
    let mut mill = crate::cmd::manufacture_toolpath::tests::end_mill("T2");
    mill["number"] = json!(2);
    mill["kind"] = json!("chamfer_mill");
    mill["diameter"] = json!(0.25 * INCH);
    mill["shaft_diameter"] = json!(0.25 * INCH);
    mill["tip_angle"] = json!(std::f64::consts::FRAC_PI_2);
    run(&mut s, "cam.tools.add", json!({"tools": [mill]}));
    let around = json!({"op_number": 10, "part_bodies": ["Part"], "stock_around": {"side": 2.0, "top": 1.0, "bottom": 0.0}});
    let setup = run(&mut s, "cam.setup.create", around)["setup"].as_str().unwrap().to_string();
    let edge = {
        let st = s.world_state().unwrap();
        let b = st.body("Part").unwrap();
        let edges = b.body.edge_faces_and_points();
        let on = |p: &solidcraft_kernel_api::Vec3| (p.y - 15.0).abs() < 1e-6 && (p.z - 20.0).abs() < 1e-6;
        let i = edges.iter().position(|(_, pts)| pts.len() >= 2 && pts.iter().all(on)).expect("the slot's edge");
        crate::cmd::manufacture_toolpath::format_geometry_ref("Part", &solidcraft_doc::naming::edge_names(b)[i])
    };
    let kind =
        json!({"kind": "three_axis", "strategy": "chamfer2d", "edges": [edge], "width": 0.005 * INCH, "tip_offset": 0.05 * INCH, "open_chain": true});
    let feeds = json!({"setup": setup, "tool": "T2", "spindle_rpm": 8000.0, "cutting_feed": 1000.0, "plunge_feed": 300.0, "kind": kind});
    let op = run(&mut s, "cam.operation.create", feeds)["operation"].as_str().unwrap().to_string();
    let toolpaths = setup_toolpaths(&mut s, &setup).unwrap();
    let (_, t) = toolpaths.iter().find(|(o, _)| *o == op).expect("toolpath");
    let far = t.moves.iter().map(|m| m.to[0]).fold(f64::NEG_INFINITY, f64::max);
    assert!((far - (40.0 - 0.055 * INCH)).abs() < 1e-3, "{far}");
    let check = check_with(&s, &setup, &[(op.clone(), t.clone())], &never, &PartCheckOptions::default()).unwrap();
    assert!(check.hits.is_empty(), "{:?}", check.hits);
}
