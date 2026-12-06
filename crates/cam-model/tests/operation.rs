//! How operations saved before a field existed read.

use solidcraft_cam_model::{Strategy, ThreadDirection, ThreadHand};

#[test]
fn passes_saved_before_feed_height_read_with_none() {
    let json = r#"{"top":0,"bottom":-5,"stepdown":1,"stepover":1,"radial_stock_to_leave":0,"axial_stock_to_leave":0,"clearance_height":15,"retract_height":5,"ramp_angle":null,"lead_radius":0}"#;
    let p: solidcraft_cam_model::Passes = serde_json::from_str(json).unwrap();
    assert_eq!(p.feed_height, None);
    let set = solidcraft_cam_model::Passes { feed_height: Some(2.54), ..p };
    assert_eq!(serde_json::from_value::<solidcraft_cam_model::Passes>(serde_json::to_value(&set).unwrap()).unwrap(), set);
}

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

#[test]
fn a_tools_centre_cutting_reads_as_unknown_when_left_out_and_survives_a_round_trip() {
    let mut v = serde_json::json!({
        "id": "t1", "number": 1, "length_offset": 1, "diameter_offset": 1, "kind": "flat_end_mill",
        "description": "1/2 EM", "vendor": null, "product_id": null, "diameter": 12.7,
        "corner_radius": 0.0, "tip_angle": null, "flute_length": 25.0, "shoulder_length": 25.0,
        "body_length": 40.0, "overall_length": 75.0, "shaft_diameter": 12.7, "flutes": 3,
        "thread_pitch": null, "material": null, "coolant": "flood", "holder": null
    });
    let t: solidcraft_cam_model::Tool = serde_json::from_value(v.clone()).unwrap();
    assert_eq!(t.centre_cutting, None);
    v["centre_cutting"] = serde_json::json!(false);
    let t: solidcraft_cam_model::Tool = serde_json::from_value(v).unwrap();
    assert_eq!(t.centre_cutting, Some(false));
    let back: solidcraft_cam_model::Tool = serde_json::from_value(serde_json::to_value(&t).unwrap()).unwrap();
    assert_eq!(back.centre_cutting, Some(false));
}

#[test]
fn pocket_and_adaptive_rest_read_off_from_older_files_and_round_trip() {
    const PASSES: &str = r#""passes":{"top":0,"bottom":-5,"stepdown":2,"stepover":4,"radial_stock_to_leave":0,"axial_stock_to_leave":0,"clearance_height":15,"retract_height":5,"ramp_angle":null,"lead_radius":0}"#;
    let p: Strategy = serde_json::from_str(&format!(r#"{{"strategy":"pocket2d","faces":["f1"],{PASSES}}}"#)).unwrap();
    assert!(matches!(p, Strategy::Pocket2d { rest: false, .. }), "{p:?}");
    let a: Strategy =
        serde_json::from_str(&format!(r#"{{"strategy":"adaptive2d","faces":["f1"],{PASSES},"optimal_load":1.0,"rest":true}}"#)).unwrap();
    assert!(matches!(a, Strategy::Adaptive2d { rest: true, .. }), "{a:?}");
    assert_eq!(serde_json::from_str::<Strategy>(&serde_json::to_string(&a).unwrap()).unwrap(), a);
}
