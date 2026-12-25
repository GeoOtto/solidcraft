//! The tool form builds `cam.tools.add`'s parameters in millimetres and radians from what is
//! typed in the design's unit, and an edit keeps what the form does not show.

use serde_json::{Value, json};

use super::*;

fn inch_doc() -> Document {
    Document { units: "in".into(), ..Default::default() }
}

fn params(f: &ToolForm, program: &Value) -> Value {
    match f.command(&inch_doc(), program) {
        Ok(("cam.tools.add", p)) => p["tools"][0].clone(),
        other => panic!("{other:?}"),
    }
}

fn close(v: &Value, want: f64) -> bool {
    v.as_f64().is_some_and(|x| (x - want).abs() < 1e-9)
}

#[test]
fn a_new_inch_end_mill_is_sent_in_millimetres_with_its_feeds() {
    let program = json!({"tools": [{"id": "tool-1", "number": 1}, {"id": "tool-4", "number": 4}]});
    let mut f = ToolForm::new(&inch_doc(), &program);
    assert_eq!(f.number, "5");
    f.description = "1/2 3FL".into();
    f.diameter = "0.5".into();
    f.flute_length = "1".into();
    f.stick_out = "1.5".into();
    f.feeds.rpm = "9000".into();
    f.feeds.feed = "90".into();
    f.plunge_feed = "20".into();
    let t = params(&f, &program);
    assert_eq!(t["id"], "tool-5");
    assert_eq!((t["number"].clone(), t["length_offset"].clone(), t["diameter_offset"].clone()), (json!(5), json!(5), json!(5)));
    assert_eq!(t["kind"], "flat_end_mill");
    assert!(close(&t["diameter"], 12.7) && close(&t["shaft_diameter"], 12.7), "{t}");
    assert!(close(&t["flute_length"], 25.4) && close(&t["body_length"], 38.1), "{t}");
    // The form asks only for the stick-out; a new tool's overall length is 0, not known.
    assert_eq!(t["overall_length"], json!(0.0));
    assert_eq!(t["tip_angle"], Value::Null);
    assert_eq!(t["coolant"], "flood");
    let p = &t["presets"][0];
    assert!(close(&p["spindle_rpm"], 9000.0));
    assert!(close(&p["cutting_feed"], 90.0 * 25.4) && close(&p["plunge_feed"], 20.0 * 25.4), "{p}");
    // Every value reads as a model tool.
    let tool: solidcraft_engine::doc::manufacture::model::Tool = match serde_json::from_value(t.clone()) {
        Ok(tool) => tool,
        Err(e) => panic!("{e}: {t}"),
    };
    assert!(solidcraft_cam_library::check_tool(0, &tool).is_empty(), "{:?}", solidcraft_cam_library::check_tool(0, &tool));
}

#[test]
fn a_ball_gets_half_its_diameter_and_a_drill_its_tip_angle() {
    let program = json!({"tools": []});
    let mut f = ToolForm::new(&inch_doc(), &program);
    f.diameter = "0.25".into();
    f.kind = KINDS.iter().position(|k| *k == ToolKind::BallEndMill).unwrap_or(0);
    assert!(close(&params(&f, &program)["corner_radius"], 3.175));
    f.kind = KINDS.iter().position(|k| *k == ToolKind::Drill).unwrap_or(0);
    f.tip_angle = "118 deg".into();
    let t = params(&f, &program);
    assert!(close(&t["tip_angle"], 118f64.to_radians()), "{t}");
    f.kind = KINDS.iter().position(|k| *k == ToolKind::Tap).unwrap_or(0);
    f.thread_pitch = "0.05".into();
    let t = params(&f, &program);
    assert!(close(&t["thread_pitch"], 1.27) && t["tip_angle"].is_null(), "{t}");
}

#[test]
fn a_new_tool_never_takes_an_id_in_use() {
    let program = json!({"tools": [{"id": "tool-3"}, {"id": "tool-3-2"}]});
    assert_eq!(new_id(&program, 3), "tool-3-3");
    assert_eq!(new_id(&program, 7), "tool-7");
}

#[test]
fn bad_or_missing_values_are_refused_with_the_field() {
    let program = json!({"tools": []});
    let mut f = ToolForm::new(&inch_doc(), &program);
    assert!(f.command(&inch_doc(), &program).is_err(), "no diameter");
    f.diameter = "0.5".into();
    f.number = "T1".into();
    assert!(f.command(&inch_doc(), &program).is_err(), "a number that isn't one");
    f.number = "1".into();
    assert!(f.command(&inch_doc(), &program).is_ok());
}

#[test]
fn an_edit_keeps_what_the_form_does_not_show() {
    let doc = inch_doc();
    let tool = json!({
        "id": "hub-guid-1", "number": 7, "length_offset": 7, "diameter_offset": 27,
        "kind": "bull_nose_end_mill", "description": "3/8 bull", "vendor": "Acme",
        "diameter": 9.525, "corner_radius": 0.762, "flute_length": 19.05, "shoulder_length": 25.4,
        "body_length": 31.75, "overall_length": 63.5, "shaft_diameter": 9.525, "flutes": 4,
        "coolant": "mist", "manual_tool_change": false,
        "holder": {"description": "ER32", "segments": [{"height": 20, "lower_diameter": 30, "upper_diameter": 40}]},
        "presets": [
            {"name": "Steel", "spindle_rpm": 4000.0, "cutting_feed": 609.6, "entry_feed": 609.6, "exit_feed": 609.6,
             "ramp_feed": 152.4, "plunge_feed": 152.4, "stepdown": 5.0, "coolant": "mist"},
            {"name": "Aluminium", "spindle_rpm": 10000.0, "cutting_feed": 2000.0, "entry_feed": 2000.0, "exit_feed": 2000.0,
             "ramp_feed": 500.0, "plunge_feed": 500.0, "coolant": "flood"}
        ],
        "extra": {"fusion-comment": "keep me"}
    });
    let program = json!({"tools": [tool.clone()]});
    let mut f = ToolForm::edit(&doc, &tool);
    assert_eq!((f.number.as_str(), f.feeds.rpm.as_str()), ("7", "4000"));
    assert_eq!(f.diameter, length_input::shown(&doc, 9.525));
    // A speed worked out from a surface speed shows whole, and is saved as it was unless typed over.
    let mut worked_out = tool.clone();
    worked_out["presets"][0]["spindle_rpm"] = json!(4201.690498);
    let mut g = ToolForm::edit(&doc, &worked_out);
    assert_eq!(g.feeds.rpm, "4202");
    assert_eq!(params(&g, &program)["presets"][0]["spindle_rpm"], json!(4201.690498));
    g.feeds.rpm = "4200".into();
    assert!(close(&params(&g, &program)["presets"][0]["spindle_rpm"], 4200.0));
    f.number = "8".into();
    f.feeds.rpm = "4500".into();
    // A new cutting feed changes only the cutting feed; a blank plunge box keeps the stored one.
    f.feeds.feed = "30".into();
    f.plunge_feed = String::new();
    let t = params(&f, &program);
    assert!(close(&t["presets"][0]["cutting_feed"], 762.0), "{t}");
    assert!(close(&t["presets"][0]["plunge_feed"], 152.4), "{t}");
    for (key, stored) in [("entry_feed", 609.6), ("exit_feed", 609.6), ("ramp_feed", 152.4)] {
        assert!(close(&t["presets"][0][key], stored), "{key}: {t}");
    }
    assert_eq!(t["id"], "hub-guid-1");
    assert_eq!((t["number"].clone(), t["length_offset"].clone(), t["diameter_offset"].clone()), (json!(8), json!(8), json!(27)));
    assert_eq!(t["vendor"], "Acme");
    assert_eq!(t["holder"], tool["holder"]);
    assert_eq!(t["extra"], tool["extra"]);
    assert!(close(&t["shoulder_length"], 25.4));
    assert!(close(&t["corner_radius"], 0.762), "{t}");
    assert!(close(&t["presets"][0]["spindle_rpm"], 4500.0));
    assert!(close(&t["presets"][0]["stepdown"], 5.0));
    assert_eq!(t["presets"][1], tool["presets"][1]);
    // Blank speed boxes on an edit leave the stored speed and feeds alone.
    f.feeds.rpm = String::new();
    f.feeds.feed = String::new();
    f.plunge_feed = "5".into();
    let t = params(&f, &program);
    assert!(close(&t["presets"][0]["spindle_rpm"], 4000.0), "{t}");
    assert!(close(&t["presets"][0]["cutting_feed"], 609.6), "{t}");
    assert!(close(&t["presets"][0]["plunge_feed"], 127.0), "{t}");
}

#[test]
fn a_tools_first_preset_needs_a_speed_and_a_cutting_feed() {
    let program = json!({"tools": []});
    let mut f = ToolForm::new(&inch_doc(), &program);
    f.diameter = "0.5".into();
    f.feeds.rpm = "8000".into();
    f.feeds.feed = String::new();
    assert!(f.command(&inch_doc(), &program).is_err(), "no cutting feed");
    f.feeds.rpm = String::new();
    f.feeds.feed = "40".into();
    assert!(f.command(&inch_doc(), &program).is_err(), "no speed");
    f.feeds.rpm = "8000".into();
    let t = params(&f, &program);
    let p = &t["presets"][0];
    assert!(close(&p["cutting_feed"], 1016.0) && close(&p["entry_feed"], 1016.0) && close(&p["ramp_feed"], 1016.0), "{t}");
    // No speeds at all: the tool is saved with no preset.
    f.feeds.rpm = String::new();
    f.feeds.feed = String::new();
    f.plunge_feed = String::new();
    assert_eq!(params(&f, &program)["presets"], json!([]));
}

#[test]
fn a_tip_angle_or_pitch_the_form_does_not_show_is_kept_until_the_kind_changes() {
    let doc = inch_doc();
    let tool = json!({
        "id": "engraver", "number": 30, "length_offset": 30, "diameter_offset": 30,
        "kind": "tapered_mill", "description": "60 deg engraver", "diameter": 3.175, "corner_radius": 0.0,
        "tip_angle": 1.0471975511965976, "thread_pitch": 1.0, "flute_length": 6.0, "shoulder_length": 6.0,
        "body_length": 20.0, "overall_length": 50.0, "shaft_diameter": 3.175, "flutes": 1, "coolant": "flood"
    });
    let program = json!({"tools": [tool.clone()]});
    let mut f = ToolForm::edit(&doc, &tool);
    f.description = "60 deg engraving point".into();
    let t = params(&f, &program);
    assert_eq!(t["tip_angle"], tool["tip_angle"], "{t}");
    assert_eq!(t["thread_pitch"], tool["thread_pitch"], "{t}");
    f.kind = KINDS.iter().position(|k| *k == ToolKind::FlatEndMill).unwrap();
    let t = params(&f, &program);
    assert_eq!((t["tip_angle"].clone(), t["thread_pitch"].clone()), (Value::Null, Value::Null), "{t}");
}

#[test]
fn tool_kinds_get_icons_by_their_cutting_end() {
    assert_eq!(kind_icon(ToolKind::Drill), "cam_tool_drill");
    assert_eq!(kind_icon(ToolKind::BallEndMill), "cam_tool_ball_end_mill");
    assert_eq!(kind_icon(ToolKind::Tap), "cam_tool_tap");
    assert_ne!(kind_icon(ToolKind::FlatEndMill), kind_icon(ToolKind::ChamferMill));
}

#[test]
fn a_chamfer_mills_tip_flat_and_centre_cutting_go_through_the_form() {
    let doc = inch_doc();
    let tool = json!({
        "id": "ch", "number": 12, "length_offset": 12, "diameter_offset": 12,
        "kind": "chamfer_mill", "description": "1/2 90 chamfer", "diameter": 12.7, "corner_radius": 0.0,
        "tip_angle": std::f64::consts::FRAC_PI_2, "tip_diameter": 0.508, "centre_cutting": false,
        "flute_length": 6.0, "shoulder_length": 6.0, "body_length": 30.0, "overall_length": 60.0,
        "shaft_diameter": 12.7, "flutes": 4, "coolant": "flood"
    });
    let program = json!({"tools": [tool.clone()]});
    let mut f = ToolForm::edit(&doc, &tool);
    assert_eq!(f.centre_cutting, 2);
    let t = params(&f, &program);
    assert!(close(&t["tip_diameter"], 0.508), "{t}");
    assert_eq!(t["centre_cutting"], json!(false));
    f.centre_cutting = 0;
    assert_eq!(params(&f, &program)["centre_cutting"], Value::Null);
    f.tip_diameter = "1".into();
    assert!(f.command(&doc, &program).is_err(), "a 1 inch flat on a 1/2 inch tool");
    // An end mill doesn't show the box, so the stored flat stays while the kind doesn't change.
    let mut mill = tool.clone();
    mill["kind"] = json!("flat_end_mill");
    let program = json!({"tools": [mill.clone()]});
    let f = ToolForm::edit(&doc, &mill);
    assert!(close(&params(&f, &program)["tip_diameter"], 0.508));
}

#[test]
fn an_edited_tool_keeps_its_overall_length_and_a_pointed_kind_drops_a_side_taper() {
    let doc = inch_doc();
    let tool = json!({
        "id": "tm", "number": 7, "length_offset": 7, "diameter_offset": 7,
        "kind": "tapered_mill", "description": "3 deg taper", "diameter": 6.0, "corner_radius": 0.0,
        "taper_angle": 0.05235987755982988, "flute_length": 20.0, "shoulder_length": 20.0, "body_length": 30.0,
        "overall_length": 75.0, "shaft_diameter": 6.0, "flutes": 2, "coolant": "flood"
    });
    let program = json!({"tools": [tool.clone()]});
    let mut f = ToolForm::edit(&doc, &tool);
    f.stick_out = "1.5".into();
    let t = params(&f, &program);
    assert!(close(&t["body_length"], 38.1) && close(&t["overall_length"], 75.0), "{t}");
    assert_eq!(t["taper_angle"], tool["taper_angle"], "{t}");
    // A stick-out past the stored overall length clears it to 0, not known.
    f.stick_out = "3.5".into();
    assert_eq!(params(&f, &program)["overall_length"], json!(0.0));
    f.stick_out = "1.5".into();
    f.kind = KINDS.iter().position(|k| *k == ToolKind::ChamferMill).unwrap();
    f.tip_angle = "90 deg".into();
    let t = params(&f, &program);
    assert_eq!(t["taper_angle"], Value::Null, "{t}");
}

#[test]
fn one_end_mill_choice_saves_flat_bull_nose_or_ball_by_its_corner_radius() {
    let doc = inch_doc();
    let program = json!({"tools": []});
    let mut f = ToolForm::new(&doc, &program);
    assert!(!KINDS.contains(&ToolKind::BullNoseEndMill));
    f.kind = KINDS.iter().position(|k| *k == ToolKind::FlatEndMill).unwrap();
    f.diameter = "0.5".into();
    for (radius, kind) in [("", "flat_end_mill"), ("0", "flat_end_mill"), ("0.03", "bull_nose_end_mill"), ("0.25", "ball_end_mill")] {
        f.corner_radius = radius.into();
        assert_eq!(params(&f, &program)["kind"], kind, "{radius}");
    }
    // A stored bull nose opens as the end mill choice and saves back as a bull nose.
    let bull = json!({
        "id": "b", "number": 3, "length_offset": 3, "diameter_offset": 3, "kind": "bull_nose_end_mill",
        "description": "1/2 .03R", "diameter": 12.7, "corner_radius": 0.762, "flute_length": 25.0,
        "shoulder_length": 25.0, "body_length": 38.0, "overall_length": 76.0, "shaft_diameter": 12.7,
        "flutes": 4, "coolant": "flood"
    });
    let f = ToolForm::edit(&doc, &bull);
    assert_eq!(KINDS[f.kind], ToolKind::FlatEndMill);
    assert_eq!(params(&f, &json!({"tools": [bull.clone()]}))["kind"], "bull_nose_end_mill");
}

#[test]
fn the_tool_list_starts_in_number_order_and_sorts_by_any_column() {
    use crate::ui_kit::Sort;
    let tool =
        |n: u32, kind: &str, d: f64, text: &str| json!({ "id": format!("t{n}"), "number": n, "kind": kind, "diameter": d, "description": text });
    let mut tools = vec![
        tool(12, "drill", 5.0, "DR #7"),
        tool(2, "flat_end_mill", 12.7, "EM 1/2"),
        tool(10, "ball_end_mill", 3.175, "BM 1/8"),
        tool(1, "flat_end_mill", 6.35, "EM 1/4"),
    ];
    let none = Default::default();
    let numbers = |tools: &[Value]| tools.iter().map(|t| t["number"].as_u64().unwrap_or(0)).collect::<Vec<_>>();
    sort_tools(&mut tools, ToolOrder::default(), &none);
    assert_eq!(numbers(&tools), [1, 2, 10, 12]);
    sort_tools(&mut tools, ToolOrder { column: ToolColumn::Number, sort: Sort::Descending }, &none);
    assert_eq!(numbers(&tools), [12, 10, 2, 1]);
    sort_tools(&mut tools, ToolOrder { column: ToolColumn::Diameter, sort: Sort::Ascending }, &none);
    assert_eq!(numbers(&tools), [10, 12, 1, 2]);
    sort_tools(&mut tools, ToolOrder { column: ToolColumn::Description, sort: Sort::Ascending }, &none);
    assert_eq!(numbers(&tools), [10, 12, 2, 1]);
    // The same type keeps tool number order inside it, either way.
    sort_tools(&mut tools, ToolOrder { column: ToolColumn::Kind, sort: Sort::Descending }, &none);
    let kinds: Vec<_> = tools.iter().map(|t| t["kind"].as_str().unwrap_or_default()).collect();
    let mut sorted = kinds.clone();
    sorted.dedup();
    assert_eq!(sorted.len(), 3, "{kinds:?}");
    let em: Vec<_> = tools.iter().filter(|t| t["kind"] == "flat_end_mill").map(|t| t["number"].as_u64().unwrap_or(0)).collect();
    assert_eq!(em, [1, 2]);
    // Clicking a sorted column a third time is back to number order.
    sort_tools(&mut tools, ToolOrder { column: ToolColumn::Diameter, sort: Sort::Listed }, &none);
    assert_eq!(numbers(&tools), [1, 2, 10, 12]);
    // Sorting by how many operations use each tool.
    let op = |name: &str, tool: Value| json!({"name": name, "tool": tool});
    let program = json!({"setups": [
        {"operations": [op("BM Parallel", json!("t10")), op("EM Face", json!("t2"))]},
        {"operations": [op("BM Contour", json!("t10")), op("M00", json!(null))]},
    ]});
    let used = uses(&program);
    assert_eq!(used.get("t10"), Some(&vec!["BM Parallel".to_string(), "BM Contour".to_string()]), "every setup's operations count");
    sort_tools(&mut tools, ToolOrder { column: ToolColumn::Uses, sort: Sort::Descending }, &used);
    assert_eq!(numbers(&tools), [10, 2, 1, 12]);
}

#[test]
fn the_operation_form_lists_job_tools_first_then_the_library() {
    let tool = |id: &str, n: u32| json!({ "id": id, "number": n, "kind": "drill", "diameter": 5.0, "description": id });
    let job = [tool("b", 4), tool("a", 1)];
    let library = [tool("z", 3), tool("a", 1), tool("y", 2)];
    let choices = job_then_library(&job, &library);
    let order: Vec<(&str, bool)> = choices.iter().map(|c| (c.tool["id"].as_str().unwrap_or_default(), c.in_job)).collect();
    assert_eq!(order, [("a", true), ("b", true), ("y", false), ("z", false)]);
    let program = json!({ "tools": job });
    assert_eq!(free_number(&program, 2), 2);
    assert_eq!(free_number(&program, 4), 5);
    assert_eq!(free_number(&program, 1), 2);
    assert_eq!(free_number(&json!({}), 7), 7);
}

#[test]
fn a_double_clicked_tool_in_the_tree_opens_its_own_form_in_the_tools_panel() {
    let mut app = crate::SolveApp::new(solidcraft_engine::Session::default(), crate::Services::default());
    let program = app.run("cam.program", json!({})).unwrap()["program"].clone();
    let mut f = ToolForm::new(&app.session.doc, &program);
    f.diameter = "10".into();
    f.flute_length = "20".into();
    let (id, p) = f.command(&app.session.doc, &program).unwrap();
    app.run(id, p).unwrap();
    let program = app.run("cam.program", json!({})).unwrap()["program"].clone();
    let tool = program["tools"][0].clone();
    let tool_id = tool["id"].as_str().unwrap().to_string();
    edit(&mut app, &tool);
    let w = app.manufacture_tools.as_ref().unwrap();
    assert!(w.open, "the Tools panel opens");
    assert_eq!(w.pick.as_deref(), Some(tool_id.as_str()));
    assert_eq!(w.form.as_ref().and_then(|f| f.editing.as_deref()), Some(tool_id.as_str()), "its form edits that tool");

    // A second tool: an untouched form switches to it; one with typing stays, and says why.
    let mut g = ToolForm::new(&app.session.doc, &program);
    g.diameter = "6".into();
    g.flute_length = "12".into();
    let (id, p) = g.command(&app.session.doc, &program).unwrap();
    app.run(id, p).unwrap();
    let program = app.run("cam.program", json!({})).unwrap()["program"].clone();
    let other = program["tools"].as_array().unwrap().iter().find(|t| t["id"] != tool_id.as_str()).unwrap().clone();
    let other_id = other["id"].as_str().unwrap().to_string();
    edit(&mut app, &other);
    let editing = |app: &crate::SolveApp| app.manufacture_tools.as_ref().and_then(|w| w.form.as_ref()).and_then(|f| f.editing.clone());
    assert_eq!(editing(&app).as_deref(), Some(other_id.as_str()), "nothing typed: it switches");
    if let Some(f) = app.manufacture_tools.as_mut().and_then(|w| w.form.as_mut()) {
        f.description = "typed, not saved".into();
    }
    edit(&mut app, &tool);
    let w = app.manufacture_tools.as_ref().unwrap();
    assert_eq!(editing(&app).as_deref(), Some(other_id.as_str()), "typing is never thrown away");
    assert_eq!(w.form.as_ref().map(|f| f.description.as_str()), Some("typed, not saved"));
    assert_eq!(w.error.as_deref(), Some(tr!("ui.cam_tool_edit_unsaved").as_ref()));
    // The same tool again keeps its form as typed.
    edit(&mut app, &other);
    assert_eq!(app.manufacture_tools.as_ref().and_then(|w| w.form.as_ref()).map(|f| f.description.as_str()), Some("typed, not saved"));
}

#[test]
fn a_linked_tool_says_what_differs_and_which_way_it_can_go() {
    let entry = |status: &str, job: Value, master: Value, conflict: Value| json!({"tool": "t", "library": "VF-2SS", "status": status, "job": job, "master_changed": master, "conflict": conflict});
    let same = entry("same", json!([]), json!([]), json!([]));
    assert_eq!(drift_mark(&same), None);
    assert_eq!(drift_lines(&same), (vec![], false, false));
    let here = entry("job_changed", json!(["body_length"]), json!([]), json!([]));
    let (lines, take, send) = drift_lines(&here);
    assert_eq!((lines.len(), take, send), (1, false, true));
    assert!(lines[0].contains("VF-2SS") && lines[0].contains(&setting_label("body_length")), "{lines:?}");
    let both = entry("both_changed", json!(["coolant"]), json!(["presets"]), json!([]));
    assert!(drift_lines(&both).1);
    assert!(drift_lines(&both).2);
    let clash = entry("conflict", json!(["coolant"]), json!([]), json!(["flutes"]));
    let (lines, take, send) = drift_lines(&clash);
    assert_eq!((lines.len(), take, send), (2, true, false), "a clash can be taken, never sent");
    assert_eq!(drift_mark(&clash).map(|(_, warn)| warn), Some(false), "a clash is the user's pick, not a warning");
    let gone = entry("master_gone", json!(["coolant"]), json!([]), json!([]));
    assert!(!drift_lines(&gone).1);
    assert!(!drift_lines(&gone).2);
    assert_eq!(drift_mark(&gone).map(|(_, warn)| warn), Some(true), "a missing library copy is a warning");
    let unread = json!({"tool": "t", "library": "VF-2SS", "status": "unread", "reason": "newer format"});
    assert_eq!(drift_mark(&unread).map(|(_, warn)| warn), Some(true));
    assert_eq!(drift_lines(&unread).0.len(), 1);
    assert_eq!(setting_label("shoulder_length"), "shoulder length");
}

/// The panel docks right of the view like the Browser and History, so its edge drags, and closing
/// it keeps what it was showing.
#[test]
fn the_tools_dock_in_a_panel_that_resizes() {
    let mut h = crate::scenario::Harness::new();
    h.app.home.open = false;
    let placed = |h: &crate::scenario::Harness| {
        let frame = h.app.universal_panel_frame()?;
        let section = frame.layout.sections.iter().find(|s| s.instance.0 == "manufacture-tools")?;
        Some((section.zone, crate::panel_runtime::egui_rect(section.outer)))
    };
    assert!(placed(&h).is_none());
    // The ribbon's Tools button.
    h.app.start("cam.tools.library");
    h.frames(30);
    let (zone, before) = placed(&h).expect("the panel is docked");
    assert_eq!(zone, solidcraft_engine::panels::Zone::Right);
    assert!(before.width() >= 440.0, "wide enough for a tool's name, sizes and uses: {before:?}");
    for width in [620.0, 320.0] {
        let size =
            json!({"target": {"type": "instance", "id": "manufacture-tools"}, "size": {"width": width, "height": 400}, "thickness_only": true});
        h.app.run_panel_command("panel.resize", &size).unwrap();
        h.frames(30);
        let (_, now) = placed(&h).expect("still docked");
        assert!((now.width() - width as f32).abs() < 2.0, "asked {width}, got {now:?}");
    }
    let narrower = json!({"target": {"type": "instance", "id": "manufacture-tools"}, "size": {"width": 300, "height": 400}, "thickness_only": true});
    assert!(h.app.run_panel_command("panel.resize", &narrower).is_err(), "never so narrow that the buttons and diameters are cut off");
    if let Some(w) = h.app.manufacture_tools.as_mut() {
        w.filter = list::Filter::Holes;
    }
    super::close(&mut h.app);
    h.frames(30);
    assert!(placed(&h).is_none() && !panel_open(&h.app));
    let read = |h: &crate::scenario::Harness| h.app.manufacture_tools.as_ref().is_some_and(|w| w.drift.is_some());
    assert!(read(&h));
    open(&mut h.app);
    assert!(!read(&h), "the libraries are read again when the panel comes back");
    for _ in 0..500 {
        h.frames(1);
        if read(&h) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    open(&mut h.app);
    assert!(read(&h), "and not again while it stays open");
    assert_eq!(h.app.manufacture_tools.as_ref().map(|w| w.filter), Some(list::Filter::Holes));
}

/// The job's tools are compared with their libraries on a thread: a frame goes on without the
/// answer (a shared drive may not give one), only one check runs, and one asked for again while
/// it runs is not taken from the old answer.
#[test]
fn the_panel_never_waits_for_the_library_check() {
    let mut h = crate::scenario::Harness::new();
    h.app.home.open = false;
    let ctx = egui::Context::default();
    let mut w = ToolsWindow::new(&h.app);
    // A drive that doesn't answer: the check started and nothing came back.
    let stuck = std::sync::Arc::new(std::sync::OnceLock::new());
    let folder = h.app.preferences.cam_tool_library.trim().to_string();
    w.drift_wait = Some(DriftWait { key: 1, folder: folder.clone(), slot: std::sync::Arc::clone(&stuck), again: false });
    for _ in 0..5 {
        read_drift(&h.app, &ctx, &mut w);
    }
    assert!(w.drift.is_none());
    assert!(w.drift_wait.as_ref().is_some_and(|d| std::sync::Arc::ptr_eq(&d.slot, &stuck)), "no second check behind a stuck one");
    // It answers for tools that have changed since: the answer is dropped and a new check starts.
    stuck.set(DriftRead { libraries: vec!["old".into()], ..Default::default() }).unwrap();
    let settle = |app: &crate::SolveApp, w: &mut ToolsWindow| {
        for _ in 0..500 {
            read_drift(app, &ctx, w);
            if w.drift.is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        w.drift.as_ref().map(|(key, _)| *key)
    };
    let key = settle(&h.app, &mut w).expect("a new check answered");
    assert!(w.libraries.is_empty() && w.drift_wait.is_none());
    // The right tools, but a library was written meanwhile: read again.
    let slot = std::sync::Arc::new(std::sync::OnceLock::new());
    slot.set(DriftRead { libraries: vec!["old".into()], ..Default::default() }).unwrap();
    w.drift_wait = Some(DriftWait { key, folder: folder.clone(), slot, again: false });
    w.check_libraries();
    assert_eq!(settle(&h.app, &mut w), Some(key));
    assert!(w.libraries.is_empty(), "not the answer from before the write");
    // Another folder is picked while a check is stuck on the first one's drive: its own check runs.
    w.drift = None;
    w.drift_wait = Some(DriftWait { key, folder: folder + "-gone", slot: std::sync::Arc::default(), again: false });
    assert_eq!(settle(&h.app, &mut w), Some(key));
}

/// The ribbon's Tools button lands on the library, with the job's own tools above it, and doesn't
/// take away a tool being typed or the ticks already made.
#[test]
fn the_tools_button_opens_on_the_library_with_the_jobs_tools_above() {
    let dir = std::env::temp_dir().join(format!("solidcraft-tools-button-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let tool = |id: &str, n: u32| {
        json!({
            "id": id, "number": n, "length_offset": n, "diameter_offset": n, "kind": "flat_end_mill", "description": id,
            "diameter": 12.7, "corner_radius": 0.0, "flute_length": 25.4, "shoulder_length": 25.4, "body_length": 38.1,
            "overall_length": 0.0, "shaft_diameter": 12.7, "flutes": 3, "coolant": "flood"
        })
    };
    let file =
        json!({"format": "solidcraft-tool-library/1", "name": "500", "source": null, "tools": [tool("five", 5), tool("other", 5), tool("zero", 0)]});
    std::fs::write(dir.join("500.json"), file.to_string()).unwrap();
    std::fs::write(dir.join("manifest.json"), r#"{"format": "solidcraft-tool-library/1", "libraries": []}"#).unwrap();
    std::fs::write(dir.join("shop-feeds.json"), "{}").unwrap();

    let mut h = crate::scenario::Harness::new();
    h.app.home.open = false;
    h.app.preferences.cam_tool_library = dir.to_string_lossy().to_string();
    h.app.run("cam.tools.add", json!({"tools": [tool("job", 3)]})).unwrap();
    let picker =
        |h: &crate::scenario::Harness| h.app.manufacture_tools.as_ref().and_then(|w| w.picker.as_ref()).map(|p| (p.tools.len(), p.ticked.len()));
    let settle = |h: &mut crate::scenario::Harness| {
        for _ in 0..500 {
            h.frames(1);
            if h.app.manufacture_tools.as_ref().and_then(|w| w.picker.as_ref()).is_none_or(|p| !p.reading()) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        h.frames(20);
    };
    h.app.start("cam.tools.library");
    settle(&mut h);
    assert_eq!(picker(&h), Some((3, 0)), "the library's tools, with no other button pressed");
    // Tools that share a T number, or have T0, are read: nothing says they are missing, and the
    // shop's other files in the folder are not named as unreadable.
    let p = h.app.manufacture_tools.as_ref().and_then(|w| w.picker.as_ref()).unwrap();
    assert_eq!((p.problems, p.error.clone(), p.libraries.clone()), (0, None, vec!["500".to_string()]));

    // A press on the job's own tool goes to it in the full list; the ticks wait for the way back.
    if let Some(p) = h.app.manufacture_tools.as_mut().and_then(|w| w.picker.as_mut()) {
        p.tick(&[], 0, true);
    }
    h.frames(3);
    let at = solidcraft_ui_registry::rect_of("dialog:table:cam_tools_strip:job").expect("the job's tool is above the library");
    h.step(&json!({"click": [at.center().x, at.center().y]})).unwrap();
    h.frames(3);
    assert_eq!(h.app.manufacture_tools.as_ref().and_then(|w| w.pick.clone()).as_deref(), Some("job"));
    assert_eq!(picker(&h), None);
    h.app.start("cam.tools.library");
    h.frames(1);
    assert_eq!(picker(&h), Some((3, 1)), "what was read and ticked shows at once");
    settle(&mut h);
    assert_eq!(picker(&h), Some((3, 1)), "and stays when the libraries are read again");

    // A tool form with nothing typed gives way; one being typed stays and says why.
    let program = h.app.session.execute("cam.program", &json!({})).unwrap()["program"].clone();
    let form = ToolForm::new(&h.app.session.doc, &program);
    let put = |h: &mut crate::scenario::Harness, f: ToolForm| {
        if let Some(w) = h.app.manufacture_tools.as_mut() {
            (w.picker, w.form) = (None, Some(Box::new(f)));
        }
    };
    put(&mut h, form.clone());
    open_library(&mut h.app);
    assert!(h.app.manufacture_tools.as_ref().is_some_and(|w| w.form.is_none() && w.error.is_none()));
    settle(&mut h);
    let mut typed = form;
    typed.diameter = "0.4".into();
    put(&mut h, typed);
    open_library(&mut h.app);
    h.frames(3);
    assert!(h.app.manufacture_tools.as_ref().is_some_and(|w| w.form.is_some() && w.picker.is_none() && w.error.is_some()));
    let _ = std::fs::remove_dir_all(&dir);
}

/// The pilot part's tool list, 2026-12-25: the shop's long tool names were cut to a few letters
/// beside columns that could wait. The other columns give way to the names; short ones keep them.
#[test]
fn long_tool_names_take_the_room_of_the_columns_after_the_diameter() {
    for (name, uses) in [("EM 1/2", true), ("EM 1/2 3FL 1.25 LOC STUB R.030 ALUMINUM", false)] {
        let mut h = crate::scenario::Harness::new();
        h.app.home.open = false;
        let tool = json!({
            "id": "em", "number": 3, "length_offset": 3, "diameter_offset": 3, "kind": "flat_end_mill",
            "description": name, "diameter": 12.7, "corner_radius": 0.0, "flute_length": 25.4,
            "shoulder_length": 25.4, "body_length": 38.1, "overall_length": 0.0, "shaft_diameter": 12.7,
            "flutes": 3, "coolant": "flood"
        });
        h.app.run("cam.tools.add", json!({"tools": [tool]})).unwrap();
        open(&mut h.app);
        h.frames(30);
        let shown = |column: &str| solidcraft_ui_registry::handle_at(&format!("cam:tools:sort:{column}")).is_some();
        assert!(shown("Description") && shown("Diameter"), "{name}");
        assert_eq!(shown("Uses"), uses, "{name}");
    }
}

/// The list, an open line, the form and the picker all draw at every width without a panic, and a
/// line opens on a click.
#[test]
fn a_tools_line_opens_on_a_click_and_a_narrow_panel_keeps_its_name() {
    let mut h = crate::scenario::Harness::new();
    h.app.home.open = false;
    let tool = json!({
        "id": "em", "number": 3, "length_offset": 3, "diameter_offset": 3, "kind": "flat_end_mill",
        "description": "EM 1/2", "diameter": 12.7, "corner_radius": 0.0, "flute_length": 25.4,
        "shoulder_length": 25.4, "body_length": 38.1, "overall_length": 0.0, "shaft_diameter": 12.7,
        "flutes": 3, "coolant": "flood"
    });
    h.app.run("cam.tools.add", json!({"tools": [tool]})).unwrap();
    open(&mut h.app);
    h.frames(30);
    let at = solidcraft_ui_registry::rect_of("dialog:table:cam_tools:em").expect("one line for the tool");
    h.step(&json!({"click": [at.center().x, at.center().y]})).unwrap();
    h.frames(3);
    assert_eq!(h.app.manufacture_tools.as_ref().and_then(|w| w.pick.clone()).as_deref(), Some("em"));
    assert_eq!(list::columns_for(200.0), [ToolColumn::Number, ToolColumn::Description, ToolColumn::Diameter]);
    assert!(list::columns_for(900.0).contains(&ToolColumn::Holder));
}

#[test]
fn the_lists_filters_and_find_box_narrow_it() {
    use list::{Filter, finds};
    assert!(Filter::Mills.has(ToolKind::BallEndMill, 1, false) && !Filter::Mills.has(ToolKind::Tap, 1, false));
    assert!(Filter::Holes.has(ToolKind::Tap, 1, false) && !Filter::Holes.has(ToolKind::FaceMill, 1, false));
    assert!(!Filter::Mills.has(ToolKind::Probe, 1, false) && !Filter::Holes.has(ToolKind::Probe, 1, false));
    assert!(Filter::NotUsed.has(ToolKind::Drill, 0, false) && !Filter::NotUsed.has(ToolKind::Drill, 2, false));
    assert!(Filter::Differs.has(ToolKind::Drill, 0, true) && !Filter::Differs.has(ToolKind::Drill, 0, false));
    let doc = inch_doc();
    let t = json!({"number": 12, "description": "EM 1/2 (LN 4F)", "kind": "flat_end_mill", "diameter": 12.7});
    for hit in ["", "em 1/2", "T12", "end mill 4f", ".5", "0.5"] {
        assert!(finds(&doc, &t, hit), "{hit}");
    }
    assert!(!finds(&doc, &t, "drill"));
}

#[test]
fn a_copied_tool_is_a_new_one_with_the_same_sizes_and_no_library() {
    let doc = inch_doc();
    let tool = json!({
        "id": "em", "number": 3, "length_offset": 3, "diameter_offset": 3, "kind": "flat_end_mill",
        "description": "EM 1/2", "diameter": 12.7, "corner_radius": 0.0, "flute_length": 25.4, "shoulder_length": 25.4,
        "body_length": 38.1, "overall_length": 0.0, "shaft_diameter": 12.7, "flutes": 3, "coolant": "flood",
        "source": {"library": "VF-2SS", "tool": "em"},
        "presets": [{"name": "Default", "spindle_rpm": 8000.0, "cutting_feed": 1828.8, "plunge_feed": 254.0}]
    });
    let program = json!({"tools": [tool.clone()]});
    let t = params(&ToolForm::copy_of(&doc, &program, &tool), &program);
    assert_ne!(t["id"], tool["id"]);
    assert_eq!((t["number"].clone(), t["length_offset"].clone()), (json!(4), json!(4)));
    assert!(t.get("source").is_none(), "{t}");
    assert!(close(&t["diameter"], 12.7) && close(&t["presets"][0]["spindle_rpm"], 8000.0), "{t}");
    let (speed, feed) = list::speeds(&doc, &tool);
    // 8000 rpm on a 1/2 in tool is 1047.2 SFM; 72 ipm over 3 flutes is 0.003 in a tooth.
    assert!(speed.contains("8000") && speed.contains("1047.2"), "{speed}");
    assert!(feed.contains("72") && feed.contains("0.003"), "{feed}");
}

/// The T number typed on the tool form: H and D that were the old T go with it, one set apart stays
/// and is marked with its number, and one click brings both to the T number.
#[test]
fn a_t_number_typed_on_the_tool_form_takes_h_and_d_with_it() {
    use crate::manufacture_tool_offsets::apart;
    let numbers = |t: &Value| [t["number"].clone(), t["length_offset"].clone(), t["diameter_offset"].clone()];
    let form = |h: u32, d: u32| {
        let tool = json!({
            "id": "t", "number": 5, "length_offset": h, "diameter_offset": d, "kind": "flat_end_mill", "diameter": 12.7,
            "flute_length": 25.4, "body_length": 38.1, "shaft_diameter": 12.7, "coolant": "flood"
        });
        let mut f = ToolForm::edit(&inch_doc(), &tool);
        f.number = "9".into();
        f
    };
    let program = json!({"tools": []});
    let t = params(&form(5, 5), &program);
    assert_eq!((numbers(&t), apart(&t)), ([json!(9), json!(9), json!(9)], None));

    let mut f = form(5, 55);
    assert_eq!(apart(&f.offsets(9)).as_deref(), Some("D55"), "the form marks what Save will write");
    let t = params(&f, &program);
    assert_eq!((numbers(&t), apart(&t).as_deref()), ([json!(9), json!(9), json!(55)], Some("D55")));
    f.offsets_follow();
    let t = params(&f, &program);
    assert_eq!((numbers(&t), apart(&t)), ([json!(9), json!(9), json!(9)], None));
}

#[test]
fn offsets_that_are_not_the_t_number_are_named_with_both_numbers() {
    use crate::manufacture_tool_offsets::{apart, follow, words};
    let t = |h: u32, d: u32| json!({"number": 9, "length_offset": h, "diameter_offset": d});
    assert_eq!((apart(&t(9, 9)), words(&t(9, 9))), (None, None));
    assert_eq!(apart(&t(5, 5)).as_deref(), Some("H5 D5"));
    assert_eq!(apart(&t(9, 59)).as_deref(), Some("D59"));
    let said = words(&t(5, 9)).unwrap();
    assert!(said.contains("T9") && said.contains("H5"), "{said}");
    let mut fixed = t(5, 59);
    follow(&mut fixed);
    assert_eq!(fixed, t(9, 9));
}

/// An imported tool keeps the file's T, H and D as they are: one set apart is not changed silently.
#[test]
fn an_imported_tool_library_keeps_each_tools_offsets() {
    let mut app = crate::SolveApp::new(solidcraft_engine::Session::default(), crate::Services::default());
    let program = json!({"tools": []});
    let tools: Vec<Value> = [(5, 5), (6, 66)]
        .iter()
        .map(|(n, h)| {
            let mut f = ToolForm::new(&inch_doc(), &program);
            (f.number, f.diameter, f.flute_length, f.stick_out) = (n.to_string(), "0.5".into(), "1".into(), "1.5".into());
            let mut t = params(&f, &program);
            t["length_offset"] = json!(h);
            t
        })
        .collect();
    let path = std::env::temp_dir().join(format!("millmold-import-offsets-{}.json", std::process::id()));
    std::fs::write(&path, json!({"name": "Shop", "source": null, "tools": tools}).to_string()).unwrap();
    app.run("cam.tools.import", json!({"path": path.to_string_lossy()})).unwrap();
    let _ = std::fs::remove_file(&path);
    let program = app.run("cam.program", json!({})).unwrap()["program"].clone();
    let marks: Vec<_> = program["tools"].as_array().unwrap().iter().map(crate::manufacture_tool_offsets::apart).collect();
    assert_eq!(marks, [None, Some("H66".to_string())]);
}

/// The mark stays inside a narrow panel, on one line, whatever the tool's name is as long as.
#[test]
fn the_offsets_mark_is_never_cut_off_by_the_tools_name() {
    let ctx = egui::Context::default();
    let tool = json!({"number": 2, "length_offset": 5, "diameter_offset": 5});
    for (width, name) in [(170.0, "T2 EM .5"), (170.0, "T2 EM .5 R.03 a much longer name than fits"), (400.0, "T2 EM .5")] {
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 200.0));
        let mut seen = (None, 0.0);
        let input = egui::RawInput { screen_rect: Some(screen), ..Default::default() };
        let mut out = ctx.run_ui(input, |ui| {
            let row = ui.horizontal(|ui| {
                crate::manufacture_tool_offsets::marked(ui, &tool, |ui| {
                    ui_kit::text(ui, name, ui_kit::Text::Cell);
                })
            });
            seen = (row.inner.map(|mark| (mark, ui.max_rect().right())), row.response.rect.height());
        });
        out.textures_delta.clear();
        let (Some((mark, right)), height) = seen else { panic!("no mark for {name}") };
        assert!(mark.right() <= right + 0.5 && mark.width() > 20.0, "{name}: {mark:?} in {right}");
        assert!(height < ui_kit::row_height() * 1.5, "{name}: {height}");
    }
}

/// The form shows a feed rounded (36.66666699 in/min for a third of 110), which is not a change.
#[test]
fn saving_a_tool_as_it_was_changes_none_of_its_numbers() {
    let tool = json!({
        "id": "t", "number": 2, "length_offset": 2, "diameter_offset": 2, "kind": "flat_end_mill", "description": "EM", "diameter": 12.7 / 3.0,
        "corner_radius": 0.0, "flute_length": 100.0 / 7.0, "body_length": 40.64, "shaft_diameter": 12.7, "flutes": 3, "coolant": "flood",
        "presets": [{"name": "6061", "spindle_rpm": 9000.0, "cutting_feed": 2794.0, "entry_feed": 2794.0, "exit_feed": 2794.0,
            "ramp_feed": 1397.0, "plunge_feed": 2794.0 / 3.0, "coolant": "flood"}]
    });
    let program = json!({"tools": [tool.clone()]});
    let mut f = ToolForm::edit(&inch_doc(), &tool);
    let t = params(&f, &program);
    for key in ["diameter", "flute_length", "body_length", "presets"] {
        assert_eq!(t[key], tool[key], "{key}");
    }
    f.plunge_feed = "36.6".into();
    assert!(close(&params(&f, &program)["presets"][0]["plunge_feed"], 36.6 * 25.4), "a typed feed is kept as typed");
}
