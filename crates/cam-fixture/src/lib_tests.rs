//! Library files: reading, checking and writing.

use super::*;
use solidcraft_cam_model::{FixturePart, ModelRef, Seat, Slide};

pub(crate) fn plate() -> FixtureDef {
    FixtureDef {
        proshop: None,
        id: "plate".into(),
        name: "Plate".into(),
        kind: FixtureKind::Plate,
        source: "hand-made test plate".into(),
        model: ModelRef { path: "plates/plate.step".into(), sha256: "ab".repeat(32) },
        parts: vec![FixturePart { name: "plate".into(), bodies: vec!["Plate".into()], role: PartRole::Base }],
        slide: None,
        jaw_sets: vec![],
        seat: None,
        mounts: vec![],
        stations: vec![Frame { origin: [0.0, 0.0, 25.0], x_axis: [1.0, 0.0, 0.0], z_axis: [0.0, 0.0, 1.0] }],
        min_grip: None,
        dovetail: None,
        configs: vec![],
        datums: vec![],
        nickname: None,
    }
}

pub(crate) fn vise() -> FixtureDef {
    FixtureDef {
        proshop: None,
        id: "vise".into(),
        name: "Vise".into(),
        kind: FixtureKind::Vise,
        source: "hand-made test vise".into(),
        model: ModelRef { path: "vise.sc".into(), sha256: "0".repeat(64) },
        parts: vec![
            FixturePart { name: "body".into(), bodies: vec!["Body".into()], role: PartRole::Base },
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
        min_grip: Some(5.0),
        dovetail: None,
        configs: vec![],
        datums: vec![],
        nickname: None,
    }
}

#[test]
fn a_library_round_trips_with_its_format_tag() {
    let lib = FixtureLibrary { name: "Shop".into(), fixtures: vec![plate(), vise()], default_fixture: Some("vise".into()) };
    let text = write(&lib).unwrap();
    assert!(text.contains(r#""format": "solidcraft-fixture-library/1""#), "{text}");
    let back = read(text.as_bytes()).unwrap();
    assert_eq!(back.library, lib);
    assert!(back.problems.is_empty() && back.newer.is_none());
}

#[test]
fn a_damaged_fixture_is_left_out_and_the_rest_load() {
    let mut bad_path = vise();
    bad_path.id = "escape".into();
    bad_path.model.path = "../secrets.step".into();
    let mut lib =
        serde_json::to_value(FixtureLibrary { name: "Shop".into(), fixtures: vec![plate(), bad_path, plate()], default_fixture: None }).unwrap();
    lib["fixtures"].as_array_mut().unwrap().push(serde_json::json!({"id": "junk", "kind": 7}));
    let back = read(serde_json::to_string(&lib).unwrap().as_bytes()).unwrap();
    assert_eq!(back.library.fixtures, vec![plate()]);
    let ids: Vec<_> = back.problems.iter().map(|p| (p.index, p.id.clone())).collect();
    assert_eq!(ids, vec![(1, Some("escape".into())), (2, Some("plate".into())), (3, Some("junk".into()))]);
}

#[test]
fn a_file_that_is_not_a_library_is_refused_whole() {
    assert!(read(b"[1,2]").is_err());
    assert!(matches!(read(b"not json"), Err(LibraryError::NotJson(_))));
    assert!(matches!(read(br#"{"name":"x"}"#), Err(LibraryError::Damaged(_))));
    assert!(read(br#"{"format":"solidcraft-tool-library/1","fixtures":[]}"#).is_err());
}

#[test]
fn write_refuses_a_fixture_that_would_not_read_back() {
    let mut v = vise();
    v.slide = Some(Slide { axis: [1.0, 0.0, 0.0], model_opening: 50.0, open_max: 200.0, centering: false });
    let err = write(&FixtureLibrary { name: "x".into(), fixtures: vec![v], default_fixture: None }).unwrap_err();
    assert!(err.to_string().contains("along the seat's Y"), "{err}");
}

#[test]
fn model_paths_stay_inside_the_library_folder() {
    for ok in ["a.step", "vises/6 in/vise.sc"] {
        assert!(model_path_is_valid(ok), "{ok}");
    }
    for bad in ["", "/etc/x", "C:/x.step", "a\\b.step", "a/../b", "./a", "a//b"] {
        assert!(!model_path_is_valid(bad), "{bad}");
    }
}

#[test]
fn each_kind_needs_its_pieces() {
    let mut v = vise();
    v.slide = None;
    assert!(check_fixture(&v).unwrap_err().contains("vise needs a slide"));
    let mut p = plate();
    p.stations.clear();
    assert!(check_fixture(&p).unwrap_err().contains("station"));
    let mut d = vise();
    d.kind = FixtureKind::Dovetail;
    assert!(check_fixture(&d).unwrap_err().contains("tenon"));
    let mut s = vise();
    s.seat.as_mut().unwrap().frame.z_axis = [0.0, 0.1, 1.0];
    assert!(check_fixture(&s).is_err());
}

#[test]
fn a_default_fixture_must_be_in_the_library() {
    let lib = FixtureLibrary { name: "Shop".into(), fixtures: vec![plate()], default_fixture: Some("kurt-6".into()) };
    assert!(write(&lib).is_err());
    // Read back, a default naming a fixture that was left out is kept as written.
    let mut json = serde_json::to_value(FixtureLibrary { default_fixture: None, ..lib }).unwrap();
    json["format"] = serde_json::json!("solidcraft-fixture-library/1");
    json["default_fixture"] = serde_json::json!("kurt-6");
    let back = read(json.to_string().as_bytes()).unwrap();
    assert_eq!(back.library.default_fixture.as_deref(), Some("kurt-6"));
    json["default_fixture"] = serde_json::json!(7);
    assert!(read(json.to_string().as_bytes()).is_err());
}

#[test]
fn datums_are_checked_like_the_rest_of_a_fixture() {
    use solidcraft_cam_model::{DatumKind, FixtureDatum};
    let datum = |id: &str| FixtureDatum {
        id: id.into(),
        name: "Fixed jaw face".into(),
        kind: DatumKind::Plane,
        frame: Frame { origin: [0.0, 0.0, 50.0], x_axis: [1.0, 0.0, 0.0], z_axis: [0.0, 1.0, 0.0] },
        moves_with_jaw: false,
        on_fixed_jaw: false,
    };
    let mut v = vise();
    v.datums = vec![datum("fixed-jaw"), FixtureDatum { moves_with_jaw: true, ..datum("moving-jaw") }];
    check_fixture(&v).unwrap();
    v.datums.push(datum("fixed-jaw"));
    assert!(check_fixture(&v).unwrap_err().contains("used twice"));
    let mut v = vise();
    v.datums = vec![FixtureDatum { frame: Frame { origin: [f64::NAN, 0.0, 0.0], ..datum("a").frame }, ..datum("a") }];
    assert!(check_fixture(&v).is_err(), "a datum that is not a number");
    v.datums = vec![FixtureDatum { frame: Frame { z_axis: [0.0, 2.0, 0.0], ..datum("a").frame }, ..datum("a") }];
    assert!(check_fixture(&v).is_err(), "a datum whose axis is not a unit");
    v.datums = vec![FixtureDatum { id: " ".into(), ..datum("a") }];
    assert!(check_fixture(&v).is_err(), "a datum with no id");
    v.datums = (0..=MAX_DATUMS).map(|i| datum(&format!("d{i}"))).collect();
    assert!(check_fixture(&v).unwrap_err().contains("datums"));
    let mut p = plate();
    p.datums = vec![FixtureDatum { moves_with_jaw: true, ..datum("a") }];
    assert!(check_fixture(&p).unwrap_err().contains("no slide"));
    p.datums = vec![FixtureDatum { on_fixed_jaw: true, ..datum("a") }];
    assert!(check_fixture(&p).unwrap_err().contains("no slide"));
    let mut v = vise();
    v.datums = vec![FixtureDatum { moves_with_jaw: true, on_fixed_jaw: true, ..datum("a") }];
    assert!(check_fixture(&v).unwrap_err().contains("both jaws"));
    v.datums = vec![FixtureDatum { on_fixed_jaw: true, ..datum("a") }];
    check_fixture(&v).unwrap();
}

/// The home PC, 2026-12-30: one save of a vise took the notes off nine others.
#[test]
fn a_save_keeps_what_this_build_has_no_place_for() {
    let mut other = vise();
    other.id = "other".into();
    other.nickname = Some("Big red".into());
    let library = FixtureLibrary { name: String::new(), fixtures: vec![vise(), other], default_fixture: None };
    let mut file: Value = serde_json::from_str(&write(&library).unwrap()).unwrap();
    file["checked_by"] = "home PC".into();
    file["fixtures"][0]["notes"] = "GUESSED, not measured".into();
    file["fixtures"][0]["parts"][0]["steel"] = "hard".into();
    file["fixtures"][1]["notes"] = "measured".into();
    let was = file.to_string();
    let saved = |change: &dyn Fn(&mut FixtureLibrary)| -> Value {
        let mut library = read(was.as_bytes()).unwrap().library;
        change(&mut library);
        let text = kept::write_keeping(&library, was.as_bytes()).unwrap();
        assert_eq!(read(text.as_bytes()).unwrap().library, library, "what was changed is saved");
        serde_json::from_str(&text).unwrap()
    };
    assert_eq!(saved(&|_| {}), file, "nothing changed, nothing lost");
    // The changed vise keeps its own notes too, and a field taken out on purpose stays out.
    let now = saved(&|l| {
        l.fixtures[0].name = "Renamed".into();
        l.fixtures[1].nickname = None;
        l.fixtures.reverse();
    });
    assert_eq!(now["checked_by"], "home PC");
    assert_eq!(now["fixtures"][0]["notes"], "measured");
    assert!(now["fixtures"][0].get("nickname").is_none());
    assert_eq!(now["fixtures"][1]["name"], "Renamed");
    assert_eq!(now["fixtures"][1]["notes"], "GUESSED, not measured");
    assert_eq!(now["fixtures"][1]["parts"][0]["steel"], "hard");
    // A fixture taken out takes its notes with it, and gives them to no other.
    let now = saved(&|l| {
        l.fixtures.remove(0);
    });
    assert_eq!(now["fixtures"].as_array().unwrap().len(), 1);
    assert_eq!(now["fixtures"][0]["notes"], "measured");
}
