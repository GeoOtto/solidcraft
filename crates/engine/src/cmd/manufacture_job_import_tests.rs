//! `cam.job.import`: a hand-written job folder (analytic shapes only; nothing here was made by
//! another CAM product) brought into a design's program.

use serde_json::Value;
use solidcraft_derive::json;
use solidcraft_doc::manufacture_locked as locked;

use crate::Session;

fn run(s: &mut Session, id: &str, params: Value) -> Value {
    s.execute(id, &params).unwrap_or_else(|e| panic!("{id} {params}: {e}"))
}

fn tool(id: &str, number: u32, diameter: f64) -> Value {
    json!({
        "id": id, "number": number, "length_offset": number, "diameter_offset": number, "kind": "flat_end_mill",
        "description": id, "vendor": null, "product_id": null, "diameter": diameter,
        "corner_radius": 0.0, "tip_angle": null, "flute_length": 25.0,
        "shoulder_length": 25.0, "body_length": 40.0, "overall_length": 75.0, "shaft_diameter": diameter,
        "flutes": 3, "thread_pitch": null, "material": null, "coolant": "flood", "holder": null
    })
}

fn op(id: &str, tool: &str, moves: &str) -> Value {
    json!({
        "id": id, "name": format!("{id} name"), "setup": "s1", "tool": tool, "spindle_rpm": 8000,
        "cutting_feed": 40, "plunge_feed": 10, "coolant": "flood", "compensation": "computer",
        "comp_side": null, "spindle": "cw", "point": "tip", "moves": moves, "source": "test"
    })
}

fn mv(kind: &str, to: [f64; 3], feed: f64) -> Value {
    json!({"kind": {"kind": kind}, "to": to, "axis": [0, 0, 1], "feed": feed})
}

/// A job folder in inches: one setup with its stock, two tools, and the operations given, each
/// with a short straight cut.
fn folder(ops: &[(&str, &str)], stock: bool) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("moves")).unwrap();
    let mut setup = json!({ "id": "s1", "name": "OP10", "origin": [0, 0, 0], "x_axis": [1, 0, 0], "z_axis": [0, 0, 1], "work_offset": "G54" });
    if stock {
        setup["stock"] = json!({ "min": [-1, -1, -0.5], "max": [1, 1, 0] });
    }
    let mut listed = Vec::new();
    for (i, (id, tool)) in ops.iter().enumerate() {
        let file = format!("moves/{id}.json");
        let y = i as f64 * 0.1;
        let moves = json!([mv("rapid", [0.0, y, 1.0], 0.0), mv("linear", [0.0, y, -0.25], 10.0), mv("linear", [1.0, y, -0.25], 40.0)]);
        std::fs::write(dir.path().join(&file), serde_json::to_vec(&moves).unwrap()).unwrap();
        listed.push(op(id, tool, &file));
    }
    let job = json!({
        "format": "solidcraft-cam-job/1", "units": "inch", "source": "hand-written test", "model": null,
        "setups": [setup], "tools": [tool("em", 1, 12.7), tool("em2", 2, 6.35)], "operations": listed
    });
    std::fs::write(dir.path().join("job.json"), serde_json::to_vec(&job).unwrap()).unwrap();
    dir
}

#[test]
fn a_job_folder_becomes_a_setup_with_unchecked_imported_operations_and_stored_moves() {
    let mut s = Session::default();
    let dir = folder(&[("o1", "em"), ("o2", "em2")], true);
    let r = run(&mut s, "cam.job.import", json!({"path": dir.path().to_string_lossy()}));
    assert_eq!((r["setups"].as_array().unwrap().len(), r["operations"].as_array().unwrap().len(), &r["tools_added"]), (1, 2, &json!(2)), "{r}");

    let m = s.doc.manufacture.clone();
    let setup = &m.setups[0];
    assert_eq!((setup.name.as_str(), setup.operations.len()), ("OP10", 2));
    for o in &setup.operations {
        let l = locked::locked_of(&o.kind).expect("an imported toolpath");
        assert!(l.checked.is_none(), "an imported operation arrives unchecked");
        assert_eq!(l.moves, format!("{}.json", l.moves_hash));
        let moves = locked::read(&s.doc.plugin_data, l, false).expect("its moves are in the design");
        // Inches became millimetres.
        assert!((moves[2].to[0] - 25.4).abs() < 1e-9 && (moves[1].to[2] + 6.35).abs() < 1e-9, "{moves:?}");
    }
    assert!(s.doc.binary_data().contains(&"plugin files"), "a plain JSON design can't hold the moves");

    // The same job again: its tools are reused, its moves are the same stored items.
    let files = s.doc.plugin_data.len();
    let again = run(&mut s, "cam.job.import", json!({"path": dir.path().to_string_lossy()}));
    assert_eq!(again["tools_added"], json!(0), "{again}");
    assert_eq!((s.doc.manufacture.setups.len(), s.doc.manufacture.tools.len(), s.doc.plugin_data.len()), (2, 2, files));

    // One undo takes the second import away whole.
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(s.doc.manufacture.setups.len(), 1);
}

#[test]
fn an_operation_that_is_refused_is_left_out_and_named_and_a_bad_folder_changes_nothing() {
    let mut s = Session::default();
    let dir = folder(&[("o1", "em"), ("o2", "missing-tool")], true);
    let r = run(&mut s, "cam.job.import", json!({"path": dir.path().to_string_lossy()}));
    assert_eq!(r["operations"].as_array().unwrap().len(), 1, "{r}");
    assert!(r["notes"].as_array().unwrap().iter().any(|n| n.as_str().unwrap().contains("o2")), "{r}");

    let before = (s.doc.manufacture.clone(), s.doc.plugin_data.len());
    // No stock in the export and no part in the design to size one from.
    let bare = folder(&[("o1", "em")], false);
    let mut empty = Session::default();
    let e = empty.execute("cam.job.import", &json!({"path": bare.path().to_string_lossy()})).unwrap_err().to_string();
    assert!(e.contains("no stock"), "{e}");
    assert!(empty.doc.manufacture.is_empty() && empty.doc.plugin_data.is_empty());
    // Not a job folder at all.
    let nothing = tempfile::tempdir().unwrap();
    assert!(s.execute("cam.job.import", &json!({"path": nothing.path().to_string_lossy()})).is_err());
    assert_eq!((s.doc.manufacture.clone(), s.doc.plugin_data.len()), before);
}

#[test]
fn with_a_part_in_the_design_a_job_with_no_stock_gets_a_box_around_it() {
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 40, "width": 30, "height": 20, "body_name": "Part"}));
    let bare = folder(&[("o1", "em")], false);
    let r = run(&mut s, "cam.job.import", json!({"path": bare.path().to_string_lossy()}));
    let setup = &s.doc.manufacture.setups[0];
    assert_eq!(setup.part_bodies, ["Part"]);
    assert!(setup.stock_rule.is_some(), "the stock follows the part");
    assert!(r["notes"].as_array().unwrap().iter().any(|n| n.as_str().unwrap().contains("no stock")), "{r}");
}

#[test]
fn an_imported_operation_generates_from_its_stored_moves_and_warns_until_checked() {
    let mut s = Session::default();
    let dir = folder(&[("o1", "em")], true);
    let r = run(&mut s, "cam.job.import", json!({"path": dir.path().to_string_lossy()}));
    let op = r["operations"][0].as_str().unwrap().to_string();
    let g = run(&mut s, "cam.operation.generate", json!({"operation": op}));
    assert_eq!(g["generated"].as_array().map(Vec::len), Some(1), "{g}");
    let t = run(&mut s, "cam.toolpath", json!({"operation": op}));
    let moves = t["toolpath"]["moves"].as_array().unwrap();
    assert_eq!(moves.len(), 3, "{t}");
    let kinds: Vec<&str> = t["toolpath"]["findings"].as_array().unwrap().iter().filter_map(|f| f["kind"].as_str()).collect();
    assert!(kinds.contains(&"locked_not_checked") && kinds.contains(&"locked_holder_unproved"), "{kinds:?}");

    // The stored moves taken away: no moves, and a warning that says so.
    s.doc_mut().plugin_data.clear();
    run(&mut s, "cam.operation.generate", json!({"operation": op}));
    let t = run(&mut s, "cam.toolpath", json!({"operation": op}));
    assert!(t["toolpath"]["moves"].as_array().unwrap().is_empty(), "{t}");
    assert!(t["toolpath"]["findings"].as_array().unwrap().iter().any(|f| f["kind"] == "locked_moves_missing"), "{t}");
}
