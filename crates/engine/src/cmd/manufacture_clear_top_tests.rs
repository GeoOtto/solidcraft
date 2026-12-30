//! What stands highest over an operation, worked out by hand.

use solidcraft_derive::json;

use super::*;
use crate::cmd::manufacture_toolpath::tests::{add_op, passes, plate, run};

fn clear(s: &Session, setup: &str, before: Option<&str>, ignored: &[&str]) -> ClearHeights {
    let ignored: Vec<String> = ignored.iter().map(|n| (*n).to_string()).collect();
    clear_heights(s, setup, before, None, &ignored, None).unwrap()
}

fn near(h: &Option<Highest>, top: f64, by: StandsHighest) {
    let h = h.as_ref().expect("a height");
    assert!((h.top - top).abs() < 1e-6 && h.by == by, "{h:?} is not {top} by {by:?}");
}

/// A clamp beside the plate, from the table up to `height`.
fn clamp(s: &mut Session, setup: &str, height: f64) {
    run(s, "solid.box", json!({"length": 6, "width": 40, "height": height, "corner": [70, 0, 0], "operation": "new", "body_name": "Clamp"}));
    run(s, "cam.setup.update", json!({"setup": setup, "fixture_bodies": ["Clamp"]}));
}

fn face(s: &mut Session, setup: &str) -> String {
    let mut p = passes(21.0, 20.0);
    p["stepover"] = json!(7.0);
    add_op(s, setup, json!({"kind": "three_axis", "strategy": "face", "passes": p}))
}

#[test]
fn the_first_operation_goes_over_the_raw_stock() {
    let (s, setup) = plate();
    let c = clear(&s, &setup, None, &[]);
    near(&c.clearance, 21.0, StandsHighest::Stock);
    near(&c.retract, 21.0, StandsHighest::Stock);
    assert_eq!((c.stock, c.unread.len()), (StockRead::Raw, 0), "{:?}", c.unread);
    assert_eq!((c.part_top, c.stock_top), (Some(20.0), Some(21.0)));
}

#[test]
fn after_a_face_the_retract_is_over_the_faced_part_and_the_clearance_still_over_the_raw_stock() {
    let (mut s, setup) = plate();
    let op = face(&mut s, &setup);
    let c = clear(&s, &setup, None, &[]);
    near(&c.retract, 21.0, StandsHighest::Stock);
    assert_eq!(c.stock, StockRead::RawForNow, "the face has no toolpath yet");
    assert_eq!(c.stock_top, Some(21.0));

    run(&mut s, "cam.operation.generate", json!({"operation": op}));
    let c = clear(&s, &setup, None, &[]);
    near(&c.retract, 20.0, StandsHighest::Part);
    near(&c.clearance, 21.0, StandsHighest::Stock);
    assert_eq!(c.stock, StockRead::Left);
    assert_eq!(c.stock_top, Some(20.0), "faced off: the part's own top");

    // The face itself still starts over the raw stock.
    let c = clear(&s, &setup, Some(&op), &[]);
    near(&c.retract, 21.0, StandsHighest::Stock);
    assert_eq!(c.stock, StockRead::Raw);
}

#[test]
fn a_fixture_over_the_stock_sets_both_heights_and_is_named() {
    let (mut s, setup) = plate();
    clamp(&mut s, &setup, 40.0);
    let c = clear(&s, &setup, None, &[]);
    near(&c.clearance, 40.0, StandsHighest::Fixture);
    near(&c.retract, 40.0, StandsHighest::Fixture);
    let r = c.retract.unwrap();
    assert_eq!(r.fixture.as_deref(), Some("Clamp"));
    assert!(r.at_least.is_some_and(|z| z >= 40.0), "{r:?}");
    assert!(c.ignored.is_none());
}

#[test]
fn an_ignored_fixture_counts_for_the_clearance_only_and_is_told() {
    let (mut s, setup) = plate();
    clamp(&mut s, &setup, 40.0);
    let c = clear(&s, &setup, None, &["Clamp"]);
    near(&c.clearance, 40.0, StandsHighest::Fixture);
    near(&c.retract, 21.0, StandsHighest::Stock);
    near(&c.ignored, 40.0, StandsHighest::Fixture);
}

#[test]
fn a_missing_body_is_named_and_the_rest_is_kept() {
    let (mut s, setup) = plate();
    clamp(&mut s, &setup, 40.0);
    let i = s.doc.manufacture.setups.iter().position(|x| x.id == setup).unwrap();
    let setup_i = &mut std::sync::Arc::make_mut(&mut s.doc_mut().manufacture).setups[i];
    setup_i.fixture_bodies.push("Gone".into());
    setup_i.part_bodies.push("Lost".into());
    let c = clear(&s, &setup, None, &[]);
    near(&c.clearance, 40.0, StandsHighest::Fixture);
    let names: Vec<&str> = c.unread.iter().map(|u| u.name.as_str()).collect();
    assert_eq!(names, ["Lost", "Gone"], "{:?}", c.unread);
}

#[test]
fn a_work_plane_measures_along_its_own_z() {
    let (s, setup) = plate();
    // Z along design +X: the 60 plate with 2 of stock round it ends at x = 62.
    let c = clear_heights(&s, &setup, None, Some(([0.0; 3], [0.0, 1.0, 0.0], [1.0, 0.0, 0.0])), &[], None).unwrap();
    near(&c.clearance, 62.0, StandsHighest::Stock);
}

#[test]
fn measure_answers_it_only_when_asked() {
    let (mut s, setup) = plate();
    assert!(run(&mut s, "cam.geometry.measure", json!({"setup": setup})).get("clear").is_none());
    let m = run(&mut s, "cam.geometry.measure", json!({"setup": setup, "clear": true}));
    assert_eq!((&m["clear"]["retract"]["by"], &m["clear"]["stock"]), (&json!("stock"), &json!("raw")), "{m}");
}

#[test]
fn a_set_stop_ends_it() {
    let (s, setup) = plate();
    assert!(clear_heights(&s, &setup, None, None, &[], Some(&AtomicBool::new(true))).is_err());
}

/// A vise whose place is a guess is still gone over, so it is not among what the heights leave out.
#[test]
fn a_vise_at_a_guessed_place_is_gone_over_and_named_as_a_guess() {
    use super::super::manufacture_fixture_solids::tests::{folder, plain, vise, write_vise};
    use solidcraft_doc::manufacture::model::FixtureUse;
    let dir = folder();
    let mut def = vise(&write_vise(dir.path()));
    def.seat = None;
    let (mut s, setup) = plate();
    s.cam_fixture_folder = Some(dir.path().to_string_lossy().into_owned());
    let i = s.doc.manufacture.setups.iter().position(|x| x.id == setup).unwrap();
    std::sync::Arc::make_mut(&mut s.doc_mut().manufacture).setups[i].workholding =
        vec![FixtureUse { id: String::new(), def, config: plain(), at: None, offset: None, idle: false, group: None, joined: None, joint: None, piece: None, jaws: None }];
    let c = clear(&s, &setup, None, &[]);
    assert!(c.unread.is_empty(), "{:?}", c.unread);
    let names: Vec<&str> = c.guessed.iter().map(|u| u.name.as_str()).collect();
    assert_eq!(names, ["vise"], "{:?}", c.guessed);
}
