//! How operations saved before a field existed read.

use solidcraft_cam_model::{Strategy, ThreadDirection, ThreadHand};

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
