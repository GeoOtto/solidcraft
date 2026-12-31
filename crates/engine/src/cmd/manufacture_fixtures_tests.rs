//! Fixture library commands and a setup's workholding: a library folder round trip, the model's
//! hash, saved configurations, placement findings, and hostile input that changes nothing.

use serde_json::Value;
use solidcraft_derive::json;
use solidcraft_doc::manufacture::model::{FixtureDef, FixtureKind, FixturePart, FixtureUse, Frame, ModelRef, PartRole, Seat, SetupFinding, Slide};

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
        proshop: None,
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
    // The shop's default: shown first.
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

/// A setup keeps the vise as it took it, so a seat corrected in the library later is said; a new
/// name, a nickname or a saved vise setup is no other vise.
#[test]
fn a_vise_corrected_in_the_library_is_said_until_the_setup_takes_it() {
    let dir = folder();
    std::fs::write(dir.path().join("vise.step"), b"vise model").unwrap();
    let mut s = Session { cam_fixture_folder: Some(path(&dir)), ..Session::default() };
    let add = |def: &Value| {
        run(&mut Session::default(), "cam.fixtures.add", json!({"folder": path(&dir), "fixture": def}));
    };
    let said = |s: &Session, setup: &str| -> Vec<SetupFinding> {
        let findings = super::with_library_changes(s, s.doc.manufacture.setup(setup).unwrap().clone()).findings;
        findings.into_iter().filter(|f| matches!(f, SetupFinding::LibraryDiffers { .. })).collect()
    };
    add(&vise_json());
    let setup = setup_in_vise(&mut s, &hash_of(b"vise model"));
    assert_eq!(said(&s, &setup), []);
    let mut def = vise_json();
    (def["name"], def["source"]) = (json!("Kurt 6 in"), json!("measured"));
    def["configs"] = json!([{"name": "Turned", "turn": "r90"}]);
    def["nickname"] = json!("The old Kurt");
    add(&def);
    assert_eq!(said(&s, &setup), []);
    // Jaws picked or cut in this setup are its own: the library's vise is still the same.
    let was = serde_json::to_value(&s.doc.manufacture.setup(&setup).unwrap().workholding).unwrap();
    let mut stepped: Vec<FixtureUse> = serde_json::from_value(was.clone()).unwrap();
    stepped[0].config.jaw_set = Some(solidcraft_cam_fixture::pair::fit_step(&mut stepped[0].def).unwrap());
    run(&mut s, "cam.setup.update", json!({"setup": setup, "workholding": stepped}));
    assert!(s.doc.manufacture.setup(&setup).unwrap().workholding[0].def.jaw_sets.iter().any(|j| j.pair.is_some()));
    assert_eq!(said(&s, &setup), []);
    let blanks = solidcraft_cam_fixture::soft_blank::fit_blanks(&mut stepped[0].def, &Default::default()).unwrap();
    stepped[0].config.jaw_set = Some(blanks);
    run(&mut s, "cam.setup.update", json!({"setup": setup, "workholding": stepped}));
    assert_eq!(said(&s, &setup), []);
    run(&mut s, "cam.setup.update", json!({"setup": setup, "workholding": was}));
    def["seat"]["frame"]["origin"] = json!([0, 25, 50]);
    add(&def);
    let found = said(&s, &setup);
    assert!(found.len() == 1 && found[0].is_red(), "{found:?}");
    // A few thousandths are a plain warning, .010 in and more is red, and so is a seat that leans.
    let z = |z: f64, tilt: f64| {
        let mut def = vise_json();
        let was = def["seat"]["frame"]["origin"][2].as_f64().unwrap();
        def["seat"]["frame"]["origin"][2] = json!(was + z);
        if tilt > 0.0 {
            let (sin, cos) = tilt.to_radians().sin_cos();
            def["seat"]["frame"]["x_axis"] = json!([cos, 0, -sin]);
            def["seat"]["frame"]["z_axis"] = json!([sin, 0, cos]);
        }
        add(&def);
        let found = said(&s, &setup);
        assert_eq!(found.len(), 1, "{found:?}");
        found[0].is_red()
    };
    assert!(!z(0.25, 0.0) && z(0.26, 0.0) && z(0.0, 0.5) && z(0.25, 0.5));
    add(&def);
    // The library's copy taken, or the folder away: nothing to say.
    let mut uses = serde_json::to_value(&s.doc.manufacture.setup(&setup).unwrap().workholding).unwrap();
    let listed = run(&mut s, "cam.fixtures.library", json!({"folder": path(&dir)}));
    uses[0]["def"] = listed["fixtures"][0].clone();
    let folder = s.cam_fixture_folder.take();
    assert_eq!(said(&s, &setup), []);
    s.cam_fixture_folder = folder;
    run(&mut s, "cam.setup.update", json!({"setup": setup, "workholding": uses}));
    assert_eq!(said(&s, &setup), []);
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
    // With a grip typed as well, or too thick to fit between the jaws: refused, nothing changed.
    let before = s.doc.manufacture.clone();
    for config in [
        json!({"grip": 10.0, "parallels": {"height": 25.0, "fixed_thickness": 3.0, "moving_thickness": 6.0}}),
        json!({"parallels": {"height": 25.0, "fixed_thickness": 30.0, "moving_thickness": 30.0}}),
    ] {
        let mut u = use_.clone();
        u["config"] = config;
        assert!(s.execute("cam.setup.update", &json!({"setup": setup, "workholding": [u]})).is_err());
        assert_eq!(s.doc.manufacture, before);
    }
    // Taller than the jaws: placed all the same, and said (it was refused until 2026-12-24).
    use_["config"]["parallels"]["height"] = json!(45.0);
    run(&mut s, "cam.setup.update", json!({"setup": setup, "workholding": [use_]}));
    let placed = run(&mut s, "cam.setup.placement", json!({"setup": setup}));
    let found: Vec<&str> = placed["findings"].as_array().unwrap().iter().filter_map(|f| f["kind"].as_str()).collect();
    assert!(found.contains(&"parallels_above_jaws"), "{placed}");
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
    // A stock wider than the vise is listed to open is still placed (jaws open to it, a warning), not refused.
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

/// George (2026-12-07): "sometimes a part of the fixture is the zero ... the fixed jaw face the
/// vise surface and the center". A vise's named places pin zero, a wider stock that moves the
/// vise's middle is reported and moves nothing, and a vise taken out leaves the picks unresolved.
#[test]
fn a_setup_zero_goes_on_a_vises_named_places_and_never_moves_by_itself() {
    use crate::cmd::manufacture_zero::{ZeroCheck, check_setup};
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 40, "width": 30, "height": 20, "body_name": "Part"}));
    let mut def = vise_json();
    def["model"]["sha256"] = json!(hash_of(b"vise model"));
    let seat = [0.0, 0.0, 50.0];
    def["datums"] = json!([
        {"id": "fixed-jaw", "name": "Fixed jaw face", "kind": "plane", "frame": {"origin": seat, "x_axis": [1, 0, 0], "z_axis": [0, 1, 0]}},
        {"id": "bed", "name": "Vise bed (under the parallels)", "kind": "plane", "frame": {"origin": seat, "x_axis": [1, 0, 0], "z_axis": [0, 0, 1]}},
        {"id": "center", "name": "Center of the jaws", "kind": "plane", "frame": {"origin": seat, "x_axis": [0, 1, 0], "z_axis": [1, 0, 0]}},
        {"id": "moving-jaw", "name": "Moving jaw face", "kind": "plane", "frame": {"origin": [0, 50, 50], "x_axis": [1, 0, 0], "z_axis": [0, 1, 0]}, "moves_with_jaw": true},
    ]);
    // The vise has its own id in the setup: the picks name that, not the library entry.
    let use_ = json!({"id": "vise-2", "def": def, "config": {}});
    let datum = |d: &str| json!({"on": "datum", "fixture": "vise-2", "datum": d});
    let picks = json!([datum("fixed-jaw"), datum("bed"), datum("center")]);
    let stock = json!({"kind": "box", "min": [0, 0, -30], "max": [60, 50, 0]});
    let made = run(&mut s, "cam.setup.create", json!({"stock": stock, "workholding": [use_], "wcs": {"origin_at": {"at": "picks", "picks": picks}}}));
    let id = made["setup"].clone();
    let origin = |s: &Session| s.doc.manufacture.setups[0].wcs.origin;
    // The vise closes on the stock: its fixed jaw on the stock's y = 0 side, its bed at the
    // stock's bottom (full grip), its middle at the stock's middle along X.
    let o = origin(&s);
    assert!((o[0] - 30.0).abs() < 1e-9 && o[1].abs() < 1e-9 && (o[2] + 30.0).abs() < 1e-9, "{o:?}");
    assert_eq!(check_setup(&s, &s.doc.manufacture.setups[0]), ZeroCheck::Holds);
    // The moving jaw's face rides the opening: closed on the 50 mm stock it is at y = 50.
    let moving = json!([datum("moving-jaw"), datum("bed"), datum("center")]);
    run(&mut s, "cam.setup.update", json!({"setup": id, "wcs": {"origin_at": {"at": "picks", "picks": moving}}}));
    let o = origin(&s);
    assert!((o[0] - 30.0).abs() < 1e-9 && (o[1] - 50.0).abs() < 1e-9 && (o[2] + 30.0).abs() < 1e-9, "{o:?}");
    run(&mut s, "cam.setup.update", json!({"setup": id, "wcs": {"origin_at": {"at": "picks", "picks": picks}}}));
    let stored = origin(&s);

    // A stock 20 mm longer on one side: the vise's middle follows the stock, so the picks now
    // solve 10 mm away. The stored zero does not move; the check reports it.
    let mut longer = s.doc.manufacture.setups[0].clone();
    let solidcraft_doc::manufacture::model::Stock::Box { min, .. } = &mut longer.stock else { panic!() };
    min[0] -= 20.0;
    assert!(matches!(check_setup(&s, &longer), ZeroCheck::Moved { by } if (by - 10.0).abs() < 1e-9), "{:?}", check_setup(&s, &longer));
    assert_eq!(origin(&s), stored);
    // The fixed jaw turned end for end: its named face is at the back, so the pick says to pick again.
    let mut turned = s.doc.manufacture.setups[0].clone();
    let turn = json!({"bodies": ["Fixed"], "about": [0.0, -20.0, 0.0], "back": 10.0, "rise": 0.0});
    turned.workholding[0].config.reversed = serde_json::from_value(json!({"fixed": true, "moving": false, "turns": [{"fixed": turn}]})).unwrap();
    assert!(matches!(check_setup(&s, &turned), ZeroCheck::Unresolved(why) if why.contains("reversed") && why.contains("Pick the zero again")));
    // The vise taken out of the setup: the picks no longer resolve, and never land on another
    // fixture.
    let mut bare = s.doc.manufacture.setups[0].clone();
    bare.workholding.clear();
    assert!(matches!(check_setup(&s, &bare), ZeroCheck::Unresolved(why) if why.contains("no longer in this setup")));
    let mut other = s.doc.manufacture.setups[0].clone();
    other.workholding[0].id = "vise-3".into();
    assert!(matches!(check_setup(&s, &other), ZeroCheck::Unresolved(why) if why.contains("no longer in this setup")));
    // A plate added ahead of the vise in the list, then taken out again: the picks name the
    // vise by its own id, so they keep giving the same zero through both.
    let mut plate = vise();
    plate.id = "plate".into();
    plate.kind = FixtureKind::Custom;
    plate.model.sha256 = hash_of(b"plate model");
    (plate.seat, plate.slide, plate.min_grip) = (None, None, None);
    plate.parts.truncate(1);
    let at = Frame { origin: [200.0, 0.0, -80.0], x_axis: [1.0, 0.0, 0.0], z_axis: [0.0, 0.0, 1.0] };
    let vise_use = s.doc.manufacture.setups[0].workholding[0].clone();
    let plate_use = solidcraft_doc::manufacture::model::FixtureUse {
        id: "plate-1".into(),
        def: plate,
        config: vise_use.config.clone(),
        at: Some(at),
        offset: None,
        idle: false,
        group: None,
        joined: None,
        joint: None,
        piece: None,
        jaws: None,
    };
    for order in [vec![plate_use.clone(), vise_use.clone()], vec![vise_use.clone(), plate_use.clone()], vec![vise_use.clone()]] {
        run(&mut s, "cam.setup.update", json!({"setup": id, "workholding": order}));
        assert_eq!(
            check_setup(&s, &s.doc.manufacture.setups[0]),
            ZeroCheck::Holds,
            "{:?}",
            s.doc.manufacture.setups[0].workholding.iter().map(|u| u.use_id().to_string()).collect::<Vec<_>>()
        );
        assert_eq!(origin(&s), stored);
    }
    // A datum the fixture no longer has, and a face picked on a model there is no folder for.
    for (pick, says) in [
        (datum("jaw-top"), "has no datum"),
        (
            json!({"on": "fixture", "fixture": "vise-2", "body": "Fixed", "geometry": {"kind": "face", "name": "f1"}}),
            "no fixture library folder is set",
        ),
    ] {
        let e = s.execute("cam.setup.update", &json!({"setup": id, "wcs": {"origin_at": {"at": "picks", "picks": [pick]}}})).unwrap_err();
        assert!(e.to_string().contains(says), "{e}");
    }
    assert_eq!(origin(&s), stored);
}

/// George (2026-12-09): self-centering vises. Both jaws move half the change in opening each, so
/// a zero on the fixed jaw's face follows that jaw, one on the moving jaw's face follows that
/// one, and one on the middle line between them stays with the stock's middle.
#[test]
fn a_zero_on_a_centering_vises_jaws_follows_each_jaw() {
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 40, "width": 30, "height": 20, "body_name": "Part"}));
    let mut def = vise_json();
    def["model"]["sha256"] = json!(hash_of(b"vise model"));
    def["slide"]["centering"] = json!(true);
    // A centering vise's seat is on the middle line: the jaw faces are 25 mm either side of it
    // as the model is drawn (50 mm open).
    let seat = [0.0, 0.0, 50.0];
    let plane = |id: &str, origin: [f64; 3], z: [f64; 3]| json!({"id": id, "name": id, "kind": "plane", "frame": {"origin": origin, "x_axis": if z[0] == 0.0 { [1, 0, 0] } else { [0, 1, 0] }, "z_axis": z}});
    let mut fixed = plane("fixed-jaw", [0.0, -25.0, 50.0], [0.0, 1.0, 0.0]);
    fixed["on_fixed_jaw"] = json!(true);
    let mut moving = plane("moving-jaw", [0.0, 25.0, 50.0], [0.0, 1.0, 0.0]);
    moving["moves_with_jaw"] = json!(true);
    def["datums"] =
        json!([fixed, moving, plane("middle", seat, [0.0, 1.0, 0.0]), plane("bed", seat, [0.0, 0.0, 1.0]), plane("center", seat, [1.0, 0.0, 0.0])]);
    let use_ = json!({"id": "vise-2", "def": def, "config": {}});
    let datum = |d: &str| json!({"on": "datum", "fixture": "vise-2", "datum": d});
    // A 70 mm stock: the jaws open 20 mm past the drawing, 10 mm each.
    let stock = json!({"kind": "box", "min": [0, 0, -30], "max": [60, 70, 0]});
    let made = run(
        &mut s,
        "cam.setup.create",
        json!({"stock": stock, "workholding": [use_], "wcs": {"origin_at": {"at": "picks", "picks": [datum("middle"), datum("bed"), datum("center")]}}}),
    );
    let id = made["setup"].clone();
    let origin = |s: &Session| s.doc.manufacture.setups[0].wcs.origin;
    // The middle line stays with the stock's middle.
    let o = origin(&s);
    assert!((o[0] - 30.0).abs() < 1e-9 && (o[1] - 35.0).abs() < 1e-9 && (o[2] + 30.0).abs() < 1e-9, "middle: {o:?}");
    for (jaw, y) in [("fixed-jaw", 0.0), ("moving-jaw", 70.0)] {
        run(
            &mut s,
            "cam.setup.update",
            json!({"setup": id, "wcs": {"origin_at": {"at": "picks", "picks": [datum(jaw), datum("bed"), datum("center")]}}}),
        );
        let o = origin(&s);
        assert!((o[0] - 30.0).abs() < 1e-9 && (o[1] - y).abs() < 1e-9 && (o[2] + 30.0).abs() < 1e-9, "{jaw}: {o:?}");
    }
}

/// George (2026-12-09): square stock with the vise set to gripper takes the gripper jaws by
/// itself. The placement answer names the jaws fitted; a pick that worked is not red on Post,
/// but gripper wanted on a vise without such jaws is. The plain jaws carry no jaw set.
#[test]
fn the_jaws_picked_for_the_stock_are_named_in_the_placement_and_the_setup_warnings() {
    let mut s = Session::default();
    let setup = setup_in_vise(&mut s, &hash_of(b"vise model"));
    let mut def = vise_json();
    def["model"]["sha256"] = json!(hash_of(b"vise model"));
    def["jaw_sets"] = json!([{"name": "gripper", "fixed_bodies": ["GripA"], "moving_bodies": ["GripB"], "grips": {"kind": "gripper"},
        "seat": {"frame": {"origin": [0, 0, 45], "x_axis": [1, 0, 0], "z_axis": [0, 0, 1]}, "jaw_height": 6.0}}]);
    run(&mut s, "cam.setup.update", json!({"setup": setup, "workholding": [{"def": def, "config": {"gripper": true}}]}));
    let placed = run(&mut s, "cam.setup.placement", json!({"setup": setup}));
    assert_eq!(placed["fixtures"][0]["jaw_set"], "gripper", "{placed}");
    assert!(placed["findings"].as_array().unwrap().iter().any(|f| f["kind"] == "jaw_set_picked"), "{placed}");
    let lines = crate::cmd::manufacture_output::setup_lines(&s.doc.manufacture.setups[0], None, solidcraft_cam_sheet::DisplayUnits::Inches);
    assert!(lines.iter().all(|l| !l.contains("jaws")), "{lines:?}");
    // The same vise with no gripper jaws: red, and it keeps its plain jaws.
    let mut bare = def.clone();
    bare["jaw_sets"] = json!([]);
    run(&mut s, "cam.setup.update", json!({"setup": setup, "workholding": [{"def": bare, "config": {"gripper": true}}]}));
    let lines = crate::cmd::manufacture_output::setup_lines(&s.doc.manufacture.setups[0], None, solidcraft_cam_sheet::DisplayUnits::Inches);
    assert!(lines.iter().any(|l| l.contains("no gripper jaws")), "{lines:?}");
    // Back to the plain jaws: no jaw set, no line.
    run(&mut s, "cam.setup.update", json!({"setup": setup, "workholding": [{"def": def, "config": {}}]}));
    let placed = run(&mut s, "cam.setup.placement", json!({"setup": setup}));
    assert_eq!(placed["fixtures"][0]["jaw_set"], Value::Null, "{placed}");
    let lines = crate::cmd::manufacture_output::setup_lines(&s.doc.manufacture.setups[0], None, solidcraft_cam_sheet::DisplayUnits::Inches);
    assert!(lines.iter().all(|l| !l.contains("jaws")), "{lines:?}");
}

#[test]
fn the_library_check_lists_each_fixture_still_lacking_something() {
    use solidcraft_doc::manufacture::model::{DatumKind, FixtureDatum, FixtureLibrary, JawSet};
    let dir = folder();
    std::fs::write(dir.path().join("vise.step"), "ISO-10303-21;").unwrap();
    let at = Frame { origin: [0.0; 3], x_axis: [1.0, 0.0, 0.0], z_axis: [0.0, 0.0, 1.0] };
    let datum = |name: &str| FixtureDatum {
        id: name.to_lowercase().replace(' ', "-"),
        name: name.into(),
        kind: DatumKind::Plane,
        frame: at,
        moves_with_jaw: false,
        on_fixed_jaw: false,
    };
    let mut done = vise();
    done.id = "done".into();
    done.model.sha256 = hash_of(b"ISO-10303-21;");
    done.proshop = Some("https://proshop.example/fx/1".into());
    done.datums = vec![datum("Fixed jaw face"), datum("Bed"), datum("Middle of the jaws")];
    done.jaw_sets = vec![JawSet {
        name: "gripper".into(),
        fixed_bodies: vec![],
        moving_bodies: vec![],
        seat: None,
        grips: Default::default(),
        model: None,
        frame: None,
        replaces: vec![],
        grip_inset: None,
        pair: None,
    }];
    let mut bare = vise();
    bare.id = "bare".into();
    bare.model.path = "gone.step".into();
    bare.model.sha256 = done.model.sha256.clone();
    let library = FixtureLibrary { name: "Shop".into(), fixtures: vec![done, bare], default_fixture: None };
    std::fs::write(dir.path().join(solidcraft_cam_fixture::LIBRARY_FILE), solidcraft_cam_fixture::write(&library).unwrap()).unwrap();
    let before = std::fs::read(dir.path().join(solidcraft_cam_fixture::LIBRARY_FILE)).unwrap();

    let mut s = Session::default();
    let found = run(&mut s, "cam.fixtures.check", json!({"folder": path(&dir)}));
    assert_eq!(found["complete"], 1);
    assert_eq!(found["fixtures"].as_array().map(Vec::len), Some(1), "{found}");
    assert_eq!(found["fixtures"][0]["id"], "bare");
    assert_eq!(
        found["fixtures"][0]["gaps"],
        json!([
            "no ProShop record is linked",
            "no zero points (fixed jaw face, bed, middle of the jaws)",
            "no jaw versions (gripper, dovetail or soft jaws)",
            "its model file \"gone.step\" is not in the library folder"
        ])
    );
    // It only reads.
    assert_eq!(std::fs::read(dir.path().join(solidcraft_cam_fixture::LIBRARY_FILE)).unwrap(), before);
    // No library there: said, never an empty answer.
    let empty = folder();
    assert!(s.execute("cam.fixtures.check", &json!({"folder": path(&empty)})).unwrap_err().to_string().contains("no library.json"));
}
