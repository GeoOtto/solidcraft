//! How the 3D strategies' settings are written and read.

use solidcraft_cam_model::{Boundary3d, CutDirection, Strategy};

const PASSES: &str = r#""passes":{"top":0.0,"bottom":-20.0,"stepdown":1.0,"stepover":0.5,"radial_stock_to_leave":0.2,
    "axial_stock_to_leave":0.2,"clearance_height":25.0,"retract_height":5.0,"ramp_angle":null,"lead_radius":1.0}"#;

#[test]
fn a_3d_strategy_without_tolerance_boundary_or_direction_reads_the_defaults() {
    let rough: Strategy = serde_json::from_str(&format!(r#"{{"strategy":"adaptive3d","faces":[],{PASSES},"optimal_load":1.0}}"#)).unwrap();
    let Strategy::Adaptive3d { tolerance, boundary, .. } = rough else { panic!("{rough:?}") };
    assert_eq!((tolerance, boundary), (0.1016, Boundary3d::Stock), "0.004 in to rough (George, 2026-12-05)");
    let finish: Strategy = serde_json::from_str(&format!(r#"{{"strategy":"parallel3d","faces":["f1"],{PASSES},"angle":0.5}}"#)).unwrap();
    let Strategy::Parallel3d { tolerance, direction, .. } = finish else { panic!("{finish:?}") };
    assert_eq!((tolerance, direction), (0.01016, CutDirection::Climb), "0.0004 in to finish (George, 2026-12-05)");
}

#[test]
fn passes_and_the_steep_slope_have_no_default() {
    assert!(serde_json::from_str::<Strategy>(r#"{"strategy":"pencil3d","faces":[]}"#).is_err());
    assert!(serde_json::from_str::<Strategy>(&format!(r#"{{"strategy":"steep_shallow3d","faces":[],{PASSES}}}"#)).is_err());
}

#[test]
fn a_region_boundary_and_direction_round_trip() {
    let s: Strategy = serde_json::from_str(&format!(
        r#"{{"strategy":"steep_shallow3d","faces":[],{PASSES},"slope":0.7,"direction":"both",
            "boundary":{{"boundary":"region","loops":[[[0.0,0.0],[10.0,0.0],[10.0,10.0]]]}}}}"#
    ))
    .unwrap();
    let Strategy::SteepShallow3d { boundary, direction, slope, .. } = &s else { panic!("{s:?}") };
    assert_eq!(boundary, &Boundary3d::Region { loops: vec![vec![[0.0, 0.0], [10.0, 0.0], [10.0, 10.0]]] });
    assert_eq!((*direction, *slope), (CutDirection::Both, 0.7));
    let json = serde_json::to_string(&s).unwrap();
    assert_eq!(serde_json::from_str::<Strategy>(&json).unwrap(), s);
}
