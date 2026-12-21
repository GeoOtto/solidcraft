use std::sync::Arc;

use serde_json::{Value, json};

use crate::Session;

fn run(s: &mut Session, id: &str, params: Value) -> Value {
    s.execute(id, &params).unwrap_or_else(|e| panic!("{id} {params}: {e}"))
}

const INCH: f64 = 25.4;

fn tool(id: &str, number: u32, description: &str, diameter: f64) -> Value {
    json!({
        "id": id, "number": number, "length_offset": number, "diameter_offset": number,
        "kind": "flat_end_mill", "description": description, "vendor": null, "product_id": null,
        "diameter": diameter, "corner_radius": 0.0, "tip_angle": null, "flute_length": 1.0 * INCH,
        "shoulder_length": 1.125 * INCH, "body_length": 1.25 * INCH, "overall_length": 3.0 * INCH, "shaft_diameter": diameter,
        "flutes": 3, "thread_pitch": null, "material": "carbide", "coolant": "flood", "holder": null
    })
}

fn with(mut t: Value, changes: Value) -> Value {
    if let (Some(a), Some(b)) = (t.as_object_mut(), changes.as_object()) {
        a.extend(b.clone());
    }
    t
}

fn folder(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("solidcraft-cam-machine-list-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn write_library(dir: &std::path::Path, tools: Vec<Value>) {
    let text = json!({"format": "solidcraft-tool-library/1", "name": "_VF2ss", "source": null, "tools": tools}).to_string();
    std::fs::write(dir.join("_VF2ss.json"), text).unwrap();
}

fn library(dir: &std::path::Path) -> Value {
    serde_json::from_slice(&std::fs::read(dir.join("_VF2ss.json")).unwrap()).unwrap()
}

fn in_pocket(lib: &Value, number: u32) -> Vec<String> {
    lib["tools"].as_array().unwrap().iter().filter(|t| t["number"] == json!(number)).map(|t| t["id"].as_str().unwrap().to_string()).collect()
}

/// A job on the VF-2SS whose library is `_VF2ss`; returns the setup's id.
fn job(s: &mut Session) -> String {
    let machine = serde_json::from_value(json!({
        "id": "vf2", "name": "VF-2SS", "post": "haas-ngc", "head_axes": [], "table_axes": [],
        "max_spindle_rpm": 12000.0, "max_feed": 16510.0, "rapid_feed": 25400.0, "tool_change_position": null,
        "tcpc": false, "dynamic_work_offset": false, "models": [], "tool_library": "_VF2ss"
    }))
    .unwrap();
    Arc::make_mut(&mut s.doc_mut().manufacture).machines.push(machine);
    run(s, "cam.setup.create", json!({"name": "OP50", "machine": "vf2"}))["setup"].as_str().unwrap().to_string()
}

fn linked(id: &str, number: u32, job: Value, master: &str, synced: Value) -> Value {
    with(
        job,
        json!({"id": id, "number": number, "length_offset": number, "diameter_offset": number,
        "source": {"library": "_VF2ss", "tool": master, "synced": synced}}),
    )
}

fn mark<'a>(r: &'a Value, tool: &str) -> &'a Value {
    r["marks"].as_array().and_then(|m| m.iter().find(|x| x["tool"] == json!(tool))).unwrap_or(&Value::Null)
}

/// Each job tool is marked against the machine's pockets: the same tool, an edited one, a load
/// into an empty pocket, a swap, or left out with why (hand-loaded, T0, a pocket two job tools
/// share).
#[test]
fn each_job_tool_is_marked_against_the_machines_pockets() {
    let dir = folder("marks");
    let f = dir.to_string_lossy().to_string();
    write_library(&dir, vec![tool("a", 1, "EM .5", 0.5 * INCH), tool("b", 2, "EM .25", 0.25 * INCH), tool("c", 3, "DR .201", 0.201 * INCH)]);
    let mut s = Session::default();
    let setup = job(&mut s);
    let tools = json!([
        linked("j1", 1, with(tool("x", 0, "EM .5", 0.5 * INCH), json!({"body_length": 1.375 * INCH})), "a", tool("a", 1, "EM .5", 0.5 * INCH)),
        tool("j2", 2, "EM .375", 0.375 * INCH),
        linked("j3", 3, tool("x", 0, "DR .201", 0.201 * INCH), "c", tool("c", 3, "DR .201", 0.201 * INCH)),
        tool("j5", 5, "SPOT .5", 0.5 * INCH),
        with(tool("j6", 6, "BH 1.0", 1.0 * INCH), json!({"manual_tool_change": true})),
        tool("j7", 7, "EM .125", 0.125 * INCH),
        tool("j7b", 7, "EM .0625", 0.0625 * INCH),
    ]);
    run(&mut s, "cam.tools.add", json!({"tools": tools}));
    let r = run(&mut s, "cam.tools.machine_loadout", json!({"folder": f, "setup": setup}));
    assert_eq!(r["machine"], json!("VF-2SS"));
    assert_eq!(r["seen"], json!(false));
    assert_eq!((mark(&r, "j1")["mark"].clone(), mark(&r, "j1")["fields"].clone()), (json!("edited"), json!(["body_length"])), "{r}");
    assert_eq!((mark(&r, "j2")["mark"].clone(), mark(&r, "j2")["replaces"].clone()), (json!("swap"), json!("b")));
    assert_eq!(mark(&r, "j3")["mark"], json!("same"));
    assert_eq!(mark(&r, "j5")["mark"], json!("load"));
    assert_eq!(mark(&r, "j6")["mark"], json!("left_out"), "a tool loaded by hand is not in a pocket");
    assert_eq!(mark(&r, "j7")["mark"], json!("left_out"));
    assert!(mark(&r, "j7b")["why"].as_str().unwrap().contains("two tools in this job"));
    let _ = std::fs::remove_dir_all(&dir);
}

/// Post's write: only after the job has read the machine's list, only the posted tools, a dated
/// backup, a stamp naming the job with each change in inches, and the job's record of the list
/// brought up to what it wrote. A test post with nothing new writes nothing.
#[test]
fn making_the_job_current_writes_the_posted_pockets_stamps_and_backs_up() {
    let dir = folder("current");
    let f = dir.to_string_lossy().to_string();
    write_library(&dir, vec![tool("a", 1, "EM .5", 0.5 * INCH), tool("b", 2, "EM .25", 0.25 * INCH)]);
    let before = std::fs::read(dir.join("_VF2ss.json")).unwrap();
    let mut s = Session::default();
    let setup = job(&mut s);
    let tools = json!([
        linked("j1", 1, with(tool("x", 0, "EM .5", 0.5 * INCH), json!({"body_length": 1.375 * INCH})), "a", tool("a", 1, "EM .5", 0.5 * INCH)),
        tool("j2", 2, "EM .375", 0.375 * INCH),
        tool("j5", 5, "SPOT .5", 0.5 * INCH),
        tool("j9", 9, "EM .75", 0.75 * INCH),
    ]);
    run(&mut s, "cam.tools.add", json!({"tools": tools}));
    let posted = json!(["j1", "j2", "j5"]);
    // Never read: nothing is written, each change is named.
    let r = run(&mut s, "cam.tools.make_machine_current", json!({"folder": f, "setup": setup, "tools": posted, "job": "2-10865 OP50"}));
    assert_eq!(r["backup"], Value::Null, "{r}");
    assert_eq!(r["left_out"].as_array().unwrap().len(), 3, "{r}");
    assert_eq!(std::fs::read(dir.join("_VF2ss.json")).unwrap(), before);

    run(&mut s, "cam.tools.machine_seen", json!({"folder": f, "setup": setup}));
    let r = run(&mut s, "cam.tools.make_machine_current", json!({"folder": f, "setup": setup, "tools": posted, "job": "2-10865 OP50"}));
    assert_eq!(r["left_out"], json!([]), "{r}");
    let written: Vec<&str> = r["written"].as_array().unwrap().iter().map(|l| l.as_str().unwrap()).collect();
    assert_eq!(written, ["T1: stick-out 1.2500 -> 1.3750 in", "T2: EM .25 swapped for EM .375", "T5: loaded SPOT .5"]);
    let backup = std::path::PathBuf::from(r["backup"].as_str().unwrap());
    assert!(backup.starts_with(dir.join("backups")));
    assert_eq!(std::fs::read(&backup).unwrap(), before, "the backup is the list as it was");
    let lib = library(&dir);
    assert_eq!(
        (in_pocket(&lib, 1), in_pocket(&lib, 2), in_pocket(&lib, 5), in_pocket(&lib, 9)),
        (vec!["a".to_string()], vec!["j2".to_string()], vec!["j5".to_string()], vec![]),
        "only the posted tools"
    );
    let stick = lib["tools"].as_array().unwrap().iter().find(|t| t["id"] == json!("a")).unwrap()["body_length"].as_f64().unwrap();
    assert!((stick - 1.375 * INCH).abs() < 1e-9);
    assert_eq!(lib["set_by"]["job"], json!("2-10865 OP50"));
    assert_eq!(lib["set_by"]["changes"], json!(written));
    assert!(lib["set_by"]["at"].as_str().unwrap().ends_with('Z'));
    // The job agrees with the machine now: nothing left to write, and its edited tool is in step.
    let again = run(&mut s, "cam.tools.machine_loadout", json!({"folder": f, "setup": setup}));
    assert_eq!(mark(&again, "j1")["mark"], json!("same"), "{again}");
    let r = run(&mut s, "cam.tools.make_machine_current", json!({"folder": f, "setup": setup, "tools": posted, "job": "2-10865 OP50"}));
    assert_eq!((r["written"].clone(), r["backup"].clone()), (json!([]), Value::Null));
    let _ = std::fs::remove_dir_all(&dir);
}

/// Two jobs post the same machine one after the other with different tools in T5 (Verify Vera on
/// #587): the second sees T5 left out and named, never overwritten, until it reads the machine's
/// list again.
#[test]
fn a_pocket_another_job_changed_since_this_job_read_the_list_is_never_overwritten() {
    let dir = folder("race");
    let f = dir.to_string_lossy().to_string();
    write_library(&dir, vec![tool("a", 1, "EM .5", 0.5 * INCH)]);
    let mut first = Session::default();
    let mut second = Session::default();
    let one = job(&mut first);
    let two = job(&mut second);
    run(&mut first, "cam.tools.add", json!({"tools": [tool("x5", 5, "SPOT .5", 0.5 * INCH)]}));
    run(&mut second, "cam.tools.add", json!({"tools": [tool("y5", 5, "CHAMFER .5", 0.5 * INCH)]}));
    run(&mut first, "cam.tools.machine_seen", json!({"folder": f, "setup": one}));
    run(&mut second, "cam.tools.machine_seen", json!({"folder": f, "setup": two}));
    let r = run(&mut first, "cam.tools.make_machine_current", json!({"folder": f, "setup": one, "tools": ["x5"], "job": "first"}));
    assert_eq!(r["written"], json!(["T5: loaded SPOT .5"]));
    let r = run(&mut second, "cam.tools.make_machine_current", json!({"folder": f, "setup": two, "tools": ["y5"], "job": "second"}));
    assert_eq!(r["written"], json!([]), "{r}");
    assert!(r["left_out"][0]["why"].as_str().unwrap().contains("changed on the machine's list since this job read it"), "{r}");
    assert_eq!(in_pocket(&library(&dir), 5), ["x5"]);
    assert_eq!(library(&dir)["set_by"]["job"], json!("first"));
    // Having read the list again, the second job swaps it knowingly.
    run(&mut second, "cam.tools.machine_seen", json!({"folder": f, "setup": two}));
    let r = run(&mut second, "cam.tools.make_machine_current", json!({"folder": f, "setup": two, "tools": ["y5"], "job": "second"}));
    assert_eq!(r["written"], json!(["T5: SPOT .5 swapped for CHAMFER .5"]));
    assert_eq!(in_pocket(&library(&dir), 5), ["y5"]);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Job A reads the list, job B swaps T7, job A posts T5 and T7: T5 is written, T7 left out. Job
/// A's record of T7 stays what it saw, so its next Post leaves T7 out again and B's tool stays
/// (Verify Vera on #592).
#[test]
fn a_pocket_left_out_stays_left_out_on_the_next_post() {
    let dir = folder("left-stays");
    let f = dir.to_string_lossy().to_string();
    write_library(&dir, vec![tool("a7", 7, "EM .5", 0.5 * INCH)]);
    let mut a = Session::default();
    let mut b = Session::default();
    let sa = job(&mut a);
    let sb = job(&mut b);
    run(&mut a, "cam.tools.add", json!({"tools": [tool("x5", 5, "SPOT .5", 0.5 * INCH), tool("x7", 7, "EM .375", 0.375 * INCH)]}));
    run(&mut b, "cam.tools.add", json!({"tools": [tool("y7", 7, "EM .25", 0.25 * INCH)]}));
    run(&mut a, "cam.tools.machine_seen", json!({"folder": f, "setup": sa}));
    run(&mut b, "cam.tools.machine_seen", json!({"folder": f, "setup": sb}));
    let r = run(&mut b, "cam.tools.make_machine_current", json!({"folder": f, "setup": sb, "tools": ["y7"], "job": "B"}));
    assert_eq!(r["written"], json!(["T7: EM .5 swapped for EM .25"]), "{r}");
    for round in 0..2 {
        let r = run(&mut a, "cam.tools.make_machine_current", json!({"folder": f, "setup": sa, "tools": ["x5", "x7"], "job": "A"}));
        let left: Vec<&Value> = r["left_out"].as_array().unwrap().iter().collect();
        assert_eq!(left.len(), 1, "round {round}: {r}");
        assert_eq!(left[0]["tool"], json!("x7"), "round {round}: {r}");
        assert_eq!(in_pocket(&library(&dir), 7), ["y7"], "round {round}: B's tool stays");
    }
    assert_eq!(in_pocket(&library(&dir), 5), ["x5"]);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Job A loads T5 and is linked to the machine's copy. Job B edits its stick-out on the list. Job
/// A changes the diameter and posts: T5 is left out and B's stick-out stays. A tool that matches
/// a pocket's id with other settings but is not linked is never written either (Verify Vera on
/// #592).
#[test]
fn a_loaded_tool_is_linked_and_an_unlinked_one_is_never_written_blind() {
    let dir = folder("linked");
    let f = dir.to_string_lossy().to_string();
    write_library(&dir, vec![tool("m9", 9, "EM .75", 0.75 * INCH)]);
    let mut a = Session::default();
    let sa = job(&mut a);
    run(
        &mut a,
        "cam.tools.add",
        json!({"tools": [tool("x5", 5, "SPOT .5", 0.5 * INCH), with(tool("m9", 9, "EM .75", 0.75 * INCH), json!({"flutes": 4}))]}),
    );
    run(&mut a, "cam.tools.machine_seen", json!({"folder": f, "setup": sa}));
    let r = run(&mut a, "cam.tools.machine_loadout", json!({"folder": f, "setup": sa}));
    assert_eq!(mark(&r, "m9")["mark"], json!("left_out"), "{r}");
    assert!(mark(&r, "m9")["why"].as_str().unwrap().contains("not linked"), "{r}");
    let r = run(&mut a, "cam.tools.make_machine_current", json!({"folder": f, "setup": sa, "tools": ["x5", "m9"], "job": "A"}));
    assert_eq!(r["written"], json!(["T5: loaded SPOT .5"]), "{r}");
    let src = a.doc.manufacture.tool("x5").and_then(|t| t.source.clone()).expect("x5 is linked to the machine's copy");
    assert_eq!((src.library.as_str(), src.tool.as_str()), ("_VF2ss", "x5"));
    // Job B (a hand edit standing in for it) changes T5's stick-out on the list.
    let mut lib = library(&dir);
    for t in lib["tools"].as_array_mut().unwrap() {
        if t["id"] == json!("x5") {
            t["body_length"] = json!(1.5 * INCH);
        }
    }
    std::fs::write(dir.join("_VF2ss.json"), lib.to_string()).unwrap();
    if let Some(t) = Arc::make_mut(&mut a.doc_mut().manufacture).tools.iter_mut().find(|t| t.id == "x5") {
        t.diameter = 0.4 * INCH;
    }
    let r = run(&mut a, "cam.tools.make_machine_current", json!({"folder": f, "setup": sa, "tools": ["x5"], "job": "A"}));
    assert_eq!(r["written"], json!([]), "{r}");
    assert!(r["left_out"][0]["why"].as_str().unwrap().contains("take the machine's first"), "{r}");
    let now = library(&dir);
    let t5 = now["tools"].as_array().unwrap().iter().find(|t| t["id"] == json!("x5")).unwrap();
    assert!((t5["body_length"].as_f64().unwrap() - 1.5 * INCH).abs() < 1e-9, "B's stick-out stays");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Each edited mark names its settings in shop words and inches, and remembering the list is not
/// an undo step and leaves a saved design saved.
#[test]
fn edited_marks_name_their_changes_and_remembering_keeps_the_design_saved() {
    let dir = folder("changes");
    let f = dir.to_string_lossy().to_string();
    write_library(&dir, vec![tool("a", 1, "EM .5", 0.5 * INCH)]);
    let mut s = Session::default();
    let setup = job(&mut s);
    let j1 = linked("j1", 1, with(tool("x", 0, "EM .5", 0.5 * INCH), json!({"body_length": 1.375 * INCH})), "a", tool("a", 1, "EM .5", 0.5 * INCH));
    run(&mut s, "cam.tools.add", json!({"tools": [j1]}));
    let r = run(&mut s, "cam.tools.machine_loadout", json!({"folder": f, "setup": setup}));
    assert_eq!(mark(&r, "j1")["changes"], json!(["stick-out 1.2500 -> 1.3750 in"]), "{r}");
    s.saved = s.doc.clone();
    assert!(!s.is_dirty());
    let r = run(&mut s, "cam.tools.machine_seen", json!({"folder": f, "setup": setup}));
    assert_eq!(r["changed"], json!(true));
    assert!(!s.is_dirty(), "remembering what was seen is not an edit");
    assert!(!super::COMMANDS.iter().find(|c| c.id == "cam.tools.machine_seen").unwrap().undoable);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A job tool linked to its master library (the shop's K: library, George 2026-12-08) keeps that
/// link when the machine takes it, is matched to the machine's copy by the master's id (never a
/// swap of itself), writes only its own changes, and is left out when the machine's list and the
/// job changed the same setting (Verify Vera on #592).
#[test]
fn a_tool_linked_to_its_master_library_keeps_that_link_on_the_machine() {
    let dir = folder("master-link");
    let f = dir.to_string_lossy().to_string();
    write_library(&dir, vec![tool("a", 1, "EM .5", 0.5 * INCH)]);
    let mut s = Session::default();
    let setup = job(&mut s);
    let master = tool("m5", 7, "SPOT .5", 0.5 * INCH);
    let t = with(tool("j5", 5, "SPOT .5", 0.5 * INCH), json!({"source": {"library": "Shop Library", "tool": "m5", "synced": master}}));
    run(&mut s, "cam.tools.add", json!({"tools": [t]}));
    run(&mut s, "cam.tools.machine_seen", json!({"folder": f, "setup": setup}));
    let r = run(&mut s, "cam.tools.make_machine_current", json!({"folder": f, "setup": setup, "tools": ["j5"], "job": "A"}));
    assert_eq!(r["written"], json!(["T5: loaded SPOT .5"]), "{r}");
    assert_eq!(in_pocket(&library(&dir), 5), ["m5"], "the machine's copy carries the master's id");
    let src = s.doc.manufacture.tool("j5").and_then(|t| t.source.clone()).expect("still linked");
    assert_eq!((src.library.as_str(), src.tool.as_str()), ("Shop Library", "m5"), "the master link is kept");
    let r = run(&mut s, "cam.tools.machine_loadout", json!({"folder": f, "setup": setup}));
    assert_eq!(mark(&r, "j5")["mark"], json!("same"), "never a swap of itself: {r}");
    // The job's own change is written; the master link still stands.
    let set_stick = |s: &mut Session, v: f64| {
        if let Some(t) = Arc::make_mut(&mut s.doc_mut().manufacture).tools.iter_mut().find(|t| t.id == "j5") {
            t.body_length = v;
        }
    };
    set_stick(&mut s, 1.375 * INCH);
    let r = run(&mut s, "cam.tools.make_machine_current", json!({"folder": f, "setup": setup, "tools": ["j5"], "job": "A"}));
    assert_eq!(r["written"], json!(["T5: stick-out 1.2500 -> 1.3750 in"]), "{r}");
    assert_eq!(s.doc.manufacture.tool("j5").and_then(|t| t.source.clone()).map(|src| src.library), Some("Shop Library".to_string()));
    // Both sides change the stick-out: left out, the machine's value stays.
    let mut lib = library(&dir);
    for t in lib["tools"].as_array_mut().unwrap() {
        if t["id"] == json!("m5") {
            t["body_length"] = json!(1.5 * INCH);
        }
    }
    std::fs::write(dir.join("_VF2ss.json"), lib.to_string()).unwrap();
    set_stick(&mut s, 1.625 * INCH);
    let r = run(&mut s, "cam.tools.make_machine_current", json!({"folder": f, "setup": setup, "tools": ["j5"], "job": "A"}));
    assert_eq!(r["written"], json!([]), "{r}");
    assert!(r["left_out"][0]["why"].as_str().unwrap().contains("changed on the machine's list and in this job"), "{r}");
    let t5 = library(&dir)["tools"].as_array().unwrap().iter().find(|t| t["id"] == json!("m5")).cloned().unwrap();
    assert!((t5["body_length"].as_f64().unwrap() - 1.5 * INCH).abs() < 1e-9);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_stamps_time_is_rfc_3339_utc() {
    assert_eq!(super::utc_text(0), "1970-01-01T00:00:00Z");
    assert_eq!(super::utc_text(951_782_400), "2000-02-29T00:00:00Z");
    assert_eq!(super::utc_text(1_798_225_440), "2026-12-25T19:04:00Z");
}
