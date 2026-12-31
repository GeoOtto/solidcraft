//! The fixture library editor's commands on real STEP models: a seat and a station measured from
//! picked faces, saves that change only their own fixture, removal, model copies that never
//! overwrite, and a library changed by another PC meanwhile.

use serde_json::Value;
use solidcraft_derive::json;
use solidcraft_doc::manufacture::model::{
    FixtureConfig, FixtureDef, FixtureKind, FixturePart, FixtureUse, Frame, JawSet, ModelRef, Opening, PartRole, QuarterTurn, Seat, Setup, Slide,
    Stock,
};

use super::*;
use crate::Session;
use crate::cmd::manufacture_fixture_solids::fixture_solids;

fn run(s: &mut Session, id: &str, params: Value) -> Value {
    s.execute(id, &params).unwrap_or_else(|e| panic!("{id} {params}: {e}"))
}

fn refused(s: &mut Session, id: &str, params: Value) -> String {
    match s.execute(id, &params) {
        Ok(v) => panic!("{id} {params} should be refused, gave {v}"),
        Err(e) => e.to_string(),
    }
}

fn folder() -> tempfile::TempDir {
    tempfile::Builder::new().prefix("solidcraft-fixture-edit-").tempdir_in(solidcraft_io::vfs::temp_dir()).unwrap_or_else(|e| panic!("{e}"))
}

fn path(dir: &tempfile::TempDir) -> String {
    dir.path().to_string_lossy().into_owned()
}

/// Boxes `(name, corner, size)` written as a STEP file at `file`.
fn write_boxes(file: &std::path::Path, boxes: &[(&str, [i32; 3], [i32; 3])]) {
    let mut s = Session::default();
    for (name, corner, size) in boxes {
        run(
            &mut s,
            "solid.box",
            json!({"length": size[0], "width": size[1], "height": size[2], "corner": corner, "operation": "new_body", "body_name": name}),
        );
    }
    run(&mut s, "file.export", json!({"path": file.to_string_lossy()}));
}

/// A vise of three boxes: the base below the jaw floor (z 50), the fixed jaw behind y = 0, the
/// moving jaw from y 50, jaws 40 high, 120 long.
fn write_vise(dir: &std::path::Path, name: &str) {
    write_boxes(
        &dir.join(name),
        &[("Body", [-60, -40, 0], [120, 130, 50]), ("Fixed", [-60, -20, 50], [120, 20, 40]), ("Moving", [-60, 50, 50], [120, 20, 40])],
    );
}

fn model(dir: &std::path::Path, name: &str) -> std::sync::Arc<solidcraft_kernel::StepImport> {
    let bytes = std::fs::read(dir.join(name)).unwrap();
    solidcraft_kernel::step_import_shared(&String::from_utf8_lossy(&bytes)).unwrap()
}

/// The face of body `body` whose plane faces `normal` through `at`.
fn plane_face(imported: &solidcraft_kernel::StepImport, body: &str, normal: [f64; 3], at: [f64; 3]) -> usize {
    let b = &imported.bodies.iter().find(|b| b.name == body).unwrap().body;
    (0..b.face_count())
        .find(|&f| match solidcraft_kernel::face_surface(b, f) {
            Some(solidcraft_kernel::FaceSurface::Plane { normal: n, point }) => {
                let n = n.vec();
                let d = (point.x - at[0]) * n.x + (point.y - at[1]) * n.y + (point.z - at[2]) * n.z;
                (n.x - normal[0]).abs() < 1e-9 && (n.y - normal[1]).abs() < 1e-9 && (n.z - normal[2]).abs() < 1e-9 && d.abs() < 1e-6
            }
            _ => false,
        })
        .unwrap_or_else(|| panic!("no face of {body} facing {normal:?} through {at:?}"))
}

fn near(v: &Value, want: [f64; 3]) -> bool {
    (0..3).all(|i| (v[i].as_f64().unwrap() - want[i]).abs() < 1e-6)
}

#[test]
fn a_vise_seat_is_measured_from_its_jaw_face_and_floor() {
    let dir = folder();
    write_vise(dir.path(), "vise.step");
    let m = model(dir.path(), "vise.step");
    let jaw = plane_face(&m, "Fixed", [0.0, 1.0, 0.0], [0.0, 0.0, 70.0]);
    let floor = plane_face(&m, "Body", [0.0, 0.0, 1.0], [0.0, 0.0, 50.0]);
    let back = plane_face(&m, "Fixed", [0.0, -1.0, 0.0], [0.0, -20.0, 70.0]);
    let mut s = Session::default();
    let at = |jaw: usize, floor: usize| json!({"folder": path(&dir), "path": "vise.step", "jaw": {"body": "Fixed", "face": jaw}, "floor": {"body": "Body", "face": floor}});
    let found = run(&mut s, "cam.fixtures.seat_from_faces", at(jaw, floor));
    let seat = &found["seat"];
    assert!(near(&seat["frame"]["origin"], [0.0, 0.0, 50.0]), "{seat}");
    assert!(near(&seat["frame"]["z_axis"], [0.0, 0.0, 1.0]));
    assert!(near(&found["slide_axis"], [0.0, 1.0, 0.0]));
    assert!((seat["jaw_height"].as_f64().unwrap() - 40.0).abs() < 1e-6);
    assert!((seat["jaw_width"].as_f64().unwrap() - 120.0).abs() < 1e-6);
    assert_eq!(found["model_opening"], Value::Null);
    // With the moving jaw's face, the opening the model is drawn at.
    let moving = plane_face(&m, "Moving", [0.0, -1.0, 0.0], [0.0, 50.0, 70.0]);
    let mut with = at(jaw, floor);
    with["moving"] = json!({"body": "Moving", "face": moving});
    assert!((run(&mut s, "cam.fixtures.seat_from_faces", with)["model_opening"].as_f64().unwrap() - 50.0).abs() < 1e-6);
    // The back of the fixed jaw faces away from the stock.
    assert!(refused(&mut s, "cam.fixtures.seat_from_faces", at(back, floor)).contains("jaw face"));
    // A face that is not there, a body that is not there.
    assert!(refused(&mut s, "cam.fixtures.seat_from_faces", at(10_000, floor)).contains("not a face"));
    let none = json!({"folder": path(&dir), "path": "vise.step", "jaw": {"body": "Nope", "face": 0}, "floor": {"body": "Body", "face": floor}});
    assert!(refused(&mut s, "cam.fixtures.seat_from_faces", none).contains("no body named"));
}

#[test]
fn a_riser_station_is_the_middle_of_four_stud_holes() {
    let dir = folder();
    let mut s = Session::default();
    run(
        &mut s,
        "solid.box",
        json!({"length": 200, "width": 120, "height": 20, "corner": [0, -10, 0], "operation": "new_body", "body_name": "Riser"}),
    );
    for (x, y) in [(52, 2), (148, 2), (148, 98), (52, 98)] {
        run(&mut s, "solid.cylinder", json!({"radius": 3, "height": 30, "base": [x, y, -5], "operation": "cut"}));
    }
    run(&mut s, "file.export", json!({"path": dir.path().join("riser.step").to_string_lossy()}));
    let m = model(dir.path(), "riser.step");
    let b = &m.bodies.iter().find(|b| b.name == "Riser").unwrap().body;
    let holes: Vec<usize> = (0..b.face_count())
        .filter(|&f| matches!(solidcraft_kernel::face_surface(b, f), Some(solidcraft_kernel::FaceSurface::Cylinder { .. })))
        .collect();
    assert_eq!(holes.len(), 4);
    let top = plane_face(&m, "Riser", [0.0, 0.0, 1.0], [0.0, 0.0, 20.0]);
    let refs: Vec<Value> = holes.iter().map(|h| json!({"body": "Riser", "face": h})).collect();
    let found = run(
        &mut s,
        "cam.fixtures.station_from_holes",
        json!({"folder": path(&dir), "path": "riser.step", "top": {"body": "Riser", "face": top}, "holes": refs}),
    );
    assert!(near(&found["frame"]["origin"], [100.0, 50.0, 20.0]), "{found}");
    assert!(near(&found["frame"]["z_axis"], [0.0, 0.0, 1.0]));
    assert_eq!(found["warnings"], json!([]));
    let one = run(
        &mut s,
        "cam.fixtures.station_from_holes",
        json!({"folder": path(&dir), "path": "riser.step", "top": {"body": "Riser", "face": top}, "holes": [refs[0].clone()]}),
    );
    assert!((one["frame"]["origin"][2].as_f64().unwrap() - 20.0).abs() < 1e-6);
    // A flat face is not a hole; no holes; the top face is not round.
    let flat = json!({"folder": path(&dir), "path": "riser.step", "top": {"body": "Riser", "face": top}, "holes": [{"body": "Riser", "face": top}]});
    assert!(refused(&mut s, "cam.fixtures.station_from_holes", flat).contains("round face"));
    assert!(
        refused(
            &mut s,
            "cam.fixtures.station_from_holes",
            json!({"folder": path(&dir), "path": "riser.step", "top": {"body": "Riser", "face": top}, "holes": []})
        )
        .contains("1 to 4")
    );
}

fn vise_def() -> FixtureDef {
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
        slide: Some(Slide { axis: [0.0, 1.0, 0.0], model_opening: 50.0, open_max: 200.0, centering: false }),
        jaw_sets: vec![],
        seat: Some(Seat {
            frame: Frame { origin: [0.0, 0.0, 50.0], x_axis: [1.0, 0.0, 0.0], z_axis: [0.0, 0.0, 1.0] },
            jaw_height: 40.0,
            jaw_width: None,
        }),
        mounts: vec![],
        stations: vec![],
        min_grip: None,
        dovetail: None,
        configs: vec![],
        proshop: Some("https://example.com/fixtures/FX-1".into()),
        datums: vec![],
        nickname: None,
    }
}

fn save_params(dir: &tempfile::TempDir, def: &FixtureDef, was: Option<&str>) -> Value {
    json!({"folder": path(dir), "fixture": serde_json::to_value(def).unwrap(), "was": was})
}

#[test]
fn a_save_changes_only_its_own_fixture_and_refuses_a_stale_edit() {
    let dir = folder();
    write_vise(dir.path(), "vise.step");
    let mut s = Session::default();
    let saved = run(&mut s, "cam.fixtures.save", save_params(&dir, &vise_def(), None));
    assert_eq!(saved["replaced"], false);
    let listed = run(&mut s, "cam.fixtures.library", json!({"folder": path(&dir)}));
    assert_eq!(listed["hashes"][0], saved["entry"]);
    assert_eq!(listed["fixed_jaw_back"], json!([false]));
    assert_eq!(listed["fixtures"][0]["proshop"], "https://example.com/fixtures/FX-1");
    // A new fixture with an id the library has is refused: it would replace someone's fixture.
    assert!(refused(&mut s, "cam.fixtures.save", save_params(&dir, &vise_def(), None)).contains("already has"));
    // Two people edit it; the second save is refused, and the first's change is kept.
    let first = saved["entry"].as_str().unwrap().to_string();
    let mut a = vise_def();
    a.name = "6 in Kurt".into();
    let after_a = run(&mut s, "cam.fixtures.save", save_params(&dir, &a, Some(&first)));
    assert_eq!(after_a["replaced"], true);
    let mut b = vise_def();
    b.name = "someone else".into();
    assert!(refused(&mut s, "cam.fixtures.save", save_params(&dir, &b, Some(&first))).contains("changed by someone else"));
    let listed = run(&mut s, "cam.fixtures.library", json!({"folder": path(&dir)}));
    assert_eq!(listed["fixtures"][0]["name"], "6 in Kurt");
    // The file before the last save is kept.
    assert!(dir.path().join(BACKUP_FILE).exists());
    assert_eq!(temps(dir.path()), Vec::<String>::new(), "no temp file is left");
    // A ProShop link that is not https, a body the model lacks.
    let mut bad_link = vise_def();
    bad_link.id = "other".into();
    bad_link.proshop = Some("http://millmold.adionsystems.com/x".into());
    assert!(refused(&mut s, "cam.fixtures.save", save_params(&dir, &bad_link, None)).contains("https"));
    let mut bad_body = vise_def();
    bad_body.id = "other".into();
    bad_body.parts[0].bodies = vec!["Nope".into()];
    assert!(refused(&mut s, "cam.fixtures.save", save_params(&dir, &bad_body, None)).contains("no body named"));
    assert_eq!(run(&mut s, "cam.fixtures.library", json!({"folder": path(&dir)}))["fixtures"].as_array().unwrap().len(), 1);
}

#[test]
fn a_body_name_several_bodies_share_is_refused_with_the_count() {
    let dir = folder();
    write_vise(dir.path(), "vise.step");
    // A model whose bodies' names repeat (an assembly with the same part twice, as the shop's
    // Kurt and Chick models have).
    let mut twins = (*model(dir.path(), "vise.step")).clone();
    for b in &mut twins.bodies {
        if b.name == "Moving" {
            b.name = "Fixed".into();
        }
    }
    let why = check_body_names(&vise_def(), &twins).expect_err("two bodies named Fixed");
    assert!(why.contains("2 bodies") && why.contains("\"Fixed\""), "{why}");
    assert!(check_body_names(&vise_def(), &model(dir.path(), "vise.step")).is_ok());
    let jaw = FaceRef { body: "Fixed".into(), face: 0 };
    assert!(flat_face(&twins, &jaw, "jaw face").expect_err("which Fixed?").contains("2 bodies"));
}

#[test]
fn another_pcs_save_in_between_is_kept() {
    let dir = folder();
    write_vise(dir.path(), "vise.step");
    let mut s = Session::default();
    run(&mut s, "cam.fixtures.save", save_params(&dir, &vise_def(), None));
    let folder_path = path(&dir);
    let mut other = vise_def();
    other.id = "other".into();
    other.model.sha256 = sha256_hex(&std::fs::read(dir.path().join("vise.step")).unwrap());
    let mut first = true;
    let tries = std::cell::Cell::new(0);
    change_library("test", &folder_path, |library| {
        tries.set(tries.get() + 1);
        if first {
            // Another PC saves its fixture after this read.
            first = false;
            let mut theirs = library.clone();
            theirs.fixtures.push(other.clone());
            std::fs::write(dir.path().join(LIBRARY_FILE), solidcraft_cam_fixture::write(&theirs).unwrap()).unwrap();
        }
        if let Some(v) = library.fixtures.iter_mut().find(|f| f.id == "vise") {
            v.name = "mine".into();
        }
        Ok(())
    })
    .unwrap();
    assert_eq!(tries.get(), 2, "redone once on the fresh file");
    let listed = run(&mut s, "cam.fixtures.library", json!({"folder": folder_path}));
    let names: Vec<&str> = listed["fixtures"].as_array().unwrap().iter().map(|f| f["id"].as_str().unwrap()).collect();
    assert_eq!(names, ["vise", "other"]);
    assert_eq!(listed["fixtures"][0]["name"], "mine");
}

fn setup_holding(def: &FixtureDef) -> Setup {
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 40, "width": 30, "height": 20, "body_name": "Part"}));
    run(&mut s, "cam.setup.create", json!({}));
    let mut setup = s.doc.manufacture.setups[0].clone();
    setup.stock = Stock::Box { min: [0.0, 0.0, -30.0], max: [60.0, 50.0, 0.0], tenon: None };
    let config = FixtureConfig {
        name: String::new(),
        jaw_set: None,
        plain_jaws: false,
        gripper: false,
        opening: Opening::ToStock,
        grip: None,
        turn: QuarterTurn::R0,
        on: None,
        parallels: None,
        cut: None,
        reversed: None,
    };
    setup.workholding = vec![FixtureUse { id: String::new(), def: def.clone(), config, at: None, offset: None, idle: false, group: None, joined: None, joint: None, piece: None, jaws: None }];
    setup
}

#[test]
fn removing_or_changing_a_fixture_leaves_its_setups_unchecked() {
    let dir = folder();
    write_vise(dir.path(), "vise.step");
    let mut s = Session::default();
    let saved = run(&mut s, "cam.fixtures.save", save_params(&dir, &vise_def(), None));
    let mut def = vise_def();
    def.model.sha256 = saved["sha256"].as_str().unwrap().into();
    let setup = setup_holding(&def);
    let checked = fixture_solids(&setup, Some(dir.path()), None, &|| false).unwrap();
    assert!(checked.unchecked.is_empty(), "{:?}", checked.unchecked);
    // Notes written in the file by hand stay through both kinds of save, below.
    let file = dir.path().join(LIBRARY_FILE);
    let notes = || serde_json::from_slice::<Value>(&std::fs::read(&file).unwrap()).unwrap()["fixtures"][0]["notes"].clone();
    let mut noted: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    noted["fixtures"][0]["notes"] = "GUESSED, not measured".into();
    std::fs::write(&file, noted.to_string()).unwrap();
    // A saved configuration does not change what the setup holds.
    run(&mut s, "cam.fixtures.config.save", json!({"folder": path(&dir), "fixture": "vise", "config": {"name": "A"}}));
    assert_eq!(notes(), "GUESSED, not measured", "saving a setup of it");
    assert!(fixture_solids(&setup, Some(dir.path()), None, &|| false).unwrap().unchecked.is_empty());
    // Nor do words about it: another name, where its numbers come from, a ProShop link.
    let listed = run(&mut s, "cam.fixtures.library", json!({"folder": path(&dir)}));
    let mut worded = vise_def();
    worded.name = "Kurt, renamed".into();
    worded.source = "measured again".into();
    worded.proshop = Some("https://example.com/fixtures/FX-2".into());
    run(&mut s, "cam.fixtures.save", save_params(&dir, &worded, listed["hashes"][0].as_str()));
    assert_eq!(notes(), "GUESSED, not measured", "saving the vise");
    assert!(fixture_solids(&setup, Some(dir.path()), None, &|| false).unwrap().unchecked.is_empty(), "a renamed fixture stays checked");
    // Anything that places or shapes it does.
    let base = vise_def();
    let slide = base.slide.unwrap();
    let frame = Frame { origin: [0.0, 0.0, 0.0], x_axis: [1.0, 0.0, 0.0], z_axis: [0.0, 0.0, 1.0] };
    let changes: Vec<(&str, FixtureDef)> = vec![
        ("seat", FixtureDef { seat: Some(Seat { jaw_height: 30.0, ..base.seat.unwrap_or_else(|| panic!("a seat")) }), ..base.clone() }),
        ("mount", FixtureDef { mounts: vec![frame], ..base.clone() }),
        ("bodies", FixtureDef { parts: base.parts[..2].to_vec(), ..base.clone() }),
        ("slide", FixtureDef { slide: Some(Slide { axis: [0.0, -1.0, 0.0], ..slide }), ..base.clone() }),
        ("opening", FixtureDef { slide: Some(Slide { open_max: 150.0, ..slide }), ..base.clone() }),
        ("model", FixtureDef { model: ModelRef { path: "other.step".into(), sha256: String::new() }, ..base.clone() }),
        ("grip", FixtureDef { min_grip: Some(3.0), ..base.clone() }),
        ("kind", FixtureDef { kind: FixtureKind::Custom, ..base.clone() }),
    ];
    for (what, changed) in &changes {
        assert!(!crate::cmd::manufacture_fixture_solids::same_fixture(changed, &base), "a changed {what} is another fixture");
    }
    assert!(crate::cmd::manufacture_fixture_solids::same_fixture(&worded, &base));
    // A joint point added at the end moves nothing that stands already; one moved does.
    let joints = |x: &[f64]| FixtureDef { stations: x.iter().map(|x| Frame { origin: [*x, 0.0, 0.0], ..frame }).collect(), ..base.clone() };
    let same = |a: &FixtureDef, b: &FixtureDef| crate::cmd::manufacture_fixture_solids::same_fixture(a, b);
    assert!(same(&joints(&[0.0]), &base) && same(&joints(&[0.0, 9.0]), &joints(&[0.0])) && same(&joints(&[0.0]), &joints(&[0.0, 9.0])));
    assert!(!same(&joints(&[1.0]), &joints(&[0.0])) && !same(&joints(&[9.0]), &joints(&[0.0, 9.0])));
    // Nor do jaws added to it; ones it had that were changed, renamed or taken out do.
    let set = |name: &str, inset: f64| JawSet {
        grip_inset: Some(inset),
        ..solidcraft_cam_fixture::pair::gripper_step(&base).map(|[s, _]| JawSet { name: name.into(), pair: None, ..s }).unwrap()
    };
    let jaws = |sets: &[JawSet]| FixtureDef { jaw_sets: sets.to_vec(), ..base.clone() };
    let (soft, dt, copy) = (set("Soft", 0.0), set("DT", 2.0), jaws(&[set("Soft", 0.0)]));
    let but_bodies = crate::cmd::manufacture_fixture_solids::same_but_bodies;
    for (now, is) in [
        (jaws(&[soft.clone(), dt.clone()]), true),
        (jaws(&[dt.clone(), soft.clone()]), true),
        (jaws(&[set("Soft", 1.0), dt.clone()]), false),
        (jaws(&[set("Softer", 0.0), dt.clone()]), false),
        (jaws(&[dt]), false),
        (jaws(&[]), false),
    ] {
        let names: Vec<_> = now.jaw_sets.iter().map(|j| (&j.name, j.grip_inset)).collect();
        assert_eq!((same(&now, &copy), but_bodies(&now, &copy)), (is, is), "{names:?}");
        assert!(!crate::cmd::manufacture_fixture_solids::can_replace(&now, &copy), "{names:?} would lose jaws");
    }
    assert!(crate::cmd::manufacture_fixture_solids::can_replace(&copy, &copy));
    // Nor does a longer opening; a shorter one, or anything else of the slide, does.
    let slid = |change: fn(&mut Slide)| {
        let mut def = base.clone();
        change(def.slide.as_mut().unwrap());
        def
    };
    for (now, is) in [
        (slid(|s| s.open_max += 50.0), true),
        (slid(|s| s.open_max -= 0.5), false),
        (slid(|s| (s.open_max, s.model_opening) = (s.open_max + 50.0, s.model_opening + 1.0)), false),
        (slid(|s| (s.open_max, s.centering) = (s.open_max + 50.0, !s.centering)), false),
        (FixtureDef { slide: None, ..base.clone() }, false),
    ] {
        assert_eq!((same(&now, &base), but_bodies(&now, &base)), (is, is), "{:?}", now.slide);
        assert!(!crate::cmd::manufacture_fixture_solids::can_replace(&now, &base), "{:?} would be taken back", now.slide);
    }
    let listed = run(&mut s, "cam.fixtures.library", json!({"folder": path(&dir)}));
    let mut edited = vise_def();
    edited.seat = Some(Seat { jaw_height: 30.0, ..edited.seat.unwrap() });
    run(&mut s, "cam.fixtures.save", save_params(&dir, &edited, listed["hashes"][0].as_str()));
    let stale = fixture_solids(&setup, Some(dir.path()), None, &|| false).unwrap();
    assert!(stale.unchecked.iter().any(|u| u.fixture == "vise" && u.reason.contains("changed in the fixture library")), "{:?}", stale.unchecked);
    // The tool is kept off it all the same, as the setup has it, and that is said.
    let same = [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [0.0, 0.0, 0.0, 1.0]];
    let kept = crate::cmd::manufacture_fixture_keepout::fixture_keepout(&setup, &[], Some(dir.path()), None, &same, &|| false);
    assert!(kept.boxes.iter().any(|b| b.fixture == "vise") && !kept.unchecked.iter().any(|(f, _)| f == "vise"), "{kept:?}");
    let kept_off = solidcraft_doc::manufacture::model::kept_off_as_drawn;
    assert!(matches!(&kept.doubted[..], [(f, why)] if f == "vise" && kept_off(why) && why.contains("Use the library's copy")), "{:?}", kept.doubted);
    // Removed, its star goes with it, and the setup is unchecked.
    let was = run(&mut s, "cam.fixtures.library", json!({"folder": path(&dir)}))["hashes"][0].clone();
    run(
        &mut s,
        "cam.fixtures.save",
        json!({"folder": path(&dir), "fixture": serde_json::to_value(&edited).unwrap(), "was": was, "make_default": true}),
    );
    run(&mut s, "cam.fixtures.remove", json!({"folder": path(&dir), "id": "vise"}));
    let left = run(&mut s, "cam.fixtures.library", json!({"folder": path(&dir)}));
    assert!(left["default_fixture"].is_null() && left["fixtures"].as_array().is_some_and(Vec::is_empty), "{left}");
    let gone = fixture_solids(&setup, Some(dir.path()), None, &|| false).unwrap();
    assert!(gone.unchecked.iter().any(|u| u.reason.contains("removed from the fixture library")), "{:?}", gone.unchecked);
    let kept = crate::cmd::manufacture_fixture_keepout::fixture_keepout(&setup, &[], Some(dir.path()), None, &same, &|| false);
    assert!(kept.boxes.iter().any(|b| b.fixture == "vise") && kept.unchecked.is_empty(), "{kept:?}");
    assert!(matches!(&kept.doubted[..], [(_, why)] if kept_off(why) && why.contains("no longer")), "{:?}", kept.doubted);
    assert!(dir.path().join("vise.step").exists(), "the model file stays");
    assert!(refused(&mut s, "cam.fixtures.remove", json!({"folder": path(&dir), "id": "vise"})).contains("no fixture"));
}

#[test]
fn a_model_is_copied_in_once_and_never_over_another_file() {
    let lib = folder();
    let outside = folder();
    write_vise(outside.path(), "Kurt DX6#web+.step");
    let mut s = Session::default();
    let from = outside.path().join("Kurt DX6#web+.step").to_string_lossy().into_owned();
    let first = run(&mut s, "cam.fixtures.import_model", json!({"folder": path(&lib), "from": from, "kind": "vise"}));
    assert_eq!(first["path"], "vises/Kurt DX6_web_.step");
    assert_eq!(first["copied"], true);
    assert_eq!(first["bodies"], json!(["Body", "Fixed", "Moving"]));
    let again = run(&mut s, "cam.fixtures.import_model", json!({"folder": path(&lib), "from": from, "kind": "vise"}));
    assert_eq!(again["path"], first["path"]);
    assert_eq!(again["copied"], false);
    // A different file of the same name gets a number; the first is untouched.
    let before = std::fs::read(lib.path().join("vises/Kurt DX6_web_.step")).unwrap();
    write_boxes(&outside.path().join("Kurt DX6#web+.step"), &[("Body", [0, 0, 0], [10, 10, 10])]);
    let other = run(&mut s, "cam.fixtures.import_model", json!({"folder": path(&lib), "from": from, "kind": "vise"}));
    assert_eq!(other["path"], "vises/Kurt DX6_web_ (2).step");
    assert_eq!(std::fs::read(lib.path().join("vises/Kurt DX6_web_.step")).unwrap(), before);
    // A file already in the folder is named where it is.
    let inside = lib.path().join("vises/Kurt DX6_web_.step").to_string_lossy().into_owned();
    let there = run(&mut s, "cam.fixtures.import_model", json!({"folder": path(&lib), "from": inside, "kind": "plate"}));
    assert_eq!(there["path"], "vises/Kurt DX6_web_.step");
    assert_eq!(there["copied"], false);
    // Characters Windows refuses in a file name are cleaned too, as a name from another PC may have.
    assert_eq!(safe_file_name(Path::new("Kurt DX6:web?.step")).as_deref(), Some("Kurt DX6_web_.step"));
    // Not STEP, not there.
    std::fs::write(outside.path().join("notes.txt"), b"hi").unwrap();
    let txt = outside.path().join("notes.txt").to_string_lossy().into_owned();
    assert!(s.execute("cam.fixtures.import_model", &json!({"folder": path(&lib), "from": txt, "kind": "vise"})).is_err());
    assert!(s.execute("cam.fixtures.import_model", &json!({"folder": path(&lib), "from": "/no/such.step", "kind": "vise"})).is_err());
}

#[test]
fn hostile_editor_calls_change_nothing() {
    let dir = folder();
    write_vise(dir.path(), "vise.step");
    let mut s = Session::default();
    run(&mut s, "cam.fixtures.save", save_params(&dir, &vise_def(), None));
    let before = std::fs::read(dir.path().join(LIBRARY_FILE)).unwrap();
    for (id, p) in [
        ("cam.fixtures.save", json!({"folder": path(&dir), "fixture": {"id": 3}})),
        ("cam.fixtures.save", json!({"folder": "", "fixture": serde_json::to_value(vise_def()).unwrap()})),
        ("cam.fixtures.remove", json!({"folder": path(&dir), "id": "vise", "was": "0"})),
        ("cam.fixtures.import_model", json!({"folder": path(&dir), "from": "", "kind": "lathe"})),
        (
            "cam.fixtures.seat_from_faces",
            json!({"folder": path(&dir), "path": "../vise.step", "jaw": {"body": "Fixed", "face": 0}, "floor": {"body": "Body", "face": 0}}),
        ),
        (
            "cam.fixtures.seat_from_faces",
            json!({"folder": path(&dir), "path": "vise.step", "jaw": {"body": "Fixed", "face": -1}, "floor": {"body": "Body", "face": 0}}),
        ),
        (
            "cam.fixtures.station_from_holes",
            json!({"folder": path(&dir), "path": "vise.step", "top": {"body": "Body", "face": 0}, "holes": vec![json!({"body": "Body", "face": 0}); 9]}),
        ),
    ] {
        assert!(s.execute(id, &p).is_err(), "{id} {p}");
    }
    assert_eq!(std::fs::read(dir.path().join(LIBRARY_FILE)).unwrap(), before);
}

#[test]
fn the_workholding_key_changes_with_any_part_of_a_fixture() {
    let def = vise_def();
    let a = crate::cmd::manufacture_fixture_solids::workholding_key(&setup_holding(&def));
    assert_eq!(a, crate::cmd::manufacture_fixture_solids::workholding_key(&setup_holding(&def)));
    let mut link = def.clone();
    link.proshop = None;
    let mut source = def.clone();
    source.source = "measured".into();
    for other in [link, source] {
        assert_ne!(a, crate::cmd::manufacture_fixture_solids::workholding_key(&setup_holding(&other)));
    }
    // What the shop calls it moves no metal: no toolpath goes out of date.
    let called = FixtureDef { nickname: Some("Big blue".into()), ..def.clone() };
    assert_eq!(a, crate::cmd::manufacture_fixture_solids::workholding_key(&setup_holding(&called)));
}

#[test]
fn a_ray_picks_the_nearest_face_and_says_its_kind() {
    let dir = folder();
    write_vise(dir.path(), "vise.step");
    let mut s = Session::default();
    // Straight down onto the floor between the jaws, then into the fixed jaw's face from the front.
    let floor = run(&mut s, "cam.fixtures.pick", json!({"folder": path(&dir), "path": "vise.step", "origin": [0, 25, 500], "direction": [0, 0, -1]}));
    assert_eq!(floor["hit"]["body"], "Body");
    assert_eq!(floor["hit"]["surface"], "plane");
    assert!(near(&floor["hit"]["point"], [0.0, 25.0, 50.0]));
    let m = model(dir.path(), "vise.step");
    assert_eq!(floor["hit"]["face"], plane_face(&m, "Body", [0.0, 0.0, 1.0], [0.0, 0.0, 50.0]));
    let jaw = run(&mut s, "cam.fixtures.pick", json!({"folder": path(&dir), "path": "vise.step", "origin": [0, 30, 70], "direction": [0, -1, 0]}));
    assert_eq!(jaw["hit"]["body"], "Fixed");
    assert_eq!(jaw["hit"]["face"], plane_face(&m, "Fixed", [0.0, 1.0, 0.0], [0.0, 0.0, 70.0]));
    let miss = run(&mut s, "cam.fixtures.pick", json!({"folder": path(&dir), "path": "vise.step", "origin": [0, 0, 500], "direction": [0, 0, 1]}));
    assert_eq!(miss["hit"], Value::Null);
    assert!(
        s.execute("cam.fixtures.pick", &json!({"folder": path(&dir), "path": "vise.step", "origin": [0, 0, 0], "direction": [0, 0, 0]})).is_err()
    );
    // The meshes to draw it: every body, every triangle on one of its faces.
    let meshes = crate::cmd::manufacture_fixture_view::model_meshes(dir.path(), "vise.step", &|| false).unwrap();
    assert_eq!(meshes.bodies.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(), ["Body", "Fixed", "Moving"]);
    assert!(!meshes.cut_short && meshes.bodies.iter().all(|(_, m)| !m.triangles.is_empty() && m.tri_face.len() == m.triangles.len()));
}

/// The temp files in `dir`: anything ending `.saving` or `.copying`.
fn temps(dir: &std::path::Path) -> Vec<String> {
    let mut found: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.ends_with(".saving") || n.ends_with(".copying"))
        .collect();
    found.sort();
    found
}

#[test]
fn a_drive_that_refuses_the_rename_is_written_in_place_and_read_back() {
    const CMD: &str = "cam.fixtures.save";
    let dir = folder();
    let file = dir.path().join(LIBRARY_FILE);
    std::fs::write(&file, b"old library").unwrap();
    let before = Some(b"old library".to_vec());
    let no_rename = |_: &std::path::Path, _: &std::path::Path| Err(std::io::Error::other("this drive will not rename over a file"));
    let backup = || std::fs::read(dir.path().join(BACKUP_FILE)).unwrap();

    // The rename is refused: the text is written into the file itself, and the old file is kept.
    let in_place = Disk { rename: &no_rename, write: DISK.write };
    assert_eq!(write_text(CMD, &path(&dir), &before, "new library", &in_place).unwrap(), Wrote::Done);
    assert_eq!(std::fs::read(&file).unwrap(), b"new library");
    assert_eq!(backup(), b"old library");
    assert_eq!(temps(dir.path()), Vec::<String>::new());

    // The write is refused too: the save is refused, and the library is whole as it was.
    let before = Some(b"new library".to_vec());
    let no_write = |_: &std::path::Path, _: &[u8]| Err(std::io::Error::other("read only"));
    let refused = write_text(CMD, &path(&dir), &before, "newer library", &Disk { rename: &no_rename, write: &no_write }).unwrap_err().to_string();
    assert!(refused.contains("read only") && refused.contains(BACKUP_FILE), "{refused}");
    assert_eq!(std::fs::read(&file).unwrap(), b"new library");
    assert_eq!(backup(), b"new library");

    // The drive says it wrote and did not: the read-back catches it.
    let lost = |_: &std::path::Path, _: &[u8]| Ok(());
    let refused = write_text(CMD, &path(&dir), &before, "newer library", &Disk { rename: &no_rename, write: &lost }).unwrap_err().to_string();
    assert!(refused.contains("did not read back as saved"), "{refused}");
    assert_eq!(temps(dir.path()), Vec::<String>::new());

    // The file changed since it was read: nothing is written, not even the backup.
    std::fs::write(&file, b"another PC's library").unwrap();
    assert_eq!(write_text(CMD, &path(&dir), &before, "newer library", &DISK).unwrap(), Wrote::ChangedMeanwhile);
    assert_eq!(std::fs::read(&file).unwrap(), b"another PC's library");
    assert_eq!(backup(), b"new library");
}

#[test]
fn each_save_has_its_own_temp_file_and_old_ones_are_cleared() {
    let dir = folder();
    let file = dir.path().join(LIBRARY_FILE);
    let (a, b) = (temp_beside(&file, "saving"), temp_beside(&file, "saving"));
    assert_ne!(a, b, "two saves never share a temp file");
    for t in [&a, &b] {
        let name = t.file_name().unwrap().to_string_lossy().into_owned();
        assert!(name.starts_with("library.json.") && name.ends_with(".saving") && t.parent() == file.parent(), "{name}");
        assert!(name.contains(&std::process::id().to_string()), "{name}");
    }
    // A fresh temp of another save is left alone; one older than the limit is removed. A file
    // that is not a temp of this library is never touched.
    let old = dir.path().join("library.json.OTHERPC-1-0-0.saving");
    let other = dir.path().join("notes.saving");
    for f in [&a, &old, &other] {
        std::fs::write(f, b"x").unwrap();
    }
    let long_ago = std::time::SystemTime::now() - STALE_TEMP - std::time::Duration::from_secs(60);
    for f in [&old, &other] {
        std::fs::File::options().write(true).open(f).unwrap().set_modified(long_ago).unwrap();
    }
    remove_stale_temps(&file, "saving");
    assert!(a.exists() && !old.exists() && other.exists());
}

#[test]
fn every_save_keeps_a_dated_copy_of_the_library_it_replaced() {
    let dir = folder();
    write_vise(dir.path(), "vise.step");
    let mut s = Session::default();
    let first = run(&mut s, "cam.fixtures.save", save_params(&dir, &vise_def(), None));
    // The very first save had no library before it: nothing to keep.
    assert!(!dir.path().join(BACKUPS_FOLDER).exists());
    let before = std::fs::read(dir.path().join("library.json")).unwrap();
    let mut changed = vise_def();
    changed.name = "6 in Kurt".into();
    let second = run(&mut s, "cam.fixtures.save", save_params(&dir, &changed, first["entry"].as_str()));
    changed.name = "6 in Kurt, old".into();
    run(&mut s, "cam.fixtures.save", save_params(&dir, &changed, second["entry"].as_str()));
    let mut kept: Vec<_> = std::fs::read_dir(dir.path().join(BACKUPS_FOLDER)).unwrap().flatten().map(|e| e.path()).collect();
    kept.sort();
    assert_eq!(kept.len(), 2, "{kept:?}");
    let name = kept[0].file_name().unwrap().to_string_lossy().into_owned();
    assert!(name.starts_with("library ") && name.ends_with(".json"), "{name}");
    // Two saves in the same second keep both (the second gets a number); the first is the
    // library as it was before the second save.
    assert!(kept.iter().any(|p| std::fs::read(p).unwrap() == before));
    assert_eq!(temps(dir.path()), Vec::<String>::new());
}

#[test]
fn only_the_newest_dated_copies_are_kept() {
    let dir = folder();
    let library = dir.path().join("library.json");
    let backups = dir.path().join(BACKUPS_FOLDER);
    std::fs::create_dir_all(&backups).unwrap();
    for n in 0..BACKUPS_KEPT + 3 {
        std::fs::write(backups.join(format!("library 2000-01-01 {n:06}.json")), b"{}").unwrap();
    }
    std::fs::write(backups.join("notes.txt"), b"mine").unwrap();
    keep_dated(&library, "library", b"old").unwrap();
    let names: Vec<String> = std::fs::read_dir(&backups).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    assert_eq!(names.iter().filter(|n| n.starts_with("library ")).count(), BACKUPS_KEPT);
    // The oldest went; the new one and a file of someone else's stay.
    assert!(!names.contains(&"library 2000-01-01 000000.json".to_string()));
    assert!(names.contains(&"notes.txt".to_string()));
    assert!(names.iter().any(|n| !n.starts_with("library 2000") && n.starts_with("library ")));
}

#[test]
fn the_stamp_is_the_utc_date_and_time() {
    assert_eq!(utc_stamp(0), "1970-01-01 000000");
    assert_eq!(utc_stamp(1_765_324_800), "2025-12-10 000000");
    assert_eq!(utc_stamp(951_782_400 + 3661), "2000-02-29 010101");
    assert_eq!(utc_stamp(4_102_444_799), "2099-12-31 235959");
}

#[test]
fn a_jaw_version_from_its_own_file_is_checked_and_its_file_recorded() {
    let dir = folder();
    write_vise(dir.path(), "vise.step");
    // Soft jaws drawn in their own file, in the vise model's place.
    write_boxes(&dir.path().join("soft.step"), &[("Soft 1", [-60, -20, 50], [120, 20, 50]), ("Soft 2", [-60, 50, 50], [120, 20, 50])]);
    let mut s = Session::default();
    let mut def = vise_def();
    def.jaw_sets = vec![JawSet {
        name: "Soft jaws".into(),
        fixed_bodies: vec!["Soft 1".into()],
        moving_bodies: vec!["Soft 2".into()],
        seat: None,
        grips: Default::default(),
        model: Some(ModelRef { path: "soft.step".into(), sha256: String::new() }),
        frame: None,
        replaces: vec!["Fixed".into(), "Moving".into()],
        grip_inset: None,
        pair: None,
    }];
    run(&mut s, "cam.fixtures.save", save_params(&dir, &def, None));
    let listed = run(&mut s, "cam.fixtures.library", json!({"folder": path(&dir)}));
    let sha = listed["fixtures"][0]["jaw_sets"][0]["model"]["sha256"].as_str().unwrap().to_string();
    assert_eq!(sha.len(), 64, "the save records the jaw file's hash: {sha}");
    // Two different jaws are a setup's pick, never the library's: they are left out, and a saved
    // setup that names them is refused.
    let mut picked = def.clone();
    picked.id = "picked".into();
    let name = solidcraft_cam_fixture::pair::fit(&mut picked, Some("Soft jaws"), None).flatten().unwrap();
    assert_eq!(picked.jaw_sets.len(), 2);
    let mut named = picked.clone();
    named.configs = vec![FixtureConfig { name: "One of each".into(), jaw_set: Some(name), ..crate::cmd::manufacture_fixture_solids::tests::plain() }];
    let why = refused(&mut s, "cam.fixtures.save", save_params(&dir, &named, None));
    assert!(why.contains("two different jaws"), "{why}");
    run(&mut s, "cam.fixtures.save", save_params(&dir, &picked, None));
    let listed = run(&mut s, "cam.fixtures.library", json!({"folder": path(&dir)}));
    let saved = listed["fixtures"].as_array().unwrap().iter().find(|f| f["id"] == "picked").unwrap();
    assert_eq!(saved["jaw_sets"].as_array().unwrap().len(), 1, "{saved}");
    // A body the jaw file lacks is refused with the version's name; so is a missing file.
    def.id = "other".into();
    def.jaw_sets[0].moving_bodies = vec!["Moving".into()];
    let why = refused(&mut s, "cam.fixtures.save", save_params(&dir, &def, None));
    assert!(why.contains("Soft jaws") && why.contains("no body named"), "{why}");
    def.jaw_sets[0].moving_bodies = vec!["Soft 2".into()];
    def.jaw_sets[0].model = Some(ModelRef { path: "gone.step".into(), sha256: String::new() });
    assert!(refused(&mut s, "cam.fixtures.save", save_params(&dir, &def, None)).contains("Soft jaws"));
}

/// A fixture plate whose file drew its holes free-form: each is a hole to bolt on, by the axis of
/// the round it is within .0001 in, whichever piece of its wall is picked.
#[test]
fn a_hole_a_step_file_drew_free_form_is_a_hole_of_the_fixture() {
    use crate::cmd::manufacture_toolpath::tests::plate_with_free_form_holes;
    let (s, _) = plate_with_free_form_holes();
    let state = s.world_state().unwrap();
    let body = &state.bodies.first().unwrap().body;
    let free: Vec<usize> = (0..body.face_count()).filter(|f| solidcraft_kernel::face_surface(body, *f).is_none()).collect();
    let round: Vec<(HoleAxis, f64, bool)> = free
        .iter()
        .filter_map(|f| match true_shape::face_surface(body, *f) {
            Some(solidcraft_kernel::FaceSurface::Cylinder { origin, axis, radius }) => {
                Some((HoleAxis { origin: arr(origin), axis: arr(axis.vec()) }, radius / 25.4, is_hole(body, *f)))
            }
            _ => None,
        })
        .collect();
    // Four quarters each of the counterbore and the hole under it, two halves of the 1/4 hole. The
    // 3/4 one strays too far to be round.
    assert_eq!((free.len(), round.len()), (12, 10), "{round:?}");
    for (hole, radius, whole) in &round {
        assert!(*whole, "{radius}");
        let at = hole.origin.map(|v| v / 25.4);
        assert!((at[0] - at[0].round()).abs() < 1e-4 && (at[1] - 1.0).abs() < 1e-4, "{at:?}");
    }
}
