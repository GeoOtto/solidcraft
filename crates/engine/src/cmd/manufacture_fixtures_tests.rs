//! Fixture library commands and a setup's workholding: a library folder round trip, the model's
//! hash, saved configurations, placement findings, and hostile input that changes nothing.

use serde_json::Value;
use solidcraft_derive::json;
use solidcraft_doc::manufacture::model::{FixtureDef, FixtureKind, FixturePart, Frame, ModelRef, PartRole, Seat, Slide};

use crate::Session;

fn run(s: &mut Session, id: &str, params: Value) -> Value {
    s.execute(id, &params).unwrap_or_else(|e| panic!("{id} {params}: {e}"))
}

fn folder() -> tempfile::TempDir {
    tempfile::Builder::new().prefix("solidcraft-fixtures-").tempdir_in(solidcraft_io::vfs::temp_dir()).unwrap_or_else(|e| panic!("{e}"))
}

fn path(dir: &tempfile::TempDir) -> String {
    dir.path().to_string_lossy().into_owned()
}

/// A vise: jaw floor 50 mm up, fixed jaw face on y = 0, jaws 40 mm high, opening along +Y from
/// 50 mm (as drawn) up to 200 mm; its model `vise.step` in the library folder.
fn vise() -> FixtureDef {
    FixtureDef {
        id: "vise".into(),
        name: "6 in vise".into(),
        kind: FixtureKind::Vise,
        source: "test".into(),
        model: ModelRef { path: "vise.step".into(), sha256: String::new() },
        parts: vec![
            FixturePart { name: "body".into(), bodies: vec!["Body".into()], role: PartRole::Base },
            FixturePart { name: "fixed".into(), bodies: vec!["Fixed".into()], role: PartRole::FixedJaw },
            FixturePart { name: "moving".into(), bodies: vec!["Moving".into()], role: PartRole::MovingJaw },
        ],
        slide: Some(Slide { axis: [0.0, 1.0, 0.0], model_opening: 50.0, open_max: 200.0 }),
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
    }
}

fn vise_json() -> Value {
    serde_json::to_value(vise()).unwrap()
}

fn hash_of(bytes: &[u8]) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

#[test]
fn a_fixture_is_added_to_a_new_library_with_its_model_hash() {
    let dir = folder();
    std::fs::write(dir.path().join("vise.step"), b"vise model").unwrap();
    let mut s = Session::default();
    let empty = run(&mut s, "cam.fixtures.library", json!({"folder": path(&dir)}));
    assert_eq!(empty["fixtures"], json!([]));
    let added = run(&mut s, "cam.fixtures.add", json!({"folder": path(&dir), "fixture": vise_json()}));
    assert_eq!(added["fixture"], "vise");
    assert_eq!(added["replaced"], false);
    assert_eq!(added["sha256"], hash_of(b"vise model"));
    let listed = run(&mut s, "cam.fixtures.library", json!({"folder": path(&dir)}));
    assert_eq!(listed["fixtures"][0]["id"], "vise");
    assert_eq!(listed["fixtures"][0]["model"]["sha256"], hash_of(b"vise model"));
    assert_eq!(listed["problems"], json!([]));
    assert_eq!(listed["newer"], false);
    // The same id again replaces it; nothing is left half written.
    let again = run(&mut s, "cam.fixtures.add", json!({"folder": path(&dir), "fixture": vise_json()}));
    assert_eq!(again["replaced"], true);
    assert_eq!(run(&mut s, "cam.fixtures.library", json!({"folder": path(&dir)}))["fixtures"].as_array().unwrap().len(), 1);
    assert!(!dir.path().join("library.json.saving").exists());
    // The shop's default: a new setup starts with it.
    run(&mut s, "cam.fixtures.add", json!({"folder": path(&dir), "fixture": vise_json(), "make_default": true}));
    assert_eq!(run(&mut s, "cam.fixtures.library", json!({"folder": path(&dir)}))["default_fixture"], "vise");
    // The library is not part of the design.
    assert_eq!(s.doc.manufacture, Default::default());
}

#[test]
fn a_named_vise_setup_is_saved_and_replaced_by_name() {
    let dir = folder();
    std::fs::write(dir.path().join("vise.step"), b"vise model").unwrap();
    let mut s = Session::default();
    run(&mut s, "cam.fixtures.add", json!({"folder": path(&dir), "fixture": vise_json()}));
    let config = json!({"name": "Turned, 1 in grip", "turn": "r90", "grip": 25.4});
    let saved = run(&mut s, "cam.fixtures.config.save", json!({"folder": path(&dir), "fixture": "vise", "config": config}));
    assert_eq!(saved["replaced"], false);
    let config = json!({"name": "Turned, 1 in grip", "turn": "r270", "grip": 25.4});
    let saved = run(&mut s, "cam.fixtures.config.save", json!({"folder": path(&dir), "fixture": "vise", "config": config}));
    assert_eq!(saved["replaced"], true);
    let listed = run(&mut s, "cam.fixtures.library", json!({"folder": path(&dir)}));
    let configs = listed["fixtures"][0]["configs"].as_array().unwrap();
    assert_eq!(configs.len(), 1);
    assert_eq!(configs[0]["turn"], "r270");
}

/// A 40 x 30 x 20 box part, a 60 x 50 x 30 box of stock from z = -30 to 0 in the setup, held in
/// the vise closed on it.
fn setup_in_vise(s: &mut Session, sha256: &str) -> String {
    run(s, "solid.box", json!({"length": 40, "width": 30, "height": 20, "body_name": "Part"}));
    let mut def = vise_json();
    def["model"]["sha256"] = json!(sha256);
    let use_ = json!({"def": def, "config": {}});
    run(s, "cam.setup.create", json!({"stock": {"kind": "box", "min": [0, 0, -30], "max": [60, 50, 0]}, "workholding": [use_]}))["setup"]
        .as_str()
        .unwrap()
        .to_string()
}

#[test]
fn a_setup_places_its_vise_around_the_stock() {
    let mut s = Session::default();
    let setup = setup_in_vise(&mut s, &hash_of(b"vise model"));
    let placed = run(&mut s, "cam.setup.placement", json!({"setup": setup}));
    let vise = &placed["fixtures"][0];
    // Closed on the stock: the opening is the stock's 50 mm across the slide (Y). No grip typed means
    // the whole 40 mm jaw height: the jaw floor sits at the stock's bottom.
    assert!((vise["opening"].as_f64().unwrap() - 50.0).abs() < 1e-9, "{placed}");
    assert!((vise["grip"].as_f64().unwrap() - 40.0).abs() < 1e-9, "{placed}");
    // Fixed jaw face on the stock's y = 0 side, middle of the jaw in the middle of the stock's
    // 60 mm along X, jaw floor at the stock's bottom (z = -30): the seat (0, 0, 50) lands at
    // (30, 0, -30), so the vise's origin is at (30, 0, -80).
    let o: Vec<f64> = vise["frame"]["origin"].as_array().unwrap().iter().map(|v| v.as_f64().unwrap()).collect();
    for (a, b) in o.iter().zip([30.0, 0.0, -80.0]) {
        assert!((a - b).abs() < 1e-9, "{placed}");
    }
    assert_eq!(placed["findings"], json!([]));
    assert_eq!(placed["parallels"], json!([]));
    // The bodies placed are the vise's own, by name.
    let bodies: Vec<&str> = placed["bodies"].as_array().unwrap().iter().map(|b| b["body"].as_str().unwrap()).collect();
    assert!(bodies.contains(&"Body") && bodies.contains(&"Fixed") && bodies.contains(&"Moving"), "{placed}");
}

#[test]
fn an_earlier_setups_stock_is_gripped_after_the_saw_cuts_and_never_called_checked() {
    let mut s = Session::default();
    let first = setup_in_vise(&mut s, &hash_of(b"vise model"));
    // Sawn between the setups: everything past y = 40 is the offcut. The vise must close on the
    // 40 mm left, not on the first setup's 50 mm.
    let mut def = vise_json();
    def["model"]["sha256"] = json!(hash_of(b"vise model"));
    let use_ = json!({"def": def, "config": {}});
    let second = run(
        &mut s,
        "cam.setup.create",
        json!({"stock": {"kind": "from_setup", "setup": first, "cuts": [{"point": [0.0, 40.0, 0.0], "normal": [0.0, 1.0, 0.0]}]}, "workholding": [use_]}),
    )["setup"]
        .as_str()
        .unwrap()
        .to_string();
    let placed = run(&mut s, "cam.setup.placement", json!({"setup": second}));
    let vise = &placed["fixtures"][0];
    assert!((vise["opening"].as_f64().unwrap() - 40.0).abs() < 1e-9, "{placed}");
    // What the first setup milled away is still in the box, so the fixture is not called clear.
    let unchecked = placed["unchecked"].as_array().unwrap();
    assert_eq!(unchecked.len(), 1, "{placed}");
    assert_eq!(unchecked[0]["fixture"], "vise");
    assert!(unchecked[0]["reason"].as_str().unwrap().contains("earlier setup"), "{placed}");
    // Asking for the models to be checked does not check them on that box either.
    let dir = folder();
    let checked = run(&mut s, "cam.setup.placement", json!({"setup": second, "folder": path(&dir), "check_models": true}));
    assert_eq!(checked["unchecked"], placed["unchecked"]);
    // A box the caller gives still wins.
    let given = run(&mut s, "cam.setup.placement", json!({"setup": second, "stock_box": [[0, 0, -30], [60, 30, 0]]}));
    assert!((given["fixtures"][0]["opening"].as_f64().unwrap() - 30.0).abs() < 1e-9, "{given}");
    assert_eq!(given["unchecked"], json!([]));
}

#[test]
fn parallels_asked_for_in_the_setup_come_back_as_boxes() {
    let mut s = Session::default();
    let setup = setup_in_vise(&mut s, &hash_of(b"vise model"));
    let mut use_ = json!({"def": vise_json(), "config": {"parallels": {"height": 25.0, "fixed_thickness": 3.0, "moving_thickness": 6.0}}});
    use_["def"]["model"]["sha256"] = json!(hash_of(b"vise model"));
    run(&mut s, "cam.setup.update", json!({"setup": setup, "workholding": [use_]}));
    let placed = run(&mut s, "cam.setup.placement", json!({"setup": setup}));
    // 40 mm jaws less 25 mm parallels: a 15 mm grip; the parallels from the jaw floor (z -55) to
    // the stock's bottom (-30), along the stock's 60 mm in X.
    assert!((placed["fixtures"][0]["grip"].as_f64().unwrap() - 15.0).abs() < 1e-9, "{placed}");
    assert_eq!(placed["parallels"][0], json!({"fixture": "vise", "min": [0.0, 0.0, -55.0], "max": [60.0, 3.0, -30.0]}));
    assert_eq!(placed["parallels"][1], json!({"fixture": "vise", "min": [0.0, 44.0, -55.0], "max": [60.0, 50.0, -30.0]}));
    // Taller than the jaws, or with a grip typed as well: refused, nothing changed.
    let before = s.doc.manufacture.clone();
    for config in [
        json!({"parallels": {"height": 45.0, "fixed_thickness": 3.0, "moving_thickness": 6.0}}),
        json!({"grip": 10.0, "parallels": {"height": 25.0, "fixed_thickness": 3.0, "moving_thickness": 6.0}}),
        json!({"parallels": {"height": 25.0, "fixed_thickness": 30.0, "moving_thickness": 30.0}}),
    ] {
        let mut u = use_.clone();
        u["config"] = config;
        assert!(s.execute("cam.setup.update", &json!({"setup": setup, "workholding": [u]})).is_err());
        assert_eq!(s.doc.manufacture, before);
    }
}

#[test]
fn a_missing_or_changed_model_is_a_finding_not_a_refusal() {
    let dir = folder();
    let mut s = Session::default();
    let setup = setup_in_vise(&mut s, &hash_of(b"vise model"));
    let placed = run(&mut s, "cam.setup.placement", json!({"setup": setup, "folder": path(&dir)}));
    assert_eq!(placed["findings"][0]["kind"], "model_missing", "{placed}");
    std::fs::write(dir.path().join("vise.step"), b"another vise").unwrap();
    let placed = run(&mut s, "cam.setup.placement", json!({"setup": setup, "folder": path(&dir)}));
    assert_eq!(placed["findings"][0]["kind"], "model_changed", "{placed}");
    std::fs::write(dir.path().join("vise.step"), b"vise model").unwrap();
    let placed = run(&mut s, "cam.setup.placement", json!({"setup": setup, "folder": path(&dir)}));
    assert_eq!(placed["findings"], json!([]));
}

#[test]
fn workholding_is_kept_through_undo_and_checked_again_when_the_stock_changes() {
    let mut s = Session::default();
    let setup = setup_in_vise(&mut s, &hash_of(b"vise model"));
    let program = run(&mut s, "cam.program", json!({}))["program"].clone();
    assert_eq!(program["setups"][0]["workholding"][0]["def"]["id"], "vise");
    // A stock wider than the vise opens is still placed (opening clamped, a finding), not refused.
    run(&mut s, "cam.setup.update", json!({"setup": setup, "stock": {"kind": "box", "min": [0, 0, -30], "max": [60, 250, 0]}}));
    let placed = run(&mut s, "cam.setup.placement", json!({"setup": setup}));
    assert_eq!(placed["findings"][0]["kind"], "opening_out_of_range", "{placed}");
    run(&mut s, "cam.setup.update", json!({"setup": setup, "workholding": []}));
    assert_eq!(run(&mut s, "cam.program", json!({}))["program"]["setups"][0].get("workholding"), None);
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(run(&mut s, "cam.program", json!({}))["program"]["setups"][0]["workholding"][0]["def"]["id"], "vise");
}

#[test]
fn hostile_fixture_calls_change_nothing() {
    let dir = folder();
    std::fs::write(dir.path().join("vise.step"), b"vise model").unwrap();
    let mut s = Session::default();
    let setup = setup_in_vise(&mut s, &hash_of(b"vise model"));
    run(&mut s, "cam.fixtures.add", json!({"folder": path(&dir), "fixture": vise_json()}));
    let library_before = std::fs::read(dir.path().join("library.json")).unwrap();
    let before = s.doc.manufacture.clone();
    let mut outside = vise_json();
    outside["model"]["path"] = json!("../vise.step");
    let mut absolute = vise_json();
    absolute["model"]["path"] = json!("/etc/passwd");
    let mut missing = vise_json();
    missing["model"]["path"] = json!("nope.step");
    let mut no_seat = vise_json();
    no_seat["seat"] = json!(null);
    let mut bad_axis = vise_json();
    bad_axis["slide"]["axis"] = json!([0.0, 0.0, 0.0]);
    let mut huge = vise_json();
    huge["slide"]["open_max"] = json!(1e300);
    let mut bad_at = json!({"def": vise_json(), "config": {}, "at": {"origin": [0, 0, 0], "x_axis": [1, 0, 0], "z_axis": [1, 0, 0]}});
    bad_at["def"]["model"]["sha256"] = json!(hash_of(b"vise model"));
    let refused = [
        ("cam.fixtures.library", json!({"folder": ""})),
        ("cam.fixtures.library", json!({"folder": path(&dir) + "/no-such-folder"})),
        ("cam.fixtures.add", json!({"folder": path(&dir), "fixture": outside})),
        ("cam.fixtures.add", json!({"folder": path(&dir), "fixture": absolute})),
        ("cam.fixtures.add", json!({"folder": path(&dir), "fixture": missing})),
        ("cam.fixtures.add", json!({"folder": path(&dir), "fixture": bad_axis})),
        ("cam.fixtures.add", json!({"folder": path(&dir), "fixture": huge})),
        ("cam.fixtures.add", json!({"folder": path(&dir), "fixture": {"id": "x"}})),
        ("cam.fixtures.config.save", json!({"folder": path(&dir), "fixture": "nope", "config": {"name": "a"}})),
        ("cam.fixtures.config.save", json!({"folder": path(&dir), "fixture": "vise", "config": {"name": "a", "jaw_set": "missing"}})),
        ("cam.fixtures.config.save", json!({"folder": path(&dir), "fixture": "vise", "config": {"name": "a", "grip": -1}})),
        ("cam.fixtures.config.save", json!({"folder": path(&dir), "fixture": "vise", "config": {"name": "a", "turn": "r45"}})),
        ("cam.setup.placement", json!({"setup": "setup-999"})),
        ("cam.setup.placement", json!({"setup": setup, "stock_box": [[0, 0, 0], [1, 1, 1]]})),
        ("cam.setup.placement", json!({"setup": setup, "folder": path(&dir) + "/no-such-folder"})),
        ("cam.setup.update", json!({"setup": setup, "workholding": [{"def": no_seat, "config": {}}]})),
        ("cam.setup.update", json!({"setup": setup, "workholding": [bad_at]})),
        ("cam.setup.update", json!({"setup": setup, "workholding": [{"def": vise_json(), "config": {"on": {"fixture": "plate", "station": 1}}}]})),
        ("cam.setup.update", json!({"setup": setup, "workholding": [{"def": vise_json(), "config": {"opening": {"kind": "value", "mm": -5}}}]})),
        ("cam.setup.update", json!({"setup": setup, "workholding": [1]})),
        ("cam.setup.create", json!({"workholding": [{"def": vise_json(), "config": {"grip": 1e300}}]})),
    ];
    for (id, params) in refused {
        assert!(s.execute(id, &params).is_err(), "{id} {params} was accepted");
        assert_eq!(s.doc.manufacture, before, "{id} {params} changed the program");
        assert_eq!(std::fs::read(dir.path().join("library.json")).unwrap(), library_before, "{id} {params} changed the library");
    }
    // A damaged library file is not overwritten.
    std::fs::write(dir.path().join("library.json"), b"{\"format\": \"solidcraft-fixture-library/1\", \"fixtures\": [{\"id\": 5}]}").unwrap();
    let damaged = std::fs::read(dir.path().join("library.json")).unwrap();
    let _ = s.execute("cam.fixtures.add", &json!({"folder": path(&dir), "fixture": vise_json()}));
    assert_eq!(std::fs::read(dir.path().join("library.json")).unwrap(), damaged);
}

#[test]
fn a_library_saved_by_another_pc_meanwhile_is_not_overwritten() {
    let dir = folder();
    std::fs::write(dir.path().join("vise.step"), b"vise model").unwrap();
    let mut s = Session::default();
    run(&mut s, "cam.fixtures.add", json!({"folder": path(&dir), "fixture": vise_json()}));
    let read = super::read_library("test", &path(&dir), true).unwrap();
    // Another PC saves the shared folder after this one read it.
    let theirs = std::fs::read(dir.path().join("library.json")).unwrap();
    let mut theirs_text = String::from_utf8(theirs).unwrap();
    theirs_text = theirs_text.replace("6 in vise", "6 in vise (theirs)");
    std::fs::write(dir.path().join("library.json"), &theirs_text).unwrap();
    let mut mine = read.imported.library.clone();
    mine.name = "Mine".into();
    assert!(super::write_library("test", &path(&dir), &read, &mine).is_err());
    assert_eq!(std::fs::read_to_string(dir.path().join("library.json")).unwrap(), theirs_text);
    assert!(!dir.path().join("library.json.saving").exists());
    // Read again, the save goes through.
    let read = super::read_library("test", &path(&dir), true).unwrap();
    super::write_library("test", &path(&dir), &read, &mine).unwrap();
}
