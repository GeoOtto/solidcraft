//! How a toolpath's findings are written and read.

use solidcraft_cam_model::{Coolant, EntryKind, Finding, FindingKind, Toolpath};

fn path(findings: Vec<Finding>) -> Toolpath {
    Toolpath { operation: "op".into(), tool: "t".into(), spindle_rpm: 1000.0, coolant: Coolant::Flood, work_plane: None, moves: vec![], findings }
}

#[test]
fn a_toolpath_written_before_findings_reads_with_none() {
    let json = r#"{"operation":"op","tool":"t","spindle_rpm":1000.0,"coolant":"flood","work_plane":null,"moves":[]}"#;
    let t: Toolpath = serde_json::from_str(json).unwrap();
    assert_eq!(t, path(vec![]));
}

#[test]
fn findings_round_trip_with_their_kind_beside_the_point() {
    let t = path(vec![
        Finding { at: [1.0, 2.0, -3.0], kind: FindingKind::CornerEngagement { angle: 1.5, area: 2.0, bound_area: 2.5 } },
        Finding { at: [0.0, 0.0, -3.0], kind: FindingKind::EngagementOverLimit { angle: 1.2, limit: 0.6, length: 4.0 } },
        Finding { at: [5.0, 5.0, -3.0], kind: FindingKind::Unreached },
        Finding { at: [5.0, 6.0, -3.0], kind: FindingKind::NoEntry { helix_diameter: 12.0 } },
        Finding { at: [5.0, 7.0, 0.0], kind: FindingKind::TooNarrow { needs: 0.4 } },
        Finding { at: [5.0, 8.0, -9.0], kind: FindingKind::HolderLimited { lift: 3.5 } },
        Finding { at: [1.0, 1.0, -5.0], kind: FindingKind::NotCentreCutting { entry: EntryKind::Helix } },
        Finding { at: [1.0, 1.0, 0.0], kind: FindingKind::EntryAssumesCleared },
    ]);
    let json = serde_json::to_string(&t).unwrap();
    assert!(json.contains(r#"{"at":[1.0,1.0,-5.0],"kind":"not_centre_cutting","entry":"helix"}"#), "{json}");
    assert!(json.contains(r#"{"at":[1.0,1.0,0.0],"kind":"entry_assumes_cleared"}"#), "{json}");
    assert!(json.contains(r#""at":[1.0,2.0,-3.0],"kind":"corner_engagement","angle":1.5"#), "{json}");
    assert!(json.contains(r#"{"at":[5.0,5.0,-3.0],"kind":"unreached"}"#), "{json}");
    assert!(json.contains(r#"{"at":[5.0,8.0,-9.0],"kind":"holder_limited","lift":3.5}"#), "{json}");
    assert_eq!(serde_json::from_str::<Toolpath>(&json).unwrap(), t);
}

#[test]
fn a_finding_of_a_kind_this_build_does_not_know_is_kept() {
    let json = r#"{"operation":"op","tool":"t","spindle_rpm":1000.0,"coolant":"flood","work_plane":null,"moves":[],
        "findings":[{"at":[4.0,5.0,6.0],"kind":"something_new","detail":7}]}"#;
    let t: Toolpath = serde_json::from_str(json).unwrap();
    assert_eq!(t.findings, vec![Finding { at: [4.0, 5.0, 6.0], kind: FindingKind::Other }]);
}
