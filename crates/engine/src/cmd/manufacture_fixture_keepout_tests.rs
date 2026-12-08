//! The fixtures as toolpath generation reads them: boxes by use, bands, a tilted frame, the
//! design's own fixture bodies, what is unchecked, and the key.

use solidcraft_doc::manufacture::model::{FixtureConfig, FixtureUse, Frame, Parallels, Stock};
use solidcraft_math::Vec3;

use super::super::manufacture_fixture_solids::frame_matrix;
use super::super::manufacture_fixture_solids::tests::{folder, plain, setup, vise, write_vise};
use super::*;

fn stock() -> Stock {
    Stock::Box { min: [0.0, 0.0, -30.0], max: [60.0, 50.0, 0.0], tenon: None }
}

fn near(a: [f64; 3], b: [f64; 3]) -> bool {
    (0..3).all(|i| (a[i] - b[i]).abs() < 1e-6)
}

fn rect(r: &Region2) -> (f64, f64, f64, f64) {
    let pts: Vec<Vec2> = r.outer.segs.iter().filter_map(|s| if let Seg2::Line { a, .. } = s { Some(*a) } else { None }).collect();
    assert_eq!(pts.len(), 4);
    let (xs, ys) = (pts.iter().map(|p| p.x), pts.iter().map(|p| p.y));
    (
        xs.clone().fold(f64::INFINITY, f64::min),
        ys.clone().fold(f64::INFINITY, f64::min),
        xs.fold(f64::NEG_INFINITY, f64::max),
        ys.fold(f64::NEG_INFINITY, f64::max),
    )
}

#[test]
fn a_vise_is_three_boxes_and_a_band_meets_only_what_reaches_into_it() {
    let dir = folder();
    let hash = write_vise(dir.path());
    // As in the solids test: fixed jaw y -20..0, moving y 50..70, both z -30..10; base z -80..-30.
    let st = setup(stock(), vise(&hash), plain());
    let k = fixture_keepout(&st, &[], Some(dir.path()), None, &SAME_FRAME, &|| false);
    assert!(k.unchecked.is_empty(), "{:?}", k.unchecked);
    assert_eq!(k.names(), ["vise"]);
    assert_eq!(k.boxes.len(), 3);
    assert_eq!(k.top(), Some(10.0));
    // Above the jaws: nothing. Through the jaws: the two jaws. At the base's top: all three
    // (a band that only touches a body's top or bottom still counts).
    assert!(k.section(10.5, 40.0, 0.05).is_empty());
    let jaws = k.section(-20.0, 5.0, 0.05);
    assert_eq!(jaws.len(), 2);
    assert!(jaws.iter().all(|(name, _)| name == "vise"));
    let mut found: Vec<_> = jaws.iter().map(|(_, r)| rect(r)).collect();
    found.sort_by(|a, b| a.1.total_cmp(&b.1));
    let close = |a: (f64, f64, f64, f64), b: (f64, f64, f64, f64)| near([a.0, a.1, a.2], [b.0, b.1, b.2]) && (a.3 - b.3).abs() < 1e-6;
    assert!(close(found[0], (-30.05, -20.05, 90.05, 0.05)), "{:?}", found[0]);
    assert!(close(found[1], (-30.05, 49.95, 90.05, 70.05)), "{:?}", found[1]);
    assert_eq!(k.section(-40.0, -30.0, 0.0).len(), 3);
    // A tolerance that is no length widens nothing.
    assert!(close(rect(&k.section(-20.0, 5.0, f64::NAN)[0].1), (-30.0, -20.0, 90.0, 0.0)));
}

#[test]
fn three_of_one_vise_and_parallels_are_named_by_their_use() {
    let dir = folder();
    let hash = write_vise(dir.path());
    let config = FixtureConfig { parallels: Some(Parallels { height: 25.0, fixed_thickness: 3.0, moving_thickness: 6.0, length: None }), ..plain() };
    let mut st = setup(stock(), vise(&hash), config);
    let idle = |x: f64| Some(Frame { origin: [x, 0.0, -100.0], x_axis: [1.0, 0.0, 0.0], z_axis: [0.0, 0.0, 1.0] });
    st.workholding.push(FixtureUse { id: "vise-2".into(), def: vise(&hash), config: plain(), at: idle(240.0) });
    let k = fixture_keepout(&st, &[], Some(dir.path()), None, &SAME_FRAME, &|| false);
    assert_eq!(k.names(), ["vise", "vise-2"]);
    assert_eq!(k.boxes.iter().filter(|b| b.fixture == "vise").count(), 5, "three bodies and two parallels");
    assert_eq!(k.boxes.iter().filter(|b| b.fixture == "vise-2").count(), 3);
    // Only the idle vise is under x 200..300.
    let far: Vec<String> = k.section(-60.0, 0.0, 0.0).into_iter().filter(|(_, r)| rect(r).0 > 150.0).map(|(n, _)| n).collect();
    assert!(!far.is_empty() && far.iter().all(|n| n == "vise-2"), "{far:?}");
}

#[test]
fn a_work_plane_sees_the_fixture_in_its_own_frame() {
    let dir = folder();
    let hash = write_vise(dir.path());
    let st = setup(stock(), vise(&hash), plain());
    // A work plane looking along the WCS's -Y from the front: its Z is the WCS's -Y, its X the
    // WCS's X, at the WCS's zero. A WCS point (x, y, z) is (x, z, -y) there.
    let plane = Frame { origin: [0.0, 0.0, 0.0], x_axis: [1.0, 0.0, 0.0], z_axis: [0.0, -1.0, 0.0] };
    let m = frame_matrix(&plane);
    // The inverse of a rigid frame at the origin is its transpose.
    let to_plane: [[f64; 4]; 4] = std::array::from_fn(|c| std::array::from_fn(|r| if c < 3 && r < 3 { m[r][c] } else { SAME_FRAME[c][r] }));
    let k = fixture_keepout(&st, &[], Some(dir.path()), None, &to_plane, &|| false);
    // The fixed jaw (WCS x -30..90, y -20..0, z -30..10) is x -30..90, y -30..10, z 0..20 there.
    assert!(k.boxes.iter().any(|b| near(b.min, [-30.0, -30.0, 0.0]) && near(b.max, [90.0, 10.0, 20.0])), "{:?}", k.boxes);
    assert_eq!(k.top(), Some(40.0), "the base's front face, WCS y -40");
}

#[test]
fn the_designs_fixture_bodies_are_boxed_and_what_cant_be_read_is_unchecked() {
    let dir = folder();
    let hash = write_vise(dir.path());
    let mut st = setup(stock(), vise(&hash), plain());
    st.fixture_bodies = vec!["Clamp".into(), "Gone".into()];
    let clamp = solidcraft_kernel::box_solid(Vec3::new(100.0, 0.0, 0.0), Vec3::new(120.0, 30.0, 25.0)).unwrap();
    let design = [
        ("Clamp".to_string(), clamp),
        ("Part".to_string(), solidcraft_kernel::box_solid(Vec3::new(0.0, 0.0, 0.0), Vec3::new(1.0, 1.0, 1.0)).unwrap()),
    ];
    // No library folder: the vise is unknown, the clamp is read, the missing body is named.
    let k = fixture_keepout(&st, &design, None, None, &SAME_FRAME, &|| false);
    assert_eq!(k.names(), ["Clamp"], "a part body is no fixture");
    assert!(near(k.boxes[0].min, [100.0, 0.0, 0.0]) && near(k.boxes[0].max, [120.0, 30.0, 25.0]), "{:?}", k.boxes);
    let unchecked: Vec<&str> = k.unchecked.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(unchecked, ["vise", "Gone"]);
    assert!(k.unchecked[0].1.contains("folder") && k.unchecked[1].1.contains("no body"), "{:?}", k.unchecked);
    // A placement that is refused leaves every library fixture unchecked, never absent.
    st.workholding.push(st.workholding[0].clone());
    let k = fixture_keepout(&st, &design, Some(dir.path()), None, &SAME_FRAME, &|| false);
    assert_eq!(k.names(), ["Clamp"]);
    assert_eq!(k.unchecked.iter().filter(|(n, why)| n == "vise" && why.contains("twice")).count(), 2, "{:?}", k.unchecked);
    // Nothing modelled: nothing claimed.
    st.workholding.clear();
    st.fixture_bodies.clear();
    assert_eq!(fixture_keepout(&st, &design, Some(dir.path()), None, &SAME_FRAME, &|| false), FixtureKeepout::default());
}

#[test]
fn the_key_changes_with_the_setup_the_library_and_the_model_file() {
    let dir = folder();
    let hash = write_vise(dir.path());
    let st = setup(stock(), vise(&hash), plain());
    let key = |s: &solidcraft_doc::manufacture::model::Setup, f: Option<&std::path::Path>| fixture_keepout_key(s, f);
    let first = key(&st, Some(dir.path()));
    assert_eq!(first, key(&st, Some(dir.path())));
    assert_ne!(first, key(&st, None));
    let mut turned = st.clone();
    turned.workholding[0].config.grip = Some(12.0);
    assert_ne!(first, key(&turned, Some(dir.path())));
    let mut clamped = st.clone();
    clamped.fixture_bodies = vec!["Clamp".into()];
    assert_ne!(first, key(&clamped, Some(dir.path())));
    // The library file appears or changes.
    std::fs::write(dir.path().join(solidcraft_cam_fixture::LIBRARY_FILE), b"{}").unwrap();
    let with_library = key(&st, Some(dir.path()));
    assert_ne!(first, with_library);
    // The model file is swapped for one of another size.
    std::fs::write(dir.path().join("vise.step"), b"changed").unwrap();
    assert_ne!(with_library, key(&st, Some(dir.path())));
    // No workholding: the folder does not matter.
    let mut bare = st.clone();
    bare.workholding.clear();
    assert_eq!(key(&bare, Some(dir.path())), key(&bare, None));
}

#[test]
fn a_strategy_reads_the_same_boxes_through_the_toolpath_fixtures_trait() {
    use solidcraft_cam_toolpath::fixtures::Fixtures;
    let k = FixtureKeepout {
        boxes: vec![
            KeepoutBox { fixture: "kurt-dx6".into(), min: [0.0, 0.0, -50.0], max: [10.0, 5.0, 0.0] },
            KeepoutBox { fixture: "kurt-dx6-2".into(), min: [100.0, 0.0, -50.0], max: [110.0, 5.0, 2.0] },
        ],
        unchecked: vec![("plate".into(), "its model is missing".into())],
    };
    let f: &dyn Fixtures = &k;
    assert_eq!(f.top(), Some(2.0));
    assert_eq!(f.names(), vec!["kurt-dx6".to_string(), "kurt-dx6-2".to_string()]);
    assert_eq!(f.unchecked(), k.unchecked);
    // Only the second vise reaches above the part's top.
    let above = f.section(1.0, 3.0, 0.0).unwrap();
    assert_eq!(above.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(), ["kurt-dx6-2"]);
    assert_eq!(f.section(-10.0, -5.0, 0.05).unwrap().len(), 2);
}
