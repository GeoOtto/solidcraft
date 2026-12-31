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
        points.push(Vec3::new(-5.0 + 120.0 * t, 15.0 * (t * 7.0).sin(), 25.0 * (t * 5.0).cos()));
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

/// The cheap bound on the distance to the surface (no classification) is never above the true
/// distance, inside or outside, and is close to it beside a flat wall (where a column of the
/// stock walks up past it).
#[test]
fn the_distance_bound_is_never_above_the_distance() {
    let bar = cylinder(Vec3::new(100.0, 0.0, 0.0), Vec3::Z, 10.0, 30.0).unwrap();
    let part = PartSolid::new(vec![box_solid(Vec3::ZERO, Vec3::new(50.0, 30.0, 20.0)).unwrap(), bar]).unwrap();
    let mut points = Vec::new();
    for i in 0..400 {
        let t = f64::from(i) / 400.0;
        points.push(Vec3::new(-10.0 + 130.0 * t, 40.0 * (t * 11.0).sin(), 10.0 + 20.0 * (t * 7.0).cos()));
    }
    points.extend([Vec3::new(25.0, 0.0, 10.0), Vec3::new(-0.3, 15.0, 10.0), Vec3::new(500.0, 0.0, 0.0), Vec3::new(f64::NAN, 0.0, 0.0)]);
    let bounds = part.distance_bounds(&points).unwrap();
    for (p, b) in points.iter().zip(&bounds) {
        if !p.is_finite() {
            assert_eq!(*b, 0.0);
            continue;
        }
        let d = part.signed_distance(*p).unwrap().abs();
        assert!(*b >= 0.0 && *b <= d + 1e-9, "{p:?}: bound {b} over the distance {d}");
    }
    // Beside the block's wall, 0.3 out, at mid height: the wall's plane gives it.
    assert!((bounds[401] - 0.3).abs() < 1e-9, "{}", bounds[401]);
}

/// Along the length `clear_along` gives, the distance from the surface never comes within the
/// margin of the level asked: beside the plate's walls (inside and outside the band of the
/// level), along and across the boss's round side, and near the edges where the slab rule hands
/// over to the edges' boxes. Sampled densely and measured exactly.
#[test]
fn a_ray_keeps_clear_of_the_level_as_far_as_it_is_told() {
    let part = plate_with_a_boss();
    let mut rays = 0;
    for (level, margin) in [(0.0, 0.001), (0.09, 0.001), (0.3, 0.0005)] {
        for tilt in [0.0_f64, 22.0, 90.0] {
            let a = tilt.to_radians();
            let dir = Vec3::new(0.0, -a.sin(), a.cos());
            let mut points = Vec::new();
            for k in 0..60 {
                let t = f64::from(k) / 60.0;
                // Beside the walls x = 0 and x = 114, at distances inside and outside the level,
                // and around the boss (radius 20 about (57, 56)).
                let off = -0.5 + t;
                points.push(Vec3::new(off * 0.8, 10.0 + 90.0 * t, -2.0 + 25.0 * t));
                points.push(Vec3::new(114.0 + off * 0.8, 100.0 - 80.0 * t, 5.0 + 10.0 * t));
                let ang = t * 12.0;
                let rho = 20.0 + off * 0.8;
                points.push(Vec3::new(57.0 + rho * ang.cos(), 56.0 + rho * ang.sin(), 14.0 + 10.0 * t));
            }
            let lengths = part.clear_along(&points, dir, level, margin).unwrap();
            for (p, l) in points.iter().zip(lengths) {
                assert!(l >= 0.0, "{p:?}: {l}");
                rays += 1;
                if l == 0.0 {
                    continue;
                }
                let reach = l.min(60.0);
                let n = (reach / 0.01).ceil().max(1.0) as usize;
                for s in 0..=n {
                    let q = *p + dir * (reach * s as f64 / n as f64);
                    let d = part.signed_distance(q).unwrap().abs();
                    assert!(
                        (d - level).abs() > margin - 1e-9,
                        "{p:?} along {dir:?} for {l}: at {q:?} the distance {d} is within {margin} of {level}"
                    );
                }
            }
        }
    }
    assert_eq!(rays, 3 * 3 * 180);
}

/// Every ray `clear_along` lets run keeps off the level by the margin, checked every 0.01 mm
/// against the exact distance, for each level, margin and tilt. Returns how many rays ran.
fn rays_keep_clear(part: &PartSolid, points: &[Vec3], reach_cap: f64) -> usize {
    let mut ran = 0;
    for (level, margin) in [(0.0, 0.001), (0.09, 0.001), (0.3, 0.0005)] {
        for tilt in [0.0_f64, 22.0, 90.0, 158.0] {
            let a = tilt.to_radians();
            let dir = Vec3::new(0.0, -a.sin(), a.cos());
            let lengths = part.clear_along(points, dir, level, margin).unwrap();
            for (p, l) in points.iter().zip(lengths) {
                assert!(l >= 0.0, "{p:?}: {l}");
                if l == 0.0 {
                    continue;
                }
                ran += 1;
                let reach = l.min(reach_cap);
                let n = (reach / 0.01).ceil().max(1.0) as usize;
                for s in 0..=n {
                    let q = *p + dir * (reach * s as f64 / n as f64);
                    let d = part.signed_distance(q).unwrap().abs();
                    assert!(
                        (d - level).abs() > margin - 1e-9,
                        "{p:?} along {dir:?} for {l}: at {q:?} the distance {d} is within {margin} of {level}"
                    );
                }
            }
        }
    }
    ran
}

/// A plate with a round notch cut out of one corner: a quarter of a cylinder (radius 20 about
/// the corner (114, 113)) and two arc edges that bow off their chords by almost 6 mm.
fn plate_with_a_round_notch() -> PartSolid {
    let plate = box_solid(Vec3::new(0.0, 0.0, 0.0), Vec3::new(114.0, 113.0, 18.0)).unwrap();
    let notch = cylinder(Vec3::new(114.0, 113.0, -1.0), Vec3::new(0.0, 0.0, 1.0), 20.0, 20.0).unwrap();
    let cut = solidcraft_kernel::boolean(&plate, &notch, solidcraft_kernel::BoolOp::Cut).unwrap().unwrap();
    PartSolid::new(vec![cut]).unwrap()
}

/// A curved seam stands off its chord: a ray between the chord and the arc, or just over the
/// arc, still stops before the true edge comes within the level. Upward and tilted rays start
/// on and beside the arc's chord, between chord and arc, and just past the arc.
#[test]
fn a_ray_beside_a_curved_seam_stops_before_the_true_edge() {
    let part = plate_with_a_round_notch();
    let c = Vec2::new(114.0, 113.0);
    let mut points = Vec::new();
    for k in [1, 5, 10, 16, 20, 24, 30, 35, 39] {
        let a = std::f64::consts::PI + std::f64::consts::FRAC_PI_2 * f64::from(k) / 40.0;
        let (cos, sin) = (a.cos(), a.sin());
        // 20 is the arc, about 14.1 the chord at the middle; the chord is 20 cos(pi/4) off c.
        for rho in [13.0, 14.2, 17.0, 19.7, 19.995, 20.004, 20.3, 21.0] {
            let xy = c + Vec2::new(cos, sin) * rho;
            for z in [17.95, 18.06, 18.2, -0.3] {
                points.push(Vec3::new(xy.x, xy.y, z));
            }
        }
    }
    // Far past the arc, the stretches end on other faces: 12 mm covers every way past the seam.
    let ran = rays_keep_clear(&part, &points, 12.0);
    assert!(ran > 300, "{ran}");
}

/// A partial cylinder's nearest point on the whole cylinder can lie off the patch: inside the
/// notch, near the axis and beyond it, the full cylinder is near but the quarter face is not.
/// Rays from there still keep off every level as far as they are told.
#[test]
fn a_ray_whose_foot_on_a_partial_cylinder_is_off_the_patch_keeps_clear() {
    let part = plate_with_a_round_notch();
    let mut points = Vec::new();
    for i in 0..6 {
        for j in 0..6 {
            // From 6 mm inside the notch's axis to 9 mm beyond it, both ways.
            let (x, y) = (108.0 + 3.0 * f64::from(i), 107.0 + 3.0 * f64::from(j));
            for z in [-0.5, 9.0, 18.1] {
                points.push(Vec3::new(x, y, z));
            }
        }
    }
    let ran = rays_keep_clear(&part, &points, 25.0);
    assert!(ran > 200, "{ran}");
}

/// A body stock walked into columns, grown and tilted, is what a plain walk that asks the exact
/// distance at every step finds: the same runs of material, to within the walk's step.
#[test]
fn a_body_walked_by_clear_stretches_is_the_same_as_one_walked_by_exact_steps() {
    use solidcraft_cam_sim::{DexelStock, ObstacleError};
    struct Grown<'a>(&'a PartSolid, f64);
    impl Obstacle for Grown<'_> {
        fn signed_distance(&self, p: Vec3) -> Result<f64, ObstacleError> {
            Ok(self.0.signed_distance(p)? - self.1)
        }
        fn clear_along(&self, ps: &[Vec3], dir: Vec3, _level: f64, margin: f64) -> Result<Vec<f64>, ObstacleError> {
            self.0.clear_along(ps, dir, self.1, margin)
        }
        fn bounds(&self) -> (Vec3, Vec3) {
            let (a, b) = self.0.bounds();
            let g = Vec3::new(self.1, self.1, self.1);
            (a - g, b + g)
        }
    }
    let part = plate_with_a_boss();
    // Turned over (the second side up), exactly and a hair off it, as well as tilted.
    let flip = std::f64::consts::PI;
    let (low, high) = (Vec3::new(-2.0, -2.0, -6.0), Vec3::new(-2.0, 116.0, 31.0));
    for (tilt, grow, origin) in [
        (0.0_f64, 0.0, low),
        (0.0, 0.2, low),
        (22.0_f64.to_radians(), 0.2, low),
        (37.0_f64.to_radians(), 0.05, low),
        (flip, 0.2, high),
        (flip - 1e-12, 0.2, high),
        (flip + 3e-13, 0.0, high),
    ] {
        let a = tilt;
        let frame = solidcraft_math::Rigid3::frame(origin, Vec3::X, Vec3::new(0.0, a.cos(), a.sin())).unwrap();
        let g = Grown(&part, grow);
        let (min, max) = ([-1.0, -1.0, -1.0], [118.0, 118.0, 72.0]);
        let s = DexelStock::from_solid(&g, &frame, min, max, 1.3, &|| false).unwrap().unwrap();
        let eps = s.cell() / 100.0;
        let (nx, ny) = s.dims();
        let mut seen = 0;
        for j in (0..ny).step_by(3) {
            for i in (0..nx).step_by(3) {
                let (x, y) = s.center(i, j);
                let at = |z: f64| frame.point(Vec3::new(x, y, z));
                // Exact steps all the way up.
                let mut want = Vec::new();
                let mut z = min[2];
                let mut d = g.signed_distance(at(z)).unwrap();
                let mut start = (d < 0.0).then_some(z);
                while z < max[2] {
                    z = (z + d.abs().max(eps)).min(max[2]);
                    d = g.signed_distance(at(z)).unwrap();
                    match (start, d < 0.0) {
                        (None, true) => start = Some(z),
                        (Some(a), false) => {
                            want.push((a, z));
                            start = None;
                        }
                        _ => {}
                    }
                }
                if let Some(a) = start {
                    want.push((a, max[2]));
                }
                // Where the plate and the boss meet the exact walk lands on their shared face
                // (distance 0, not inside) and splits the run for one step: one run.
                let mut joined: Vec<(f64, f64)> = Vec::new();
                for r in want {
                    match joined.last_mut() {
                        Some(last) if r.0 - last.1 <= 2.0 * eps => last.1 = r.1,
                        _ => joined.push(r),
                    }
                }
                let want = joined;
                let got = s.column(i, j);
                assert_eq!(got.len(), want.len(), "tilt {tilt} grow {grow} at ({x}, {y}): {got:?} against {want:?}");
                for (g, w) in got.iter().zip(&want) {
                    assert!(
                        (g.0 - w.0).abs() <= 2.0 * eps && (g.1 - w.1).abs() <= 2.0 * eps,
                        "tilt {tilt} grow {grow} at ({x}, {y}): {got:?} against {want:?}"
                    );
                }
                seen += usize::from(!want.is_empty());
            }
        }
        assert!(seen > 200, "{seen}");
    }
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

/// The mark in the log tells one mesh from another, so two PCs' runs can be compared: the same
/// for the same part made again, another for a part only 1e-9 mm longer.
#[test]
fn a_meshs_mark_is_the_same_only_for_the_same_mesh() {
    let mark = |long: f64| {
        let plate = box_solid(Vec3::ZERO, Vec3::new(long, 113.0, 18.0)).unwrap();
        let hole = cylinder(Vec3::new(57.0, 56.0, -1.0), Vec3::new(0.0, 0.0, 1.0), 20.0, 20.0).unwrap();
        let cut = solidcraft_kernel::boolean(&plate, &hole, solidcraft_kernel::BoolOp::Cut).unwrap().unwrap();
        crate::FacetSolid::from_part(PartSolid::new(vec![cut]).unwrap(), 0.00125, 0.01).unwrap().took().mark
    };
    assert_eq!(mark(114.0), mark(114.0));
    assert_ne!(mark(114.0), mark(114.0 + 1e-9));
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
                let p = Vec3::new(57.0 + r * a.cos(), 56.0 + r * a.sin(), z);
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
        .map(|k| Vec3::new(57.0 + 20.0 * (f64::from(k) * 0.3).cos(), 56.0 + 20.0 * (f64::from(k) * 0.3).sin(), 18.0 + f64::from(k) * 0.25))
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
    let at = |deg: f64| [57.0 + r * deg.to_radians().cos(), 56.0 + r * deg.to_radians().sin(), z];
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

/// A plate with pockets, 38 mm thick.
fn plate_with_pockets() -> solidcraft_kernel::Body {
    [12.0, 48.0, 84.0].iter().fold(box_solid(Vec3::ZERO, Vec3::new(120.0, 60.0, 38.0)).unwrap(), |body, &x| {
        let pocket = box_solid(Vec3::new(x, 15.0, 19.0), Vec3::new(x + 24.0, 45.0, 40.0)).unwrap();
        solidcraft_kernel::boolean(&body, &pocket, solidcraft_kernel::BoolOp::Cut).unwrap().unwrap()
    })
}

/// A Face run deep into a plate with pockets, along a rib and across the pockets' upright corners:
/// a long piece of the flutes beside such a corner is as deep all along it, and was searched in
/// pieces as small as the resolution (1.8 and 2.5 M cells here, 23 and 26 s).
#[test]
fn a_cut_deep_into_a_part_with_pockets_is_measured_with_little_work() {
    let base = PartCheckOptions::default();
    let opts = PartCheckOptions { clearance_limit: base.tolerance, ..base.clone() };
    let part = PartSolid::new(vec![plate_with_pockets()]).unwrap();
    let facets = crate::FacetSolid::from_part(part, opts.tolerance / 8.0, opts.tolerance).unwrap();
    // As deep as the search in small pieces found it.
    for (y, deep) in [(4.0, 8.684), (13.0, 8.691), (30.0, 6.0)] {
        let m = |kind, x: f64, feed| Move { role: solidcraft_cam_model::MoveRole::Auto, kind, to: [x, y, 19.3], axis: [0.0, 0.0, 1.0], feed };
        let t = Toolpath { moves: vec![m(MoveKind::Rapid, -10.0, 0.0), m(MoveKind::Linear, 130.0, 2500.0)], ..wall_pass(0.0) };
        let r = check_part(&t, &flat(9.525), Some(&facets), None, &opts).unwrap();
        let depth = r.first_gouge().unwrap().depth;
        assert!((depth - deep).abs() <= opts.resolution && r.events.len() == 1, "{y}: {depth} deep, {:?}", r.events);
        assert!(r.cells_searched < 250_000, "{y}: {} cells", r.cells_searched);
    }
}

/// A flat face the mesher gives no triangles that join up is given some from the facets round it: the
/// part then reads as with the mesher's own, beside the face, over its pockets and at its corners,
/// also with two such faces side by side and three at a corner.
#[test]
fn a_flat_face_without_triangles_is_filled_and_reads_as_with_the_meshers_own() {
    let body = plate_with_pockets();
    let part = || PartSolid::new(vec![body.clone()]).unwrap();
    let whole = crate::FacetSolid::from_part(part(), 0.00125, 0.01).unwrap();
    let known = part();
    let (faces, edges) = (known.members[0].bounds.len(), &known.members[0].body.record().edges);
    // The three faces at a corner.
    let corner = |v: u32| {
        let at: std::collections::BTreeSet<usize> =
            edges.iter().filter(|e| e.vertices.contains(&v)).flat_map(|e| e.uses.iter().map(|u| u.face as usize)).collect();
        assert_eq!(at.len(), 3, "corner {v}: {at:?}");
        at.into_iter().collect::<Vec<usize>>()
    };
    let mut dice = Dice(11);
    let left_out = (0..faces).map(|f| vec![f]).chain([0, 3, 7].map(corner)).chain([0, 3, 7].map(|k| corner(k)[..2].to_vec()));
    for left in left_out {
        let bare = crate::FacetSolid::with_bare_faces(part(), 0.00125, 0.01, &left).unwrap();
        assert_eq!((bare.bare_faces(), bare.took().filled), (left.len(), 0), "{left:?}");
        let filled = crate::FacetSolid::with_filled_faces(part(), 0.00125, 0.01, &left).unwrap();
        assert_eq!((filled.bare_faces(), filled.took().filled), (0, left.len()), "{left:?}");
        for p in points_beside(&body, &mut dice, (-3.0, 3.0), 2) {
            let ((a, slack), (b, _)) = (filled.mesh_distance(p), whole.mesh_distance(p));
            assert!((a - b).abs() <= slack, "{left:?} at {p:?}: {a}, with the mesher's own {b}");
        }
    }
}

/// A hole whose wall has no triangles either leaves nothing of the mesh round its edge, and what it
/// holds is less than a long outline may be off: the flat round it is left bare, not closed over it.
#[test]
fn a_flat_face_is_not_filled_over_a_small_hole_whose_wall_is_bare_too() {
    let plate = box_solid(Vec3::ZERO, Vec3::new(300.0, 200.0, 20.0)).unwrap();
    let drill = cylinder(Vec3::new(140.0, 90.0, -5.0), Vec3::Z, 1.5, 30.0).unwrap();
    let body = through_step(&solidcraft_kernel::boolean(&plate, &drill, solidcraft_kernel::BoolOp::Cut).unwrap().unwrap(), "0.01");
    let part = || PartSolid::new(vec![body.clone()]).unwrap();
    let known = part();
    let bounds = &known.members[0].bounds;
    let is_flat = |f: &usize| matches!(bounds[*f].surface, crate::bound::SurfaceBound::Plane { .. });
    let wall: Vec<usize> = (0..bounds.len()).filter(|f| !is_flat(f)).collect();
    let top = (0..bounds.len()).find(|&f| is_flat(&f) && bounds[f].lo.z > 19.0).unwrap();
    assert!(!wall.is_empty());
    let filled = |left: &[usize]| crate::FacetSolid::with_filled_faces(part(), 0.00125, 0.01, left).unwrap();
    // The wall there, the top is filled round it.
    assert_eq!(filled(&[top]).took().filled, 1);
    let both = filled(&[wall.clone(), vec![top]].concat());
    assert_eq!((both.took().filled, both.bare_faces()), (0, wall.len() + 1));
    // Air in the hole, metal beside it.
    for (x, inside) in [(140.0, false), (143.0, true)] {
        let d = both.signed_distance(Vec3::new(x, 90.0, 19.5)).unwrap();
        assert_eq!(d < 0.0, inside, "{d} at X{x}");
    }
}

/// A corner-radius tool a hair into a floor and a wall all along a pass: no piece of it says that
/// the rest is no deeper, so each pose was searched to the last cell allowed, and the check of a long
/// contour never finished (2026-12-26). The whole tool, a little smaller, says it at once.
#[test]
fn a_corner_radius_tool_a_hair_into_a_floor_and_a_wall_is_measured_with_little_work() {
    let base = PartCheckOptions::default();
    let opts = PartCheckOptions { clearance_limit: base.tolerance, ..base.clone() };
    let facets = crate::FacetSolid::from_part(PartSolid::new(vec![plate_with_pockets()]).unwrap(), opts.tolerance / 8.0, opts.tolerance).unwrap();
    let tool = Tool { kind: ToolKind::BullNoseEndMill, corner_radius: 0.75, ..flat(10.0) };
    // Along a pocket's wall (X12), on its floor (Z19) or well over it.
    for (z, down) in [(19.0, 1.0), (30.0, 0.0)] {
        for into in [0.0, 0.0127, 0.03, 0.1, 0.4] {
            let m = |kind, y: f64, feed| Move {
                role: solidcraft_cam_model::MoveRole::Auto,
                kind,
                to: [17.0 - into, y, z - into * down],
                axis: [0.0, 0.0, 1.0],
                feed,
            };
            let t = Toolpath { moves: vec![m(MoveKind::Rapid, 22.0, 0.0), m(MoveKind::Linear, 38.0, 1000.0)], ..wall_pass(0.0) };
            let r = check_part(&t, &tool, Some(&facets), None, &opts).unwrap();
            let said = format!("{into} in at Z{z}: {:?}, {} cells, left out {:?}", r.events, r.cells_searched, r.left_out);
            assert!(r.left_out.is_empty() && r.unsure.is_none() && r.cells_searched < 100_000, "{said}");
            let depth = r.events.iter().filter(|e| e.move_index == 1).map(|e| e.depth).fold(0.0, f64::max);
            if into <= opts.tolerance {
                assert_eq!(depth, 0.0, "{said}");
            } else {
                // Into both at once the corner's rounding holds it no deeper than each.
                assert!(depth > 0.0 && (depth - into).abs() <= opts.resolution, "{said}");
            }
        }
    }
}

/// A plate faced a little under its top with a face mill that has a corner radius: the corner is
/// several bands, and the look for the deepest place ended at the edge of the one it began on, so
/// each pose read less deep than the whole tool can be and was searched again (2026-12-26).
#[test]
fn a_plate_faced_under_its_top_is_measured_with_little_work() {
    let base = PartCheckOptions::default();
    let opts = PartCheckOptions { clearance_limit: base.tolerance, ..base.clone() };
    let mut body = box_solid(Vec3::ZERO, Vec3::new(150.0, 100.0, 19.0)).unwrap();
    for (x, y) in [(15.0, 15.0), (135.0, 15.0), (15.0, 85.0), (135.0, 85.0)] {
        let hole = cylinder(Vec3::new(x, y, -1.0), Vec3::Z, 4.0, 40.0).unwrap();
        body = solidcraft_kernel::boolean(&body, &hole, solidcraft_kernel::BoolOp::Cut).unwrap().unwrap();
    }
    let part = PartSolid::new(vec![through_step(&body, "0.01")]).unwrap();
    let facets = crate::FacetSolid::from_part(part, opts.tolerance / 8.0, opts.tolerance).unwrap();
    for corner in [0.0, 0.4, 0.8] {
        let kind = if corner > 0.0 { ToolKind::BullNoseEndMill } else { ToolKind::FlatEndMill };
        let tool = Tool { kind, corner_radius: corner, ..flat(50.0) };
        let m =
            |kind, x: f64, y: f64| Move { role: solidcraft_cam_model::MoveRole::Auto, kind, to: [x, y, 18.75], axis: [0.0, 0.0, 1.0], feed: 1000.0 };
        let moves = vec![m(MoveKind::Rapid, -40.0, 30.0), m(MoveKind::Linear, 190.0, 30.0), m(MoveKind::Linear, -40.0, 70.0)];
        let r = check_part(&Toolpath { moves, ..wall_pass(0.0) }, &tool, Some(&facets), None, &opts).unwrap();
        assert!(r.cells_searched < 100_000 && r.left_out.is_empty(), "corner {corner}: {} cells, {:?}", r.cells_searched, r.left_out);
        assert_eq!(r.events.len(), 2, "corner {corner}: {:?}", r.events);
        assert!(r.events.iter().all(|e| (e.depth - 0.25).abs() < 1e-3), "corner {corner}: {:?}", r.events);
    }
}

/// What a box is said to reach at its deepest is never less than any point of it is in the part,
/// long thin boxes as the flutes' beside a wall and an upright corner among them.
#[test]
fn a_box_in_the_part_is_never_said_less_deep_than_a_point_of_it() {
    let mut dice = Dice(7);
    let mut bodies = parts_of_every_face();
    bodies.push(("pockets", plate_with_pockets()));
    let mut inside = 0;
    for (name, body) in bodies {
        let facets = crate::FacetSolid::from_part(PartSolid::new(vec![body.clone()]).unwrap(), 0.00125, 0.01).unwrap();
        for at in points_beside(&body, &mut dice, (-6.0, 0.5), 60) {
            let long = Vec3::new(dice.between(0.0, 1.0), dice.between(0.0, 1.0), dice.between(0.0, 1.0));
            let half = [Vec3::new(long.x, long.y, 8.0 * long.z), Vec3::new(8.0 * long.x, long.y, long.z), long * 3.0][inside % 3];
            let (low, _) = facets.box_bounds(at - half, at + half).unwrap().unwrap();
            for _ in 0..12 {
                let off = Vec3::new(half.x * dice.between(-1.0, 1.0), half.y * dice.between(-1.0, 1.0), half.z * dice.between(-1.0, 1.0));
                let true_at = exact_signed(&body, at + off);
                inside += usize::from(true_at < -0.01);
                assert!(low <= true_at + 1e-6, "{name}: {low} over a box, {true_at} at {:?} in it", at + off);
            }
        }
    }
    assert!(inside > 500, "{inside}");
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
        part.member_misses_cylinder(0, &c).is_ok()
    };
    // Faces that meet exactly: to the walk alone.
    let walk = crate::whole::EDGE_CHORD;
    assert!(over(0.0, 2.5 * walk) && !over(0.0, 1.5 * walk));
    // A real gap of 0.004 is held to 0.004 and the walk, not to 0 and not to more.
    assert!(!over(0.004, 0.008 + 1.5 * walk) && over(0.004, 0.008 + 2.5 * walk));
    // Vera's: two planes 0.01 apart at the edge, the tool 0.005 into the gap, or just above it.
    assert!(!over(0.01, 0.005) && !over(0.01, 0.02 + 1.5 * walk) && over(0.01, 0.02 + 2.5 * walk));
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
            let (c, sn) = (deg.to_radians().cos(), deg.to_radians().sin());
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
        let (s, c) = (deg.to_radians().sin(), deg.to_radians().cos());
        let r = tool.corner_radius;
        ((60.0 - into) * s + tool.diameter / 2.0 - r + (r + radial) * s, (60.0 - into) * c + (r + axial) * c - r)
    };
    let pass = |tool: &Tool, from: f64, radial: f64, axial: f64, into: f64| {
        let mut moves = Vec::new();
        for k in 0..3 {
            let (x, z) = tip(tool, from + 0.5 * f64::from(k), radial, axial, into);
            // Turned about the dome, so the facets are met every way.
            let (sn, cs) = (f64::from(k) * 1.9 + from).sin_cos();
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
            let (c, sn) = (deg.to_radians().cos(), deg.to_radians().sin());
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
            v.push(m(MoveKind::Linear, [57.0 + rad * a.cos(), 56.0 + rad * a.sin(), z], 1000.0));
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
        let rho = (x - 57.0).hypot(y - 56.0);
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
    let diagonal = 1600.0_f64.hypot(1600.0).hypot(300.0);
    let facets = crate::FacetSolid::from_part(PartSolid::new(vec![big.clone()]).unwrap(), 0.00125, 0.01).unwrap();
    let (_, slack) = facets.mesh_distance(Vec3::new(0.0, 0.0, 0.0));
    assert!(slack >= 2.0 * diagonal * 1e-6, "{slack}");
    // Round the wall, a little in and out, at several heights: within half the slack.
    for i in 0..48 {
        let a = std::f64::consts::TAU * f64::from(i) / 48.0 + 0.013;
        for (r, z) in [(799.999, 10.0), (800.001, 150.0), (800.0, 290.0), (799.9, 50.0)] {
            let p = Vec3::new(r * a.cos(), r * a.sin(), z);
            let (mesh, s) = facets.mesh_distance(p);
            let exact = exact_signed(&big, p);
            assert!((mesh - exact).abs() <= s / 2.0, "{p:?}: mesh {mesh}, exact {exact}, slack {s}");
        }
    }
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
        if !matches!(surface.crossing(&c, origin - big, origin + big, None), Crossing::Misses) {
            continue;
        }
        missed += 1;
        for i in 0..360 {
            let a = std::f64::consts::TAU * f64::from(i) / 360.0;
            // Nearest the tool's axis where the line passes it, and either way of that.
            let t0 = (base - origin).dot(along);
            for t in [-20.0, -3.0, -0.5, 0.0, 0.5, 3.0, 20.0] {
                let p = origin + along * (t0 + t) + (side * a.cos() + up * a.sin()) * rho;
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
    through_step_edited(body, uncertainty, |text| text)
}

/// [`through_step`], the file's text changed by `edit` before it is read.
fn through_step_edited(body: &solidcraft_kernel::Body, uncertainty: &str, edit: impl Fn(String) -> String) -> solidcraft_kernel::Body {
    let text = edit(solidcraft_kernel::step_export(&[body], "test").unwrap());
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
                SurfaceBound::Plane { .. } => origin + across * (radius * t.cos()) + other * (radius * t.sin()),
                SurfaceBound::Revolved { profile: Profile::Line { r0, slope }, .. } => {
                    let r = r0 + slope * h;
                    origin + axis * h + (across * t.cos() + other * t.sin()) * r
                }
                _ => {
                    let lat = (h / radius).clamp(-1.0, 1.0).asin();
                    origin + (axis * lat.sin() + (across * t.cos() + other * t.sin()) * lat.cos()) * radius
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
fn every_edge_of_planes_cylinders_spheres_and_frustums_is_measured_and_holds_to_it() {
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
                // Every edge of a box, cylinder, sphere or frustum (seams and poles too), a
                // frustum's spline form being proved to lie on its cone. A cone to a point is
                // not (its form closes up at the apex): it is bounded by the form's patches, so
                // the edges on it keep the stated tolerance.
                let want = if k < 4 { all } else { 0 };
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
    // (A little over the chord: what is measured is a bound on it.)
    assert!(off.iter().all(|&(o, sure)| sure && o < 1.5 * crate::whole::EDGE_CHORD), "{off:?}");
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
                let k = (20.0 + 0.004) / dx.hypot(dy);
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

/// A helical finishing pass with a 1/4 flat down a half inch hole through a 3/4 plate, touching
/// the wall and going down to the plate's bottom: turns of 0.05 in, then a full ring.
fn down_the_bore(into: f64) -> Toolpath {
    let r = 6.35 - 6.35 / 2.0 + into;
    let (cx, cy, top) = (38.1, 25.4, 19.05);
    let at = |quarter: i32, z: f64| {
        let (c, s) = [(1.0, 0.0), (0.0, 1.0), (-1.0, 0.0), (0.0, -1.0)][(quarter % 4) as usize];
        [cx + r * c, cy + r * s, z]
    };
    let m = |kind: MoveKind, to: [f64; 3]| Move { role: solidcraft_cam_model::MoveRole::Auto, kind, to, axis: [0.0, 0.0, 1.0], feed: 1000.0 };
    let mut moves = vec![m(MoveKind::Rapid, at(0, top + 5.0)), m(MoveKind::Linear, at(0, top))];
    for k in 1..=64 {
        let (z0, z) = (top - f64::from(k - 1) * 1.27 / 4.0, top - f64::from(k) * 1.27 / 4.0);
        moves.push(m(MoveKind::Arc { center: [cx, cy, z0.max(0.0)], normal: [0.0, 0.0, 1.0], ccw: true }, at(k, z.max(0.0))));
    }
    Toolpath { moves, ..wall_pass(0.0) }
}

#[test]
fn a_bore_finished_to_size_is_cleared_whole_with_a_chamfered_mouth_too() {
    // Comparison part 10 (2026-12-22): a bore op of 74 moves took 145.7 s and 3 M cells of the
    // Post's 150 s. The kernel holds the chamfer's cone on a spline, so no pose of a tool standing
    // in the hole (its flutes reach past the mouth) was cleared whole.
    let base = PartCheckOptions::default();
    let opts = PartCheckOptions { clearance_limit: base.tolerance, ..base.clone() };
    let plate = box_solid(Vec3::ZERO, Vec3::new(76.2, 50.8, 19.05)).unwrap();
    let pin = cylinder(Vec3::new(38.1, 25.4, -1.0), Vec3::Z, 6.35, 21.05).unwrap();
    let plain = solidcraft_kernel::boolean(&plate, &pin, solidcraft_kernel::BoolOp::Cut).unwrap().unwrap();
    let mouth = Vec3::new(38.1 + 6.35, 25.4, 19.05);
    let chamfered = solidcraft_kernel::chamfer(&plain, &[mouth], 0.508).unwrap();
    let tool = flat(6.35);
    for (name, body, hits) in [("plain", &plain, vec![2, 3]), ("chamfered", &chamfered, vec![3])] {
        let part = PartSolid::new(vec![through_step(body, "0.01")]).unwrap();
        let facets = crate::FacetSolid::from_part(part, opts.tolerance / 8.0, opts.tolerance).unwrap();
        let r = check_part(&down_the_bore(0.0), &tool, Some(&facets), None, &opts).unwrap();
        assert!(r.events.is_empty(), "{name}: {:?}", r.events);
        assert!(r.cells_searched < 5_000, "{name}: {} cells", r.cells_searched);
        // 0.05 into the wall is still found: by the first quarter turn (0.3175 down) in the plain
        // hole, and in the chamfered one, wider by the chamfer 0.508 down, by the second (0.635).
        let mut into = down_the_bore(0.05);
        into.moves.truncate(4);
        let on = check_part(&into, &tool, Some(&facets), None, &opts).unwrap();
        let moves: Vec<usize> = on.events.iter().map(|e| e.move_index).collect();
        assert_eq!(moves, hits, "{name}: {:?}", on.events);
    }
}

#[test]
fn a_tool_in_a_chamfered_hole_too_low_or_too_wide_for_the_chamfer_is_not_cleared() {
    use solidcraft_cam_sim::Obstacle;
    let plate = box_solid(Vec3::ZERO, Vec3::new(76.2, 50.8, 19.05)).unwrap();
    let pin = cylinder(Vec3::new(38.1, 25.4, -1.0), Vec3::Z, 6.35, 21.05).unwrap();
    let plain = solidcraft_kernel::boolean(&plate, &pin, solidcraft_kernel::BoolOp::Cut).unwrap().unwrap();
    let body = solidcraft_kernel::chamfer(&plain, &[Vec3::new(38.1 + 6.35, 25.4, 19.05)], 0.508).unwrap();
    let part = crate::FacetSolid::from_part(PartSolid::new(vec![through_step(&body, "0.01")]).unwrap(), 0.00125, 0.01).unwrap();
    // On the hole's axis: heights from the plate's bottom, a radius, whether the cylinder misses.
    let says = |h0: f64, h1: f64, r: f64| part.misses_cylinder(Vec3::new(38.1, 25.4, 0.0), Vec3::Z, h0, h1, r).map(|x| x.unwrap());
    // Standing in the hole through its mouth, 0.009 off the wall.
    assert_eq!(says(1.0, 30.0, 6.35 - 0.009), Some(true));
    // In the chamfer alone, off its cone; and a hair into it at its narrow end.
    assert_eq!(says(18.8, 30.0, 6.35 + 0.258 - 0.05), Some(true));
    assert_ne!(says(18.8, 30.0, 6.35 + 0.258 + 0.001), Some(true));
    // Into the wall below the chamfer.
    assert_ne!(says(1.0, 30.0, 6.35 + 0.001), Some(true));
    assert_ne!(says(18.0, 30.0, 6.35 + 0.02), Some(true));
}

#[test]
fn a_counterbore_cut_a_hair_past_its_floor_or_wall_is_cleared_whole() {
    // Comparison row 131 (2026-12-22): counterbores took 66.5 s and 3.2 M cells of a Post. Their
    // depth, typed 0.394 in for a 10 mm floor, goes 0.0076 into the part: inside the tolerance, so
    // no finding, but no pose on the floor was cleared whole.
    let base = PartCheckOptions::default();
    let opts = PartCheckOptions { clearance_limit: base.tolerance, ..base.clone() };
    let (cx, cy, top, floor) = (38.1, 25.4, 19.05, 9.05);
    let cut = |b: &solidcraft_kernel::Body, r: f64, z: f64| {
        solidcraft_kernel::boolean(b, &cylinder(Vec3::new(cx, cy, z), Vec3::Z, r, 40.0).unwrap(), solidcraft_kernel::BoolOp::Cut).unwrap().unwrap()
    };
    let plate = box_solid(Vec3::ZERO, Vec3::new(76.2, 50.8, top)).unwrap();
    let body = cut(&cut(&plate, 5.5, floor), 3.3, -5.0);
    let part = PartSolid::new(vec![through_step(&body, "0.0005")]).unwrap();
    let facets = crate::FacetSolid::from_part(part, opts.tolerance / 8.0, opts.tolerance).unwrap();
    // A 1/4 flat round the wall for a quarter turn on the floor, `into` the wall and `down` past it.
    let run = |into: f64, down: f64| {
        let r = 5.5 - 3.175 + into;
        let z = floor - down;
        let m = |kind: MoveKind, to: [f64; 3]| Move { role: solidcraft_cam_model::MoveRole::Auto, kind, to, axis: [0.0, 0.0, 1.0], feed: 1000.0 };
        let moves = vec![
            m(MoveKind::Rapid, [cx + r, cy, top + 5.0]),
            m(MoveKind::Linear, [cx + r, cy, z]),
            m(MoveKind::Arc { center: [cx, cy, z], normal: [0.0, 0.0, 1.0], ccw: true }, [cx, cy + r, z]),
        ];
        check_part(&Toolpath { moves, ..wall_pass(0.0) }, &flat(6.35), Some(&facets), None, &opts).unwrap()
    };
    for (into, down) in [(0.0, 0.0), (0.008, 0.0), (0.0, 0.004), (0.0, 0.0076)] {
        let r = run(into, down);
        assert!(r.events.is_empty(), "{into} {down}: {:?}", r.events);
        assert!(r.cells_searched < 2_000, "{into} {down}: {} cells", r.cells_searched);
    }
    // Past the tolerance is still found.
    for (into, down) in [(0.02, 0.0), (0.0, 0.02)] {
        assert!(!run(into, down).events.is_empty(), "{into} {down}");
    }
}

/// Parts of every kind of face, each one body.
fn parts_of_every_face() -> Vec<(&'static str, solidcraft_kernel::Body)> {
    use solidcraft_kernel::build::{loft, sphere};
    use solidcraft_math::{Loop2, Plane, PlaneGeom};
    let block = box_solid(Vec3::new(0.0, 0.0, 0.0), Vec3::new(40.0, 30.0, 20.0)).unwrap();
    let square = Loop2::polygon(&[Vec2::new(-20.0, -20.0), Vec2::new(20.0, -20.0), Vec2::new(20.0, 20.0), Vec2::new(-20.0, 20.0)]);
    vec![
        ("fillet", solidcraft_kernel::fillet_radii(&block, &[(Vec3::new(40.0, 15.0, 20.0), 5.0)]).unwrap()),
        ("round", cylinder(Vec3::ZERO, Vec3::new(0.0, 0.0, 1.0), 12.0, 20.0).unwrap()),
        ("hollow", {
            let hole = cylinder(Vec3::new(15.0, 15.0, 8.0), Vec3::new(0.0, 0.0, 1.0), 6.0, 20.0).unwrap();
            solidcraft_kernel::boolean(&block, &hole, solidcraft_kernel::BoolOp::Cut).unwrap().unwrap()
        }),
        ("cut ball", solidcraft_kernel::boolean(&sphere(Vec3::ZERO, 12.0).unwrap(), &block, solidcraft_kernel::BoolOp::Cut).unwrap().unwrap()),
        ("loft", loft(&[(Plane::XY, square), (Plane::XY.offset(40.0), Loop2::circle(Vec2::ZERO, 10.0))]).unwrap()),
    ]
}

#[test]
fn a_part_with_a_face_left_bare_measures_as_with_all_its_facets() {
    let (chord, gate) = (0.00125, 0.01);
    let mut dice = Dice(39);
    for (name, body) in parts_of_every_face() {
        let solid = || PartSolid::new(vec![body.clone()]).unwrap();
        let whole = crate::FacetSolid::from_part(solid(), chord, gate).unwrap();
        assert_eq!(whole.bare_faces(), 0);
        let (lo, hi) = whole.bounds();
        let size = hi - lo;
        for face in 0..body.face_count() {
            let part = crate::FacetSolid::with_bare_faces(solid(), chord, gate, &[face]).unwrap_or_else(|e| panic!("{name} face {face}: {e}"));
            assert_eq!(part.bare_faces(), 1);
            // Only a body with a bare face has the kernel's word on a side held against another.
            assert!(part.exact().members.iter().all(|m| m.doubtful.is_some()) && whole.exact().members.iter().all(|m| m.doubtful.is_none()));
            let (mut asked, mut told) = (0, 0);
            for k in 0..600 {
                // Anywhere round the part, and hard against its surface.
                let at = |d: &mut Dice, a: f64, l: f64| d.between(a - 0.2 * l, a + 1.2 * l);
                let mut p = Vec3::new(at(&mut dice, lo.x, size.x), at(&mut dice, lo.y, size.y), at(&mut dice, lo.z, size.z));
                if k % 2 == 0 {
                    let near = body.closest_to_point(&(0..body.face_count()).collect::<Vec<_>>(), &[], [p.x, p.y, p.z]).unwrap().unwrap().to;
                    p = Vec3::new(near[0], near[1], near[2]) + dice.unit() * dice.between(0.0, 0.08);
                }
                let (truth, slack) = whole.mesh_distance(p);
                let (low, high) = part.between(p);
                assert!(
                    low <= truth + slack / 2.0 + 1e-9 && truth - slack / 2.0 <= high + 1e-9,
                    "{name} face {face} {p:?}: {truth} not in {low}..{high}"
                );
                asked += usize::from(part.asks_the_exact_part(p));
                told += 1;
                // A gouge is one on both, and as deep.
                let (got, want) = (part.signed_distance(p).unwrap(), whole.signed_distance(p).unwrap());
                assert_eq!(got < -gate, want < -gate, "{name} face {face} {p:?}: {got} not {want}");
                assert!(got >= -gate || (got - want).abs() <= slack + 1e-4, "{name} face {face} {p:?}: {got} deep, not {want}");
                // A tool said to be clear of the part is (its facets come nowhere in it).
                let (axis, r, h) = (dice.unit(), dice.between(0.1, 6.0), dice.between(0.5, 30.0));
                if let Some(Ok(true)) = part.misses_cylinder(p, axis, 0.0, h, r) {
                    for _ in 0..20 {
                        let side = axis.cross(dice.unit());
                        let q = p + axis * dice.between(0.0, h) + side.normalized().unwrap_or(axis) * (dice.next() * r);
                        if (q - p).dot(axis) <= h {
                            assert!(whole.mesh_distance(q).0 > 0.0, "{name} face {face}: {q:?} is in the part");
                        }
                    }
                }
            }
            println!("{name} face {face}: the exact part asked at {asked} of {told}");
        }
    }
}

#[test]
fn a_side_read_off_its_cube_is_the_side_asked_at_the_point() {
    let mut dice = Dice(41);
    for (name, body) in parts_of_every_face() {
        let plain = PartSolid::new(vec![body.clone()]).unwrap();
        let mut doubted = PartSolid::new(vec![body.clone()]).unwrap();
        // One corner far looser than the body, where the kernel may say a point is on the part.
        let loose = body.vertex_point(0).map(|v| crate::facets::Loose::at_corner(v, 0.8)).into_iter().collect();
        doubted.members[0].doubtful = Some(crate::Doubt { settled: crate::sides::Settled::default(), loose });
        let (lo, hi) = plain.bounds();
        let size = hi - lo;
        let at = |d: &mut Dice, a: f64, l: f64| d.between(a - 0.1 * l, a + 1.1 * l);
        let points: Vec<Vec3> =
            (0..1500).map(|_| Vec3::new(at(&mut dice, lo.x, size.x), at(&mut dice, lo.y, size.y), at(&mut dice, lo.z, size.z))).collect();
        let want = plain.signed_distances(&points).unwrap();
        assert!(want.iter().any(|d| *d < -0.5) && want.iter().any(|d| *d > 0.5), "{name}");
        assert_eq!(doubted.signed_distances(&points).unwrap(), want, "{name}");
        // And one by one, off the cubes already told.
        for (p, want) in points.iter().zip(&want).take(200) {
            assert_eq!(doubted.signed_distance(*p).unwrap(), *want, "{name} {p:?}");
        }
        assert!(doubted.members[0].doubtful.as_ref().unwrap().settled.count() > 0, "{name}: no cube was asked");
    }
}

#[test]
fn a_shallow_gouge_into_a_doubted_body_is_always_told() {
    // .001 to .007 in deep, where a point told inside is asked again further off its face.
    let mut dice = Dice(43);
    for (name, body) in parts_of_every_face() {
        let plain = PartSolid::new(vec![body.clone()]).unwrap();
        let mut doubted = PartSolid::new(vec![body.clone()]).unwrap();
        let loose = body.vertex_point(0).map(|v| crate::facets::Loose::at_corner(v, 0.8)).into_iter().collect();
        doubted.members[0].doubtful = Some(crate::Doubt { settled: crate::sides::Settled::default(), loose });
        let faces: Vec<usize> = (0..body.face_count()).collect();
        let (lo, hi) = plain.bounds();
        let edges: Vec<Vec3> = body.edge_polylines(0.5).unwrap().into_iter().flatten().collect();
        let mut points = Vec::new();
        for k in 0..4000 {
            // All through the body, and every other one close in to an edge.
            let x = if k % 2 == 0 {
                Vec3::new(dice.between(lo.x, hi.x), dice.between(lo.y, hi.y), dice.between(lo.z, hi.z))
            } else {
                edges[(dice.next() * edges.len() as f64) as usize % edges.len()] + dice.unit() * dice.between(0.05, 0.6)
            };
            if points.len() >= 600 || plain.signed_distance(x).unwrap() > -0.03 {
                continue;
            }
            let near = body.closest_to_point(&faces, &[], [x.x, x.y, x.z]).unwrap().unwrap();
            let foot = Vec3::new(near.to[0], near.to[1], near.to[2]);
            points.push(foot + (x - foot) * (dice.between(0.0254, 0.178).min(near.distance) / near.distance));
        }
        assert!(points.len() > 300, "{name}: {}", points.len());
        let want = plain.signed_distances(&points).unwrap();
        assert!(want.iter().all(|d| *d < -0.02), "{name}");
        assert_eq!(doubted.signed_distances(&points).unwrap(), want, "{name}");
    }
}

/// Points as a tool finishing `body` has them: off its faces by `off`, in it and out of it, and
/// close together. Each with how far off its face it was put.
fn points_beside(body: &solidcraft_kernel::Body, dice: &mut Dice, off: (f64, f64), n: usize) -> Vec<Vec3> {
    let faces: Vec<usize> = (0..body.face_count()).collect();
    let size = PartSolid::new(vec![body.clone()]).unwrap().bounds();
    let from = |d: &mut Dice| Vec3::new(d.between(size.0.x, size.1.x), d.between(size.0.y, size.1.y), d.between(size.0.z, size.1.z));
    let mut points = Vec::new();
    while points.len() < n {
        let x = from(dice);
        let near = body.closest_to_point(&faces, &[], [x.x, x.y, x.z]).unwrap().unwrap();
        let foot = Vec3::new(near.to[0], near.to[1], near.to[2]);
        let Some(way) = (x - foot).normalized() else { continue };
        for _ in 0..20 {
            points.push(foot + way * (dice.between(off.0, off.1) * if dice.next() < 0.5 { -1.0 } else { 1.0 }) + way.cross(dice.unit()) * 0.02);
        }
    }
    points
}

#[test]
fn a_side_read_off_a_place_further_from_the_wall_is_the_side_asked_at_the_point() {
    let mut dice = Dice(47);
    for (name, body) in parts_of_every_face() {
        let plain = PartSolid::new(vec![body.clone()]).unwrap();
        let mut doubted = PartSolid::new(vec![body.clone()]).unwrap();
        let loose = body.vertex_point(0).map(|v| crate::facets::Loose::at_corner(v, 0.8)).into_iter().collect();
        doubted.members[0].doubtful = Some(crate::Doubt { settled: crate::sides::Settled::default(), loose });
        // .0004 to .016 in off the wall: nearer than the smallest cube has room for.
        let points = points_beside(&body, &mut dice, (0.01, 0.4), 1500);
        let want = plain.signed_distances(&points).unwrap();
        assert!(want.iter().filter(|d| **d < -0.01).count() > 200 && want.iter().filter(|d| **d > 0.01).count() > 200, "{name}");
        assert_eq!(doubted.signed_distances(&points).unwrap(), want, "{name}");
        assert!(doubted.members[0].doubtful.as_ref().unwrap().settled.count() > 0, "{name}: no cube was asked");
    }
}

#[test]
#[ignore = "timing, run by hand"]
fn time_a_doubted_body_right_beside_its_walls() {
    let mut dice = Dice(53);
    for (name, body) in parts_of_every_face() {
        for off in [(0.0, 0.01), (0.05, 0.4)] {
            let points = points_beside(&body, &mut dice, off, 3000);
            let run = |doubted: bool| {
                let mut part = PartSolid::new(vec![body.clone()]).unwrap();
                if doubted {
                    // As many loose corners as a large imported part can have, none of them here.
                    let away = |k: usize| Vec3::new(500.0 + (k % 100) as f64, (k / 100 % 100) as f64, (k / 10_000) as f64);
                    let loose = (0..72_250).map(|k| crate::facets::Loose::at_corner(away(k), 0.02)).collect();
                    part.members[0].doubtful = Some(crate::Doubt { settled: crate::sides::Settled::default(), loose });
                }
                let (began, told) = (std::time::Instant::now(), crate::sides_told());
                for some in points.chunks(50) {
                    part.signed_distances(some).unwrap();
                }
                (crate::sides_told() - told, began.elapsed().as_secs_f64())
            };
            let (plain, doubted) = (run(false), run(true));
            println!("{name} {off:?}: sides asked {} and {}, {:.2} and {:.2} s", plain.0, doubted.0, plain.1, doubted.1);
        }
    }
}

#[test]
#[ignore = "timing, run by hand"]
fn time_the_sides_of_points_beside_a_doubted_body() {
    use std::time::Instant;
    for (name, body) in parts_of_every_face() {
        let plain = PartSolid::new(vec![body.clone()]).unwrap();
        let mut part = PartSolid::new(vec![body.clone()]).unwrap();
        part.members[0].doubtful = Some(crate::Doubt { settled: crate::sides::Settled::default(), loose: Default::default() });
        let (lo, hi) = part.bounds();
        let mut dice = Dice(5);
        let c = (lo + hi) * 0.5;
        // As a tool's: many close together, 0.8 off the top.
        let points: Vec<Vec3> =
            (0..2000).map(|_| Vec3::new(c.x + dice.between(-9.0, 9.0), c.y + dice.between(-9.0, 9.0), hi.z + dice.between(0.6, 3.0))).collect();
        let took = |f: &dyn Fn()| {
            let t = Instant::now();
            f();
            t.elapsed().as_secs_f64() * 1e6 / points.len() as f64
        };
        let m = &part.members[0];
        let one = took(&|| drop(m.body.classify_points(&points).unwrap()));
        let beyond = took(&|| points.iter().for_each(|p| assert!(part.beyond(m, *p) > 0.0)));
        let old = took(&|| drop(plain.signed_distances(&points).unwrap()));
        let first = took(&|| drop(part.signed_distances(&points).unwrap()));
        let again = took(&|| drop(part.signed_distances(&points).unwrap()));
        println!("{name}, us a point: a side {one:.1}, the faces' bound {beyond:.1}; asked once {old:.1}, by cubes {first:.1}, again {again:.1}");
    }
}

#[test]
fn a_check_on_a_part_with_a_bare_face_finds_what_it_finds_with_all_its_facets() {
    let base = PartCheckOptions::default();
    let opts = PartCheckOptions { clearance_limit: base.tolerance, ..base.clone() };
    let plate = box_solid(Vec3::new(0.0, 0.0, 0.0), Vec3::new(114.0, 113.0, 18.0)).unwrap();
    // 0.5 into the plate, so the two join along the boss's round.
    let boss = cylinder(Vec3::new(57.0, 56.0, 17.5), Vec3::Z, 20.0, 12.5).unwrap();
    let body = solidcraft_kernel::boolean(&plate, &boss, solidcraft_kernel::BoolOp::Union).unwrap().unwrap();
    let solid = || PartSolid::new(vec![body.clone()]).unwrap();
    let whole = crate::FacetSolid::from_part(solid(), opts.tolerance / 8.0, opts.tolerance).unwrap();
    let tool = flat(6.35);
    let moves = |t: &Toolpath, on: &dyn Obstacle| {
        let began = std::time::Instant::now();
        let r = check_part(t, &tool, Some(on), None, &opts).unwrap();
        (r.events.iter().map(|e| e.move_index).collect::<Vec<_>>(), r.cells_searched, began.elapsed())
    };
    for (into, degrees) in [(0.0, 90.0), (0.05, 6.0)] {
        let t = round_the_boss(18.0, into, degrees);
        let want = moves(&t, &whole);
        assert_eq!(want.0.is_empty(), into == 0.0, "{:?}", want.0);
        println!("{into} into the boss: all facets {} cells {:?}", want.1, want.2);
        for face in 0..body.face_count() {
            let part = crate::FacetSolid::with_bare_faces(solid(), opts.tolerance / 8.0, opts.tolerance, &[face]).unwrap();
            let got = moves(&t, &part);
            println!("  face {face} bare: {} cells {:?}", got.1, got.2);
            // Clear of it, each tool position is still cleared whole, not cell by cell.
            assert!(into > 0.0 || got.1 < 2_000, "face {face} bare: {} cells", got.1);
            assert_eq!(got.0, want.0, "{into} into the boss, face {face} bare");
        }
    }
}

#[test]
fn a_check_round_bosses_with_several_bare_spline_faces_finds_the_same() {
    use solidcraft_kernel::build::loft;
    use solidcraft_math::{Loop2, Plane, PlaneGeom};
    let base = PartCheckOptions::default();
    let opts = PartCheckOptions { clearance_limit: base.tolerance, ..base.clone() };
    // Three bosses, square at the foot and round at the top, on a plate: 12 spline sides.
    let mut body = box_solid(Vec3::new(0.0, 0.0, 0.0), Vec3::new(150.0, 60.0, 18.0)).unwrap();
    for x in [30.0, 75.0, 120.0] {
        let (a, b) = (Vec2::new(x - 15.0, 15.0), Vec2::new(x + 15.0, 45.0));
        let square = Loop2::polygon(&[a, Vec2::new(b.x, a.y), b, Vec2::new(a.x, b.y)]);
        let boss = loft(&[(Plane::XY.offset(17.5), square), (Plane::XY.offset(35.0), Loop2::circle(Vec2::new(x, 30.0), 9.0))]).unwrap();
        body = solidcraft_kernel::boolean(&body, &boss, solidcraft_kernel::BoolOp::Union).unwrap().unwrap();
    }
    let solid = || PartSolid::new(vec![body.clone()]).unwrap();
    let whole = crate::FacetSolid::from_part(solid(), opts.tolerance / 8.0, opts.tolerance).unwrap();
    let sides: Vec<usize> = (0..body.face_count())
        .filter(|&f| body.face_exact(f).is_some_and(|e| crate::bound::SurfaceBound::of(&e.surface, e.form.as_ref()).is_patches()))
        .collect();
    assert!(sides.len() >= 12, "{} spline faces of {}", sides.len(), body.face_count());
    let few: Vec<usize> = sides.iter().copied().take(body.face_count() / 2).collect();
    let began = std::time::Instant::now();
    let part = crate::FacetSolid::with_bare_faces(solid(), opts.tolerance / 8.0, opts.tolerance, &few).unwrap();
    println!("{} of {} faces bare, {} facets, made in {:?}", part.bare_faces(), body.face_count(), part.triangles(), began.elapsed());
    let tool = flat(6.35);
    // Past the bosses' fronts, `off` from their feet at y 15, at `z`; into one of them for 2.
    for (off, z, xs) in [
        (0.5, 20.0, [10.0, 75.0, 140.0]),
        (0.1, 18.0, [10.0, 75.0, 140.0]),
        (-3.0, 34.0, [10.0, 75.0, 140.0]),
        (-0.3, 18.0, [74.0, 75.0, 76.0]),
        // Into the middle one's slope for 0.3.
        (-3.3, 26.0, [72.0, 75.0, 78.0]),
        // Its tip's corner along the bosses' slopes, 0.004 off them.
        (-2.91, 26.0, [10.0, 75.0, 140.0]),
    ] {
        let y = 15.0 - 6.35 / 2.0 - off;
        let at = |x: f64, y: f64| [x, y, z];
        let cut = |to: [f64; 3]| Move { role: solidcraft_cam_model::MoveRole::Auto, kind: MoveKind::Linear, to, axis: [0.0, 0.0, 1.0], feed: 1000.0 };
        let t = Toolpath { moves: vec![Move { kind: MoveKind::Rapid, ..cut(at(xs[0], y)) }, cut(at(xs[1], y)), cut(at(xs[2], y))], ..wall_pass(0.0) };
        let run = |on: &dyn Obstacle| {
            let began = std::time::Instant::now();
            let r = check_part(&t, &tool, Some(on), None, &opts).unwrap();
            (r.events.iter().map(|e| e.move_index).collect::<Vec<_>>(), r.cells_searched, began.elapsed())
        };
        let (want, got) = (run(&whole), run(&part));
        println!("{off} off the bosses at {z}: all facets {} cells {:?}, bare {} cells {:?}, hits {:?}", want.1, want.2, got.1, got.2, want.0);
        assert_eq!(got.0, want.0, "{off} off at {z}");
        // Clear along a bare slope, a tool position takes few looks: a die block with 108 bare
        // faces (SurfCAM row 39, 2026-12-23) was still being checked after an hour and a half.
        // (Each of the 64 pieces the check is cut in looks for its own stretches: 3,540 at most.)
        assert!(!want.0.is_empty() || got.1 < 5_000, "{off} off at {z}: {} cells", got.1);
    }
    // Points all through the middle boss and about it, alone and together: never above the true
    // distance, a gouge as deep as the exact part says, and on the side it says.
    let exact = solid();
    let slack = part.slack();
    let points: Vec<Vec3> = (0..700)
        .map(|i| {
            let share = |of: f64| (f64::from(i) * of).fract();
            Vec3::new(58.0 + 34.0 * share(0.618_033_988_7), 13.0 + 34.0 * share(0.754_877_666_2), 14.0 + 22.0 * share(0.569_840_291))
        })
        .collect();
    let together = part.signed_distances(&points).unwrap();
    let want = exact.signed_distances(&points).unwrap();
    let all: Vec<usize> = (0..body.face_count()).collect();
    // The exact part's own answer outside is a bound: the kernel's distance is held to there.
    let off = exact.member_distances(0, &all, &points);
    let mut inside = 0;
    for (((&p, got), want), off) in points.iter().zip(together).zip(want).zip(off) {
        let want = if want > 0.0 { off.unwrap() } else { want };
        assert_eq!(got.to_bits(), part.signed_distance(p).unwrap().to_bits(), "{p:?}");
        assert!(got <= want.max(-opts.tolerance) + slack, "{p:?}: {got} above {want}");
        if want < -opts.tolerance - slack {
            inside += 1;
            assert!((got - want).abs() <= slack + 1e-3, "{p:?}: {got} for {want}");
        } else if want > slack {
            assert!(got >= -opts.tolerance, "{p:?}: {got} for {want}");
        }
    }
    assert!((200..600).contains(&inside), "{inside}");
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
        stock: solidcraft_cam_model::Stock::Body { body: "blank".into(), also: Vec::new(), tenon: None },
        stock_rule: None,
        fixture_bodies: Vec::new(),
        zero_from: None,
        made_by: None,
        offset_place: None,
        run_on: Vec::new(),
        run_order: Default::default(),
        workholding: Vec::new(),
        fixture_links: Vec::new(),
        stock_piece: None,
        stock_typed: None,
        copy_of: None,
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

/// No column of a body stock loses material, and none stands proud of the body by more than the
/// facets' slack: beside a curved seam, on part of a cylinder, tilted, and turned over exactly
/// and a hair off it. Each column is held to a plain walk up the exact body.
#[test]
fn no_column_of_a_body_stock_loses_material() {
    use solidcraft_cam_sim::{DexelStock, ObstacleError};
    use solidcraft_math::prelude::*;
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

/// A block whose top is a fan of triangles about one point, `crowd` of them needles: their short
/// sides, on the top's edge, get shorter by three times each down to a few millionths of a
/// millimetre, as the mesher leaves them where a face's edges only just meet.
fn block_with_needles(crowd: i32) -> Vec<solidcraft_kernel::Body> {
    let (x, y, z) = (20.0, 10.0, 5.0);
    let mut points = [(0.0, 0.0), (x, 0.0), (x, y), (0.0, y)].map(|(x, y)| Vec3::new(x, y, 0.0)).to_vec();
    points.extend([(0.0, 0.0), (x, 0.0), (x, y), (0.0, y)].map(|(x, y)| Vec3::new(x, y, z)));
    points.push(Vec3::new(8.0, 1.6e-4, z));
    points.extend((0..crowd).map(|k| Vec3::new(8.0 + 3e-5 * 3f64.powi(-k), 0.0, z)));
    // The front top edge from the left corner to the right one, by the crowded points.
    let last = 8 + u32::try_from(crowd).unwrap();
    let front: Vec<u32> = [4].into_iter().chain((9..=last).rev()).chain([5]).collect();
    let mut facets =
        vec![[0, 2, 1], [0, 3, 2], [1, 2, 6], [1, 6, 5], [2, 3, 7], [2, 7, 6], [3, 0, 4], [3, 4, 7], [0, 1, 5], [8, 5, 6], [8, 6, 7], [8, 7, 4]];
    for e in front.windows(2) {
        facets.extend([[8, e[0], e[1]], [0, e[1], e[0]]]);
    }
    vec![solidcraft_kernel::mesh_body(&points, &facets).unwrap()]
}

/// A face with triangles too small to have an area by a fixed measure, though each has one for its
/// size, is read like any other. It used to be given up as flat, so a stock body with one such face
/// was asked point by point, and Generate and Post never finished.
#[test]
fn a_stock_body_with_needles_a_millionth_wide_is_read_on_its_facets() {
    let read = |crowd| crate::FacetSolid::for_stock(PartSolid::for_stock(block_with_needles(crowd)).unwrap(), 0.01).map_err(|(_, why)| why).unwrap();
    let (needles, plain) = (read(5), read(0));
    assert_eq!(needles.triangles(), plain.triangles() + 10, "every one kept");
    for k in 0..2000 {
        let f = |n: f64| (f64::from(k) * n).fract();
        // Every other one close about the needles.
        let near = if k % 2 == 0 { 1.0 } else { 1e-4 };
        let off = Vec3::new(f(0.618_034) - 0.5, f(0.754_878) - 0.5, f(0.569_840) - 0.5) * (30.0 * near);
        let p = Vec3::new(8.0, 0.0, 5.0) + off;
        let (a, b) = (needles.signed_distance(p).unwrap(), plain.signed_distance(p).unwrap());
        assert!((a - b).abs() < 1e-9, "{p:?}: {a} not {b}");
    }
}

/// A body with a face the mesher leaves out is checked as a part with that face bare, but never
/// read as stock off its facets: a stock does not ask the exact part, and without it the value
/// beside a bare face stands too low.
#[test]
fn a_body_with_a_bare_face_is_never_read_as_stock_off_its_facets() {
    for (name, body) in parts_of_every_face() {
        let solid = || PartSolid::new(vec![body.clone()]).unwrap();
        assert!(crate::FacetSolid::stock_with_bare_faces(solid(), 0.01, &[]).is_ok(), "{name}");
        for face in 0..body.face_count() {
            let part = crate::FacetSolid::with_bare_faces(solid(), 0.01, 0.01, &[face]).unwrap();
            assert_eq!((part.bare_faces(), part.over()), (1, None));
            let why = crate::FacetSolid::stock_with_bare_faces(solid(), 0.01, &[face]).map(|s| s.bare_faces());
            assert!(why.as_ref().is_err_and(|w| w.starts_with("1 face(s)")), "{name} face {face}: {why:?}");
        }
    }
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
    let (d, most, over) = (facets.signed_distance(middle).unwrap(), facets.most_at(middle), facets.over().unwrap());
    assert!(d <= r + 1e-9 && d >= r - over, "{d}");
    assert!(most >= r - 1e-9 && most <= r + over, "{most}");
    // The kernel's own bound measures to the whole plane of the top, which runs on over the hole.
    assert!(facets.exact().signed_distance(middle).unwrap() < r / 2.0);
}

/// `body` with `loosen` run on its record: a file whose own figures are off.
fn with_record(body: &solidcraft_kernel::Body, loosen: impl FnOnce(&mut solidcraft_kernel::api::record::brep::Brep)) -> solidcraft_kernel::Body {
    let mut record = body.record().clone();
    loosen(&mut record);
    solidcraft_kernel::Body::from_record(record).unwrap()
}

/// Holds both readings of `body`'s facets (a stock's and a part check's) against the true signed
/// distance `truth`, on a grid `step` apart round each of `about`: never above it, but where a
/// gouge is sure. The check asks the exact part near the gate, which counts a point within a
/// corner's own tolerance of it as on the part, so the check is held to that. The faces `bare` get
/// no facets (the check alone then: a stock is never read beside one). Gives how far above it a
/// slack that knew only the body's own tolerance would have come.
fn never_above(body: &solidcraft_kernel::Body, bare: &[usize], truth: impl Fn(Vec3) -> f64, about: &[Vec3], step: f64) -> f64 {
    let (chord, gate) = (0.00125, 0.01);
    let part = || PartSolid::new(vec![body.clone()]).unwrap();
    let stock = bare.is_empty().then(|| crate::FacetSolid::for_stock(part(), chord).unwrap());
    let check = crate::FacetSolid::with_bare_faces(part(), chord, gate, bare).unwrap();
    assert!(check.loose_facets() > 0 && check.bare_faces() == bare.len());
    let exact = part();
    let tight = 2.0 * (chord + body.tolerance());
    let mut over = f64::NEG_INFINITY;
    for &c in about {
        for i in 0..11 * 11 * 11 {
            let at = |n: i32| f64::from(i / n % 11 - 5) * step;
            let p = c + Vec3::new(at(1), at(11), at(121));
            let want = truth(p);
            if let Some(stock) = &stock {
                let got = stock.signed_distance(p).unwrap();
                assert!(got <= want + 1e-9, "stock at {p:?}: {got} above the true {want}");
                assert!(got >= want - stock.proud() - 1e-9, "stock at {p:?}: {got} further below {want} than it says");
            }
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
    let over = never_above(&block, &[], to_box, &about, 0.02);
    assert!(over > 0.01, "the body's own tolerance alone was enough: {over}");
    // Nor beside a face with no facets, at the corner or away from it, whichever face it is.
    for bare in 0..6 {
        never_above(&block, &[bare], to_box, &[hi], 0.04);
    }
    // The faces that do not run to it are measured as closely as ever.
    let part = crate::FacetSolid::from_part(PartSolid::new(vec![block.clone()]).unwrap(), 0.00125, 0.01).unwrap();
    let below = part.signed_distance(Vec3::new(20.0, 15.0, -1.0)).unwrap();
    assert!((1.0 - 0.003..=1.0).contains(&below), "{below}");
    let (most, over) = (part.most_at(Vec3::new(20.0, 15.0, -1.0)), part.over().unwrap());
    assert!((1.0..=1.0 + over).contains(&most) && over < 0.006, "{most}, over by {over}");
    let beside = part.most_at(Vec3::new(41.0, 31.0, 21.0)) - 3.0_f64.sqrt();
    assert!(beside > 0.1, "the corner's own allowance is not read beside it: {beside}");

    // One far looser (.87 mm, SurfCAM row 39) in a corner of the same faces' long facets: right by
    // it, and a part's length away the faces that run to it are measured closely again.
    let block = with_record(&box_solid(lo, hi).unwrap(), |r| {
        let v = r.vertices.iter_mut().find(|v| v.point == [40.0, 30.0, 20.0]).unwrap();
        v.point = [39.6, 29.6, 19.6];
        v.tolerance = 0.87;
    });
    never_above(&block, &[], to_box, &[hi, Vec3::new(30.0, 30.0, 20.0), Vec3::new(20.0, 15.0, 20.0)], 0.1);
    never_above(&block, &[5], to_box, &[hi], 0.2);
    let part = crate::FacetSolid::from_part(PartSolid::new(vec![block]).unwrap(), 0.00125, 0.01).unwrap();
    let above = part.signed_distance(Vec3::new(1.0, 1.0, 20.5)).unwrap();
    assert!((0.4..=0.5).contains(&above), "{above}");
    assert!(
        matches!(part.misses_cylinder(Vec3::new(4.0, 4.0, 20.5), Vec3::Z, 0.0, 30.0, 3.0), Some(Ok(true))),
        "a tool half a mm over it, far from the corner"
    );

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
    let over = never_above(&round, &[], to_round, &[Vec3::new(10.0, 0.0, 20.0), Vec3::new(-6.0, 8.0, 20.0)], 0.02);
    assert!(over > 0.01, "the body's own tolerance alone was enough: {over}");
    for bare in 0..3 {
        never_above(&round, &[bare], to_round, &[Vec3::new(-6.0, 8.0, 20.0)], 0.04);
    }
}

/// A block with a round cut out of its upright edge at X20 Y20: an arc ends at (20, 15), top and
/// bottom.
fn block_with_a_round_notch() -> solidcraft_kernel::Body {
    let block = box_solid(Vec3::ZERO, Vec3::new(20.0, 20.0, 20.0)).unwrap();
    let round = cylinder(Vec3::new(20.0, 20.0, -1.0), Vec3::Z, 5.0, 22.0).unwrap();
    solidcraft_kernel::boolean(&block, &round, solidcraft_kernel::BoolOp::Cut).unwrap().unwrap()
}

/// A curved edge at a corner of a loose tolerance may end that far from it, so a cylinder within it
/// of the corner is not said to miss the body, however well its edges' own lines are measured; one
/// further off still is. Where only straight edges meet, each is the line to the corner itself.
#[test]
fn a_cylinder_beside_a_loose_corner_is_not_said_to_miss_the_body() {
    let notched = block_with_a_round_notch();
    let loose = |at: [f64; 3]| {
        let body = with_record(&notched, |b| {
            let v = b.vertices.iter_mut().find(|v| v.point.iter().zip(at).all(|(x, a)| (x - a).abs() < 1e-9)).unwrap();
            v.tolerance = 0.5;
        });
        PartSolid::new(vec![body]).unwrap()
    };
    let plain = PartSolid::new(vec![notched.clone()]).unwrap();
    // Upright, off the corner's edge, over its top.
    let beside = |x: f64, y: f64| crate::whole::Cylinder::new(Vec3::new(x, y, 0.0), Vec3::new(0.0, 0.0, 1.0), 19.9, 21.0, 0.01);
    let arc = loose([20.0, 15.0, 20.0]);
    assert!(plain.member_misses_cylinder(0, &beside(20.1, 14.9)).is_ok());
    assert!(arc.member_misses_cylinder(0, &beside(20.1, 14.9)).is_err());
    assert!(arc.member_misses_cylinder(0, &beside(20.6, 14.4)).is_ok());
    let square = loose([0.0, 0.0, 20.0]);
    assert!(square.member_misses_cylinder(0, &beside(-0.1, -0.1)).is_ok());
    // One of its straight edges ends .3 mm short of the other two: the same gap an arc's end leaves.
    let apart = with_record(&notched, |b| {
        let v = b.vertices.iter().position(|v| v.point.iter().zip([0.0, 0.0, 20.0]).all(|(x, a)| (x - a).abs() < 1e-9)).unwrap();
        b.vertices[v].tolerance = 0.5;
        let e = b.edges.iter_mut().find(|e| e.vertices.contains(&(v as u32))).unwrap();
        let first = e.vertices[0] as usize == v;
        let solidcraft_kernel::api::record::brep::Curve::Line { start, end } = &mut e.curve else { panic!("a straight edge") };
        let (at, from) = if first { (start, *end) } else { (end, *start) };
        let long = (0..3).map(|i| (at[i] - from[i]) * (at[i] - from[i])).sum::<f64>().sqrt();
        for i in 0..3 {
            at[i] += (from[i] - at[i]) * 0.3 / long;
        }
    });
    let apart = PartSolid::new(vec![apart]).unwrap();
    assert!(apart.member_misses_cylinder(0, &beside(-0.1, -0.1)).is_err());
    assert!(apart.member_misses_cylinder(0, &beside(-0.6, -0.6)).is_ok());
}

/// The faces may go on past their edges' ends at a loose corner, and out of the boxes the kernel gives
/// them, so a ray past one stops short of it; one further off, or past a corner stated tight, runs on.
#[test]
fn a_ray_past_a_loose_corner_stops_short_of_it() {
    let notched = block_with_a_round_notch();
    let loose = with_record(&notched, |b| {
        let v = b.vertices.iter_mut().find(|v| v.point.iter().zip([20.0, 15.0, 20.0]).all(|(x, a)| (x - a).abs() < 1e-9)).unwrap();
        v.tolerance = 0.5;
    });
    let (plain, loose) = (PartSolid::new(vec![notched]).unwrap(), PartSolid::new(vec![loose]).unwrap());
    let down = Vec3::new(0.0, 0.0, -1.0);
    let along = |part: &PartSolid, p: Vec3| part.clear_along(&[p], down, 0.0, 0.001).unwrap()[0];
    // Down beside the corner, .3 off the wall x = 20: past the end of the notch's arc.
    let beside = Vec3::new(20.3, 14.9, 30.0);
    assert_eq!(along(&plain, beside), f64::INFINITY);
    let l = along(&loose, beside);
    assert!((9.0..=9.5).contains(&l), "{l}");
    assert_eq!(along(&loose, Vec3::new(20.9, 14.9, 30.0)), f64::INFINITY);
    // The same from a body whose edges could not be measured; nothing is clear when its corners cannot
    // be placed either.
    let mut unwalked = loose;
    let m = &mut unwalked.members[0];
    m.seams = None;
    m.corners = crate::loose_corners(&m.body, m.tolerance);
    assert_eq!(along(&unwalked, beside), l);
    unwalked.members[0].corners = None;
    assert_eq!(along(&unwalked, beside), 0.0);
}

/// A point on a facet allowed to stand further off than the rest is not surely off the part, though
/// it is further from the mesh than the body's own slack.
#[test]
fn a_tool_beside_a_loose_corner_is_not_cleared_whole_off_the_facets() {
    let block = block_with_a_round_notch();
    let loose = with_record(&block, |b| {
        for v in &mut b.vertices {
            v.tolerance = 0.5;
        }
    });
    let read =
        |b: &solidcraft_kernel::Body| crate::FacetSolid::from_part(PartSolid::new(vec![b.clone()]).unwrap(), 0.00125, 0.01).map_err(|e| e.1).unwrap();
    let up = Vec3::new(0.0, 0.0, 1.0);
    let missed =
        |f: &crate::FacetSolid, gap: f64| f.misses_cylinder(Vec3::new(20.0 + gap, 15.0 - gap, 0.0), up, 19.0, 25.0, 0.05).and_then(Result::ok);
    assert_eq!(missed(&read(&block), 0.2), Some(true));
    assert_ne!(missed(&read(&loose), 0.2), Some(true));
    assert_eq!(missed(&read(&loose), 2.0), Some(true));
}

#[test]
fn a_cylinder_beside_or_in_a_loose_corner_is_never_said_to_miss_it() {
    // The corners at both ends of the block's upright edge stated loose and moved `by` in each way:
    // its facets stand short of the true edge seen from above, across the corner of the
    // cylinder's own box.
    let (lo, hi) = (Vec3::ZERO, Vec3::new(40.0, 30.0, 20.0));
    for (by, stated) in [(0.05, 0.1), (0.28, 0.5), (0.5, 0.87)] {
        let block = with_record(&box_solid(lo, hi).unwrap(), |r| {
            for v in r.vertices.iter_mut().filter(|v| v.point[0] == 40.0 && v.point[1] == 30.0) {
                v.point = [40.0 - by, 30.0 - by, v.point[2]];
                v.tolerance = stated;
            }
        });
        let part = crate::FacetSolid::from_part(PartSolid::new(vec![block]).unwrap(), 0.00125, 0.01).unwrap();
        assert!(part.loose_facets() > 0);
        let missed = |base: Vec3, h: f64, r: f64| matches!(part.misses_cylinder(base, Vec3::Z, 0.0, h, r), Some(Ok(true)));
        for degrees in 0..=90 {
            let (sn, c) = f64::from(degrees).to_radians().sin_cos();
            for out in [0.5, 3.0, 25.0] {
                // The axis `out` from the true corner: a hair further round reaches it, whether it
                // stands beside the whole edge, its middle or only its top.
                let at = Vec3::new(40.0 + out * c, 30.0 + out * sn, 0.0);
                for (z, tall) in [(-5.0, 30.0), (2.0, 16.0), (19.96, 30.0)] {
                    assert!(!missed(at + Vec3::Z * z, tall, out + 0.001), "{stated} loose, {degrees} degrees, {out} out, from Z{z}");
                    let clear = out - 3.0 * stated;
                    assert!(
                        clear <= 0.0 || missed(at + Vec3::Z * z, tall, clear),
                        "{stated} loose, {degrees} degrees, {out} out, from Z{z}: not cleared"
                    );
                }
            }
        }
        // One thinner than the corner is loose, all of it in the true corner but out of the facets.
        for i in 0..1000 {
            let at = |n: i32| (0.06 + 0.2 * f64::from(i / n % 10)) * by;
            let base = hi - Vec3::new(at(1), at(10), at(100));
            assert!(!missed(base, 0.001, 0.001), "{stated} loose, in the corner at {base:?}");
        }
    }
}

#[test]
fn beside_one_plain_face_the_distance_is_the_kernels_own_to_a_hair() {
    use solidcraft_kernel::BoolOp::Cut;
    let block = box_solid(Vec3::ZERO, Vec3::new(40.0, 30.0, 20.0)).unwrap();
    let cut = |b: &solidcraft_kernel::Body, c: &solidcraft_kernel::Body| solidcraft_kernel::boolean(b, c, Cut).unwrap().unwrap();
    let holed = cut(&block, &cylinder(Vec3::new(15.0, 15.0, -5.0), Vec3::Z, 4.0, 40.0).unwrap());
    let mut parts = parts_of_every_face();
    // A hole with a chamfered mouth (a cone), and floors a hair apart: a step only 0.03 high.
    parts.push(("chamfered hole", solidcraft_kernel::chamfer(&holed, &[Vec3::new(19.0, 15.0, 20.0)], 0.75).unwrap()));
    parts.push(("low step", cut(&block, &box_solid(Vec3::new(20.0, -5.0, 19.97), Vec3::new(50.0, 40.0, 30.0)).unwrap())));
    let mut dice = Dice(11);
    for (name, body) in parts {
        let loose = through_step(&body, "0.01");
        let facets = crate::FacetSolid::from_part(PartSolid::new(vec![loose]).unwrap(), 0.00125, 0.01).unwrap();
        // Points a little off facets of the body all round, either side, within and past the
        // band the facets leave open; some on the facets' corners, so near edges too.
        let mesh = body.mesh(&solidcraft_kernel::MeshTolerance::chord(0.02)).unwrap();
        let (mut said, mut inside, n) = (0, 0, 160);
        for _ in 0..n {
            let t = mesh.triangles[(dice.next() * mesh.triangles.len() as f64) as usize];
            let c = t.map(|i| mesh.positions[i as usize]);
            let (mut a, mut b) = (dice.next(), dice.next());
            if a + b > 1.0 {
                (a, b) = (1.0 - a, 1.0 - b);
            }
            if dice.next() < 0.2 {
                b *= 1e-3;
            }
            let at = c[0] + (c[1] - c[0]) * a + (c[2] - c[0]) * b;
            let p = Vec3::new(at.x, at.y, at.z) + dice.unit() * dice.between(0.0, 0.05);
            let Some(d) = facets.by_one_face(p) else { continue };
            let want = exact_signed(&body, p);
            assert!((d - want).abs() < 2e-5, "{name} {p:?}: {d}, the kernel says {want}");
            said += 1;
            inside += usize::from(d < 0.0);
        }
        eprintln!("{name}: {said} of {n} said, {inside} of them inside");
        if name != "loft" {
            assert!(said > n / 4 && inside > said / 5, "{name}: {said} said, {inside} inside");
        }
    }
}

#[test]
fn a_floor_cut_a_hair_past_the_tolerance_is_found_without_a_long_search() {
    // Comparison part 10's bores: a bottom typed 0.0109 mm past the floor, 237 s of a Post.
    let base = PartCheckOptions::default();
    let opts = PartCheckOptions { clearance_limit: base.tolerance, ..base.clone() };
    let (top, floor) = (19.05, 9.05);
    let plate = box_solid(Vec3::ZERO, Vec3::new(76.2, 50.8, top)).unwrap();
    let pocket = cylinder(Vec3::new(38.1, 25.4, floor), Vec3::Z, 15.0, 40.0).unwrap();
    let body = solidcraft_kernel::boolean(&plate, &pocket, solidcraft_kernel::BoolOp::Cut).unwrap().unwrap();
    // And with holes in the floor under the tool, whose edges are near much of its flat.
    let mut holed = body.clone();
    for k in 0..6 {
        let (s, c) = (std::f64::consts::TAU * f64::from(k) / 6.0).sin_cos();
        let hole = cylinder(Vec3::new(38.1 + 8.0 * c, 25.4 + 8.0 * s, -1.0), Vec3::Z, 2.0, 40.0).unwrap();
        holed = solidcraft_kernel::boolean(&holed, &hole, solidcraft_kernel::BoolOp::Cut).unwrap().unwrap();
    }
    let facets = |body: &solidcraft_kernel::Body| {
        let part = PartSolid::new(vec![through_step(body, "0.01")]).unwrap();
        crate::FacetSolid::from_part(part, opts.tolerance / 8.0, opts.tolerance).unwrap()
    };
    let (plain, holed_facets) = (facets(&body), facets(&holed));
    a_flats_bound_holds(&holed, &holed_facets, floor);
    let bull = Tool { kind: ToolKind::BullNoseEndMill, corner_radius: 0.8, ..flat(6.35) };
    let run = |facets: &crate::FacetSolid, tool: &Tool, down: f64| {
        let m = |kind: MoveKind, to: [f64; 3]| Move { role: solidcraft_cam_model::MoveRole::Auto, kind, to, axis: [0.0, 0.0, 1.0], feed: 1000.0 };
        let z = floor - down;
        let moves = vec![m(MoveKind::Rapid, [33.1, 25.4, top + 5.0]), m(MoveKind::Linear, [33.1, 25.4, z]), m(MoveKind::Linear, [43.1, 25.4, z])];
        let began = std::time::Instant::now();
        let r = check_part(&Toolpath { moves, ..wall_pass(0.0) }, tool, Some(facets), None, &opts).unwrap();
        let (corner, took) = (tool.corner_radius, began.elapsed().as_secs_f64());
        eprintln!("{down}, corner {corner}: {} cells, {} events, {took:.2} s", r.cells_searched, r.events.len());
        r
    };
    // Asked of the kernel, the first took 2.76 M cells and 90 s, the second 10.8 s.
    // A corner radius was searched all the way up its curve, 25 times the cells of a square corner.
    for (name, facets, tool, most) in [
        ("plain", &plain, flat(6.35), 200_000),
        ("holed", &holed_facets, flat(6.35), 200_000),
        ("plain, corner radius", &plain, bull.clone(), 20_000),
        ("holed, corner radius", &holed_facets, bull, 200_000),
    ] {
        let r = run(facets, &tool, 0.009);
        assert!(r.events.is_empty() && r.cells_searched < most, "{name}: {} cells, {:?}", r.cells_searched, r.events);
        let r = run(facets, &tool, 0.0109);
        let depth = r.events.iter().map(|e| e.depth).fold(0.0, f64::max);
        assert!((depth - 0.0109).abs() < 1e-4 && r.cells_searched < most, "{name}: {depth}, {} cells: {:?}", r.cells_searched, r.events);
    }
}

/// Once a move is known to gouge, only deeper is looked for: the depth told of it is still its
/// deepest, wherever along it that is, on a floor, a wall, a slope and the shank alike.
#[test]
fn a_long_gouge_is_told_as_deep_as_its_deepest_pose() {
    let base = PartCheckOptions::default();
    let opts = PartCheckOptions { clearance_limit: base.tolerance, ..base.clone() };
    let union = |a: &solidcraft_kernel::Body, b: &solidcraft_kernel::Body| {
        solidcraft_kernel::boolean(a, b, solidcraft_kernel::BoolOp::Union).unwrap().unwrap()
    };
    let mut body = box_solid(Vec3::ZERO, Vec3::new(120.0, 60.0, 10.0)).unwrap();
    for x in [20.0, 45.0, 70.0, 95.0] {
        let hole = cylinder(Vec3::new(x, 20.0, -1.0), Vec3::Z, 4.0, 40.0).unwrap();
        body = solidcraft_kernel::boolean(&body, &hole, solidcraft_kernel::BoolOp::Cut).unwrap().unwrap();
    }
    // A wall 30 high along the far side, and a round bar half sunk in the floor.
    let body = union(&body, &box_solid(Vec3::new(0.0, 45.0, 5.0), Vec3::new(120.0, 60.0, 40.0)).unwrap());
    let body = union(&body, &cylinder(Vec3::new(-0.5, 32.0, 10.0), Vec3::X, 3.0, 121.0).unwrap());
    let part = PartSolid::new(vec![through_step(&body, "0.01")]).unwrap();
    let facets = crate::FacetSolid::from_part(part, opts.tolerance / 8.0, opts.tolerance).unwrap();
    let bull = Tool { kind: ToolKind::BullNoseEndMill, corner_radius: 0.8, ..flat(6.0) };
    let ball = Tool { kind: ToolKind::BallEndMill, corner_radius: 3.0, ..flat(6.0) };
    let m = |kind: MoveKind, to: [f64; 3]| Move { role: solidcraft_cam_model::MoveRole::Auto, kind, to, axis: [0.0, 0.0, 1.0], feed: 1000.0 };
    let depth =
        |r: &solidcraft_cam_sim::PartReport, from: usize| r.events.iter().filter(|e| e.move_index >= from).map(|e| e.depth).fold(0.0, f64::max);
    for (name, tool, a, b) in [
        ("a floor, level", flat(6.0), [10.0, 20.0, 9.98], [110.0, 20.0, 9.98]),
        ("a floor, deeper and deeper", bull.clone(), [10.0, 20.0, 9.985], [110.0, 20.0, 9.8]),
        ("a floor, less and less", bull.clone(), [10.0, 20.0, 9.8], [110.0, 20.0, 9.985]),
        ("a wall", bull.clone(), [10.0, 42.02, 12.0], [110.0, 42.3, 12.0]),
        ("over the bar", ball.clone(), [10.0, 27.0, 11.0], [110.0, 38.0, 11.0]),
        ("along the bar's side", bull, [10.0, 26.4, 10.5], [110.0, 26.7, 10.4]),
    ] {
        let began = std::time::Instant::now();
        let run = |moves: Vec<Move>| check_part(&Toolpath { moves, ..wall_pass(0.0) }, &tool, Some(&facets), None, &opts).unwrap();
        // Off to the side and down clear of the part, then into it: the one long move alone counts.
        let start = |to: [f64; 3]| vec![m(MoveKind::Rapid, [to[0], to[1], 80.0]), m(MoveKind::Linear, to)];
        let mut whole = start(a);
        whole.push(m(MoveKind::Linear, b));
        let whole = run(whole);
        let took = began.elapsed().as_secs_f64();
        // The same path in 40 moves, each measured for itself.
        let mut parts = start(a);
        parts.extend((1..=40).map(|i| {
            let t = f64::from(i) / 40.0;
            m(MoveKind::Linear, [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t])
        }));
        let parts = run(parts);
        let (one, each) = (depth(&whole, 2), depth(&parts, 2));
        eprintln!("{name}: {one:.5} deep in one move, {each:.5} in 40; {} cells against {}, {took:.2} s", whole.cells_searched, parts.cells_searched);
        assert!(each > 0.015, "{name}: no gouge to look at, {each}");
        // Poses fall elsewhere on the shorter moves: a ramp's depth moves by a pose's share of it.
        let most = if a[2] == b[2] && a[1] == b[1] { 1e-6 } else { 0.0035 };
        assert!((one - each).abs() < most, "{name}: {one} in one move, {each} in 40");
        assert!(whole.cells_searched < parts.cells_searched, "{name}: {} against {}", whole.cells_searched, parts.cells_searched);
    }
}

/// A box low over a flat is only as deep as it goes in past it while no other face is near: beside
/// a thin web's other side, the roof of a narrow slot, a round bar hung just over a slot's floor and
/// the edge a floor ends at, it still holds.
#[test]
fn a_flats_bound_holds_by_a_web_a_slot_and_an_edge() {
    let cut = |body, lo, hi| solidcraft_kernel::boolean(&body, &box_solid(lo, hi).unwrap(), solidcraft_kernel::BoolOp::Cut).unwrap().unwrap();
    let block = box_solid(Vec3::ZERO, Vec3::new(60.0, 40.0, 10.0)).unwrap();
    // A web 0.3 thick under a pocket, a slot 0.3 high, and one with a bar 0.02 off its floor.
    let body = cut(block, Vec3::new(5.0, 5.0, 0.3), Vec3::new(25.0, 35.0, 11.0));
    let body = cut(body, Vec3::new(35.0, -1.0, 6.0), Vec3::new(61.0, 41.0, 6.3));
    let body = cut(body, Vec3::new(35.0, -1.0, 2.0), Vec3::new(61.0, 41.0, 3.0));
    let bar = cylinder(Vec3::new(45.0, 0.0, 3.52), Vec3::Y, 1.5, 40.0).unwrap();
    let body = solidcraft_kernel::boolean(&body, &bar, solidcraft_kernel::BoolOp::Union).unwrap().unwrap();
    let part = PartSolid::new(vec![through_step(&body, "0.01")]).unwrap();
    let facets = crate::FacetSolid::from_part(part, 0.01 / 8.0, 0.01).unwrap();
    let mut dice = Dice(11);
    for (name, lo, hi, tall) in [
        ("over the web", Vec3::new(10.0, 10.0, 0.2), Vec3::new(20.0, 30.0, 0.8), 0.5),
        ("in the slot", Vec3::new(40.0, 5.0, 5.9), Vec3::new(55.0, 35.0, 6.4), 0.5),
        ("under the bar", Vec3::new(44.0, 5.0, 2.0), Vec3::new(46.0, 35.0, 2.1), 0.1),
        ("over the block's edge", Vec3::new(28.0, -1.0, 9.8), Vec3::new(50.0, 1.0, 10.6), 0.5),
        ("over the block", Vec3::new(30.0, 5.0, 9.99), Vec3::new(55.0, 35.0, 10.6), 0.5),
    ] {
        let mut shallow = 0;
        for _ in 0..150 {
            let mid = Vec3::new(dice.between(lo.x, hi.x), dice.between(lo.y, hi.y), dice.between(lo.z, hi.z));
            let half = Vec3::new(dice.between(0.01, 1.0), dice.between(0.01, 1.0), dice.between(0.0, tall));
            let (low, _) = facets.box_bounds(mid - half, mid + half).unwrap().unwrap();
            shallow += usize::from(low > -0.1 && half.len() > 0.7);
            // The corners too: the deepest point of a box is often one.
            for n in 0..12 {
                let at = |d: &mut Dice, h: f64, bit: usize| if n < 8 { if n >> bit & 1 == 0 { h } else { -h } } else { d.between(-h, h) };
                let p = mid + Vec3::new(at(&mut dice, half.x, 0), at(&mut dice, half.y, 1), at(&mut dice, half.z, 2));
                let d = exact_signed(&body, p);
                assert!(d >= low - 2e-5, "{name}: {p:?} is at {d}, the box {mid:?} by {half:?} says {low}");
            }
        }
        eprintln!("{name}: {shallow} large boxes held shallow");
        assert!(name != "over the block" || shallow > 10, "{name}: only {shallow} large boxes held shallow");
    }
}

/// Boxes about a floor with holes in it: no point of one is deeper in the part than its bound
/// says, by the kernel's own distance.
fn a_flats_bound_holds(body: &solidcraft_kernel::Body, facets: &crate::FacetSolid, floor: f64) {
    let mut dice = Dice(7);
    let mut close = 0;
    for n in 0..800 {
        let mid = Vec3::new(dice.between(26.0, 50.0), dice.between(13.0, 37.0), floor + dice.between(-0.4, 0.1));
        // Every other one as tall as it is wide, as a corner radius's cells are.
        let tall = if n % 2 == 0 { 0.05 } else { 1.0 };
        let half = Vec3::new(dice.between(0.01, 2.0), dice.between(0.01, 2.0), dice.between(0.0, tall));
        let (low, _) = facets.box_bounds(mid - half, mid + half).unwrap().unwrap();
        close += usize::from(low > -0.5 && half.len() > 1.0 && half.z < 0.05);
        for _ in 0..6 {
            let at = |d: &mut Dice, h: f64| d.between(-h, h);
            let p = mid + Vec3::new(at(&mut dice, half.x), at(&mut dice, half.y), at(&mut dice, half.z));
            let d = exact_signed(body, p);
            assert!(d >= low - 2e-5, "{p:?} is at {d}, the box {mid:?} by {half:?} says {low}");
        }
    }
    assert!(close > 40, "only {close} large boxes bounded by the floor");
}

/// The gouge on move 1 of a toolpath from `from` to `to`, by facets and by the exact part of
/// the plate 40 x 40 x 25, each on one piece and on many.
fn gouges_going(from: [f64; 3], to: [f64; 3]) -> Vec<solidcraft_cam_sim::SimEvent> {
    let plate = || PartSolid::new(vec![box_solid(Vec3::ZERO, Vec3::new(40.0, 40.0, 25.0)).unwrap()]).unwrap();
    let mut t = wall_pass(0.0);
    let m = |kind, to, feed| Move { role: solidcraft_cam_model::MoveRole::Auto, kind, to, axis: [0.0, 0.0, 1.0], feed };
    t.moves = vec![m(MoveKind::Rapid, from, 0.0), m(MoveKind::Linear, to, 500.0)];
    let base = PartCheckOptions::default();
    let options = PartCheckOptions { clearance_limit: base.tolerance, ..base };
    let facets = crate::FacetSolid::from_part(plate(), 0.00125, 0.01).unwrap();
    let exact = plate();
    let mut out = Vec::new();
    for part in [&facets as &(dyn Obstacle + Sync), &exact] {
        let on_cores = solidcraft_cam_sim::check_part_on_cores(&t, &flat(6.35), Some(part), None, &options, &|| false).unwrap();
        let on_one = check_part(&t, &flat(6.35), Some(part as &dyn Obstacle), None, &options).unwrap();
        for r in [on_cores, on_one] {
            out.push(*r.events.iter().find(|e| e.move_index == 1 && e.kind == solidcraft_cam_sim::EventKind::Gouge).unwrap());
        }
    }
    out
}

/// A plunge .750 in through a plate stands .236 in from its nearest face, the one below; the depth
/// said is the .750 it went in (SurfCAM row 215: .750 in below a floor, said as .250 in deep).
#[test]
fn a_plunge_through_a_floor_reads_how_far_it_went_in() {
    for e in gouges_going([20.0, 20.0, 30.0], [20.0, 20.0, 25.0 - 19.05]) {
        assert!(e.went_in && (e.depth - 19.05).abs() < 0.012, "{e:?}");
    }
    // Sideways a tenth of the way down is still down, along the slant; more is not.
    let slant = |aside: f64| gouges_going([20.0, 20.0, 30.0], [20.0 + aside, 20.0, 10.0]);
    for e in slant(1.9) {
        assert!(e.went_in && (e.depth - 15.0 * (1.0 + 0.095_f64 * 0.095).sqrt()).abs() < 0.012, "{e:?}");
    }
    assert!(slant(2.1).iter().all(|e| !e.went_in && e.depth < 12.51));
}

/// A plunge a hair too deep is said no deeper than it is: the facets put the floor a little higher
/// than it stands, and that much was counted too (.0109 mm said as .0159, a 13.5 in flange).
#[test]
fn a_plunge_a_hair_too_deep_is_not_said_deeper() {
    for into in [0.0109, 0.013, 0.05] {
        for e in gouges_going([20.0, 20.0, 30.0], [20.0, 20.0, 25.0 - into]) {
            assert!((e.depth - into).abs() < 2e-4, "{into}: {e:?}");
        }
    }
}

/// A plunge whose side scrapes a wall is as deep as the scrape, however far down it goes; its
/// center is beside the part.
#[test]
fn a_plunge_that_scrapes_a_wall_reads_the_scrape() {
    for e in gouges_going([0.254 - 3.175, 20.0, 30.0], [0.254 - 3.175, 20.0, 5.0]) {
        // As deep as the search's resolution (.05 mm) lets it say, never more.
        assert!(!e.went_in && e.depth > 0.254 - 0.05 && e.depth < 0.255, "{e:?}");
    }
}

/// A move across the part's top .010 in too deep is that deep, not as long as the move.
#[test]
fn a_move_across_a_floor_too_deep_reads_the_depth_not_the_length() {
    for e in gouges_going([-10.0, 20.0, 25.0 - 0.254], [50.0, 20.0, 25.0 - 0.254]) {
        assert!(!e.went_in && (e.depth - 0.254).abs() < 0.011, "{e:?}");
    }
}

/// A stock body's facets hear the kernel's stop, in the mesher and in putting them together: they
/// are refused, never fewer facets than the body has.
#[test]
fn a_stop_ends_the_reading_of_a_stock_body() {
    let ball = solidcraft_kernel::build::sphere(Vec3::ZERO, 20.0).unwrap();
    let solid = || PartSolid::for_stock(vec![ball.clone()]).unwrap();
    let read = |solid: PartSolid| crate::FacetSolid::for_stock(solid, 0.01).map(|f| f.triangles()).map_err(|(_, why)| why);
    let stop = solidcraft_kernel::Stop::new();
    let whole = stop.within(|| read(solid())).unwrap();
    stop.stop();
    // Its mesh is kept from the first read, so this one is stopped where its facets are joined.
    let kept = solid();
    assert!(stop.within(|| read(kept)).is_err());
    assert_eq!(read(solid()).unwrap(), whole);
}

/// What keeps a whole tool from being cleared is said by its kind and size, for the log.
#[test]
fn a_tool_not_cleared_whole_says_what_it_is_beside() {
    let part = PartSolid::new(vec![box_solid(Vec3::ZERO, Vec3::new(40.0, 40.0, 25.0)).unwrap()]).unwrap();
    let tool = |x: f64| crate::whole::Cylinder::new(Vec3::new(x, 20.0, 0.0), Vec3::Z, 20.0, 60.0, 3.0);
    let why = |x: f64| part.member_misses_cylinder(0, &tool(x)).map_err(|why| part.unsaid_words(0, why));
    assert!(why(-3.1).is_ok(), "beside the wall");
    let words = why(-2.9).unwrap_err();
    assert!(words.starts_with("beside an edge 40.000 mm long, up to 0.0004 mm off its faces"), "{words}");
    let faces: Vec<String> = (0..6).map(|f| part.face_words(0, f)).collect();
    assert_eq!(faces.iter().filter(|w| *w == "a plane 40.000 x 40.000 x 0.000 mm").count(), 2, "{faces:?}");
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
            let turned = solidcraft_math::Rigid3::frame(Vec3::ZERO, Vec3::X, Vec3::new(0.0, a.cos(), a.sin())).unwrap();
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
    for (x, y) in [
        (Vec3::X, Vec3::Y),
        (Vec3::Y, Vec3::Z),
        (Vec3::new(0.5_f64.sqrt(), -(0.5_f64.sqrt()), 0.0), Vec3::new(1.0, 1.0, -2.0) * (1.0 / 6.0_f64.sqrt())),
    ] {
        let frame = solidcraft_math::Rigid3::frame(hi, x, y).unwrap();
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

/// A round flange with a hub standing on it, a small corner radius (0.5) where the hub meets the
/// floor, read from a STEP 0.01 loose: SurfCAM's row 18 a quarter of the size.
fn hub_on_a_flange() -> solidcraft_kernel::Body {
    through_step(&hub(), "0.01")
}

fn hub() -> solidcraft_kernel::Body {
    let round = |r: f64, z: f64, h: f64| cylinder(Vec3::new(0.0, 0.0, z), Vec3::Z, r, h).unwrap();
    let body = solidcraft_kernel::boolean(&round(45.0, 0.0, 22.0), &round(25.0, 20.0, 8.0), solidcraft_kernel::BoolOp::Union).unwrap().unwrap();
    solidcraft_kernel::fillet_radii(&body, &[(Vec3::new(25.0, 0.0, 22.0), 0.5)]).unwrap()
}

#[test]
fn a_sharp_cutter_in_a_corner_radius_is_found_as_deep_as_it_goes_and_quickly() {
    // SurfCAM's row 18: a .750 flat finishing round a hub whose model has a .020 corner radius cuts
    // .0082 into it. The check took three minutes over that one pass.
    let base = PartCheckOptions::default();
    let opts = PartCheckOptions { clearance_limit: base.tolerance, ..base.clone() };
    let part = PartSolid::new(vec![hub_on_a_flange()]).unwrap();
    let facets = crate::FacetSolid::from_part(part, opts.tolerance / 8.0, opts.tolerance).unwrap();
    let rho = 25.0 + 9.525;
    let m = |kind: MoveKind, to: [f64; 3]| Move { role: solidcraft_cam_model::MoveRole::Auto, kind, to, axis: [0.0, 0.0, 1.0], feed: 1000.0 };
    let arc = |ccw: bool, to: [f64; 3]| m(MoveKind::Arc { center: [0.0, 0.0, 22.0], normal: [0.0, 0.0, 1.0], ccw }, to);
    let moves = vec![m(MoveKind::Rapid, [rho, 0.0, 40.0]), m(MoveKind::Linear, [rho, 0.0, 22.0]), arc(true, [0.0, rho, 22.0])];
    let asked = crate::exact_asked().0;
    let t = std::time::Instant::now();
    let r = check_part(&Toolpath { moves, ..wall_pass(0.0) }, &flat(19.05), Some(&facets), None, &opts).unwrap();
    println!("{:?}, the exact part asked {} times, {} cells", t.elapsed(), crate::exact_asked().0 - asked, r.cells_searched);
    // The corner of the cutter is at the corner the radius rounds off: (√2 − 1) × 0.5 deep.
    let deep = 0.5 * (2.0_f64.sqrt() - 1.0);
    let hits: Vec<(usize, f64)> = r.events.iter().map(|e| (e.move_index, e.depth)).collect();
    println!("{hits:?}, {deep} deep");
    assert_eq!(hits.iter().map(|h| h.0).collect::<Vec<_>>(), [1, 2], "{:?}", r.events);
    assert!(hits.iter().all(|h| (h.1 - deep).abs() < 0.012), "{hits:?} not {deep}");
    // Why: the part's corner radius is bigger than the tool's.
    for (e, end) in r.events.iter().zip([[rho, 0.0, 22.0], [0.0, rho, 22.0]]) {
        let why = |corner: f64, depth: f64| facets.corner_radius_cut(Vec3::new(end[0], end[1], end[2]), Vec3::Z, 9.525, corner, depth);
        assert!(why(0.0, e.depth).is_some_and(|r| (r - 0.5).abs() < 1e-6), "{e:?}");
        // One that only just cuts into it, further off the wall.
        let off = Vec3::new(end[0], end[1], 0.0).normalized().unwrap() * 0.35 + Vec3::new(end[0], end[1], end[2]);
        let deep = (0.5_f64 * 0.5 + 0.15 * 0.15).sqrt() - 0.5;
        assert!(facets.corner_radius_cut(off, Vec3::Z, 9.525, 0.0, deep).is_some_and(|r| (r - 0.5).abs() < 1e-6), "{deep}");
        assert_eq!((why(0.0, e.depth + 0.1), why(0.6, e.depth)), (None, None), "another depth, and a tool with the bigger corner");
    }
}

#[test]
fn points_about_a_part_are_as_far_off_the_faces_beside_them_as_off_all_of_it() {
    let mut dice = Dice(18);
    let mut parts = parts_of_every_face();
    parts.push(("hub", hub_on_a_flange()));
    // A cone to its tip, and walls 0.03 and 0.0127 thick: the nearest face can be the one behind.
    parts.push(("cone", solidcraft_kernel::build::revolve_about_axis(Vec3::ZERO, Vec3::Z, &[[0.0, 0.0], [10.0, 0.0], [0.0, 12.0]]).remove(0)));
    for (name, thick) in [("thin wall", 0.03), ("thinner wall", 0.0127)] {
        let plate = box_solid(Vec3::ZERO, Vec3::new(20.0, 15.0, 10.0)).unwrap();
        let pocket = box_solid(Vec3::new(thick, 1.0, 1.0), Vec3::new(18.0, 14.0, 20.0)).unwrap();
        parts.push((name, solidcraft_kernel::boolean(&plate, &pocket, solidcraft_kernel::BoolOp::Cut).unwrap().unwrap()));
    }

    for (name, body) in parts {
        let part = PartSolid::new(vec![body.clone()]).unwrap();
        let facets = crate::FacetSolid::from_part(part, 0.00125, 0.01).unwrap();
        let faces: Vec<usize> = (0..body.face_count()).collect();
        let (lo, hi) = facets.bounds();
        let (mut asked, mut said) = (0, 0);
        for k in 0..400 {
            let mut p = Vec3::new(dice.between(lo.x, hi.x), dice.between(lo.y, hi.y), dice.between(lo.z, hi.z));
            // On the hub's part, half of them about its corner radius.
            if name == "hub" && k % 2 == 0 {
                let a = dice.between(0.0, std::f64::consts::TAU);
                p = Vec3::new(a.cos(), a.sin(), 0.0) * dice.between(24.7, 25.6) + Vec3::Z * dice.between(21.7, 22.6);
            }
            let near = body.closest_to_point(&faces, &[], [p.x, p.y, p.z]).unwrap().unwrap().to;
            let q = Vec3::new(near[0], near[1], near[2]);
            for p in [p, q + (p - q).normalized().unwrap_or(Vec3::Z) * dice.between(0.0, 0.3)] {
                let want = facets.exact().signed_distance(p).unwrap();
                asked += 1;
                if let Some(got) = facets.by_near_faces(p) {
                    said += 1;
                    // Within the body's tolerance of a face the kernel says it is on it, and faces in
                    // closed form that run into one another say it to a thousandth.
                    let deeper = want < 0.0 && got <= want + 1e-6 && got > want - 0.0011;
                    // Outside, both are bounds: no more than the distance itself.
                    let solved = || body.closest_to_point(&faces, &[], [p.x, p.y, p.z]).unwrap().unwrap().distance;
                    let bound = want > 0.0 && got > want - 0.0011 && got < solved() + 1e-6;
                    assert!((got - want).abs() < 1e-6 || deeper || bound || want == 0.0 && got.abs() < 0.011, "{name} {p:?}: {got} not {want}");
                }
                let by_one = facets.by_one_face(p);
                assert!(
                    by_one.is_none_or(|d| d >= 0.0 && want >= 0.0 || want == 0.0 && d > -0.011 || (d - want).abs() < 1e-6),
                    "{name} {p:?}: {by_one:?} not {want}"
                );
            }
        }
        println!("{name}: {said} of {asked} points by the faces beside them");
        assert!(2 * said > asked, "{name}: {said} of {asked}");
    }
}

/// A file can state a face the wrong way round. Which side a point is on comes from the closed-up
/// facets, so the depths about it are those of the part drawn right, or the whole part is asked.
#[test]
fn a_face_the_file_turns_round_moves_no_point_to_the_other_side() {
    let right = PartSolid::new(vec![hub_on_a_flange()]).unwrap();
    let mut dice = Dice(5);
    for face in ["TOROIDAL_SURFACE", "PLANE", "CYLINDRICAL_SURFACE"] {
        let turn = |text: String| {
            let of = |line: &str| line.split('=').next().map(|n| n.trim().to_string()).unwrap_or_default();
            let at = text.lines().filter(|l| l.contains(&format!("{face}("))).map(of).collect::<Vec<_>>();
            let mut turned = 0;
            let lines = text.lines().map(|l| {
                let its = l.contains("ADVANCED_FACE(") && at.iter().any(|n| [".T.", ".F."].iter().any(|way| l.contains(&format!("{n},{way})"))));
                if !its || turned > 0 {
                    return l.to_string();
                }
                turned += 1;
                if l.contains(",.T.)") { l.replace(",.T.)", ",.F.)") } else { l.replace(",.F.)", ",.T.)") }
            });
            let text = lines.collect::<Vec<_>>().join("\n");
            assert_eq!(turned, 1, "{face}");
            text
        };
        let part = PartSolid::new(vec![through_step_edited(&hub(), "0.01", turn)]).unwrap();
        let facets = crate::FacetSolid::from_part(part, 0.00125, 0.01);
        let facets = match facets {
            Ok(facets) => facets,
            Err(why) => {
                println!("{face}: no facets, so the exact part answers as before: {}", why.1);
                continue;
            }
        };
        let (mut said, asked) = (0, 600);
        for _ in 0..asked {
            let a = dice.between(0.0, std::f64::consts::TAU);
            let p = Vec3::new(a.cos(), a.sin(), 0.0) * dice.between(24.5, 25.8) + Vec3::Z * dice.between(21.5, 22.8);
            let want = right.signed_distance(p).unwrap();
            if let Some(got) = facets.by_near_faces(p) {
                said += 1;
                let same = if want < 0.0 { got <= want + 1e-6 && got > want - 0.0011 } else { got <= want + 0.011 && got > want - 0.0111 };
                assert!(same, "{face} {p:?}: {got} not {want}");
            }
        }
        println!("{face} turned: {said} of {asked} points by the faces beside them");
        assert!(said == asked || said == 0, "{face}: the facets are the part's, or the whole part is asked");
    }
}

/// A round on an outside edge, and a hole across the tool, are no inside corner radius.
#[test]
fn only_an_inside_corner_radius_is_why_the_tool_cuts_in() {
    let round = |r: f64, z: f64, h: f64| cylinder(Vec3::new(0.0, 0.0, z), Vec3::Z, r, h).unwrap();
    let post = solidcraft_kernel::fillet_radii(&round(25.0, 0.0, 22.0), &[(Vec3::new(25.0, 0.0, 22.0), 2.0)]).unwrap();
    let block = box_solid(Vec3::new(-20.0, -20.0, 0.0), Vec3::new(20.0, 20.0, 20.0)).unwrap();
    let across = cylinder(Vec3::new(-30.0, 0.0, 10.0), Vec3::X, 4.0, 60.0).unwrap();
    let drilled = solidcraft_kernel::boolean(&block, &across, solidcraft_kernel::BoolOp::Cut).unwrap().unwrap();
    for (name, body, at) in [("post", post, 24.0), ("drilled", drilled, 3.0)] {
        let part = PartSolid::new(vec![body]).unwrap();
        let t = std::time::Instant::now();
        for k in 0..60 {
            let tip = Vec3::new(at + 5.0 + 0.02 * f64::from(k), 0.0, if name == "post" { 21.0 } else { 8.0 });
            for depth in [0.05, 0.2, 0.6] {
                assert_eq!(part.corner_radius_cut(tip, Vec3::Z, 5.0, 0.0, depth), None, "{name} {tip:?} {depth}");
            }
        }
        println!("{name}: {:?} for 180 gouges", t.elapsed());
    }
}

/// Row 18's bore rough, look-alike: a 1.0 flat going round a 4.0 bore .012 off its wall, level by
/// level, past the chamfer at the bore's top.
fn bore_with_a_chamfer() -> solidcraft_kernel::Body {
    let round = |r: f64, z: f64, h: f64| cylinder(Vec3::new(0.0, 0.0, z), Vec3::Z, r, h).unwrap();
    let body = solidcraft_kernel::boolean(&round(90.0, 0.0, 30.0), &round(51.0, -5.0, 40.0), solidcraft_kernel::BoolOp::Cut).unwrap().unwrap();
    let body = solidcraft_kernel::chamfer(&body, &[Vec3::new(51.0, 0.0, 30.0)], 1.0).unwrap();
    through_step(&body, "0.01")
}

#[test]
fn a_tool_going_round_a_chamfered_bore_is_cleared_whole() {
    let base = PartCheckOptions::default();
    let opts = PartCheckOptions { clearance_limit: base.tolerance, ..base.clone() };
    let part = PartSolid::new(vec![bore_with_a_chamfer()]).unwrap();
    let facets = crate::FacetSolid::from_part(part, opts.tolerance / 8.0, opts.tolerance).unwrap();
    let rho = 51.0 - 0.3 - 12.7;
    let m = |kind: MoveKind, to: [f64; 3]| Move { role: solidcraft_cam_model::MoveRole::Auto, kind, to, axis: [0.0, 0.0, 1.0], feed: 1000.0 };
    let mut moves = vec![m(MoveKind::Rapid, [0.0, 0.0, 40.0]), m(MoveKind::Linear, [0.0, 0.0, 29.6])];
    for z in [29.6, 29.2, 28.8, 25.0] {
        let arc = |to: [f64; 3]| m(MoveKind::Arc { center: [0.0, 0.0, z], normal: [0.0, 0.0, 1.0], ccw: true }, to);
        let line = |x: f64| m(MoveKind::Linear, [x, 0.0, z]);
        moves.extend([line(0.0), line(rho), arc([-rho, 0.0, z]), arc([rho, 0.0, z]), line(0.0)]);
    }
    let tool = Tool { flute_length: 63.5, shoulder_length: 63.5, body_length: 70.0, overall_length: 100.0, ..flat(25.4) };
    crate::take_not_cleared();
    let t = std::time::Instant::now();
    let r = check_part(&Toolpath { moves, ..wall_pass(0.0) }, &tool, Some(&facets), None, &opts).unwrap();
    println!("{:?}, {} cells, {:?}", t.elapsed(), r.cells_searched, crate::take_not_cleared());
    assert!(r.events.is_empty(), "{:?}", r.events);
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

/// A block with a hole whose wall is a spline face, as files of free-form surfaces have them: the
/// round grows by `wobble` mm to its middle and leans over by `lean` mm.
fn block_with_a_spline_hole(wobble: f64, lean: f64) -> solidcraft_kernel::Body {
    use solidcraft_math::{Loop2, Plane, PlaneGeom};
    let hole = solidcraft_kernel::build::loft(&[
        (Plane::XY.offset(-1.0), Loop2::circle(Vec2::ZERO, 10.0)),
        (Plane::XY.offset(10.0), Loop2::circle(Vec2::new(lean, 0.0), 10.0 + wobble)),
        (Plane::XY.offset(21.0), Loop2::circle(Vec2::ZERO, 10.0 + lean)),
    ])
    .unwrap();
    let block = box_solid(Vec3::new(-30.0, -30.0, 0.0), Vec3::new(30.0, 30.0, 20.0)).unwrap();
    solidcraft_kernel::boolean(&block, &hole, solidcraft_kernel::BoolOp::Cut).unwrap().unwrap()
}

/// Every triangle a part is measured on stands no further off its face than the check allows for
/// there, on the kinds of faces files come with (Verify Vera, 2026-12-26: a false red, some faces
/// thought to be drawn off their shape).
#[test]
fn no_triangle_stands_further_off_its_face_than_is_allowed_for() {
    let mut parts = parts_of_every_face();
    parts.push(("spline hole", block_with_a_spline_hole(0.4, 1.5)));
    for (name, body) in parts {
        let looser = |by: f64| {
            with_record(&body, |r| {
                for v in r.vertices.iter_mut().step_by(3) {
                    v.tolerance = v.tolerance.max(by);
                }
            })
        };
        for (how, body) in [("made here", body.clone()), ("from a STEP", through_step(&body, "0.01")), ("a loose corner", looser(0.4))] {
            let facets = match crate::FacetSolid::from_part(PartSolid::new(vec![body]).unwrap(), 0.00125, 0.01) {
                Ok(f) => f,
                Err((_, why)) => panic!("{name} {how}: {why}"),
            };
            for (face, off, allowed) in facets.drawn_off(40, usize::MAX) {
                println!("{name} {how}: {} drawn {off:.5} off, {allowed:.5} allowed", facets.exact().face_words(0, face));
                assert!(off <= allowed, "{name} {how} face {face}: {off} of {allowed}");
            }
        }
    }
}

/// The count is in the log once for a part, with no size of it, and only where it is asked for.
#[test]
fn wrong_sides_are_counted_in_words_once_for_a_part() {
    let block = || PartSolid::new(vec![box_solid(Vec3::ZERO, Vec3::new(31.25, 17.5, 9.75)).unwrap()]).unwrap();
    let facets = crate::FacetSolid::from_part(block(), 0.00125, 0.01).map_err(|e| e.1).unwrap();
    let at = Vec3::new(3.0, 3.0, 9.0);
    assert!(!facets.words_at(at).unwrap().contains("wrong sides"), "not asked for");
    let first = facets.words(at, true);
    let counted = &first[first.find("wrong sides").unwrap()..];
    println!("{counted}");
    assert!(counted.contains("6 of its 6 faces; a plane away from its edges, 72 asked: the kernel metal in air 0/0/0, air in metal 0/0/0, nothing 0; the check"));
    assert!(counted.ends_with("the check's triangles stand further off than allowed on 0 of 6 faces"));
    assert!(!facets.words(at, true).contains("wrong sides"), "once");
    // A part with no triangles at all says which way it was told by too.
    let exact = PartSolid::new(vec![box_solid(Vec3::ZERO, Vec3::new(31.25, 17.5, 9.875)).unwrap()]).unwrap();
    assert_eq!(exact.words_at(at).unwrap(), "the exact part, which has no triangles to ask");
    assert!(exact.words(true).starts_with("the exact part, which has no triangles to ask; wrong sides"));
}

/// The points the log's count takes are on the side it says they are: on sound parts neither the
/// kernel nor the check is wrong on one, on every kind of face, away from its edges and beside them.
#[test]
fn points_taken_off_each_face_are_on_their_known_side() {
    let mut parts = parts_of_every_face();
    parts.push(("spline hole", block_with_a_spline_hole(0.4, 1.5)));
    for (name, body) in parts {
        for (how, body) in [("made here", body.clone()), ("from a STEP", through_step(&body, "0.01"))] {
            let facets = crate::FacetSolid::from_part(PartSolid::new(vec![body]).unwrap(), 0.00125, 0.01).map_err(|e| e.1).unwrap();
            let (faces, of, counts) = facets.exact().count_sides(0, &[], &|p| facets.signed_distance(p).ok()).unwrap();
            assert_eq!(faces, of);
            for beside in [false, true] {
                assert!(counts.iter().any(|((_, b), (k, _))| *b == beside && k.asked > 0), "{name} {how}: nothing asked, beside {beside}");
            }
            // A check that has every side wrong is counted so, both ways.
            let (.., turned) = facets.exact().count_sides(0, &[], &|p| facets.signed_distance(p).ok().map(|d| -d)).unwrap();
            for (_, by_check) in turned.values() {
                let all: usize = by_check.metal_in_air.iter().chain(&by_check.air_in_metal).sum();
                assert_eq!(all, by_check.asked, "{name} {how}: {by_check:?}");
            }
            for ((kind, beside), said) in counts {
                println!("{name} {how}: {kind}, beside {beside}: {said:?}");
                for s in [said.0, said.1] {
                    assert_eq!((s.metal_in_air, s.air_in_metal), ([0; 3], [0; 3]), "{name} {how}: {kind}, beside {beside}");
                }
            }
        }
    }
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

/// A plate with a corner taken out of it, roughed there with stock left, its top (which runs round
/// two sides of that corner) and its front without facets: a tool roughing beside a big flat face
/// without facets crosses its plane at every move, and the exact part was asked at each (a Fusion
/// job's Adaptive rough, 2026-12-25: 11 million points in an hour, one toolpath not done).
#[test]
fn a_rough_beside_a_flat_face_without_facets_leaves_the_exact_part_alone() {
    let base = PartCheckOptions::default();
    let opts = PartCheckOptions { clearance_limit: base.tolerance, ..base.clone() };
    let plate = box_solid(Vec3::ZERO, Vec3::new(200.0, 120.0, 40.0)).unwrap();
    let corner = box_solid(Vec3::new(-1.0, -1.0, 15.0), Vec3::new(120.0, 70.0, 41.0)).unwrap();
    let body = solidcraft_kernel::boolean(&plate, &corner, solidcraft_kernel::BoolOp::Cut).unwrap().unwrap();
    let solid = || PartSolid::new(vec![body.clone()]).unwrap();
    let flats: Vec<usize> = (0..body.face_count())
        .filter(|&f| {
            let at = solidcraft_kernel::face_surface(&body, f);
            matches!(at, Some(solidcraft_kernel::FaceSurface::Plane { point, normal }) if (normal.z > 0.9 && point.z > 39.0) || (normal.y < -0.9 && point.y < 1.0))
        })
        .collect();
    assert_eq!(flats.len(), 2);
    let part = crate::FacetSolid::with_bare_faces(solid(), opts.tolerance / 8.0, opts.tolerance, &flats).unwrap();
    let whole = crate::FacetSolid::from_part(solid(), opts.tolerance / 8.0, opts.tolerance).unwrap();
    let tool = flat(12.0);
    // To and fro in the corner, `off` from its walls and floor.
    let rough = |off: f64| {
        let mut moves = Vec::new();
        for z in [35.0, 25.0, 15.0 + off] {
            for k in 0..12 {
                let y = 64.0 - off - 6.0 * f64::from(k);
                for x in if k % 2 == 0 { [-10.0, 114.0 - off] } else { [114.0 - off, -10.0] } {
                    let kind = if moves.is_empty() { MoveKind::Rapid } else { MoveKind::Linear };
                    moves.push(Move { role: solidcraft_cam_model::MoveRole::Auto, kind, to: [x, y, z], axis: [0.0, 0.0, 1.0], feed: 1000.0 });
                }
            }
        }
        Toolpath { moves, ..wall_pass(0.0) }
    };
    for off in [0.5, 0.0, -0.2] {
        let run = |on: &dyn Obstacle| {
            let (began, asked, told) = (std::time::Instant::now(), crate::exact_asked().0, crate::sides_told());
            let r = check_part(&rough(off), &tool, Some(on), None, &opts).unwrap();
            let hits = r.events.iter().map(|e| (e.move_index, (e.depth * 1e3).round())).collect::<Vec<_>>();
            (hits, r.cells_searched, crate::exact_asked().0 - asked, crate::sides_told() - told, began.elapsed())
        };
        let (want, got) = (run(&whole), run(&part));
        println!(
            "{off} off: all facets {} cells, {} asks, {} points, {:?}; bare {} cells, {} asks, {} points, {:?}",
            want.1, want.2, want.3, want.4, got.1, got.2, got.3, got.4
        );
        assert_eq!(got.0, want.0, "{off} off");
        assert_eq!(want.0.is_empty(), off >= 0.0);
    }
}

/// A plate with a round pocket in its top and an island as high as the plate standing in the
/// pocket, square or tilted; with the numbers of the plate's own top face and the island's.
fn plate_with_an_island(tilt: f64) -> (solidcraft_kernel::Body, [usize; 2]) {
    use solidcraft_kernel::{BoolOp, boolean};
    let cut = |a: &solidcraft_kernel::Body, b: &solidcraft_kernel::Body| boolean(a, b, BoolOp::Cut).unwrap().unwrap();
    let ring =
        cut(&cylinder(Vec3::new(20.0, 15.0, 10.0), Vec3::Z, 10.0, 15.0).unwrap(), &cylinder(Vec3::new(21.0, 15.0, 9.0), Vec3::Z, 4.0, 17.0).unwrap());
    let body = cut(&box_solid(Vec3::ZERO, Vec3::new(40.0, 30.0, 20.0)).unwrap(), &ring);
    let tops: Vec<(usize, usize)> = (0..body.face_count())
        .filter(|&f| matches!(solidcraft_kernel::face_surface(&body, f), Some(solidcraft_kernel::FaceSurface::Plane { point, normal }) if normal.z > 0.9 && point.z > 19.0))
        .map(|f| (body.record().faces[f].loops.len(), f))
        .collect();
    let of = |loops: usize| tops.iter().find(|t| t.0 == loops).unwrap().1;
    let tops = [of(2), of(1)];
    let body = if tilt == 0.0 {
        body
    } else {
        solidcraft_kernel::transform(&body, Vec3::new(3.0, -5.0, 2.0), Vec3::ZERO, Vec3::new(0.6, 0.8, 0.0), tilt).unwrap()
    };
    (body, tops)
}

/// Face `face` of `record` (a change of `part`'s one body's) by its edges, if they say it all.
fn flat_of(part: &PartSolid, record: &solidcraft_kernel::api::record::brep::Brep, face: usize) -> Option<crate::flat::Flat> {
    let m = &part.members[0];
    let crate::bound::SurfaceBound::Plane { origin, normal } = &m.bounds[face].surface else { panic!("a flat face") };
    let lines = m.body.edge_polylines(crate::whole::EDGE_CHORD).unwrap();
    crate::flat::Flat::new(record, m.tolerance, face, [*origin, normal.normalized().unwrap()], &m.bounds[face], &lines)
}

/// The edges say how near a point is to a flat face, never too far and never too near, over the
/// face, over its hole, on the island in the hole and right over an edge, square and tilted.
#[test]
fn a_flat_face_is_as_near_as_its_edges_say() {
    use solidcraft_kernel::api::record::brep::Loop;
    for tilt in [0.0, 0.7] {
        let (body, [top, island]) = plate_with_an_island(tilt);
        let part = PartSolid::new(vec![body.clone()]).unwrap();
        // The island as one more loop of the plate's own top: a face of two pieces.
        let mut record = body.record().clone();
        let moved = std::mem::take(&mut record.faces[island].loops);
        let first = record.faces[top].loops.len();
        for e in &mut record.edges {
            for u in e.uses.iter_mut().filter(|u| u.face as usize == island) {
                (u.face, u.r#loop) = (u32::try_from(top).unwrap(), u.r#loop + u32::try_from(first).unwrap());
            }
        }
        record.faces[top].loops.extend(moved);
        let flat = flat_of(&part, &record, top).expect("its outline is whole");
        // The corners and the rims walked, for points right over them.
        let rims: Vec<Vec3> = record.faces[top]
            .loops
            .iter()
            .flat_map(|l| if let Loop::Edges { edges } = l { edges.clone() } else { Vec::new() })
            .flat_map(|e| body.edge_polylines(1e-3).unwrap()[e.edge as usize].clone())
            .collect();
        let (lo, hi) = (part.members[0].bounds[top].lo, part.members[0].bounds[top].hi);
        let mut dice = Dice(7);
        let mut widest = 0.0_f64;
        for i in 0..4000 {
            let p = match i % 4 {
                0 => rims[(dice.next() * rims.len() as f64) as usize],
                1 => rims[(dice.next() * rims.len() as f64) as usize] + dice.unit() * dice.between(0.0, 4e-3),
                _ => Vec3::new(dice.between(lo.x - 5.0, hi.x + 5.0), dice.between(lo.y - 5.0, hi.y + 5.0), dice.between(lo.z - 5.0, hi.z + 5.0)),
            };
            let p = if i % 2 == 0 { p } else { p + flat.normal() * dice.between(-6.0, 6.0) };
            let near = flat.near(p);
            let want = part.member_distance(0, &[top, island], p).unwrap();
            assert!(near.least <= want + 1e-7 && want <= near.most + 1e-7, "tilted {tilt}, {p:?}: {near:?}, truly {want}");
            widest = widest.max(near.most - near.least);
        }
        assert!(widest < 0.1, "tilted {tilt}: {widest} between the two");
    }
}

/// A face whose edges do not say all of its outline is not known by them: with an edge missing a
/// point over it would count as beside it, and a gouge there as clear.
#[test]
fn a_flat_face_with_an_edge_or_a_loop_missing_is_not_known_by_its_edges() {
    use solidcraft_kernel::api::record::brep::Loop;
    let (body, [top, _]) = plate_with_an_island(0.0);
    let part = PartSolid::new(vec![body.clone()]).unwrap();
    let here = |u: &solidcraft_kernel::api::record::brep::EdgeUseRef| u.face as usize == top;
    assert!(flat_of(&part, body.record(), top).is_some());
    let first_of = |l: &Loop| if let Loop::Edges { edges } = l { edges[0].edge as usize } else { panic!("an edge loop") };
    let loops = &body.record().faces[top].loops;
    let outer = usize::from(!matches!(&loops[0], Loop::Edges { edges } if edges.len() == 4));
    let edge = first_of(&loops[outer]);
    let without = |change: &dyn Fn(&mut solidcraft_kernel::api::record::brep::Brep)| {
        let mut record = body.record().clone();
        change(&mut record);
        flat_of(&part, &record, top).is_some()
    };
    // An edge that no longer says it is the face's, or that the loop has lost.
    assert!(!without(&|r| r.edges[edge].uses.retain(|u| !here(u))));
    let lose = |r: &mut solidcraft_kernel::api::record::brep::Brep| {
        let Loop::Edges { edges } = &mut r.faces[top].loops[outer] else { panic!("an edge loop") };
        edges.remove(0);
    };
    assert!(!without(&lose));
    assert!(!without(&|r| {
        lose(r);
        r.edges[edge].uses.retain(|u| !here(u));
    }));
    // A corner that is another one at the same place.
    assert!(!without(&|r| {
        let twin = r.vertices[r.edges[edge].vertices[0] as usize].clone();
        r.edges[edge].vertices[0] = u32::try_from(r.vertices.len()).unwrap();
        r.vertices.push(twin);
    }));
    // A loop gone from the face alone, and the outer one gone from its edges too.
    for l in 0..loops.len() {
        assert!(!without(&|r| drop(r.faces[top].loops.remove(l))), "loop {l}");
    }
    assert!(!without(&|r| {
        r.faces[top].loops.remove(outer);
        for e in &mut r.edges {
            e.uses.retain(|u| !here(u) || u.r#loop as usize != outer);
            e.uses.iter_mut().filter(|u| u.face as usize == top).for_each(|u| u.r#loop = 0);
        }
    }));
}

/// Where a flat face without facets is hardest to place a point by: over the middle of its hole,
/// and beside a wall that goes down from it. The check never calls more room than there is, and
/// just as little with the face known by its whole plane alone, as one whose edges say too little.
#[test]
fn a_flat_face_without_facets_reads_right_over_its_hole_and_beside_the_wall_under_it() {
    // How far a point of the square plate is from it, less than nothing in it.
    let truth = |p: Vec3| {
        let (rim, isle) = ((p.x - 20.0).hypot(p.y - 15.0), (p.x - 21.0).hypot(p.y - 15.0));
        let over = |d: f64, h: f64| d.max(0.0).hypot(h.max(0.0));
        let beside = (-p.x).max(p.x - 40.0).max(0.0).hypot((-p.y).max(p.y - 30.0).max(0.0));
        let in_box = p.x.min(40.0 - p.x).min(p.y).min(30.0 - p.y).min(p.z).min(20.0 - p.z);
        let in_ring = rim < 10.0 && isle > 4.0 && p.z > 10.0;
        if in_box > 0.0 && !in_ring {
            // To the way out: the outside, or the pocket, open above.
            return -in_box.min(over((rim - 10.0).max(4.0 - isle), 10.0 - p.z));
        }
        let tall = (p.z - 20.0).max(10.0 - p.z);
        let frame = if beside > 0.0 { over(beside, tall) } else { over(10.0 - rim, tall) };
        let floor = over(beside, (p.z - 10.0).max(-p.z));
        frame.min(floor).min(over(isle - 4.0, tall))
    };
    let (axis, shift) = (Vec3::new(0.6, 0.8, 0.0), Vec3::new(3.0, -5.0, 2.0));
    for tilt in [0.0, 0.7_f64] {
        let (body, tops) = plate_with_an_island(tilt);
        let placed = |p: Vec3| {
            if tilt == 0.0 {
                return p;
            }
            let (sin, cos) = (tilt.sin(), tilt.cos());
            p * cos + axis.cross(p) * sin + axis * (axis.dot(p) * (1.0 - cos)) + shift
        };
        for bare in [&tops[..1], &tops[..]] {
            let read = || crate::FacetSolid::with_bare_faces(PartSolid::new(vec![body.clone()]).unwrap(), 0.00125, 0.01, bare).unwrap();
            let (known, plane) = (read(), read().without_flats());
            assert!(bare.iter().all(|&f| known.exact().members[0].bounds[f].flat.get().is_some()));
            let mut points = Vec::new();
            // Over the hole and the island, at the face's own height and a little off it.
            for x in [13.0, 13.5, 15.0, 21.0, 28.0] {
                points.extend([-3.0, -0.2, -0.005, 0.0, 0.005, 0.2, 3.0].map(|z| Vec3::new(x, 15.0, 20.0 + z)));
            }
            // In and out of the pocket's wall, the island's and the plate's own side, down from the top.
            for (x, out) in [(10.0, 1.0), (17.0, -1.0), (0.0, -1.0)] {
                for off in [-0.2, -0.005, 0.0, 0.005, 0.2, 1.0] {
                    points.extend([0.2, 0.0, -0.005, -0.2, -3.0].map(|z| Vec3::new(x + out * off, 15.0, 20.0 + z)));
                }
            }
            for p in points {
                let want = truth(p);
                for (how, solid) in [("by its edges", &known), ("by its plane", &plane)] {
                    let got = solid.signed_distance(placed(p)).unwrap();
                    assert!(got <= want + 1e-6 || got < -0.01, "tilted {tilt}, {p:?} {how}: {got}, truly {want}");
                    assert!(want >= -0.01 || got < -0.01 + 1e-6, "tilted {tilt}, {p:?} {how}: a gouge {want} deep reads {got}");
                    let most = solid.most_at(placed(p));
                    assert!(most >= want - 1e-6, "tilted {tilt}, {p:?} {how}: at most {most}, truly {want}");
                }
                // And no less room than there is, where the edges say it.
                let got = known.signed_distance(placed(p)).unwrap();
                assert!(want < 0.02 || got > want - 0.02, "tilted {tilt}, {p:?}: {got}, truly {want}");
            }
        }
    }
}

/// Runs a tool from `from` to `to` over `body`, with its facets as the check reads them, on one
/// core and on several, and on the exact part: how deep each says the feed gouges, `None` for clean,
/// and how deep it leaves unsure.
fn gouge_of(body: &solidcraft_kernel::Body, d: f64, from: [f64; 3], to: [f64; 3], alone: bool) -> Vec<(Option<f64>, Option<f64>)> {
    let m = |kind, to: [f64; 3], feed| Move { role: solidcraft_cam_model::MoveRole::Auto, kind, to, axis: [0.0, 0.0, 1.0], feed };
    let t = Toolpath { moves: vec![m(MoveKind::Rapid, from, 0.0), m(MoveKind::Linear, to, 500.0)], ..wall_pass(0.0) };
    let base = PartCheckOptions::default();
    let options = PartCheckOptions { clearance_limit: base.tolerance, ..base };
    let part = || PartSolid::new(vec![body.clone()]).unwrap();
    let facets = crate::FacetSolid::from_part(part(), options.tolerance / 8.0, options.tolerance).unwrap();
    let mut out = Vec::new();
    let on_cores = |part: &(dyn Obstacle + Sync)| solidcraft_cam_sim::check_part_on_cores(&t, &flat(d), Some(part), None, &options, &|| false);
    let on_one = check_part(&t, &flat(d), Some(&facets), None, &options);
    let mut reports = vec![on_cores(&facets), on_one];
    if alone {
        reports.push(on_cores(&part()));
    }
    for report in reports {
        let report = report.unwrap();
        assert!(report.left_out.is_empty(), "{from:?} to {to:?}: {:?}", report.left_out);
        out.push((report.first_gouge().map(|e| e.depth), report.unsure.map(|u| u.deepest.depth)));
    }
    out
}

/// .005 in, mm.
const FIVE: f64 = 0.127;

/// A pass at `y`, `z` along X from `x0` to `x1` is clean, and with the tool moved by each of `into`
/// it gouges. Neither leaves more than `unsure` unsure, nor reads it deeper than
/// it is by more than the part's edges, stated to `loosely`, stand off its faces.
fn clean_then_red(name: &str, body: &solidcraft_kernel::Body, d: f64, [x0, x1, y, z]: [f64; 4], into: &[[f64; 2]], unsure: f64, loosely: f64, alone: bool) {
    let known = |all: &[(Option<f64>, Option<f64>)]| all.iter().all(|(_, u)| u.is_none_or(|u| u < unsure));
    let clean = gouge_of(body, d, [x0, y, z], [x1, y, z], alone);
    assert!(clean.iter().all(|r| r.0.is_none()) && known(&clean), "{name}: a clear pass is red or unsure, {clean:?}");
    for [dy, dz] in into {
        let red = gouge_of(body, d, [x0, y + dy, z + dz], [x1, y + dy, z + dz], alone);
        // Into a corner both ways at once, a square corner of the tool is as deep as the two together.
        let ok = |d: &Option<f64>| d.is_some_and(|d| d > 0.1 && d < dy.hypot(*dz) + 0.02 + 2.7 * loosely);
        assert!(red.iter().all(|r| ok(&r.0)) && known(&red), "{name}: .005 in by {dy} {dz} reads {red:?}");
    }
}

/// A block with a floor at Z10 and a wall at Y15 over it: a sharp inside corner along X.
fn block_with_an_inside_corner() -> solidcraft_kernel::Body {
    let block = box_solid(Vec3::ZERO, Vec3::new(40.0, 30.0, 20.0)).unwrap();
    let step = box_solid(Vec3::new(-1.0, -1.0, 10.0), Vec3::new(41.0, 15.0, 21.0)).unwrap();
    solidcraft_kernel::boolean(&block, &step, solidcraft_kernel::BoolOp::Cut).unwrap().unwrap()
}

/// Verify Vera's looks of 2026-12-26 for telling a point's side by the nearest face: right in a
/// sharp inside corner, at a thin fin's edge and at a loose corner out of a STEP file a real
/// .005 in gouge stays red, and a clear pass stays clean.
#[test]
fn a_gouge_in_a_sharp_inside_corner_stays_red_and_a_clear_pass_there_clean() {
    let body = block_with_an_inside_corner();
    for (name, body) in [("made here", body.clone()), ("from STEP", through_step(&body, "0.01"))] {
        clean_then_red(name, &body, 6.0, [5.0, 12.0, 12.0, 10.0], &[[FIVE, 0.0], [0.0, -FIVE], [FIVE, -FIVE]], 0.0, 0.0, true);
    }
}

#[test]
fn a_gouge_in_a_thin_fin_stays_red_and_a_clear_pass_beside_it_clean() {
    // .012 in thick, .20 in high, along X.
    let base = box_solid(Vec3::ZERO, Vec3::new(40.0, 30.0, 10.0)).unwrap();
    let fin = box_solid(Vec3::new(0.0, 15.0, 9.0), Vec3::new(40.0, 15.3, 15.0)).unwrap();
    let body = solidcraft_kernel::boolean(&base, &fin, solidcraft_kernel::BoolOp::Union).unwrap().unwrap();
    for (name, body) in [("made here", body.clone()), ("from STEP", through_step(&body, "0.01"))] {
        // Along its side, then over its top edge.
        clean_then_red(name, &body, 6.0, [5.0, 12.0, 12.0, 10.0], &[[FIVE, 0.0]], 0.0, 0.0, true);
        clean_then_red(name, &body, 6.0, [5.0, 12.0, 15.1, 15.0], &[[0.0, -FIVE]], 0.0, 0.0, true);
    }
}

/// [`block_with_an_inside_corner`] with its corner `at`, on X40 at the wall's top or its foot, stated
/// `loosely` and standing nearly half that off its three faces, which stay where they are: into the
/// metal at the top and into the air at the foot.
fn with_a_loose_corner(at: [f64; 3], loosely: f64) -> solidcraft_kernel::Body {
    let off = loosely * if at[2] > 15.0 { -0.46 } else { 0.46 };
    with_record(&block_with_an_inside_corner(), |r| {
        let v = r.vertices.iter_mut().find(|v| v.point == at).unwrap();
        v.point = [at[0] - off, at[1] + off, at[2] - off];
        v.tolerance = loosely;
    })
}

/// The corner at the wall's top and the one at its foot.
const CORNERS: [[f64; 3]; 2] = [[40.0, 15.0, 20.0], [40.0, 15.0, 10.0]];

#[test]
fn a_gouge_along_the_line_of_a_loose_corner_stays_red_and_a_clear_pass_there_clean() {
    // Right at the corner, and an inch and more from it: the kernel's line runs along X, and all
    // along the part it was led astray by the corner, up to .035 in to either side.
    for (loosely, clear) in [(0.03, 0.0), (0.87, 0.1)] {
        for at in CORNERS {
            let loose = with_a_loose_corner(at, loosely);
            for (name, body) in [("made here", loose.clone()), ("from STEP", through_step(&loose, "0.01"))] {
                for x in [[38.0, 44.0], [8.0, 12.0]] {
                    let name = format!("{name}, {loosely} loose at {at:?}, at X{x:?}");
                    // Beside the corner itself no more is known than how loose it is.
                    // The part with no facets takes most of a minute a pass there: asked once.
                    let alone = name.starts_with("from STEP") && loosely < 0.1 && at == CORNERS[1] && x[0] < 30.0;
                    let unsure = if x[0] > 30.0 { 2.7 * loosely } else { 0.0 };
                    // A file's edges run to the corner where it states it, so they end apart from
                    // each other: a tool that is clear of the part there is further from that point,
                    // which stands nearly half as far off the faces, than it is loose.
                    let clear = if x[0] > 30.0 && loosely > 0.1 { 1.5 * loosely + clear } else { clear };
                    clean_then_red(&name, &body, 6.0, [x[0], x[1], 12.0 - clear, 10.0 + clear], &[[FIVE + clear, 0.0], [0.0, -FIVE - clear]], unsure, loosely, alone);
                }
            }
        }
    }
}

#[test]
fn points_along_the_line_of_a_loose_corner_are_told_on_their_own_side() {
    let sound = PartSolid::new(vec![block_with_an_inside_corner()]).unwrap();
    for loosely in [0.03, 0.87] {
        for at in CORNERS {
            let made = with_a_loose_corner(at, loosely);
            for (name, body) in [("made here", made.clone()), ("from STEP", through_step(&made, "0.01"))] {
                let part = PartSolid::new(vec![body]).unwrap();
                let ends = if name == "from STEP" { 0.5 * loosely } else { 0.0 };
                let mut asked = Vec::new();
                for away in [1.0, 5.0, 20.0, 35.0] {
                    for (j, l) in (0..14).flat_map(|j| (0..14).map(move |l| (j, l))) {
                        let g = |i: i32| (f64::from(i) + 0.37 - 7.0) / 7.0 * loosely * 2.0;
                        asked.push(Vec3::new(at[0] - away, at[1] + g(j), at[2] + g(l)));
                    }
                }
                for (p, told) in asked.iter().zip(part.told_here(&asked).unwrap()) {
                    let truly = sound.signed_distance(*p).unwrap();
                    let said = format!("{name}, {loosely} loose at {at:?}: {p:?} is told {told:?}, truly {truly}");
                    match told.doubt {
                        // Only as far off as the corner is loose. The kernel's own answer can be
                        // wrong all along that line: then it is in doubt, never told as sure.
                        Some(d) => assert!(d.off < 2.7 * loosely, "{said}"),
                        // Within the body's own tolerance either side is the surface, and a face read
                        // from a file ends at its edge, up to half as far off as the corner is loose.
                        None => assert!(truly.abs() < 0.0105 + ends || (told.sure < 0.0) == (truly < 0.0), "{said}"),
                    }
                }
            }
        }
    }
}

#[test]
fn points_about_a_loose_corner_are_told_further_off_than_it_is_loose() {
    // A tool goes by: faces read from a file end short of or past each other at the corner, and
    // along the edges that run to it.
    let body = through_step(&with_a_loose_corner(CORNERS[0], 0.03), "0.01");
    let part = PartSolid::new(vec![body]).unwrap();
    let mut asked = Vec::new();
    for (x, z) in (0..45).flat_map(|x| (0..8).map(move |z| (x, z))) {
        for a in (0..18).map(|a| f64::from(a) * 0.35) {
            let r = [3.0, 2.0, 1.0][(x + z) as usize % 3];
            asked.push(Vec3::new(35.0 + f64::from(x) * 0.21 + r * a.cos(), 12.0 + r * a.sin(), 10.0 + f64::from(z) * 2.7));
        }
    }
    asked.push(Vec3::new(40.03094453300079, 14.954423259036624, 20.8));
    for (p, told) in asked.iter().zip(part.told_here(&asked).unwrap()) {
        assert!(told.doubt.is_none_or(|d| d.off < 0.06), "{p:?} is told {told:?}");
    }
}

#[test]
fn a_face_a_file_states_the_wrong_way_round_makes_no_clear_place_a_hit() {
    // The faces' word is read off the way each faces. The reader puts right one a file states turned
    // round, flat or round, and all of them together.
    let bore = cylinder(Vec3::new(12.0, 22.0, -1.0), Vec3::Z, 5.0, 22.0).unwrap();
    let body = solidcraft_kernel::boolean(&block_with_an_inside_corner(), &bore, solidcraft_kernel::BoolOp::Cut).unwrap().unwrap();
    let sound = PartSolid::new(vec![body.clone()]).unwrap();
    let faces = body.face_count();
    let turned = |which: Option<usize>| {
        through_step_edited(&body, "0.01", |text| {
            assert_eq!(text.matches("ADVANCED_FACE").count(), faces);
            let mut parts = text.split("ADVANCED_FACE");
            let mut out = parts.next().unwrap().to_string();
            for (k, part) in parts.enumerate() {
                let (face, rest) = part.split_once(';').unwrap();
                let other = if face.contains(",.T.)") { face.replace(",.T.)", ",.F.)") } else { face.replace(",.F.)", ",.T.)") };
                assert_ne!(face, other);
                let said = if which.is_none_or(|w| w == k) { &other } else { face };
                out.push_str(&format!("ADVANCED_FACE{said};{rest}"));
            }
            out
        })
    };
    let mut asked = Vec::new();
    for (x, y, z) in (0..9).flat_map(|x| (0..13).flat_map(move |y| (0..10).map(move |z| (x, y, z)))) {
        asked.push(Vec3::new(-1.3 + 5.1 * f64::from(x), -1.2 + 2.7 * f64::from(y), -1.1 + 2.4 * f64::from(z)));
    }
    let truly = sound.told_here(&asked).unwrap();
    for which in (0..faces).map(Some).chain([None]) {
        let part = PartSolid::new(vec![turned(which)]).unwrap();
        for ((p, told), truly) in asked.iter().zip(part.told_here(&asked).unwrap()).zip(&truly) {
            assert!(told.doubt.is_none() && truly.doubt.is_none(), "face {which:?} turned: {p:?} is told {told:?}");
            assert!(truly.sure.abs() < 0.0105 || (told.sure < 0.0) == (truly.sure < 0.0), "face {which:?} turned: {p:?} is told {told:?}, truly {truly:?}");
        }
    }
}

/// A part that measures all it is asked, however little of it matters ([`Obstacle::signed_distances_above`]).
struct AllMeasured<'a>(&'a crate::FacetSolid);

impl Obstacle for AllMeasured<'_> {
    fn signed_distance(&self, p: Vec3) -> Result<f64, solidcraft_cam_sim::ObstacleError> {
        self.0.signed_distance(p)
    }
    fn signed_distance_over(&self, p: Vec3, want: f64) -> Result<f64, solidcraft_cam_sim::ObstacleError> {
        self.0.signed_distance_over(p, want)
    }
    fn signed_distances(&self, points: &[Vec3]) -> Result<Vec<f64>, solidcraft_cam_sim::ObstacleError> {
        self.0.signed_distances(points)
    }
    fn box_bounds(&self, min: Vec3, max: Vec3) -> Option<Result<(f64, f64), solidcraft_cam_sim::ObstacleError>> {
        self.0.box_bounds(min, max)
    }
    fn min_over_disc(&self, center: Vec3, normal: Vec3, radius: f64) -> Option<Result<f64, solidcraft_cam_sim::ObstacleError>> {
        self.0.min_over_disc(center, normal, radius)
    }
    fn misses_cylinder(&self, base: Vec3, axis: Vec3, h0: f64, h1: f64, radius: f64) -> Option<Result<bool, solidcraft_cam_sim::ObstacleError>> {
        self.0.misses_cylinder(base, axis, h0, h1, radius)
    }
    fn bounds(&self) -> (Vec3, Vec3) {
        self.0.bounds()
    }
}

#[test]
fn a_chamfer_checked_against_the_part_less_it_reads_the_same_with_the_part_measured_only_where_it_matters() {
    // A chamfer mill on its chamfer stands in what the chamfer takes away, where the part was
    // measured all the same: a part's three chamfers took most of its check's time.
    let base = PartCheckOptions::default();
    let opts = PartCheckOptions { clearance_limit: base.tolerance, ..base.clone() };
    let plate = box_solid(Vec3::new(0.0, 0.0, 0.0), Vec3::new(50.0, 40.0, 12.0)).unwrap();
    let hole = cylinder(Vec3::new(20.0, 20.0, -1.0), Vec3::Z, 9.0, 14.0).unwrap();
    let body = solidcraft_kernel::boolean(&plate, &hole, solidcraft_kernel::BoolOp::Cut).unwrap().unwrap();
    let facets = crate::FacetSolid::from_part(PartSolid::new(vec![through_step(&body, "0.01")]).unwrap(), opts.tolerance / 8.0, opts.tolerance).unwrap();
    let mill = Tool { kind: ToolKind::ChamferMill, tip_angle: Some(std::f64::consts::FRAC_PI_2), ..flat(6.35) };
    let (leg, below) = (0.254, 1.0);
    let outline = solidcraft_math::Region2 {
        outer: solidcraft_math::Loop2::polygon(&[Vec2::ZERO, Vec2::new(50.0, 0.0), Vec2::new(50.0, 40.0), Vec2::new(0.0, 40.0)]),
        holes: Vec::new(),
    };
    let round = solidcraft_math::Region2 { outer: solidcraft_math::Loop2::circle(Vec2::new(20.0, 20.0), 9.0), holes: Vec::new() };
    let cut = solidcraft_cam_sim::EdgeChamfer::new(&[outline], &[round], 12.0, leg, leg).unwrap();
    let z = 12.0 - leg - below;
    let m = |kind, x: f64, y: f64, z: f64| Move { role: solidcraft_cam_model::MoveRole::Auto, kind, to: [x, y, z], axis: [0.0, 0.0, 1.0], feed: 1000.0 };
    // Along a side and round a corner, then round the hole.
    let path = |into: f64| {
        let off = below - into;
        let mut moves = vec![m(MoveKind::Rapid, 30.0, -off, 40.0)];
        moves.extend([(30.0, -off), (50.0 + off, -off), (50.0 + off, 10.0)].map(|(x, y)| m(MoveKind::Linear, x, y, z)));
        moves.extend([m(MoveKind::Linear, 50.0 + off, 10.0, 40.0), m(MoveKind::Rapid, 20.0, 20.0, 40.0)]);
        let r = 9.0 - off;
        moves.extend((0..=12).map(|k| {
            let at = std::f64::consts::TAU / 24.0 * f64::from(k);
            m(MoveKind::Linear, 20.0 + r * at.cos(), 20.0 + r * at.sin(), z)
        }));
        Toolpath { moves, ..wall_pass(0.0) }
    };
    for into in [0.0, 0.004, 0.05] {
        let check = |solid: &dyn Obstacle| check_part(&path(into), &mill, Some(solid), None, &opts).unwrap();
        let quick = check(&solidcraft_cam_sim::Less { solid: &facets, cut: &cut });
        let whole = check(&solidcraft_cam_sim::Less { solid: &AllMeasured(&facets), cut: &cut });
        assert_eq!(quick, whole, "{into}");
        assert_eq!(!quick.events.is_empty(), into > base.tolerance, "{into}: {:?}", quick.events);
    }
}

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
