use std::sync::Arc;

use serde_json::json;
use solidcraft_cam_sim::EventKind;
use solidcraft_doc::manufacture::model::{
    Coolant, FixtureConfig, FixtureDef, FixtureKind, FixturePart, FixtureUse, Frame, ModelRef, MoveKind, Opening, PartRole, QuarterTurn, Toolpath,
};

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

/// The plate held in the boxes vise of `manufacture_fixture_solids::tests`, read from `library`.
fn plate_in_vise(library: &std::path::Path) -> (crate::Session, String, String) {
    use crate::cmd::manufacture_fixture_solids::tests::{plain, vise, write_vise};
    let hash = write_vise(library);
    let (mut s, setup) = plate();
    s.cam_fixture_folder = Some(library.to_string_lossy().into_owned());
    let floor = floor_face(&s);
    let op = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [floor], "passes": passes(20.0, 15.0)}));
    let i = s.doc.manufacture.setups.iter().position(|x| x.id == setup).unwrap();
    Arc::make_mut(&mut s.doc_mut().manufacture).setups[i].workholding =
        vec![FixtureUse { id: String::new(), def: vise(&hash), config: plain(), at: None, offset: None }];
    (s, setup, op)
}

/// The design's box of the vise's fixed jaw where the setup shows it, by its world name.
fn fixed_jaw_in_design(s: &crate::Session, setup: &str) -> (String, cad_geom::Aabb3) {
    let su = s.doc.manufacture.setups.iter().find(|x| x.id == setup).unwrap();
    let links: Vec<u64> = su.fixture_links.iter().flat_map(|l| l.occurrences.iter().copied()).collect();
    let hidden = &s.doc.visibility.hidden_bodies;
    let frames = s.placed_document().body_frames_with_source(&s.model.state());
    let (world, ..) = frames
        .iter()
        .find(|(w, source, _, path, _)| source == "Fixed" && path.iter().any(|o| links.contains(o)) && !hidden.contains(w))
        .expect("the fixed jaw is shown");
    let bounds = s.world_state().unwrap().body(world).unwrap().body.exact_bounds().unwrap();
    (world.clone(), bounds)
}

/// A rapid straight down at (x, y) from `top` to `bottom`, and back up.
fn plunge(op: &str, x: f64, y: f64, top: f64, bottom: f64) -> Arc<Toolpath> {
    Arc::new(Toolpath {
        moves: vec![mv(MoveKind::Rapid, [x, y, top]), mv(MoveKind::Rapid, [x, y, bottom]), mv(MoveKind::Rapid, [x, y, top])],
        ..(*through_the_plate(op, 0.0)).clone()
    })
}

fn hits_fixture(check: &PartCheck, x: f64, y: f64) -> bool {
    check.hits.iter().any(|h| matches!(h.kind, EventKind::FixtureCollision { .. }) && (h.at.x - x).abs() <= 1e-6 && (h.at.y - y).abs() <= 1e-6)
}

#[test]
fn a_rapid_into_a_library_vise_is_a_collision_shown_in_the_design_or_not() {
    let library = crate::cmd::manufacture_fixture_solids::tests::folder();
    let (mut s, setup, op) = plate_in_vise(library.path());
    run(&mut s, "cam.setup.fixtures_in_design", json!({"setup": setup}));
    let (_, jaw) = fixed_jaw_in_design(&s, &setup);
    let (x, y) = ((jaw.min.x + jaw.max.x) / 2.0, (jaw.min.y + jaw.max.y) / 2.0);
    let down = plunge(&op, x, y, jaw.max.z + 30.0, jaw.max.z - 10.0);
    // Shown in the design (a linked model): the jaw is hit, and nothing says it went unchecked.
    let check = coarse(&s, &setup, &[(op.clone(), down.clone())], &never);
    assert!(hits_fixture(&check, x, y), "{check:?}");
    assert!(!check.partly.iter().any(|(_, why)| why.contains("not checked")), "{check:?}");
    // The same rapid stopping above the jaw meets nothing.
    let above = plunge(&op, x, y, jaw.max.z + 30.0, jaw.max.z + 5.0);
    assert!(coarse(&s, &setup, &[(op.clone(), above)], &never).hits.is_empty());
    // Read from the library instead (the links forgotten): the same hit, where the setup puts it.
    let i = s.doc.manufacture.setups.iter().position(|x| x.id == setup).unwrap();
    Arc::make_mut(&mut s.doc_mut().manufacture).setups[i].fixture_links.clear();
    let check = coarse(&s, &setup, &[(op.clone(), down)], &never);
    assert!(hits_fixture(&check, x, y), "{check:?}");
}

#[test]
fn a_linked_vise_is_checked_where_the_design_has_it() {
    let library = crate::cmd::manufacture_fixture_solids::tests::folder();
    let (mut s, setup, op) = plate_in_vise(library.path());
    run(&mut s, "cam.setup.fixtures_in_design", json!({"setup": setup}));
    let (_, jaw) = fixed_jaw_in_design(&s, &setup);
    let (x, y) = ((jaw.min.x + jaw.max.x) / 2.0, (jaw.min.y + jaw.max.y) / 2.0);
    // Its library model gone: the jaw shown in the design is still checked and hit.
    std::fs::remove_file(library.path().join("vise.step")).unwrap();
    let check = coarse(&s, &setup, &[(op.clone(), plunge(&op, x, y, jaw.max.z + 30.0, jaw.max.z - 10.0))], &never);
    assert!(hits_fixture(&check, x, y), "{check:?}");
    assert!(!check.partly.iter().any(|(_, why)| why.contains("not checked")), "{check:?}");
}

#[test]
fn a_library_vise_with_no_model_and_no_design_link_is_named_unchecked_for_every_operation() {
    let library = crate::cmd::manufacture_fixture_solids::tests::folder();
    let (mut s, setup, op) = plate_in_vise(library.path());
    let floor = floor_face(&s);
    let second = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [floor], "passes": passes(20.0, 15.0)}));
    std::fs::remove_file(library.path().join("vise.step")).unwrap();
    let paths = [(op.clone(), through_the_plate(&op, 0.0)), (second.clone(), through_the_plate(&second, 0.0))];
    let check = coarse(&s, &setup, &paths, &never);
    for o in [&op, &second] {
        assert!(check.partly.iter().any(|(x, why)| x == o && why.contains("fixture vise was not checked")), "{o}: {check:?}");
    }
    assert!(check.unchecked.is_empty(), "the part WAS checked: {check:?}");
    assert!(!check.hits.iter().any(|h| matches!(h.kind, EventKind::FixtureCollision { .. })), "{check:?}");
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
        jaw_set: None,
        plain_jaws: false,
        gripper: false,
        opening: Opening::ToStock,
        grip: None,
        turn: QuarterTurn::R0,
        on: None,
        parallels: None,
    };
    let i = s.doc.manufacture.setups.iter().position(|x| x.id == setup).unwrap();
    std::sync::Arc::make_mut(&mut s.doc_mut().manufacture).setups[i].workholding.push(FixtureUse {
        id: String::new(),
        def,
        config,
        at: None,
        offset: None,
    });
    let check = coarse(&s, &setup, &[(op.clone(), through_the_plate(&op, 0.0))], &never);
    assert!(check.partly.iter().any(|(o, why)| *o == op && why.contains("fixture vise was not checked")), "{check:?}");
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
    let op = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "parallel3d", "faces": [], "stepover": 1.0, "angle": 0.0}));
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

/// The plate held in the test vise (G54), with the same vise twice more on the table, level with
/// it 200 and 400 mm further along X, in G55 and G56, each running a copy (several parts per run, plan #608); a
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
    assert!(fixture_hits("in vise-2 (G55)") > 0, "{check:?}");
    assert!(fixture_hits("in vise-3 (G56)") > 0, "{check:?}");
    assert_eq!(fixture_hits("in vise (G54)"), 0, "{check:?}");
    // Where: on the jaw it meets in the design (the holder's at x, vise-2's 200 further).
    for (run, at) in [("in vise-2 (G55)", x + 200.0), ("in vise-3 (G56)", x + 400.0)] {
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
/// said as the stock in vise-2 (G55), not as a fixture or the part.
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
    assert!(
        check.hits.iter().any(|h| h.met.as_deref() == Some("the stock in vise-2 (G55)") && h.run.as_deref() == Some("in vise (G54)")),
        "{check:?}"
    );
}

/// vise-2 on a 200 mm riser: its copy's passes stand 200 mm higher than the holding vise's, so
/// the moves between vises go over the top of them there, not over the holder's (Verify Vera on
/// #631), and the height is said in the holding vise's offset.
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

/// The moves between vises follow the post's own slots (Verify Vera on #631): a Manual NC entry
/// between two cuts and a left-out operation never break or add a move between vises; by tool
/// the cuts go in snake order, by part each part is finished before the next.
#[test]
fn the_moves_between_vises_follow_the_posts_order_past_manual_nc_and_left_out_entries() {
    use solidcraft_doc::manufacture::model::{RunOrder, Visit};
    let slots = [(Visit::Cuts, Some(0)), (Visit::Typed, None), (Visit::LeftOut, None), (Visit::Cuts, Some(1))];
    // By tool: cut 0 in runs 0, 1, 2; the entry once; cut 1 back in 2, 1, 0.
    let all = [Some(0), Some(1), Some(2)];
    assert_eq!(super::link_pairs(&slots, &all, RunOrder::ByTool), vec![((0, 0), (0, 1)), ((0, 1), (0, 2)), ((1, 2), (1, 1)), ((1, 1), (1, 0))]);
    // By part: cut 0, the entry, cut 1 in run 0, then the same in run 1 and run 2.
    assert_eq!(super::link_pairs(&slots, &all, RunOrder::ByPart), vec![((1, 0), (0, 1)), ((1, 1), (0, 2))]);
    // One run: nothing moves between vises.
    assert!(super::link_pairs(&slots, &[Some(0)], RunOrder::ByTool).is_empty());
    // The third copy's vise could not be placed: the post still cuts it, so the snake still
    // turns there, and no move to, from or around it is checked (Verify Vera on #631).
    assert_eq!(super::link_pairs(&slots, &[Some(0), Some(1), None], RunOrder::ByTool), vec![((0, 0), (0, 1)), ((1, 1), (1, 0))]);
    // The middle one: by part the post goes 0, then it, then 2; no move straight from 0 to 2.
    assert!(super::link_pairs(&slots, &[Some(0), None, Some(1)], RunOrder::ByPart).is_empty());
}
