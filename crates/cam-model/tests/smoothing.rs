//! How an operation's smoothing setting is written and read.

use solidcraft_cam_model::Smoothing;

#[derive(serde::Deserialize)]
struct Holder {
    #[serde(default)]
    smoothing: Smoothing,
}

#[test]
fn a_file_without_smoothing_reads_as_off() {
    let h: Holder = serde_json::from_str("{}").unwrap();
    assert_eq!(h.smoothing, Smoothing::Off);
}

#[test]
fn smoothing_round_trips_with_its_mode_tag() {
    for s in [Smoothing::Off, Smoothing::On { tolerance: 0.005 }] {
        let json = serde_json::to_string(&s).unwrap();
        assert_eq!(serde_json::from_str::<Smoothing>(&json).unwrap(), s);
    }
    assert_eq!(serde_json::to_string(&Smoothing::On { tolerance: 0.005 }).unwrap(), r#"{"mode":"on","tolerance":0.005}"#);
}
