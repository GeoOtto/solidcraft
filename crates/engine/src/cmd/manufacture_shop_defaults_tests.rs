//! The shop defaults file through its commands: the built-ins with no file, a save read back,
//! another PC's save never overwritten, bad values refused and named.

use solidcraft_derive::json;

use crate::Session;

fn folder() -> tempfile::TempDir {
    tempfile::Builder::new().prefix("solidcraft-shop-defaults-").tempdir_in(solidcraft_io::vfs::temp_dir()).unwrap_or_else(|e| panic!("{e}"))
}

#[test]
fn no_file_gives_the_built_ins_and_a_save_reads_back() {
    let dir = folder();
    let path = dir.path().to_string_lossy().into_owned();
    let mut s = Session::default();
    let none = s.execute("cam.shop_defaults", &json!({"folder": path})).unwrap();
    assert_eq!(none["found"], false);
    assert_eq!(none["sha256"], json!(null));
    assert_eq!(none["defaults"]["clearance_above"], json!(0.4 * 25.4));
    let mut d = none["defaults"].clone();
    d["clearance_above"] = json!(25.4);
    let saved = s.execute("cam.shop_defaults.save", &json!({"folder": path, "defaults": d, "base": null})).unwrap();
    let back = s.execute("cam.shop_defaults", &json!({"folder": path})).unwrap();
    assert_eq!((back["found"].clone(), back["defaults"].clone(), back["sha256"].clone()), (json!(true), d, saved["sha256"].clone()));
    assert_eq!(back["bad"], json!([]));
}

#[test]
fn another_pcs_save_is_never_overwritten() {
    let dir = folder();
    let path = dir.path().to_string_lossy().into_owned();
    let mut s = Session::default();
    let first = s.execute("cam.shop_defaults", &json!({"folder": path})).unwrap();
    let d = first["defaults"].clone();
    s.execute("cam.shop_defaults.save", &json!({"folder": path, "defaults": d, "base": null})).unwrap();
    // A second save still based on "no file" is refused, and so is one on a stale hash.
    let e = s.execute("cam.shop_defaults.save", &json!({"folder": path, "defaults": d, "base": null})).unwrap_err().to_string();
    assert!(e.contains("changed by someone else"), "{e}");
    let e = s.execute("cam.shop_defaults.save", &json!({"folder": path, "defaults": d, "base": "00"})).unwrap_err().to_string();
    assert!(e.contains("changed by someone else"), "{e}");
}

#[test]
fn bad_values_are_refused_on_save_and_named_on_read() {
    let dir = folder();
    let path = dir.path().to_string_lossy().into_owned();
    let mut s = Session::default();
    let mut d = s.execute("cam.shop_defaults", &json!({"folder": path})).unwrap()["defaults"].clone();
    d["clearance_above"] = json!(0.0);
    let e = s.execute("cam.shop_defaults.save", &json!({"folder": path, "defaults": d, "base": null})).unwrap_err().to_string();
    assert!(e.contains("clearance_above"), "{e}");
    assert!(!dir.path().join("shop-defaults.json").exists(), "nothing written");
    std::fs::write(dir.path().join("shop-defaults.json"), r#"{"format": "solidcraft-shop-defaults/1", "clearance_above": 0}"#).unwrap();
    let r = s.execute("cam.shop_defaults", &json!({"folder": path})).unwrap();
    assert_eq!(r["defaults"]["clearance_above"], json!(0.4 * 25.4));
    assert_eq!(r["bad"][0]["field"], json!("clearance_above"));
    assert!(s.execute("cam.shop_defaults", &json!({"folder": ""})).is_err());
    // A broken file reads as the built-ins, named, with its hash, so a save can replace it.
    for broken in ["[]", "not json {", r#"{"format": "something-else/1"}"#] {
        std::fs::write(dir.path().join("shop-defaults.json"), broken).unwrap();
        let r = s.execute("cam.shop_defaults", &json!({"folder": path})).unwrap();
        assert_eq!(r["bad"][0]["field"], json!("file"), "{broken}");
        assert_eq!(r["defaults"]["clearance_above"], json!(0.4 * 25.4));
        assert_eq!(r["newer"], json!(false));
        let base = r["sha256"].clone();
        assert!(base.is_string());
        s.execute("cam.shop_defaults.save", &json!({"folder": path, "defaults": r["defaults"], "base": base})).unwrap();
        let again = s.execute("cam.shop_defaults", &json!({"folder": path})).unwrap();
        assert_eq!(again["bad"], json!([]), "{broken}");
    }
}

/// A save keeps what a later build added to the file (Verify Vera, #459): another PC on this
/// build saving the shop's file never drops the newer values for everyone.
#[test]
fn a_save_keeps_the_values_a_later_build_added() {
    let dir = folder();
    let path = dir.path().to_string_lossy().into_owned();
    let file = dir.path().join("shop-defaults.json");
    std::fs::write(&file, r#"{"format": "solidcraft-shop-defaults/1", "clearance_above": 30.0, "retract_above": 5.0, "added_later": 7.5}"#).unwrap();
    let mut s = Session::default();
    let read = s.execute("cam.shop_defaults", &json!({"folder": path})).unwrap();
    assert_eq!(read["bad"], json!([]), "an unknown value is not bad");
    let mut d = read["defaults"].clone();
    d["clearance_above"] = json!(20.0);
    s.execute("cam.shop_defaults.save", &json!({"folder": path, "defaults": d, "base": read["sha256"]})).unwrap();
    let text: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    assert_eq!(text["added_later"], json!(7.5));
    assert_eq!(text["clearance_above"], json!(20.0));
}
