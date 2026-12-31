use super::*;
use crate::Services;
use crate::manufacture_operation_form::OperationForm;
use crate::manufacture_window::Form;
use crate::scenario::Harness;
use solidcraft_engine::Session;
use solidcraft_engine::doc::manufacture::model::ToolKind;

/// A block with two facing toolpaths on one tool, that stands 60 mm out of a holder.
fn job() -> (Harness, String, [String; 2]) {
    let mut s = Session::default();
    let mut go = |id: &str, p: Value| s.execute(id, &p).unwrap_or_else(|e| panic!("{id}: {e}"));
    go("solid.box", json!({"length": 40, "width": 30, "height": 20, "body_name": "Part"}));
    go(
        "cam.tools.add",
        json!({"tools": [{
            "id": "em", "number": 3, "length_offset": 3, "diameter_offset": 3, "description": "EM", "kind": "flat_end_mill", "diameter": 10.0, "corner_radius": 0.0, "tip_angle": null,
            "taper_angle": null, "vendor": null, "product_id": null, "material": "carbide", "flute_length": 25.4, "shoulder_length": 25.4, "body_length": 60.0, "overall_length": 75.0, "shaft_diameter": 10.0,
            "flutes": 3, "centre_cutting": true, "thread_pitch": null, "coolant": "flood",
            "presets": [{
                "name": "Steel", "material": null, "spindle_rpm": 3000.0, "ramp_spindle_rpm": null, "cutting_feed": 500.0, "entry_feed": 500.0,
                "exit_feed": 500.0, "ramp_feed": 200.0, "plunge_feed": 200.0, "feed_per_tooth": null, "stepdown": null, "stepover": null, "coolant": "flood"
            }],
            "holder": {"description": "ER", "segments": [{"height": 50.0, "lower_diameter": 40.0, "upper_diameter": 40.0}]}
        }]}),
    );
    let setup = go("cam.setup.create", json!({"stock_around": {"side": 2.0, "top": 1.0, "bottom": 0.0}}))["setup"].as_str().unwrap().to_owned();
    let mut app = SolveApp::new(s, Services::default());
    let program = app.run("cam.program", json!({})).unwrap()["program"].clone();
    let ops = ["One", "Two"].map(|name| {
        let mut form = OperationForm::new(&app.session.doc, &program, &setup, crate::manufacture_operation_form::StrategyChoice::Face);
        form.name = name.into();
        let (id, params) = form.command(&app.session.doc).unwrap();
        app.run(id, params).unwrap()["operation"].as_str().unwrap().to_owned()
    });
    let mut h = Harness::new();
    *h.app = app;
    h.app.home.open = false;
    let ctx = h.ctx.clone();
    crate::manufacture_actions::check_here(&mut h.app, &ctx, &setup);
    (h, setup, ops)
}

fn tool(app: &SolveApp) -> &Tool {
    app.session.doc.manufacture.tool("em").unwrap()
}

#[test]
fn hostile_answers_are_left_out_and_never_panic() {
    assert!(read(&Value::Null).is_empty() && read(&json!({"stick_outs": 3})).is_empty());
    let v =
        json!({"stick_outs": [7, {"operation": 1}, {"operation": "a", "shortest": -2.0}, {"operation": "b", "shortest": 12.7, "too_short": true}]});
    let expected = |operation: &str, shortest, too_short| StickOut { operation: operation.into(), shortest, too_short };
    assert_eq!(read(&v), [expected("a", None, false), expected("b", Some(12.7), true)]);
}

/// The tool's shortest is the longest its toolpaths need, and nothing while one of them isn't told.
#[test]
fn a_tool_goes_by_the_toolpath_that_needs_the_most() {
    let (mut h, _, ops) = job();
    let app = &mut *h.app;
    let one = crate::manufacture_actions::stick_out(app, &ops[0]).expect("checked").shortest.expect("told");
    assert!((25.0..60.0).contains(&one), "{one}");
    let all = of_tool(app, "em");
    assert_eq!((all.used, all.unknown, all.too_short), (2, 0, false));
    assert_eq!(all.shortest(), Some(one));
    let found = &mut app.manufacture_actions.check.done.as_mut().unwrap().stick_outs;
    found[1].shortest = Some(one + 5.0);
    let all = of_tool(app, "em");
    assert_eq!((all.shortest(), all.longest.map(|(_, by)| by)), (Some(one + 5.0), Some("Two".into())));
    app.manufacture_actions.check.done.as_mut().unwrap().stick_outs.pop();
    let all = of_tool(app, "em");
    assert_eq!((all.shortest(), all.unknown), (None, 1));
    assert_eq!(of_tool(app, "gone"), OfTool::default());
}

/// Used, the tool sticks out that much in both toolpaths, by one undo, and the old answer is gone.
#[test]
fn using_it_changes_the_tool_and_the_old_answer_no_longer_holds() {
    let (mut h, _, ops) = job();
    let app = &mut *h.app;
    let mm = of_tool(app, "em").shortest().unwrap();
    let params = sticking_out(tool(app), mm).unwrap();
    app.run("cam.tools.add", params).unwrap();
    assert_eq!((tool(app).body_length, tool(app).overall_length, tool(app).number), (mm, 75.0, 3));
    assert_eq!(app.session.doc.manufacture.tools.len(), 1);
    assert!(ops.iter().all(|op| crate::manufacture_actions::stick_out(app, op).is_none()));
    // Longer than the whole tool was said to be: that length isn't known any more.
    let params = sticking_out(tool(app), 80.0).unwrap();
    assert_eq!(params["tools"][0]["overall_length"], 0.0);
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(tool(app).body_length, 60.0);
}

/// The form of `operation`, open in the window.
fn open(h: &mut Harness, operation: &str) {
    crate::manufacture_window::open(&mut h.app);
    let program = h.app.run("cam.program", json!({})).unwrap()["program"].clone();
    let form = OperationForm::edit(&h.app.session.doc, &program, operation).unwrap();
    h.app.manufacture.as_mut().unwrap().form = Some(Form::Operation(Box::new(form)));
    h.frames(6);
}

/// The words of the row for `mm`.
fn words(h: &Harness, mm: f64) -> String {
    let doc = &h.app.session.doc;
    let number = tool_size(doc, mm);
    tr!("ui.cam_op_stick_out_shortest", value = number.trim_end_matches(crate::length_input::unit(doc)).trim()).to_string()
}

fn press(h: &mut Harness, [x, y]: [f64; 2]) {
    let at = egui::pos2(x as f32, y as f32);
    let press = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
    h.frame_with(vec![egui::Event::PointerMoved(at)]);
    h.frame_with(vec![press(true)]);
    h.frame_with(vec![press(false)]);
    h.frames(2);
}

/// Another toolpath with the tool isn't told: the tool is not made shorter than it is, the row only
/// says the number. Longer it can be made.
#[test]
fn a_press_never_shortens_a_tool_while_another_toolpath_is_not_told() {
    let (mut h, _, ops) = job();
    let one = of_tool(&h.app, "em").shortest().unwrap();
    h.app.manufacture_actions.check.done.as_mut().unwrap().stick_outs.pop();
    let all = of_tool(&h.app, "em");
    assert_eq!(offer(tool(&h.app), one, &all), Offer { mm: one, press: false });
    assert_eq!(offer(tool(&h.app), 70.0, &all), Offer { mm: 70.0, press: true });
    open(&mut h, &ops[0]);
    let said = words(&h, one);
    let at = h.widget(&said).expect("the number is still there");
    press(&mut h, at);
    assert_eq!(tool(&h.app).body_length, 60.0, "only words");
    let mine = StickOut { operation: ops[0].clone(), shortest: Some(one), too_short: false };
    let said = help(&h.app.session.doc, tool(&h.app), &mine, one, &all, offer(tool(&h.app), one, &all));
    assert_eq!(said, tr!("ui.cam_op_stick_out_wait", count = "1").to_string());
}

/// Another toolpath needs more: the button says what a press sets, the hover what this one needs.
#[test]
fn the_button_says_what_a_press_sets() {
    let (mut h, _, ops) = job();
    let one = of_tool(&h.app, "em").shortest().unwrap();
    h.app.manufacture_actions.check.done.as_mut().unwrap().stick_outs[1].shortest = Some(one + 5.0);
    open(&mut h, &ops[0]);
    assert!(h.widget(&words(&h, one)).is_none());
    let at = h.widget(&words(&h, one + 5.0)).expect("the longest of the two");
    let (doc, all) = (&h.app.session.doc, of_tool(&h.app, "em"));
    let mine = crate::manufacture_actions::stick_out(&h.app, &ops[0]).unwrap();
    let said = help(doc, tool(&h.app), mine, one, &all, offer(tool(&h.app), one, &all));
    assert!([tool_size(doc, one), tool_size(doc, one + 5.0), tool_size(doc, CLEARANCE), "Two".into()].iter().all(|w| said.contains(w)), "{said}");
    press(&mut h, at);
    assert_eq!(tool(&h.app).body_length, one + 5.0);
}

/// In the open form: the shortest is there while the form holds the saved toolpath, gone once a
/// value is changed, and there again when it is typed back. A press gives the tool that stick-out.
#[test]
fn the_row_says_the_shortest_only_of_the_toolpath_as_it_is_saved() {
    let (mut h, _, ops) = job();
    open(&mut h, &ops[0]);
    let mm = of_tool(&h.app, "em").shortest().expect("still told");
    let words = words(&h, mm);
    let set = |h: &mut Harness, rpm: &str| -> String {
        let Some(Form::Operation(f)) = h.app.manufacture.as_mut().and_then(|w| w.form.as_mut()) else { panic!("the form is open") };
        std::mem::replace(&mut f.spindle_rpm, rpm.into())
    };
    assert!(h.widget(&words).is_some(), "{words}");
    let was = set(&mut h, "1234");
    h.frames(3);
    assert!(h.widget(&words).is_none(), "changed, not saved");
    set(&mut h, &was);
    h.frames(3);
    let at = h.widget(&words).expect("typed back");
    press(&mut h, at);
    let there = solidcraft_ui_registry::rect_of("cam:stick-out-shortest");
    assert_eq!(tool(&h.app).body_length, mm, "pressed at {at:?} on {there:?}");
    assert!(h.widget(&words).is_none(), "the old answer is gone with the old stick-out");
}

/// Type `texts` in the open form's two boxes, and leave them.
fn type_sizes(h: &mut Harness, texts: [&str; 2]) {
    let Some(Form::Operation(f)) = h.app.manufacture.as_mut().and_then(|w| w.form.as_mut()) else { panic!("the form is open") };
    f.tool_sizes.boxes = texts.map(str::to_owned);
    f.tool_sizes.typing = true;
    h.frames(3);
}

fn sizes(app: &SolveApp) -> [f64; 4] {
    let t = tool(app);
    [t.body_length, t.flute_length, t.shoulder_length, t.overall_length]
}

/// The two boxes change the tool in the job, math and all, and the form says which toolpaths change
/// with it. The form closed without a save, the tool is as it was.
#[test]
fn the_tool_takes_the_sizes_typed_and_cancel_puts_it_back() {
    let (mut h, _, ops) = job();
    let as_it_was = tool(&h.app).clone();
    open(&mut h, &ops[0]);
    let others = tr!("ui.cam_op_tool_sizes_others", tool = &tool_label(&h.app.session.doc, tool(&h.app)), count = "1").to_string();
    assert!(h.widget(&others).is_none(), "nothing changed yet");
    type_sizes(&mut h, ["50", "30"]);
    assert_eq!(sizes(&h.app), [50.0, 30.0, 30.0, 75.0], "no neck: the shoulder goes with the flutes");
    assert!(h.widget(&others).is_some(), "Two has the tool as well");
    type_sizes(&mut h, ["flute_length + 60", "30"]);
    assert_eq!(sizes(&h.app), [90.0, 30.0, 30.0, 0.0], "longer than the whole tool was said to be");
    // Neither of these is a size: the tool keeps what it has, and the form says why.
    for text in ["0", "-3", "nonsense"] {
        type_sizes(&mut h, [text, "30"]);
        let Some(Form::Operation(f)) = h.app.manufacture.as_ref().and_then(|w| w.form.as_ref()) else { panic!("the form is open") };
        assert!(f.tool_sizes.wrong.is_some(), "{text}");
        assert_eq!(sizes(&h.app), [90.0, 30.0, 30.0, 0.0], "{text}");
    }
    h.app.manufacture.as_mut().unwrap().form = None;
    h.frames(3);
    assert_eq!(*tool(&h.app), as_it_was);
}

/// Saved, the tool keeps the sizes typed.
#[test]
fn a_saved_toolpath_keeps_its_tools_new_sizes() {
    let (mut h, _, ops) = job();
    open(&mut h, &ops[0]);
    type_sizes(&mut h, ["50", "30"]);
    let at = h.widget(tr!("ui.cam.save")).expect("the form's Save");
    press(&mut h, at);
    h.frames(3);
    assert!(h.app.manufacture.as_ref().unwrap().form.is_none(), "saved and closed");
    assert_eq!(sizes(&h.app), [50.0, 30.0, 30.0, 75.0]);
}

/// A tool with a neck keeps its shoulder until the flutes reach past it.
#[test]
fn a_necks_shoulder_stays_until_the_flutes_reach_past_it() {
    let (mut h, _, _) = job();
    let mut necked = serde_json::to_value(tool(&h.app)).unwrap();
    necked["shoulder_length"] = json!(40.0);
    h.app.run("cam.tools.add", json!({"tools": [necked]})).unwrap();
    let shoulder = |flutes| resized(tool(&h.app), [60.0, flutes]).unwrap()["tools"][0]["shoulder_length"].as_f64();
    assert_eq!([shoulder(30.0), shoulder(45.0)], [Some(40.0), Some(45.0)]);
}

/// A 2D Chamfer's row names are long: however narrow the panel, the shortest is inside its
/// row, never on a second line the row doesn't show.
#[test]
fn the_shortest_is_in_sight_however_narrow_the_panel() {
    use crate::manufacture_operation_form::StrategyChoice;
    let (mut h, setup, _) = job();
    let app = &mut *h.app;
    let mut chamfer = serde_json::to_value(tool(app)).unwrap();
    for (key, value) in
        [("id", json!("cm")), ("number", json!(7)), ("length_offset", json!(7)), ("diameter_offset", json!(7)), ("description", json!("CM"))]
    {
        chamfer[key] = value;
    }
    (chamfer["kind"], chamfer["tip_angle"]) = (json!("chamfer_mill"), json!(std::f64::consts::FRAC_PI_2));
    app.run("cam.tools.add", json!({"tools": [chamfer]})).unwrap();
    app.run("solid.cylinder", json!({"radius": 4, "height": 20, "base": [20, 15, 0], "operation": "cut", "targets": ["Part"]})).unwrap();
    app.preferences.default_units = "in".into();
    app.run("document.units", json!({"units": "in"})).unwrap();
    crate::length_input::with_unit("in", || {
        let program = app.run("cam.program", json!({})).unwrap()["program"].clone();
        let mut form = OperationForm::new(&app.session.doc, &program, &setup, StrategyChoice::Chamfer);
        crate::manufacture_chamfer_holes::add_by_diameter(app, &mut form, |_| true);
        let (id, params) = form.command(&app.session.doc).unwrap();
        let op = app.run(id, params).unwrap()["operation"].as_str().unwrap().to_owned();
        crate::manufacture_actions::check_here(app, &egui::Context::default(), &setup);
        assert!(crate::manufacture_actions::stick_out(app, &op).is_some_and(|s| s.shortest.is_some()), "told");
        crate::manufacture_window::open(app);
        let program = app.run("cam.program", json!({})).unwrap()["program"].clone();
        for width in (260..=440).step_by(45) {
            let mut form = OperationForm::edit(&app.session.doc, &program, &op).unwrap();
            let (_, as_opened) = form.draft(&app.session.doc, &program).unwrap();
            assert_eq!(Some(&as_opened), app.session.doc.manufacture.setups[0].operations.iter().find(|o| o.id == op), "opened, not changed");
            form.unchanged = true;
            app.manufacture.as_mut().unwrap().form = Some(Form::Operation(Box::new(form)));
            let ctx = crate::fonts::test_context();
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width as f32, 900.0));
            for step in 0..6 {
                solidcraft_ui_registry::clear_handles();
                let input = egui::RawInput { screen_rect: Some(screen), time: Some(f64::from(step) * 0.1), ..Default::default() };
                ctx.run_ui(input, |ui| crate::manufacture_window::form_content(app, ui)).textures_delta.clear();
            }
            let at = |name: &str| solidcraft_ui_registry::rect_of(name).unwrap_or_else(|| panic!("{name} at {width}"));
            let row = at(&format!("dialog:control:{}", tr!("ui.cam_tools_column_shortest")));
            let shortest = at("cam:stick-out-shortest");
            assert!(row.expand(1.0).contains_rect(shortest), "at {width}: {shortest} in {row}");
        }
    });
}

/// The Tools list, opened at a tool, has the shortest right under what the tool sticks out now, at any
/// width of the panel.
#[test]
fn an_opened_tool_has_the_shortest_under_its_stick_out() {
    let (h, _, _) = job();
    let (doc, all) = (&h.app.session.doc, of_tool(&h.app, "em"));
    let (t, said) = (serde_json::to_value(tool(&h.app)).unwrap(), shortest_words(doc, &all));
    assert!(said.parse::<f64>().is_ok(), "{said}");
    let lines = crate::manufacture_tools::list::size_lines(doc, &t, ToolKind::FlatEndMill, Some(said.clone()));
    let at = lines.iter().position(|(_, label, _)| *label == tr!("ui.cam_tools_column_stick_out")).unwrap();
    assert_eq!((lines[at].2.as_str(), lines[at + 1].1, &lines[at + 1].2), ("60", tr!("ui.cam_tools_shortest_stick_out"), &said));
    assert_eq!(crate::manufacture_tools::list::size_lines(doc, &t, ToolKind::FlatEndMill, None).len(), lines.len() - 1, "a tool not in use");
}

/// A stepdown the tool gave goes by the flutes typed; one typed by hand stays.
#[test]
fn the_stepdown_the_tool_gave_follows_the_new_flutes() {
    let (mut h, setup, _) = job();
    crate::manufacture_window::open(&mut h.app);
    let program = h.app.run("cam.program", json!({})).unwrap()["program"].clone();
    let new = OperationForm::new(&h.app.session.doc, &program, &setup, crate::manufacture_operation_form::StrategyChoice::Pocket);
    let mm = |h: &Harness| {
        let Some(Form::Operation(f)) = h.app.manufacture.as_ref().and_then(|w| w.form.as_ref()) else { panic!("the form is open") };
        crate::length_input::eval(&h.app.session.doc, &f.stepdown, solidcraft_engine::doc::expr::Kind::Length).unwrap()
    };
    for (typed, then) in [(None, 0.8), (Some("0.7 mm"), 0.7)] {
        let mut form = new.clone();
        if let Some(typed) = typed {
            form.stepdown = typed.into();
        }
        h.app.manufacture.as_mut().unwrap().form = Some(Form::Operation(Box::new(form)));
        h.frames(3);
        assert!(typed.is_some() || mm(&h) > 1.0, "{} with the long flutes", mm(&h));
        type_sizes(&mut h, ["60", "0.8"]);
        assert_eq!(tool(&h.app).flute_length, 0.8);
        assert!((mm(&h) - then).abs() < 1e-3, "{} for {then}", mm(&h));
        h.app.manufacture.as_mut().unwrap().form = None;
        h.frames(3);
    }
}
