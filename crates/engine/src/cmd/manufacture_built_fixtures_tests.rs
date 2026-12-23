//! Built fixtures through the commands: two vises on a riser saved from a setup, listed, picked
//! into another setup, stood inside a second one, replaced, and refused.

use serde_json::Value;
use solidcraft_cam_fixture::LIBRARY_FILE;
use solidcraft_derive::json;
use solidcraft_doc::manufacture::model::{FixtureDef, FixtureLibrary, FixtureUse, Frame};

use crate::Session;

fn run(s: &mut Session, id: &str, params: Value) -> Value {
    s.execute(id, &params).unwrap_or_else(|e| panic!("{id} {params}: {e}"))
}

fn refused(s: &mut Session, id: &str, params: Value) -> String {
    s.execute(id, &params).map_or_else(|e| e.to_string(), |v| panic!("{id} went through: {v}"))
}

fn frame(origin: [f64; 3]) -> Frame {
    Frame { origin, x_axis: [1.0, 0.0, 0.0], z_axis: [0.0, 0.0, 1.0] }
}

fn def(id: &str, kind: &str, more: Value) -> FixtureDef {
    let mut v = json!({
        "id": id, "name": id, "kind": kind, "source": "test",
        "model": {"path": format!("{id}.step"), "sha256": "1".repeat(64)},
        "parts": [{"name": "base", "bodies": ["Base"], "role": "base"}],
    });
    for (k, x) in more.as_object().unwrap() {
        v[k] = x.clone();
    }
    serde_json::from_value(v).unwrap()
}

/// A library folder with a riser of two joint points 200 mm apart and a vise with soft jaws.
fn folder() -> tempfile::TempDir {
    let dir = tempfile::Builder::new().prefix("solidcraft-built-").tempdir_in(solidcraft_io::vfs::temp_dir()).unwrap();
    let riser = def("riser", "plate", json!({"stations": [frame([-100.0, 0.0, 100.0]), frame([100.0, 0.0, 100.0])]}));
    let vise = def(
        "vise",
        "vise",
        json!({
            "parts": [
                {"name": "body", "bodies": ["Body"], "role": "base"},
                {"name": "fixed", "bodies": ["Fixed"], "role": "fixed_jaw"},
                {"name": "moving", "bodies": ["Moving"], "role": "moving_jaw"},
            ],
            "slide": {"axis": [0, 1, 0], "model_opening": 50.0, "open_max": 200.0},
            "seat": {"frame": frame([0.0, 0.0, 50.0]), "jaw_height": 40.0},
            "jaw_sets": [{"name": "Soft", "fixed_bodies": [], "moving_bodies": []}],
        }),
    );
    let library = FixtureLibrary { name: "Shop".into(), fixtures: vec![riser, vise], default_fixture: None };
    std::fs::write(dir.path().join(LIBRARY_FILE), solidcraft_cam_fixture::write(&library).unwrap()).unwrap();
    dir
}

fn path(dir: &tempfile::TempDir) -> String {
    dir.path().to_string_lossy().into_owned()
}

/// Two vises on the riser, the first holding the stock, the second with soft jaws.
fn setup_params(dir: &tempfile::TempDir) -> Value {
    let library = solidcraft_cam_fixture::read(&std::fs::read(dir.path().join(LIBRARY_FILE)).unwrap()).unwrap().library;
    let on = |n: u32| json!({"fixture": "riser", "station": n});
    json!({
        "stock": {"kind": "box", "min": [0, 0, -30], "max": [60, 50, 0]},
        "workholding": [
            {"def": library.fixtures[1], "config": {"on": on(1)}},
            {"def": library.fixtures[0], "config": {}},
            {"id": "vise-2", "def": library.fixtures[1], "config": {"jaw_set": "Soft", "on": on(2)}, "idle": true},
        ],
    })
}

#[test]
fn a_stack_is_saved_from_a_setup_and_picked_into_another() {
    let dir = folder();
    let mut s = Session::default();
    let uses = json!(["vise", "riser", "vise-2"]);
    // From the form's parameters, before the setup is made; nothing in the design changes.
    let saved = run(&mut s, "cam.fixtures.built.save", json!({"folder": path(&dir), "setup": setup_params(&dir), "uses": uses, "name": "Two vises"}));
    assert_eq!((saved["id"].as_str(), saved["replaced"].as_bool()), (Some("two-vises"), Some(false)));
    assert!(s.doc.manufacture.setups.is_empty());
    assert!(dir.path().join("built/two-vises.json").is_file());

    let listed = run(&mut s, "cam.fixtures.built", json!({"folder": path(&dir)}));
    assert_eq!(listed["fixtures"], json!([saved["fixture"]]));
    assert_eq!(listed["hashes"], json!([saved["sha256"]]));
    assert_eq!(listed["problems"], json!([]));

    // Picked: the riser first, both vises on it and idle, the second still in soft jaws.
    let picked = run(&mut s, "cam.fixtures.built.expand", json!({"folder": path(&dir), "id": "two-vises", "group": "two-vises"}));
    assert_eq!(picked["notes"], json!([]));
    let mut uses: Vec<FixtureUse> = serde_json::from_value(picked["uses"].clone()).unwrap();
    assert_eq!(uses.iter().map(FixtureUse::use_id).collect::<Vec<_>>(), ["two-vises/riser", "two-vises/vise", "two-vises/vise-2"]);
    assert!(uses[1].idle && uses[2].idle);
    assert_eq!(uses[2].config.jaw_set.as_deref(), Some("Soft"));

    // A setup is made of them, the second vise holding the stock.
    uses[2].idle = false;
    let made = run(&mut s, "cam.setup.create", json!({"stock": setup_params(&dir)["stock"], "workholding": uses}));
    let placed = run(&mut s, "cam.setup.placement", json!({"setup": made["setup"]}));
    let at = |i: usize| placed["fixtures"][i]["frame"]["origin"][0].as_f64().unwrap();
    // The vises stand on the riser's two joint points, 200 mm apart.
    assert!((at(2) - at(1) - 200.0).abs() < 1e-9, "{placed}");
}

#[test]
fn a_saved_one_goes_into_another_and_is_replaced_only_as_listed() {
    let dir = folder();
    let mut s = Session::default();
    let uses = json!(["vise", "riser", "vise-2"]);
    let save = |more: Value| {
        let mut p = json!({"folder": path(&dir), "setup": setup_params(&dir), "uses": uses, "name": "Two vises"});
        for (k, v) in more.as_object().unwrap() {
            p[k] = v.clone();
        }
        p
    };
    let first = run(&mut s, "cam.fixtures.built.save", save(json!({})));
    // The same name again: never over it without saying so.
    assert!(refused(&mut s, "cam.fixtures.built.save", save(json!({}))).contains("already has a built fixture"));
    assert!(refused(&mut s, "cam.fixtures.built.save", save(json!({"id": "two-vises", "was": "0"}))).contains("changed by someone else"));
    assert!(refused(&mut s, "cam.fixtures.built.save", save(json!({"name": "Gone", "was": "0"}))).contains("removed by someone else"));
    // Replaced as listed: the old one is kept in the backups.
    let again = run(
        &mut s,
        "cam.fixtures.built.save",
        save(json!({"id": "two-vises", "was": first["sha256"], "name": "Two 6 in vises", "proshop": "https://proshop.example/fx/7"})),
    );
    assert_eq!(again["replaced"], true);
    let kept = std::fs::read_dir(dir.path().join("backups"))
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with("built two-vises "))
        .count();
    assert_eq!(kept, 1);

    // Picked and saved with one more vise: it goes in whole, as one piece.
    let picked = run(&mut s, "cam.fixtures.built.expand", json!({"folder": path(&dir), "id": "two-vises", "group": "a"}));
    let mut holding = setup_params(&dir);
    let mut all = picked["uses"].as_array().unwrap().clone();
    all[1]["idle"] = json!(false);
    let mut loose = holding["workholding"][0].clone();
    loose["id"] = json!("vise-3");
    loose["config"] = json!({});
    loose["at"] = json!(frame([400.0, 0.0, -80.0]));
    all.push(loose);
    holding["workholding"] = json!(all);
    let outer = run(
        &mut s,
        "cam.fixtures.built.save",
        json!({"folder": path(&dir), "setup": holding, "uses": ["a/riser", "a/vise", "a/vise-2", "vise-3"], "name": "Three"}),
    );
    assert_eq!(outer["fixture"]["pieces"][0]["of"], json!({"built": "two-vises"}));
    let whole = run(&mut s, "cam.fixtures.built.expand", json!({"folder": path(&dir), "id": "three", "group": "b"}));
    assert_eq!(whole["uses"].as_array().map(Vec::len), Some(4));

    // One inside itself is refused, and the file stays as it was.
    let before = std::fs::read(dir.path().join("built/two-vises.json")).unwrap();
    let mut ring = setup_params(&dir);
    let mut all = whole["uses"].as_array().unwrap().clone();
    all[1]["idle"] = json!(false);
    let mut more = ring["workholding"][0].clone();
    more["id"] = json!("vise-9");
    more["config"] = json!({});
    more["at"] = json!(frame([800.0, 0.0, -80.0]));
    all.push(more);
    let ids: Vec<Value> = all.iter().map(|u| u["id"].clone()).collect();
    ring["workholding"] = json!(all);
    let why = refused(
        &mut s,
        "cam.fixtures.built.save",
        json!({"folder": path(&dir), "setup": ring, "uses": ids, "name": "Ring", "id": "two-vises", "was": again["sha256"]}),
    );
    assert!(why.contains("inside itself"), "{why}");
    assert_eq!(std::fs::read(dir.path().join("built/two-vises.json")).unwrap(), before);
}

#[test]
fn a_bad_file_is_named_and_the_rest_still_read() {
    let dir = folder();
    let mut s = Session::default();
    // No built folder yet: an empty list.
    assert_eq!(run(&mut s, "cam.fixtures.built", json!({"folder": path(&dir)}))["fixtures"], json!([]));
    run(&mut s, "cam.fixtures.built.save", json!({"folder": path(&dir), "setup": setup_params(&dir), "uses": ["vise", "riser"], "name": "One vise"}));
    std::fs::write(dir.path().join("built/broken.json"), "{").unwrap();
    std::fs::copy(dir.path().join("built/one-vise.json"), dir.path().join("built/copy.json")).unwrap();
    let listed = run(&mut s, "cam.fixtures.built", json!({"folder": path(&dir)}));
    assert_eq!(listed["fixtures"].as_array().map(Vec::len), Some(1));
    let named: Vec<&str> = listed["problems"].as_array().unwrap().iter().filter_map(|p| p["file"].as_str()).collect();
    assert_eq!(named, ["broken", "copy"]);

    for bad in [json!({"folder": "/not/there"}), json!({"folder": ""})] {
        assert!(s.execute("cam.fixtures.built", &bad).is_err());
    }
    let expand = |id: &str, group: &str| json!({"folder": path(&dir), "id": id, "group": group});
    for (id, group) in [("none", "a"), ("../library", "a"), ("one-vise", "../a"), ("one-vise", "")] {
        assert!(s.execute("cam.fixtures.built.expand", &expand(id, group)).is_err(), "{id} {group}");
    }
    let save =
        |uses: Value, name: &str, id: Option<&str>| json!({"folder": path(&dir), "setup": setup_params(&dir), "uses": uses, "name": name, "id": id});
    for (uses, name, id) in
        [(json!([]), "a", None), (json!(["vise"]), " ", None), (json!(["nobody"]), "a", None), (json!(["vise"]), "a", Some("../../x"))]
    {
        assert!(s.execute("cam.fixtures.built.save", &save(uses, name, id)).is_err(), "{name:?} {id:?}");
    }
    assert!(s.execute("cam.fixtures.built.save", &json!({"folder": path(&dir), "setup": "nope", "uses": ["vise"], "name": "a"})).is_err());
}

#[test]
fn a_saved_stack_asks_for_its_fixture_number_and_keeps_the_answer() {
    let dir = folder();
    let mut s = Session::default();
    let params = |more: Value| {
        let mut p = json!({"folder": path(&dir), "setup": setup_params(&dir), "uses": ["vise", "riser", "vise-2"], "name": "Two vises"});
        for (k, v) in more.as_object().unwrap() {
            p[k] = v.clone();
        }
        p
    };
    let typed = |p: Value| serde_json::from_value(p).unwrap();
    // Off until the ProShop side reads it: refused in words, nothing written.
    if !super::PROSHOP_READS_BUILT {
        assert!(refused(&mut s, "cam.fixtures.built.save", params(json!({"number": {"ask": "new"}}))).contains("ProShop can't be asked"));
    }
    let saved = super::save_built(&s, typed(params(json!({"number": {"ask": "new"}}))), true).unwrap();
    assert_eq!((&saved["asked"], saved.get("ask_problem")), (&json!(true), None));
    let records = || -> Vec<String> {
        let mut names: Vec<String> =
            std::fs::read_dir(dir.path().join("proshop-pending")).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        names.sort();
        names
    };
    let record: Value = serde_json::from_slice(&std::fs::read(dir.path().join("proshop-pending").join(&records()[0])).unwrap()).unwrap();
    assert_eq!((&record["built"], &record["sha256"], &record["model"]), (&json!(true), &saved["sha256"], &json!("built/two-vises.json")));
    assert_eq!(
        run(&mut s, "cam.fixtures.built.numbers", json!({"folder": path(&dir)}))["fixtures"],
        json!([{"id": "two-vises", "name": "Two vises", "waits": true}])
    );

    // ProShop answers: the number goes in the file, and a later save keeps it and asks nothing.
    let link = "https://shop.example/fixtures/FX77";
    let answer = json!({
        "format": "millmold-fixture-answer", "version": 1, "fixture": "two-vises", "record": records()[0],
        "fixture_number": "FX77", "proshop": link, "answered": "2099-01-01T00:00:00Z",
    });
    std::fs::create_dir_all(dir.path().join("proshop-answers")).unwrap();
    std::fs::write(dir.path().join("proshop-answers").join(&records()[0]), answer.to_string()).unwrap();
    let said = run(&mut s, "cam.fixtures.built.numbers", json!({"folder": path(&dir)}));
    assert_eq!(
        said,
        json!({"fixtures": [{"id": "two-vises", "name": "Two vises", "number": "FX77", "proshop": link, "waits": false}], "problems": []})
    );
    let listed = run(&mut s, "cam.fixtures.built", json!({"folder": path(&dir)}));
    assert_eq!(listed["fixtures"][0]["number"], "FX77");
    let again = params(json!({"id": "two-vises", "was": listed["hashes"][0]}));
    let kept = run(&mut s, "cam.fixtures.built.save", again);
    assert_eq!((&kept["fixture"]["number"], &kept["fixture"]["proshop"], &kept["asked"]), (&json!("FX77"), &json!(link), &json!(false)));
    assert_eq!(records().len(), 1);
}
