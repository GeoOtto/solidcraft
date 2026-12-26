//! Steep and shallow finishing on exact faces (plan `cam-plan/Plan - 3D steep and shallow
//! (2026-12-06).md`).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use cad_geom::det::DetMath;
use std::sync::atomic::{AtomicBool, Ordering};

use solidcraft_cam_model::{Coolant, CutDirection, FindingKind, Move, MoveKind, Tool, ToolKind};
use solidcraft_cam_surface::band::EdgeBand;
use solidcraft_cam_surface::steep::{SteepShallow, steep_shallow};
use solidcraft_cam_surface::verify::verify;
use solidcraft_cam_surface::{Frame, Part3d, Stack, Stop, SurfaceError};
use solidcraft_kernel_api::record::Vec3;

const TOL: f64 = 0.01;
/// The finest resolution steep passes are proved at (the tool widened by half the tolerance,
/// standing that times sin 45° off a 45° contact): the last check is asked at it.
fn fine() -> f64 {
    2.0 * 0.5 * TOL * 45f64.to_radians().det_sin()
}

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
        flute_length: 30.0,
        shoulder_length: 35.0,
        body_length: 50.0,
        overall_length: 85.0,
        shaft_diameter: d,
        neck_diameter: None,
        shaft: Vec::new(),
        taper_angle: None,
        flutes: 2,
        thread_pitch: None,
        centre_cutting: None,
        thread_teeth: None,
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

fn ok<T>(r: solidcraft_kernel::Result<T>) -> T {
    match r {
        Ok(v) => v,
        Err(e) => panic!("{e}"),
    }
}

fn settings() -> SteepShallow {
    SteepShallow {
        slope: 45f64.to_radians(),
        stepdown: 1.0,
        stepover: 1.0,
        overlap: 0.5,
        shallow_angle: 45f64.to_radians(),
        top: 40.0,
        floor: 0.0,
        tolerance: TOL,
        link_z: 30.0,
        plunge_from: 2.0,
        direction: CutDirection::Climb,
        feed: 1000.0,
        plunge_feed: 300.0,
        smoothing: None,
        edge_band: None,
        low_links: false,
    }
}

fn square(h: f64) -> Vec<Vec<[f64; 2]>> {
    vec![vec![[-h, -h], [h, -h], [h, h], [-h, h]]]
}

/// Points along every move, a fine step apart.
fn densely(moves: &[Move]) -> Vec<[f64; 3]> {
    let mut out = Vec::new();
    let mut at: Option<[f64; 3]> = None;
    for m in moves {
        if matches!(m.kind, MoveKind::Section { .. }) {
            continue;
        }
        if let Some(p) = at {
            let q = m.to;
            let n = ((q[0] - p[0]).det_hypot(q[1] - p[1]).max((q[2] - p[2]).abs()) / 0.005).ceil().max(1.0) as usize;
            for i in 0..=n {
                let t = i as f64 / n as f64;
                out.push([p[0] + (q[0] - p[0]) * t, p[1] + (q[1] - p[1]) * t, p[2] + (q[2] - p[2]) * t]);
            }
        }
        at = Some(m.to);
    }
    out
}

/// The feed moves along one height (both ends level, not a plunge).
fn level_moves(moves: &[Move]) -> Vec<([f64; 3], [f64; 3])> {
    let mut out = Vec::new();
    let mut at: Option<[f64; 3]> = None;
    for m in moves {
        if let Some(p) = at
            && m.kind == MoveKind::Linear
            && (m.to[2] - p[2]).abs() < 1e-12
            && (m.to[0] - p[0]).det_hypot(m.to[1] - p[1]) > 0.0
        {
            out.push((p, m.to));
        }
        at = Some(m.to);
    }
    out
}

#[test]
fn a_ball_round_a_sphere_gets_contours_on_the_steep_sides_and_passes_on_the_cap_never_below_it() {
    let (s, r) = (20.0, 3.0);
    let part = Part3d::read(&[ok(solidcraft_kernel::sphere(Vec3::ZERO, s)).record()], &Frame::IDENTITY).unwrap();
    let stack = ball(2.0 * r);
    let region = square(26.0);
    let set = settings();
    let plan = steep_shallow(&part, &stack, &region, &set, Stop::NEVER).unwrap();
    let truth = |x: f64, y: f64| {
        let rho = x.det_hypot(y);
        if rho < s + r { (((s + r).det_powi(2) - rho * rho).sqrt() - r).max(0.0) } else { 0.0 }
    };
    for p in densely(&plan.moves) {
        assert!(p[2] >= truth(p[0], p[1]) - 1e-9, "below the sphere at {p:?}: {}", truth(p[0], p[1]));
    }
    verify(&part, &stack, Some(&region), &plan.moves, None, fine(), Stop::NEVER).unwrap();
    assert!(!plan.findings.iter().any(|f| matches!(f.kind, FindingKind::Unreached)), "{:?}", plan.findings);

    // Contours: level moves on the steep part (below where the tip-height slope passes 45°, at
    // z + r = (s + r) cos 45°), each end at the exact contour's distance from the axis, never
    // inside it and within the tolerance.
    let steep_top = (s + r) * 45f64.to_radians().det_cos() - r;
    let mut contour = 0;
    let mut shallow = 0;
    for (a, b) in level_moves(&plan.moves) {
        if a[2] < steep_top - 1e-6 && a[2] > 1e-9 {
            contour += 1;
            for p in [a, b] {
                let want = ((s + r).det_powi(2) - (p[2] + r).det_powi(2)).sqrt();
                let rho = p[0].det_hypot(p[1]);
                assert!(rho >= want - 1e-9 && rho <= want + TOL, "contour point {p:?} is {rho} from the axis, want {want}");
            }
        }
    }
    // Passes on the cap: feed moves climbing or falling over it, above the steep part.
    let mut at: Option<[f64; 3]> = None;
    for m in &plan.moves {
        if let Some(p) = at
            && m.kind == MoveKind::Linear
            && p[2] > steep_top
            && m.to[2] > steep_top
            && (m.to[0] - p[0]).det_hypot(m.to[1] - p[1]) > 0.0
        {
            shallow += 1;
        }
        at = Some(m.to);
    }
    assert!(contour > 100, "only {contour} contour moves");
    assert!(shallow > 100, "only {shallow} pass moves on the cap");
    // Contact only: a level move on the floor is a contour touching the sphere's side, never a
    // pass out in the air round it.
    for (a, b) in level_moves(&plan.moves) {
        if a[2] <= 1e-9 {
            for p in [a, b] {
                let gap = (p[0].det_hypot(p[1]).det_powi(2) + (p[2] + r).det_powi(2)).sqrt() - (s + r);
                assert!(gap <= TOL, "{p:?} on the floor touches nothing (gap {gap})");
            }
        }
    }
}

#[test]
fn contours_round_an_upright_boss_stand_a_radius_off_its_wall() {
    // A cylinder of radius 10 from 0 to 15 on a plate: its wall is all steep, its top all shallow.
    let boss = ok(solidcraft_kernel::cylinder(Vec3::new(0.0, 0.0, 0.0), Vec3::new(0.0, 0.0, 1.0), 10.0, 15.0));
    let plate = ok(solidcraft_kernel::box_solid(Vec3::new(-30.0, -30.0, -5.0), Vec3::new(30.0, 30.0, 0.0)));
    let part = Part3d::read(&[boss.record(), plate.record()], &Frame::IDENTITY).unwrap();
    let stack = ball(6.0);
    let region = square(20.0);
    let mut set = settings();
    set.stepdown = 4.0;
    set.stepover = 2.0;
    let plan = steep_shallow(&part, &stack, &region, &set, Stop::NEVER).unwrap();
    verify(&part, &stack, Some(&region), &plan.moves, None, fine(), Stop::NEVER).unwrap();
    let mut on_wall = 0;
    for (a, b) in level_moves(&plan.moves) {
        // Beside the wall, above the plate's fillet zone and below the top's rounding.
        if a[2] > 3.0 && a[2] < 12.0 {
            for p in [a, b] {
                let rho = p[0].det_hypot(p[1]);
                assert!((13.0 - 1e-9..=13.0 + TOL).contains(&rho), "{p:?} is {rho} from the axis, want 13");
            }
            on_wall += 1;
        }
    }
    assert!(on_wall > 50, "only {on_wall} wall moves");
    // Climb: the boss (the part) on the right of travel, so the contours go clockwise round it.
    let (mut cw, mut ccw) = (0, 0);
    for (a, b) in level_moves(&plan.moves) {
        if a[2] > 3.0 && a[2] < 12.0 {
            if a[0] * b[1] - a[1] * b[0] < 0.0 {
                cw += 1;
            } else {
                ccw += 1;
            }
        }
    }
    assert!(cw > 10 * ccw.max(1), "climb contours ran {cw} clockwise, {ccw} counter-clockwise");
}

/// In a work plane tilted 30° (a 3+2 setup): a ball on a plate seen along a tilted tool axis,
/// so the plate is a 30° slope (shallow) and the ball's steep band runs round it at a slant. The
/// passes never come into the ball or the plate, the last check passes, nothing is left unreached,
/// and both kinds of pass are made.
#[test]
fn in_a_work_plane_tilted_30_degrees_passes_stay_out_of_a_ball_on_a_plate() {
    let (s, r) = (12.0, 3.0);
    let ball_body = ok(solidcraft_kernel::sphere(Vec3::ZERO, s));
    let plate = ok(solidcraft_kernel::box_solid(Vec3::new(-60.0, -60.0, -5.0), Vec3::new(60.0, 60.0, 0.0)));
    let (sn, cs) = 30f64.to_radians().det_sin_cos();
    let frame = Frame::new([0.0; 3], [1.0, 0.0, 0.0], [0.0, sn, cs]).unwrap();
    let part = Part3d::read(&[ball_body.record(), plate.record()], &frame).unwrap();
    // The plate's top (body Z up) seen in the frame: its unit normal.
    let up = frame.map([0.0, 0.0, 1.0, 0.0]);
    let up = [up[0], up[1], up[2]];
    let stack = ball(2.0 * r);
    let region = square(22.0);
    let mut set = settings();
    set.stepdown = 2.0;
    set.stepover = 2.0;
    set.floor = -20.0;
    let plan = steep_shallow(&part, &stack, &region, &set, Stop::NEVER).unwrap();
    verify(&part, &stack, Some(&region), &plan.moves, None, fine(), Stop::NEVER).unwrap();
    assert!(!plan.findings.iter().any(|f| matches!(f.kind, FindingKind::Unreached)), "{:?}", plan.findings);
    for p in densely(&plan.moves) {
        // The ball end's centre: out of the ball grown by r, and r or more over the plate.
        let c = [p[0], p[1], p[2] + r];
        let from_centre = (c[0] * c[0] + c[1] * c[1] + c[2] * c[2]).sqrt();
        assert!(from_centre >= s + r - 1e-9, "into the ball at {p:?} ({from_centre})");
        let over = c[0] * up[0] + c[1] * up[1] + c[2] * up[2];
        assert!(over >= r - 1e-9, "into the plate at {p:?} ({over})");
    }
    let levels = level_moves(&plan.moves).len();
    let mut slanted = 0;
    let mut at: Option<[f64; 3]> = None;
    for m in &plan.moves {
        if let Some(p) = at
            && m.kind == MoveKind::Linear
            && (m.to[2] - p[2]).abs() > 1e-9
            && (m.to[0] - p[0]).det_hypot(m.to[1] - p[1]) > 1e-9
        {
            slanted += 1;
        }
        at = Some(m.to);
    }
    assert!(levels > 50, "only {levels} contour moves");
    assert!(slanted > 50, "only {slanted} pass moves over the slope");
}

#[test]
fn bad_values_are_refused_by_name_and_a_stop_ends_it() {
    let part = Part3d::read(&[ok(solidcraft_kernel::sphere(Vec3::ZERO, 10.0)).record()], &Frame::IDENTITY).unwrap();
    let stack = ball(6.0);
    let region = square(15.0);
    for change in [
        |s: &mut SteepShallow| s.slope = 0.0,
        |s: &mut SteepShallow| s.slope = std::f64::consts::FRAC_PI_2,
        |s: &mut SteepShallow| s.stepdown = 0.0,
        |s: &mut SteepShallow| s.stepover = -1.0,
        |s: &mut SteepShallow| s.overlap = -0.1,
        |s: &mut SteepShallow| s.tolerance = f64::NAN,
        |s: &mut SteepShallow| s.smoothing = Some(-1.0),
    ] {
        let mut set = settings();
        change(&mut set);
        match steep_shallow(&part, &stack, &region, &set, Stop::NEVER) {
            Err(SurfaceError::Parameter { .. }) => {}
            other => panic!("{set:?}: {other:?}"),
        }
    }
    let flag = AtomicBool::new(true);
    flag.store(true, Ordering::Relaxed);
    match steep_shallow(&part, &stack, &region, &settings(), Stop::on(&flag)) {
        Err(SurfaceError::Cancelled) => {}
        other => panic!("{other:?}"),
    }
}

#[test]
fn steep_and_shallow_is_the_same_on_one_core_and_on_many() {
    use solidcraft_cam_par::with_threads;
    let part = Part3d::read(&[ok(solidcraft_kernel::sphere(Vec3::ZERO, 20.0)).record()], &Frame::IDENTITY).unwrap();
    let stack = ball(6.0);
    let region = square(26.0);
    let set = SteepShallow { stepdown: 5.0, stepover: 5.0, direction: CutDirection::Both, smoothing: Some(0.5 * TOL), ..settings() };
    let one = with_threads(1, || steep_shallow(&part, &stack, &region, &set, Stop::NEVER)).unwrap();
    assert!(one.moves.len() > 50);
    let many = with_threads(3, || steep_shallow(&part, &stack, &region, &set, Stop::NEVER)).unwrap();
    assert_eq!(many, one);
}

/// A plate with a round boss filleted R4 at its base, and a wall across +X filleted R4 that runs
/// out through the boundary, for the edge band ("Blend", George 2026-12-06).
fn boss_and_block() -> Part3d {
    Part3d::read(&[boss_and_block_body().record()], &Frame::IDENTITY).unwrap()
}

fn boss_and_block_body() -> solidcraft_kernel::Body {
    use solidcraft_kernel::BoolOp;
    let plate = ok(solidcraft_kernel::box_solid(Vec3::new(-40.0, -40.0, -5.0), Vec3::new(40.0, 40.0, 0.0)));
    let boss = ok(solidcraft_kernel::cylinder(Vec3::new(-6.0, 0.0, -1.0), Vec3::new(0.0, 0.0, 1.0), 8.0, 13.0));
    let block = ok(solidcraft_kernel::box_solid(Vec3::new(18.0, -40.0, -1.0), Vec3::new(40.0, 40.0, 8.0)));
    let one = ok(solidcraft_kernel::ops::boolean(&plate, &boss, BoolOp::Union)).expect("plate and boss");
    let all = ok(solidcraft_kernel::ops::boolean(&one, &block, BoolOp::Union)).expect("and the block");
    ok(solidcraft_kernel::fillet_radii(&all, &[(Vec3::new(2.0, 0.0, 0.0), 4.0), (Vec3::new(18.0, 0.0, 0.0), 4.0)]))
}

fn band_settings(share: f64) -> SteepShallow {
    SteepShallow {
        stepdown: 2.0,
        stepover: 1.0,
        edge_band: (share > 0.0).then_some(EdgeBand { width: share * 10.0, tool_diameter: 10.0 }),
        ..settings()
    }
}

/// The feed moves lying on the plate (the tip on its top), with where each starts and ends.
fn plate_moves(moves: &[Move]) -> Vec<([f64; 3], [f64; 3])> {
    level_moves(moves).into_iter().filter(|(a, _)| a[2] < 0.5 * TOL + 1e-9).collect()
}

#[test]
fn the_edge_band_wraps_the_fillets_then_parallel_passes_finish_the_rest() {
    let part = boss_and_block();
    let stack = ball(10.0);
    let region = square(30.0);
    let plain = steep_shallow(&part, &stack, &region, &band_settings(0.0), Stop::NEVER).unwrap();
    let plan = steep_shallow(&part, &stack, &region, &band_settings(0.3), Stop::NEVER).unwrap();
    verify(&part, &stack, Some(&region), &plan.moves, None, fine(), Stop::NEVER).unwrap();
    let unreached = |p: &solidcraft_cam_surface::parallel::Planned| {
        p.findings.iter().filter(|f| matches!(f.kind, FindingKind::Unreached)).map(|f| f.at).collect::<Vec<_>>()
    };
    assert!(unreached(&plain).is_empty() && unreached(&plan).is_empty(), "a gap: {:?}", unreached(&plan));
    // Round the boss on the plate (its steep part ends about 8 + 4 + 5 out): moves going round
    // it, not across, are what the band adds; climb puts the boss on the left (the uncut side,
    // outwards, on the right).
    let round = |moves: &[Move]| {
        let (mut ccw, mut cw) = (0, 0);
        for (a, b) in plate_moves(moves) {
            let (ra, rb) = ([a[0] + 6.0, a[1]], [b[0] + 6.0, b[1]]);
            let rho = ra[0].det_hypot(ra[1]);
            if !(15.0..20.0).contains(&rho) || ra[0] > 10.0 {
                continue;
            }
            let along = (rb[0] - ra[0]).det_hypot(rb[1] - ra[1]);
            let radial = ((rb[0] - ra[0]) * ra[0] + (rb[1] - ra[1]) * ra[1]) / rho;
            if along > 0.0 && radial.abs() < 0.2 * along {
                if ra[0] * rb[1] - ra[1] * rb[0] > 0.0 { ccw += 1 } else { cw += 1 }
            }
        }
        (ccw, cw)
    };
    let (ccw, cw) = round(&plan.moves);
    let (ccw0, cw0) = round(&plain.moves);
    assert!(ccw > 10 * (ccw0 + cw0).max(1), "band: {ccw} ccw {cw} cw round the boss; parallel only: {}", ccw0 + cw0);
    assert!(ccw > 10 * cw.max(1), "climb: {ccw} ccw, {cw} cw");
    // Parallel passes still finish the open plate (along 45°, far from both).
    let open = plate_moves(&plan.moves)
        .into_iter()
        .filter(|(a, b)| {
            let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
            let open = |p: [f64; 3]| p[1] < -20.0 && p[0] < 10.0;
            (open(*a) || open(*b)) && (dx - dy).abs() < 1e-6 * dx.det_hypot(dy).max(1.0)
        })
        .count();
    // On the flat plate each pass is one straight move.
    assert!(open >= 5, "only {open} parallel moves on the open plate");
    // The wall's fillet runs out through the boundary: its band runs stop at it.
    for p in densely(&plan.moves) {
        assert!(p[0] <= 30.0 + 1e-9 && p[1].abs() <= 30.0 + 1e-9, "{p:?} outside the boundary");
    }
}

#[test]
fn no_band_and_a_band_of_nothing_make_the_same_moves() {
    let part = Part3d::read(&[ok(solidcraft_kernel::sphere(Vec3::ZERO, 20.0)).record()], &Frame::IDENTITY).unwrap();
    let stack = ball(6.0);
    let region = square(26.0);
    let set = SteepShallow { stepdown: 5.0, stepover: 5.0, ..settings() };
    let none = steep_shallow(&part, &stack, &region, &set, Stop::NEVER).unwrap();
    let zero = SteepShallow { edge_band: Some(EdgeBand { width: 0.0, tool_diameter: 6.0 }), ..set };
    assert_eq!(steep_shallow(&part, &stack, &region, &zero, Stop::NEVER).unwrap(), none);
}

/// A shallow strip between two walls, narrower than the band on both sides: the band ends
/// early, parallel passes take the middle, and nothing is left uncovered.
#[test]
fn a_strip_narrower_than_the_band_still_has_no_gap() {
    use solidcraft_kernel::BoolOp;
    let plate = ok(solidcraft_kernel::box_solid(Vec3::new(-30.0, -30.0, -5.0), Vec3::new(30.0, 30.0, 0.0)));
    let left = ok(solidcraft_kernel::box_solid(Vec3::new(-30.0, -30.0, -1.0), Vec3::new(-4.0, 30.0, 6.0)));
    let right = ok(solidcraft_kernel::box_solid(Vec3::new(4.0, -30.0, -1.0), Vec3::new(30.0, 30.0, 6.0)));
    let one = ok(solidcraft_kernel::ops::boolean(&plate, &left, BoolOp::Union)).unwrap();
    let all = ok(solidcraft_kernel::ops::boolean(&one, &right, BoolOp::Union)).unwrap();
    let part = Part3d::read(&[all.record()], &Frame::IDENTITY).unwrap();
    let stack = ball(3.0);
    let region = square(20.0);
    let set = SteepShallow {
        stepdown: 1.0,
        stepover: 0.4,
        shallow_angle: 90f64.to_radians(),
        edge_band: Some(EdgeBand { width: 2.0 * 3.0, tool_diameter: 3.0 }),
        ..settings()
    };
    let plan = steep_shallow(&part, &stack, &region, &set, Stop::NEVER).unwrap();
    verify(&part, &stack, Some(&region), &plan.moves, None, fine(), Stop::NEVER).unwrap();
    assert!(!plan.findings.iter().any(|f| matches!(f.kind, FindingKind::Unreached)), "a gap: {:?}", plan.findings);
    // The strip's floor (the tip on the plate between the walls) is cut.
    assert!(plate_moves(&plan.moves).iter().any(|(a, _)| a[0].abs() < 1.0), "nothing down the middle");
}

/// A mould-style cavity: a pocket with R6 corners and an R4 fillet round its floor.
fn cavity_body() -> solidcraft_kernel::Body {
    use solidcraft_kernel::BoolOp;
    let block = ok(solidcraft_kernel::box_solid(Vec3::new(-30.0, -24.0, -20.0), Vec3::new(30.0, 24.0, 0.0)));
    let pocket = ok(solidcraft_kernel::box_solid(Vec3::new(-18.0, -12.0, -10.0), Vec3::new(18.0, 12.0, 1.0)));
    let cut = ok(solidcraft_kernel::ops::boolean(&block, &pocket, BoolOp::Cut)).expect("the pocket");
    let corners: Vec<(Vec3, f64)> =
        [(-18.0, -12.0), (18.0, -12.0), (18.0, 12.0), (-18.0, 12.0)].iter().map(|&(x, y)| (Vec3::new(x, y, -5.0), 6.0)).collect();
    let rounded = ok(solidcraft_kernel::fillet_radii(&cut, &corners));
    let floor: Vec<(Vec3, f64)> =
        [(0.0, -12.0), (0.0, 12.0), (-18.0, 0.0), (18.0, 0.0)].iter().map(|&(x, y)| (Vec3::new(x, y, -10.0), 4.0)).collect();
    ok(solidcraft_kernel::fillet_radii(&rounded, &floor))
}

/// Pictures for George (not a check): the boss part and the cavity at 0, 15, 30 and 50% bands,
/// written as JSON moves to `$BAND_PICTURES` (run with `--ignored`).
#[test]
#[ignore]
fn band_pictures() {
    let Ok(dir) = std::env::var("BAND_PICTURES") else { return };
    for (name, body, region) in [
        ("boss", boss_and_block_body(), square(30.0)),
        ("cavity", cavity_body(), vec![vec![[-17.0, -11.0], [17.0, -11.0], [17.0, 11.0], [-17.0, 11.0]]]),
    ] {
        let part = Part3d::read(&[body.record()], &Frame::IDENTITY).unwrap();
        // The part as triangles, for drawing only.
        let mesh = body.mesh(&solidcraft_kernel::MeshTolerance::chord(0.05)).unwrap();
        let pts: Vec<[f64; 3]> = mesh.positions.iter().map(|p| [p.x, p.y, p.z]).collect();
        let out = serde_json::json!({"points": pts, "triangles": mesh.triangles});
        std::fs::write(format!("{dir}/{name}-mesh.json"), out.to_string()).unwrap();
        for share in [0.0, 0.15, 0.3, 0.5] {
            // BAND_ONLY=boss-0 and the like: one picture.
            if std::env::var("BAND_ONLY").is_ok_and(|o| o != format!("{name}-{}", (share * 100.0) as u32)) {
                continue;
            }
            let mut set = band_settings(share);
            set.floor = -30.0;
            let plan = steep_shallow(&part, &ball(10.0), &region, &set, Stop::NEVER).unwrap();
            let moves: Vec<serde_json::Value> = plan.moves.iter().map(|m| serde_json::json!({"kind": format!("{:?}", m.kind), "to": m.to})).collect();
            let gaps = plan.findings.iter().filter(|f| matches!(f.kind, FindingKind::Unreached)).count();
            let spots: Vec<[f64; 3]> = plan.findings.iter().filter(|f| matches!(f.kind, FindingKind::Unreached)).map(|f| f.at).collect();
            let out = serde_json::json!({"part": name, "share": share, "moves": moves, "unreached": gaps, "spots": spots});
            std::fs::write(format!("{dir}/{name}-{}.json", (share * 100.0) as u32), out.to_string()).unwrap();
        }
    }
}

/// A round boss 8 in radius, 8 tall, on a plate; its top edge sharp, or filleted `fillet`.
fn boss_on_plate(fillet: f64) -> Part3d {
    use solidcraft_kernel::BoolOp;
    let plate = ok(solidcraft_kernel::box_solid(Vec3::new(-30.0, -30.0, -5.0), Vec3::new(30.0, 30.0, 0.0)));
    let boss = ok(solidcraft_kernel::cylinder(Vec3::new(0.0, 0.0, -1.0), Vec3::new(0.0, 0.0, 1.0), 8.0, 9.0));
    let mut body = ok(solidcraft_kernel::ops::boolean(&plate, &boss, BoolOp::Union)).expect("plate and boss");
    if fillet > 0.0 {
        body = ok(solidcraft_kernel::fillet_radii(&body, &[(Vec3::new(8.0, 0.0, 8.0), fillet)]));
    }
    Part3d::read(&[body.record()], &Frame::IDENTITY).unwrap()
}

/// The parallel passes' feed moves that run across (not straight down), as (from, to).
fn parallel_moves(moves: &[Move]) -> Vec<([f64; 3], [f64; 3])> {
    let mut out = Vec::new();
    let mut at: Option<[f64; 3]> = None;
    let mut inside = false;
    for m in moves {
        if let MoveKind::Section { name, .. } = &m.kind {
            inside = name == "Parallel passes";
            continue;
        }
        if let Some(p) = at
            && inside
            && m.kind == MoveKind::Linear
            && (m.to[0] - p[0]).det_hypot(m.to[1] - p[1]) > 1e-9
        {
            out.push((p, m.to));
        }
        at = Some(m.to);
    }
    out
}

/// George, 2026-12-07: where a shallow face meets an upright wall at a sharp outside corner,
/// passes that only roll the ball over the corner cut nothing; leave them out (a contact-point
/// boundary). A small fillet there is a face, and is still cut.
#[test]
fn parallel_passes_leave_a_sharp_outside_edge_but_cut_a_small_fillet() {
    let stack = ball(10.0);
    let region = square(20.0);
    let set = SteepShallow { stepdown: 2.0, ..settings() };
    let rolled = |moves: &[([f64; 3], [f64; 3])]| {
        moves
            .iter()
            .filter(|(a, b)| {
                let m = [0.5 * (a[0] + b[0]), 0.5 * (a[1] + b[1]), 0.5 * (a[2] + b[2])];
                let r = m[0].det_hypot(m[1]);
                r > 8.8 && r < 12.4 && m[2] > 0.5
            })
            .count()
    };

    let sharp = boss_on_plate(0.0);
    let plan = steep_shallow(&sharp, &stack, &region, &set, Stop::NEVER).unwrap();
    verify(&sharp, &stack, Some(&region), &plan.moves, None, fine(), Stop::NEVER).unwrap();
    assert!(!plan.findings.iter().any(|f| matches!(f.kind, FindingKind::Unreached)), "a gap: {:?}", plan.findings);
    let moves = parallel_moves(&plan.moves);
    assert_eq!(rolled(&moves), 0, "parallel moves rolling over the sharp edge");
    // The top is cut to its edge, and the plate up to the wall's foot.
    let ends = moves.iter().flat_map(|(a, b)| [*a, *b]).collect::<Vec<_>>();
    assert!(
        ends.iter().any(|p| p[0].det_hypot(p[1]) > 7.0 && p[0].det_hypot(p[1]) < 8.5 && (p[2] - 8.0).abs() < 0.05),
        "the top's rim is not reached"
    );
    assert!(ends.iter().any(|p| p[0].det_hypot(p[1]) > 12.9 && p[0].det_hypot(p[1]) < 14.0 && p[2].abs() < 0.05), "the wall's foot is not reached");

    let filleted = boss_on_plate(0.5);
    let plan = steep_shallow(&filleted, &stack, &region, &set, Stop::NEVER).unwrap();
    assert!(!plan.findings.iter().any(|f| matches!(f.kind, FindingKind::Unreached)), "a gap: {:?}", plan.findings);
    assert!(rolled(&parallel_moves(&plan.moves)) > 0, "the fillet is not cut");
}

/// A block with sharp upright corners on a plate: the contours go round each corner (the ball
/// rolls round it) with no gap named there.
#[test]
fn contours_round_a_block_with_sharp_corners_name_no_gaps() {
    use solidcraft_kernel::BoolOp;
    let plate = ok(solidcraft_kernel::box_solid(Vec3::new(-30.0, -30.0, -5.0), Vec3::new(30.0, 30.0, 0.0)));
    let block = ok(solidcraft_kernel::box_solid(Vec3::new(-8.0, -6.0, -1.0), Vec3::new(8.0, 6.0, 8.0)));
    let body = ok(solidcraft_kernel::ops::boolean(&plate, &block, BoolOp::Union)).expect("plate and block");
    let part = Part3d::read(&[body.record()], &Frame::IDENTITY).unwrap();
    let stack = ball(6.0);
    let region = square(20.0);
    let set = SteepShallow { stepdown: 2.0, ..settings() };
    let plan = steep_shallow(&part, &stack, &region, &set, Stop::NEVER).unwrap();
    let gaps: Vec<_> = plan.findings.iter().filter(|f| matches!(f.kind, FindingKind::Unreached)).collect();
    assert!(gaps.is_empty(), "{} gaps, first {:?}", gaps.len(), gaps.iter().take(5).collect::<Vec<_>>());
    verify(&part, &stack, Some(&region), &plan.moves, None, fine(), Stop::NEVER).unwrap();
}

/// A boundary across a straight wall ends the passes there, not at the wall's last corner before
/// it. The wall's outline has points at its two ends only: with one end past the boundary the pass
/// stopped at the other, and a wall with both past it got none, with nothing said.
#[test]
fn passes_along_a_straight_wall_reach_a_boundary_across_it() {
    let r = 5.0;
    let block = ok(solidcraft_kernel::box_solid(Vec3::new(-30.0, -20.0, 0.0), Vec3::new(30.0, 20.0, 20.0)));
    let part = Part3d::read(&[block.record()], &Frame::IDENTITY).unwrap();
    let stack = Stack::of(&tool(ToolKind::BullNoseEndMill, 2.0 * r, 1.0), 0.0).unwrap();
    let s = SteepShallow { top: 20.0, floor: 4.0, stepdown: 4.0, stepover: 4.0, ..settings() };
    // One end of each long wall inside the boundary, then neither.
    for (lo, hi, wall) in [(-9.0, 40.0, (-9.0, 30.0)), (-9.0, 13.0, (-9.0, 13.0))] {
        let region = vec![vec![[lo, -30.0], [hi, -30.0], [hi, 30.0], [lo, 30.0]]];
        let made = steep_shallow(&part, &stack, &region, &s, Stop::NEVER).unwrap();
        assert!(made.findings.is_empty(), "{:?}", made.findings);
        let cuts: Vec<_> = level_moves(&made.moves).into_iter().filter(|(a, _)| a[2] < 19.0).collect();
        assert!(cuts.iter().all(|(a, b)| [a, b].iter().all(|p| p[0] >= lo - 1e-9 && p[0] <= hi + 1e-9)), "past the boundary");
        let heights: std::collections::BTreeSet<i64> = cuts.iter().map(|(a, _)| (a[2] * 1e6).round() as i64).collect();
        assert!(heights.len() >= 3, "{heights:?}");
        for z in heights {
            for side in [-20.0 - r, 20.0 + r] {
                let along: Vec<_> = cuts
                    .iter()
                    .filter(|(a, b)| (a[2] * 1e6).round() as i64 == z && (a[1] - side).abs() < 0.1 && (b[1] - side).abs() < 0.1)
                    .map(|(a, b)| (a[0].min(b[0]), a[0].max(b[0])))
                    .collect();
                // Within half a cell of the boundary, and nowhere open between.
                let mut x = wall.0 + END_GAP;
                while x < wall.1 - END_GAP {
                    assert!(along.iter().any(|(a, b)| *a <= x && *b >= x), "{lo} to {hi}, height {z}, side {side}: uncut at X {x}: {along:?}");
                    x += 0.5;
                }
            }
        }
    }
}

/// How far (mm) from a boundary a steep pass may end: half a cell of the grid it is planned on.
const END_GAP: f64 = 0.8;

/// A plate of made-up sizes: holes, a through slot, a notch with rounded corners, side holes; 1/8 in
/// ball, stepdown .05 in, stepover .06 in.
fn notched_plate() -> solidcraft_kernel::Body {
    use solidcraft_kernel::BoolOp;
    let up = Vec3::new(0.0, 0.0, 1.0);
    let mut b = ok(solidcraft_kernel::box_solid(Vec3::new(0.0, 0.0, -17.0), Vec3::new(104.0, 78.0, 0.0)));
    let notch = ok(solidcraft_kernel::box_solid(Vec3::new(62.0, 44.0, -25.0), Vec3::new(110.0, 62.0, 5.0)));
    b = ok(solidcraft_kernel::ops::boolean(&b, &notch, BoolOp::Cut)).expect("notch");
    for (x, y, r) in [(18.0, 57.0, 6.0), (14.0, 22.0, 3.5), (92.0, 18.0, 3.5)] {
        let h = ok(solidcraft_kernel::cylinder(Vec3::new(x, y, -25.0), up, r, 30.0));
        b = ok(solidcraft_kernel::ops::boolean(&b, &h, BoolOp::Cut)).expect("hole");
    }
    let slot = ok(solidcraft_kernel::box_solid(Vec3::new(31.0, 17.0, -25.0), Vec3::new(68.0, 29.0, 5.0)));
    b = ok(solidcraft_kernel::ops::boolean(&b, &slot, BoolOp::Cut)).expect("slot");
    for x in [31.0, 68.0] {
        let end = ok(solidcraft_kernel::cylinder(Vec3::new(x, 23.0, -25.0), up, 6.0, 30.0));
        b = ok(solidcraft_kernel::ops::boolean(&b, &end, BoolOp::Cut)).expect("slot end");
    }
    for x in [12.0, 36.0, 58.0, 88.0] {
        let h = ok(solidcraft_kernel::cylinder(Vec3::new(x, -5.0, -8.5), Vec3::new(0.0, 1.0, 0.0), 2.5, 20.0));
        b = ok(solidcraft_kernel::ops::boolean(&b, &h, BoolOp::Cut)).expect("side hole");
    }
    ok(solidcraft_kernel::fillet_radii(&b, &[(Vec3::new(62.0, 44.0, -8.5), 5.0), (Vec3::new(62.0, 62.0, -8.5), 5.0)]))
}

#[test]
#[ignore = "timing: a plate, 1/8 in ball, coarse (2026-12-08)"]
fn notched_plate_timing() {
    let part = Part3d::read(&[notched_plate().record()], &Frame::IDENTITY).unwrap();
    let stack = if std::env::var("GP_HOLDER").is_ok() {
        // A real tool: a 6 mm shank above the flutes and a 40 / 63 mm holder above that.
        let mut t = tool(ToolKind::BallEndMill, 3.175, 3.175 / 2.0);
        t.flute_length = 9.0;
        t.shoulder_length = 12.0;
        t.shaft_diameter = 6.0;
        t.body_length = 25.0;
        t.holder = Some(solidcraft_cam_model::Holder {
            description: String::new(),
            product_id: None,
            segments: vec![
                solidcraft_cam_model::HolderSegment { height: 30.0, lower_diameter: 30.0, upper_diameter: 40.0 },
                solidcraft_cam_model::HolderSegment { height: 40.0, lower_diameter: 63.0, upper_diameter: 63.0 },
            ],
        });
        Stack::of(&t, 0.0).unwrap()
    } else {
        ball(3.175)
    };
    let tol = 0.01016;
    let s = SteepShallow {
        slope: 30f64.to_radians(),
        stepdown: 1.27,
        stepover: 1.524,
        overlap: 0.762,
        shallow_angle: 0.0,
        top: 0.0,
        floor: std::env::var("GP_FLOOR").ok().and_then(|v| v.parse().ok()).unwrap_or(-17.0),
        tolerance: 0.5 * tol,
        link_z: 10.0,
        smoothing: Some(0.5 * tol),
        ..settings()
    };
    let region = vec![vec![[-2.0, -2.0], [106.0, -2.0], [106.0, 80.0], [-2.0, 80.0]]];
    let t0 = std::time::Instant::now();
    let facets;
    let surface: &dyn solidcraft_cam_surface::search::Surface = match std::env::var("GP_FACETS").ok().and_then(|v| v.parse::<f64>().ok()) {
        Some(chord) => {
            facets = facets_of(&notched_plate(), chord);
            eprintln!("facets: {} at chord {chord}, made in {:.3} s", facets.len(), t0.elapsed().as_secs_f64());
            &facets
        }
        None => &part,
    };
    let counted = Counted { inner: surface, n: Default::default(), ns: Default::default() };
    let got = steep_shallow(&counted, &stack, &region, &s, Stop::NEVER).unwrap();
    eprintln!("questions asked: {}", counted.report());
    // The last word stays with the exact faces: every move checked on them.
    let t1 = std::time::Instant::now();
    if std::env::var("GP_VERIFY").is_ok() {
        let bad = verify(&part, &stack, None, &got.moves, None, 0.5 * tol, Stop::NEVER);
        eprintln!("exact verify of the result: {:.1} s, {:?}", t1.elapsed().as_secs_f64(), bad);
    }
    let mut kinds = std::collections::BTreeMap::new();
    for f in &got.findings {
        *kinds.entry(format!("{:?}", f.kind).chars().take(20).collect::<String>()).or_insert(0) += 1;
    }
    eprintln!("steep&shallow: {:.1} s, {} moves, findings {kinds:?}", t0.elapsed().as_secs_f64(), got.moves.len());
    // What was cut: passes (stretches of feed moves between rapids), feed length, arcs, and how
    // much of the plate's top and steep sides the cutting moves visit (a 1 mm grid of XY, and Z).
    let (mut passes, mut len, mut arcs, mut lines, mut cutting) = (0, 0.0, 0, 0, false);
    let mut at: Option<[f64; 3]> = None;
    let mut seen = std::collections::BTreeSet::new();
    let mut by_z = std::collections::BTreeMap::new();
    for m in &got.moves {
        let feed = !matches!(m.kind, MoveKind::Rapid);
        if feed && !cutting {
            passes += 1;
        }
        cutting = feed;
        if feed && let Some(a) = at {
            let d = ((m.to[0] - a[0]).det_powi(2) + (m.to[1] - a[1]).det_powi(2) + (m.to[2] - a[2]).det_powi(2)).sqrt();
            len += d;
            if matches!(m.kind, MoveKind::Arc { .. }) {
                arcs += 1
            } else {
                lines += 1
            }
            let n = (d / 0.5).ceil().max(1.0) as usize;
            for k in 0..=n {
                let u = k as f64 / n as f64;
                let p = [a[0] + u * (m.to[0] - a[0]), a[1] + u * (m.to[1] - a[1]), a[2] + u * (m.to[2] - a[2])];
                seen.insert(((p[0]).floor() as i64, (p[1]).floor() as i64));
                *by_z.entry((p[2] * 2.0).round() as i64).or_insert(0usize) += 1;
            }
        }
        at = Some(m.to);
    }
    eprintln!("passes {passes}, feed length {len:.0} mm, lines {lines}, arcs {arcs}, 1 mm squares visited {}", seen.len());
    eprintln!("samples by height (0.5 mm): {by_z:?}");
}

#[test]
#[ignore = "speed bench (scratch)"]
fn speed_bench() {
    use solidcraft_cam_surface::search::{check_move, drop, fits};
    let body = notched_plate();
    let rec = body.record();
    let mut kinds = std::collections::BTreeMap::new();
    for f in &rec.faces {
        let k = format!("{:?}", f.surface).chars().take_while(|c| c.is_alphanumeric()).collect::<String>();
        *kinds.entry(k).or_insert(0) += 1;
    }
    let t = std::time::Instant::now();
    let part = Part3d::read(&[rec], &Frame::IDENTITY).unwrap();
    eprintln!("faces {} kinds {kinds:?} patches {} read {:.3} s", rec.faces.len(), part.patches.len(), t.elapsed().as_secs_f64());
    let stack = ball(3.175);
    let tol = 0.005;
    let mut n = 0;
    let t = std::time::Instant::now();
    let mut zs = Vec::new();
    for i in 0..100 {
        for j in 0..75 {
            let (x, y) = (i as f64 + 0.3, j as f64 + 0.3);
            let d = drop(&part, &stack, x, y, tol, Stop::NEVER).unwrap();
            zs.push(d.z.unwrap_or(-17.0));
            n += 1;
        }
    }
    let dt = t.elapsed().as_secs_f64();
    eprintln!("drop: {n} in {dt:.2} s = {:.1} us each", dt / n as f64 * 1e6);
    let t = std::time::Instant::now();
    let mut k = 0;
    for i in 0..100 {
        for j in 0..75 {
            let (x, y) = (i as f64 + 0.3, j as f64 + 0.3);
            let z = zs[i * 75 + j];
            let _ = fits(&part, &stack, x, y, z + 0.0003, 0.0003, Stop::NEVER).unwrap();
            k += 1;
        }
    }
    let dt = t.elapsed().as_secs_f64();
    eprintln!("fits near contact tol .0003: {k} in {dt:.2} s = {:.1} us each", dt / k as f64 * 1e6);
    let t = std::time::Instant::now();
    let mut m = 0;
    for i in 0..99 {
        for j in (0..75).step_by(5) {
            let a = [i as f64 + 0.3, j as f64 + 0.3, zs[i * 75 + j] + 0.01];
            let b = [i as f64 + 1.3, j as f64 + 0.3, zs[(i + 1) * 75 + j] + 0.01];
            let _ = check_move(&part, &stack, a, b, 0.003, Stop::NEVER).unwrap();
            m += 1;
        }
    }
    let dt = t.elapsed().as_secs_f64();
    eprintln!("check_move 1mm: {m} in {dt:.2} s = {:.1} us each", dt / m as f64 * 1e6);
}

fn facets_of(body: &solidcraft_kernel::Body, chord: f64) -> solidcraft_cam_surface::facets::Facets {
    let m = body.mesh(&solidcraft_kernel::MeshTolerance::chord(chord)).unwrap();
    solidcraft_cam_surface::facets::Facets::new(
        m.triangles.iter().map(|t| {
            (
                t.map(|i| {
                    let p = m.positions[i as usize];
                    [p.x, p.y, p.z]
                }),
                0,
            )
        }),
        chord,
    )
    .unwrap()
}

#[test]
#[ignore = "speed bench (scratch)"]
fn facets_bench() {
    use solidcraft_cam_surface::search::{MoveCheck, check_move, drop, fits};
    let body = notched_plate();
    let part = Part3d::read(&[body.record()], &Frame::IDENTITY).unwrap();
    for (name, stack) in [
        ("ball 3.175", ball(3.175)),
        ("flat 6.35", Stack::of(&tool(ToolKind::FlatEndMill, 6.35, 0.0), 0.0).unwrap()),
        ("bull 6.35 r0.8", Stack::of(&tool(ToolKind::BullNoseEndMill, 6.35, 0.8), 0.0).unwrap()),
    ] {
        let chord = 0.0025;
        let t = std::time::Instant::now();
        let f = facets_of(&body, chord);
        eprintln!("{name}: {} facets in {:.3} s", f.len(), t.elapsed().as_secs_f64());
        let pts: Vec<(f64, f64)> = (0..100).flat_map(|i| (0..75).map(move |j| (i as f64 + 0.31, j as f64 + 0.37))).collect();
        let t = std::time::Instant::now();
        let zs: Vec<Option<f64>> = pts.iter().map(|&(x, y)| f.drop_at(&stack, x, y).unwrap().z).collect();
        let dt = t.elapsed().as_secs_f64();
        eprintln!("  drop {:.2} us", dt / pts.len() as f64 * 1e6);
        let t = std::time::Instant::now();
        let ex: Vec<Option<f64>> = pts.iter().map(|&(x, y)| drop(&part, &stack, x, y, 0.001, Stop::NEVER).unwrap().z).collect();
        eprintln!("  exact drop (tol .001) {:.2} us", t.elapsed().as_secs_f64() / pts.len() as f64 * 1e6);
        let (mut lo, mut hi, mut miss) = (f64::MAX, f64::MIN, 0);
        for (k, (a, b)) in zs.iter().zip(&ex).enumerate() {
            match (a, b) {
                (Some(a), Some(b)) => {
                    if a - b < lo {
                        lo = a - b;
                    }
                    if a - b > 0.05 {
                        eprintln!("    far above at {:?}: facets {a:.4} exact {b:.4}", pts[k]);
                    }
                    hi = hi.max(a - b);
                }
                (None, None) => {}
                _ => miss += 1,
            }
        }
        eprintln!("  facets - exact: {lo:.5} .. {hi:.5} mm, one-sided {miss}");
        // The two-sided claim: the facets' height is no higher than the exact height of the tool
        // grown by twice the bound (the tool stands within 2 bounds of touching).
        let kind = if name.starts_with("ball") {
            (ToolKind::BallEndMill, 3.175, 3.175 / 2.0)
        } else if name.starts_with("flat") {
            (ToolKind::FlatEndMill, 6.35, 0.0)
        } else {
            (ToolKind::BullNoseEndMill, 6.35, 0.8)
        };
        let fat = Stack::of(&tool(kind.0, kind.1, kind.2), 2.0 * chord + 1e-6).unwrap();
        let mut over = f64::MIN;
        for (&(x, y), a) in pts.iter().zip(&zs).step_by(3) {
            if let (Some(a), Some(b)) = (a, drop(&part, &fat, x, y, 0.0005, Stop::NEVER).unwrap().z) {
                over = over.max(a - b);
            }
        }
        eprintln!("  facets - exact(tool grown by 2 bounds): at most {over:.5} mm (<= 0 wanted)");
        // fits just above / just below
        let t = std::time::Instant::now();
        let mut bad = 0;
        for (&(x, y), z) in pts.iter().zip(&zs) {
            let Some(z) = z else { continue };
            if f.fits_at(&stack, x, y, z + 1e-6).unwrap() != solidcraft_cam_surface::search::Fit::Proved {
                bad += 1;
            }
            if f.fits_at(&stack, x, y, z - 1e-6).unwrap() == solidcraft_cam_surface::search::Fit::Proved {
                bad += 1;
            }
        }
        eprintln!("  fits {:.2} us (pair), wrong {bad}", t.elapsed().as_secs_f64() / pts.len() as f64 * 1e6);
        let _ = fits;
        // moves along rows at the drop height + 0.02: compare with exact
        let mut pairs = Vec::new();
        for i in 0..99 {
            for j in 0..75 {
                if let (Some(za), Some(zb)) = (zs[i * 75 + j], zs[(i + 1) * 75 + j]) {
                    let (a, b) = (pts[i * 75 + j], pts[(i + 1) * 75 + j]);
                    pairs.push(([a.0, a.1, za + 0.02], [b.0, b.1, zb + 0.02]));
                }
            }
        }
        let t = std::time::Instant::now();
        let got: Vec<MoveCheck> = pairs.iter().map(|&(a, b)| f.move_clear(&stack, a, b).unwrap()).collect();
        eprintln!("  check_move {:.2} us", t.elapsed().as_secs_f64() / pairs.len() as f64 * 1e6);
        let t = std::time::Instant::now();
        let want: Vec<MoveCheck> = pairs.iter().map(|&(a, b)| check_move(&part, &stack, a, b, 0.002, Stop::NEVER).unwrap()).collect();
        eprintln!("  exact check_move {:.2} us", t.elapsed().as_secs_f64() / pairs.len() as f64 * 1e6);
        let mut tally = std::collections::BTreeMap::new();
        for (g, w) in got.iter().zip(&want) {
            *tally.entry(format!("facets {g:?} / exact {w:?}")).or_insert(0) += 1;
        }
        eprintln!("  {tally:?}");
        // a move called clear by facets, sampled finely against facet drops (self-consistency)
        let mut worst = 0.0f64;
        for (k, &(a, b)) in pairs.iter().enumerate().step_by(7) {
            if got[k] != MoveCheck::Clear {
                continue;
            }
            for s in 0..=20 {
                let u = s as f64 / 20.0;
                let p = [a[0] + u * (b[0] - a[0]), a[1] + u * (b[1] - a[1]), a[2] + u * (b[2] - a[2])];
                if let Some(z) = f.drop_at(&stack, p[0], p[1]).unwrap().z {
                    worst = worst.max(z - p[2]);
                }
            }
        }
        eprintln!("  clear moves: deepest sample below the facet drop {worst:.2e}");
    }
}

/// The fast part's promise (`facets.rs`): its tip height is never below the exact one, and no
/// higher than the exact height of the tool grown by twice the facets' bound.
#[test]
fn facets_stand_between_the_tool_and_the_tool_grown_by_two_bounds() {
    use solidcraft_cam_surface::search::drop;
    let body = notched_plate();
    let part = Part3d::read(&[body.record()], &Frame::IDENTITY).unwrap();
    let bound = 0.0025;
    let facets = facets_of(&body, bound);
    let exact_tol = 0.0005;
    for (kind, d, corner) in [(ToolKind::BallEndMill, 3.175, 3.175 / 2.0), (ToolKind::FlatEndMill, 6.35, 0.0), (ToolKind::BullNoseEndMill, 6.35, 0.8)]
    {
        let stack = Stack::of(&tool(kind, d, corner), 0.0).unwrap();
        let fat = Stack::of(&tool(kind, d, corner), 2.0 * bound + 1e-6).unwrap();
        for i in 0..20 {
            for j in 0..15 {
                // Spread over the plate, off any tidy spacing.
                let (x, y) = (-1.0 + i as f64 * 5.137, -1.0 + j as f64 * 5.219);
                let got = facets.drop_at(&stack, x, y).unwrap().z;
                let low = drop(&part, &stack, x, y, exact_tol, Stop::NEVER).unwrap();
                let high = drop(&part, &fat, x, y, exact_tol, Stop::NEVER).unwrap();
                match (got, low.z) {
                    // The exact answer may itself stand its tolerance above the true height.
                    (Some(g), Some(l)) => assert!(g >= l - exact_tol, "{kind:?} at ({x}, {y}): facets {g} below exact {l}"),
                    (None, Some(l)) => panic!("{kind:?} at ({x}, {y}): facets found nothing, exact {l}"),
                    _ => {}
                }
                if let (Some(g), Some(h), true) = (got, high.z, high.settled) {
                    assert!(g <= h + 1e-9, "{kind:?} at ({x}, {y}): facets {g} above the grown tool's {h}");
                }
            }
        }
    }
}

/// A surface that counts its questions and the time they take (summed over threads).
#[derive(Debug)]
struct Counted<'a> {
    inner: &'a dyn solidcraft_cam_surface::search::Surface,
    n: [std::sync::atomic::AtomicU64; 3],
    ns: [std::sync::atomic::AtomicU64; 3],
}

impl Counted<'_> {
    fn tick<T>(&self, k: usize, f: impl FnOnce() -> T) -> T {
        let t = std::time::Instant::now();
        let v = f();
        self.n[k].fetch_add(1, Ordering::Relaxed);
        self.ns[k].fetch_add(t.elapsed().as_nanos() as u64, Ordering::Relaxed);
        v
    }
    fn report(&self) -> String {
        ["drop", "fits", "check_move"]
            .iter()
            .enumerate()
            .map(|(k, name)| {
                let (n, ns) = (self.n[k].load(Ordering::Relaxed), self.ns[k].load(Ordering::Relaxed));
                format!("{name} {n} x {:.1} us = {:.2} s", ns as f64 / n.max(1) as f64 / 1e3, ns as f64 / 1e9)
            })
            .collect::<Vec<_>>()
            .join(", ")
    }
}

impl solidcraft_cam_surface::search::Surface for Counted<'_> {
    fn drop(&self, stack: &Stack, x: f64, y: f64, tolerance: f64, stop: Stop) -> Result<solidcraft_cam_surface::search::Drop, SurfaceError> {
        self.tick(0, || self.inner.drop(stack, x, y, tolerance, stop))
    }
    fn fits(&self, stack: &Stack, x: f64, y: f64, z: f64, tolerance: f64, stop: Stop) -> Result<solidcraft_cam_surface::search::Fit, SurfaceError> {
        self.tick(1, || self.inner.fits(stack, x, y, z, tolerance, stop))
    }
    fn check_move(
        &self,
        stack: &Stack,
        a: [f64; 3],
        b: [f64; 3],
        resolve: f64,
        stop: Stop,
    ) -> Result<solidcraft_cam_surface::search::MoveCheck, SurfaceError> {
        self.tick(2, || self.inner.check_move(stack, a, b, resolve, stop))
    }
    fn bounds(&self) -> Option<solidcraft_cam_surface::Box3> {
        self.inner.bounds()
    }
    fn drop_touching(
        &self,
        stack: &Stack,
        x: f64,
        y: f64,
        tolerance: f64,
        stop: Stop,
    ) -> Result<solidcraft_cam_surface::search::Touching, SurfaceError> {
        self.tick(0, || self.inner.drop_touching(stack, x, y, tolerance, stop))
    }
}

/// The facets' safety stands on every point of a true face lying within the bound of some facet
/// (`facets.rs`). Asked of the mesher's own output, not assumed from the chord: points sampled
/// densely over each face (inside as well as on its edges, inside its trim) of every kind of face
/// a part brings (Verify Vera on #582).
#[allow(clippy::print_stderr)]
fn true_points_within_the_bound(body: &solidcraft_kernel::Body, asked: f64, what: &str) -> Vec<(String, usize, f64)> {
    use solidcraft_cam_surface::facets::meshed_bound;
    use solidcraft_cam_surface::trim::winding;
    let bound = meshed_bound(asked, body.size());
    let m = ok(body.mesh(&solidcraft_kernel::MeshTolerance::chord(asked)));
    let tris: Vec<[[f64; 3]; 3]> = m
        .triangles
        .iter()
        .map(|t| {
            t.map(|i| {
                let p = m.positions[i as usize];
                [p.x, p.y, p.z]
            })
        })
        .collect();
    // Triangles binned by the cells their boxes (grown by the bound) touch.
    let cell = 0.5;
    let key = |v: f64| (v / cell).floor() as i64;
    let mut bins: std::collections::HashMap<[i64; 3], Vec<usize>> = std::collections::HashMap::new();
    for (k, t) in tris.iter().enumerate() {
        let lo: [i64; 3] = std::array::from_fn(|a| key(t.iter().map(|p| p[a]).fold(f64::INFINITY, f64::min) - 2.0 * bound));
        let hi: [i64; 3] = std::array::from_fn(|a| key(t.iter().map(|p| p[a]).fold(f64::NEG_INFINITY, f64::max) + 2.0 * bound));
        for i in lo[0]..=hi[0] {
            for j in lo[1]..=hi[1] {
                for l in lo[2]..=hi[2] {
                    bins.entry([i, j, l]).or_default().push(k);
                }
            }
        }
    }
    let part = Part3d::read(&[body.record()], &Frame::IDENTITY).unwrap();
    assert!(part.unread.is_empty(), "{what}: every face read");
    let n = 24;
    let mut by_kind: Vec<(String, usize, f64)> = Vec::new();
    for fp in &part.patches {
        let kind = match solidcraft_kernel::face_surface_kind(body, fp.face) {
            solidcraft_kernel::FaceSurfaceKind::Analytic(s) => format!("{s:?}").split([' ', '{', '(']).next().unwrap_or("?").to_string(),
            other => format!("{other:?}"),
        };
        let trim = part.trims.get(fp.face).and_then(|t| t.as_ref());
        let [u0, v0, u1, v1] = fp.rect;
        for i in 0..=n {
            for j in 0..=n {
                let (s, t) = (f64::from(i) / f64::from(n), f64::from(j) / f64::from(n));
                let (u, v) = (u0 + s * (u1 - u0), v0 + t * (v1 - v0));
                // Only points of the face itself: inside its trim (a patch past the trim is not
                // the face, and an unsure winding is left out).
                match trim {
                    Some(t) if winding(t, u, v).is_some_and(|w| w != 0) => {}
                    _ => continue,
                }
                let Some(p) = fp.patch.point(s, t) else { continue };
                let near = bins.get(&[key(p[0]), key(p[1]), key(p[2])]).map_or(&[][..], Vec::as_slice);
                let d = near.iter().map(|&k| to_triangle(p, tris[k])).fold(f64::INFINITY, f64::min);
                assert!(
                    d <= bound * (1.0 + 1e-9),
                    "{what}: a point of face {} ({kind}) at {p:?} is {d:e} from the facets, past the bound {bound:e}",
                    fp.face
                );
                match by_kind.iter_mut().find(|(k, _, _)| *k == kind) {
                    Some(e) => {
                        e.1 += 1;
                        e.2 = e.2.max(d);
                    }
                    None => by_kind.push((kind.clone(), 1, d)),
                }
            }
        }
    }
    // On the trim lines too: the true edge's point nearest the middle of each piece of the
    // mesh's edge polylines (where a chord sags furthest from the curve it stands for).
    let all_edges: Vec<usize> = (0..body.record().edges.len()).collect();
    let mut on_edges = (0, 0.0_f64);
    for line in &m.edges {
        for w in line.windows(2) {
            let mid = Vec3::new(0.5 * (w[0].x + w[1].x), 0.5 * (w[0].y + w[1].y), 0.5 * (w[0].z + w[1].z));
            let Some(c) = ok(solidcraft_kernel::point_closest(mid, body, solidcraft_kernel::Members::Edges(&all_edges))) else { continue };
            let p = [c.to.x, c.to.y, c.to.z];
            let near = bins.get(&[key(p[0]), key(p[1]), key(p[2])]).map_or(&[][..], Vec::as_slice);
            let d = near.iter().map(|&k| to_triangle(p, tris[k])).fold(f64::INFINITY, f64::min);
            assert!(d <= bound * (1.0 + 1e-9), "{what}: a point of an edge at {p:?} is {d:e} from the facets, past the bound {bound:e}");
            on_edges = (on_edges.0 + 1, on_edges.1.max(d));
        }
    }
    assert!(on_edges.0 > 0, "{what}: points on the edges sampled");
    by_kind.push(("Edge".into(), on_edges.0, on_edges.1));
    for (k, count, worst) in &by_kind {
        eprintln!("  {what}: {k}: {count} points, farthest {:.3} of the bound", worst / bound);
    }
    by_kind
}

/// The distance from `p` to the triangle `t` (Ericson, Real-Time Collision Detection, 5.1.5).
fn to_triangle(p: [f64; 3], t: [[f64; 3]; 3]) -> f64 {
    let sub = |a: [f64; 3], b: [f64; 3]| [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
    let dot = |a: [f64; 3], b: [f64; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let at = |a: [f64; 3], d: [f64; 3], k: f64| [a[0] + k * d[0], a[1] + k * d[1], a[2] + k * d[2]];
    let [a, b, c] = t;
    let (ab, ac, ap) = (sub(b, a), sub(c, a), sub(p, a));
    let (d1, d2) = (dot(ab, ap), dot(ac, ap));
    let q = if d1 <= 0.0 && d2 <= 0.0 {
        a
    } else {
        let bp = sub(p, b);
        let (d3, d4) = (dot(ab, bp), dot(ac, bp));
        let cp = sub(p, c);
        let (d5, d6) = (dot(ab, cp), dot(ac, cp));
        let vc = d1 * d4 - d3 * d2;
        let vb = d5 * d2 - d1 * d6;
        let va = d3 * d6 - d5 * d4;
        if d3 >= 0.0 && d4 <= d3 {
            b
        } else if d6 >= 0.0 && d5 <= d6 {
            c
        } else if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
            at(a, ab, d1 / (d1 - d3))
        } else if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
            at(a, ac, d2 / (d2 - d6))
        } else if va <= 0.0 && (d4 - d3) >= 0.0 && (d5 - d6) >= 0.0 {
            at(b, sub(c, b), (d4 - d3) / ((d4 - d3) + (d5 - d6)))
        } else {
            let den = 1.0 / (va + vb + vc);
            let (v, w) = (vb * den, vc * den);
            at(at(a, ab, v), ac, w)
        }
    };
    let d = sub(p, q);
    dot(d, d).sqrt()
}

#[test]
fn every_point_of_a_true_face_is_within_the_bound_of_a_facet() {
    use solidcraft_kernel_api::record::{Loop2, Plane, Vec2};
    let asked = 0.00127;
    let mut kinds: Vec<String> = Vec::new();
    let mut seen = |found: Vec<(String, usize, f64)>| kinds.extend(found.into_iter().map(|(k, _, _)| k));
    // Planes, a cylinder (the boss and the block's wall fillet) and tori (the boss's base fillet).
    seen(true_points_within_the_bound(&boss_and_block_body(), asked, "boss and block"));
    seen(true_points_within_the_bound(&ok(solidcraft_kernel::sphere(Vec3::ZERO, 6.0)), asked, "sphere"));
    // A frustum: two circles lofted (a cone), and three circles of unequal steps (a B-spline).
    let at = |z: f64| Plane { origin: Vec3::new(0.0, 0.0, z), ..Plane::XY };
    let circle = |r: f64| Loop2::circle(Vec2::new(0.0, 0.0), r);
    seen(true_points_within_the_bound(&ok(solidcraft_kernel::loft(&[(at(0.0), circle(8.0)), (at(6.0), circle(5.0))])), asked, "frustum"));
    seen(true_points_within_the_bound(
        &ok(solidcraft_kernel::loft(&[(at(0.0), circle(8.0)), (at(4.0), circle(10.0)), (at(11.0), circle(5.0))])),
        asked,
        "three-circle loft",
    ));
    // A cone: the top rim of a round boss chamfered.
    let boss = ok(solidcraft_kernel::cylinder(Vec3::ZERO, Vec3::new(0.0, 0.0, 1.0), 8.0, 10.0));
    seen(true_points_within_the_bound(&ok(solidcraft_kernel::chamfer(&boss, &[Vec3::new(8.0, 0.0, 10.0)], 2.0)), asked, "chamfered boss"));
    for want in ["Plane", "Cylinder", "Cone", "Sphere", "Torus", "Spline"] {
        assert!(kinds.iter().any(|k| k == want), "no {want} face was sampled: {kinds:?}");
    }
}

/// On a long body with a fine finish the mesher's floor (a millionth of the body) is coarser than
/// the chord asked: the facets' bound is the floor, and every true point is within it.
#[test]
fn on_a_long_body_the_facets_bound_is_the_meshers_floor() {
    use solidcraft_cam_surface::facets::{MESHER_FLOOR, meshed_bound};
    let asked = 0.00127;
    let rod = ok(solidcraft_kernel::cylinder(Vec3::ZERO, Vec3::new(1.0, 0.0, 0.0), 5.0, 1500.0));
    let bound = meshed_bound(asked, rod.size());
    assert!(rod.size() * MESHER_FLOOR > asked, "the rod is long enough for the floor to take over");
    assert!(bound >= rod.size() * MESHER_FLOOR && bound <= rod.size() * MESHER_FLOOR * (1.0 + 1e-5), "{bound}");
    // A small part keeps the chord asked.
    assert_eq!(meshed_bound(asked, 100.0), asked);
    true_points_within_the_bound(&rod, asked, "1.5 m rod");
}

/// How far the body's edges stand off the faces they bound (the engine's `edges_off_faces`, as
/// the test sees it): over every use of an edge by a face, the farthest the edge's curve (where
/// the mesher puts its nodes) is from the face's surface at the use's pcurve, at the same
/// parameter, and each vertex from that surface point at its end; and how many uses were measured.
fn edges_off_faces(body: &solidcraft_kernel::Body) -> (f64, usize) {
    use solidcraft_kernel_api::record::brep::Loop;
    let rec = body.record();
    let mut worst: f64 = 0.0;
    let mut n = 0;
    for face in &rec.faces {
        let s = solidcraft_kernel::probe::surface_eval(face.parameters()).unwrap();
        for lp in &face.loops {
            let Loop::Edges { edges } = lp else { continue };
            for oe in edges {
                let edge = &rec.edges[oe.edge as usize];
                let [t0, t1] = edge.interval;
                n += 1;
                let at = |t: f64| {
                    let c = solidcraft_kernel::curves::curve_point(edge.parameters(), t).unwrap();
                    let [u, v] = solidcraft_kernel::curves::pcurve_eval(&oe.pcurve, t).unwrap();
                    ([c.x, c.y, c.z], solidcraft_kernel::probe::surface_derivs(&s, u, v).unwrap().0)
                };
                let dist =
                    |a: [f64; 3], b: [f64; 3]| ((a[0] - b[0]) * (a[0] - b[0]) + (a[1] - b[1]) * (a[1] - b[1]) + (a[2] - b[2]) * (a[2] - b[2])).sqrt();
                // 4096 points along each use (finer than the engine's one per 0.5 mm on these
                // parts).
                let steps = 4096;
                for k in 0..=steps {
                    let (c, q) = at(t0 + (t1 - t0) * f64::from(k) / f64::from(steps));
                    worst = worst.max(dist(c, q));
                }
                // Each vertex against the nearer end: vertices need not run the interval's way.
                let (q0, q1) = (at(t0).1, at(t1).1);
                for &v in &edge.vertices {
                    let p = rec.vertices[v as usize].point;
                    worst = worst.max(dist(p, q0).min(dist(p, q1)));
                }
            }
        }
    }
    (worst, n)
}

/// `body` written to STEP with a stated uncertainty and read back (an imported part).
fn through_step(body: &solidcraft_kernel::Body, uncertainty: &str, edit: impl Fn(String) -> String) -> solidcraft_kernel::Body {
    let text = ok(solidcraft_kernel::step_export(&[body], "test"));
    let key = "UNCERTAINTY_MEASURE_WITH_UNIT(LENGTH_MEASURE(";
    let i = text.find(key).unwrap() + key.len();
    let j = i + text[i..].find(')').unwrap();
    let loose = edit(format!("{}{uncertainty}{}", &text[..i], &text[j..]));
    let mut read = ok(solidcraft_kernel::step_import(&loose));
    assert_eq!(read.bodies.len(), 1);
    read.bodies.remove(0).body
}

#[test]
#[ignore = "timing (scratch)"]
fn edge_node_timing() {
    let body = through_step(&notched_plate(), "0.01", |t| t);
    let t = std::time::Instant::now();
    let (worst, n) = edges_off_faces(&body);
    let took = t.elapsed().as_secs_f64();
    // The points the engine measures: one per 0.5 mm of each use, 32 at least.
    let rec = body.record();
    let mut points = 0;
    for face in &rec.faces {
        for lp in &face.loops {
            let solidcraft_kernel_api::record::brep::Loop::Edges { edges } = lp else { continue };
            for oe in edges {
                let e = &rec.edges[oe.edge as usize];
                let length = solidcraft_kernel::curves::arc_length(e.parameters(), Some(e.interval)).unwrap();
                points += ((length / 0.5).ceil() as usize).clamp(32, 4096) + 33;
            }
        }
    }
    #[allow(clippy::print_stderr)]
    {
        eprintln!(
            "plate via STEP 0.01: {n} edge uses, farthest {worst:e} mm, {:.3} s for {} points; the engine's {points} points about {:.4} s",
            took,
            n * 4097,
            took * points as f64 / (n * 4097) as f64
        );
    }
}

/// A round boss (radius 8, 10 high) read from STEP with a stated uncertainty of 0.01 mm, the
/// circle of its top rim moved `off` into the material across both faces it bounds (down from the
/// top and in from the side), with the vertex on it: an imported part whose edge does not lie on
/// its faces, inside what the file allows.
fn boss_with_its_rim_off(off: f64) -> solidcraft_kernel::Body {
    let c = ok(solidcraft_kernel::cylinder(Vec3::ZERO, Vec3::new(0.0, 0.0, 1.0), 8.0, 10.0));
    through_step(&c, "0.01", |t| {
        let rim = "#56=CIRCLE('',#55,8.0);";
        assert!(t.contains(rim), "the top rim is #56 on #55");
        let moved = t.replacen(rim, &format!("#56=CIRCLE('',#9998,{});", 8.0 - off), 1);
        // The rim's vertex (where the seam meets it) moves with it, so the face's loop closes.
        let vertex = "#26=CARTESIAN_POINT('',(6.5429455452638186,4.603244898081391,10.0));";
        assert!(moved.contains(vertex), "the rim's vertex is #26");
        let (dx, dy) = (0.817_868_193_157_977_3, 0.575_405_612_260_173_8);
        let moved = moved.replacen(vertex, &format!("#26=CARTESIAN_POINT('',({},{},{}));", dx * (8.0 - off), dy * (8.0 - off), 10.0 - off), 1);
        let end = moved.rfind("ENDSEC;").unwrap();
        format!(
            "{}#9998=AXIS2_PLACEMENT_3D('',#9999,#21,#20);\n#9999=CARTESIAN_POINT('',(0.0,0.0,{}));\n{}",
            &moved[..end],
            10.0 - off,
            &moved[end..]
        )
    })
}

/// The mesher puts an edge's nodes on the edge's own curve: on an imported part whose edge stands
/// off its faces, the facets beside it stand that far inside. Measured, the gap is added to the
/// facets' bound, and drops over the edge stay above the exact ones (Verify Vera on #582).
#[test]
fn an_edge_off_its_faces_is_measured_and_the_facets_keep_that_much_further_off() {
    use solidcraft_cam_surface::facets::{Facets, meshed_bound};
    use solidcraft_cam_surface::search::drop;
    let off = 0.004;
    let body = boss_with_its_rim_off(off);
    let asked = 0.00127;
    let m = ok(body.mesh(&solidcraft_kernel::MeshTolerance::chord(asked)));
    let (gap, uses) = edges_off_faces(&body);
    assert!(uses > 0, "edge uses found");
    assert!(gap >= 0.9 * off, "the edge's nodes stand {gap:e} off its faces, the rim was moved {off} each way");
    let bound = meshed_bound(asked, body.size()) + gap;
    let tris = m.triangles.iter().map(|t| {
        (
            t.map(|i| {
                let p = m.positions[i as usize];
                [p.x, p.y, p.z]
            }),
            0,
        )
    });
    let tris: Vec<([[f64; 3]; 3], usize)> = tris.collect();
    let facets = Facets::new(tris.clone(), bound).unwrap();
    // The same facets grown by the mesher's bound alone: these must dip below somewhere, or the
    // test would not be looking at the moved edge.
    let bare = Facets::new(tris, meshed_bound(asked, body.size())).unwrap();
    let mut dipped = 0;
    let part = Part3d::read(&[body.record()], &Frame::IDENTITY).unwrap();
    let stop = Stop::NEVER;
    for s in [ball(6.0), ball(1.0)] {
        for i in 0..=20 {
            for j in 0..=20 {
                let (x, y) = (-10.0 + f64::from(i), -10.0 + f64::from(j));
                let exact = drop(&part, &s, x, y, 1e-6, stop).unwrap().z;
                let fast = facets.drop_at(&s, x, y).unwrap().z;
                if let (Some(e), Some(f)) = (exact, fast) {
                    assert!(f >= e - 1e-9, "at ({x}, {y}) the facets drop to {f}, below the exact {e}");
                }
                if let (Some(e), Some(f)) = (exact, bare.drop_at(&s, x, y).unwrap().z) {
                    dipped += usize::from(f < e - 1e-9);
                }
            }
        }
    }
    assert!(dipped > 0, "without the measured gap some drop over the moved edge comes out low");
}

/// An open pass along a wall is cut to its ends where the tool, let down there, would come to rest
/// on the edge of a step under the wall: the step is not what the pass cuts. The passes were taken
/// for ones that only roll over that edge and left out, with nothing said (SurfCAM row 39,
/// 2026-12-24).
#[test]
fn a_pass_beside_a_wall_keeps_its_ends_over_a_step_lower_down() {
    let r = 5.0;
    let step = ok(solidcraft_kernel::box_solid(Vec3::new(-33.0, -22.5, 0.0), Vec3::new(33.0, 22.5, 8.0)));
    let block = ok(solidcraft_kernel::box_solid(Vec3::new(-30.0, -20.0, 0.0), Vec3::new(30.0, 20.0, 20.0)));
    let body = ok(solidcraft_kernel::ops::boolean(&step, &block, solidcraft_kernel::BoolOp::Union)).expect("block on its step");
    let part = Part3d::read(&[body.record()], &Frame::IDENTITY).unwrap();
    // The boundary cuts the block in two, so every pass is open, the wall across its end inside it.
    let half = vec![vec![[22.0, -30.0], [40.0, -30.0], [40.0, 30.0], [22.0, 30.0]]];
    for corner in [0.5, 1.5, r] {
        let kind = if corner == r { ToolKind::BallEndMill } else { ToolKind::BullNoseEndMill };
        let stack = Stack::of(&tool(kind, 2.0 * r, corner), 0.0).unwrap();
        let s = SteepShallow { top: 20.0, floor: 9.0, stepdown: 4.0, stepover: 4.0, ..settings() };
        let made = steep_shallow(&part, &stack, &half, &s, Stop::NEVER).unwrap();
        let cuts: Vec<_> = level_moves(&made.moves).into_iter().filter(|(a, _)| a[2] < 20.0 - corner).collect();
        let heights: std::collections::BTreeSet<i64> = cuts.iter().map(|(a, _)| (a[2] * 1e6).round() as i64).collect();
        assert!(heights.len() >= 2, "corner {corner}: {heights:?}");
        for z in heights {
            for y in -19..=19 {
                let (x, y) = (30.0 + r, f64::from(y));
                let near = |(a, b): &([f64; 3], [f64; 3])| {
                    (a[2] * 1e6).round() as i64 == z
                        && (a[0] - x).abs() < 0.1
                        && (b[0] - x).abs() < 0.1
                        && a[1].min(b[1]) < y + 0.1
                        && a[1].max(b[1]) > y - 0.1
                };
                assert!(cuts.iter().any(near), "corner {corner}, height {z}: uncut at X {x} Y {y}");
            }
        }
    }
}

/// A wall over a ledge lower down, .03 to .25 in wide, with a 1/2 in flat, bull and ball, inside a
/// boundary across the wall and in one past its corners: every pass runs the whole wall there. Such
/// open passes made nothing at all (Bill on the shop PC, 2026-12-24).
#[test]
fn every_pass_runs_the_whole_wall_over_a_ledge_of_any_width() {
    let r = 6.35;
    let bounds = |x: f64| vec![vec![[-x, -30.0], [x, -30.0], [x, -9.0], [-x, -9.0]]];
    for ledge in [0.03, 0.06, 0.12, 0.25].map(|inch| inch * 25.4) {
        let step = ok(solidcraft_kernel::box_solid(Vec3::new(-15.0 - ledge, -10.0 - ledge, 0.0), Vec3::new(15.0 + ledge, 10.0 + ledge, 6.35)));
        let block = ok(solidcraft_kernel::box_solid(Vec3::new(-15.0, -10.0, 0.0), Vec3::new(15.0, 10.0, 20.0)));
        let body = ok(solidcraft_kernel::ops::boolean(&step, &block, solidcraft_kernel::BoolOp::Union)).expect("block on its ledge");
        let part = Part3d::read(&[body.record()], &Frame::IDENTITY).unwrap();
        for corner in [0.0, 1.524, r] {
            let kind = match corner {
                0.0 => ToolKind::FlatEndMill,
                c if c < r => ToolKind::BullNoseEndMill,
                _ => ToolKind::BallEndMill,
            };
            let stack = Stack::of(&tool(kind, 2.0 * r, corner), 0.0).unwrap();
            let s = SteepShallow { top: 20.0, floor: 7.0, stepdown: 4.0, stepover: 4.0, tolerance: 0.05, ..settings() };
            for (x, reach) in [(8.0, 7.0), (25.0, 14.0)] {
                let made = steep_shallow(&part, &stack, &bounds(x), &s, Stop::NEVER).unwrap();
                // How far the passes run along the wall at Y -10 at each height, within `reach`.
                let mut along: std::collections::BTreeMap<i64, f64> = std::collections::BTreeMap::new();
                for (a, b) in level_moves(&made.moves) {
                    let on = |p: [f64; 3]| (p[1] + 10.0 + r).abs() < 0.2;
                    if on(a) && on(b) && a[2] < 20.0 - corner {
                        let (x0, x1) = (a[0].min(b[0]).max(-reach), a[0].max(b[0]).min(reach));
                        *along.entry((a[2] * 1e6).round() as i64).or_default() += (x1 - x0).max(0.0);
                    }
                }
                assert!(along.len() >= 2, "ledge {ledge}, corner {corner}, to {reach}: {along:?}");
                assert!(along.values().all(|l| *l > 2.0 * reach - 0.2), "ledge {ledge}, corner {corner}, to {reach}: {along:?}");
            }
        }
    }
}

/// Low links join the shallow part's passes only: the steep contours, the way between them and the
/// way up from the last of them come out move for move as without.
#[test]
fn low_links_leave_the_steep_contours_as_they_were() {
    use solidcraft_cam_model::MoveRole;
    let part = Part3d::read(&[ok(solidcraft_kernel::sphere(Vec3::ZERO, 20.0)).record()], &Frame::IDENTITY).unwrap();
    let stack = ball(6.0);
    let region = square(26.0);
    for share in [0.0, 0.3] {
        let set = SteepShallow { stepdown: 5.0, stepover: 5.0, ..band_settings(share) };
        let high = steep_shallow(&part, &stack, &region, &set, Stop::NEVER).unwrap();
        let low = steep_shallow(&part, &stack, &region, &SteepShallow { low_links: true, ..set }, Stop::NEVER).unwrap();
        verify(&part, &stack, Some(&region), &low.moves, None, fine(), Stop::NEVER).unwrap();
        // The steep part ends at the first marker after its own.
        let marks: Vec<usize> = (0..high.moves.len()).filter(|&i| matches!(high.moves[i].kind, MoveKind::Section { .. })).collect();
        let steep = marks.get(1).copied().expect("a steep and a shallow part");
        assert!(steep > 20, "{marks:?}");
        // With the marker, the lift, the way across and the way down after it.
        assert_eq!(low.moves[..steep + 4], high.moves[..steep + 4]);
        assert!(high.moves.iter().all(|m| m.role != MoveRole::Link));
        let hops = low.moves.iter().filter(|m| m.role == MoveRole::Link).count();
        assert!(hops > 5, "{hops} moves of low hops");
        assert_eq!(low.findings, high.findings);
        let cuts = |moves: &[Move]| moves.iter().filter(|m| m.kind != MoveKind::Rapid).cloned().collect::<Vec<_>>();
        assert_eq!(cuts(&low.moves), cuts(&high.moves));
    }
}
