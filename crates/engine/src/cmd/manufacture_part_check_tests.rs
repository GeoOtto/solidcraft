use std::sync::Arc;

use serde_json::json;
use solidcraft_cam_sim::EventKind;
use solidcraft_doc::manufacture::model::{
    Coolant, FindingKind, FixtureConfig, FixtureDef, FixtureKind, FixturePart, FixtureUse, Frame, ModelRef, MoveKind, Opening, OperationKind,
    PartRole, QuarterTurn, Strategy, Toolpath,
};
use solidcraft_kernel::FaceSurface;

use solidcraft_cam_sim::PartCheckOptions;

use super::{Around, FACET_SHARE, FacetSolid, Found, Obstacle, PartCheck, PartSolid, check_with, hearing, part_gouges};
use crate::cmd::manufacture_toolpath::setup_toolpaths;
use crate::cmd::manufacture_toolpath::tests::{add_op, end_mill, face_named, floor_face, hole_face, mv, passes, plate, run};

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
fn a_sharp_cutter_in_a_corner_radius_says_the_two_radii_and_a_cut_too_deep_does_not() {
    // SurfCAM row 18: a sharp end mill along a wall whose foot has a corner radius, here of 1 mm.
    let mut s = crate::Session::default();
    run(&mut s, "solid.box", json!({"length": 60, "width": 40, "height": 10, "body_name": "Part"}));
    run(&mut s, "solid.box", json!({"length": 60, "width": 10, "height": 10, "corner": [0, 30, 10], "operation": "join", "targets": ["Part"]}));
    run(&mut s, "solid.fillet", json!({"edges": [[30, 30, 10]], "radius": 1.0, "body": "Part"}));
    run(&mut s, "cam.tools.add", json!({"tools": [end_mill("T1")]}));
    let around = json!({"side": 2.0, "top": 1.0, "bottom": 0.0});
    let made = run(&mut s, "cam.setup.create", json!({"op_number": 10, "part_bodies": ["Part"], "stock_around": around}));
    let setup = made["setup"].as_str().unwrap().to_string();
    let op = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "face", "passes": passes(20.0, 10.0)}));
    let radius = s.doc.manufacture.tools[0].diameter / 2.0;
    let along = |z: f64| {
        let y = 30.0 - radius;
        let mut t = (*through_the_plate(&op, 0.0)).clone();
        t.moves = vec![mv(MoveKind::Rapid, [-10.0, y, 40.0]), mv(MoveKind::Rapid, [-10.0, y, z]), mv(MoveKind::Linear, [70.0, y, z])];
        let options = PartCheckOptions { pose_step: 2.0, ..PartCheckOptions::default() };
        let check = check_with(&s, &setup, &[(op.clone(), Arc::new(t))], &never, &options).unwrap();
        let gouges: Vec<_> = check.hits.into_iter().filter(|h| h.kind == EventKind::Gouge).collect();
        assert_eq!(gouges.len(), 1, "{gouges:?}");
        (gouges[0].depth, gouges[0].corners)
    };
    let (depth, corners) = along(10.0);
    assert!((depth - (2.0_f64.sqrt() - 1.0)).abs() < 0.02, "{depth}");
    let (part, tool) = corners.expect("the corner radius is why");
    assert!((part - 1.0).abs() < 1e-6 && tool == 0.0, "{part} {tool}");
    assert_eq!(along(9.0).1, None, "into the floor as well: that is not the corner radius");
}

#[test]
fn a_check_asked_again_answers_as_before_and_what_changed_is_checked_again() {
    let (mut s, setup) = plate();
    let floor = floor_face(&s);
    let op = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [floor], "passes": passes(20.0, 15.0)}));
    let through = through_the_plate(&op, 0.0);
    let first = coarse(&s, &setup, &[(op.clone(), through.clone())], &never);
    assert!(first.hits.iter().any(|h| h.kind == EventKind::Gouge), "{first:?}");
    // The same operation, toolpath and part: the kept answer, the same in every line.
    assert_eq!(coarse(&s, &setup, &[(op.clone(), through.clone())], &never), first);
    // An equal toolpath made again (not the same one) is the same question.
    assert_eq!(coarse(&s, &setup, &[(op.clone(), Arc::new((*through).clone()))], &never), first);
    // A toolpath that changed is checked again: the cut lifted clear of the plate gouges nothing.
    let lifted = Arc::new(Toolpath {
        moves: through
            .moves
            .iter()
            .map(|m| {
                let mut m = m.clone();
                m.to[2] += 40.0;
                m
            })
            .collect(),
        ..(*through).clone()
    });
    let clear = coarse(&s, &setup, &[(op.clone(), lifted)], &never);
    assert!(!clear.hits.iter().any(|h| h.kind == EventKind::Gouge), "{clear:?}");
    // The part made thinner (the plate's top taken down below the cut): checked again, clear.
    run(&mut s, "solid.box", json!({"length": 200, "width": 200, "height": 100, "corner": [-50, -50, 9], "operation": "cut", "targets": ["Part"]}));
    let thinner = coarse(&s, &setup, &[(op.clone(), through.clone())], &never);
    assert!(!thinner.hits.iter().any(|h| h.kind == EventKind::Gouge), "{thinner:?}");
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

/// The tool goes down 10 mm beside a clamp 30 high, its holder 15 out: the holder has to stay over
/// the clamp. Further off than the holder reaches, only the flutes' own length counts.
#[test]
fn the_shortest_stick_out_keeps_the_holder_over_a_fixture_beside_the_tool() {
    use solidcraft_doc::manufacture::model::{Holder, HolderSegment};
    let (mut s, setup) = plate();
    let floor = floor_face(&s);
    let op = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [floor], "passes": passes(20.0, 15.0)}));
    run(&mut s, "solid.box", json!({"length": 10, "width": 10, "height": 30, "corner": [-30, 15, 0], "operation": "new", "body_name": "Clamp"}));
    let segments = vec![HolderSegment { height: 40.0, lower_diameter: 30.0, upper_diameter: 30.0 }];
    let tool = &mut Arc::make_mut(&mut s.doc_mut().manufacture).tools[0];
    (tool.flute_length, tool.shoulder_length, tool.body_length) = (12.0, 12.0, 60.0);
    tool.holder = Some(Holder { description: "h".into(), product_id: None, segments });
    let beside = |x: f64| {
        let moves = [80.0, 5.0, 80.0].map(|z| mv(MoveKind::Rapid, [x, 20.0, z])).to_vec();
        Arc::new(Toolpath { moves, ..(*through_the_plate(&op, 0.0)).clone() })
    };
    // Asked with the stock's answer: the flutes' own 12 mm is 48 steps of .254.
    let least = 48.0 * 0.254;
    let options = PartCheckOptions { resolution: 0.5, pose_step: 2.0, tolerance: 0.05, ..PartCheckOptions::default() };
    let ask = |s: &crate::Session, t: &Arc<Toolpath>, stock: Option<&[(String, Found)]>| {
        super::check_inner(s, &setup, &[(op.clone(), t.clone())], &never, &|_| {}, &options, stock).unwrap()
    };
    let told_of = |s: &crate::Session, t: &Arc<Toolpath>, from: f64| {
        let check = ask(s, t, Some(&[(op.clone(), Found { shortest: Some(from), hits: false })]));
        let [(id, around)] = &check.stick_outs[..] else { panic!("{:?}", check.stick_outs) };
        assert_eq!(*id, op);
        *around
    };
    let told = |s: &crate::Session, x: f64, from: f64| told_of(s, &beside(x), from);
    // No fixture: they are not asked.
    assert_eq!(told(&s, -40.0, least), Around::default());
    run(&mut s, "cam.setup.update", json!({"setup": setup, "fixture_bodies": ["Clamp"]}));
    // Not asked for (Post): nothing worked out.
    assert!(coarse(&s, &setup, &[(op.clone(), beside(-40.0))], &never).stick_outs.is_empty());
    // 25 up over the tip at 5, and .508 more: 25.654 in steps of .254 (101), within the coarse look.
    let near = told(&s, -40.0, least);
    assert!(near.fixtures && !near.hits && near.shortest.is_some_and(|x| (x - 25.654).abs() < 0.3), "{near:?}");
    // Further off than the holder reaches the stock's own answer stands, and where the stock needs more.
    assert!(told(&s, -60.0, least).shortest.is_some_and(|x| (x - least).abs() < 1e-9));
    assert!(told(&s, -40.0, 120.0 * 0.254).shortest.is_some_and(|x| (x - 120.0 * 0.254).abs() < 1e-9));
    // Asked again it is kept, and says the same.
    assert_eq!(told(&s, -40.0, least), near);
    // The same tool and clamp lying along X, away from the plate: the same answer, asked at once or
    // of a check that was kept without it.
    run(&mut s, "solid.box", json!({"length": 30, "width": 10, "height": 10, "corner": [0, -300, 0], "operation": "new", "body_name": "Lying"}));
    run(&mut s, "cam.setup.update", json!({"setup": setup, "fixture_bodies": ["Lying"]}));
    let lying = |up: f64| {
        let moves = [up, 5.0, up].map(|z| mv(MoveKind::Rapid, [0.0, 0.0, z])).to_vec();
        let work_plane = Some(([0.0, -310.0, 5.0], [0.0, 1.0, 0.0], [1.0, 0.0, 0.0]));
        Arc::new(Toolpath { moves, work_plane, ..(*through_the_plate(&op, 0.0)).clone() })
    };
    assert_eq!(told_of(&s, &lying(80.0), least), near);
    assert!(ask(&s, &lying(90.0), None).stick_outs.is_empty());
    assert_eq!(told_of(&s, &lying(90.0), least), near);
    // A clamp that is gone from the design can't be looked at: no length, beside one that can.
    Arc::make_mut(&mut s.doc_mut().manufacture).setups[0].fixture_bodies.push("Gone".into());
    assert_eq!(told_of(&s, &lying(80.0), least), Around { shortest: None, ..near });
    run(&mut s, "cam.setup.update", json!({"setup": setup, "fixture_bodies": ["Clamp"]}));
    // Sticking out 20 it hits the clamp, and needs as much.
    let tool = &mut Arc::make_mut(&mut s.doc_mut().manufacture).tools[0];
    tool.body_length = 20.0;
    let hit = told(&s, -40.0, least);
    assert!(hit.hits && !hit.part && hit.shortest == near.shortest, "{hit:?}");
}

/// The holder comes down on the part where no stock stands round it: the stock check has nothing
/// against a tool shorter than now, and no length is given.
#[test]
fn no_stick_out_is_given_where_the_holder_meets_the_part_outside_the_stock() {
    use super::super::manufacture_stick_out::shown;
    use solidcraft_doc::manufacture::model::{Holder, HolderSegment};
    let (mut s, setup) = plate();
    let floor = floor_face(&s);
    let op = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [floor], "passes": passes(20.0, 15.0)}));
    let segments = vec![HolderSegment { height: 40.0, lower_diameter: 30.0, upper_diameter: 30.0 }];
    let tool = &mut Arc::make_mut(&mut s.doc_mut().manufacture).tools[0];
    (tool.flute_length, tool.shoulder_length, tool.body_length) = (12.0, 12.0, 15.0);
    tool.holder = Some(Holder { description: "h".into(), product_id: None, segments });
    let tool = tool.clone();
    // 10 off the plate's side, the holder 15 round it: down beside it, below its top.
    let moves = [80.0, -5.0, 80.0].map(|z| mv(MoveKind::Rapid, [-10.0, 20.0, z])).to_vec();
    let down = Arc::new(Toolpath { moves, ..(*through_the_plate(&op, 0.0)).clone() });
    let options = PartCheckOptions { resolution: 0.5, pose_step: 2.0, tolerance: 0.05, ..PartCheckOptions::default() };
    let clear = Found { shortest: Some(48.0 * 0.254), hits: false };
    let check = super::check_inner(&s, &setup, &[(op.clone(), down)], &never, &|_| {}, &options, Some(&[(op.clone(), clear)])).unwrap();
    let [(_, around)] = &check.stick_outs[..] else { panic!("{:?}", check.stick_outs) };
    let around = *around;
    assert!(around.part && !around.hits, "{around:?}");
    let told = shown(&op, &tool, clear, around);
    assert!(told.too_short && told.shortest.is_none() && told.now == 15.0, "{told:?}");
    // A hair more for the clearance, with nothing met in the stock, says nothing of the part either.
    let hair = Found { shortest: Some(15.24), hits: false };
    assert!(shown(&op, &tool, hair, around).shortest.is_none());
    // The stock round the part met too: what it needs is the answer, where that is longer than now.
    let met = |shortest: f64| Found { shortest: Some(shortest), hits: true };
    assert_eq!(shown(&op, &tool, met(20.32), around).shortest, Some(20.32));
    assert!(shown(&op, &tool, met(12.7), around).shortest.is_none());
    // A fixture met needs its own answer longer than now, whatever the stock's is.
    let fixture = |shortest: Option<f64>| Around { part: false, hits: true, fixtures: true, shortest };
    assert_eq!(shown(&op, &tool, clear, fixture(Some(25.4))).shortest, Some(25.4));
    assert!(shown(&op, &tool, clear, fixture(None)).shortest.is_none());
}

/// George, 2026-12-24: the machine "needs to be part of" the checks. The tool goes down 30 mm beside
/// a clamp 30 high: clear of it, and with the VF-2SS picked its spindle is not.
#[test]
fn the_machines_spindle_in_a_fixture_is_said_as_the_spindle() {
    use solidcraft_cam_sim::{Cutter, SpindleRing, ToolPart};
    let (mut s, setup) = plate();
    let floor = floor_face(&s);
    let op = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [floor], "passes": passes(20.0, 15.0)}));
    run(&mut s, "solid.box", json!({"length": 10, "width": 10, "height": 30, "corner": [-30, 15, 0], "operation": "new", "body_name": "Clamp"}));
    run(&mut s, "cam.setup.update", json!({"setup": setup, "fixture_bodies": ["Clamp"]}));
    use solidcraft_doc::manufacture::model::{BodyRole, BodyShape, Holder, HolderSegment, Primitive};
    let segments = vec![HolderSegment { height: 10.0, lower_diameter: 12.0, upper_diameter: 12.0 }];
    std::sync::Arc::make_mut(&mut s.doc_mut().manufacture).tools[0].holder = Some(Holder { description: "h".into(), product_id: None, segments });
    let tool = s.doc.manufacture.tools[0].clone();
    // The spindle's face 10 mm under the clamp's top.
    let low = 20.0 - Cutter::from_tool(&tool).unwrap().length();
    let t = Arc::new(Toolpath {
        moves: vec![mv(MoveKind::Rapid, [-60.0, 20.0, 80.0]), mv(MoveKind::Rapid, [-60.0, 20.0, low]), mv(MoveKind::Rapid, [-60.0, 20.0, 80.0])],
        ..(*through_the_plate(&op, 0.0)).clone()
    });
    let on_fixture = |s: &crate::Session| {
        let check = coarse(s, &setup, &[(op.clone(), t.clone())], &never);
        check.hits.into_iter().filter(|h| matches!(h.kind, EventKind::FixtureCollision { .. })).collect::<Vec<_>>()
    };
    assert!(on_fixture(&s).is_empty(), "with no machine there is no spindle, and the tool is clear");
    // But the clamp stands higher than a spindle would come: said once, and not where it stays over it.
    let none_said = |s: &crate::Session, z: f64| {
        let moves = [80.0, z, 80.0].map(|z| mv(MoveKind::Rapid, [-60.0, 20.0, z])).to_vec();
        coarse(s, &setup, &[(op.clone(), Arc::new(Toolpath { moves, ..(*t).clone() }))], &never).spindle_low
    };
    assert_eq!((none_said(&s, low), none_said(&s, low + 11.0)), (vec![op.clone()], Vec::new()));
    let vf2 = solidcraft_cam_kinematics::vf_2ss();
    let m = std::sync::Arc::make_mut(&mut s.doc_mut().manufacture);
    m.setups[0].machine = Some(vf2.id.clone());
    m.machines.push(vf2);
    let hits = on_fixture(&s);
    assert!(none_said(&s, low).is_empty());
    assert!(hits.iter().any(|h| h.move_index == 1), "{hits:?}");
    assert!(hits.iter().all(|h| h.kind == EventKind::FixtureCollision { part: ToolPart::Spindle } && h.depth > 1.0), "{hits:?}");
    // A square head, 30 out each way (sizes made up), 25 mm off the clamp's side: it runs over it. 40
    // off, only a corner may, if the head is turned that way: said, not counted as a hit.
    let square = BodyShape::Primitives { shapes: vec![Primitive::Box { min: [-30.0, -30.0, 0.0], max: [30.0, 30.0, 200.0] }] };
    let models = &mut std::sync::Arc::make_mut(&mut s.doc_mut().manufacture).machines[0].models;
    models.retain(|b| b.role == BodyRole::SpindleNose);
    models[0].shape = square;
    let at = |x: f64| {
        let moves = [80.0, low, 80.0].map(|z| mv(MoveKind::Rapid, [x, 20.0, z])).to_vec();
        coarse(&s, &setup, &[(op.clone(), Arc::new(Toolpath { moves, ..(*through_the_plate(&op, 0.0)).clone() }))], &never)
    };
    let of_spindle = |c: &PartCheck| c.hits.iter().any(|h| h.kind == EventKind::FixtureCollision { part: ToolPart::Spindle });
    let (over, corner, off) = (at(-55.0), at(-70.0), at(-80.0));
    let said = |c: &PartCheck| c.partly.iter().any(|(_, why)| why.contains("corner"));
    assert!(of_spindle(&over) && !said(&over), "{over:?}");
    assert!(!of_spindle(&corner) && said(&corner), "{corner:?}");
    assert!(!of_spindle(&off) && !said(&off), "{off:?}");
    // With no holder how low the spindle comes isn't known: said, not measured.
    std::sync::Arc::make_mut(&mut s.doc_mut().manufacture).tools[0].holder = None;
    let check = coarse(&s, &setup, &[(op.clone(), t.clone())], &never);
    assert!(!check.hits.iter().any(|h| matches!(h.kind, EventKind::FixtureCollision { .. })), "{check:?}");
    assert!(check.partly.iter().any(|(_, why)| why.contains("no holder")), "{check:?}");
    // The spindle over the tool, as wide as each ring at its height, and next to nothing between two.
    let rings = [SpindleRing { from: 0.0, to: 10.0, radius: 30.0 }, SpindleRing { from: 20.0, to: 50.0, radius: 60.0 }];
    let over = crate::cmd::manufacture_stock_check::with_spindle(&tool, &rings);
    let heights: Vec<(f64, f64)> = over.holder.unwrap().segments.iter().map(|x| (x.height, x.lower_diameter)).collect();
    assert_eq!(heights[heights.len() - 3..], [(10.0, 60.0), (10.0, 0.02), (30.0, 120.0)]);
}

/// The same beside a vise of the library, 90 high: a spindle that comes 10 under its top is in it, one
/// that stays 5 over it is not, and nor is one looked for.
#[test]
fn the_machines_spindle_in_a_library_vise_is_said_only_where_it_comes_down_to_it() {
    use super::super::manufacture_fixture_solids::tests::{folder, plain, vise, write_vise};
    use solidcraft_cam_sim::{Cutter, ToolPart};
    use solidcraft_doc::manufacture::model::{Holder, HolderSegment};
    let dir = folder();
    let def = vise(&write_vise(dir.path()));
    let (mut s, setup) = plate();
    let floor = floor_face(&s);
    let op = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [floor], "passes": passes(20.0, 15.0)}));
    s.cam_fixture_folder = Some(dir.path().to_string_lossy().into_owned());
    let m = std::sync::Arc::make_mut(&mut s.doc_mut().manufacture);
    let segments = vec![HolderSegment { height: 10.0, lower_diameter: 12.0, upper_diameter: 12.0 }];
    m.tools[0].holder = Some(Holder { description: "h".into(), product_id: None, segments });
    let length = Cutter::from_tool(&m.tools[0]).unwrap().length();
    let at = Some(Frame::IDENTITY);
    m.setups[0].workholding = vec![FixtureUse {
        id: String::new(),
        def,
        config: plain(),
        at,
        offset: None,
        idle: false,
        group: None,
        joined: None, joint: None,
        piece: None,
        jaws: None,
    }];
    let checked = |s: &crate::Session, face: f64| {
        let moves = [200.0, face - length, 200.0].map(|z| mv(MoveKind::Rapid, [-90.0, 20.0, z])).to_vec();
        let check = coarse(s, &setup, &[(op.clone(), Arc::new(Toolpath { moves, ..(*through_the_plate(&op, 0.0)).clone() }))], &never);
        let hits: Vec<_> =
            check.hits.iter().filter(|h| matches!(h.kind, EventKind::FixtureCollision { .. })).map(|h| (h.move_index, h.kind)).collect();
        (hits, check.spindle_low)
    };
    // No machine: only that a spindle would come down to it.
    assert_eq!((checked(&s, 80.0), checked(&s, 95.0)), ((vec![], vec![op.clone()]), (vec![], vec![])));
    let vf2 = solidcraft_cam_kinematics::vf_2ss();
    let m = std::sync::Arc::make_mut(&mut s.doc_mut().manufacture);
    m.setups[0].machine = Some(vf2.id.clone());
    m.machines.push(vf2);
    let (hits, _) = checked(&s, 80.0);
    assert!(hits.contains(&(1, EventKind::FixtureCollision { part: ToolPart::Spindle })), "{hits:?}");
    assert_eq!(checked(&s, 95.0), (vec![], vec![]));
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
fn a_3d_operation_may_dip_into_the_part_by_its_own_tolerance() {
    let (mut s, setup) = plate();
    // The same 0.5 mm into the wall, from a 3D operation allowed 0.6 mm off the part (its
    // chords may sag that far into a curved face) and from one allowed 0.3 mm.
    let mut add = |tolerance: f64| {
        add_op(
            &mut s,
            &setup,
            json!({"kind": "three_axis", "strategy": "parallel3d", "faces": [], "passes": passes(20.0, 15.0), "angle": 0.0, "tolerance": tolerance}),
        )
    };
    let loose = add(0.6);
    let tight = add(0.3);
    let (si, oi) = s.doc.manufacture.find_operation(&loose).unwrap();
    assert_eq!(super::path_tolerance(&s.doc.manufacture.setups[si].operations[oi]), 0.6);
    let fine = PartCheckOptions { resolution: 0.1, tolerance: 0.05, pose_step: 2.0, ..PartCheckOptions::default() };
    let check = check_with(&s, &setup, &[(loose.clone(), into_the_wall(&loose)), (tight.clone(), into_the_wall(&tight))], &never, &fine).unwrap();
    assert!(!check.hits.iter().any(|h| h.operation == loose), "{check:?}");
    assert!(check.hits.iter().any(|h| h.operation == tight && h.kind == EventKind::Gouge && h.move_index == 3), "{check:?}");
}

#[test]
fn a_part_body_not_in_the_design_is_said_and_none_left_is_unchecked() {
    let (mut s, setup) = plate();
    let floor = floor_face(&s);
    let op = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [floor], "passes": passes(20.0, 15.0)}));
    run(&mut s, "solid.box", json!({"length": 10, "width": 10, "height": 10, "corner": [100, 0, 0], "operation": "new", "body_name": "Lug"}));
    run(&mut s, "cam.setup.update", json!({"setup": setup, "part_bodies": ["Part", "Lug"]}));
    // A design saved with a body since gone; a body renamed is followed.
    let i = s.doc.manufacture.setups.iter().position(|x| x.id == setup).unwrap();
    Arc::make_mut(&mut s.doc_mut().manufacture).setups[i].part_bodies[1] = "Lug 2".to_string();
    let paths = [(op.clone(), through_the_plate(&op, 0.0))];
    // Still checked against the plate, and the lost body named.
    let check = coarse(&s, &setup, &paths, &never);
    assert!(check.hits.iter().any(|h| h.kind == EventKind::Gouge), "{check:?}");
    assert!(check.partly.iter().any(|(o, why)| *o == op && why.contains("Lug 2")), "{check:?}");
    // With no part body left, nothing reads as clear.
    Arc::make_mut(&mut s.doc_mut().manufacture).setups[i].part_bodies = vec!["Part 2".to_string()];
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
        nickname: None,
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
        cut: None,
        reversed: None,
    };
    let i = s.doc.manufacture.setups.iter().position(|x| x.id == setup).unwrap();
    std::sync::Arc::make_mut(&mut s.doc_mut().manufacture).setups[i].workholding.push(FixtureUse { id: String::new(), def, config, at: Some(Frame::IDENTITY), offset: None, idle: false, group: None, joined: None, joint: None, piece: None, jaws: None });
    // Placed on the table (it has no seat), so what stops the check is the missing folder.
    let check = coarse(&s, &setup, &[(op.clone(), through_the_plate(&op, 0.0))], &never);
    // No library folder: the vise can't be read, which is said (never taken as clear).
    assert!(check.partly.iter().any(|(o, why)| *o == op && why.contains("could not be read") && why.contains("no fixture library folder")), "{check:?}");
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

/// Engraving and scribing mark the part on purpose to their depth: their flutes are taken in by
/// it (a shop part, 2026-12-22: a small ball engraving read as cutting the part).
#[test]
fn an_engraving_and_a_scribe_may_cut_the_part_to_their_depth() {
    use solidcraft_doc::manufacture::model::{Engrave, EngraveContent, OperationKind, Strategy};
    let (mut s, setup) = plate();
    let floor = floor_face(&s);
    let op = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [floor], "passes": passes(20.0, 15.0)}));
    let (si, oi) = s.doc.manufacture.find_operation(&op).unwrap();
    let mut engraving = s.doc.manufacture.setups[si].operations[oi].clone();
    engraving.kind = OperationKind::ThreeAxis(Strategy::Engrave(Engrave {
        content: EngraveContent::Text { text: "A".into() },
        start: [0.0, 0.0],
        top: 0.0,
        face: None,
        height: 3.0,
        depth: 0.127,
        angle: 0.0,
        clearance: 2.54,
        sharp_corners: false,
    }));
    assert_eq!(super::stock_to_leave(&engraving), (-0.127, -0.127));
    let mut scribe = engraving.clone();
    let heights = serde_json::from_value(passes(20.0, 15.0)).unwrap();
    scribe.kind = OperationKind::ThreeAxis(Strategy::Scribe { curves: vec!["Import1::a".into()], depth: 0.05, passes: heights });
    assert_eq!(super::stock_to_leave(&scribe), (-0.05, -0.05));
    // A depth that can't be read is no allowance at all.
    if let OperationKind::ThreeAxis(Strategy::Engrave(e)) = &mut engraving.kind {
        e.depth = f64::NAN;
    }
    assert_eq!(super::stock_to_leave(&engraving), (-0.0, -0.0));
}

/// A 3D operation whose `Cut` group (on faces the cut below never touches) leaves `group` mm
/// where the operation leaves `op_stock`.
fn with_a_cut_group(s: &mut crate::Session, setup: &str, op_stock: f64, group: f64) -> String {
    let mut p = passes(20.0, 15.0);
    p["radial_stock_to_leave"] = json!(op_stock);
    p["axial_stock_to_leave"] = json!(op_stock);
    let op = add_op(
        s,
        setup,
        json!({"kind": "three_axis", "strategy": "parallel3d", "faces": [], "passes": p, "angle": 0.0,
            "surfaces": [{"faces": ["Part::elsewhere"], "role": {"role": "cut", "radial_stock_to_leave": 0.0, "axial_stock_to_leave": 0.0}}]}),
    );
    // The doc refuses a negative group stock, so set it here, as a newer file could.
    let (si, oi) = s.doc.manufacture.find_operation(&op).unwrap();
    let m = std::sync::Arc::make_mut(&mut s.doc_mut().manufacture);
    if let solidcraft_doc::manufacture::model::OperationKind::ThreeAxis(solidcraft_doc::manufacture::model::Strategy::Parallel3d {
        surfaces, ..
    }) = &mut m.setups[si].operations[oi].kind
    {
        surfaces[0].role = solidcraft_doc::manufacture::model::SurfaceRole::Cut { radial_stock_to_leave: group, axial_stock_to_leave: group };
    }
    op
}

#[test]
fn a_cut_group_lowers_the_stock_but_never_below_zero_or_the_operations() {
    let (mut s, setup) = plate();
    let read = |s: &crate::Session, op: &str| {
        let (si, oi) = s.doc.manufacture.find_operation(op).unwrap();
        super::stock_to_leave(&s.doc.manufacture.setups[si].operations[oi])
    };
    let lower = with_a_cut_group(&mut s, &setup, 1.0, 0.2);
    assert_eq!(read(&s, &lower), (0.2, 0.2));
    let under = with_a_cut_group(&mut s, &setup, 0.0, -0.05);
    assert_eq!(read(&s, &under), (0.0, 0.0), "a group under size must not hide a gouge elsewhere");
    let both_under = with_a_cut_group(&mut s, &setup, -0.04, -0.5);
    assert_eq!(read(&s, &both_under), (-0.04, -0.04), "the operation's own negative stock is kept");
}

#[test]
fn a_gouge_beside_a_group_cut_under_size_is_still_found() {
    let (mut s, setup) = plate();
    // The 0.04 mm case scaled up for a debug build's search (a depth past tolerance + resolution
    // is always found): op 0, group -1.0, the cut 0.5 mm into the plate's front wall.
    let op = with_a_cut_group(&mut s, &setup, 0.0, -1.0);
    let fine = PartCheckOptions { resolution: 0.1, tolerance: 0.05, pose_step: 2.0, ..PartCheckOptions::default() };
    let check = check_with(&s, &setup, &[(op.clone(), into_the_wall(&op))], &never, &fine).unwrap();
    assert!(check.hits.iter().any(|h| h.operation == op && h.kind == EventKind::Gouge && h.move_index == 3), "{check:?}");
}

/// A chamfer cut at its own low height (George, 2026-12-07: each picked loop at its own Z) is
/// still checked where it runs: an edge of the pocket's floor, 5 below the top, chamfered with a
/// 10 mm chamfer mill puts the tool's body in the pocket's walls, and the check says so (Verify
/// Vera's condition on the per-loop heights).
#[test]
fn a_chamfer_low_in_a_pocket_whose_tool_meets_the_walls_is_found() {
    let (mut s, setup) = plate();
    let mut mill = end_mill("T2");
    mill["number"] = json!(2);
    mill["kind"] = json!("chamfer_mill");
    mill["tip_angle"] = json!(std::f64::consts::FRAC_PI_2);
    run(&mut s, "cam.tools.add", json!({"tools": [mill]}));
    let floor_edge = {
        let st = s.world_state().unwrap();
        let b = st.body("Part").unwrap();
        let names = solidcraft_doc::naming::edge_names(b);
        let edges = b.body.edge_faces_and_points();
        let i = edges
            .iter()
            .position(|(_, pts)| pts.len() >= 2 && pts.iter().all(|p| (p.z - 15.0).abs() < 1e-9 && (p.y - 10.0).abs() < 1e-9))
            .expect("edge");
        crate::cmd::manufacture_toolpath::format_geometry_ref("Part", &names[i])
    };
    let op = run(
        &mut s,
        "cam.operation.create",
        json!({"setup": setup, "tool": "T2", "spindle_rpm": 8000.0, "cutting_feed": 1000.0, "plunge_feed": 300.0,
               "kind": {"kind": "three_axis", "strategy": "chamfer2d", "edges": [floor_edge], "width": 0.5, "tip_offset": 0.5}}),
    )["operation"]
        .as_str()
        .unwrap()
        .to_string();
    // Generate keeps the tool out of the wall over the edge: nothing is cut, and it says so.
    let toolpaths = setup_toolpaths(&mut s, &setup).unwrap();
    let (_, made) = toolpaths.iter().find(|(o, _)| *o == op).expect("the chamfer's toolpath");
    assert!(!made.moves.iter().any(|m| matches!(m.kind, MoveKind::Linear | MoveKind::Arc { .. })), "{made:?}");
    assert!(made.findings.iter().any(|f| matches!(f.kind, FindingKind::PartBlocked { .. })), "{:?}", made.findings);
    // The check doesn't lean on that. The same operation with a cut written by hand (as an edited
    // or imported one can have): the tip just over the floor, the axis 3 off the wall at y = 10,
    // so the 90 degree cone is in the wall from 3 over the tip up.
    let by_hand = Arc::new(Toolpath {
        operation: op.clone(),
        tool: "T2".into(),
        spindle_rpm: 8000.0,
        coolant: Coolant::Off,
        work_plane: None,
        moves: vec![
            mv(MoveKind::Rapid, [20.0, 20.0, 40.0]),
            mv(MoveKind::Linear, [20.0, 20.0, 15.1]),
            mv(MoveKind::Linear, [20.0, 13.0, 15.1]),
        ],
        findings: Vec::new(),
        control_profile: None,
    });
    let check = coarse(&s, &setup, &[(op.clone(), by_hand)], &never);
    let hits: Vec<_> =
        check.hits.iter().filter(|h| h.operation == op && matches!(h.kind, EventKind::Gouge | EventKind::PartCollision { .. })).collect();
    assert!(!hits.is_empty(), "{check:?}");
    // In the pocket (x 10 to 30, y 10 to 30), at or under its top.
    for h in hits {
        assert!((5.0..=35.0).contains(&h.at.x) && (5.0..=35.0).contains(&h.at.y) && h.at.z <= 20.0 + 1e-6, "{h:?}");
    }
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
    su.workholding.push(FixtureUse { id: "vise-2".into(), def: def.clone(), config: plain.clone(), at: None, offset: None, idle: false, group: None, joined: None, joint: None, piece: None, jaws: None });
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

/// The places the part can't tell the side of are one line, with how many and how deep at most.
#[test]
fn places_in_doubt_are_one_line_with_the_most_it_could_be() {
    let deepest = solidcraft_cam_sim::SimEvent {
        move_index: 11,
        kind: EventKind::Gouge,
        depth: 0.0635,
        at: [0.0; 3],
        within_erosion: false,
        in_cut_skin: false,
        in_earlier_cut_skin: false,
        went_in: false,
        aside: None,
    };
    let line = |places| super::unsure_words(&solidcraft_cam_sim::Unsure { places, deepest }, solidcraft_cam_sheet::DisplayUnits::Inches.into());
    assert_eq!(line(3), "it couldn't be checked closer than 0.0025 in on 3 moves, the most on move 12");
    assert_eq!(line(1), "it couldn't be checked closer than 0.0025 in on 1 move, the most on move 12");
}

#[test]
fn a_3d_operation_made_against_the_part_has_its_flutes_left_out_unless_every_one_is_asked() {
    // George, 2026-12-10: "We don't have to gouge check if we never gouge". A 3D strategy drops
    // the tool on the part itself; its flutes on feed moves are not checked again by default.
    let (mut s, setup) = plate();
    let op = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "parallel3d", "faces": [], "passes": passes(20.0, 15.0), "angle": 0.0, "tolerance": 0.01}));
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
    // The shank and holder are left out too only where the strategy proves the whole tool
    // against the part as it makes the toolpath (Vera, 2026-12-20: keyed per strategy): Parallel
    // and Steep and Shallow (and 3D Contour, its steep side) run `cam_surface::verify` on every
    // move; 3D Adaptive does not.
    assert!(super::proves_whole_tool(&edited));
    edited.edits[0].on = true;
    assert!(!super::proves_whole_tool(&edited));
    let found = |s: &crate::Session, id: &str| {
        let (si, oi) = s.doc.manufacture.find_operation(id).unwrap();
        s.doc.manufacture.setups[si].operations[oi].clone()
    };
    let steep = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "steep_shallow3d", "faces": [], "passes": passes(20.0, 15.0), "slope": 0.5}));
    assert!(super::proves_whole_tool(&found(&s, &steep)));
    let contour = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "contour3d", "faces": [], "passes": passes(20.0, 15.0)}));
    assert!(super::proves_whole_tool(&found(&s, &contour)));
    let adaptive = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "adaptive3d", "faces": [], "optimal_load": 2.0, "tolerance": 0.1, "passes": passes(20.0, 15.0)}));
    let adaptive = found(&s, &adaptive);
    assert!(super::made_against_the_part(&adaptive) && !super::proves_whole_tool(&adaptive));
    assert!(!super::proves_whole_tool(&found(&s, &pocket)));
}

/// A toolpath made from a body in place of the part never looked at the part, so its cuts are checked
/// against it: a lower body leads the tool into the part, and that is red. The same body beside the
/// part keeps the tool off both, and its cuts are not asked again.
#[test]
fn a_toolpath_on_a_body_in_place_of_the_part_is_checked_against_the_part() {
    let mut s = crate::Session::default();
    for (name, height) in [("Part", 10), ("Low", 6)] {
        run(&mut s, "solid.box", json!({"length": 60, "width": 40, "height": height, "corner": [0, 0, 0], "operation": "new", "body_name": name}));
    }
    run(&mut s, "cam.tools.add", json!({"tools": [end_mill("T1")]}));
    let stock = json!({"kind": "box", "min": [0, 0, 0], "max": [60, 40, 12]});
    let made = run(&mut s, "cam.setup.create", json!({"op_number": 10, "part_bodies": ["Part"], "stock": stock}));
    let setup = made["setup"].as_str().unwrap().to_string();
    let op = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "parallel3d", "faces": [], "passes": passes(12.0, 0.0), "angle": 0.0}));
    let mut check = |in_place: bool| {
        run(&mut s, "cam.operation.update", json!({"operation": op, "model": {"set": {"bodies": ["Low"], "in_place": in_place}}}));
        let paths = setup_toolpaths(&mut s, &setup).unwrap();
        let lowest = paths[0].1.moves.iter().filter(|m| m.kind == MoveKind::Linear).map(|m| m.to[2]).fold(f64::INFINITY, f64::min);
        (lowest, super::part_gouges_watched(&s, &setup, &paths, &never, &|_| {}, false).unwrap())
    };
    let (lowest, instead) = check(true);
    assert!(lowest < 6.1, "{lowest}");
    assert!(instead.hits.iter().any(|h| h.operation == op && h.kind == EventKind::Gouge), "{instead:?}");
    assert!(instead.made_against_part.is_empty(), "{instead:?}");
    let (lowest, beside) = check(false);
    assert!(lowest > 9.9, "{lowest}");
    assert!(beside.hits.is_empty(), "{beside:?}");
    assert_eq!(beside.made_against_part, vec![op.clone()]);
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

/// A chamfer's way off wider than the slot beside its edge went into the metal across it, as high as the
/// edge and not picked (Verify Vera, 2026-12-25). It keeps off that now, as with no leads.
#[test]
fn a_chamfers_way_off_keeps_off_metal_across_the_slot_beside_its_edge() {
    let (mut s, setup) = plate();
    // A slot along the front, its near side ending 10 short of the far one.
    for (size, corner) in [([60.0, 2.5, 5.0], [0.0, 5.0, 15.0]), ([10.0, 5.0, 20.0], [50.0, 0.0, 0.0])] {
        run(
            &mut s,
            "solid.box",
            json!({"length": size[0], "width": size[1], "height": size[2], "corner": corner, "operation": "cut", "targets": ["Part"]}),
        );
    }
    let mut mill = end_mill("T2");
    mill["number"] = json!(2);
    mill["kind"] = json!("chamfer_mill");
    mill["tip_angle"] = json!(std::f64::consts::FRAC_PI_2);
    run(&mut s, "cam.tools.add", json!({"tools": [mill]}));
    let near = {
        let st = s.world_state().unwrap();
        let b = st.body("Part").unwrap();
        let names = solidcraft_doc::naming::edge_names(b);
        let edges = b.body.edge_faces_and_points();
        let on = |pts: &[solidcraft_kernel_api::record::Vec3]| pts.len() >= 2 && pts.iter().all(|p| (p.z - 20.0).abs() < 1e-9 && (p.y - 5.0).abs() < 1e-9);
        crate::cmd::manufacture_toolpath::format_geometry_ref("Part", &names[edges.iter().position(|(_, pts)| on(pts)).unwrap()])
    };
    for leads in [json!(null), json!({"radius": 2.5, "sweep": std::f64::consts::FRAC_PI_2, "straight": 1.0, "lead_out": true})] {
        let kind = json!({"kind": "three_axis", "strategy": "chamfer2d", "edges": [near], "width": 0.75, "tip_offset": 0.5, "open_chain": true, "leads": leads});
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
        assert!(t.moves.iter().any(|m| matches!(m.kind, MoveKind::Linear)), "{:?}", t.findings);
        let check = coarse(&s, &setup, &[(op.clone(), t.clone())], &never);
        assert!(!check.hits.iter().any(|h| h.operation == op && h.kind == EventKind::Gouge), "{leads}: {check:?} {:?}", t.moves);
    }
}

/// A 2D chamfer on sharp edges cuts the corner off on purpose (the coordinator, 2026-12-22,
/// a shop part: chamfers read as gouges): it is checked against the part less the
/// chamfer asked for, so the chamfer is clear while the same toolpath 1 mm lower is a gouge.
#[test]
fn a_chamfer_on_sharp_edges_is_no_gouge_but_one_cut_deeper_is() {
    let (mut s, setup) = plate();
    let mut mill = crate::cmd::manufacture_toolpath::tests::end_mill("T2");
    mill["number"] = json!(2);
    mill["kind"] = json!("chamfer_mill");
    mill["tip_angle"] = json!(std::f64::consts::FRAC_PI_2);
    let mut blunt = mill.clone();
    run(&mut s, "cam.tools.add", json!({"tools": [mill]}));
    // The plate's four top outside edges and the hole's top edge, all at Z20.
    let edges: Vec<String> = {
        let st = s.world_state().unwrap();
        let b = st.body("Part").unwrap();
        let names = solidcraft_doc::naming::edge_names(b);
        let outside = |x: f64, y: f64| x.abs() < 1e-9 || (x - 60.0).abs() < 1e-9 || y.abs() < 1e-9 || (y - 40.0).abs() < 1e-9;
        let rim = |x: f64, y: f64| (((x - 45.0).powi(2) + (y - 20.0).powi(2)).sqrt() - 3.0).abs() < 1e-6;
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
    // The same moves 1 mm lower: past the chamfer asked for, round every edge.
    let mut lower = (**t).clone();
    for m in &mut lower.moves {
        m.to[2] -= 1.0;
    }
    let check = coarse(&s, &setup, &[(op.clone(), Arc::new(lower))], &never);
    assert!(gouges(&check) > 0, "{check:?}");
    // The same mill with a 0.020 in flat at its tip: its own toolpath is no gouge, and the sharp
    // one's, half the flat nearer the edges, is (2D Chamfer left the flat out until 2026-12-25).
    blunt["id"] = json!("T3");
    blunt["number"] = json!(3);
    blunt["tip_diameter"] = json!(0.508);
    run(&mut s, "cam.tools.add", json!({"tools": [blunt]}));
    let flat = run(
        &mut s,
        "cam.operation.create",
        json!({"setup": setup, "tool": "T3", "spindle_rpm": 8000.0, "cutting_feed": 1000.0, "plunge_feed": 300.0,
               "kind": {"kind": "three_axis", "strategy": "chamfer2d", "edges": edges, "width": 2.0, "tip_offset": 0.5}}),
    )["operation"]
        .as_str()
        .unwrap()
        .to_string();
    let sharp = Arc::clone(t);
    let toolpaths = setup_toolpaths(&mut s, &setup).unwrap();
    let (_, own) = toolpaths.iter().find(|(o, _)| *o == flat).expect("the flat one's toolpath");
    let gouges = |t: &Arc<Toolpath>| {
        let check = coarse(&s, &setup, &[(flat.clone(), Arc::clone(t))], &never);
        check.hits.iter().filter(|h| h.operation == flat && h.kind == EventKind::Gouge).count()
    };
    assert_eq!(gouges(own), 0);
    assert!(gouges(&sharp) > 0);
}

/// A small break on sharp edges is no gouge anywhere round the part (Iggy, 2026-12-22:
/// comparison part 6 had 25 false gouges 0.0041 to 0.0051 in deep on one): on straight edges, on
/// round and rounded inside corners, in a pocket's and a notch's sharp inside corners, and round
/// a hole. The same moves 0.002 in deeper are one.
#[test]
fn a_small_break_on_sharp_edges_is_no_gouge_in_inside_corners_and_round_arcs() {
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
    run(&mut s, "solid.cylinder", json!({"radius": 5, "height": 20, "base": [75, 25, 20], "axis": [0, 0, -1], "operation": "cut", "targets": ["Part"]}));
    let mut mill = end_mill("T2");
    mill["number"] = json!(2);
    mill["kind"] = json!("chamfer_mill");
    mill["diameter"] = json!(6.35);
    mill["shaft_diameter"] = json!(6.35);
    mill["tip_angle"] = json!(std::f64::consts::FRAC_PI_2);
    run(&mut s, "cam.tools.add", json!({"tools": [mill]}));
    let setup = run(&mut s, "cam.setup.create", json!({"op_number": 10, "part_bodies": ["Part"], "stock_around": {"side": 0.0, "top": 0.0, "bottom": 0.0}}))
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
               "kind": {"kind": "three_axis", "strategy": "chamfer2d", "edges": edges, "width": 0.3, "tip_offset": 1.0}}),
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

/// `op`'s toolpath on the plate checked as made, and with every move shifted by `by`.
fn as_made_and_shifted(s: &mut crate::Session, setup: &str, op: &str, by: [f64; 3]) -> (PartCheck, PartCheck) {
    let toolpaths = setup_toolpaths(s, setup).unwrap();
    let (_, t) = toolpaths.iter().find(|(o, _)| o == op).expect("the operation's toolpath");
    assert!(!t.moves.is_empty(), "{:?}", t.findings);
    let mut moved = (**t).clone();
    for m in &mut moved.moves {
        for (to, by) in m.to.iter_mut().zip(by) {
            *to += by;
        }
        if let MoveKind::Arc { center, .. } = &mut m.kind {
            for (c, by) in center.iter_mut().zip(by) {
                *c += by;
            }
        }
    }
    (coarse(s, setup, &[(op.to_string(), t.clone())], &never), coarse(s, setup, &[(op.to_string(), Arc::new(moved))], &never))
}

/// Tapping, thread milling and a hole chamfer in the plate's own 6 mm hole (10 deep at Z20): the
/// thread or chamfer asked for is no gouge; past the floor, off the hole or too big still is
/// (Iggy, 2026-12-22: an M5 tap read as 34 gouges, a thread mill and a spot drill likewise).
#[test]
fn a_thread_or_chamfer_in_its_own_hole_is_no_gouge_but_past_it_is() {
    let (mut s, setup) = plate();
    let tool_of = |id: &str, number: u32, kind: &str, diameter: f64| {
        let mut t = end_mill(id);
        t["number"] = json!(number);
        t["kind"] = json!(kind);
        t["diameter"] = json!(diameter);
        t["shaft_diameter"] = json!(4.0);
        t
    };
    let mut tap = tool_of("T2", 2, "tap", 7.0);
    tap["thread_pitch"] = json!(1.0);
    let mut big = tool_of("T3", 3, "tap", 8.0);
    big["thread_pitch"] = json!(1.25);
    let no_pitch = tool_of("T4", 4, "tap", 7.0);
    let mut mill = tool_of("T5", 5, "thread_mill", 4.0);
    mill["thread_teeth"] = json!(1);
    let mut spot = tool_of("T6", 6, "spot_drill", 10.0);
    spot["tip_angle"] = json!(std::f64::consts::FRAC_PI_2);
    spot["shaft_diameter"] = json!(10.0);
    let mut drill = tool_of("T7", 7, "drill", 6.25);
    drill["tip_angle"] = json!(118f64.to_radians());
    let mut fits = tool_of("T8", 8, "drill", 5.9);
    fits["tip_angle"] = json!(118f64.to_radians());
    let mut tapped_later = tool_of("T9", 9, "drill", 6.2);
    tapped_later["tip_angle"] = json!(118f64.to_radians());
    run(&mut s, "cam.tools.add", json!({"tools": [tap, big, no_pitch, mill, spot, drill, fits, tapped_later]}));
    let hole = hole_face(&s);
    let op = |s: &mut crate::Session, tool: &str, kind: serde_json::Value| {
        let made = run(
            s,
            "cam.operation.create",
            json!({"setup": setup, "tool": tool, "spindle_rpm": 800.0, "cutting_feed": 800.0, "plunge_feed": 800.0, "kind": kind}),
        );
        made["operation"].as_str().unwrap().to_string()
    };
    let tapping = json!({"kind": "three_axis", "strategy": "drill", "holes": [hole], "cycle": {"cycle": "tap", "rigid": true}});
    let gouges = |c: &PartCheck| c.hits.iter().filter(|h| h.kind == EventKind::Gouge).count();

    // A drill no more over the hole than a tap drill is over a thread's inside diameter: nothing
    // threads the hole here, and nothing is wrong. Set to go on through the bottom it is asked no
    // deeper than the metal goes; a millimetre under the hole, into solid metal, it is.
    let plain = json!({"cycle": "drill", "dwell_s": 0.0});
    let deeper = |by: f64| json!({"kind": "three_axis", "strategy": "drill", "holes": [hole], "cycle": plain, "break_through": by});
    // With 10 mm of metal under the hole, .3 left under the drill is enough and .2 is not.
    for (by, clean) in [(0.0, true), (1.0, true), (9.7, true), (9.8, false), (40.0, false)] {
        let later = op(&mut s, "T9", deeper(by));
        let (made, beside) = as_made_and_shifted(&mut s, &setup, &later, [0.5, 0.0, 0.0]);
        assert_eq!(gouges(&made) == 0, clean, "{by} deeper: {made:?}");
        let [(drilled, holes, over)] = &made.drill_over[..] else { panic!("the size it drills is told: {made:?}") };
        assert!(*drilled == later && *holes == 1 && (over - 0.2).abs() < 1e-9, "{made:?}");
        assert!(gouges(&beside) > 0, "half a millimetre off the hole: {beside:?}");
        run(&mut s, "cam.operation.delete", json!({"operation": later}));
    }

    // A 6.25 tap drill in the 6 hole, an eighth past the model all round: a gouge until an M7 x 1
    // is tapped there.
    let drilling = json!({"kind": "three_axis", "strategy": "drill", "holes": [hole], "cycle": {"cycle": "drill", "dwell_s": 0.0}});
    let drilled = op(&mut s, "T7", drilling);
    let (before, _) = as_made_and_shifted(&mut s, &setup, &drilled, [0.0; 3]);
    assert!(gouges(&before) > 0, "nothing threads the hole: {before:?}");

    let tapped = op(&mut s, "T2", tapping.clone());
    let (after, beside) = as_made_and_shifted(&mut s, &setup, &drilled, [0.5, 0.0, 0.0]);
    assert!(after.hits.is_empty() && after.partly.is_empty(), "{after:?}");
    assert!(gouges(&beside) > 0, "half a millimetre off the hole: {beside:?}");
    // In a hole that is tapped, a tap drill is what belongs there: nothing is told.
    let later = op(&mut s, "T9", deeper(0.0));
    let (made, _) = as_made_and_shifted(&mut s, &setup, &later, [0.0; 3]);
    assert!(made.hits.is_empty() && made.drill_over.is_empty(), "{made:?}");
    run(&mut s, "cam.operation.delete", json!({"operation": later}));
    // With the tap switched off nothing threads the hole: red again, and not the kept answer.
    let suppress = |s: &mut crate::Session, off: bool| {
        let m = Arc::make_mut(&mut s.doc_mut().manufacture);
        m.setups.iter_mut().flat_map(|x| &mut x.operations).filter(|o| o.id == tapped).for_each(|o| o.suppressed = off);
    };
    suppress(&mut s, true);
    let (off, _) = as_made_and_shifted(&mut s, &setup, &drilled, [0.0; 3]);
    assert!(gouges(&off) > 0, "the tap is suppressed: {off:?}");
    suppress(&mut s, false);
    // The tap stops a pitch, 1 mm, above where the 6.25 drill is full size, and that is the drill's
    // point above the flat floor: this is 1 mm past the floor.
    let point = 3.125 / 59f64.to_radians().tan();
    let (made, deeper) = as_made_and_shifted(&mut s, &setup, &tapped, [0.0, 0.0, -(point + 2.0)]);
    assert!(made.hits.is_empty() && made.partly.is_empty() && made.unchecked.is_empty(), "{made:?}");
    assert!(gouges(&deeper) > 0, "a millimetre past the floor: {deeper:?}");
    let (_, beside) = as_made_and_shifted(&mut s, &setup, &tapped, [-10.0, 0.0, 0.0]);
    assert!(gouges(&beside) > 0, "not in its hole: {beside:?}");

    // Down to the plate's own bottom, through the solid under the hole: a drill that fits the hole,
    // the tap's own drill and the tap after them all cut into the part there.
    let under = face_named(&s, |f| matches!(f, FaceSurface::Plane { normal, point } if normal.z < -0.99 && point.z.abs() < 1e-9));
    let mut through = Vec::new();
    for (tool, cycle) in [
        ("T8", json!({"cycle": "drill", "dwell_s": 0.0})),
        ("T7", json!({"cycle": "drill", "dwell_s": 0.0})),
        ("T2", json!({"cycle": "tap", "rigid": true})),
    ] {
        through.push(op(&mut s, tool, json!({"kind": "three_axis", "strategy": "drill", "holes": [hole], "cycle": cycle, "bottom_face": under})));
        let (made, _) = as_made_and_shifted(&mut s, &setup, &through[through.len() - 1], [0.0; 3]);
        assert!(gouges(&made) > 0, "{tool} through solid metal: {made:?}");
    }
    for made in through {
        run(&mut s, "cam.operation.delete", json!({"operation": made}));
    }

    // An M8 x 1.25 needs 6.375 at the least here: the 6 hole is too small, said and still red.
    let wrong = op(&mut s, "T3", tapping.clone());
    let (made, _) = as_made_and_shifted(&mut s, &setup, &wrong, [0.0; 3]);
    assert!(gouges(&made) > 0 && made.partly.iter().any(|(o, why)| *o == wrong && why.contains("too small for this tap")), "{made:?}");
    // A tap whose pitch is not known is checked as modelled, and said, also when the kept answer is read.
    let unknown = op(&mut s, "T4", tapping);
    let (made, again) = as_made_and_shifted(&mut s, &setup, &unknown, [0.0; 3]);
    assert!(gouges(&made) > 0 && made.partly.iter().any(|(_, why)| why.contains("no pitch")), "{made:?}");
    assert_eq!(made, again);

    // M7 x 1 milled: the default major is the 6 hole plus two 0.5413 depths.
    let milled = op(&mut s, "T5", json!({"kind": "three_axis", "strategy": "thread_mill", "holes": [hole], "internal": true, "pitch": 1.0}));
    let (made, across) = as_made_and_shifted(&mut s, &setup, &milled, [0.5, 0.0, 0.0]);
    assert!(made.hits.is_empty() && made.partly.is_empty(), "{made:?}");
    assert!(gouges(&across) > 0, "half a millimetre wide of the thread: {across:?}");

    let chamfered = op(
        &mut s,
        "T6",
        json!({"kind": "three_axis", "strategy": "drill", "holes": [hole], "cycle": {"cycle": "drill", "dwell_s": 0.0},
               "chamfer": {"by": "width", "width": 0.5}}),
    );
    let (made, deeper) = as_made_and_shifted(&mut s, &setup, &chamfered, [0.0, 0.0, -0.5]);
    assert!(made.hits.is_empty() && made.partly.is_empty(), "{made:?}");
    assert!(gouges(&deeper) > 0, "half a millimetre deeper than the chamfer asked for: {deeper:?}");
}

/// A drill a millimetre deeper than its hole is drawn is what a tapped hole asks for. Another tool run
/// down the hole as far cuts its floor too deep.
#[test]
fn only_a_drill_or_a_tap_goes_deeper_than_its_hole_and_is_not_a_gouge() {
    let (mut s, setup) = plate();
    let kinds = ["drill", "flat_end_mill", "reamer", "counter_bore"];
    let tools: Vec<_> = kinds
        .iter()
        .enumerate()
        .map(|(k, kind)| {
            let mut tool = end_mill(kind);
            (tool["kind"], tool["number"]) = (json!(kind), json!(20 + k));
            (tool["diameter"], tool["shaft_diameter"]) = (json!(6.0), json!(6.0));
            tool
        })
        .collect();
    run(&mut s, "cam.tools.add", json!({"tools": tools}));
    for tool in kinds {
        for (by, clean) in [(0.0, true), (1.0, tool == "drill")] {
            let kind = json!({"kind": "three_axis", "strategy": "drill", "holes": [hole_face(&s)], "cycle": {"cycle": "drill", "dwell_s": 0.0}, "break_through": by});
            let made = run(
                &mut s,
                "cam.operation.create",
                json!({"setup": setup, "tool": tool, "spindle_rpm": 800.0, "cutting_feed": 80.0, "plunge_feed": 80.0, "kind": kind}),
            );
            let op = made["operation"].as_str().unwrap().to_string();
            let (found, _) = as_made_and_shifted(&mut s, &setup, &op, [0.0; 3]);
            run(&mut s, "cam.operation.delete", json!({"operation": op}));
            assert_eq!(found.hits.iter().all(|h| h.kind != EventKind::Gouge), clean, "{tool}, {by} deeper: {found:?}");
        }
    }
}

/// A 6.2 drill going deeper than the 6 hole is drawn, over a 4 mm hole crossing 2 mm under its floor:
/// red once too little metal is left between them. With the hole's thread drawn in the design, the
/// drill's size is what belongs there and isn't told.
#[test]
fn a_drill_deeper_than_its_hole_is_red_where_it_breaks_into_another() {
    let (mut s, setup) = plate();
    run(
        &mut s,
        "solid.cylinder",
        json!({"radius": 2, "height": 60, "base": [0, 20, 6], "axis": [1, 0, 0], "operation": "cut", "targets": ["Part"]}),
    );
    let mut drill = end_mill("T9");
    (drill["kind"], drill["diameter"], drill["shaft_diameter"]) = (json!("drill"), json!(6.2), json!(6.2));
    (drill["number"], drill["tip_angle"]) = (json!(9), json!(118f64.to_radians()));
    run(&mut s, "cam.tools.add", json!({"tools": [drill]}));
    let checked = |s: &mut crate::Session, by: f64| {
        let kind = json!({"kind": "three_axis", "strategy": "drill", "holes": [hole_face(s)], "cycle": {"cycle": "drill", "dwell_s": 0.0}, "break_through": by});
        let made = run(s, "cam.operation.create", json!({"setup": setup, "tool": "T9", "spindle_rpm": 800.0, "cutting_feed": 80.0, "plunge_feed": 80.0, "kind": kind}));
        let op = made["operation"].as_str().unwrap().to_string();
        let (found, _) = as_made_and_shifted(s, &setup, &op, [0.0; 3]);
        run(s, "cam.operation.delete", json!({"operation": op}));
        found
    };
    for (by, clean) in [(0.0, true), (1.6, true), (1.9, false), (3.0, false)] {
        let made = checked(&mut s, by);
        assert_eq!(made.hits.iter().all(|h| h.kind != EventKind::Gouge), clean, "{by} deeper: {made:?}");
        assert_eq!(made.drill_over.len(), 1, "{made:?}");
    }
    run(&mut s, "solid.thread", json!({"face": [48, 20, 15], "designation": "M7"}));
    let made = checked(&mut s, 0.0);
    assert!(made.hits.is_empty() && made.drill_over.is_empty(), "{made:?}");
}

/// A tap and its tap drill going out through the part's bottom leave the hole's edge behind them:
/// what they are asked to cut goes a little past an open end, never past a blind hole's floor. A
/// cut ending level with the bottom left them touching the part all round the edge, and the check
/// looking there for minutes.
#[test]
fn a_tap_going_out_through_the_bottom_of_its_hole_is_clear_of_the_part() {
    let (mut s, setup) = plate();
    run(
        &mut s,
        "solid.cylinder",
        json!({"radius": 3.4, "height": 30, "base": [45, 8, 25], "axis": [0, 0, -1], "operation": "cut", "targets": ["Part"]}),
    );
    let through = face_named(&s, |f| matches!(f, FaceSurface::Cylinder { radius, .. } if (radius - 3.4).abs() < 1e-9));
    let blind = hole_face(&s);
    let tool_of = |id: &str, number: u32, kind: &str, diameter: f64| {
        let mut t = end_mill(id);
        (t["number"], t["kind"], t["diameter"], t["shaft_diameter"]) = (json!(number), json!(kind), json!(diameter), json!(4.0));
        (t["flute_length"], t["shoulder_length"]) = (json!(35.0), json!(35.0));
        t
    };
    let mut taps = [tool_of("T2", 2, "tap", 8.0), tool_of("T3", 3, "tap", 7.0)];
    (taps[0]["thread_pitch"], taps[1]["thread_pitch"]) = (json!(1.25), json!(1.0));
    let mut drill = tool_of("T4", 4, "drill", 6.9);
    drill["tip_angle"] = json!(118f64.to_radians());
    let [m8, m7] = taps;
    run(&mut s, "cam.tools.add", json!({"tools": [m8, m7, drill]}));
    let mut op = |tool: &str, hole: &str, cycle: serde_json::Value| {
        let kind = json!({"kind": "three_axis", "strategy": "drill", "holes": [hole], "cycle": cycle});
        let body = json!({"setup": setup, "tool": tool, "spindle_rpm": 800.0, "cutting_feed": 800.0, "plunge_feed": 800.0, "kind": kind});
        run(&mut s, "cam.operation.create", body)["operation"].as_str().unwrap().to_string()
    };
    let tap = json!({"cycle": "tap", "rigid": true});
    let tapped = op("T2", &through, tap.clone());
    let floored = op("T3", &blind, tap);
    let drilled = op("T4", &through, json!({"cycle": "drill", "dwell_s": 0.0}));
    let solid = solidcraft_cam_sim::BoxSolid { min: solidcraft_kernel_api::Vec3::new(-500.0, -500.0, -500.0), max: solidcraft_kernel_api::Vec3::new(500.0, 500.0, 500.0) };
    // How high the cut asked for is: the hole, and what it goes on by over it and under it.
    let height = |id: &str| {
        let m = &s.doc.manufacture;
        let su = m.setup(&setup).unwrap();
        let o = su.operations.iter().find(|o| o.id == id).unwrap();
        let st = s.world_state().unwrap();
        let crate::cmd::manufacture_toolpath::AskedCuts { cuts, why, .. } =
            crate::cmd::manufacture_toolpath::asked_hole_cuts(&st, m, su, o, m.tool(&o.tool).unwrap(), &solid).unwrap();
        assert!(why.is_empty(), "{why:?}");
        let (low, high) = cuts.bounds();
        high.z - low.z
    };
    let near = |a: f64, b: f64| (a - b).abs() < 1e-9;
    assert!(near(height(&tapped), 20.0 + 1.2 + 1.2), "{}", height(&tapped));
    assert!(near(height(&floored), 10.0 + 1.0), "a blind hole's floor stays: {}", height(&floored));
    assert!(near(height(&drilled), 20.0 + 0.2 + 0.2), "{}", height(&drilled));
    // 4 past the bottom, and beside the hole still red.
    for id in [&tapped, &drilled] {
        let (_, past) = as_made_and_shifted(&mut s, &setup, id, [0.0, 0.0, -5.0]);
        assert!(past.hits.is_empty() && past.partly.is_empty() && past.unchecked.is_empty(), "{past:?}");
        let (_, beside) = as_made_and_shifted(&mut s, &setup, id, [0.5, 0.0, -5.0]);
        assert!(beside.hits.iter().any(|h| h.kind == EventKind::Gouge), "{beside:?}");
    }
    // Open into a slot narrower than the tap: asked for a little way into it only, so the slot's
    // walls below that are still the part's.
    let slot = json!({"length": 20, "width": 7, "height": 8, "corner": [35, 4.5, 0], "operation": "cut", "targets": ["Part"]});
    run(&mut s, "solid.box", slot);
    let (_, past) = as_made_and_shifted(&mut s, &setup, &tapped, [0.0, 0.0, -6.0]);
    assert!(past.hits.iter().any(|h| h.kind == EventKind::Gouge), "{past:?}");
}

/// A 6-32 given only by its name is cut, and checked, at its own .138 major: not at the .1329 a
/// .099 hole and two thread depths come to, which reads its .113 tap drill as a gouge.
#[test]
fn a_thread_given_only_by_its_name_is_cut_and_checked_at_its_own_size() {
    const IN: f64 = 25.4;
    let (mut s, setup) = plate();
    run(
        &mut s,
        "solid.cylinder",
        json!({"radius": 0.0495 * IN, "height": 0.35 * IN, "base": [45, 8, 20], "axis": [0, 0, -1], "operation": "cut", "targets": ["Part"]}),
    );
    let hole = face_named(&s, |f| matches!(f, FaceSurface::Cylinder { radius, .. } if (radius - 0.0495 * IN).abs() < 1e-9));
    let mut drill = end_mill("T2");
    drill["number"] = json!(2);
    drill["kind"] = json!("drill");
    drill["diameter"] = json!(0.113 * IN);
    drill["shaft_diameter"] = json!(0.113 * IN);
    drill["tip_angle"] = json!(118f64.to_radians());
    let mut mill = end_mill("T3");
    mill["number"] = json!(3);
    mill["kind"] = json!("thread_mill");
    mill["diameter"] = json!(0.09 * IN);
    mill["shaft_diameter"] = json!(0.09 * IN);
    mill["thread_teeth"] = json!(1);
    run(&mut s, "cam.tools.add", json!({"tools": [drill, mill]}));
    let op = |s: &mut crate::Session, tool: &str, kind: serde_json::Value| {
        let made = run(
            s,
            "cam.operation.create",
            json!({"setup": setup, "tool": tool, "spindle_rpm": 3000.0, "cutting_feed": 5.0 * IN, "plunge_feed": 5.0 * IN, "kind": kind}),
        );
        made["operation"].as_str().unwrap().to_string()
    };
    let gouges = |c: &PartCheck| c.hits.iter().filter(|h| h.kind == EventKind::Gouge).count();
    let drilled = op(&mut s, "T2", json!({"kind": "three_axis", "strategy": "drill", "holes": [hole], "cycle": {"cycle": "drill", "dwell_s": 0.0}}));
    let milled = op(
        &mut s,
        "T3",
        json!({"kind": "three_axis", "strategy": "thread_mill", "holes": [hole], "internal": true, "pitch": IN / 32.0, "thread": "6-32 UNC-2B"}),
    );

    // Cut at .138: the tool's middle runs round at half that less its own half.
    let toolpaths = setup_toolpaths(&mut s, &setup).unwrap();
    let (_, t) = toolpaths.iter().find(|(o, _)| *o == milled).expect("the thread's toolpath");
    let round = t
        .moves
        .iter()
        .filter_map(|m| match m.kind {
            MoveKind::Arc { center, .. } => Some((m.to[0] - center[0]).hypot(m.to[1] - center[1])),
            _ => None,
        })
        .fold(0.0, f64::max);
    assert!((2.0 * round / IN + 0.09 - 0.138).abs() < 1e-5, "cut at {} in", 2.0 * round / IN + 0.09);
    // Checked at it too, and wide of it still red.
    let (made, across) = as_made_and_shifted(&mut s, &setup, &milled, [0.02 * IN, 0.0, 0.0]);
    assert!(made.hits.is_empty() && made.partly.is_empty(), "{made:?}");
    assert!(gouges(&across) > 0, ".020 in wide of the thread: {across:?}");
    // Its tap drill, .007 in a side past the model, is fine for a 6-32.
    let (made, _) = as_made_and_shifted(&mut s, &setup, &drilled, [0.0; 3]);
    assert!(made.hits.is_empty() && made.partly.is_empty(), "{made:?}");
    // With no name the major is worked out from the hole: too small a thread for that drill.
    let m = Arc::make_mut(&mut s.doc_mut().manufacture);
    for o in m.setups.iter_mut().flat_map(|x| &mut x.operations).filter(|o| o.id == milled) {
        let OperationKind::ThreeAxis(Strategy::ThreadMill { thread, .. }) = &mut o.kind else { panic!("{:?}", o.kind) };
        *thread = None;
    }
    let (made, _) = as_made_and_shifted(&mut s, &setup, &drilled, [0.0; 3]);
    assert!(gouges(&made) > 0, "the name is what told its size: {made:?}");
}

/// A block read from a STEP file that states `off` mm for its corners and edges, with two facing
/// operations over it, as Simulate answers.
fn simulate_a_block_loose_by(off: f64) -> (serde_json::Value, Vec<String>) {
    let block = solidcraft_kernel::build::box_solid(solidcraft_math::Vec3::ZERO, solidcraft_math::Vec3::new(60.0, 40.0, 20.0)).unwrap();
    let text = solidcraft_kernel::step_export(&[&block], "block").unwrap();
    let key = "UNCERTAINTY_MEASURE_WITH_UNIT(LENGTH_MEASURE(";
    let start = text.find(key).unwrap() + key.len();
    let end = start + text[start..].find(')').unwrap();
    let dir = std::env::temp_dir().join(format!("solidcraft-loose-{off}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("block.step");
    std::fs::write(&path, format!("{}{off:E}{}", &text[..start], &text[end..])).unwrap();
    let mut s = crate::Session::default();
    run(&mut s, "document.units", json!({"units": "in"}));
    run(&mut s, "file.insert_step", json!({"path": path.to_string_lossy()}));
    let _ = std::fs::remove_dir_all(&dir);
    let name = s.world_state().unwrap().bodies[0].name.clone();
    run(&mut s, "cam.tools.add", json!({"tools": [end_mill("T1")]}));
    let made = run(&mut s, "cam.setup.create", json!({"op_number": 10, "part_bodies": [name], "stock_around": {"side": 2.0, "top": 1.0, "bottom": 0.0}}));
    let setup = made["setup"].as_str().unwrap().to_string();
    let face = json!({"kind": "three_axis", "strategy": "face", "passes": passes(21.0, 20.5)});
    let ops = vec![add_op(&mut s, &setup, face.clone()), add_op(&mut s, &setup, face)];
    (run(&mut s, "cam.simulate", json!({"setup": setup})), ops)
}

#[test]
fn a_part_with_loose_corners_says_so_once_and_marks_its_operations_only_past_two_thousandths() {
    let lines = |v: &serde_json::Value, key: &str| -> Vec<String> {
        let all = v[key].as_array().cloned().unwrap_or_default();
        let words = |l: &serde_json::Value| l.as_str().or_else(|| l["why"].as_str()).unwrap_or_default().to_string();
        all.iter().map(words).filter(|l| l.contains("corners or edges of")).collect()
    };
    // .0016 in, looser than the check but not by enough to hold an operation: a plain note.
    let (v, _) = simulate_a_block_loose_by(0.04);
    let said = lines(&v, "warnings");
    assert!(said.len() == 1 && said[0].contains("0.0016 in"), "{said:?} {v}");
    assert!(lines(&v, "unchecked").is_empty() && lines(&v, "unchecked_operations").is_empty(), "{v}");
    // .0024 in: one line, and both operations marked.
    let (v, ops) = simulate_a_block_loose_by(0.06);
    let said = lines(&v, "unchecked");
    assert!(said.len() == 1 && said[0].contains("0.0024 in"), "{said:?} {v}");
    assert!(lines(&v, "warnings").is_empty(), "{v}");
    let marked: Vec<String> = v["unchecked_operations"].as_array().unwrap().iter().map(|u| u["operation"].as_str().unwrap().to_string()).collect();
    assert!(ops.iter().all(|o| marked.contains(o)) && lines(&v, "unchecked_operations").len() == 2, "{v}");
    // No looser than the check: nothing said.
    let (v, _) = simulate_a_block_loose_by(0.005);
    assert!(["warnings", "unchecked", "unchecked_operations"].iter().all(|k| lines(&v, k).is_empty()), "{v}");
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
    let mut mill = end_mill("T2");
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

/// Reading the bodies hears a stop asked for while it is in the kernel: row 39 of SurfCAM's jobs
/// read for 112 s with Stop pressed.
#[test]
fn a_stop_is_heard_while_the_bodies_are_read() {
    let began = std::time::Instant::now();
    let stopped = || solidcraft_kernel::stop_token().is_some_and(|t| t.is_cancelled());
    let read = || {
        while !stopped() && began.elapsed().as_secs() < 10 {
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        stopped()
    };
    let asked = std::cell::Cell::new(0);
    let cancel = || asked.replace(asked.get() + 1) > 2;
    assert!(hearing(&cancel, read), "stopped by the third look, {:.1} s", began.elapsed().as_secs_f64());
    assert_eq!(hearing(&|| false, || 7), 7);
}

/// The signed distance of the points in the file `POINTS` (a line of x, y, z in mm each, in the
/// model's own coordinates) from the bodies of the STEP file `MODEL`: from the exact part as the
/// kernel first tells their sides, and as the check asks it. Nothing of a customer's part is in
/// here: both files stay where they are. Run with `--ignored --nocapture`.
#[test]
#[ignore = "reads files named by hand, prints only"]
fn print_the_sides_of_points_of_a_model() {
    let (Ok(model), Ok(points)) = (std::env::var("MODEL"), std::env::var("POINTS")) else {
        println!("set MODEL to a STEP file and POINTS to a list of x, y, z");
        return;
    };
    let points: Vec<solidcraft_math::Vec3> = std::fs::read_to_string(points)
        .unwrap()
        .lines()
        .filter_map(|l| {
            let n: Vec<f64> = l.split([',', ' ', '\t']).filter_map(|w| w.parse().ok()).collect();
            (n.len() == 3).then(|| solidcraft_math::Vec3::new(n[0], n[1], n[2]))
        })
        .collect();
    let mut s = crate::Session::default();
    run(&mut s, "file.insert_step", json!({"path": model, "flatten": true, "link": false}));
    let st = s.world_state().unwrap();
    let solid = || PartSolid::new(st.bodies.iter().map(|b| b.body.clone()).collect()).unwrap();
    let base = PartCheckOptions::default();
    let began = std::time::Instant::now();
    let part = match FacetSolid::from_part(solid(), base.tolerance * FACET_SHARE, base.tolerance) {
        Ok(part) => part,
        Err((_, why)) => panic!("no facets: {why}"),
    };
    println!("read in {:.1} s, {} bare face(s), {} points", began.elapsed().as_secs_f64(), part.bare_faces(), points.len());
    let time = |of: &dyn Obstacle| {
        let began = std::time::Instant::now();
        (of.signed_distances(&points).unwrap(), began.elapsed().as_secs_f64())
    };
    let (first, asked) = (time(&solid()), time(part.exact()));
    println!("first answers {:.2} s, as asked now {:.2} s, {} turned", first.1, asked.1, solidcraft_cam_part::sides_turned());
    for ((p, was), now) in points.iter().zip(first.0).zip(asked.0) {
        println!("{:.6} {:.6} {:.6}: {was:.4} then, {now:.4} now, one by one {:.4}", p.x, p.y, p.z, part.exact().signed_distance(*p).unwrap());
    }
}

#[test]
fn a_part_checked_on_its_exact_faces_is_named_once() {
    let (mut s, setup) = plate();
    let floor = floor_face(&s);
    let pocket = json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [floor], "passes": passes(20.0, 15.0)});
    let ops = [add_op(&mut s, &setup, pocket.clone()), add_op(&mut s, &setup, pocket)];
    // With no tolerance to make them within there are no facets, whatever the model.
    let none = PartCheckOptions { resolution: 0.5, pose_step: 2.0, tolerance: 0.0, ..PartCheckOptions::default() };
    let paths: Vec<_> = ops.iter().map(|o| (o.clone(), through_the_plate(o, 0.0))).collect();
    let name = s.world_state().unwrap().bodies[0].name.clone();
    // The second time from the kept answers.
    for _ in 0..2 {
        assert_eq!(check_with(&s, &setup, &paths, &never, &none).unwrap().on_exact_faces, std::slice::from_ref(&name));
    }
    assert!(coarse(&s, &setup, &paths, &never).on_exact_faces.is_empty());
}

/// A block with a hole in its side, drilled 3+2 along the setup's X, on the UMC-750. `x` and `z` are
/// the setup's axes in the design; `clamp` is a fixture's box in the setup.
fn drilled_from_the_side((x, z): ([f64; 3], [f64; 3]), clamp: ([f64; 3], [f64; 3])) -> (crate::Session, String, String) {
    use crate::cmd::manufacture_toolpath::Frame as Axes;
    use solidcraft_doc::manufacture::model::Stock;
    let origin = [7.0, -3.0, 11.0];
    let axes = Axes::new(origin, x, z).unwrap();
    let mut s = crate::Session::default();
    let block = |s: &mut crate::Session, name: &str, (lo, hi): ([f64; 3], [f64; 3])| {
        let (a, b) = (axes.point_out(lo), axes.point_out(hi));
        let corner: [f64; 3] = std::array::from_fn(|k| a[k].min(b[k]));
        let size: [f64; 3] = std::array::from_fn(|k| (a[k] - b[k]).abs());
        run(s, "solid.box", json!({"length": size[0], "width": size[1], "height": size[2], "corner": corner, "operation": "new", "body_name": name}));
    };
    block(&mut s, "Part", ([0.0, 0.0, 0.0], [20.0, 60.0, 40.0]));
    let hole = json!({"radius": 5, "height": 12, "base": axes.point_out([20.0, 30.0, 20.0]), "axis": axes.dir_out([-1.0, 0.0, 0.0]), "operation": "cut", "targets": ["Part"]});
    run(&mut s, "solid.cylinder", hole);
    block(&mut s, "Clamp", clamp);
    let mut drill = end_mill("T1");
    drill["kind"] = json!("drill");
    drill["tip_angle"] = json!(118f64.to_radians());
    run(&mut s, "cam.tools.add", json!({"tools": [drill]}));
    let setup = run(&mut s, "cam.setup.create", json!({"op_number": 10, "part_bodies": ["Part"], "fixture_bodies": ["Clamp"]}))["setup"]
        .as_str()
        .unwrap()
        .to_string();
    let m = Arc::make_mut(&mut s.doc_mut().manufacture);
    let umc = solidcraft_cam_kinematics::umc_750();
    m.setups[0].machine = Some(umc.id.clone());
    m.machines.push(umc);
    (m.setups[0].wcs.origin, m.setups[0].wcs.x_axis, m.setups[0].wcs.z_axis) = (origin, x, z);
    m.setups[0].stock = Stock::Box { min: [0.0, 0.0, 0.0], max: [20.0, 60.0, 40.0], tenon: None };
    let wall = face_named(&s, |f| matches!(f, FaceSurface::Cylinder { .. }));
    let drilled = json!({"strategy": "drill", "holes": [wall], "cycle": {"cycle": "drill", "dwell_s": 0.0}});
    let op = add_op(
        &mut s,
        &setup,
        json!({"kind": "positional", "origin": [20.0, 30.0, 20.0], "x_axis": [0.0, 1.0, 0.0], "z_axis": [1.0, 0.0, 0.0], "strategy": drilled}),
    );
    run(&mut s, "cam.operation.generate", json!({"operation": op}));
    (s, setup, op)
}

/// A tilted tool is looked for where it is, whichever way the setup's zero is turned in the design:
/// one drill, clear of a clamp under it or through one in front of the hole, is told the same.
#[test]
fn a_tilted_tool_meets_the_same_things_however_the_setups_zero_is_turned() {
    use super::super::manufacture_fixture_solids::tests::{folder, plain, vise, write_vise};
    use super::super::manufacture_toolpath_edit::tests::moves_of;
    let zeros = [
        ([1.0, 0.0, 0.0], [0.0, 0.0, 1.0]),
        ([0.0, 0.0, 1.0], [0.0, 1.0, 0.0]),
        ([0.0, 1.0, 0.0], [1.0, 0.0, 0.0]),
        ([0.0, -1.0, 0.0], [0.0, 0.0, 1.0]),
    ];
    let under = ([-30.0, -30.0, -50.0], [200.0, 90.0, -10.0]);
    let in_front = ([30.0, 20.0, 10.0], [45.0, 40.0, 30.0]);
    // A tool along the setup's X at Y -10, `height` over its zero, down to just off the block.
    let along_x = |op: &str, height: f64| {
        let moves = [200.0, 2.0, 200.0].map(|out| mv(MoveKind::Rapid, [-40.0, height - 20.0, out])).to_vec();
        let work_plane = Some(([20.0, 30.0, 20.0], [0.0, 1.0, 0.0], [1.0, 0.0, 0.0]));
        Arc::new(Toolpath { moves, work_plane, ..(*through_the_plate(op, 0.0)).clone() })
    };
    let on_fixture = |c: &PartCheck| c.hits.iter().filter(|h| matches!(h.kind, EventKind::FixtureCollision { .. })).cloned().collect::<Vec<_>>();
    let mut told = None;
    for zero in zeros {
        // The drill as made clear of a clamp under it, and the same moves with one stood in front.
        let (mut s, setup, op) = drilled_from_the_side(zero, under);
        let said = run(&mut s, "cam.simulate", json!({"setup": setup}));
        assert_eq!(said["issues"], json!([]), "{zero:?}");
        let axes = crate::cmd::manufacture_toolpath::Frame::of_wcs(&s.doc.manufacture.setups[0].wcs).unwrap();
        let made = setup_toolpaths(&mut s, &setup).unwrap();
        let clear = coarse(&s, &setup, &made, &never);
        assert!(clear.hits.is_empty() && clear.unchecked.is_empty(), "{zero:?}: {clear:?}");
        let (stood, setup, _) = drilled_from_the_side(zero, in_front);
        let hit = coarse(&stood, &setup, &[(op.clone(), made[0].1.clone())], &never);
        // Where each hit is in the setup, to a tenth: the same whichever way the zero is turned.
        let hits: Vec<_> =
            on_fixture(&hit).iter().map(|h| (h.move_index, axes.point_in([h.at.x, h.at.y, h.at.z]).map(|k| (k * 10.0).round() as i64))).collect();
        assert!(!hits.is_empty(), "{zero:?}: {hit:?}");
        assert_eq!(&hits, told.get_or_insert_with(|| hits.clone()), "{zero:?}");

        // A library vise, its jaws' tops 90 over the zero, and a clamp in the design as tall.
        let dir = folder();
        let def = vise(&write_vise(dir.path()));
        let (mut s, setup, op) = drilled_from_the_side(zero, ([-60.0, -20.0, 0.0], [60.0, 0.0, 90.0]));
        for library in [false, true] {
            if library {
                s.cam_fixture_folder = Some(dir.path().to_string_lossy().into_owned());
                let m = Arc::make_mut(&mut s.doc_mut().manufacture);
                m.setups[0].fixture_bodies.clear();
                m.setups[0].workholding = vec![FixtureUse {
                    id: String::new(),
                    def: def.clone(),
                    config: plain(),
                    at: Some(Frame::IDENTITY),
                    offset: None,
                    idle: false,
                    group: None,
                    joined: None, joint: None,
                    piece: None,
                    jaws: None,
                }];
            }
            // In the body of the vise or the clamp at 30, over both at 110.
            let (low, high) = (30.0, 110.0);
            let at = |height| coarse(&s, &setup, &[(op.clone(), along_x(&op, height))], &never);
            let hits = on_fixture(&at(low));
            assert!(hits.iter().any(|h| h.move_index == 1), "{zero:?}, library {library}: {hits:?}");
            let over = at(high);
            assert!(over.unchecked.is_empty() && on_fixture(&over).is_empty(), "{zero:?}, library {library}: {over:?}");
        }

        // Into the block beside its hole, a gouge where the tool is; past the block, nothing.
        Arc::make_mut(&mut s.doc_mut().manufacture).setups[0].workholding.clear();
        let axes = crate::cmd::manufacture_toolpath::Frame::of_wcs(&s.doc.manufacture.setups[0].wcs).unwrap();
        let into = |across: f64| {
            let moves = vec![mv(MoveKind::Rapid, [across, 0.0, 50.0]), mv(MoveKind::Linear, [across, 0.0, -10.0])];
            let work_plane = along_x(&op, 0.0).work_plane;
            Arc::new(Toolpath { moves, work_plane, ..(*through_the_plate(&op, 0.0)).clone() })
        };
        let gouged = coarse(&s, &setup, &[(op.clone(), into(20.0))], &never);
        let gouge = gouged.hits.iter().find(|h| matches!(h.kind, EventKind::Gouge)).unwrap_or_else(|| panic!("{zero:?}: {gouged:?}"));
        let at = axes.point_in([gouge.at.x, gouge.at.y, gouge.at.z]);
        assert!(at[0] < 20.0 && at[0] > 0.0 && (at[1] - 50.0).abs() < 1e-6 && (at[2] - 20.0).abs() < 1e-6, "{zero:?}: {at:?}");
        let past = coarse(&s, &setup, &[(op.clone(), into(50.0))], &never);
        assert!(past.unchecked.is_empty() && past.hits.is_empty(), "{zero:?}: {past:?}");

        // A picked move of the drill reads the hole's wall, which it touches all round.
        run(&mut s, "cam.operation.generate", json!({"operation": op}));
        let i = moves_of(&mut s, &op).iter().position(|m| !m.kind.is_marker() && !matches!(m.kind, MoveKind::Rapid)).unwrap();
        let read = run(&mut s, "cam.toolpath.inspect", json!({"operation": op, "move": i}));
        assert!(read["part"]["clearance"].as_f64().is_some_and(|c| c.abs() < 0.1), "{zero:?}: {read}");
    }
}

/// What a tilted tap and a tilted 2D chamfer were asked to cut is no gouge, and past it still is. The
/// spindle over a tilted tool is looked for along the tool, and a plane that is only moved, not
/// turned, puts the tool where the plane is.
#[test]
fn a_tilted_tools_own_cuts_and_its_spindle_are_looked_for_where_it_is() {
    use super::super::manufacture_fixture_solids::tests::{folder, plain, vise, write_vise};
    use solidcraft_cam_sim::{Cutter, ToolPart};
    use solidcraft_doc::manufacture::model::{Holder, HolderSegment};
    let zero = ([0.0, 0.0, 1.0], [0.0, 1.0, 0.0]);
    let clamp = ([-60.0, -20.0, 0.0], [60.0, 0.0, 90.0]);
    let gouges = |c: &PartCheck| c.hits.iter().filter(|h| h.kind == EventKind::Gouge).count();
    let (mut s, setup, op) = drilled_from_the_side(zero, clamp);
    let mut tap = end_mill("T2");
    (tap["number"], tap["kind"], tap["diameter"]) = (json!(2), json!("tap"), json!(11.0));
    (tap["thread_pitch"], tap["shaft_diameter"]) = (json!(1.0), json!(8.0));
    let mut mill = end_mill("T3");
    (mill["number"], mill["kind"], mill["tip_angle"]) = (json!(3), json!("chamfer_mill"), json!(std::f64::consts::FRAC_PI_2));
    run(&mut s, "cam.tools.add", json!({"tools": [tap, mill]}));
    let wall = face_named(&s, |f| matches!(f, FaceSurface::Cylinder { .. }));
    let axes = crate::cmd::manufacture_toolpath::Frame::of_wcs(&s.doc.manufacture.setups[0].wcs).unwrap();
    let rim = {
        let st = s.world_state().unwrap();
        let b = st.body("Part").unwrap();
        let names = solidcraft_doc::naming::edge_names(b);
        let on_rim = |p: [f64; 3]| {
            let q = axes.point_in(p);
            (q[0] - 20.0).abs() < 1e-6 && ((q[1] - 30.0).powi(2) + (q[2] - 20.0).powi(2) - 25.0).abs() < 1e-2
        };
        let i = b.body.edge_faces_and_points().iter().position(|(_, pts)| pts.len() >= 2 && pts.iter().all(|p| on_rim([p.x, p.y, p.z]))).unwrap();
        crate::cmd::manufacture_toolpath::format_geometry_ref("Part", &names[i])
    };
    let cuts = [
        ("T2", json!({"strategy": "drill", "holes": [wall], "cycle": {"cycle": "tap", "rigid": true}}), [0.0, 0.0, -6.0]),
        ("T3", json!({"strategy": "chamfer2d", "edges": [rim], "width": 0.5, "tip_offset": 0.5}), [0.0, 0.0, -0.5]),
    ];
    for (tool, strategy, deeper) in cuts {
        let kind =
            json!({"kind": "positional", "origin": [20.0, 30.0, 20.0], "x_axis": [0.0, 1.0, 0.0], "z_axis": [1.0, 0.0, 0.0], "strategy": strategy});
        let made = run(
            &mut s,
            "cam.operation.create",
            json!({"setup": setup, "tool": tool, "spindle_rpm": 800.0, "cutting_feed": 800.0, "plunge_feed": 800.0, "kind": kind}),
        );
        let (made, too_deep) = as_made_and_shifted(&mut s, &setup, made["operation"].as_str().unwrap(), deeper);
        assert!(made.hits.is_empty() && made.unchecked.is_empty(), "{tool}: {made:?}");
        assert!(gouges(&too_deep) > 0, "{tool}: {too_deep:?}");
    }

    // A plane at the block's far top corner, turned nowhere: a cut 5 into its top beside that corner.
    let moved = |to: [f64; 2]| {
        let moves = vec![mv(MoveKind::Rapid, [to[0], to[1], 30.0]), mv(MoveKind::Linear, [to[0], to[1], -5.0])];
        let work_plane = Some(([20.0, 60.0, 40.0], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]));
        let t = Arc::new(Toolpath { moves, work_plane, ..(*through_the_plate(&op, 0.0)).clone() });
        coarse(&s, &setup, &[(op.clone(), t)], &never)
    };
    let (into, beside) = (moved([-10.0, -10.0]), moved([-10.0, 20.0]));
    let gouge = into.hits.iter().find(|h| h.kind == EventKind::Gouge).unwrap_or_else(|| panic!("{into:?}"));
    let at = axes.point_in([gouge.at.x, gouge.at.y, gouge.at.z]);
    assert!((at[0] - 10.0).abs() < 1e-6 && (at[1] - 50.0).abs() < 1e-6 && at[2] < 40.0 && at[2] > 34.0, "{at:?}");
    assert!(beside.hits.is_empty() && beside.unchecked.is_empty(), "{beside:?}");

    // Along X, 20 over a clamp or a vise's jaws 60 out each way: with the spindle's face over them it
    // is in them, and with it a hand's width past their end it is not.
    let dir = folder();
    let def = vise(&write_vise(dir.path()));
    let m = Arc::make_mut(&mut s.doc_mut().manufacture);
    let segments = vec![HolderSegment { height: 10.0, lower_diameter: 12.0, upper_diameter: 12.0 }];
    m.tools[0].holder = Some(Holder { description: "h".into(), product_id: None, segments });
    let length = Cutter::from_tool(&m.tools[0]).unwrap().length();
    for library in [false, true] {
        if library {
            s.cam_fixture_folder = Some(dir.path().to_string_lossy().into_owned());
            let m = Arc::make_mut(&mut s.doc_mut().manufacture);
            m.setups[0].fixture_bodies.clear();
            m.setups[0].workholding = vec![FixtureUse {
                id: String::new(),
                def: def.clone(),
                config: plain(),
                at: Some(Frame::IDENTITY),
                offset: None,
                idle: false,
                group: None,
                joined: None, joint: None,
                piece: None,
                jaws: None,
            }];
        }
        // `face`: the setup's X the spindle's face comes down to.
        let on_fixture = |face: f64| {
            let moves = [400.0, face - length - 20.0, 400.0].map(|out| mv(MoveKind::Rapid, [-40.0, 90.0, out])).to_vec();
            let work_plane = Some(([20.0, 30.0, 20.0], [0.0, 1.0, 0.0], [1.0, 0.0, 0.0]));
            let t = Arc::new(Toolpath { moves, work_plane, ..(*through_the_plate(&op, 0.0)).clone() });
            let check = coarse(&s, &setup, &[(op.clone(), t)], &never);
            check.hits.into_iter().map(|h| (h.move_index, h.kind)).collect::<Vec<_>>()
        };
        let (over, past) = (on_fixture(30.0), on_fixture(160.0));
        let spindle = EventKind::FixtureCollision { part: ToolPart::Spindle };
        assert!(over.contains(&(1, spindle)) && over.iter().all(|h| h.1 == spindle), "library {library}: {over:?}");
        assert!(past.is_empty(), "library {library}: {past:?}");
    }
}

/// The plate held in the boxes vise of `manufacture_fixture_solids::tests`, read from `library`.
fn plate_in_vise(library: &std::path::Path) -> (crate::Session, String, String) {
    use crate::cmd::manufacture_fixture_solids::tests::{plain, vise, write_vise};
    let hash = write_vise(library);
    let (mut s, setup) = plate();
    s.cam_fixture_folder = Some(library.to_string_lossy().into_owned());
    let floor = floor_face(&s);
    let op = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [floor], "passes": passes(20.0, 15.0)}));
    let i = s.doc.manufacture.setups.iter().position(|x| x.id == setup).unwrap();
    Arc::make_mut(&mut s.doc_mut().manufacture).setups[i].workholding = vec![FixtureUse {
        id: String::new(),
        def: vise(&hash),
        config: plain(),
        at: None,
        offset: None,
        idle: false,
        group: None,
        joined: None, joint: None,
        piece: None,
        jaws: None,
    }];
    (s, setup, op)
}

/// A rapid straight down at (x, y) from `top` to `bottom`, and back up.
fn plunge(op: &str, x: f64, y: f64, top: f64, bottom: f64) -> Arc<Toolpath> {
    Arc::new(Toolpath {
        moves: vec![mv(MoveKind::Rapid, [x, y, top]), mv(MoveKind::Rapid, [x, y, bottom]), mv(MoveKind::Rapid, [x, y, top])],
        ..(*through_the_plate(op, 0.0)).clone()
    })
}

/// The plate held in the test vise (G54), with the same vise twice more on the table, level with
/// it 200 and 400 mm further along X, in G55 and G56, each running a copy (several parts per run); a
/// vise listed that the setup does not have is left out. vise-2 stands `rise` mm higher (on a
/// riser). Returns the session, the setup, the operation and the holding vise's fixed jaw box
/// (WCS = design).
pub(crate) fn plate_in_three_vises(library: &std::path::Path) -> (crate::Session, String, String, cad_geom::Aabb3) {
    plate_in_three_vises_raised(library, 0.0)
}

fn plate_in_three_vises_raised(library: &std::path::Path, rise: f64) -> (crate::Session, String, String, cad_geom::Aabb3) {
    use solidcraft_doc::manufacture::model::{RunOn, WorkOffset};
    let (mut s, setup, op) = plate_in_vise(library);
    let i = s.doc.manufacture.setups.iter().position(|x| x.id == setup).unwrap();
    let su = &mut Arc::make_mut(&mut s.doc_mut().manufacture).setups[i];
    su.workholding[0].offset = Some(WorkOffset::G54);
    // Where the holding vise stands, so the others stand level with it, 200 and 400 along X.
    let held = solidcraft_cam_fixture::place(&su.workholding, &su.stock, None).unwrap().fixtures[0].frame;
    for (id, number, x, z) in [("vise-2", 55, 200.0, rise), ("vise-3", 56, 400.0, 0.0)] {
        let mut u = su.workholding[0].clone();
        u.id = id.into();
        u.at = Some(Frame { origin: [held.origin[0] + x, held.origin[1], held.origin[2] + z], ..held });
        u.offset = Some(WorkOffset::Standard { number });
        su.workholding.push(u);
        su.run_on.push(RunOn { use_id: id.into(), offset_place: None });
    }
    su.run_on.push(RunOn { use_id: "gone".into(), offset_place: None });
    assert_eq!(su.runs().len(), 3, "{:?}", su.run_findings());
    let su = s.doc.manufacture.setups[i].clone();
    let solids = crate::cmd::manufacture_fixture_solids::fixture_solids(&su, Some(library), None, &|| false).unwrap();
    let holder = su.workholding[0].use_id().to_string();
    let jaw = solids.solids.iter().find(|f| f.fixture == holder && f.body == "Fixed").expect("the holding vise's fixed jaw");
    let jaw = jaw.solid.exact_bounds().unwrap();
    (s, setup, op, jaw)
}

/// Three vises: a rapid down that is clear in the holding vise lands, in the copies, on the
/// holding vise's jaw (G55) and on vise-2's jaw (G56); each hit is named by its vise and offset,
/// none in G54, and the vise the setup does not have is never checked or named.
#[test]
fn a_rapid_clear_in_the_holding_vise_hits_the_jaws_beside_it_in_the_copies() {
    let library = crate::cmd::manufacture_fixture_solids::tests::folder();
    let (s, setup, op, jaw) = plate_in_three_vises(library.path());
    let (x, y) = ((jaw.min.x + jaw.max.x) / 2.0 - 200.0, (jaw.min.y + jaw.max.y) / 2.0);
    let down = plunge(&op, x, y, jaw.max.z + 30.0, jaw.max.z - 10.0);
    let check = coarse(&s, &setup, &[(op.clone(), down)], &never);
    let fixture_hits =
        |run: &str| check.hits.iter().filter(|h| matches!(h.kind, EventKind::FixtureCollision { .. }) && h.run.as_deref() == Some(run)).count();
    assert!(fixture_hits("in Vise (G55)") > 0, "{check:?}");
    assert!(fixture_hits("in Vise (G56)") > 0, "{check:?}");
    assert_eq!(fixture_hits("in Vise (G54)"), 0, "{check:?}");
    // Where: on the jaw it meets in the design (the holder's at x, vise-2's 200 further).
    for (run, at) in [("in Vise (G55)", x + 200.0), ("in Vise (G56)", x + 400.0)] {
        assert!(check.hits.iter().filter(|h| h.run.as_deref() == Some(run)).all(|h| (h.at.x - at).abs() <= 1e-6), "{run}: {check:?}");
    }
    let said = format!("{check:?}");
    assert!(!said.contains("gone"), "{said}");
    // The moves between vises go over the top of every vise and stock, and meet nothing.
    let over = check.link_height.expect("moves between vises");
    assert!(over > jaw.max.z, "{over} vs {jaw:?}");
    assert!(!check.hits.iter().any(|h| h.run.as_deref().is_some_and(|r| r.starts_with("on the way"))), "{check:?}");
}

/// A rapid across from the holding vise's stock toward the next copy meets that copy's stock,
/// said as the stock in vise (G55), not as a fixture or the part.
#[test]
fn a_rapid_into_the_next_copys_stock_is_named_as_that_stock() {
    let library = crate::cmd::manufacture_fixture_solids::tests::folder();
    let (s, setup, op, _) = plate_in_three_vises(library.path());
    // In the plate's stock box's height (z 0..21), from x 30 to 230 along y 20: into copy 2.
    let across = Arc::new(Toolpath {
        moves: vec![mv(MoveKind::Rapid, [30.0, 20.0, 40.0]), mv(MoveKind::Rapid, [100.0, 20.0, 40.0]), mv(MoveKind::Rapid, [100.0, 20.0, 40.0])],
        ..(*through_the_plate(&op, 0.0)).clone()
    });
    let check = coarse(&s, &setup, &[(op.clone(), across.clone())], &never);
    assert!(!check.hits.iter().any(|h| h.met.is_some()), "40 mm up clears every stock: {check:?}");
    let low = Arc::new(Toolpath {
        moves: vec![mv(MoveKind::Rapid, [30.0, 20.0, 40.0]), mv(MoveKind::Rapid, [30.0, 20.0, 10.0]), mv(MoveKind::Rapid, [230.0, 20.0, 10.0])],
        ..(*across).clone()
    });
    let check = coarse(&s, &setup, &[(op.clone(), low)], &never);
    assert!(check.hits.iter().any(|h| h.met.as_deref() == Some("the stock in Vise (G55)") && h.run.as_deref() == Some("in Vise (G54)")), "{check:?}");
}

/// The shortest stick-out clears what stands round the tool in every vise: down where nothing is
/// near in the holding vise, beside its jaw in the next one's copy.
#[test]
fn the_shortest_stick_out_clears_every_vise() {
    use solidcraft_doc::manufacture::model::{Holder, HolderSegment};
    let library = crate::cmd::manufacture_fixture_solids::tests::folder();
    let (mut s, setup, op, jaw) = plate_in_three_vises(library.path());
    let segments = vec![HolderSegment { height: 40.0, lower_diameter: 40.0, upper_diameter: 40.0 }];
    let tool = &mut Arc::make_mut(&mut s.doc_mut().manufacture).tools[0];
    (tool.flute_length, tool.shoulder_length, tool.body_length) = (12.0, 12.0, 150.0);
    tool.holder = Some(Holder { description: "h".into(), product_id: None, segments });
    // Its tip 30 mm under the jaw's top, 10 mm past the jaw's end.
    let down = plunge(&op, jaw.max.x + 10.0 - 200.0, (jaw.min.y + jaw.max.y) / 2.0, jaw.max.z + 60.0, jaw.max.z - 30.0);
    let least = 48.0 * 0.254;
    let options = PartCheckOptions { resolution: 0.5, pose_step: 2.0, tolerance: 0.05, ..PartCheckOptions::default() };
    let told = |s: &crate::Session| {
        let stock = [(op.clone(), Found { shortest: Some(least), hits: false })];
        let check = super::check_inner(s, &setup, &[(op.clone(), down.clone())], &never, &|_| {}, &options, Some(&stock)).unwrap();
        let [(_, around)] = &check.stick_outs[..] else { panic!("{:?}", check.stick_outs) };
        *around
    };
    let every = told(&s);
    assert!(every.fixtures && !every.hits && every.shortest.is_some_and(|x| x > 30.0 && x < 150.0), "{every:?}");
    Arc::make_mut(&mut s.doc_mut().manufacture).setups[0].run_on.clear();
    let one = told(&s);
    assert!(one.shortest.is_some_and(|x| x < 30.0), "{one:?} beside {every:?}");
}

/// vise-2 on a 200 mm riser: its copy's passes stand 200 mm higher than the holding vise's, so
/// the moves between vises go over the top of them there, not over the holder's, and the height is said in the holding vise's offset.
#[test]
fn the_moves_between_vises_go_over_a_raised_copys_passes() {
    let library = crate::cmd::manufacture_fixture_solids::tests::folder();
    let (s, setup, op, jaw) = plate_in_three_vises_raised(library.path(), 200.0);
    let (x, y) = ((jaw.min.x + jaw.max.x) / 2.0, (jaw.min.y + jaw.max.y) / 2.0 + 500.0);
    // Well clear of every vise in y, from 30 over the holder's jaw down to 10 under it.
    let down = plunge(&op, x, y, jaw.max.z + 30.0, jaw.max.z - 10.0);
    let check = coarse(&s, &setup, &[(op.clone(), down)], &never);
    let over = check.link_height.expect("moves between vises");
    assert!(over > jaw.max.z + 230.0, "{over} vs the raised copy's pass top {}", jaw.max.z + 230.0);
    assert_eq!(check.link_offset.as_deref(), Some("G54"));
}

/// A hole whose top is under the raw stock (a pocket's floor): the drill comes out of it the way it
/// went in before the program goes to the next vise, so nothing is met on the way.
#[test]
fn a_drill_comes_out_of_its_hole_before_it_goes_to_the_next_vise() {
    let library = crate::cmd::manufacture_fixture_solids::tests::folder();
    let (s, setup, op, _) = plate_in_three_vises(library.path());
    let cycle = MoveKind::Cycle { cycle: solidcraft_doc::manufacture::model::DrillCycle::Drill { dwell_s: 0.0 }, depth: 5.0, retract: 12.0 };
    let holes = Arc::new(Toolpath {
        moves: vec![
            mv(MoveKind::Rapid, [30.0, 20.0, 40.0]),
            mv(cycle.clone(), [30.0, 20.0, 10.0]),
            mv(MoveKind::Rapid, [45.0, 20.0, 40.0]),
            mv(cycle, [45.0, 20.0, 10.0]),
        ],
        ..(*through_the_plate(&op, 0.0)).clone()
    });
    let check = coarse(&s, &setup, &[(op, holes)], &never);
    assert!(check.link_height.is_some(), "{check:?}");
    assert!(!check.hits.iter().any(|h| h.run.as_deref().is_some_and(|r| r.starts_with("on the way"))), "{check:?}");
}

/// A toolpath on a tilted plane: the moves between vises out of and into it are not checked,
/// and it says so, so it reads as not fully checked (amber), never as clear.
#[test]
fn a_tilted_plane_in_several_vises_reads_as_not_fully_checked() {
    let library = crate::cmd::manufacture_fixture_solids::tests::folder();
    let (s, setup, op, jaw) = plate_in_three_vises(library.path());
    let (x, y) = ((jaw.min.x + jaw.max.x) / 2.0, (jaw.min.y + jaw.max.y) / 2.0 + 500.0);
    let down = plunge(&op, x, y, jaw.max.z + 30.0, jaw.max.z + 20.0);
    let tilted = Arc::new(Toolpath { work_plane: Some(([0.0; 3], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0])), ..(*down).clone() });
    let check = coarse(&s, &setup, &[(op.clone(), tilted)], &never);
    assert!(check.partly.iter().any(|(o, why)| *o == op && why.contains("moves between vises were not checked")), "{check:?}");
}

/// The moves between vises follow the post's own slots: a Manual NC entry
/// between two cuts and a left-out operation never break or add a move between vises; by tool
/// the cuts go in snake order, by part each part is finished before the next.
#[test]
fn the_moves_between_vises_follow_the_posts_order_past_manual_nc_and_left_out_entries() {
    use solidcraft_doc::manufacture::model::{RunOrder, Visit};
    let slots = [(Visit::Cuts, Some(0)), (Visit::Typed, None), (Visit::LeftOut, None), (Visit::Cuts, Some(1))];
    // By tool: cut 0 in runs 0, 1, 2; the entry once; cut 1 back in 2, 1, 0.
    let all = [Some(0), Some(1), Some(2)];
    assert_eq!(
        crate::cmd::manufacture_runs::link_pairs(&slots, &all, RunOrder::ByTool),
        vec![((0, 0), (0, 1)), ((0, 1), (0, 2)), ((1, 2), (1, 1)), ((1, 1), (1, 0))]
    );
    // By part: cut 0, the entry, cut 1 in run 0, then the same in run 1 and run 2.
    assert_eq!(crate::cmd::manufacture_runs::link_pairs(&slots, &all, RunOrder::ByPart), vec![((1, 0), (0, 1)), ((1, 1), (0, 2))]);
    // One run: nothing moves between vises.
    assert!(crate::cmd::manufacture_runs::link_pairs(&slots, &[Some(0)], RunOrder::ByTool).is_empty());
    // The third copy's vise could not be placed: the post still cuts it, so the snake still
    // turns there, and no move to, from or around it is checked.
    assert_eq!(
        crate::cmd::manufacture_runs::link_pairs(&slots, &[Some(0), Some(1), None], RunOrder::ByTool),
        vec![((0, 0), (0, 1)), ((1, 1), (1, 0))]
    );
    // The middle one: by part the post goes 0, then it, then 2; no move straight from 0 to 2.
    assert!(crate::cmd::manufacture_runs::link_pairs(&slots, &[Some(0), None, Some(1)], RunOrder::ByPart).is_empty());
}
