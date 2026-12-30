use solidcraft_cam_model::{FixtureKind, ModelRef, Mount, PartPoint, Stock, ZeroGeometry, ZeroPick};

use super::*;
use crate::place;

const X: [f64; 3] = [1.0, 0.0, 0.0];
const Z: [f64; 3] = [0.0, 0.0, 1.0];

fn frame(origin: [f64; 3], x_axis: [f64; 3], z_axis: [f64; 3]) -> Frame {
    Frame { origin, x_axis, z_axis }
}

/// A block with nothing on it, its bottom at 0 and its top at 10.
fn block(id: &str) -> FixtureUse {
    let def = FixtureDef {
        proshop: None,
        id: id.into(),
        name: id.into(),
        kind: FixtureKind::Custom,
        source: "made up".into(),
        model: ModelRef { path: "block.step".into(), sha256: "0".repeat(64) },
        parts: vec![],
        slide: None,
        jaw_sets: vec![],
        seat: None,
        mounts: vec![],
        stations: vec![],
        min_grip: None,
        dovetail: None,
        configs: vec![],
        datums: vec![],
        nickname: None,
    };
    FixtureUse {
        id: String::new(),
        def,
        config: serde_json::from_str("{}").expect("a plain one"),
        at: None,
        offset: None,
        idle: false,
        group: None,
        joined: None,
        joint: None,
        piece: None,
        jaws: None,
    }
}

/// By its bottom, at (5, 5, 0) looking down.
const BOTTOM: Frame = Frame { origin: [5.0, 5.0, 0.0], x_axis: X, z_axis: [0.0, 0.0, -1.0] };

fn joint(target: Frame) -> PieceJoint {
    PieceJoint { own: BOTTOM, to: None, target, offset: [0.0; 3], angle: 0.0, flip: false }
}

fn on_part(target: Frame) -> PieceJoint {
    let face = |name: &str| ZeroPick::Stock { geometry: ZeroGeometry::Face { name: name.into() } };
    let to = PartPoint { to: face("+z"), facing: face("+z"), near: None, along: X, out: Z };
    PieceJoint { to: Some(to), ..joint(target) }
}

fn stock() -> Stock {
    Stock::Box { min: [0.0, 0.0, -20.0], max: [100.0, 60.0, 0.0], tenon: None }
}

fn near(a: [f64; 3], b: [f64; 3]) {
    assert!(a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-9), "{a:?} is not {b:?}");
}

/// Where point `p` of fixture `id`'s model is, in the WCS.
fn at(uses: &[FixtureUse], id: &str, p: [f64; 3]) -> [f64; 3] {
    let placed = place(uses, &stock(), None).expect("placed");
    let f = placed.fixtures.iter().find(|f| f.id == id).expect("there");
    let q = rigid(&f.frame, "place").expect("square").point(Vec3::new(p[0], p[1], p[2]));
    [q.x, q.y, q.z]
}

#[test]
fn the_two_points_meet_facing_each_other() {
    let mut uses = [FixtureUse { joint: Some(on_part(frame([40.0, 30.0, 0.0], X, Z))), ..block("clamp") }];
    settle(&mut uses);
    near(at(&uses, "clamp", [5.0, 5.0, 0.0]), [40.0, 30.0, 0.0]);
    // It stands on the face, not in it.
    near(at(&uses, "clamp", [5.0, 5.0, 10.0]), [40.0, 30.0, 10.0]);
    if let Some(j) = uses[0].joint.as_mut() {
        (j.offset, j.angle) = ([2.0, 3.0, 4.0], 90.0);
    }
    settle(&mut uses);
    near(at(&uses, "clamp", [5.0, 5.0, 0.0]), [42.0, 33.0, 4.0]);
    let along_x = at(&uses, "clamp", [6.0, 5.0, 0.0]);
    near(along_x, [42.0, 34.0, 4.0]);
    if let Some(j) = uses[0].joint.as_mut() {
        j.flip = true;
    }
    settle(&mut uses);
    near(at(&uses, "clamp", [5.0, 5.0, 10.0]), [42.0, 33.0, -6.0]);
}

#[test]
fn on_a_side_face_it_stands_out_of_that() {
    let side = looking_out([100.0, 30.0, -10.0], X, [0.0, 1.0, 0.0]).expect("a frame");
    let mut uses = [FixtureUse { joint: Some(on_part(side)), ..block("clamp") }];
    settle(&mut uses);
    near(at(&uses, "clamp", [5.0, 5.0, 10.0]), [110.0, 30.0, -10.0]);
}

#[test]
fn a_direction_square_to_the_face_still_gives_one() {
    let f = looking_out([0.0; 3], Z, Z).expect("a frame");
    near(f.z_axis, Z);
    assert!(rigid(&f, "joint").is_ok());
    assert!(looking_out([0.0; 3], [0.0; 3], X).is_err());
}

/// A clamp on the side of a plate goes where the plate goes, by the place kept for older builds too.
#[test]
fn a_piece_on_a_piece_moves_with_it() {
    let on = Mount { fixture: "plate".into(), station: 1, turn: QuarterTurn::R90, at: Some(Frame::IDENTITY) };
    let mut clamp = FixtureUse { joint: Some(joint(frame([50.0, 20.0, 10.0], X, Z))), ..block("clamp") };
    clamp.config.on = Some(on);
    let mut uses = [FixtureUse { at: Some(frame([200.0, 0.0, -50.0], X, Z)), ..block("plate") }, clamp];
    settle(&mut uses);
    near(at(&uses, "clamp", [5.0, 5.0, 0.0]), [250.0, 20.0, -40.0]);
    // An older build reads no joint.
    let plain = uses.clone().map(|u| FixtureUse { joint: None, ..u });
    near(at(&plain, "clamp", [5.0, 5.0, 0.0]), [250.0, 20.0, -40.0]);
}

#[test]
fn settling_again_keeps_the_numbers() {
    let mut uses = [FixtureUse { joint: Some(PieceJoint { angle: 31.0, ..on_part(frame([40.0, 30.0, 0.0], X, Z)) }), ..block("clamp") }];
    settle(&mut uses);
    let was = uses[0].at;
    if let Some(j) = uses[0].joint.as_mut() {
        j.target.origin[0] += 1e-9;
    }
    settle(&mut uses);
    assert_eq!(uses[0].at, was);
    if let Some(j) = uses[0].joint.as_mut() {
        j.target.origin[0] += 0.01;
    }
    settle(&mut uses);
    assert_ne!(uses[0].at, was);
}

#[test]
fn the_nearest_quarter_turn_is_taken() {
    let j = on_part(frame([40.0, 30.0, 0.0], X, Z));
    let standing = |a: f64| frame_of(&model_place(&PieceJoint { angle: a, ..j.clone() }).expect("a place"));
    for (stands, turn) in [(0.0, 0.0), (100.0, 90.0), (170.0, 180.0), (-80.0, 270.0)] {
        assert_eq!(nearest_turn(&j, &standing(stands)), Ok(turn), "standing at {stands}");
    }
}

#[test]
fn a_clamp_on_the_part_is_not_what_a_new_plate_stands_beside() {
    let mut uses = [FixtureUse { joint: Some(on_part(frame([40.0, 30.0, 0.0], X, Z))), ..block("clamp") }, block("plate")];
    let alone = place(&uses[1..], &stock(), None).expect("placed").fixtures[0].frame;
    settle(&mut uses);
    let both = place(&uses, &stock(), None).expect("placed");
    assert_eq!(both.fixtures[1].frame, alone);
}
