//! A stepped jaw's boxes hold all its metal and leave the room over its step free.

use solidcraft_math::Vec3;

use super::*;

fn block(low: [f64; 3], high: [f64; 3]) -> Body {
    solidcraft_kernel::box_solid(Vec3::from(low), Vec3::from(high)).unwrap()
}

fn with(op: BoolOp, a: &Body, b: &Body) -> Body {
    solidcraft_kernel::boolean(a, b, op).unwrap().unwrap()
}

fn of(body: &Body) -> Vec<Corners> {
    let b = body.exact_bounds().unwrap();
    boxes(body, ([b.min.x, b.min.y, b.min.z], [b.max.x, b.max.y, b.max.z]), &|| false)
}

fn near(a: &Corners, b: Corners) -> bool {
    (0..3).all(|k| (a.0[k] - b.0[k]).abs() < 1e-6 && (a.1[k] - b.1[k]).abs() < 1e-6)
}

/// 150 long, 40 thick, 50 high, its front 15 stepped down to 30.
fn stepped() -> Body {
    with(BoolOp::Cut, &block([0.0; 3], [150.0, 40.0, 50.0]), &block([-1.0, 25.0, 30.0], [151.0, 41.0, 51.0]))
}

#[test]
fn a_step_is_two_boxes_and_a_plain_jaw_is_one() {
    let found = of(&stepped());
    assert_eq!(found.len(), 2, "{found:?}");
    assert!(near(&found[0], ([0.0; 3], [150.0, 40.0, 30.0])) && near(&found[1], ([0.0, 0.0, 30.0], [150.0, 25.0, 50.0])), "{found:?}");
    assert_eq!(of(&block([0.0; 3], [150.0, 40.0, 50.0])).len(), 1);
}

#[test]
fn bolt_holes_and_their_counterbores_are_no_steps() {
    // Two holes straight down with a counterbore, in a plain jaw and in the stepped one.
    let up = Vec3::new(0.0, 0.0, 1.0);
    let hole = |jaw: Body, x: f64| {
        let through = solidcraft_kernel::cylinder(Vec3::new(x, 12.0, -1.0), up, 5.0, 60.0).unwrap();
        let bore = solidcraft_kernel::cylinder(Vec3::new(x, 12.0, 40.0), up, 9.0, 20.0).unwrap();
        with(BoolOp::Cut, &with(BoolOp::Cut, &jaw, &through), &bore)
    };
    let plain = hole(hole(block([0.0; 3], [150.0, 40.0, 50.0]), 40.0), 110.0);
    assert_eq!(of(&plain).len(), 1);
    let found = of(&hole(hole(stepped(), 40.0), 110.0));
    assert_eq!(found.len(), 2, "{found:?}");
    assert!(near(&found[1], ([0.0, 0.0, 30.0], [150.0, 25.0, 50.0])), "{found:?}");
}

#[test]
fn two_posts_on_one_jaw_are_a_box_each_and_the_metal_is_all_held() {
    let jaw = with(BoolOp::Cut, &block([0.0; 3], [150.0, 40.0, 50.0]), &block([50.0, -1.0, 30.0], [100.0, 41.0, 51.0]));
    let found = of(&jaw);
    assert_eq!(found.len(), 3, "{found:?}");
    let held: f64 = found.iter().map(|(a, b)| (0..3).map(|k| b[k] - a[k]).product::<f64>()).sum();
    assert!((held - jaw.volume_at(0.0).unwrap()).abs() < 1e-3);
}

#[test]
fn a_jaw_lying_at_an_angle_is_one_box() {
    // Seen along a tilted work plane no face lies level.
    let (c, n) = (0.8, 0.6);
    let m = [[1.0, 0.0, 0.0, 0.0], [0.0, c, n, 0.0], [0.0, -n, c, 0.0], [0.0, 0.0, 0.0, 1.0]];
    assert_eq!(of(&solidcraft_kernel::transform_matrix(&stepped(), m).unwrap()).len(), 1);
}

#[test]
fn a_jaw_split_before_is_not_split_again_wherever_it_slides() {
    let jaw = with(BoolOp::Cut, &block([0.0; 3], [141.0, 43.0, 53.0]), &block([-1.0, 25.0, 30.0], [142.0, 44.0, 54.0]));
    let whole = ([0.0; 3], [141.0, 43.0, 53.0]);
    // Stopped: the whole jaw, and that is not kept.
    assert_eq!(boxes(&jaw, whole, &|| true), vec![whole]);
    assert!(kept(&jaw, whole).is_none());
    let found = boxes(&jaw, whole, &|| false);
    assert_eq!(found.len(), 2, "{found:?}");
    assert_eq!(kept(&jaw, whole), Some(found));
    // Slid 8 along and 2 up: its boxes go with it.
    let there = kept(&slid(&jaw, [8.0, 0.0, 2.0]), ([8.0, 0.0, 2.0], [149.0, 43.0, 55.0])).unwrap();
    assert!(near(&there[0], ([8.0, 0.0, 2.0], [149.0, 43.0, 32.0])) && near(&there[1], ([8.0, 0.0, 32.0], [149.0, 25.0, 55.0])), "{there:?}");
    // Another jaw in the same box, its step deeper, is another jaw.
    let deeper = with(BoolOp::Cut, &block([0.0; 3], [141.0, 43.0, 53.0]), &block([-1.0, 20.0, 30.0], [142.0, 44.0, 54.0]));
    assert!(kept(&deeper, whole).is_none());
}

/// `body` slid by `by`, as the setup puts a jaw where it stands.
fn slid(body: &Body, by: [f64; 3]) -> Body {
    let m = [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [by[0], by[1], by[2], 1.0]];
    solidcraft_kernel::transform_matrix(body, m).unwrap()
}

#[test]
fn a_jaw_with_bolt_holes_is_known_again_too() {
    let mut jaw = stepped();
    for x in [20.0, 55.0, 95.0, 130.0] {
        let hole = |at: [f64; 3], along: [f64; 3], r: f64| solidcraft_kernel::cylinder(Vec3::from(at), Vec3::from(along), r, 60.0).unwrap();
        jaw = with(BoolOp::Cut, &jaw, &hole([x, 10.0, -1.0], [0.0, 0.0, 1.0], 5.0));
        jaw = with(BoolOp::Cut, &jaw, &hole([x, 10.0, 40.0], [0.0, 0.0, 1.0], 8.0));
        jaw = with(BoolOp::Cut, &jaw, &hole([x, -1.0, 15.0], [0.0, 1.0, 0.0], 3.0));
    }
    let at = |by: [f64; 3]| (by, [150.0 + by[0], 40.0 + by[1], 50.0 + by[2]]);
    let (here, there) = ([3.7, -2.9, 0.1], [11.0, -4.0, 0.1]);
    for (name, body, by, known) in [
        ("placed", slid(&jaw, here), here, false),
        ("placed again", slid(&jaw, here), here, true),
        ("slid along", slid(&jaw, there), there, true),
    ] {
        let whole = at(by);
        assert_eq!(kept(&body, whole).is_some(), known, "{name}");
        let start = std::time::Instant::now();
        let n = boxes(&body, whole, &|| false).len();
        println!("{name}: {n} boxes in {:?}, {} faces", start.elapsed(), body.face_count());
        assert_eq!(n, 2, "{name}");
    }
}
