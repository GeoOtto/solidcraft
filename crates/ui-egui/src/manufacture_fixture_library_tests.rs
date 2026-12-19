//! The fixture library editor: a model becomes a vise by clicks alone, the saved entry is the
//! library's, and what the panel says is in the person's words.

use std::path::Path;

use serde_json::json;

use super::*;
use crate::scenario::Harness;

/// A vise of three boxes as a STEP file in `dir`: "Body" under "Fixed" (toward -Y) and "Moving".
fn vise_model(dir: &Path) -> String {
    let mut s = solidcraft_engine::Session::default();
    for (name, corner, size) in
        [("Body", [-60, -40, 0], [120, 130, 50]), ("Fixed", [-60, -20, 50], [120, 20, 40]), ("Moving", [-60, 50, 50], [120, 20, 40])]
    {
        let p = json!({"length": size[0], "width": size[1], "height": size[2], "corner": corner, "operation": "new_body", "body_name": name});
        s.execute("solid.box", &p).unwrap();
    }
    let path = dir.join("Shop vise.step").to_string_lossy().to_string();
    s.execute("file.export", &json!({"path": path})).unwrap();
    path
}

/// Click the model along a ray, as the view does.
fn click(h: &mut Harness, folder: &str, origin: [f64; 3], direction: [f64; 3]) {
    let mut e = form_mut(&mut h.app).and_then(|f| f.edit.take()).expect("a fixture is open");
    let ray = json!({"folder": folder, "path": e.def.model.path, "origin": origin, "direction": direction});
    let a = run(&mut h.app, "cam.fixtures.pick", ray).unwrap();
    let hit = &a["hit"];
    picked(
        &mut h.app,
        folder,
        &mut e,
        hit["body"].as_str().expect("a body is hit"),
        hit["face"].as_u64().unwrap() as usize,
        hit["surface"].as_str().unwrap(),
    );
    form_mut(&mut h.app).unwrap().edit = Some(e);
}

fn edit(h: &mut Harness) -> &mut Edit {
    form_mut(&mut h.app).and_then(|f| f.edit.as_deref_mut()).expect("a fixture is open")
}

#[test]
fn a_model_becomes_a_library_vise_by_clicks_alone() {
    let root = solidcraft_engine::io::vfs::temp_dir().join(format!("sc-fixture-library-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let (from, library) = (root.join("from"), root.join("library"));
    std::fs::create_dir_all(&from).unwrap();
    std::fs::create_dir_all(&library).unwrap();
    let model = vise_model(&from);
    let folder = library.to_string_lossy().to_string();

    let mut h = Harness::new();
    h.app.home.open = false;
    h.app.preferences.cam_fixture_library = folder.clone();
    h.app.start("cam.fixtures.library");
    h.frames(2);
    assert!(form(&h.app).is_some_and(|f| f.fixtures.is_empty() && f.edit.is_none()), "the ribbon opens the empty library");
    assert!(!model_alone(&h.app));

    new_from_model(&mut h.app, &model);
    assert!(model_alone(&h.app), "the model is shown alone while it is edited");
    assert!(!h.app.body_drawn("anything"), "the design is hidden meanwhile");
    assert_eq!(edit(&mut h).name, "Shop vise");
    assert_eq!(edit(&mut h).def.id, "shop-vise");
    assert_eq!(edit(&mut h).bodies.len(), 3);
    assert_eq!(edit(&mut h).clone().fixture(&h.app).unwrap_err(), tr!("ui.cam.fixlib_need_seat"));

    // Which bodies are the jaws: a click puts a body in, a second click takes it out again.
    edit(&mut h).target = Target::Bodies(PartRole::MovingJaw);
    click(&mut h, &folder, [0.0, 60.0, 200.0], [0.0, 0.0, -1.0]);
    click(&mut h, &folder, [0.0, -10.0, 200.0], [0.0, 0.0, -1.0]);
    edit(&mut h).target = Target::Bodies(PartRole::FixedJaw);
    click(&mut h, &folder, [0.0, -10.0, 200.0], [0.0, 0.0, -1.0]);
    let role = |h: &mut Harness, body: &str| edit(h).bodies.iter().find(|(b, _)| b == body).map(|(_, r)| *r);
    assert_eq!(role(&mut h, "Moving"), Some(PartRole::MovingJaw));
    assert_eq!(role(&mut h, "Fixed"), Some(PartRole::FixedJaw));
    assert_eq!(role(&mut h, "Body"), Some(PartRole::Base));

    // A round or sloped face is not a jaw face; the jaw face, then the floor, give the seat.
    edit(&mut h).target = Target::JawFace;
    click(&mut h, &folder, [0.0, 30.0, 70.0], [0.0, -1.0, 0.0]);
    assert_eq!(edit(&mut h).target, Target::Floor, "the floor is asked for next");
    click(&mut h, &folder, [0.0, 25.0, 200.0], [0.0, 0.0, -1.0]);
    let seat = edit(&mut h).def.seat.expect("the seat is measured");
    assert!((seat.jaw_height - 40.0).abs() < 1e-6 && seat.jaw_width.is_some_and(|w| (w - 120.0).abs() < 1e-6), "{seat:?}");
    assert!(matches!(&edit(&mut h).note, Some(Ok(_))), "{:?}", edit(&mut h).note);
    edit(&mut h).target = Target::MovingFace;
    click(&mut h, &folder, [0.0, 30.0, 70.0], [0.0, 1.0, 0.0]);
    let slide = edit(&mut h).def.slide.expect("the slide is measured");
    assert!((slide.model_opening - 50.0).abs() < 1e-6, "{slide:?}");
    let typed = edit(&mut h).open_max.clone();
    let typed = crate::length_input::eval(&h.app.session.doc, &typed, solidcraft_engine::doc::expr::Kind::Length).ok();
    assert!(typed.is_some_and(|t| (t - 50.0).abs() < 1e-6), "the most opening starts at what the model shows: {typed:?}");

    // The fixed jaw at the back turns the seat alone; the jaw still opens the way the model does.
    let e = edit(&mut h);
    e.back = true;
    e.def.seat = e.def.seat.map(turned);
    e.link = "https://example.com/fixtures/1".into();
    e.default = true;
    let def = edit(&mut h).clone().fixture(&h.app).unwrap();
    assert_eq!(def.slide.map(|s| s.axis), Some(slide.axis));
    assert_eq!(def.seat.map(|s| s.frame.x_axis), Some([-seat.frame.x_axis[0], -seat.frame.x_axis[1], -seat.frame.x_axis[2]]));
    assert_eq!(
        def.parts.iter().map(|p| (p.role, p.bodies.clone())).collect::<Vec<_>>(),
        vec![
            (PartRole::Base, vec!["Body".to_string()]),
            (PartRole::FixedJaw, vec!["Fixed".to_string()]),
            (PartRole::MovingJaw, vec!["Moving".to_string()]),
        ]
    );
    let p = json!({"folder": folder, "fixture": def, "make_default": true});
    run(&mut h.app, "cam.fixtures.save", p).unwrap();
    let f = form_mut(&mut h.app).unwrap();
    f.edit = None;
    let mut f = f.clone();
    f.reload(&mut h.app, &folder);
    assert_eq!(f.fixtures.len(), 1);
    let (saved, _, back) = &f.fixtures[0];
    assert_eq!((saved.name.as_str(), saved.proshop.as_deref(), *back), ("Shop vise", Some("https://example.com/fixtures/1"), Some(true)));
    assert_eq!(f.default_fixture.as_deref(), Some("shop-vise"));
    assert!(library.join("vises").join("Shop vise.step").is_file(), "the model was copied into the library folder");

    // Editing it again starts from what was saved.
    start_edit(&mut h.app, &mut f, 0);
    let e = f.edit.as_deref().expect("it opens");
    assert!(e.back && e.default && e.was.is_some());
    assert_eq!(e.bodies.iter().filter(|(_, r)| *r == PartRole::MovingJaw).count(), 1);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn ids_come_from_names_and_refusals_lose_their_command_text() {
    assert_eq!(id_from("Kurt DX6 (6 in)", &[]), "kurt-dx6-6-in");
    assert_eq!(id_from("Kurt DX6", &["kurt-dx6", "kurt-dx6-2"]), "kurt-dx6-3");
    assert_eq!(id_from("  ", &[]), "fixture");
    assert_eq!(words("cam.fixtures.save: `fixture`: the name is empty"), "the name is empty");
    assert_eq!(
        words("invalid parameters for cam.fixtures.save: fixture: the model's opening must be between 0 and the most opening"),
        "the model's opening must be between 0 and the most opening"
    );
    assert_eq!(words("Ratio: 2 to 1"), "Ratio: 2 to 1");
}

#[test]
fn a_plate_needs_a_mounting_spot_and_keeps_no_slide() {
    let mut h = Harness::new();
    let def: FixtureDef = serde_json::from_value(json!({
        "id": "riser", "name": "Riser", "kind": "plate", "source": "test",
        "model": {"path": "plates/riser.step", "sha256": ""},
        "parts": [], "jaw_sets": [], "mounts": [], "stations": [], "configs": []
    }))
    .unwrap();
    let mut e = Edit::of(&h.app, &def, None, None, false, &["Block".to_string()]);
    assert_eq!(e.fixture(&h.app).unwrap_err(), tr!("ui.cam.fixlib_need_station"));
    e.def.stations.push(Frame { origin: [0.0, 0.0, 100.0], x_axis: [1.0, 0.0, 0.0], z_axis: [0.0, 0.0, 1.0] });
    let made = e.fixture(&h.app).unwrap();
    assert_eq!((made.slide, made.parts.len()), (None, 1));
    // A click on a body with nothing armed changes nothing.
    picked(&mut h.app, "", &mut e, "Block", 0, "plane");
    assert_eq!(e.bodies, vec![("Block".to_string(), PartRole::Base)]);
}
