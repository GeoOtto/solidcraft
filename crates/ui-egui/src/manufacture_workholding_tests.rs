//! The Fixture section: its rows make the fixtures' setups in mm, a saved setup keeps its name
//! only while it is left as saved, an edit sends the workholding only when it changed, and a new
//! setup starts with the library's default fixture.

use serde_json::json;
use solidcraft_engine::doc::manufacture::model::{FixtureKind, FixturePart, ModelRef, PartRole, Seat, Slide};

use super::*;
use crate::scenario::Harness;

fn inch_doc() -> Document {
    Document { units: "in".into(), ..Default::default() }
}

fn vise() -> FixtureDef {
    FixtureDef {
        id: "kurt6".into(),
        name: "6 in Kurt".into(),
        kind: FixtureKind::Vise,
        source: "test".into(),
        model: ModelRef { path: "vise.step".into(), sha256: "0".repeat(64) },
        parts: vec![
            FixturePart { name: "base".into(), bodies: vec!["Body".into()], role: PartRole::Base },
            FixturePart { name: "fixed".into(), bodies: vec!["Fixed".into()], role: PartRole::FixedJaw },
            FixturePart { name: "moving".into(), bodies: vec!["Moving".into()], role: PartRole::MovingJaw },
        ],
        slide: Some(Slide { axis: [0.0, 1.0, 0.0], model_opening: 50.0, open_max: 200.0 }),
        jaw_sets: vec![],
        seat: Some(Seat {
            frame: Frame { origin: [0.0, 0.0, 50.0], x_axis: [1.0, 0.0, 0.0], z_axis: [0.0, 0.0, 1.0] },
            jaw_height: 40.0,
            jaw_width: None,
        }),
        mounts: vec![],
        stations: vec![],
        min_grip: None,
        dovetail: None,
        configs: vec![FixtureConfig { name: "Turned".into(), turn: QuarterTurn::R90, ..plain_config() }],
        datums: vec![],
    }
}

#[test]
fn parallels_and_an_opening_are_sent_in_millimetres() {
    let doc = inch_doc();
    let mut u = fresh_use(&doc, &vise());
    assert_eq!((u.config, u.turn), (1, 1), "a new fixture comes in its first saved setup");
    u.parallels = true;
    u.parallel_height = "1".into();
    u.parallel_fixed = "0.125".into();
    u.parallel_moving = "0.25".into();
    u.opening = 1;
    u.opening_value = "2".into();
    let c = config_of(&doc, &u).unwrap();
    let p = c.parallels.unwrap();
    assert!((p.height - 25.4).abs() < 1e-9 && (p.fixed_thickness - 3.175).abs() < 1e-9 && (p.moving_thickness - 6.35).abs() < 1e-9, "{p:?}");
    assert_eq!(p.length, None, "blank: the jaws' width");
    assert_eq!(c.opening, Opening::Value { mm: 50.8 });
    assert_eq!(c.grip, None, "with parallels the grip is the jaw height less theirs");
    assert_eq!(c.turn, QuarterTurn::R90);
    assert_eq!(c.name, "", "changed from the saved setup, so set here");
    // The fields read back what they made.
    let again = use_fields(&doc, u.def.clone(), &c, None);
    assert_eq!(config_of(&doc, &again).unwrap(), c);
    u.parallel_moving = "thick".into();
    assert!(config_of(&doc, &u).is_err());
}

#[test]
fn a_saved_setup_keeps_its_name_only_while_left_as_saved() {
    let doc = inch_doc();
    let u = fresh_use(&doc, &vise());
    assert_eq!(config_of(&doc, &u).unwrap().name, "Turned");
    let turned_back = UseFields { turn: 0, ..u.clone() };
    assert_eq!(config_of(&doc, &turned_back).unwrap().name, "");
    let on_a_plate = UseFields { on: Some("plate".into()), station: "0".into(), ..u };
    assert!(config_of(&doc, &on_a_plate).is_err(), "stations count from 1");
}

#[test]
fn an_edit_sends_the_workholding_only_when_it_changed() {
    let doc = inch_doc();
    let fresh = WorkholdingFields::default();
    assert_eq!(workholding_param(&doc, &fresh).unwrap(), None, "a new setup with no fixture sends none");
    let mut f = WorkholdingFields { uses: vec![fresh_use(&doc, &vise())], ..Default::default() };
    let sent = workholding_param(&doc, &f).unwrap().unwrap();
    let back: Vec<FixtureUse> = serde_json::from_value(sent.clone()).unwrap();
    assert_eq!((back.len(), back[0].def.id.as_str(), back[0].config.name.as_str()), (1, "kurt6", "Turned"));
    f.loaded = Some(sent);
    assert_eq!(workholding_param(&doc, &f).unwrap(), None);
    f.uses[0].grip = "1".into();
    assert!(workholding_param(&doc, &f).unwrap().is_some());
    f.uses.clear();
    assert_eq!(workholding_param(&doc, &f).unwrap(), Some(json!([])), "removing every fixture clears them");
}

/// A vise of three boxes exported to STEP in `dir`, added to the library there as its default.
fn library_with_a_vise(dir: &std::path::Path) {
    let mut s = solidcraft_engine::Session::default();
    for (name, corner, size) in
        [("Body", [-60, -40, 0], [120, 130, 50]), ("Fixed", [-60, -20, 50], [120, 20, 40]), ("Moving", [-60, 50, 50], [120, 20, 40])]
    {
        let p = json!({"length": size[0], "width": size[1], "height": size[2], "corner": corner, "operation": "new_body", "body_name": name});
        s.execute("solid.box", &p).unwrap();
    }
    s.execute("file.export", &json!({"path": dir.join("vise.step").to_string_lossy()})).unwrap();
    let mut def = vise();
    def.configs.clear();
    let p = json!({"folder": dir.to_string_lossy(), "fixture": def, "make_default": true});
    s.execute("cam.fixtures.add", &p).unwrap();
}

#[test]
fn a_new_setup_starts_in_the_librarys_default_fixture() {
    let root = solidcraft_engine::io::vfs::temp_dir().join(format!("sc-workholding-form-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    library_with_a_vise(&root);
    let mut h = Harness::new();
    h.app.home.open = false;
    h.app.preferences.cam_fixture_library = root.to_string_lossy().into_owned();
    h.app.run("solid.box", json!({"length": 40, "width": 30, "height": 20})).unwrap();
    let mut f = new_fields();
    refresh(&mut h.app, &mut f);
    assert_eq!(f.library_note, None);
    assert_eq!(f.uses.iter().map(|u| u.def.id.as_str()).collect::<Vec<_>>(), ["kurt6"]);
    let mut p = json!({});
    p["workholding"] = workholding_param(&h.app.session.doc, &f).unwrap().unwrap();
    h.app.run("cam.setup.create", p).unwrap();
    let setup = &h.app.session.doc.manufacture.setups[0];
    assert_eq!(setup.workholding.len(), 1);
    assert_eq!(setup.workholding[0].config.opening, Opening::ToStock, "jaws close on the stock");
    // Opened again for an edit, it shows the vise and sends nothing until something changes.
    let s = serde_json::to_value(setup).unwrap();
    let edit = edit_fields(&h.app.session.doc, &s);
    assert_eq!(edit.uses.len(), 1);
    assert_eq!(workholding_param(&h.app.session.doc, &edit).unwrap(), None);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn no_library_folder_means_no_fixtures_and_no_error() {
    let mut h = Harness::new();
    h.app.preferences.cam_fixture_library.clear();
    let mut f = new_fields();
    refresh(&mut h.app, &mut f);
    assert!(f.uses.is_empty() && f.library.is_empty() && f.library_note.is_none());
}

#[test]
fn fixtures_in_the_design_are_sent_as_fixture_bodies_and_never_stay_part_of_the_part() {
    let mut h = Harness::new();
    h.app.home.open = false;
    h.app.run("solid.box", json!({"length": 40, "width": 30, "height": 20, "body_name": "Part"})).unwrap();
    h.app
        .run("solid.box", json!({"length": 10, "width": 10, "height": 10, "corner": [100, 0, 0], "operation": "new_body", "body_name": "Clamp"}))
        .unwrap();
    let mut f = new_fields();
    assert_eq!(design_param(&f), None, "a new setup with none sends none");
    f.design = vec!["Clamp".into()];
    let mut p = json!({"part_bodies": ["Part"]});
    p["fixture_bodies"] = design_param(&f).unwrap();
    h.app.run("cam.setup.create", p).unwrap();
    let setup = &h.app.session.doc.manufacture.setups[0];
    assert_eq!(setup.fixture_bodies, vec!["Clamp".to_string()]);
    assert_eq!(setup.part_bodies, vec!["Part".to_string()]);
    // Opened for an edit it shows them, and sends them only once they change.
    let mut edit = edit_fields(&h.app.session.doc, &serde_json::to_value(setup).unwrap());
    assert_eq!(edit.design, vec!["Clamp".to_string()]);
    assert_eq!(design_param(&edit), None);
    // Ticked as the part again, it is no longer a fixture; untick all and an empty list clears them.
    let bodies = vec!["Part".to_string(), "Clamp".to_string()];
    let mut part = vec!["Part".to_string(), "Clamp".to_string()];
    let ctx = egui::Context::default();
    let mut out = ctx.run_ui(egui::RawInput::default(), |ui| show_design(ui, &mut edit, &bodies, &mut part));
    out.textures_delta.clear();
    assert!(edit.design.is_empty());
    assert_eq!(part, bodies, "the part's ticks are left alone");
    assert_eq!(design_param(&edit), Some(json!([])));
}

#[test]
fn a_folder_of_models_with_no_library_list_says_so() {
    let root = solidcraft_engine::io::vfs::temp_dir().join(format!("sc-workholding-empty-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("models")).unwrap();
    std::fs::write(root.join("models").join("vise.step"), "ISO-10303-21;").unwrap();
    let mut h = Harness::new();
    h.app.preferences.cam_fixture_library = root.to_string_lossy().into_owned();
    let mut f = new_fields();
    refresh(&mut h.app, &mut f);
    assert!(f.library.is_empty() && f.uses.is_empty());
    assert_eq!(f.library_note.as_deref(), Some(tr!("ui.cam.fix_library_empty").as_ref()));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_new_setup_reads_the_fixture_library_with_the_fixture_part_folded() {
    let root = solidcraft_engine::io::vfs::temp_dir().join(format!("sc-workholding-folded-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    library_with_a_vise(&root);
    let mut h = Harness::new();
    // Tall enough that the whole form shows: the heading below is clicked where it stands.
    h.call("ui.resize", json!({"width": 1600, "height": 2400}));
    h.app.home.open = false;
    h.app.preferences.cam_fixture_library = root.to_string_lossy().into_owned();
    h.app.run("solid.box", json!({"length": 40, "width": 30, "height": 20})).unwrap();
    h.app.start("cam.setup.create");
    h.frames(2);
    let choose = tr!("ui.cam.fix_library_choose").to_string();
    assert!(h.widget(&choose).is_some(), "the Fixture part starts open");
    // Fold it: egui keeps the fold for the next setup form.
    let heading = crate::scenario::rect_of(&format!("dialog:section:{}", tr!("ui.cam.fix_heading"))).expect("the Fixture heading");
    let c = heading.center();
    h.step(&json!({"click": [c.x, c.y]})).unwrap();
    h.frames(2);
    assert!(h.widget(&choose).is_none(), "the Fixture part is folded");
    // The next new setup, with Fixture still folded, still reads the library (its Add list and
    // its folded summary come from it).
    if let Some(w) = h.app.manufacture.as_mut() {
        w.form = None;
    }
    h.app.start("cam.setup.create");
    h.frames(2);
    assert!(h.widget(&choose).is_none(), "still folded");
    let f = match h.app.manufacture.as_ref().and_then(|w| w.form.clone()) {
        Some(crate::manufacture_window::Form::Setup(f)) => *f,
        other => panic!("a setup form: {other:?}"),
    };
    assert!(f.workholding.read, "the library is read with its part folded");
    assert_eq!(f.workholding.library.iter().map(|d| d.id.as_str()).collect::<Vec<_>>(), ["kurt6"]);
    let _ = std::fs::remove_dir_all(&root);
}

/// Parallels ticked with no height take the shop's height (Preferences > Manufacture); a typed
/// one stays through off and on, and with no shop height the row is left to type.
#[test]
fn ticking_parallels_fills_in_the_shops_height() {
    let doc = inch_doc();
    let mut u = fresh_use(&doc, &vise());
    u.parallels = false;
    u.parallel_height.clear();
    tick_parallels(&mut u, "1.5");
    assert!(u.parallels);
    assert_eq!(u.parallel_height, "1.5");
    u.parallel_height = "2".into();
    tick_parallels(&mut u, "1.5");
    tick_parallels(&mut u, "1.5");
    assert_eq!(u.parallel_height, "2");
    let mut none = fresh_use(&doc, &vise());
    none.parallels = false;
    none.parallel_height.clear();
    tick_parallels(&mut none, "");
    assert!(none.parallels && none.parallel_height.is_empty());
}
