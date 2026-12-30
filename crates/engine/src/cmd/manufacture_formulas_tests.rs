use serde_json::Value as Json;
use solidcraft_derive::json;

use super::*;

const INCH: f64 = 25.4;

fn run(s: &mut Session, id: &str, p: Json) -> Json {
    s.execute(id, &p).unwrap_or_else(|e| panic!("{id}: {e}"))
}

fn end_mill(id: &str, flute: f64) -> Json {
    json!({
        "id": id, "number": 1, "length_offset": 1, "diameter_offset": 1, "kind": "flat_end_mill", "description": "end mill", "vendor": null,
        "product_id": null, "diameter": 12.7, "corner_radius": 0.0, "tip_angle": null, "flute_length": flute, "shoulder_length": flute,
        "body_length": 60.0, "overall_length": 90.0, "shaft_diameter": 12.7, "flutes": 4, "thread_pitch": null, "material": "carbide",
        "coolant": "flood", "holder": null, "presets": []
    })
}

fn pocket(bottom: f64, stepdown: f64) -> Json {
    json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [], "passes": {
        "top": 0.0, "bottom": bottom, "stepdown": stepdown, "stepover": 5.0, "radial_stock_to_leave": 0.0, "axial_stock_to_leave": 0.0,
        "clearance_height": 15.0, "retract_height": 5.0, "ramp_angle": null, "lead_radius": 1.0}})
}

/// An inch design with a pocket whose bottom is `-flute + .02` on a tool with 1 in of flute, and
/// one with no math.
fn session() -> (Session, String) {
    let mut s = Session::default();
    run(&mut s, "document.units", json!({"units": "in"}));
    run(&mut s, "solid.box", json!({"length": 40, "width": 30, "height": 30, "body_name": "Part"}));
    let setup = run(&mut s, "cam.setup.create", json!({}))["setup"].as_str().unwrap().to_string();
    run(&mut s, "cam.tools.add", json!({"tools": [end_mill("a", INCH), end_mill("b", 2.0 * INCH)]}));
    run(&mut s, "cam.operation.create", json!({"setup": setup, "tool": "a", "kind": pocket(-3.0, 2.0)}));
    let math = json!([{"field": "bottom", "text": "-flute + .02"}, {"field": "stepdown", "text": "2 mm"}]);
    let made = json!({"setup": setup, "tool": "a", "kind": pocket(-0.98 * INCH, 2.0), "formulas": math});
    let id = run(&mut s, "cam.operation.create", made)["operation"].as_str().unwrap().to_string();
    (s, id)
}

fn op<'a>(s: &'a Session, id: &str) -> &'a Operation {
    let m = &s.doc.manufacture;
    let (a, b) = m.find_operation(id).unwrap();
    &m.setups[a].operations[b]
}

/// The bottom in inches.
fn bottom(s: &Session, id: &str) -> f64 {
    (op(s, id).formula_number("bottom").unwrap() / INCH * 1e6).round() / 1e6
}

fn text(s: &Session, id: &str) -> Vec<String> {
    op(s, id).formulas.iter().map(|f| f.text.clone()).collect()
}

/// A plain number isn't math, and the tool's size is kept as the tool's own.
#[test]
fn the_math_is_kept_beside_its_number_and_saved() {
    let (mut s, id) = session();
    assert_eq!(text(&s, &id), ["-tool_fluteLength + .02"]);
    assert_eq!((op(&s, &id).formulas[0].unit.as_str(), bottom(&s, &id)), ("in", -0.98));
    assert!(faults(&s.doc, op(&s, &id)).is_empty());
    // A parameter called like the tool's size, added later, changes nothing.
    run(&mut s, "parameters.add", json!({"name": "flute", "expression": "3 in"}));
    assert_eq!(bottom(&s, &id), -0.98);
    // In millimetres the .02 is still .020 in.
    run(&mut s, "document.units", json!({"units": "mm"}));
    assert_eq!(bottom(&s, &id), -0.98);
    let saved = serde_json::to_string(&*s.doc.manufacture).unwrap();
    let back: solidcraft_doc::manufacture::Manufacture = serde_json::from_str(&saved).unwrap();
    assert_eq!(back, *s.doc.manufacture);
}

#[test]
fn a_changed_tool_or_another_one_moves_the_number_in_one_undo_step() {
    let (mut s, id) = session();
    let other = s.doc.manufacture.setups[0].operations[0].clone();
    run(&mut s, "cam.tools.add", json!({"tools": [end_mill("a", 1.5 * INCH)]}));
    assert_eq!(bottom(&s, &id), -1.48);
    assert_eq!(s.doc.manufacture.setups[0].operations[0], other);
    run(&mut s, "edit.undo", json!({}));
    assert_eq!((bottom(&s, &id), s.doc.manufacture.tool("a").unwrap().flute_length), (-0.98, INCH));
    run(&mut s, "edit.redo", json!({}));
    assert_eq!(bottom(&s, &id), -1.48);
    run(&mut s, "cam.operation.update", json!({"operation": id, "tool": "b"}));
    assert_eq!((bottom(&s, &id), text(&s, &id).len()), (-1.98, 1));
    run(&mut s, "edit.undo", json!({}));
    assert_eq!((bottom(&s, &id), op(&s, &id).tool.as_str()), (-1.48, "a"));
}

/// A parameter edited, renamed, and switched by the design's configuration.
#[test]
fn the_number_follows_a_parameter_every_way_it_changes() {
    let (mut s, id) = session();
    run(&mut s, "parameters.add", json!({"name": "web", "expression": "0.5 in"}));
    let math = json!([{"field": "bottom", "text": "-web"}]);
    run(&mut s, "cam.operation.update", json!({"operation": id, "kind": pocket(-0.5 * INCH, 2.0), "formulas": math}));
    assert_eq!((bottom(&s, &id), text(&s, &id)), (-0.5, vec!["-web".to_string()]));
    run(&mut s, "parameters.change", json!({"name": "web", "expression": "0.75 in"}));
    assert_eq!(bottom(&s, &id), -0.75);
    run(&mut s, "parameters.rename", json!({"name": "web", "new_name": "deep"}));
    assert_eq!((bottom(&s, &id), text(&s, &id)), (-0.75, vec!["-deep".to_string()]));
    // Renamed and given another value at once.
    run(&mut s, "parameters.change", json!({"name": "deep", "new_name": "depth", "expression": "0.8 in"}));
    assert_eq!((bottom(&s, &id), text(&s, &id)), (-0.8, vec!["-depth".to_string()]));
    run(&mut s, "config.configure", json!({"params": ["depth"]}));
    run(&mut s, "config.row", json!({"name": "Shallow", "values": {"depth": "0.25 in"}}));
    run(&mut s, "config.activate", json!({"row": "Shallow"}));
    assert_eq!(bottom(&s, &id), -0.25);
    run(&mut s, "timeline.roll_to", json!({"position": 0}));
    assert_eq!((bottom(&s, &id), text(&s, &id).len()), (-0.25, 1), "a rolled back design keeps its parameters");
    run(&mut s, "timeline.roll_to", json!({"position": 1}));
    run(&mut s, "parameters.change", json!({"name": "depth", "expression": "0.3 in"}));
    assert_eq!(bottom(&s, &id), -0.3);
}

/// A parameter named like the tool's size: while a toolpath's math uses it, it can't be deleted, and
/// math whose parameter is gone all the same never turns to the tool's size.
#[test]
fn math_never_turns_from_a_parameter_to_the_tools_size() {
    let (mut s, id) = session();
    run(&mut s, "parameters.add", json!({"name": "flute", "expression": "3 in"}));
    let math = json!([{"field": "bottom", "text": "-flute"}]);
    run(&mut s, "cam.operation.update", json!({"operation": id, "kind": pocket(-3.0 * INCH, 2.0), "formulas": math}));
    assert_eq!((bottom(&s, &id), text(&s, &id)), (-3.0, vec!["-flute".to_string()]));
    let name = op(&s, &id).name.clone();
    let users = run(&mut s, "parameters.users", json!({"name": "flute"}))["users"].clone();
    assert_eq!(users, json!([{"type": "toolpath", "operation": id, "name": name, "field": "bottom"}]));
    let refused = s.execute("parameters.delete", &json!({"name": "flute"})).unwrap_err().to_string();
    assert!(refused.contains(&format!("toolpath {name} (bottom)")), "{refused}");
    // Gone without that check, as in a file written elsewhere: the number stays through every
    // later change, and it is said.
    let mut doc = (*s.doc).clone();
    doc.params.retain(|p| p.name != "flute");
    s.doc = std::sync::Arc::new(doc);
    run(&mut s, "parameters.add", json!({"name": "other", "expression": "1 in"}));
    run(&mut s, "cam.tools.add", json!({"tools": [end_mill("a", 2.0 * INCH)]}));
    assert_eq!((bottom(&s, &id), text(&s, &id)), (-3.0, vec!["-flute".to_string()]));
    let said = faults(&s.doc, op(&s, &id));
    assert!(matches!(&said[..], [(_, _, FormulaFault::NotWorkedOut(why))] if why.contains("`flute`")), "{said:?}");
    // Typed now, the same word is the tool's.
    let typed = eval_typed(&s.doc, s.doc.manufacture.tool("a"), "in", "-flute", ValueKind::Length).unwrap();
    assert!((typed + 2.0 * INCH).abs() < 1e-9);
    // Once no math uses it, a parameter can be deleted.
    run(&mut s, "cam.operation.update", json!({"operation": id, "kind": pocket(-1.0 * INCH, 2.0)}));
    run(&mut s, "parameters.delete", json!({"name": "other"}));
}

/// The name of a sketch's dimension or of a feature's input is the design's own like a parameter's.
#[test]
fn a_features_input_named_like_the_tools_size_is_the_designs() {
    let (mut s, id) = session();
    let mut doc = (*s.doc).clone();
    let f = &mut doc.features[0];
    let at = f.kind.inputs().iter().position(|(_, e, _)| e.contains("40")).expect("the box's length");
    f.param_names.resize(f.kind.inputs().len(), String::new());
    f.param_names[at] = "flute".into();
    s.doc = std::sync::Arc::new(doc);
    let tool = s.doc.manufacture.tool("a");
    assert_eq!(eval_typed(&s.doc, tool, "in", "flute", ValueKind::Length).ok(), Some(40.0 * INCH));
    let math = vec![FieldFormula { field: "bottom".into(), text: "-flute".into(), unit: "in".into() }];
    assert_eq!(kept(&s.doc, math)[0].text, "-flute");
    assert_eq!(bottom(&s, &id), -0.98, "what was saved as the tool's stays the tool's");
}

#[test]
fn a_number_it_no_longer_makes_stays_and_is_said() {
    let (mut s, id) = session();
    // The tool has no flute length: the last number stays, and it is back once the tool has one.
    run(&mut s, "cam.tools.add", json!({"tools": [end_mill("a", 0.0)]}));
    assert_eq!((bottom(&s, &id), text(&s, &id).len()), (-0.98, 1));
    let said = faults(&s.doc, op(&s, &id));
    assert!(matches!(&said[..], [(field, _, FormulaFault::NotWorkedOut(why))] if field == "bottom" && why.contains("flute length")), "{said:?}");
    run(&mut s, "cam.tools.add", json!({"tools": [end_mill("a", 1.25 * INCH)]}));
    assert_eq!(bottom(&s, &id), -1.23);
    // An answer the toolpath can't have, a bottom over its top.
    run(&mut s, "parameters.add", json!({"name": "up", "expression": "0 in"}));
    let math = json!([{"field": "bottom", "text": "up - 0.5"}]);
    run(&mut s, "cam.operation.update", json!({"operation": id, "kind": pocket(-0.5 * INCH, 2.0), "formulas": math}));
    run(&mut s, "parameters.change", json!({"name": "up", "expression": "2 in"}));
    assert_eq!(bottom(&s, &id), -0.5);
    assert!(matches!(&faults(&s.doc, op(&s, &id))[..], [(_, _, FormulaFault::Differs { comes_to })] if (comes_to - 1.5 * INCH).abs() < 1e-9));
}

/// The last thing given counts: a command that writes a plain number takes the math off.
#[test]
fn a_plain_number_written_over_it_takes_the_math_off() {
    let (mut s, id) = session();
    run(&mut s, "cam.operation.update", json!({"operation": id, "kind": pocket(-0.98 * INCH, 1.0)}));
    assert_eq!(text(&s, &id).len(), 1, "another field was written");
    run(&mut s, "cam.operation.update", json!({"operation": id, "kind": pocket(-0.6 * INCH, 1.0)}));
    assert_eq!((bottom(&s, &id), text(&s, &id).len()), (-0.6, 0));
    let math = json!([{"field": "bottom", "text": "-flute"}, {"field": "peck", "text": "dia / 2"}]);
    run(&mut s, "cam.operation.update", json!({"operation": id, "formulas": math}));
    assert!(text(&s, &id).is_empty(), "math for another number, and for one a pocket doesn't have");
}

/// Edited in a version that doesn't know the math: the number that was saved stays, both are said,
/// and nothing changes it until the toolpath is saved again.
#[test]
fn a_file_whose_number_and_math_disagree_keeps_the_number() {
    let (mut s, id) = session();
    let mut doc = (*s.doc).clone();
    let m = std::sync::Arc::make_mut(&mut doc.manufacture);
    let (a, b) = m.find_operation(&id).unwrap();
    m.setups[a].operations[b].set_formula_number("bottom", -0.5 * INCH);
    s.doc = std::sync::Arc::new(doc);
    assert_eq!(faults(&s.doc, op(&s, &id)).len(), 1);
    run(&mut s, "parameters.add", json!({"name": "other", "expression": "3 in"}));
    assert_eq!((bottom(&s, &id), text(&s, &id).len()), (-0.5, 1));
    // The tool changes: now it follows again.
    run(&mut s, "cam.tools.add", json!({"tools": [end_mill("a", 2.0 * INCH)]}));
    assert_eq!(bottom(&s, &id), -1.98);
}

#[test]
fn hostile_math_never_panics() {
    let (s, _) = session();
    let tool = s.doc.manufacture.tool("a");
    for text in ["1/0", "1e999", "-", "((((", "flute flute", "tool_", "", "é + flute", "0/0", "flute ^ 9999", &"(".repeat(5000)] {
        assert!(eval_typed(&s.doc, tool, "in", text, ValueKind::Length).is_err(), "{text:.20}");
    }
    assert_eq!(eval_typed(&s.doc, tool, "in", "corner radius", ValueKind::Length).ok(), Some(0.0), "a square end");
    assert!(eval_typed(&s.doc, tool, "no such unit", "flute", ValueKind::Length).is_ok());
}
