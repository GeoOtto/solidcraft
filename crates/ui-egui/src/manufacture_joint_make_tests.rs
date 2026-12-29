//! A new joint point in the setup form: where the next piece goes, and in the shop's library.

use solidcraft_engine::doc::manufacture::model::FixtureDef;

use super::*;
use crate::manufacture_fixture_build::add;
use crate::scenario::Harness;

#[test]
fn a_new_joint_point_takes_the_next_piece_and_is_kept_in_the_library() {
    let dir = std::env::temp_dir().join(format!("solidcraft-joint-make-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let folder = dir.to_string_lossy().into_owned();
    let mut h = Harness::new();
    let plate = json!({"folder": folder, "name": "P", "length": 203.2, "width": 203.2, "thickness": 38.1});
    let made = h.app.session.execute("cam.fixtures.new_plate", &plate).unwrap();
    let def: FixtureDef = serde_json::from_value(made["fixture"].clone()).unwrap();
    let joints = |f: &WorkholdingFields| f.library.iter().map(|d| d.stations.len()).collect::<Vec<_>>();
    let mut f = WorkholdingFields { folder, ..Default::default() };
    add(&h.app.session.doc, &mut f, &def);
    let had = def.stations.len();

    let at = Frame { origin: [60.0, 20.0, 38.1], ..def.stations[0] };
    put(&mut f, &def.id, at);
    keep_in_library(&mut h.app, &mut f, &def.id, at).unwrap();
    assert_eq!(f.uses[0].def.stations.last(), Some(&at));
    assert_eq!(joints(&f), [had + 1]);
    // The next piece goes there.
    let clamp = FixtureDef { id: "clamp".into(), kind: solidcraft_engine::doc::manufacture::model::FixtureKind::Custom, ..def.clone() };
    add(&h.app.session.doc, &mut f, &clamp);
    assert_eq!((f.uses[1].on.as_deref(), f.uses[1].station as usize), (Some(def.id.as_str()), had + 1));

    // One kept in this setup alone: the next can't take its place in the library's list.
    put(&mut f, &def.id, at);
    put(&mut f, &def.id, at);
    assert!(keep_in_library(&mut h.app, &mut f, &def.id, at).is_err());
    assert_eq!(joints(&f), [had + 1]);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_click_is_rounded_to_a_tenth_of_an_inch() {
    let inches = Document { units: "in".into(), ..Document::default() };
    assert_eq!(round_start(&inches, 26.0), "1 in");
    assert_eq!(round_start(&inches, -31.0), "-1.2 in");
    assert_eq!(round_start(&Document::default(), 31.4), "31 mm");
}

#[test]
fn a_place_snapped_to_stays_exact_until_a_row_is_typed_over() {
    let inches = Document { units: "in".into(), ..Document::default() };
    // A corner no tenth of an inch falls on, and finer than a row shows.
    let off = [101.123_456_789, -50.001];
    let rows = off.map(|mm| length_input::shown(&inches, mm));
    let snapped = Snapped { rows: rows.clone(), off };
    let read = |x: &str, y: &str| offset_of(&inches, false, x, y, Some(&snapped)).unwrap();
    assert_eq!(read(&rows[0], &rows[1]), off);
    assert_eq!(read("1 in", &rows[1])[0], 25.4);
}
