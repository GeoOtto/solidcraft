//! Zero from a click on a fixture's model.

use solidcraft_derive::json;
use solidcraft_doc::manufacture::model::FixtureDef;

use super::*;

const IN: f64 = 25.4;

/// George, 2026-12-24: a click on the vise's bed did nothing and said nothing.
#[test]
fn a_click_on_a_fixtures_named_face_picks_it_and_any_other_flat_face_itself() {
    let dir = tempfile::Builder::new().prefix("solidcraft-zero-click-").tempdir_in(solidcraft_io::vfs::temp_dir()).unwrap();
    let mut s = Session::default();
    let plate = json!({"folder": dir.path().to_string_lossy(), "name": "P", "length": 8.0 * IN, "width": 8.0 * IN, "thickness": 1.5 * IN});
    let made = s.execute("cam.fixtures.new_plate", &plate).unwrap();
    let mut fixture = made["fixture"].clone();
    // Its top is named; its sides are not.
    let frame = json!({"origin": [0, 0, 1.5 * IN], "x_axis": [1, 0, 0], "z_axis": [0, 0, 1]});
    fixture["datums"] = json!([{"id": "top", "name": "Top", "kind": "plane", "frame": frame}]);
    let def: FixtureDef = serde_json::from_value(fixture).unwrap();
    let id = def.id.clone();
    // The setup's zero is off the design's, and turned a quarter: X is the design's Y.
    let p = json!({
        "stock": {"kind": "box", "min": [0, 0, -30], "max": [60, 50, 0]},
        "wcs": {"origin": [500, 0, 0], "x_axis": [0, 1, 0], "z_axis": [0, 0, 1]},
        "workholding": [{"def": &def, "config": {}}],
    });
    let preview = super::super::manufacture_pick::preview(&s, &p).unwrap();
    let (setup, stock_box) = &**preview.made.as_ref().unwrap();
    assert_eq!(preview.zero_sides, [Some((false, 0)), Some((false, 0)), Some((false, 2))], "zero is on the stock's left, front and top");
    let top = preview.zero_places.iter().find(|p| p.place == "top").unwrap();
    assert_eq!((top.fixture.as_str(), top.axis), (id.as_str(), Some(2)), "a level place sets Z");
    assert!((top.point[2] + 30.0).abs() < 1e-9, "{top:?}");

    let design = |p: [f64; 3]| from_wcs(&setup.wcs, p);
    // Zero an inch over that place: Z alone, X and Y on the stock's sides.
    let side_of = |axis: &str| json!({"on": "side", "of": "stock", "axis": axis, "side": "min"});
    let over = json!({"on": "away", "axis": "z", "by": IN, "pick": {"on": "datum", "fixture": id, "datum": "top"}});
    let picks: Vec<ZeroPick> = serde_json::from_value(json!([side_of("x"), side_of("y"), over])).unwrap();
    let zero = super::super::manufacture_zero::read(&s, &p, &picks).unwrap().zero.unwrap();
    let want = design([0.0, 0.0, -30.0 + IN]);
    assert!((0..3).all(|k| (zero[k] - want[k]).abs() < 1e-9), "{zero:?} {want:?}");
    let click = |at: [f64; 3], to: [f64; 3]| {
        let (a, b) = (design(at), design(to));
        let direction = std::array::from_fn(|k| b[k] - a[k]);
        on_fixture(setup, *stock_box, &preview.zero_places, dir.path(), a, direction).unwrap()
    };
    let hit = click([110.0, 45.0, 100.0], [110.0, 45.0, 0.0]).unwrap();
    assert_eq!(hit.pick, Some(ZeroPick::Datum { fixture: id.clone(), datum: "top".into() }));
    let at = design([110.0, 45.0, -30.0]);
    assert!((0..3).all(|k| (hit.at[k] - at[k]).abs() < 1e-6), "{hit:?}");
    // Its side, from outside: none of its places, so the face itself, which sets X. Zero on it is
    // where the ray met it, and follows the plate. Past the plate: nothing.
    let side = click([500.0, 25.0, -45.0], [400.0, 25.0, -45.0]).unwrap();
    assert_eq!((side.fixture.as_str(), side.axes.as_slice()), (id.as_str(), [0].as_slice()));
    let on_side = side.pick.clone().unwrap();
    assert!(matches!(&on_side, ZeroPick::Fixture { fixture, geometry: ZeroGeometry::Face { .. }, .. } if *fixture == id), "{on_side:?}");
    let x = json!({"on": "axes", "axes": ["x"], "pick": serde_json::to_value(&on_side).unwrap()});
    s.cam_fixture_folder = Some(dir.path().to_string_lossy().into_owned());
    let picks: Vec<ZeroPick> = serde_json::from_value(json!([x, side_of("y"), side_of("z")])).unwrap();
    let zero = super::super::manufacture_zero::read(&s, &p, &picks).unwrap().zero.unwrap();
    // X of the setup is the design's Y.
    assert!((zero[1] - side.at[1]).abs() < 1e-6, "{zero:?} {:?}", side.at);
    // The face is the fixture's, so it means the same on another job: a template keeps it.
    let mut on_the_face = p.clone();
    on_the_face["wcs"] = json!({"x_axis": [0, 1, 0], "z_axis": [0, 0, 1], "origin_at": {"at": "picks", "picks": picks}});
    let made = s.execute("cam.setup.create", &on_the_face).unwrap();
    let keep = json!({"folder": dir.path().to_string_lossy(), "setup": made["setup"], "name": "On the side"});
    assert_eq!(s.execute("cam.setup.save_template", &keep).unwrap()["left_out"], json!(["stock_place"]), "a typed stock with no part to stand off");
    let saved: serde_json::Value = serde_json::from_slice(&std::fs::read(dir.path().join("templates/on-the-side.json")).unwrap()).unwrap();
    assert_eq!(saved["zero_from"][0]["pick"], serde_json::to_value(&on_side).unwrap());
    // The window's thread looks at no file (Verify Vera, 2026-12-29): with the shop's folder gone
    // the zero can't be told until a thread beside it has looked. Everything else reads the file
    // itself, or the design's copy of it.
    use super::super::manufacture_fixture_solids::{models_beside_changed, models_waiting};
    use super::super::manufacture_zero::{ZeroCheck, check_setup, check_setup_in_window, read_in_window};
    let setup = s.doc.manufacture.setup(made["setup"].as_str().unwrap()).unwrap().clone();
    // Save made the plate a component of the design, whose body has a name of its own there: the zero
    // holds all the same, and the same click gives the same pick.
    let now = super::super::manufacture_stock_joint::follow(&s, &setup).into_owned();
    assert!(now.workholding[0].def.parts[0].bodies != def.parts[0].bodies, "{:?}", now.workholding[0].def.parts);
    assert_eq!(check_setup(&s, &setup), ZeroCheck::Holds);
    // Zero is on that face, and on the stock's front and bottom.
    let ray = [[100.0, 25.0, -15.0], [-100.0, 25.0, -15.0]].map(|p| from_wcs(&now.wcs, p));
    let again = on_fixture(&now, None, &[], dir.path(), ray[0], std::array::from_fn(|k| ray[1][k] - ray[0][k])).unwrap().unwrap();
    assert_eq!(again.pick, side.pick);
    s.cam_fixture_files_beside = true;
    assert_eq!(check_setup_in_window(&s, &setup), Some(ZeroCheck::Holds), "its model is in memory");
    s.cam_fixture_folder = Some(dir.path().join("away").to_string_lossy().into_owned());
    assert_eq!(check_setup_in_window(&s, &setup), None);
    assert_eq!(read_in_window(&s, &p, setup.zero_from.as_ref().unwrap()), Ok(None));
    assert!(super::super::manufacture_pick::preview(&s, &on_the_face).unwrap_err().contains("still being read"));
    let lost = |now: Option<ZeroCheck>| matches!(now, Some(ZeroCheck::Unresolved(why)) if why.contains("missing"));
    models_waiting().unwrap().run();
    assert_eq!(check_setup_in_window(&s, &setup), Some(ZeroCheck::Holds), "the design holds the plate's file");
    assert_eq!(check_setup(&s, &setup), ZeroCheck::Holds);
    // One the design doesn't hold is lost, and why is said. The same answer again is no news.
    let in_design = setup;
    let mut setup = in_design.clone();
    let model = setup.workholding[0].def.model.path.clone();
    let text = [std::fs::read(dir.path().join(&model)).unwrap(), b"/* another */".to_vec()].concat();
    setup.workholding[0].piece = None;
    setup.workholding[0].def.model.sha256 = super::super::manufacture_fixture_solids::sha256_hex(&text);
    assert_eq!(check_setup_in_window(&s, &setup), None);
    let before = models_beside_changed();
    assert!(lost(Some(check_setup(&s, &setup))));
    models_waiting().unwrap().run();
    let told = models_beside_changed();
    assert!(told > before && lost(check_setup_in_window(&s, &setup)));
    // The folder comes back with nothing changed in the design: what was missing is looked for.
    let missing = || super::super::manufacture_fixture_files::models_missing(&s);
    missing().unwrap().run();
    assert!(missing().is_some() && lost(check_setup_in_window(&s, &setup)), "still gone");
    let away = dir.path().join("away");
    std::fs::create_dir_all(away.join(&model).parent().unwrap()).unwrap();
    std::fs::write(away.join(&model), &text).unwrap();
    missing().unwrap().run();
    assert!(missing().is_none() && models_beside_changed() > told);
    assert_eq!(check_setup_in_window(&s, &setup), Some(ZeroCheck::Holds));
    s.cam_fixture_folder = Some(dir.path().to_string_lossy().into_owned());
    let setup = in_design;
    assert_eq!(check_setup_in_window(&s, &setup), Some(ZeroCheck::Holds));
    assert_eq!(click([400.0, 25.0, 100.0], [400.0, 25.0, 0.0]), None);
    // Changed in the design it is a piece of its own, and the pick is asked for again.
    let component = setup.workholding[0].piece.as_ref().unwrap().component;
    s.execute("component.activate", &json!({"component": component})).unwrap();
    s.execute("solid.box", &json!({"length": 10, "width": 10, "height": 10, "corner": [0, 0, -500], "operation": "new"})).unwrap();
    s.execute("component.activate", &json!({"component": 0})).unwrap();
    let now = check_setup(&s, &setup);
    assert!(matches!(&now, ZeroCheck::Unresolved(why) if why.contains("changed in the design")), "{now:?}");
}

#[test]
fn the_side_zero_is_on_is_told_only_when_it_is_on_one() {
    let stock = Some(([0.0, -5.0, -20.0], [10.0, 5.0, 2.0]));
    let part = Some(([1.0, -4.0, -19.0], [9.0, 4.0, 0.0]));
    assert_eq!(side_on(stock, part), [Some((false, 0)), Some((false, 1)), Some((true, 2))], "the stock's first");
    assert_eq!(side_on(None, part), [None, Some((true, 1)), Some((true, 2))]);
    assert_eq!(side_on(Some(([1.0, -5.1, -20.0], [10.0, 5.0, 2.0])), None), [None; 3]);
}

/// George's OP60 (Verify Vera, 2026-12-25): a second setup's stock is what the first left, and zero
/// can't be kept on a side of that. Its zero reads as on the part's sides, which can be saved.
#[test]
fn a_second_setups_zero_is_on_the_parts_sides_and_saves_with_z_elsewhere() {
    let mut s = Session::default();
    s.execute("solid.box", &json!({"length": 40, "width": 30, "height": 20, "body_name": "Part"})).unwrap();
    let first = s.execute("cam.setup.create", &json!({})).unwrap()["setup"].clone();
    let p = json!({"part_bodies": ["Part"], "stock": {"kind": "from_setup", "setup": first}, "wcs": {"origin": [0, 15, 20], "x_axis": [1, 0, 0], "z_axis": [0, 0, 1]}});
    let preview = super::super::manufacture_pick::preview(&s, &p).unwrap();
    assert_eq!(preview.zero_sides, [Some((true, 0)), Some((true, 1)), Some((true, 2))]);
    let picks = |of: &str| -> Vec<ZeroPick> {
        let side = |axis: &str, side: &str| json!({"on": "side", "of": of, "axis": axis, "side": side});
        serde_json::from_value(json!([side("x", "min"), side("y", "mid"), side("z", "min")])).unwrap()
    };
    let read = |of: &str| super::super::manufacture_zero::read(&s, &p, &picks(of)).unwrap();
    let zero = read("part").zero.unwrap();
    assert!((0..3).all(|k| (zero[k] - [0.0, 15.0, 0.0][k]).abs() < 1e-9), "{zero:?}");
    assert!(read("stock").zero.is_err(), "why it is the part's");
}

/// A jaw whose model can't be read isn't drawn, so a click on it went to the bed behind it
/// (Verify Vera, 2026-12-25): it says so instead.
#[test]
fn a_click_past_a_piece_that_cant_be_read_says_so() {
    let dir = tempfile::Builder::new().prefix("solidcraft-zero-unread-").tempdir_in(solidcraft_io::vfs::temp_dir()).unwrap();
    let mut s = Session::default();
    let plate = json!({"folder": dir.path().to_string_lossy(), "name": "P", "length": 200, "width": 200, "thickness": 40});
    let mut fixture = s.execute("cam.fixtures.new_plate", &plate).unwrap()["fixture"].clone();
    let click = |s: &Session, fixture: &serde_json::Value| {
        let p = json!({"stock": {"kind": "box", "min": [0, 0, -30], "max": [60, 50, 0]}, "wcs": {"origin": [0, 0, 0], "x_axis": [1, 0, 0], "z_axis": [0, 0, 1]}, "workholding": [{"def": fixture, "config": {}}]});
        let preview = super::super::manufacture_pick::preview(s, &p).unwrap();
        let (setup, stock_box) = &**preview.made.as_ref().unwrap();
        on_fixture(setup, *stock_box, &preview.zero_places, dir.path(), [90.0, 60.0, 100.0], [0.0, 0.0, -1.0])
    };
    assert!(click(&s, &fixture).unwrap().is_some());
    fixture["parts"].as_array_mut().unwrap().push(json!({"name": "stop", "bodies": ["Not in the model"], "role": "base"}));
    assert!(click(&s, &fixture).unwrap_err().contains("can't be read"));
}
