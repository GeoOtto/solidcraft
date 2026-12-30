//! Several toolpath forms open at once.

use serde_json::{Value, json};

use super::*;
use crate::manufacture_window::{self as window, Form, RowAction, row_action};
use crate::scenario::Harness;

/// A box with a setup of three Face toolpaths, and the MANUFACTURE tab up; the toolpaths' ids.
fn faced() -> (Harness, String, Vec<String>) {
    let mut h = Harness::new();
    h.frames(2);
    h.app.run("solid.box", json!({"length": 100, "width": 80, "height": 25})).unwrap();
    let mill = json!({
        "id": "em", "number": 1, "length_offset": 1, "diameter_offset": 1, "kind": "flat_end_mill",
        "description": "", "vendor": null, "product_id": null, "diameter": 12.7, "corner_radius": 0.0,
        "tip_angle": null, "flute_length": 25.4, "shoulder_length": 30.0, "body_length": 40.0,
        "overall_length": 76.2, "shaft_diameter": 12.7, "flutes": 3, "thread_pitch": null, "material": "carbide",
        "coolant": "flood", "holder": null, "presets": []
    });
    h.app.run("cam.tools.add", json!({"tools": [mill]})).unwrap();
    let setup = h.app.run("cam.setup.create", json!({})).unwrap()["setup"].as_str().unwrap().to_string();
    let ops = (0..3)
        .map(|_| {
            let passes = json!({"top": 25.4, "bottom": 24.4, "stepdown": 1.0, "stepover": 6.0, "radial_stock_to_leave": 0.0,
                "axial_stock_to_leave": 0.0, "clearance_height": 45.0, "retract_height": 35.0, "ramp_angle": null, "lead_radius": 0.0});
            let kind = json!({"kind": "three_axis", "strategy": "face", "passes": passes});
            let p = json!({"setup": setup, "tool": "em", "kind": kind, "spindle_rpm": 5000.0, "cutting_feed": 500.0, "plunge_feed": 200.0});
            h.app.run("cam.operation.create", p).unwrap()["operation"].as_str().unwrap().to_string()
        })
        .collect();
    h.app.ui.tab = window::TAB.into();
    window::open(&mut h.app);
    h.app.manufacture.as_mut().unwrap().live_on = false;
    h.frames(2);
    (h, setup, ops)
}

fn act(h: &mut Harness, action: RowAction) {
    let program: Value = window::program(&mut h.app);
    let mut w = h.app.manufacture.take().unwrap();
    row_action(&mut h.app, &program, &mut w, action, &mut None);
    h.app.manufacture = Some(w);
    h.frames(2);
}

fn rename(h: &mut Harness, name: &str) {
    match &mut h.app.manufacture.as_mut().unwrap().form {
        Some(Form::Operation(f)) => f.name = name.into(),
        Some(Form::Setup(f)) => f.name = name.into(),
        other => panic!("no form to type in: {other:?}"),
    }
    h.frames(1);
}

/// What the form worked in is named, and how many wait.
fn open_now(h: &Harness) -> (Option<String>, usize) {
    let w = h.app.manufacture.as_ref().unwrap();
    let name = w.form.as_ref().map(|f| line_of(&h.app, f).1);
    (name, w.open_forms.waiting.len())
}

fn place(h: &Harness, name: &str) -> usize {
    let waiting = &h.app.manufacture.as_ref().unwrap().open_forms.waiting;
    waiting.iter().position(|w| line_of(&h.app, &w.form).1 == name).unwrap_or_else(|| panic!("{name} is not open"))
}

fn up(h: &mut Harness, name: &str) {
    let at = place(h, name);
    bring(h.app.manufacture.as_mut().unwrap(), at);
    h.frames(2);
}

#[test]
fn another_toolpath_opened_leaves_the_first_open_with_what_is_typed_in_it() {
    let (mut h, setup, ops) = faced();
    act(&mut h, RowAction::EditSetup(setup));
    rename(&mut h, "Vise side");
    act(&mut h, RowAction::EditOperation(ops[0].clone()));
    rename(&mut h, "First");
    act(&mut h, RowAction::EditOperation(ops[1].clone()));
    rename(&mut h, "Second");
    assert_eq!(open_now(&h), (Some("Second".into()), 2));

    up(&mut h, "First");
    assert_eq!(open_now(&h), (Some("First".into()), 2));
    // Opened from the list again, it is the same form and not a second one.
    act(&mut h, RowAction::EditOperation(ops[1].clone()));
    assert_eq!(open_now(&h), (Some("Second".into()), 2));
    act(&mut h, RowAction::EditOperation(ops[1].clone()));
    assert_eq!(open_now(&h), (Some("Second".into()), 2));

    // Closed one by one, the one worked in last comes up; nothing was saved.
    for (name, left) in [(Some("First"), 1), (Some("Vise side"), 0), (None, 0)] {
        window::close_form(&mut h.app);
        h.frames(2);
        assert_eq!(open_now(&h), (name.map(str::to_owned), left));
    }
    assert!(!window::form_open(&h.app));
    let names: Vec<&str> = h.app.session.doc.manufacture.setups[0].operations.iter().map(|o| o.name.as_str()).collect();
    assert!(!names.contains(&"First") && !names.contains(&"Second"), "{names:?}");
}

#[test]
fn an_open_form_whose_toolpath_is_deleted_closes() {
    let (mut h, _, ops) = faced();
    for op in &ops {
        act(&mut h, RowAction::EditOperation(op.clone()));
    }
    assert_eq!(open_now(&h).1, 2);
    h.app.run("cam.operation.delete", json!({"operation": ops[1]})).unwrap();
    // As the one worked in closes, the next one up is one that is still there.
    window::close_form(&mut h.app);
    h.frames(2);
    let w = h.app.manufacture.as_ref().unwrap();
    assert!(matches!(&w.form, Some(Form::Operation(f)) if f.editing.as_ref() == Some(&ops[0])));
    assert!(!w.open_forms.any());
}

#[test]
fn a_new_toolpath_with_nothing_picked_is_not_kept() {
    let (mut h, _, ops) = faced();
    h.app.start("cam.operation.contour");
    h.frames(2);
    h.app.start("cam.operation.pocket");
    h.frames(2);
    assert_eq!(open_now(&h).1, 0, "the empty 2D Contour made room");
    act(&mut h, RowAction::EditOperation(ops[0].clone()));
    assert_eq!(open_now(&h).1, 0);
    // One being edited waits while a new one is made.
    h.app.start("cam.operation.contour");
    h.frames(2);
    assert_eq!(open_now(&h).1, 1);
}

#[test]
fn what_was_selected_for_one_form_is_no_pick_for_the_next() {
    let (mut h, _, ops) = faced();
    act(&mut h, RowAction::EditOperation(ops[0].clone()));
    rename(&mut h, "First");
    act(&mut h, RowAction::EditOperation(ops[1].clone()));
    let body = h.app.session.world_state().unwrap().bodies[0].name.clone();
    h.app.run("select.set", json!({"items": [{"type": "body", "name": body}]})).unwrap();
    up(&mut h, "First");
    assert!(h.app.session.selection.is_empty());
}

fn press(h: &mut Harness, target: &str) {
    let rect = solidcraft_ui_registry::rect_of(target).unwrap_or_else(|| panic!("{target} is not in sight"));
    let pos = rect.left_center() + egui::vec2(rect.width() / 3.0, 0.0);
    h.frame_with(vec![egui::Event::PointerMoved(pos)]);
    for pressed in [true, false] {
        h.frame_with(vec![egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE }]);
    }
    h.frames(3);
}

#[test]
fn a_press_on_a_line_brings_its_form_up_and_its_x_closes_it() {
    let (mut h, _, ops) = faced();
    act(&mut h, RowAction::EditOperation(ops[0].clone()));
    assert!(solidcraft_ui_registry::rect_of("cam:open-form:0").is_none(), "one form alone has no lines over it");
    rename(&mut h, "First");
    act(&mut h, RowAction::EditOperation(ops[1].clone()));
    rename(&mut h, "Second");
    press(&mut h, "cam:open-form:0");
    assert_eq!(open_now(&h), (Some("First".into()), 1));
    // The lines keep their places: the first opened stays first.
    press(&mut h, "cam:open-form-close:1");
    assert_eq!(open_now(&h), (Some("First".into()), 0));
}

fn error(h: &Harness) -> Option<String> {
    h.app.manufacture.as_ref().unwrap().error.clone()
}

fn name_of(h: &Harness, op: &str) -> String {
    let mfg = &h.app.session.doc.manufacture;
    let (si, oi) = mfg.find_operation(op).unwrap();
    mfg.setups[si].operations[oi].name.clone()
}

/// Two toolpaths open, the first waiting with its boxes filled, `typed` in it or not.
fn first_waits(typed: Option<&str>) -> (Harness, String, Vec<String>) {
    let (mut h, setup, ops) = faced();
    act(&mut h, RowAction::EditOperation(ops[0].clone()));
    h.frames(3);
    if let Some(name) = typed {
        rename(&mut h, name);
    }
    act(&mut h, RowAction::EditOperation(ops[1].clone()));
    h.frames(3);
    (h, setup, ops)
}

fn first_up(h: &mut Harness) -> crate::manufacture_operation_form::OperationForm {
    bring(h.app.manufacture.as_mut().unwrap(), 0);
    h.frames(3);
    match &h.app.manufacture.as_ref().unwrap().form {
        Some(Form::Operation(f)) => (**f).clone(),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_waiting_toolpath_renamed_meanwhile_is_not_put_back() {
    let (mut h, _, ops) = first_waits(None);
    h.app.run("cam.operation.update", json!({"operation": ops[0], "name": "Renamed", "cutting_feed": 777.0})).unwrap();
    let form = first_up(&mut h);
    assert_eq!((form.name.as_str(), error(&h)), ("Renamed", None), "read again");
    let (_, sent) = form.command(&h.app.session.doc).unwrap();
    assert!(sent.get("cutting_feed").is_none_or(|f| f == 777.0), "{sent}");

    // Changed once more with something typed in it: what is typed stays, and it says so.
    rename(&mut h, "Typed");
    act(&mut h, RowAction::EditOperation(ops[1].clone()));
    h.app.run("cam.operation.update", json!({"operation": ops[0], "cutting_feed": 888.0})).unwrap();
    assert_eq!(first_up(&mut h).name, "Typed");
    assert_eq!(error(&h), Some(tr!("ui.cam_open_forms_changed").to_string()));
    assert_eq!(name_of(&h, &ops[0]), "Renamed", "nothing is saved by itself");
    // Said once: brought up again with no other change, it says nothing.
    h.app.manufacture.as_mut().unwrap().error = None;
    act(&mut h, RowAction::EditOperation(ops[1].clone()));
    assert_eq!((first_up(&mut h).name.as_str(), error(&h)), ("Typed", None));
}

#[test]
fn a_setup_changed_while_its_toolpath_waits_is_said_only_where_something_is_typed() {
    for typed in [None, Some("Typed")] {
        let (mut h, setup, ops) = first_waits(typed);
        // Another toolpath of the setup and the setup's name are no change to this one.
        h.app.run("cam.operation.update", json!({"operation": ops[2], "cutting_feed": 777.0})).unwrap();
        h.app.run("cam.setup.update", json!({"setup": setup, "name": "Vise side"})).unwrap();
        first_up(&mut h);
        assert_eq!(error(&h), None);
        act(&mut h, RowAction::EditOperation(ops[1].clone()));

        h.app.run("cam.setup.update", json!({"setup": setup, "material_text": "Steel"})).unwrap();
        let name = first_up(&mut h).name;
        assert_eq!(error(&h), typed.map(|_| tr!("ui.cam_open_forms_setup_changed").to_string()));
        assert_eq!(name, typed.map_or(name_of(&h, &ops[0]), str::to_owned));
    }
}

#[test]
fn a_waiting_setup_changed_meanwhile_is_read_again() {
    let (mut h, setup, ops) = faced();
    act(&mut h, RowAction::EditSetup(setup.clone()));
    h.frames(3);
    act(&mut h, RowAction::EditOperation(ops[0].clone()));
    h.app.run("cam.setup.update", json!({"setup": setup, "name": "Vise side"})).unwrap();
    bring(h.app.manufacture.as_mut().unwrap(), 0);
    h.frames(3);
    assert_eq!((open_now(&h).0.as_deref(), error(&h)), (Some("Vise side"), None));
}

#[test]
fn an_undo_that_takes_a_waiting_toolpath_away_takes_its_line_too() {
    let (mut h, _, ops) = faced();
    act(&mut h, RowAction::EditOperation(ops[2].clone()));
    rename(&mut h, "Last");
    act(&mut h, RowAction::EditOperation(ops[0].clone()));
    assert_eq!(open_now(&h).1, 1);
    // The last toolpath made is the last step.
    h.app.run("edit.undo", json!({})).unwrap();
    assert!(h.app.session.doc.manufacture.find_operation(&ops[2]).is_none());
    h.frames(1);
    assert_eq!(open_now(&h).1, 0);
    assert!(solidcraft_ui_registry::rect_of("cam:open-form:0").is_none());
}

/// Two forms that each stopped a Generate's work: closed, both toolpaths are asked again.
#[test]
fn every_toolpath_open_forms_took_over_is_asked_again() {
    let (mut h, _, ops) = first_waits(None);
    let w = h.app.manufacture.as_mut().unwrap();
    w.live.took_over = vec![ops[0].clone(), ops[1].clone()];
    for _ in 0..2 {
        window::close_form(&mut h.app);
    }
    let made =
        |h: &Harness, op: &str| solidcraft_engine::cmd::manufacture_toolpath::shown_toolpaths(&h.app.session).iter().any(|t| t.operation == op);
    for _ in 0..3000 {
        h.frame();
        if made(&h, &ops[0]) && made(&h, &ops[1]) {
            assert!(!made(&h, &ops[2]), "asked by nobody");
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    panic!("one was left out");
}

#[test]
fn a_new_setup_asked_for_twice_is_one_unless_something_is_typed_in_it() {
    let (mut h, _, ops) = faced();
    act(&mut h, RowAction::NewSetup);
    h.frames(4);
    act(&mut h, RowAction::EditOperation(ops[0].clone()));
    assert_eq!(open_now(&h).1, 1, "the new setup waits");
    act(&mut h, RowAction::NewSetup);
    let on_setup = |h: &Harness| matches!(&h.app.manufacture.as_ref().unwrap().form, Some(Form::Setup(f)) if f.editing.is_none());
    assert!(on_setup(&h));
    assert_eq!(open_now(&h).1, 1, "the toolpath waits, and no second setup");
    // Asked for with one up, what is typed in it stays.
    rename(&mut h, "Side two");
    act(&mut h, RowAction::NewSetup);
    assert_eq!(open_now(&h), (Some("Side two".into()), 1));
    // Waiting with something typed in it, it is not taken for the new one.
    act(&mut h, RowAction::EditOperation(ops[1].clone()));
    act(&mut h, RowAction::NewSetup);
    assert!(on_setup(&h) && open_now(&h).0.as_deref() != Some("Side two"));
    assert_eq!(open_now(&h).1, 3);
    place(&h, "Side two");
}
