//! Part solid tests: the kernel's distance against the analytic one for the same shapes.

use cad_geom::det::DetMath;
use solidcraft_cam_model::{Coolant, Move, MoveKind, Tool, ToolKind, Toolpath};
use solidcraft_cam_sim::{BoxSolid, CylinderSolid, Obstacle, PartCheckOptions, check_part};
use solidcraft_kernel::build::{box_solid, cylinder};
use solidcraft_math::{Vec2, Vec2Geom, Vec3, Vec3Geom};

use crate::{PartSolid, SPLINE_TOLERANCE};

fn block() -> PartSolid {
    PartSolid::new(vec![box_solid(Vec3::new(0.0, 0.0, 0.0), Vec3::new(50.0, 30.0, 20.0)).unwrap()]).unwrap()
}

#[test]
fn a_block_measures_as_the_analytic_box() {
    let part = block();
    let exact = BoxSolid { min: Vec3::ZERO, max: Vec3::new(50.0, 30.0, 20.0) };
    // Inside, outside a face, off an edge and a corner, on a face, and far away (the box's
    // distance there, which for a box is exact anyway).
    for p in [
        [25.0, 15.0, 10.0],
        [10.0, 5.0, 18.0],
        [25.0, -3.0, 10.0],
        [53.0, 34.0, 10.0],
        [-2.0, -2.0, 23.0],
        [25.0, 0.0, 10.0],
        [25.0, 15.0, 40.0],
        [-3.0, 15.0, 10.0],
    ] {
        let p = Vec3::new(p[0], p[1], p[2]);
        let (got, want) = (part.signed_distance(p).unwrap(), exact.signed_distance(p).unwrap());
        assert!((got - want).abs() < 1e-6, "{p:?}: {got} vs {want}");
    }
    let (lo, hi) = part.bounds();
    assert!((lo - Vec3::ZERO).len() < 1e-6 && (hi - Vec3::new(50.0, 30.0, 20.0)).len() < 1e-6);
}

#[test]
fn a_round_body_measures_as_the_analytic_cylinder_and_bodies_join() {
    let bar = cylinder(Vec3::new(100.0, 0.0, 0.0), Vec3::Z, 10.0, 30.0).unwrap();
    let both = PartSolid::new(vec![box_solid(Vec3::ZERO, Vec3::new(50.0, 30.0, 20.0)).unwrap(), bar]).unwrap();
    let exact = CylinderSolid { center: Vec2::new(100.0, 0.0), radius: 10.0, z_min: 0.0, z_max: 30.0 };
    for p in [[100.0, 0.0, 15.0], [104.0, 3.0, 29.0], [113.0, 4.0, 15.0], [100.0, 0.0, 33.0], [112.0, 0.0, 32.0]] {
        let p = Vec3::new(p[0], p[1], p[2]);
        let (got, want) = (both.signed_distance(p).unwrap(), exact.signed_distance(p).unwrap());
        // Never above the truth; outside a round face held as a spline, under it by at most the
        // spline tolerance.
        assert!(got <= want + 1e-6 && got >= want - SPLINE_TOLERANCE - 1e-6, "{p:?}: {got} vs {want}");
    }
    // Between the two, nearer the block: the block's 5.
    assert!((both.signed_distance(Vec3::new(55.0, 15.0, 10.0)).unwrap() - 5.0).abs() < 1e-6);
    assert!(PartSolid::new(Vec::new()).is_err());
}

#[test]
fn far_away_the_distance_is_the_boxs_and_never_more_than_the_truth() {
    let bar = PartSolid::new(vec![cylinder(Vec3::ZERO, Vec3::Z, 10.0, 30.0).unwrap()]).unwrap();
    let exact = CylinderSolid { center: Vec2::new(0.0, 0.0), radius: 10.0, z_min: 0.0, z_max: 30.0 };
    // 20 out along a diagonal: 20 − 10 from the round face, but only 20/√2·… from the box.
    let p = Vec3::new(20.0, 20.0, 15.0);
    let (got, want) = (bar.signed_distance(p).unwrap(), exact.signed_distance(p).unwrap());
    let gap = 2f64.sqrt() * 10.0;
    assert!((got - gap).abs() < 1e-9 && got <= want, "{got} {want}");
    // Reaching further, it is exact again.
    let wide = bar.with_exact_within(50.0);
    // Reaching further, it is measured on the faces: never above the truth, and at least the
    // box's (here the caps' loose boxes, 13.9 across where the disc is 10, hold it under).
    let got = wide.signed_distance(p).unwrap();
    assert!(got <= want + 1e-9 && got >= gap - 1e-9, "{got} {want}");
}

fn flat(d: f64) -> Tool {
    Tool {
        id: "t".into(),
        number: 1,
        length_offset: 1,
        diameter_offset: 1,
        kind: ToolKind::FlatEndMill,
        description: String::new(),
        vendor: None,
        product_id: None,
        diameter: d,
        corner_radius: 0.0,
        tip_angle: None,
        flute_length: 20.0,
        shoulder_length: 20.0,
        body_length: 30.0,
        overall_length: 50.0,
        shaft_diameter: d,
        neck_diameter: None,
        shaft: Vec::new(),
        taper_angle: None,
        flutes: 3,
        thread_pitch: None,
        thread_teeth: None,
        centre_cutting: None,
        profile_angle: None,
        tip_diameter: None,
        material: None,
        coolant: Coolant::Flood,
        holder: None,
        manual_tool_change: false,
        presets: Vec::new(),
        extra: Default::default(),
        source: None,
    }
}

fn wall_pass(y: f64) -> Toolpath {
    let m = |kind, to: [f64; 3], feed| Move { role: solidcraft_cam_model::MoveRole::Auto, kind, to, axis: [0.0, 0.0, 1.0], feed };
    Toolpath {
        operation: "op".into(),
        tool: "t".into(),
        spindle_rpm: 10000.0,
        coolant: Coolant::Flood,
        work_plane: None,
        findings: Vec::new(),
        control_profile: None,
        moves: vec![
            m(MoveKind::Rapid, [20.0, y, 30.0], 0.0),
            m(MoveKind::Rapid, [20.0, y, 10.0], 0.0),
            m(MoveKind::Linear, [30.0, y, 10.0], 1000.0),
            m(MoveKind::Rapid, [30.0, y, 30.0], 0.0),
        ],
    }
}

#[test]
fn a_pass_along_the_real_parts_wall_is_clear_and_one_into_it_gouges() {
    let part = block();
    let opts = PartCheckOptions { pose_step: 5.0, ..PartCheckOptions::default() };
    // The tool's side on the y = 0 wall: clear, touching.
    let r = check_part(&wall_pass(-5.0), &flat(10.0), Some(&part), None, &opts).unwrap();
    assert!(r.events.is_empty(), "{:?}", r.events);
    assert!((0.0..=opts.resolution).contains(&r.min_clearance[2].unwrap()));
    // 0.1 into it: a gouge 0.1 deep (to the resolution, never deeper).
    let r = check_part(&wall_pass(-4.9), &flat(10.0), Some(&part), None, &opts).unwrap();
    let e = r.first_gouge().unwrap();
    assert_eq!(e.move_index, 2);
    assert!((0.1 - opts.resolution..=0.1 + 1e-6).contains(&e.depth), "{}", e.depth);
}

#[test]
fn box_bounds_hold_without_asking_the_kernel() {
    let part = block();
    // Clear of the block by 3 in X: at least 3 (the true least is 3); touching it: no claim.
    let b = part.box_bounds(Vec3::new(53.0, 0.0, 0.0), Vec3::new(60.0, 10.0, 10.0)).unwrap().unwrap();
    assert!((b.0 - 3.0).abs() < 1e-9 && b.1 == f64::INFINITY);
    // Reaching 10 into the block's box: no point of it is more than 10 inside the block.
    let b = part.box_bounds(Vec3::new(40.0, 0.0, 0.0), Vec3::new(60.0, 10.0, 10.0)).unwrap().unwrap();
    assert!((-10.0 - 1e-3..=-10.0).contains(&b.0), "{}", b.0);
    // Lying on its top (or a hair into it): not in it by more than that hair.
    let b = part.box_bounds(Vec3::new(10.0, 10.0, 20.0 - 1e-9), Vec3::new(20.0, 20.0, 25.0)).unwrap().unwrap();
    assert!((-1e-3..=0.0).contains(&b.0), "{}", b.0);
}

#[test]
fn outside_the_value_is_never_above_the_true_distance() {
    // A block and a bar, sampled all round (in, out, near edges and rims): never above the
    // analytic signed distance anywhere, so a check that prunes by it never misses a gouge.
    let part = PartSolid::new(vec![
        box_solid(Vec3::ZERO, Vec3::new(50.0, 30.0, 20.0)).unwrap(),
        cylinder(Vec3::new(80.0, 15.0, 0.0), Vec3::Z, 10.0, 30.0).unwrap(),
    ])
    .unwrap();
    let block = BoxSolid { min: Vec3::ZERO, max: Vec3::new(50.0, 30.0, 20.0) };
    let bar = CylinderSolid { center: Vec2::new(80.0, 15.0), radius: 10.0, z_min: 0.0, z_max: 30.0 };
    let mut n = 0;
    for i in 0..=12 {
        for j in 0..=6 {
            for k in 0..=6 {
                let p = Vec3::new(-6.0 + 9.0 * i as f64 + 0.37, -6.0 + 7.0 * j as f64 + 0.21, -4.0 + 6.0 * k as f64 + 0.13);
                let want = block.signed_distance(p).unwrap().min(bar.signed_distance(p).unwrap());
                let got = part.signed_distance(p).unwrap();
                // Never above the true value, but where a gouge is sure (given within the slack).
                assert!(got <= want + 1e-6 || got < -0.01, "{p:?}: {got} above the true {want}");
                assert!((got < 0.0) == (want < 0.0) || want.abs() < 1e-6, "{p:?}: the sign of {got} is not that of {want}");
                n += 1;
            }
        }
    }
    assert!(n > 600);
}

/// Many points asked together give what each asked alone gives (one classification of the body
/// for the batch instead of one a point), across two bodies, inside, outside, on a face and far.
#[test]
fn points_asked_together_measure_as_each_alone() {
    let bar = cylinder(Vec3::new(100.0, 0.0, 0.0), Vec3::Z, 10.0, 30.0).unwrap();
    let part = PartSolid::new(vec![box_solid(Vec3::ZERO, Vec3::new(50.0, 30.0, 20.0)).unwrap(), bar]).unwrap();
    let mut points = Vec::new();
    for i in 0..40 {
        let t = f64::from(i) / 40.0;
        points.push(Vec3::new(-5.0 + 120.0 * t, 15.0 * (t * 7.0).det_sin(), 25.0 * (t * 5.0).det_cos()));
    }
    points.extend([Vec3::new(25.0, 0.0, 10.0), Vec3::new(25.0, 15.0, 10.0), Vec3::new(500.0, 0.0, 0.0), Vec3::new(108.0, 0.0, 5.0)]);
    let together = part.signed_distances(&points).unwrap();
    assert_eq!(together.len(), points.len());
    for (p, got) in points.iter().zip(together) {
        let alone = part.signed_distance(*p).unwrap();
        assert!((got - alone).abs() < 1e-12, "{p:?}: {got} together, {alone} alone");
    }
    assert!(part.signed_distances(&[Vec3::new(f64::NAN, 0.0, 0.0)]).is_err());
}

/// A pass with the tool's tip at height `z` over the block (top at 20), along X at `y`.
fn pass_at(y: f64, z: f64) -> Toolpath {
    let mut t = wall_pass(y);
    for m in &mut t.moves {
        if m.to[2] < 25.0 {
            m.to[2] = z;
        }
    }
    t
}

#[test]
fn a_flat_tool_flush_on_the_parts_top_is_cleared_with_little_work() {
    // A face pass at the model's top: the flat of the tool lies on the flat of the part all
    // over, which a search by distance alone cannot prune.
    let part = block();
    let opts = PartCheckOptions { pose_step: 5.0, ..PartCheckOptions::default() };
    let r = check_part(&pass_at(15.0, 20.0), &flat(10.0), Some(&part), None, &opts).unwrap();
    assert!(r.events.is_empty(), "{:?}", r.events);
    assert!((0.0..=opts.resolution).contains(&r.min_clearance[2].unwrap()), "{:?}", r.min_clearance);
    assert!(r.cells_searched < 2_000, "{} cells", r.cells_searched);
    // 0.1 into the top it is still a gouge, 0.1 deep.
    let r = check_part(&pass_at(15.0, 19.9), &flat(10.0), Some(&part), None, &opts).unwrap();
    let e = r.first_gouge().unwrap();
    assert!((0.1 - opts.resolution..=0.1 + 1e-6).contains(&e.depth), "{}", e.depth);
}

#[test]
fn a_box_reaching_into_a_corner_is_bounded_by_its_least_reach_and_never_above_the_kernels_distance() {
    // The block (50 × 30 × 20) and a bar (radius 10 about (80, 15), 30 tall, held as splines).
    let part = PartSolid::new(vec![
        box_solid(Vec3::ZERO, Vec3::new(50.0, 30.0, 20.0)).unwrap(),
        cylinder(Vec3::new(80.0, 15.0, 0.0), Vec3::Z, 10.0, 30.0).unwrap(),
    ])
    .unwrap();
    // A box over the block's far top corner, 5 into its box in X, 3 in Y and 1 in Z: no point of
    // it is more than 1 inside the block (the least of the three), so the bound is −1 less the
    // body's tolerance, and the kernel's own distance at points inside both is never below it.
    let (lo, hi) = (Vec3::new(45.0, 27.0, 19.0), Vec3::new(60.0, 40.0, 30.0));
    let bound = part.box_bounds(lo, hi).unwrap().unwrap().0;
    assert!((-1.0 - 1e-3..=-1.0).contains(&bound), "{bound}");
    for p in [[45.0, 27.0, 19.0], [46.0, 28.0, 19.5], [49.0, 29.5, 19.1], [47.5, 28.5, 19.0], [50.0, 30.0, 20.0], [45.0, 29.9, 19.9]] {
        let d = part.signed_distance(Vec3::new(p[0], p[1], p[2])).unwrap();
        assert!(d <= 0.0 && bound <= d + 1e-9, "{p:?}: {d} under the bound {bound}");
    }
    // The deepest point of it in the block is its own corner, 1 down from the top: the bound is
    // met there, so it is as tight as a box can give.
    let deepest = part.signed_distance(lo).unwrap();
    assert!((deepest + 1.0).abs() < 1e-6, "{deepest}");
    // Over the bar's top, 5 into its box in X and Y and 2 in Z: −2 less the tolerance, and the
    // kernel's distance inside the round body (shallower still near its rim) is never below it.
    let (lo, hi) = (Vec3::new(85.0, 20.0, 28.0), Vec3::new(100.0, 40.0, 40.0));
    let bound = part.box_bounds(lo, hi).unwrap().unwrap().0;
    assert!((-2.0 - 1e-3..=-2.0).contains(&bound), "{bound}");
    for p in [[85.0, 20.0, 28.0], [86.0, 21.0, 28.5], [85.5, 20.5, 29.0], [86.5, 20.0, 28.2]] {
        let d = part.signed_distance(Vec3::new(p[0], p[1], p[2])).unwrap();
        assert!(d < 0.0 && bound <= d + 1e-9, "{p:?}: {d} under the bound {bound}");
    }
}

#[test]
fn a_finishing_pass_on_the_real_part_checks_the_same_on_one_core_and_on_four() {
    use solidcraft_cam_par::with_threads;
    use solidcraft_cam_sim::check_part_on_cores;
    // A 6 mm ball finishing the block's top, its tip on the face (touching all the way), in
    // raster lines: the kind of pass George's plate sat on in Simulate.
    let ball = Tool { kind: ToolKind::BallEndMill, corner_radius: 3.0, ..flat(6.0) };
    let m = |kind, to: [f64; 3], feed| Move { role: solidcraft_cam_model::MoveRole::Auto, kind, to, axis: [0.0, 0.0, 1.0], feed };
    let mut moves = vec![m(MoveKind::Rapid, [5.0, 5.0, 30.0], 0.0)];
    for k in 0..24 {
        let y = 5.0 + 0.8 * k as f64;
        let (a, b) = if k % 2 == 0 { (5.0, 45.0) } else { (45.0, 5.0) };
        moves.push(m(MoveKind::Linear, [a, y, 20.0], 1000.0));
        moves.push(m(MoveKind::Linear, [b, y, 20.0], 1000.0));
    }
    moves.push(m(MoveKind::Rapid, [5.0, 25.0, 30.0], 0.0));
    let t = Toolpath { moves, ..wall_pass(0.0) };
    let part = block();
    let opts = PartCheckOptions { max_events: 50, ..PartCheckOptions::default() };
    let timed = |cores: usize| {
        let at = std::time::Instant::now();
        let r = with_threads(cores, || check_part_on_cores(&t, &ball, Some(&part), None, &opts, &|| false)).unwrap();
        (r, at.elapsed())
    };
    let one = check_part(&t, &ball, Some(&part), None, &opts).unwrap();
    assert!(one.events.is_empty() && !one.cancelled, "{one:?}");
    let (r1, t1) = timed(1);
    let (r4, t4) = timed(4);
    assert_eq!(r1, one);
    assert_eq!(r4, one);
    // Seen, not asserted: a test never rests on the clock.
    eprintln!("finishing pass part check: 1 core {t1:?}, 4 cores {t4:?}, {} cells", one.cells_searched);
}

#[test]
fn a_small_part_gets_copies_for_every_core_and_a_large_one_a_few() {
    // At least the old seven; one per core besides the caller's for a part of a few hundred faces
    // (a shop PC of 22 or 24 cores), never more than 31; a large part keeps seven.
    assert_eq!(super::copies_for(47, 4), 7);
    assert_eq!(super::copies_for(47, 22), 21);
    assert_eq!(super::copies_for(500, 24), 23);
    assert_eq!(super::copies_for(47, 128), 31);
    assert_eq!(super::copies_for(501, 24), 7);
    assert_eq!(super::copies_for(47, 0), 7);
}

/// A 114 x 113 x 18 plate with a 40 mm round boss 12 high: walls of both kinds, like a plate's.
fn plate_with_a_boss() -> PartSolid {
    let plate = box_solid(Vec3::new(0.0, 0.0, 0.0), Vec3::new(114.0, 113.0, 18.0)).unwrap();
    let boss = cylinder(Vec3::new(57.0, 56.0, 18.0), Vec3::new(0.0, 0.0, 1.0), 20.0, 12.0).unwrap();
    PartSolid::new(vec![plate, boss]).unwrap()
}

#[test]
fn the_facets_sign_as_the_exact_part_and_never_measure_above_the_true_distance() {
    let chord = 0.00125;
    let facets = crate::FacetSolid::from_part(plate_with_a_boss(), chord, 0.01).unwrap();
    assert!(facets.triangles() > 100, "{}", facets.triangles());
    let exact = plate_with_a_boss();
    // The true distance near the boss: the cylinder (radius 20, z 18..30) joined to the plate.
    let truth = |p: Vec3| {
        let boss = CylinderSolid { center: Vec2::new(57.0, 56.0), radius: 20.0, z_min: 18.0, z_max: 30.0 }.signed_distance(p).unwrap();
        let plate = BoxSolid { min: Vec3::ZERO, max: Vec3::new(114.0, 113.0, 18.0) }.signed_distance(p).unwrap();
        boss.min(plate)
    };
    let mut asked = 0;
    for i in 0..24 {
        let a = std::f64::consts::TAU * f64::from(i) / 24.0 + 0.1;
        for r in [19.0, 19.99, 20.0, 20.004, 20.05, 20.5, 25.0] {
            for z in [17.0, 18.003, 24.0, 29.99, 30.02] {
                let p = Vec3::new(57.0 + r * a.det_cos(), 56.0 + r * a.det_sin(), z);
                let (got, want) = (facets.signed_distance(p).unwrap(), truth(p));
                // Two chords and the body's tolerance taken off each side, and a little for
                // the kernel's own surfaces.
                let slack = 2.0 * (chord + 1e-6) * 2.0 + 1e-4;
                // Never above the true value, but where a gouge is sure (given within the slack).
                assert!(got <= want + 1e-6 || got < -0.01, "{p:?}: {got} above the true {want}");
                assert!(got >= want - slack, "{p:?}: {got} far below the true {want}");
                // Deep enough to be a gouge: its depth within the facets' slack, and in the
                // band where only the exact part can say, the exact part's.
                if got < -0.01 {
                    let x = exact.signed_distance(p).unwrap();
                    assert!((got - x).abs() < 2.0 * (chord + 1e-6) + 1e-4, "{p:?}: {got} not {x}");
                    asked += 1;
                }
            }
        }
    }
    assert!(asked > 0);
    // Points asked together measure as each alone.
    let pts: Vec<Vec3> = (0..50)
        .map(|k| Vec3::new(57.0 + 20.0 * (f64::from(k) * 0.3).det_cos(), 56.0 + 20.0 * (f64::from(k) * 0.3).det_sin(), 18.0 + f64::from(k) * 0.25))
        .collect();
    let together = facets.signed_distances(&pts).unwrap();
    for (p, d) in pts.iter().zip(together) {
        assert_eq!(d, facets.signed_distance(*p).unwrap());
    }
    // Box bounds hold every value in the box.
    let (lo, hi) = (Vec3::new(75.0, 50.0, 20.0), Vec3::new(79.0, 54.0, 24.0));
    let (low, high) = facets.box_bounds(lo, hi).unwrap().unwrap();
    for k in 0..64 {
        let f = |n: i32| f64::from((k >> n) & 3) / 3.0;
        let p = Vec3::new(lo.x + 4.0 * f(0), lo.y + 4.0 * f(2), lo.z + 4.0 * f(4));
        let d = facets.signed_distance(p).unwrap();
        assert!(low <= d + 1e-9 && d <= high + 1e-9, "{p:?}: {d} not in {low}..{high}");
    }
}

#[test]
fn a_check_on_the_facets_finds_the_gouges_the_exact_part_finds() {
    let opts = PartCheckOptions { pose_step: 5.0, ..PartCheckOptions::default() };
    let facets = crate::FacetSolid::from_part(block(), 0.00125, opts.tolerance).unwrap();
    let r = check_part(&wall_pass(-5.0), &flat(10.0), Some(&facets), None, &opts).unwrap();
    assert!(r.events.is_empty(), "{:?}", r.events);
    let r = check_part(&wall_pass(-4.9), &flat(10.0), Some(&facets), None, &opts).unwrap();
    let e = r.first_gouge().unwrap();
    assert_eq!(e.move_index, 2);
    // To the resolution, and within the facets' slack of the true depth.
    assert!((0.1 - opts.resolution..=0.1 + 0.01).contains(&e.depth), "{}", e.depth);
}

/// A finishing arc with a 1/4 flat round the boss of [`plate_with_a_boss`], its tip at `z`,
/// `into` mm into the boss's wall, over `degrees`.
fn round_the_boss(z: f64, into: f64, degrees: f64) -> Toolpath {
    let r = 20.0 + 6.35 / 2.0 - into;
    let at = |deg: f64| [57.0 + r * deg.to_radians().det_cos(), 56.0 + r * deg.to_radians().det_sin(), z];
    let arc = MoveKind::Arc { center: [57.0, 56.0, z], normal: [0.0, 0.0, 1.0], ccw: true };
    let moves = vec![
        Move { role: solidcraft_cam_model::MoveRole::Auto, kind: MoveKind::Rapid, to: at(0.0), axis: [0.0, 0.0, 1.0], feed: 0.0 },
        Move { role: solidcraft_cam_model::MoveRole::Auto, kind: arc, to: at(degrees), axis: [0.0, 0.0, 1.0], feed: 1000.0 },
    ];
    Toolpath { moves, ..wall_pass(0.0) }
}

#[test]
fn a_flat_on_the_floor_beside_a_wall_is_cleared_whole_and_one_into_either_still_gouges() {
    // Simulate's check of a finishing contour: the tool stands on the plate's top beside the
    // boss, touching both at no stock to leave. Neither a point nor a ball up its axis can
    // clear that (23 s a lap on facets, Sully's EM 6.35 Contour); the cylinder test can.
    let base = PartCheckOptions::default();
    let opts = PartCheckOptions { clearance_limit: base.tolerance, ..base.clone() };
    let facets = crate::FacetSolid::from_part(plate_with_a_boss(), opts.tolerance / 8.0, opts.tolerance).unwrap();
    let tool = flat(6.35);
    let r = check_part(&round_the_boss(18.0, 0.0, 90.0), &tool, Some(&facets), None, &opts).unwrap();
    assert!(r.events.is_empty(), "{:?}", r.events);
    assert!(r.cells_searched < 2_000, "{} cells", r.cells_searched);
    // 0.1 into the floor, or into the wall, the same gouges as the exact part finds.
    let exact = plate_with_a_boss();
    for (z, into) in [(17.9, 0.0), (18.0, 0.1)] {
        let t = round_the_boss(z, into, 6.0);
        let on = check_part(&t, &tool, Some(&facets), None, &opts).unwrap();
        let want = check_part(&t, &tool, Some(&exact), None, &opts).unwrap();
        let moves = |r: &solidcraft_cam_sim::PartReport| r.events.iter().map(|e| e.move_index).collect::<Vec<_>>();
        assert!(!on.events.is_empty() && moves(&on) == moves(&want), "{z} {into}: {:?} vs {:?}", on.events, want.events);
        let (a, b) = (on.first_gouge().unwrap().depth, want.first_gouge().unwrap().depth);
        assert!((0.1 - opts.resolution..=0.1 + 0.01).contains(&a) && (a - b).abs() <= opts.resolution, "{a} {b}");
    }
}

#[test]
fn a_ball_finishing_over_a_dome_is_cleared_whole_and_one_into_it_still_gouges() {
    // Steep and Shallow, Parallel: a ball on a slope touches the part below its centre, so the
    // search opened about a thousand cells a pose; one distance at the ball's centre clears it.
    let base = PartCheckOptions::default();
    let opts = PartCheckOptions { clearance_limit: base.tolerance, ..base.clone() };
    let ball = Tool { kind: ToolKind::BallEndMill, corner_radius: 3.0, ..flat(6.0) };
    let dome = || PartSolid::new(vec![solidcraft_kernel::build::sphere(Vec3::new(0.0, 0.0, 0.0), 30.0).unwrap()]).unwrap();
    let facets = crate::FacetSolid::from_part(dome(), opts.tolerance / 8.0, opts.tolerance).unwrap();
    // Down the dome's side at `into` mm into it, through 40° of its slope.
    let pass = |into: f64, degrees: u32| {
        let at = |deg: f64| {
            let (c, sn) = (deg.to_radians().det_cos(), deg.to_radians().det_sin());
            [(33.0 - into) * sn, 0.0, (33.0 - into) * c - 3.0]
        };
        let m = |kind, deg: u32, feed| Move { role: solidcraft_cam_model::MoveRole::Auto, kind, to: at(f64::from(deg)), axis: [0.0, 0.0, 1.0], feed };
        let mut moves = vec![m(MoveKind::Rapid, 10, 0.0)];
        moves.extend((11..=10 + degrees).map(|d| m(MoveKind::Linear, d, 1000.0)));
        Toolpath { moves, ..wall_pass(0.0) }
    };
    let r = check_part(&pass(0.0, 40), &ball, Some(&facets), None, &opts).unwrap();
    assert!(r.events.is_empty(), "{:?}", r.events);
    assert!(r.cells_searched < 3_000, "{} cells", r.cells_searched);
    let t = pass(0.1, 2);
    let on = check_part(&t, &ball, Some(&facets), None, &opts).unwrap();
    let want = check_part(&t, &ball, Some(&dome()), None, &opts).unwrap();
    let moves = |r: &solidcraft_cam_sim::PartReport| r.events.iter().map(|e| e.move_index).collect::<Vec<_>>();
    assert!(!on.events.is_empty() && moves(&on) == moves(&want), "{:?} vs {:?}", on.events, want.events);
    let (a, b) = (on.first_gouge().unwrap().depth, want.first_gouge().unwrap().depth);
    assert!((0.1 - opts.resolution..=0.1 + 0.01).contains(&a) && (a - b).abs() <= opts.resolution, "{a} {b}");
}

#[test]
fn a_ball_finishing_over_a_dome_of_a_loose_body_is_still_cleared_whole() {
    // A big plate of the shop's: its STEP body's tolerance (0.01) gave the facets a slack of 0.0225,
    // more than the check's tolerance, so no pose of a finishing ball could be cleared whole on
    // the facets and every one was searched (6,070 cells a move, 164 s for one Steep and
    // Shallow). Where the facets cannot say, the exact part is asked at the ball's centre.
    let base = PartCheckOptions::default();
    let opts = PartCheckOptions { clearance_limit: base.tolerance, ..base.clone() };
    let ball = Tool { kind: ToolKind::BallEndMill, corner_radius: 3.0, ..flat(6.0) };
    let dome = || PartSolid::new(vec![solidcraft_kernel::build::sphere(Vec3::new(0.0, 0.0, 0.0), 30.0).unwrap()]).unwrap();
    let slack = 2.25 * opts.tolerance;
    let facets = crate::FacetSolid::from_part(dome(), opts.tolerance / 8.0, opts.tolerance).unwrap().with_slack(slack);
    let pass = |into: f64, degrees: u32| {
        let at = |deg: f64| {
            let (c, sn) = (deg.to_radians().det_cos(), deg.to_radians().det_sin());
            [(33.0 - into) * sn, 0.0, (33.0 - into) * c - 3.0]
        };
        let m = |kind, deg: u32, feed| Move { kind, to: at(f64::from(deg)), axis: [0.0, 0.0, 1.0], feed, role: Default::default() };
        let mut moves = vec![m(MoveKind::Rapid, 10, 0.0)];
        moves.extend((11..=10 + degrees).map(|d| m(MoveKind::Linear, d, 1000.0)));
        Toolpath { moves, ..wall_pass(0.0) }
    };
    let r = check_part(&pass(0.0, 40), &ball, Some(&facets), None, &opts).unwrap();
    assert!(r.events.is_empty(), "{:?}", r.events);
    assert!(r.cells_searched < 3_000, "{} cells", r.cells_searched);
    // One into it is still found, as on the exact part.
    let t = pass(0.1, 2);
    let on = check_part(&t, &ball, Some(&facets), None, &opts).unwrap();
    let want = check_part(&t, &ball, Some(&dome()), None, &opts).unwrap();
    let moves = |r: &solidcraft_cam_sim::PartReport| r.events.iter().map(|e| e.move_index).collect::<Vec<_>>();
    assert!(!on.events.is_empty() && moves(&on) == moves(&want), "{:?} vs {:?}", on.events, want.events);
}

#[test]
#[ignore = "timing, run by hand"]
fn time_an_adaptive_like_check_on_the_exact_part_and_on_facets() {
    // A 9.525 flat at 0.5 stock to leave, like George's 3D Adaptive, gouges only (Simulate's).
    let m = |kind, to: [f64; 3], feed| Move { role: solidcraft_cam_model::MoveRole::Auto, kind, to, axis: [0.0, 0.0, 1.0], feed };
    let r = 9.525 / 2.0;
    let ring = |rad: f64, z: f64| {
        let mut v = vec![m(MoveKind::Rapid, [57.0 + rad, 56.0, z], 0.0)];
        for i in 1..=180 {
            let a = std::f64::consts::TAU * f64::from(i) / 180.0;
            v.push(m(MoveKind::Linear, [57.0 + rad * a.det_cos(), 56.0 + rad * a.det_sin(), z], 1000.0));
        }
        v
    };
    let line = |a: [f64; 3], b: [f64; 3]| vec![m(MoveKind::Rapid, a, 0.0), m(MoveKind::Linear, b, 1000.0)];
    let tool = flat(9.525);
    let base = PartCheckOptions::default();
    let opts = PartCheckOptions { radial_stock_to_leave: 0.5, axial_stock_to_leave: 0.5, clearance_limit: base.tolerance, ..base.clone() };
    let exact = plate_with_a_boss();
    let made = std::time::Instant::now();
    let facets = crate::FacetSolid::from_part(plate_with_a_boss(), opts.tolerance / 8.0, opts.tolerance).unwrap();
    eprintln!("facets: {} triangles in {:?}", facets.triangles(), made.elapsed());
    for (name, moves) in [
        ("ring on the boss wall", ring(20.0 + 0.5 + r, 24.0)),
        ("ring 0.3 into the stock to leave", ring(20.2 + r, 24.0)),
        ("ring 4 mm out", ring(24.5 + r, 24.0)),
        ("skim of the plate top", line([-6.0, 10.0, 18.5], [120.0, 10.0, 18.5])),
    ] {
        time_one(name, moves, &tool, &opts, &facets, &exact);
    }
    // A finishing contour (no stock to leave) with a 1/4 flat: round the boss on the plate's top,
    // and round the plate's outside down to its bottom (nothing under it).
    let quarter = flat(6.35);
    let finish = PartCheckOptions { clearance_limit: base.tolerance, ..base.clone() };
    let q = 6.35 / 2.0;
    let outside = |z: f64| {
        let mut v = vec![m(MoveKind::Rapid, [-q, -q, z], 0.0)];
        for to in [[114.0 + q, -q, z], [114.0 + q, 113.0 + q, z], [-q, 113.0 + q, z], [-q, -q, z]] {
            v.push(m(MoveKind::Linear, to, 1000.0));
        }
        v
    };
    for (name, moves) in [("contour round the boss on the floor", ring(20.0 + q, 18.0)), ("contour round the plate's outside", outside(0.0))] {
        time_one(name, moves, &quarter, &finish, &facets, &exact);
    }
    // 3D finishing with a 6 mm ball at no stock to leave over a dome (radius 30 about the plate's
    // centre at its bottom) standing on the plate: every pose touches a slope.
    let ball = Tool { kind: ToolKind::BallEndMill, corner_radius: 3.0, ..flat(6.0) };
    let dome_part = || {
        let plate = box_solid(Vec3::new(0.0, 0.0, 0.0), Vec3::new(114.0, 113.0, 18.0)).unwrap();
        let dome = solidcraft_kernel::build::sphere(Vec3::new(57.0, 56.0, 0.0), 30.0).unwrap();
        PartSolid::new(vec![plate, dome]).unwrap()
    };
    let exact = dome_part();
    let facets = crate::FacetSolid::from_part(dome_part(), finish.tolerance / 8.0, finish.tolerance).unwrap();
    let tip = |x: f64, y: f64| {
        let rho = (x - 57.0).det_hypot(y - 56.0);
        let over_dome = if rho < 33.0 { (33.0f64 * 33.0 - rho * rho).sqrt() } else { 0.0 };
        [x, y, over_dome.max(21.0) - 3.0]
    };
    let pass = |y: f64| {
        let mut v = vec![m(MoveKind::Rapid, tip(20.0, y), 0.0)];
        v.extend((1..=148).map(|i| m(MoveKind::Linear, tip(20.0 + 0.5 * f64::from(i), y), 1000.0)));
        v
    };
    for (name, moves) in [("parallel over the dome's top", pass(58.0)), ("parallel down the dome's side", pass(76.0))] {
        time_one(name, moves, &ball, &finish, &facets, &exact);
    }
}

fn time_one(name: &str, moves: Vec<Move>, tool: &Tool, opts: &PartCheckOptions, facets: &crate::FacetSolid, exact: &PartSolid) {
    use solidcraft_cam_par::with_threads;
    use solidcraft_cam_sim::check_part_on_cores;
    // GP_ONLY=<words> times only the passes whose name holds them.
    if std::env::var("GP_ONLY").is_ok_and(|w| !name.contains(w.as_str())) {
        return;
    }
    {
        let t = Toolpath { moves, ..wall_pass(0.0) };
        let on_facets = std::time::Instant::now();
        let f = with_threads(1, || check_part_on_cores(&t, tool, Some(facets), None, opts, &|| false)).unwrap();
        let tf = on_facets.elapsed();
        eprintln!("{name}: facets {tf:?} ({} cells, {} events)", f.cells_searched, f.events.len());
        // The exact part takes minutes a ring along a wall: GP_EXACT=1 to compare.
        if std::env::var_os("GP_EXACT").is_some() {
            let on_exact = std::time::Instant::now();
            let x = with_threads(1, || check_part_on_cores(&t, tool, Some(exact), None, opts, &|| false)).unwrap();
            eprintln!("{name}: exact {:?} ({} cells, {} events)", on_exact.elapsed(), x.cells_searched, x.events.len());
            assert_eq!(f.events.len(), x.events.len(), "{name}");
        }
    }
}

/// The exact signed distance at `p` to `body`: the kernel's point classification and its
/// nearest point on the faces.
fn exact_signed(body: &solidcraft_kernel::Body, p: Vec3) -> f64 {
    let faces: Vec<usize> = (0..body.face_count()).collect();
    let d = body.closest_to_point(&faces, &[], [p.x, p.y, p.z]).unwrap().unwrap().distance;
    match body.classify_point(p).unwrap() {
        solidcraft_kernel::PointClass::Inside => -d,
        solidcraft_kernel::PointClass::OnBoundary => 0.0,
        solidcraft_kernel::PointClass::Outside => d,
    }
}

/// The facets' own distance against the exact one at points through and around `body`'s box:
/// never further apart than half the slack taken off (the facets' chord and the body's
/// tolerance), which is what makes the value given a lower bound.
fn facets_within_half_their_slack(name: &str, body: solidcraft_kernel::Body, chord: f64, per_side: u32) {
    let b = body.exact_bounds().unwrap();
    let (lo, hi) = (Vec3::new(b.min.x, b.min.y, b.min.z), Vec3::new(b.max.x, b.max.y, b.max.z));
    let facets = crate::FacetSolid::from_part(PartSolid::new(vec![body.clone()]).unwrap(), chord, 0.01).unwrap();
    let mut worst = 0.0_f64;
    let mut slack = 0.0;
    let pad = (hi - lo) * 0.1;
    for i in 0..per_side {
        for j in 0..per_side {
            for k in 0..per_side {
                // Off the grid's even spacing, so points fall near faces at all heights.
                let f = |n: u32| (f64::from(n) + 0.37) / f64::from(per_side);
                let p = Vec3::new(
                    lo.x - pad.x + (hi.x - lo.x + 2.0 * pad.x) * f(i),
                    lo.y - pad.y + (hi.y - lo.y + 2.0 * pad.y) * f(j),
                    lo.z - pad.z + (hi.z - lo.z + 2.0 * pad.z) * f(k),
                );
                let (mesh, s) = facets.mesh_distance(p);
                slack = s;
                worst = worst.max((mesh - exact_signed(&body, p)).abs());
            }
        }
    }
    eprintln!("{name}: {} facets, worst |mesh - exact| {worst:.6} mm, slack {slack:.6} mm", facets.triangles());
    assert!(worst <= slack / 2.0, "{name}: {worst} over half the slack {slack}");
}

#[test]
fn the_facets_of_fillets_tori_spheres_and_splines_stand_within_half_their_slack() {
    use solidcraft_kernel::build::{loft, sphere, torus};
    use solidcraft_math::{Loop2, Plane, PlaneGeom};
    let chord = 0.00125;
    let block = box_solid(Vec3::new(0.0, 0.0, 0.0), Vec3::new(40.0, 30.0, 20.0)).unwrap();
    let filleted = solidcraft_kernel::fillet_radii(&block, &[(Vec3::new(40.0, 15.0, 20.0), 5.0)]).unwrap();
    facets_within_half_their_slack("fillet", filleted, chord, 9);
    facets_within_half_their_slack("torus", torus(Vec3::new(0.0, 0.0, 0.0), 20.0, 6.0).unwrap(), chord, 9);
    facets_within_half_their_slack("sphere", sphere(Vec3::new(0.0, 0.0, 0.0), 12.0).unwrap(), chord, 9);
    // Square to circle: sides on B-spline (rational) surfaces.
    let square = Loop2::polygon(&[Vec2::new(-20.0, -20.0), Vec2::new(20.0, -20.0), Vec2::new(20.0, 20.0), Vec2::new(-20.0, 20.0)]);
    let lofted = loft(&[(Plane::XY, square), (Plane::XY.offset(40.0), Loop2::circle(Vec2::ZERO, 10.0))]).unwrap();
    facets_within_half_their_slack("loft", lofted, chord, 9);
}

#[test]
fn a_body_over_a_metre_takes_the_coarser_chord_the_mesher_keeps_to_into_its_slack() {
    // 1.6 m across: the mesher keeps to a millionth of the body (about 0.0023 mm), not the
    // 0.00125 asked, and the slack must allow for it.
    let big = cylinder(Vec3::new(0.0, 0.0, 0.0), Vec3::new(0.0, 0.0, 1.0), 800.0, 300.0).unwrap();
    let diagonal = 1600.0_f64.det_hypot(1600.0).det_hypot(300.0);
    let facets = crate::FacetSolid::from_part(PartSolid::new(vec![big.clone()]).unwrap(), 0.00125, 0.01).unwrap();
    let (_, slack) = facets.mesh_distance(Vec3::new(0.0, 0.0, 0.0));
    assert!(slack >= 2.0 * diagonal * 1e-6, "{slack}");
    // Round the wall, a little in and out, at several heights: within half the slack.
    for i in 0..48 {
        let a = std::f64::consts::TAU * f64::from(i) / 48.0 + 0.013;
        for (r, z) in [(799.999, 10.0), (800.001, 150.0), (800.0, 290.0), (799.9, 50.0)] {
            let p = Vec3::new(r * a.det_cos(), r * a.det_sin(), z);
            let (mesh, s) = facets.mesh_distance(p);
            let exact = exact_signed(&big, p);
            assert!((mesh - exact).abs() <= s / 2.0, "{p:?}: mesh {mesh}, exact {exact}, slack {s}");
        }
    }
}

/// `body` with `loosen` run on its record: a file whose own figures are off.
fn with_record(body: &solidcraft_kernel::Body, loosen: impl FnOnce(&mut solidcraft_kernel::api::record::brep::Brep)) -> solidcraft_kernel::Body {
    let mut record = body.record().clone();
    loosen(&mut record);
    solidcraft_kernel::Body::from_record(record).unwrap()
}

/// Holds the reading of `body`'s facets against the true signed
/// distance `truth`, on a grid `step` apart round each of `about`: never above it, but where a
/// gouge is sure. The check asks the exact part near the gate, which counts a point within a
/// corner's own tolerance of it as on the part, so the check is held to that. Gives how far above it a slack that knew only the body's
/// own tolerance would have come.
fn never_above(body: &solidcraft_kernel::Body, truth: impl Fn(Vec3) -> f64, about: &[Vec3], step: f64) -> f64 {
    let (chord, gate) = (0.00125, 0.01);
    let part = || PartSolid::new(vec![body.clone()]).unwrap();
    let check = crate::FacetSolid::from_part(part(), chord, gate).unwrap();
    assert!(check.loose_facets() > 0);
    let exact = part();
    let tight = 2.0 * (chord + body.tolerance());
    let mut over = f64::NEG_INFINITY;
    for &c in about {
        for i in 0..11 * 11 * 11 {
            let at = |n: i32| f64::from(i / n % 11 - 5) * step;
            let p = c + Vec3::new(at(1), at(11), at(121));
            let want = truth(p);
            let checked = check.signed_distance(p).unwrap();
            let want_exact = exact.signed_distance(p).unwrap();
            let most = check.most_at(p);
            assert!(most >= want - 1e-9, "the most at {p:?}: {most} under {want}");
            assert!(checked <= want_exact.max(want) + 1e-9 || checked < -gate, "check at {p:?}: {checked} above the exact {want_exact}");
            assert!(want_exact >= -gate || checked < -gate + 1e-9, "check at {p:?}: the gouge {want_exact} reads {checked}");
            over = over.max(check.mesh_distance(p).0 - tight - want);
            // A round tool that reaches the part is never cleared.
            let r = 0.5;
            let base = p + Vec3::new(0.0, 0.0, 0.02);
            if truth(base) < 0.0 {
                let up = Vec3::new(0.0, 0.0, 1.0);
                assert!(!matches!(check.misses_cylinder(base, up, 0.0, 5.0, r), Some(Ok(true))), "cleared at {base:?}");
            }
        }
    }
    over
}

#[test]
fn facets_at_a_corner_or_an_edge_of_a_looser_tolerance_allow_for_it_and_the_rest_do_not() {
    // A corner .1 mm loose and .05 in from the true one each way, as a STEP file's corners stand
    // off the edges that meet there: the facets there are smaller than the part.
    let (lo, hi) = (Vec3::new(0.0, 0.0, 0.0), Vec3::new(40.0, 30.0, 20.0));
    let block = with_record(&box_solid(lo, hi).unwrap(), |r| {
        let v = r.vertices.iter_mut().find(|v| v.point == [40.0, 30.0, 20.0]).unwrap();
        v.point = [39.95, 29.95, 19.95];
        v.tolerance = 0.1;
    });
    let to_box = |p: Vec3| {
        let out = (lo - p).max(p - hi);
        let past = out.max(Vec3::new(0.0, 0.0, 0.0)).len();
        if past > 0.0 { past } else { out.x.max(out.y).max(out.z) }
    };
    // By the corner, and half way along an edge and a face that run to it.
    let about = [hi, Vec3::new(20.0, 30.0, 20.0), Vec3::new(20.0, 15.0, 20.0)];
    let over = never_above(&block, to_box, &about, 0.02);
    assert!(over > 0.01, "the body's own tolerance alone was enough: {over}");
    // The faces that do not run to it are measured as closely as ever.
    let part = crate::FacetSolid::from_part(PartSolid::new(vec![block.clone()]).unwrap(), 0.00125, 0.01).unwrap();
    let below = part.signed_distance(Vec3::new(20.0, 15.0, -1.0)).unwrap();
    assert!((1.0 - 0.003..=1.0).contains(&below), "{below}");
    let most = part.most_at(Vec3::new(20.0, 15.0, -1.0));
    assert!((1.0..=1.0 + part.over()).contains(&most) && part.over() < 0.006, "{most}, over by {}", part.over());
    let beside = part.most_at(Vec3::new(41.0, 31.0, 21.0)) - 3.0_f64.sqrt();
    assert!(beside > 0.1, "the corner's own allowance is not read beside it: {beside}");

    // A round's rim .1 mm loose and .05 in all round.
    let round = with_record(&cylinder(Vec3::ZERO, Vec3::Z, 10.0, 20.0).unwrap(), |r| {
        use solidcraft_kernel::api::record::brep::Curve;
        let share = 9.95 / 10.0;
        let mut moved = 0;
        for e in &mut r.edges {
            if let Curve::Circle { radius, frame, .. } = &mut e.curve
                && frame.origin[2] > 19.0
            {
                *radius *= share;
                if let Some(Curve::RationalSpline { homogeneous, .. }) = &mut e.nurbs {
                    for c in homogeneous {
                        (c[0], c[1]) = (c[0] * share, c[1] * share);
                    }
                }
                e.tolerance = 0.1;
                moved += 1;
            }
        }
        for v in r.vertices.iter_mut().filter(|v| v.point[2] > 19.0) {
            (v.point[0], v.point[1]) = (v.point[0] * share, v.point[1] * share);
            v.tolerance = 0.1;
        }
        assert!(moved > 0);
    });
    let to_round = |p: Vec3| {
        let (across, up) = (Vec3::new(p.x, p.y, 0.0).len() - 10.0, (p.z - 20.0).max(-p.z));
        if across > 0.0 && up > 0.0 { Vec3::new(across, up, 0.0).len() } else { across.max(up) }
    };
    let over = never_above(&round, to_round, &[Vec3::new(10.0, 0.0, 20.0), Vec3::new(-6.0, 8.0, 20.0)], 0.02);
    assert!(over > 0.01, "the body's own tolerance alone was enough: {over}");
}

/// `part` as the body stock of a setup at the design's origin, on a grid of `cell` mm.
fn as_stock(part: &(dyn Obstacle + Sync), cell: Option<f64>, cancel: &dyn Fn() -> bool) -> solidcraft_cam_sim::process::ProcessStock {
    use solidcraft_cam_sim::process::{ProcessOptions, SetupRun, run};
    let setup = solidcraft_cam_model::Setup {
        fixture_avoid: None,
        id: "op50".into(),
        name: "op50".into(),
        op_number: None,
        machine: None,
        wcs: solidcraft_cam_model::Wcs {
            origin: [0.0; 3],
            x_axis: [1.0, 0.0, 0.0],
            z_axis: [0.0, 0.0, 1.0],
            offset: solidcraft_cam_model::WorkOffset::G54,
        },
        stock: solidcraft_cam_model::Stock::Body { body: "blank".into(), also: Vec::new() },
        stock_rule: None,
        fixture_bodies: Vec::new(),
        fixture_links: Vec::new(),
        zero_from: None,
        made_by: None,
        offset_place: None,
        run_on: Vec::new(),
        run_order: Default::default(),
        workholding: Vec::new(),
        findings: Vec::new(),
        part_bodies: Vec::new(),
        operations: Vec::new(),
        material: None,
        material_text: None,
    };
    let options = ProcessOptions { cell, ..ProcessOptions::default() };
    run(&[SetupRun { setup: &setup, operations: Vec::new() }], &[("blank", part)], &options, cancel).unwrap()
}

#[test]
fn a_stock_read_off_a_bodys_facets_holds_the_whole_body_and_hardly_more() {
    let exact = plate_with_a_boss();
    let facets = crate::FacetSolid::for_stock(plate_with_a_boss(), 0.01).unwrap();
    let made = as_stock(&facets, Some(2.0), &|| false);
    let view = made.start("op50").unwrap().view(&solidcraft_math::Rigid3::IDENTITY);
    let (lo, hi) = exact.bounds();
    let mut inside = 0;
    // Up a few hundred lines, off the grid's own spacing, against the exact body.
    for k in 0..400 {
        let f = |n: f64| (f64::from(k) * n).fract();
        let (x, y) = (lo.x - 1.0 + (hi.x - lo.x + 2.0) * f(0.618_034), lo.y - 1.0 + (hi.y - lo.y + 2.0) * f(0.754_878));
        let z = lo.z - 0.5 + (hi.z - lo.z + 1.0) * f(0.569_840);
        let d = exact.signed_distance(Vec3::new(x, y, z)).unwrap();
        // The grid holds a column by its centre, so only points a cell from the surface can say.
        if d.abs() > 1.5 {
            assert_eq!(view.contains(Vec3::new(x, y, z)), d < 0.0, "({x}, {y}, {z}): {d}");
            inside += usize::from(d < 0.0);
        }
    }
    assert!(inside > 100, "{inside}");
    // Along Z a column is exact but for the step (a hundredth of a cell) and the facets' slack.
    let top = view.top().unwrap();
    assert!(top >= hi.z && top <= hi.z + 2.0 / 100.0 + 0.041 + 2.0, "{top} over {}", hi.z);
}

/// A plate with a round notch cut out of one corner: a quarter of a cylinder (radius 20 about
/// the corner (114, 113)) and two arc edges that bow off their chords by almost 6 mm.
fn plate_with_a_round_notch() -> PartSolid {
    let plate = box_solid(Vec3::new(0.0, 0.0, 0.0), Vec3::new(114.0, 113.0, 18.0)).unwrap();
    let notch = cylinder(Vec3::new(114.0, 113.0, -1.0), Vec3::new(0.0, 0.0, 1.0), 20.0, 20.0).unwrap();
    let cut = solidcraft_kernel::boolean(&plate, &notch, solidcraft_kernel::BoolOp::Cut).unwrap().unwrap();
    PartSolid::new(vec![cut]).unwrap()
}

/// No column of a body stock loses material, and none stands proud of the body by more than the
/// facets' slack: beside a curved seam, on part of a cylinder, tilted, and turned over exactly
/// and a hair off it. Each column is held to a plain walk up the exact body.
#[test]
fn no_column_of_a_body_stock_loses_material() {
    use solidcraft_cam_sim::{DexelStock, ObstacleError};
    struct Grown<'a, T>(&'a T, f64);
    impl<T: Obstacle> Obstacle for Grown<'_, T> {
        fn signed_distance(&self, p: Vec3) -> Result<f64, ObstacleError> {
            Ok(self.0.signed_distance(p)? - self.1)
        }
        fn bounds(&self) -> (Vec3, Vec3) {
            let (a, b) = self.0.bounds();
            let g = Vec3::new(self.1, self.1, self.1);
            (a - g, b + g)
        }
        fn closed_facets(&self) -> Option<Vec<solidcraft_cam_sim::ClosedFacets<'_>>> {
            Some(self.0.closed_facets()?.into_iter().map(|b| b.grown(self.1)).collect())
        }
    }
    // Twice the facets' chord and the kernel's own tolerance, and a little for the walk.
    const SLACK: f64 = 0.05;
    let flip = std::f64::consts::PI;
    let (low, high) = (Vec3::new(-2.0, -2.0, -6.0), Vec3::new(-2.0, 116.0, 31.0));
    let views = [
        (0.0_f64, 0.0, low),
        (22.0_f64.to_radians(), 0.2, low),
        (37.0_f64.to_radians(), 0.05, low),
        (flip, 0.2, high),
        (flip - 1e-12, 0.2, high),
        (flip + 3e-13, 0.0, high),
    ];
    for solid in [plate_with_a_boss, plate_with_a_round_notch] {
        let (exact, facets) = (solid(), crate::FacetSolid::for_stock(solid(), 0.01).unwrap());
        for (tilt, grow, origin) in views {
            let frame = solidcraft_math::Rigid3::frame(origin, Vec3::X, Vec3::new(0.0, tilt.det_cos(), tilt.det_sin())).unwrap();
            let (min, max) = ([-1.0, -1.0, -1.0], [118.0, 118.0, 72.0]);
            let s = DexelStock::from_solid(&Grown(&facets, grow), &frame, min, max, 1.3, &|| false).unwrap().unwrap();
            let eps = s.cell() / 100.0;
            let (nx, ny) = s.dims();
            let mut seen = 0;
            for j in (0..ny).step_by(8) {
                for i in (0..nx).step_by(8) {
                    let (x, y) = s.center(i, j);
                    // Outside, the part gives a bound of the distance; the kernel gives it whole.
                    let off = |z: f64| {
                        let p = frame.point(Vec3::new(x, y, z));
                        let nearest = |m: &crate::Member| m.body.closest_to_point(&m.faces, &[], p.into()).unwrap().unwrap().distance;
                        let d = exact.signed_distance(p).unwrap();
                        (if d > 0.0 { exact.members.iter().map(nearest).fold(f64::INFINITY, f64::min) } else { d }) - grow
                    };
                    let got = s.column(i, j);
                    let mut z = min[2];
                    while z < max[2] {
                        let d = off(z);
                        if d < 0.0 {
                            // From here to the surface the body is solid all the way.
                            assert!(
                                got.iter().any(|r| r.0 <= z + 2.0 * eps && r.1 >= z - d - 2.0 * eps),
                                "tilt {tilt} grow {grow} at ({x}, {y}, {z}), {d} inside: {got:?}"
                            );
                            seen += 1;
                        }
                        z += d.abs().max(eps);
                    }
                    for r in got {
                        for z in [r.0, r.1] {
                            assert!(off(z) <= SLACK + 2.0 * eps, "tilt {tilt} grow {grow} at ({x}, {y}): {got:?} ends {} off", off(z));
                        }
                    }
                }
            }
            assert!(seen > 200, "{seen}");
        }
    }
}

/// The plate and its boss as STLs would bring them in: mesh bodies, `missing` triangles left out
/// of each.
fn plate_as_a_mesh(chord: f64, missing: usize) -> PartSolid {
    let mesh = |m: &crate::Member| {
        let mesh = m.body.mesh(&solidcraft_kernel::MeshTolerance::chord(chord)).unwrap();
        solidcraft_kernel::mesh_body(&mesh.positions, &mesh.triangles[missing..]).unwrap()
    };
    PartSolid::for_stock(plate_with_a_boss().members.iter().map(mesh).collect()).unwrap()
}

/// A mesh body as stock (an STL) is read on its own triangles, not asked point by point, and is
/// the same stock as the body it was made from.
#[test]
fn an_stl_body_as_stock_is_read_on_its_own_triangles() {
    let facets = crate::FacetSolid::for_stock(plate_as_a_mesh(0.01, 0), 0.01).unwrap();
    assert!(facets.proud() > 0.0 && facets.proud() < 0.1, "{}", facets.proud());
    let solid = crate::FacetSolid::for_stock(plate_with_a_boss(), 0.01).unwrap();
    let made = [&facets, &solid].map(|f| as_stock(f, Some(2.0), &|| false));
    let [stl, body] = made.each_ref().map(|m| m.start("op50").unwrap().view(&solidcraft_math::Rigid3::IDENTITY));
    for k in 0..400 {
        let f = |n: f64| (f64::from(k) * n).fract();
        let p = Vec3::new(114.0 * f(0.618_034), 113.0 * f(0.754_878), 32.0 * f(0.569_840));
        let near = solid.exact().signed_distance(p).unwrap().abs();
        assert!(near < 1.5 || stl.contains(p) == body.contains(p), "{p:?}");
    }
    // A part to check keeps to the mesh as it is, and one with a hole in it is not read as solid.
    assert!(crate::FacetSolid::from_part(plate_as_a_mesh(0.01, 0), 0.01, 0.01).is_err());
    assert!(crate::FacetSolid::for_stock(plate_as_a_mesh(0.01, 1), 0.01).is_err());
}

#[test]
#[ignore = "timing, run by hand"]
fn time_a_body_stock_on_the_exact_part_and_on_facets() {
    let timed = |name: &str, part: &(dyn Obstacle + Sync), cell: Option<f64>, most: f64| {
        let t = std::time::Instant::now();
        let made = as_stock(part, cell, &|| t.elapsed().as_secs_f64() > most);
        eprintln!("{name}, cell {cell:?}: {:?}, finished: {}", t.elapsed(), made.complete);
    };
    let t = std::time::Instant::now();
    let facets = crate::FacetSolid::for_stock(plate_with_a_boss(), 0.01).unwrap();
    eprintln!("the body made ready and its facets made in {:?}", t.elapsed());
    timed("facets", &facets, None, 60.0);
    solidcraft_cam_par::with_threads(1, || timed("facets, one core", &facets, None, 60.0));
    let t = std::time::Instant::now();
    let stl = crate::FacetSolid::for_stock(plate_as_a_mesh(0.01, 0), 0.01).unwrap();
    eprintln!("an STL's own triangles ({}) read in {:?}", stl.triangles(), t.elapsed());
    timed("STL", &stl, None, 60.0);
    timed("exact", &plate_with_a_boss(), Some(4.0), 20.0);
    timed("exact", &plate_with_a_boss(), None, 20.0);
}

#[test]
fn a_ball_in_a_countersink_reads_clear_on_the_facets_where_the_exact_bound_does_not() {
    // A 45 degree countersink, 15.875 down to 12.7 across, in the top of a plate at 19.05, and a
    // 4.7625 ball touching its wall halfway down, its middle over the plate's top.
    use solidcraft_kernel::{BoolOp, boolean, build::revolve};
    use solidcraft_math::{Loop2, Plane, Region2};
    let (top, r) = (19.05, 2.38125);
    let v = Vec2::new;
    let outer = Loop2::polygon(&[v(0.0, -1.0), v(6.35, -1.0), v(6.35, 17.4625), v(8.9375, 20.05), v(0.0, 20.05)]);
    let plane = Plane { origin: Vec3::new(20.0, 20.0, 0.0), x: Vec3::X, y: Vec3::Z };
    let tool = revolve(&plane, &[Region2 { outer, holes: vec![] }], v(0.0, 0.0), v(0.0, 1.0), std::f64::consts::TAU).unwrap();
    let plate = box_solid(Vec3::ZERO, Vec3::new(40.0, 40.0, top)).unwrap();
    let plate = boolean(&plate, &tool[0], BoolOp::Cut).unwrap().unwrap();
    let facets = crate::FacetSolid::from_part(PartSolid::new(vec![plate]).unwrap(), 0.00125, 1e-4).unwrap();
    let off = r * std::f64::consts::FRAC_1_SQRT_2;
    let middle = Vec3::new(20.0 + 6.35 + 0.79375 - off, 20.0, 17.4625 + 0.79375 + off);
    let (d, most) = (facets.signed_distance(middle).unwrap(), facets.most_at(middle));
    assert!(d <= r + 1e-9 && d >= r - facets.over(), "{d}");
    assert!(most >= r - 1e-9 && most <= r + facets.over(), "{most}");
    // The kernel's own bound measures to the whole plane of the top, which runs on over the hole.
    assert!(facets.exact().signed_distance(middle).unwrap() < r / 2.0);
}

/// Columns read straight off the facets are the ones the signed distance finds, cell for cell, to
/// the hundredth of a cell it stops at: flat, turned over and tilted, grown by a hair and by most
/// of a cell, for one body, two that share a face, and a ball of small facets.
#[test]
fn columns_off_the_facets_are_the_ones_the_distance_finds() {
    use solidcraft_cam_sim::{ClosedFacets, DexelStock, ObstacleError};
    struct Grown<'a> {
        solid: &'a crate::FacetSolid,
        by: f64,
        off_facets: bool,
    }
    impl Obstacle for Grown<'_> {
        fn signed_distance(&self, p: Vec3) -> Result<f64, ObstacleError> {
            assert!(!self.off_facets, "a column was left to the distance at {p:?}, grown {}", self.by);
            Ok(self.solid.signed_distance(p)? - self.by)
        }
        fn bounds(&self) -> (Vec3, Vec3) {
            self.solid.bounds()
        }
        fn closed_facets(&self) -> Option<Vec<ClosedFacets<'_>>> {
            let grown = || self.solid.closed_facets().unwrap().into_iter().map(|b| b.grown(self.by));
            self.off_facets.then(|| grown().collect())
        }
    }
    let two = || {
        let at = |x: f64| box_solid(Vec3::new(x, 0.0, 0.0), Vec3::new(x + 30.0, 40.0, 25.0 + x / 3.0)).unwrap();
        PartSolid::for_stock(vec![at(0.0), at(30.0)]).unwrap()
    };
    let ball = || PartSolid::for_stock(vec![solidcraft_kernel::build::sphere(Vec3::new(30.0, 30.0, 20.0), 20.0).unwrap()]).unwrap();
    let solids: [&dyn Fn() -> PartSolid; 4] = [&plate_with_a_boss, &plate_with_a_round_notch, &two, &ball];
    let middle = Vec3::new(57.0, 57.0, 12.0);
    for (n, solid) in solids.into_iter().enumerate() {
        let solid = crate::FacetSolid::for_stock(solid(), 0.01).unwrap();
        // Last with the columns on every second whole mm: right along the walls, and through edges and corners.
        let middle = [(middle, 61.3, 2.7); 7].into_iter().chain([(Vec3::ZERO, 81.0, 2.0); 3]);
        let views =
            [(0.0_f64, 0.0), (0.0, 0.9), (22.0, 0.0), (22.0, 0.9), (90.0, 0.9), (180.0, 0.3), (113.0, 0.05), (0.0, 0.0), (0.0, 0.7), (180.0, 0.0)];
        for ((tilt, by), (middle, half, cell)) in views.into_iter().zip(middle) {
            let a = tilt.to_radians();
            let turned = solidcraft_math::Rigid3::frame(Vec3::ZERO, Vec3::X, Vec3::new(0.0, a.det_cos(), a.det_sin())).unwrap();
            let frame = solidcraft_math::Rigid3 { shift: middle, ..turned };
            let read = |off_facets: bool| {
                DexelStock::from_solid(&Grown { solid: &solid, by, off_facets }, &frame, [-half, -half, -90.0], [half, half, 90.0], cell, &|| false)
                    .unwrap()
                    .unwrap()
            };
            let (new, old) = (read(true), read(false));
            let alone = solidcraft_cam_par::with_threads(1, || read(true));
            let (nx, ny) = new.dims();
            let near = 2.0 * new.cell() / 100.0;
            for (i, j) in (0..nx).flat_map(|i| (0..ny).map(move |j| (i, j))) {
                let (a, b) = (new.column(i, j), old.column(i, j));
                assert_eq!(a, alone.column(i, j), "another answer on one core");
                let same = a.len() == b.len() && a.iter().zip(b).all(|(a, b)| (a.0 - b.0).abs() <= near && (a.1 - b.1).abs() <= near);
                // A column that only just meets the solid may be found by one and not the other.
                let sliver = |c: &[(f64, f64)]| c.iter().map(|r| r.1 - r.0).sum::<f64>();
                assert!(
                    same || (sliver(a) - sliver(b)).abs() <= 2.0 * near,
                    "solid {n}, tilt {tilt}, grown {by}, at {:?}: {a:?}, not {b:?}",
                    new.center(i, j)
                );
            }
        }
    }
}

/// A stock body with one corner looser than the rest, its facets standing inside the body there:
/// the columns read off the facets lose nothing of it, the ones by the corner least of all.
#[test]
fn a_stock_with_a_loose_corner_keeps_all_its_material_off_the_facets() {
    let (hi, low) = (Vec3::new(40.0, 30.0, 20.0), 0.4);
    let block = with_record(&box_solid(Vec3::ZERO, hi).unwrap(), |r| {
        let v = r.vertices.iter_mut().find(|v| v.point == [40.0, 30.0, 20.0]).unwrap();
        v.point = v.point.map(|c| c - low);
        v.tolerance = 0.87;
    });
    let solid = crate::FacetSolid::for_stock(PartSolid::for_stock(vec![block]).unwrap(), 0.00125).unwrap();
    assert!(solid.closed_facets().is_some() && solid.loose_facets() > 0);
    // Right way up, on its side and on the corner's own diagonal.
    for (x, y) in [(Vec3::X, Vec3::Y), (Vec3::Y, Vec3::Z), (Vec3::new(1.0, -1.0, 0.0), Vec3::new(1.0, 1.0, -2.0))] {
        let frame = solidcraft_math::Rigid3::frame(hi, x.normalized().unwrap(), y.normalized().unwrap()).unwrap();
        let far = 60.0;
        let stock = solidcraft_cam_sim::DexelStock::from_solid(&solid, &frame, [-far; 3], [far; 3], 0.3, &|| false).unwrap().unwrap();
        let (nx, ny) = stock.dims();
        let mut held = 0;
        for (i, j) in (0..nx).flat_map(|i| (0..ny).map(move |j| (i, j))) {
            let (cx, cy) = stock.center(i, j);
            // The true block's length of this column.
            let (from, along) = (frame.point(Vec3::new(cx, cy, 0.0)), frame.vector(Vec3::Z));
            let (mut lo, mut top) = (f64::NEG_INFINITY, f64::INFINITY);
            for (p, d, h) in [(from.x, along.x, hi.x), (from.y, along.y, hi.y), (from.z, along.z, hi.z)] {
                if d.abs() > 1e-12 {
                    let (a, b) = (-p / d, (h - p) / d);
                    (lo, top) = (lo.max(a.min(b)), top.min(a.max(b)));
                } else if !(0.0..=h).contains(&p) {
                    top = f64::NEG_INFINITY;
                }
            }
            if top - lo > 1e-6 {
                let column = stock.column(i, j);
                assert!(column.iter().any(|c| c.0 <= lo + 1e-6 && c.1 >= top - 1e-6), "at {cx} {cy}: {column:?} lacks some of {lo} to {top}");
                held += 1;
            }
        }
        assert!(held > 1000, "{held}");
    }
}

#[test]
fn a_ball_too_big_for_the_meshers_points_is_measured_on_facets_that_follow_it_all_over() {
    // At a chord of .00125 the mesher ran out of points for one face with triangles left that cut
    // 17 mm inside this ball, so a place well into it read as clear.
    let ball = || PartSolid::new(vec![solidcraft_kernel::build::sphere(Vec3::ZERO, 60.0).unwrap()]).unwrap();
    let facets = crate::FacetSolid::from_part(ball(), 0.00125, 0.01).unwrap();
    for i in 0..20_000 {
        // Round the ball in a spiral, a little into it and a little off it.
        let z = 1.0 - (f64::from(i) + 0.5) / 10_000.0;
        let (r, a) = ((1.0 - z * z).sqrt(), f64::from(i) * 2.4);
        let want = [-0.5, -0.02, 0.02, 0.5][i as usize % 4];
        let p = Vec3::new(r * a.det_cos(), r * a.det_sin(), z) * (60.0 + want);
        let (low, high) = facets.between(p);
        assert!(low <= want + 1e-9 && high >= want - 1e-9 && high - low < 0.011, "{p:?}: {low} to {high}, truly {want}");
    }
}

#[test]
fn facets_by_a_cross_hole_that_clips_a_cones_tip_allow_for_what_they_stand_off() {
    // A 118 degree cone 6 across, tip down, and a cross hole 20 across that ends .001 mm past the
    // tip: no facet there can be brought within the chord, the edge being that close to the tip.
    let (sin, cos) = (59.0_f64.to_radians().det_sin(), 59.0_f64.to_radians().det_cos());
    let tip = -26.0 - 3.0 * cos / sin;
    let z = -29.0;
    let y = ((10.0_f64 - 0.001).det_powi(2) - (z - tip).det_powi(2)).sqrt();
    let cut =
        |a: &solidcraft_kernel::Body, b: &solidcraft_kernel::Body| solidcraft_kernel::boolean(a, b, solidcraft_kernel::BoolOp::Cut).unwrap().unwrap();
    let drill = solidcraft_kernel::revolve_about_axis(Vec3::ZERO, -Vec3::Z, &[[0.0, 1.0], [0.0, tip], [3.0, -26.0], [3.0, 1.0]]).remove(0);
    let cross = cylinder(Vec3::new(-60.0, y, z), Vec3::X, 10.0, 120.0).unwrap();
    let block = box_solid(Vec3::new(-50.0, -30.0, -60.0), Vec3::new(50.0, 50.0, 0.0)).unwrap();
    // How far `p` is into the hole the drill leaves (its cone is the nearest of it), under 0 in
    // the metal round it; and the same for the cross hole.
    let in_drill = |p: Vec3| {
        let (r, h) = (p.x.det_hypot(p.y), p.z - tip);
        if r * sin + h * cos < 0.0 { -r.det_hypot(h) } else { h * sin - r * cos }
    };
    let in_cross = |p: Vec3| 10.0 - (p.y - y).det_hypot(p.z - z);
    let hole = cut(&cut(&block, &drill), &cross);
    let point = cut(&drill, &cross);
    // The metal round the hole, and a point of the same shape: how deep a place in it is.
    let round_hole = |p: Vec3| in_drill(p).max(in_cross(p));
    let in_point = |p: Vec3| (-in_drill(p)).max(in_cross(p));
    // Places on the cone and on the cross hole's wall by the tip: those that bound the metal are
    // each no nearer to a place in the air than the metal is.
    let turn = |i: i32, n: i32| std::f64::consts::TAU * f64::from(i) / f64::from(n);
    let on_cone = (0..60 * 72).map(|i| {
        let (r, a) = (0.0005 * 1.12_f64.det_powi(i / 72), turn(i % 72, 72));
        Vec3::new(r * a.det_cos(), r * a.det_sin(), tip + r * cos / sin)
    });
    let to_tip = (tip - z).det_atan2(-y);
    let on_cross = (0..81 * 81).map(|i| {
        let from = |n: i32| f64::from((n - 40) * (n - 40).abs()) * 3e-4;
        let a = to_tip + from(i / 81) / 10.0;
        Vec3::new(from(i % 81), y + 10.0 * a.det_cos(), z + 10.0 * a.det_sin())
    });
    let cone: Vec<Vec3> = on_cone.filter(|p| in_cross(*p) <= 0.0).collect();
    let (outside, inside): (Vec<Vec3>, Vec<Vec3>) = on_cross.partition(|p| in_drill(*p) <= 0.0);
    let walls = |cross: Vec<Vec3>| [cone.clone(), cross].concat();
    type Shape<'a> = (&'a solidcraft_kernel::Body, &'a dyn Fn(Vec3) -> f64, Vec<Vec3>);
    let shapes: [Shape; 2] = [(&hole, &round_hole, walls(outside)), (&point, &in_point, walls(inside))];
    let mut strayed = 0.0_f64;
    for (body, truth, walls) in shapes {
        assert!(walls.len() > 1000);
        for chord in [0.0025, 0.00125] {
            let check = crate::FacetSolid::from_part(PartSolid::new(vec![body.clone()]).unwrap(), chord, 0.01).unwrap();
            assert!(check.loose_facets() > 0);
            let tight = 2.0 * (chord + body.tolerance());
            for step in [0.0005, 0.003, 0.02, 0.08] {
                for i in 0..9 * 9 * 9 {
                    let at = |n: i32| f64::from(i / n % 9 - 4) * step;
                    let p = Vec3::new(at(1), at(9), tip + at(81));
                    let want = truth(p);
                    let (low, high) = check.between(p);
                    if want >= 0.0 {
                        let metal = walls.iter().map(|w| p.dist(*w)).fold(f64::INFINITY, f64::min);
                        assert!(low <= metal + 1e-9, "{p:?} in the air at {chord}: {low}, the metal at most {metal} away");
                        continue;
                    }
                    assert!(low <= want + 1e-9 && high >= want - 1e-9, "{p:?} at {chord}: {low} to {high}, truly {want}");
                    assert!(want >= -0.01 || check.signed_distance(p).unwrap() < -0.01 + 1e-9, "the gouge at {p:?} reads clear");
                    strayed = strayed.max((check.mesh_distance(p).0 - want).abs() - tight);
                }
            }
        }
    }
    assert!(strayed > 0.003, "the chord alone was enough: {strayed}");
}

/// [`plate_with_a_boss`] as an imported STEP stating 0.01 mm gives it: every body, edge and
/// vertex said to be good to 0.01 only, the geometry as exact as before.
fn imported_plate_with_a_boss() -> PartSolid {
    let plate = box_solid(Vec3::new(0.0, 0.0, 0.0), Vec3::new(114.0, 113.0, 18.0)).unwrap();
    let boss = cylinder(Vec3::new(57.0, 56.0, 18.0), Vec3::new(0.0, 0.0, 1.0), 20.0, 12.0).unwrap();
    let part = PartSolid::new(vec![through_step(&plate, "0.01"), through_step(&boss, "0.01")]).unwrap();
    assert!(part.members.iter().all(|m| (m.tolerance - 0.01).abs() < 1e-12));
    part
}

#[test]
fn a_flat_beside_a_wall_of_an_imported_part_is_cleared_whole_too() {
    // The shop's big plate (a STEP stating 0.01 mm): the facets' slack (twice the chord and the
    // body's tolerance) is then above anything the tool may be shrunk by at a 0.01 check, so
    // the facets alone clear no pose standing on a wall (197 s, 6.26 M cells for 37 moves; this
    // lap 2.6 M). The faces' own surfaces clear it, the edges measured as near them as they are.
    let base = PartCheckOptions::default();
    let opts = PartCheckOptions { clearance_limit: base.tolerance, ..base.clone() };
    let facets = crate::FacetSolid::from_part(imported_plate_with_a_boss(), opts.tolerance / 8.0, opts.tolerance).unwrap();
    let tool = flat(6.35);
    for z in [18.0, 22.0] {
        let r = check_part(&round_the_boss(z, 0.0, 90.0), &tool, Some(&facets), None, &opts).unwrap();
        assert!(r.events.is_empty(), "{:?}", r.events);
        assert!(r.cells_searched < 2_000, "{z}: {} cells", r.cells_searched);
    }
    // 0.1 into the floor, or into the wall, the same gouges as the exact part finds.
    let exact = imported_plate_with_a_boss();
    for (z, into) in [(17.9, 0.0), (18.0, 0.1)] {
        let t = round_the_boss(z, into, 6.0);
        let on = check_part(&t, &tool, Some(&facets), None, &opts).unwrap();
        let want = check_part(&t, &tool, Some(&exact), None, &opts).unwrap();
        let moves = |r: &solidcraft_cam_sim::PartReport| r.events.iter().map(|e| e.move_index).collect::<Vec<_>>();
        assert!(!on.events.is_empty() && moves(&on) == moves(&want), "{z} {into}: {:?} vs {:?}", on.events, want.events);
    }
}

#[test]
fn a_cylinder_is_cleared_by_the_faces_own_surfaces_only_clear_of_their_edges() {
    use solidcraft_cam_sim::Obstacle;
    let up = Vec3::new(0.0, 0.0, 1.0);
    let (chord, gate) = (0.00125, 0.01);
    let imported = crate::FacetSolid::from_part(imported_plate_with_a_boss(), chord, gate).unwrap();
    // Faces that really meet only to within 0.01 at their edges (the same solid, said so).
    let loose = crate::FacetSolid::from_part(plate_with_a_boss().with_body_tolerance(0.01), chord, gate).unwrap();
    let says = |part: &crate::FacetSolid, base: Vec3, h0: f64, h1: f64, r: f64| part.misses_cylinder(base, up, h0, h1, r).unwrap().unwrap();
    // On the floor beside the boss, 0.004 up and 0.009 off the wall, reaching above the boss's
    // top (whose plane goes through it, its face not): the imported part's own surfaces clear
    // it; where the faces meet loosely the boss's edges are too near.
    let beside = Vec3::new(57.0 + 20.0 + 3.175, 56.0, 18.0);
    assert!(says(&imported, beside, 0.004, 20.0, 3.175 - 0.009));
    assert!(!says(&loose, beside, 0.004, 20.0, 3.175 - 0.009));
    // Vera's: a tool 0.005 over the plate's top edge at x = 0 touches neither the top nor the
    // side, and may be 0.005 into the gap between them where they meet to within 0.01.
    let over = Vec3::new(1.0, 56.0, 18.0);
    assert!(says(&imported, over, 0.005, 10.0, 3.0));
    assert!(!says(&loose, over, 0.005, 10.0, 3.0));
    // Through the boss's top from inside it, into its wall, or wholly inside the plate: never.
    for part in [&imported, &loose] {
        assert!(!says(part, Vec3::new(57.0 + 10.0, 56.0, 18.0), 6.0, 20.0, 3.0));
        assert!(!says(part, Vec3::new(57.0 + 20.0 + 3.0, 56.0, 18.0), 1.0, 20.0, 3.175));
        assert!(!says(part, Vec3::new(30.0, 30.0, 0.0), 5.0, 10.0, 3.0));
        // Well clear of everything: said by both.
        assert!(says(part, Vec3::new(20.0, 20.0, 18.0), 1.0, 20.0, 3.0));
    }
}

/// A 114 x 113 x 18 box whose edge between its top and its y = 0 side stands `by` off both
/// (its line moved out and up), as two faces that meet only to within that.
fn box_with_an_edge_off(by: f64) -> solidcraft_kernel::Body {
    use solidcraft_kernel::api::record::brep::Curve;
    let plain = box_solid(Vec3::new(0.0, 0.0, 0.0), Vec3::new(114.0, 113.0, 18.0)).unwrap();
    let mut record = plain.record().clone();
    let mut moved = 0;
    for e in &mut record.edges {
        if let Curve::Line { start, end } = &mut e.curve
            && [start[1], end[1]] == [0.0, 0.0]
            && [start[2], end[2]] == [18.0, 18.0]
        {
            for p in [start, end] {
                p[1] -= by;
                p[2] += by;
            }
            moved += 1;
        }
    }
    assert_eq!(moved, 1);
    solidcraft_kernel::Body::from_record(record).unwrap()
}

#[test]
fn an_edge_is_held_to_how_far_it_really_stands_off_its_two_faces() {
    // A tool over the edge, its flat end `gap` above the edge's line: it touches neither the
    // top nor the side, and is cleared only further from the line than the faces' boundaries
    // may be (how far the line is off them, and the walk's chord twice).
    let over = |by: f64, h0: f64| {
        let part = PartSolid::new(vec![box_with_an_edge_off(by)]).unwrap();
        let c = crate::whole::Cylinder::new(Vec3::new(50.0, 1.0, 18.0), Vec3::new(0.0, 0.0, 1.0), h0, 10.0, 3.0);
        part.member_misses_cylinder(0, &c).is_some()
    };
    // Faces that meet exactly: to the walk alone.
    assert!(over(0.0, 0.0025) && !over(0.0, 0.0015));
    // A real gap of 0.004 is held to 0.004 and the walk, not to 0 and not to more.
    assert!(!over(0.004, 0.004 + 0.005) && over(0.004, 0.004 + 0.007));
    // Vera's: two planes 0.01 apart at the edge, the tool 0.005 into the gap, or just above it.
    assert!(!over(0.01, 0.005) && !over(0.01, 0.01 + 0.011) && over(0.01, 0.01 + 0.013));
}

#[test]
fn a_flat_beside_a_wall_under_a_rounded_edge_of_an_imported_part_is_cleared_whole() {
    // The bench plate's 2D Adaptive along a shoulder with a rounded top edge, read back from a
    // STEP stating 0.01 (245 s, 31 M cells for 2,052 poses): the round lies across the tool, so
    // only a test of a cylinder square to the tool's axis can clear a flat standing on the floor
    // beside the wall under it.
    let base = PartCheckOptions::default();
    let opts = PartCheckOptions { clearance_limit: base.tolerance, ..base.clone() };
    // A shoulder 5 deep along the block's x = 40 side, its top edge rounded 3: one body.
    let block = box_solid(Vec3::new(0.0, 0.0, 0.0), Vec3::new(60.0, 30.0, 15.0)).unwrap();
    let step = box_solid(Vec3::new(40.0, -1.0, 10.0), Vec3::new(61.0, 31.0, 16.0)).unwrap();
    let stepped = solidcraft_kernel::boolean(&block, &step, solidcraft_kernel::BoolOp::Cut).unwrap().unwrap();
    let rounded = solidcraft_kernel::fillet_radii(&stepped, &[(Vec3::new(40.0, 15.0, 15.0), 3.0)]).unwrap();
    let part = || PartSolid::new(vec![through_step(&rounded, "0.01")]).unwrap();
    let facets = crate::FacetSolid::from_part(part(), opts.tolerance / 8.0, opts.tolerance).unwrap();
    // A 12.7 flat on the floor beside the 5 high wall, its flutes up past the round (12..15).
    let along = |x: f64, z: f64, y: f64| {
        let m = |kind, to: [f64; 3], feed| Move { role: solidcraft_cam_model::MoveRole::Auto, kind, to, axis: [0.0, 0.0, 1.0], feed };
        let moves = vec![m(MoveKind::Rapid, [x, -10.0, 30.0], 0.0), m(MoveKind::Rapid, [x, -10.0, z], 0.0), m(MoveKind::Linear, [x, y, z], 1000.0)];
        Toolpath { moves, ..wall_pass(0.0) }
    };
    let r = check_part(&along(40.0 + 6.35, 10.0, 40.0), &flat(12.7), Some(&facets), None, &opts).unwrap();
    assert!(r.events.is_empty(), "{:?}", r.events);
    assert!(r.cells_searched < 2_000, "{} cells", r.cells_searched);
    // 0.1 into the wall, or into the floor, it gouges as on the exact part (a short way in: the
    // exact part is slow).
    for (x, z) in [(40.0 + 6.25, 10.0), (40.0 + 6.35, 9.9)] {
        let t = along(x, z, 5.0);
        let on = check_part(&t, &flat(12.7), Some(&facets), None, &opts).unwrap();
        let want = check_part(&t, &flat(12.7), Some(&part()), None, &opts).unwrap();
        let moves = |r: &solidcraft_cam_sim::PartReport| r.events.iter().map(|e| e.move_index).collect::<Vec<_>>();
        assert!(!on.events.is_empty() && moves(&on) == moves(&want), "{x} {z}: {:?} vs {:?}", on.events, want.events);
    }
}

#[test]
fn a_cylinder_lying_across_the_tool_is_missed_only_where_no_point_of_it_is_in_the_tool() {
    // Random tools (any axis) and cylinders lying square to them, many near touching: wherever
    // the surface is said to miss, no point of it (walked along and round, far out along its
    // axis) is in the tool's cylinder; and some are said to miss.
    use crate::bound::{Profile, SurfaceBound};
    use crate::whole::{Crossing, Cylinder};
    let mut dice = Dice(7);
    let (mut missed, mut asked) = (0, 0);
    for _ in 0..4_000 {
        let up = dice.unit();
        let along = (dice.unit() - up * dice.unit().dot(up)).normalized().unwrap_or_else(|| up.cross(Vec3::new(1.0, 0.0, 0.0)).normalized().unwrap());
        let along = (along - up * along.dot(up)).normalized().unwrap();
        let side = up.cross(along);
        let (radius, rho, length) = (dice.between(0.5, 8.0), dice.between(0.5, 10.0), dice.between(1.0, 30.0));
        let base = Vec3::new(dice.between(-5.0, 5.0), dice.between(-5.0, 5.0), dice.between(-5.0, 5.0));
        // The surface's axis: often just touching the tool from the side or from above.
        let (off, e) = match (dice.next() * 3.0) as u32 {
            0 => (radius + rho + dice.between(-0.01, 0.05), dice.between(-rho, length + rho)),
            1 => (radius - rho + dice.between(-0.05, 0.01), dice.between(0.0, length)),
            _ => (dice.between(-radius - rho - 2.0, radius + rho + 2.0), dice.between(-rho - 2.0, length + rho + 2.0)),
        };
        let origin = base + side * off + up * e + along * dice.between(-20.0, 20.0);
        let c = Cylinder::new(base, up, 0.0, length, radius);
        let surface = SurfaceBound::Revolved { origin, axis: along, profile: Profile::Line { r0: rho, slope: 0.0 } };
        let big = Vec3::new(1e3, 1e3, 1e3);
        asked += 1;
        if !matches!(surface.crossing(&c, origin - big, origin + big), Crossing::Misses) {
            continue;
        }
        missed += 1;
        for i in 0..360 {
            let a = std::f64::consts::TAU * f64::from(i) / 360.0;
            // Nearest the tool's axis where the line passes it, and either way of that.
            let t0 = (base - origin).dot(along);
            for t in [-20.0, -3.0, -0.5, 0.0, 0.5, 3.0, 20.0] {
                let p = origin + along * (t0 + t) + (side * a.det_cos() + up * a.det_sin()) * rho;
                let w = p - base;
                let h = w.dot(up);
                let d = (w - up * h).len();
                assert!(!((0.0..=length).contains(&h) && d < radius - 1e-9), "{p:?} is in the tool (h {h}, d {d}, r {radius})");
            }
        }
    }
    assert!(missed > asked / 10 && missed < asked, "{missed} of {asked} missed");
}

#[test]
fn a_shank_corner_touching_a_round_past_the_tolerance_is_found_and_within_it_is_cleared() {
    // Verify Vera on #547: the shank's bottom outer corner meeting a round of the part (its
    // axis through the corner, so the corner is its deepest point) at 1.2 × the tolerance must
    // be found; shrunk by the whole tolerance it was cleared (the shrunk corner stands √2 × the
    // tolerance off). At 0.9 × it is within the tolerance and cleared.
    use solidcraft_cam_sim::{Cutter, EventKind, ToolPart};
    let opts = PartCheckOptions { tolerance: 0.2, resolution: 0.02, clearance_limit: 0.2, ..PartCheckOptions::default() };
    let tool = Tool { diameter: 6.0, shaft_diameter: 10.0, flute_length: 10.0, shoulder_length: 10.0, body_length: 30.0, ..flat(6.0) };
    let cutter = Cutter::from_tool(&tool).unwrap();
    let (h, r) = cutter.pieces().iter().filter(|(k, _)| *k == ToolPart::Shank).map(|(_, p)| (p.h_range().0, p.max_radius())).fold(
        (f64::INFINITY, 0.0),
        |(h, r), (h0, pr)| {
            if h0 < h - 1e-9 {
                (h0, pr)
            } else if h0 <= h + 1e-9 {
                (h, r.max(pr))
            } else {
                (h, r)
            }
        },
    );
    assert!((h - 10.0).abs() < 1e-9 && (r - 5.0).abs() < 1e-9, "shank from {h} at radius {r}");
    let m = |to: [f64; 3]| Move { role: solidcraft_cam_model::MoveRole::Auto, kind: MoveKind::Rapid, to, axis: [0.0, 0.0, 1.0], feed: 0.0 };
    let t = Toolpath { moves: vec![m([0.0, -1.0, 0.0]), m([0.0, 1.0, 0.0])], ..wall_pass(0.0) };
    for (share, found) in [(1.2, true), (0.9, false)] {
        let round = cylinder(Vec3::new(r, -5.0, h), Vec3::new(0.0, 1.0, 0.0), share * opts.tolerance, 10.0).unwrap();
        let exact = || PartSolid::new(vec![round.clone()]).unwrap();
        let facets = crate::FacetSolid::from_part(exact(), opts.tolerance / 8.0, opts.tolerance).unwrap();
        let on = check_part(&t, &tool, Some(&facets), None, &opts).unwrap();
        let want = check_part(&t, &tool, Some(&exact()), None, &opts).unwrap();
        let shank =
            |r: &solidcraft_cam_sim::PartReport| r.events.iter().any(|e| matches!(e.kind, EventKind::PartCollision { part: ToolPart::Shank }));
        assert_eq!(shank(&on), found, "{share}: {:?}", on.events);
        assert_eq!(shank(&want), found, "{share} on the exact part: {:?}", want.events);
    }
}

#[test]
fn a_shank_beside_a_wall_of_an_imported_part_is_cleared_whole_and_one_into_it_still_collides() {
    // The shank and the holder are never grown, and only whether they reach past the tolerance
    // into the part is asked: on the big plate read from STEP they fell to the facets' slack band along
    // every deep wall (2D Adaptive 270 s, Steep and Shallow 322 s on a plate read back at
    // 0.01). The part missing them shrunk by the tolerance clears them at once.
    let base = PartCheckOptions::default();
    let opts = PartCheckOptions { clearance_limit: base.tolerance, ..base.clone() };
    let facets = crate::FacetSolid::from_part(imported_plate_with_a_boss(), opts.tolerance / 8.0, opts.tolerance).unwrap();
    // 3 of flutes, the shank as wide from 3 up: beside the boss (18..30) from z 21.
    let tool = Tool { flute_length: 3.0, shoulder_length: 3.0, ..flat(6.35) };
    let r = check_part(&round_the_boss(18.0, 0.0, 90.0), &tool, Some(&facets), None, &opts).unwrap();
    assert!(r.events.is_empty(), "{:?}", r.events);
    assert!(r.cells_searched < 2_000, "{} cells", r.cells_searched);
    // 0.1 into the wall the shank meets the boss, as on the exact part.
    let exact = imported_plate_with_a_boss();
    let t = round_the_boss(18.0, 0.1, 6.0);
    let on = check_part(&t, &tool, Some(&facets), None, &opts).unwrap();
    let want = check_part(&t, &tool, Some(&exact), None, &opts).unwrap();
    let shank = |r: &solidcraft_cam_sim::PartReport| {
        r.events
            .iter()
            .filter(|e| matches!(e.kind, solidcraft_cam_sim::EventKind::PartCollision { part: solidcraft_cam_sim::ToolPart::Shank }))
            .map(|e| e.move_index)
            .collect::<Vec<_>>()
    };
    assert!(!shank(&on).is_empty() && shank(&on) == shank(&want), "{:?} vs {:?}", on.events, want.events);
}

/// `body` written to STEP and read back as a file stating `uncertainty` mm would give it.
fn through_step(body: &solidcraft_kernel::Body, uncertainty: &str) -> solidcraft_kernel::Body {
    let text = solidcraft_kernel::step_export(&[body], "test").unwrap();
    let key = "UNCERTAINTY_MEASURE_WITH_UNIT(LENGTH_MEASURE(";
    let i = text.find(key).unwrap() + key.len();
    let j = i + text[i..].find(')').unwrap();
    let loose = format!("{}{uncertainty}{}", &text[..i], &text[j..]);
    let mut read = solidcraft_kernel::step_import(&loose).unwrap();
    assert_eq!(read.bodies.len(), 1);
    read.bodies.remove(0).body
}

/// A little random number maker, the same numbers on every run.
struct Dice(u64);

impl Dice {
    fn next(&mut self) -> f64 {
        self.0 = self.0.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 11) as f64 / (1u64 << 53) as f64
    }

    fn between(&mut self, a: f64, b: f64) -> f64 {
        a + (b - a) * self.next()
    }

    fn unit(&mut self) -> Vec3 {
        loop {
            let v = Vec3::new(self.between(-1.0, 1.0), self.between(-1.0, 1.0), self.between(-1.0, 1.0));
            if (0.1..=1.0).contains(&v.len()) {
                return v.normalized().unwrap();
            }
        }
    }
}

/// The distance from `p` to the whole surface, worked out apart from [`crate::bound`]: for a
/// plane along its normal, a cylinder or cone in the plane through its axis and `p` (to the
/// nearer of the two lines the surface cuts it in), a sphere from its centre.
fn surface_distance(s: &crate::bound::SurfaceBound, p: Vec3) -> f64 {
    use crate::bound::{Profile, SurfaceBound};
    match s {
        SurfaceBound::Plane { origin, normal } => (p - *origin).dot(*normal).abs(),
        SurfaceBound::Revolved { origin, axis, profile: Profile::Line { r0, slope } } => {
            let w = p - *origin;
            let h = w.dot(*axis);
            let rho = (w - *axis * h).len();
            // The lines (r0 + slope t, t) and (−r0 − slope t, t) in that plane, from (ρ, h).
            let to_line = |sign: f64| {
                let (q, d) = (Vec2::new(sign * r0, 0.0), Vec2::new(sign * slope, 1.0));
                let t = (Vec2::new(rho, h) - q).dot(d) / d.dot(d);
                (Vec2::new(rho, h) - (q + d * t)).len()
            };
            to_line(1.0).min(to_line(-1.0))
        }
        SurfaceBound::Revolved { origin, profile: Profile::Circle { centre, radius }, .. } if *centre == 0.0 => ((p - *origin).len() - radius).abs(),
        other => panic!("no distance for {other:?}"),
    }
}

/// The most of [`surface_distance`] over `n` + 1 evenly spaced points from `a` to `b`.
fn walked_most(s: &crate::bound::SurfaceBound, a: Vec3, b: Vec3, n: usize) -> f64 {
    (0..=n).map(|i| surface_distance(s, a + (b - a) * (i as f64 / n as f64))).fold(0.0, f64::max)
}

#[test]
fn no_point_of_a_line_is_further_from_a_surface_than_its_bound_says() {
    // Vera's check of the bound an edge's walked line is measured with: 10,000 points of each
    // line never further from the surface than it, on random planes, cylinders, cones and
    // spheres, with lines near the surface, crossing it, and chords that dip inside it (a
    // cylinder's or sphere's concave side, worst at the middle).
    use crate::bound::{Profile, SurfaceBound};
    let mut dice = Dice(0x5a5a_1234);
    let mut tried = 0;
    for _ in 0..400 {
        let origin = Vec3::new(dice.between(-50.0, 50.0), dice.between(-50.0, 50.0), dice.between(-50.0, 50.0));
        let axis = dice.unit();
        let across = axis.any_perp().normalized().unwrap();
        let other = axis.cross(across);
        let radius = dice.between(0.5, 40.0);
        let slope = dice.between(-1.5, 1.5);
        let surfaces = [
            SurfaceBound::Plane { origin, normal: axis },
            SurfaceBound::Revolved { origin, axis, profile: Profile::Line { r0: radius, slope: 0.0 } },
            SurfaceBound::Revolved { origin, axis, profile: Profile::Line { r0: radius, slope } },
            SurfaceBound::Revolved { origin, axis, profile: Profile::Circle { centre: 0.0, radius } },
        ];
        for s in &surfaces {
            // A point on the surface at angle `t` round the axis and height `h` (a sphere's
            // at latitude `h` / radius).
            let on = |t: f64, h: f64| match s {
                SurfaceBound::Plane { .. } => origin + across * (radius * t.det_cos()) + other * (radius * t.det_sin()),
                SurfaceBound::Revolved { profile: Profile::Line { r0, slope }, .. } => {
                    let r = r0 + slope * h;
                    origin + axis * h + (across * t.det_cos() + other * t.det_sin()) * r
                }
                _ => {
                    let lat = (h / radius).clamp(-1.0, 1.0).det_asin();
                    origin + (axis * lat.det_sin() + (across * t.det_cos() + other * t.det_sin()) * lat.det_cos()) * radius
                }
            };
            let (t, h) = (dice.between(0.0, 6.3), dice.between(-radius, radius) * 0.9);
            let lines = [
                // A short chord on the surface (a walked edge's), a long one across it.
                (on(t, h), on(t + dice.between(1e-4, 0.05), h + dice.between(-0.01, 0.01))),
                (on(t, h), on(t + dice.between(0.5, 3.0), dice.between(-radius, radius) * 0.9)),
                // Anywhere near.
                (on(t, h) + dice.unit() * dice.between(0.0, 0.1), on(t, h) + dice.unit() * dice.between(0.0, 5.0)),
                // A point.
                (on(t, h) + dice.unit() * 0.003, on(t, h) + dice.unit() * 0.003),
            ];
            for (a, b) in lines {
                let Some(bound) = s.off_along(a, b) else { panic!("{s:?}") };
                let walked = walked_most(s, a, b, 10_000);
                assert!(walked <= bound + 1e-9 * (1.0 + bound), "{s:?} {a:?} {b:?}: walked {walked} over the bound {bound}");
                tried += 1;
            }
        }
    }
    assert_eq!(tried, 400 * 4 * 4);
}

/// Each edge of `body` [`crate::edges_off`] measured, its exact curve walked at 10,000 points:
/// never further from its faces' surfaces than measured (and the walk's chord, the line being
/// that near the curve). Gives how many edges were measured of how many.
fn edges_hold_to_their_measure(body: &solidcraft_kernel::Body) -> (usize, usize) {
    let part = PartSolid::new(vec![body.clone()]).unwrap();
    let m = &part.members[0];
    let (_, off) = crate::edges_off(&m.body, &m.bounds, m.tolerance).unwrap();
    let faces = m.body.edge_faces_and_points();
    let mut measured = 0;
    for (e, &(off, sure)) in off.iter().enumerate() {
        if !sure {
            continue;
        }
        measured += 1;
        let curve = m.body.edge_curve(e).unwrap();
        let [t0, t1] = curve.interval();
        for &f in &faces[e].0 {
            let s = &m.bounds[f as usize].surface;
            let most = (0..=10_000).map(|i| surface_distance(s, curve.point(t0 + (t1 - t0) * i as f64 / 10_000.0).unwrap())).fold(0.0, f64::max);
            assert!(most <= off + crate::whole::EDGE_CHORD, "edge {e} face {f}: {most} over {off}");
        }
    }
    (measured, off.len())
}

#[test]
fn every_edge_of_planes_cylinders_and_spheres_is_measured_and_holds_to_it() {
    let mut dice = Dice(0x00c0_ffee);
    for round in 0..6 {
        let at = Vec3::new(dice.between(-30.0, 30.0), dice.between(-30.0, 30.0), dice.between(-30.0, 30.0));
        let axis = dice.unit();
        let (r, h) = (dice.between(1.0, 25.0), dice.between(1.0, 30.0));
        let bodies = [
            box_solid(at, at + Vec3::new(dice.between(1.0, 50.0), dice.between(1.0, 50.0), dice.between(1.0, 50.0))).unwrap(),
            cylinder(at, axis, r, h).unwrap(),
            solidcraft_kernel::build::sphere(at, r).unwrap(),
            // A frustum, and a cone to a point.
            solidcraft_kernel::build::revolve_about_axis(at, axis, &[[0.0, 0.0], [r, 0.0], [r * 0.4, h], [0.0, h]]).remove(0),
            solidcraft_kernel::build::revolve_about_axis(at, axis, &[[0.0, 0.0], [r, 0.0], [0.0, h]]).remove(0),
        ];
        for (k, body) in bodies.iter().enumerate() {
            for b in [body.clone(), through_step(body, "0.01")] {
                let (measured, all) = edges_hold_to_their_measure(&b);
                // Every edge of a box, cylinder or sphere (seams and poles too). A cone the
                // kernel holds on a spline form is bounded by the form's patches, so the edges
                // on it keep the stated tolerance.
                let want = if k < 3 { all } else { 0 };
                assert_eq!(measured, want, "round {round} body {k}: {measured} of {all} edges measured");
            }
        }
    }
}

#[test]
fn a_seam_is_measured_against_its_one_face() {
    // The boss read back at 0.01: its seam (and every edge) measured, as near as the walk.
    let boss = cylinder(Vec3::new(57.0, 56.0, 18.0), Vec3::new(0.0, 0.0, 1.0), 20.0, 12.0).unwrap();
    let read = PartSolid::new(vec![through_step(&boss, "0.01")]).unwrap();
    let m = &read.members[0];
    let (_, off) = crate::edges_off(&m.body, &m.bounds, m.tolerance).unwrap();
    assert!(off.iter().all(|&(o, sure)| sure && o < crate::whole::EDGE_CHORD), "{off:?}");
    // Its seam moved 0.004 out from the axis (the face meeting itself only to within that): held
    // to 0.004 and the walk, not to 0.
    use solidcraft_kernel::api::record::brep::Curve;
    let mut record = boss.record().clone();
    let mut seam = None;
    for (i, e) in record.edges.iter_mut().enumerate() {
        if e.uses.len() == 2
            && e.uses[0].face == e.uses[1].face
            && let Curve::Line { start, end } = &mut e.curve
        {
            for p in [start, end] {
                let (dx, dy) = (p[0] - 57.0, p[1] - 56.0);
                let k = (20.0 + 0.004) / dx.det_hypot(dy);
                (p[0], p[1]) = (57.0 + dx * k, 56.0 + dy * k);
            }
            seam = Some(i);
        }
    }
    let seam = seam.unwrap();
    let moved = solidcraft_kernel::Body::from_record(record).unwrap();
    let part = PartSolid::new(vec![moved]).unwrap();
    let m = &part.members[0];
    let (_, off) = crate::edges_off(&m.body, &m.bounds, m.tolerance).unwrap();
    let (o, sure) = off[seam];
    assert!(sure && (0.004 - 1e-9..0.004 + crate::whole::EDGE_CHORD).contains(&o), "{o} {sure}");
}

/// The edges at a corner of a loose tolerance may end that far apart, so a cylinder within it of
/// the corner is not said to miss the body, however well its edges' own lines are measured; one
/// further off still is.
#[test]
fn a_cylinder_beside_a_loose_corner_is_not_said_to_miss_the_body() {
    let block = box_solid(Vec3::ZERO, Vec3::new(20.0, 20.0, 20.0)).unwrap();
    let mut corner = None;
    let body = with_record(&block, |b| {
        let i = b.vertices.iter().position(|v| v.point.iter().all(|x| (x - 20.0).abs() < 1e-9)).unwrap();
        b.vertices[i].tolerance = 0.5;
        corner = Some(i);
    });
    assert!(corner.is_some());
    let part = PartSolid::new(vec![body]).unwrap();
    let plain = PartSolid::new(vec![block]).unwrap();
    // Upright, .1 off the corner's edge, over its top.
    let beside = |gap: f64| crate::whole::Cylinder::new(Vec3::new(20.0 + gap, 20.0 + gap, 0.0), Vec3::new(0.0, 0.0, 1.0), 19.9, 21.0, 0.01);
    assert!(plain.member_misses_cylinder(0, &beside(0.1)).is_some());
    assert!(part.member_misses_cylinder(0, &beside(0.1)).is_none());
    assert!(part.member_misses_cylinder(0, &beside(0.6)).is_some());
}

/// A point on a facet allowed to stand further off than the rest is not surely off the part, though
/// it is further from the mesh than the body's own slack.
#[test]
fn a_tool_beside_a_loose_corner_is_not_cleared_whole_off_the_facets() {
    let block = box_solid(Vec3::ZERO, Vec3::new(20.0, 20.0, 20.0)).unwrap();
    let loose = with_record(&block, |b| {
        for v in &mut b.vertices {
            v.tolerance = 0.5;
        }
    });
    let read =
        |b: &solidcraft_kernel::Body| crate::FacetSolid::from_part(PartSolid::new(vec![b.clone()]).unwrap(), 0.00125, 0.01).map_err(|e| e.1).unwrap();
    let up = Vec3::new(0.0, 0.0, 1.0);
    let missed =
        |f: &crate::FacetSolid, gap: f64| f.misses_cylinder(Vec3::new(20.0 + gap, 20.0 + gap, 0.0), up, 19.0, 25.0, 0.05).and_then(Result::ok);
    assert_eq!(missed(&read(&block), 0.2), Some(true));
    assert_ne!(missed(&read(&loose), 0.2), Some(true));
    assert_eq!(missed(&read(&loose), 2.0), Some(true));
}

#[test]
fn a_corner_radius_linking_over_a_dome_is_cleared_whole_and_every_gouge_is_still_found() {
    // A face mill with a corner radius touches a slope low on its corner: the quick clear took it
    // as wide there as its side, so every link of a 3D Adaptive was searched (minutes a job).
    let base = PartCheckOptions::default();
    let quick = PartCheckOptions { clearance_limit: base.tolerance, radial_stock_to_leave: 0.5, axial_stock_to_leave: 0.5, ..base.clone() };
    let bull = Tool { kind: ToolKind::BullNoseEndMill, corner_radius: 1.5, ..flat(20.0) };
    let dome = || PartSolid::new(vec![solidcraft_kernel::build::sphere(Vec3::ZERO, 60.0).unwrap()]).unwrap();
    let facets = crate::FacetSolid::from_part(dome(), base.tolerance / 8.0, base.tolerance).unwrap();
    let at =
        |x: f64, y: f64, z: f64, kind| Move { role: solidcraft_cam_model::MoveRole::Auto, kind, to: [x, y, z], axis: [0.0, 0.0, 1.0], feed: 1000.0 };
    // The tip where the tool, its corner grown by `radial` and `axial`, touches the dome `deg`
    // down its side, then `into` mm further in, square to the dome.
    let tip = |tool: &Tool, deg: f64, radial: f64, axial: f64, into: f64| {
        let (s, c) = (deg.to_radians().det_sin(), deg.to_radians().det_cos());
        let r = tool.corner_radius;
        ((60.0 - into) * s + tool.diameter / 2.0 - r + (r + radial) * s, (60.0 - into) * c + (r + axial) * c - r)
    };
    let pass = |tool: &Tool, from: f64, radial: f64, axial: f64, into: f64| {
        let mut moves = Vec::new();
        for k in 0..3 {
            let (x, z) = tip(tool, from + 0.5 * f64::from(k), radial, axial, into);
            // Turned about the dome, so the facets are met every way.
            let (sn, cs) = (f64::from(k) * 1.9 + from).det_sin_cos();
            moves.push(at(x * cs, x * sn, 65.0, MoveKind::Rapid));
            moves.push(at(x * cs, x * sn, z + 0.5, MoveKind::Rapid));
            moves.push(at(x * cs, x * sn, z, MoveKind::Linear));
            moves.push(at(x * cs, x * sn, 65.0, MoveKind::Rapid));
        }
        Toolpath { moves, ..wall_pass(0.0) }
    };
    for from in [3.0, 25.0, 50.0, 80.0] {
        let r = check_part(&pass(&bull, from, 0.5, 0.5, 0.0), &bull, Some(&facets), None, &quick).unwrap();
        assert!(r.events.is_empty(), "{from}: {:?}", r.events);
        assert!(r.cells_searched < 5_000, "{from}: {} cells", r.cells_searched);
    }
    // Every way of growing the tool, on and into the dome: the check that clears poses whole says
    // what the one that searches each (its clearances measured further out) says.
    let mut hits = 0;
    for (radial, axial) in [(0.5, 0.5), (0.0, 0.0), (0.4, 0.1), (0.1, 0.4), (-0.2, -0.2), (0.3, 0.0)] {
        for tool in [bull.clone(), Tool { corner_radius: 4.0, ..bull.clone() }, flat(12.0)] {
            for (from, into) in [(8.0, 0.0), (12.0, 0.013), (35.0, 0.013), (75.0, 0.013), (50.0, 0.2)] {
                let t = pass(&tool, from, radial, axial, into);
                let quick = PartCheckOptions { radial_stock_to_leave: radial, axial_stock_to_leave: axial, ..quick.clone() };
                let full = PartCheckOptions { clearance_limit: 2.0 * base.tolerance, ..quick.clone() };
                let (got, want) =
                    (check_part(&t, &tool, Some(&facets), None, &quick).unwrap(), check_part(&t, &tool, Some(&facets), None, &full).unwrap());
                let moves = |r: &solidcraft_cam_sim::PartReport| r.events.iter().map(|e| e.move_index).collect::<Vec<_>>();
                assert_eq!(moves(&got), moves(&want), "{:?} r{} grown {radial}/{axial} at {from} into {into}", tool.kind, tool.corner_radius);
                hits += want.events.len();
            }
        }
    }
    assert!(hits > 20, "{hits}");
}

#[test]
fn a_chamfer_mill_flush_on_its_chamfer_is_cleared_whole() {
    // Its side lies along the face at every height, so only thin bands clear it: a thousand a
    // pose, a ninth of the time its search takes (Simone, 2026-12-23).
    let base = PartCheckOptions::default();
    let opts = PartCheckOptions { clearance_limit: base.tolerance, ..base.clone() };
    let (corner, side) = (Vec2::new(40.0, 15.0), Vec2::new(35.0, 20.0));
    let profile = solidcraft_math::Loop2::polygon(&[Vec2::ZERO, Vec2::new(40.0, 0.0), corner, side, Vec2::new(0.0, 20.0)]);
    let up_z = solidcraft_math::Plane { origin: Vec3::ZERO, x: Vec3::X, y: Vec3::Z };
    let block = solidcraft_kernel::extrude(&up_z, &[solidcraft_math::Region2 { outer: profile, holes: Vec::new() }], -30.0, 30.0).unwrap();
    let facets = crate::FacetSolid::from_part(PartSolid::new(block).unwrap(), opts.tolerance / 8.0, opts.tolerance).unwrap();
    let mill = Tool { kind: ToolKind::ChamferMill, tip_angle: Some(std::f64::consts::FRAC_PI_2), ..flat(12.0) };
    // The cone's side on the chamfer's plane, `into` mm in.
    let run = |into: f64| {
        let x = 41.0 - into * std::f64::consts::SQRT_2;
        let m = |kind, y: f64, z: f64| Move { role: solidcraft_cam_model::MoveRole::Auto, kind, to: [x, y, z], axis: [0.0, 0.0, 1.0], feed: 1000.0 };
        let moves = vec![m(MoveKind::Rapid, -20.0, 40.0), m(MoveKind::Linear, -20.0, 14.0), m(MoveKind::Linear, 20.0, 14.0)];
        check_part(&Toolpath { moves, ..wall_pass(0.0) }, &mill, Some(&facets), None, &opts).unwrap()
    };
    for into in [0.0, 0.004, 0.009] {
        assert!(run(into).events.is_empty(), "{into}");
    }
    let r = run(0.0);
    assert!(r.cells_searched < 300_000, "{} cells", r.cells_searched);
    assert!(!run(0.02).events.is_empty());
}

#[test]
fn a_part_with_a_small_piece_of_a_drill_point_left_is_measured_on_facets() {
    // What is left of the cone is a sliver at the drill's wall, under a millimetre across: in a
    // mesh as coarse as a part this size is first looked at in, it has no triangles.
    let tip = -26.0 - 3.0 / 59.0_f64.to_radians().det_tan();
    let y = (81.0 - (tip + 24.0).det_powi(2)).sqrt();
    let drill = solidcraft_kernel::revolve_about_axis(Vec3::ZERO, -Vec3::Z, &[[0.0, 1.0], [0.0, tip], [3.0, -26.0], [3.0, 1.0]]).remove(0);
    let cross = cylinder(Vec3::new(-60.0, y, -24.0), Vec3::X, 10.0, 120.0).unwrap();
    let mut body = box_solid(Vec3::new(-50.0, -30.0, -60.0), Vec3::new(50.0, 50.0, 0.0)).unwrap();
    for hole in [&drill, &cross] {
        body = solidcraft_kernel::boolean(&body, hole, solidcraft_kernel::BoolOp::Cut).unwrap().unwrap();
    }
    assert!(body.unmeshed_faces() > 0, "the coarse mesh has every face after all");
    let check = crate::FacetSolid::from_part(PartSolid::new(vec![body]).unwrap(), 0.00125, 0.01);
    assert!(check.is_ok(), "{:?}", check.map_err(|e| e.1).err());
}

/// A stock body's facets hear the kernel's stop, in the mesher and in putting them together: they
/// are refused, never fewer facets than the body has.
#[test]
fn a_stop_ends_the_reading_of_a_parts_edges() {
    let block = box_solid(Vec3::ZERO, Vec3::new(20.0, 20.0, 20.0)).unwrap();
    let read = || PartSolid::new(vec![block.clone()]).map(|p| p.members[0].seams.is_some());
    let stop = solidcraft_kernel::Stop::new();
    assert_eq!(stop.within(read), Ok(true));
    stop.stop();
    assert!(stop.within(read).is_err());
    assert_eq!(read(), Ok(true));
}

#[test]
fn a_stop_ends_the_reading_of_a_stock_body() {
    let ball = solidcraft_kernel::build::sphere(Vec3::ZERO, 20.0).unwrap();
    let read = || crate::FacetSolid::for_stock(PartSolid::for_stock(vec![ball.clone()]).unwrap(), 0.01).map(|f| f.triangles());
    let stop = solidcraft_kernel::Stop::new();
    let whole = stop.within(read).map_err(|(_, why)| why).unwrap();
    stop.stop();
    // Its mesh is kept from the first read, so this one is stopped where its facets are joined.
    assert!(stop.within(read).is_err());
    assert_eq!(read().map_err(|(_, why)| why).unwrap(), whole);
}
