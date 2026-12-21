//! The record a fixture saved from a design leaves for the ProShop side, and the link it keeps.

use super::*;

const FX42: &str = "https://millmold.adionsystems.com/procnc/fixtures/42";
const FX30: &str = "https://millmold.adionsystems.com/procnc/fixtures/30";

fn def(proshop: Option<&str>) -> FixtureDef {
    let mut d = crate::tests::plate();
    d.proshop = proshop.map(str::to_string);
    d
}

fn record() -> FixtureSaved {
    FixtureSaved::new(
        &def(None),
        Some(FX42.into()),
        "models/plate 20261221T140509Z.step".into(),
        "ab".repeat(32),
        true,
        "2026-12-21T14:05:09Z".into(),
    )
}

/// A folder of its own under the system's temporary folder, removed by the caller.
fn scratch(name: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    let dir = std::env::temp_dir().join(format!("cam-fixture-saved-{name}-{}-{nanos}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn a_given_link_wins_then_the_replaced_entrys_then_the_one_it_came_from() {
    let (old, from) = (def(Some(FX42)), def(Some(FX30)));
    assert_eq!(proshop_for_save(Some(FX30), Some(&old), None), Ok(Some(FX30.into())));
    assert_eq!(proshop_for_save(None, Some(&old), Some(&from)), Ok(Some(FX42.into())));
    assert_eq!(proshop_for_save(Some("  "), None, Some(&from)), Ok(Some(FX30.into())));
    // Nothing anywhere: no link, which the caller says.
    assert_eq!(proshop_for_save(None, Some(&def(None)), None), Ok(None));
    // A bad link given is refused, never kept; a bad stored one is passed over.
    assert!(proshop_for_save(Some("http://millmold.adionsystems.com/procnc/fixtures/42"), None, None).is_err());
    assert_eq!(proshop_for_save(None, Some(&def(Some("ftp://x"))), Some(&from)), Ok(Some(FX30.into())));
}

#[test]
fn a_record_is_written_whole_into_the_pending_folder_and_reads_back() {
    let dir = scratch("write");
    let r = record();
    let path = write(&dir, &r).unwrap();
    assert_eq!(path, dir.join(PENDING_FOLDER).join("2026-12-21T140509Z plate.json"));
    let back: FixtureSaved = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(back, r);
    let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!((v["format"].as_str(), v["version"].as_u64()), (Some(FORMAT), Some(1)));
    // Never over another record, and no temporary file is left.
    assert!(write(&dir, &r).is_err());
    let names: Vec<_> = std::fs::read_dir(dir.join(PENDING_FOLDER)).unwrap().filter_map(|e| e.ok()).map(|e| e.file_name()).collect();
    assert_eq!(names.len(), 1, "{names:?}");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_bad_record_is_refused_before_anything_is_written() {
    let dir = scratch("bad");
    let bad = [
        FixtureSaved { model: "../outside.step".into(), ..record() },
        FixtureSaved { model: "/abs.step".into(), ..record() },
        FixtureSaved { model: "C:\\models\\x.step".into(), ..record() },
        FixtureSaved { model: "models//x.step".into(), ..record() },
        FixtureSaved { sha256: "zz".repeat(32), ..record() },
        FixtureSaved { proshop: Some("javascript:alert(1)".into()), ..record() },
        FixtureSaved { name: "two\nlines".into(), ..record() },
        FixtureSaved { fixture: String::new(), ..record() },
        FixtureSaved { version: 2, ..record() },
    ];
    for r in bad {
        assert!(r.problem().is_some(), "{r:?}");
        assert!(write(&dir, &r).is_err(), "{r:?}");
    }
    assert!(!dir.join(PENDING_FOLDER).exists());
    // No link at all is a record the ProShop side can still list.
    assert_eq!(FixtureSaved { proshop: None, ..record() }.problem(), None);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_file_name_is_safe_whatever_the_fixture_id() {
    let r = FixtureSaved { fixture: "FX 30/../a:b".into(), ..record() };
    assert_eq!(file_name(&r), "2026-12-21T140509Z FX_30____a_b.json");
}
