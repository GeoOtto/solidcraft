use super::*;

fn table() -> TableTop {
    TableTop { middle: [-381.0, -203.2, -600.0], size: [900.0, 350.0], round: false, measured: false, source: "test".into() }
}

/// A riser alone, on a machine with a table.
fn on(rows: OnMachine) -> WorkholdingFields {
    let (doc, mut f) = (Document::default(), WorkholdingFields::default());
    crate::manufacture_fixture_build::add(&doc, &mut f, &crate::manufacture_fixture_build::tests::riser());
    f.build.on_machine = rows;
    f
}

#[test]
fn the_rows_are_measured_from_the_middle_of_the_table_and_blank_ones_say_nothing() {
    let doc = Document::default();
    let rows = |x: &str, y: &str| OnMachine { x: x.into(), y: y.into(), machine: Some("m".into()), table: Some(table()), ..OnMachine::default() };
    assert_eq!(param(&doc, &on(rows("", ""))), Ok(None));
    let sent = param(&doc, &on(rows("10 mm", ""))).unwrap().unwrap();
    assert_eq!(sent, json!({"fixture": "riser", "mount": [-371.0, -203.2, -600.0]}));
    assert!(param(&doc, &on(rows("ten", ""))).is_err());
    assert_eq!(param(&doc, &WorkholdingFields::default()), Ok(None));
}

#[test]
fn an_edited_setup_sends_its_place_only_when_the_rows_the_machine_or_the_fixture_changed() {
    let doc = Document::default();
    let saved = OnMachine {
        x: "10 mm".into(),
        machine: Some("m".into()),
        table: Some(table()),
        opened: Some(("riser".into(), [-371.0, -203.2, -600.0])),
        was: Some((["10 mm".into(), String::new(), String::new()], Some("m".into()))),
        ..OnMachine::default()
    };
    assert_eq!(param(&doc, &on(saved.clone())), Ok(None));
    assert!(param(&doc, &on(OnMachine { y: "5 mm".into(), ..saved.clone() })).unwrap().is_some());
    assert!(param(&doc, &on(OnMachine { machine: Some("other".into()), ..saved.clone() })).unwrap().is_some());
    let other = OnMachine { opened: Some(("vise".into(), [0.0; 3])), ..saved.clone() };
    assert_eq!(param(&doc, &on(other)).unwrap().unwrap()["fixture"], "riser");
    // Emptied: the place is taken off.
    assert_eq!(param(&doc, &on(OnMachine { x: String::new(), ..saved })), Ok(Some(json!({ "at": null }))));
}
