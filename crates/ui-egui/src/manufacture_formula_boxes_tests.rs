use serde_json::json;
use solidcraft_engine::Session;

use super::*;
use crate::Services;
use crate::manufacture_operation_form::OperationForm;

fn end_mill(id: &str, flute: f64) -> serde_json::Value {
    json!({
        "id": id, "number": 1, "length_offset": 1, "diameter_offset": 1, "kind": "flat_end_mill", "description": id, "vendor": null,
        "product_id": null, "diameter": 12.7, "corner_radius": 0.0, "tip_angle": null, "flute_length": flute, "shoulder_length": flute,
        "body_length": 60.0, "overall_length": 90.0, "shaft_diameter": 12.7, "flutes": 4, "thread_pitch": null, "material": "carbide",
        "coolant": "flood", "holder": null, "presets": [preset()]
    })
}

fn preset() -> serde_json::Value {
    json!({
        "name": "Steel", "material": null, "spindle_rpm": 3000.0, "ramp_spindle_rpm": null, "cutting_feed": 500.0, "entry_feed": 500.0,
        "exit_feed": 500.0, "ramp_feed": 200.0, "plunge_feed": 200.0, "feed_per_tooth": null, "stepdown": null, "stepover": null, "coolant": "flood"
    })
}

/// An inch design with a block, a setup and two half inch end mills: 1 in and 2 in of flute.
fn job() -> (SolveApp, String) {
    let mut s = Session::default();
    let mut go = |id: &str, p: serde_json::Value| s.execute(id, &p).unwrap_or_else(|e| panic!("{id}: {e}"));
    go("document.units", json!({"units": "in"}));
    go("solid.box", json!({"length": 40, "width": 30, "height": 60, "body_name": "Part"}));
    go("cam.tools.add", json!({"tools": [end_mill("short", 25.4), end_mill("long", 50.8)]}));
    let setup = go("cam.setup.create", json!({}))["setup"].as_str().unwrap().to_string();
    (SolveApp::new(s, Services::default()), setup)
}

fn program(app: &mut SolveApp) -> serde_json::Value {
    app.run("cam.program", json!({})).unwrap()["program"].clone()
}

fn save(app: &mut SolveApp, form: &OperationForm) -> String {
    let (id, params) = form.command(&app.session.doc).unwrap();
    match app.run(id, params) {
        Ok(saved) => saved["operation"].as_str().unwrap().to_string(),
        Err(e) if e.to_string().contains("nothing to change") => form.editing.clone().unwrap(),
        Err(e) => panic!("{e}"),
    }
}

fn op(app: &SolveApp, id: &str) -> Operation {
    app.session.doc.manufacture.setups[0].operations.iter().find(|o| o.id == id).unwrap().clone()
}

fn stepdown_in(app: &SolveApp, id: &str) -> f64 {
    op(app, id).formula_number("stepdown").unwrap() / 25.4
}

/// The math typed in a box is there again when the toolpath is opened, moves with another tool,
/// and a plain number typed over it takes it off.
#[test]
fn math_typed_in_a_box_is_there_again_and_follows_the_tool() {
    let (mut app, setup) = job();
    let p = program(&mut app);
    let mut form = OperationForm::new(&app.session.doc, &p, &setup, S::Face);
    form.tool = "short".into();
    form.bottom = "-.05".into();
    form.stepdown = "flute length / 100".into();
    let math = math_in(&app.session.doc, &mut form);
    assert_eq!(values(&app.session.doc, &form, math).get("flute length / 100").map(String::as_str), Some("0.01 in"));
    let id = save(&mut app, &form);
    assert!((stepdown_in(&app, &id) - 0.01).abs() < 1e-6);
    assert_eq!(op(&app, &id).formulas.len(), 1, "{:?}", op(&app, &id).formulas);

    let p = program(&mut app);
    let mut form = OperationForm::edit(&app.session.doc, &p, &id).unwrap();
    assert_eq!(form.stepdown, "flute_length / 100");
    // Saved as it opened, nothing about it changes.
    let was = op(&app, &id);
    save(&mut app, &form);
    assert_eq!(op(&app, &id), was);

    form.tool = "long".into();
    save(&mut app, &form);
    assert!((stepdown_in(&app, &id) - 0.02).abs() < 1e-6);

    let p = program(&mut app);
    let mut form = OperationForm::edit(&app.session.doc, &p, &id).unwrap();
    form.stepdown = ".015".into();
    save(&mut app, &form);
    assert!(op(&app, &id).formulas.is_empty());
    assert!((stepdown_in(&app, &id) - 0.015).abs() < 1e-6);
}

/// Math typed in inches still means inches in a design switched to millimeters: its box shows the
/// number, and only a change to that box takes the math off.
#[test]
fn math_from_another_unit_shows_its_number_and_is_kept() {
    let (mut app, setup) = job();
    let p = program(&mut app);
    let mut form = OperationForm::new(&app.session.doc, &p, &setup, S::Face);
    form.tool = "short".into();
    form.bottom = "-.05".into();
    form.stepdown = "flute / 100 + .002".into();
    let id = save(&mut app, &form);
    let was = op(&app, &id);
    app.run("document.units", json!({"units": "mm"})).unwrap();
    let p = program(&mut app);
    let mut form = OperationForm::edit(&app.session.doc, &p, &id).unwrap();
    assert_eq!(form.stepdown, "0.3048 mm");
    save(&mut app, &form);
    assert_eq!(op(&app, &id).formulas, was.formulas);
    assert!((stepdown_in(&app, &id) - 0.012).abs() < 1e-6);
    form.stepdown = "0.5".into();
    save(&mut app, &form);
    assert!(op(&app, &id).formulas.is_empty());
}

/// A size the tool doesn't have leaves the number, with a line that names the box, the math and
/// the number that stays.
#[test]
fn math_that_no_longer_works_out_is_said_and_keeps_the_number() {
    let (mut app, setup) = job();
    let p = program(&mut app);
    let mut form = OperationForm::new(&app.session.doc, &p, &setup, S::Face);
    form.tool = "short".into();
    form.bottom = "-.05".into();
    form.stepdown = "flute / 100".into();
    let id = save(&mut app, &form);
    let ctx = egui::Context::default();
    assert!(wrong(&app, &ctx).is_empty());
    let mut tool = end_mill("short", 25.4);
    tool["flute_length"] = json!(0.0);
    app.run("cam.tools.add", json!({"tools": [tool]})).unwrap();
    assert!((stepdown_in(&app, &id) - 0.01).abs() < 1e-6);
    let wrong = wrong(&app, &ctx);
    let lines = wrong.get(&id).expect("a line for it");
    assert_eq!(lines.len(), 1);
    assert!(lines[0].contains(tr!("ui.cam_op_stepdown")) && lines[0].contains("0.01 in"), "{lines:?}");
    assert_eq!(crate::manufacture_toolpath_view::warning_lines(&app, &id).first().map(|l| (l.text.clone(), l.red)), Some((lines[0].clone(), true)));
}

/// Saved with the design's own `flute`, which is gone: a box would read the word as the tool's, so it
/// shows the number, and saving the form moves nothing.
#[test]
fn math_of_a_name_the_design_lost_opens_as_its_number() {
    let (mut app, setup) = job();
    app.run("parameters.add", json!({"name": "flute", "expression": "0.03 in"})).unwrap();
    let p = program(&mut app);
    let mut form = OperationForm::new(&app.session.doc, &p, &setup, S::Face);
    form.tool = "short".into();
    form.bottom = "-.05".into();
    form.stepdown = "flute".into();
    let id = save(&mut app, &form);
    assert_eq!(op(&app, &id).formulas[0].text, "flute");
    let mut doc = (*app.session.doc).clone();
    doc.params.retain(|p| p.name != "flute");
    app.session.doc = Arc::new(doc);
    assert_eq!(wrong_lines(&app.session.doc, &op(&app, &id)).len(), 1);
    let p = program(&mut app);
    let form = OperationForm::edit(&app.session.doc, &p, &id).unwrap();
    assert_eq!(form.eval(&app.session.doc, &form.stepdown, Kind::Length).ok().map(|v| (v / 25.4 * 1e6).round()), Some(30000.0), "{}", form.stepdown);
    save(&mut app, &form);
    assert!((stepdown_in(&app, &id) - 0.03).abs() < 1e-6);
}

/// The box of a saved number is the one that shows it, for every type of toolpath.
#[test]
fn every_saved_number_opens_in_the_box_its_math_goes_in() {
    let (mut app, setup) = job();
    let p = program(&mut app);
    let mut seen = std::collections::BTreeSet::new();
    for choice in S::ALL.iter().copied().filter(|c| !c.is_probe()) {
        let mut form = OperationForm::new(&app.session.doc, &p, &setup, choice);
        form.tool = "short".into();
        let Some((_, made)) = form.draft(&app.session.doc, &p) else { continue };
        for (field, kind) in formula::FIELDS.iter().copied() {
            let Some(was) = made.formula_number(field) else { continue };
            let mut op = made.clone();
            let value = was + 0.0123;
            assert!(op.set_formula_number(field, value));
            let mut p = p.clone();
            p["setups"][0]["operations"] = json!([op]);
            let mut open = OperationForm::edit(&app.session.doc, &p, "draft").unwrap();
            let text = box_of(&mut open, field).cloned().unwrap_or_default();
            let read = match kind {
                FieldKind::Length => Kind::Length,
                FieldKind::Angle => Kind::Angle,
            };
            let shown = open.eval(&app.session.doc, &text, read).unwrap_or(f64::NAN);
            assert!((shown - value).abs() < 1e-3, "{choice:?} {field}: {value} saved, {text:?} in the box");
            seen.insert(field);
        }
    }
    assert!(seen.len() > 12, "{seen:?}");
}
