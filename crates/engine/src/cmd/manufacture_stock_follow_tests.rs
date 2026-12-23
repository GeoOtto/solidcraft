//! Stock given as an amount added to the part goes with the part; typed stock stays and is said.

use serde_json::Value;
use solidcraft_derive::json;

use super::*;

fn run(s: &mut Session, id: &str, params: Value) -> Value {
    s.execute(id, &params).unwrap_or_else(|e| panic!("{id} {params}: {e}"))
}

/// A 12 x 4 x 1 in part in an inch design, and the box feature that makes it.
fn plate() -> (Session, Value) {
    let mut s = Session::default();
    run(&mut s, "document.units", json!({"units": "in"}));
    run(&mut s, "solid.box", json!({"length": 12, "width": 4, "height": 1, "body_name": "Part"}));
    let feature = json!(s.doc.features.last().unwrap().id);
    (s, feature)
}

/// The stock's size, in.
fn size(s: &Session, setup: usize) -> [f64; 3] {
    let (lo, hi) = match &s.doc.manufacture.setups[setup].stock {
        Stock::Box { min, max, .. } => (*min, *max),
        Stock::Cylinder { radius: r, z_min, z_max, .. } | Stock::Tube { outer_radius: r, z_min, z_max, .. } => ([-r, -r, *z_min], [*r, *r, *z_max]),
        other => panic!("{other:?}"),
    };
    std::array::from_fn(|k| (hi[k] - lo[k]) / 25.4)
}

fn close(a: [f64; 3], b: [f64; 3]) -> bool {
    a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-6)
}

#[test]
fn stock_added_to_the_part_grows_with_it_in_one_undo_step() {
    let (mut s, feature) = plate();
    run(&mut s, "cam.setup.create", json!({"part_bodies": ["Part"], "stock_around": {"side": 0.125, "top": 0.05, "bottom": 0.1}}));
    run(&mut s, "cam.setup.create", json!({"part_bodies": ["Part"], "stock_around": {"shape": "tube", "side": 0.125, "inner_diameter": 0.5}}));
    assert!(close(size(&s, 0), [12.25, 4.25, 1.15]), "{:?}", size(&s, 0));
    let steps = s.undo.len();
    run(&mut s, "timeline.edit", json!({"feature": feature, "set": {"length": 15}}));
    assert!(close(size(&s, 0), [15.25, 4.25, 1.15]), "the box follows: {:?}", size(&s, 0));
    let across = 2.0 * (7.5f64.hypot(2.0) + 0.125);
    assert!(close(size(&s, 1), [across, across, 1.0]), "so does the tube: {:?}", size(&s, 1));
    assert!(matches!(s.doc.manufacture.setups[1].stock, Stock::Tube { inner_radius, .. } if (inner_radius - 6.35).abs() < 1e-9), "with its bore");
    assert_eq!(s.undo.len(), steps + 1, "one step");
    run(&mut s, "edit.undo", json!({}));
    assert!(close(size(&s, 0), [12.25, 4.25, 1.15]), "one undo takes both back");
    run(&mut s, "edit.redo", json!({}));
    assert!(close(size(&s, 0), [15.25, 4.25, 1.15]), "and redo brings both");
    run(&mut s, "timeline.edit", json!({"feature": feature, "set": {"length": 10}}));
    assert!(close(size(&s, 0), [10.25, 4.25, 1.15]), "it shrinks too: {:?}", size(&s, 0));
}

/// A change inside the part leaves the stock, to the last digit, and with it every toolpath's key.
#[test]
fn a_hole_in_the_part_leaves_its_stock_as_it_was() {
    let (mut s, _) = plate();
    run(&mut s, "cam.setup.create", json!({"part_bodies": ["Part"], "stock_around": {"side": 0.125}}));
    let was = s.doc.manufacture.clone();
    run(&mut s, "solid.cylinder", json!({"diameter": 1, "height": 3, "base": [50.0, 50.0, -20.0], "operation": "cut", "body_name": "Part"}));
    assert_eq!(s.doc.manufacture, was);
}

/// Under an open sketch the part is rolled back to before it, and the stock stays as it is; the
/// finished sketch takes it along, also where the design is evaluated only later.
#[test]
fn a_finished_sketch_takes_the_stock_along() {
    for later in [false, true] {
        let mut s = Session::default();
        run(&mut s, "document.units", json!({"units": "in"}));
        run(&mut s, "sketch.create", json!({"plane": "XY", "name": "Outline"}));
        let points = json!([[0, 0], [304.8, 0], [304.8, 101.6], [0, 101.6]]);
        let line = run(&mut s, "sketch.line", json!({"points": points, "closed": true}));
        let first = line["created"]["curves"][0].as_str().unwrap().to_string();
        run(&mut s, "sketch.finish", json!({}));
        run(&mut s, "solid.extrude", json!({"distance": 1}));
        run(&mut s, "cam.setup.create", json!({"part_bodies": ["Body1"], "stock_around": {"side": 0.125}}));
        assert!(close(size(&s, 0), [12.25, 4.25, 1.0]), "{:?}", size(&s, 0));

        run(&mut s, "sketch.edit", json!({"sketch": "Outline"}));
        run(&mut s, "sketch.move_point", json!({"point": format!("{first}.end"), "to": [381, 0]}));
        assert!(close(size(&s, 0), [12.25, 4.25, 1.0]), "still sketching: {:?}", size(&s, 0));
        if later {
            s.leaves_evaluation = &["sketch.finish"];
        }
        run(&mut s, "sketch.finish", json!({}));
        s.leaves_evaluation = &[];
        let steps = s.undo.len();
        run(&mut s, "model.faces", json!({"body": "Body1"}));
        assert!(close(size(&s, 0), [15.25, 4.25, 1.0]), "evaluated later: {later}: {:?}", size(&s, 0));
        assert_eq!(s.undo.len(), steps, "no step of its own");
    }
}

#[test]
fn typed_stock_stays_and_is_said_when_the_part_outgrows_it() {
    let (mut s, feature) = plate();
    run(&mut s, "cam.setup.create", json!({"part_bodies": ["Part"], "stock_fixed": {"size": [12.5, 4.5, 1.25], "top": 0.05}}));
    let past = |s: &Session| part_past_stock(s, &s.doc.manufacture.setups[0]);
    assert_eq!(past(&s), None);
    run(&mut s, "timeline.edit", json!({"feature": feature, "set": {"length": 15}}));
    assert!(close(size(&s, 0), [12.5, 4.5, 1.25]), "as typed");
    // The part grows from one end: 15 in long in a 12.5 in blank centered on the 12 in one.
    assert!(matches!(past(&s), Some(SetupFinding::PartPastStock { by }) if (by / 25.4 - 2.75).abs() < 1e-6), "{:?}", past(&s));
    assert!(past(&s).unwrap().is_red());
}

/// The fixtures can't hold the stock the part now asks for: the part's change goes through, and
/// the stock stays with the part said to stick out.
#[test]
fn a_part_the_fixtures_cant_hold_is_still_changed() {
    let (mut s, feature) = plate();
    run(&mut s, "cam.setup.create", json!({"part_bodies": ["Part"], "stock_around": {"side": 0.125}}));
    s.doc_mut().manufacture.setups[0].part_bodies = vec!["Gone".into()];
    run(&mut s, "timeline.edit", json!({"feature": feature, "set": {"length": 15}}));
    assert!(close(size(&s, 0), [12.25, 4.25, 1.0]), "nothing to measure, so the stock stays");
    s.doc_mut().manufacture.setups[0].part_bodies = vec!["Part".into()];
    assert!(part_past_stock(&s, &s.doc.manufacture.setups[0]).is_some());
}
