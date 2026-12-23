//! A fixture set on the machine's table gives the work offset its place, and keeps giving it.

use serde_json::{Value, json};
use solidcraft_doc::manufacture::model::FixtureDef;

use crate::Session;

const IN: f64 = 25.4;

#[test]
fn a_fixture_set_on_the_table_gives_the_work_offsets_place_through_every_change() {
    let dir = tempfile::Builder::new().prefix("solidcraft-table-").tempdir_in(solidcraft_io::vfs::temp_dir()).unwrap();
    let mut s = Session::default();
    let plate = json!({"folder": dir.path().to_string_lossy(), "name": "P", "length": 8.0 * IN, "width": 8.0 * IN, "thickness": 50.0});
    let made = s.execute("cam.fixtures.new_plate", &plate).unwrap();
    let def: FixtureDef = serde_json::from_value(made["fixture"].clone()).unwrap();
    let place = |s: &Session| s.doc.manufacture.setups[0].offset_place.clone();
    let at = |s: &Session, want: [f64; 3]| {
        let got = place(s).unwrap().at;
        assert!(got.iter().zip(&want).all(|(a, b)| (a - b).abs() < 1e-6), "{got:?}, not {want:?}");
    };
    // The plate's top is under the middle of the stock's bottom, (30, 25, -30); its mount is in
    // the middle of its own bottom, 50 lower. That stands at X -400, Y -200, Z -500.
    let on = |mount: [f64; 3]| json!({"fixture": def.id, "mount": mount});
    let p = json!({
        "stock": {"kind": "box", "min": [0, 0, -30], "max": [60, 50, 0]},
        "workholding": [{"def": def, "config": {}}],
        "offset_place": on([-400.0, -200.0, -500.0]),
    });
    let id = s.execute("cam.setup.create", &p).unwrap()["setup"].clone();
    at(&s, [-430.0, -225.0, -420.0]);

    // Taller stock on the same plate: zero is still on the stock's top, so it goes up.
    let mut update = |p: Value| {
        let mut p = p;
        p["setup"] = id.clone();
        s.execute("cam.setup.update", &p).map(|_| s.doc.manufacture.setups[0].offset_place.clone())
    };
    let near = |p: Option<solidcraft_doc::manufacture::model::OffsetPlace>, want: [f64; 3]| {
        let got = p.unwrap().at;
        assert!(got.iter().zip(&want).all(|(a, b)| (a - b).abs() < 1e-6), "{got:?}, not {want:?}");
    };
    near(update(json!({"stock": {"kind": "box", "min": [0, 0, -40], "max": [60, 50, 0]}})).unwrap(), [-430.0, -225.0, -410.0]);
    // Moved on the table.
    near(update(json!({"offset_place": on([-300.0, -200.0, -500.0])})).unwrap(), [-330.0, -225.0, -410.0]);
    // Half of a place is refused, and nothing changes.
    assert!(update(json!({"offset_place": {"fixture": "p"}})).is_err());
    near(update(json!({"name": "OP50"})).unwrap(), [-330.0, -225.0, -410.0]);
    // A typed place wins, and the fixture no longer moves it.
    near(update(json!({"offset_place": {"at": [1.0, 2.0, 3.0]}})).unwrap(), [1.0, 2.0, 3.0]);
    near(update(json!({"stock": {"kind": "box", "min": [0, 0, -30], "max": [60, 50, 0]}})).unwrap(), [1.0, 2.0, 3.0]);
    // Taken out of the setup, the fixture takes its place with it.
    near(update(json!({"offset_place": on([-400.0, -200.0, -500.0])})).unwrap(), [-430.0, -225.0, -420.0]);
    assert_eq!(update(json!({"workholding": []})).unwrap(), None);
}
