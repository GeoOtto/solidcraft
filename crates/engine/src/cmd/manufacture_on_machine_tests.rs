//! A fixture set on the machine's table gives the work offset its place, and keeps giving it.

use serde_json::{Value, json};
use solidcraft_doc::manufacture::model::{FixtureDef, OffsetPlace, SetupFinding};

use crate::Session;

const IN: f64 = 25.4;

/// A plate to stand on the table: its top is under the middle of the stock's bottom, and its
/// mount in the middle of its own bottom, 50 lower.
fn plate(s: &mut Session) -> FixtureDef {
    let dir = tempfile::Builder::new().prefix("solidcraft-table-").tempdir_in(solidcraft_io::vfs::temp_dir()).unwrap();
    let plate = json!({"folder": dir.path().to_string_lossy(), "name": "P", "length": 8.0 * IN, "width": 8.0 * IN, "thickness": 50.0});
    let made = s.execute("cam.fixtures.new_plate", &plate).unwrap();
    serde_json::from_value(made["fixture"].clone()).unwrap()
}

fn is_at(place: Option<&OffsetPlace>, want: [f64; 3]) {
    let got = place.unwrap().at;
    assert!(got.iter().zip(&want).all(|(a, b)| (a - b).abs() < 1e-6), "{got:?}, not {want:?}");
}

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

#[test]
fn the_table_comes_from_the_program_or_the_shops_machine_and_a_bad_one_is_not_known() {
    use solidcraft_doc::manufacture::Manufacture;
    let shop = super::super::manufacture_machines::shop_machines();
    let vertical = shop.iter().find(|m| m.id == "haas-vf-2ss").unwrap().clone();
    let mut m = Manufacture::default();
    assert_eq!(super::table(&m, "haas-vf-2ss"), vertical.table);
    // A program made before machines had tables.
    m.machines = vec![solidcraft_doc::manufacture::model::Machine { table: None, ..vertical.clone() }];
    assert_eq!(super::table(&m, "haas-vf-2ss"), vertical.table);
    let mut own = vertical.table.clone().unwrap();
    own.middle[0] = -100.0;
    m.machines[0].table = Some(own.clone());
    assert_eq!(super::table(&m, "haas-vf-2ss"), Some(own.clone()));
    own.size[0] = f64::NAN;
    m.machines[0].table = Some(own);
    assert_eq!(super::table(&m, "haas-vf-2ss"), vertical.table);
    assert_eq!(super::table(&m, "mazak-vc-ez-16x"), None);
}

#[test]
fn the_tables_edge_is_drawn_from_where_the_work_offset_is() {
    use solidcraft_doc::manufacture::model::{OffsetFrom, OffsetPlace, TableTop};
    let mut table = TableTop { middle: [-400.0, -200.0, -500.0], size: [900.0, 350.0], round: false, measured: false, source: String::new() };
    let mut s = Session::default();
    s.execute("cam.setup.create", &json!({"stock": {"kind": "box", "min": [0, 0, -30], "max": [60, 50, 0]}})).unwrap();
    let mut setup = s.doc.manufacture.setups[0].clone();
    assert_eq!(super::table_edge(&setup, &table), None);
    setup.offset_place = Some(OffsetPlace { at: [-430.0, -225.0, -420.0], from: OffsetFrom::Typed });
    let edge = super::table_edge(&setup, &table).unwrap();
    // The middle is 30, 25 from zero and 80 under it.
    assert_eq!(edge.first(), Some(&[-420.0, -150.0, -80.0]));
    assert_eq!((edge.len(), edge.last()), (5, edge.first()));
    (table.round, table.size) = (true, [500.0, 500.0]);
    let edge = super::table_edge(&setup, &table).unwrap();
    assert!(
        edge.iter()
            .all(|p| (((p[0] - 30.0) * (p[0] - 30.0) + (p[1] - 25.0) * (p[1] - 25.0)).sqrt() - 250.0).abs() < 1e-9 && (p[2] + 80.0).abs() < 1e-9)
    );
}

#[test]
fn the_place_is_worked_out_again_when_the_setup_the_stock_comes_from_has_changed() {
    let mut s = Session::default();
    let def = plate(&mut s);
    let first = s.execute("cam.setup.create", &json!({"stock": {"kind": "box", "min": [0, 0, -30], "max": [60, 50, 0]}})).unwrap()["setup"].clone();
    let p = json!({
        "stock": {"kind": "from_setup", "setup": first},
        "workholding": [{"def": def, "config": {}}],
        "offset_place": {"fixture": def.id, "mount": [-400.0, -200.0, -500.0]},
    });
    s.execute("cam.setup.create", &p).unwrap();
    is_at(s.doc.manufacture.setups[1].offset_place.as_ref(), [-430.0, -225.0, -420.0]);
    // The first setup's blank gets 10 taller at the bottom: the second one is not saved again.
    s.execute("cam.setup.update", &json!({"setup": first, "stock": {"kind": "box", "min": [0, 0, -40], "max": [60, 50, 0]}})).unwrap();
    let (now, dropped) = super::as_it_stands(&s, &s.doc.manufacture.setups[1]);
    assert_eq!(dropped, None);
    is_at(now.offset_place.as_ref(), [-430.0, -225.0, -410.0]);
}

#[test]
fn another_machine_keeps_the_fixture_as_far_from_the_middle_of_its_table() {
    let mut s = Session::default();
    let def = plate(&mut s);
    let shop = super::super::manufacture_machines::shop_machines();
    let (a, b) = ("haas-vf-2ss", "haas-vf-9");
    let middle = |id: &str| super::table(&s.doc.manufacture, id).unwrap().middle;
    let (on_a, on_b) = (middle(a), middle(b));
    assert_ne!(on_a, on_b);
    std::sync::Arc::make_mut(&mut s.doc_mut().manufacture).machines = shop;
    // The plate in the middle of the first machine's table.
    let p = json!({
        "machine": a,
        "stock": {"kind": "box", "min": [0, 0, -30], "max": [60, 50, 0]},
        "workholding": [{"def": def, "config": {}}],
        "offset_place": {"fixture": def.id, "mount": on_a},
    });
    let id = s.execute("cam.setup.create", &p).unwrap()["setup"].clone();
    let zero = |m: [f64; 3]| [m[0] - 30.0, m[1] - 25.0, m[2] + 80.0];
    is_at(s.doc.manufacture.setups[0].offset_place.as_ref(), zero(on_a));
    // Posted for the other machine, it is checked in the middle of that one's table.
    let mut posted = s.doc.manufacture.setups[0].clone();
    posted.machine = Some(b.into());
    is_at(super::as_it_stands(&s, &posted).0.offset_place.as_ref(), zero(on_b));
    s.execute("cam.setup.update", &json!({"setup": id, "machine": b})).unwrap();
    is_at(s.doc.manufacture.setups[0].offset_place.as_ref(), zero(on_b));
    // Where the table is on the Mazak is not known: the place goes, and it says so until the
    // setup is saved again.
    s.execute("cam.setup.update", &json!({"setup": id, "machine": "mazak-vc-ez-16x"})).unwrap();
    let setup = &s.doc.manufacture.setups[0];
    assert_eq!((setup.machine.as_deref(), &setup.offset_place), (Some("mazak-vc-ez-16x"), &None));
    assert!(matches!(&setup.findings[..], [SetupFinding::OffsetPlaceDropped { .. }]), "{:?}", setup.findings);
    s.execute("cam.setup.update", &json!({"setup": id, "name": "OP50"})).unwrap();
    assert!(s.doc.manufacture.setups[0].findings.is_empty());
}

#[test]
fn a_place_that_can_not_be_worked_out_never_refuses_the_rest_of_the_change() {
    let mut s = Session::default();
    let def = plate(&mut s);
    // Just inside the limit, with zero 80 above it.
    let p = json!({
        "stock": {"kind": "box", "min": [0, 0, -30], "max": [60, 50, 0]},
        "workholding": [{"def": def, "config": {}}],
        "offset_place": {"fixture": def.id, "mount": [-400.0, -200.0, 9_900.0]},
    });
    let id = s.execute("cam.setup.create", &p).unwrap()["setup"].clone();
    is_at(s.doc.manufacture.setups[0].offset_place.as_ref(), [-430.0, -225.0, 9_980.0]);
    s.execute("cam.setup.update", &json!({"setup": id, "stock": {"kind": "box", "min": [0, 0, -100], "max": [60, 50, 0]}})).unwrap();
    let setup = &s.doc.manufacture.setups[0];
    assert_eq!(setup.offset_place, None);
    assert!(matches!(&setup.stock, solidcraft_doc::manufacture::model::Stock::Box { min, .. } if min[2] == -100.0));
    assert!(matches!(&setup.findings[..], [SetupFinding::OffsetPlaceDropped { why }] if why.contains("within")), "{:?}", setup.findings);
}

#[test]
fn a_typed_place_goes_with_the_machine_it_was_typed_for() {
    let mut s = Session::default();
    std::sync::Arc::make_mut(&mut s.doc_mut().manufacture).machines = super::super::manufacture_machines::shop_machines();
    let typed = |x: f64| json!({"at": [x, -200.0, -400.0]});
    let p = json!({
        "machine": "haas-vf-2ss",
        "stock": {"kind": "box", "min": [0, 0, -30], "max": [60, 50, 0]},
        "offset_place": typed(-300.0),
    });
    let id = s.execute("cam.setup.create", &p).unwrap()["setup"].clone();
    // Posted for another machine, it is left out and said; the setup keeps it.
    let mut posted = s.doc.manufacture.setups[0].clone();
    assert_eq!(super::as_it_stands(&s, &posted), (posted.clone(), None));
    posted.machine = Some("haas-vf-9".into());
    let (now, dropped) = super::as_it_stands(&s, &posted);
    assert!(now.offset_place.is_none() && dropped.is_some_and(|w| w.contains("another machine")));
    // One typed with the new machine is for it.
    s.execute("cam.setup.update", &json!({"setup": id, "machine": "haas-vf-9", "offset_place": typed(-500.0)})).unwrap();
    is_at(s.doc.manufacture.setups[0].offset_place.as_ref(), [-500.0, -200.0, -400.0]);
    assert!(s.doc.manufacture.setups[0].findings.is_empty());
    s.execute("cam.setup.update", &json!({"setup": id, "machine": "haas-vf-2ss"})).unwrap();
    let setup = &s.doc.manufacture.setups[0];
    assert_eq!(setup.offset_place, None);
    assert!(matches!(&setup.findings[..], [SetupFinding::OffsetPlaceDropped { .. }]), "{:?}", setup.findings);
}
