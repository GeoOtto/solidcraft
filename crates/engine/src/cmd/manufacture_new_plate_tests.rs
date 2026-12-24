//! The new fixture plate: the shop's stud holes where they belong, in the library and pickable.

use serde_json::Value;
use solidcraft_math::prelude::*;
use solidcraft_cam_fixture::LIBRARY_FILE;
use solidcraft_derive::json;
use solidcraft_doc::manufacture::model::FixtureDef;

use super::*;

const IN: f64 = 25.4;

/// The volume of a hole of `(diameter, depth)`, mm³.
fn hole((d, depth): (f64, f64)) -> f64 {
    std::f64::consts::PI / 4.0 * d * d * depth
}

#[test]
fn the_plate_has_the_shops_stud_holes_in_its_bottom() {
    let (l, w, t) = (8.0 * IN, 6.0 * IN, 1.5 * IN);
    let body = plate(l, w, t, 2, 2).unwrap();
    let bounds = body.exact_bounds().unwrap();
    assert!((bounds.max - Vec3::new(l / 2.0, w / 2.0, t)).len() < 1e-6 && (bounds.min - Vec3::new(-l / 2.0, -w / 2.0, 0.0)).len() < 1e-6);
    // Each hole: the counterbore, and the thread's hole past it.
    let each = hole(COLLAR) + hole((THREAD.0, THREAD.1 - COLLAR.1));
    let cut = l * w * t - body.volume_at(0.0).unwrap();
    assert!((cut - 4.0 * each).abs() < 1e-3, "{cut} against {}", 4.0 * each);
    // On the 3.780 in square: nothing of the plate in the middle of a counterbore there.
    for at in [Vec3::new(48.0, 48.0, 3.0), Vec3::new(-48.0, 48.0, 3.0), Vec3::new(48.0, -48.0, 3.0), Vec3::new(-48.0, -48.0, 3.0)] {
        let probe = solidcraft_kernel::box_solid(at - Vec3::new(1.0, 1.0, 1.0), at + Vec3::new(1.0, 1.0, 1.0)).unwrap();
        assert!(solidcraft_kernel::boolean(&body, &probe, BoolOp::Intersect).unwrap().is_none(), "a stud hole at {at:?}");
    }
}

#[test]
fn a_plate_thinner_than_the_stud_holes_has_them_right_through() {
    let body = plate(8.0 * IN, 8.0 * IN, 0.5 * IN, 2, 2).unwrap();
    let each = hole(COLLAR) + hole((THREAD.0, 0.5 * IN - COLLAR.1));
    let cut = 8.0 * IN * 8.0 * IN * 0.5 * IN - body.volume_at(0.0).unwrap();
    assert!((cut - 4.0 * each).abs() < 1e-3);
}

#[test]
fn a_plate_goes_on_a_joint_point_by_the_middle_of_four_studs() {
    let at = |a, b| mounts(a, b).iter().map(|m| (m.origin[0], m.origin[1])).collect::<Vec<_>>();
    assert_eq!(at(2, 2), [(0.0, 0.0)]);
    assert_eq!(at(4, 2), [(0.0, 0.0), (-96.0, 0.0), (96.0, 0.0)]);
    // Three along: no four studs are round the plate's middle.
    assert_eq!(at(3, 2), [(-48.0, 0.0), (48.0, 0.0)]);
    // Every mount is the middle of four of the plate's own studs.
    for (a, b) in [(2, 2), (3, 2), (4, 3), (5, 5)] {
        let holes = studs(a, b);
        for m in mounts(a, b) {
            for (x, y) in [(48.0, 48.0), (-48.0, 48.0), (48.0, -48.0), (-48.0, -48.0)] {
                let want = Vec3::new(m.origin[0] + x, m.origin[1] + y, 0.0);
                assert!(holes.iter().any(|h| (*h - want).len() < 1e-9), "{a} x {b}: no stud at {want:?}");
            }
        }
    }
}

#[test]
fn a_new_plate_is_in_the_library_under_its_own_name_and_one_it_can_not_hold_is_refused() {
    let dir = tempfile::Builder::new().prefix("solidcraft-plate-").tempdir_in(solidcraft_io::vfs::temp_dir()).unwrap();
    let folder = dir.path().to_string_lossy().into_owned();
    let mut s = Session::default();
    let params =
        |name: &str, length: f64| json!({"folder": folder.as_str(), "name": name, "length": length, "width": 6.0 * IN, "thickness": 1.5 * IN});
    let said = |s: &mut Session, p: Value| s.execute("cam.fixtures.new_plate", &p).map_or_else(|e| e.to_string(), |v| panic!("went through: {v}"));

    let made = s.execute("cam.fixtures.new_plate", &params("Bronze ring plate", 8.0 * IN)).unwrap();
    let def: FixtureDef = serde_json::from_value(made["fixture"].clone()).unwrap();
    assert_eq!((def.id.as_str(), def.model.path.as_str()), ("bronze-ring-plate", "plates/Bronze ring plate.step"));
    let library = solidcraft_cam_fixture::read(&std::fs::read(dir.path().join(LIBRARY_FILE)).unwrap()).unwrap().library;
    assert_eq!(library.fixtures, std::slice::from_ref(&def));
    // The file reads back as the one body the entry names, as big as asked.
    let (read, sha) = super::super::manufacture_fixture_edit::model(dir.path(), &def.model.path).unwrap();
    assert_eq!((sha.as_str(), read.bodies.len(), read.bodies[0].name.as_str()), (def.model.sha256.as_str(), 1, BODY));
    let size = read.bodies[0].body.exact_bounds().unwrap();
    assert!((size.max.x - size.min.x - 8.0 * IN).abs() < 1e-6 && (size.max.z - 1.5 * IN).abs() < 1e-6 && size.min.z.abs() < 1e-6);

    assert!(said(&mut s, params("bronze ring PLATE", 8.0 * IN)).contains("already has"), "the name is taken");
    assert!(said(&mut s, params("Small", 4.0 * IN)).contains("don't fit in the length"));
    assert!(said(&mut s, params(" ", 8.0 * IN)).contains("name"));
    assert!(!dir.path().join("plates/Small.step").exists(), "a refused plate leaves no file");
}

#[test]
fn hostile_sizes_are_refused_in_words() {
    for (l, w, t, a, b) in [
        (f64::NAN, 200.0, 30.0, 2, 2),
        (200.0, -1.0, 30.0, 2, 2),
        (1e300, 200.0, 30.0, 2, 2),
        (200.0, 200.0, 5.0, 2, 2),
        (200.0, 200.0, 30.0, 0, 2),
        (200.0, 200.0, 30.0, 2, u32::MAX),
    ] {
        assert!(plate(l, w, t, a, b).is_err(), "{l} {w} {t} {a} {b}");
    }
}

/// A plate made for one design writes nothing to the library until it is saved there (George,
/// 2026-12-24: "Only when I save it to the library").
#[test]
fn a_plate_for_one_design_is_in_the_library_only_once_it_is_saved_there() {
    let dir = tempfile::Builder::new().prefix("solidcraft-plate-").tempdir_in(solidcraft_io::vfs::temp_dir()).unwrap();
    let folder = dir.path().to_string_lossy().into_owned();
    let mut s = Session::default();
    let sizes = |name: &str| json!({"folder": folder.as_str(), "name": name, "length": 8.0 * IN, "width": 6.0 * IN, "thickness": 1.5 * IN, "in_design": true});
    let made = s.execute("cam.fixtures.new_plate", &sizes("Ring plate")).unwrap();
    let def: FixtureDef = serde_json::from_value(made["fixture"].clone()).unwrap();
    assert!(only_in_design(&def));
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0, "nothing in the folder");
    // It reads from its sizes alone, as the same body the library's would be.
    let read = made_from(&def.model).unwrap().unwrap();
    let whole = plate(8.0 * IN, 6.0 * IN, 1.5 * IN, 2, 2).unwrap().volume_at(0.0).unwrap();
    assert_eq!((read.bodies.len(), read.bodies[0].name.as_str()), (1, BODY));
    assert!((read.bodies[0].body.volume_at(0.0).unwrap() - whole).abs() < 1e-3);

    // It has no file to look for in the library's folder, and its sizes are its name.
    let its = |def: &FixtureDef| json!([{"id": "p", "def": def, "config": {"name": ""}, "at": {"origin": [0, 0, 0], "x_axis": [1, 0, 0], "z_axis": [0, 0, 1]}}]);
    let u: Vec<solidcraft_doc::manufacture::model::FixtureUse> = serde_json::from_value(its(&def)).unwrap();
    assert_eq!(super::super::manufacture_fixture_files::model_paths(&u[0]).count(), 0);
    let longer = s.execute("cam.fixtures.new_plate", &json!({"folder": folder, "name": "Ring plate", "length": 9.0 * IN, "width": 6.0 * IN, "thickness": 1.5 * IN, "in_design": true})).unwrap();
    let longer: Vec<solidcraft_doc::manufacture::model::FixtureUse> = serde_json::from_value(its(&serde_json::from_value(longer["fixture"].clone()).unwrap())).unwrap();
    let key = super::super::manufacture_fixture_piece::uses_text;
    assert_ne!(key(&u), key(&longer), "another size puts a toolpath out of date");

    let kept = s.execute("cam.fixtures.plate_to_library", &json!({"folder": folder, "fixture": def})).unwrap();
    let kept: FixtureDef = serde_json::from_value(kept["fixture"].clone()).unwrap();
    assert!(!only_in_design(&kept) && dir.path().join(&kept.model.path).is_file());
    let library = || solidcraft_cam_fixture::read(&std::fs::read(dir.path().join(LIBRARY_FILE)).unwrap()).unwrap().library.fixtures;
    assert_eq!(library(), std::slice::from_ref(&kept));
    // A second of the same name is numbered.
    let again = s.execute("cam.fixtures.plate_to_library", &json!({"folder": folder, "fixture": def})).unwrap();
    assert_eq!(again["fixture"]["name"], "Ring plate (2)");
    assert_eq!(library().len(), 2);
    // The library's own is no plate of a design's.
    assert!(s.execute("cam.fixtures.plate_to_library", &json!({"folder": folder, "fixture": kept})).is_err());
}

#[test]
fn a_model_path_that_is_no_plates_sizes_is_refused_in_words() {
    for sizes in ["", "x", "1x2 2x2.step", "NaNx200x30 2x2.step", "200x200x30 2x99999.step", "200x200x30 2.step"] {
        let path = format!("new-plate/{sizes}");
        let model = ModelRef { path: path.clone(), sha256: String::new() };
        assert!(made_from(&model).unwrap().is_err(), "{path}");
    }
    assert!(made_from(&ModelRef { path: "plates/a.step".into(), sha256: String::new() }).is_none());
}
