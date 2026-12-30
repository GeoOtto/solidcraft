use serde_json::{Value, json};

use super::super::manufacture_output::tests::{face, scratch, session_with_setup};
use super::*;

/// The letter for toolpaths of these kinds; one that is `null` is a suppressed 2D Adaptive.
fn letter(kinds: &[Value]) -> char {
    let (s, setup, _) = session_with_setup("OP50");
    let one = s.doc.manufacture.setup(&setup).unwrap().operations[0].clone();
    let ops: Vec<Operation> = kinds
        .iter()
        .map(|kind| Operation {
            kind: serde_json::from_value(if kind.is_null() { rough() } else { kind.clone() }).unwrap(),
            suppressed: kind.is_null(),
            ..one.clone()
        })
        .collect();
    try_letter(&ops)
}

fn rough() -> Value {
    json!({"kind": "three_axis", "strategy": "adaptive2d", "faces": [], "passes": face()["passes"], "optimal_load": 2.0})
}

fn contour(left: f64) -> Value {
    let mut passes = face()["passes"].clone();
    passes["radial_stock_to_leave"] = json!(left);
    json!({"kind": "three_axis", "strategy": "contour2d", "edges": [], "passes": passes, "side": "outside"})
}

#[test]
fn a_try_takes_the_letter_of_what_its_toolpaths_do() {
    let drill = json!({"kind": "three_axis", "strategy": "drill", "holes": [], "cycle": {"cycle": "drill", "dwell_s": 0.0}});
    assert_eq!(letter(&[rough()]), 'R');
    assert_eq!(letter(&[face(), rough()]), 'R', "it is faced first");
    assert_eq!((letter(&[contour(0.0)]), letter(&[contour(0.25)])), ('F', 'S'));
    assert_eq!(letter(&[drill.clone(), drill.clone()]), 'D');
    assert_eq!(letter(&[rough(), contour(0.0)]), 'T');
    assert_eq!(letter(&[Value::Null, drill]), 'D', "a suppressed one is not in it");
    assert_eq!((letter(&[face()]), letter(&[])), ('T', 'T'));
}

#[test]
fn the_next_name_goes_by_what_is_in_the_folder_and_its_archive() {
    let (mut s, setup, _) = session_with_setup("OP50");
    let part = scratch("next-name").join("700001");
    let (op50, archive) = (part.join("G-Code").join("OP50"), part.join("G-Code").join("Archive G-code"));
    let next = |s: &Session, letter| next_name(s, &setup, letter, &InFolder::read(&op50).unwrap());
    // With no part number a try is still told by its number; a typed name is the program's only.
    assert_eq!((next(&s, None), next(&s, Some('R')).as_deref()), (None, Some("OP50R1")));
    let typed = s.execute("cam.program.create", &json!({"setup": setup, "name": "PLATE"})).unwrap()["program"].clone();
    assert_eq!((next(&s, None).as_deref(), next(&s, Some('R')).as_deref()), (Some("PLATE"), Some("OP50R1")));
    s.execute("cam.program.delete", &json!({"program": typed})).unwrap();
    let sheet_folder = part.join("G-Code").to_string_lossy().into_owned();
    s.execute("cam.job.set", &json!({"op": 50, "sheet_folder": sheet_folder})).unwrap();
    assert_eq!((next(&s, None).as_deref(), next(&s, Some('R')).as_deref()), (Some("700001_OP50"), Some("700001_OP50R1")), "no folder yet");
    std::fs::create_dir_all(&op50).unwrap();
    std::fs::create_dir_all(&archive).unwrap();
    std::fs::write(op50.join("700001_OP50R1.nc"), "%").unwrap();
    std::fs::write(archive.join("OP50 700001_OP50D4 (replaced 2026-12-20 1015).nc"), "%").unwrap();
    assert_eq!(next(&s, Some('R')).as_deref(), Some("700001_OP50R2"));
    assert_eq!(next(&s, Some('D')).as_deref(), Some("700001_OP50D5"), "a number is never used twice");
    assert_eq!(next(&s, None).as_deref(), Some("700001_OP50"));
    let _ = std::fs::remove_dir_all(part.parent().unwrap());
}
