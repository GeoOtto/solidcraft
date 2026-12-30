//! File > Open Fusion Export...: the export opens beside the design that is open, and the card says
//! what came in.

use serde_json::json;

use super::*;
use crate::scenario::Harness;

/// An export in a made-up part's folder: a box as its model, and one locked toolpath in inches.
fn export(root: &std::path::Path) -> std::path::PathBuf {
    let folder = root.join("TP-1000").join("CAM_Data").join("Fusion export").join("Block v1");
    std::fs::create_dir_all(folder.join("moves")).unwrap();
    let mut made = solidcraft_engine::Session::default();
    made.execute("solid.box", &json!({"length": 50.8, "width": 50.8, "height": 25.4, "corner": [0, 0, 0], "body_name": "Block"})).unwrap();
    made.execute("file.export_step", &json!({"path": folder.join("model.step").to_string_lossy()})).unwrap();
    let mv = |kind: &str, z: f64, feed: f64| json!({"kind": {"kind": kind}, "to": [0.5, 0.5, z], "axis": [0, 0, 1], "feed": feed});
    std::fs::write(folder.join("moves/o1.json"), json!([mv("rapid", 2.0, 0.0), mv("linear", 0.9, 10.0)]).to_string()).unwrap();
    let tool = json!({
        "id": "em", "number": 1, "length_offset": 1, "diameter_offset": 1, "kind": "flat_end_mill", "description": "em", "vendor": null,
        "product_id": null, "diameter": 12.7, "corner_radius": 0.0, "tip_angle": null, "flute_length": 25.0, "shoulder_length": 25.0,
        "body_length": 40.0, "overall_length": 75.0, "shaft_diameter": 12.7, "flutes": 3, "thread_pitch": null, "material": null,
        "coolant": "flood", "holder": null
    });
    let job = json!({
        "format": "solidcraft-cam-job/1", "units": "inch", "source": "hand-written test", "model": "model.step",
        "setups": [{"id": "s1", "name": "OP50", "origin": [0, 0, 1], "x_axis": [1, 0, 0], "z_axis": [0, 0, 1], "work_offset": "G54",
                    "part_bodies": ["Block"], "stock": {"min": [0, 0, -1], "max": [2, 2, 0.1]}}],
        "bodies": [{"name": "Block", "role": "part"}],
        "tools": [tool],
        "operations": [{"id": "o1", "name": "Plunge", "setup": "s1", "tool": "em", "spindle_rpm": 8000, "cutting_feed": 40, "plunge_feed": 10,
                        "coolant": "flood", "compensation": "computer", "comp_side": null, "spindle": "cw", "point": "tip",
                        "moves": "moves/o1.json", "source": "test"}]
    });
    std::fs::write(folder.join("job.json"), job.to_string()).unwrap();
    folder
}

/// [`export`] with one more toolpath, passes across the top that are made again as a Face.
fn export_with_a_rebuilt_face(root: &std::path::Path) -> std::path::PathBuf {
    let folder = export(root);
    let mv = |kind: &str, to: [f64; 3], feed: f64| json!({"kind": {"kind": kind}, "to": to, "axis": [0, 0, 1], "feed": feed});
    // It faces all of the stock: a face held to part of it stays locked.
    let mut moves = vec![mv("rapid", [-0.4, 0.0, 1.0], 0.0), mv("linear", [-0.4, 0.0, 0.0], 10.0)];
    for (i, y) in [0.0, 0.4, 0.8, 1.2, 1.6, 2.0].into_iter().enumerate() {
        let (from, to) = if i % 2 == 0 { (-0.4, 2.4) } else { (2.4, -0.4) };
        moves.extend([mv("linear", [from, y, 0.0], 40.0), mv("linear", [to, y, 0.0], 40.0)]);
    }
    let moves = json!(moves);
    std::fs::write(folder.join("moves/o2.json"), moves.to_string()).unwrap();
    let path = folder.join("job.json");
    let mut job: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    let mut face = job["operations"][0].clone();
    face["id"] = json!("o2");
    face["name"] = json!("Top");
    face["moves"] = json!("moves/o2.json");
    face["rebuild"] = json!({"kind": "face", "top": 0.1, "bottom": 0.0, "stepdown": 0.1, "stepover": 0.3});
    job["operations"].as_array_mut().unwrap().push(face);
    std::fs::write(path, job.to_string()).unwrap();
    folder
}

/// A folder of this test's own.
fn own_folder(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("solidcraft-fusion-export-ui-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Frames until the export's answer has been taken.
fn answered(h: &mut Harness) {
    let until = std::time::Instant::now() + std::time::Duration::from_secs(120);
    while h.app.manufacture_export.pending.is_some() && std::time::Instant::now() < until {
        h.frames(1);
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(h.app.manufacture_export.pending.is_none(), "the export was answered");
}

#[test]
fn an_export_opens_in_a_tab_of_its_own_and_the_card_says_what_came_in() {
    let root = own_folder("opens");
    let folder = export(&root);
    let mut h = Harness::new();
    h.app.home.open = false;
    h.app.run("solid.box", json!({"length": 10, "width": 10, "height": 10, "body_name": "Mine"})).unwrap();
    h.frames(2);
    let tabs = h.app.docs.count();
    h.app.open_cam_export(&folder.to_string_lossy());
    answered(&mut h);
    assert_eq!(h.app.docs.count(), tabs + 1, "the design that was open keeps its tab");
    assert_eq!(h.app.session.doc.manufacture.setups[0].name, "OP50");
    assert_eq!(h.app.session.doc.units, crate::fork_options::OPEN_IN_UNITS.unwrap_or("mm"), "shown in this build's units, as every opened model");
    assert_eq!(h.app.session.cam_job.part_number.as_deref(), Some("TP-1000"), "the part whose folder holds the export");
    assert_eq!(h.app.ui.tab, crate::manufacture_window::TAB);
    match &h.app.manufacture_export.card {
        Some(Card::Opened { name, editable, locked, left_out, .. }) => {
            assert_eq!((name.as_str(), editable.len(), locked.as_slice(), left_out.len()), ("Block v1", 0, ["Plunge".to_string()].as_slice(), 0));
        }
        other => panic!("{other:?}"),
    }
    assert!(!h.app.home.recent.iter().any(|p| p.contains("Fusion export")), "an export is no recent design");
    h.frames(2);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn an_export_that_cannot_be_read_says_so_on_the_card_and_opens_nothing() {
    let root = own_folder("unread");
    let mut h = Harness::new();
    h.app.home.open = false;
    let tabs = h.app.docs.count();
    h.app.open_cam_export(&root.to_string_lossy());
    answered(&mut h);
    assert_eq!(h.app.docs.count(), tabs);
    match &h.app.manufacture_export.card {
        Some(Card::Failed(why)) => assert!(why.contains("job.json") && !why.contains("cam.job"), "in shop words: {why}"),
        other => panic!("{other:?}"),
    }
    h.frames(2);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_line_about_a_toolpath_left_out_is_shown_once() {
    let left = "\"Probe\" was left out: no tool";
    let card =
        opened_card(&json!({"name": "X v1", "warnings": ["w"], "job": {"editable": ["A"], "locked": [], "left_out": [left], "notes": ["n", left]}}));
    let Card::Opened { left_out, notes, .. } = card else { panic!() };
    assert_eq!((left_out, notes), (vec![left.to_string()], vec!["n".to_string(), "w".to_string()]));
}

/// A row says why its toolpath is off only while its original cuts in its place.
#[test]
fn a_row_says_it_is_off_until_compared() {
    use crate::manufacture_window::{WaitsFor, waits_for};
    let row = |kind: &str, off: bool, waits: bool, original_off: bool| {
        let op = json!({"id": "a", "suppressed": off, "kind": {"kind": kind}, "imported": {"waits": waits, "original": "b"}});
        let setup = json!({"operations": [op, {"id": "b", "suppressed": original_off}]});
        waits_for(&setup, &setup["operations"][0])
    };
    assert_eq!(row("three_axis", true, true, false), Some(WaitsFor::Compare));
    assert_eq!(row("positional", true, true, false), Some(WaitsFor::You));
    assert_eq!([row("three_axis", false, true, false), row("three_axis", true, false, false), row("three_axis", true, true, true)], [None; 3]);
}

/// Compare With Original is in the right-click menu of a toolpath made again from an export, and
/// of no other; it is worked out beside the window, and what it finds shows without a Generate.
#[test]
fn a_rebuilt_toolpath_is_compared_with_its_original_from_its_right_click_menu() {
    use crate::manufacture_window::{COMPARE_COMMAND, RowAction, compare_item};
    let root = own_folder("compare");
    let folder = export_with_a_rebuilt_face(&root);
    let mut h = Harness::new();
    h.app.home.open = false;
    h.app.open_cam_export(&folder.to_string_lossy());
    answered(&mut h);
    h.app.manufacture_export.card = None;
    let operations = h.app.session.doc.manufacture.setups[0].operations.clone();
    let rebuilt = operations.iter().find(|o| o.imported.is_some()).expect("the face is made again").id.clone();
    for o in &operations {
        let action = compare_item(&h.app, &o.id).map(|(_, action)| action);
        assert_eq!(action, (o.id == rebuilt).then(|| RowAction::Run(COMPARE_COMMAND, json!({ "operation": o.id }))), "{}", o.name);
    }
    // Set deeper here than its original went, so that the compare has something to say.
    let (setup, at) = h.app.session.doc.manufacture.find_operation(&rebuilt).unwrap();
    let mut kind = serde_json::to_value(&h.app.session.doc.manufacture.setups[setup].operations[at].kind).unwrap();
    kind["passes"]["bottom"] = json!(-0.5);
    h.app.run("cam.operation.update", json!({"operation": rebuilt, "kind": kind})).unwrap();
    let compared = |h: &Harness| {
        let of = |o: &solidcraft_engine::doc::manufacture::model::Operation| o.imported.as_ref().and_then(|i| i.compared.clone());
        h.app.session.doc.manufacture.setups[0].operations.iter().find_map(of)
    };
    // The answer is held on the worker until let go.
    h.app.apply_off_thread = Some(std::time::Duration::ZERO);
    let (go, gate) = std::sync::mpsc::channel();
    h.app.apply_gate = Some(std::sync::Arc::new(std::sync::Mutex::new(gate)));
    h.frames(3);
    h.step(&json!({"click": {"handle": format!("cam:{rebuilt}")}, "button": "right"})).unwrap();
    h.frames(2);
    h.step(&json!({"click": {"handle": "menu:cam:compare_import"}})).unwrap();
    h.frames(3);
    assert!(h.app.deferred.is_some() && h.app.can_cancel_computing(), "worked out beside the window, with a Cancel");
    assert!(compared(&h).is_none());
    go.send(()).unwrap();
    let until = std::time::Instant::now() + std::time::Duration::from_secs(120);
    let shown = |h: &Harness| {
        let made = h.app.session.doc.manufacture.find_operation(&rebuilt).is_some();
        made && compared(h).is_some() && !crate::manufacture_making::busy(&h.app) && h.app.manufacture.as_ref().is_some_and(|w| w.asked.is_empty())
    };
    while !shown(&h) && std::time::Instant::now() < until {
        h.frames(1);
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(shown(&h), "{:?}", h.app.manufacture.as_ref().and_then(|w| w.error.clone()));
    let t = h.app.run("cam.toolpath", json!({"operation": rebuilt})).unwrap();
    let kinds: Vec<&str> = t["toolpath"]["findings"].as_array().unwrap().iter().filter_map(|f| f["kind"].as_str()).collect();
    assert!(kinds.contains(&"import_cuts_deeper") && !kinds.contains(&"import_not_compared"), "{kinds:?}");
    let _ = std::fs::remove_dir_all(&root);
}
