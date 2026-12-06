//! How an operation's strategy is written and read.

use solidcraft_cam_model::{OperationKind, Passes, Strategy};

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
