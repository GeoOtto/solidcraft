//! Formulas kept in an operation's boxes, worked out again when the operation is saved or its
//! tool changes (`manufacture_formulas`; Verify Vera's conditions on #469).

use serde_json::Value;
use solidcraft_derive::json;

use crate::Session;

fn run(s: &mut Session, id: &str, params: Value) -> Value {
    s.execute(id, &params).unwrap_or_else(|e| panic!("{id} {params}: {e}"))
}

/// A 10 mm flat end mill with 22 mm of flute, in the CAM model's JSON.
fn end_mill(flute: f64) -> Value {
    json!({
        "id": "em10", "number": 1, "length_offset": 1, "diameter_offset": 1,
        "kind": "flat_end_mill", "description": "10 mm 3 flute", "vendor": null, "product_id": null,
        "diameter": 10.0, "corner_radius": 0.0, "tip_angle": null, "flute_length": flute,
        "shoulder_length": 25.0, "body_length": 40.0, "overall_length": 75.0, "shaft_diameter": 10.0,
        "flutes": 3, "thread_pitch": null, "material": "carbide", "coolant": "flood", "holder": null,
        "presets": []
    })
}

fn face() -> Value {
    json!({"kind": "three_axis", "strategy": "face", "passes": {"top": 0.0, "bottom": -1.0, "stepdown": 1.0, "stepover": 7.0,
        "radial_stock_to_leave": 0.0, "axial_stock_to_leave": 0.0, "clearance_height": 15.0, "retract_height": 5.0,
        "ramp_angle": null, "lead_radius": 1.0}})
}

/// A part, the end mill and one face operation; the operation's id.
fn setup_with_op() -> (Session, String) {
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 40, "width": 30, "height": 20, "body_name": "Part"}));
    run(&mut s, "cam.tools.add", json!({"tools": [end_mill(22.0)]}));
    let setup = run(&mut s, "cam.setup.create", json!({}))["setup"].as_str().unwrap().to_string();
    let op = run(
        &mut s,
        "cam.operation.create",
        json!({"setup": setup, "tool": "em10", "kind": face(), "spindle_rpm": 9000.0, "cutting_feed": 2000.0, "plunge_feed": 500.0}),
    )["operation"]
        .as_str()
        .unwrap()
        .to_string();
    (s, op)
}

fn op_json(s: &mut Session) -> Value {
    run(s, "cam.program", json!({}))["program"]["setups"][0]["operations"][0].clone()
}

fn findings(s: &mut Session) -> Vec<Value> {
    run(s, "cam.program", json!({}))["program"]["setups"][0]["findings"].as_array().cloned().unwrap_or_default()
}

fn stepdown(s: &mut Session) -> f64 {
    op_json(s)["kind"]["passes"]["stepdown"].as_f64().unwrap()
}

#[test]
fn a_kept_formula_follows_the_tool_and_undoes_with_the_tool_change() {
    let (mut s, op) = setup_with_op();
    let formulas = json!([{"field": "passes.stepdown", "text": "flute - 2", "unit": "mm"}]);
    run(&mut s, "cam.operation.update", json!({"operation": op, "formulas": formulas}));
    assert!((stepdown(&mut s) - 20.0).abs() < 1e-9);
    assert_eq!(op_json(&mut s)["formulas"], formulas, "the text is kept beside the number");
    // The tool is changed in place: the box follows it.
    run(&mut s, "cam.tools.add", json!({"tools": [end_mill(30.0)]}));
    assert!((stepdown(&mut s) - 28.0).abs() < 1e-9);
    // One undo puts back the tool and the number together.
    run(&mut s, "edit.undo", json!({}));
    assert!((stepdown(&mut s) - 20.0).abs() < 1e-9);
    assert!(findings(&mut s).is_empty());
}

#[test]
fn bare_numbers_are_read_in_the_unit_they_were_typed_in() {
    let (mut s, op) = setup_with_op();
    run(&mut s, "cam.operation.update", json!({"operation": op, "formulas": [{"field": "passes.stepdown", "text": "0.5", "unit": "inch"}]}));
    assert!((stepdown(&mut s) - 12.7).abs() < 1e-9);
    // A tool word is a length whatever the unit: half the 22 mm flute either way.
    for unit in ["inch", "mm"] {
        run(&mut s, "cam.operation.update", json!({"operation": op, "formulas": [{"field": "passes.stepdown", "text": "flute / 2", "unit": unit}]}));
        assert!((stepdown(&mut s) - 11.0).abs() < 1e-9, "{unit}");
    }
}

#[test]
fn a_formula_that_fails_keeps_the_last_number_and_is_a_warning_until_it_works() {
    let (mut s, op) = setup_with_op();
    run(&mut s, "cam.operation.update", json!({"operation": op, "formulas": [{"field": "passes.stepdown", "text": "flute - 2", "unit": "mm"}]}));
    // A word that names nothing: the box keeps 20, and the setup says why.
    run(&mut s, "cam.operation.update", json!({"operation": op, "formulas": [{"field": "passes.stepdown", "text": "flutes - 2", "unit": "mm"}]}));
    assert!((stepdown(&mut s) - 20.0).abs() < 1e-9);
    let f = findings(&mut s);
    assert_eq!(f.len(), 1, "{f:?}");
    assert_eq!(f[0]["kind"], "formula_not_used");
    assert_eq!(f[0]["operation"], json!(op));
    assert!(f[0]["why"].as_str().unwrap().contains("flutes"), "{f:?}");
    // An answer the box refuses (a stepdown below zero) is kept out the same way.
    run(&mut s, "cam.operation.update", json!({"operation": op, "formulas": [{"field": "passes.stepdown", "text": "-flute", "unit": "mm"}]}));
    assert!((stepdown(&mut s) - 20.0).abs() < 1e-9);
    assert!(findings(&mut s)[0]["why"].as_str().unwrap().contains("refused"));
    // Fixed: the warning goes.
    run(&mut s, "cam.operation.update", json!({"operation": op, "formulas": [{"field": "passes.stepdown", "text": "flute / 4", "unit": "mm"}]}));
    assert!((stepdown(&mut s) - 5.5).abs() < 1e-9);
    assert!(findings(&mut s).is_empty());
}

#[test]
fn a_box_the_operation_lacks_is_refused_by_name_and_hostile_formulas_change_nothing() {
    let (mut s, op) = setup_with_op();
    let before = op_json(&mut s);
    for bad in [
        json!([{"field": "tool.diameter", "text": "1", "unit": "mm"}]),
        json!([{"field": "passes.height_refs.bottom.offset", "text": "-flute", "unit": "mm"}]),
        json!([{"field": "passes.stepdown", "text": "1", "unit": "feet"}]),
        json!([{"field": "passes.stepdown", "text": "1".repeat(500), "unit": "mm"}]),
        json!("not a list"),
    ] {
        let e = s.execute("cam.operation.update", &json!({"operation": op, "formulas": bad})).unwrap_err().to_string();
        assert!(!e.is_empty());
    }
    let e = s
        .execute("cam.operation.update", &json!({"operation": op, "formulas": [{"field": "tool.diameter", "text": "1", "unit": "mm"}]}))
        .unwrap_err()
        .to_string();
    assert!(e.contains("tool.diameter"), "{e}");
    assert_eq!(op_json(&mut s), before);
    // Deeply nested or huge text is worked out or refused, never a crash.
    let nested = format!("{}flute{}", "(".repeat(20), ")".repeat(20));
    run(&mut s, "cam.operation.update", json!({"operation": op, "formulas": [{"field": "passes.stepdown", "text": nested, "unit": "mm"}]}));
    assert!((stepdown(&mut s) - 22.0).abs() < 1e-9);
    let deep = format!("{}flute{}", "(".repeat(97), ")".repeat(97));
    run(&mut s, "cam.operation.update", json!({"operation": op, "formulas": [{"field": "passes.stepdown", "text": deep, "unit": "mm"}]}));
    assert!((stepdown(&mut s) - 22.0).abs() < 1e-9, "worked out or refused, the box holds a good number");
    run(&mut s, "cam.operation.update", json!({"operation": op, "formulas": [{"field": "passes.stepdown", "text": "1e308 * 1e308", "unit": "mm"}]}));
    assert!((stepdown(&mut s) - 22.0).abs() < 1e-9, "an answer that is not a number keeps the last one");
}

#[test]
fn a_switched_strategy_drops_the_formula_its_box_went_with() {
    let (mut s, op) = setup_with_op();
    // A bottom measured from the top: its offset takes a formula.
    let r = |kind: &str, offset: f64| json!({"from": {"kind": kind}, "offset": offset});
    let mut kind = face();
    kind["passes"]["height_refs"] =
        json!({"top": r("model_top", 0.0), "bottom": r("top", -1.0), "clearance": r("top", 10.0), "retract": r("top", 3.0)});
    run(&mut s, "cam.operation.update", json!({"operation": op, "kind": kind}));
    let formulas = json!([{"field": "passes.height_refs.bottom.offset", "text": "-flute / 2", "unit": "mm"}]);
    run(&mut s, "cam.operation.update", json!({"operation": op, "formulas": formulas}));
    assert!(op_json(&mut s).get("formulas").is_some());
    // Switched to a 3D contour with plain heights: the kept formula's box went away with the
    // height reference (every 3D strategy has passes now, so the passes' own boxes stay).
    let mut contour = face();
    contour["strategy"] = json!("contour3d");
    contour["faces"] = json!([]);
    run(&mut s, "cam.operation.update", json!({"operation": op, "kind": contour}));
    assert!(op_json(&mut s).get("formulas").is_none(), "dropped");
    let f = findings(&mut s);
    assert_eq!(f.len(), 1, "{f:?}");
    assert!(f[0]["why"].as_str().unwrap().contains("dropped"));
    // Deleting the operation takes its warning too.
    run(&mut s, "cam.operation.delete", json!({"operation": op}));
    assert!(findings(&mut s).is_empty());
}

#[test]
fn a_new_operation_keeps_and_works_out_its_formulas() {
    let (mut s, _) = setup_with_op();
    let setup = run(&mut s, "cam.program", json!({}))["program"]["setups"][0]["id"].as_str().unwrap().to_string();
    let op = run(
        &mut s,
        "cam.operation.create",
        json!({"setup": setup, "tool": "em10", "kind": face(), "spindle_rpm": 9000.0, "cutting_feed": 2000.0, "plunge_feed": 500.0,
               "before": null, "formulas": [{"field": "passes.stepover", "text": "dia * 0.4", "unit": "inch"}]}),
    )["operation"]
        .as_str()
        .unwrap()
        .to_string();
    let p = run(&mut s, "cam.program", json!({}))["program"].clone();
    let made = p["setups"][0]["operations"].as_array().unwrap().iter().find(|o| o["id"] == json!(op)).unwrap().clone();
    assert!((made["kind"]["passes"]["stepover"].as_f64().unwrap() - 4.0).abs() < 1e-9);
    // One that fails is still made, with its warning under its new id.
    let bad = run(
        &mut s,
        "cam.operation.create",
        json!({"setup": setup, "tool": "em10", "kind": face(), "spindle_rpm": 9000.0, "cutting_feed": 2000.0, "plunge_feed": 500.0,
               "formulas": [{"field": "passes.stepover", "text": "nothing", "unit": "mm"}]}),
    )["operation"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(findings(&mut s).iter().any(|f| f["operation"] == json!(bad)));
}

#[test]
fn a_formula_on_a_height_offset_moves_the_absolute_heights_with_it() {
    let (mut s, op) = setup_with_op();
    // Top on the model's top (the 20 mm box), bottom measured down from the top.
    let r = |kind: &str, offset: f64| json!({"from": {"kind": kind}, "offset": offset});
    let mut kind = face();
    kind["passes"]["height_refs"] =
        json!({"top": r("model_top", 0.0), "bottom": r("top", -1.0), "clearance": r("top", 10.0), "retract": r("top", 3.0)});
    run(&mut s, "cam.operation.update", json!({"operation": op, "kind": kind}));
    run(&mut s, "cam.operation.resolve_heights", json!({}));
    let formulas = json!([{"field": "passes.height_refs.bottom.offset", "text": "-flute / 2", "unit": "mm"}]);
    run(&mut s, "cam.operation.update", json!({"operation": op, "formulas": formulas}));
    let p = op_json(&mut s)["kind"]["passes"].clone();
    assert!((p["height_refs"]["bottom"]["offset"].as_f64().unwrap() + 11.0).abs() < 1e-9);
    // The absolute bottom every strategy reads moved with it: 20 - 11.
    let (top, bottom) = (p["top"].as_f64().unwrap(), p["bottom"].as_f64().unwrap());
    assert!((bottom - (top - 11.0)).abs() < 1e-6, "top {top} bottom {bottom}");
    // And again when the tool changes.
    run(&mut s, "cam.tools.add", json!({"tools": [end_mill(30.0)]}));
    let p = op_json(&mut s)["kind"]["passes"].clone();
    assert!((p["bottom"].as_f64().unwrap() - (p["top"].as_f64().unwrap() - 15.0)).abs() < 1e-6, "{p}");
}

#[test]
fn a_plain_number_typed_over_a_formula_wins_on_the_next_tool_change() {
    let (mut s, op) = setup_with_op();
    run(&mut s, "cam.operation.update", json!({"operation": op, "formulas": [{"field": "passes.stepdown", "text": "flute - 2", "unit": "mm"}]}));
    // The form saves a typed 3 mm as the number, with the formulas list less that box's.
    let mut kind = op_json(&mut s)["kind"].clone();
    kind["passes"]["stepdown"] = json!(3.0);
    run(&mut s, "cam.operation.update", json!({"operation": op, "kind": kind, "formulas": []}));
    assert!(op_json(&mut s).get("formulas").is_none());
    run(&mut s, "cam.tools.add", json!({"tools": [end_mill(30.0)]}));
    assert!((stepdown(&mut s) - 3.0).abs() < 1e-9, "the typed number stays");
}
