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
fn the_rows_are_measured_from_the_middle_of_the_table_and_say_nothing_until_ticked() {
    let doc = Document::default();
    let rows =
        |x: &str, y: &str| OnMachine { set: true, x: x.into(), y: y.into(), machine: Some("m".into()), table: Some(table()), ..OnMachine::default() };
    assert_eq!(param(&doc, &on(OnMachine { set: false, ..rows("10 mm", "") })), Ok(None), "not ticked");
    let sent = param(&doc, &on(rows("10 mm", ""))).unwrap().unwrap();
    assert_eq!(sent, json!({"fixture": "riser", "mount": [-371.0, -203.2, -600.0]}));
    assert!(param(&doc, &on(rows("ten", ""))).is_err());
    assert_eq!(param(&doc, &WorkholdingFields::default()), Ok(None));
}

#[test]
fn an_edited_setup_sends_its_place_only_when_the_rows_the_machine_or_the_fixture_changed() {
    let doc = Document::default();
    let saved = OnMachine {
        set: true,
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
    // Emptied: the middle of the table. Not ticked any more: the place is taken off.
    assert_eq!(param(&doc, &on(OnMachine { x: String::new(), ..saved.clone() })).unwrap().unwrap()["mount"], json!([-381.0, -203.2, -600.0]));
    assert_eq!(param(&doc, &on(OnMachine { set: false, ..saved })), Ok(Some(json!({ "at": null }))));
}

#[test]
fn numbers_from_the_middle_of_a_table_are_never_read_as_machine_coordinates() {
    let was = (["10 mm".to_string(), "5 mm".to_string(), String::new()], Some("m".to_string()));
    let mut rows = OnMachine {
        set: true,
        opened: Some(("riser".into(), [-371.0, -198.2, -600.0])),
        x: "10 mm".into(),
        y: "5 mm".into(),
        machine: Some("m".into()),
        table: Some(table()),
        was: Some(was.clone()),
        ..OnMachine::default()
    };
    // Another machine with a table: the same place on it.
    rows.put_on(Some("n"), Some(TableTop { round: true, ..table() }));
    assert_eq!(rows.rows(), was.0);
    rows.put_on(Some("no-table"), None);
    assert_eq!((rows.set, rows.rows()), (false, <[String; 3]>::default()));
    rows.x = "-300 mm".into();
    rows.put_on(Some("m"), Some(table()));
    assert_eq!(rows.rows(), was.0);
    assert!(rows.set, "back on the machine it was opened with");
}

/// A place asked for starts at the middle of the table, no box blank (George, 2026-12-17), and
/// typed numbers come back with the tick.
#[test]
fn a_ticked_place_starts_at_the_middle_of_the_table() {
    let doc = Document::default();
    let mut rows = OnMachine { machine: Some("m".into()), table: Some(table()), ..OnMachine::default() };
    rows.tick(true);
    assert_eq!(rows.rows(), ["0", "0", "0"]);
    assert_eq!(param(&doc, &on(rows.clone())).unwrap().unwrap()["mount"], json!([-381.0, -203.2, -600.0]));
    rows.x = "2 in".into();
    rows.tick(false);
    rows.tick(true);
    assert_eq!(rows.x, "2 in");
}

/// Vera, 2026-12-23: 0 on a machine whose table is not known is its own zero, not a place on the
/// table. The boxes ask for their numbers, and no place is sent until all three have one.
#[test]
fn a_place_on_a_machine_without_a_known_table_is_asked_for() {
    let doc = Document::default();
    let mut rows = OnMachine { machine: Some("m".into()), ..OnMachine::default() };
    rows.tick(true);
    assert_eq!(rows.rows(), <[String; 3]>::default());
    assert_eq!(param(&doc, &on(rows.clone())), Ok(None));
    (rows.x, rows.y) = ("-300 mm".into(), "-200 mm".into());
    assert_eq!(param(&doc, &on(rows.clone())), Ok(None), "Z is still asked for");
    rows.z = "-600 mm".into();
    assert_eq!(param(&doc, &on(rows)).unwrap().unwrap()["mount"], json!([-300.0, -200.0, -600.0]));
}

/// No Fixture library section beside the fixture cards (George, 2026-12-23): where the setup
/// stands on the machine is under More on the card of the fixture on the table.
#[test]
fn the_place_on_the_machine_is_on_the_card_of_the_fixture_on_the_table() {
    let mut h = crate::scenario::Harness::new();
    let mut f = on(OnMachine { machine: Some("m".into()), table: Some(table()), ..OnMachine::default() });
    let mut words = |f: &mut WorkholdingFields, events: Vec<egui::Event>| -> Vec<(String, egui::Pos2)> {
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(420.0, 1600.0));
        let input = egui::RawInput { screen_rect: Some(screen), events, ..Default::default() };
        let mut output = h.ctx.run_ui(input, |ui| crate::manufacture_workholding::show(&mut h.app, ui, f));
        output.textures_delta.clear();
        crate::test_support::text_shapes(&output).map(|t| (t.galley.text().to_string(), t.visual_bounding_rect().center())).collect()
    };
    let has = |all: &[(String, egui::Pos2)], text: &str| all.iter().find(|(t, _)| t.eq_ignore_ascii_case(text)).map(|(_, at)| *at);
    words(&mut f, vec![]);
    let folded = words(&mut f, vec![]);
    assert_eq!(has(&folded, tr!("ui.cam.fix_library")), None, "{folded:?}");
    assert_eq!(has(&folded, tr!("ui.cam.on_machine")), None, "folded away: {folded:?}");
    let pos = has(&folded, tr!("ui.cam.fix_more")).expect("More on the card");
    let click = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
    words(&mut f, vec![egui::Event::PointerMoved(pos)]);
    words(&mut f, vec![click(true)]);
    words(&mut f, vec![click(false)]);
    let mut open = Vec::new();
    for _ in 0..30 {
        open = words(&mut f, vec![]);
    }
    assert!(has(&open, tr!("ui.cam.on_machine")).is_some(), "{open:?}");
    assert_eq!(has(&open, tr!("ui.cam.on_machine_x")), None, "no place until it is ticked: {open:?}");
    f.build.on_machine.tick(true);
    let ticked = words(&mut f, vec![]);
    assert!(has(&ticked, tr!("ui.cam.on_machine_x")).is_some(), "{ticked:?}");
}
