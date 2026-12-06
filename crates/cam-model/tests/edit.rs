//! How an operation's hand edits are written and read.

use solidcraft_cam_model::{
    Boundary, BoundarySeg, EditKind, Finding, FindingKind, Keep, Lead, LinkKind, Operation, PassRef, SkipReason, ToolpathEdit,
};

fn pass(index: u32) -> PassRef {
    PassRef { index, start: [0.0, 0.0, -2.0], end: [10.0, 0.0, -2.0], z: -2.0, length: 10.0 }
}

#[test]
fn an_operation_written_before_edits_reads_with_none() {
    let json = r#"{"id":"op1","name":"Pocket","tool":"t1","preset":null,"spindle_rpm":8000.0,"cutting_feed":1000.0,
        "plunge_feed":300.0,"coolant":"flood","kind":{"kind":"three_axis","strategy":"pocket2d","faces":["b::f"],
        "passes":{"top":0.0,"bottom":-5.0,"stepdown":1.0,"stepover":3.0,"radial_stock_to_leave":0.0,
        "axial_stock_to_leave":0.0,"clearance_height":10.0,"retract_height":2.0,"ramp_angle":null,"lead_radius":1.0}},
        "suppressed":false}"#;
    let op: Operation = serde_json::from_str(json).unwrap();
    assert!(op.edits.is_empty());
}

#[test]
fn every_edit_round_trips_and_names_its_kind() {
    let edits = vec![
        ToolpathEdit {
            id: "e1".into(),
            on: true,
            kind: EditKind::Trim {
                boundary: Boundary::Drawn {
                    loops: vec![vec![
                        BoundarySeg::Line { a: [0.0, 0.0], b: [10.0, 0.0] },
                        BoundarySeg::Arc { center: [10.0, 5.0], radius: 5.0, start: -std::f64::consts::FRAC_PI_2, sweep: std::f64::consts::PI },
                        BoundarySeg::Line { a: [10.0, 10.0], b: [0.0, 0.0] },
                    ]],
                },
                keep: Keep::Inside,
                z_min: Some(-3.0),
                z_max: None,
            },
        },
        ToolpathEdit {
            id: "e2".into(),
            on: false,
            kind: EditKind::Trim {
                boundary: Boundary::Geometry { refs: vec!["Body1::Face7".into()] },
                keep: Keep::Outside,
                z_min: None,
                z_max: None,
            },
        },
        ToolpathEdit { id: "e3".into(), on: true, kind: EditKind::DeletePasses { passes: vec![pass(0), pass(3)] } },
        ToolpathEdit { id: "e4".into(), on: true, kind: EditKind::DeleteSpan { pass: pass(1), from: [1.0, 0.0, -2.0], to: [2.0, 0.0, -2.0] } },
        ToolpathEdit { id: "e5".into(), on: true, kind: EditKind::Split { pass: pass(1), at: [5.0, 0.0, -2.0] } },
        ToolpathEdit { id: "e6".into(), on: true, kind: EditKind::Reverse { pass: pass(2) } },
        ToolpathEdit { id: "e7".into(), on: true, kind: EditKind::MovePass { pass: pass(2), before: None } },
        ToolpathEdit { id: "e8".into(), on: true, kind: EditKind::Link { after: pass(2), link: LinkKind::Height { z: 5.0 } } },
        ToolpathEdit { id: "e9".into(), on: true, kind: EditKind::Link { after: pass(2), link: LinkKind::StayDown } },
        ToolpathEdit {
            id: "e10".into(),
            on: true,
            kind: EditKind::Lead { pass: pass(2), lead_in: Some(Lead::Arc { radius: 2.0, sweep: 1.5 }), lead_out: Some(Lead::None) },
        },
    ];
    let json = serde_json::to_string(&edits).unwrap();
    assert!(json.contains(r#"{"id":"e3","on":true,"edit":"delete_passes","passes":"#), "{json}");
    assert!(json.contains(r#""link":{"link":"stay_down"}"#), "{json}");
    assert!(json.contains(r#""boundary":{"boundary":"geometry","refs":["Body1::Face7"]}"#), "{json}");
    assert_eq!(serde_json::from_str::<Vec<ToolpathEdit>>(&json).unwrap(), edits);
}

#[test]
fn an_edit_kind_this_build_does_not_know_is_kept_as_other() {
    let e: ToolpathEdit = serde_json::from_str(r#"{"id":"e9","edit":"something_new","detail":3}"#).unwrap();
    assert_eq!(e.kind, EditKind::Other);
    assert_eq!(e.id, "e9");
}

#[test]
fn an_operation_with_no_edits_writes_no_edits_key() {
    let json = r#"{"id":"op1","name":"Face","tool":"t1","preset":null,"spindle_rpm":8000.0,"cutting_feed":1000.0,
        "plunge_feed":300.0,"coolant":"flood","kind":{"kind":"three_axis","strategy":"face",
        "passes":{"top":0.0,"bottom":-1.0,"stepdown":1.0,"stepover":3.0,"radial_stock_to_leave":0.0,
        "axial_stock_to_leave":0.0,"clearance_height":10.0,"retract_height":2.0,"ramp_angle":null,"lead_radius":1.0}},
        "suppressed":false}"#;
    let op: Operation = serde_json::from_str(json).unwrap();
    assert!(!serde_json::to_string(&op).unwrap().contains("edits"));
}

#[test]
fn an_edit_without_on_is_on() {
    let e: ToolpathEdit =
        serde_json::from_str(r#"{"id":"e1","edit":"reverse","pass":{"index":0,"start":[0,0,0],"end":[1,0,0],"z":0,"length":1}}"#).unwrap();
    assert!(e.on);
}

#[test]
fn edit_findings_round_trip_and_an_unknown_reason_is_kept() {
    let f = vec![
        Finding { at: [1.0, 2.0, 3.0], kind: FindingKind::EditSkipped { edit: "e1".into(), why: SkipReason::PassNotFound } },
        Finding { at: [1.0, 2.0, 3.0], kind: FindingKind::EditLeftUncut { edit: "e2".into(), length: 12.5 } },
    ];
    let json = serde_json::to_string(&f).unwrap();
    assert!(json.contains(r#""kind":"edit_skipped","edit":"e1","why":"pass_not_found""#), "{json}");
    assert_eq!(serde_json::from_str::<Vec<Finding>>(&json).unwrap(), f);
    let newer = r#"{"at":[0,0,0],"kind":"edit_skipped","edit":"e1","why":"something_new"}"#;
    assert_eq!(serde_json::from_str::<Finding>(newer).unwrap().kind, FindingKind::EditSkipped { edit: "e1".into(), why: SkipReason::Other });
}
