//! Zero from a click on a fixture's model.

use solidcraft_derive::json;
use solidcraft_doc::manufacture::model::FixtureDef;

use super::*;

const IN: f64 = 25.4;

/// George's 2-10865 (2026-12-24): a click on the vise's bed did nothing and said nothing.
#[test]
fn a_click_on_a_fixtures_named_face_picks_it_and_any_other_face_picks_none() {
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
        "workholding": [{"def": def, "config": {}}],
    });
    let preview = super::super::manufacture_pick::preview(&s, &p).unwrap();
    let (setup, stock_box) = &**preview.made.as_ref().unwrap();
    assert_eq!(preview.zero_sides, [Some((false, 0)), Some((false, 0)), Some((false, 2))], "zero is on the stock's left, front and top");
    let top = preview.zero_places.iter().find(|p| p.place == "top").unwrap();
    assert_eq!((top.fixture.as_str(), top.axis), (id.as_str(), Some(2)), "a level place sets Z");
    assert!((top.point[2] + 30.0).abs() < 1e-9, "{top:?}");

    let design = |p: [f64; 3]| from_wcs(&setup.wcs, p);
    // Zero an inch over that place: Z alone, X and Y on the stock's sides.
    let side = |axis: &str| json!({"on": "side", "of": "stock", "axis": axis, "side": "min"});
    let over = json!({"on": "away", "axis": "z", "by": IN, "pick": {"on": "datum", "fixture": id, "datum": "top"}});
    let picks: Vec<ZeroPick> = serde_json::from_value(json!([side("x"), side("y"), over])).unwrap();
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
    // Its side, from outside: met, and none of its places. Past the plate: nothing.
    let side = click([500.0, 25.0, -45.0], [400.0, 25.0, -45.0]).unwrap();
    assert_eq!((side.fixture.as_str(), side.pick), (id.as_str(), None));
    assert_eq!(click([400.0, 25.0, 100.0], [400.0, 25.0, 0.0]), None);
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
