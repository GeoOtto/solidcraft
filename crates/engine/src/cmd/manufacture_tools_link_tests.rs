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

/// `t` with `changes` laid over it.
fn with(mut t: Value, changes: Value) -> Value {
    if let (Some(a), Some(b)) = (t.as_object_mut(), changes.as_object()) {
        a.extend(b.clone());
    }
    t
}

/// A job tool `id` (T`number`) linked to `master` in `library`, taken when it read `synced`.
fn linked(id: &str, number: u32, job: Value, library: &str, master: &str, synced: Value) -> Value {
    with(
        job,
        json!({"id": id, "number": number, "length_offset": number, "diameter_offset": number,
        "source": {"library": library, "tool": master, "synced": synced}}),
    )
}

fn folder(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("solidcraft-cam-linked-tools-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn write_library(dir: &std::path::Path, name: &str, tools: Vec<Value>) {
    let text = json!({"format": "solidcraft-tool-library/1", "name": name, "source": null, "tools": tools}).to_string();
    std::fs::write(dir.join(format!("{name}.json")), text).unwrap();
}

fn library_tools(dir: &std::path::Path, name: &str) -> Vec<Value> {
    let v: Value = serde_json::from_slice(&std::fs::read(dir.join(format!("{name}.json"))).unwrap()).unwrap();
    v["tools"].as_array().cloned().unwrap_or_default()
}

fn status<'a>(drift: &'a Value, tool: &str) -> &'a Value {
    drift["tools"].as_array().and_then(|t| t.iter().find(|x| x["tool"] == json!(tool))).unwrap_or(&Value::Null)
}

fn job_tool(s: &mut Session, id: &str) -> Value {
    let p = run(s, "cam.program", json!({}));
    p["program"]["tools"].as_array().and_then(|t| t.iter().find(|x| x["id"] == json!(id)).cloned()).unwrap_or(Value::Null)
}

#[test]
fn each_linked_tool_shows_which_side_changed_what() {
    let dir = folder("drift");
    let base = tool("m1", 1, "EM 1/2", 12.7);
    write_library(
        &dir,
        "_VF2ss",
        vec![
            base.clone(),
            with(tool("m2", 2, "EM 1/4", 6.35), json!({"flute_length": 30.0})),
            with(tool("m3", 3, "EM 3/8", 9.525), json!({"flutes": 4})),
            with(tool("m4", 4, "BM .5", 12.7), json!({"flutes": 2})),
            tool("m5", 5, "DR 8.1", 8.1),
        ],
    );
    let mut s = Session::default();
    let f = dir.to_string_lossy().to_string();
    run(
        &mut s,
        "cam.tools.add",
        json!({"tools": [
            linked("same", 1, base.clone(), "_VF2ss", "m1", base.clone()),
            linked("job", 2, with(tool("x", 0, "EM 1/4", 6.35), json!({"coolant": "mist"})), "_VF2ss", "m2", tool("m2", 2, "EM 1/4", 6.35)),
            linked("master", 3, tool("x", 0, "EM 3/8", 9.525), "_VF2ss", "m3", tool("m3", 3, "EM 3/8", 9.525)),
            linked("clash", 4, with(tool("x", 0, "BM .5", 12.7), json!({"flutes": 6, "coolant": "mist"})), "_VF2ss", "m4", tool("m4", 4, "BM .5", 12.7)),
            linked("gone", 6, tool("x", 0, "EM 1", 25.4), "_VF2ss", "m9", tool("m9", 6, "EM 1", 25.4)),
            linked("design", 7, tool("x", 0, "EM 1", 25.4), "jobs/plate.solidcraft", "a", tool("a", 7, "EM 1", 25.4)),
            linked("nolib", 8, tool("x", 0, "EM 1", 25.4), "UMC500", "a", tool("a", 8, "EM 1", 25.4)),
            tool("plain", 9, "EM 1", 25.4),
        ]}),
    );
    let d = run(&mut s, "cam.tools.drift", json!({"folder": f}));
    assert_eq!(d["tools"].as_array().map(Vec::len), Some(7), "an unlinked tool is left out: {d}");
    assert_eq!(status(&d, "same")["status"], json!("same"));
    let job = status(&d, "job");
    assert_eq!(
        (job["status"].clone(), job["job"].clone(), job["master_changed"].clone()),
        (json!("both_changed"), json!(["coolant"]), json!(["flute_length"]))
    );
    let master = status(&d, "master");
    assert_eq!((master["status"].clone(), master["master_changed"].clone()), (json!("master_changed"), json!(["flutes"])));
    let clash = status(&d, "clash");
    assert_eq!(
        (clash["status"].clone(), clash["conflict"].clone(), clash["job"].clone()),
        (json!("conflict"), json!(["flutes"]), json!(["coolant"]))
    );
    assert_eq!(status(&d, "gone")["status"], json!("master_gone"));
    assert_eq!(status(&d, "design")["status"], json!("unread"));
    assert_eq!(status(&d, "nolib")["status"], json!("unread"));
    assert!(status(&d, "nolib")["reason"].as_str().is_some_and(|r| r.contains("UMC500")));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn taking_the_master_moves_only_its_changes_and_can_be_undone() {
    let dir = folder("take");
    write_library(&dir, "lib", vec![with(tool("m", 1, "EM 1/2", 12.7), json!({"flutes": 4, "flute_length": 30.0}))]);
    let mut s = Session::default();
    let f = dir.to_string_lossy().to_string();
    let job = with(tool("x", 0, "EM 1/2", 12.7), json!({"coolant": "mist", "flutes": 5}));
    run(&mut s, "cam.tools.add", json!({"tools": [linked("t", 7, job, "lib", "m", tool("m", 1, "EM 1/2", 12.7))]}));
    let r = run(&mut s, "cam.tools.take_master", json!({"folder": f, "tool": "t"}));
    assert_eq!(r["fields"], json!(["flute_length", "flutes"]), "a setting changed on both sides takes the master's: {r}");
    assert_eq!(r["kept"], json!(["coolant"]));
    let t = job_tool(&mut s, "t");
    assert_eq!(
        (t["number"].clone(), t["flutes"].clone(), t["flute_length"].clone(), t["coolant"].clone()),
        (json!(7), json!(4), json!(30.0), json!("mist"))
    );
    assert_eq!(t["source"]["synced"]["flutes"], json!(4), "the link now remembers the master as taken");
    let d = run(&mut s, "cam.tools.drift", json!({"folder": f}));
    assert_eq!((status(&d, "t")["status"].clone(), status(&d, "t")["job"].clone()), (json!("job_changed"), json!(["coolant"])));
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(job_tool(&mut s, "t")["flutes"], json!(5));
    assert!(s.execute("cam.tools.take_master", &json!({"folder": f, "tool": "nope"})).is_err());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn sending_to_the_master_backs_up_and_keeps_everyone_elses_changes() {
    let dir = folder("send");
    let other = with(tool("o", 2, "EM 1/4", 6.35), json!({"flutes": 2}));
    write_library(&dir, "lib", vec![with(tool("m", 1, "EM 1/2", 12.7), json!({"flute_length": 30.0})), other.clone()]);
    let before = std::fs::read(dir.join("lib.json")).unwrap();
    let mut s = Session::default();
    let f = dir.to_string_lossy().to_string();
    let job = with(tool("x", 0, "EM 1/2", 12.7), json!({"coolant": "mist", "flutes": 4}));
    run(&mut s, "cam.tools.add", json!({"tools": [linked("t", 7, job, "lib", "m", tool("m", 1, "EM 1/2", 12.7))]}));
    let r = run(&mut s, "cam.tools.send_master", json!({"folder": f, "tool": "t"}));
    assert_eq!(r["fields"], json!(["flutes", "coolant"]), "{r}");
    let tools = library_tools(&dir, "lib");
    let m = tools.iter().find(|t| t["id"] == json!("m")).unwrap();
    assert_eq!(
        (m["number"].clone(), m["flutes"].clone(), m["coolant"].clone()),
        (json!(1), json!(4), json!("mist")),
        "the master keeps its T number"
    );
    assert_eq!(m["flute_length"], json!(30.0), "the master's own change stays");
    assert!(m.get("source").is_none_or(Value::is_null), "a library tool is never linked");
    assert_eq!(tools.iter().find(|t| t["id"] == json!("o")).unwrap()["flutes"], json!(2), "other tools stay");
    let backup = std::path::PathBuf::from(r["backup"].as_str().unwrap());
    assert!(backup.starts_with(dir.join("backups")));
    assert_eq!(std::fs::read(&backup).unwrap(), before, "the backup is the library as it was");
    let d = run(&mut s, "cam.tools.drift", json!({"folder": f}));
    assert_eq!((status(&d, "t")["status"].clone(), status(&d, "t")["master_changed"].clone()), (json!("master_changed"), json!(["flute_length"])));
    // Nothing left to send.
    run(&mut s, "cam.tools.take_master", json!({"folder": f, "tool": "t"}));
    assert!(s.execute("cam.tools.send_master", &json!({"folder": f, "tool": "t"})).is_err());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_setting_changed_on_both_sides_or_an_unreadable_tool_is_never_sent() {
    let dir = folder("refuse");
    write_library(&dir, "lib", vec![with(tool("m", 1, "EM 1/2", 12.7), json!({"flutes": 4}))]);
    write_library(&dir, "broken", vec![tool("m", 1, "EM 1/2", 12.7), json!({"id": "bad"})]);
    let mut s = Session::default();
    let f = dir.to_string_lossy().to_string();
    let job = with(tool("x", 0, "EM 1/2", 12.7), json!({"flutes": 5}));
    run(
        &mut s,
        "cam.tools.add",
        json!({"tools": [
            linked("t", 7, job.clone(), "lib", "m", tool("m", 1, "EM 1/2", 12.7)),
            linked("b", 8, job, "broken", "m", tool("m", 1, "EM 1/2", 12.7)),
            tool("plain", 9, "EM 1", 25.4),
        ]}),
    );
    let lib = std::fs::read(dir.join("lib.json")).unwrap();
    let e = s.execute("cam.tools.send_master", &json!({"folder": f, "tool": "t"})).unwrap_err().to_string();
    assert!(e.contains("flutes"), "the clash is named: {e}");
    assert_eq!(std::fs::read(dir.join("lib.json")).unwrap(), lib, "the library is untouched");
    let broken = std::fs::read(dir.join("broken.json")).unwrap();
    assert!(s.execute("cam.tools.send_master", &json!({"folder": f, "tool": "b"})).is_err(), "writing would drop the tool it can't read");
    assert_eq!(std::fs::read(dir.join("broken.json")).unwrap(), broken);
    assert!(s.execute("cam.tools.send_master", &json!({"folder": f, "tool": "plain"})).is_err());
    assert!(!dir.join("backups").exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_hostile_link_is_refused() {
    let mut s = Session::default();
    let base = tool("m", 1, "EM 1/2", 12.7);
    for bad in [
        linked("t", 1, base.clone(), "", "m", base.clone()),
        linked("t", 1, base.clone(), &"x".repeat(5000), "m", base.clone()),
        linked("t", 1, base.clone(), "lib", " ", base.clone()),
        linked("t", 1, base.clone(), "lib", "m", with(base.clone(), json!({"diameter": -1.0}))),
        linked("t", 1, base.clone(), "lib", "m", linked("m", 1, base.clone(), "lib", "m", base.clone())),
        linked("t", 1, base.clone(), "li\nb", "m", base.clone()),
        linked("t", 1, base.clone(), "lib", "m\u{7}", base.clone()),
        linked("t", 1, base.clone(), "lib", "m", with(base.clone(), json!({"diameter": null}))),
    ] {
        assert!(s.execute("cam.tools.add", &json!({"tools": [bad]})).is_err());
    }
}

#[test]
fn tools_are_copied_or_moved_between_libraries_and_from_the_job() {
    let dir = folder("copy");
    write_library(&dir, "a", vec![tool("m1", 1, "EM 1/2", 12.7), tool("m2", 2, "EM 1/4", 6.35)]);
    write_library(&dir, "b", vec![tool("m1", 5, "EM 1", 25.4)]);
    let mut s = Session::default();
    let f = dir.to_string_lossy().to_string();
    // A copy into a library that has the id already gets a new one; the source keeps its tool.
    let r = run(&mut s, "cam.tools.library_copy", json!({"folder": f, "from": "a", "to": "b", "tools": ["m1"]}));
    assert_eq!(r["tools"], json!(["m1-copy"]), "{r}");
    assert_eq!(library_tools(&dir, "a").len(), 2);
    assert_eq!(library_tools(&dir, "b").len(), 2);
    assert_eq!(r["backups"].as_array().map(Vec::len), Some(1));
    // A move keeps the id, and this job's tool linked to it follows it.
    run(&mut s, "cam.tools.add", json!({"tools": [linked("t", 3, tool("x", 0, "EM 1/4", 6.35), "a", "m2", tool("m2", 2, "EM 1/4", 6.35))]}));
    let r = run(&mut s, "cam.tools.library_copy", json!({"folder": f, "from": "a", "to": "b", "tools": ["m2"], "remove": true}));
    assert_eq!((r["tools"].clone(), r["backups"].as_array().map(Vec::len)), (json!(["m2"]), Some(2)));
    assert!(library_tools(&dir, "a").iter().all(|t| t["id"] != json!("m2")));
    assert!(library_tools(&dir, "b").iter().any(|t| t["id"] == json!("m2")));
    assert_eq!(job_tool(&mut s, "t")["source"]["library"], json!("b"));
    let d = run(&mut s, "cam.tools.drift", json!({"folder": f}));
    assert_eq!(status(&d, "t")["status"], json!("same"));
    // A move onto an id the library has is refused, and nothing is written.
    let b = std::fs::read(dir.join("b.json")).unwrap();
    assert!(s.execute("cam.tools.library_copy", &json!({"folder": f, "from": "b", "to": "a", "tools": ["m1"], "remove": true})).is_err());
    assert_eq!(std::fs::read(dir.join("b.json")).unwrap(), b);
    // A job tool copied into a library is linked to its copy.
    run(&mut s, "cam.tools.add", json!({"tools": [tool("j", 9, "BM .25", 6.35)]}));
    let r = run(&mut s, "cam.tools.library_copy", json!({"folder": f, "to": "a", "tools": ["j"]}));
    assert_eq!(r["tools"], json!(["j"]));
    let j = job_tool(&mut s, "j");
    assert_eq!((j["source"]["library"].clone(), j["source"]["tool"].clone()), (json!("a"), json!("j")));
    let d = run(&mut s, "cam.tools.drift", json!({"folder": f}));
    assert_eq!(status(&d, "j")["status"], json!("same"));
    for bad in [
        json!({"folder": f, "to": "a", "tools": ["j"], "remove": true}),
        json!({"folder": f, "from": "a", "to": "a", "tools": ["j"]}),
        json!({"folder": f, "from": "a", "to": "b", "tools": []}),
        json!({"folder": f, "from": "a", "to": "b", "tools": ["nope"]}),
        json!({"folder": f, "from": "a", "to": "../b", "tools": ["j"]}),
    ] {
        assert!(s.execute("cam.tools.library_copy", &bad).is_err(), "{bad}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn another_job_file_is_a_library_its_tools_are_taken_or_copied_never_written() {
    let dir = folder("design");
    std::fs::create_dir_all(dir.join("jobs")).unwrap();
    write_library(&dir, "shared", vec![]);
    // The other job: two tools, one of them linked to a library of its own.
    let other = dir.join("jobs/plate.sc");
    let mut o = Session::default();
    run(
        &mut o,
        "cam.tools.add",
        json!({"tools": [
            with(tool("p1", 1, "EM 1/2", 12.7), json!({"flutes": 4})),
            linked("p2", 2, tool("x", 0, "DR 8.1", 8.1), "shared", "zz", tool("zz", 2, "DR 8.1", 8.1)),
        ]}),
    );
    run(&mut o, "file.save", json!({"path": other.to_string_lossy()}));
    let before = std::fs::read(&other).unwrap();
    // This job, saved beside it, reads it as a library and links to it by a relative path.
    let mut s = Session::default();
    run(&mut s, "file.save", json!({"path": dir.join("job.sc").to_string_lossy()}));
    let lib = run(&mut s, "cam.tools.design_library", json!({"path": other.to_string_lossy()}));
    assert_eq!((lib["library"].clone(), lib["name"].clone(), lib["left_out"].clone()), (json!("jobs/plate.sc"), json!("plate"), json!(0)), "{lib}");
    assert_eq!(lib["tools"].as_array().map(Vec::len), Some(2));
    assert!(lib["tools"][1].get("source").is_none_or(Value::is_null), "its own links are not carried");
    let master = lib["tools"][0].clone();
    run(&mut s, "cam.tools.add", json!({"tools": [linked("t", 5, with(master.clone(), json!({"coolant": "mist"})), "jobs/plate.sc", "p1", master)]}));
    let f = dir.to_string_lossy().to_string();
    let d = run(&mut s, "cam.tools.drift", json!({"folder": ""}));
    assert_eq!((status(&d, "t")["status"].clone(), status(&d, "t")["job"].clone()), (json!("job_changed"), json!(["coolant"])), "{d}");
    // Sending to a job file is refused; copying its tools into a shared library is not.
    assert!(s.execute("cam.tools.send_master", &json!({"folder": f, "tool": "t"})).is_err());
    assert!(
        s.execute("cam.tools.library_copy", &json!({"folder": f, "from": "jobs/plate.sc", "to": "shared", "tools": ["p1"], "remove": true})).is_err()
    );
    run(&mut s, "cam.tools.library_copy", json!({"folder": f, "from": "jobs/plate.sc", "to": "shared", "tools": ["p1"]}));
    assert!(library_tools(&dir, "shared").iter().any(|t| t["id"] == json!("p1")));
    assert_eq!(std::fs::read(&other).unwrap(), before, "the other job is never written");
    // The open job is not its own library, and only job files are.
    assert!(s.execute("cam.tools.design_library", &json!({"path": dir.join("job.sc").to_string_lossy()})).is_err());
    assert!(s.execute("cam.tools.design_library", &json!({"path": dir.join("shared.json").to_string_lossy()})).is_err());
    assert!(s.execute("cam.tools.design_library", &json!({"path": dir.join("missing.sc").to_string_lossy()})).is_err());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn only_a_change_of_cutting_settings_makes_toolpaths_out_of_date() {
    use crate::cmd::manufacture_toolpath::tests::{add_op, floor_face, passes, plate};
    let dir = folder("stale");
    let (mut s, setup) = plate();
    let f = dir.to_string_lossy().to_string();
    write_library(&dir, "lib", vec![]);
    let floor = floor_face(&s);
    let op = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [floor], "passes": passes(20.0, 15.0)}));
    let reused = |s: &mut Session| run(s, "cam.operation.generate", json!({"operation": op}))["generated"][0]["reused"].clone();
    run(&mut s, "cam.operation.generate", json!({"operation": op}));
    // Saving the job's tool into a library links it: nothing it cuts changes.
    run(&mut s, "cam.tools.library_copy", json!({"folder": f, "to": "lib", "tools": ["T1"]}));
    assert!(job_tool(&mut s, "T1")["source"].is_object());
    assert_eq!(reused(&mut s), json!(true), "linking leaves the toolpath current");
    // A change sent to the library: the job's tool cuts as it did.
    let resharpened = with(job_tool(&mut s, "T1"), json!({"description": "10 mm 3 flute (resharpened)"}));
    run(&mut s, "cam.tools.add", json!({"tools": [resharpened]}));
    run(&mut s, "cam.operation.generate", json!({"operation": op}));
    run(&mut s, "cam.tools.send_master", json!({"folder": f, "tool": "T1"}));
    assert_eq!(reused(&mut s), json!(true), "sending leaves the toolpath current");
    // The library's tool gets more flutes; taking it changes what the job's tool cuts with.
    let mut lib = library_tools(&dir, "lib");
    lib[0]["flutes"] = json!(4);
    write_library(&dir, "lib", lib);
    let r = run(&mut s, "cam.tools.take_master", json!({"folder": f, "tool": "T1"}));
    assert_eq!((r["fields"].clone(), r["replaced"].clone()), (json!(["flutes"]), json!([])));
    assert_eq!(reused(&mut s), json!(false), "taking the master's settings makes it out of date");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_library_name_a_windows_share_would_take_for_a_device_is_never_written() {
    let dir = folder("device");
    let mut s = Session::default();
    let f = dir.to_string_lossy().to_string();
    run(&mut s, "cam.tools.add", json!({"tools": [tool("j", 9, "BM .25", 6.35)]}));
    for name in ["NUL", "com1", "LPT9.json", "Con.txt", "a*b", "a?b", "a\"b", "a<b", "a>b", "a|b", "lib.", "lib "] {
        assert!(s.execute("cam.tools.library_copy", &json!({"folder": f, "to": name, "tools": ["j"]})).is_err(), "{name:?}");
    }
    run(&mut s, "cam.tools.add", json!({"tools": [linked("t", 1, tool("x", 0, "EM", 6.0), "NUL", "m", tool("m", 1, "EM", 6.0))]}));
    let d = run(&mut s, "cam.tools.drift", json!({"folder": f}));
    assert_eq!(status(&d, "t")["status"], json!("unread"));
    assert!(s.execute("cam.tools.send_master", &json!({"folder": f, "tool": "t"})).is_err());
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0, "nothing was written");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_new_tool_library_is_empty_and_never_takes_the_place_of_one() {
    let dir = folder("new");
    let shop = dir.to_string_lossy().to_string();
    let mut s = Session::default();
    let made = run(&mut s, "cam.tools.library_new", json!({"folder": shop, "name": " VF-3 No. 2 "}));
    assert_eq!(made["library"], "VF-3 No. 2");
    assert!(library_tools(&dir, "VF-3 No. 2").is_empty());
    // Tools go in it as in any other.
    write_library(&dir, "Old", vec![tool("a", 3, "1/2 end mill", 12.7)]);
    run(&mut s, "cam.tools.library_copy", json!({"folder": shop, "from": "Old", "to": "VF-3 No. 2", "tools": ["a"]}));
    assert_eq!(library_tools(&dir, "VF-3 No. 2").len(), 1);
    for name in ["VF-3 No. 2", "vf-3 no. 2", "old", "", "a/b", "shop-defaults"] {
        assert!(s.execute("cam.tools.library_new", &json!({"folder": shop, "name": name})).is_err(), "{name:?}");
    }
    assert_eq!(library_tools(&dir, "VF-3 No. 2").len(), 1, "the one there keeps its tools");
    assert!(s.execute("cam.tools.library_new", &json!({"folder": dir.join("gone").to_string_lossy(), "name": "New"})).is_err());
    let _ = std::fs::remove_dir_all(&dir);
}
