//! Casting stock: a copy of the part with holes filled and faces moved to measured sizes, in
//! inches as the shop measures.

use cad_geom::det::DetMath;
use serde_json::{Value, json};
use solidcraft_kernel::{FaceSurface, face_surface};
use solidcraft_kernel_api::Vec3;

use crate::Session;

const IN: f64 = 25.4;

fn run(s: &mut Session, id: &str, params: Value) -> Value {
    s.execute(id, &params).unwrap_or_else(|e| panic!("{id} {params}: {e}"))
}

/// A 6 x 4 x 0.75 in plate, one 1.5 in bore through its middle and four 0.5 in holes at its
/// corners, one of them counterbored 0.8 in wide and 0.25 in deep; copied for the stock.
fn casting() -> (Session, String) {
    let mut s = Session::default();
    run(&mut s, "document.units", json!({"units": "in"}));
    run(&mut s, "solid.box", json!({"length": "6 in", "width": "4 in", "height": "0.75 in", "corner": [0, 0, 0], "body_name": "Part"}));
    run(&mut s, "solid.hole", json!({"position": [3.0 * IN, 2.0 * IN, 0.75 * IN], "diameter": "1.5 in"}));
    for (x, y) in [(0.6, 0.6), (5.4, 0.6), (0.6, 3.4)] {
        run(&mut s, "solid.hole", json!({"position": [x * IN, y * IN, 0.75 * IN], "diameter": "0.5 in"}));
    }
    run(
        &mut s,
        "solid.hole",
        json!({"position": [5.4 * IN, 3.4 * IN, 0.75 * IN], "diameter": "0.5 in", "type": "counterbore", "cb_diameter": "0.8 in", "cb_depth": "0.25 in"}),
    );
    let made = run(&mut s, "cam.stock.copy_part", json!({"bodies": ["Part"]}));
    let copy = made["bodies"][0].as_str().unwrap().to_string();
    (s, copy)
}

fn face(s: &Session, body: &str, want: impl Fn(FaceSurface) -> bool) -> String {
    let st = s.model.state();
    let b = st.body(body).unwrap();
    let i = (0..b.body.face_count()).find(|i| face_surface(&b.body, *i).is_some_and(&want)).expect("no such face");
    format!("{body}::{}", solidcraft_doc::naming::face_names(b)[i])
}

fn round(radius_in: f64) -> impl Fn(FaceSurface) -> bool {
    move |f| matches!(f, FaceSurface::Cylinder { radius, .. } if (radius - radius_in * IN).abs() < 1e-6)
}

fn flat(axis: usize, at_in: f64) -> impl Fn(FaceSurface) -> bool {
    move |f| match f {
        FaceSurface::Plane { normal, point } => {
            let (n, p) = ([normal.x, normal.y, normal.z], [point.x, point.y, point.z]);
            n[axis].abs() > 0.999 && (p[axis] - at_in * IN).abs() < 1e-6
        }
        _ => false,
    }
}

fn rounds(s: &Session, body: &str) -> usize {
    let st = s.model.state();
    let b = st.body(body).unwrap();
    (0..b.body.face_count()).filter(|i| matches!(face_surface(&b.body, *i), Some(FaceSurface::Cylinder { .. }))).count()
}

/// Cubic inches.
fn volume(s: &Session, body: &str) -> f64 {
    solidcraft_kernel::measure(&s.model.state().body(body).unwrap().body).unwrap().volume / (IN * IN * IN)
}

fn close(a: f64, b: f64) {
    assert!((a - b).abs() < 1e-4, "{a} is not {b}");
}

const PI: f64 = std::f64::consts::PI;

#[test]
fn filling_a_hole_takes_the_whole_hole_and_leaves_the_part_alone() {
    let (mut s, copy) = casting();
    let part = volume(&s, "Part");
    let walls = rounds(&s, &copy);
    let steps = s.undo.len();
    let bore = face(&s, &copy, round(0.4));
    // The counterbore's click takes the drilled hole below it too.
    let done = run(&mut s, "cam.stock.fill_holes", json!({"faces": [bore]}));
    assert_eq!(done["name"], json!("Filled 0.800 in hole"), "{done}");
    assert_eq!(s.undo.len(), steps + 1, "one undo step");
    assert!(rounds(&s, &copy) < walls);
    close(volume(&s, &copy), part + PI * (0.16 * 0.25 + 0.0625 * 0.5));
    let small = face(&s, &copy, round(0.25));
    let done = run(&mut s, "cam.stock.fill_holes", json!({"faces": [small], "same_size": true}));
    assert_eq!(done["name"], json!("Filled 3 holes, 0.500 in"), "{done}");
    close(volume(&s, &copy), 6.0 * 4.0 * 0.75 - PI * 0.5625 * 0.75);
    close(volume(&s, "Part"), part);
}

#[test]
fn a_drilled_hole_under_a_counterbore_fills_without_it() {
    let (mut s, copy) = casting();
    let before = volume(&s, &copy);
    let st = s.model.state();
    let b = st.body(&copy).unwrap();
    let wall = (0..b.body.face_count())
        .find(|i| {
            matches!(face_surface(&b.body, *i), Some(FaceSurface::Cylinder { origin, radius, .. })
            if (radius - 0.25 * IN).abs() < 1e-6 && (origin.x - 5.4 * IN).abs() < 1e-6 && (origin.y - 3.4 * IN).abs() < 1e-6)
        })
        .map(|i| format!("{copy}::{}", solidcraft_doc::naming::face_names(b)[i]))
        .unwrap();
    drop(st);
    run(&mut s, "cam.stock.fill_holes", json!({"faces": [wall]}));
    close(volume(&s, &copy), before + PI * 0.0625 * 0.5);
}

#[test]
fn faces_and_bores_go_to_the_size_measured() {
    let (mut s, copy) = casting();
    let start = volume(&s, &copy);
    let (top, bottom, end) = (face(&s, &copy, flat(2, 0.75)), face(&s, &copy, flat(2, 0.0)), face(&s, &copy, flat(0, 6.0)));
    let size = run(&mut s, "cam.stock.face_size", json!({"face": top}));
    assert_eq!((size["kind"].as_str(), size["from"].as_str()), (Some("flat"), Some(bottom.as_str())));
    close(size["size"].as_f64().unwrap() / IN, 0.75);
    // Measured 0.890 over a 0.750 model.
    let done = run(&mut s, "cam.stock.move_face", json!({"faces": [top], "size": 0.89 * IN, "from": bottom}));
    assert_eq!(done["name"], json!("Moved face, 0.140 in added"), "{done}");
    // The bore, the drilled holes and the counterbore all run on up through it.
    close(volume(&s, &copy), start + 0.14 * (24.0 - PI * (0.5625 + 3.0 * 0.0625 + 0.16)));
    // The end is short.
    let end_area = 4.0 * 0.89;
    let before = volume(&s, &copy);
    run(&mut s, "cam.stock.move_face", json!({"faces": [end], "extra": -0.05 * IN}));
    close(volume(&s, &copy), before - 0.05 * end_area);
    // A bore cast 1.250 where the model has 1.500, then measured again at 1.300.
    let before = volume(&s, &copy);
    let bore = face(&s, &copy, round(0.75));
    let size = run(&mut s, "cam.stock.face_size", json!({"face": bore}));
    assert_eq!(size["kind"], json!("hole"));
    let done = run(&mut s, "cam.stock.move_face", json!({"faces": [bore], "size": 1.25 * IN}));
    assert_eq!(done["name"], json!("Hole 1.500 to 1.250 in"), "{done}");
    close(volume(&s, &copy), before + PI * (0.5625 - 0.390_625) * 0.89);
    let bore = face(&s, &copy, round(0.625));
    run(&mut s, "cam.stock.move_face", json!({"faces": [bore], "size": 1.3 * IN}));
    close(volume(&s, &copy), before + PI * (0.5625 - 0.4225) * 0.89);
    let left: Vec<String> = s.model.state().bodies.iter().map(|b| b.name.clone()).collect();
    assert_eq!(left, ["Part".to_string(), copy], "nothing but the part and its copy is left in the design");
}

#[test]
fn a_casting_short_of_the_part_is_said_with_how_much_and_where() {
    let (mut s, copy) = casting();
    let short = |s: &mut Session| run(s, "cam.stock.changes", json!({"bodies": [copy]})).get("short").cloned();
    assert_eq!(short(&mut s), None, "the copy is the part");
    // Material on the top, a bore cast small and a filled hole leave nothing short.
    let top = face(&s, &copy, flat(2, 0.75));
    run(&mut s, "cam.stock.move_face", json!({"faces": [top], "extra": 0.14 * IN}));
    let small = face(&s, &copy, round(0.25));
    run(&mut s, "cam.stock.fill_holes", json!({"faces": [small]}));
    assert_eq!(short(&mut s), None);
    // The end 0.050 short, and the bore cast 0.100 over.
    let end = face(&s, &copy, flat(0, 6.0));
    run(&mut s, "cam.stock.move_face", json!({"faces": [end], "extra": -0.05 * IN}));
    let bore = face(&s, &copy, round(0.75));
    run(&mut s, "cam.stock.move_face", json!({"faces": [bore], "size": 1.6 * IN}));
    let said = short(&mut s).expect("short on the end and in the bore");
    let end = said.as_array().unwrap().iter().find(|f| f["kind"] == json!("flat")).unwrap();
    assert_eq!(end["side"], json!("+X"), "{said}");
    close(end["by"].as_f64().unwrap() / IN, 0.05);
    let bore = said.as_array().unwrap().iter().find(|f| f["kind"] == json!("hole")).unwrap();
    close(bore["by"].as_f64().unwrap() / IN, 0.05);
    close(bore["diameter"].as_f64().unwrap() / IN, 1.5);
    assert!(said.as_array().unwrap().iter().all(|f| f["kind"] != json!("flat") || f["side"] == json!("+X")), "{said}");
}

#[test]
fn a_step_lowered_flush_with_its_neighbor_is_still_said_to_be_short() {
    let mut s = Session::default();
    run(&mut s, "document.units", json!({"units": "in"}));
    for (name, length, height) in [("Part", "2 in", "0.9 in"), ("Step", "1 in", "1 in")] {
        run(&mut s, "solid.box", json!({"length": length, "width": "2 in", "height": height, "corner": [0, 0, 0], "body_name": name}));
    }
    run(&mut s, "solid.combine", json!({"target": "Part", "tools": ["Step"], "operation": "join"}));
    let copy = run(&mut s, "cam.stock.copy_part", json!({"bodies": ["Part"]}))["bodies"][0].as_str().unwrap().to_string();
    let step = face(&s, &copy, flat(2, 1.0));
    run(&mut s, "cam.stock.move_face", json!({"faces": [step], "extra": -0.1 * IN}));
    let said = run(&mut s, "cam.stock.changes", json!({"bodies": [copy]}))["short"].clone();
    let said = said.as_array().unwrap();
    assert_eq!(said.len(), 1, "{said:?}");
    assert_eq!(said[0]["side"], json!("+Z"));
    close(said[0]["by"].as_f64().unwrap() / IN, 0.1);
}

#[test]
fn walls_that_lean_carry_on_leaning() {
    let mut s = Session::default();
    run(&mut s, "document.units", json!({"units": "in"}));
    run(&mut s, "sketch.create", json!({"plane": "xy", "name": "Base"}));
    run(&mut s, "sketch.rectangle.two_point", json!({"p0": [0, 0], "p1": [2.0 * IN, 2.0 * IN]}));
    run(&mut s, "solid.extrude", json!({"sketch": "Base", "distance": "1 in", "taper": "-5 deg", "body_name": "Part"}));
    let copy = run(&mut s, "cam.stock.copy_part", json!({"bodies": ["Part"]}))["bodies"][0].as_str().unwrap().to_string();
    let side = |z: f64| 2.0 - 2.0 * z * (5.0 * PI / 180.0).det_tan();
    let to = |z: f64| (4.0 + 2.0 * side(z) + side(z) * side(z)) * z / 3.0;
    close(volume(&s, &copy), to(1.0));
    for (extra, z) in [(0.2, 1.2), (-0.3, 0.9)] {
        let top = face(&s, &copy, |f| matches!(f, FaceSurface::Plane { normal, .. } if normal.z > 0.999));
        let done = run(&mut s, "cam.stock.move_face", json!({"faces": [top], "extra": extra * IN}));
        assert!(done.get("notes").is_none(), "{done}");
        close(volume(&s, &copy), to(z));
    }
}

#[test]
fn the_list_says_what_was_changed_and_takes_changes_back() {
    let (mut s, copy) = casting();
    let start = volume(&s, &copy);
    let list = run(&mut s, "cam.stock.changes", json!({"bodies": [copy]}));
    assert_eq!((list["copies"].as_bool(), &list["part"], list["changes"].as_array().unwrap().len()), (Some(true), &json!(["Part"]), 0), "{list}");
    let small = face(&s, &copy, round(0.25));
    run(&mut s, "cam.stock.fill_holes", json!({"faces": [small]}));
    let filled = volume(&s, &copy);
    let top = face(&s, &copy, flat(2, 0.75));
    run(&mut s, "cam.stock.move_face", json!({"faces": [top], "extra": 0.1 * IN}));
    let bore = face(&s, &copy, round(0.75));
    run(&mut s, "cam.stock.move_face", json!({"faces": [bore], "extra": 0.1 * IN}));
    let list = run(&mut s, "cam.stock.changes", json!({"bodies": [copy]}));
    let names: Vec<&str> = list["changes"].as_array().unwrap().iter().map(|c| c["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["Filled 0.500 in hole", "Moved face, 0.100 in added", "Hole 1.500 to 1.300 in"]);
    // Taken back from the end, then all at once (start over).
    let ids: Vec<Value> = list["changes"].as_array().unwrap().iter().map(|c| c["change"].clone()).collect();
    run(&mut s, "cam.stock.undo_change", json!({"changes": [ids[2], ids[1]]}));
    close(volume(&s, &copy), filled);
    run(&mut s, "cam.stock.undo_change", json!({"changes": [ids[0]]}));
    close(volume(&s, &copy), start);
    // The part's own list is empty, and the part is not a copy.
    let list = run(&mut s, "cam.stock.changes", json!({"bodies": ["Part"]}));
    assert_eq!(list["copies"], json!(false));
}

/// The component a body is in, by its name; empty for the design itself.
fn component_of(s: &Session, body: &str) -> String {
    let id = s.doc.model_body_component(s.model.state().body(body).unwrap());
    s.doc.components.iter().find(|c| c.id == id).map(|c| c.name.clone()).unwrap_or_default()
}

#[test]
fn the_casting_is_a_component_of_its_own_and_one_undo_takes_it_back() {
    let (mut s, copy) = casting();
    assert_eq!(component_of(&s, &copy), "Part casting");
    assert_eq!(s.active_component, 0, "what is made next still goes where it did");
    let hole = face(&s, &copy, round(0.75));
    run(&mut s, "cam.stock.fill_holes", json!({"faces": [hole]}));
    assert_eq!(component_of(&s, &copy), "Part casting", "changing it leaves it there");
    assert!(component_of(&s, "Part").is_empty());
    let owner = s.doc.components.iter().find(|c| c.name == "Part casting").unwrap().id;
    let changes = super::casting_changes(&s, std::slice::from_ref(&copy));
    let folder = s.doc.timeline_groups.iter().find(|g| g.id == changes.changes[0].change).unwrap();
    assert!(folder.features.iter().all(|f| s.doc.feature(*f).unwrap().component == owner), "its changes are made in it");
    // A second one beside it, of a part of two bodies: one component for both.
    run(&mut s, "solid.box", json!({"length": 10, "width": 10, "height": 10, "corner": [500, 0, 0], "operation": "new_body", "body_name": "Lug"}));
    let made = run(&mut s, "cam.stock.copy_part", json!({"bodies": ["Part", "Lug"]}));
    let two: Vec<String> = made["bodies"].as_array().unwrap().iter().map(|b| component_of(&s, b.as_str().unwrap())).collect();
    assert!(two[0] == two[1] && two[0] != "Part casting" && !two[0].is_empty(), "{two:?}");
    let count = s.doc.components.len();
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(s.doc.components.len(), count - 1, "one undo takes the whole piece back");
    assert!(s.model.state().body(made["bodies"][1].as_str().unwrap()).is_none());
}

/// The part's body can have the name of a hole in it: the casting is named for the part.
#[test]
fn the_casting_is_named_for_the_part_and_not_for_a_hole_in_it() {
    let copied = |s: &mut Session| {
        let made = run(s, "cam.stock.copy_part", json!({"bodies": ["M4 Clearance Hole1"]}));
        let copy = made["bodies"][0].as_str().unwrap().to_string();
        assert_eq!(component_of(s, &copy), copy);
        copy
    };
    let block = |s: &mut Session| {
        run(s, "solid.box", json!({"length": 20, "width": 20, "height": 10, "corner": [0, 0, 0], "operation": "new_body", "body_name": "M4 Clearance Hole1"}));
    };
    // In a component: the component's name.
    let mut s = Session::default();
    run(&mut s, "component.create", json!({"name": "2-10865"}));
    block(&mut s);
    assert_eq!(copied(&mut s), "2-10865 casting");
    assert_eq!(copied(&mut s), solidcraft_doc::copy_name("2-10865 casting", |n| n == "2-10865 casting"), "a second one beside it");
    // In the design itself: its file's name, or the body's while it has none.
    let mut s = Session::default();
    block(&mut s);
    assert_eq!(copied(&mut s), "M4 Clearance Hole1 casting");
    s.path = Some("C:/Parts/P-4142.sc".into());
    assert_eq!(copied(&mut s), "P-4142 casting");
}

#[test]
fn the_part_itself_is_never_changed() {
    let (mut s, copy) = casting();
    let before = s.doc.clone();
    let on_part = face(&s, "Part", flat(2, 0.75));
    let e = s.execute("cam.stock.move_face", &json!({"faces": [on_part], "extra": 1.0})).unwrap_err().to_string();
    assert!(e.contains("copy the part first"), "{e}");
    let bore = face(&s, &copy, round(0.75));
    let e = s.execute("cam.stock.move_face", &json!({"faces": [bore], "extra": 0.8 * IN})).unwrap_err().to_string();
    assert!(e.contains("close it up"), "{e}");
    let (top, end) = (face(&s, &copy, flat(2, 0.75)), face(&s, &copy, flat(0, 6.0)));
    let e = s.execute("cam.stock.move_face", &json!({"faces": [top, end], "size": 0.9 * IN})).unwrap_err().to_string();
    assert!(e.contains("one face at a time"), "{e}");
    for params in [json!({"faces": [top], "extra": 0.0}), json!({"faces": [top]}), json!({"faces": [top], "size": 2.0}), json!({"faces": []})] {
        assert!(s.execute("cam.stock.move_face", &params).is_err(), "{params}");
    }
    assert!(*before == *s.doc, "a refused change leaves the design as it was");
}

/// A 6 x 4 x 2 in block with an open slot, 1 x 0.5 in, across its top; a blind pocket, 1 x 1 x
/// 0.4 in, with 0.2 in corners; and a 1 in bore, 1.5 in deep, with a 0.05 in chamfer; copied for
/// the stock.
fn featured() -> (Session, String) {
    let mut s = Session::default();
    run(&mut s, "document.units", json!({"units": "in"}));
    let at = |x: f64, y: f64, z: f64| [x * IN, y * IN, z * IN];
    run(&mut s, "solid.box", json!({"length": "6 in", "width": "4 in", "height": "2 in", "corner": [0, 0, 0], "body_name": "Part"}));
    let cut = |s: &mut Session, l: &str, w: &str, h: &str, corner: [f64; 3]| {
        run(s, "solid.box", json!({"length": l, "width": w, "height": h, "corner": corner, "operation": "cut", "targets": ["Part"]}));
    };
    cut(&mut s, "1 in", "5 in", "0.5 in", at(4.0, -0.5, 1.5));
    cut(&mut s, "1 in", "1 in", "0.4 in", at(0.5, 0.5, 1.6));
    let corners: Vec<[f64; 3]> = [(0.5, 0.5), (1.5, 0.5), (0.5, 1.5), (1.5, 1.5)].iter().map(|(x, y)| at(*x, *y, 1.8)).collect();
    run(&mut s, "solid.fillet", json!({"edges": corners, "radius": "0.2 in"}));
    let bore = json!({"radius": "0.5 in", "height": "1.5 in", "base": at(2.7, 2.5, 0.5), "axis": [0, 0, 1], "operation": "cut", "targets": ["Part"]});
    run(&mut s, "solid.cylinder", bore);
    run(&mut s, "solid.chamfer", json!({"edges": [at(3.2, 2.5, 2.0)], "distance": "0.05 in"}));
    let made = run(&mut s, "cam.stock.copy_part", json!({"bodies": ["Part"]}));
    let copy = made["bodies"][0].as_str().unwrap().to_string();
    (s, copy)
}

/// Every way of clicking one feature takes the same faces and leaves the copy with `added` cubic
/// inches more.
fn closes(clicks: &[&dyn Fn(FaceSurface) -> bool], added: f64, name: &str) {
    for (i, click) in clicks.iter().enumerate() {
        let (mut s, copy) = featured();
        let before = volume(&s, &copy);
        let on = face(&s, &copy, click);
        let done = s.execute("cam.stock.fill_holes", &json!({"faces": [on]})).unwrap_or_else(|e| panic!("click {i}: {e}"));
        assert_eq!(done["name"], json!(name), "click {i}: {done}");
        close(volume(&s, &copy), before + added);
    }
}

#[test]
fn any_face_of_a_slot_closes_the_whole_slot() {
    closes(&[&flat(2, 1.5), &flat(0, 4.0), &flat(0, 5.0)], 1.0 * 4.0 * 0.5, "Removed a feature");
}

#[test]
fn any_face_of_a_pocket_closes_it_with_its_round_corners() {
    let area = 1.0 - (4.0 - PI) * 0.04;
    closes(&[&flat(2, 1.6), &flat(0, 0.5), &round(0.2)], area * 0.4, "Removed a feature");
}

#[test]
fn a_bore_closes_from_its_wall_its_floor_and_its_chamfer() {
    let chamfer = |f: FaceSurface| matches!(f, FaceSurface::Cone { .. });
    // The chamfer's ring: the cone's frustum less the bore through it.
    let ring = PI * 0.05 / 3.0 * (0.55 * 0.55 + 0.55 * 0.5 + 0.25) - PI * 0.25 * 0.05;
    closes(&[&round(0.5), &flat(2, 0.5), &chamfer], PI * 0.25 * 1.5 + ring, "Filled 1.000 in hole");
}

/// A model with a color on every face and none on the body: what a change adds wears the same color,
/// so a plugged bore is not drawn dark like an open one.
#[test]
fn what_a_change_adds_wears_the_castings_color() {
    let (mut s, copy) = casting();
    let gray = solidcraft_doc::appearance::Look { name: "Cast iron".into(), color: [200, 200, 205], opacity: 1.0, pbr: None };
    let st = s.model.state();
    let b = st.body(&copy).unwrap();
    let names = solidcraft_doc::naming::face_names(b);
    let painted = names.iter().map(|n| solidcraft_doc::appearance::FaceLook {
        body: b.definition_name().to_string(),
        point: solidcraft_doc::naming::named_face_point(&st, Some(&copy), n).unwrap(),
        look: gray.clone(),
        name: Some(n.clone()),
        strict_name: false,
        certificate: None,
    });
    let painted: Vec<_> = painted.collect();
    drop(st);
    s.doc_mut().appearances.faces = painted;
    let end = face(&s, &copy, flat(0, 6.0));
    run(&mut s, "cam.stock.move_face", json!({"faces": [end], "extra": 0.14 * IN}));
    let st = s.model.state();
    let b = st.body(&copy).unwrap();
    for f in 0..b.body.face_count() {
        assert_eq!(s.doc.model_face_look(b, f).as_ref(), Some(&gray), "{}", solidcraft_doc::naming::face_names(b)[f]);
    }
    drop(st);

    // A block joined on, as a plug is, has no color of its own: it gets the casting's.
    let block = |s: &mut Session| {
        let before = super::feature_ids(s);
        let mut block = json!({"length": "0.5 in", "width": "1 in", "height": "0.5 in", "operation": "join", "targets": [copy]});
        block["corner"] = json!([5.9 * IN, IN, 0.0]);
        run(s, "solid.box", block);
        before
    };
    let end = |s: &Session| {
        let st = s.model.state();
        let b = st.body(&copy).unwrap();
        let f = (0..b.body.face_count()).find(|f| face_surface(&b.body, *f).is_some_and(flat(0, 6.4))).expect("the block's end");
        s.doc.model_face_look(b, f)
    };
    let before = block(&mut s);
    assert_eq!(end(&s), None);
    super::wear_its_color(&mut s, &before, &copy);
    assert_eq!(end(&s), Some(gray));
    // Taken out, and another made in the same place: that one does not get the color left behind.
    let added: Vec<u64> = super::feature_ids(&s).difference(&before).copied().collect();
    run(&mut s, "timeline.delete", json!({"features": added}));
    block(&mut s);
    assert_eq!(end(&s), None);
}

#[test]
fn an_outside_face_is_no_feature_and_the_refusal_is_in_shop_words() {
    let (mut s, copy) = featured();
    let end = face(&s, &copy, flat(0, 0.0));
    let said = s.execute("cam.stock.fill_holes", &json!({"faces": [end]})).unwrap_err().to_string();
    assert!(said.contains("Nothing was changed") && !said.contains("timeline") && !said.contains("SMLib"), "{said}");
}

/// A bore that breaks into a slot can't be closed by itself: it gets a solid plug, said to be not
/// exact, and then the slot closes as it always did (George, 2026-12-24).
#[test]
fn a_bore_that_breaks_into_a_slot_is_plugged_and_says_so() {
    let (mut s, copy) = featured();
    let at = |x: f64, y: f64, z: f64| [x * IN, y * IN, z * IN];
    assert!(super::still_the_part(&s, std::slice::from_ref(&copy)), "just copied");
    let bore = json!({"radius": "0.5 in", "height": "2 in", "base": at(4.0, 2.0, 0.0), "axis": [0, 0, 1], "operation": "cut", "targets": [copy]});
    run(&mut s, "solid.cylinder", bore);
    assert!(!super::still_the_part(&s, std::slice::from_ref(&copy)) && !super::still_the_part(&s, &["Part".into()]));
    let before = volume(&s, &copy);
    let wall = |f: FaceSurface| matches!(f, FaceSurface::Cylinder { origin, radius, .. } if (radius - 0.5 * IN).abs() < 1e-6 && (origin.x - 4.0 * IN).abs() < 1e-6);
    let on = face(&s, &copy, wall);
    let done = run(&mut s, "cam.stock.fill_holes", json!({"faces": [on]}));
    // The bore runs to the block's top on one side of the slot's wall, so the plug fills the slot
    // over the other half of it too.
    let whole = PI * 0.25 * 1.5 + 0.5 * PI * 0.25 * 0.5;
    let added = volume(&s, &copy) - before;
    if done["name"] == json!("Plugged 1 in hole, not exact") {
        assert!(added >= whole - 1e-3 && added <= PI * 0.25 * 2.0 + 1e-2, "{added} of {whole}");
        assert!(done["notes"][0].as_str().unwrap().contains("not exact"), "{done}");
        // It can be taken out again like any other change.
        let listed = super::casting_changes(&s, std::slice::from_ref(&copy)).changes;
        assert!(listed.iter().any(|c| c.name == done["name"]), "{listed:?}");
    } else {
        close(added, whole);
    }
}

/// Plugs reach over the whole hole: past a mouth on a slanted face, to a drill's point.
#[test]
fn plugs_never_stop_short_of_the_hole() {
    use super::super::manufacture_casting_feature::plugs;
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 40, "width": 40, "height": 20, "corner": [0, 0, 0], "body_name": "Part"}));
    run(&mut s, "solid.chamfer", json!({"edges": [[0, 20, 20]], "distance": 15}));
    run(&mut s, "solid.cylinder", json!({"radius": 4, "height": 30, "base": [10, 20, 5], "axis": [0, 0, 1], "operation": "cut", "targets": ["Part"]}));
    let st = s.model.state();
    let b = st.body("Part").unwrap();
    let hole: Vec<usize> = (0..b.body.face_count()).filter(|f| matches!(face_surface(&b.body, *f), Some(FaceSurface::Cylinder { .. }))).collect();
    let made = plugs(&b.body, &hole, Vec3::new(10.0, 20.0, 0.0), Vec3::Z).unwrap();
    let lo = made.iter().map(|p| p.base.z).fold(f64::INFINITY, f64::min);
    let hi = made.iter().map(|p| p.base.z + p.height).fold(f64::NEG_INFINITY, f64::max);
    // The slope runs from z 5 at x 0 to z 20 at x 15: highest over the hole at x 14.
    assert!((lo - 5.0).abs() < 1e-3 && (19.0..19.001).contains(&hi), "{lo} {hi}");
}

/// A bore with a hole drilled into it from the side can't be closed by itself: both go, exactly,
/// and it is said.
#[test]
fn a_bore_closes_with_the_hole_that_opens_into_it() {
    let mut s = Session::default();
    run(&mut s, "document.units", json!({"units": "mm"}));
    run(&mut s, "solid.box", json!({"length": 80, "width": 60, "height": 40, "corner": [0, 0, 0], "body_name": "Part"}));
    run(&mut s, "solid.cylinder", json!({"radius": 12, "height": 60, "base": [30, 30, -5], "axis": [0, 0, 1], "operation": "cut", "targets": ["Part"]}));
    run(&mut s, "solid.cylinder", json!({"radius": 3, "height": 60, "base": [30, 30, 20], "axis": [1, 0, 0], "operation": "cut", "targets": ["Part"]}));
    let copy = run(&mut s, "cam.stock.copy_part", json!({"bodies": ["Part"]}))["bodies"][0].as_str().unwrap().to_string();
    let bore = face(&s, &copy, |f| matches!(f, FaceSurface::Cylinder { radius, .. } if (radius - 12.0).abs() < 1e-6));
    let done = run(&mut s, "cam.stock.fill_holes", json!({"faces": [bore]}));
    assert!((volume(&s, &copy) * IN * IN * IN - 80.0 * 60.0 * 40.0).abs() < 1e-3, "{} {done}", volume(&s, &copy));
    assert!(done["notes"][0].as_str().unwrap().starts_with("a 6.000 mm hole that opens into it was closed with it"), "{done}");
}

/// A blind hole drilled from inside the bore is part of the bore's hollow and closes with it at
/// the first try: that is said too, and so are two sizes, each once.
#[test]
fn a_blind_cross_hole_that_goes_with_its_bore_is_named() {
    let mut s = Session::default();
    run(&mut s, "document.units", json!({"units": "in"}));
    let at = |x: f64, y: f64, z: f64| [x * IN, y * IN, z * IN];
    run(&mut s, "solid.box", json!({"length": "6 in", "width": "4 in", "height": "2 in", "corner": [0, 0, 0], "body_name": "Part"}));
    let mut drill = |radius: &str, height: &str, base: [f64; 3], axis: [i32; 3]| {
        run(&mut s, "solid.cylinder", json!({"radius": radius, "height": height, "base": base, "axis": axis, "operation": "cut", "targets": ["Part"]}));
    };
    drill("0.5 in", "3 in", at(3.0, 2.0, -0.5), [0, 0, 1]);
    drill("0.125 in", "1.5 in", at(3.0, 2.0, 1.0), [1, 0, 0]);
    drill("0.125 in", "1.5 in", at(3.0, 2.0, 1.0), [-1, 0, 0]);
    drill("0.1 in", "1 in", at(3.0, 2.0, 0.5), [0, 1, 0]);
    let copy = run(&mut s, "cam.stock.copy_part", json!({"bodies": ["Part"]}))["bodies"][0].as_str().unwrap().to_string();
    let bore = face(&s, &copy, round(0.5));
    let done = run(&mut s, "cam.stock.fill_holes", json!({"faces": [bore]}));
    close(volume(&s, &copy), 48.0);
    assert_eq!(done["notes"], json!(["what opens into it was closed with it, holes of 0.250 in, 0.200 in: look it over"]), "{done}");
}

/// A clevis: the hole clicked is the one in the near ear, and the one in line with it through the
/// far ear is another hole, named when it is gone too.
#[test]
fn a_hole_in_line_with_the_one_clicked_is_named() {
    let mut s = Session::default();
    run(&mut s, "document.units", json!({"units": "in"}));
    run(&mut s, "solid.box", json!({"length": "3 in", "width": "3 in", "height": "3 in", "corner": [0, 0, 0], "body_name": "Part"}));
    let gap = json!({"length": "1 in", "width": "4 in", "height": "3 in", "corner": [IN, -0.5 * IN, IN], "operation": "cut", "targets": ["Part"]});
    run(&mut s, "solid.box", gap);
    let base = [-0.5 * IN, 1.5 * IN, 2.0 * IN];
    run(&mut s, "solid.cylinder", json!({"radius": "0.25 in", "height": "4 in", "base": base, "axis": [1, 0, 0], "operation": "cut", "targets": ["Part"]}));
    let copy = run(&mut s, "cam.stock.copy_part", json!({"bodies": ["Part"]}))["bodies"][0].as_str().unwrap().to_string();
    let st = s.model.state();
    let b = st.body(&copy).unwrap();
    let ears: Vec<super::Gone> = (0..b.body.face_count()).filter_map(|f| super::hole_wall(&st, b, f).map(|(o, a, r)| super::hole(&st, b, (f, o, a, r)))).collect();
    assert_eq!(ears.len(), 2);
    let mut both = super::workbench(&s, Some(&copy), "test").unwrap();
    let faces = ears.iter().flat_map(|g| &g.faces).filter_map(|f| super::face_of(&st, b, *f));
    let faces: Vec<[f64; 3]> = faces.map(|p| [p.point.x, p.point.y, p.point.z]).collect();
    run(&mut both, "face.delete", json!({"faces": faces, "body": copy}));
    let map = super::FeatureMap::of(&b.body);
    let lost = super::gone_along(&st, b, &both, &ears[..1], Some(&map));
    assert!(lost.len() == 1 && (lost[0] - 0.5 * IN).abs() < 1e-6, "{lost:?}");
    assert_eq!(super::gone_along(&st, b, &both, &ears, Some(&map)), Vec::<f64>::new(), "both clicked");
}

/// A pocket with many small pockets in its floor is one feature; a casting's ribs, whose rounds link
/// more faces up than any feature has, are its own shape.
#[test]
fn a_full_pocket_is_one_feature_and_a_castings_ribs_are_none() {
    use super::super::manufacture_casting_feature::FeatureMap;
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 400, "width": 60, "height": 40, "corner": [0, 0, 0], "body_name": "Part"}));
    let cut = |s: &mut Session, corner: [i32; 3], size: [i32; 3]| {
        run(s, "solid.box", json!({"length": size[0], "width": size[1], "height": size[2], "corner": corner, "operation": "cut", "targets": ["Part"]}))
    };
    let from = |s: &Session, z: f64| {
        let st = s.model.state();
        let b = &st.body("Part").unwrap().body;
        let floor = (0..b.face_count())
            .find(|f| matches!(face_surface(b, *f), Some(FaceSurface::Plane { point, normal }) if normal.z > 0.9 && (point.z - z).abs() < 1e-6));
        FeatureMap::of(b).feature(floor.unwrap()).len()
    };
    cut(&mut s, [10, 10, 20], [380, 40, 20]);
    assert_eq!(from(&s, 20.0), 5);
    for i in 0..8 {
        cut(&mut s, [15 + 20 * i, 20, 10], [10, 20, 10]);
    }
    assert_eq!(from(&s, 20.0), 45);
    // Ribs from the pocket's side, all standing on its floor: one hollow of very many walls.
    for i in 0..8 {
        run(&mut s, "solid.box", json!({"length": 5, "width": 20, "height": 15, "corner": [200 + 20 * i, 10, 20], "operation": "join", "targets": ["Part"]}));
    }
    assert_eq!(from(&s, 20.0), 1);
    let copy = run(&mut s, "cam.stock.copy_part", json!({"bodies": ["Part"]}))["bodies"][0].as_str().unwrap().to_string();
    let floor = face(&s, &copy, |f| matches!(f, FaceSurface::Plane { point, normal } if normal.z > 0.9 && (point.z - 20.0).abs() < 1e-6));
    let said = s.execute("cam.stock.fill_holes", &json!({"faces": [floor]})).unwrap_err().to_string();
    assert!(said.contains("own shape") && said.contains("pick its faces yourself"), "{said}");
}
