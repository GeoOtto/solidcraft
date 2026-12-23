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

fn kept(link: Option<&str>) -> Result<SaveLink, String> {
    Ok(SaveLink { link: link.map(str::to_string), notes: Vec::new() })
}

#[test]
fn a_given_link_wins_then_the_replaced_entrys_then_the_one_it_came_from() {
    let (old, from) = (def(Some(FX42)), def(Some(FX30)));
    assert_eq!(proshop_for_save(Some(FX30), Some(&old), None), kept(Some(FX30)));
    assert_eq!(proshop_for_save(None, Some(&old), Some(&from)), kept(Some(FX42)));
    assert_eq!(proshop_for_save(Some("  "), None, Some(&from)), kept(Some(FX30)));
    // Nothing anywhere: no link, which the caller says.
    assert_eq!(proshop_for_save(None, Some(&def(None)), None), kept(None));
    // A bad link given is refused, never kept.
    assert!(proshop_for_save(Some("http://millmold.adionsystems.com/procnc/fixtures/42"), None, None).is_err());
}

#[test]
fn a_stored_link_passed_over_is_named() {
    let bad = FixtureDef { name: "FX 30".into(), ..def(Some("http://millmold.adionsystems.com/procnc/fixtures/30")) };
    let note = "FX 30's ProShop link is not an https:// link, so it was not kept".to_string();
    // Passed over for the next one, and said.
    let got = proshop_for_save(None, Some(&bad), Some(&def(Some(FX42)))).unwrap();
    assert_eq!(got, SaveLink { link: Some(FX42.into()), notes: vec![note.clone()] });
    // Nothing else: no link, and said, once.
    let got = proshop_for_save(None, Some(&bad), Some(&bad)).unwrap();
    assert_eq!(got, SaveLink { link: None, notes: vec![note] });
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
    let names: Vec<_> = std::fs::read_dir(dir.join(PENDING_FOLDER)).unwrap().filter_map(|e| e.ok()).map(|e| e.file_name()).collect();
    assert_eq!(names.len(), 1, "no temporary file is left: {names:?}");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn two_saves_of_one_fixture_in_the_same_second_both_leave_a_record() {
    let dir = scratch("same");
    let (a, b) = (record(), FixtureSaved { sha256: "cd".repeat(32), ..record() });
    let first = write(&dir, &a).unwrap();
    let second = write(&dir, &b).unwrap();
    assert_eq!(second, dir.join(PENDING_FOLDER).join("2026-12-21T140509Z plate 2.json"));
    // Neither is written over the other.
    let read = |p: &Path| serde_json::from_str::<FixtureSaved>(&std::fs::read_to_string(p).unwrap()).unwrap();
    assert_eq!((read(&first), read(&second)), (a.clone(), b));
    assert_eq!(write(&dir, &a).unwrap(), dir.join(PENDING_FOLDER).join("2026-12-21T140509Z plate 3.json"));
    let count = std::fs::read_dir(dir.join(PENDING_FOLDER)).unwrap().count();
    assert_eq!(count, 3, "no temporary file is left");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn every_name_up_to_the_cap_taken_is_an_error_and_leaves_no_temporary_file() {
    let dir = scratch("cap");
    let r = record();
    let folder = dir.join(PENDING_FOLDER);
    std::fs::create_dir_all(&folder).unwrap();
    for n in 1..=MAX_SAME_NAME {
        std::fs::write(folder.join(numbered_name(&r, n)), "x").unwrap();
    }
    assert!(write(&dir, &r).is_err());
    assert_eq!(std::fs::read_dir(&folder).unwrap().count(), MAX_SAME_NAME as usize);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn temporary_names_never_repeat() {
    let dir = Path::new("lib");
    assert_ne!(temp_in(dir, "a.json"), temp_in(dir, "a.json"));
    assert!(temp_in(dir, "a.json").file_name().unwrap().to_string_lossy().starts_with(".a.json."));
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
        FixtureSaved { sha256: "AB".repeat(32), ..record() },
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

#[test]
fn a_save_can_ask_for_a_new_number_or_name_one_and_lists_its_pieces() {
    let piece = Piece { fixture: "riser".into(), name: "Riser".into(), proshop: Some(FX30.into()), count: 2 };
    let ask = FixtureSaved {
        proshop: None,
        built: true,
        number: Some(new_record("plate", FIRST, " Two vises on a riser ")),
        pieces: vec![piece.clone()],
        ..record()
    };
    let ask = FixtureSaved { fixture: "plate".into(), ..ask };
    assert_eq!(ask.problem(), None);
    assert_eq!(ask.number, Some(NumberAsk::NewRecord { description: "Two vises on a riser [millmold plate 2026-12-22T14:05:09Z]".into() }));
    let json = serde_json::to_value(&ask).unwrap();
    assert_eq!(json["number"], serde_json::json!({"ask": "new_record", "description": "Two vises on a riser [millmold plate 2026-12-22T14:05:09Z]"}));
    assert_eq!(json["pieces"][0]["count"], 2);
    assert_eq!(serde_json::from_value::<FixtureSaved>(json).unwrap(), ask);
    // However long the words, the id it is found again by stays.
    let long = FixtureSaved { number: Some(new_record("plate", FIRST, &"x".repeat(2000))), ..ask.clone() };
    assert_eq!(long.problem(), None);
    let typed = FixtureSaved { number: Some(NumberAsk::Existing { fixture_number: "48".into() }), ..ask.clone() };
    assert_eq!(typed.problem(), None);
    for bad in [
        FixtureSaved { proshop: Some(FX42.into()), ..ask.clone() },
        FixtureSaved { number: Some(NumberAsk::NewRecord { description: "no id".into() }), ..ask.clone() },
        // The id alone is not enough: another fixture may be saved under it later.
        FixtureSaved { number: Some(NumberAsk::NewRecord { description: "Riser [millmold plate]".into() }), ..ask.clone() },
        FixtureSaved { number: Some(new_record("plate-7", FIRST, "Riser")), ..ask.clone() },
        FixtureSaved { number: Some(new_record("plate", "yesterday", "Riser")), ..ask.clone() },
        FixtureSaved { number: Some(NumberAsk::Existing { fixture_number: String::new() }), ..ask.clone() },
        FixtureSaved { pieces: vec![Piece { count: 0, ..piece.clone() }], ..ask.clone() },
        FixtureSaved { pieces: vec![Piece { proshop: Some("ftp://x".into()), ..piece }], ..ask.clone() },
    ] {
        assert!(bad.problem().is_some(), "{bad:?}");
    }
    // A plain save writes none of it, so a reader of the first records sees what it knew.
    let plain = serde_json::to_value(record()).unwrap();
    assert!(plain.get("number").is_none() && plain.get("built").is_none() && plain.get("pieces").is_none());
}

/// The save that first asked for a number.
const FIRST: &str = "2026-12-22T14:05:09Z";

#[test]
fn only_one_form_of_time_is_a_time() {
    assert!(is_time(FIRST));
    for bad in [
        "2026-12-22T14:05:09.5Z",
        "2026-12-22T14:05:09+00:00",
        "2026-12-22 14:05:09Z",
        "2026-13-22T14:05:09Z",
        "2026-12-22T24:05:09Z",
        "+026-12-22T14:05:09Z",
        "2026-12-2éT14:05:0Z",
        "",
    ] {
        assert!(!is_time(bad), "{bad}");
    }
}
