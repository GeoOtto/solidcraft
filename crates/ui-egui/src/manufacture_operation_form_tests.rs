//! The operation form builds `cam.operation.create`'s parameters in millimetres.

use serde_json::{Value, json};

use super::*;

fn inch_doc() -> solidcraft_engine::doc::Document {
    solidcraft_engine::doc::Document { units: "in".into(), ..Default::default() }
}

#[test]
fn an_operation_form_sends_lengths_and_feeds_in_millimetres() {
    let program = json!({"tools": [{"id": "em10", "number": 1}]});
    let f = OperationForm {
        setup: "setup-1".into(),
        top: "0".into(),
        bottom: "-0.1".into(),
        stepdown: "0.05".into(),
        stepover: "0.2".into(),
        clearance: "0.6".into(),
        retract: "0.2".into(),
        feed: "50".into(),
        ..Default::default()
    };
    let p = operation_params(&inch_doc(), &program, &f).unwrap();
    assert_eq!(p["setup"], "setup-1");
    assert_eq!(p["tool"], "em10");
    assert_eq!(p["kind"]["kind"], "three_axis");
    assert_eq!(p["kind"]["strategy"], "face");
    let close = |v: &Value, mm: f64| (v.as_f64().unwrap() - mm).abs() < 1e-9;
    assert!(close(&p["kind"]["passes"]["bottom"], -2.54), "{p}");
    assert!(close(&p["kind"]["passes"]["clearance_height"], 15.24), "{p}");
    assert!(close(&p["cutting_feed"], 1270.0), "50 in/min is 1270 mm/min: {p}");
    assert!(p.get("spindle_rpm").is_none(), "blank speeds come from the tool's preset");
    assert!(operation_params(&inch_doc(), &json!({"tools": []}), &f).is_err(), "no tool, no operation");
}
