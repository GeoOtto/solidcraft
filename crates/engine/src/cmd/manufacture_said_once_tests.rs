use serde_json::json;

use super::*;
use crate::cmd::manufacture_toolpath::tests::{add_op, end_mill, floor_face, passes, plate, run};

#[test]
fn a_tool_with_no_holder_is_said_once_naming_its_toolpaths_and_what_was_not_checked() {
    let (mut s, setup) = plate();
    let mut second = end_mill("T2");
    second["number"] = json!(2);
    run(&mut s, "cam.tools.add", json!({"tools": [second]}));
    let floor = floor_face(&s);
    for _ in 0..3 {
        add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "pocket2d", "faces": [floor], "passes": passes(20.0, 15.0)}));
    }
    std::sync::Arc::make_mut(&mut s.doc_mut().manufacture).setups[0].operations[2].tool = "T2".into();
    let m = s.doc.manufacture.clone();
    let su = m.setup(&setup).unwrap();
    let [a, b, c] = [0, 1, 2].map(|i| su.operations[i].name.clone());
    let other = format!("{a} hits the vise");
    let mut lines = vec![
        format!("{a} is not fully checked: vise-2, the machine's spindle is not checked against the fixtures: {BARE_WHY}"),
        other.clone(),
        format!("{a}{BARE_STOCK}"),
        format!("{b}{BARE_STOCK}"),
        format!("{c}: {BARE_MADE}"),
        "the part check was stopped before every toolpath was checked".to_string(),
    ];
    tools_without_holders(&m, su, &mut lines);
    assert_eq!(lines.len(), 4, "{lines:#?}");
    assert!(lines[0].contains("against the stock or the fixtures") && lines[0].contains(&format!("in {a}, {b}.")), "{lines:#?}");
    assert_eq!(lines[1], other);
    // The other tool keeps a line of its own, where its own was.
    assert!(lines[2].contains(&format!("not checked in {c}.")) && lines[2].contains("Add its holder"), "{lines:#?}");
    assert!(lines[0].starts_with("T1 ") && lines[2].starts_with("T2 "), "{lines:#?}");
    // Nothing of it leaves the list as it is.
    let mut plain = vec![other.clone()];
    tools_without_holders(&m, su, &mut plain);
    assert_eq!(plain, [other]);
}

#[test]
fn a_machine_with_no_spindle_shape_is_one_note_for_the_stock_and_the_fixtures() {
    let why = "the Mill has no spindle shape, so its spindle is not checked";
    let mut notes = vec![format!("{why}{LOW_IN_STOCK}Pocket 1, Pocket 2"), "another".to_string(), format!("{why}{LOW_BY_FIXTURE}Face 1")];
    no_spindle_shape(&mut notes);
    assert_eq!(notes.len(), 2);
    assert!(notes[0].contains("Pocket 1, Pocket 2, and than a fixture near the tool in Face 1"), "{notes:?}");
    // One alone stays as it was.
    let mut one = vec![format!("{why}{LOW_BY_FIXTURE}Face 1")];
    no_spindle_shape(&mut one);
    assert_eq!(one, [format!("{why}{LOW_BY_FIXTURE}Face 1")]);
}
