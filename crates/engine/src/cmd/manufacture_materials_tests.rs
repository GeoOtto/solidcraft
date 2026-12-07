//! The shop's materials for a setup's Material row: listed by name, a damaged one named and left
//! out, a folder with no file is "not found", and a bad folder is refused.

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
    assert_eq!(none, json!({"found": false, "materials": [], "problems": []}));
    std::fs::write(dir.path().join(super::MATERIALS_FILE), FILE).unwrap();
    let r = s.execute("cam.materials", &json!({"folder": path})).unwrap();
    assert_eq!(r["found"], true);
    let names: Vec<&str> = r["materials"].as_array().unwrap().iter().filter_map(|m| m["name"].as_str()).collect();
    assert_eq!(names, ["4140 prehard", "6061 Aluminum"]);
    assert_eq!(r["materials"][1]["aliases"], json!(["6061-T6"]));
    assert_eq!(r["problems"].as_array().map(Vec::len), Some(1), "{r}");
    assert!(s.execute("cam.materials", &json!({"folder": ""})).is_err());
    assert!(s.execute("cam.materials", &json!({"folder": dir.path().join("nope").to_string_lossy()})).is_err());
}
