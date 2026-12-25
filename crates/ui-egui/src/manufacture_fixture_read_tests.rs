use serde_json::json;

use super::*;

/// A vise's model file swapped on the shared folder is found after the next change to the design,
/// by a read beside the window, and the window is told so once.
#[test]
fn a_changed_model_file_is_found_beside_the_window() {
    let mut s = solidcraft_engine::Session::default();
    s.execute("solid.box", &json!({"length": 40, "width": 30, "height": 20, "body_name": "Part"})).unwrap();
    s.execute("cam.setup.create", &json!({})).unwrap();
    let dir = std::env::temp_dir().join(format!("solidcraft-ui-fixture-read-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("vise.step"), b"one").unwrap();
    let held = serde_json::from_value(json!({
        "id": "v",
        "def": {"id": "vise", "name": "Vise", "kind": "vise", "source": "test", "model": {"path": "vise.step", "sha256": "0"},
            "parts": [], "slide": null, "jaw_sets": [], "seat": null, "mounts": [], "stations": [], "min_grip": null, "dovetail": null,
            "configs": [], "datums": []},
        "config": {"name": "", "jaw_set": null, "opening": {"kind": "to_stock"}, "grip": null, "turn": "r0", "on": null,
            "parallels": null, "cut": null}
    }))
    .unwrap();
    std::sync::Arc::make_mut(&mut s.doc_mut().manufacture).setups[0].workholding = vec![held];
    s.cam_fixture_folder = Some(dir.to_string_lossy().into_owned());
    let mut app = SolveApp::new(s, crate::Services::default());
    let ctx = egui::Context::default();
    let mut files = FixtureFiles::default();
    // Reads what is due to the end, and says whether a change was told.
    let settle = |app: &mut SolveApp, files: &mut FixtureFiles| {
        let mut told = false;
        for _ in 0..2000 {
            told |= files.tick(app, &ctx);
            if begin_read(&app.session).is_none() && files.reading.is_none() {
                return told;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        panic!("the read never ended");
    };
    assert!(settle(&mut app, &mut files), "read for the first time");
    std::fs::write(dir.join("vise.step"), b"two").unwrap();
    app.session.execute("solid.box", &json!({"length": 5, "width": 5, "height": 5, "body_name": "Other"})).unwrap();
    assert!(begin_read(&app.session).is_some(), "due after a change to the design");
    assert!(settle(&mut app, &mut files), "found changed");
    // The shop's folder gone, then back with no change to the design: looked for again by itself.
    let gone = dir.with_extension("gone");
    std::fs::rename(&dir, &gone).unwrap();
    app.session.execute("solid.box", &json!({"length": 4, "width": 4, "height": 4, "body_name": "Fourth"})).unwrap();
    settle(&mut app, &mut files);
    assert!(fixture_folder_away(&app.session));
    std::fs::rename(&gone, &dir).unwrap();
    files.tick(&mut app, &ctx);
    assert!(files.reading.is_none(), "not on every frame");
    ctx.begin_pass(egui::RawInput { time: Some(LOOK_AGAIN_S * 2.0), ..Default::default() });
    ctx.end_pass().textures_delta.clear();
    files.tick(&mut app, &ctx);
    assert!(settle(&mut app, &mut files) && !fixture_folder_away(&app.session), "found back");
    // A folder that never answers: the window goes on, the design is changed as usual, and no
    // second read piles up behind the first.
    let (_never, reading) = mpsc::channel();
    files.reading = Some(reading);
    app.session.execute("solid.box", &json!({"length": 6, "width": 6, "height": 6, "body_name": "Third"})).unwrap();
    for _ in 0..50 {
        files.tick(&mut app, &ctx);
    }
    assert!(files.reading.is_some() && begin_read(&app.session).is_some(), "still waiting for the one");
    let _ = std::fs::remove_dir_all(dir);
}
