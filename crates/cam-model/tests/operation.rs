//! How an operation's strategy is written and read, and how operations saved before a field
//! existed read.

use solidcraft_cam_model::{OperationKind, Passes, Strategy, ThreadDirection, ThreadHand};

#[test]
fn a_thread_mill_saved_before_its_thread_fields_reads_with_their_defaults() {
    let json = r#"{"strategy":"thread_mill","holes":["h1"],"internal":true,"pitch":1.5}"#;
    let s: Strategy = serde_json::from_str(json).unwrap();
    assert_eq!(
        s,
        Strategy::ThreadMill {
            holes: vec!["h1".into()],
            internal: true,
            pitch: 1.5,
            thread: None,
            hand: ThreadHand::Right,
            starts: 1,
            major_diameter: None,
            thread_depth: None,
            top: None,
            bottom: None,
            teeth_per_step: None,
            radial_passes: 1,
            spring_pass: false,
            direction: ThreadDirection::Climb,
        }
    );
}

#[test]
fn thread_mill_fields_round_trip() {
    let s = Strategy::ThreadMill {
        holes: vec!["h1".into()],
        internal: false,
        pitch: 1.0,
        thread: Some("M16xPh3P1.5-LH".into()),
        hand: ThreadHand::Left,
        starts: 2,
        major_diameter: Some(16.0),
        thread_depth: Some(0.92),
        top: Some(0.0),
        bottom: Some(-20.0),
        teeth_per_step: Some(3),
        radial_passes: 2,
        spring_pass: true,
        direction: ThreadDirection::Conventional,
    };
    let json = serde_json::to_string(&s).unwrap();
    assert!(json.contains(r#""hand":"left""#) && json.contains(r#""direction":"conventional""#), "{json}");
    assert_eq!(serde_json::from_str::<Strategy>(&json).unwrap(), s);
}

fn passes() -> Passes {
    Passes {
        top: 0.0,
        bottom: 0.0,
        stepdown: 0.0,
        stepover: 0.0,
        radial_stock_to_leave: 0.0,
        axial_stock_to_leave: 0.0,
        clearance_height: 10.0,
        retract_height: 2.0,
        ramp_angle: None,
        lead_radius: 0.0,
        helix_diameter: None,
    }
}

/// A scribe operation names its curves by imported-curve references and is tagged `scribe`,
/// three-axis and in a tilted work plane alike.
#[test]
fn a_scribe_strategy_round_trips_under_its_own_tag() {
    let scribe = Strategy::Scribe { curves: vec!["3::SCRIBE-1".into(), "3::#910".into()], depth: 0.127, passes: passes() };
    let flat = OperationKind::ThreeAxis(scribe.clone());
    let json = serde_json::to_value(&flat).unwrap();
    assert_eq!((json["kind"].as_str(), json["strategy"].as_str()), (Some("three_axis"), Some("scribe")), "{json}");
    assert_eq!(json["curves"], serde_json::json!(["3::SCRIBE-1", "3::#910"]));
    assert_eq!(json["depth"], serde_json::json!(0.127));
    assert_eq!(serde_json::from_value::<OperationKind>(json).unwrap(), flat);
    let tilted = OperationKind::Positional { origin: [1.0, 2.0, 3.0], x_axis: [1.0, 0.0, 0.0], z_axis: [0.0, 0.6, 0.8], strategy: scribe };
    let json = serde_json::to_string(&tilted).unwrap();
    assert_eq!(serde_json::from_str::<OperationKind>(&json).unwrap(), tilted);
}
