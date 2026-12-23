use std::sync::Arc;

use serde_json::{Value, json};

use crate::Session;

fn run(s: &mut Session, id: &str, params: Value) -> Value {
    s.execute(id, &params).unwrap_or_else(|e| panic!("{id} {params}: {e}"))
}

fn tool(id: &str, number: u32, description: &str, diameter: f64) -> Value {
    json!({
        "id": id, "number": number, "length_offset": number, "diameter_offset": number,
        "kind": "flat_end_mill", "description": description, "vendor": null, "product_id": null,
        "diameter": diameter, "corner_radius": 0.0, "tip_angle": null, "flute_length": 22.0,
        "shoulder_length": 25.0, "body_length": 40.0, "overall_length": 75.0, "shaft_diameter": diameter,
        "flutes": 3, "thread_pitch": null, "material": "carbide", "coolant": "flood", "holder": null
    })
}

fn folder(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("solidcraft-cam-machine-tools-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn write_library(dir: &std::path::Path, name: &str, tools: Vec<Value>) {
    let text = json!({"format": "solidcraft-tool-library/1", "name": name, "source": null, "tools": tools}).to_string();
    std::fs::write(dir.join(format!("{name}.json")), text).unwrap();
}

fn add_machine(s: &mut Session, library: Option<&str>) {
    let machine = serde_json::from_value(json!({
        "id": "vf2", "name": "VF-2SS", "post": "haas-ngc", "head_axes": [], "table_axes": [],
        "max_spindle_rpm": 12000.0, "max_feed": 16510.0, "rapid_feed": 25400.0, "tool_change_position": null,
        "tcpc": false, "dynamic_work_offset": false, "models": [], "tool_library": library
    }))
    .unwrap();
    Arc::make_mut(&mut s.doc_mut().manufacture).machines.push(machine);
}

#[test]
fn a_folder_lists_its_libraries_and_reads_one_with_its_age() {
    let dir = folder("list");
    write_library(&dir, "_VF2ss", vec![tool("a", 1, "EM 1/2", 12.7)]);
    write_library(&dir, "500", vec![tool("b", 2, "EM 1/4", 6.35), json!({"id": "broken"})]);
    std::fs::write(dir.join("notes.txt"), "not a library").unwrap();
    // The shop's other files in the folder are not libraries.
    for other in ["manifest", "materials", "Shop-Defaults", "shop-feeds"] {
        std::fs::write(dir.join(format!("{other}.json")), "{}").unwrap();
    }
    // The export's record names the format of the libraries it lists.
    std::fs::write(dir.join("manifest.json"), r#"{"format": "solidcraft-tool-library/1", "libraries": [{"file": "500.json", "tools": 2}]}"#).unwrap();
    // Nor is one under any other name that says it is something else.
    std::fs::write(dir.join("old feeds.json"), r#"{"format": "solidcraft-shop-feeds", "version": 1, "rows": []}"#).unwrap();
    // A damaged library is still listed, so its fault is seen.
    std::fs::write(dir.join("cut short.json"), r#"{"format": "solidcraft-tool-library/1", "name": "x", "tools": ["#).unwrap();
    // Two tools at one T number: said, and both listed.
    write_library(&dir, "shared-t", vec![tool("c", 3, "EM 1/8", 3.175), tool("d", 3, "DR #7", 5.1)]);
    let mut s = Session::default();
    let f = dir.to_string_lossy().to_string();
    let only = run(&mut s, "cam.tools.library", json!({"folder": f}));
    assert_eq!(only["libraries"], json!(["500", "_VF2ss", "cut short", "shared-t"]));
    assert_eq!(only["library"], Value::Null);
    let r = run(&mut s, "cam.tools.library", json!({"folder": f, "name": "500"}));
    assert_eq!(r["library"]["tools"].as_array().map(Vec::len), Some(1), "the broken tool is left out");
    assert_eq!(r["library"]["problems"][0]["error"], json!(true));
    assert_eq!(r["library"]["left_out"].as_array().map(Vec::len), Some(1), "one line for the one tool: {r}");
    let shared = run(&mut s, "cam.tools.library", json!({"folder": f, "name": "shared-t"}));
    assert_eq!(shared["library"]["tools"].as_array().map(Vec::len), Some(2));
    assert_eq!(shared["library"]["problems"][0]["error"], json!(false), "{shared}");
    assert_eq!(shared["library"]["left_out"], json!([]), "a warning leaves no tool out");
    assert!(r["library"]["age_seconds"].as_u64().is_some_and(|a| a < 3600));
    assert!(s.execute("cam.tools.library", &json!({"folder": f, "name": "../500"})).is_err());
    assert!(s.execute("cam.tools.library", &json!({"folder": f, "name": "missing"})).is_err());
    assert!(s.execute("cam.tools.library", &json!({"folder": f, "name": "cut short"})).is_err());
    assert!(s.execute("cam.tools.library", &json!({"folder": dir.join("nope").to_string_lossy()})).is_err());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn program_tools_are_checked_against_the_machines_library() {
    let dir = folder("check");
    write_library(
        &dir,
        "_VF2ss",
        vec![tool("a", 1, "EM 1/2", 12.7), tool("b", 2, "EM 1/4", 6.35), tool("c", 7, "DR 8.1", 8.1), tool("d", 9, "X", 3.0), tool("e", 9, "Y", 4.0)],
    );
    let mut s = Session::default();
    run(
        &mut s,
        "cam.tools.add",
        json!({"tools": [
            tool("p1", 1, "EM 1/2", 12.7),
            tool("p2", 2, "EM 1/4", 6.0),
            tool("p3", 4, "DR 8.1", 8.1),
            tool("p4", 5, "BM .5", 12.7),
            tool("p5", 9, "X", 3.0)
        ]}),
    );
    let f = dir.to_string_lossy().to_string();
    assert!(s.execute("cam.tools.check", &json!({"folder": f, "machine": "vf2"})).is_err(), "no such machine yet");
    add_machine(&mut s, None);
    assert!(s.execute("cam.tools.check", &json!({"folder": f, "machine": "vf2"})).is_err(), "it names no library");
    Arc::make_mut(&mut s.doc_mut().manufacture).machines.clear();
    add_machine(&mut s, Some("_VF2ss"));
    let r = run(&mut s, "cam.tools.check", json!({"folder": f, "machine": "vf2"}));
    let status: Vec<&str> = r["tools"].as_array().unwrap().iter().map(|t| t["status"].as_str().unwrap()).collect();
    assert_eq!(status, ["same", "differs", "renumbered", "missing", "ambiguous"]);
    assert_eq!(r["tools"][1]["fields"], json!(["diameter", "shaft_diameter"]));
    assert_eq!(r["tools"][2]["library_number"], json!(7));
    assert_eq!(r["clashes"], json!([9]));
    assert_eq!(r["library"], json!("_VF2ss"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_import_with_a_tool_that_cant_be_used_adds_nothing_and_names_it() {
    let dir = folder("import");
    write_library(&dir, "mixed", vec![tool("ok", 1, "EM", 10.0), tool("bad", 2, "EM", -1.0)]);
    let mut s = Session::default();
    let before = s.doc.manufacture.clone();
    let e = s.execute("cam.tools.import", &json!({"path": dir.join("mixed.json").to_string_lossy()})).unwrap_err().to_string();
    assert!(e.contains("bad"), "{e}");
    assert_eq!(s.doc.manufacture, before);
    let _ = std::fs::remove_dir_all(&dir);
}
