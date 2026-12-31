//! The shop's machine list on disk: a machine added, changed, removed and put back, two PCs at
//! once, what a setup and Post then see, and a program that keeps its own copy.

use serde_json::Value;
use solidcraft_derive::json;

use super::*;

const IN: f64 = 25.4;

fn run(s: &mut Session, id: &str, params: Value) -> Value {
    s.execute(id, &params).unwrap_or_else(|e| panic!("{id} {params}: {e}"))
}

fn refused(s: &mut Session, id: &str, params: Value) -> String {
    match s.execute(id, &params) {
        Ok(v) => panic!("{id} {params} went through: {v}"),
        Err(e) => e.to_string(),
    }
}

fn folder() -> (tempfile::TempDir, String) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_string_lossy().into_owned();
    (dir, path)
}

fn names(v: &Value) -> Vec<String> {
    v["machines"].as_array().unwrap().iter().map(|m| m["name"].as_str().unwrap().to_string()).collect()
}

fn one<'a>(v: &'a Value, id: &str) -> &'a Value {
    v["machines"].as_array().unwrap().iter().find(|m| m["machine"]["id"] == id || m["id"] == id).unwrap_or_else(|| panic!("no {id} in {v}"))
}

fn new_mill(name: &str) -> Value {
    json!({
        "based_on": "haas-vf-2ss", "name": name, "travel": [50.0 * IN, 20.0 * IN, 25.0 * IN],
        "table": {"size": [52.0 * IN, 18.0 * IN], "below_spindle": 29.0 * IN}, "tool_library": "New mill",
    })
}

#[test]
fn an_empty_folder_has_the_built_in_machines_and_nothing_is_written() {
    let (dir, at) = folder();
    let mut s = Session::default();
    let l = run(&mut s, "cam.machines.library", json!({"folder": at}));
    assert_eq!(names(&l), shop_machines().iter().map(|m| machine_shown_name(&m.id, &m.name).to_string()).collect::<Vec<_>>());
    assert!(l["machines"].as_array().unwrap().iter().all(|m| m["post_proved"] == json!(true) && m["added"] == json!(false)));
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    assert!(refused(&mut s, "cam.machines.library", json!({"folder": format!("{at}/gone")})).contains("not a folder"));
}

#[test]
fn an_added_machine_goes_in_a_setup_and_says_its_post_is_not_proved_until_it_is() {
    let (dir, at) = folder();
    let mut s = Session::default();
    let saved = run(&mut s, "cam.machines.save", json!({"folder": at, "machine": new_mill("Second mill")}));
    assert_eq!((&saved["machine"], &saved["replaced"]), (&json!("second-mill"), &json!(false)));
    // Another PC reads it.
    let mut other = Session::default();
    let l = run(&mut other, "cam.machines.library", json!({"folder": at}));
    let m = one(&l, "second-mill").clone();
    assert_eq!((&m["added"], &m["post_proved"], &m["hash"]), (&json!(true), &json!(false), &saved["hash"]));
    assert_eq!(m["machine"]["max_spindle_rpm"], json!(12_000.0), "from the one it started as");
    run(&mut other, "solid.box", json!({"length": 40, "width": 30, "height": 20}));
    run(&mut other, "cam.setup.create", json!({"machine": "second-mill"}));
    let copy = other.doc.manufacture.machines[0].clone();
    assert_eq!((copy.travel('X'), copy.post.as_str()), (Some(50.0 * IN), "haas-ngc"));
    assert!(unproved_line(&other, &copy).unwrap().contains("Second mill"));
    // Proved, at this post and setter.
    run(&mut other, "cam.machines.prove", json!({"folder": at, "id": "second-mill", "proved": true, "by": "Someone", "was": m["hash"]}));
    assert_eq!(unproved_line(&other, &copy), None);
    let l = run(&mut s, "cam.machines.library", json!({"folder": at}));
    let m = one(&l, "second-mill").clone();
    assert_eq!((&m["post_proved"], &m["machine"]["proved"]["by"]), (&json!(true), &json!("Someone")));
    // A new name leaves it proved, taking the tool setter away doesn't, and a copy never is.
    let mut e = m["machine"].clone();
    e["name"] = json!("Third mill");
    let saved = run(&mut s, "cam.machines.save", json!({"folder": at, "machine": e, "was": m["hash"]}));
    assert_eq!(one(&run(&mut s, "cam.machines.library", json!({"folder": at})), "second-mill")["post_proved"], json!(true));
    e["tool_setter"] = json!(false);
    run(&mut s, "cam.machines.save", json!({"folder": at, "machine": e, "was": saved["hash"]}));
    assert_eq!(one(&run(&mut s, "cam.machines.library", json!({"folder": at})), "second-mill")["post_proved"], json!(false));
    e.as_object_mut().unwrap().remove("id");
    e["name"] = json!("A copy");
    run(&mut s, "cam.machines.save", json!({"folder": at, "machine": e}));
    assert_eq!(one(&run(&mut s, "cam.machines.library", json!({"folder": at})), "a-copy")["post_proved"], json!(false));
    // Each save after the first kept the file as it was.
    assert!(dir.path().join("machines.json.bak").is_file());
    let dated =
        std::fs::read_dir(dir.path().join("backups")).unwrap().flatten().filter(|f| f.file_name().to_string_lossy().starts_with("machines ")).count();
    assert_eq!(dated, 4);
}

#[test]
fn a_program_keeps_its_machine_until_it_takes_the_changed_one() {
    let (_dir, at) = folder();
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 40, "width": 30, "height": 20}));
    run(&mut s, "cam.setup.create", json!({"machine": "haas-vf-9"}));
    let newer = |s: &mut Session| one(&run(s, "cam.machines.shop", json!({})), "haas-vf-9")["newer"].clone();
    let l = run(&mut s, "cam.machines.library", json!({"folder": at}));
    assert_eq!(newer(&mut s), json!(false));
    let m = one(&l, "haas-vf-9").clone();
    let mut e = m["machine"].clone();
    e["name"] = json!("The big one");
    e["max_spindle_rpm"] = json!(7500.0);
    run(&mut s, "cam.machines.save", json!({"folder": at, "machine": e, "was": m["hash"]}));
    assert_eq!((newer(&mut s), s.doc.manufacture.machines[0].max_spindle_rpm), (json!(true), 8100.0));
    assert_eq!(run(&mut s, "cam.machine.update", json!({"machine": "haas-vf-9"}))["updated"], json!(true));
    let now = &s.doc.manufacture.machines[0];
    assert_eq!((now.name.as_str(), now.max_spindle_rpm, now.rapid_feed), ("The big one", 7500.0, 600.0 * IN));
    assert_eq!(newer(&mut s), json!(false));
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(s.doc.manufacture.machines[0].max_spindle_rpm, 8100.0);
    // Only what was changed is in the file, so a better built-in still reaches the rest.
    let file: Value = serde_json::from_slice(&file_in(&at).unwrap().unwrap()).unwrap();
    assert_eq!(file["machines"], json!([{"id": "haas-vf-9", "based_on": "haas-vf-9", "name": "The big one", "max_spindle_rpm": 7500.0}]));
}

#[test]
fn a_program_saved_under_a_machines_older_name_is_not_told_to_update_for_it() {
    let (_dir, at) = folder();
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 40, "width": 30, "height": 20}));
    run(&mut s, "cam.setup.create", json!({"machine": "haas-vm-3-2013"}));
    let m = one(&run(&mut s, "cam.machines.library", json!({"folder": at})), "haas-vm-3-2013").clone();
    assert_ne!(m["machine"]["name"], json!(s.doc.manufacture.machines[0].name));
    run(&mut s, "cam.machines.save", json!({"folder": at, "machine": m["machine"], "was": m["hash"]}));
    let shop = run(&mut s, "cam.machines.shop", json!({}));
    assert_eq!(one(&shop, "haas-vm-3-2013")["newer"], json!(false));
}

#[test]
fn a_removed_machine_leaves_every_list_but_not_the_program_and_comes_back_as_it_was() {
    let (_dir, at) = folder();
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 40, "width": 30, "height": 20}));
    run(&mut s, "cam.machines.save", json!({"folder": at, "machine": new_mill("Second mill")}));
    run(&mut s, "cam.setup.create", json!({"machine": "second-mill"}));
    let before = file_in(&at).unwrap();
    let gone = run(&mut s, "cam.machines.remove", json!({"folder": at, "id": "second-mill"}));
    let off = run(&mut s, "cam.machines.remove", json!({"folder": at, "id": "haas-vm-6"}));
    assert_eq!(off["entry"], Value::Null);
    let l = run(&mut s, "cam.machines.library", json!({"folder": at}));
    assert_eq!(
        (l["machines"].as_array().unwrap().len(), &l["removed"]),
        (shop_machines().len() - 1, &json!([{"id": "haas-vm-6", "name": "Haas VM-6"}]))
    );
    assert_eq!(s.doc.manufacture.setups[0].machine.as_deref(), Some("second-mill"));
    assert_eq!(s.doc.manufacture.machines[0].travel('X'), Some(50.0 * IN));
    assert!(refused(&mut s, "cam.setup.create", json!({"machine": "haas-vm-6"})).contains("haas-vm-6"));
    run(&mut s, "cam.machines.restore", json!({"folder": at, "id": "haas-vm-6"}));
    run(&mut s, "cam.machines.restore", json!({"folder": at, "id": "second-mill", "entry": gone["entry"]}));
    let entries = |b: Option<Vec<u8>>| library::read(&b.unwrap()).unwrap();
    assert_eq!(entries(file_in(&at).unwrap()), entries(before));
    assert!(refused(&mut s, "cam.machines.restore", json!({"folder": at, "id": "haas-vm-6"})).contains("already"));
}

#[test]
fn a_change_made_on_another_pc_is_never_written_over() {
    let (_dir, at) = folder();
    let (mut a, mut b) = (Session::default(), Session::default());
    run(&mut a, "cam.machines.save", json!({"folder": at, "machine": new_mill("Second mill")}));
    let seen = one(&run(&mut b, "cam.machines.library", json!({"folder": at})), "second-mill").clone();
    let mut e = seen["machine"].clone();
    e["max_feed"] = json!(9000.0);
    run(&mut a, "cam.machines.save", json!({"folder": at, "machine": e, "was": seen["hash"]}));
    e["max_feed"] = json!(7000.0);
    for (id, p) in [
        ("cam.machines.save", json!({"folder": at, "machine": e, "was": seen["hash"]})),
        ("cam.machines.remove", json!({"folder": at, "id": "second-mill", "was": seen["hash"]})),
        ("cam.machines.prove", json!({"folder": at, "id": "second-mill", "proved": true, "was": seen["hash"]})),
    ] {
        assert!(refused(&mut b, id, p).contains("another PC"), "{id}");
    }
    // Another machine of the same list is no reason to refuse, and one name is one machine.
    run(&mut b, "cam.machines.save", json!({"folder": at, "machine": new_mill("Fourth mill")}));
    assert!(refused(&mut b, "cam.machines.save", json!({"folder": at, "machine": new_mill("fourth mill")})).contains("already"));
    let l = run(&mut a, "cam.machines.library", json!({"folder": at}));
    assert_eq!(one(&l, "second-mill")["machine"]["max_feed"], json!(9000.0));
}

#[test]
fn hostile_machines_are_refused_and_a_damaged_file_is_left_alone() {
    let (dir, at) = folder();
    let mut s = Session::default();
    for bad in [
        json!({"based_on": "haas-vf-2ss", "name": ""}),
        json!({"based_on": "nothing", "name": "X"}),
        json!({"id": "haas-vf-9", "based_on": "haas-vf-2ss", "name": "X"}),
        json!({"based_on": "haas-vf-2ss", "name": "X", "post": "none"}),
        json!({"based_on": "haas-vf-2ss", "name": "X", "travel": [0.0, 1.0, 1.0]}),
        json!({"based_on": "haas-vf-2ss", "name": "X", "tool_library": "CON"}),
        json!({"based_on": "haas-vf-2ss", "name": "X", "model": {"path": "../x.step"}}),
        json!({"based_on": "haas-vf-2ss", "name": "X", "model": {"path": "gone.step"}}),
        json!([]),
    ] {
        refused(&mut s, "cam.machines.save", json!({"folder": at, "machine": bad}));
    }
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    let file = dir.path().join(library::FILE);
    std::fs::write(&file, b"not a list").unwrap();
    refused(&mut s, "cam.machines.library", json!({"folder": at}));
    refused(&mut s, "cam.machines.save", json!({"folder": at, "machine": new_mill("Second mill")}));
    assert_eq!(std::fs::read(&file).unwrap(), b"not a list");
}

#[test]
fn every_built_in_machine_reads_back_as_itself() {
    let built_in = shop_machines();
    for m in &built_in {
        let e = library::entry_of(m, &m.id);
        assert_eq!(library::machine(&e, &built_in).as_ref(), Ok(m), "{}", m.name);
        let lean = library::lean(&e, &built_in);
        assert_eq!(lean, Entry { id: m.id.clone(), based_on: m.id.clone(), name: m.name.clone(), ..Entry::default() }, "{}", m.name);
    }
}
