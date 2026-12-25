use serde_json::{Value, json};
use solidcraft_doc::manufacture::model::rough_leaves;

use super::super::manufacture_toolpath::tests::{add_op, end_mill, floor_face, plate, run};
use super::*;

fn passes(top: f64, bottom: f64, walls: f64, floors: f64) -> Value {
    json!({"top": top, "bottom": bottom, "stepdown": 2.5, "stepover": 4.0, "radial_stock_to_leave": walls, "axial_stock_to_leave": floors,
           "clearance_height": 35.0, "retract_height": 25.0, "ramp_angle": null, "lead_radius": 0.0})
}

fn pocket(floor: &str, p: Value) -> Value {
    json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [floor], "passes": p})
}

fn contour(edges: &[String], side: &str, p: Value) -> Value {
    json!({"kind": "three_axis", "strategy": "contour2d", "edges": edges, "side": side, "passes": p})
}

/// The edge of Part along y = `y` at height 15, a pocket floor's front.
fn floor_edge(s: &Session, y: f64) -> String {
    let st = s.world_state().unwrap();
    let b = st.body("Part").unwrap();
    let edges = b.body.edge_faces_and_points();
    let i = edges.iter().position(|(_, p)| p.len() >= 2 && p.iter().all(|p| (p.z - 15.0).abs() < 1e-9 && (p.y - y).abs() < 1e-9)).unwrap();
    super::super::manufacture_toolpath::format_geometry_ref("Part", &solidcraft_doc::naming::edge_names(b)[i])
}

fn read(s: &Session, setup: &str, editing: Option<&str>, kind: &Value) -> FinishAfter {
    let kind: OperationKind = serde_json::from_value(kind.clone()).unwrap();
    begin_finish_after(s, setup, editing, "T1", &kind).expect("something to read").run(&AtomicBool::new(false)).unwrap()
}

/// Which toolpaths before `kind`, a new one, it finishes: (walls, floors) of each.
fn before(s: &Session, setup: &str, kind: &Value) -> Vec<(bool, bool)> {
    read(s, setup, None, kind).before.iter().map(|c| (c.wall, c.floor)).collect()
}

/// A pocket cut to size is offered stock on its walls for a contour after it, on its floor too
/// for a pocket, matched by where they cut: the one picks a floor, the other its edge.
#[test]
fn a_finish_is_matched_by_the_walls_and_floors_it_cuts_again() {
    let (mut s, setup) = plate();
    let (floor, edge) = (floor_face(&s), floor_edge(&s, 10.0));
    let rough = add_op(&mut s, &setup, pocket(&floor, passes(21.0, 15.0, 0.0, 0.0)));
    let edges = std::slice::from_ref(&edge);
    let finish = |top: f64, bottom: f64| contour(edges, "inside", passes(top, bottom, 0.0, 0.0));
    let found = read(&s, &setup, None, &finish(21.0, 15.0)).before;
    assert_eq!(found.len(), 1);
    assert_eq!((found[0].operation.as_str(), found[0].wall, found[0].floor), (rough.as_str(), true, false));
    assert!((found[0].leaves - rough_leaves(10.0)).abs() < 1e-12);
    assert_eq!(before(&s, &setup, &pocket(&floor, passes(21.0, 15.0, 0.0, 0.0))), [(true, true)]);

    // One that starts lower, stops higher, runs on the other side of the wall, or leaves as much.
    assert_eq!(before(&s, &setup, &finish(18.0, 15.0)), []);
    assert_eq!(before(&s, &setup, &finish(21.0, 16.0)), []);
    assert_eq!(before(&s, &setup, &contour(edges, "outside", passes(21.0, 15.0, 0.0, 0.0))), []);
    assert_eq!(before(&s, &setup, &contour(edges, "inside", passes(21.0, 15.0, 0.6, 0.0))), []);
    // One that starts higher and goes deeper still finishes the wall.
    assert_eq!(before(&s, &setup, &finish(22.0, 14.0)), [(true, false)]);

    // Its clearance from a fixture: read at its saved number.
    let mut high = pocket(&floor, passes(21.0, 15.0, 0.0, 0.0));
    let at = |z: f64| json!({"from": {"kind": "absolute"}, "offset": z});
    high["passes"]["height_refs"] =
        json!({"top": at(21.0), "bottom": at(15.0), "clearance": {"from": {"kind": "fixture_top"}, "offset": 5.0}, "retract": at(25.0)});
    run(&mut s, "cam.operation.update", json!({"operation": rough, "kind": high}));
    assert_eq!(before(&s, &setup, &finish(21.0, 15.0)), [(true, false)]);

    // The rough one off, or leaving stock already: nothing to offer.
    run(&mut s, "cam.operation.update", json!({"operation": rough, "suppressed": true}));
    assert_eq!(before(&s, &setup, &finish(21.0, 15.0)), []);
    run(&mut s, "cam.operation.update", json!({"operation": rough, "suppressed": false, "kind": pocket(&floor, passes(21.0, 15.0, 0.4, 0.4))}));
    assert_eq!(before(&s, &setup, &finish(21.0, 15.0)), []);
}

/// Stock is offered only where every wall is cut again: a finish of one of two pockets leaves the
/// other's walls standing. A second finish makes it whole.
#[test]
fn a_finish_of_some_of_the_walls_is_none_until_another_cuts_the_rest() {
    let (mut s, setup) = plate();
    run(&mut s, "solid.box", json!({"length": 20, "width": 11, "height": 5, "corner": [35, 27, 15], "operation": "cut", "targets": ["Part"]}));
    let (one, two) = (floor_edge(&s, 10.0), floor_edge(&s, 27.0));
    let finish = |edge: &String| contour(std::slice::from_ref(edge), "inside", passes(21.0, 15.0, 0.0, 0.0));
    let both = [one.clone(), two.clone()];
    let kind = contour(&both, "inside", passes(21.0, 15.0, 0.0, 0.0));
    let rough = add_op(&mut s, &setup, kind);
    assert_eq!(before(&s, &setup, &finish(&one)), []);
    let first = add_op(&mut s, &setup, finish(&one));
    assert_eq!(before(&s, &setup, &finish(&two)), [(true, false)]);
    run(&mut s, "cam.operation.update", json!({"operation": first, "suppressed": true}));
    assert_eq!(before(&s, &setup, &finish(&two)), []);

    // What is left on it: some of it cut again is not all of it.
    let leaving = contour(&both, "inside", passes(21.0, 15.0, 0.4, 0.0));
    run(&mut s, "cam.operation.update", json!({"operation": rough, "kind": leaving}));
    assert_eq!(read(&s, &setup, Some(&rough), &leaving).wall, After::Nothing);
    run(&mut s, "cam.operation.update", json!({"operation": first, "suppressed": false}));
    assert_eq!(read(&s, &setup, Some(&rough), &leaving).wall, After::Unsure);
    run(&mut s, "cam.operation.create", json!({"setup": setup, "tool": "T1", "name": "Second finish", "kind": finish(&two)}));
    let After::Finished(names) = read(&s, &setup, Some(&rough), &leaving).wall else { panic!("all of it is cut again") };
    assert_eq!((names.len(), names[1].as_str()), (2, "Second finish"));
}

/// The finish's tool has to get where the first one did (Verify Vera, 2026-12-23): a wider one
/// leaves the pocket's corners, and one with a rounder end the foot of its walls.
#[test]
fn a_finish_that_cannot_reach_what_was_cut_is_offered_nothing() {
    let (mut s, setup) = plate();
    let mill = |id: &str, diameter: f64, corner: f64, kind: &str| {
        let mut t = end_mill(id);
        let number = id[1..].parse::<u32>().unwrap();
        (t["number"], t["length_offset"], t["diameter_offset"]) = (json!(number), json!(number), json!(number));
        (t["diameter"], t["shaft_diameter"], t["corner_radius"], t["kind"]) = (json!(diameter), json!(diameter), json!(corner), json!(kind));
        t
    };
    let tools = [
        mill("T2", 6.0, 0.0, "flat_end_mill"),
        mill("T3", 6.0, 1.0, "bull_nose_end_mill"),
        mill("T4", 6.0, 3.0, "ball_end_mill"),
        mill("T5", 5.0, 0.0, "flat_end_mill"),
    ];
    run(&mut s, "cam.tools.add", json!({"tools": tools}));
    let (floor, edge) = (floor_face(&s), floor_edge(&s, 10.0));
    let cut = pocket(&floor, passes(21.0, 15.0, 0.0, 0.0));
    let rough = add_op(&mut s, &setup, cut.clone());
    let with = |s: &mut Session, first: &str, then: &str, kind: &Value| {
        // An update that changes nothing is refused.
        if s.doc.manufacture.setups[0].operations[0].tool != first {
            run(s, "cam.operation.update", json!({"operation": rough, "tool": first}));
        }
        let kind: OperationKind = serde_json::from_value(kind.clone()).unwrap();
        let found = begin_finish_after(s, &setup, None, then, &kind).unwrap().run(&AtomicBool::new(false)).unwrap();
        found.before.iter().map(|c| (c.wall, c.floor)).collect::<Vec<_>>()
    };
    let finish = |bottom: f64| contour(std::slice::from_ref(&edge), "inside", passes(21.0, bottom, 0.0, 0.0));
    // The same size, a smaller one, a wider one.
    assert_eq!(with(&mut s, "T2", "T2", &finish(15.0)), [(true, false)]);
    assert_eq!(with(&mut s, "T2", "T5", &finish(15.0)), [(true, false)]);
    assert_eq!(with(&mut s, "T2", "T1", &finish(15.0)), []);
    // A bull or ball nose after a flat one, until it goes deeper by its corner; never for the floor.
    assert_eq!(with(&mut s, "T2", "T3", &finish(15.0)), []);
    assert_eq!(with(&mut s, "T2", "T3", &finish(14.0)), [(true, false)]);
    assert_eq!(with(&mut s, "T2", "T4", &finish(15.0)), []);
    assert_eq!(with(&mut s, "T2", "T3", &cut), []);
    assert_eq!(with(&mut s, "T3", "T3", &cut), [(true, true)]);
    assert_eq!(with(&mut s, "T3", "T2", &cut), [(true, true)]);

    // What the pocket leaves: the wider contour after it takes some, which is not all of it.
    let leaving = pocket(&floor, passes(21.0, 15.0, 0.4, 0.0));
    run(&mut s, "cam.operation.update", json!({"operation": rough, "tool": "T2", "kind": leaving}));
    add_op(&mut s, &setup, finish(15.0));
    let kind: OperationKind = serde_json::from_value(leaving).unwrap();
    let after = begin_finish_after(&s, &setup, Some(&rough), "T2", &kind).unwrap().run(&AtomicBool::new(false)).unwrap();
    assert_eq!(after.wall, After::Unsure);
}

/// A wider tool is a finish where no corner is tighter than it: round the outside of a block.
#[test]
fn a_wider_finish_counts_where_it_gets_everywhere() {
    let (mut s, setup) = plate();
    let mut small = end_mill("T2");
    (small["number"], small["diameter"], small["shaft_diameter"]) = (json!(2), json!(6.0), json!(6.0));
    run(&mut s, "cam.tools.add", json!({"tools": [small]}));
    let st = s.world_state().unwrap();
    let b = st.body("Part").unwrap();
    let edges = b.body.edge_faces_and_points();
    let i = edges.iter().position(|(_, p)| p.len() >= 2 && p.iter().all(|p| p.z.abs() < 1e-9 && p.y.abs() < 1e-9)).unwrap();
    let edge = super::super::manufacture_toolpath::format_geometry_ref("Part", &solidcraft_doc::naming::edge_names(b)[i]);
    let round = contour(&[edge], "outside", passes(21.0, 0.0, 0.0, 0.0));
    let first = add_op(&mut s, &setup, round.clone());
    run(&mut s, "cam.operation.update", json!({"operation": first, "tool": "T2"}));
    assert_eq!(before(&s, &setup, &round), [(true, false)]);
}

/// A finish edited by hand, one that leaves tabs, or one that is off may not cut all of a wall.
#[test]
fn an_edited_a_tabbed_or_a_suppressed_finish_is_not_counted_on() {
    let (mut s, setup) = plate();
    let (floor, edge) = (floor_face(&s), floor_edge(&s, 10.0));
    let edges = std::slice::from_ref(&edge);
    let rough = add_op(&mut s, &setup, pocket(&floor, passes(21.0, 15.0, 0.0, 0.0)));
    let finish = contour(edges, "inside", passes(21.0, 15.0, 0.0, 0.0));
    let mut tabbed = finish.clone();
    tabbed["tabs"] = json!({"width": 6.0, "height": 1.0});
    assert_eq!(before(&s, &setup, &tabbed), []);
    let last = add_op(&mut s, &setup, finish.clone());
    let offered = |s: &Session| read(s, &setup, Some(&last), &finish).before.len();
    assert_eq!(offered(&s), 1);
    run(&mut s, "cam.operation.update", json!({"operation": last, "suppressed": true}));
    assert_eq!(offered(&s), 0);
    run(&mut s, "cam.operation.update", json!({"operation": last, "suppressed": false}));
    let edits = |s: &mut Session, edits: Value| {
        std::sync::Arc::make_mut(&mut s.doc_mut().manufacture).setups[0].operations[1].edits = serde_json::from_value(edits).unwrap();
    };
    let trim = |on: bool| json!([{"id": "e1", "on": on, "edit": "trim", "boundary": {"boundary": "geometry", "refs": [floor]}, "keep": "inside"}]);
    edits(&mut s, trim(true));
    assert_eq!(offered(&s), 0);
    edits(&mut s, trim(false));
    assert_eq!(offered(&s), 1, "an edit turned off changes nothing");
    edits(&mut s, trim(true));

    // From the pocket's side, once it leaves stock: not said to be finished, nor left for good.
    let leaving = pocket(&floor, passes(21.0, 15.0, 0.4, 0.0));
    run(&mut s, "cam.operation.update", json!({"operation": rough, "kind": leaving}));
    let wall = |s: &Session| read(s, &setup, Some(&rough), &leaving).wall;
    assert_eq!(wall(&s), After::Unsure, "edited");
    edits(&mut s, json!([]));
    run(&mut s, "cam.operation.update", json!({"operation": last, "kind": tabbed}));
    assert_eq!(wall(&s), After::Unsure, "tabs");
    run(&mut s, "cam.operation.update", json!({"operation": last, "kind": finish}));
    assert!(matches!(wall(&s), After::Finished(_)));
}

/// Nothing is said about stock an adaptive, or another kind this can't read, may take off.
#[test]
fn a_toolpath_that_cannot_be_read_leaves_it_unsaid() {
    let (mut s, setup) = plate();
    let floor = floor_face(&s);
    let leaving = pocket(&floor, passes(21.0, 15.0, 0.4, 0.4));
    let rough = add_op(&mut s, &setup, leaving.clone());
    let mut adaptive = pocket(&floor, passes(21.0, 15.0, 0.0, 0.0));
    (adaptive["strategy"], adaptive["optimal_load"], adaptive["from_outside"]) = (json!("adaptive2d"), json!(1.0), json!(false));
    add_op(&mut s, &setup, adaptive);
    let got = read(&s, &setup, Some(&rough), &leaving);
    assert_eq!((got.wall, got.floor), (After::Unsure, After::Unsure));
}

/// The earlier toolpath leaves its stock only with the finish saved, and one undo takes back both.
#[test]
fn stock_left_for_a_finish_is_saved_and_undone_with_it() {
    let (mut s, setup) = plate();
    let (floor, edge) = (floor_face(&s), floor_edge(&s, 10.0));
    let rough = add_op(&mut s, &setup, pocket(&floor, passes(21.0, 15.0, 0.0, 0.0)));
    let left = |s: &Session| {
        let ops = &s.doc.manufacture.setups[0].operations;
        let OperationKind::ThreeAxis(Strategy::Pocket2d { passes, .. }) = &ops[0].kind else { panic!("the pocket") };
        (ops.len(), passes.radial_stock_to_leave, passes.axial_stock_to_leave)
    };
    let finish = contour(&[edge], "inside", passes(21.0, 15.0, 0.0, 0.0));
    let create = |leave_on: Value| json!({"setup": setup, "tool": "T1", "kind": finish, "leave_on": leave_on});

    // Refused whole: nothing is saved, nothing changed.
    for bad in [
        json!([{"operation": "nobody", "walls": 0.4}]),
        json!([{"operation": rough, "walls": -0.4}]),
        json!([{"operation": rough, "walls": 0.4}, {"operation": rough, "floors": 0.4}]),
    ] {
        assert!(s.execute("cam.operation.create", &create(bad.clone())).is_err(), "{bad}");
        assert_eq!(left(&s), (1, 0.0, 0.0), "{bad}");
    }
    let made = run(&mut s, "cam.operation.create", create(json!([{"operation": rough, "walls": 0.4, "floors": null}])));
    assert_eq!(left(&s), (2, 0.4, 0.0));
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(left(&s), (1, 0.0, 0.0));
    s.execute("edit.redo", &json!({})).unwrap();

    // Editing the finish alone may change just the one before it; never one after, and never a
    // contour's floor.
    let contour = made["operation"].clone();
    run(&mut s, "cam.operation.update", json!({"operation": contour, "leave_on": [{"operation": rough, "walls": 0.2}]}));
    assert_eq!(left(&s), (2, 0.2, 0.0));
    assert!(s.execute("cam.operation.update", &json!({"operation": rough, "leave_on": [{"operation": contour, "walls": 0.2}]})).is_err());
    let last = add_op(&mut s, &setup, finish.clone());
    assert!(s.execute("cam.operation.update", &json!({"operation": last, "leave_on": [{"operation": contour, "floors": 0.2}]})).is_err());
}
