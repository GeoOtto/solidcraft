use solidcraft_derive::json;

use super::*;

/// A thread milling operation named `name` with a pitch in threads per inch, right hand, one start.
fn threading(name: Option<&str>, per_inch: f64, major: Option<f64>) -> Operation {
    let strategy = json!({
        "strategy": "thread_mill", "holes": ["Part::Hole"], "internal": true, "pitch": 25.4 / per_inch,
        "thread": name, "major_diameter": major,
    });
    let strategy: Strategy = serde_json::from_value(strategy).expect("a thread mill strategy");
    Operation {
        id: "o1".into(),
        name: "Thread".into(),
        tool: "t1".into(),
        preset: None,
        spindle_rpm: 6000.0,
        cutting_feed: 127.0,
        plunge_feed: 127.0,
        coolant: Default::default(),
        compensation: Default::default(),
        kind: OperationKind::ThreeAxis(strategy),
        suppressed: false,
        fixture_avoid: None,
        fixtures_ignored: Vec::new(),
        model: None,
        edits: Vec::new(),
        feeds_source: Default::default(),
        feeds_filled: Vec::new(),
        speed_up_light_cuts: true,
        pasted: None,
        both_ways: false,
        free_feed: None,
        note: String::new(),
        formulas: Vec::new(),
        auto: Vec::new(),
        same_size: None,
        imported: None,
        copy_of: None,
    }
}

/// The major diameter `op` is cut with, in inches, and what is said of its name.
fn read(op: &Operation) -> (Option<f64>, Vec<String>) {
    let (sized, notes) = sized(op);
    let major_diameter = match &sized.kind {
        OperationKind::ThreeAxis(Strategy::ThreadMill { major_diameter, .. }) => *major_diameter,
        _ => None,
    };
    let said = notes
        .iter()
        .map(|f| match &f.kind {
            FindingKind::Note { text, lengths } => solidcraft_doc::manufacture::model::note_text(text, lengths, |mm| format!("{:.4}", mm / 25.4)),
            other => panic!("{other:?}"),
        })
        .collect();
    (major_diameter.map(|mm| mm / 25.4), said)
}

/// Comparison part 5 (2026-12-22): `6-32 UNC-3B` alone was cut to a major worked out from the
/// drilled hole, .1403, and nothing was said. Its major is .138.
#[test]
fn a_threads_name_gives_its_major_diameter() {
    for (name, per_inch, major) in [
        ("6-32 UNC-3B", 32.0, 0.138),
        ("6-32 UNC", 32.0, 0.138),
        ("#6-32 UNC-3B", 32.0, 0.138),
        ("10-24 UNC-2B", 24.0, 0.19),
        ("10-32 UNF-2B", 32.0, 0.19),
        ("1/4-20 UNC-2B", 20.0, 0.25),
        ("1-8 UNC-2B", 8.0, 1.0),
        ("1/4-28 UNF-2B", 28.0, 0.25),
        ("M8x1.25-6H", 25.4 / 1.25, 8.0 / 25.4),
    ] {
        let (read, said) = read(&threading(Some(name), per_inch, None));
        assert!(read.is_some_and(|d| (d - major).abs() < 1e-6), "{name}: {read:?}");
        assert!(said.is_empty(), "{name}: {said:?}");
    }
    // No name, or a major given: nothing is changed.
    assert_eq!(read(&threading(None, 32.0, None)), (None, Vec::new()));
    let (kept, said) = read(&threading(Some("6-32 UNC-3B"), 32.0, Some(0.14 * 25.4)));
    assert!(kept.is_some_and(|d| (d - 0.14).abs() < 1e-9));
    assert_eq!(said, ["6-32 UNC-3B has a major diameter of 0.1380, and this toolpath cuts 0.1400"]);
}

#[test]
fn a_name_that_is_not_the_thread_cut_is_said() {
    // A name nobody knows gives nothing and says so, braces in it and all.
    let (major, said) = read(&threading(Some("6-32 {} special"), 32.0, None));
    assert_eq!(major, None);
    assert!(matches!(said.as_slice(), [s] if s.contains("is not a thread size Millmold knows") && !s.contains('?')), "{said:?}");
    // The right size cut at another pitch.
    let (_, said) = read(&threading(Some("1/4-20 UNC-2B"), 28.0, None));
    assert_eq!(said, ["1/4-20 UNC-2B has a pitch of 0.0500, and this toolpath cuts a pitch of 0.0357"]);
    // A left-hand name cut right-hand.
    let (_, said) = read(&threading(Some("M8x1.25-LH"), 25.4 / 1.25, None));
    assert_eq!(said, ["M8x1.25-LH is a left-hand thread, and this toolpath cuts a right-hand one"]);
}
