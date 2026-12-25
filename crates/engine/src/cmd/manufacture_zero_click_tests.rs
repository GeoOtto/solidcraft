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
        "origin": [500, 0, 0], "x_axis": [0, 1, 0], "z_axis": [0, 0, 1],
        "workholding": [{"def": def, "config": {}}],
    });
    let preview = super::super::manufacture_pick::preview(&s, &p).unwrap();
    let (setup, stock_box) = &**preview.made.as_ref().unwrap();
    assert_eq!(preview.zero_sides, [Some(0), Some(0), Some(2)], "zero is on the stock's left, front and top");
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
    assert_eq!(sides_of_zero([0.0, -5.0, -20.0], [10.0, 5.0, 0.0]), [Some(0), Some(1), Some(2)]);
    assert_eq!(sides_of_zero([1.0, -5.1, -20.0], [10.0, 5.0, 2.0]), [None; 3]);
}
