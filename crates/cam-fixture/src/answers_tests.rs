//! Reading the ProShop side's answers to a fixture number ask.

use super::*;

fn answer(fixture: &str, record: &str, number: &str, answered: &str) -> Answer {
    Answer {
        format: FORMAT.into(),
        version: VERSION,
        fixture: fixture.into(),
        record: record.into(),
        fixture_number: Some(number.into()),
        proshop: Some(format!("https://proshop.example/procnc/fixtures/{number}")),
        problem: None,
        answered: answered.into(),
    }
}

fn refused(fixture: &str, record: &str, answered: &str) -> Answer {
    let problem = Some("fixture 99 is not in ProShop".into());
    Answer { fixture_number: None, proshop: None, problem, ..answer(fixture, record, "", answered) }
}

#[test]
fn every_answer_is_read_and_a_bad_file_is_named() {
    let library = std::env::temp_dir().join(format!("cam-fixture-answers-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&library);
    assert_eq!(read(&library), (Vec::new(), Vec::new()), "no folder yet: no answers");
    let folder = library.join(ANSWERS_FOLDER);
    std::fs::create_dir_all(&folder).unwrap();
    let put = |name: &str, a: &Answer| std::fs::write(folder.join(name), serde_json::to_string(a).unwrap()).unwrap();
    let time = "2026-12-22T16:00:00Z";
    put("a.json", &refused("plate", "a.json", "2026-12-22T15:00:00Z"));
    put("b.json", &answer("plate", "b.json", "48", time));
    put(".half.json", &answer("riser", ".half.json", "50", time));
    std::fs::write(folder.join("d.json"), "{").unwrap();
    put("e.json", &Answer { proshop: Some("javascript:alert(1)".into()), ..answer("plate", "e.json", "51", time) });
    put("f.json", &Answer { version: 2, ..answer("plate", "f.json", "52", time) });
    // A time in another form doesn't sort as text; an answer under another save's name is no one's.
    put("g.json", &answer("plate", "g.json", "53", "2026-12-22T16:00:00.5Z"));
    put("h.json", &answer("plate", "b.json", "54", time));
    let (answers, problems) = read(&library);
    let numbers: Vec<_> = answers.iter().map(|a| (a.record.as_str(), a.linked().map(|(n, _)| n))).collect();
    assert_eq!(numbers, vec![("b.json", Some("48")), ("a.json", None)]);
    assert_eq!(problems.len(), 5, "{problems:?}");
    std::fs::remove_dir_all(&library).unwrap();
}

/// `plate-7` is deleted and another fixture saved as `plate-7`: the old one's number, which would
/// send the shop to the wrong fixture, is not taken (Verify Vera on #672).
#[test]
fn an_answer_is_taken_only_for_the_fixtures_own_saves() {
    let answers = [
        answer("plate-7", "old plate-7.json", "48", "2026-12-22T18:00:00Z"),
        refused("plate-7", "new plate-7.json", "2026-12-22T16:00:00Z"),
        answer("plate-7", "newer plate-7.json", "60", "2026-12-22T17:00:00Z"),
        refused("plate-7", "newest plate-7.json", "2026-12-22T19:00:00Z"),
    ];
    let number = |records: &[&str]| {
        let records: Vec<String> = records.iter().map(|r| (*r).to_string()).collect();
        latest_for(&answers, "plate-7", &records).map(|a| a.linked().map(|(n, _)| n))
    };
    assert_eq!(number(&["just saved plate-7.json"]), None, "the old fixture's answer is not this one's");
    assert_eq!(number(&["new plate-7.json"]), Some(None), "only its problem");
    assert_eq!(number(&["new plate-7.json", "newer plate-7.json"]), Some(Some("60")));
    // A later problem doesn't take the number away.
    assert_eq!(number(&["newer plate-7.json", "newest plate-7.json"]), Some(Some("60")));
    assert_eq!(latest_for(&answers, "riser", &["old plate-7.json".into()]), None);
}
