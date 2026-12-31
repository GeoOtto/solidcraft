//! The Fixture section: its rows make the fixtures' setups in mm, a saved setup keeps its name
//! only while it is left as saved, an edit sends the workholding only when it changed, and a new
//! setup starts with no fixture.

use serde_json::json;
use solidcraft_engine::doc::manufacture::model::{DatumKind, FixtureDatum, FixtureKind, FixturePart, Frame, ModelRef, PartRole, Seat, Slide};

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
        nickname: None,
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

/// George, 2026-12-31: "When I change the jar opening from closed on part to typed dimension, it's
/// blank. It should just show what it was automatically doing, so I can adjust it from there."
#[test]
fn a_typed_opening_starts_as_far_open_as_the_vise_is() {
    let doc = inch_doc();
    let mut u = fresh_use(&doc, &vise(), &WorkholdingFields::default());
    for (now, shows) in [
        (Some(101.6), "4 in"),
        // Never less than the stock is wide, or the jaws would be said to be inside it.
        (Some(100.0), "3.9371 in"),
        (None, "1.9686 in"),
    ] {
        // Also over one typed before, which was for another opening.
        (u.opening, u.opening_value) = (1, "9 in".into());
        opening_picked(&doc, &mut u, 0, now);
        assert_eq!(u.opening_value, shows);
        assert!(
            matches!(config_of(&doc, &u).unwrap().opening, Opening::Value { mm } if now.is_none_or(|now| (now - 1e-6..now + 0.0026).contains(&mm)))
        );
    }
    // Left typed, it is the person's.
    u.opening_value = "5 in".into();
    opening_picked(&doc, &mut u, 1, Some(101.6));
    assert_eq!(u.opening_value, "5 in");
}

#[test]
fn a_saved_setup_keeps_its_name_only_while_left_as_saved() {
    let doc = inch_doc();
    let u = fresh_use(&doc, &vise(), &WorkholdingFields::default());
    assert_eq!(config_of(&doc, &u).unwrap().name, "Turned");
    let turned_back = UseFields { turn: 0, ..u.clone() };
    assert_eq!(config_of(&doc, &turned_back).unwrap().name, "");
    let on_a_plate = UseFields { on: Some("plate".into()), station: 2, ..u };
    assert_eq!(config_of(&doc, &on_a_plate).unwrap().on.map(|m| m.station), Some(2));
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
pub(crate) fn library_with_a_vise(dir: &std::path::Path) {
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
fn a_new_setup_starts_with_no_fixture_and_takes_the_one_picked() {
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
    assert!(f.uses.is_empty(), "no vise until one is picked: {:?}", f.uses);
    // Picked, it goes in the setup.
    let def = f.library[0].clone();
    f.uses.push(fresh_use(&h.app.session.doc, &def, &f));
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
    assert_eq!(f.library_note.as_deref(), Some(tr!("ui.cam.fix_library_not_here", folder = f.folder.as_str()).as_str()));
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

/// Parallels ticked with no height take the shop's height (Preferences > Manufacture); a typed
/// one stays through off and on, and with no shop height the row is left to type.
#[test]
fn ticking_parallels_fills_in_the_shops_height() {
    let doc = inch_doc();
    let mut u = fresh_use(&doc, &vise(), &WorkholdingFields::default());
    u.parallels = false;
    u.parallel_height.clear();
    tick_parallels(&doc, &mut u, "1.5", None, None);
    assert!(u.parallels);
    assert_eq!(u.parallel_height, "1.5");
    u.parallel_height = "2".into();
    tick_parallels(&doc, &mut u, "1.5", None, None);
    tick_parallels(&doc, &mut u, "1.5", None, None);
    assert_eq!(u.parallel_height, "2");
}

/// George's home PC (12-24) was set to a folder inside the shop's library: the library it is in is
/// found, Preferences is put on it, and it is said once.
#[test]
fn a_folder_inside_the_library_finds_it_one_folder_up() {
    let root = solidcraft_engine::io::vfs::temp_dir().join(format!("sc-workholding-one-up-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let inside = root.join("part-fixtures");
    std::fs::create_dir_all(&inside).unwrap();
    let mut h = Harness::new();
    let open = |h: &mut Harness| {
        h.app.preferences.cam_fixture_library = inside.to_string_lossy().into_owned();
        let mut f = new_fields();
        refresh(&mut h.app, &mut f);
        f
    };
    // No library there either: the setting stays, and the folder is named.
    let f = open(&mut h);
    assert_eq!((h.app.preferences.cam_fixture_library.as_str(), f.library_found), (inside.to_string_lossy().as_ref(), None));
    library_with_a_vise(&root);
    let f = open(&mut h);
    assert_eq!(h.app.preferences.cam_fixture_library, root.to_string_lossy());
    assert_eq!(f.folder, root.to_string_lossy());
    assert_eq!((f.library.len(), f.library_note.clone()), (1, None));
    assert!(f.library_found.as_ref().is_some_and(|said| said.contains("part-fixtures")), "{:?}", f.library_found);
    // Set right now: nothing to say the next time.
    let mut again = new_fields();
    refresh(&mut h.app, &mut again);
    assert_eq!((again.library.len(), again.library_found), (1, None));
    let _ = std::fs::remove_dir_all(&root);
}

/// George, 2026-12-24: with a little bar under the part, the vise came in deeper than that, where the
/// outside gets cut.
#[test]
fn a_vise_starts_on_the_bar_under_the_part() {
    let doc = inch_doc();
    let (stock, bar) = (Some(0.5 * 25.4), Some(0.15 * 25.4));
    let mut u = fresh_use(&doc, &vise(), &WorkholdingFields::default());
    u.parallels = false;
    follow_jaws(&doc, &mut u, stock, bar);
    let grip = length_input::eval(&doc, &u.grip, Kind::Length).unwrap();
    assert!((grip - 0.14 * 25.4).abs() < 1e-3, "{}", u.grip);
    u.parallel_height.clear();
    tick_parallels(&doc, &mut u, "", stock, bar);
    let height = length_input::eval(&doc, &u.parallel_height, Kind::Length).unwrap();
    assert!((height - (40.0 - 0.14 * 25.4)).abs() < 1e-3, "{}", u.parallel_height);
    // Plenty of bar: as deep as without a part to mind.
    assert_eq!(starting_grip(40.0, 60.0, Some(100.0)), starting_grip(40.0, 60.0, None));
}

/// George (2026-12-19, "I like the parallel presets"): with no shop height, ticked parallels
/// start 1/8 in thick and tall enough that the stock stands 1/4 in above the jaws.
#[test]
fn parallels_nobody_sized_lift_the_stock_a_quarter_inch_above_the_jaws() {
    let doc = inch_doc();
    let mut u = fresh_use(&doc, &vise(), &WorkholdingFields::default());
    u.parallels = false;
    u.parallel_height.clear();
    u.parallel_fixed.clear();
    u.parallel_moving.clear();
    // Jaws 40 mm tall, stock 30 mm: 40 + 6.35 - 30 = 16.35 mm of parallels.
    tick_parallels(&doc, &mut u, "", Some(30.0), None);
    assert_eq!(u.parallel_height, length_input::shown(&doc, 16.35));
    assert_eq!(u.parallel_fixed, length_input::shown(&doc, 3.175));
    assert_eq!(u.parallel_moving, length_input::shown(&doc, 3.175));
    // Stock taller than the jaws: the thinnest; very thin stock: just under the jaw tops.
    for (stock, height) in [(60.0, 3.175), (2.0, 40.0 - 3.175)] {
        let mut v = fresh_use(&doc, &vise(), &WorkholdingFields::default());
        v.parallels = false;
        v.parallel_height.clear();
        tick_parallels(&doc, &mut v, "", Some(stock), None);
        assert_eq!(v.parallel_height, length_input::shown(&doc, height), "{stock} mm stock");
    }
}

/// Every vise has places for zero: the ones the library names make up its zero if it names any, and
/// the vise's own are still there to pick (no bed to set Z on). The one that holds the
/// stock comes first, and two like vises are told apart.
#[test]
fn a_vise_that_names_no_places_still_has_some_for_zero() {
    let doc = inch_doc();
    let mut f = WorkholdingFields::default();
    for _ in 0..2 {
        let u = fresh_use(&doc, &vise(), &f);
        f.uses.push(u);
    }
    let found = crate::manufacture_window::zero_fixtures(&f);
    let ids = |of: &crate::manufacture_setup::ZeroFixture| of.datums.iter().filter(|d| !d.2).map(|d| d.0.clone()).collect::<Vec<_>>();
    assert_eq!(ids(&found[0]), ["vise:bed", "vise:fixed_jaw", "vise:width"], "one place an axis");
    assert_eq!(found[0].id, holder_of(&f).unwrap().0);
    assert_ne!(found[0].id, found[1].id);
    let frame = Frame { origin: [0.0, 0.0, 50.0], x_axis: [1.0, 0.0, 0.0], z_axis: [0.0, 0.0, 1.0] };
    let bed =
        |id: &str| FixtureDatum { id: id.into(), name: "Bed".into(), kind: DatumKind::Plane, frame, moves_with_jaw: false, on_fixed_jaw: false };
    f.uses[0].def.datums = vec![bed("own")];
    let found = crate::manufacture_window::zero_fixtures(&f);
    assert_eq!(ids(&found[0]), ["own"], "the library's make up its zero");
    assert!(found[0].datums.iter().any(|d| d.0 == "vise:bed"), "{:?}", found[0].datums);
    // Not offered twice: a bed the library names is the vise's bed, one elsewhere is not.
    let at = |fixture: &str, place: &str, z: f64| solidcraft_engine::cmd::manufacture_zero_click::ZeroPlace {
        fixture: fixture.into(),
        place: place.into(),
        point: [z, 0.0, z],
        normal: [0.0, 0.0, 1.0],
        axis: Some(2),
    };
    let places = [at("a", "own", 50.0), at("a", "vise:bed", 50.0), at("a", "vise:jaw_top", 90.0), at("b", "vise:bed", 50.0)];
    let twice = places.each_ref().map(|p| crate::manufacture_window::lies_on_a_named_one(p, &places));
    assert_eq!(twice, [false, true, false, false]);
}

/// A vise added starts in the setup's offset, the next ones in the next free ones; the setup's
/// offset and the holding vise's move together; the vise the stock leaves keeps the one it ran in.
#[test]
fn each_vise_added_gets_its_own_work_offset() {
    let doc = inch_doc();
    let mut setup = String::from("G54");
    let mut f = WorkholdingFields::default();
    follow_offsets(&mut f, &mut setup);
    for _ in 0..3 {
        build::add(&doc, &mut f, &vise());
        follow_offsets(&mut f, &mut setup);
    }
    let offsets = |f: &WorkholdingFields| f.uses.iter().map(|u| u.offset.clone()).collect::<Vec<_>>();
    assert_eq!(offsets(&f), ["G54", "G55", "G56"]);
    // Typed on the way to G58: the holding vise follows once it reads.
    for typed in ["G5", "G58"] {
        setup = typed.into();
        follow_offsets(&mut f, &mut setup);
    }
    assert_eq!((offsets(&f), setup.as_str()), (vec!["G58".into(), "G55".into(), "G56".into()], "G58"));
    // One another vise has is not taken from it: the setup says it differs.
    setup = "G55".into();
    follow_offsets(&mut f, &mut setup);
    assert_eq!((offsets(&f)[0].as_str(), setup.as_str()), ("G58", "G55"));

    // The stock goes to another vise: the setup runs in its offset, and one with none keeps
    // the offset it ran in.
    setup = "G54".into();
    f.uses[0].offset.clear();
    follow_offsets(&mut f, &mut setup);
    f.uses[0].table = true;
    (f.uses[2].table, f.uses[2].place_beside) = (false, None);
    follow_offsets(&mut f, &mut setup);
    assert_eq!((offsets(&f), setup.as_str()), (vec!["G54".into(), "G55".into(), "G56".into()], "G56"));
}

/// Three vises, one per work offset: each typed offset is sent and read back, a wrong one is
/// refused by the fixture's name, and the setup's offset follows the vise holding the stock
/// only when that vise (or its offset) changes.
#[test]
fn each_vise_carries_its_work_offset_and_the_setup_follows_the_one_holding_the_stock() {
    let doc = inch_doc();
    let mut f = WorkholdingFields { uses: vec![fresh_use(&doc, &vise(), &WorkholdingFields::default())], ..Default::default() };
    for _ in 0..2 {
        let mut next = fresh_use(&doc, &vise(), &f);
        next.place_beside = None;
        (next.table_x, next.table_y, next.table_z) = ("8".into(), "0".into(), "-3".into());
        f.uses.push(next);
    }
    for (u, typed) in f.uses.iter_mut().zip(["G54", "g55", "56"]) {
        u.offset = typed.into();
    }
    let sent: Vec<FixtureUse> = serde_json::from_value(list_param(&doc, &f).unwrap()).unwrap();
    let g = |number| Some(WorkOffset::Standard { number });
    assert_eq!(sent.iter().map(|u| u.offset).collect::<Vec<_>>(), [g(54), g(55), g(56)]);
    let again = edit_fields(&doc, &json!({"workholding": sent}));
    assert_eq!(again.uses.iter().map(|u| u.offset.as_str()).collect::<Vec<_>>(), ["G54", "G55", "G56"]);
    // Opening an edit takes the holder as it is: the setup's typed offset stays.
    let mut again = again;
    assert_eq!(followed_offset(&mut again), None);
    // A new setup's first vise with an offset: the setup follows it once.
    assert_eq!(followed_offset(&mut f).as_deref(), Some("G54"));
    assert_eq!(followed_offset(&mut f), None);
    // The stock moved to the second vise: the setup runs in G55.
    f.uses[0].table = true;
    (f.uses[0].table_x, f.uses[0].table_y, f.uses[0].table_z) = ("-8".into(), "0".into(), "-3".into());
    f.uses[1].table = false;
    assert_eq!(followed_offset(&mut f).as_deref(), Some("G55"));
    // Blank: none sent, and the setup's offset is left as typed.
    f.uses[1].offset = " ".into();
    assert_eq!(followed_offset(&mut f), None);
    let sent: Vec<FixtureUse> = serde_json::from_value(list_param(&doc, &f).unwrap()).unwrap();
    assert_eq!(sent[1].offset, None);
    f.uses[2].offset = "G60".into();
    assert!(list_param(&doc, &f).unwrap_err().contains("6 in Kurt"));
}

/// George (2026-12-17): nothing starts blank. The grip box shows the jaws' full height and the
/// parallels' length box the jaws' width; left alone they are sent blank (the jaws' own, so a jaw
/// set change follows), and a typed value is the person's.
#[test]
fn the_grip_and_parallels_length_show_the_jaws_own_until_typed_over() {
    let doc = inch_doc();
    let mut def = vise();
    if let Some(seat) = def.seat.as_mut() {
        seat.jaw_width = Some(152.4);
    }
    let mut u = fresh_use(&doc, &def, &WorkholdingFields::default());
    follow_jaws(&doc, &mut u, None, None);
    assert_eq!(u.grip, length_input::shown(&doc, 40.0), "the full jaw height");
    assert_eq!(u.parallel_length, length_input::shown(&doc, 152.4), "the jaws' width");
    assert_eq!(config_of(&doc, &u).unwrap().grip, None, "still the jaws' own: sent blank");

    // Taller jaws: a box left alone follows them.
    if let Some(seat) = u.def.seat.as_mut() {
        seat.jaw_height = 50.0;
    }
    follow_jaws(&doc, &mut u, None, None);
    assert_eq!(u.grip, length_input::shown(&doc, 50.0));

    // Typed over: kept, sent, and no longer follows.
    u.grip = "1".into();
    follow_jaws(&doc, &mut u, None, None);
    assert_eq!(config_of(&doc, &u).unwrap().grip, Some(25.4));
    if let Some(seat) = u.def.seat.as_mut() {
        seat.jaw_height = 45.0;
    }
    follow_jaws(&doc, &mut u, None, None);
    assert_eq!(u.grip, "1");
    u.parallels = true;
    u.parallel_height = "1".into();
    u.parallel_fixed = "0.125".into();
    u.parallel_moving = "0.125".into();
    assert_eq!(config_of(&doc, &u).unwrap().parallels.unwrap().length, None, "the jaws' width, sent blank");
}

/// Bill's case of 2026-12-23: a Kurt on 1.5 in stock came in with its full 1.735 in jaws. The grip
/// nobody typed leaves 1/4 in of stock over the jaws, follows the stock, and is sent as shown.
#[test]
fn the_grip_follows_the_stock_height_until_typed_over() {
    let doc = inch_doc();
    let inch = |v: f64| length_input::shown(&doc, v * 25.4);
    let mut def = vise();
    if let Some(seat) = def.seat.as_mut() {
        seat.jaw_height = 1.735 * 25.4;
    }
    let mut u = fresh_use(&doc, &def, &WorkholdingFields::default());
    let at = |u: &mut UseFields, h: Option<f64>| {
        follow_jaws(&doc, u, h.map(|h| h * 25.4), None);
        (u.grip.clone(), config_of(&doc, u).unwrap().grip.map(|g| (g / 25.4 * 1e4).round() / 1e4))
    };
    assert_eq!(at(&mut u, Some(1.5)), (inch(1.25), Some(1.25)));
    assert!((above_bed(&doc, &u).unwrap() / 25.4 - 0.485).abs() < 1e-6, "needs parallels this high");
    assert_eq!(at(&mut u, Some(1.75)), (inch(1.5), Some(1.5)), "taller stock");
    assert_eq!(at(&mut u, None), (inch(1.5), Some(1.5)), "a size half typed leaves it");
    assert_eq!(at(&mut u, Some(6.0)), (inch(1.735), None), "never more than the jaws");
    assert_eq!(above_bed(&doc, &u), None, "on the bed");
    assert_eq!(at(&mut u, Some(0.3)), (inch(0.15), Some(0.15)), "thin stock: half of it, never more than it has");
    u.grip = "1".into();
    assert_eq!(at(&mut u, Some(2.0)), ("1".to_string(), Some(1.0)), "typed: the person's");
}

/// George, 2026-12-23: the gripper jaws picked on a vise already in the setup kept the plain jaws'
/// grip, and the vise was not drawn. The grip nobody typed is never deeper than the jaws picked,
/// also while the stock's height does not read; a typed one stays as typed.
#[test]
fn the_grip_follows_the_jaws_picked() {
    let doc = inch_doc();
    let mut def = vise();
    let seat = Seat { jaw_height: 2.5, ..def.seat.unwrap() };
    def.jaw_sets = vec![JawSet {
        name: "Gripper".into(),
        fixed_bodies: vec![],
        moving_bodies: vec![],
        seat: Some(seat),
        grips: JawGrip::Gripper,
        model: None,
        frame: None,
        replaces: vec![],
        grip_inset: None,
        pair: None,
    }];
    let thin = Some(0.4 * 25.4);
    for height in [thin, None] {
        let mut u = fresh_use(&doc, &def, &WorkholdingFields::default());
        follow_jaws(&doc, &mut u, thin, None);
        assert_eq!(u.grip, length_input::shown(&doc, 0.2 * 25.4), "plain jaws: half of thin stock");
        u.jaw_set = 1;
        follow_jaws(&doc, &mut u, height, None);
        assert_eq!(u.grip, length_input::shown(&doc, 2.5), "the grippers' own height ({height:?})");
        assert!(config_of(&doc, &u).unwrap().grip.is_none_or(|g| g <= 2.5), "sent no deeper than the jaws");
        u.jaw_set = 0;
        follow_jaws(&doc, &mut u, thin, None);
        assert_eq!(u.grip, length_input::shown(&doc, 0.2 * 25.4), "and back");
        u.gripper = true;
        follow_jaws(&doc, &mut u, thin, None);
        assert_eq!(u.grip, length_input::shown(&doc, 2.5), "Gripper ticked picks the same jaws");
        u.gripper = false;
        follow_jaws(&doc, &mut u, thin, None);
        u.grip = "0.25".into();
        u.jaw_set = 1;
        follow_jaws(&doc, &mut u, height, None);
        assert_eq!(u.grip, "0.25", "typed: the person's");
    }
}

/// A setup saved with the full jaw height keeps it when it is opened, on any stock and with other
/// jaws; one saved with the grip that follows its stock goes on following.
#[test]
fn opening_a_saved_setup_moves_no_vise() {
    let doc = inch_doc();
    let (tall, short) = (Some(100.0), Some(20.0));
    let saved = |grip: Option<f64>| {
        let config = FixtureConfig { grip, ..plain_config() };
        let uses = [FixtureUse {
            id: String::new(),
            def: vise(),
            config,
            at: None,
            offset: None,
            idle: false,
            group: None,
            joined: None,
            joint: None,
            piece: None,
            jaws: None,
        }];
        edit_fields(&doc, &json!({ "workholding": uses }))
    };
    let grip = |f: &WorkholdingFields| config_of(&doc, &f.uses[0]).unwrap().grip;
    let mut f = saved(None);
    for h in [None, short, None, short] {
        f.stock_height = h;
        follow_stock(&doc, &mut f);
        assert_eq!((f.uses[0].grip.clone(), grip(&f)), (length_input::shown(&doc, 40.0), None), "{h:?}");
    }
    if let Some(seat) = f.uses[0].def.seat.as_mut() {
        seat.jaw_height = 50.0;
    }
    follow_stock(&doc, &mut f);
    assert_eq!((f.uses[0].grip.clone(), grip(&f)), (length_input::shown(&doc, 50.0), None), "the whole of the new jaws");
    // On tall stock the whole jaw is what the stock gives, so it follows from there.
    let mut f = saved(None);
    for (h, want) in [(tall, None), (short, Some(starting_grip(40.0, 20.0, None)))] {
        f.stock_height = h;
        follow_stock(&doc, &mut f);
        assert_eq!(grip(&f).map(|g| (g * 1e3).round()), want.map(|g| (g * 1e3).round()));
    }
    let mut f = saved(Some(5.0));
    f.stock_height = short;
    follow_stock(&doc, &mut f);
    assert_eq!(grip(&f).map(|g| (g * 1e3).round()), Some(5000.0), "a typed grip stays");
}

/// A saved setup of the vise names no grip: following the stock does not make it another one.
#[test]
fn a_saved_setup_of_the_vise_keeps_its_name_while_the_grip_follows() {
    let doc = inch_doc();
    let mut def = vise();
    def.configs = vec![FixtureConfig { name: "Kurt".into(), ..plain_config() }];
    let mut u = fresh_use(&doc, &def, &WorkholdingFields::default());
    follow_jaws(&doc, &mut u, Some(20.0), None);
    let c = config_of(&doc, &u).unwrap();
    assert!(c.name == "Kurt" && c.grip.is_some(), "{c:?}");
    assert_eq!(use_fields(&doc, def, &c, None).config, u.config, "and opens as it again");
    u.grip = "0.1".into();
    assert_eq!(config_of(&doc, &u).unwrap().name, "", "a typed grip is another setup");
}

/// A plate and soft jaws that are components of the design stay so when their setup is opened and
/// its rows are changed, and letting go of the jaws is sent.
#[test]
fn a_saved_setup_keeps_the_components_its_fixtures_are() {
    let doc = inch_doc();
    let piece = |component, opening| Some(DesignPiece::of_shapes(component, "as made".into(), opening));
    let config = FixtureConfig { cut: Some(JawCut { into: 5.0, clearance: 0.0, to: None }), ..plain_config() };
    let one = FixtureUse {
        id: String::new(),
        def: vise(),
        config,
        at: None,
        offset: None,
        idle: false,
        group: None,
        joined: None,
        joint: None,
        piece: piece(3, None),
        jaws: piece(4, Some(50.0)),
    };
    let mut f = edit_fields(&doc, &json!({ "workholding": [one.clone()] }));
    f.loaded = workholding_param(&doc, &f).unwrap();
    let sent = |f: &WorkholdingFields| -> Vec<FixtureUse> { serde_json::from_value(workholding_param(&doc, f).unwrap().unwrap()).unwrap() };
    f.uses[0].cut_into = "0.25".into();
    let now = sent(&f);
    assert_eq!((&now[0].piece, &now[0].jaws), (&one.piece, &one.jaws));
    f.uses[0].jaws = None;
    assert_eq!(sent(&f)[0].jaws, None);
}

/// Both jaws, or either one, are sent turned end for end and come back so; turning them lets go of
/// a typed opening. A setup whose opening was typed below 0 keeps it, and it is said.
#[test]
fn reversed_jaws_are_sent_and_an_opening_below_zero_stays_and_is_said() {
    let doc = inch_doc();
    let mut u = fresh_use(&doc, &vise(), &WorkholdingFields::default());
    assert_eq!(config_of(&doc, &u).unwrap().reversed, None, "as made");
    for (pick, want) in [(1, (true, true)), (2, (true, false)), (3, (false, true))] {
        u.reversed = pick;
        let c = config_of(&doc, &u).unwrap();
        let r = c.reversed.as_ref().unwrap();
        assert_eq!((r.fixed, r.moving), want);
        assert_eq!(use_fields(&doc, u.def.clone(), &c, None).reversed, pick);
    }
    u.reversed = 0;
    u.opening = 1;
    u.opening_value = "-5.76".into();
    let c = config_of(&doc, &u).unwrap();
    assert_eq!(c.opening, Opening::Value { mm: -5.76 * 25.4 });
    let mut f = WorkholdingFields { uses: vec![use_fields(&doc, u.def.clone(), &c, None)], ..Default::default() };
    assert_eq!(config_of(&doc, &f.uses[0]).unwrap().opening, c.opening, "the jaws stay where they were");
    let said = reversed_wrong(&doc, &f, &[]);
    assert!(said.len() == 1 && said[0].contains("below 0") && said[0].contains("Reverse the jaws"), "{said:?}");
    f.uses[0].opening_value = "5.76".into();
    assert!(reversed_wrong(&doc, &f, &[]).is_empty());
}

/// Stock too wide for the jaws as made is told how far they open turned end for end.
#[test]
fn stock_too_wide_for_the_jaws_is_told_how_far_they_open_reversed() {
    let doc = inch_doc();
    let f = WorkholdingFields { uses: vec![fresh_use(&doc, &vise(), &WorkholdingFields::default())], ..Default::default() };
    let id = f.uses[0].use_id().to_string();
    let found = [SetupFinding::OpeningOutOfRange { fixture: id.clone(), needed: 254.0, max: 200.0 }];
    let plain = open_too_far(&doc, &f, &found, &[]);
    let wide = open_too_far(&doc, &f, &found, &[(id.clone(), [true, true], 279.4)]);
    let one = open_too_far(&doc, &f, &found, &[(id, [false, true], 279.4)]);
    assert!(plain.len() == 1 && !plain[0].contains("11"), "{plain:?}");
    assert!(wide.len() == 1 && wide[0].starts_with(&plain[0]) && wide[0].contains("11"), "{wide:?}");
    assert!(one.len() == 1 && one[0].contains("11") && one[0].contains(" jaw reversed") && !one[0].contains("both"), "{one:?}");
}

/// George, 2026-12-24: after the flip the jaws stayed as wide as the bar, with the part
/// loose between them.
#[test]
fn a_vise_on_what_an_earlier_setup_left_closes_on_the_part() {
    let doc = inch_doc();
    let mut f = WorkholdingFields { last_stock: true, ..Default::default() };
    f.uses.push(fresh_use(&doc, &vise(), &f));
    // On the stock while it isn't known, or known not to be, that its sides are cut to size.
    for cut in [None, Some(false)] {
        f.sides_cut = cut;
        follow_stock(&doc, &mut f);
        assert_eq!(config_of(&doc, &f.uses[0]).unwrap().opening, Opening::ToStock);
    }
    f.sides_cut = Some(true);
    follow_stock(&doc, &mut f);
    let c = config_of(&doc, &f.uses[0]).unwrap();
    assert_eq!((c.opening, c.name.as_str()), (Opening::ToPart, "Turned"), "still the saved setup");
    assert_eq!(use_fields(&doc, vise(), &c, None).opening, 2, "and opens so again");
    // Another kind of stock is closed on again, until the person picks.
    f.last_stock = false;
    follow_stock(&doc, &mut f);
    assert_eq!(config_of(&doc, &f.uses[0]).unwrap().opening, Opening::ToStock);
    f.last_stock = true;
    f.uses[0].opening_follows = false;
    follow_stock(&doc, &mut f);
    assert_eq!(config_of(&doc, &f.uses[0]).unwrap().opening, Opening::ToStock);
    // An opening typed now is round the part; one a setup was saved with stays where it was.
    let typed = UseFields { opening: 1, opening_value: "1".into(), typed_on_part: true, ..f.uses[0].clone() };
    let c = config_of(&doc, &typed).unwrap();
    assert_eq!(c.opening, Opening::ValueOnPart { mm: 25.4 });
    assert!(use_fields(&doc, vise(), &c, None).typed_on_part);
    let saved = FixtureConfig { opening: Opening::Value { mm: 25.4 }, ..plain_config() };
    assert_eq!(config_of(&doc, &use_fields(&doc, vise(), &saved, None)).unwrap().opening, saved.opening);
    // A setup saved closed on the stock stays so while nothing is known of what is left.
    let opened = |config: FixtureConfig| UseFields { opening_saved: Some(config.opening), ..use_fields(&doc, vise(), &config, None) };
    let mut saved = WorkholdingFields { last_stock: true, uses: vec![opened(plain_config())], ..Default::default() };
    follow_stock(&doc, &mut saved);
    assert!(!closes_elsewhere(&saved.uses[0]));
    assert_eq!(config_of(&doc, &saved.uses[0]).unwrap().opening, Opening::ToStock);
    // Once the first side has narrowed the bar it closes on that, and opens so again.
    let past = [0.0, 0.762, 0.0, 10.0];
    (saved.sides_cut, saved.on_sides_left) = (Some(false), Some(Some(past)));
    follow_stock(&doc, &mut saved);
    let c = config_of(&doc, &saved.uses[0]).unwrap();
    assert_eq!(c.opening, Opening::ToLeft { past });
    // That moves the vise on OK, so the card says it; opened again it stands there.
    let again = opened(c.clone());
    assert!(closes_elsewhere(&saved.uses[0]) && !closes_elsewhere(&again));
    assert!(closes_elsewhere(&UseFields { stock_left: Some([0.0, 0.5, 0.0, 10.0]), ..again.clone() }), "the first side changed since");
    assert!(!closes_elsewhere(&UseFields { opening: 2, ..saved.uses[0].clone() }), "picked by hand");
    assert_eq!((again.opening, config_of(&doc, &again).unwrap().opening), (0, c.opening));
    // It stays there while that is read again, and goes back on the bar once nothing is cut, or
    // on another kind of stock.
    saved.on_sides_left = None;
    follow_stock(&doc, &mut saved);
    assert_eq!(config_of(&doc, &saved.uses[0]).unwrap().opening, Opening::ToLeft { past });
    let mut other = saved.clone();
    saved.on_sides_left = Some(None);
    other.last_stock = false;
    for f in [&mut saved, &mut other] {
        follow_stock(&doc, f);
        assert_eq!(config_of(&doc, &f.uses[0]).unwrap().opening, Opening::ToStock);
    }
}

#[test]
fn jaws_on_the_parts_own_sides_are_a_note_and_nothing_to_put_right() {
    let doc = inch_doc();
    let f = WorkholdingFields { uses: vec![fresh_use(&doc, &vise(), &WorkholdingFields::default())], ..Default::default() };
    let found = [JawsAbove { fixture: "kurt6".into(), by: 2.54, over: JawsOver::PartSides }];
    assert!(jaws_above(&doc, &f, &found).is_empty());
    assert_eq!(on_sides(&found), [("kurt6".to_string(), 2.54)]);
}
