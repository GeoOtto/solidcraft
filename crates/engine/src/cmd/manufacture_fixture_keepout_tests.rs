//! The fixtures as toolpath generation reads them: boxes by use, bands, a tilted frame, the
//! design's own fixture bodies, what is unchecked, and the key.

use solidcraft_doc::manufacture::model::{FixtureConfig, FixtureUse, Frame, Parallels, Stock};
use solidcraft_math::Vec3;

use super::super::manufacture_fixture_solids::frame_matrix;
use super::super::manufacture_fixture_solids::tests::{folder, plain, setup, soft, vise, vise_with_soft_jaws, write_vise};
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
    st.workholding.push(FixtureUse {
        id: "vise-2".into(),
        def: vise(&hash),
        config: plain(),
        at: idle(240.0),
        offset: None,
        idle: false,
        group: None,
        joined: None,
    });
    let k = fixture_keepout(&st, &[], Some(dir.path()), None, &SAME_FRAME, &|| false);
    assert_eq!(k.names(), ["vise", "vise-2"]);
    assert_eq!(k.boxes.iter().filter(|b| b.fixture == "vise").count(), 5, "three bodies and two parallels");
    assert_eq!(k.boxes.iter().filter(|b| b.fixture == "vise-2").count(), 3);
    // A warning names the piece and calls the vise what the library does, never its id.
    let name = st.workholding[0].def.name.clone();
    let mut pieces: Vec<&str> = k.boxes.iter().filter(|b| b.fixture == "vise").map(|b| b.piece.as_str()).collect();
    pieces.sort_unstable();
    pieces.dedup();
    assert_eq!(pieces, [name.clone(), format!("{name} fixed jaw"), format!("{name} moving jaw"), format!("{name} parallels")]);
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
    assert!(k.modelled);
    // Nothing modelled: nothing claimed, and said to be nothing modelled, not clear.
    st.workholding.clear();
    st.fixture_bodies.clear();
    let none = fixture_keepout(&st, &design, Some(dir.path()), None, &SAME_FRAME, &|| false);
    assert_eq!(none, FixtureKeepout::default());
    assert!(!none.modelled && none.boxes.is_empty() && none.unchecked.is_empty());
}

#[test]
fn the_key_changes_with_the_setup_the_library_and_the_model_file() {
    let dir = folder();
    let hash = write_vise(dir.path());
    let st = setup(stock(), vise(&hash), plain());
    let key = |s: &solidcraft_doc::manufacture::model::Setup, f: Option<&std::path::Path>| fixture_keepout_key(s, f, None, &SAME_FRAME);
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
    let changed = key(&st, Some(dir.path()));
    assert_ne!(with_library, changed);
    // Swapped for one of the same size with its time put back (a copy tool keeping the time):
    // the key reads what the file holds (Verify Vera, 2026-12-19).
    let file = std::fs::File::options().write(true).open(dir.path().join("vise.step")).unwrap();
    let time = file.metadata().unwrap().modified().unwrap();
    std::fs::write(dir.path().join("vise.step"), b"CHANGED").unwrap();
    file.set_modified(time).unwrap();
    assert_ne!(changed, key(&st, Some(dir.path())));
    // A moved zero, another stock box or another operation frame (a work plane) moves every
    // box, so a fixture-aware toolpath made before is out of date.
    let mut moved = st.clone();
    moved.wcs.origin[0] += 5.0;
    assert_ne!(with_library, key(&moved, Some(dir.path())));
    let stock_box = Some(([0.0, 0.0, -30.0], [60.0, 50.0, 0.0]));
    let boxed = fixture_keepout_key(&st, Some(dir.path()), stock_box, &SAME_FRAME);
    assert_ne!(boxed, fixture_keepout_key(&st, Some(dir.path()), Some(([0.0, 0.0, -30.0], [61.0, 50.0, 0.0])), &SAME_FRAME));
    let mut tilted = SAME_FRAME;
    tilted[3][0] = 10.0;
    assert_ne!(boxed, fixture_keepout_key(&st, Some(dir.path()), stock_box, &tilted));
    // A box stock that grows or gains a dovetail tenon moves the vise round it.
    use solidcraft_doc::manufacture::model::{StockAxis, Tenon};
    let mut longer = st.clone();
    if let Stock::Box { max, .. } = &mut longer.stock {
        max[1] += 10.0;
    }
    assert_ne!(with_library, key(&longer, Some(dir.path())));
    let mut tenon = st.clone();
    if let Stock::Box { tenon: t, .. } = &mut tenon.stock {
        *t = Some(Tenon { width: 12.7, height: 2.032, angle: 20f64.to_radians(), along: StockAxis::X });
    }
    assert_ne!(tenon.stock, st.stock);
    assert_ne!(with_library, key(&tenon, Some(dir.path())));
    // No workholding: the folder does not matter.
    let mut bare = st.clone();
    bare.workholding.clear();
    assert_eq!(key(&bare, Some(dir.path())), key(&bare, None));
}

/// A fitted jaw set's own file taken away and put back leaves no toolpath current that was made
/// without it (Verify Vera, 2026-12-23).
#[test]
fn the_key_changes_with_a_fitted_jaw_sets_own_file() {
    let dir = folder();
    let hash = write_vise(dir.path());
    let jaws = dir.path().join("jaws.step");
    std::fs::write(&jaws, b"jaws").unwrap();
    let def = vise_with_soft_jaws(&hash, &sha256_hex(b"jaws"), 50.0, &["Fixed", "Moving"]);
    let key = |config: FixtureConfig| fixture_keepout_key(&setup(stock(), def.clone(), config), Some(dir.path()), None, &SAME_FRAME);
    let (with, bare) = (key(soft()), key(plain()));
    std::fs::remove_file(&jaws).unwrap();
    let without = key(soft());
    assert_ne!(with, without);
    // The vise with its own jaws never reads that file.
    assert_eq!(bare, key(plain()));
    std::fs::write(&jaws, b"JAWS").unwrap();
    assert!(key(soft()) != with && key(soft()) != without);
    std::fs::write(&jaws, b"jaws").unwrap();
    assert_eq!(key(soft()), with);
}

#[test]
fn an_operation_ignores_a_fixture_by_name_and_brings_its_avoid_distances() {
    use solidcraft_doc::manufacture::model::FixtureAvoid;
    let mut st = setup(stock(), vise(&write_vise(folder().path())), plain());
    st.fixture_bodies = vec!["Clamp".into()];
    let clamp = solidcraft_kernel::box_solid(Vec3::new(100.0, 0.0, 0.0), Vec3::new(120.0, 30.0, 25.0)).unwrap();
    // No folder: the vise is unchecked, the clamp boxed.
    let k = fixture_keepout(&st, &[("Clamp".to_string(), clamp)], None, None, &SAME_FRAME, &|| false);
    assert_eq!(k.avoid, FixtureAvoid::DEFAULT, "until an operation sets it");
    let near_avoid = FixtureAvoid { radial: 0.5, axial: 0.0 };
    let (kept, notes) = k.clone().ignoring(near_avoid, &[]);
    assert_eq!(kept.avoid, near_avoid);
    assert_eq!((kept.boxes.len(), kept.unchecked.len()), (1, 1));
    assert!(notes.is_empty());
    let (taken, notes) = k.ignoring(near_avoid, &["Clamp".into(), "vise".into(), "Gone".into()]);
    assert!(taken.boxes.is_empty() && taken.unchecked.is_empty(), "{taken:?}");
    // Its links still go over or past them.
    let over = taken.ignored.as_deref().unwrap();
    assert_eq!((over.boxes.len(), over.unchecked.len(), over.top(), over.avoid), (1, 1, Some(25.0), near_avoid));
    // One note for each fixture there was, the clamp's on its top: a name the setup lacks says nothing.
    assert_eq!(notes.len(), 2, "{notes:?}");
    assert!(near(notes[0].at, [110.0, 15.0, 25.0]) && near(notes[1].at, [0.0; 3]), "{notes:?}");
    assert!(matches!(&notes[0].kind, FindingKind::Note { text, lengths } if text.contains("Clamp is ignored") && lengths.is_empty()));
}

#[test]
fn a_work_planes_frame_is_the_inverse_of_its_axes() {
    // Looking along the WCS's -Y from y = -10 (twice the unit axis, still a frame).
    let m = wcs_to_work_plane([0.0, -10.0, 0.0], [2.0, 0.0, 0.0], [0.0, -1.0, 0.0]).unwrap();
    let at = |p: [f64; 3]| -> [f64; 3] { std::array::from_fn(|r| (0..3).map(|c| m[c][r] * p[c]).sum::<f64>() + m[3][r]) };
    // A WCS point (x, y, z) is (x, z, -(y + 10)) there.
    assert!(near(at([5.0, -30.0, 7.0]), [5.0, 7.0, 20.0]), "{:?}", at([5.0, -30.0, 7.0]));
    assert_eq!(wcs_to_work_plane([0.0; 3], [1.0, 0.0, 0.0], [0.0; 3]), None);
    assert_eq!(wcs_to_work_plane([0.0; 3], [1.0, 0.0, 0.0], [1.0, 0.0, 0.0]), None, "parallel axes");
    assert_eq!(wcs_to_work_plane([f64::NAN, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]), None);
}

#[test]
fn a_fixture_drawn_under_the_stock_as_a_guess_is_kept_clear_of_and_said() {
    let dir = folder();
    let hash = write_vise(dir.path());
    let mut bare = vise(&hash);
    bare.seat = None;
    let mut st = setup(stock(), bare, plain());
    let k = fixture_keepout(&st, &[], Some(dir.path()), None, &SAME_FRAME, &|| false);
    assert_eq!(k.boxes.len(), 3, "still kept clear of");
    assert_eq!(k.unchecked, [("vise".to_string(), PLACE_GUESSED.to_string())]);
    // A typed place is no guess.
    st.workholding[0].at = Some(Frame { origin: [0.0, 0.0, -100.0], x_axis: [1.0, 0.0, 0.0], z_axis: [0.0, 0.0, 1.0] });
    let k = fixture_keepout(&st, &[], Some(dir.path()), None, &SAME_FRAME, &|| false);
    assert!(k.unchecked.is_empty() && k.boxes.len() == 3, "{:?}", k.unchecked);
}

/// The library numbers George's self-centering vises had until 2026-12-24: the seat on one jaw's
/// face, not on the middle line, so the stock stood on top of a jaw and nothing said so.
#[test]
fn stock_standing_inside_a_jaw_is_said_and_the_vise_still_kept_clear_of() {
    let dir = folder();
    let hash = write_vise(dir.path());
    let mut def = vise(&hash);
    def.slide = def.slide.map(|s| solidcraft_doc::manufacture::model::Slide { centering: true, ..s });
    let said = |def: &solidcraft_doc::manufacture::model::FixtureDef| {
        let k = fixture_keepout(&setup(stock(), def.clone(), plain()), &[], Some(dir.path()), None, &SAME_FRAME, &|| false);
        assert_eq!(k.boxes.len(), 3);
        k.unchecked
    };
    // The seat is still at Y 0, the fixed jaw's face; the jaws are 50 apart in the model.
    let wrong = said(&def);
    assert!(matches!(&wrong[..], [(id, why)] if id == "vise" && why.starts_with("the stock stands inside its ")), "{wrong:?}");
    if let Some(seat) = def.seat.as_mut() {
        seat.frame.origin[1] = 25.0;
    }
    assert!(said(&def).is_empty());
}
