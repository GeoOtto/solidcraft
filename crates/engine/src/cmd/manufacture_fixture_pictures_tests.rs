//! Pictures of library fixtures: drawn once and kept, and a built one with all its pieces.

use solidcraft_cam_fixture::LIBRARY_FILE;
use solidcraft_derive::json;
use solidcraft_doc::manufacture::model::{FixtureLibrary, Frame};

use super::super::manufacture_fixture_solids::tests::{folder, vise, write_vise};
use super::*;
use crate::Session;

/// The width of what a picture shows, against its height.
fn shape(png: &[u8]) -> f64 {
    let image = image::load_from_memory(png).unwrap().to_rgba8();
    let drawn: Vec<(u32, u32)> = image.enumerate_pixels().filter(|(_, _, p)| p.0[3] > 0).map(|(x, y, _)| (x, y)).collect();
    let across = |of: fn(&(u32, u32)) -> u32| drawn.iter().map(of).max().unwrap() - drawn.iter().map(of).min().unwrap();
    f64::from(across(|p| p.0)) / f64::from(across(|p| p.1))
}

#[test]
fn a_picture_is_drawn_once_and_a_spoiled_one_again() {
    let dir = folder();
    let png = b"\x89PNG and the rest".to_vec();
    let kept_in = dir.path().join("pictures");
    let draw = |key: &str, new: Option<Vec<u8>>| kept(Some(&kept_in), key, || new);
    assert_eq!(draw("a", Some(png.clone())), Some(png.clone()));
    assert_eq!(draw("a", None), Some(png.clone()), "read, not drawn");
    assert_eq!(draw("b", None), None, "another fixture is another picture");
    let files: Vec<_> = std::fs::read_dir(&kept_in).unwrap().flatten().map(|e| e.path()).collect();
    assert_eq!(files.len(), 1, "nothing half written stays: {files:?}");
    std::fs::write(&files[0], b"cut sho").unwrap();
    assert_eq!(draw("a", Some(png.clone())), Some(png), "a spoiled file is drawn again");
}

/// A list is picked from by picture: one fixture never shows another's.
#[test]
fn fixtures_of_one_model_file_each_keep_the_picture_of_their_own_bodies() {
    let dir = folder();
    let whole = vise(&write_vise(dir.path()));
    let mut less = whole.clone();
    less.parts.truncate(1);
    let kept_in = dir.path().join("pictures");
    let look =
        |def: &FixtureDef| kept(Some(&kept_in), &picture_key(def, None), || jaw_version_picture(dir.path(), def, None).ok().flatten()).unwrap();
    let (a, b) = (look(&whole), look(&less));
    assert_ne!(a, b);
    // The first one's bodies changed to the other's: drawn as it is now, not as it was kept.
    let mut changed = whole.clone();
    changed.parts = less.parts.clone();
    assert_eq!(look(&changed), b);
    assert_eq!(look(&whole), a);
}

#[test]
fn a_built_fixture_is_pictured_with_every_piece_and_not_without_one() {
    let dir = folder();
    let vise = vise(&write_vise(dir.path()));
    let mut s = Session::default();
    let block = json!({"length": 600, "width": 200, "height": 60, "corner": [-300, -100, 0], "operation": "new_body", "body_name": "Base"});
    s.execute("solid.box", &block).unwrap();
    let model = dir.path().join("riser.step");
    s.execute("file.export", &json!({"path": model.to_string_lossy()})).unwrap();
    let mut riser = vise.clone();
    riser.id = "riser".into();
    riser.name = "Riser".into();
    riser.kind = solidcraft_doc::manufacture::model::FixtureKind::Plate;
    riser.model.path = "riser.step".into();
    riser.model.sha256 = sha256_hex(&std::fs::read(&model).unwrap());
    riser.parts.truncate(1);
    riser.parts[0].bodies = vec!["Base".into()];
    (riser.slide, riser.seat) = (None, None);
    let at = |x: f64| Frame { origin: [x, 0.0, 60.0], ..Frame::IDENTITY };
    riser.stations = vec![at(-200.0), at(200.0)];
    let library = FixtureLibrary { name: "Shop".into(), fixtures: vec![riser.clone(), vise.clone()], default_fixture: None };
    std::fs::write(dir.path().join(LIBRARY_FILE), solidcraft_cam_fixture::write(&library).unwrap()).unwrap();
    let on = |n: u32| json!({"fixture": "riser", "station": n});
    let setup = json!({
        "stock": {"kind": "box", "min": [0, 0, -30], "max": [60, 50, 0]},
        "workholding": [
            {"def": vise, "config": {"on": on(1)}},
            {"def": riser, "config": {}},
            {"id": "vise-2", "def": vise, "config": {"on": on(2)}, "idle": true},
        ],
    });
    let folder = dir.path().to_string_lossy().into_owned();
    let params = json!({"folder": folder, "setup": setup, "uses": ["vise", "riser", "vise-2"], "name": "Two vises"});
    s.execute("cam.fixtures.built.save", &params).unwrap();

    let whole = built(&folder, "two-vises").expect("a picture");
    let alone = fixture(dir.path(), &riser, None).expect("the riser's picture");
    // The vises stand 90 mm over the riser's 60: the same length, and taller.
    assert!(shape(&whole) < 0.95 * shape(&alone), "{} against {}", shape(&whole), shape(&alone));
    std::fs::remove_file(dir.path().join("vise.step")).unwrap();
    assert!(built(&folder, "two-vises").is_none(), "the riser alone would look like another fixture");
    assert!(built(&folder, "nope").is_none());
}
