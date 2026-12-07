//! `cam.saw_cut.plane`: a saw cut between the form's words and the model's plane.

use serde_json::Value;
use solidcraft_derive::json;
use solidcraft_kernel::FaceSurface;

use crate::Session;

fn run(s: &mut Session, id: &str, params: Value) -> Value {
    s.execute(id, &params).unwrap_or_else(|e| panic!("{id} {params}: {e}"))
}

fn v3(v: &Value) -> [f64; 3] {
    let a = v.as_array().unwrap();
    [a[0].as_f64().unwrap(), a[1].as_f64().unwrap(), a[2].as_f64().unwrap()]
}

fn close(a: [f64; 3], b: [f64; 3]) -> bool {
    a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-9)
}

/// A 40 x 30 x 20 mm box named Part and a setup whose WCS is turned a quarter about Z (its X is
/// the design's Y) with the origin at (5, 0, 20).
fn turned() -> (Session, String) {
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 40, "width": 30, "height": 20, "body_name": "Part"}));
    let made = run(&mut s, "cam.setup.create", json!({"wcs": {"origin": [5.0, 0.0, 20.0], "x_axis": [0.0, 1.0, 0.0], "z_axis": [0.0, 0.0, 1.0]}}));
    let id = made["setup"].as_str().unwrap().to_string();
    (s, id)
}

#[test]
fn a_cut_square_to_a_wcs_axis_is_a_plane_in_design_coordinates_and_reads_back() {
    let (mut s, setup) = turned();
    // X 12 in the turned WCS is design y = 12; keeping −X puts the offcut on the design's +Y.
    let cut = run(&mut s, "cam.saw_cut.plane", json!({"setup": setup, "axis": "x", "at": 12.0, "keep": "minus"}));
    assert!(close(v3(&cut["point"]), [5.0, 12.0, 20.0]), "{cut}");
    assert!(close(v3(&cut["normal"]), [0.0, 1.0, 0.0]), "{cut}");
    let back = run(&mut s, "cam.saw_cut.plane", json!({"setup": setup, "point": cut["point"], "normal": cut["normal"]}));
    assert_eq!((back["axis"].as_str(), back["keep"].as_str()), (Some("x"), Some("minus")));
    assert!((back["at"].as_f64().unwrap() - 12.0).abs() < 1e-9);
    let plus = run(&mut s, "cam.saw_cut.plane", json!({"setup": setup, "axis": "z", "at": -5.0, "keep": "plus"}));
    assert!(close(v3(&plus["normal"]), [0.0, 0.0, -1.0]), "{plus}");
    // An angled cut reads back with no axis.
    let angled = run(&mut s, "cam.saw_cut.plane", json!({"setup": setup, "point": [0.0, 0.0, 0.0], "normal": [1.0, 1.0, 0.0]}));
    assert!(angled["axis"].is_null() && angled["at"].is_null(), "{angled}");
}

#[test]
fn a_cut_along_a_flat_face_takes_its_plane_with_the_offcut_outside() {
    let (mut s, setup) = turned();
    let st = s.world_state().unwrap();
    let b = st.body("Part").unwrap();
    let names = solidcraft_doc::naming::face_names(b);
    let i = (0..names.len())
        .find(|i| matches!(solidcraft_kernel::face_surface(&b.body, *i), Some(FaceSurface::Plane { normal, .. }) if normal.x > 0.99))
        .unwrap();
    let face = format!("Part::{}", names[i]);
    drop(st);
    let cut = run(&mut s, "cam.saw_cut.plane", json!({"setup": setup, "face": face}));
    assert!((v3(&cut["point"])[0] - 40.0).abs() < 1e-9, "{cut}");
    assert!(close(v3(&cut["normal"]), [1.0, 0.0, 0.0]), "{cut}");
    // The design's +X is the turned WCS's −Y.
    assert_eq!((cut["axis"].as_str(), cut["keep"].as_str()), (Some("y"), Some("plus")));
    let flipped = run(&mut s, "cam.saw_cut.plane", json!({"setup": setup, "face": face, "flip": true}));
    assert!(close(v3(&flipped["normal"]), [-1.0, 0.0, 0.0]), "{flipped}");
}

#[test]
fn a_cut_given_badly_is_refused_with_its_reason() {
    let (mut s, setup) = turned();
    for p in [
        json!({"setup": "nope", "axis": "x", "at": 1.0}),
        json!({"setup": setup, "axis": "w", "at": 1.0}),
        json!({"setup": setup, "axis": "x"}),
        json!({"setup": setup, "axis": "x", "at": 1.0, "keep": "both"}),
        json!({"setup": setup, "point": [0.0, 0.0, 0.0], "normal": [0.0, 0.0, 0.0]}),
        json!({"setup": setup}),
        json!({"setup": setup, "face": "Part::nope"}),
    ] {
        assert!(s.execute("cam.saw_cut.plane", &p).is_err(), "{p}");
    }
}

#[test]
fn the_box_a_cut_is_drawn_across_is_the_earlier_setups_stock_in_its_wcs() {
    let (s, setup) = turned();
    let (min, max) = super::saw_cut_box(&s, &setup).unwrap();
    assert!(min.iter().zip(max).all(|(a, b)| a < &b), "{min:?} {max:?}");
    assert!(super::saw_cut_box(&s, "nope").is_none());
}
