//! The numbers nobody typed: saved as such, following again in an opened toolpath, and handed back.

use serde_json::{Value, json};
use solidcraft_engine::Session;

use super::*;
use crate::{Services, SolveApp, length_input};
use solidcraft_engine::doc::expr::Kind;

/// An inch job with a block, a 1/2" and a 1/4" end mill.
fn job() -> (SolveApp, String) {
    let mut app = SolveApp::new(Session::default(), Services::default());
    let mut run = |id: &str, params: Value| app.run(id, params.clone()).unwrap_or_else(|e| panic!("{id} {params}: {e}"));
    run("document.units", json!({"units": "in"}));
    run("solid.box", json!({"length": "4 in", "width": "3 in", "height": "1 in", "body_name": "Part"}));
    let setup = run("cam.setup.create", json!({}))["setup"].as_str().expect("a setup").to_string();
    for (id, number, d) in [("half", 1, 12.7), ("quarter", 2, 6.35)] {
        let tool = json!({
            "id": id, "number": number, "length_offset": number, "diameter_offset": number,
            "kind": "flat_end_mill", "description": id, "vendor": null, "product_id": null,
            "diameter": d, "corner_radius": 0.0, "tip_angle": null,
            "flute_length": 25.4, "shoulder_length": 25.4, "body_length": 50.8, "overall_length": 76.2,
            "shaft_diameter": d, "flutes": 3, "thread_pitch": null, "material": "carbide", "coolant": "flood",
            "holder": null, "presets": []
        });
        run("cam.tools.add", json!({"tools": [tool]}));
    }
    (app, setup)
}

fn program(app: &mut SolveApp) -> Value {
    app.run("cam.program", json!({})).expect("the program")["program"].clone()
}

fn new_form(app: &mut SolveApp, setup: &str, s: S, tool: &str) -> OperationForm {
    let program = program(app);
    let doc = &app.session.doc;
    let mut form = OperationForm::new(doc, &program, setup, s).seeded(doc, &program, None);
    form.take_tool(doc, doc.manufacture.tool(tool).expect("the tool"));
    (form.spindle_rpm, form.cutting_feed, form.plunge_feed) = ("3000".into(), "20".into(), "10".into());
    (form.top, form.bottom) = ("1 in".into(), "0.5 in".into());
    form.drive_defaults(doc);
    form
}

/// Saves `form` and opens it again.
fn saved_and_opened(app: &mut SolveApp, form: &OperationForm) -> OperationForm {
    let (id, params) = form.command(&app.session.doc).expect("it saves");
    let answer = app.run(id, params).unwrap_or_else(|e| panic!("{id}: {e}"));
    let op = form.editing.clone().unwrap_or_else(|| answer["operation"].as_str().expect("an operation").to_string());
    let program = program(app);
    OperationForm::edit(&app.session.doc, &program, &op).expect("it opens")
}

fn mm(app: &SolveApp, text: &str) -> f64 {
    length_input::eval(&app.session.doc, text, Kind::Length).unwrap_or_else(|e| panic!("{text}: {e}"))
}

fn near(a: f64, b: f64) {
    assert!((a - b).abs() < 0.006, "{a}, not {b}");
}

#[test]
fn a_number_nobody_typed_follows_the_tool_after_a_save_and_a_typed_one_stays() {
    let (mut app, setup) = job();
    let mut form = new_form(&mut app, &setup, S::Pocket, "half");
    form.geometry = vec!["Part::F1:+z".into()];
    let stepdown = form.stepdown.clone();
    form.stepover = "0.111 in".into();
    let mut form = saved_and_opened(&mut app, &form);
    for field in [Field::WallStock, Field::FloorStock, Field::Stepdown, Field::LeadRadius] {
        assert_eq!(state(&mut form, field), Auto::Follows, "{field:?}");
    }
    assert_eq!(state(&mut form, Field::Stepover), Auto::CanFollow, "a typed one");
    assert_eq!(form.stepdown, stepdown);
    // Opened and left alone, nothing moves.
    let as_saved = [form.radial_stock.clone(), form.stepdown.clone(), form.lead_radius.clone()];
    form.drive_defaults(&app.session.doc);
    assert_eq!(as_saved, [form.radial_stock.clone(), form.stepdown.clone(), form.lead_radius.clone()]);
    let half = mm(&app, &form.lead_radius);
    // The tool is another size now: a second save keeps who follows.
    let doc = &app.session.doc;
    let (was, now) = (doc.manufacture.tool("half").expect("half").clone(), doc.manufacture.tool("quarter").expect("quarter").clone());
    form.follow_tool(doc, &was, &now);
    form.tool = "quarter".into();
    near(mm(&app, &form.lead_radius), half / 2.0);
    near(mm(&app, &form.stepover), 0.111 * 25.4);
    let mut form = saved_and_opened(&mut app, &form);
    assert_eq!(state(&mut form, Field::LeadRadius), Auto::Follows);
    assert_eq!(state(&mut form, Field::Stepover), Auto::CanFollow);
}

/// The words in the box of `field`.
fn text(form: &mut OperationForm, field: Field) -> &mut String {
    match field {
        Field::Stepover => &mut form.stepover,
        Field::Stepdown => &mut form.stepdown,
        Field::WallStock => &mut form.radial_stock,
        Field::LeadRadius => &mut form.lead_radius,
        Field::OptimalLoad => &mut form.optimal_load,
        Field::BorePitch => &mut form.bore_pitch,
        Field::Clearance => &mut form.clearance,
        other => panic!("{other:?} isn't in this test"),
    }
}

#[test]
fn a_box_put_back_follows_again() {
    let (mut app, setup) = job();
    for (s, field) in [
        (S::Pocket, Field::Stepover),
        (S::Pocket, Field::Stepdown),
        (S::Pocket, Field::WallStock),
        (S::Contour, Field::Stepdown),
        (S::Contour, Field::LeadRadius),
        (S::Adaptive, Field::OptimalLoad),
        (S::Bore, Field::BorePitch),
        (S::Contour, Field::Clearance),
    ] {
        let mut form = new_form(&mut app, &setup, s, "half");
        let own = text(&mut form, field).clone();
        assert_eq!(state(&mut form, field), Auto::Follows, "{s:?} {field:?}");
        *text(&mut form, field) = "0.123 in".into();
        assert_eq!(state(&mut form, field), Auto::CanFollow, "{s:?} {field:?}");
        assert_eq!(goes_by(&mut form, field), None);
        crate::manufacture_my_defaults::shops_own(&app.session.doc, &mut form, field);
        form.drive_defaults(&app.session.doc);
        assert_eq!(*text(&mut form, field), own, "{s:?} {field:?}");
        assert_eq!(state(&mut form, field), Auto::Follows, "{s:?} {field:?}");
        assert!(goes_by(&mut form, field).is_some());
    }
    let mut form = new_form(&mut app, &setup, S::Pocket, "half");
    assert_eq!(state(&mut form, Field::Tolerance), Auto::Plain);
    assert_eq!(state(&mut form, Field::BorePitch), Auto::Plain, "no box of a pocket");
}

#[test]
fn a_command_that_names_a_number_gave_it() {
    let (mut app, setup) = job();
    let mut form = new_form(&mut app, &setup, S::Pocket, "half");
    form.geometry = vec!["Part::F1:+z".into()];
    let form = saved_and_opened(&mut app, &form);
    let op = form.editing.clone().expect("saved");
    let auto = |app: &SolveApp| app.session.doc.manufacture.setups[0].operations[0].auto.clone();
    assert!(auto(&app).contains(&"radial_stock".to_string()), "{:?}", auto(&app));
    let mut kind = serde_json::to_value(&app.session.doc.manufacture.setups[0].operations[0].kind).expect("it writes");
    kind["passes"]["radial_stock_to_leave"] = json!(0.7);
    app.run("cam.operation.update", json!({"operation": op, "kind": kind})).expect("it takes it");
    assert!(!auto(&app).contains(&"radial_stock".to_string()));
    assert!(auto(&app).contains(&"axial_stock".to_string()), "the others stay as they were: {:?}", auto(&app));
}
