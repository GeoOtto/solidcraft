use super::*;

/// A vise's fixed jaw face at y = 0 facing +y, 40 wide (x -20..20), 50 tall above the floor at
/// z = 10, which runs from the jaw out to y = 150.
fn jaw() -> FlatFace {
    FlatFace {
        point: [0.0, 0.0, 30.0],
        normal: [0.0, 1.0, 0.0],
        corners: vec![[-20.0, 0.0, 10.0], [20.0, 0.0, 10.0], [20.0, 0.0, 60.0], [-20.0, 0.0, 60.0]],
    }
}

fn floor() -> FlatFace {
    FlatFace {
        point: [0.0, 50.0, 10.0],
        normal: [0.0, 0.0, 1.0],
        corners: vec![[-20.0, 0.0, 10.0], [20.0, 0.0, 10.0], [20.0, 150.0, 10.0], [-20.0, 150.0, 10.0]],
    }
}

fn near(a: [f64; 3], b: [f64; 3]) -> bool {
    a.iter().zip(b).all(|(p, q)| (p - q).abs() < 1e-9)
}

#[test]
fn a_seat_sits_on_the_floor_at_the_jaw_face_middle() {
    let s = seat_from_faces(&jaw(), &floor()).expect("seat");
    assert!(near(s.seat.frame.origin, [0.0, 0.0, 10.0]), "{:?}", s.seat.frame.origin);
    assert!(near(s.seat.frame.z_axis, [0.0, 0.0, 1.0]));
    assert!(near(s.slide_axis, [0.0, 1.0, 0.0]));
    // y = z × x, so x = y × z.
    assert!(near(s.seat.frame.x_axis, [1.0, 0.0, 0.0]));
    assert!((s.seat.jaw_height - 50.0).abs() < 1e-9);
    assert_eq!(s.seat.jaw_width.map(|w| (w * 1e6).round() / 1e6), Some(40.0));
    // The fixture check takes it as a vise's seat and slide.
    let r = crate::place::rigid(&s.seat.frame, "seat").expect("a frame");
    assert!(r.y.dist(Vec3::new(0.0, 1.0, 0.0)) < 1e-12);
}

#[test]
fn turning_a_seat_puts_the_fixed_jaw_on_the_other_side() {
    let s = seat_turned(seat_from_faces(&jaw(), &floor()).expect("seat"));
    assert!(near(s.seat.frame.x_axis, [-1.0, 0.0, 0.0]));
    // The jaw still opens the way the model's does: now along the seat's -Y.
    assert!(near(s.slide_axis, [0.0, 1.0, 0.0]));
    let r = crate::place::rigid(&s.seat.frame, "seat").expect("a frame");
    assert!(r.y.dist(Vec3::new(0.0, -1.0, 0.0)) < 1e-12, "Y turns with X");
    assert!(near(seat_turned(s).seat.frame.x_axis, [1.0, 0.0, 0.0]));
}

#[test]
fn a_vises_drawn_opening_is_the_gap_between_its_jaw_faces() {
    let moving = FlatFace { point: [0.0, 50.0, 30.0], normal: [0.0, -1.0, 0.0], corners: vec![[-20.0, 50.0, 10.0], [20.0, 50.0, 60.0]] };
    assert!((model_opening(&jaw(), &moving).expect("opening") - 50.0).abs() < 1e-9);
    // Closed jaws; a face that looks the same way as the fixed jaw's; one behind it.
    assert_eq!(model_opening(&jaw(), &FlatFace { point: [0.0, 0.0, 30.0], ..moving.clone() }), Ok(0.0));
    assert!(model_opening(&jaw(), &FlatFace { normal: [0.0, 1.0, 0.0], ..moving.clone() }).expect_err("same way").contains("face the fixed"));
    assert!(model_opening(&jaw(), &FlatFace { point: [0.0, -30.0, 30.0], ..moving }).expect_err("behind").contains("behind"));
}

#[test]
fn a_seat_needs_square_faces_that_face_each_other() {
    // Half a degree is allowed, one degree is not.
    let tilt = |deg: f64| FlatFace { normal: [0.0, deg.to_radians().cos(), deg.to_radians().sin()], ..jaw() };
    assert!(seat_from_faces(&tilt(0.4), &floor()).is_ok());
    assert!(seat_from_faces(&tilt(1.0), &floor()).expect_err("1° off").contains("square"));
    // The back of the jaw (facing away from the floor).
    let back = FlatFace { normal: [0.0, -1.0, 0.0], ..jaw() };
    assert!(seat_from_faces(&back, &floor()).expect_err("back").contains("jaw face"));
    // A base whose top runs on under the fixed jaw: still only its front face is the jaw face.
    let under_jaw = FlatFace { corners: vec![[-20.0, -40.0, 10.0], [20.0, -40.0, 10.0], [20.0, 150.0, 10.0], [-20.0, 150.0, 10.0]], ..floor() };
    assert!(seat_from_faces(&jaw(), &under_jaw).is_ok());
    assert!(seat_from_faces(&back, &under_jaw).expect_err("back over a long base").contains("jaw face"));
    // The floor's underside.
    let under = FlatFace { normal: [0.0, 0.0, -1.0], ..floor() };
    assert!(seat_from_faces(&jaw(), &under).expect_err("underside").contains("floor"));
    // Not a direction, no corners.
    assert!(seat_from_faces(&FlatFace { normal: [0.0; 3], ..jaw() }, &floor()).is_err());
    assert!(seat_from_faces(&FlatFace { corners: Vec::new(), ..jaw() }, &floor()).is_err());
    assert!(seat_from_faces(&FlatFace { point: [f64::NAN, 0.0, 0.0], ..jaw() }, &floor()).is_err());
}

fn top() -> FlatFace {
    FlatFace { point: [0.0, 0.0, 100.0], normal: [0.0, 0.0, 1.0], corners: vec![[-200.0, -50.0, 100.0], [200.0, 50.0, 100.0]] }
}

fn hole(x: f64, y: f64) -> HoleAxis {
    HoleAxis { origin: [x, y, 0.0], axis: [0.0, 0.0, -1.0] }
}

#[test]
fn one_hole_gives_its_centre_and_four_give_their_middle() {
    let one = station_from_holes(&top(), &[hole(48.0, 48.0)]).expect("one");
    assert!(near(one.frame.origin, [48.0, 48.0, 100.0]));
    assert!(near(one.frame.x_axis, [1.0, 0.0, 0.0]) && near(one.frame.z_axis, [0.0, 0.0, 1.0]));
    assert!(one.warnings.is_empty());
    // A 96 x 96 square of studs: the station is its middle.
    let four = station_from_holes(&top(), &[hole(48.0, 48.0), hole(144.0, 48.0), hole(144.0, -48.0), hole(48.0, -48.0)]).expect("four");
    assert!(near(four.frame.origin, [96.0, 0.0, 100.0]), "{:?}", four.frame.origin);
    assert!(four.warnings.is_empty(), "{:?}", four.warnings);
    // Any order of the corners.
    let mixed = station_from_holes(&top(), &[hole(48.0, 48.0), hole(144.0, -48.0), hole(144.0, 48.0), hole(48.0, -48.0)]).expect("mixed");
    assert!(mixed.warnings.is_empty());
}

#[test]
fn four_holes_off_a_rectangle_and_tilted_holes_are_said() {
    let off =
        station_from_holes(&top(), &[hole(48.0, 48.0), hole(144.0, 48.0), hole(150.0, -48.0), hole(48.0, -48.0)]).expect("warns, never refuses");
    assert!(off.warnings.iter().any(|w| w.contains("rectangle")), "{:?}", off.warnings);
    let twice = station_from_holes(&top(), &[hole(48.0, 48.0), hole(48.0, 48.0)]).expect("warns");
    assert!(twice.warnings.iter().any(|w| w.contains("same centre")));
    let tilted = HoleAxis { origin: [0.0; 3], axis: [1f64.to_radians().sin(), 0.0, 1f64.to_radians().cos()] };
    assert!(station_from_holes(&top(), &[tilted]).expect_err("tilted").contains("square"));
    assert!(station_from_holes(&top(), &[]).is_err());
    assert!(station_from_holes(&top(), &[hole(0.0, 0.0); 5]).is_err());
}

#[test]
fn a_station_on_a_wall_lays_x_along_the_model_y() {
    let wall = FlatFace { point: [10.0, 0.0, 0.0], normal: [1.0, 0.0, 0.0], corners: vec![[10.0, 0.0, 0.0]] };
    let s = station_from_holes(&wall, &[HoleAxis { origin: [0.0, 5.0, 5.0], axis: [1.0, 0.0, 0.0] }]).expect("wall");
    assert!(near(s.frame.origin, [10.0, 5.0, 5.0]));
    assert!(near(s.frame.x_axis, [0.0, 1.0, 0.0]));
}

#[test]
fn proshop_links_are_https_and_short() {
    assert!(proshop_link_is_valid("https://millmold.adionsystems.com/procnc/fixtures/FX-12"));
    for bad in
        ["http://millmold.adionsystems.com/x", "https://", "https:///x", "javascript:alert(1)", "https://a b", "https://a\n", "file:///c:/x", ""]
    {
        assert!(!proshop_link_is_valid(bad), "{bad:?}");
    }
    assert!(!proshop_link_is_valid(&format!("https://a/{}", "x".repeat(MAX_LINK_CHARS))));
}

#[test]
fn a_turned_vise_has_its_fixed_jaw_at_the_back() {
    let found = seat_from_faces(&jaw(), &floor()).expect("seat");
    let vise = |f: SeatFound| solidcraft_cam_model::FixtureDef {
        seat: Some(f.seat),
        slide: Some(solidcraft_cam_model::Slide { axis: f.slide_axis, model_opening: 0.0, open_max: 100.0, centering: false }),
        ..crate::tests::plate()
    };
    assert_eq!(fixed_jaw_at_back(&vise(found)), Some(false), "as measured: the jaw opens along the seat's +Y");
    assert_eq!(fixed_jaw_at_back(&vise(seat_turned(found))), Some(true));
    assert_eq!(fixed_jaw_at_back(&crate::tests::plate()), None);
}

#[test]
fn the_library_check_names_what_a_fixture_still_lacks() {
    use solidcraft_cam_model::{DatumKind, FixtureDatum, JawSet};
    let at = Frame { origin: [0.0; 3], x_axis: [1.0, 0.0, 0.0], z_axis: [0.0, 0.0, 1.0] };
    let datum = |name: &str, on_fixed_jaw: bool| FixtureDatum { id: name.to_lowercase(), name: name.into(), kind: DatumKind::Plane, frame: at, moves_with_jaw: false, on_fixed_jaw };
    // A bare vise lacks all of it; a plate lacks its link and zero points only.
    let mut v = crate::tests::vise();
    assert_eq!(
        library_gaps(&v),
        [
            "no ProShop record is linked",
            "no zero points (fixed jaw face, bed, middle of the jaws)",
            "no jaw versions (gripper, dovetail or soft jaws)"
        ]
    );
    assert_eq!(library_gaps(&crate::tests::plate()), ["no ProShop record is linked", "no zero points"]);
    // Zero points count for a place by name (any case), or for the fixed jaw by riding it.
    v.proshop = Some("https://proshop.example/fx/1".into());
    v.datums = vec![datum("Jaw face", true)];
    assert_eq!(library_gaps(&v), ["no zero point on the bed", "no zero point in the middle of the jaws", "no jaw versions (gripper, dovetail or soft jaws)"]);
    v.datums.push(datum("Vise bed (under the parallels)", false));
    v.datums.push(datum("CENTER of the jaws", false));
    v.jaw_sets.push(JawSet {
        name: "gripper".into(),
        fixed_bodies: vec![],
        moving_bodies: vec![],
        seat: None,
        grips: Default::default(),
        model: None,
        frame: None,
        replaces: vec![],
        grip_inset: Default::default(),
        pair: None,
    });
    assert!(library_gaps(&v).is_empty(), "{:?}", library_gaps(&v));
    v.datums[0] = datum("Fixed jaw", false);
    assert!(library_gaps(&v).is_empty(), "named, it counts as well");
}

#[test]
fn a_click_past_a_round_faces_mouth_is_down_the_hole_and_one_on_a_boss_or_beside_it_is_not() {
    let hole = HoleAxis { origin: [10.0, 0.0, 99.0], axis: [0.0, 0.0, -1.0] };
    let down = [0.0, 0.1, -1.0];
    // A counterbore 8 in radius from z 20 down to its floor at 14.
    let walls = [[18.0, 0.0, 20.0], [18.0, 0.0, 14.0]];
    assert!(went_down_hole(&hole, 8.0, &walls, [15.0, 0.0, 14.0], down));
    // The face round its mouth, and the top of a round boss with the same wall.
    assert!(!went_down_hole(&hole, 8.0, &walls, [19.0, 0.0, 20.0], down));
    assert!(!went_down_hole(&hole, 8.0, &walls, [15.0, 0.0, 20.0], down));
    // From the other side the boss's top is the hole's floor: seen from below it is down it.
    assert!(went_down_hole(&hole, 8.0, &walls, [15.0, 0.0, 20.0], [0.0, 0.0, 1.0]));
    assert!(!went_down_hole(&hole, 8.0, &[], [15.0, 0.0, 14.0], down) && !went_down_hole(&hole, f64::NAN, &walls, [15.0, 0.0, 14.0], down));
}

#[test]
fn a_rounded_corner_does_not_go_all_the_way_round_and_a_hole_does() {
    let axis = HoleAxis { origin: [10.0, 0.0, 0.0], axis: [0.0, 0.0, -2.0] };
    // A hole's rims: each a circle that ends where it starts, or two halves.
    let rims = [[[18.0, 0.0, 20.0], [18.0, 0.0, 20.0]], [[18.0, 0.0, 14.0], [2.0, 0.0, 14.0]], [[2.0, 0.0, 14.0], [18.0, 0.0, 14.0]]];
    assert!(goes_round(&axis, &rims));
    // Out through a sloping face: the rim's halves end at two heights, on two sides.
    assert!(goes_round(&axis, &[[[18.0, 0.0, 20.0], [2.0, 0.0, 14.0]]]));
    // A rounded corner stops at the plate's sides, along its axis.
    assert!(!goes_round(&axis, &[rims[0], [[18.0, 0.0, 20.0], [18.0, 0.0, 0.0]]]));
    assert!(!goes_round(&HoleAxis { axis: [0.0; 3], ..axis }, &rims));

    let up = HoleAxis { origin: [10.0, 0.0, 7.0], axis: [0.0, 0.0, 1.0] };
    assert!(same_round((&axis, 8.0), (&up, 8.0), SAME_ROUND));
    assert!(!same_round((&axis, 8.0), (&up, 5.0), SAME_ROUND));
    assert!(!same_round((&axis, 8.0), (&HoleAxis { origin: [11.0, 0.0, 7.0], ..up }, 8.0), SAME_ROUND));
    // Two halves of one hole drawn free-form, each fitted by itself.
    let half = HoleAxis { origin: [10.001, 0.0, 7.0], ..up };
    assert!(!same_round((&axis, 8.0), (&half, 8.001), SAME_ROUND));
    assert!(same_round((&axis, 8.0), (&half, 8.001), 0.00254));
}

/// Drawn as a maker's model often is: the jaws open along Z, their faces at z 75 and 145.
#[test]
fn a_self_centering_vise_has_its_seat_on_the_middle_line() {
    let face =
        Seat { frame: Frame { origin: [35.0, 111.0, 75.0], x_axis: [-1.0, 0.0, 0.0], z_axis: [0.0, 1.0, 0.0] }, jaw_height: 30.0, jaw_width: None };
    let slide = solidcraft_cam_model::Slide { axis: [0.0, 0.0, 1.0], model_opening: 70.0, open_max: 70.0, centering: false };
    let middle = seat_centered(face, &slide, true);
    assert!((middle.frame.origin[2] - 110.0).abs() < 1e-9 && middle.frame.origin[..2] == face.frame.origin[..2], "{middle:?}");
    let back = seat_centered(middle, &slide, false);
    assert!((back.frame.origin[2] - 75.0).abs() < 1e-9 && back.jaw_height == face.jaw_height, "{back:?}");
}

#[test]
fn the_joint_point_nearest_the_middle_that_is_free_is_taken_first() {
    let at = |x: f64, y: f64| Frame { origin: [x, y, 50.0], x_axis: [1.0, 0.0, 0.0], z_axis: [0.0, 0.0, 1.0] };
    // A riser's row of three, its middle one last in the list.
    let row = [at(0.0, 0.0), at(300.0, 0.0), at(150.0, 0.0)];
    assert_eq!(nearest_the_middle(&row, |_| true), Some(2));
    // The middle one taken: the ends are as near, so the first of them.
    assert_eq!(nearest_the_middle(&row, |i| i != 2), Some(0));
    assert_eq!(nearest_the_middle(&row, |_| false), None);
    // Two: neither is the middle.
    assert_eq!(nearest_the_middle(&row[..2], |_| true), Some(0));
    assert_eq!(nearest_the_middle(&[], |_| true), None);
}
