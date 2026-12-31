//! The levels a height can be measured from, and heights that follow the top of a fixture.

use solidcraft_derive::json;

use super::*;
use crate::cmd::manufacture_toolpath::tests::{add_op, passes, plate, run};

fn now(s: &Session, setup: &str, plane: Option<WorkPlane>) -> HeightLevelsNow {
    height_levels(s, setup, None, plane.as_ref(), &|| false).unwrap()
}

/// A clamp beside the 60 x 40 x 20 plate, from the table up to `height`.
fn clamp(s: &mut Session, setup: &str, height: f64) {
    run(s, "solid.box", json!({"length": 6, "width": 40, "height": height, "corner": [70, 0, 0], "operation": "new", "body_name": "Clamp"}));
    run(s, "cam.setup.update", json!({"setup": setup, "fixture_bodies": ["Clamp"]}));
}

#[test]
fn every_level_of_the_setup_is_measured_and_no_fixture_has_none() {
    let (mut s, setup) = plate();
    let levels = now(&s, &setup, None);
    assert_eq!((levels.stock_top, levels.model_top, levels.model_bottom), (Some(21.0), Some(20.0), Some(0.0)), "{levels:?}");
    assert!(levels.stock_bottom.is_some_and(|z| z <= 0.0), "{levels:?}");
    assert_eq!(levels.fixture_top, None);
    clamp(&mut s, &setup, 32.0);
    let levels = now(&s, &setup, None);
    assert!(levels.fixture_top.is_some_and(|z| (z - 32.0).abs() < 1e-6), "{levels:?}");
    assert_eq!(levels.of(&HeightFrom::FixtureTop), levels.fixture_top);

    // Along a plane's own Z, from its own origin: looking along X at a plane at x = 10.
    let along_x = now(&s, &setup, Some(([10.0, 0.0, 0.0], [0.0, 1.0, 0.0], [1.0, 0.0, 0.0])));
    assert!(along_x.model_top.is_some_and(|z| (z - 50.0).abs() < 1e-6), "{along_x:?}");
    assert!(along_x.fixture_top.is_some_and(|z| (z - 66.0).abs() < 1e-6), "{along_x:?}");
}

/// A bottom kept over the clamp goes up with it; with the clamp gone it stays where it was, and
/// says why.
#[test]
fn a_height_from_the_fixture_top_follows_the_fixture() {
    let (mut s, setup) = plate();
    clamp(&mut s, &setup, 12.0);
    let mut p = passes(50.0, 40.0);
    let at = |kind: &str, offset: f64| json!({"from": {"kind": kind}, "offset": offset});
    p["height_refs"] =
        json!({"top": at("stock_top", 0.0), "bottom": at("fixture_top", 1.5), "clearance": at("top", 15.0), "retract": at("top", 5.0)});
    let op = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "face", "passes": p}));
    let bottom = |s: &Session| {
        let (si, oi) = s.doc.manufacture.find_operation(&op).unwrap();
        super::super::manufacture_heights::passes_of(&s.doc.manufacture.setups[si].operations[oi].kind).unwrap().bottom
    };
    run(&mut s, "cam.operation.resolve_heights", json!({}));
    assert!((bottom(&s) - 13.5).abs() < 1e-6, "{}", bottom(&s));
    let made = run(&mut s, "cam.operation.generate", json!({"operation": op}));
    assert!((made["generated"][0]["stats"]["z_min"].as_f64().unwrap() - 13.5).abs() < 1e-6, "{made}");

    run(&mut s, "cam.setup.update", json!({"setup": setup, "fixture_bodies": []}));
    let r = run(&mut s, "cam.operation.resolve_heights", json!({}));
    assert_eq!(r["unresolved"][0]["height"], json!("bottom"), "{r}");
    assert!((bottom(&s) - 13.5).abs() < 1e-6, "never zero");
}

#[test]
fn a_picked_face_gives_its_level_until_it_is_gone() {
    let (s, setup) = plate();
    let floor = crate::cmd::manufacture_toolpath::tests::floor_face(&s);
    assert!(face_level(&s, &setup, None, &floor).is_some_and(|z| (z - 15.0).abs() < 1e-6));
    assert_eq!(face_level(&s, &setup, None, "Part::gone"), None);
}
