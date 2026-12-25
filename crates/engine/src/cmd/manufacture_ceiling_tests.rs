//! How high a setup's part, stock and fixtures reach, worked out by hand.

use cad_geom::det::DetMath;
use serde_json::Value;
use solidcraft_derive::json;

use super::*;
use crate::Session;

fn run(s: &mut Session, id: &str, params: Value) -> Value {
    s.execute(id, &params).unwrap_or_else(|e| panic!("{id} {params}: {e}"))
}

/// A 40 x 40 x 10 plate from the origin up; one setup with stock 2 mm round it, 1 on top and 2
/// below (a box 44 x 44 from Z -2 to 11 in the WCS, which is the design's).
fn plate() -> (Session, String) {
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 40, "width": 40, "height": 10, "corner": [0, 0, 0], "operation": "new", "body_name": "Part"}));
    let setup =
        run(&mut s, "cam.setup.create", json!({"op_number": 10, "part_bodies": ["Part"], "stock_around": {"side": 2.0, "top": 1.0, "bottom": 2.0}}))
            ["setup"]
            .as_str()
            .unwrap()
            .to_string();
    (s, setup)
}

fn ceiling(s: &Session, setup: &str, frame: &Frame) -> Result<Ceiling, String> {
    let st = s.world_state().unwrap();
    let mfg = &s.doc.manufacture;
    let one = mfg.setups.iter().find(|x| x.id == setup).unwrap();
    setup_ceiling(&st, &mfg.setups, one, frame)
}

fn near(a: Option<f64>, b: f64) {
    let a = a.expect("a height");
    assert!((a - b).abs() < 1e-6, "{a} is not {b}");
}

#[test]
fn the_stock_top_counts_in_the_wcs_and_tilted_a_corner_does() {
    let (s, setup) = plate();
    let wcs = Frame::new([0.0; 3], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]).unwrap();
    near(ceiling(&s, &setup, &wcs).unwrap().top, 11.0);
    // Tilted 30° about X (Z towards -Y): the highest corner is (any x, -2, 11), at
    // -(-2) sin 30° + 11 cos 30°.
    let (sn, cs) = 30f64.to_radians().det_sin_cos();
    let tilted = Frame::new([0.0; 3], [1.0, 0.0, 0.0], [0.0, -sn, cs]).unwrap();
    near(ceiling(&s, &setup, &tilted).unwrap().top, 2.0 * sn + 11.0 * cs);
}

#[test]
fn a_fixture_body_taller_than_the_stock_sets_the_height() {
    let (mut s, setup) = plate();
    run(&mut s, "solid.box", json!({"length": 6, "width": 40, "height": 40, "corner": [44, 0, 0], "operation": "new", "body_name": "Clamp"}));
    run(&mut s, "cam.setup.update", json!({"setup": setup, "fixture_bodies": ["Clamp"]}));
    let wcs = Frame::new([0.0; 3], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]).unwrap();
    let c = ceiling(&s, &setup, &wcs).unwrap();
    near(c.top, 40.0);
    assert_eq!(c.read, vec!["Clamp".to_string()], "the fixture body is named for the toolpath's keeping");
}

/// Stock of several bodies counts by the highest of them all, whichever is named first, and every
/// one is named for the toolpath's keeping (Verify Vera on #683).
#[test]
fn a_stock_of_several_bodies_counts_by_its_highest() {
    let (mut s, setup) = plate();
    for (name, x, height) in [("Low", 0, 12), ("High", 50, 25)] {
        run(&mut s, "solid.box", json!({"length": 40, "width": 40, "height": height, "corner": [x, 0, 0], "operation": "new", "body_name": name}));
    }
    let wcs = Frame::new([0.0; 3], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]).unwrap();
    for (first, second) in [("Low", "High"), ("High", "Low")] {
        run(&mut s, "cam.setup.update", json!({"setup": setup, "stock": {"kind": "body", "body": first, "also": [second]}}));
        let c = ceiling(&s, &setup, &wcs).unwrap();
        near(c.top, 25.0);
        assert_eq!(c.read, vec![first.to_string(), second.to_string()]);
    }
}

/// Turned over for a second setup whose stock is what the first left: the first setup's stock
/// box counts, seen from below (its bottom at Z -2 is the highest point along -Z).
#[test]
fn stock_left_by_an_earlier_setup_counts_as_that_setups_stock() {
    let (mut s, first) = plate();
    let second = run(
        &mut s,
        "cam.setup.create",
        json!({"op_number": 20, "part_bodies": ["Part"], "wcs": {"origin": [0, 0, 0], "x_axis": [1, 0, 0], "z_axis": [0, 0, -1]},
               "stock": {"kind": "from_setup", "setup": first}}),
    )["setup"]
        .as_str()
        .unwrap()
        .to_string();
    let flipped = Frame::new([0.0; 3], [1.0, 0.0, 0.0], [0.0, 0.0, -1.0]).unwrap();
    near(ceiling(&s, &second, &flipped).unwrap().top, 2.0);

    // The key of what it read changes with the first setup's stock.
    let key = |setups: &[Setup]| {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        hash_ceiling_inputs(setups, setups.iter().find(|x| x.id == second).unwrap(), &mut h);
        h.finish()
    };
    let mut setups = s.doc.manufacture.setups.clone();
    let before = key(&setups);
    if let Some(one) = setups.iter_mut().find(|x| x.id == first) {
        one.stock = Stock::Box { min: [-2.0, -2.0, -5.0], max: [42.0, 42.0, 11.0], tenon: None };
    }
    assert_ne!(key(&setups), before, "an earlier setup's stock is part of the key");

    // A chain that comes back round to itself is refused by name, and so is a missing setup.
    let st = s.world_state().unwrap();
    let mut setups = s.doc.manufacture.setups.clone();
    let ids: Vec<String> = setups.iter().map(|x| x.id.clone()).collect();
    setups[0].stock = Stock::FromSetup { setup: ids[1].clone(), cuts: Vec::new() };
    let e = setup_ceiling(&st, &setups, &setups[1], &flipped).unwrap_err();
    assert!(e.contains("comes back round"), "{e}");
    setups[0].stock = Stock::FromSetup { setup: "gone".into(), cuts: Vec::new() };
    let e = setup_ceiling(&st, &setups, &setups[1], &flipped).unwrap_err();
    assert!(e.contains("\"gone\""), "{e}");
}

/// A cylinder stock along the WCS Z, seen in a frame tilted 30°: its top rim's highest point,
/// the axis end's height plus the radius times sin 30°.
#[test]
fn a_cylinder_stock_tilted_reaches_its_rim() {
    let (s, _) = plate();
    let st = s.world_state().unwrap();
    let mut setups = s.doc.manufacture.setups.clone();
    setups[0].stock = Stock::Cylinder { center: [20.0, 20.0, 0.0], radius: 25.0, z_min: -2.0, z_max: 11.0 };
    let (sn, cs) = 30f64.to_radians().det_sin_cos();
    let tilted = Frame::new([0.0; 3], [1.0, 0.0, 0.0], [0.0, -sn, cs]).unwrap();
    // The axis ends: (20, 20, z) has height -20 sin 30° + z cos 30°.
    let want = -20.0 * sn + 11.0 * cs + 25.0 * sn;
    // The part (the plate) reaches (x, 0, 10): 10 cos 30°, lower.
    assert!(want > 10.0 * cs);
    near(setup_ceiling(&st, &setups, &setups[0], &tilted).unwrap().top, want);
}

/// An imported vise (a mesh body, here a 10 x 20 x 30 box from the origin) as a fixture: its
/// highest point counts, straight up and tilted 30° about X (the corner at y 0, z 30 is highest:
/// 30 cos 30°, above the stock's 2 sin 30° + 11 cos 30°).
#[test]
fn a_mesh_fixture_counts_by_its_highest_point() {
    let mut s = crate::tests::mesh_convert::imported_box();
    run(&mut s, "solid.box", json!({"length": 40, "width": 40, "height": 10, "corner": [20, 0, 0], "operation": "new", "body_name": "Part"}));
    let setup = run(
        &mut s,
        "cam.setup.create",
        json!({"op_number": 10, "part_bodies": ["Part"], "fixture_bodies": ["Mesh"], "stock_around": {"side": 2.0, "top": 1.0, "bottom": 2.0}}),
    )["setup"]
        .as_str()
        .unwrap()
        .to_string();
    let wcs = Frame::new([0.0; 3], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]).unwrap();
    let c = ceiling(&s, &setup, &wcs).unwrap();
    near(c.top, 30.0);
    assert_eq!(c.read, vec!["Mesh".to_string()]);
    let (sn, cs) = 30f64.to_radians().det_sin_cos();
    let tilted = Frame::new([0.0; 3], [1.0, 0.0, 0.0], [0.0, -sn, cs]).unwrap();
    near(ceiling(&s, &setup, &tilted).unwrap().top, 30.0 * cs);
}
