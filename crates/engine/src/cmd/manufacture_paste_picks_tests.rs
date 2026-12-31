use serde_json::{Value, json};
use solidcraft_doc::manufacture::model::{Boundary3d, LoopSide, PasteCheck, Pasted};

use super::*;
use crate::cmd::manufacture_paste::look;
use crate::cmd::manufacture_toolpath::tests::{add_op, end_mill};

fn run(s: &mut Session, id: &str, p: Value) -> Value {
    s.execute(id, &p).unwrap_or_else(|e| panic!("{id}: {e}"))
}

/// A made-up plate 60 x 40 x 20 called `name`, its corner at `at`, with a pocket 5 deep from (30, 10)
/// `pocket` long, and holes 6 across through it at `holes`. `turned`: the holes are cut before the
/// pocket, and last first, so the faces have other names.
fn plate(name: &str, at: [f64; 3], pocket: f64, holes: &[[f64; 2]], turned: bool) -> (Session, String) {
    let mut s = Session::default();
    if turned {
        run(&mut s, "solid.box", json!({"length": 5, "width": 5, "height": 5, "corner": [500, 0, 0], "operation": "new", "body_name": "Other"}));
    }
    let [x, y, z] = at;
    run(&mut s, "solid.box", json!({"length": 60, "width": 40, "height": 20, "corner": at, "operation": "new", "body_name": name}));
    let cut_pocket = |s: &mut Session| {
        run(s, "solid.box", json!({"length": pocket, "width": 20, "height": 5, "corner": [x + 30.0, y + 10.0, z + 15.0], "operation": "cut", "targets": [name]}));
    };
    if !turned {
        cut_pocket(&mut s);
    }
    let mut holes = holes.to_vec();
    if turned {
        holes.reverse();
    }
    for [hx, hy] in holes {
        run(&mut s, "solid.cylinder", json!({"radius": 3, "height": 30, "base": [x + hx, y + hy, z + 25.0], "axis": [0, 0, -1], "operation": "cut", "targets": [name]}));
    }
    if turned {
        cut_pocket(&mut s);
    }
    run(&mut s, "cam.tools.add", json!({"tools": [end_mill("T1")]}));
    let around = json!({"side": 2.0, "top": 1.0, "bottom": 0.0});
    let setup = run(&mut s, "cam.setup.create", json!({"op_number": 10, "part_bodies": [name], "stock_around": around}));
    let setup = setup["setup"].as_str().unwrap().to_string();
    (s, setup)
}

const HOLES: [[f64; 2]; 2] = [[10.0, 10.0], [10.0, 30.0]];

/// The faces of `name` whose surface `pick` takes.
fn faces(s: &Session, name: &str, pick: impl Fn(&FaceSurface) -> bool) -> Vec<String> {
    let st = s.world_state().unwrap();
    let b = st.body(name).unwrap();
    let names = naming::face_names(b);
    let is = |i: &usize| solidcraft_kernel::face_surface(&b.body, *i).is_some_and(|f| pick(&f));
    (0..names.len()).filter(is).map(|i| format_geometry_ref(name, &names[i])).collect()
}

fn floor(s: &Session, name: &str) -> String {
    let up = |f: &FaceSurface| matches!(f, FaceSurface::Plane { normal, point } if normal.z > 0.99 && (point.z - 15.0).abs() < 1e-6);
    faces(s, name, up).remove(0)
}

fn walls(s: &Session, name: &str) -> Vec<String> {
    faces(s, name, |f| matches!(f, FaceSurface::Cylinder { radius, .. } if (radius - 3.0).abs() < 1e-6))
}

fn passes(bottom: f64) -> Value {
    json!({"top": 20.0, "bottom": bottom, "stepdown": 2.0, "stepover": 2.0, "radial_stock_to_leave": 0.0, "axial_stock_to_leave": 0.0,
        "clearance_height": 35.0, "retract_height": 25.0, "ramp_angle": null, "lead_radius": 0.0})
}

fn pocket(s: &mut Session, setup: &str, faces: &[String]) -> String {
    add_op(s, setup, json!({"kind": "three_axis", "strategy": "pocket2d", "faces": faces, "passes": passes(15.0)}))
}

fn drill(s: &mut Session, setup: &str, holes: &[String]) -> String {
    add_op(s, setup, json!({"kind": "three_axis", "strategy": "drill", "holes": holes, "cycle": {"cycle": "drill", "dwell_s": 0.0}}))
}

fn copied(s: &mut Session, op: &str) -> String {
    run(s, "cam.operation.copy", json!({"operations": [op]}))["text"].as_str().unwrap().to_string()
}

/// Pastes `text`: the toolpath made, and what was said.
fn pasted(s: &mut Session, text: &str, setup: &str) -> (Operation, Vec<Value>) {
    let r = run(s, "cam.operation.paste", json!({"text": text, "setup": setup}));
    let id = r["operations"][0].as_str().unwrap();
    let (si, oi) = s.doc.manufacture.find_operation(id).unwrap();
    (s.doc.manufacture.setups[si].operations[oi].clone(), r["notes"].as_array().unwrap().clone())
}

fn checks(op: &Operation) -> Vec<PasteCheck> {
    op.pasted.as_ref().map(Pasted::checks).unwrap_or_default()
}

fn picked(op: &Operation) -> Vec<String> {
    let kind = serde_json::to_value(&op.kind).unwrap();
    let mut out = Vec::new();
    picks(&kind, "", &mut out);
    out.into_iter().map(str::to_string).collect()
}

#[test]
fn the_same_part_in_another_design_is_picked_by_its_shape_whatever_its_faces_are_called() {
    let (mut a, setup) = plate("Part", [0.0; 3], 20.0, &HOLES, false);
    let (on_floor, on_holes) = (floor(&a, "Part"), walls(&a, "Part"));
    let cut = pocket(&mut a, &setup, &[on_floor]);
    let holes = drill(&mut a, &setup, &on_holes);
    let (mut b, there) = plate("Widget", [0.0; 3], 20.0, &HOLES, true);
    let text = copied(&mut a, &cut);
    let (op, notes) = pasted(&mut b, &text, &there);
    assert_eq!(picked(&op), [floor(&b, "Widget")]);
    assert_eq!((checks(&op), notes.len()), (vec![], 0), "{notes:?}");
    assert!(run(&mut b, "cam.operation.generate", json!({"operation": op.id})).to_string().contains("generated"));
    let text = copied(&mut a, &holes);
    let (op, _) = pasted(&mut b, &text, &there);
    let (mut here, mut all) = (picked(&op), walls(&b, "Widget"));
    here.sort();
    all.sort();
    assert_eq!(here, all);
    assert!(checks(&op).is_empty());
}

#[test]
fn a_bigger_floor_in_the_same_plane_is_not_the_one_picked_and_nothing_is_cut_until_one_is() {
    let (mut a, setup) = plate("Part", [0.0; 3], 20.0, &HOLES, false);
    let at = floor(&a, "Part");
    let cut = pocket(&mut a, &setup, std::slice::from_ref(&at));
    let text = copied(&mut a, &cut);
    // The same names, but the pocket is 2 longer.
    let (mut b, there) = plate("Part", [0.0; 3], 22.0, &HOLES, false);
    assert_eq!(floor(&b, "Part"), at, "a name would have found it");
    let (op, _) = pasted(&mut b, &text, &there);
    assert!(picked(&op).is_empty());
    assert_eq!(checks(&op), [PasteCheck::Picks { missing: 1, of: 1 }]);
    let why = b.execute("cam.operation.generate", &json!({"operation": op.id})).expect_err("nothing is cut").to_string();
    assert!(why.contains("not on the part this setup cuts"), "{why}");
    // Picked again and saved: it is made.
    let kind = json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [at], "passes": passes(15.0)});
    run(&mut b, "cam.operation.update", json!({"operation": op.id, "kind": kind, "looked_at": true}));
    let made = run(&mut b, "cam.operation.generate", json!({"operation": op.id}));
    assert!(!made.to_string().contains("not on the part"), "{made}");
}

#[test]
fn a_part_moved_ten_thousandths_and_more_is_not_guessed_at() {
    let (mut a, setup) = plate("Part", [0.0; 3], 20.0, &HOLES, false);
    let on_holes = walls(&a, "Part");
    let holes = drill(&mut a, &setup, &on_holes);
    let text = copied(&mut a, &holes);
    let (mut b, there) = plate("Part", [0.254, 0.0, 0.0], 20.0, &HOLES, false);
    let (op, _) = pasted(&mut b, &text, &there);
    assert!(picked(&op).is_empty() && matches!(checks(&op)[0], PasteCheck::Picks { missing: 2, of: 2 }), "{:?}", checks(&op));
}

#[test]
fn some_holes_gone_leaves_the_others_and_says_how_many() {
    let (mut a, setup) = plate("Part", [0.0; 3], 20.0, &HOLES, false);
    let on_holes = walls(&a, "Part");
    let holes = drill(&mut a, &setup, &on_holes);
    let text = copied(&mut a, &holes);
    let (mut b, there) = plate("Part", [0.0; 3], 20.0, &HOLES[..1], false);
    let (op, _) = pasted(&mut b, &text, &there);
    assert_eq!(picked(&op), walls(&b, "Part"));
    assert_eq!(checks(&op), [PasteCheck::Picks { missing: 1, of: 2 }]);
    assert!(!op.pasted.unwrap().no_picks);
}

#[test]
fn holes_picked_by_size_are_all_of_that_size_on_the_other_part() {
    let (mut a, setup) = plate("Part", [0.0; 3], 20.0, &HOLES, false);
    let on_holes = walls(&a, "Part");
    let holes = drill(&mut a, &setup, &on_holes);
    run(&mut a, "cam.operation.update", json!({"operation": holes, "same_size": {"sizes": [6.0]}}));
    let text = copied(&mut a, &holes);
    // Three others, none where the first part has one.
    let (mut b, there) = plate("Part", [0.0; 3], 20.0, &[[12.0, 8.0], [12.0, 20.0], [20.0, 33.0]], false);
    let (op, notes) = pasted(&mut b, &text, &there);
    assert_eq!(picked(&op).len(), 3);
    assert!(checks(&op).is_empty());
    assert!(notes[0].as_str().unwrap().ends_with("3 holes of its size here"), "{notes:?}");
    // None of the size: what it picked is missing.
    let (mut c, there) = plate("Part", [0.0; 3], 20.0, &[], false);
    let (op, _) = pasted(&mut c, &text, &there);
    assert_eq!(checks(&op), [PasteCheck::Picks { missing: 2, of: 2 }]);
}

#[test]
fn a_height_from_a_face_that_is_not_here_stays_as_a_number_to_check() {
    let (mut a, setup) = plate("Part", [0.0; 3], 20.0, &HOLES, false);
    let at = floor(&a, "Part");
    let mut passes = passes(15.0);
    passes["height_refs"] = json!({"top": {"from": {"kind": "stock_top"}, "offset": 0.0}, "bottom": {"from": {"kind": "face", "face": at}, "offset": 0.0},
        "clearance": {"from": {"kind": "top"}, "offset": 15.0}, "retract": {"from": {"kind": "top"}, "offset": 5.0}});
    let cut = add_op(&mut a, &setup, json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [at], "passes": passes}));
    let text = copied(&mut a, &cut);
    let (mut b, there) = plate("Widget", [0.0; 3], 20.0, &HOLES, true);
    let (op, _) = pasted(&mut b, &text, &there);
    let here = floor(&b, "Widget");
    assert_eq!((picked(&op), checks(&op)), (vec![here.clone(), here], vec![]));
    let (mut c, there) = plate("Part", [0.0; 3], 22.0, &HOLES, false);
    let (op, _) = pasted(&mut c, &text, &there);
    let found = checks(&op);
    let [_, PasteCheck::Heights { typed, .. }] = &found[..] else { panic!("{op:?}") };
    assert_eq!(*typed, [("Bottom".to_string(), 15.0)]);
}

#[test]
fn the_look_can_be_done_beside_and_stopped_and_an_old_one_is_not_used() {
    let (mut a, setup) = plate("Part", [0.0; 3], 20.0, &HOLES, false);
    let at = floor(&a, "Part");
    let cut = pocket(&mut a, &setup, std::slice::from_ref(&at));
    let text = copied(&mut a, &cut);
    assert!(look(&a, &text, &setup).unwrap().is_none(), "its own design: nothing to look for");
    let (mut b, there) = plate("Widget", [0.0; 3], 20.0, &HOLES, true);
    let beside = look(&b, &text, &there).unwrap().unwrap();
    assert_eq!(beside.run(&|| true), None);
    let found = std::thread::spawn(move || beside.run(&|| false)).join().unwrap().unwrap();
    assert_eq!(found[&at], Some(floor(&b, "Widget")));
    let wrong = walls(&b, "Widget").remove(0);
    let paste = |s: &mut Session, revision: u64| {
        let found = json!({"revision": revision, "picks": {at.clone(): wrong}});
        let id = run(s, "cam.operation.paste", json!({"text": text, "setup": there, "found": found}))["operations"][0].as_str().unwrap().to_string();
        let (si, oi) = s.doc.manufacture.find_operation(&id).unwrap();
        picked(&s.doc.manufacture.setups[si].operations[oi])
    };
    let now = b.revision;
    assert_eq!(paste(&mut b, now), [wrong.clone()], "what was found is taken");
    assert_eq!(paste(&mut b, now), [floor(&b, "Widget")], "the design changed since: looked for again");
}

#[test]
fn every_kind_of_pick_is_renamed_or_taken_out_and_words_are_left_alone() {
    let found: Found = [("Part::A".to_string(), Some("Widget::Z".to_string())), ("Part::B".to_string(), None)].into();
    let mut out = Settled::default();
    let v = json!({"strategy": "face", "text": "Part::B", "side": "top", "faces": ["Part::A", "Part::B"],
        "sides": [{"edge": "Part::A", "side": "inside"}, {"edge": "Part::B", "side": "inside"}],
        "surfaces": [{"faces": ["Part::B", "Part::A"], "role": "avoid"}], "bottom_face": "Part::B"});
    let v = renamed(v, "", &found, &mut out).unwrap();
    assert_eq!(
        v,
        json!({"strategy": "face", "text": "Part::B", "side": "top", "faces": ["Widget::Z"], "sides": [{"edge": "Widget::Z", "side": "inside"}],
            "surfaces": [{"faces": ["Widget::Z"], "role": "avoid"}], "bottom_face": null})
    );
    assert_eq!((out.missing, out.of, out.emptied), (4, 7, false));
    // What is known by an id or a name alone never comes along.
    let sketch = serde_json::to_value(Boundary3d::Sketch { sketch_curves: vec![Default::default()], offset: 0.0 }).unwrap();
    let left: Boundary3d = serde_json::from_value(renamed(sketch, "", &found, &mut out).unwrap()).unwrap();
    assert!(out.emptied && matches!(left, Boundary3d::Sketch { sketch_curves, .. } if sketch_curves.is_empty()));
    let side: LoopSide = serde_json::from_value(json!({"edge": "Part::A", "side": "inside"})).unwrap();
    assert!(is_pick("edge", &side.edge));
}
