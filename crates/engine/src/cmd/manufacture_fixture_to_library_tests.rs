//! A library fixture changed in the design is put in the library with what was changed, and only when
//! what the library says of it in numbers is still so. Always in a folder of the test's own.

use std::path::Path;

use serde_json::Value;
use solidcraft_cam_fixture::LIBRARY_FILE;
use solidcraft_derive::json;
use solidcraft_doc::manufacture::model::{DesignPiece, FixtureConfig, FixtureLibrary, FixtureUse, Frame, JawTurn, JawsTurned, ReversedJaws};

use super::super::manufacture_fixture_from_file::tests::{
    bodies, checked, create, cut_an_end, cut_box, held, in_design, jaw, job, open, piece, uses,
};
use super::super::manufacture_fixture_solids::tests::plain;
use super::*;

fn run(s: &mut Session, id: &str, params: Value) -> Value {
    s.execute(id, &params).unwrap_or_else(|e| panic!("{id} {params}: {e}"))
}

fn library(dir: &Path) -> Vec<FixtureDef> {
    read_library("test", &dir.to_string_lossy(), false).unwrap().imported.library.fixtures
}

fn write(dir: &Path, fixtures: Vec<FixtureDef>) {
    let library = FixtureLibrary { name: "Shop".into(), fixtures, default_fixture: None };
    std::fs::write(dir.join(LIBRARY_FILE), solidcraft_cam_fixture::write(&library).unwrap()).unwrap();
}

/// Every file in the library's folder, with its bytes; the backups aside.
fn on_disk(dir: &Path) -> std::collections::BTreeMap<String, Vec<u8>> {
    let mut out = std::collections::BTreeMap::new();
    for sub in ["", "vises"] {
        for e in std::fs::read_dir(dir.join(sub)).into_iter().flatten().flatten().filter(|e| e.path().is_file()) {
            out.insert(format!("{sub}/{}", e.file_name().to_string_lossy()), std::fs::read(e.path()).unwrap());
        }
    }
    out
}

/// A job with the vise in the design, 70 open, and a library with it.
fn vise_job(change: impl FnOnce(&mut FixtureDef)) -> (tempfile::TempDir, Session, FixtureDef, String) {
    let (dir, mut s, mut def) = job();
    def.nickname = Some("Old faithful".into());
    change(&mut def);
    write(dir.path(), vec![def.clone()]);
    let setup = create(&mut s, &[held("v", &def, open(70.0))]);
    (dir, s, def, setup)
}

fn ask(s: &mut Session, dir: &Path, setup: &str, with: Value) -> std::result::Result<Value, String> {
    let mut p = json!({"folder": dir.to_string_lossy(), "setup": setup, "fixture": "v"});
    p.as_object_mut().unwrap().extend(with.as_object().unwrap().clone());
    s.execute(CMD, &p).map_err(|e| e.to_string())
}

fn saved(v: &Value) -> FixtureDef {
    serde_json::from_value(v["fixture"].clone()).unwrap()
}

/// Each body of `def`'s own file: its low and high corner and its volume.
fn in_file(dir: &Path, model: &ModelRef) -> Vec<(String, [f64; 3], [f64; 3], f64)> {
    let import = read_model_for_picture(dir, model).unwrap();
    let round = |v: f64| (v * 1e5).round() / 1e5;
    let of = |b: &solidcraft_kernel::ImportedBody| {
        let c = b.body.exact_bounds().unwrap();
        let corner = |p: Vec3| [round(p.x), round(p.y), round(p.z)];
        (b.name.clone(), corner(c.min), corner(c.max), round(b.body.volume_at(0.0).unwrap()))
    };
    import.bodies.iter().map(of).collect()
}

#[test]
fn a_changed_vise_is_saved_as_a_new_one_with_its_jaws_where_the_file_has_them() {
    let (dir, mut s, def, setup) = vise_job(|_| {});
    let before = on_disk(dir.path());
    assert!(ask(&mut s, dir.path(), &setup, json!({"name": "Mine"})).unwrap_err().contains("nobody changed it"));
    let moving = jaw(&s, &setup, true);
    cut_an_end(&mut s, moving, "Moving");
    let steps = s.doc.features.len();
    let made = ask(&mut s, dir.path(), &setup, json!({"name": " vise "})).unwrap();
    let new = saved(&made);
    assert_eq!(s.doc.features.len(), steps, "the design is only read");
    // Its name was taken; nothing that says who or which one it is goes along.
    assert_eq!((new.name.as_str(), new.nickname.clone(), new.proshop.clone()), ("vise (2)", None, None));
    assert!(new.id != def.id && made["replaced"] == json!(false));
    let now = library(dir.path());
    assert_eq!((now.len(), &now[0], &now[1]), (2, &def, &new));
    // The old file is as it was, and the new one has the jaw at the opening the file is drawn at.
    let after = on_disk(dir.path());
    assert_eq!(after["/vise.step"], before["/vise.step"]);
    let (was, is) = (in_file(dir.path(), &def.model), in_file(dir.path(), &new.model));
    assert_eq!((&is[0], &is[1]), (&was[0], &was[1]));
    assert_eq!((&is[2].0, is[2].1, is[2].2), (&was[2].0, was[2].1, was[2].2));
    assert!((was[2].3 - is[2].3 - 500.0).abs() < 1e-3, "{is:?}");
    let text = std::fs::read_to_string(dir.path().join(&new.model.path)).unwrap();
    assert!(!text.contains("Part") && !text.contains(&*dir.path().to_string_lossy()), "nothing of the job is in it");
    // Picked in the setup it stands where the changed one stood.
    let stood: Vec<_> = checked(&s, &setup, dir.path()).solids.iter().map(|x| x.solid.exact_bounds().unwrap()).collect();
    let mut u = uses(&s, &setup);
    (u[0].def, u[0].piece) = (new, None);
    run(&mut s, "cam.setup.update", json!({"setup": setup, "workholding": u}));
    let solids = checked(&s, &setup, dir.path());
    assert!(solids.unchecked.is_empty() && solids.solids.len() == 3, "{:?}", solids.unchecked);
    for (a, b) in stood.iter().zip(&solids.solids) {
        let b = b.solid.exact_bounds().unwrap();
        let near = |a: Vec3, b: Vec3| (a.x - b.x).abs().max((a.y - b.y).abs()).max((a.z - b.z).abs()) < 1e-6;
        assert!(near(a.min, b.min) && near(a.max, b.max), "{a:?} {b:?}");
    }
}

#[test]
fn a_change_that_makes_the_librarys_numbers_wrong_is_not_saved() {
    let end = Frame { origin: [-60.0, 25.0, 25.0], x_axis: [0.0, 1.0, 0.0], z_axis: [-1.0, 0.0, 0.0] };
    let datum = |def: &mut FixtureDef| {
        def.datums = vec![FixtureDatum {
            id: "end".into(),
            name: "Left end".into(),
            kind: DatumKind::Plane,
            frame: end,
            moves_with_jaw: false,
            on_fixed_jaw: false,
        }]
    };
    let (dir, mut s, _, setup) = vise_job(datum);
    let (vise, fixed, moving) = (piece(&s, &setup).component, jaw(&s, &setup, false), jaw(&s, &setup, true));
    let before = on_disk(dir.path());
    let corners = |s: &Session, b: &str| in_design(s, b);
    let (f, m, b) = (corners(&s, "Fixed"), corners(&s, "Moving"), corners(&s, "Body"));
    let cuts: [(&str, u64, &str, [f64; 3], [f64; 3], &str); 5] = [
        ("the moving jaw's face back", moving, "Moving", m.0, [m.1[0], m.0[1] + 1.27, m.1[2]], "holding face"),
        ("the fixed jaw's face back", fixed, "Fixed", [f.0[0], f.1[1] - 1.27, f.0[2]], f.1, "holding face"),
        ("a jaw's top milled lower", moving, "Moving", [m.0[0], m.0[1], m.1[2] - 0.5], m.1, "holding face"),
        ("the floor lower", vise, "Body", [b.0[0], b.0[1], b.1[2] - 0.5], b.1, "sits on"),
        ("a named place no zero uses", vise, "Body", b.0, [b.0[0] + 0.5, b.1[1], b.1[2]], "Left end"),
    ];
    for (what, component, body, lo, hi, says) in cuts {
        cut_box(&mut s, component, body, lo, hi);
        for with in [json!({"name": "Mine"}), json!({"replace": true})] {
            let e = ask(&mut s, dir.path(), &setup, with).unwrap_err();
            assert!(e.contains(says), "{what}: {e}");
        }
        assert_eq!(on_disk(dir.path()), before, "{what}: nothing is written");
        run(&mut s, "edit.undo", json!({}));
    }
    // A jaw built up taller, and a component of its own put in the vise.
    run(&mut s, "component.activate", json!({"component": moving}));
    let higher = json!({"length": m.1[0] - m.0[0], "width": m.1[1] - m.0[1], "height": 12.0, "corner": [m.0[0], m.0[1], m.1[2] - 2.0],
        "operation": "join", "targets": ["Moving"]});
    run(&mut s, "solid.box", higher);
    let e = ask(&mut s, dir.path(), &setup, json!({"name": "Mine"})).unwrap_err();
    assert!(e.contains("holding face"), "{e}");
    run(&mut s, "edit.undo", json!({}));
    cut_an_end(&mut s, moving, "Moving");
    run(&mut s, "component.create", json!({"name": "Work stop", "parent": vise}));
    run(&mut s, "component.activate", json!({"component": 0}));
    let e = ask(&mut s, dir.path(), &setup, json!({"name": "Mine"})).unwrap_err();
    assert!(e.contains("Work stop"), "{e}");
    run(&mut s, "edit.undo", json!({}));
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(on_disk(dir.path()), before);
    // The history rolled back, and no library there.
    cut_an_end(&mut s, moving, "Moving");
    run(&mut s, "timeline.roll_to", json!({"position": 1}));
    assert!(ask(&mut s, dir.path(), &setup, json!({"name": "Mine"})).is_err());
    run(&mut s, "timeline.roll_to_end", json!({}));
    assert!(ask(&mut s, &dir.path().join("away"), &setup, json!({"name": "Mine"})).is_err());
    assert!(ask(&mut s, dir.path(), &setup, json!({"name": "Mine", "replace": true})).is_err());
    assert!(ask(&mut s, dir.path(), &setup, json!({})).is_err());
    assert_eq!(on_disk(dir.path()), before);
}

#[test]
fn it_takes_the_place_of_the_librarys_one_unless_that_was_changed_meanwhile() {
    let (dir, mut s, def, setup) =
        vise_job(|d| d.stations = vec![Frame { origin: [0.0, 0.0, 0.0], x_axis: [1.0, 0.0, 0.0], z_axis: [0.0, 0.0, 1.0] }]);
    let moving = jaw(&s, &setup, true);
    cut_an_end(&mut s, moving, "Moving");
    // Another PC moved its seat since.
    let mut theirs = def.clone();
    theirs.seat.as_mut().unwrap().jaw_height = 39.0;
    write(dir.path(), vec![theirs]);
    let before = on_disk(dir.path());
    assert!(ask(&mut s, dir.path(), &setup, json!({"replace": true})).unwrap_err().contains("changed since"));
    assert_eq!(on_disk(dir.path()), before);
    // Or added jaws to it, which this one never had: they stay.
    let [step, _] = solidcraft_cam_fixture::pair::gripper_step(&def).unwrap();
    write(dir.path(), vec![FixtureDef { jaw_sets: vec![JawSet { name: "Theirs".into(), pair: None, ..step }], ..def.clone() }]);
    let with_theirs = on_disk(dir.path());
    assert!(ask(&mut s, dir.path(), &setup, json!({"replace": true})).unwrap_err().contains("changed since"));
    assert_eq!(on_disk(dir.path()), with_theirs);
    let mut theirs = def.clone();
    theirs.seat.as_mut().unwrap().jaw_height = 39.0;
    write(dir.path(), vec![theirs]);
    // As a new one it can be, and it is said that its numbers are this setup's.
    let made = ask(&mut s, dir.path(), &setup, json!({"name": "Mine"})).unwrap();
    assert_eq!((made["made_from_older"].clone(), saved(&made).seat), (json!(true), def.seat));
    write(dir.path(), Vec::new());
    assert!(ask(&mut s, dir.path(), &setup, json!({"replace": true})).unwrap_err().contains("removed"));
    // Another PC only gave it another nickname: that stays.
    let theirs = FixtureDef { nickname: Some("New name".into()), ..def.clone() };
    write(dir.path(), vec![theirs]);
    let made = ask(&mut s, dir.path(), &setup, json!({"replace": true})).unwrap();
    let new = saved(&made);
    assert_eq!((new.id.clone(), new.name.clone(), new.nickname.as_deref()), (def.id.clone(), def.name.clone(), Some("New name")));
    assert_eq!((library(dir.path()), made["replaced"].clone()), (vec![new.clone()], json!(true)));
    assert_ne!(new.model, def.model);
    // A job saved before still finds its file.
    assert_eq!(in_file(dir.path(), &def.model).len(), 3);
    assert_eq!((made["bottom_gone"].clone(), made["points_gone"].clone()), (json!(false), json!([])));
    // The form closed without a Save: this setup has the changed vise still, and nothing is said of it.
    let said = |s: &Session, setup: &str| {
        let own = super::super::manufacture_fixtures::with_library_changes(
            s,
            super::super::manufacture_stock_joint::follow(s, s.doc.manufacture.setup(setup).unwrap()).into_owned(),
        );
        let differs = own.findings.iter().any(|f| matches!(f, solidcraft_doc::manufacture::model::SetupFinding::LibraryDiffers { .. }));
        (differs, checked(s, setup, dir.path()).unchecked.len())
    };
    s.cam_fixture_folder = Some(dir.path().to_string_lossy().into_owned());
    assert_eq!(said(&s, &setup), (false, 0), "{:?}", checked(&s, &setup, dir.path()).unchecked);
    assert!(only_other_bodies(&new, &def) && !only_other_bodies(&def, &def));
    // A setup with the vise as it was is told that the library's is another one now, in this job too.
    let old = create(&mut s, &[held("w", &def, open(70.0))]);
    let unchecked = checked(&s, &old, dir.path()).unchecked;
    assert!(unchecked.iter().any(|u| u.reason.contains("changed in the fixture library")), "{unchecked:?}");
    assert!(said(&s, &old).0);
    // Numbers corrected in the library are said of it all the same.
    let mut theirs = new;
    theirs.seat.as_mut().unwrap().jaw_height = 39.0;
    write(dir.path(), vec![theirs]);
    assert!(!only_other_bodies(&library(dir.path())[0], &def));
    assert_eq!(said(&s, &setup), (true, 1));
}

#[test]
fn a_body_added_to_a_jaw_slides_with_it_once_saved_and_one_taken_off_is_off_every_list() {
    let (dir, mut s, _, setup) = vise_job(|_| {});
    let moving = jaw(&s, &setup, true);
    let (_, hi) = in_design(&s, "Moving");
    run(&mut s, "component.activate", json!({"component": moving}));
    let corner = [hi[0] - 20.0, hi[1], hi[2] - 20.0];
    run(
        &mut s,
        "solid.box",
        json!({"length": 10, "width": 5, "height": 10, "corner": corner, "operation": "new_body", "body_name": "Stop for customer X"}),
    );
    run(&mut s, "component.activate", json!({"component": 0}));
    assert_eq!(bodies(&s, moving).len(), 2);
    let new = saved(&ask(&mut s, dir.path(), &setup, json!({"name": "With a stop"})).unwrap());
    assert_eq!(new.parts[2].bodies, ["Moving", "Added 1"]);
    let text = std::fs::read_to_string(dir.path().join(&new.model.path)).unwrap();
    assert!(!text.contains("customer"), "the body's own name can say whose job it is");
    let mut u = uses(&s, &setup);
    (u[0].def, u[0].piece, u[0].config) = (new, None, open(90.0));
    run(&mut s, "cam.setup.update", json!({"setup": setup, "workholding": u}));
    let solids = checked(&s, &setup, dir.path());
    let y = |b: &str| solids.solids.iter().find(|x| x.body == b).unwrap().solid.exact_bounds().unwrap();
    assert!((y("Added 1").min.y - y("Moving").max.y).abs() < 1e-6);
}

#[test]
fn jaws_the_setup_turned_round_go_in_as_the_library_has_them() {
    let turn = |body: &str, y: f64| Some(JawTurn { bodies: vec![body.into()], about: [0.0, y, 50.0], back: 0.0, rise: 0.0, outside: None });
    let both =
        ReversedJaws { fixed: true, moving: true, turns: vec![JawsTurned { set: None, fixed: turn("Fixed", -10.0), moving: turn("Moving", 60.0) }] };
    let (dir, mut s, def) = job();
    write(dir.path(), vec![def.clone()]);
    let config = FixtureConfig { reversed: Some(both), ..open(70.0) };
    let setup = create(&mut s, &[held("v", &def, config)]);
    let moving = jaw(&s, &setup, true);
    // A notch in the top of one end, between its front and its back, so its box stays as it was.
    let (lo, hi) = in_design(&s, "Moving");
    cut_box(&mut s, moving, "Moving", [hi[0] - 10.0, lo[1] + 5.0, hi[2] - 10.0], [hi[0], hi[1] - 5.0, hi[2]]);
    let new = saved(&ask(&mut s, dir.path(), &setup, json!({"name": "Turned"})).unwrap());
    let is = in_file(dir.path(), &new.model);
    let was = in_file(dir.path(), &def.model);
    assert_eq!((&is[1], is[2].1, is[2].2), (&was[1], was[2].1, was[2].2), "as it is drawn, not as the setup turned it");
    let import = read_model_for_picture(dir.path(), &new.model).unwrap();
    let there = |x: f64| import.bodies[2].body.contains(Vec3::new(x, 60.0, 85.0));
    assert!(there(-55.0) != there(55.0), "one end has the notch");
    // Turned by the setup it stands as the changed one did, with the notch at the same end.
    let stands = |s: &Session| {
        let solids = checked(s, &setup, dir.path());
        assert!(solids.unchecked.is_empty(), "{:?}", solids.unchecked);
        let jaw = solids.solids.iter().find(|x| x.body == "Moving").unwrap().solid.clone();
        let c = jaw.exact_bounds().unwrap();
        let end = |x: f64| jaw.contains(Vec3::new(x, (c.min.y + c.max.y) / 2.0, c.max.z - 5.0));
        ([c.min.x, c.min.y, c.min.z, c.max.x, c.max.y, c.max.z].map(|v| (v * 1e5).round()), end(c.min.x + 5.0), end(c.max.x - 5.0))
    };
    let changed = stands(&s);
    assert!(changed.1 && !changed.2, "{changed:?}");
    let mut u = uses(&s, &setup);
    (u[0].def, u[0].piece) = (new, None);
    run(&mut s, "cam.setup.update", json!({"setup": setup, "workholding": u}));
    assert_eq!(stands(&s), changed);
}

/// A job, its library with nothing in it yet, and the vise with soft jaws in a file of their own.
fn soft_job() -> (tempfile::TempDir, Session, FixtureDef) {
    let (dir, s, mut def) = job();
    let mut lib = Session::default();
    for (name, corner) in [("Soft A", [-60, -20, 50]), ("Soft B", [-60, 50, 50])] {
        run(&mut lib, "solid.box", json!({"length": 120, "width": 20, "height": 40, "corner": corner, "operation": "new_body", "body_name": name}));
    }
    let file = dir.path().join("soft.step");
    run(&mut lib, "file.export", json!({"path": file.to_string_lossy()}));
    def.jaw_sets = vec![JawSet {
        name: "Soft".into(),
        fixed_bodies: vec!["Soft A".into()],
        moving_bodies: vec!["Soft B".into()],
        seat: None,
        grips: Default::default(),
        model: Some(ModelRef { path: "soft.step".into(), sha256: sha256_hex(&std::fs::read(&file).unwrap()) }),
        frame: None,
        replaces: vec!["Fixed".into(), "Moving".into()],
        grip_inset: None,
        pair: None,
    }];
    write(dir.path(), vec![def.clone()]);
    (dir, s, def)
}

#[test]
fn a_jaw_set_in_a_file_of_its_own_gives_only_that_file_again() {
    let (dir, mut s, def) = soft_job();
    let config = FixtureConfig { jaw_set: Some("Soft".into()), ..plain() };
    let setup = create(&mut s, &[held("v", &def, config)]);
    let plate = |p: DesignPiece| p.moving.iter().find(|c| c.moves && c.set.is_some()).unwrap().component;
    let component = plate(piece(&s, &setup));
    cut_an_end(&mut s, component, "Soft B");
    let new = saved(&ask(&mut s, dir.path(), &setup, json!({"replace": true})).unwrap());
    assert_eq!(new.model, def.model);
    let own = new.jaw_sets[0].model.clone().unwrap();
    assert!(own.path.contains("Soft") && Some(&own) != def.jaw_sets[0].model.as_ref());
    assert!((in_file(dir.path(), &own)[1].3 - (120.0 * 20.0 * 40.0 - 500.0)).abs() < 1e-3);
    // Fitted no more, it isn't saved unseen.
    let mut u: Vec<FixtureUse> = uses(&s, &setup);
    u[0].config.jaw_set = None;
    u[0].config.plain_jaws = true;
    run(&mut s, "cam.setup.update", json!({"setup": setup, "workholding": u}));
    assert!(ask(&mut s, dir.path(), &setup, json!({"name": "Mine"})).unwrap_err().contains("fit them first"));
}

#[test]
fn what_is_added_to_a_jaw_goes_off_with_it_when_a_set_takes_its_place() {
    let (dir, mut s, def) = soft_job();
    let hard = FixtureConfig { plain_jaws: true, ..open(70.0) };
    let setup = create(&mut s, &[held("v", &def, hard.clone())]);
    let moving = jaw(&s, &setup, true);
    let (_, hi) = in_design(&s, "Moving");
    run(&mut s, "component.activate", json!({"component": moving}));
    let corner = [hi[0] - 20.0, hi[1], hi[2] - 20.0];
    run(&mut s, "solid.box", json!({"length": 10, "width": 5, "height": 10, "corner": corner, "operation": "new_body", "body_name": "Stop"}));
    run(&mut s, "component.activate", json!({"component": 0}));
    // With the soft jaws on it can't be seen, so it isn't saved.
    let soft = FixtureConfig { jaw_set: Some("Soft".into()), ..plain() };
    let mut u = uses(&s, &setup);
    u[0].config = soft.clone();
    run(&mut s, "cam.setup.update", json!({"setup": setup, "workholding": u}));
    let e = ask(&mut s, dir.path(), &setup, json!({"name": "Mine"})).unwrap_err();
    assert!(e.contains("take those off first"), "{e}");
    run(&mut s, "edit.undo", json!({}));
    let new = saved(&ask(&mut s, dir.path(), &setup, json!({"name": "With a stop"})).unwrap());
    assert_eq!(new.jaw_sets[0].replaces, ["Fixed", "Moving", "Added 1"]);
    let mut there = |config: FixtureConfig| {
        let mut u = uses(&s, &setup);
        (u[0].def, u[0].piece, u[0].config) = (new.clone(), None, config);
        run(&mut s, "cam.setup.update", json!({"setup": setup, "workholding": u}));
        let solids = checked(&s, &setup, dir.path());
        assert!(solids.unchecked.is_empty(), "{:?}", solids.unchecked);
        let mut names: Vec<String> = solids.solids.iter().map(|x| x.body.clone()).collect();
        names.sort();
        names
    };
    assert_eq!(there(hard), ["Added 1", "Body", "Fixed", "Moving"]);
    assert_eq!(there(soft), ["Body", "Soft A", "Soft B"]);
}
