//! The fixture files read once, shared, and never by what only draws.

use super::*;
use crate::cmd::manufacture_fixture_solids::tests::{plain, vise};
use solidcraft_doc::manufacture::model::FixtureUse;

/// A design with a setup holding a vise from a folder whose model file holds `model`.
fn held_in_a_vise(name: &str, model: &[u8]) -> (Session, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("solidcraft-fixture-files-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("vise.step"), model).unwrap();
    let mut s = Session::default();
    s.execute("solid.box", &serde_json::json!({"length": 40, "width": 30, "height": 20, "body_name": "Part"})).unwrap();
    s.execute("cam.setup.create", &serde_json::json!({})).unwrap();
    let held = FixtureUse { id: String::new(), def: vise("0"), config: plain(), at: None, offset: None, idle: false, group: None };
    Arc::make_mut(&mut s.doc_mut().manufacture).setups[0].workholding = vec![held];
    s.cam_fixture_folder = Some(dir.to_string_lossy().into_owned());
    (s, dir)
}

fn reads() -> usize {
    READS.with(std::cell::Cell::get)
}

#[test]
fn the_files_are_read_once_for_a_revision_and_again_for_the_next() {
    let (mut s, dir) = held_in_a_vise("once", b"one");
    let before = reads();
    let first = stamps_now(&s).unwrap();
    assert!(Arc::ptr_eq(&first, &stamps_now(&s).unwrap()));
    assert_eq!(reads() - before, 1);
    // A change to the design reads them again; the same content keeps its stamps.
    s.execute("solid.box", &serde_json::json!({"length": 5, "width": 5, "height": 5, "body_name": "Other"})).unwrap();
    assert!(Arc::ptr_eq(&first, &stamps_now(&s).unwrap()));
    assert_eq!(reads() - before, 2);
    // Swapped at the same revision: a generate starting sees it.
    std::fs::write(dir.join("vise.step"), b"two").unwrap();
    assert_eq!(first, stamps_now(&s).unwrap());
    read_again(&s);
    assert_ne!(first, stamps_now(&s).unwrap());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn what_only_draws_never_reads_them_while_a_window_reads_them_beside() {
    let (mut s, dir) = held_in_a_vise("beside", b"one");
    s.cam_fixture_files_beside = true;
    let before = reads();
    assert!(!stamps_held(&s).1, "none held yet");
    assert_eq!(reads(), before, "and none read for it");
    let read = begin_read(&s).expect("due");
    std::thread::spawn(|| read.run()).join().unwrap();
    let (first, read) = stamps_held(&s);
    assert!(read && begin_read(&s).is_none());
    assert_eq!(first, stamps_now(&s), "what the window's thread uses is what was read beside it");
    // The model is swapped and the design changed: the old stamps are drawn from, and said not to
    // be read for this revision, until the read beside is in.
    std::fs::write(dir.join("vise.step"), b"two").unwrap();
    s.execute("solid.box", &serde_json::json!({"length": 5, "width": 5, "height": 5, "body_name": "Other"})).unwrap();
    assert_eq!(stamps_held(&s), (first.clone(), false));
    let changed = fixture_files_changed();
    let read = begin_read(&s).expect("due again");
    std::thread::spawn(|| read.run()).join().unwrap();
    assert!(stamps_held(&s).1 && stamps_held(&s).0 != first && fixture_files_changed() != changed);
    assert_eq!(reads(), before, "this thread read nothing");
    // A copy of the session works off the window's thread: it reads them itself.
    assert!(!s.scratch().cam_fixture_files_beside);
    let _ = std::fs::remove_dir_all(dir);
}

/// Post and Generate go by the files read for the design as it is, whatever is drawn meanwhile.
#[test]
fn a_toolpath_drawn_from_the_files_held_before_is_not_handed_out() {
    use crate::cmd::manufacture_toolpath::{current_toolpath, out_of_date_toolpaths, shown_toolpaths};
    let (mut s, dir) = held_in_a_vise("post", b"one");
    s.execute(
        "cam.tools.add",
        &serde_json::json!({"tools": [{
        "id": "T1", "number": 1, "length_offset": 1, "diameter_offset": 1, "kind": "flat_end_mill", "description": "10 mm",
        "vendor": null, "product_id": null, "diameter": 10.0, "corner_radius": 0.0, "tip_angle": null, "flute_length": 22.0,
        "shoulder_length": 25.0, "body_length": 40.0, "overall_length": 75.0, "shaft_diameter": 10.0, "flutes": 3,
        "thread_pitch": null, "material": "carbide", "coolant": "flood", "holder": null, "presets": []}]}),
    )
    .unwrap();
    let setup = s.doc.manufacture.setups[0].id.clone();
    let passes = serde_json::json!({"top": 21.0, "bottom": 20.0, "stepdown": 1.0, "stepover": 7.0, "radial_stock_to_leave": 0.0,
        "axial_stock_to_leave": 0.0, "clearance_height": 35.0, "retract_height": 25.0, "ramp_angle": null, "lead_radius": 0.0});
    let op = s
        .execute(
            "cam.operation.create",
            &serde_json::json!({"setup": setup, "tool": "T1", "spindle_rpm": 8000.0, "cutting_feed": 1000.0,
            "plunge_feed": 300.0, "kind": {"kind": "three_axis", "strategy": "face", "passes": passes}}),
        )
        .unwrap()["operation"]
        .as_str()
        .unwrap()
        .to_string();
    s.execute("cam.operation.generate", &serde_json::json!({"operation": op})).unwrap();
    s.cam_fixture_files_beside = true;
    assert_eq!(shown_toolpaths(&s).len(), 1);
    // Another vise model in the folder, and a change to the design that leaves this toolpath be.
    std::fs::write(dir.join("vise.step"), b"two").unwrap();
    s.execute("solid.box", &serde_json::json!({"length": 5, "width": 5, "height": 5, "body_name": "Other"})).unwrap();
    assert_eq!(shown_toolpaths(&s).len(), 1, "drawn from the files held until they are read again");
    assert!(current_toolpath(&s, &op).is_none(), "never handed out from them");
    // Handing out read them, so the view follows too.
    assert!(shown_toolpaths(&s).is_empty());
    assert_eq!(out_of_date_toolpaths(&s).len(), 1);
    let _ = std::fs::remove_dir_all(dir);
}
