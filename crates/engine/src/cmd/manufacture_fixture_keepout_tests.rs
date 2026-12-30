//! The fixtures as toolpath generation reads them: boxes by use, bands, a tilted frame, the
//! design's own fixture bodies, what is unchecked, and the key.

use serde_json::Value;
use solidcraft_derive::json;
use solidcraft_doc::manufacture::model::{FixtureConfig, FixtureDef, FixtureUse, Frame, MoveRole, Parallels, Stock};
use solidcraft_math::Vec3;

use super::super::manufacture_fixture_solids::tests::{folder, plain, setup, soft, vise, vise_with_housing, vise_with_soft_jaws, write_vise};
use super::super::manufacture_fixture_solids::{FixtureSolid, FixtureSolids, frame_matrix, stock_inside};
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
        joined: None, joint: None,
        piece: None,
        jaws: None,
    });
    let k = fixture_keepout(&st, &[], Some(dir.path()), None, &SAME_FRAME, &|| false);
    assert_eq!(k.names(), ["vise", "vise-2"]);
    assert_eq!(k.boxes.iter().filter(|b| b.fixture == "vise").count(), 5, "three bodies and two parallels");
    assert_eq!(k.boxes.iter().filter(|b| b.fixture == "vise-2").count(), 3);
    // How tall a vise is at a place is its own tallest piece there, not the other vise's; away from
    // it nothing is told.
    use solidcraft_cam_toolpath::fixtures::Fixtures as _;
    let mut raised = k.clone();
    raised.boxes.iter_mut().filter(|b| b.fixture == "vise-2").for_each(|b| b.max[2] += 200.0);
    for b in &raised.boxes {
        let middle = Vec2::new(0.5 * (b.min[0] + b.max[0]), 0.5 * (b.min[1] + b.max[1]));
        let over = |o: &&KeepoutBox| {
            o.fixture == b.fixture && (0..2).all(|i| o.min[i] - 0.1 <= [middle.x, middle.y][i] && [middle.x, middle.y][i] <= o.max[i] + 0.1)
        };
        let own = raised.boxes.iter().filter(over).map(|o| o.max[2]).fold(f64::NEG_INFINITY, f64::max);
        assert_eq!(raised.top_near(&b.fixture, middle, 0.0), Some(own), "{}", b.piece);
    }
    assert!(raised.top_near("vise", Vec2::new(0.0, 0.0), 1e4) < raised.top());
    assert_eq!(raised.top_near("vise", Vec2::new(5000.0, 0.0), 10.0), None);
    // Only the fixtures a tool can come to are looked at.
    let to = |kind, x: f64| Move { role: MoveRole::Auto, kind, to: [x, 25.0, 5.0], axis: [0.0, 0.0, 1.0], feed: 1.0 };
    let left = k.boxes.iter().filter(|b| b.fixture == "vise-2").map(|b| b.min[0]).fold(f64::INFINITY, f64::min);
    let kept = |moves: &[Move], reach: f64| {
        let mut k = k.clone();
        k.near(moves, reach);
        assert!(k.boxes.iter().all(|b| k.names().contains(&b.fixture)));
        (k.names(), k.boxes.len())
    };
    let over = [to(MoveKind::Rapid, 10.0), to(MoveKind::Linear, 50.0)];
    assert_eq!(kept(&over, 20.0), (vec!["vise".to_string()], 5));
    assert_eq!(kept(&over, left - 50.0 + 0.5), (k.names(), 8), "a wider tool reaches it");
    // An arc's far side counts, not only its end.
    let round = MoveKind::Arc { center: [150.0, 25.0, 5.0], normal: [0.0, 0.0, 1.0], ccw: true };
    assert_eq!(kept(&[to(MoveKind::Rapid, 50.0), to(round, 50.0)], 5.0).0, k.names());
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
fn a_setups_fixtures_are_read_once_until_something_of_them_changes() {
    let dir = folder();
    let hash = write_vise(dir.path());
    let mut st = setup(stock(), vise(&hash), plain());
    st.fixture_bodies = vec!["Clamp".into()];
    let block = |x: f64| solidcraft_kernel::box_solid(Vec3::new(x, 0.0, 0.0), Vec3::new(x + 20.0, 30.0, 25.0)).unwrap();
    let design = |x: f64| [("Clamp".to_string(), block(x))];
    let asked = |st: &Setup, x: f64, stock: Option<Vec<(String, Body)>>| Asked {
        key: fixture_keepout_key(st, Some(dir.path()), None, &SAME_FRAME),
        design: design(x).to_vec(),
        held: None,
        stock,
    };
    let read = |st: &Setup, x: f64| fixture_keepout(st, &design(x), Some(dir.path()), None, &SAME_FRAME, &|| false);
    assert_eq!(kept(&asked(&st, 100.0, None)), None);
    let first = read(&st, 100.0);
    // The same setup, its clamp a new body of the same shape.
    assert_eq!(kept(&asked(&st, 100.0, None)), Some(first.clone()));
    assert_eq!(read(&st, 100.0), first);
    // A moved clamp, a tighter grip and a look at where the stock stands are each read by themselves.
    assert_eq!(kept(&asked(&st, 101.0, None)), None);
    assert_ne!(read(&st, 101.0), first);
    assert_eq!(kept(&asked(&st, 100.0, Some(Vec::new()))), None);
    let mut turned = st.clone();
    turned.workholding[0].config.grip = Some(12.0);
    assert_eq!(kept(&asked(&turned, 100.0, None)), None);
    assert_ne!(read(&turned, 100.0), first);
    // Closing a design lets go of them, and of its bodies.
    assert!(kept(&asked(&st, 100.0, None)).is_some());
    crate::cmd::manufacture_toolpath::design_closed(u64::MAX);
    assert_eq!(kept(&asked(&st, 100.0, None)), None);
    // A reading that was stopped, or a vise that couldn't be read, is no answer to keep.
    let mut stopped = st.clone();
    stopped.wcs.origin[0] += 5.0;
    fixture_keepout(&stopped, &design(100.0), Some(dir.path()), None, &SAME_FRAME, &|| true);
    assert_eq!(kept(&asked(&stopped, 100.0, None)), None);
    std::fs::remove_file(dir.path().join("vise.step")).unwrap();
    let gone = read(&st, 100.0);
    assert_eq!(gone.unchecked.len(), 1, "{:?}", gone.unchecked);
    assert_eq!(kept(&asked(&st, 100.0, None)), None);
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
    // A library that has the fixture as the setup does says nothing new, whatever else is in it: a
    // toolpath made with its folder out of reach is as current. One that has it otherwise, or not at all, does.
    let library = |fixtures: Vec<FixtureDef>| {
        let library = solidcraft_doc::manufacture::model::FixtureLibrary { name: "Shop".into(), fixtures, default_fixture: None };
        std::fs::write(dir.path().join(solidcraft_cam_fixture::LIBRARY_FILE), solidcraft_cam_fixture::write(&library).unwrap()).unwrap();
        key(&st, Some(dir.path()))
    };
    let mut other = vise(&hash);
    other.id = "another".into();
    let mut newer = vise(&hash);
    newer.min_grip = Some(1.0 + newer.min_grip.unwrap_or(0.0));
    assert_eq!(library(vec![vise(&hash), other.clone()]), first);
    let (gone, changed) = (library(vec![other]), library(vec![newer]));
    assert!(gone != first && changed != first && gone != changed);
    let with_library = library(vec![vise(&hash)]);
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

/// Another fixture added to the library, or changed there, is nothing to a toolpath held in this
/// one: only what the library has of its own fixture puts it out of date.
#[test]
fn the_key_goes_by_its_own_fixture_in_the_library() {
    use solidcraft_doc::manufacture::model::{FixtureDef, FixtureLibrary};
    let dir = folder();
    let own = vise(&write_vise(dir.path()));
    let st = setup(stock(), own.clone(), plain());
    let key = |fixtures: &[&FixtureDef]| {
        let library = FixtureLibrary { name: "test".into(), fixtures: fixtures.iter().map(|f| (*f).clone()).collect(), default_fixture: None };
        std::fs::write(dir.path().join(solidcraft_cam_fixture::LIBRARY_FILE), solidcraft_cam_fixture::write(&library).unwrap()).unwrap();
        fixture_keepout_key(&st, Some(dir.path()), None, &SAME_FRAME)
    };
    let mut other = FixtureDef { id: "other".into(), name: "Other".into(), ..own.clone() };
    let first = key(&[&own]);
    assert_eq!(key(&[&own, &other]), first, "one added after it");
    other.min_grip = Some(other.min_grip.unwrap_or(3.0) + 1.0);
    assert_eq!(key(&[&other, &own]), first, "and changed, before it");
    assert_eq!(key(&[&FixtureDef { nickname: Some("Big blue".into()), ..own.clone() }]), first);
    let changed = FixtureDef { min_grip: Some(own.min_grip.unwrap_or(3.0) + 1.0), ..own.clone() };
    assert_ne!(key(&[&changed, &other]), first);
    assert_ne!(key(&[&other]), first, "taken out");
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
    let k = fixture_keepout_doubting(&st, &[], &[], (Some(dir.path()), None), &SAME_FRAME, &|| false);
    assert_eq!(k.boxes.len(), 3, "still kept clear of");
    assert_eq!(k.doubted, [("vise".to_string(), PLACE_GUESSED.to_string())]);
    assert!(k.unchecked.is_empty(), "it was read: {:?}", k.unchecked);
    assert_eq!(solidcraft_cam_toolpath::fixtures::Fixtures::unchecked(&k), k.doubted, "and the toolpath says it");
    // A typed place is no guess.
    st.workholding[0].at = Some(Frame { origin: [0.0, 0.0, -100.0], x_axis: [1.0, 0.0, 0.0], z_axis: [0.0, 0.0, 1.0] });
    let k = fixture_keepout(&st, &[], Some(dir.path()), None, &SAME_FRAME, &|| false);
    assert!(k.unchecked.is_empty() && k.doubted.is_empty() && k.boxes.len() == 3, "{k:?}");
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
        let k = fixture_keepout_doubting(&setup(stock(), def.clone(), plain()), &[], &[], (Some(dir.path()), None), &SAME_FRAME, &|| false);
        assert!(k.boxes.len() == 3 && k.unchecked.is_empty(), "{k:?}");
        k.doubted
    };
    // The seat is still at Y 0, the fixed jaw's face; the jaws are 50 apart in the model.
    let wrong = said(&def);
    assert!(matches!(&wrong[..], [(id, why)] if id == "vise" && solidcraft_doc::manufacture::model::kept_off_as_drawn(why)), "{wrong:?}");
    if let Some(seat) = def.seat.as_mut() {
        seat.frame.origin[1] = 25.0;
    }
    assert!(said(&def).is_empty());
}

/// The same vise on a body drawn as the stock, on what an earlier setup leaves, and on a bar.
#[test]
fn a_jaw_in_the_stock_itself_is_said_and_one_in_the_box_around_it_is_not() {
    let dir = folder();
    let hash = write_vise(dir.path());
    let mut wrong = vise(&hash);
    wrong.slide = wrong.slide.map(|s| solidcraft_doc::manufacture::model::Slide { centering: true, ..s });
    let mut right = wrong.clone();
    if let Some(seat) = right.seat.as_mut() {
        seat.frame.origin[1] = 25.0;
    }
    let around = ([0.0, 0.0, -30.0], [60.0, 50.0, 0.0]);
    let v = |a: [f64; 3]| Vec3::new(a[0], a[1], a[2]);
    let casting = [("Casting".to_string(), solidcraft_kernel::box_solid(v(around.0), v(around.1)).unwrap())];
    let said = |stock: Stock, def: &solidcraft_doc::manufacture::model::FixtureDef, bodies: &[(String, Body)]| {
        let st = setup(stock, def.clone(), plain());
        let k = fixture_keepout_doubting(&st, &[], bodies, (Some(dir.path()), Some(around)), &SAME_FRAME, &|| false);
        assert!(k.boxes.len() == 3 && k.unchecked.is_empty(), "{k:?}");
        k.doubted.into_iter().map(|(_, why)| why).collect::<Vec<_>>()
    };
    let body = || Stock::Body { body: "Casting".into(), also: Vec::new(), tenon: None };
    let sure = said(body(), &wrong, &casting);
    assert!(matches!(&sure[..], [why] if why.starts_with("the stock stands inside its ")), "{sure:?}");
    assert!(said(body(), &right, &casting).is_empty());
    // A bar is itself, not the box around it.
    let bar = || Stock::Cylinder { center: [30.0, 25.0, 0.0], radius: 25.0, z_min: -30.0, z_max: 0.0 };
    let in_bar = said(bar(), &wrong, &[]);
    assert!(matches!(&in_bar[..], [why] if why.starts_with("the stock stands inside its ")), "{in_bar:?}");
    assert!(said(bar(), &right, &[]).is_empty());
    let tube = Stock::Tube { center: [30.0, 25.0, 0.0], outer_radius: 25.0, inner_radius: 10.0, z_min: -30.0, z_max: 0.0 };
    assert!(said(tube, &right, &[]).is_empty());
    // What an earlier setup leaves is known by its box alone, which jaws on a machined profile stand
    // in: no line on the toolpath. A body that can't be read claims nothing either.
    let earlier: Stock = serde_json::from_value(serde_json::json!({"kind": "from_setup", "setup": "S0"})).unwrap();
    assert!(said(earlier, &wrong, &[]).is_empty());
    assert!(said(body(), &wrong, &[]).is_empty());
}

#[test]
fn v_jaws_on_a_bar_and_a_pin_in_a_tube_are_not_in_the_stock() {
    let dir = folder();
    let hash = write_vise(dir.path());
    let v = |a: [f64; 3]| Vec3::new(a[0], a[1], a[2]);
    let inside = |stock: Stock, min: [f64; 3], max: [f64; 3]| {
        let solid = solidcraft_kernel::box_solid(v(min), v(max)).unwrap();
        let solids = FixtureSolids {
            solids: vec![FixtureSolid { fixture: "vise".into(), body: format!("Jaw to {max:?} from {min:?}"), solid }],
            parallels: Vec::new(),
            findings: Vec::new(),
            unchecked: Vec::new(),
            as_drawn: Vec::new(),
            fitted: Vec::new(),
            copies: Vec::new(),
        };
        !stock_inside(&setup(stock, vise(&hash), plain()), &solids, &[], &|| false).is_empty()
    };
    let bar = || Stock::Cylinder { center: [0.0; 3], radius: 25.0, z_min: -30.0, z_max: 0.0 };
    // In a corner of the box around the bar, 5 mm each way: clear of the bar.
    assert!(!inside(bar(), [20.0, 20.0, -30.0], [40.0, 40.0, -10.0]));
    assert!(inside(bar(), [15.0, 15.0, -30.0], [40.0, 40.0, -10.0]));
    let tube = || Stock::Tube { center: [0.0; 3], outer_radius: 25.0, inner_radius: 15.0, z_min: -30.0, z_max: 0.0 };
    assert!(!inside(tube(), [-5.0, -5.0, -30.0], [5.0, 5.0, 0.0]), "a pin in the bore");
    assert!(inside(tube(), [-5.0, -20.0, -30.0], [5.0, 5.0, 0.0]));
}

#[test]
fn a_look_at_the_stock_stopped_in_its_last_body_is_not_kept() {
    let dir = folder();
    let hash = write_vise(dir.path());
    let v = |a: [f64; 3]| Vec3::new(a[0], a[1], a[2]);
    let solid = solidcraft_kernel::box_solid(v([10.0, 0.0, -20.0]), v([40.0, 10.0, -5.0])).unwrap();
    let solids = FixtureSolids {
        solids: vec![FixtureSolid { fixture: "vise".into(), body: "Jaw".into(), solid }],
        parallels: Vec::new(),
        findings: Vec::new(),
        unchecked: Vec::new(),
        as_drawn: Vec::new(),
        fitted: Vec::new(),
        copies: Vec::new(),
    };
    // No other test has this bar, so nothing of it is kept from one.
    let bar = Stock::Cylinder { center: [0.0; 3], radius: 23.5, z_min: -30.0, z_max: 0.0 };
    let st = setup(bar, vise(&hash), plain());
    let looks = std::cell::Cell::new(0);
    let stop = || looks.replace(looks.get() + 1) > 0;
    assert!(stock_inside(&st, &solids, &[], &stop).is_empty());
    assert_eq!(looks.get(), 2, "once before the only body and once after it");
    assert_eq!(stock_inside(&st, &solids, &[], &|| false).as_slice(), [("vise".to_string(), "Jaw".to_string())]);
}

/// Stock on the step of a stepped jaw stands in the jaw's one box, which kept every toolpath off it.
#[test]
fn the_room_over_a_stepped_jaws_step_is_free() {
    let dir = folder();
    let mut s = crate::Session::default();
    let mut run = |id: &str, p: serde_json::Value| s.execute(id, &p).unwrap_or_else(|e| panic!("{id} {p}: {e}"));
    // The test vise's jaws, each with a step 12 wide, 10 under its top, facing the stock.
    for (name, corner, size) in
        [("Body", [-60, -40, 0], [120, 130, 50]), ("Fixed", [-60, -20, 50], [120, 32, 40]), ("Moving", [-60, 38, 50], [120, 32, 40])]
    {
        let size = json!({"length": size[0], "width": size[1], "height": size[2], "corner": corner, "operation": "new_body", "body_name": name});
        run("solid.box", size);
    }
    for (name, y) in [("Fixed", 0), ("Moving", 38)] {
        let step = json!({"length": 120, "width": 12, "height": 10, "corner": [-60, y, 80], "operation": "cut", "targets": [name]});
        run("solid.box", step);
    }
    let path = dir.path().join("vise.step");
    run("file.export", json!({"path": path.to_string_lossy()}));
    let hash = sha256_hex(&std::fs::read(&path).unwrap());
    let config = FixtureConfig { grip: Some(10.0), ..plain() };
    let k = fixture_keepout(&setup(stock(), vise(&hash), config), &[], Some(dir.path()), None, &SAME_FRAME, &|| false);
    assert!(k.unchecked.is_empty(), "{:?}", k.unchecked);
    // The stock stands on the steps, held by the 10 over them.
    assert_eq!(k.boxes.len(), 5, "{:?}", k.boxes);
    let top = k.top().unwrap();
    let over = |low: f64| k.section(low, top, 0.0).iter().map(|(_, r)| rect(r)).any(|r| r.0 < 30.0 && r.2 > 30.0 && r.1 < 5.0 && r.3 > 5.0);
    assert!(!over(top - 9.0), "over the step is stock, not jaw");
    assert!(over(top - 11.0), "the step itself is jaw");
    assert!(k.boxes.iter().all(|b| b.piece != "Vise" || b.max[2] < top - 30.0));
}

/// A vise's bodies are read on every core: the same boxes in the same order as one after the other.
#[test]
fn a_vise_read_on_several_cores_has_the_same_boxes_in_the_same_order() {
    let dir = folder();
    let (def, _) = vise_with_housing(dir.path());
    let st = setup(stock(), def, plain());
    let read = |threads: usize| {
        manufacture_fixture_steps::let_go();
        solidcraft_cam_par::with_threads(threads, || read_keepout(&st, &[], (Some(dir.path()).into(), None), &SAME_FRAME, None, None, &|| false))
    };
    let one = read(1);
    assert!(one.unchecked.is_empty() && one.boxes.len() > 3, "{one:?}");
    for _ in 0..4 {
        assert_eq!(read(4), one);
    }
}

/// The vises are on the shop's shared folder, and a toolpath has read their files as it started: it
/// doesn't read one again whose content is the one kept, and does read any other.
#[test]
fn a_vise_file_read_as_the_toolpath_started_is_not_read_twice() {
    let dir = folder();
    let (def, _) = vise_with_housing(dir.path());
    let (path, hash, model) = (def.model.path.clone(), def.model.sha256.clone(), def.model.clone());
    let file = dir.path().join(&path);
    let st = setup(stock(), def, plain());
    let read = |files: &Stamps| read_keepout(&st, &[], (Library::read(Some(dir.path()), Some(files)), None), &SAME_FRAME, None, None, &|| false);
    let files = Stamps::read(dir.path(), [&model]);
    assert_eq!(files.model(&path), hash);
    let first = read(&files);
    assert!(first.unchecked.is_empty(), "{:?}", first.unchecked);
    // Changed once the toolpath has started: this one still keeps off the vise it started with.
    std::fs::write(&file, "another").unwrap();
    assert_eq!(read(&files), first);
    // The next one read the file as it is now, so it isn't taken for the one kept.
    let now = Stamps::read(dir.path(), [&model]);
    let next = read(&now);
    assert!(next.boxes.is_empty() && next.unchecked[0].1.contains("changed"), "{next:?}");
}

/// A through drill between the jaws, stopping over the vise's bed: the bed is open there, though
/// the housing behind the fixed jaw, one body with it, stands higher than the drill ends.
#[test]
fn the_open_bed_beside_a_vises_housing_is_free_and_a_nut_under_the_part_is_not() {
    let dir = folder();
    let (def, s) = vise_with_housing(dir.path());
    let mut st = setup(stock(), def, FixtureConfig { grip: Some(10.0), ..plain() });
    let k = fixture_keepout(&st, &[], Some(dir.path()), None, &SAME_FRAME, &|| false);
    assert!(k.unchecked.is_empty(), "{:?}", k.unchecked);
    let base: Vec<&KeepoutBox> = k.boxes.iter().filter(|b| b.piece == "Vise").collect();
    assert_eq!(base.len(), 3, "bed, housing and nut: {base:?}");
    let bed = base.iter().map(|b| b.min[2]).fold(f64::INFINITY, f64::min) + 50.0;
    let fixed = k.boxes.iter().find(|b| b.piece.contains("fixed")).unwrap();
    let (inner, x) = (fixed.max[1], (fixed.min[0] + fixed.max[0]) / 2.0);
    // Metal at `y` past the fixed jaw's face, `up` over the bed or higher, but no jaw.
    let metal =
        |y: f64, up: f64| base.iter().any(|b| b.min[0] < x && b.max[0] > x && b.min[1] < inner + y && b.max[1] > inner + y && b.max[2] > bed + up);
    assert!(!metal(5.0, 0.1) && metal(5.0, -0.1), "open down to the bed: {base:?}");
    assert!(metal(15.0, 21.0) && !metal(15.0, 22.0), "the nut");
    assert!(metal(-50.0, 28.0) && !metal(-50.0, 29.0), "the housing");
    // Seen along a tilted work plane, the bed is one box up to the housing's top.
    let one = |k: FixtureKeepout| k.boxes.iter().filter(|b| b.piece == "Vise").count();
    let side = wcs_to_work_plane([0.0; 3], [1.0, 0.0, 0.0], [0.0, -1.0, 0.0]).unwrap();
    assert_eq!(one(fixture_keepout(&st, &[], Some(dir.path()), None, &side, &|| false)), 2);
    // A fixture of the design's own is read the same way.
    let model = s.model.state().body("Body").unwrap().body.clone();
    st = Setup { workholding: Vec::new(), fixture_bodies: vec!["Own".into()], ..st };
    let own = fixture_keepout(&st, &[("Own".into(), model)], None, None, &SAME_FRAME, &|| false);
    assert_eq!((own.boxes.len(), own.names()), (2, vec!["Own".to_string()]), "{:?}", own.boxes);
}

/// `op`'s toolpath with the design's body `fixture` as the setup's fixture: its moves and the
/// findings that name the fixture.
fn made_round(s: &mut crate::Session, setup: &str, op: &str, fixture: &str) -> (Vec<[f64; 3]>, usize) {
    use crate::cmd::manufacture_toolpath::tests::run;
    run(s, "cam.setup.update", json!({"setup": setup, "fixture_bodies": [fixture]}));
    run(s, "cam.operation.generate", json!({"operation": op}));
    let made = run(s, "cam.toolpath", json!({"operation": op}));
    let moves: Vec<solidcraft_doc::manufacture::model::Move> = serde_json::from_value(made["toolpath"]["moves"].clone()).unwrap();
    let found = made["toolpath"]["findings"].as_array().cloned().unwrap_or_default();
    let mut at: Vec<[f64; 3]> = Vec::new();
    for m in &moves {
        let from = at.last().copied();
        at.push(m.to);
        // A drill cycle leaves the tool at the height it began from (G98).
        if let (solidcraft_doc::manufacture::model::MoveKind::Cycle { .. }, Some(from)) = (&m.kind, from) {
            at.push(from);
        }
    }
    (at, found.iter().filter(|f| f.to_string().contains(fixture)).count())
}

/// A contour just past the part's bottom, over an open bed with a housing standing behind the
/// part. As one box up to the housing's top the fixture has it all to itself; level by level the
/// contour goes round at its depth.
#[test]
fn a_contour_goes_past_the_parts_bottom_over_an_open_bed() {
    use crate::cmd::manufacture_toolpath::tests::{add_op, front_bottom_edge, passes, plate, run};
    let (mut s, setup) = plate();
    let mut block = |name: &str, corner: [f64; 3], size: [f64; 3]| {
        run(
            &mut s,
            "solid.box",
            json!({"length": size[0], "width": size[1], "height": size[2], "corner": corner, "operation": "new", "body_name": name}),
        );
    };
    block("Block", [-40.0, -40.0, -25.0], [140.0, 140.0, 37.0]);
    block("Bed", [-40.0, -40.0, -25.0], [140.0, 140.0, 20.0]);
    block("Housing", [-40.0, 70.0, -5.0], [140.0, 20.0, 17.0]);
    run(&mut s, "solid.combine", json!({"operation": "join", "target": "Bed", "tools": ["Housing"]}));
    let edge = front_bottom_edge(&s);
    let op = add_op(
        &mut s,
        &setup,
        json!({"kind": "three_axis", "strategy": "contour2d", "edges": [edge], "passes": passes(20.0, -1.0), "side": "outside"}),
    );
    let at_depth = |moves: &[[f64; 3]]| moves.iter().filter(|p| (p[2] + 1.0).abs() < 1e-6).count();
    let (before, _) = made_round(&mut s, &setup, &op, "Block");
    assert_eq!(at_depth(&before), 0, "one box: nothing at depth");
    let (after, said) = made_round(&mut s, &setup, &op, "Bed");
    assert!(at_depth(&after) >= 4 && said == 0, "{} at depth, {said} said", at_depth(&after));
    // The tool, 5 in radius, never lower than the housing over it.
    assert!(after.iter().all(|p| p[1] + 5.0 < 70.0 || p[2] >= 12.0));
}

/// Holes both sides of a bridge that is one body with the bed: both are drilled, and the way
/// between them goes over the bridge no lower than over a block of its height.
#[test]
fn a_rapid_between_holes_goes_over_a_bridge_that_is_one_with_the_bed() {
    use crate::cmd::manufacture_toolpath::tests::{add_op, face_named, run};
    let mut s = crate::Session::default();
    let block = |s: &mut crate::Session, name: &str, corner: [f64; 3], size: [f64; 3], how: Value| {
        let mut p = json!({"length": size[0], "width": size[1], "height": size[2], "corner": corner, "body_name": name});
        for (k, v) in how.as_object().unwrap() {
            p[k] = v.clone();
        }
        run(s, "solid.box", p);
    };
    let (new, cut_part) = (json!({"operation": "new"}), json!({"operation": "cut", "targets": ["Part"]}));
    // Two blocks on a thin web, the bridge standing over the web.
    block(&mut s, "Part", [0.0; 3], [60.0, 120.0, 20.0], new.clone());
    block(&mut s, "Gap", [-1.0, 40.0, 4.0], [62.0, 40.0, 17.0], cut_part);
    for y in [20.0, 100.0] {
        run(
            &mut s,
            "solid.cylinder",
            json!({"radius": 3, "height": 30, "base": [30, y, 25], "axis": [0, 0, -1], "operation": "cut", "targets": ["Part"]}),
        );
    }
    block(&mut s, "Block", [-40.0, -40.0, -25.0], [140.0, 200.0, 55.0], new.clone());
    block(&mut s, "Bed", [-40.0, -40.0, -25.0], [140.0, 200.0, 20.0], new.clone());
    block(&mut s, "Bridge", [-40.0, 55.0, -5.0], [140.0, 10.0, 35.0], new);
    block(&mut s, "Under", [-10.0, 50.0, -5.0], [80.0, 20.0, 13.0], json!({"operation": "cut", "targets": ["Bridge"]}));
    run(&mut s, "solid.combine", json!({"operation": "join", "target": "Bed", "tools": ["Bridge"]}));
    let mut drill = crate::cmd::manufacture_toolpath::tests::end_mill("T1");
    (drill["kind"], drill["diameter"], drill["shaft_diameter"]) = (json!("drill"), json!(6.0), json!(6.0));
    (drill["tip_angle"], drill["flutes"]) = (json!(2.0), json!(2));
    (drill["flute_length"], drill["shoulder_length"], drill["body_length"]) = (json!(60.0), json!(62.0), json!(65.0));
    run(&mut s, "cam.tools.add", json!({"tools": [drill]}));
    let around = json!({"op_number": 10, "part_bodies": ["Part"], "stock_around": {"side": 2.0, "top": 1.0, "bottom": 0.0}});
    let setup = run(&mut s, "cam.setup.create", around)["setup"].as_str().unwrap().to_string();
    let hole = |y: f64| {
        face_named(
            &s,
            |f| matches!(f, solidcraft_kernel::FaceSurface::Cylinder { origin, radius, .. } if (radius - 3.0).abs() < 1e-9 && (origin.y - y).abs() < 1e-6),
        )
    };
    let holes = [hole(20.0), hole(100.0)];
    let op = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "drill", "holes": holes, "cycle": {"cycle": "drill", "dwell_s": 0.0}}));
    // The lowest the drill is, its side counted, on the way over the bridge.
    let over = |moves: &[[f64; 3]]| {
        let low = |p: &[[f64; 3]]| {
            let (a, b) = (p[0], p[1]);
            (0..=200)
                .map(|i| f64::from(i) / 200.0)
                .map(|t| [0, 1, 2].map(|k| a[k] + t * (b[k] - a[k])))
                .filter(|q| q[1] > 52.0 && q[1] < 68.0)
                .map(|q| q[2])
                .fold(f64::INFINITY, f64::min)
        };
        moves.windows(2).map(low).fold(f64::INFINITY, f64::min)
    };
    let (before, said_before) = made_round(&mut s, &setup, &op, "Block");
    let (after, said) = made_round(&mut s, &setup, &op, "Bed");
    assert!(said_before > 0 && said == 0, "a drill in a block: {said_before}, over an open bed: {said}");
    assert!(over(&after).is_finite() && over(&after) >= 30.0, "{after:?}");
    assert!(over(&after) >= over(&before) - 1e-9 || !over(&before).is_finite(), "{} before, {} after", over(&before), over(&after));
}
