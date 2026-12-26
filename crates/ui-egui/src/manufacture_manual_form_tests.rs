//! The Manual NC form (plan "Manual NC finish"): nothing starts blank, a new entry lands right
//! after the picked operation, each action saves as `cam.operation.create` takes it and reads
//! back, and the ribbon and the menus open it. Lengths in an inch document (George, 2026-12-20).

use serde_json::{Value, json};

use super::*;
use crate::scenario::Harness;

fn inch_doc() -> Document {
    // The names are read from the app's words, whichever test runs first.
    crate::i18n::install();
    Document { units: "in".into(), ..Default::default() }
}

/// A program with one setup: a face on T3, a drill on T7, then a contour on T3.
fn program() -> Value {
    json!({
        "tools": [
            {"id": "em", "number": 3, "description": "1/2 EM"},
            {"id": "drill", "number": 7, "description": "#7 DRILL"}
        ],
        "setups": [{"id": "s1", "operations": [
            {"id": "face", "name": "Face", "tool": "em", "kind": {"strategy": "face"}},
            {"id": "drill", "name": "Drill", "tool": "drill", "kind": {"strategy": "drill"}},
            {"id": "contour", "name": "Contour", "tool": "em", "kind": {"strategy": "contour2d"}}
        ]}]
    })
}

#[test]
fn a_new_entry_has_no_blank_box_and_lands_after_the_picked_operation() {
    let doc = inch_doc();
    let p = program();
    let f = ManualForm::new(&doc, &p, "s1", Some("drill"));
    assert_eq!(f.choice, ManualChoice::OptionalStop);
    assert_eq!(f.before.as_deref(), Some("contour"), "right after the drill");
    assert_eq!(f.name, tr!("ui.cam.manual.optional_stop"));
    assert_eq!(f.stop_note, DEFAULT_NOTE);
    assert_eq!(f.comment, DEFAULT_NOTE);
    assert_eq!(f.seconds, DEFAULT_SECONDS);
    assert_eq!(f.lines, DEFAULT_LINES);
    assert_eq!(f.tool, None);
    assert_eq!(f.tolerance, "0.01 in", "0.010 in shown in the document's unit");
    // After the last operation, or with nothing picked: at the end.
    assert_eq!(ManualForm::new(&doc, &p, "s1", Some("contour")).before, None);
    assert_eq!(ManualForm::new(&doc, &p, "s1", None).before, None);
    let (cmd, params) = f.save(&doc).unwrap();
    assert_eq!(cmd, "cam.operation.create");
    assert_eq!(params["before"], json!("contour"));
    assert_eq!(params["kind"], json!({"kind": "three_axis", "strategy": "manual_nc", "action": "optional_stop"}));
}

#[test]
fn each_action_saves_as_the_contract_has_it() {
    let doc = inch_doc();
    let p = program();
    let mut f = ManualForm::new(&doc, &p, "s1", Some("drill"));
    let kind = |f: &ManualForm| f.kind(&doc).unwrap();
    f.choice = ManualChoice::Stop;
    assert_eq!(kind(&f)["text"], json!("CHECK PART"));
    assert_eq!(f.default_name(&p), "Stop: CHECK PART");
    f.choice = ManualChoice::Dwell;
    f.seconds = "1.5".into();
    assert_eq!(kind(&f)["seconds"], json!(1.5));
    f.seconds = "soon".into();
    assert!(f.kind(&doc).is_err(), "a wait that is not a number is said, not saved");
    f.choice = ManualChoice::Comment;
    f.comment = "check jaws".into();
    assert_eq!(kind(&f)["action"], json!("comment"));
    assert_eq!(f.default_name(&p), "Note: CHECK JAWS");
    f.choice = ManualChoice::Typed;
    f.lines = " M50 \n\nG04 P1.\n".into();
    assert_eq!(kind(&f)["lines"], json!(["M50", "G04 P1."]), "blank lines left out, each line trimmed");
    assert_eq!(f.default_name(&p), "Typed lines (2)");
    f.choice = ManualChoice::BreakCheck;
    f.tolerance = "0.010".into();
    let k = kind(&f);
    assert_eq!(k["action"], json!("break_check"));
    assert_eq!(k["tool"], Value::Null, "the tool before it, found when the toolpath is made");
    assert!((k["tolerance"].as_f64().unwrap() - 0.254).abs() < 1e-9, "{k}");
    // Right after the drill: it checks the drill, and the name says so.
    assert_eq!(f.default_name(&p), "Break check T7");
    f.tool = Some("em".into());
    assert_eq!(kind(&f)["tool"], json!("em"));
    assert_eq!(f.default_name(&p), "Break check T3");
    // First in the setup, with no tool picked: nothing before it to check.
    let mut first = ManualForm::new(&doc, &p, "s1", None);
    first.before = Some("face".into());
    first.choice = ManualChoice::BreakCheck;
    assert_eq!(first.checked_tool(&p), None);
    assert_eq!(first.default_name(&p), tr!("ui.cam.manual.break_check"));
}

/// George, 2026-12-22: a tool break check is offered only where the machine has a tool setter. One
/// already saved stays, and the form says why Post leaves it out.
#[test]
fn a_break_check_is_offered_only_where_the_machine_has_a_tool_setter() {
    let doc = inch_doc();
    let mut p = program();
    p["setups"][0]["machine"] = json!("mill");
    for (machine, offered) in
        [(json!({"id": "mill", "tool_setter": true}), true), (json!({"id": "mill"}), true), (json!({"id": "mill", "tool_setter": false}), false)]
    {
        p["machines"] = json!([machine]);
        let mut f = ManualForm::new(&doc, &p, "s1", Some("drill"));
        assert_eq!(f.choices(&p).contains(&ManualChoice::BreakCheck), offered, "{machine}");
        f.choice = ManualChoice::BreakCheck;
        assert!(f.choices(&p).contains(&ManualChoice::BreakCheck), "a saved one stays listed");
        assert_eq!(f.left_out_why(&p).is_some(), !offered, "{machine}");
    }
}

#[test]
fn a_saved_entry_reads_back_into_its_form() {
    let doc = inch_doc();
    let mut p = program();
    let ops = p["setups"][0]["operations"].as_array_mut().unwrap();
    ops.push(json!({"id": "m1", "name": "Break check T3", "tool": "", "kind": {"kind": "three_axis", "strategy": "manual_nc", "action": "break_check", "tolerance": 0.508}}));
    ops.push(json!({"id": "m2", "name": "Load jaws", "tool": "", "kind": {"kind": "three_axis", "strategy": "manual_nc", "action": "stop", "text": "load jaws"}}));
    let f = ManualForm::edit(&doc, &p, "m1").unwrap();
    assert_eq!((f.choice, f.tool.as_deref(), f.tolerance.as_str()), (ManualChoice::BreakCheck, None, "0.02 in"));
    assert!(!f.name_typed, "the name still follows the action");
    let (cmd, params) = f.save(&doc).unwrap();
    assert_eq!(cmd, "cam.operation.update");
    assert_eq!(params["operation"], json!("m1"));
    let g = ManualForm::edit(&doc, &p, "m2").unwrap();
    assert_eq!((g.choice, g.stop_note.as_str(), g.name.as_str()), (ManualChoice::Stop, "load jaws", "Load jaws"));
    assert!(g.name_typed, "a typed name is kept");
    assert!(ManualForm::edit(&doc, &p, "face").is_none(), "a cutting operation keeps its own form");
}

#[test]
fn the_ribbon_and_the_right_click_menus_open_the_manual_nc_form_and_it_saves() {
    let mut h = Harness::new();
    h.app.home.open = false;
    h.app.run("solid.box", json!({"length": 40, "width": 30, "height": 20})).unwrap();
    h.app.run("cam.setup.create", json!({})).unwrap();
    // No tool is needed for a Manual NC entry.
    h.app.start("cam.operation.manual_nc");
    h.frames(1);
    let w = h.app.manufacture.as_ref().unwrap();
    let Some(crate::manufacture_window::Form::Manual(f)) = w.form.clone() else { panic!("the Manual NC form opens: {:?}", w.error) };
    let (cmd, params) = f.save(&h.app.session.doc).unwrap();
    h.app.run(cmd, params).unwrap();
    let p = h.app.run("cam.program", json!({})).unwrap();
    let op = &p["program"]["setups"][0]["operations"][0];
    assert_eq!(op["kind"]["strategy"], json!("manual_nc"));
    assert_eq!(op["name"], json!(tr!("ui.cam.manual.optional_stop")));
    // The setup's menu and each operation's menu offer it; edit opens the short form.
    let setup = p["program"]["setups"][0]["id"].as_str().unwrap().to_string();
    let id = op["id"].as_str().unwrap().to_string();
    assert!(
        crate::manufacture_window::setup_menu(&setup, &h.app.session.doc.manufacture.setups)
            .iter()
            .any(|(_, a)| matches!(a, crate::manufacture_window::RowAction::NewManual { after: None, .. }))
    );
    let menu = crate::manufacture_window::operation_menu(&id, &setup, false, &[id.as_str()]);
    assert!(menu.iter().any(|(_, a)| *a == crate::manufacture_window::RowAction::NewManual { setup: setup.clone(), after: Some(id.clone()) }));
    let program = h.app.run("cam.program", json!({})).unwrap()["program"].clone();
    let mut w = h.app.manufacture.take().unwrap();
    let mut run = None;
    crate::manufacture_window::row_action(&mut h.app, &program, &mut w, crate::manufacture_window::RowAction::EditOperation(id.clone()), &mut run);
    assert!(matches!(&w.form, Some(crate::manufacture_window::Form::Manual(f)) if f.editing.as_deref() == Some(id.as_str())));
}

/// Vera on #613: the form finds the tool before as the engine does, passing over a probe
/// operation; probes and hand-loaded tools are off the list, and one already saved says why
/// Post leaves the check out.
#[test]
fn a_break_check_after_a_probe_names_the_tool_before_the_probe_and_never_a_probe() {
    let doc = inch_doc();
    let p = json!({
        "tools": [
            {"id": "spot", "number": 2, "description": "SPOT DRILL"},
            {"id": "P", "number": 24, "kind": "probe", "description": "PROBE"},
            {"id": "hand", "number": 9, "description": "BORING HEAD", "manual_tool_change": true}
        ],
        "setups": [{"id": "s1", "operations": [
            {"id": "spot", "name": "Spot", "tool": "spot", "kind": {"strategy": "drill"}},
            {"id": "probe", "name": "Probe", "tool": "P", "kind": {"strategy": "probe"}},
            {"id": "drill_p", "name": "Probe 2", "tool": "P", "kind": {"strategy": "drill"}}
        ]}]
    });
    let mut f = ManualForm::new(&doc, &p, "s1", Some("drill_p"));
    f.choice = ManualChoice::BreakCheck;
    assert_eq!(f.checked_tool(&p), Some(2), "the spot drill, past both probe operations");
    assert_eq!(f.default_name(&p), tr!("ui.cam.manual.name_break_check_tool", tool = "2"));
    assert_eq!(f.left_out_why(&p), None);
    f.tool = Some("P".into());
    assert_eq!(f.left_out_why(&p), Some(tr!("ui.cam.manual.tool_probe")));
    f.tool = Some("hand".into());
    assert_eq!(f.left_out_why(&p), Some(tr!("ui.cam.manual.tool_hand_loaded")));
    assert!(is_hand_loaded(&p, "hand") && !is_hand_loaded(&p, "spot") && is_probe(&p, "P") && !is_probe(&p, "spot"));
}

#[test]
fn an_entry_the_engine_named_follows_its_action_and_its_row_shows_no_tool() {
    let doc = inch_doc();
    let mut p = program();
    let ops = p["setups"][0]["operations"].as_array_mut().unwrap();
    ops.insert(1, json!({"id": "m1", "name": "Manual NC 1", "tool": "", "kind": {"kind": "three_axis", "strategy": "manual_nc", "action": "break_check", "tolerance": 0.254}}));
    ops.insert(2, json!({"id": "m2", "name": "Manual NC", "tool": "", "kind": {"kind": "three_axis", "strategy": "manual_nc", "action": "optional_stop"}}));
    ops.insert(3, json!({"id": "m3", "name": "Manual NC check", "tool": "", "kind": {"kind": "three_axis", "strategy": "manual_nc", "action": "optional_stop"}}));
    let f = ManualForm::edit(&doc, &p, "m1").unwrap();
    assert!(!f.name_typed, "the engine's name follows the action");
    assert_eq!(f.default_name(&p), tr!("ui.cam.manual.name_break_check_tool", tool = "3"));
    assert!(!ManualForm::edit(&doc, &p, "m2").unwrap().name_typed);
    assert!(ManualForm::edit(&doc, &p, "m3").unwrap().name_typed, "a name only starting like the engine's was typed");
    let row = crate::manufacture_window::operation_line(&p, &p["setups"][0]["operations"][1]);
    assert_eq!(row, tr!("ui.cam.operation_line_manual", name = "Manual NC 1"));
    assert!(!row.contains("T?"));
    let face = crate::manufacture_window::operation_line(&p, &p["setups"][0]["operations"][0]);
    assert_eq!(face, tr!("ui.cam.operation_line", name = "Face", tool = "3"));
}
