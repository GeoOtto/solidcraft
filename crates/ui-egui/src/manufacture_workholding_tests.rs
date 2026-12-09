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
        proshop: None,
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
        slide: Some(Slide { axis: [0.0, 1.0, 0.0], model_opening: 50.0, open_max: 200.0, centering: false }),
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
    let mut u = fresh_use(&doc, &vise(), &WorkholdingFields::default());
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
    let u = fresh_use(&doc, &vise(), &WorkholdingFields::default());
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
    let mut f = WorkholdingFields { uses: vec![fresh_use(&doc, &vise(), &WorkholdingFields::default())], ..Default::default() };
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
fn a_second_of_one_vise_stands_on_the_table_by_its_own_name_and_typed_place() {
    let doc = inch_doc();
    let mut f = WorkholdingFields { uses: vec![fresh_use(&doc, &vise(), &WorkholdingFields::default())], ..Default::default() };
    assert!(!f.uses[0].table && f.uses[0].place_beside.is_none(), "the first holds the stock");
    let second = fresh_use(&doc, &vise(), &f);
    assert_eq!((second.use_id(), second.table, second.place_beside.as_deref()), ("kurt6-2", true, Some("kurt6")));
    f.uses.push(second);
    // Until its place is worked out it is not sent, so the rest of the setup can be drawn.
    let sent: Vec<FixtureUse> = serde_json::from_value(list_param(&doc, &f).unwrap()).unwrap();
    assert_eq!(sent.len(), 1);
    // Its place, as the engine would give it (inches typed after), a quarter turn.
    let u = &mut f.uses[1];
    u.place_beside = None;
    u.table_base = Some(Frame { origin: [175.4, 0.0, -80.0], x_axis: [1.0, 0.0, 0.0], z_axis: [0.0, 0.0, 1.0] });
    (u.table_x, u.table_y, u.table_z) = ("8".into(), "-1".into(), "-3".into());
    u.table_turn = 1;
    let sent: Vec<FixtureUse> = serde_json::from_value(list_param(&doc, &f).unwrap()).unwrap();
    assert_eq!((sent[1].id.as_str(), sent[0].at), ("kurt6-2", None));
    let at = sent[1].at.unwrap();
    let close = |a: [f64; 3], b: [f64; 3]| (0..3).all(|i| (a[i] - b[i]).abs() < 1e-9);
    assert!(close(at.origin, [203.2, -25.4, -76.2]) && close(at.x_axis, [0.0, 1.0, 0.0]) && close(at.z_axis, [0.0, 0.0, 1.0]), "{at:?}");
    // Read back for an edit: it stands on the table where it was put.
    let again = edit_fields(&doc, &json!({"workholding": sent}));
    assert!(again.uses[1].table && !again.uses[0].table);
    assert_eq!(again.uses[1].use_id(), "kurt6-2");
    let back: Vec<FixtureUse> = serde_json::from_value(list_param(&doc, &again).unwrap()).unwrap();
    assert!(close(back[1].at.unwrap().origin, at.origin) && close(back[1].at.unwrap().x_axis, at.x_axis));
    // A place that is no length is refused, by name.
    f.uses[1].table_y = "here".into();
    assert!(list_param(&doc, &f).unwrap_err().contains("6 in Kurt"));
    // Back to holding the stock: sent without a place.
    f.uses[1].table = false;
    let sent: Vec<FixtureUse> = serde_json::from_value(list_param(&doc, &f).unwrap()).unwrap();
    assert_eq!(sent[1].at, None);
}

/// The jaw cards (George, 2026-12-09): Automatic, the plain jaws on purpose, or a version by
/// name, each read back as it was sent.
#[test]
fn the_jaw_cards_send_automatic_plain_jaws_or_a_version() {
    use crate::manufacture_jaw_cards::{JAWS_AUTO, JAWS_FIRST, JAWS_PLAIN};
    use solidcraft_engine::doc::manufacture::model::JawSet;
    let doc = inch_doc();
    let soft = JawSet {
        name: "Soft jaws".into(),
        fixed_bodies: vec!["Fixed".into()],
        moving_bodies: vec!["Moving".into()],
        seat: None,
        grips: Default::default(),
        model: None,
        frame: None,
        replaces: vec![],
    };
    let def = FixtureDef { jaw_sets: vec![soft], configs: vec![], ..vise() };
    let mut u = fresh_use(&doc, &def, &WorkholdingFields::default());
    assert_eq!(u.jaw_set, JAWS_AUTO, "a new fixture starts on Automatic");
    let c = config_of(&doc, &u).unwrap();
    assert_eq!((c.jaw_set.as_deref(), c.plain_jaws), (None, false));
    u.jaw_set = JAWS_PLAIN;
    let c = config_of(&doc, &u).unwrap();
    assert_eq!((c.jaw_set.as_deref(), c.plain_jaws), (None, true));
    assert_eq!(use_fields(&doc, def.clone(), &c, None).jaw_set, JAWS_PLAIN);
    u.jaw_set = JAWS_FIRST;
    let c = config_of(&doc, &u).unwrap();
    assert_eq!((c.jaw_set.as_deref(), c.plain_jaws), (Some("Soft jaws"), false));
    assert_eq!(use_fields(&doc, def.clone(), &c, None).jaw_set, JAWS_FIRST);
    // A fixture with no versions never says "plain on purpose".
    let mut bare = fresh_use(&doc, &vise(), &WorkholdingFields::default());
    bare.jaw_set = JAWS_PLAIN;
    assert!(!config_of(&doc, &bare).unwrap().plain_jaws);
}
