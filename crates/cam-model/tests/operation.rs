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
    let Strategy::SteepShallow3d { edge_band, .. } =
        serde_json::from_str(&format!(r#"{{"strategy":"steep_shallow3d","faces":[],{PASSES},"slope":0.5}}"#)).unwrap()
    else {
        unreachable!()
    };
    assert_eq!(edge_band, 0.0, "saved before it existed: parallel only, as before");
}

#[test]
fn steep_and_shallow_cusp_overlap_and_angle_round_trip() {
    let s: Strategy = serde_json::from_str(&format!(
        r#"{{"strategy":"steep_shallow3d","faces":[],{PASSES},"slope":0.7,"cusp":0.005,"overlap":0.25,"shallow_angle":0.785,"edge_band":0.3}}"#
    ))
    .unwrap();
    let Strategy::SteepShallow3d { cusp, overlap, shallow_angle, .. } = &s else { panic!("{s:?}") };
    assert_eq!((*cusp, *overlap, *shallow_angle), (Some(0.005), Some(0.25), Some(0.785)));
    assert!(matches!(s, Strategy::SteepShallow3d { edge_band, .. } if edge_band == 0.3));
    assert_eq!(serde_json::from_str::<Strategy>(&serde_json::to_string(&s).unwrap()).unwrap(), s);
    let old: Strategy = serde_json::from_str(&format!(r#"{{"strategy":"steep_shallow3d","faces":[],{PASSES},"slope":0.7}}"#)).unwrap();
    assert!(matches!(old, Strategy::SteepShallow3d { cusp: None, overlap: None, shallow_angle: None, .. }), "saved before they existed");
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

#[test]
fn surface_groups_read_with_their_role_and_default_to_none() {
    use solidcraft_cam_model::{SurfaceGroup, SurfaceRole};
    let s: Strategy = serde_json::from_str(&format!(
        r#"{{"strategy":"pencil3d","faces":[],{PASSES},"surfaces":[
            {{"faces":["part::f7"],"role":{{"role":"avoid","clearance":0.5}}}},
            {{"faces":["cap::f1"],"role":{{"role":"ride","offset":0.0}}}},
            {{"faces":["part::f2"],"role":{{"role":"cut","radial_stock_to_leave":0.1,"axial_stock_to_leave":0.05}}}}]}}"#
    ))
    .unwrap();
    let Strategy::Pencil3d { surfaces, .. } = &s else { panic!("{s:?}") };
    assert_eq!(surfaces[0], SurfaceGroup { faces: vec!["part::f7".into()], role: SurfaceRole::Avoid { clearance: 0.5 } });
    assert_eq!(surfaces[1].role, SurfaceRole::Ride { offset: 0.0 });
    assert_eq!(serde_json::from_str::<Strategy>(&serde_json::to_string(&s).unwrap()).unwrap(), s);
    let plain: Strategy = serde_json::from_str(&format!(r#"{{"strategy":"pencil3d","faces":[],{PASSES}}}"#)).unwrap();
    assert!(matches!(plain, Strategy::Pencil3d { ref surfaces, .. } if surfaces.is_empty()));
}
