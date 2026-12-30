use super::*;
use crate::HeightRefs;

fn op(kind: serde_json::Value) -> Operation {
    serde_json::from_value(serde_json::json!({
        "id": "op1", "name": "A", "tool": "t", "preset": null, "spindle_rpm": 1.0, "cutting_feed": 1.0, "plunge_feed": 1.0, "coolant": "off",
        "kind": kind, "suppressed": false
    }))
    .expect("an operation")
}

fn pocket() -> Operation {
    op(serde_json::json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [], "passes": {
        "top": 0.0, "bottom": -5.0, "stepdown": 2.0, "stepover": 3.0, "radial_stock_to_leave": 0.0, "axial_stock_to_leave": 0.0,
        "clearance_height": 20.0, "retract_height": 10.0, "ramp_angle": null, "lead_radius": 1.0
    }}))
}

fn math(field: &str, text: &str) -> FieldFormula {
    FieldFormula { field: field.into(), text: text.into(), unit: "in".into() }
}

#[test]
fn an_operation_without_math_saves_as_it_did() {
    let saved = serde_json::to_value(pocket()).unwrap();
    assert!(saved.get("formulas").is_none(), "{saved}");
}

#[test]
fn every_field_reads_back_what_was_put_in_it() {
    let mut op = pocket();
    for (field, _) in FIELDS {
        let had = op.formula_number(field);
        assert_eq!(op.set_formula_number(field, 1.5), had.is_some(), "{field}");
        assert_eq!(op.formula_number(field), had.map(|_| 1.5), "{field}");
    }
}

#[test]
fn a_height_measured_from_a_level_keeps_the_level() {
    let mut op = pocket();
    let at = |from: HeightFrom, offset: f64| HeightRef { from, offset, follows: false, lost_over_top: None };
    let passes = op.strategy_mut().and_then(Strategy::passes_mut).unwrap();
    passes.height_refs = Some(Box::new(HeightRefs {
        top: at(HeightFrom::Absolute, 0.0),
        bottom: at(HeightFrom::StockTop, -6.0),
        clearance: at(HeightFrom::Absolute, 20.0),
        retract: at(HeightFrom::Absolute, 10.0),
    }));
    assert_eq!(op.formula_number("bottom"), Some(-6.0));
    assert!(op.set_formula_number("bottom", -8.0) && op.set_formula_number("clearance", 30.0));
    let passes = op.strategy_mut().and_then(Strategy::passes_mut).unwrap();
    let refs = passes.height_refs.as_deref().unwrap();
    assert_eq!((passes.bottom, refs.bottom.offset), (-7.0, -8.0));
    assert_eq!((passes.clearance_height, refs.clearance.offset), (30.0, 30.0));
}

#[test]
fn a_hostile_file_is_trimmed() {
    let mut op = pocket();
    op.formulas =
        vec![math("no_such", "1+1"), math("peck", "1+1"), math("ramp_angle", "1+1"), math("bottom", " "), math("bottom", &"é".repeat(LONGEST + 1))];
    op.formulas.extend([math("bottom", "-flute"), math("bottom", "-dia")]);
    op.trim_formulas();
    assert_eq!(op.formulas, [math("bottom", "-flute")]);
    op.formulas = vec![math("stepdown", "1+1"); 10_000];
    op.trim_formulas();
    assert_eq!(op.formulas.len(), 1);
}

#[test]
fn the_same_math_for_another_tool_is_the_same_cut() {
    let mut a = pocket();
    a.formulas = vec![math("bottom", "-diameter"), math("stepover", "diameter / 2")];
    let mut b = a.clone();
    b.tool = "another".into();
    assert!(b.set_formula_number("bottom", -3.0) && b.set_formula_number("stepover", 1.5));
    assert_ne!(a.kind, b.kind);
    let differs = crate::copies::differs(&a, &b);
    assert!(!differs.cut && differs.feeds);
    // Its own math, or a number without any, is another cut.
    b.formulas[1].text = "diameter / 3".into();
    assert!(crate::copies::differs(&a, &b).cut);
    (a.formulas, b.formulas) = (Vec::new(), Vec::new());
    assert!(crate::copies::differs(&a, &b).cut);
}
