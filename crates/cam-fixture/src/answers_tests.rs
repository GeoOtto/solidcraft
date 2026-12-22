//! Reading the ProShop side's answers to a fixture number ask.

use super::*;

fn answer(fixture: &str, number: &str, answered: &str) -> Answer {
    Answer {
        format: FORMAT.into(),
        version: VERSION,
        fixture: fixture.into(),
        fixture_number: Some(number.into()),
        proshop: Some(format!("https://proshop.example/procnc/fixtures/{number}")),
        problem: None,
        answered: answered.into(),
    }
}

#[test]
fn the_latest_answer_of_each_fixture_is_read_and_a_bad_file_is_named() {
    let library = std::env::temp_dir().join(format!("cam-fixture-answers-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&library);
    assert_eq!(read(&library), (Vec::new(), Vec::new()), "no folder yet: no answers");
    let folder = library.join(ANSWERS_FOLDER);
    std::fs::create_dir_all(&folder).unwrap();
    let put = |name: &str, a: &Answer| std::fs::write(folder.join(name), serde_json::to_string(a).unwrap()).unwrap();
    let refused = Answer {
        fixture_number: None,
        proshop: None,
        problem: Some("fixture 99 is not in ProShop".into()),
        ..answer("plate", "", "2026-12-22T15:00:00Z")
    };
    put("a.json", &refused);
    put("b.json", &answer("plate", "48", "2026-12-22T16:00:00Z"));
    put("c.json", &answer("riser", "49", "2026-12-22T16:00:00Z"));
    put(".half.json", &answer("riser", "50", "2026-12-22T17:00:00Z"));
    std::fs::write(folder.join("d.json"), "{").unwrap();
    put("e.json", &Answer { proshop: Some("javascript:alert(1)".into()), ..answer("plate", "51", "2026-12-22T18:00:00Z") });
    put("f.json", &Answer { version: 2, ..answer("plate", "52", "2026-12-22T18:00:00Z") });
    let (answers, problems) = read(&library);
    let linked: Vec<_> = answers.iter().map(|a| (a.fixture.as_str(), a.linked().map(|(n, _)| n))).collect();
    assert_eq!(linked, vec![("plate", Some("48")), ("riser", Some("49"))]);
    assert_eq!(problems.len(), 3, "{problems:?}");
    assert_eq!(refused.linked(), None);
    std::fs::remove_dir_all(&library).unwrap();
}
