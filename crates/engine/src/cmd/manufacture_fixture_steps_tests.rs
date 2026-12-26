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
fn a_jaw_split_before_is_not_split_again() {
    let jaw = with(BoolOp::Cut, &block([0.0; 3], [141.0, 43.0, 53.0]), &block([-1.0, 25.0, 30.0], [142.0, 44.0, 54.0]));
    let whole = ([0.0; 3], [141.0, 43.0, 53.0]);
    // Stopped: the whole jaw, and that is not kept.
    assert_eq!(boxes(&jaw, whole, &|| true), vec![whole]);
    assert!(kept(true, &jaw, whole).is_none());
    let found = boxes(&jaw, whole, &|| false);
    assert_eq!(found.len(), 2, "{found:?}");
    assert_eq!(kept(true, &jaw, whole), Some(found));
    // What it was as a jaw is no answer for it as a plain body.
    assert!(kept(false, &jaw, whole).is_none());
    // Another jaw in the same box, its step deeper, is another jaw.
    let deeper = with(BoolOp::Cut, &block([0.0; 3], [141.0, 43.0, 53.0]), &block([-1.0, 20.0, 30.0], [142.0, 44.0, 54.0]));
    assert!(kept(true, &deeper, whole).is_none());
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
    for (name, body, by, known) in
        [("placed", slid(&jaw, here), here, false), ("placed again", slid(&jaw, here), here, true), ("moved", slid(&jaw, there), there, false)]
    {
        let whole = at(by);
        assert_eq!(kept(true, &body, whole).is_some(), known, "{name}");
        let start = std::time::Instant::now();
        let n = boxes(&body, whole, &|| false).len();
        println!("{name}: {n} boxes in {:?}, {} faces", start.elapsed(), body.face_count());
        assert_eq!(n, 2, "{name}");
    }
}

fn whole(body: &Body) -> Corners {
    let b = body.exact_bounds().unwrap();
    ([b.min.x, b.min.y, b.min.z], [b.max.x, b.max.y, b.max.z])
}

/// A vise's body: a bed 100 x 300 x 60 with a housing 28 over it at one end, a round boss on the
/// bed, a slot down the middle and rows of bolt holes.
fn bed(holes: usize) -> Body {
    let up = Vec3::new(0.0, 0.0, 1.0);
    let mut b = with(BoolOp::Union, &block([0.0; 3], [100.0, 300.0, 60.0]), &block([0.0, 250.0, 60.0], [100.0, 300.0, 88.0]));
    b = with(BoolOp::Union, &b, &solidcraft_kernel::cylinder(Vec3::new(20.0, 100.0, 50.0), up, 8.0, 25.0).unwrap());
    b = with(BoolOp::Cut, &b, &block([40.0, -1.0, 20.0], [60.0, 240.0, 61.0]));
    for i in 0..holes {
        let (x, y) = ([10.0, 90.0][i % 2], 15.0 + 230.0 * (i / 2) as f64 / (holes / 2) as f64);
        b = with(BoolOp::Cut, &b, &solidcraft_kernel::cylinder(Vec3::new(x, y, 30.0), up, 3.0, 40.0).unwrap());
    }
    b
}

#[test]
fn a_bed_with_a_housing_is_boxed_by_level_and_all_its_metal_is_held() {
    let body = bed(4);
    let found = body_boxes(&body, whole(&body));
    let top =
        |x: f64, y: f64| found.iter().filter(|b| b.0[0] <= x && b.1[0] >= x && b.0[1] <= y && b.1[1] >= y).map(|b| b.1[2]).fold(f64::MIN, f64::max);
    assert!((top(80.0, 100.0) - 60.0).abs() < 0.03, "the bed: {found:?}");
    assert!((top(20.0, 100.0) - 75.0).abs() < 0.03 && (top(50.0, 280.0) - 88.0).abs() < 1e-6, "boss and housing: {found:?}");
    for i in 0..=20 {
        for j in 0..=30 {
            for k in 0..=22 {
                let p = [5.0 * i as f64, 10.0 * j as f64, 4.0 * k as f64];
                let held = found.iter().any(|b| (0..3).all(|a| b.0[a] <= p[a] + 1e-6 && b.1[a] >= p[a] - 1e-6));
                assert!(held || !body.contains(Vec3::from(p)), "{p:?} is metal outside {found:?}");
            }
        }
    }
    // A plain block and one seen at an angle stay one box.
    let plain = block([0.0; 3], [10.0, 20.0, 30.0]);
    assert_eq!(body_boxes(&plain, whole(&plain)).len(), 1);
}

#[test]
fn a_bed_of_many_faces_is_boxed_quickly() {
    let body = bed(80);
    let around = whole(&body);
    let start = std::time::Instant::now();
    let n = body_boxes(&body, around).len();
    println!("{n} boxes of {} faces in {:?}", body.face_count(), start.elapsed());
    assert!((2..=solidcraft_cam_fixture::levels::MOST_BOXES).contains(&n), "{n}");
}

/// Whatever is joined to and cut from a bed: housings flush with its sides, windows through a
/// wall, sloped flat faces and round notches in a side. No point of the metal is outside the boxes,
/// inside it at random and just under and over each level.
#[test]
fn the_boxes_hold_the_metal_of_any_vise_like_body() {
    let mut seed = 0xd1b5_4a32_d192_ed03_u64;
    let mut roll = move |n: u64| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed % n
    };
    let (mut split, mut freed) = (0, 0);
    for turn in 0..24 {
        let bed = 30.0 + 5.0 * roll(4) as f64;
        let mut b = block([0.0; 3], [100.0, 200.0, bed]);
        let (wall, high) = (20.0 + 10.0 * roll(3) as f64, bed + 25.0 + 5.0 * roll(4) as f64);
        // A housing across the back, flush with the bed's sides or in from them.
        let inset = if roll(2) == 0 { 0.0 } else { 8.0 };
        b = with(BoolOp::Union, &b, &block([inset, 200.0 - wall, bed], [100.0 - inset, 200.0, high]));
        if roll(2) == 0 {
            b = with(BoolOp::Cut, &b, &block([35.0, 199.0 - wall, bed + 5.0], [60.0, 201.0, high - 6.0]));
        }
        if roll(2) == 0 {
            // A slope off the housing's top edge, or off the bed's front one.
            let (y, z) = if roll(2) == 0 { (200.0 - wall, high) } else { (0.0, bed) };
            // Turned about the edge by an angle of whole sides (3-4-5 and its like).
            let (sn, cs) = [(3.0 / 5.0, 4.0 / 5.0), (5.0 / 13.0, 12.0 / 13.0), (8.0 / 17.0, 15.0 / 17.0), (4.0 / 5.0, 3.0 / 5.0)][roll(4) as usize];
            let half = 6.0 + roll(6) as f64;
            let turn = [[1.0, 0.0, 0.0, 0.0], [0.0, cs, -sn, y], [0.0, sn, cs, z], [0.0, 0.0, 0.0, 1.0]];
            let turned = solidcraft_kernel::transform_matrix(&block([-5.0, -half, -half], [105.0, half, half]), turn).unwrap();
            b = with(BoolOp::Cut, &b, &turned);
        }
        if roll(2) == 0 {
            // A round notch in the bed's top edge, and a cross bore under it.
            let at = Vec3::new(-1.0, 60.0, bed);
            b = with(BoolOp::Cut, &b, &solidcraft_kernel::cylinder(at, Vec3::new(1.0, 0.0, 0.0), 9.0, 102.0).unwrap());
        }
        if roll(2) == 0 {
            b = with(BoolOp::Cut, &b, &block([30.0, -1.0, bed - 18.0], [70.0, 150.0, bed + 1.0]));
        }
        let whole = whole(&b);
        let boxes = body_boxes(&b, whole);
        split += usize::from(boxes.len() > 1);
        let levels: Vec<f64> = [bed, high, bed - 18.0, bed + 5.0, high - 6.0].iter().flat_map(|z| [z - 1e-4, z + 1e-4]).collect();
        for i in 0..260 {
            let of = |roll: &mut dyn FnMut(u64) -> u64, size: f64| size * (roll(10_000) as f64 + 0.5) / 10_000.0;
            let mut p = [of(&mut roll, 100.0), of(&mut roll, 200.0), of(&mut roll, whole.1[2])];
            if i % 2 == 0 {
                p[2] = levels[(i / 2) % levels.len()];
            }
            let held = boxes.iter().any(|b| (0..3).all(|a| b.0[a] <= p[a] + 1e-6 && b.1[a] >= p[a] - 1e-6));
            assert!(held || !b.contains(Vec3::from(p)), "turn {turn}: {p:?} is metal outside {boxes:?}");
            freed += usize::from(!held && p[2] < whole.1[2]);
        }
    }
    println!("{split} of 24 split, {freed} points free");
    assert!(split >= 16 && freed > 700, "{split} split, {freed} free");
}
