//! The shop's materials for a setup's Material row: listed by name, a damaged one named and left
//! out, the common materials after them (alone with no file or no folder), and a bad folder refused.

use solidcraft_derive::json;

use crate::Session;

const FILE: &str = r#"{
  "format": "solidcraft-materials/1",
  "materials": [
    {"id": "al-6061", "name": "6061 Aluminum", "group": "Aluminum", "aliases": ["6061-T6"], "cutting": []},
    {"id": "4140ph", "name": "4140 prehard", "aliases": ["4140 PH"], "cutting": []},
    {"id": "4140ph", "name": "Twice", "cutting": []}
  ]
}"#;

fn folder() -> tempfile::TempDir {
    tempfile::Builder::new().prefix("solidcraft-materials-").tempdir_in(solidcraft_io::vfs::temp_dir()).unwrap_or_else(|e| panic!("{e}"))
}

#[test]
fn the_materials_file_is_listed_by_name_with_its_problems() {
    let dir = folder();
    let path = dir.path().to_string_lossy().into_owned();
    let mut s = Session::default();
    let none = s.execute("cam.materials", &json!({"folder": path})).unwrap();
    assert_eq!((&none["found"], &none["problems"]), (&json!(false), &json!([])));
    let common = none["materials"].as_array().unwrap().len();
    assert!(common > 20, "the common materials need no file");
    assert_eq!(s.execute("cam.materials", &json!({})).unwrap(), none, "nor a folder");
    std::fs::write(dir.path().join(super::MATERIALS_FILE), FILE).unwrap();
    let r = s.execute("cam.materials", &json!({"folder": path})).unwrap();
    assert_eq!(r["found"], true);
    let names: Vec<&str> = r["materials"].as_array().unwrap().iter().filter_map(|m| m["name"].as_str()).collect();
    assert_eq!(names[..2], ["4140 prehard", "6061 Aluminum"], "the shop's own first");
    // Its two take the places of the built-in ones they name.
    assert_eq!(names.len(), common);
    assert_eq!(names.iter().filter(|n| n.contains("6061")).count(), 1);
    assert_eq!(r["materials"][1]["aliases"], json!(["6061-T6"]));
    assert_eq!(r["problems"].as_array().map(Vec::len), Some(1), "{r}");
    assert!(s.execute("cam.materials", &json!({"folder": dir.path().join("nope").to_string_lossy()})).is_err());
}
