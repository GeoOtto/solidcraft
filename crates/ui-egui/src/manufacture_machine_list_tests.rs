use serde_json::{Value, json};

use super::*;

fn words(id: &str) -> String {
    match id {
        "em6" => "1/4 EM".to_string(),
        other => other.to_string(),
    }
}

fn posted_outcome() -> Outcome {
    Outcome { setup: "s1".into(), text: "Posted".into(), tone: Tone::Done, hits: Vec::new(), held: false, alerts: Vec::new(), notes: Vec::new() }
}

#[test]
fn the_box_lists_load_swap_and_edited_and_what_stays_and_says_nothing_of_the_same() {
    crate::i18n::install();
    let loadout = json!({"tools": [{"id": "dr12", "description": "1/2 drill"}], "marks": [
        {"tool": "em10", "number": 1, "mark": "same", "fields": []},
        {"tool": "em6", "number": 14, "mark": "load", "fields": []},
        {"tool": "dr5", "number": 12, "mark": "swap", "fields": [], "replaces": "dr12"},
        {"tool": "bm3", "number": 3, "mark": "edited", "fields": ["body_length", "presets"],
            "changes": ["stick-out 1.2500 -> 1.3750 in", "speeds and feeds"]},
        {"tool": "bm4", "number": 4, "mark": "edited", "fields": ["flutes"]},
        {"tool": "hand", "number": 20, "mark": "left_out", "fields": [], "why": "it is loaded by hand"},
    ]});
    let lines = change_lines(&loadout, &words);
    assert_eq!(lines.len(), 5, "{lines:?}");
    assert!(lines[0].contains("Load T14") && lines[0].contains("1/4 EM"), "{lines:?}");
    assert!(lines[1].contains("Swap T12") && lines[1].contains("replaces 1/2 drill"), "{lines:?}");
    assert!(lines[2].contains("Edited T3") && lines[2].contains("stick-out 1.2500 -> 1.3750 in; speeds and feeds"), "{lines:?}");
    assert!(!lines[2].contains("body_length"), "shop words, not the code's: {lines:?}");
    assert!(lines[3].contains("Edited T4") && lines[3].contains("flutes"), "no words given: the names: {lines:?}");
    assert!(lines[4].contains("T20") && lines[4].contains("loaded by hand"), "{lines:?}");
    assert!(changes_something(&loadout));
    // Only Same and left-out pockets: nothing to make current, so no box.
    let nothing = json!({"marks": [{"tool": "em10", "number": 1, "mark": "same"}, {"tool": "x", "number": 0, "mark": "left_out", "why": "T0"}]});
    assert!(!changes_something(&nothing));
}

#[test]
fn only_a_post_that_wrote_a_program_gives_its_tools_to_the_machine_list() {
    crate::i18n::install();
    let wrote = json!({"program": "a.nc", "held": false, "tools": ["em10", "em6"], "job": "OP20 ACME-1234 26-1177"});
    assert_eq!(posted_tools(&wrote), Some((vec!["em10".to_string(), "em6".to_string()], "OP20 ACME-1234 26-1177".to_string())));
    let stopped = json!({"program": null, "held": true, "tools": [], "job": ""});
    assert_eq!(posted_tools(&stopped), None);
    let sheet_only = json!({"program": null, "held": false, "tools": [], "job": "OP20"});
    assert_eq!(posted_tools(&sheet_only), None);
}

#[test]
fn a_write_that_fails_or_leaves_a_pocket_out_is_red_and_the_post_stands() {
    crate::i18n::install();
    let hand = |id: &str| id == "hand";
    let mut last = posted_outcome();
    let lines = fold_into(&mut last, "VF-2SS", Err("the library \"VF-2SS\" kept changing while it was being written".into()), &hand);
    assert!(lines.is_empty());
    assert_eq!(last.tone, Tone::Error);
    assert!(last.alerts[0].contains("VF-2SS's tool list was not changed") && last.alerts[0].contains("kept changing"), "{:?}", last.alerts);
    assert!(last.alerts[0].contains("program is written all the same"), "{:?}", last.alerts);
    assert_eq!(last.text, "Posted", "the post's own words are kept");

    let mut last = posted_outcome();
    let answer = json!({
        "library": "VF-2SS",
        "written": ["Load T14 1/4 EM", "T3: stick-out 1.250 → 1.375 in"],
        "left_out": [
            {"tool": "dr5", "number": 5, "why": "T5 changed on the machine's list since this job read it"},
            {"tool": "hand", "number": 20, "why": "loaded by hand, so it is not in a pocket"},
        ],
        "backup": "K:/Tools/backups/VF-2SS 1797814830.json",
    });
    let lines = fold_into(&mut last, "VF-2SS", Ok(answer), &hand);
    assert_eq!(last.tone, Tone::Error);
    assert!(
        last.alerts[0].contains("T5 was left out of the VF-2SS's tool list") && last.alerts[0].contains("since this job read it"),
        "{:?}",
        last.alerts
    );
    // A tool loaded by hand is a plain line, never red.
    assert_eq!(last.alerts.len(), 1, "{:?}", last.alerts);
    assert!(lines.iter().any(|l| l.contains("T20 is loaded by hand")), "{lines:?}");
    assert!(lines.iter().any(|l| l.contains("now holds this job's tools")), "{lines:?}");
    assert!(lines.iter().any(|l| l.contains("T3: stick-out 1.250 → 1.375 in")), "{lines:?}");
    assert!(lines.last().is_some_and(|l| l.contains("before this post is kept as K:/Tools/backups/VF-2SS 1797814830.json")), "{lines:?}");

    // Nothing needed writing: no backup, no lines, nothing red.
    let mut last = posted_outcome();
    let lines = fold_into(&mut last, "VF-2SS", Ok(json!({"library": "VF-2SS", "written": [], "left_out": [], "backup": null})), &hand);
    assert!(lines.is_empty() && last.alerts.is_empty() && last.tone == Tone::Done);
}

const INCH: f64 = 25.4;

fn tool(id: &str, number: u32, description: &str) -> Value {
    json!({
        "id": id, "number": number, "length_offset": number, "diameter_offset": number,
        "kind": "flat_end_mill", "description": description, "vendor": null, "product_id": null,
        "diameter": 0.25 * INCH, "corner_radius": 0.0, "tip_angle": null, "flute_length": 1.0 * INCH,
        "shoulder_length": 1.125 * INCH, "body_length": 1.25 * INCH, "overall_length": 3.0 * INCH,
        "shaft_diameter": 0.25 * INCH, "flutes": 3, "thread_pitch": null, "material": "carbide", "coolant": "flood", "holder": null
    })
}

fn draw(app: &mut SolveApp, setup: &str) {
    let ctx = egui::Context::default();
    let mut out = ctx.run_ui(egui::RawInput::default(), |ui| show_box(app, ui, setup));
    out.textures_delta.clear();
}

/// A job that never opened its Tools list: the box shows the machine's list, which counts as
/// the job's look at it, so its first post writes the Load line (Verify Vera on #596). The list is
/// remembered once, not again on the box's later reads.
#[test]
fn a_first_post_after_the_box_showed_the_list_writes_its_load_line() {
    crate::i18n::install();
    let dir = solidcraft_engine::io::vfs::temp_dir().join(format!("sc-machine-list-first-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let lib = json!({"format": "solidcraft-tool-library/1", "name": "_VF2ss", "source": null, "tools": [tool("m1", 1, "1/2 EM")]});
    std::fs::write(dir.join("_VF2ss.json"), lib.to_string()).unwrap();
    let mut h = crate::scenario::Harness::new();
    let app = &mut h.app;
    app.preferences.cam_tool_library = dir.to_string_lossy().into_owned();
    let machine = serde_json::from_value(json!({
        "id": "vf2", "name": "VF-2SS", "post": "haas-ngc", "head_axes": [], "table_axes": [],
        "max_spindle_rpm": 12000.0, "max_feed": 16510.0, "rapid_feed": 25400.0, "tool_change_position": null,
        "tcpc": false, "dynamic_work_offset": false, "models": [], "tool_library": "_VF2ss"
    }))
    .unwrap();
    std::sync::Arc::make_mut(&mut app.session.doc_mut().manufacture).machines.push(machine);
    app.run("solid.box", json!({"length": 40, "width": 30, "height": 20, "body_name": "Part"})).unwrap();
    app.run("cam.tools.add", json!({"tools": [tool("em6", 14, "1/4 EM")]})).unwrap();
    let setup = app.run("cam.setup.create", json!({"name": "OP50", "machine": "vf2"})).unwrap()["setup"].as_str().unwrap().to_string();
    assert!(app.session.doc.manufacture.machine_lists.is_empty(), "the job has never seen the list");

    draw(app, &setup);
    assert_eq!(app.session.doc.manufacture.machine_lists.len(), 1, "shown, so seen");
    let read = app.manufacture_actions.machine_list.read.as_ref().unwrap().loadout.clone().unwrap();
    assert_eq!(read["seen"], json!(true), "read again after remembering it");
    assert!(changes_something(&read));
    // Another PC loads T1 differently; the box's later reads never remember the list over it.
    let other = json!({"format": "solidcraft-tool-library/1", "name": "_VF2ss", "source": null, "tools": [tool("m9", 1, "3/8 EM")]});
    std::fs::write(dir.join("_VF2ss.json"), other.to_string()).unwrap();
    app.manufacture_actions.machine_list.read = None;
    draw(app, &setup);
    let seen = &app.session.doc.manufacture.machine_lists[0];
    assert!(seen.pockets.iter().any(|p| p.number == 1 && p.tool == "m1"), "kept what the job first saw: {:?}", seen.pockets);

    // The post wrote a program calling em6 in T14.
    app.manufacture_actions.last = Some(Outcome {
        setup: setup.clone(),
        text: "Posted".into(),
        tone: Tone::Done,
        hits: Vec::new(),
        held: false,
        alerts: Vec::new(),
        notes: Vec::new(),
    });
    app.manufacture_actions.machine_list.posted =
        Some((setup.clone(), json!({"program": "a.nc", "held": false, "tools": ["em6"], "job": "OP50 ACME-1234 26-1177"})));
    after_post(app);
    let last = app.manufacture_actions.last.clone().unwrap();
    assert!(last.alerts.is_empty(), "{:?}", last.alerts);
    let (_, lines) = app.manufacture_actions.machine_list.written.clone().unwrap();
    assert!(lines.iter().any(|l| l.contains("T14")), "{lines:?}");
    assert!(lines.iter().any(|l| l.contains("before this post is kept as")), "{lines:?}");
    let written: Value = serde_json::from_slice(&std::fs::read(dir.join("_VF2ss.json")).unwrap()).unwrap();
    assert!(written["tools"].as_array().unwrap().iter().any(|t| t["id"] == json!("em6") && t["number"] == json!(14)), "{written}");
    assert_eq!(written["set_by"]["job"], json!("OP50 ACME-1234 26-1177"), "{written}");
    let _ = std::fs::remove_dir_all(&dir);
}
