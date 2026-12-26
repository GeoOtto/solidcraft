//! The fixture library editor: a model becomes a vise by clicks alone, the saved entry is the
//! library's, and what the panel says is in the person's words.

use std::path::Path;

use serde_json::json;

use super::*;
use crate::scenario::Harness;
use solidcraft_engine::doc::manufacture::model::JawGrip;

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

fn saved_vise() -> FixtureDef {
    serde_json::from_value(json!({
        "id": "kurt", "name": "Kurt", "kind": "vise", "source": "test",
        "model": {"path": "vises/kurt.step", "sha256": ""},
        "parts": [
            {"name": "base", "bodies": ["Body"], "role": "base"},
            {"name": "fixed jaw", "bodies": ["Fixed"], "role": "fixed_jaw"},
            {"name": "moving jaw", "bodies": ["Moving"], "role": "moving_jaw"}
        ],
        "slide": {"axis": [0.0, 1.0, 0.0], "model_opening": 50.0, "open_max": 200.0},
        "seat": {"frame": {"origin": [0.0, 0.0, 50.0], "x_axis": [1.0, 0.0, 0.0], "z_axis": [0.0, 0.0, 1.0]},
                 "jaw_height": 40.123456789, "jaw_width": 152.4},
        "jaw_sets": [], "mounts": [], "stations": [], "configs": []
    }))
    .unwrap()
}

#[test]
fn rows_left_as_they_are_keep_the_saved_values_exactly() {
    let h = Harness::new();
    let def = saved_vise();
    let bodies = ["Body".to_string(), "Fixed".to_string(), "Moving".to_string()];
    let e = Edit::of(&h.app, &def, Some("hash".into()), Some(true), false, &bodies);
    let made = e.fixture(&h.app).unwrap();
    assert_eq!(made.seat, def.seat, "a measured seat is never rounded by being shown");
    assert_eq!(made.slide.map(|s| s.centering), Some(false));

    // Typed size and self-centering are saved.
    let mut e = Edit::of(&h.app, &def, Some("hash".into()), Some(true), false, &bodies);
    e.dims.jaw_height = "1.5 in".into();
    e.dims.jaw_width = String::new();
    e.dims.centering = true;
    let made = e.fixture(&h.app).unwrap();
    let seat = made.seat.unwrap();
    assert!((seat.jaw_height - 38.1).abs() < 1e-9 && seat.jaw_width.is_none(), "{seat:?}");
    assert_eq!(made.slide.map(|s| s.centering), Some(true));
    // Drawn 50 mm open: the stock then stands on the line between the jaws, not on one jaw's face.
    assert_eq!(seat.frame.origin, [0.0, 25.0, 50.0]);
    let again = Edit::of(&h.app, &made, Some("hash".into()), Some(true), false, &bodies).fixture(&h.app).unwrap();
    assert_eq!(again.seat, made.seat, "saved again, it moves no further");
    e.dims.jaw_width = "0 in".into();
    let why = e.clone().fixture(&h.app).unwrap_err();
    assert!(why.contains(tr!("ui.cam.fixlib_jaw_width")) && why.contains(tr!("ui.cam.fixlib_more_than_zero")), "{why}");
    e.dims.jaw_width = String::new();
    e.dims.jaw_height = "-2 mm".into();
    assert!(e.fixture(&h.app).unwrap_err().contains(tr!("ui.cam.fixlib_more_than_zero")));
}

#[test]
fn a_jaw_version_from_its_own_file_is_named_told_its_grip_and_its_floor() {
    let h = Harness::new();
    let def = saved_vise();
    let bodies = ["Body".to_string(), "Fixed".to_string(), "Moving".to_string()];
    let mut e = Edit::of(&h.app, &def, Some("hash".into()), Some(true), false, &bodies);
    assert_eq!(e.vise_jaws(), vec!["Fixed".to_string(), "Moving".to_string()]);
    let model = ModelRef { path: "jaws/Kurt DT jaws.step".into(), sha256: "abc".into() };
    let doc = &h.app.session.doc;
    let mut j = JawEdit::from_file(doc, &e.def, model.clone(), &["Jaw 1".into(), "Jaw 2".into(), "Moving plate".into()], &e.vise_jaws());
    assert_eq!(j.name, "Kurt DT jaws", "named after its file");
    assert_eq!(j.bodies, vec![("Jaw 1".to_string(), false), ("Jaw 2".to_string(), true), ("Moving plate".to_string(), true)]);
    assert_eq!(j.set.replaces, vec!["Fixed".to_string(), "Moving".to_string()], "it takes the place of the vise's jaws");
    j.grip = 2;
    j.angle = "45 deg".into();
    j.height = "0.08 in".into();
    j.width_min = "0.5 in".into();
    j.width_max = "3 in".into();
    j.raise = "0.25 in".into();
    j.seat_height = "0.08 in".into();
    e.jaws.push(j);
    let made = e.fixture(&h.app).unwrap();
    let set = &made.jaw_sets[0];
    assert_eq!(set.model.as_ref(), Some(&model));
    assert_eq!(
        (set.fixed_bodies.clone(), set.moving_bodies.clone()),
        (vec!["Jaw 1".to_string()], vec!["Jaw 2".to_string(), "Moving plate".to_string()])
    );
    let JawGrip::Dovetail { rule } = set.grips else { panic!("{:?}", set.grips) };
    assert!((rule.angle - std::f64::consts::FRAC_PI_4).abs() < 1e-9 && (rule.height - 2.032).abs() < 1e-9 && (rule.width_max - 76.2).abs() < 1e-9);
    let seat = set.seat.expect("dovetail jaws always carry their seat");
    assert!((seat.frame.origin[2] - (50.0 + 6.35)).abs() < 1e-9 && (seat.jaw_height - 2.032).abs() < 1e-9, "{seat:?}");
    assert_eq!(seat.frame.x_axis, def.seat.unwrap().frame.x_axis);
    assert_eq!(set.frame, None, "drawn in the vise's place");
    // The vise's own parts are not changed by the version.
    assert_eq!(made.parts.len(), 3);

    // Opened again, the version's rows show what was saved and keep it.
    let again = Edit::of(&h.app, &made, Some("hash".into()), Some(true), false, &bodies);
    assert_eq!(again.jaws[0].grip, 2);
    assert_eq!(again.fixture(&h.app).unwrap().jaw_sets, made.jaw_sets);

    // The vise turned (fixed jaw on the other side) or measured again: a version left alone
    // follows it, the same height above the vise's floor.
    let mut turned_vise = again.clone();
    turned_vise.back = !turned_vise.back;
    turned_vise.def.seat = turned_vise.def.seat.map(turned);
    turned_vise.def.seat.as_mut().unwrap().frame.origin[2] = 60.0;
    let followed = turned_vise.fixture(&h.app).unwrap().jaw_sets[0].seat.unwrap();
    assert_eq!(followed.frame.x_axis, [-1.0, 0.0, 0.0]);
    assert!((followed.frame.origin[2] - (60.0 + 6.35)).abs() < 1e-9 && (followed.jaw_height - 2.032).abs() < 1e-9, "{followed:?}");

    // Where the file sits; a nameless version is refused; Plain drops the seat it doesn't ask for.
    let mut e = again;
    e.jaws[0].at[1] = "1 in".into();
    assert_eq!(e.clone().fixture(&h.app).unwrap().jaw_sets[0].frame.map(|f| f.origin), Some([0.0, 25.4, 0.0]));
    e.jaws[0].grip = 0;
    e.jaws[0].own_seat = false;
    let plain = e.clone().fixture(&h.app).unwrap();
    assert_eq!((plain.jaw_sets[0].grips, plain.jaw_sets[0].seat), (JawGrip::Plain, None));
    e.jaws[0].name = " ".into();
    assert_eq!(e.fixture(&h.app).unwrap_err(), tr!("ui.cam.fixlib_version_need_name"));
}

/// The library's list with a vise, a riser with a nickname and a fixture saved from both.
fn listed(root: &Path) -> (Harness, String) {
    let _ = std::fs::remove_dir_all(root);
    std::fs::create_dir_all(root).unwrap();
    let folder = root.to_string_lossy().to_string();
    let part = |body: &str, role: &str| json!({"name": role, "bodies": [body], "role": role});
    let made = |id: &str, name: &str, kind: &str, more: Value| {
        let mut v = json!({"id": id, "name": name, "kind": kind, "source": "test", "model": {"path": "Shop vise.step", "sha256": ""}});
        for (k, x) in more.as_object().unwrap() {
            v[k] = x.clone();
        }
        v
    };
    let frame = |z: f64| json!({"origin": [0, 0, z], "x_axis": [1, 0, 0], "z_axis": [0, 0, 1]});
    let vise = made(
        "vise",
        "PN-100",
        "vise",
        json!({
            "parts": [part("Body", "base"), part("Fixed", "fixed_jaw"), part("Moving", "moving_jaw")],
            "slide": {"axis": [0, 1, 0], "model_opening": 50.0, "open_max": 127.0},
            "seat": {"frame": frame(50.0), "jaw_height": 40.0},
        }),
    );
    let riser = made("riser", "PN-200", "plate", json!({"nickname": "Tall one", "parts": [part("Body", "base")], "stations": [frame(100.0)]}));
    vise_model(root);
    let mut h = Harness::new();
    for f in [vise, riser] {
        run(&mut h.app, "cam.fixtures.save", json!({"folder": folder, "fixture": f})).unwrap();
    }
    let saved = run(&mut h.app, "cam.fixtures.library", json!({"folder": folder})).unwrap();
    let [vise, riser] = ["vise", "riser"].map(|id| saved["fixtures"].as_array().unwrap().iter().find(|f| f["id"] == id).unwrap().clone());
    let setup = json!({
        "stock": {"kind": "box", "min": [0, 0, -30], "max": [60, 50, 0]},
        "workholding": [{"def": vise, "config": {"on": {"fixture": "riser", "station": 1}}}, {"def": riser, "config": {}}],
    });
    run(&mut h.app, "cam.fixtures.built.save", json!({"folder": folder, "setup": setup, "uses": ["vise", "riser"], "name": "Vise on it"})).unwrap();
    h.app.home.open = false;
    h.app.preferences.cam_fixture_library = folder.clone();
    h.app.start("cam.fixtures.library");
    h.frames(3);
    (h, folder)
}

fn press(h: &mut Harness, target: &str) {
    h.step(&json!({"click": {"handle": target}})).unwrap_or_else(|e| panic!("{target}: {e}"));
    h.frames(3);
}

#[test]
fn the_list_shows_every_fixture_by_its_kind_as_pictures_or_lines() {
    let root = solidcraft_engine::io::vfs::temp_dir().join(format!("sc-fixture-list-{}", std::process::id()));
    let (mut h, _) = listed(&root);
    let at = |key: &str| crate::scenario::rect_of(&format!("cam:fixture:{key}"));
    let tall = |key: &str| at(key).map_or(0.0, |r| r.height());
    for key in ["vise", "riser", "vise-on-it"] {
        assert!(tall(key) > 80.0, "{key} is a picture tile: {:?}", at(key));
    }
    assert!(h.app.preferences.cam_fixture_pictures, "it opens on the pictures");
    h.app.preferences.cam_fixture_pictures = false;
    h.frames(2);
    assert!(tall("vise") < 60.0, "one line each: {:?}", at("vise"));

    // Folded, a kind's fixtures are gone from sight; found by nickname or number, never folded.
    press(&mut h, "cam:fold:cam_fixlib_risers");
    assert!(at("riser").is_none() && at("vise").is_some());
    form_mut(&mut h.app).unwrap().find = "tall".into();
    h.frames(2);
    assert!(at("riser").is_some() && at("vise").is_none() && at("vise-on-it").is_none());

    // The one with the star stands first among its kind, whichever was put in first.
    let f = form_mut(&mut h.app).unwrap();
    f.find.clear();
    let mut second = f.fixtures.iter().find(|(d, _, _)| d.id == "vise").unwrap().clone();
    second.0.id = "vise-2".into();
    f.fixtures.push(second);
    f.default_fixture = None;
    h.frames(2);
    let above = |a: &str, b: &str| at(a).unwrap().top() < at(b).unwrap().top();
    assert!(above("vise", "vise-2"));
    form_mut(&mut h.app).unwrap().default_fixture = Some("vise-2".into());
    h.frames(2);
    assert!(above("vise-2", "vise"));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn the_dots_give_a_nickname_the_star_and_a_removal_asked_twice() {
    let root = solidcraft_engine::io::vfs::temp_dir().join(format!("sc-fixture-dots-{}", std::process::id()));
    let (mut h, _) = listed(&root);
    let ask = |h: &mut Harness, id: &str, item: &str| {
        let mut f = form_mut(&mut h.app).unwrap().clone();
        let i = f.fixtures.iter().position(|(d, _, _)| d.id == id).unwrap();
        let ctx = egui::Context::default();
        picked_in_menu(&mut h.app, &ctx, &mut f, i, item);
        *form_mut(&mut h.app).unwrap() = f;
        h.frames(2);
        i
    };
    let answer = |h: &mut Harness, i: usize, a: Answer| {
        let mut f = form_mut(&mut h.app).unwrap().clone();
        answer_given(&mut h.app, &mut f, i, a);
        *form_mut(&mut h.app).unwrap() = f;
        h.frames(2);
    };
    let i = ask(&mut h, "vise", "nickname");
    assert_eq!(form(&h.app).unwrap().renaming, Some(("vise".into(), String::new())));
    answer(&mut h, i, Answer::Nickname("Old faithful".into()));
    ask(&mut h, "vise", "default");
    let f = form(&h.app).unwrap();
    assert!(!matches!(f.note, Some(Err(_))), "{:?}", f.note);
    assert_eq!(f.fixtures.iter().find(|(d, _, _)| d.id == "vise").map(|(d, _, _)| d.called()), Some("Old faithful"));
    assert_eq!(f.default_fixture.as_deref(), Some("vise"));
    // The nickname goes on without the star going with it.
    let i = ask(&mut h, "vise", "nickname");
    answer(&mut h, i, Answer::Nickname(String::new()));
    assert_eq!(form(&h.app).unwrap().default_fixture.as_deref(), Some("vise"));

    let i = ask(&mut h, "riser", "remove");
    let f = form(&h.app).unwrap();
    assert_eq!((f.remove_ask.as_deref(), f.fixtures.len()), (Some("riser"), 2), "asked first");
    answer(&mut h, i, Answer::Cancel);
    assert_eq!(form(&h.app).unwrap().fixtures.len(), 2);
    let i = ask(&mut h, "riser", "remove");
    answer(&mut h, i, Answer::Remove);
    let f = form(&h.app).unwrap();
    assert_eq!(f.fixtures.iter().map(|(d, _, _)| d.id.as_str()).collect::<Vec<_>>(), ["vise"], "{:?}", f.note);
    // The last one goes too, and its star with it.
    let i = ask(&mut h, "vise", "remove");
    answer(&mut h, i, Answer::Remove);
    let f = form(&h.app).unwrap();
    assert!(f.fixtures.is_empty() && f.default_fixture.is_none(), "{:?}", f.note);
    let _ = std::fs::remove_dir_all(&root);
}
