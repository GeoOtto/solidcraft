//! Steep and shallow finishing on exact faces (plan `cam-plan/Plan - 3D steep and shallow
//! (2026-12-06).md`).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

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
    2.0 * 0.5 * TOL * 45f64.to_radians().sin()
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
        taper_angle: None,
        flutes: 2,
        thread_pitch: None,
        material: None,
        coolant: Coolant::Flood,
        manual_tool_change: false,
        holder: None,
        presets: vec![],
        extra: Default::default(),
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
            let n = ((q[0] - p[0]).hypot(q[1] - p[1]).max((q[2] - p[2]).abs()) / 0.005).ceil().max(1.0) as usize;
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
            && (m.to[0] - p[0]).hypot(m.to[1] - p[1]) > 0.0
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
        let rho = x.hypot(y);
        if rho < s + r { (((s + r).powi(2) - rho * rho).sqrt() - r).max(0.0) } else { 0.0 }
    };
    for p in densely(&plan.moves) {
        assert!(p[2] >= truth(p[0], p[1]) - 1e-9, "below the sphere at {p:?}: {}", truth(p[0], p[1]));
    }
    verify(&part, &stack, Some(&region), &plan.moves, None, fine(), Stop::NEVER).unwrap();
    assert!(!plan.findings.iter().any(|f| matches!(f.kind, FindingKind::Unreached)), "{:?}", plan.findings);

    // Contours: level moves on the steep part (below where the tip-height slope passes 45°, at
    // z + r = (s + r) cos 45°), each end at the exact contour's distance from the axis, never
    // inside it and within the tolerance.
    let steep_top = (s + r) * 45f64.to_radians().cos() - r;
    let mut contour = 0;
    let mut shallow = 0;
    for (a, b) in level_moves(&plan.moves) {
        if a[2] < steep_top - 1e-6 && a[2] > 1e-9 {
            contour += 1;
            for p in [a, b] {
                let want = ((s + r).powi(2) - (p[2] + r).powi(2)).sqrt();
                let rho = p[0].hypot(p[1]);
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
            && (m.to[0] - p[0]).hypot(m.to[1] - p[1]) > 0.0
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
                let gap = (p[0].hypot(p[1]).powi(2) + (p[2] + r).powi(2)).sqrt() - (s + r);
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
                let rho = p[0].hypot(p[1]);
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
    let (sn, cs) = 30f64.to_radians().sin_cos();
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
            && (m.to[0] - p[0]).hypot(m.to[1] - p[1]) > 1e-9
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
            let rho = ra[0].hypot(ra[1]);
            if !(15.0..20.0).contains(&rho) || ra[0] > 10.0 {
                continue;
            }
            let along = (rb[0] - ra[0]).hypot(rb[1] - ra[1]);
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
            (open(*a) || open(*b)) && (dx - dy).abs() < 1e-6 * dx.hypot(dy).max(1.0)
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
            && (m.to[0] - p[0]).hypot(m.to[1] - p[1]) > 1e-9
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
                let r = m[0].hypot(m[1]);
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
    assert!(ends.iter().any(|p| p[0].hypot(p[1]) > 7.0 && p[0].hypot(p[1]) < 8.5 && (p[2] - 8.0).abs() < 0.05), "the top's rim is not reached");
    assert!(ends.iter().any(|p| p[0].hypot(p[1]) > 12.9 && p[0].hypot(p[1]) < 14.0 && p[2].abs() < 0.05), "the wall's foot is not reached");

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

/// A pocket 30 x 20, 6 deep, R2 upright corners, its floor meeting the walls sharp.
fn sharp_pocket() -> Part3d {
    Part3d::read(&[sharp_pocket_body().record()], &Frame::IDENTITY).unwrap()
}

fn sharp_pocket_body() -> solidcraft_kernel::Body {
    use solidcraft_kernel::BoolOp;
    let block = ok(solidcraft_kernel::box_solid(Vec3::new(-30.0, -25.0, -15.0), Vec3::new(30.0, 25.0, 0.0)));
    let pocket = ok(solidcraft_kernel::box_solid(Vec3::new(-15.0, -10.0, -6.0), Vec3::new(15.0, 10.0, 1.0)));
    let cut = ok(solidcraft_kernel::ops::boolean(&block, &pocket, BoolOp::Cut)).expect("the pocket");
    let corners: Vec<(Vec3, f64)> =
        [(-15.0, -10.0), (15.0, -10.0), (15.0, 10.0), (-15.0, 10.0)].iter().map(|&(x, y)| (Vec3::new(x, y, -3.0), 2.0)).collect();
    ok(solidcraft_kernel::fillet_radii(&cut, &corners))
}

/// Rest finishing (plan part B): after a 10 mm ball, a 3 mm ball cuts only where the big ball
/// could not reach (along the floor's creases and up the corners), not the open floor or the
/// walls' tops, and leaves no gap there.
#[test]
fn rest_finishing_cuts_only_where_the_earlier_ball_could_not_reach() {
    use solidcraft_cam_surface::rest::{Earlier, Rest};
    let part = sharp_pocket();
    let big = ball(10.0);
    let small = ball(3.0);
    let region = vec![vec![[-14.5, -9.5], [14.5, -9.5], [14.5, 9.5], [-14.5, 9.5]]];
    let set = SteepShallow { stepdown: 0.5, stepover: 0.5, floor: -20.0, ..settings() };
    let rest = Rest {
        earlier: vec![Earlier { part: &part, stack: &big, frame: Frame::IDENTITY, region: Vec::new(), stock: 0.0, complete: true }],
        frame: Frame::IDENTITY,
        stock: 0.0,
    };
    let started = std::time::Instant::now();
    let plan = solidcraft_cam_surface::steep::steep_shallow_rest(&part, &small, &region, &set, &rest, Stop::NEVER).unwrap();
    eprintln!("rest op: {:.1} s, {} moves", started.elapsed().as_secs_f64(), plan.moves.len());
    verify(&part, &small, Some(&region), &plan.moves, None, fine(), Stop::NEVER).unwrap();
    assert!(!plan.findings.iter().any(|f| matches!(f.kind, FindingKind::Unreached)), "a gap: {:?}", plan.findings);
    let full = steep_shallow(&part, &small, &region, &set, Stop::NEVER).unwrap();
    let cut_length = |moves: &[Move]| {
        let mut at: Option<[f64; 3]> = None;
        let mut l = 0.0;
        for m in moves {
            if let Some(p) = at
                && m.kind == MoveKind::Linear
            {
                l += (m.to[0] - p[0]).hypot(m.to[1] - p[1]);
            }
            at = Some(m.to);
        }
        l
    };
    let (mine, whole) = (cut_length(&plan.moves), cut_length(&full.moves));
    eprintln!("cut length: rest {mine:.0} mm, the whole op {whole:.0} mm");
    // Every cut stands near a crease: within reach of a wall (the big ball's radius, the small
    // one's, a stepover to grow and a margin) and low (the big ball reaches the walls' tops).
    let to_wall = |p: [f64; 3]| (15.0 - p[0].abs()).min(10.0 - p[1].abs());
    let mut at: Option<[f64; 3]> = None;
    let mut cuts = 0;
    for m in &plan.moves {
        if let (Some(p), MoveKind::Linear) = (at, &m.kind)
            && (m.to[0] - p[0]).hypot(m.to[1] - p[1]) > 1e-9
        {
            for q in [p, m.to] {
                assert!(to_wall(q) <= 5.0 + 1.5 + 0.5 + 0.6, "{q:?} is {} from a wall", to_wall(q));
                assert!(q[2] <= -6.0 + 5.0 + 0.5 + 0.6, "{q:?} high on a wall");
            }
            cuts += 1;
        }
        at = Some(m.to);
    }
    assert!(cuts > 20, "only {cuts} cutting moves");
    // Every floor spot the big ball cannot reach (closer than its radius to a wall, here along
    // the walls' middles) has a rest cut on the floor within half a stepover of it.
    let floor_cuts: Vec<[f64; 3]> = densely(&plan.moves).into_iter().filter(|p| (p[2] + 6.0).abs() < 0.05).collect();
    for d in [1.6, 2.5, 3.5, 4.5] {
        for spot in [[0.0, -10.0 + d], [0.0, 10.0 - d], [-15.0 + d, 0.0], [15.0 - d, 0.0], [7.0, -10.0 + d], [-7.0, 10.0 - d]] {
            let near = floor_cuts.iter().map(|q| (q[0] - spot[0]).hypot(q[1] - spot[1])).fold(f64::INFINITY, f64::min);
            assert!(near <= 0.5 * set.stepover + 0.05, "{spot:?} left: nearest floor cut {near:.2} away");
        }
    }
    // A small pocket: most of its floor is within the big ball's reach of a wall.
    assert!(mine < 0.8 * whole, "rest cuts {mine:.0} mm, the whole op {whole:.0}");
}

/// The earlier operation in another frame (here turned 30 degrees about Z, so it reaches the same
/// ground) gives the same rest as in this one: points and normals go between the frames.
#[test]
fn rest_reads_an_earlier_operation_in_its_own_frame() {
    use solidcraft_cam_surface::rest::{Earlier, Rest};
    let body = sharp_pocket_body();
    let part = Part3d::read(&[body.record()], &Frame::IDENTITY).unwrap();
    let (c, s30) = (30f64.to_radians().cos(), 30f64.to_radians().sin());
    let turned = Frame::new([1.0, 2.0, 0.0], [c, s30, 0.0], [0.0, 0.0, 1.0]).unwrap();
    let there = Part3d::read(&[body.record()], &turned).unwrap();
    let big = ball(10.0);
    let small = ball(3.0);
    let region = vec![vec![[-14.5, -9.5], [14.5, -9.5], [14.5, 9.5], [-14.5, 9.5]]];
    let set = SteepShallow { stepdown: 1.0, stepover: 1.0, floor: -20.0, ..settings() };
    let run = |earlier: Earlier| {
        let rest = Rest { earlier: vec![earlier], frame: Frame::IDENTITY, stock: 0.0 };
        solidcraft_cam_surface::steep::steep_shallow_rest(&part, &small, &region, &set, &rest, Stop::NEVER).unwrap()
    };
    let here = run(Earlier { part: &part, stack: &big, frame: Frame::IDENTITY, region: Vec::new(), stock: 0.0, complete: true });
    let away = run(Earlier { part: &there, stack: &big, frame: turned, region: Vec::new(), stock: 0.0, complete: true });
    let length = |moves: &[Move]| densely(moves).len();
    let (a, b) = (length(&here.moves) as f64, length(&away.moves) as f64);
    assert!((a - b).abs() <= 0.02 * a.max(b), "{a} vs {b}");
    // An earlier operation that left more stock leaves everything.
    let thick = run(Earlier { part: &part, stack: &big, frame: Frame::IDENTITY, region: Vec::new(), stock: 0.2, complete: true });
    assert_eq!(thick, steep_shallow(&part, &small, &region, &set, Stop::NEVER).unwrap());
}

/// Pictures for George (not a check): the sharp pocket finished with a 10 mm ball, the 3 mm ball
/// over everything, and the 3 mm ball as rest only, as JSON moves to `$REST_PICTURES`.
#[test]
#[ignore]
fn rest_pictures() {
    use solidcraft_cam_surface::rest::{Earlier, Rest};
    let Ok(dir) = std::env::var("REST_PICTURES") else { return };
    let body = sharp_pocket_body();
    let part = Part3d::read(&[body.record()], &Frame::IDENTITY).unwrap();
    let mesh = body.mesh(&solidcraft_kernel::MeshTolerance::chord(0.05)).unwrap();
    let pts: Vec<[f64; 3]> = mesh.positions.iter().map(|p| [p.x, p.y, p.z]).collect();
    std::fs::write(format!("{dir}/rest-mesh.json"), serde_json::json!({"points": pts, "triangles": mesh.triangles}).to_string()).unwrap();
    let region = vec![vec![[-14.5, -9.5], [14.5, -9.5], [14.5, 9.5], [-14.5, 9.5]]];
    let (big, small) = (ball(10.0), ball(3.0));
    let set = SteepShallow { stepdown: 0.5, stepover: 0.5, floor: -20.0, ..settings() };
    let rest = Rest {
        earlier: vec![Earlier { part: &part, stack: &big, frame: Frame::IDENTITY, region: Vec::new(), stock: 0.0, complete: true }],
        frame: Frame::IDENTITY,
        stock: 0.0,
    };
    let write = |name: &str, plan: &solidcraft_cam_surface::parallel::Planned, secs: f64| {
        let moves: Vec<serde_json::Value> = plan.moves.iter().map(|m| serde_json::json!({"kind": format!("{:?}", m.kind), "to": m.to})).collect();
        let gaps = plan.findings.iter().filter(|f| matches!(f.kind, FindingKind::Unreached)).count();
        std::fs::write(format!("{dir}/{name}.json"), serde_json::json!({"moves": moves, "unreached": gaps, "seconds": secs}).to_string()).unwrap();
    };
    let timed = |f: &dyn Fn() -> solidcraft_cam_surface::parallel::Planned| {
        let t = std::time::Instant::now();
        let p = f();
        (p, t.elapsed().as_secs_f64())
    };
    let (p, t) = timed(&|| steep_shallow(&part, &big, &region, &set, Stop::NEVER).unwrap());
    write("rest-big", &p, t);
    let (p, t) = timed(&|| steep_shallow(&part, &small, &region, &set, Stop::NEVER).unwrap());
    write("rest-small-all", &p, t);
    let (p, t) = timed(&|| solidcraft_cam_surface::steep::steep_shallow_rest(&part, &small, &region, &set, &rest, Stop::NEVER).unwrap());
    write("rest-small", &p, t);
}
