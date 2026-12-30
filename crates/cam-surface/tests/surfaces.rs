//! The tool lowered onto exact surfaces, and moves proved clear: every expected height is worked out
//! by hand from the shape (planes, spheres, edges), never taken from another CAM product.
//!
//! The checks that matter are one-sided: a height is never below the true one (no gouge) and at
//! most the tolerance above it; and along every move of a followed line, densely sampled, the tool
//! is never below the true height.

use solidcraft_cam_model::{Coolant, Holder, HolderSegment, Tool, ToolKind};
use solidcraft_cam_surface::bezier::Patch;
use solidcraft_cam_surface::part::FacePatch;
use solidcraft_cam_surface::search::{self, MoveCheck};
use solidcraft_cam_surface::trim::TrimPiece;
use solidcraft_cam_surface::{Box3, Frame, Part, Part3d, Stack, Stop, SurfaceError, path, waterline};
use solidcraft_kernel::BoolOp;
use solidcraft_kernel_api::record::Vec3;
use solidcraft_math::prelude::*;

const TOL: f64 = 0.01;

fn tool(kind: ToolKind, d: f64, corner: f64) -> Tool {
    Tool {
        id: "t".into(),
        number: 1,
        length_offset: 1,
        diameter_offset: 1,
        kind,
        description: String::new(),
        vendor: None,
        product_id: None,
        diameter: d,
        corner_radius: corner,
        tip_angle: None,
        flute_length: 20.0,
        shoulder_length: 25.0,
        body_length: 40.0,
        overall_length: 75.0,
        shaft_diameter: d,
        neck_diameter: None,
        shaft: Vec::new(),
        taper_angle: None,
        flutes: 2,
        thread_pitch: None,
        thread_teeth: None,
        centre_cutting: None,
        profile_angle: None,
        tip_diameter: None,
        material: None,
        coolant: Coolant::Flood,
        manual_tool_change: false,
        holder: None,
        presets: vec![],
        extra: Default::default(),
        source: None,
    }
}

fn ball(d: f64) -> Stack {
    Stack::of(&tool(ToolKind::BallEndMill, d, d / 2.0), 0.0).unwrap()
}
fn flat(d: f64) -> Stack {
    Stack::of(&tool(ToolKind::FlatEndMill, d, 0.0), 0.0).unwrap()
}
fn bull(d: f64, r: f64) -> Stack {
    Stack::of(&tool(ToolKind::BullNoseEndMill, d, r), 0.0).unwrap()
}

fn drop_z(part: &Part3d, s: &Stack, x: f64, y: f64) -> f64 {
    let d = search::drop(part, s, x, y, TOL, Stop::NEVER).unwrap();
    assert!(d.settled, "unsettled at ({x}, {y})");
    d.z.unwrap()
}

/// Never below, at most the tolerance above.
fn assert_drop(got: f64, want: f64, what: &str) {
    assert!(got >= want - 1e-9, "{what}: {got} is below the true height {want}");
    assert!(got <= want + TOL + 1e-9, "{what}: {got} is more than the tolerance above {want}");
}

fn h(p: [f64; 3]) -> [f64; 4] {
    [p[0], p[1], p[2], 1.0]
}

/// A flat face at height `z`: the plane over [-50, 50]², trimmed to the square [x0, x1] × [y0, y1].
fn square_face(z: f64, x0: f64, y0: f64, x1: f64, y1: f64) -> Part3d {
    let c = |u: f64, v: f64| h([u, v, z]);
    let patch = Patch { pts: vec![vec![c(-50.0, -50.0), c(-50.0, 50.0)], vec![c(50.0, -50.0), c(50.0, 50.0)]] };
    let bounds = patch.bounds().unwrap();
    let line = |a: [f64; 2], b: [f64; 2]| TrimPiece::new(vec![[a[0], a[1], 1.0, 0.0], [b[0], b[1], 1.0, 0.0]]).unwrap();
    let trim = vec![line([x0, y0], [x1, y0]), line([x1, y0], [x1, y1]), line([x1, y1], [x0, y1]), line([x0, y1], [x0, y0])];
    Part3d {
        patches: vec![FacePatch { face: 0, group: 0, patch, rect: [-50.0, -50.0, 50.0, 50.0], bounds }],
        trims: vec![Some(trim)],
        unread: vec![],
        ..Part3d::default()
    }
}

#[test]
fn every_cutter_sits_on_a_flat_face_at_its_height() {
    let part = square_face(5.0, 0.0, 0.0, 10.0, 10.0);
    for s in [ball(6.0), flat(6.0), bull(6.0, 1.0)] {
        assert_drop(drop_z(&part, &s, 5.0, 5.0), 5.0, "inside the face");
    }
}

#[test]
fn past_a_face_edge_the_cutter_touches_the_edge() {
    let part = square_face(5.0, 0.0, 0.0, 10.0, 10.0);
    // Ball radius 3, its axis 2 past the edge x = 10: the corner touches the edge at height
    // 5 - (3 - sqrt(9 - 4)).
    assert_drop(drop_z(&part, &ball(6.0), 12.0, 5.0), 5.0 - (3.0 - 5f64.sqrt()), "ball past the edge");
    // A flat end mill 2 past the edge still rests on it; 4 past, it misses the face.
    assert_drop(drop_z(&part, &flat(6.0), 12.0, 5.0), 5.0, "flat past the edge");
    let d = search::drop(&part, &flat(6.0), 14.0, 5.0, TOL, Stop::NEVER).unwrap();
    assert_eq!(d.z, None);
    // Bull (R 3, r 1): the flat reaches 2 out, so 2.5 past the edge the corner touches at
    // 5 - (1 - sqrt(1 - 0.25)).
    assert_drop(drop_z(&part, &bull(6.0, 1.0), 12.5, 5.0), 5.0 - (1.0 - 0.75f64.sqrt()), "bull past the edge");
    // Off a corner of the square: ball 1.5 out in x and in y, distance sqrt(4.5).
    assert_drop(drop_z(&part, &ball(6.0), 11.5, 11.5), 5.0 - (3.0 - (9.0f64 - 4.5).sqrt()), "ball off a corner");
}

#[test]
fn a_hole_in_the_trim_lets_the_tool_down() {
    // The square face with a square hole [4, 6]²: a ball of radius 0.5 over the hole's middle
    // misses the face (1 from every hole edge).
    let mut part = square_face(5.0, 0.0, 0.0, 10.0, 10.0);
    let line = |a: [f64; 2], b: [f64; 2]| TrimPiece::new(vec![[a[0], a[1], 1.0, 0.0], [b[0], b[1], 1.0, 0.0]]).unwrap();
    if let Some(Some(t)) = part.trims.get_mut(0) {
        t.extend([line([4.0, 4.0], [4.0, 6.0]), line([4.0, 6.0], [6.0, 6.0]), line([6.0, 6.0], [6.0, 4.0]), line([6.0, 4.0], [4.0, 4.0])]);
    }
    assert_eq!(search::drop(&part, &ball(1.0), 5.0, 5.0, TOL, Stop::NEVER).unwrap().z, None);
    // A ball of radius 3 bridges it, resting on the edges 1 away: 5 - (3 - sqrt(8)).
    assert_drop(drop_z(&part, &ball(6.0), 5.0, 5.0), 5.0 - (3.0 - 8f64.sqrt()), "ball over the hole");
}

fn ok<T>(r: solidcraft_kernel::Result<T>) -> T {
    match r {
        Ok(v) => v,
        Err(e) => panic!("{e}"),
    }
}

fn sphere_part(r: f64) -> Part3d {
    let b = ok(solidcraft_kernel::sphere(Vec3::ZERO, r));
    Part3d::read(&[b.record()], &Frame::IDENTITY).unwrap()
}

/// The true tip height of a bull (R, corner c; c = R a ball, c = 0 flat) over a sphere of radius S
/// at the origin, at a distance `rho` from its axis (where the contact is on the upper half).
fn on_sphere(s: f64, rr: f64, c: f64, rho: f64) -> f64 {
    let flat = rr - c;
    if rho <= flat {
        return s;
    }
    let e = rho - flat;
    ((s + c).powi(2) - e * e).sqrt() - c
}

#[test]
fn ball_bull_and_flat_on_a_sphere_never_below_and_within_the_tolerance() {
    let s = 20.0;
    let part = sphere_part(s);
    for (stack, rr, c) in [(ball(10.0), 5.0, 5.0), (bull(10.0, 2.0), 5.0, 2.0), (flat(10.0), 5.0, 0.0)] {
        for &(x, y) in &[(0.0f64, 0.0f64), (3.0, 0.0), (7.0, 4.0), (-12.0, 5.0), (0.0, -15.0), (9.5, -9.5)] {
            let rho: f64 = (x * x + y * y).sqrt();
            assert_drop(drop_z(&part, &stack, x, y), on_sphere(s, rr, c, rho), &format!("R {rr} c {c} at ({x}, {y})"));
        }
    }
}

#[test]
fn a_ball_in_a_spherical_cavity_reaches_its_bottom() {
    // A block with a spherical cavity of radius 15 centred on its top face z = 0.
    let block = ok(solidcraft_kernel::box_solid(Vec3::new(-30.0, -30.0, -30.0), Vec3::new(30.0, 30.0, 0.0)));
    let bowl = ok(solidcraft_kernel::sphere(Vec3::ZERO, 15.0));
    let body = ok(solidcraft_kernel::boolean(&block, &bowl, BoolOp::Cut)).unwrap();
    let part = Part3d::read(&[body.record()], &Frame::IDENTITY).unwrap();
    // A ball of radius 4: its centre stays within 11 of the origin, so the tip goes to
    // -sqrt(121 - rho²) - 4.
    for rho in [0.0, 3.0, 6.0, 9.0] {
        let want = -(121.0f64 - rho * rho).sqrt() - 4.0;
        assert_drop(drop_z(&part, &ball(8.0), rho, 0.0), want, &format!("cavity at {rho}"));
    }
    // On the top face, well away from the cavity.
    assert_drop(drop_z(&part, &ball(8.0), 25.0, 25.0), 0.0, "top face");
}

#[test]
fn only_faces_looking_up_are_flats() {
    // A T: a wide head on a narrow stem. Up: the head's top (30). Down: the head's underside (20)
    // and the stem's foot (0). Turned over, the underside and the foot are the ones looking up.
    let stem = ok(solidcraft_kernel::box_solid(Vec3::new(-5.0, -5.0, 0.0), Vec3::new(5.0, 5.0, 25.0)));
    let head = ok(solidcraft_kernel::box_solid(Vec3::new(-15.0, -15.0, 20.0), Vec3::new(15.0, 15.0, 30.0)));
    let tee = ok(solidcraft_kernel::boolean(&stem, &head, BoolOp::Union)).unwrap();
    let near = |got: Vec<(usize, f64)>, want: &[f64]| {
        assert!(got.len() == want.len() && got.iter().zip(want).all(|(a, b)| (a.1 - b).abs() < 1e-6), "{got:?}, not {want:?}");
    };
    let mut part = Part3d::read(&[tee.record()], &Frame::IDENTITY).unwrap();
    near(part.flat_heights(), &[30.0]);
    // Picked to machine (a group of their own), they are flats still, said with their group.
    part.patches.iter_mut().for_each(|p| p.group = 2);
    near(part.flat_heights(), &[30.0]);
    assert!(part.flat_heights().iter().all(|(g, _)| *g == 2));
    let over = Frame::new([0.0; 3], [1.0, 0.0, 0.0], [0.0, 0.0, -1.0]).unwrap();
    near(Part3d::read(&[tee.record()], &over).unwrap().flat_heights(), &[-20.0, 0.0]);
}

#[test]
fn a_tilted_frame_reads_the_part_turned() {
    // The sphere seen from a frame whose Z is the body's X: the same heights, about the frame's Z.
    let b = ok(solidcraft_kernel::sphere(Vec3::ZERO, 20.0));
    let frame = Frame::new([0.0; 3], [0.0, 1.0, 0.0], [1.0, 0.0, 0.0]).unwrap();
    let part = Part3d::read(&[b.record()], &frame).unwrap();
    for &(x, y) in &[(0.0f64, 0.0f64), (5.0, 3.0), (-8.0, 10.0)] {
        let rho: f64 = (x * x + y * y).sqrt();
        assert_drop(drop_z(&part, &ball(10.0), x, y), on_sphere(20.0, 5.0, 5.0, rho), "tilted");
    }
}

#[test]
fn a_followed_line_over_a_sphere_is_never_below_it_anywhere_along_its_moves() {
    let s = 20.0;
    let part = sphere_part(s);
    let stack = ball(10.0);
    let f = path::follow(&part, &stack, [-30.0, 4.0], [30.0, 4.0], -25.0, TOL, Stop::NEVER).unwrap();
    eprintln!("points {} unsettled {} held {}", f.points.len(), f.unsettled.len(), f.held.len());
    assert!(f.unsettled.is_empty());
    assert!(f.points.len() >= 3);
    // Dense check along every move: the true height (or the floor, off the sphere) never above it.
    let truth = |x: f64, y: f64| {
        let rho = (x * x + y * y).sqrt();
        if rho < s + 5.0 { on_sphere(s, 5.0, 5.0, rho).max(-25.0) } else { -25.0 }
    };
    let mut worst_above = 0.0f64;
    for w in f.points.windows(2) {
        let (p, q) = (w[0], w[1]);
        let n = (((q[0] - p[0]).hypot(q[1] - p[1])) / 0.001).ceil().max(1.0) as usize;
        for i in 0..=n {
            let t = i as f64 / n as f64;
            let (x, y, z) = (p[0] + (q[0] - p[0]) * t, p[1] + (q[1] - p[1]) * t, p[2] + (q[2] - p[2]) * t);
            let want = truth(x, y);
            assert!(z >= want - 1e-9, "move {p:?} -> {q:?} dips below the sphere at x {x}: {z} < {want}");
            // A move shorter than the tolerance across is the step down a steep side.
            if (q[0] - p[0]).hypot(q[1] - p[1]) > TOL {
                worst_above = worst_above.max(z - want);
            }
        }
    }
    // Every point puts the ball within the tolerance of touching the sphere (its centre within
    // S + R + TOL of the sphere's centre), or sits on the floor clear of it.
    // Bridge corners (a point straight above or below its neighbour) stand higher by design.
    let corner = |i: usize| {
        let same = |j: usize| f.points.get(j).is_some_and(|q| q[0] == f.points[i][0] && q[1] == f.points[i][1]);
        (i > 0 && same(i - 1)) || same(i + 1)
    };
    for (i, p) in f.points.iter().enumerate() {
        if corner(i) {
            continue;
        }
        let centre = (p[0] * p[0] + p[1] * p[1] + (p[2] + 5.0).powi(2)).sqrt();
        assert!(p[2] <= -25.0 + TOL || centre <= s + 5.0 + TOL + 1e-9, "point {p:?} is more than the tolerance off the sphere");
    }
    // Between points the chords stand off the dome by their sag only (the halving stops once a
    // move is proved clear, and the points are lifted by half the tolerance).
    assert!(worst_above < 0.2, "a move stands {worst_above} above the surface");
}

#[test]
fn a_move_through_the_sphere_is_a_hit_and_one_above_it_is_clear() {
    let part = sphere_part(20.0);
    let stack = ball(10.0);
    let r = search::check_move(&part, &stack, [-30.0, 0.0, 10.0], [30.0, 0.0, 10.0], 0.002, Stop::NEVER).unwrap();
    assert_eq!(r, MoveCheck::Hit);
    let r = search::check_move(&part, &stack, [-30.0, 0.0, 20.5], [30.0, 0.0, 20.5], 0.002, Stop::NEVER).unwrap();
    assert_eq!(r, MoveCheck::Clear);
}

#[test]
fn a_holder_lower_than_the_wall_sets_the_height_and_says_so() {
    // A deep slot: two walls 30 high, 12 apart; a 10 mm ball with a 30 mm holder 15 above the tip.
    let mut t = tool(ToolKind::BallEndMill, 10.0, 5.0);
    t.body_length = 15.0;
    t.holder = Some(Holder {
        description: String::new(),
        product_id: None,
        segments: vec![HolderSegment { height: 40.0, lower_diameter: 30.0, upper_diameter: 30.0 }],
    });
    let stack = Stack::of(&t, 0.0).unwrap();
    let a = ok(solidcraft_kernel::box_solid(Vec3::new(-50.0, -50.0, 0.0), Vec3::new(-6.0, 50.0, 30.0)));
    let b = ok(solidcraft_kernel::box_solid(Vec3::new(6.0, -50.0, 0.0), Vec3::new(50.0, 50.0, 30.0)));
    let floor = ok(solidcraft_kernel::box_solid(Vec3::new(-50.0, -50.0, -5.0), Vec3::new(50.0, 50.0, 0.0)));
    let part = Part3d::read(&[a.record(), b.record(), floor.record()], &Frame::IDENTITY).unwrap();
    let d = search::drop(&part, &stack, 0.0, 0.0, TOL, Stop::NEVER).unwrap();
    // The holder (radius 15) rests on the walls' tops at 30: the tip stops 15 below, at 15.
    assert_drop(d.z.unwrap(), 15.0, "holder on the walls");
    assert_eq!(d.by, Part::Holder);
}

#[test]
fn stock_to_leave_lifts_the_tool_by_that_much_on_a_flat() {
    let part = square_face(5.0, 0.0, 0.0, 10.0, 10.0);
    let s = Stack::of(&tool(ToolKind::BallEndMill, 6.0, 3.0), 0.5).unwrap();
    assert_drop(drop_z(&part, &s, 5.0, 5.0), 5.5, "stock to leave");
}

#[test]
fn tools_that_cannot_be_lowered_onto_surfaces_are_refused_by_name() {
    let mut t = tool(ToolKind::BallEndMill, 6.0, 3.0);
    t.taper_angle = Some(0.05);
    assert!(matches!(Stack::of(&t, 0.0), Err(SurfaceError::Tool { .. })));
    assert!(matches!(Stack::of(&tool(ToolKind::Drill, 6.0, 0.0), 0.0), Err(SurfaceError::Tool { .. })));
}

#[test]
fn hostile_values_never_panic() {
    let part = square_face(5.0, 0.0, 0.0, 10.0, 10.0);
    let s = ball(6.0);
    for v in [f64::NAN, f64::INFINITY, -1.0, 0.0] {
        let _ = search::drop(&part, &s, v, 0.0, TOL, Stop::NEVER);
        let _ = search::drop(&part, &s, 0.0, 0.0, v, Stop::NEVER);
        let _ = search::check_move(&part, &s, [v, 0.0, 0.0], [1.0, 1.0, 1.0], 0.01, Stop::NEVER);
        let _ = search::check_move(&part, &s, [0.0; 3], [1.0, 1.0, 1.0], v, Stop::NEVER);
        let _ = path::follow(&part, &s, [0.0, 0.0], [v, 1.0], 0.0, TOL, Stop::NEVER);
        let _ = Stack::of(&tool(ToolKind::BallEndMill, v, v), v);
        let _ = Frame::new([v; 3], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]);
    }
    let _ = Box3::of_points([Some([f64::NAN; 3])]);
    // A patch with a zero weight is refused a box, never divided by zero.
    assert!(Patch { pts: vec![vec![[0.0, 0.0, 0.0, 0.0], [1.0, 0.0, 0.0, 1.0]]] }.bounds().is_none());
}

#[test]
fn a_box_top_seen_from_a_tilted_work_plane_is_a_slope_and_every_cutter_sits_on_it() {
    // A 3+2 plane turned 30 degrees about X: the box's top z = 10 is, in the plane's frame, the
    // slope z' = (10 - y' sin 30) / cos 30. A bull (R, corner c) rests on it with its flat's
    // uphill edge: tip = (10 - (y' - (R - c)) sin) / cos + c / cos - c (a ball: R - c = 0; flat: c = 0).
    let (s30, c30) = (0.5f64, 0.75f64.sqrt());
    let b = ok(solidcraft_kernel::box_solid(Vec3::new(-100.0, -100.0, -20.0), Vec3::new(100.0, 100.0, 10.0)));
    let frame = Frame::new([0.0; 3], [1.0, 0.0, 0.0], [0.0, -s30, c30]).unwrap();
    let part = Part3d::read(&[b.record()], &frame).unwrap();
    for (stack, rr, c) in [(ball(10.0), 5.0, 5.0), (bull(10.0, 2.0), 5.0, 2.0), (flat(10.0), 5.0, 0.0)] {
        for i in 0..7 {
            for j in 0..7 {
                let (x, y) = (-30.0 + 10.0 * i as f64, -30.0 + 10.0 * j as f64);
                let want = (10.0 - (y - (rr - c)) * s30) / c30 + c / c30 - c;
                assert_drop(drop_z(&part, &stack, x, y), want, &format!("tilted R {rr} c {c} at ({x}, {y})"));
            }
        }
    }
}

#[test]
fn a_dense_grid_of_drops_on_a_sphere_is_never_below_it() {
    let s = 20.0;
    let part = sphere_part(s);
    for (stack, rr, c) in [(ball(6.0), 3.0, 3.0), (bull(8.0, 1.5), 4.0, 1.5), (flat(4.0), 2.0, 0.0)] {
        for i in 0..21 {
            for j in 0..21 {
                let (x, y) = (-20.0 + 2.0 * i as f64, -20.0 + 2.0 * j as f64);
                let rho: f64 = (x * x + y * y).sqrt();
                let d = search::drop(&part, &stack, x, y, TOL, Stop::NEVER).unwrap();
                if rho >= s + rr {
                    assert_eq!(d.z, None, "nothing under the tool at ({x}, {y})");
                    continue;
                }
                let want = on_sphere(s, rr, c, rho);
                let got = d.z.unwrap();
                assert!(got >= want - 1e-9, "R {rr} c {c} at ({x}, {y}): {got} below {want}");
                // Within the tolerance of touching: the corner circle's centre is within S + c + TOL
                // of the sphere's centre.
                let e = (rho - (rr - c)).max(0.0);
                let gap = if rho <= rr - c { got - s } else { (e * e + (got + c).powi(2)).sqrt() - (s + c) };
                assert!(gap <= TOL + 1e-9, "R {rr} c {c} at ({x}, {y}): {gap} off the sphere");
            }
        }
    }
}

#[test]
fn a_followed_line_with_a_bull_over_a_sphere_never_dips_below_it() {
    let s = 20.0;
    let part = sphere_part(s);
    let (rr, c) = (4.0, 1.5);
    let f = path::follow(&part, &bull(8.0, 1.5), [-25.0, -25.0], [25.0, 22.0], -30.0, TOL, Stop::NEVER).unwrap();
    for w in f.points.windows(2) {
        let (p, q) = (w[0], w[1]);
        let n = (((q[0] - p[0]).hypot(q[1] - p[1])) / 0.002).ceil().max(1.0) as usize;
        for i in 0..=n {
            let t = i as f64 / n as f64;
            let (x, y, z) = (p[0] + (q[0] - p[0]) * t, p[1] + (q[1] - p[1]) * t, p[2] + (q[2] - p[2]) * t);
            let rho = (x * x + y * y).sqrt();
            let want = if rho < s + rr { on_sphere(s, rr, c, rho).max(-30.0) } else { -30.0 };
            assert!(z >= want - 1e-9, "move {p:?} -> {q:?} dips below at ({x}, {y}): {z} < {want}");
        }
    }
}

/// Twice the signed area of a loop (positive counter-clockwise).
fn signed_area2(lp: &[[f64; 2]]) -> f64 {
    (0..lp.len())
        .map(|k| {
            let (a, b) = (lp[k], lp[(k + 1) % lp.len()]);
            a[0] * b[1] - a[1] * b[0]
        })
        .sum()
}

/// Every point along every line of every loop, every 0.01 mm.
fn along_loops(loops: &[Vec<[f64; 2]>]) -> Vec<[f64; 2]> {
    let mut out = Vec::new();
    for lp in loops {
        for k in 0..lp.len() {
            let (a, b) = (lp[k], lp[(k + 1) % lp.len()]);
            let len = (b[0] - a[0]).hypot(b[1] - a[1]);
            assert!(len >= waterline::MIN_SEGMENT - 1e-9, "a line {len} mm long, shorter than the kernel takes");
            let steps = (len / 0.01).ceil() as usize;
            for s in 0..=steps {
                let t = s as f64 / steps as f64;
                out.push([a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]);
            }
        }
    }
    out
}

#[test]
fn a_level_round_a_sphere_is_a_hole_that_never_reaches_inside_the_true_one() {
    // Ball R 5 over a sphere of radius 20 at height 10: the tip may be at 10 only where
    // sqrt(25² - rho²) - 5 <= 10, so rho >= 20.
    let part = sphere_part(20.0);
    let cell = 0.25;
    let lvl = waterline::level(&part, &ball(10.0), 10.0, [-40.0, -40.0], [40.0, 40.0], cell, TOL, Stop::NEVER).unwrap();
    assert!(lvl.unsettled.is_empty(), "unsettled cells {:?}", lvl.unsettled);
    assert_eq!(lvl.loops.len(), 2, "the area's outline and one hole");
    let (outer, hole): (Vec<_>, Vec<_>) = lvl.loops.iter().cloned().partition(|lp| signed_area2(lp) > 0.0);
    assert_eq!((outer.len(), hole.len()), (1, 1), "outer counter-clockwise, the hole clockwise");
    for p in along_loops(&lvl.loops) {
        let rho = p[0].hypot(p[1]);
        assert!(rho >= 20.0 - 1e-9, "({}, {}) is {rho} from the axis, inside the true hole", p[0], p[1]);
    }
    // Fitted within a few cells of the true boundary.
    let widest = hole[0].iter().map(|p| p[0].hypot(p[1])).fold(0.0, f64::max);
    assert!(widest <= 20.0 + 3.0 * cell, "the hole reaches {widest}, more than three cells past 20");
}

#[test]
fn a_level_in_a_spherical_cavity_stays_inside_where_the_ball_reaches_that_low() {
    let block = ok(solidcraft_kernel::box_solid(Vec3::new(-30.0, -30.0, -30.0), Vec3::new(30.0, 30.0, 0.0)));
    let bowl = ok(solidcraft_kernel::sphere(Vec3::ZERO, 15.0));
    let body = ok(solidcraft_kernel::boolean(&block, &bowl, BoolOp::Cut)).unwrap();
    let part = Part3d::read(&[body.record()], &Frame::IDENTITY).unwrap();
    // Ball R 4 at -10: -sqrt(121 - rho²) - 4 <= -10, so rho <= sqrt(85).
    let reach = 85.0f64.sqrt();
    let cell = 0.2;
    let lvl = waterline::level(&part, &ball(8.0), -10.0, [-20.0, -20.0], [20.0, 20.0], cell, TOL, Stop::NEVER).unwrap();
    assert_eq!(lvl.loops.len(), 1, "one loop in the cavity");
    assert!(signed_area2(&lvl.loops[0]) > 0.0, "counter-clockwise");
    for p in along_loops(&lvl.loops) {
        let rho = p[0].hypot(p[1]);
        assert!(rho <= reach + 1e-9, "({}, {}) is {rho} from the axis, past {reach}", p[0], p[1]);
    }
    let nearest = lvl.loops[0].iter().map(|p| p[0].hypot(p[1])).fold(f64::INFINITY, f64::min);
    assert!(nearest >= reach - 3.0 * cell, "the loop comes in to {nearest}, more than three cells inside {reach}");
}

/// In a straight-walled pocket the level's loop follows the walls the whole way round: its lines
/// may cut off area, but never more than a cell (a line straight across the pocket's inside cut
/// off its corners, and the steep contours on its walls with them).
#[test]
fn a_level_in_a_square_pocket_follows_its_walls() {
    let block = ok(solidcraft_kernel::box_solid(Vec3::new(-30.0, -25.0, -15.0), Vec3::new(30.0, 25.0, 0.0)));
    let pocket = ok(solidcraft_kernel::box_solid(Vec3::new(-15.0, -10.0, -6.0), Vec3::new(15.0, 10.0, 1.0)));
    let body = ok(solidcraft_kernel::boolean(&block, &pocket, BoolOp::Cut)).unwrap();
    let part = Part3d::read(&[body.record()], &Frame::IDENTITY).unwrap();
    let cell = 0.25;
    for z in [-0.75, -3.0, -5.5] {
        let lvl = waterline::level(&part, &ball(3.0), z, [-16.0, -11.0], [16.0, 11.0], cell, TOL, Stop::NEVER).unwrap();
        assert_eq!(lvl.loops.len(), 1, "one loop at {z}");
        for p in along_loops(&lvl.loops) {
            // The ball's centre reaches 1.5 from each wall.
            let off = (13.5 - p[0].abs()).min(8.5 - p[1].abs());
            assert!(off >= -1e-9 && off <= 2.0 * cell, "({}, {}) stands {off} inside the walls at {z}", p[0], p[1]);
        }
    }
}

/// Cells so fine that the tool is more than 65,532 of them across the radius are worked out the
/// slower way (no real tool is), and stand off a wall by the same as cells a little coarser.
#[test]
fn a_tool_many_cells_wide_keeps_off_a_wall_the_same() {
    let block = ok(solidcraft_kernel::box_solid(Vec3::new(-50.0, -50.0, 0.0), Vec3::new(0.0, 50.0, 10.0)));
    let part = Part3d::read(&[block.record()], &Frame::IDENTITY).unwrap();
    let cell = waterline::MIN_SEGMENT;
    for across in [60_000.0, 70_000.0] {
        let r = across * cell;
        let (min, max) = ([r - 30.0 * cell, 0.0], [r + 30.0 * cell, 40.0 * cell]);
        let level = waterline::level_quick(&part, &flat(2.0 * r), 5.0, min, max, cell, 0.001, Stop::NEVER).unwrap();
        let nearest = level.loops.iter().flatten().map(|p| p[0]).fold(f64::INFINITY, f64::min);
        assert!((r - 1e-9..r + 4.0 * cell).contains(&nearest), "{across} cells: {nearest}");
    }
}

/// An area too long or too big for the cell asked is read in a coarser one, never refused, and a
/// small one keeps the cell asked (George, 2026-12-23: a 2 in face mill on a part some 30 in long).
#[test]
fn a_big_area_is_read_in_a_coarser_cell() {
    let inches = |w: f64, h: f64| [w * 25.4, h * 25.4];
    assert_eq!(waterline::cell_for([0.0; 2], inches(10.0, 8.0), 0.1016), 0.1016);
    assert_eq!(waterline::cell_for([0.0; 2], inches(60.0, 1.0), 0.1016), 0.1016, "long and narrow");
    let part = sphere_part(20.0);
    for (w, h) in [(40.0, 12.0), (120.0, 40.0), (400.0, 1.0), (1.0, 400.0)] {
        let max = inches(w, h);
        let cell = waterline::cell_for([0.0; 2], max, 0.1016);
        assert!((0.1016..1.0).contains(&cell), "{w} x {h}: {cell}");
        let level = waterline::level_quick(&part, &ball(10.0), 10.0, [0.0; 2], max, cell, 0.1, Stop::NEVER).unwrap();
        assert!(!level.loops.is_empty(), "{w} x {h}");
    }
    for bad in [f64::NAN, f64::INFINITY, -1.0, 0.0] {
        let _ = waterline::cell_for([0.0; 2], [bad, 10.0], 0.1);
        let _ = waterline::cell_for([0.0; 2], [10.0, 10.0], bad);
    }
}

#[test]
fn a_level_refuses_cells_finer_than_the_kernel_takes_and_hostile_values() {
    let part = sphere_part(20.0);
    let s = ball(10.0);
    for (z, min, max, cell, tol) in [
        (10.0, [-40.0, -40.0], [40.0, 40.0], 0.01, TOL),
        (f64::NAN, [-40.0, -40.0], [40.0, 40.0], 0.25, TOL),
        (10.0, [40.0, -40.0], [-40.0, 40.0], 0.25, TOL),
        (10.0, [-40.0, -40.0], [f64::INFINITY, 40.0], 0.25, TOL),
        (10.0, [-1e9, -1e9], [1e9, 1e9], 0.25, TOL),
        (10.0, [-40.0, -40.0], [40.0, 40.0], 0.25, -1.0),
    ] {
        assert!(matches!(waterline::level(&part, &s, z, min, max, cell, tol, Stop::NEVER), Err(SurfaceError::Parameter { .. })));
    }
}

#[test]
fn fits_agrees_with_the_true_height_on_a_sphere() {
    let part = sphere_part(20.0);
    let s = ball(10.0);
    for &(x, y) in &[(0.0f64, 0.0f64), (12.0, 5.0), (19.0, 0.0), (21.0, 3.0), (30.0, 0.0)] {
        let truth = if x.hypot(y) < 25.0 { on_sphere(20.0, 5.0, 5.0, x.hypot(y)) } else { f64::NEG_INFINITY };
        for z in [-30.0, 0.0, 10.0, 20.0, 25.0] {
            match search::fits(&part, &s, x, y, z, TOL, Stop::NEVER).unwrap() {
                search::Fit::Proved => assert!(truth <= z + 1e-9, "proved at ({x}, {y}, {z}) but the true height is {truth}"),
                search::Fit::Above { at, .. } => {
                    assert!(truth > z, "above at ({x}, {y}, {z}) but the true height is {truth}");
                    let r = (at[0] * at[0] + at[1] * at[1] + at[2] * at[2]).sqrt();
                    assert!((r - 20.0).abs() < 1e-6, "the contact {at:?} is not on the sphere");
                }
                search::Fit::Near => assert!((truth - z).abs() <= TOL + 1e-9, "near at ({x}, {y}, {z}) but {truth}"),
                search::Fit::Unsure => panic!("unsure at ({x}, {y}, {z})"),
            }
        }
    }
}

#[test]
fn parallel_passes_over_a_sphere_never_dip_below_it_and_link_above_it() {
    use solidcraft_cam_model::{CutDirection, MoveKind};
    use solidcraft_cam_surface::parallel::{self, Parallel};
    let s = 20.0;
    let part = sphere_part(s);
    let stack = ball(10.0);
    let square = vec![vec![[-28.0, -28.0], [28.0, -28.0], [28.0, 28.0], [-28.0, 28.0]]];
    let truth = |x: f64, y: f64| {
        let rho = x.hypot(y);
        if rho < s + 5.0 { on_sphere(s, 5.0, 5.0, rho).max(0.0) } else { 0.0 }
    };
    for direction in [CutDirection::Climb, CutDirection::Both] {
        let set = Parallel {
            stepover: 4.0,
            angle: 0.3,
            floor: 0.0,
            tolerance: TOL,
            link_z: 5.0,
            plunge_from: 2.0,
            direction,
            feed: 1000.0,
            plunge_feed: 300.0,
            smoothing: None,
        };
        let plan = parallel::parallel(&part, &stack, &square, &set, Stop::NEVER).unwrap();
        assert!(plan.findings.is_empty(), "{:?}", plan.findings);
        let mut at: Option<[f64; 3]> = None;
        let (mut stayed_down, mut cuts, mut crossed) = (0, 0, 0);
        for m in &plan.moves {
            let q = m.to;
            if let Some(p) = at {
                if m.kind == MoveKind::Rapid {
                    // Rapids are straight lifts, straight drops, or cross level: above the whole
                    // sphere, or just over what lies between, never closer than half a millimetre.
                    let flat = (q[0] - p[0]).hypot(q[1] - p[1]);
                    assert!(flat < 1e-9 || p[2] == q[2], "rapid {p:?} -> {q:?} slants");
                    if flat >= 1e-9 && p[2] < s - 1e-9 {
                        crossed += 1;
                        for i in 0..=2000 {
                            let t = f64::from(i) / 2000.0;
                            let (x, y) = (p[0] + (q[0] - p[0]) * t, p[1] + (q[1] - p[1]) * t);
                            assert!(p[2] >= truth(x, y) + 0.5, "rapid {p:?} -> {q:?} passes {} over the part at ({x}, {y})", p[2] - truth(x, y));
                        }
                    }
                } else {
                    cuts += 1;
                    let n = ((q[0] - p[0]).hypot(q[1] - p[1]) / 0.002).ceil().max(1.0) as usize;
                    for i in 0..=n {
                        let t = i as f64 / n as f64;
                        let (x, y, z) = (p[0] + (q[0] - p[0]) * t, p[1] + (q[1] - p[1]) * t, p[2] + (q[2] - p[2]) * t);
                        assert!(z >= truth(x, y) - 1e-9, "{direction:?}: move {p:?} -> {q:?} dips below at ({x}, {y}): {z}");
                    }
                    // A feed move across from one pass to the next stays down.
                    let across = (q[0] - p[0]) * (-0.3f64.sin()) + (q[1] - p[1]) * 0.3f64.cos();
                    if across > 1.0 {
                        stayed_down += 1;
                    }
                }
            }
            at = Some(q);
        }
        assert!(cuts > 100, "{direction:?}: only {cuts} feed moves");
        assert!(crossed > 0, "{direction:?}: every rapid crosses above the whole sphere");
        match direction {
            CutDirection::Both => assert!(stayed_down > 0, "both ways never stayed down"),
            _ => assert_eq!(stayed_down, 0, "one way stayed down across passes"),
        }
    }
}

/// A 40 mm block, top at 0, with a hole of radius 5 and depth 10 at the origin.
fn block_with_hole() -> solidcraft_kernel::Body {
    let block = ok(solidcraft_kernel::box_solid(Vec3::new(-20.0, -20.0, -20.0), Vec3::new(20.0, 20.0, 0.0)));
    let hole = ok(solidcraft_kernel::cylinder(Vec3::new(0.0, 0.0, -10.0), Vec3::new(0.0, 0.0, 1.0), 5.0, 11.0));
    ok(solidcraft_kernel::boolean(&block, &hole, BoolOp::Cut)).unwrap()
}

/// Parallel on one flat floor picked, its walls round it: the passes stay on the floor, not up the
/// walls beside it (Fusion comparison part 10, 2026-12-22: 206 in and 101 lifts against 76 and 1).
#[test]
fn passes_on_a_picked_floor_stay_off_the_walls_round_it() {
    use solidcraft_cam_model::{CutDirection, Move, MoveKind};
    use solidcraft_cam_surface::parallel::{Parallel, parallel};
    use solidcraft_cam_surface::picked::Picked;
    let block = ok(solidcraft_kernel::box_solid(Vec3::new(-20.0, -20.0, -20.0), Vec3::new(20.0, 20.0, 0.0)));
    let pocket = ok(solidcraft_kernel::box_solid(Vec3::new(-10.0, -8.0, -5.0), Vec3::new(10.0, 8.0, 5.0)));
    let body = ok(solidcraft_kernel::boolean(&block, &pocket, BoolOp::Cut)).unwrap();
    let whole = Part3d::read(&[body.record()], &Frame::IDENTITY).unwrap();
    let mut floor = whole.clone();
    floor.patches.retain(|p| (p.bounds.min[2] + 5.0).abs() < 1e-6 && (p.bounds.max[2] + 5.0).abs() < 1e-6);
    assert!(!floor.patches.is_empty(), "the pocket has a floor");
    let t = tool(ToolKind::BallEndMill, 4.0, 2.0);
    let stack = Stack::of(&t, 0.0).unwrap();
    let region = solidcraft_cam_surface::silhouette::outline(&floor, 2.0 + 0.02, Stop::NEVER).unwrap();
    let set = Parallel {
        stepover: 1.0,
        angle: 0.0,
        floor: -20.0,
        tolerance: TOL,
        link_z: 10.0,
        plunge_from: 2.0,
        direction: CutDirection::Both,
        feed: 1000.0,
        plunge_feed: 300.0,
        smoothing: None,
    };
    // The part as facets, as the app reads it, the picked floor exact.
    let faceted = facets_of(&body, 0.001, 0);
    let run = |p: &dyn solidcraft_cam_surface::search::Surface| parallel(p, &stack, &region, &set, Stop::NEVER).unwrap().moves;
    let high = |moves: &[Move]| moves.iter().filter(|m| m.kind == MoveKind::Linear && m.to[2] > -4.9 && m.feed == set.feed).count();
    assert!(high(&run(&faceted)) > 0, "without the pick the passes climb the walls: the test needs that");
    let moves = run(&Picked { whole: &faceted, picked: &floor });
    assert_eq!(high(&moves), 0, "{moves:?}");
    let lifts = moves.iter().filter(|m| m.kind == MoveKind::Rapid && m.to[2] > 0.0).count();
    assert!(lifts <= 3, "{lifts} rapids up top");
    // The whole floor the tool reaches is still passed over.
    let (mut lo, mut hi) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
    for m in moves.iter().filter(|m| m.kind == MoveKind::Linear) {
        for k in 0..2 {
            lo[k] = lo[k].min(m.to[k]);
            hi[k] = hi[k].max(m.to[k]);
        }
    }
    assert!(lo[0] < -7.9 && hi[0] > 7.9 && lo[1] < -5.0 && hi[1] > 5.0, "{lo:?} {hi:?}");
}

/// A bevel picked, the bottom height just below it: the ball touches it above its tip, so its tip
/// has to go lower than the bottom. It came out empty; it is cut as low as the bottom lets it, and
/// one red line names the bottom that finishes it (SurfCAM row 236, 2026-12-24).
#[test]
fn a_bevel_the_bottom_height_holds_the_ball_off_is_cut_as_low_as_it_goes() {
    use solidcraft_cam_model::{CutDirection, Finding, FindingKind, Move, MoveKind};
    use solidcraft_cam_surface::parallel::{HELD_UP, Parallel, parallel};
    use solidcraft_cam_surface::picked::Picked;
    use solidcraft_kernel_api::record::{Loop2, Plane, Region2, Seg2, Vec2};
    // A 40 x 20 block, its top edge along Y beveled 1 at 45 degrees, from (19, 0) to (20, -1).
    // (The XZ plane has Z the other way up.)
    let outline = [(-20.0, 0.0), (19.0, 0.0), (20.0, -1.0), (20.0, -20.0), (-20.0, -20.0)].map(|(x, z)| Vec2::new(x, -z));
    let segs = (0..5).map(|i| Seg2::Line { a: outline[i], b: outline[(i + 1) % 5] }).collect();
    let plane = Plane::named("XZ").unwrap();
    let body = ok(solidcraft_kernel::extrude(&plane, &[Region2 { outer: Loop2 { segs }, holes: vec![] }], 0.0, 20.0)).remove(0);
    let whole = Part3d::read(&[body.record()], &Frame::IDENTITY).unwrap();
    let mut bevel = whole.clone();
    bevel.patches.retain(|p| (p.bounds.min[2] + 1.0).abs() < 1e-6 && p.bounds.max[2].abs() < 1e-6);
    assert!(!bevel.patches.is_empty(), "the bevel is found");
    let stack = Stack::of(&tool(ToolKind::BallEndMill, 10.0, 5.0), 0.0).unwrap();
    let region = solidcraft_cam_surface::silhouette::outline(&bevel, 5.0 + 0.02, Stop::NEVER).unwrap();
    let run = |floor: f64| -> (Vec<Move>, Vec<Finding>) {
        let set = Parallel {
            stepover: 0.5,
            angle: std::f64::consts::FRAC_PI_2,
            floor,
            tolerance: TOL,
            link_z: 10.0,
            plunge_from: 2.0,
            direction: CutDirection::Both,
            feed: 1000.0,
            plunge_feed: 300.0,
            smoothing: None,
        };
        let made = parallel(&Picked { whole: &whole, picked: &bevel }, &stack, &region, &set, Stop::NEVER).unwrap();
        (made.moves, made.findings)
    };
    let cuts = |moves: &[Move]| moves.iter().filter(|m| m.kind == MoveKind::Linear && m.feed == 1000.0).count();
    let held = |found: &[Finding]| -> Vec<Vec<f64>> {
        let of = |f: &Finding| match &f.kind {
            FindingKind::LeftUncut { why, lengths } if why == HELD_UP => Some(lengths.clone()),
            _ => None,
        };
        found.iter().filter_map(of).collect()
    };
    // Touching the bevel's low end at 45 degrees, the tip is r (1 - cos 45) = 1.4645 below it.
    let lowest = -1.0 - 5.0 * (1.0 - std::f64::consts::FRAC_1_SQRT_2);
    let (moves, found) = run(-1.05);
    assert!(cuts(&moves) > 0, "cut as low as the bottom lets it");
    assert!(moves.iter().all(|m| m.to[2] >= -1.05 - 1e-9), "never below the bottom");
    let [lengths] = &held(&found)[..] else { panic!("one red line: {found:?}") };
    assert!(found.iter().all(|f| !matches!(f.kind, FindingKind::LeftUncut { .. }) || f.kind.holds_post()), "red");
    assert!((lengths[0] + 1.05).abs() < 1e-12 && (lengths[0] - lengths[1] - lengths[2]).abs() < 1e-9, "{lengths:?}");
    // It may ask for the few degrees more over the edge that still count as on the bevel (3 and what
    // the touch is read to: under 5.5 here), never for less than finishes it.
    let past = -1.0 - 5.0 * (1.0 - 50.5_f64.to_radians().cos());
    assert!(lengths[2] <= lowest + TOL && lengths[2] > past, "{lengths:?} against {lowest} to {past}");
    // That bottom typed: nothing is left to say, and more is cut.
    let (moves, found) = run(lengths[2]);
    assert!(held(&found).is_empty(), "{found:?}");
    assert!(moves.iter().any(|m| m.to[2] < lowest + 0.05), "down the whole bevel");
    // A bottom set through the bevel is one set to stop there.
    let (moves, found) = run(-0.5);
    assert!(cuts(&moves) > 0 && held(&found).is_empty(), "{found:?}");
}

/// A holder that keeps the tool off every picked face is named though no pass is left to say it
/// with: a deep slot's floor under Parallel. A pass held off a face that was not picked says
/// nothing (Vera, 2026-12-23).
#[test]
fn a_holder_that_keeps_every_pass_off_the_picked_faces_is_named() {
    use solidcraft_cam_model::{CutDirection, FindingKind, MoveKind};
    use solidcraft_cam_surface::parallel::{Parallel, parallel};
    use solidcraft_cam_surface::picked::Picked;
    let block = ok(solidcraft_kernel::box_solid(Vec3::new(-40.0, -40.0, -30.0), Vec3::new(40.0, 40.0, 0.0)));
    let slot = ok(solidcraft_kernel::box_solid(Vec3::new(-30.0, -8.0, -25.0), Vec3::new(30.0, 8.0, 5.0)));
    let body = ok(solidcraft_kernel::boolean(&block, &slot, BoolOp::Cut)).unwrap();
    let whole = Part3d::read(&[body.record()], &Frame::IDENTITY).unwrap();
    let only = |keep: &dyn Fn(&[f64; 3], &[f64; 3]) -> bool| {
        let mut some = whole.clone();
        some.patches.retain(|p| keep(&p.bounds.min, &p.bounds.max));
        assert!(!some.patches.is_empty());
        some
    };
    let floor = only(&|lo, hi| (lo[2] + 25.0).abs() < 1e-6 && (hi[2] + 25.0).abs() < 1e-6);
    let faceted = facets_of(&body, 0.001, 0);
    // The holder, 24 across and 12 above the tip, does not go into the slot, 16 wide.
    let mut t = tool(ToolKind::BallEndMill, 6.0, 3.0);
    t.holder = Some(Holder {
        description: String::new(),
        product_id: None,
        segments: vec![HolderSegment { height: 40.0, lower_diameter: 24.0, upper_diameter: 24.0 }],
    });
    t.body_length = 12.0;
    let stack = Stack::of(&t, 0.0).unwrap();
    let set = Parallel {
        stepover: 2.0,
        angle: 0.0,
        floor: -30.0,
        tolerance: TOL,
        link_z: 10.0,
        plunge_from: 2.0,
        direction: CutDirection::Both,
        feed: 1000.0,
        plunge_feed: 300.0,
        smoothing: None,
    };
    let region = solidcraft_cam_surface::silhouette::outline(&floor, 3.0 + 0.02, Stop::NEVER).unwrap();
    let says = |got: &solidcraft_cam_surface::parallel::Planned| got.findings.iter().any(|f| matches!(f.kind, FindingKind::HolderLimited { .. }));
    let got = parallel(&Picked { whole: &faceted, picked: &floor }, &stack, &region, &set, Stop::NEVER).unwrap();
    assert!(!got.moves.iter().any(|m| m.kind == MoveKind::Linear), "the holder keeps every pass off the floor: {:?}", got.moves);
    assert!(says(&got), "{:?}", got.findings);
    // The top picked instead: over the slot the same tool is held up, and that is not the top's.
    let top = only(&|lo, hi| lo[2].abs() < 1e-6 && hi[2].abs() < 1e-6);
    // (The passes keep clear of the slot's rim, which is the top's own edge.)
    let middle = vec![vec![[-20.0, -4.0], [20.0, -4.0], [20.0, 4.0], [-20.0, 4.0]]];
    let got = parallel(&Picked { whole: &faceted, picked: &top }, &stack, &middle, &set, Stop::NEVER).unwrap();
    assert!(!says(&got), "{:?}", got.findings);
}

/// The steepest place of each face of a block, seen straight and from a frame tipped 10 degrees.
#[test]
fn the_steepest_place_of_faces_is_their_angle_from_level() {
    let body = block_with_hole();
    let steepest = |frame: &Frame| -> Vec<f64> {
        let part = Part3d::read(&[body.record()], frame).unwrap();
        let mut out: Vec<f64> = (0..body.record().faces.len())
            .map(|f| {
                let mut one = part.clone();
                one.patches.retain(|p| p.face == f);
                one.steepest().unwrap().to_degrees().round()
            })
            .collect();
        out.sort_by(f64::total_cmp);
        out
    };
    // The block's top and bottom and the hole's floor lie flat; four sides and the bore stand up.
    assert_eq!(steepest(&Frame::IDENTITY), [0.0, 0.0, 0.0, 90.0, 90.0, 90.0, 90.0, 90.0]);
    let (s, c) = 10f64.to_radians().det_sin_cos();
    let tipped = Frame::new([0.0; 3], [1.0, 0.0, 0.0], [0.0, -s, c]).unwrap();
    let tipped = steepest(&tipped);
    assert_eq!(tipped[..5], [10.0, 10.0, 10.0, 80.0, 80.0], "{tipped:?}");
}

#[test]
fn a_helper_cap_over_a_hole_keeps_the_tool_up_and_without_it_the_tool_goes_in() {
    use solidcraft_cam_surface::Offset;
    let body = block_with_hole();
    let cap = ok(solidcraft_kernel::box_solid(Vec3::new(-6.0, -6.0, -0.5), Vec3::new(6.0, 6.0, 0.0)));
    let t = tool(ToolKind::BallEndMill, 6.0, 3.0);
    let stack = Stack::grouped(&t, Offset::stock(0.0), &[Offset::stock(0.0)]).unwrap();
    let plain = Part3d::read(&[body.record()], &Frame::IDENTITY).unwrap();
    assert_drop(drop_z(&plain, &stack, 0.0, 0.0), -10.0, "into the hole");
    let caps = vec![1; cap.record().faces.len()];
    let ridden = Part3d::read_grouped(&[(body.record(), &[][..]), (cap.record(), &caps[..])], &Frame::IDENTITY).unwrap();
    assert_drop(drop_z(&ridden, &stack, 0.0, 0.0), 0.0, "on the cap");
    // 3+2: the same seen from a work plane tilted 30 degrees about X, over the hole's axis.
    let (c, s) = (30f64.to_radians().cos(), 30f64.to_radians().sin());
    let frame = Frame::new([0.0; 3], [1.0, 0.0, 0.0], [0.0, -s, c]).unwrap();
    let tilted = Part3d::read_grouped(&[(body.record(), &[][..]), (cap.record(), &caps[..])], &frame).unwrap();
    let plain_tilted = Part3d::read(&[body.record()], &frame).unwrap();
    assert!(drop_z(&tilted, &stack, 0.0, 0.0) > drop_z(&plain_tilted, &stack, 0.0, 0.0) + 1.0, "the cap holds the tool up in the tilted plane too");
}

#[test]
fn avoided_and_cut_groups_keep_their_own_offsets() {
    use solidcraft_cam_surface::Offset;
    let body = block_with_hole();
    let t = tool(ToolKind::BallEndMill, 6.0, 3.0);
    let all = vec![1; body.record().faces.len()];
    let part = Part3d::read_grouped(&[(body.record(), &all[..])], &Frame::IDENTITY).unwrap();
    // Avoid with clearance 1: a flat face is kept 1 below the tip.
    let avoid = Stack::grouped(&t, Offset::stock(0.0), &[Offset { radial: 1.0, axial: 1.0, holder: 1.0 }]).unwrap();
    assert_drop(drop_z(&part, &avoid, 15.0, 15.0), 1.0, "avoided top");
    // Cut with radial 0.5 and axial 0.2: 0.2 above the top and above the hole's floor (the
    // widened ball, radius 3.5, still fits the hole on its axis).
    let cut = Stack::grouped(&t, Offset::stock(0.0), &[Offset { radial: 0.5, axial: 0.2, holder: 0.0 }]).unwrap();
    assert_drop(drop_z(&part, &cut, 15.0, 15.0), 0.2, "cut top");
    assert_drop(drop_z(&part, &cut, 0.0, 0.0), -9.8, "cut floor");
    // Never lower than the plain tool anywhere. Some grid points graze the hole's wall exactly
    // (the plain ball at (-2, 0)), where a drop may say it is unsettled: never lower holds there
    // too.
    let plain = Stack::of(&t, 0.0).unwrap();
    let any = |s: &Stack, x: f64, y: f64| search::drop(&part, s, x, y, TOL, Stop::NEVER).unwrap().z.unwrap();
    for i in 0..15 {
        for j in 0..15 {
            let (x, y) = (-14.0 + 2.0 * i as f64, -14.0 + 2.0 * j as f64);
            let base = any(&plain, x, y);
            assert!(any(&avoid, x, y) >= base - 1e-9, "avoid lower at ({x}, {y})");
            assert!(any(&cut, x, y) >= base - 1e-9, "cut lower at ({x}, {y})");
        }
    }
}

#[test]
fn a_region_with_no_area_crossing_or_running_the_wrong_way_is_refused() {
    use solidcraft_cam_surface::region::check_region;
    let sq = |x0: f64, y0: f64, s: f64| vec![[x0, y0], [x0 + s, y0], [x0 + s, y0 + s], [x0, y0 + s]];
    let rev = |mut v: Vec<[f64; 2]>| {
        v.reverse();
        v
    };
    assert!(check_region(&[sq(0.0, 0.0, 10.0)]).is_ok());
    assert!(check_region(&[sq(0.0, 0.0, 10.0), rev(sq(2.0, 2.0, 3.0))]).is_ok(), "a hole");
    for (what, loops) in [
        ("clockwise outer", vec![rev(sq(0.0, 0.0, 10.0))]),
        ("counter-clockwise hole", vec![sq(0.0, 0.0, 10.0), sq(2.0, 2.0, 3.0)]),
        ("no area", vec![vec![[0.0, 0.0], [5.0, 0.0], [10.0, 0.0]]]),
        ("bow tie", vec![vec![[0.0, 0.0], [10.0, 10.0], [10.0, 0.0], [0.0, 10.0]]]),
        ("two crossing", vec![sq(0.0, 0.0, 10.0), sq(5.0, 5.0, 10.0)]),
        ("not finite", vec![vec![[0.0, 0.0], [f64::NAN, 0.0], [1.0, 1.0]]]),
        ("none", vec![]),
    ] {
        assert!(check_region(&loops).is_err(), "{what} was taken");
    }
    // A refusal says what is wrong and where, never "NaN": the two squares first cross at (10, 5).
    let why = check_region(&[sq(0.0, 0.0, 10.0), sq(5.0, 5.0, 10.0)]).unwrap_err().to_string();
    assert!(why.contains("cross") && why.contains("(10.000, 5.000)") && !why.contains("NaN"), "{why}");
    let why = check_region(&[vec![[0.0, 0.0], [5.0, 0.0], [10.0, 0.0]]]).unwrap_err().to_string();
    assert!(why.contains("no area") && !why.contains("NaN"), "{why}");
}

#[test]
fn parallel_reports_progress_and_stops_at_the_next_pass_once_cancelled() {
    use solidcraft_cam_model::CutDirection;
    use solidcraft_cam_surface::parallel::{self, Parallel};
    use std::cell::RefCell;
    use std::sync::atomic::{AtomicBool, Ordering};
    let part = sphere_part(20.0);
    let square = vec![vec![[-28.0, -28.0], [28.0, -28.0], [28.0, 28.0], [-28.0, 28.0]]];
    let set = Parallel {
        stepover: 4.0,
        angle: 0.0,
        floor: 0.0,
        tolerance: TOL,
        link_z: 5.0,
        plunge_from: 2.0,
        direction: CutDirection::Climb,
        feed: 1000.0,
        plunge_feed: 300.0,
        smoothing: None,
    };
    // Uncancelled: fractions rise from 0 to 1.
    let seen = RefCell::new(Vec::new());
    let note = |f: f64| seen.borrow_mut().push(f);
    parallel::parallel(&part, &ball(10.0), &square, &set, Stop::NEVER.with_progress(&note)).unwrap();
    let seen = seen.into_inner();
    assert!(seen.windows(2).all(|w| w[1] >= w[0]) && seen.first() == Some(&0.0) && seen.last() == Some(&1.0), "{seen:?}");
    // Cancelled once a third is done: it stops before the next pass starts.
    let flag = AtomicBool::new(false);
    let after = RefCell::new(0usize);
    let cancel = |f: f64| {
        if flag.load(Ordering::Relaxed) {
            *after.borrow_mut() += 1;
        }
        if f >= 1.0 / 3.0 {
            flag.store(true, Ordering::Relaxed);
        }
    };
    // Four at once at most: a computer with a core for each of the 15 passes starts them all before
    // the first word of progress, and none is left to cancel.
    let r = solidcraft_cam_par::with_threads(4, || parallel::parallel(&part, &ball(10.0), &square, &set, Stop::on(&flag).with_progress(&cancel)));
    assert!(matches!(r, Err(SurfaceError::Cancelled)), "{r:?}");
    assert_eq!(*after.borrow(), 0, "a pass started after Cancel");
}

#[test]
fn faces_near_lists_the_faces_within_the_tools_reach_of_the_area() {
    let block = ok(solidcraft_kernel::box_solid(Vec3::new(0.0, 0.0, -10.0), Vec3::new(10.0, 10.0, 0.0)));
    let far = ok(solidcraft_kernel::box_solid(Vec3::new(100.0, 100.0, -10.0), Vec3::new(110.0, 110.0, 0.0)));
    let part = Part3d::read(&[block.record(), far.record()], &Frame::IDENTITY).unwrap();
    let n = block.record().faces.len();
    let near = part.faces_near(&ball(10.0), [-20.0, -20.0], [30.0, 30.0]);
    assert_eq!(near, (0..n).collect::<Vec<_>>(), "only the near block's faces");
    assert!(part.faces_near(&ball(10.0), [-20.0, -20.0], [96.0, 96.0]).len() > n, "within reach of the far block");
}

#[test]
fn the_last_check_stops_a_move_into_an_avoided_face_or_outside_the_boundary() {
    use solidcraft_cam_model::{Move, MoveKind};
    use solidcraft_cam_surface::Offset;
    use solidcraft_cam_surface::verify::verify;
    let b = ok(solidcraft_kernel::sphere(Vec3::ZERO, 20.0));
    let avoid = vec![1; b.record().faces.len()];
    let part = Part3d::read_grouped(&[(b.record(), &avoid[..])], &Frame::IDENTITY).unwrap();
    let t = tool(ToolKind::BallEndMill, 10.0, 5.0);
    let stack = Stack::grouped(&t, Offset::stock(0.0), &[Offset { radial: 1.0, axial: 1.0, holder: 1.0 }]).unwrap();
    let mv = |kind: MoveKind, to: [f64; 3]| Move { kind, to, axis: [0.0, 0.0, 1.0], feed: 500.0, role: Default::default() };
    let square = vec![vec![[-30.0, -30.0], [30.0, -30.0], [30.0, 30.0], [-30.0, 30.0]]];
    // Down to 0.5 above the sphere's top: clear of the sphere, not of its 1 mm clearance.
    let grazing = [mv(MoveKind::Rapid, [-10.0, 0.0, 40.0]), mv(MoveKind::Linear, [-10.0, 0.0, 26.0]), mv(MoveKind::Linear, [0.0, 0.0, 20.5])];
    assert!(matches!(verify(&part, &stack, Some(&square), &grazing, None, TOL, Stop::NEVER), Err(SurfaceError::Unsafe { .. })));
    // High enough: fine; and the same cut outside the boundary is stopped.
    let high = [mv(MoveKind::Rapid, [-10.0, 0.0, 40.0]), mv(MoveKind::Linear, [-10.0, 0.0, 25.0]), mv(MoveKind::Linear, [10.0, 0.0, 25.0])];
    assert!(verify(&part, &stack, Some(&square), &high, None, TOL, Stop::NEVER).is_ok());
    let small = vec![vec![[-5.0, -5.0], [5.0, -5.0], [5.0, 5.0], [-5.0, 5.0]]];
    assert!(matches!(verify(&part, &stack, Some(&small), &high, None, TOL, Stop::NEVER), Err(SurfaceError::Unsafe { .. })));
    // Parallel passes with the whole sphere avoided at 1 mm pass their own last check.
    use solidcraft_cam_model::CutDirection;
    use solidcraft_cam_surface::parallel::{self, Parallel};
    let set = Parallel {
        stepover: 6.0,
        angle: 0.0,
        floor: 0.0,
        tolerance: TOL,
        link_z: 5.0,
        plunge_from: 2.0,
        direction: CutDirection::Both,
        feed: 1000.0,
        plunge_feed: 300.0,
        smoothing: None,
    };
    let plan = parallel::parallel(&part, &stack, &square, &set, Stop::NEVER).unwrap();
    assert!(!plan.moves.is_empty());
}

#[test]
fn stock_on_a_wall_taller_than_the_flutes_keeps_the_tool_off_it_all_the_way_up() {
    // Vera, 2026-12-06: the axial stock must stretch the flutes down, not move them, or a band at
    // the top of the flutes would meet a tall wall unwidened. A 10 mm flat (flutes 20 long) beside
    // a wall 100 high whose face is 5.5 from the axis: with 1 mm of radial stock on the wall the
    // tool (radius 6 with stock) cannot be beside it at any height, so it must go over its top.
    use solidcraft_cam_surface::Offset;
    let t = tool(ToolKind::FlatEndMill, 10.0, 0.0);
    let floor = ok(solidcraft_kernel::box_solid(Vec3::new(-50.0, -50.0, -5.0), Vec3::new(50.0, 50.0, 0.0)));
    let wall = ok(solidcraft_kernel::box_solid(Vec3::new(5.5, -50.0, 0.0), Vec3::new(30.0, 50.0, 100.0)));
    let walls = vec![1; wall.record().faces.len()];
    let part = Part3d::read_grouped(&[(floor.record(), &[][..]), (wall.record(), &walls[..])], &Frame::IDENTITY).unwrap();
    let plain = Stack::grouped(&t, Offset::stock(0.0), &[Offset::stock(0.0)]).unwrap();
    assert_drop(drop_z(&part, &plain, 0.0, 0.0), 0.0, "the plain tool fits beside the wall");
    let stocked = Stack::grouped(&t, Offset::stock(0.0), &[Offset { radial: 1.0, axial: 3.0, holder: 0.0 }]).unwrap();
    // Grown flutes: flat 5, corner 1, bottom 3 below the tip; at 5.5 from the axis the corner is
    // 1 - sqrt(1 - 0.25) above that bottom, so the tip clears the wall's top by 3 - 0.134.
    assert_drop(drop_z(&part, &stocked, 0.0, 0.0), 100.0 + 3.0 - (1.0 - 0.75f64.sqrt()), "over the wall's top");
    // A move along the wall at the flutes' top band (tip at 0, the band 17..20 high) is a hit.
    let r = search::check_move(&part, &stocked, [0.0, -10.0, 0.0], [0.0, 10.0, 0.0], 0.002, Stop::NEVER).unwrap();
    assert_eq!(r, MoveCheck::Hit);
    let r = search::check_move(&part, &stocked, [0.0, -10.0, 80.0], [0.0, 10.0, 80.0], 0.002, Stop::NEVER).unwrap();
    assert_eq!(r, MoveCheck::Hit, "the stretched flutes still meet the wall 80 up");
}

#[test]
fn the_holder_treats_helper_faces_as_solid_in_drops_and_moves() {
    // Vera, 2026-12-06: shank and holder meet Ride (helper) faces as solid, links and rapids too.
    // A 10 mm ball, holder radius 15 from 15 above the tip; a helper slab 20..21 high from 8 to 30
    // in X, out of the flutes' reach at the origin but under the holder.
    use solidcraft_cam_surface::Offset;
    let mut t = tool(ToolKind::BallEndMill, 10.0, 5.0);
    t.body_length = 15.0;
    t.holder = Some(Holder {
        description: String::new(),
        product_id: None,
        segments: vec![HolderSegment { height: 40.0, lower_diameter: 30.0, upper_diameter: 30.0 }],
    });
    let floor = ok(solidcraft_kernel::box_solid(Vec3::new(-50.0, -50.0, -5.0), Vec3::new(50.0, 50.0, 0.0)));
    let slab = ok(solidcraft_kernel::box_solid(Vec3::new(8.0, -50.0, 20.0), Vec3::new(30.0, 50.0, 21.0)));
    let helper = vec![1; slab.record().faces.len()];
    let part = Part3d::read_grouped(&[(floor.record(), &[][..]), (slab.record(), &helper[..])], &Frame::IDENTITY).unwrap();
    let stack = Stack::grouped(&t, Offset::stock(0.0), &[Offset::stock(0.0)]).unwrap();
    let d = search::drop(&part, &stack, 0.0, 0.0, TOL, Stop::NEVER).unwrap();
    // The holder's bottom (15 above the tip) rests on the slab's top at 21: the tip stops at 6.
    assert_drop(d.z.unwrap(), 6.0, "holder on the helper slab");
    assert_eq!(d.by, Part::Holder);
    // A rapid with the tip at 5 puts the holder's bottom at 20, inside the slab (20..21) over
    // x 8..15: a hit. With the tip at 7 the holder clears the slab's top.
    let r = search::check_move(&part, &stack, [0.0, -10.0, 5.0], [0.0, 10.0, 5.0], 0.002, Stop::NEVER).unwrap();
    assert_eq!(r, MoveCheck::Hit);
    let r = search::check_move(&part, &stack, [0.0, -10.0, 7.0], [0.0, 10.0, 7.0], 0.002, Stop::NEVER).unwrap();
    assert_eq!(r, MoveCheck::Clear);
    // Without the slab read as a helper the same low rapid is clear: the slab is what stops it.
    let bare = Part3d::read(&[floor.record()], &Frame::IDENTITY).unwrap();
    let r = search::check_move(&bare, &stack, [0.0, -10.0, 5.0], [0.0, 10.0, 5.0], 0.002, Stop::NEVER).unwrap();
    assert_eq!(r, MoveCheck::Clear);
    // Far off the slab, above it.
    let r = search::check_move(&part, &stack, [-40.0, 0.0, 22.0], [-20.0, 0.0, 22.0], 0.002, Stop::NEVER).unwrap();
    assert_eq!(r, MoveCheck::Clear);
}

/// Every point along `moves` (lines and arcs, every 0.002 mm), from the first move's end.
fn densely(moves: &[solidcraft_cam_model::Move]) -> Vec<[f64; 3]> {
    use solidcraft_cam_model::MoveKind;
    let mut out = Vec::new();
    let mut at: Option<[f64; 3]> = None;
    for m in moves {
        if let Some(p) = at {
            match m.kind {
                MoveKind::Arc { center, normal, ccw } => {
                    let arc = solidcraft_cam_smooth::Arc { to: m.to, center, normal, ccw };
                    // Chords sagging 1e-9: their points are on the arc to within that.
                    let mut a = p;
                    for q in arc.points(p, 1e-9) {
                        let n = (((q[0] - a[0]).powi(2) + (q[1] - a[1]).powi(2) + (q[2] - a[2]).powi(2)).sqrt() / 0.002).ceil().max(1.0) as usize;
                        out.extend((0..=n).map(|i| lerp3(a, q, i as f64 / n as f64)));
                        a = q;
                    }
                }
                MoveKind::Linear => {
                    let n =
                        (((m.to[0] - p[0]).powi(2) + (m.to[1] - p[1]).powi(2) + (m.to[2] - p[2]).powi(2)).sqrt() / 0.002).ceil().max(1.0) as usize;
                    out.extend((0..=n).map(|i| lerp3(p, m.to, i as f64 / n as f64)));
                }
                _ => {}
            }
        }
        at = Some(m.to);
    }
    out
}

fn lerp3(a: [f64; 3], b: [f64; 3], t: f64) -> [f64; 3] {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t]
}

#[test]
fn smoothed_parallel_passes_on_a_sphere_and_in_a_cavity_are_fewer_moves_and_never_below() {
    use solidcraft_cam_model::{CutDirection, MoveKind};
    use solidcraft_cam_surface::parallel::{self, Parallel};
    // The operation's tolerance split as the plan says: half to the strategy, half to smoothing.
    let set = |smoothing: Option<f64>, floor: f64| Parallel {
        stepover: 8.0,
        angle: 0.0,
        floor,
        tolerance: TOL / 2.0,
        link_z: 5.0,
        plunge_from: 2.0,
        direction: CutDirection::Climb,
        feed: 1000.0,
        plunge_feed: 300.0,
        smoothing,
    };
    let s = 20.0;
    let sphere = sphere_part(s);
    let on_top = |x: f64, y: f64| {
        let rho = x.hypot(y);
        if rho < s + 5.0 { on_sphere(s, 5.0, 5.0, rho).max(0.0) } else { 0.0 }
    };
    let block = ok(solidcraft_kernel::box_solid(Vec3::new(-30.0, -30.0, -30.0), Vec3::new(30.0, 30.0, 0.0)));
    let bowl = ok(solidcraft_kernel::sphere(Vec3::ZERO, 15.0));
    let cavity = Part3d::read(&[ok(solidcraft_kernel::boolean(&block, &bowl, BoolOp::Cut)).unwrap().record()], &Frame::IDENTITY).unwrap();
    let in_cavity = |x: f64, y: f64| -(121.0 - x * x - y * y).max(0.0).sqrt() - 4.0;
    // The sphere stands on a floor at 0, as the passes test has it.
    let cases: [(&Part3d, Stack, f64, f64, &dyn Fn(f64, f64) -> f64); 2] =
        [(&sphere, ball(10.0), 16.0, 0.0, &on_top), (&cavity, ball(8.0), 7.0, -100.0, &in_cavity)];
    for (part, stack, half, floor, truth) in cases {
        let square = vec![vec![[-half, -half], [half, -half], [half, half], [-half, half]]];
        let t0 = std::time::Instant::now();
        let plain = parallel::parallel(part, &stack, &square, &set(None, floor), Stop::NEVER).unwrap();
        let t1 = std::time::Instant::now();
        let smooth = parallel::parallel(part, &stack, &square, &set(Some(TOL / 2.0), floor), Stop::NEVER).unwrap();
        eprintln!("plain {:?}, smoothed {:?}: {} -> {} moves", t1 - t0, t1.elapsed(), plain.moves.len(), smooth.moves.len());
        let arcs = smooth.moves.iter().filter(|m| matches!(m.kind, MoveKind::Arc { .. })).count();
        assert!(arcs > 0, "no arcs");
        // Each pass's links and plunges stay as they were; the cutting moves are what shrink.
        assert!(smooth.moves.len() * 4 < plain.moves.len() * 3, "{} moves smoothed, {} before", smooth.moves.len(), plain.moves.len());
        for m in &smooth.moves {
            if let MoveKind::Arc { normal, .. } = m.kind {
                // Passes along X: their arcs stand in XZ.
                assert_eq!(normal, [0.0, 1.0, 0.0]);
            }
        }
        for p in densely(&smooth.moves) {
            assert!(p[2] >= truth(p[0], p[1]) - 1e-9, "smoothed path below at {p:?}: {}", truth(p[0], p[1]));
        }
    }
}

#[test]
fn the_last_check_takes_a_proved_arc_and_stops_one_that_cuts_in() {
    use solidcraft_cam_model::{Move, MoveKind};
    use solidcraft_cam_surface::verify::verify;
    // Over a sphere of radius 20 with a 10 mm ball: the tip's true height is a circle of radius
    // 25 about the centre, less 5. An XZ arc of radius 25.5 about the sphere's centre, 5 lower,
    // is 0.5 above it; one of radius 24.5 is 0.5 into it.
    let part = sphere_part(20.0);
    let stack = ball(10.0);
    let arc_move = |r: f64| {
        let (a, b) = (0.4f64, -0.4f64);
        let start = [r * a.sin(), 0.0, r * a.cos() - 5.0];
        let to = [r * b.sin(), 0.0, r * b.cos() - 5.0];
        // In XZ about +Y, (u, v) = (Z, X): from angle 0.4 to -0.4 is clockwise.
        let m = Move {
            kind: MoveKind::Arc { center: [0.0, 0.0, -5.0], normal: [0.0, 1.0, 0.0], ccw: false },
            to,
            axis: [0.0, 0.0, 1.0],
            feed: 1000.0,
            role: Default::default(),
        };
        (start, m)
    };
    let (start, ok_arc) = arc_move(25.5);
    assert!(verify(&part, &stack, None, &[ok_arc], Some(start), TOL, Stop::NEVER).is_ok());
    let (start, bad_arc) = arc_move(24.5);
    assert!(matches!(verify(&part, &stack, None, &[bad_arc], Some(start), TOL, Stop::NEVER), Err(SurfaceError::Unsafe { .. })));
    // Outside a boundary that stops at x = 5: refused for that alone.
    let (start, ok_arc) = arc_move(25.5);
    let narrow = vec![vec![[-30.0, -1.0], [5.0, -1.0], [5.0, 1.0], [-30.0, 1.0]]];
    assert!(matches!(verify(&part, &stack, Some(&narrow), &[ok_arc], Some(start), TOL, Stop::NEVER), Err(SurfaceError::Unsafe { .. })));
}

#[test]
fn parallel_passes_beside_vertical_walls_down_to_the_floor_are_made_and_never_below() {
    // A 20 mm block 10 high on a plate whose top is at 0: the passes run down the block's walls to
    // the plate. Every point a pass stops beside a wall must still pass the last check, so the
    // toolpath is made (George, 2026-12-06: never stuck), and it is never below the true height.
    use solidcraft_cam_model::CutDirection;
    use solidcraft_cam_surface::parallel::{self, Parallel};
    let block = ok(solidcraft_kernel::box_solid(Vec3::new(-10.0, -10.0, 0.0), Vec3::new(10.0, 10.0, 10.0)));
    let plate = ok(solidcraft_kernel::box_solid(Vec3::new(-40.0, -40.0, -5.0), Vec3::new(40.0, 40.0, 0.0)));
    let part = Part3d::read(&[block.record(), plate.record()], &Frame::IDENTITY).unwrap();
    let stack = ball(6.0);
    let truth = |x: f64, y: f64| {
        let (dx, dy) = ((x.abs() - 10.0).max(0.0), (y.abs() - 10.0).max(0.0));
        let d = dx.hypot(dy);
        if d < 3.0 { 10.0 + (9.0 - d * d).sqrt() - 3.0 } else { 0.0 }
    };
    let square = vec![vec![[-20.0, -20.0], [20.0, -20.0], [20.0, 20.0], [-20.0, 20.0]]];
    for (angle, smoothing) in [(0.0, None), (0.3, None), (0.0, Some(TOL / 2.0))] {
        let set = Parallel {
            stepover: 5.0,
            angle,
            floor: 0.0,
            tolerance: TOL / 2.0,
            link_z: 15.0,
            plunge_from: 2.0,
            direction: CutDirection::Climb,
            feed: 1000.0,
            plunge_feed: 300.0,
            smoothing,
        };
        let plan = parallel::parallel(&part, &stack, &square, &set, Stop::NEVER).unwrap();
        for p in densely(&plan.moves) {
            assert!(p[2] >= truth(p[0], p[1]) - 1e-9, "angle {angle}: below at {p:?}: {}", truth(p[0], p[1]));
        }
    }
}

/// Every patch piece of `part` down to `depth` halvings (alternating directions).
fn pieces_of(part: &Part3d, depth: u32) -> Vec<Patch> {
    let mut out = Vec::new();
    let mut work: Vec<(Patch, u32)> = part.patches.iter().map(|fp| (fp.patch.clone(), 0)).collect();
    while let Some((p, d)) = work.pop() {
        if d == depth {
            out.push(p);
        } else {
            let (a, b) = p.halve(d % 2 == 0);
            work.push((a, d + 1));
            work.push((b, d + 1));
        }
    }
    out
}

#[test]
fn the_plane_bound_of_a_piece_is_never_below_the_tool_resting_on_it() {
    // Brute force from below: the tool on dense samples of the piece is a true contact, so a bound
    // under any of them would be a gouge. Pieces of a sphere and a torus (saddles, steep sides),
    // halved 0 to 4 times; a ball, a bull, a flat and a holder's cone; places all round.
    use solidcraft_cam_surface::plane::Slab;
    let sphere = sphere_part(20.0);
    let torus = Part3d::read(&[ok(solidcraft_kernel::torus(Vec3::ZERO, 20.0, 6.0)).record()], &Frame::IDENTITY).unwrap();
    let mut held = tool(ToolKind::BallEndMill, 6.0, 3.0);
    held.body_length = 10.0;
    held.holder = Some(Holder {
        description: String::new(),
        product_id: None,
        segments: vec![HolderSegment { height: 20.0, lower_diameter: 12.0, upper_diameter: 30.0 }],
    });
    let stacks = [ball(10.0), bull(10.0, 2.0), flat(8.0), Stack::of(&held, 0.0).unwrap()];
    let mut seed = 12345u64;
    let mut rnd = || {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        ((seed >> 11) as f64) / ((1u64 << 53) as f64)
    };
    let (mut checked, mut tighter) = (0usize, 0usize);
    for part in [&sphere, &torus] {
        for depth in 0..=4 {
            for piece in pieces_of(part, depth).iter().step_by(3) {
                let Some(bounds) = piece.bounds() else { continue };
                let Some(slab) = Slab::of(piece, &bounds) else { continue };
                let samples: Vec<[f64; 3]> =
                    (0..=24).flat_map(|i| (0..=24).map(move |j| (i as f64 / 24.0, j as f64 / 24.0))).filter_map(|(u, v)| piece.point(u, v)).collect();
                for stack in &stacks {
                    for tool_piece in stack.group(0) {
                        for _ in 0..3 {
                            let span = tool_piece.radius + 2.0;
                            let x = bounds.min[0] - span + rnd() * (bounds.max[0] - bounds.min[0] + 2.0 * span);
                            let y = bounds.min[1] - span + rnd() * (bounds.max[1] - bounds.min[1] + 2.0 * span);
                            let truth = samples
                                .iter()
                                .filter_map(|q| tool_piece.height((q[0] - x).hypot(q[1] - y)).map(|h| q[2] - h))
                                .fold(f64::NEG_INFINITY, f64::max);
                            let bound = slab.drop(tool_piece, x, y, 1e-4);
                            if truth.is_finite() {
                                let b = bound.unwrap_or_else(|| panic!("no bound where the tool reaches the piece at ({x}, {y})"));
                                assert!(b >= truth - 1e-9, "drop bound {b} below a contact {truth} at ({x}, {y})");
                                checked += 1;
                                if bounds.drop(tool_piece, x, y).is_some_and(|z| b < z - 1e-9) {
                                    tighter += 1;
                                }
                            }
                            // A move past the piece: never below the worst contact along it.
                            let a = [x, y, bounds.max[2] + rnd() * 6.0 - 3.0];
                            let e = [x + rnd() * 12.0 - 6.0, y + rnd() * 12.0 - 6.0, bounds.max[2] + rnd() * 6.0 - 3.0];
                            let mut worst = f64::NEG_INFINITY;
                            for k in 0..=40 {
                                let t = k as f64 / 40.0;
                                let p = [a[0] + (e[0] - a[0]) * t, a[1] + (e[1] - a[1]) * t, a[2] + (e[2] - a[2]) * t];
                                for q in &samples {
                                    if let Some(h) = tool_piece.height((q[0] - p[0]).hypot(q[1] - p[1])) {
                                        worst = worst.max(q[2] - h - p[2]);
                                    }
                                }
                            }
                            if worst.is_finite()
                                && let Some(r) = slab.sweep(tool_piece, a, e, 1e-4)
                            {
                                assert!(r >= worst - 1e-9, "move bound {r} below a contact {worst} from {a:?} to {e:?}");
                            }
                        }
                    }
                }
            }
        }
    }
    assert!(checked > 1000, "{checked} checks");
    assert!(tighter * 4 > checked, "the plane bound should beat the box often: {tighter} of {checked}");
}

/// A ball grazing an upright boss's side (within a quarter of the tolerance, not touching): the
/// drop is the true height (the plate) or is said to be unsettled, never a silent jump up the
/// wall (Verify Vera, 2026-12-06).
#[test]
fn a_drop_grazing_an_upright_wall_is_the_true_height_or_unsettled_never_a_silent_jump() {
    let boss = ok(solidcraft_kernel::cylinder(Vec3::new(0.0, 0.0, 0.0), Vec3::new(0.0, 0.0, 1.0), 10.0, 15.0));
    let plate = ok(solidcraft_kernel::box_solid(Vec3::new(-30.0, -30.0, -5.0), Vec3::new(30.0, 30.0, 0.0)));
    let part = Part3d::read(&[boss.record(), plate.record()], &Frame::IDENTITY).unwrap();
    let stack = ball(6.0);
    let mut checked = 0;
    for k in 0..16 {
        let a = k as f64 * std::f64::consts::PI / 8.0 + 0.01;
        for gap in [1e-6, 0.05 * TOL, 0.125 * TOL, 0.24 * TOL] {
            let rho = 13.0 + gap;
            let d = search::drop(&part, &stack, rho * a.cos(), rho * a.sin(), TOL, Stop::NEVER).unwrap();
            let z = d.z.expect("over the plate");
            assert!(z >= -1e-9, "below the plate at {a} {gap}: {z}");
            assert!(z <= TOL || !d.settled, "at angle {a}, {gap} off the wall the drop is {z}, called settled");
            checked += 1;
        }
    }
    assert_eq!(checked, 64);
}

#[test]
fn parallel_passes_a_level_and_the_last_check_are_the_same_on_one_core_and_on_many() {
    use solidcraft_cam_model::CutDirection;
    use solidcraft_cam_par::with_threads;
    use solidcraft_cam_surface::parallel::{self, Parallel};
    let part = sphere_part(20.0);
    let square = vec![vec![[-28.0, -28.0], [28.0, -28.0], [28.0, 28.0], [-28.0, 28.0]]];
    for smoothing in [None, Some(0.5 * TOL)] {
        let set = Parallel {
            stepover: 6.0,
            angle: 0.3,
            floor: 0.0,
            tolerance: TOL,
            link_z: 5.0,
            plunge_from: 2.0,
            direction: CutDirection::Both,
            feed: 1000.0,
            plunge_feed: 300.0,
            smoothing,
        };
        let one = with_threads(1, || parallel::parallel(&part, &ball(10.0), &square, &set, Stop::NEVER)).unwrap();
        assert!(one.moves.len() > 20);
        for cores in [2, 5] {
            let many = with_threads(cores, || parallel::parallel(&part, &ball(10.0), &square, &set, Stop::NEVER)).unwrap();
            assert_eq!(many, one, "{cores} cores, smoothing {smoothing:?}");
        }
        // The last check: the same answer for a good toolpath, and the same first bad move named.
        let mut bad = one.moves.clone();
        for k in [bad.len() / 3, bad.len() / 2] {
            bad[k].to[2] = -5.0;
        }
        let check = |moves: &[solidcraft_cam_model::Move]| {
            solidcraft_cam_surface::verify::verify(&part, &ball(10.0), Some(&square), moves, None, TOL, Stop::NEVER)
        };
        let first = with_threads(1, || check(&bad));
        assert!(matches!(first, Err(SurfaceError::Unsafe { .. })), "{first:?}");
        for cores in [2, 5] {
            assert_eq!(with_threads(cores, || check(&one.moves)), Ok(()));
            assert_eq!(with_threads(cores, || check(&bad)), first, "{cores} cores");
        }
    }
    let level =
        |cores| with_threads(cores, || waterline::level(&part, &ball(10.0), 10.0, [-40.0, -40.0], [40.0, 40.0], 0.5, TOL, Stop::NEVER)).unwrap();
    let one = level(1);
    for cores in [2, 5] {
        let many = level(cores);
        assert_eq!((&many.loops, &many.unsettled, many.drops), (&one.loops, &one.unsettled, one.drops), "{cores} cores");
    }
}

#[test]
fn parallel_passes_drop_into_a_pocket_that_lies_off_the_middle_of_the_pass() {
    // A 60 x 40 plate, top at 20, with a 20 x 20 pocket 5 deep at (10..30, 10..30): the passes run
    // the whole 64 mm across, so the pocket lies off their middle (32). A 10 mm flat end mill fits
    // the pocket with its centre in (15..25, 15..25); every pass in there must go down to its floor.
    // The passes at y 10 and 30 run along the pocket's rims, where the tool rolls over a sharp
    // edge: they must be proved, not left unsure (the whole operation stopped there once).
    use solidcraft_cam_model::CutDirection;
    use solidcraft_cam_surface::parallel::{self, Parallel};
    let plate = ok(solidcraft_kernel::box_solid(Vec3::new(0.0, 0.0, 0.0), Vec3::new(60.0, 40.0, 20.0)));
    let pocket = ok(solidcraft_kernel::box_solid(Vec3::new(10.0, 10.0, 15.0), Vec3::new(30.0, 30.0, 21.0)));
    let body = ok(solidcraft_kernel::boolean(&plate, &pocket, BoolOp::Cut)).unwrap();
    let part = Part3d::read(&[body.record()], &Frame::IDENTITY).unwrap();
    let square = vec![vec![[-2.0, -2.0], [62.0, -2.0], [62.0, 42.0], [-2.0, 42.0]]];
    for (stack, smoothing) in [(flat(10.0), None), (flat(10.0), Some(TOL / 2.0)), (ball(10.0), None)] {
        let set = Parallel {
            stepover: 4.0,
            angle: 0.0,
            floor: 14.0,
            tolerance: TOL / 2.0,
            link_z: 26.0,
            plunge_from: 2.0,
            direction: CutDirection::Climb,
            feed: 1000.0,
            plunge_feed: 300.0,
            smoothing,
        };
        let plan = parallel::parallel(&part, &stack, &square, &set, Stop::NEVER).unwrap();
        let pts = densely(&plan.moves);
        for y in [18.0, 22.0] {
            let low = pts.iter().filter(|p| (p[1] - y).abs() < 1e-6 && p[0] > 16.0 && p[0] < 24.0).map(|p| p[2]).fold(f64::INFINITY, f64::min);
            assert!((low - 15.0).abs() < TOL, "pass at y {y} (smoothing {smoothing:?}) down to the floor at 15, got {low}");
        }
        for p in &pts {
            let inside = p[0] >= 15.0 && p[0] <= 25.0 && p[1] >= 15.0 && p[1] <= 25.0;
            let off_part = p[0] <= -5.0 || p[0] >= 65.0 || p[1] <= -5.0 || p[1] >= 45.0;
            if !inside && !off_part {
                assert!(p[2] >= 15.0 - 1e-9, "below the pocket floor at {p:?}");
            }
        }
    }
}

/// The facets of `body` within `chord`, every triangle in surface group `group`.
fn facets_of(body: &solidcraft_kernel::Body, chord: f64, group: usize) -> solidcraft_cam_surface::facets::Facets {
    let m = body.mesh(&solidcraft_kernel::MeshTolerance::chord(chord)).unwrap();
    solidcraft_cam_surface::facets::Facets::new(
        m.triangles.iter().map(|t| {
            (
                t.map(|i| {
                    let p = m.positions[i as usize];
                    [p.x, p.y, p.z]
                }),
                group,
            )
        }),
        chord,
    )
    .unwrap()
}

/// The area inside `loops` (holes run the other way and take theirs off) and their length.
fn area_and_length(loops: &[Vec<[f64; 2]>]) -> (f64, f64) {
    let area = loops.iter().map(|lp| signed_area2(lp)).sum::<f64>() / 2.0;
    let length = loops
        .iter()
        .map(|lp| (0..lp.len()).map(|k| (lp[(k + 1) % lp.len()][0] - lp[k][0]).det_hypot(lp[(k + 1) % lp.len()][1] - lp[k][1])).sum::<f64>())
        .sum();
    (area, length)
}

/// Roughing's quick level (every cell at once from the facets) beside the place-by-place one on
/// the same facets: it never allows more, and at most about two cells less along the outline.
fn assert_quick_level_within(
    part: &dyn solidcraft_cam_surface::search::Surface,
    stack: &Stack,
    z: f64,
    half: f64,
    cell: f64,
    what: &str,
) -> waterline::Level {
    let by_place = waterline::level(part, stack, z, [-half, -half], [half, half], cell, TOL, Stop::NEVER).unwrap();
    let quick = waterline::level_quick(part, stack, z, [-half, -half], [half, half], cell, TOL, Stop::NEVER).unwrap();
    assert!(quick.unsettled.is_empty(), "{what}: the quick way leaves no cell unsettled");
    assert_eq!(quick.drops, 0, "{what}: the quick way was not taken");
    let ((a_place, len), (a_quick, _)) = (area_and_length(&by_place.loops), area_and_length(&quick.loops));
    assert!(a_quick <= a_place + 1e-6, "{what}: the quick way allows {a_quick} mm2, more than {a_place}");
    assert!(
        a_quick >= a_place - 2.0 * cell * len - 1e-6,
        "{what}: the quick way allows {a_quick} mm2 of {a_place}, more than two cells less along {len} mm"
    );
    assert_eq!(quick.loops.len(), by_place.loops.len(), "{what}: as many loops");
    // No corner of the quick outline is more than one cell (across, along, or both: its diagonal)
    // from the place-by-place one.
    let far = farthest_from(&quick.loops, &by_place.loops);
    assert!(
        far <= cell * 2f64.sqrt() + 1e-9,
        "{what}: the quick outline is {far} from the place-by-place one, more than one cell each way (1.41 x the cell of {cell} on its diagonal)"
    );
    // The same on one core and on many.
    for cores in [1, 5] {
        let again =
            solidcraft_cam_par::with_threads(cores, || waterline::level_quick(part, stack, z, [-half, -half], [half, half], cell, TOL, Stop::NEVER))
                .unwrap();
        assert_eq!(again.loops, quick.loops, "{what}: {cores} cores");
    }
    quick
}

/// The greatest distance from a corner of `loops` to the lines of `to`.
fn farthest_from(loops: &[Vec<[f64; 2]>], to: &[Vec<[f64; 2]>]) -> f64 {
    let lines: Vec<([f64; 2], [f64; 2])> = to.iter().flat_map(|lp| (0..lp.len()).map(move |k| (lp[k], lp[(k + 1) % lp.len()]))).collect();
    let dist = |p: [f64; 2]| {
        lines
            .iter()
            .map(|(a, b)| {
                let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
                let t = (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / (dx * dx + dy * dy).max(1e-300)).clamp(0.0, 1.0);
                (p[0] - a[0] - t * dx).hypot(p[1] - a[1] - t * dy)
            })
            .fold(f64::INFINITY, f64::min)
    };
    loops.iter().flatten().map(|p| dist(*p)).fold(0.0, f64::max)
}

#[test]
fn the_quick_level_on_facets_allows_no_more_than_the_place_by_place_one_on_a_dome_and_a_boss() {
    let cell = 0.25;
    // Ball R 5 at 10 over a sphere of radius 20: only where rho >= 20 (see the exact test above).
    let sphere = ok(solidcraft_kernel::sphere(Vec3::ZERO, 20.0));
    let facets = facets_of(&sphere, 0.005, 0);
    for (stack, name) in [(ball(10.0), "ball"), (bull(10.0, 1.0), "bull"), (flat(10.0), "flat")] {
        let quick = assert_quick_level_within(&facets, &stack, 10.0, 40.0, cell, name);
        let exact = waterline::level(&sphere_part(20.0), &stack, 10.0, [-40.0, -40.0], [40.0, 40.0], cell, TOL, Stop::NEVER).unwrap();
        let (a_exact, len) = area_and_length(&exact.loops);
        let (a_quick, _) = area_and_length(&quick.loops);
        assert!(a_quick <= a_exact + 1e-6 && a_quick >= a_exact - 2.5 * cell * len, "{name}: {a_quick} on facets, {a_exact} on the exact sphere");
    }
    for p in along_loops(&assert_quick_level_within(&facets, &ball(10.0), 10.0, 40.0, cell, "ball").loops) {
        assert!(p[0].hypot(p[1]) >= 20.0 - 1e-9, "({}, {}) is inside the true hole", p[0], p[1]);
    }
    // A box boss 20 square and 16 tall on a plate: a flat tool of radius 5 at 4 stays 5 off its
    // walls (the corners rounded), and no more than three cells farther.
    let boss = ok(solidcraft_kernel::box_solid(Vec3::new(-10.0, -10.0, 0.0), Vec3::new(10.0, 10.0, 16.0)));
    let plate = ok(solidcraft_kernel::box_solid(Vec3::new(-40.0, -40.0, -5.0), Vec3::new(40.0, 40.0, 0.0)));
    let body = ok(solidcraft_kernel::boolean(&boss, &plate, BoolOp::Union)).unwrap();
    let quick = assert_quick_level_within(&facets_of(&body, 0.005, 0), &flat(10.0), 4.0, 30.0, cell, "boss");
    let hole: Vec<_> = quick.loops.iter().filter(|lp| signed_area2(lp) < 0.0).cloned().collect();
    assert_eq!(hole.len(), 1, "one hole round the boss");
    for p in along_loops(&hole) {
        let (dx, dy) = ((p[0].abs() - 10.0).max(0.0), (p[1].abs() - 10.0).max(0.0));
        let off = if p[0].abs() <= 10.0 || p[1].abs() <= 10.0 { (p[0].abs() - 10.0).max(p[1].abs() - 10.0) } else { dx.hypot(dy) };
        assert!(off >= 5.0 - 1e-9 && off <= 5.0 + 3.0 * cell, "({}, {}) stands {off} off the boss", p[0], p[1]);
    }
}

#[test]
fn the_quick_level_keeps_each_surface_group_s_own_offset() {
    use solidcraft_cam_surface::Offset;
    // A hole of radius 5 whose faces are a group cut with 0.5 left across: a ball of radius 3 at
    // -5 goes where its centre is within 1.5 of the axis (2 with nothing left).
    let body = block_with_hole();
    let t = tool(ToolKind::BallEndMill, 6.0, 3.0);
    let cell = 0.05;
    let reach = |stack: &Stack, group: usize, what: &str| {
        let quick = assert_quick_level_within(&facets_of(&body, 0.002, group), stack, -5.0, 6.0, cell, what);
        assert_eq!(quick.loops.len(), 1, "{what}: one loop in the hole");
        along_loops(&quick.loops).iter().map(|p| p[0].hypot(p[1])).fold(0.0, f64::max)
    };
    let grouped = Stack::grouped(&t, Offset::stock(0.0), &[Offset { radial: 0.5, axial: 0.2, holder: 0.0 }]).unwrap();
    let kept = reach(&grouped, 1, "group 1");
    assert!(kept <= 1.5 + 1e-9 && kept >= 1.5 - 3.0 * cell, "the group's faces keep the ball's centre within 1.5: {kept}");
    let plain = reach(&grouped, 0, "group 0");
    assert!(plain <= 2.0 + 1e-9 && plain >= 2.0 - 3.0 * cell, "the same faces in group 0 let it out to 2: {plain}");
}

/// Each pass of `moves` (a run of cutting moves along X at one Y, from the plunge's end), as its
/// Y and its tip points in order.
fn passes_along_x(moves: &[solidcraft_cam_model::Move], feed: f64, plunge_feed: f64) -> Vec<(f64, Vec<[f64; 3]>)> {
    use solidcraft_cam_model::MoveKind;
    let mut out: Vec<(f64, Vec<[f64; 3]>)> = Vec::new();
    let mut open = false;
    for m in moves {
        let on_pass = open && out.last().is_some_and(|(y, _)| m.to[1] == *y) && (m.feed == feed || matches!(m.kind, MoveKind::Arc { .. }));
        if on_pass {
            if let Some((_, pts)) = out.last_mut() {
                pts.push(m.to);
            }
        } else if m.kind == MoveKind::Linear && m.feed == plunge_feed {
            out.push((m.to[1], vec![m.to]));
            open = true;
        } else {
            open = false;
        }
    }
    out
}

/// The height of the polyline `pts` (in X order either way) at `x`, `None` off its ends.
fn height_along(pts: &[[f64; 3]], x: f64) -> Option<f64> {
    pts.windows(2).find_map(|w| {
        let (a, b) = (w[0], w[1]);
        let (lo, hi) = (a[0].min(b[0]), a[0].max(b[0]));
        (x >= lo - 1e-12 && x <= hi + 1e-12).then(|| if hi - lo < 1e-15 { a[2].max(b[2]) } else { a[2] + (b[2] - a[2]) * (x - a[0]) / (b[0] - a[0]) })
    })
}

/// The distance in the plane of a pass along X (from `q` to the polyline `pts`, X and Z).
fn distance_in_xz(pts: &[[f64; 3]], q: [f64; 3]) -> f64 {
    pts.windows(2)
        .map(|w| {
            let (a, b) = (w[0], w[1]);
            let (dx, dz) = (b[0] - a[0], b[2] - a[2]);
            let len2 = dx * dx + dz * dz;
            let t = if len2 > 0.0 { (((q[0] - a[0]) * dx + (q[2] - a[2]) * dz) / len2).clamp(0.0, 1.0) } else { 0.0 };
            (q[0] - a[0] - t * dx).hypot(q[2] - a[2] - t * dz)
        })
        .fold(f64::INFINITY, f64::min)
}

/// Smoothed Parallel passes against the heights followed, at every place along them (Verify
/// Vera's ruling on the raised passes: the tolerance is a distance along the surface's normal,
/// as every other smoothing reads it): (i) within a quarter of the op's tolerance T (in 3D) of
/// the followed polyline raised by T/4, (ii) so within T of the followed polyline itself, and
/// (iii) never below the true height of the tool over the part. With smoothing off the passes
/// are the followed points themselves, to the bit.
#[test]
fn smoothed_parallel_passes_stay_within_the_tolerance_of_the_followed_heights_and_never_below_the_part() {
    use solidcraft_cam_model::{CutDirection, Move, MoveKind};
    use solidcraft_cam_surface::parallel::{self, Parallel};
    let set = |smoothing: Option<f64>, floor: f64| Parallel {
        stepover: 8.0,
        angle: 0.0,
        floor,
        tolerance: TOL / 2.0,
        link_z: 5.0,
        plunge_from: 2.0,
        direction: CutDirection::Climb,
        feed: 1000.0,
        plunge_feed: 300.0,
        smoothing,
    };
    let block = ok(solidcraft_kernel::box_solid(Vec3::new(-30.0, -30.0, -30.0), Vec3::new(30.0, 30.0, 0.0)));
    let bowl = ok(solidcraft_kernel::sphere(Vec3::ZERO, 15.0));
    let cavity = Part3d::read(&[ok(solidcraft_kernel::boolean(&block, &bowl, BoolOp::Cut)).unwrap().record()], &Frame::IDENTITY).unwrap();
    let sphere = sphere_part(20.0);
    // The true tip heights: a ball of radius 5 over the sphere of radius 20 (or the floor at 0),
    // a ball of radius 4 in the cavity of radius 15 (its centre within 11 of the origin; the
    // square of half side 7 keeps it clear of the rim).
    let over_sphere = |x: f64, y: f64| on_sphere(20.0, 5.0, 5.0, x.hypot(y)).max(0.0);
    let in_cavity = |x: f64, y: f64| -(121.0 - x * x - y * y).sqrt() - 4.0;
    let cases: [(&Part3d, Stack, f64, f64, &dyn Fn(f64, f64) -> f64); 2] =
        [(&sphere, ball(10.0), 16.0, 0.0, &over_sphere), (&cavity, ball(8.0), 7.0, -100.0, &in_cavity)];
    // The op's tolerance T: the strategy follows at T/2 and smooths at T/2, of which T/4 is the lift.
    let t = TOL;
    for (part, stack, half, floor, truth) in cases {
        let square = vec![vec![[-half, -half], [half, -half], [half, half], [-half, half]]];
        let plain = parallel::parallel(part, &stack, &square, &set(None, floor), Stop::NEVER).unwrap();
        let smooth = parallel::parallel(part, &stack, &square, &set(Some(TOL / 2.0), floor), Stop::NEVER).unwrap();
        let followed = passes_along_x(&plain.moves, 1000.0, 300.0);
        assert!(followed.len() >= 3, "{} passes", followed.len());
        // Off: each pass is exactly what following its line gives.
        for (y, pts) in &followed {
            let (a, b) = (pts[0], pts[pts.len() - 1]);
            let f = solidcraft_cam_surface::path::follow(part, &stack, [a[0], a[1]], [b[0], b[1]], floor, TOL / 2.0, Stop::NEVER).unwrap();
            assert_eq!(&f.points, pts, "pass at y {y}");
        }
        // On: every place along every smoothed cutting move, against the followed pass under it.
        let mut checked = 0;
        let mut at: Option<[f64; 3]> = None;
        for m in &smooth.moves {
            let cutting = matches!(m.kind, MoveKind::Arc { .. }) || (m.kind == MoveKind::Linear && m.feed == 1000.0);
            if let Some(p) = at
                && cutting
                && let Some((_, pts)) = followed.iter().find(|(y, _)| *y == p[1] && *y == m.to[1])
            {
                let start = Move { kind: MoveKind::Rapid, to: p, axis: m.axis, feed: 0.0, role: Default::default() };
                let raised: Vec<[f64; 3]> = pts.iter().map(|p| [p[0], p[1], p[2] + t / 4.0]).collect();
                for q in densely(&[start, m.clone()]) {
                    if height_along(pts, q[0]).is_none() {
                        continue;
                    }
                    let d = distance_in_xz(&raised, q);
                    assert!(d <= t / 4.0 + 1e-9, "(i) {d} from the raised followed pass at {q:?}");
                    let d = distance_in_xz(pts, q);
                    assert!(d <= t + 1e-9, "(ii) {d} from the followed pass at {q:?}");
                    let want = truth(q[0], q[1]);
                    assert!(q[2] >= want - 1e-9, "(iii) {q:?} below the part's true height {want}");
                    checked += 1;
                }
            }
            at = Some(m.to);
        }
        assert!(checked > 1000, "{checked} places checked");
    }
}

/// Raised by twice the chord sag, smoothed Parallel passes take arcs on a flat-topped stretch and
/// on a 30 degree slope of a lying cylinder, where passes sitting on the followed heights took
/// none (the proof's lowered tool sat in the part at every arc's start).
#[test]
fn smoothed_parallel_passes_take_arcs_on_a_near_flat_and_on_a_thirty_degree_slope() {
    use solidcraft_cam_model::{CutDirection, MoveKind};
    use solidcraft_cam_surface::parallel::{self, Parallel};
    // Axis along Y through the origin, radius 30: the slope at X is asin(X / 30).
    let body = ok(solidcraft_kernel::cylinder(Vec3::new(0.0, -20.0, 0.0), Vec3::new(0.0, 1.0, 0.0), 30.0, 40.0));
    let part = Part3d::read(&[body.record()], &Frame::IDENTITY).unwrap();
    let stack = ball(6.0);
    let set = Parallel {
        stepover: 4.0,
        angle: 0.0,
        floor: -40.0,
        tolerance: TOL / 2.0,
        link_z: 40.0,
        plunge_from: 2.0,
        direction: CutDirection::Climb,
        feed: 1000.0,
        plunge_feed: 300.0,
        smoothing: Some(TOL / 2.0),
    };
    // Near flat (up to 8 degrees) and round 30 degrees (24 to 37).
    for (x0, x1, what) in [(-4.0, 4.0, "near flat"), (12.0, 18.0, "30 degree slope")] {
        let area = vec![vec![[x0, -10.0], [x1, -10.0], [x1, 10.0], [x0, 10.0]]];
        let made = parallel::parallel(&part, &stack, &area, &set, Stop::NEVER).unwrap();
        let arcs = made.moves.iter().filter(|m| matches!(m.kind, MoveKind::Arc { .. })).count();
        eprintln!("{what}: {arcs} arcs in {} moves", made.moves.len());
        assert!(arcs > 0, "{what}: no arcs");
    }
}

/// One upright end face of a bar picked alone (SurfCAM row 260, 2026-12-23: +X was cut, -X never,
/// with nothing said): the outline that bounds the tool's centre reaches all the places where the
/// tool touches the face, whichever side it is on and wherever the bar stands on the grid.
#[test]
fn the_outline_of_one_end_face_reaches_the_tool_touching_it() {
    for (long, wide, at) in [(100.0, 20.0, 0.0), (163.7, 41.3, 0.137), (254.0, 63.5, -31.77)] {
        let bar = ok(solidcraft_kernel::box_solid(Vec3::new(at, at, 0.0), Vec3::new(at + long, at + wide, 12.7)));
        let whole = Part3d::read(&[bar.record()], &Frame::IDENTITY).unwrap();
        let grow = 6.35;
        for (axis, value, out) in [(0, at, -1.0), (0, at + long, 1.0), (1, at, -1.0), (1, at + wide, 1.0)] {
            let mut face = whole.clone();
            face.patches.retain(|p| (p.bounds.min[axis] - value).abs() < 1e-6 && (p.bounds.max[axis] - value).abs() < 1e-6);
            assert_eq!(face.patches.len(), 1);
            let region = solidcraft_cam_surface::silhouette::outline(&face, grow, Stop::NEVER).unwrap();
            let (lo, hi) = if axis == 0 { (at, at + wide) } else { (at, at + long) };
            for k in 0..=200 {
                let along = lo + (hi - lo) * k as f64 / 200.0;
                let off = value + out * (grow - 1e-3);
                let q = if axis == 0 { [off, along] } else { [along, off] };
                assert!(solidcraft_cam_surface::region::holds(&region, q, q, 1e-9), "bar {long}, face {axis} {out}: {q:?} is outside {region:?}");
            }
        }
    }
}

#[test]
fn each_end_face_of_a_bar_picked_alone_gets_its_wall_passes() {
    // SurfCAM rows 188, 236 and 260 (2026-12-23): 3D Contour on the -X end of a bar cut two corner
    // arcs at each height and never the wall between them, and said nothing. +X was cut.
    use solidcraft_cam_model::MoveKind;
    use solidcraft_cam_surface::steep::{SteepShallow, contours};
    let (lx, ly, h, r) = (137.0, 33.0, 13.0, 6.35);
    let bar = ok(solidcraft_kernel::box_solid(Vec3::new(-0.5 * lx, -0.5 * ly, 0.0), Vec3::new(0.5 * lx, 0.5 * ly, h)));
    let whole = Part3d::read(&[bar.record()], &Frame::IDENTITY).unwrap();
    let stack = Stack::of(&tool(ToolKind::FlatEndMill, 2.0 * r, 0.0), 0.0).unwrap();
    let s = SteepShallow {
        slope: 30f64.to_radians(),
        stepdown: 2.54,
        stepover: 4.0,
        overlap: 2.0,
        shallow_angle: 0.0,
        top: h,
        floor: 0.0,
        tolerance: 0.005,
        link_z: h + 5.0,
        plunge_from: 2.54,
        direction: solidcraft_cam_model::CutDirection::Climb,
        feed: 1000.0,
        plunge_feed: 300.0,
        smoothing: Some(0.005),
        edge_band: None,
        spiral: false,
        wall_left: 0.0,
    };
    for (axis, value) in [(0, -0.5 * lx), (0, 0.5 * lx), (1, -0.5 * ly), (1, 0.5 * ly)] {
        let mut face = whole.clone();
        face.patches.retain(|p| (p.bounds.min[axis] - value).abs() < 1e-6 && (p.bounds.max[axis] - value).abs() < 1e-6);
        let region = solidcraft_cam_surface::silhouette::outline(&face, r + 0.02, Stop::NEVER).unwrap();
        let got = contours(&whole, &stack, &region, &s, Stop::NEVER).unwrap();
        let wide = if axis == 0 { ly } else { lx };
        // How far each height's moves run along the wall, the tool a radius off it.
        let mut along: Vec<(f64, f64)> = Vec::new();
        let mut at = [f64::NAN; 3];
        for m in &got.moves {
            let cuts = !matches!(m.kind, MoveKind::Rapid | MoveKind::Section { .. });
            let on = |q: [f64; 3]| ((q[axis] - value).abs() - r).abs() < 0.02;
            if cuts && (m.to[2] - at[2]).abs() < 1e-9 && on(at) && on(m.to) {
                let d = (m.to[1 - axis] - at[1 - axis]).abs();
                match along.iter_mut().find(|(z, _)| (z - m.to[2]).abs() < 1e-6) {
                    Some(l) => l.1 += d,
                    None => along.push((m.to[2], d)),
                }
            }
            at = m.to;
        }
        let whole_wall = along.iter().filter(|(_, d)| *d > 0.99 * wide).count();
        assert!(whole_wall >= 5, "axis {axis} at {value}: {along:?}, {:?}", got.findings);
    }
}

#[test]
fn faces_picked_one_inside_another_give_a_boundary_that_can_be_used() {
    // The four walls of a block 100 square and, in the middle of it, the four of a small one.
    use solidcraft_cam_surface::region::{check_region, holds};
    use solidcraft_cam_surface::silhouette::{outline, outline_with_holes};
    let block = |h: f64, z: f64| ok(solidcraft_kernel::box_solid(Vec3::new(-h, -h, z), Vec3::new(h, h, z + 10.0)));
    let (big, small) = (block(50.0, 0.0), block(8.0, 10.0));
    let mut walls = Part3d::read(&[big.record(), small.record()], &Frame::IDENTITY).unwrap();
    walls.patches.retain(|p| (0..2).any(|k| p.bounds.max[k] - p.bounds.min[k] < 1e-6));
    assert_eq!(walls.patches.len(), 8);
    let r = 5.0;
    let filled = outline(&walls, r, Stop::NEVER).unwrap();
    check_region(&filled).unwrap();
    assert_eq!(filled.len(), 1);
    let open = outline_with_holes(&walls, r, Stop::NEVER).unwrap();
    check_region(&open).unwrap();
    let at = |x: f64| holds(&open, [x, 0.0], [x, 0.0], 0.0);
    // The small block's middle is 8 from its walls, and half way out is far from every wall.
    for (x, inside) in [(0.0, false), (8.0, true), (12.5, true), (30.0, false), (46.0, true), (50.0, true), (54.5, true), (57.0, false)] {
        assert_eq!(at(x), inside, "at {x}: {open:?}");
    }
}

/// Rows both ways along a round-bottomed groove, by a ball smaller than it: the straight way from one
/// row's end to the next cuts the corner of the hollow, by a few ten-thousandths. The tool goes over the
/// groove's surface instead of lifting at every row, also where the rows end along a slanted edge,
/// farther apart than two stepovers.
#[test]
fn rows_along_a_groove_are_joined_over_its_surface_without_lifting() {
    use solidcraft_cam_model::{CutDirection, MoveKind};
    use solidcraft_cam_surface::parallel::{Parallel, parallel};
    let (radius, n) = (8.0, 80);
    let at = |k: usize| {
        let (s, c) = (-1.0 + 2.0 * k as f64 / n as f64).det_sin_cos();
        [radius * s, radius * (1.0 - c)]
    };
    let mut tris = Vec::new();
    for k in 0..n {
        let ([y0, z0], [y1, z1]) = (at(k), at(k + 1));
        let q = [[-40.0, y0, z0], [40.0, y0, z0], [40.0, y1, z1], [-40.0, y1, z1]];
        tris.extend([([q[0], q[1], q[2]], 0usize), ([q[0], q[2], q[3]], 0usize)]);
    }
    let part = solidcraft_cam_surface::facets::Facets::new(tris, 0.002).unwrap();
    let stack = ball(10.0);
    let set = Parallel {
        stepover: 0.3,
        angle: 0.0,
        floor: 0.0,
        tolerance: TOL,
        link_z: 30.0,
        plunge_from: 2.0,
        direction: CutDirection::Both,
        feed: 1000.0,
        plunge_feed: 300.0,
        smoothing: None,
    };
    for slant in [0.0, 5.0] {
        let region = vec![vec![[-20.0, -2.0], [20.0, -2.0], [20.0 + 4.0 * slant, 2.0], [-20.0, 2.0]]];
        let moves = parallel(&part, &stack, &region, &set, Stop::NEVER).unwrap().moves;
        let first = moves.iter().position(|m| m.kind == MoveKind::Linear && m.feed == set.feed).unwrap();
        let rapids = moves[first..].iter().filter(|m| m.kind == MoveKind::Rapid).count();
        let crossed = moves[first..].windows(2).filter(|w| w[0].to[1] != w[1].to[1]).count();
        assert!(crossed >= 13, "{crossed}");
        // The last lift, if it has one.
        assert!(rapids <= 1, "slant {slant}: {rapids} rapids between the rows");
        for w in moves[first..].windows(2).filter(|w| w[1].kind == MoveKind::Linear) {
            let clear = solidcraft_cam_surface::search::Surface::check_move(&part, &stack, w[0].to, w[1].to, 1e-4, Stop::NEVER).unwrap();
            assert!(clear != MoveCheck::Hit, "{:?} to {:?}: {clear:?}", w[0].to, w[1].to);
        }
    }
}

/// A boundary by the contact point: a ball finishing a 45 degree slope touches it all over the drawn
/// square and nowhere outside, though its center goes past the square's low side; the same boundary
/// for its center leaves a strip there and cuts one past the other side. An upright wall is judged by
/// the side of the tool that runs along it.
#[test]
fn a_contact_boundary_is_judged_where_the_tool_touches() {
    use solidcraft_cam_model::{CutDirection, MoveKind};
    use solidcraft_cam_surface::parallel::{Parallel, parallel};
    use solidcraft_cam_surface::picked::TouchedWithin;
    let slope = |x: f64, y: f64| [x, y, x];
    let q = [slope(-60.0, -60.0), slope(60.0, -60.0), slope(60.0, 60.0), slope(-60.0, 60.0)];
    let part = solidcraft_cam_surface::facets::Facets::new(vec![([q[0], q[1], q[2]], 0usize), ([q[0], q[2], q[3]], 0)], 0.001).unwrap();
    let stack = ball(10.0);
    let set = Parallel {
        stepover: 0.5,
        angle: 0.0,
        floor: -80.0,
        tolerance: TOL,
        link_z: 80.0,
        plunge_from: 2.0,
        direction: CutDirection::Both,
        feed: 1000.0,
        plunge_feed: 300.0,
        smoothing: None,
    };
    let drawn = vec![vec![[-10.0, -10.0], [10.0, -10.0], [10.0, 10.0], [-10.0, 10.0]]];
    let grown = vec![vec![[-15.1, -15.1], [15.1, -15.1], [15.1, 15.1], [-15.1, 15.1]]];
    // The ball's center stands off the slope along its normal: where it touches is that far up the slope in x.
    let off = 5.0 * std::f64::consts::FRAC_1_SQRT_2;
    let touched = |moves: &[solidcraft_cam_model::Move]| {
        let cut = moves.iter().filter(|m| m.kind == MoveKind::Linear && m.feed == set.feed).map(|m| [m.to[0] + off, m.to[1]]);
        cut.fold([f64::MAX, f64::MIN, f64::MAX, f64::MIN], |b, p| [b[0].min(p[0]), b[1].max(p[0]), b[2].min(p[1]), b[3].max(p[1])])
    };
    let by_touch = touched(&parallel(&TouchedWithin { whole: &part, region: Some(&drawn), slopes: None, past: None }, &stack, &grown, &set, Stop::NEVER).unwrap().moves);
    for (got, want, slack) in [(by_touch[0], -10.0, 0.03), (by_touch[1], 10.0, 0.03), (by_touch[2], -10.0, 0.5), (by_touch[3], 10.0, 0.5)] {
        assert!((got - want).abs() < slack && got.abs() < 10.03, "{by_touch:?}");
    }
    let by_center = touched(&parallel(&part, &stack, &drawn, &set, Stop::NEVER).unwrap().moves);
    assert!((by_center[0] + 10.0 - off).abs() < 0.03 && (by_center[1] - 10.0 - off).abs() < 0.03, "{by_center:?}");
}

/// A square with a big hole and a small one, grown by 5: outside it reaches 5 past the square, the
/// big hole is 5 smaller all round, and the small one is gone.
#[test]
fn a_drawn_region_is_grown_outward_and_into_its_holes() {
    use solidcraft_cam_surface::region::{area2, check_region};
    let square = |c: [f64; 2], h: f64| vec![[c[0] - h, c[1] - h], [c[0] + h, c[1] - h], [c[0] + h, c[1] + h], [c[0] - h, c[1] + h]];
    let mut hole = square([-15.0, 0.0], 12.0);
    hole.reverse();
    let loops = vec![square([0.0, 0.0], 40.0), hole, square([25.0, 0.0], 3.0)];
    let grown = solidcraft_cam_surface::silhouette::grown(&loops, 5.0, Stop::NEVER).unwrap();
    assert_eq!(grown.len(), 2, "{grown:?}");
    check_region(&grown).unwrap();
    for (lp, half) in grown.iter().zip([45.0, 7.0]) {
        let wide = lp.iter().map(|p| p[1]).fold(f64::MIN, f64::max);
        assert!((wide - half).abs() < 1.0, "{wide} against {half}");
    }
    assert!(area2(&grown[0]) > 0.0 && area2(&grown[1]) < 0.0);
}
