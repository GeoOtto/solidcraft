//! Heights measured from the stock, the model, the fixtures or a picked face: chosen in the list,
//! typed as a height or as an offset, saved, opened again and followed.

use serde_json::{Value, json};
use solidcraft_engine::Session;

use super::*;
use crate::Services;
use crate::manufacture_operation_form::{StrategyChoice, read_clear};

fn run(app: &mut SolveApp, id: &str, params: Value) -> Value {
    app.run(id, params.clone()).unwrap_or_else(|e| panic!("{id} {params}: {e}"))
}

/// A 40 x 30 x 20 mm block with a clamp 28 mm high beside it, stock 1 mm over the top, and the form
/// of a new facing with its levels read.
fn job() -> (SolveApp, String, OperationForm) {
    let mut s = Session::default();
    let mut go = |id: &str, p: Value| s.execute(id, &p).unwrap_or_else(|e| panic!("{id}: {e}"));
    go("solid.box", json!({"length": 40, "width": 30, "height": 20, "body_name": "Part"}));
    go("solid.box", json!({"length": 6, "width": 30, "height": 28, "corner": [50, 0, 0], "operation": "new", "body_name": "Clamp"}));
    let tool = json!({
        "id": "em10", "number": 3, "length_offset": 3, "diameter_offset": 3, "kind": "flat_end_mill", "description": "10 mm",
        "vendor": null, "product_id": null, "diameter": 10.0, "corner_radius": 0.0, "tip_angle": null, "flute_length": 22.0,
        "shoulder_length": 25.0, "body_length": 40.0, "overall_length": 75.0, "shaft_diameter": 10.0, "flutes": 3,
        "thread_pitch": null, "material": "carbide", "coolant": "flood", "holder": null,
        "presets": [{
            "name": "Any", "material": null, "spindle_rpm": 9000.0, "ramp_spindle_rpm": null, "cutting_feed": 2000.0,
            "entry_feed": 1000.0, "exit_feed": 2000.0, "ramp_feed": 800.0, "plunge_feed": 500.0, "feed_per_tooth": null,
            "stepdown": null, "stepover": null, "coolant": "flood"
        }]
    });
    go("cam.tools.add", json!({"tools": [tool]}));
    let around = json!({"part_bodies": ["Part"], "stock_around": {"side": 2.0, "top": 1.0, "bottom": 0.0}});
    let setup = go("cam.setup.create", around)["setup"].as_str().unwrap().to_string();
    go("cam.setup.update", json!({"setup": setup, "fixture_bodies": ["Clamp"]}));
    let mut app = SolveApp::new(s, Services::default());
    let p = program(&mut app);
    let mut form = OperationForm::new(&app.session.doc, &p, &setup, StrategyChoice::Face);
    form.tool = "em10".into();
    read_clear(&app, None, &mut form);
    form.drive_defaults(&app.session.doc);
    (form.top, form.bottom) = ("21 mm".into(), "20 mm".into());
    (app, setup, form)
}

fn program(app: &mut SolveApp) -> Value {
    run(app, "cam.program", json!({}))["program"].clone()
}

fn pick(app: &SolveApp, form: &mut OperationForm, height: Height, from: HeightFrom) {
    choose(&app.session.doc, form, height, Choice::From(from));
}

fn next_frame(app: &SolveApp, form: &mut OperationForm, typing: bool) {
    settle(&app.session.doc, form, typing);
}

#[test]
fn the_list_has_what_the_setup_has_and_puts_the_height_there() {
    let (app, _, mut form) = job();
    let names: Vec<&str> = choices(&form, Height::Bottom).iter().map(Choice::name).collect();
    assert_eq!(names, ["Automatic", "Typed height", "Stock top", "Model top", "Stock bottom", "Model bottom", "Fixture top", "Top of the cut"]);
    assert!(!choices(&form, Height::Top).contains(&Choice::From(HeightFrom::Top)), "never from itself");

    pick(&app, &mut form, Height::Bottom, HeightFrom::ModelBottom);
    assert_eq!(form.bottom, "0 mm");
    pick(&app, &mut form, Height::Bottom, HeightFrom::FixtureTop);
    assert_eq!(form.bottom, "28 mm");
    assert_eq!(chosen_now(&form, Height::Bottom), Choice::From(HeightFrom::FixtureTop));
    // Never a rapid at the part's own top: as far over it as the retract starts over what is highest.
    pick(&app, &mut form, Height::Retract, HeightFrom::ModelTop);
    let up = form.above(&app.session.doc).1;
    assert_eq!(form.retract, length_input::shown(&app.session.doc, 20.0 + up));
    assert!(up > 0.0);
}

/// George (2026-12-26): "I don't want it to be another line under the original one". The list opens
/// from the box, the box says what the height is measured from, and no row comes or goes.
#[test]
fn a_height_and_its_list_are_one_row() {
    let (mut app, _, mut form) = job();
    let p = program(&mut app);
    let ctx = egui::Context::default();
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(260.0, 3000.0));
    let mut time = 0.0;
    let mut frame = |form: &mut OperationForm, events: Vec<egui::Event>| {
        time += 0.5;
        solidcraft_ui_registry::clear_handles();
        let (mut run, mut error) = (None, None);
        let input = egui::RawInput { screen_rect: Some(screen), time: Some(time), focused: true, events, ..Default::default() };
        let mut out = ctx.run_ui(input, |ui| {
            crate::manufacture_operation_form::show(&mut app, ui, &p, form, &mut run, &mut error);
        });
        out.textures_delta.clear();
    };
    let at = |name: &str| solidcraft_ui_registry::rect_of(name).unwrap_or_else(|| panic!("{name} is drawn"));
    let click = |name: &str| {
        let pos = at(name).center();
        let button = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
        [vec![egui::Event::PointerMoved(pos), button(true)], vec![button(false)], vec![], vec![]]
    };
    let (list, line) = (format!("dialog:list:{}", tr!("ui.cam_op_top")), format!("dialog:{}:{}", tr!("ui.cam_op_top_from"), "Stock top"));
    let below = format!("dialog:list:{}", tr!("ui.cam_op_bottom"));
    (0..4).for_each(|_| frame(&mut form, vec![]));
    let apart = at(&below).top() - at(&list).top();
    assert!(apart < 1.8 * at(&list).height(), "the bottom's row is next: {apart}");
    assert!(at(&list).right() < 260.0);
    assert!(solidcraft_ui_registry::rect_of(&line).is_none(), "closed");
    click(&list).into_iter().for_each(|events| frame(&mut form, events));
    assert!(at(&line).right() <= 260.0, "the whole list is on the screen");
    click(&line).into_iter().for_each(|events| frame(&mut form, events));
    assert_eq!((form.top.as_str(), chosen_now(&form, Height::Top)), ("21 mm", Choice::From(HeightFrom::StockTop)));
    assert!(solidcraft_ui_registry::rect_of(&line).is_none(), "closed by the pick");
    assert!((at(&below).top() - at(&list).top() - apart).abs() < 0.5, "no row more");

    // Clicked into and left again, nothing changes; a number typed over it stays measured from there.
    let press = |pos: egui::Pos2| {
        let button = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
        [vec![egui::Event::PointerMoved(pos), button(true)], vec![button(false)], vec![], vec![]]
    };
    let inside = |row: &str| at(row).left_center() - egui::vec2(12.0, 0.0);
    let offset = |form: &OperationForm| form.heights_from.of(Height::Top).offset.clone();
    press(inside(&list)).into_iter().for_each(|events| frame(&mut form, events));
    press(inside(&below)).into_iter().for_each(|events| frame(&mut form, events));
    assert_eq!((form.top.as_str(), chosen_now(&form, Height::Top)), ("21 mm", Choice::From(HeightFrom::StockTop)));
    assert_eq!(offset(&form), "0 mm");
    press(inside(&list)).into_iter().for_each(|events| frame(&mut form, events));
    let all = egui::Event::Key { key: egui::Key::A, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::COMMAND };
    frame(&mut form, vec![all]);
    frame(&mut form, vec![egui::Event::Text("22 mm".into())]);
    press(inside(&below)).into_iter().for_each(|events| frame(&mut form, events));
    assert_eq!((form.top.as_str(), chosen_now(&form, Height::Top)), ("22 mm", Choice::From(HeightFrom::StockTop)));
    assert_eq!(offset(&form), "1 mm");
}

/// Saved while the vise was still being read off the shop drive, a toolpath kept a retract under
/// the stock's top (Bill, 2026-12-26). Save waits for it and then goes by itself.
#[test]
fn a_save_pressed_while_the_vise_is_read_waits_for_it() {
    let (mut app, _, mut form) = job();
    let p = program(&mut app);
    let ctx = egui::Context::default();
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(260.0, 3000.0));
    let mut time = 0.0;
    let mut frame = |form: &mut OperationForm, events: Vec<egui::Event>| {
        time += 0.5;
        let (mut run, mut error) = (None, None);
        let input = egui::RawInput { screen_rect: Some(screen), time: Some(time), focused: true, events, ..Default::default() };
        let mut out = ctx.run_ui(input, |ui| {
            crate::manufacture_operation_form::show(&mut app, ui, &p, form, &mut run, &mut error);
        });
        out.textures_delta.clear();
        (run, error)
    };
    let enter = || {
        let key = |pressed| egui::Event::Key { key: egui::Key::Enter, physical_key: None, pressed, repeat: false, modifiers: egui::Modifiers::NONE };
        vec![egui::Event::PointerMoved(egui::pos2(100.0, 200.0)), key(true), key(false)]
    };
    (0..4).for_each(|_| assert!(frame(&mut form, vec![]).0.is_none()));
    let known = form.clear.answer().cloned();
    let read = form.clear.read_slowly();
    assert_eq!(frame(&mut form, enter()), (None, None), "held");
    assert_eq!(frame(&mut form, vec![]), (None, None), "still held");
    read.set(known).unwrap();
    let saved = (0..3).find_map(|_| frame(&mut form, vec![]).0).expect("saved by itself");
    assert!(saved.1["kind"]["passes"]["retract_height"].as_f64().is_some_and(|z| z > 28.0), "{}", saved.1);
    assert_eq!(frame(&mut form, vec![]).0, None, "once");

    // A change after the press: it waits for the next one, also once the vise is read.
    let known = form.clear.answer().cloned();
    let read = form.clear.read_slowly();
    assert_eq!(frame(&mut form, enter()), (None, None), "held");
    assert!(form.save_waits());
    form.axial_stock = "0.5 mm".into();
    assert_eq!(frame(&mut form, vec![]), (None, None));
    assert!(!form.save_waits(), "called off");
    read.set(known).unwrap();
    (0..3).for_each(|_| assert_eq!(frame(&mut form, vec![]).0, None, "nothing saved in the middle of a change"));

    // Typed heights have nothing to wait for.
    let mut typed = form.clone();
    (typed.clearance, typed.retract) = ("60 mm".into(), "50 mm".into());
    let _ = typed.clear.read_slowly();
    assert!(frame(&mut typed, enter()).0.is_some());

    // A drive that never answers: saved, and said.
    let _never = form.clear.read_slowly();
    assert_eq!(frame(&mut form, enter()), (None, None), "held");
    form.clear.waited_too_long();
    assert!(frame(&mut form, vec![]).0.is_some(), "saved without it");
    assert_eq!(app.status.as_ref().map(|s| s.0.as_str()), Some(tr!("ui.cam_op_saved_unread")));
}

/// Opened right after its job, a form showed heights under the vise's for 11 s as if they were final
/// (Bill, 2026-12-26). The design still settles then, and each question asked anew counts on.
#[test]
fn heights_asked_for_anew_are_still_said_to_be_read() {
    let (mut app, _, mut form) = job();
    let _slow = form.clear.read_slowly();
    assert!(!form.still_reading(Height::Retract), "a blink is not worth saying");
    form.clear.asked_ago(std::time::Duration::from_secs(1));
    assert!(form.still_reading(Height::Retract));
    run(&mut app, "solid.box", json!({"length": 5, "width": 5, "height": 5, "corner": [80, 0, 0], "operation": "new", "body_name": "Late"}));
    read_clear(&app, Some(&egui::Context::default()), &mut form);
    assert!(form.still_reading(Height::Retract) && form.still_reading(Height::Clearance));
}

/// The offset is told apart from the name, so a narrow box cuts the name short and never the number.
#[test]
fn a_narrow_box_keeps_the_offset() {
    assert_eq!(parted("Stock top +0.4", "Stock top"), ("Stock top", "+0.4"));
    assert_eq!(parted("Stock top", "Stock top"), ("Stock top", ""));
    assert_eq!(parted("Reading the vise...", "Automatic"), ("Reading the vise...", ""));
}

/// What the box reads: nothing of its own while it is filled in or typed, what it is measured from
/// after that, and how far off when it is.
#[test]
fn the_box_says_what_the_height_is_measured_from() {
    let (app, _, mut form) = job();
    let reads = |form: &OperationForm| says(&app.session.doc, form, Height::Bottom);
    assert_eq!(reads(&form), None);
    pick(&app, &mut form, Height::Bottom, HeightFrom::ModelTop);
    assert_eq!(reads(&form).as_deref(), Some("Model top"));
    // The height typed over it sets how far under.
    form.bottom = "17 mm".into();
    next_frame(&app, &mut form, false);
    assert_eq!(reads(&form).as_deref(), Some("Model top -3"));
    form.heights_from.of_mut(Height::Bottom).offset = "2 mm".into();
    next_frame(&app, &mut form, false);
    assert_eq!((form.bottom.as_str(), reads(&form).as_deref()), ("22 mm", Some("Model top +2")));
}

/// The height and its offset are two ways to type one thing, and neither box changes under the
/// person typing in it.
#[test]
fn a_typed_height_sets_the_offset_and_a_typed_offset_the_height() {
    let (app, _, mut form) = job();
    pick(&app, &mut form, Height::Bottom, HeightFrom::ModelTop);
    form.heights_from.of_mut(Height::Bottom).offset = "-3".into();
    next_frame(&app, &mut form, true);
    assert_eq!((form.bottom.as_str(), form.heights_from.of(Height::Bottom).offset.as_str()), ("17 mm", "-3"));

    form.bottom = "15.".into();
    for _ in 0..3 {
        next_frame(&app, &mut form, true);
    }
    assert_eq!((form.bottom.as_str(), form.heights_from.of(Height::Bottom).offset.as_str()), ("15.", "-5 mm"));
    // Cleared to type another it stays clear until it is left, then it is where it was.
    form.bottom.clear();
    next_frame(&app, &mut form, true);
    assert_eq!(form.bottom, "");
    next_frame(&app, &mut form, false);
    assert_eq!(form.bottom, "15 mm");
}

#[test]
fn the_top_of_the_cut_keeps_the_depth_and_takes_the_bottom_along() {
    let (app, _, mut form) = job();
    pick(&app, &mut form, Height::Bottom, HeightFrom::Top);
    assert_eq!((form.bottom.as_str(), form.heights_from.of(Height::Bottom).offset.as_str()), ("20 mm", "-1 mm"));
    form.top = "25 mm".into();
    next_frame(&app, &mut form, false);
    assert_eq!(form.bottom, "24 mm");
}

#[test]
fn automatic_fills_the_height_in_again_and_typed_leaves_the_number() {
    let (app, _, mut form) = job();
    let filled = form.retract.clone();
    assert_eq!(chosen_now(&form, Height::Retract), Choice::Automatic);
    pick(&app, &mut form, Height::Retract, HeightFrom::ModelBottom);
    assert_ne!(form.retract, filled);
    let was = form.retract.clone();
    choose(&app.session.doc, &mut form, Height::Retract, Choice::Typed);
    assert_eq!((&form.retract, chosen_now(&form, Height::Retract)), (&was, Choice::Typed));
    choose(&app.session.doc, &mut form, Height::Retract, Choice::Automatic);
    assert_eq!((&form.retract, chosen_now(&form, Height::Retract)), (&filled, Choice::Automatic));
    // With nothing to fill it from, the number stays: never blank.
    form.bottoms = None;
    choose(&app.session.doc, &mut form, Height::Bottom, Choice::Automatic);
    assert_eq!(form.bottom, "20 mm");
}

/// Saved, opened after the clamp grew: the height goes with it. A saved toolpath left as it is saves
/// the same again.
#[test]
fn a_saved_height_goes_with_what_it_is_measured_from() {
    let (mut app, setup, mut form) = job();
    pick(&app, &mut form, Height::Bottom, HeightFrom::ModelTop);
    pick(&app, &mut form, Height::Clearance, HeightFrom::FixtureTop);
    form.heights_from.of_mut(Height::Clearance).offset = "12".into();
    next_frame(&app, &mut form, false);
    let (id, params) = form.command(&app.session.doc).unwrap();
    let refs = params["kind"]["passes"]["height_refs"].clone();
    assert_eq!(refs["bottom"]["from"], json!({"kind": "model_top"}), "{refs}");
    assert_eq!((&refs["clearance"]["from"], refs["clearance"]["offset"].as_f64()), (&json!({"kind": "fixture_top"}), Some(12.0)), "{refs}");
    let op = run(&mut app, id, params)["operation"].as_str().unwrap().to_string();

    let p = program(&mut app);
    let mut edit = OperationForm::edit(&app.session.doc, &p, &op).unwrap();
    assert_eq!((edit.clearance.as_str(), edit.bottom.as_str()), ("40 mm", "20 mm"));
    // Before the levels are read, and after.
    for _ in 0..2 {
        let (_, params) = edit.command(&app.session.doc).unwrap();
        assert_eq!(params["kind"]["passes"]["height_refs"], refs);
        read_clear(&app, None, &mut edit);
    }

    run(&mut app, "solid.box", json!({"length": 6, "width": 30, "height": 10, "corner": [50, 0, 28], "operation": "join", "targets": ["Clamp"]}));
    let p = program(&mut app);
    let mut edit = OperationForm::edit(&app.session.doc, &p, &op).unwrap();
    read_clear(&app, None, &mut edit);
    assert_eq!((edit.clearance.as_str(), edit.bottom.as_str()), ("50 mm", "20 mm"), "in setup {setup}");
}

#[test]
fn a_picked_face_is_followed_and_a_plain_pick_is_a_number() {
    let (app, _, mut form) = job();
    let doc = app.session.doc.clone();
    picked(&doc, &mut form, Height::Top, 20.0, Some(HeightFrom::Face { face: "Part::top".into() }));
    assert_eq!(chosen_now(&form, Height::Top).name(), "Picked face");
    assert!(choices(&form, Height::Top).contains(&Choice::From(HeightFrom::Face { face: "Part::top".into() })));
    let made = refs(&doc, &form, [22.0, 0.0, 40.0, 30.0], [false; 4]).unwrap();
    assert_eq!((made.top.offset, made.bottom.from), (2.0, HeightFrom::Absolute), "typed 2 over the face since");
    picked(&doc, &mut form, Height::Top, 18.0, None);
    assert_eq!((form.top.as_str(), chosen_now(&form, Height::Top)), ("18 mm", Choice::Typed));
}

/// A top and a bottom the form filled in are still Automatic when the toolpath is opened again; one
/// typed, or saved before there was a mark, is a typed height.
#[test]
fn automatic_is_still_automatic_when_the_toolpath_is_opened_again() {
    let (mut app, _, mut form) = job();
    let doc = app.session.doc.clone();
    crate::manufacture_operation_form::measure(&mut app, &mut form);
    choose(&doc, &mut form, Height::Top, Choice::Automatic);
    assert!(Height::Top.is_filled(&form), "{}", form.top);
    let (id, params) = form.command(&doc).unwrap();
    let op = run(&mut app, id, params.clone())["operation"].as_str().unwrap().to_string();
    let p = program(&mut app);
    let edit = OperationForm::edit(&app.session.doc, &p, &op).unwrap();
    assert_eq!((chosen_now(&edit, Height::Top), chosen_now(&edit, Height::Bottom)), (Choice::Automatic, Choice::Typed), "{params}");
    assert_eq!(edit.top, form.top);
}

/// A toolpath saved before Automatic was kept has plain heights: they open as typed, and stay so
/// when it is saved again, though the form would fill in the same numbers.
#[test]
fn an_older_toolpaths_heights_open_as_typed() {
    let (mut app, _, mut form) = job();
    let doc = app.session.doc.clone();
    crate::manufacture_operation_form::measure(&mut app, &mut form);
    let (id, mut params) = form.command(&doc).unwrap();
    params["kind"]["passes"].as_object_mut().unwrap().remove("height_refs");
    let op = run(&mut app, id, params)["operation"].as_str().unwrap().to_string();
    let p = program(&mut app);
    let mut edit = OperationForm::edit(&app.session.doc, &p, &op).unwrap();
    let saved = (edit.top.clone(), edit.bottom.clone(), edit.clearance.clone(), edit.retract.clone());
    crate::manufacture_operation_form::opened_again(&mut app, &mut edit);
    read_clear(&app, None, &mut edit);
    next_frame(&app, &mut edit, false);
    for height in [Height::Top, Height::Bottom, Height::Clearance, Height::Retract] {
        assert_eq!(chosen_now(&edit, height), Choice::Typed, "{height:?}");
    }
    assert_eq!((edit.top.clone(), edit.bottom.clone(), edit.clearance.clone(), edit.retract.clone()), saved);
    let (_, params) = edit.command(&app.session.doc).unwrap();
    assert!(params["kind"]["passes"].get("height_refs").is_none_or(Value::is_null), "{params}");
}

/// Saved in the moment a new plane's levels are being read (Vera, 2026-12-25): what a height is
/// measured from is kept, and the toolpath measures it there.
#[test]
fn a_height_saved_before_its_level_is_read_keeps_what_it_is_measured_from() {
    let (app, _, mut form) = job();
    pick(&app, &mut form, Height::Clearance, HeightFrom::FixtureTop);
    form.heights_from.of_mut(Height::Clearance).offset = "12".into();
    next_frame(&app, &mut form, false);
    read_again(&mut form);
    let now = [21.0, 20.0, 40.0, 25.0];
    let made = refs(&app.session.doc, &form, now, [false; 4]).unwrap();
    assert_eq!((&made.clearance.from, made.clearance.offset), (&HeightFrom::FixtureTop, 12.0));
    assert_eq!(made.top.from, HeightFrom::Absolute);

    // One typed meanwhile is that number, and the offset from the level once it is read.
    form.clearance = "60 mm".into();
    assert!(refs(&app.session.doc, &form, [21.0, 20.0, 60.0, 25.0], [false; 4]).is_none());
    next_frame(&app, &mut form, false);
    assert_eq!((form.clearance.as_str(), form.heights_from.of(Height::Clearance).offset.as_str()), ("60 mm", "32 mm"));
}

/// A clearance whose fixture is gone goes up with the top, never under a thicker bar, and says so; it
/// comes back with the top, for a number half typed is no thicker bar.
#[test]
fn a_lost_clearance_goes_up_with_the_top() {
    let (mut app, setup, mut form) = job();
    pick(&app, &mut form, Height::Clearance, HeightFrom::FixtureTop);
    form.heights_from.of_mut(Height::Clearance).offset = "12".into();
    next_frame(&app, &mut form, false);
    run(&mut app, "cam.setup.update", json!({"setup": setup, "fixture_bodies": []}));
    read_clear(&app, None, &mut form);
    next_frame(&app, &mut form, false);
    assert!(is_lost(&form, Height::Clearance) && form.clearance == "40 mm", "{}", form.clearance);
    for (top, clearance) in [("51 mm", "70 mm"), ("22 mm", "41 mm"), ("5 mm", "40 mm")] {
        form.top = top.into();
        next_frame(&app, &mut form, false);
        assert_eq!(form.clearance, clearance, "over a top of {top}");
    }
}

/// What a height is measured from taken away (Vera, 2026-12-25): the height stays, and the form says so.
#[test]
fn a_height_whose_fixture_or_face_is_gone_stays_and_says_so() {
    let (mut app, setup, mut form) = job();
    pick(&app, &mut form, Height::Clearance, HeightFrom::FixtureTop);
    let was = form.clearance.clone();
    let fixture = HeightFrom::FixtureFace { fixture: "vise".into(), body: "Jaw".into(), face: "top".into() };
    picked(&app.session.doc, &mut form, Height::Bottom, 12.0, Some(fixture));
    assert!(!is_lost(&form, Height::Clearance) && !is_lost(&form, Height::Bottom), "there, or not read yet");
    run(&mut app, "cam.setup.update", json!({"setup": setup, "fixture_bodies": []}));
    read_clear(&app, None, &mut form);
    assert!(is_lost(&form, Height::Clearance) && is_lost(&form, Height::Bottom));
    assert_eq!((&form.clearance, form.bottom.as_str()), (&was, "12 mm"));
    picked(&app.session.doc, &mut form, Height::Top, 20.0, Some(HeightFrom::Face { face: "Part::gone".into() }));
    read_clear(&app, None, &mut form);
    assert!(is_lost(&form, Height::Top) && form.top == "20 mm");
    // Typed instead, there is nothing to say.
    choose(&app.session.doc, &mut form, Height::Clearance, Choice::Typed);
    assert!(!is_lost(&form, Height::Clearance));
}

/// The clearance and the retract can be picked too, and stand over what was picked: a rapid never
/// goes at the thing itself.
#[test]
fn a_picked_clearance_or_retract_stands_over_the_pick() {
    let (app, _, mut form) = job();
    let doc = &app.session.doc;
    let (clearance, retract) = form.above(doc);
    assert!(clearance > 0.0 && retract > 0.0);
    let vise = HeightFrom::FixtureFace { fixture: "vise".into(), body: "Jaw".into(), face: "top".into() };
    for (height, up) in [(Height::Clearance, clearance), (Height::Retract, retract)] {
        picked(doc, &mut form, height, 31.0, Some(vise.clone()));
        assert_eq!(height.text(&form), length_input::shown(doc, 31.0 + up));
        assert_eq!(form.heights_from.of(height).offset, length_input::shown(doc, up));
        picked(doc, &mut form, height, 33.0, None);
        assert_eq!((height.text(&form), chosen_now(&form, height)), (length_input::shown(doc, 33.0 + up).as_str(), Choice::Typed));
    }
}

/// Bill's try on a real job, 2026-12-26: the clearance measured from the jaw was under the retract
/// the form had filled in over the stock, and nothing was cut.
#[test]
fn a_clearance_from_the_jaw_brings_the_filled_in_retract_down_with_it() {
    let (app, _, mut form) = job();
    let doc = &app.session.doc;
    let mm = |form: &OperationForm, text: &str| form.eval(doc, text, ValueKind::Length).unwrap();
    let over = form.stands_highest(false).unwrap().clone();
    let least = crate::manufacture_clear_heights::height(&over, 0.0);
    let filled = mm(&form, &form.retract);
    assert!(filled > least + 0.2, "{filled} over {least}");

    pick(&app, &mut form, Height::Clearance, HeightFrom::FixtureTop);
    form.clearance = length_input::shown(doc, least + 0.1);
    next_frame(&app, &mut form, false);
    form.drive_defaults(doc);
    assert_eq!(form.retract, form.clearance);
    // Back up, the retract is where it starts again; one typed is the person's.
    form.clearance = length_input::shown(doc, filled + 5.0);
    next_frame(&app, &mut form, false);
    form.drive_defaults(doc);
    assert!((mm(&form, &form.retract) - filled).abs() < 1e-3, "{} not {filled}", form.retract);
    form.retract = length_input::shown(doc, filled + 1.0);
    form.clearance = length_input::shown(doc, least + 0.1);
    next_frame(&app, &mut form, false);
    form.drive_defaults(doc);
    assert_eq!(form.retract, length_input::shown(doc, filled + 1.0));
}
