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

/// `flute_length*` typed in front of the "0.9 in" a box had is nine tenths of the flutes: it cuts so,
/// it is kept without the unit, and the box shows it so once it is left.
#[test]
fn a_unit_left_on_a_multiplied_number_is_read_as_a_plain_number() {
    let (mut app, setup) = job();
    let p = program(&mut app);
    let mut form = OperationForm::new(&app.session.doc, &p, &setup, S::Face);
    form.tool = "short".into();
    form.bottom = "-2".into();
    let read = |form: &OperationForm, text: &str| form.eval(&app.session.doc, text, Kind::Length).map(|mm| mm / 25.4);
    for typed in ["flute_length*.9", "0.9*flute_length", "flute_length*0.9 in", "0.9 in * flute", "flute length*0.9\"", "diameter*2 - .1 in"] {
        assert!((read(&form, typed).unwrap() - 0.9).abs() < 1e-9, "{typed}");
    }
    let said = read(&form, "flute_length*diameter").unwrap_err().to_string();
    assert!(said.contains("flute_length*0.9"), "{said}");
    let said = read(&form, "flut*2").unwrap_err().to_string();
    assert!(said.contains("flut.") && said.contains("diameter"), "{said}");

    form.stepdown = "flute_length*0.9 in".into();
    let id = save(&mut app, &form);
    assert!((stepdown_in(&app, &id) - 0.9).abs() < 1e-6);
    let kept = op(&app, &id).formulas;
    assert_eq!(kept.len(), 1, "{kept:?}");
    assert!(!kept[0].text.contains("in"), "{kept:?}");
    assert!(faults(&app.session.doc, &op(&app, &id)).is_empty());

    let ctx = egui::Context::default();
    let values = shown_values(&app, &ctx, &mut form);
    assert_eq!(form.stepdown, "flute_length*0.9");
    assert_eq!(values.get("flute_length*0.9").map(String::as_str), Some("0.9 in"));
}

/// Math too long for its box is read whole over it while it is typed in, with what it comes to.
/// `SOLIDCRAFT_MATH_EVIDENCE` names a folder for a picture of it.
#[test]
fn long_math_shows_whole_while_it_is_typed_in() {
    use crate::manufacture_window::{Form, form_content, open};
    crate::i18n::install();
    let (mut app, setup) = job();
    open(&mut app);
    let p = program(&mut app);
    let mut form = OperationForm::new(&app.session.doc, &p, &setup, S::Adaptive3d);
    form.tool = "short".into();
    form.stepdown = "flute_length*0.9 - corner_radius".into();
    app.manufacture.as_mut().unwrap().form = Some(Form::Operation(Box::new(form)));
    let ctx = crate::fonts::test_context();
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(340.0, 1400.0));
    let mut textures = Default::default();
    let tab = |pressed| egui::Event::Key { key: egui::Key::Tab, physical_key: None, pressed, repeat: false, modifiers: egui::Modifiers::NONE };
    let mut frame = |app: &mut SolveApp, step: usize, events: Vec<egui::Event>| {
        solidcraft_ui_registry::clear_handles();
        let mut input = egui::RawInput { screen_rect: Some(screen), time: Some(step as f64 * 0.1), focused: true, events, ..Default::default() };
        input.viewports.entry(egui::ViewportId::ROOT).or_default().native_pixels_per_point = Some(2.0);
        let mut out = ctx.run_ui(input, |ui| {
            ui.painter().rect_filled(screen, 0.0, solidcraft_theme::Tokens::get().dialog_bg);
            form_content(app, ui);
        });
        crate::ui_kit::test_textures_update(&mut textures, &out.textures_delta);
        out.textures_delta.clear();
        out
    };
    for step in 0..4 {
        frame(&mut app, step, vec![]);
    }
    assert!(solidcraft_ui_registry::rect_of("kit:whole-math").is_none(), "not over a box nobody is in");
    let mut found = None;
    for step in 0..80 {
        frame(&mut app, 4 + 2 * step, vec![tab(true), tab(false)]);
        let out = frame(&mut app, 5 + 2 * step, vec![]);
        if let Some(rect) = solidcraft_ui_registry::rect_of("kit:whole-math") {
            found = Some((rect, out));
            break;
        }
    }
    let (rect, out) = found.expect("the box is reached with Tab");
    assert!(screen.contains_rect(rect), "{rect:?}");
    fn texts(shape: &egui::Shape, into: &mut Vec<String>) {
        match shape {
            egui::Shape::Text(text) => into.push(text.galley.text().trim().to_owned()),
            egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| texts(s, into)),
            _ => {}
        }
    }
    let mut words = Vec::new();
    out.shapes.iter().for_each(|s| texts(&s.shape, &mut words));
    assert!(words.iter().any(|w| w == "flute_length*0.9 - corner_radius"), "{words:?}");
    assert!(words.iter().any(|w| w == "= 22.86 mm"), "{words:?}");
    if let Some(dir) = std::env::var_os("SOLIDCRAFT_MATH_EVIDENCE").map(std::path::PathBuf::from) {
        std::fs::create_dir_all(&dir).unwrap();
        let out = frame(&mut app, 200, vec![]);
        crate::ui_kit::test_raster(&ctx, out.shapes, out.pixels_per_point, screen, &textures).save(dir.join("whole-math.png")).unwrap();
    }
}
