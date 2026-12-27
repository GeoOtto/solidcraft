//! Flow finishing (aka Flowline) on exact faces: passes along the picked faces' own lines.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use solidcraft_cam_model::{Coolant, CutDirection, FindingKind, MoveKind, Tool, ToolKind};
use solidcraft_cam_par::with_threads;
use solidcraft_cam_surface::facets::Facets;
use solidcraft_cam_surface::flow::{
    Cutters, Flow, FlowAlong, FlowFace, HELD_NOTE, MAX_LINES_PER_FACE, SHORT, STOPS_NOTE, UNDERCUT_NOTE, cutter_of, face_for_tip, flow, lines_on,
    lowest_tip, outward_faces,
};
use solidcraft_cam_surface::{Frame, Offset, Part3d, Stack, Stop};
use solidcraft_kernel_api::record::brep::Surface;
use solidcraft_kernel_api::record::{Loop2, Plane, Seg2, Vec2, Vec3};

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
        flute_length: 30.0,
        shoulder_length: 35.0,
        body_length: 50.0,
        overall_length: 85.0,
        shaft_diameter: d,
        neck_diameter: None,
        taper_angle: None,
        flutes: 2,
        thread_pitch: None,
        centre_cutting: None,
        thread_teeth: None,
        profile_angle: None,
        tip_diameter: None,
        material: None,
        coolant: Coolant::Flood,
        shaft: Vec::new(),
        source: None,
        manual_tool_change: false,
        holder: None,
        presets: vec![],
        extra: Default::default(),
    }
}

fn ok<T>(r: solidcraft_kernel::Result<T>) -> T {
    match r {
        Ok(v) => v,
        Err(e) => panic!("{e}"),
    }
}

fn settings(stepover: f64, along: FlowAlong) -> Flow {
    Flow {
        along,
        stepover,
        cusp: None,
        extension: 0.0,
        floor: -100.0,
        tolerance: TOL,
        link_z: 50.0,
        plunge_from: 2.0,
        direction: CutDirection::Both,
        feed: 1000.0,
        plunge_feed: 300.0,
        smoothing: None,
    }
}

/// The body as facets no more than an eighth of the tolerance off, as the app cuts it.
fn facets_of(body: &solidcraft_kernel::Body) -> Facets {
    facets_of_all(&[body])
}

fn facets_of_all(bodies: &[&solidcraft_kernel::Body]) -> Facets {
    let chord = 0.125 * TOL;
    let mut all = Vec::new();
    for body in bodies {
        let m = body.mesh(&solidcraft_kernel::MeshTolerance::chord(chord)).unwrap();
        let corner = |i: u32| {
            let p = m.positions[i as usize];
            [p.x, p.y, p.z]
        };
        all.extend(m.triangles.iter().map(|t| (t.map(corner), 0)));
    }
    Facets::new(all, chord).unwrap()
}

/// The body read, with the faces whose surface `which` picks as flow faces.
fn picked(body: &solidcraft_kernel::Body, which: impl Fn(&Surface) -> bool) -> (Part3d, Vec<FlowFace>) {
    let rec = body.record();
    let part = Part3d::read(&[rec], &Frame::IDENTITY).unwrap();
    let out = outward_faces(&[rec]);
    let faces: Vec<FlowFace> =
        rec.faces.iter().enumerate().filter(|(_, f)| which(&f.surface)).map(|(i, _)| FlowFace { face: i, outward: out[i] }).collect();
    assert!(!faces.is_empty(), "no face picked");
    (part, faces)
}

fn dist(a: [f64; 3], b: [f64; 3]) -> f64 {
    ((a[0] - b[0]) * (a[0] - b[0]) + (a[1] - b[1]) * (a[1] - b[1]) + (a[2] - b[2]) * (a[2] - b[2])).sqrt()
}

/// How far `p` stands from the line `l`.
fn off(p: [f64; 3], l: &[[f64; 3]]) -> f64 {
    l.windows(2)
        .map(|w| {
            let (a, b) = (w[0], w[1]);
            let ab = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
            let ll = ab[0] * ab[0] + ab[1] * ab[1] + ab[2] * ab[2];
            let t = if ll > 0.0 { (((p[0] - a[0]) * ab[0] + (p[1] - a[1]) * ab[1] + (p[2] - a[2]) * ab[2]) / ll).clamp(0.0, 1.0) } else { 0.0 };
            dist(p, [a[0] + ab[0] * t, a[1] + ab[1] * t, a[2] + ab[2] * t])
        })
        .fold(f64::INFINITY, f64::min)
}

/// The widest gap between a line and the next one.
fn worst_gap(lines: &[Vec<[f64; 3]>]) -> f64 {
    lines.windows(2).map(|w| w[0].iter().map(|&p| off(p, &w[1])).fold(0.0, f64::max)).fold(0.0, f64::max)
}

fn ball_stack(d: f64) -> Stack {
    Stack::of(&tool(ToolKind::BallEndMill, d, d / 2.0), 0.0).unwrap()
}

/// The moves of a run as plain numbers, for comparing runs exactly.
fn bits(moves: &[solidcraft_cam_model::Move]) -> Vec<[u64; 3]> {
    moves.iter().map(|m| m.to.map(f64::to_bits)).collect()
}

#[test]
fn on_a_flat_face_the_passes_are_straight_and_no_farther_apart_than_the_stepover() {
    let body = ok(solidcraft_kernel::box_solid(Vec3::new(0.0, 0.0, 0.0), Vec3::new(40.0, 20.0, 10.0)));
    let (part, faces) = picked(&body, |s| matches!(s, Surface::Plane { .. } | Surface::PlaneThrough { .. }));
    let stack = ball_stack(6.0);
    let cutter = Cutters::one(cutter_of(&stack, 0).unwrap());
    // The top face: the one whose points stand at z 10.
    let top: Vec<FlowFace> = faces
        .iter()
        .copied()
        .filter(|f| {
            part.patches.iter().filter(|p| p.face == f.face).all(|p| (p.bounds.min[2] - 10.0).abs() < 1e-9 && (p.bounds.max[2] - 10.0).abs() < 1e-9)
        })
        .collect();
    assert_eq!(top.len(), 1);
    for along in [FlowAlong::U, FlowAlong::V, FlowAlong::Longer] {
        let s = settings(1.5, along);
        let lines = lines_on(&part, top[0], &s, &cutter);
        assert!(lines.len() >= 2, "{along:?}");
        for l in &lines {
            for p in l {
                assert!((p[2] - 10.0).abs() < 1e-9);
            }
            let (a, b) = (l[0], l[l.len() - 1]);
            for p in l {
                let cross = (b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0]);
                assert!(cross.abs() / dist(a, b) < 1e-6, "a pass on a flat face is straight");
            }
        }
        let g = worst_gap(&lines);
        assert!(g <= 1.5 + 1e-6, "{along:?}: gap {g}");
        // The passes reach the face's edges all round.
        for (axis, most) in [(0, 40.0), (1, 20.0)] {
            let (lo, hi) = lines.iter().flatten().fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), p| (a.min(p[axis]), b.max(p[axis])));
            assert!(lo < 1e-3 && hi > most - 1e-3, "{along:?}: {lo}..{hi} of {most}");
        }
        assert!(g > 1.0, "{along:?}: no closer than needed ({g})");
        if along == FlowAlong::Longer {
            // The longer way on a 40 x 20 face runs along the 40.
            let (a, b) = (lines[0][0], lines[0][lines[0].len() - 1]);
            assert!((a[0] - b[0]).abs() > 30.0, "{a:?} {b:?}");
        }
    }
}

#[test]
fn round_a_fillet_the_passes_follow_the_round_and_keep_the_stepover() {
    let plate = ok(solidcraft_kernel::box_solid(Vec3::new(-30.0, -30.0, -5.0), Vec3::new(30.0, 30.0, 0.0)));
    let boss = ok(solidcraft_kernel::cylinder(Vec3::new(0.0, 0.0, -1.0), Vec3::new(0.0, 0.0, 1.0), 8.0, 9.0));
    let body = ok(solidcraft_kernel::ops::boolean(&plate, &boss, solidcraft_kernel::BoolOp::Union)).expect("plate and boss");
    let body = ok(solidcraft_kernel::fillet_radii(&body, &[(Vec3::new(8.0, 0.0, 8.0), 3.0)]));
    // The fillet: the face standing from z 5 to z 8.
    let rec = body.record();
    let part = Part3d::read(&[rec], &Frame::IDENTITY).unwrap();
    let out = outward_faces(&[rec]);
    let faces: Vec<FlowFace> = (0..rec.faces.len())
        .filter(|&i| {
            let b = part.patches.iter().filter(|p| p.face == i).map(|p| p.bounds).reduce(|a, b| a.union(&b));
            b.is_some_and(|b| (b.min[2] - 5.0).abs() < 1e-6 && (b.max[2] - 8.0).abs() < 1e-6)
        })
        .map(|face| FlowFace { face, outward: out[face] })
        .collect();
    assert_eq!(faces.len(), 1);
    let facets = facets_of(&body);
    let stack = ball_stack(4.0);
    let cutter = Cutters::one(cutter_of(&stack, 0).unwrap());
    let s = settings(0.5, FlowAlong::Longer);
    let lines = lines_on(&part, faces[0], &s, &cutter);
    assert!(lines.len() >= 9, "{}", lines.len());
    // Each pass runs round the boss at one height.
    for l in &lines {
        let (lo, hi) = l.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), p| (a.min(p[2]), b.max(p[2])));
        assert!(hi - lo < 1e-6, "a pass round the fillet keeps its height: {lo}..{hi}");
    }
    let g = worst_gap(&lines);
    assert!(g <= 0.5 + 1e-6, "gap {g}");
    // The whole operation: proved clear (flow verifies its moves), the same on 1 and 4 cores.
    let one = with_threads(1, || flow(&facets, &part, &faces, &stack, &cutter, &s, Stop::NEVER)).unwrap();
    let four = with_threads(4, || flow(&facets, &part, &faces, &stack, &cutter, &s, Stop::NEVER)).unwrap();
    assert!(one.moves.iter().filter(|m| m.kind == MoveKind::Linear).count() > 100);
    assert_eq!(bits(&one.moves), bits(&four.moves));
    assert_eq!(one.findings, four.findings);
    // Climb and conventional run every pass one way.
    for d in [CutDirection::Climb, CutDirection::Conventional] {
        let got = flow(&facets, &part, &faces, &stack, &cutter, &Flow { direction: d, ..s.clone() }, Stop::NEVER).unwrap();
        assert!(!got.moves.is_empty());
    }
}

#[test]
fn a_scallop_height_spaces_the_passes_for_the_face_s_own_curve() {
    // A dome: the top half of a sphere of 20 on a plate.
    let plate = ok(solidcraft_kernel::box_solid(Vec3::new(-30.0, -30.0, -5.0), Vec3::new(30.0, 30.0, 0.0)));
    let ball = ok(solidcraft_kernel::sphere(Vec3::new(0.0, 0.0, 0.0), 20.0));
    let body = ok(solidcraft_kernel::ops::boolean(&plate, &ball, solidcraft_kernel::BoolOp::Union)).expect("dome");
    let (part, faces) = picked(&body, |s| matches!(s, Surface::Sphere { .. }));
    let (r, rho, h) = (3.0, 20.0, 0.005);
    let stack = ball_stack(2.0 * r);
    let cutter = Cutters::one(cutter_of(&stack, 0).unwrap());
    let s = Flow { cusp: Some(h), ..settings(5.0, FlowAlong::Longer) };
    let mut lines = Vec::new();
    for f in &faces {
        lines.extend(lines_on(&part, *f, &s, &cutter));
    }
    assert!(lines.len() >= 2);
    // The ridge between two passes on the sphere: ball centres on the sphere of rho + r, theta
    // apart (seen from the sphere's centre); the balls meet at the middle direction at
    // (rho + r) cos(theta/2) - sqrt(r^2 - ((rho + r) sin(theta/2))^2) from the centre.
    let ridge = |theta: f64| {
        let big = rho + r;
        let half = 0.5 * theta;
        let across = big * half.sin();
        big * half.cos() - (r * r - across * across).max(0.0).sqrt() - rho
    };
    let mut worst: f64 = 0.0;
    for w in lines.windows(2) {
        for &p in &w[0] {
            // How far the next line runs from it, as an angle round the sphere's centre.
            worst = worst.max(ridge(2.0 * (off(p, &w[1]) / (2.0 * rho)).asin()));
        }
    }
    assert!(worst <= h * 1.05, "measured scallop {worst} over {h}");
    assert!(worst > 0.3 * h, "spaced no tighter than needed: {worst}");
}

#[test]
fn a_twisted_ruled_wall_keeps_the_stepover_and_is_proved_clear() {
    // Turned 15 degrees the whole side faces up; turned 30 its top corner leans out, an undercut.
    for (turn, leans) in [(15f64, false), (30.0, true)] {
        twisted_wall(turn, leans);
    }
}

fn twisted_wall(turn: f64, leans: bool) {
    // A loft from a 20 square to a turned 12 square, 10 up: four twisted ruled sides.
    let rect = |h: f64| {
        let p = [Vec2::new(-h, -h), Vec2::new(h, -h), Vec2::new(h, h), Vec2::new(-h, h)];
        Loop2 { segs: (0..4).map(|i| Seg2::Line { a: p[i], b: p[(i + 1) % 4] }).collect() }
    };
    let (c, sn) = (turn.to_radians().cos(), turn.to_radians().sin());
    let turned = Plane { origin: Vec3::new(0.0, 0.0, 10.0), x: Vec3::new(c, sn, 0.0), y: Vec3::new(-sn, c, 0.0) };
    let body = ok(solidcraft_kernel::loft(&[(Plane::XY, rect(10.0)), (turned, rect(6.0))]));
    let rec = body.record();
    let part = Part3d::read(&[rec], &Frame::IDENTITY).unwrap();
    let out = outward_faces(&[rec]);
    // A side: a face whose points span heights 0 to 10.
    let side = (0..rec.faces.len())
        .find(|&i| {
            let b = part.patches.iter().filter(|p| p.face == i).map(|p| p.bounds).reduce(|a, b| a.union(&b));
            b.is_some_and(|b| b.min[2] < 0.1 && b.max[2] > 9.9 && !matches!(rec.faces[i].surface, Surface::Plane { .. }))
        })
        .expect("a twisted side");
    let face = FlowFace { face: side, outward: out[side] };
    let facets = facets_of(&body);
    let stack = ball_stack(4.0);
    let cutter = Cutters::one(cutter_of(&stack, 0).unwrap());
    for along in [FlowAlong::U, FlowAlong::V] {
        let s = settings(0.8, along);
        let lines = lines_on(&part, face, &s, &cutter);
        assert!(lines.len() >= 5, "{along:?}: {}", lines.len());
        // Where a line stops at the undercut its neighbour may stop short of it, so lines are
        // measured against each other only where the whole side can be reached.
        if !leans {
            let g = worst_gap(&lines);
            assert!(g <= 0.8 + 1e-6, "{along:?}: gap {g}");
        }
        // No place on the side that faces up is farther than a stepover from a line.
        let mut checked = 0;
        for p in part.patches.iter().filter(|p| p.face == side) {
            for i in 1..20 {
                for j in 1..20 {
                    let (s, t) = (i as f64 / 20.0, j as f64 / 20.0);
                    let at = |s: f64, t: f64| p.patch.point(s, t).unwrap();
                    let (a, b) = (at(s + 1e-4, t), at(s - 1e-4, t));
                    let (c, d) = (at(s, t + 1e-4), at(s, t - 1e-4));
                    let up = (a[0] - b[0]) * (c[1] - d[1]) - (a[1] - b[1]) * (c[0] - d[0]);
                    let up = if face.outward == ((p.rect[2] > p.rect[0]) == (p.rect[3] > p.rect[1])) { up } else { -up };
                    if up <= 0.0 {
                        continue;
                    }
                    checked += 1;
                    let q = at(s, t);
                    let near = lines.iter().map(|l| off(q, l)).fold(f64::INFINITY, f64::min);
                    assert!(near <= 0.8 + 1e-6, "{along:?}: {q:?} is {near} from the nearest line");
                }
            }
        }
        assert!(checked > 100, "{checked}");
        let one = with_threads(1, || flow(&facets, &part, &[face], &stack, &cutter, &s, Stop::NEVER)).unwrap();
        let four = with_threads(4, || flow(&facets, &part, &[face], &stack, &cutter, &s, Stop::NEVER)).unwrap();
        assert!(!one.moves.is_empty());
        assert_eq!(bits(&one.moves), bits(&four.moves));
        let said = one.findings.iter().any(|f| format!("{:?}", f.kind).contains(UNDERCUT_NOTE));
        assert_eq!(said, leans, "{along:?}: the undercut note is given only where the side leans out");
    }
}

#[test]
fn a_hole_trimmed_at_an_angle_is_left_out_of_the_passes() {
    // A plate's top with a hole of radius 4 drilled 30 degrees off upright through it.
    let plate = ok(solidcraft_kernel::box_solid(Vec3::new(-20.0, -20.0, -10.0), Vec3::new(20.0, 20.0, 0.0)));
    let (c, sn) = (30f64.to_radians().cos(), 30f64.to_radians().sin());
    let axis = Vec3::new(sn, 0.0, c);
    let hole = ok(solidcraft_kernel::cylinder(Vec3::new(-sn * 20.0, 0.0, -c * 20.0), axis, 4.0, 40.0));
    let body = ok(solidcraft_kernel::ops::boolean(&plate, &hole, solidcraft_kernel::BoolOp::Cut)).expect("plate with a hole");
    let rec = body.record();
    let part = Part3d::read(&[rec], &Frame::IDENTITY).unwrap();
    let out = outward_faces(&[rec]);
    let top = (0..rec.faces.len())
        .find(|&i| {
            part.patches.iter().filter(|p| p.face == i).all(|p| p.bounds.min[2].abs() < 1e-9 && p.bounds.max[2].abs() < 1e-9)
                && part.patches.iter().any(|p| p.face == i)
        })
        .expect("the top face");
    let face = FlowFace { face: top, outward: out[top] };
    let facets = facets_of(&body);
    let stack = ball_stack(3.0);
    let cutter = Cutters::one(cutter_of(&stack, 0).unwrap());
    let s = settings(1.0, FlowAlong::U);
    let lines = lines_on(&part, face, &s, &cutter);
    assert!(lines.len() > 30);
    // The hole's mouth on z = 0 is an ellipse round the origin: 4 / cos 30 along x, 4 along y.
    let inside = |p: [f64; 3]| (p[0] * c / 4.0).powi(2) + (p[1] / 4.0).powi(2) < 1.0 - 1e-6;
    for l in &lines {
        for &p in l {
            assert!(!inside(p), "a point in the hole: {p:?}");
        }
    }
    // Some pass ends at the hole's edge (cut in two), not only at the plate's.
    let at_hole = lines.iter().flat_map(|l| [l[0], l[l.len() - 1]]).filter(|p| p[0].abs() < 19.0 && p[1].abs() < 19.0).count();
    assert!(at_hole >= 4, "{at_hole}");
    let one = with_threads(1, || flow(&facets, &part, &[face], &stack, &cutter, &s, Stop::NEVER)).unwrap();
    let four = with_threads(4, || flow(&facets, &part, &[face], &stack, &cutter, &s, Stop::NEVER)).unwrap();
    assert_eq!(bits(&one.moves), bits(&four.moves));
    assert!(!one.findings.iter().any(|f| matches!(f.kind, FindingKind::Unreached)));
}

#[test]
fn where_the_rest_of_the_part_holds_the_tool_up_a_note_says_so() {
    // The plate's top round a boss: along the boss's foot the ball rides on the boss.
    let plate = ok(solidcraft_kernel::box_solid(Vec3::new(-15.0, -15.0, -5.0), Vec3::new(15.0, 15.0, 0.0)));
    let boss = ok(solidcraft_kernel::cylinder(Vec3::new(0.0, 0.0, -1.0), Vec3::new(0.0, 0.0, 1.0), 6.0, 9.0));
    let body = ok(solidcraft_kernel::ops::boolean(&plate, &boss, solidcraft_kernel::BoolOp::Union)).expect("plate and boss");
    let top = |s: &Surface| matches!(s, Surface::Plane { .. });
    let (part, faces) = picked(&body, top);
    let faces: Vec<FlowFace> = faces
        .into_iter()
        .filter(|f| part.patches.iter().filter(|p| p.face == f.face).all(|p| p.bounds.min[2].abs() < 1e-9 && p.bounds.max[2].abs() < 1e-9))
        .collect();
    assert_eq!(faces.len(), 1);
    let facets = facets_of(&body);
    let stack = ball_stack(4.0);
    let cutter = Cutters::one(cutter_of(&stack, 0).unwrap());
    let got = flow(&facets, &part, &faces, &stack, &cutter, &settings(1.0, FlowAlong::U), Stop::NEVER).unwrap();
    assert_eq!(got.findings.iter().filter(|f| format!("{:?}", f.kind).contains(HELD_NOTE)).count(), 1, "{:?}", got.findings);
    // It stops where the boss takes over: it never climbs it.
    let cutting =
        got.moves.windows(2).filter(|w| w[1].kind == MoveKind::Linear && w[0].kind == MoveKind::Linear).map(|w| w[1].to[2]).fold(0.0, f64::max);
    assert!(cutting < 2.0 * TOL, "no pass climbs the boss: {cutting}");
}

#[test]
fn faces_in_groups_with_different_stock_are_each_cut_at_their_own_height() {
    let more = 0.254;
    let high = ok(solidcraft_kernel::box_solid(Vec3::new(0.0, 0.0, -10.0), Vec3::new(40.0, 20.0, 0.0)));
    let low = ok(solidcraft_kernel::box_solid(Vec3::new(0.0, 20.0, -10.0), Vec3::new(40.0, 50.0, -6.0)));
    let body = ok(solidcraft_kernel::ops::boolean(&high, &low, solidcraft_kernel::BoolOp::Union)).expect("a step");
    let (part, faces) = picked(&body, |s| matches!(s, Surface::Plane { .. } | Surface::PlaneThrough { .. }));
    let at = |f: &FlowFace, z: f64| {
        part.patches.iter().filter(|p| p.face == f.face).all(|p| (p.bounds.min[2] - z).abs() < 1e-9 && (p.bounds.max[2] - z).abs() < 1e-9)
    };
    let faces: Vec<FlowFace> = faces.into_iter().filter(|f| at(f, 0.0) || at(f, -6.0)).collect();
    assert_eq!(faces.len(), 2);
    let m = body.mesh(&solidcraft_kernel::MeshTolerance::chord(0.125 * TOL)).unwrap();
    let corner = |i: u32| [m.positions[i as usize].x, m.positions[i as usize].y, m.positions[i as usize].z];
    let group = |p: &[[f64; 3]; 3]| usize::from(p.iter().all(|c| c[2] > -0.1));
    let facets = Facets::new(m.triangles.iter().map(|t| t.map(corner)).map(|p| (p, group(&p))), 0.125 * TOL).unwrap();
    let keep = Offset { radial: more, axial: more, holder: 0.0 };
    let stack = Stack::grouped(&tool(ToolKind::BallEndMill, 6.0, 3.0), Offset::default(), &[keep]).unwrap();
    // Whichever is picked first.
    for order in [[0, 1], [1, 0]] {
        let faces = order.map(|i| faces[i]);
        let cutters = Cutters::of_groups(&stack, faces.iter().map(|f| (f.face, usize::from(at(f, 0.0))))).unwrap();
        let got = flow(&facets, &part, &faces, &stack, &cutters, &settings(1.0, FlowAlong::U), Stop::NEVER).unwrap();
        for (y, z) in [(10.0, more), (40.0, -6.0)] {
            let cut = |w: &[solidcraft_cam_model::Move]| {
                w[1].kind == MoveKind::Linear && w.iter().all(|m| (m.to[2] - z).abs() < 2.0 * TOL && (m.to[1] - y).abs() < 9.0)
            };
            let long: f64 = got.moves.windows(2).filter(|w| cut(w)).map(|w| dist(w[0].to, w[1].to)).sum();
            assert!(long > 16.0 * 38.0, "only {long} mm cut at {z} high, faces in order {order:?}");
        }
    }
}

#[test]
fn a_stepover_far_too_small_stops_at_the_most_lines() {
    let body = ok(solidcraft_kernel::box_solid(Vec3::new(0.0, 0.0, -5.0), Vec3::new(40.0, 20.0, 0.0)));
    let (part, faces) = picked(&body, |s| matches!(s, Surface::Plane { .. }));
    let cutter = Cutters::one(cutter_of(&ball_stack(4.0), 0).unwrap());
    assert_eq!(lines_on(&part, faces[0], &settings(1e-4, FlowAlong::U), &cutter).len(), MAX_LINES_PER_FACE);
}

/// A plate with holes of radius 3 through it at `at`, each with a 90 degree countersink 4 deep, and the cones picked.
fn countersinks(at: &[f64]) -> (Facets, Part3d, Vec<FlowFace>) {
    let mut body = ok(solidcraft_kernel::box_solid(Vec3::new(-15.0, -15.0, -12.0), Vec3::new(55.0, 15.0, 0.0)));
    for &x in at {
        let drill = ok(solidcraft_kernel::cylinder(Vec3::new(x, 0.0, -13.0), Vec3::new(0.0, 0.0, 1.0), 3.0, 14.0));
        body = ok(solidcraft_kernel::ops::boolean(&body, &drill, solidcraft_kernel::BoolOp::Cut)).expect("drilled");
        body = ok(solidcraft_kernel::chamfer(&body, &[Vec3::new(x + 3.0, 0.0, 0.0)], 4.0));
    }
    let part = Part3d::read(&[body.record()], &Frame::IDENTITY).unwrap();
    let out = outward_faces(&[body.record()]);
    let faces: Vec<FlowFace> = (0..out.len())
        .filter(|&i| {
            let b = part.patches.iter().filter(|p| p.face == i).map(|p| p.bounds).reduce(|a, b| a.union(&b));
            b.is_some_and(|b| (b.min[2] + 4.0).abs() < 1e-6 && b.max[2].abs() < 1e-6)
        })
        .map(|face| FlowFace { face, outward: out[face] })
        .collect();
    assert_eq!(faces.len(), at.len(), "a cone each");
    (facets_of(&body), part, faces)
}

/// A 3/16 ball (2026-12-25) with the bottom height at a countersink's own bottom edge left
/// .009 there and said nothing.
#[test]
fn a_countersink_is_finished_to_its_bottom_edge_or_what_is_left_is_said() {
    let (facets, part, faces) = countersinks(&[0.0]);
    let r = 0.09375 * 25.4;
    let stack = ball_stack(2.0 * r);
    let cutter = Cutters::one(cutter_of(&stack, 0).unwrap());
    let cut = |floor: f64| {
        let s = Flow { floor, ..settings(0.127, FlowAlong::Longer) };
        flow(&facets, &part, &faces, &stack, &cutter, &s, Stop::NEVER).unwrap()
    };
    // The most left square to the cone at its bottom edge, over every place the ball's centre goes.
    let left = |moves: &[solidcraft_cam_model::Move]| {
        let n = std::f64::consts::FRAC_1_SQRT_2;
        let gap = |m: &solidcraft_cam_model::Move| {
            let c = [m.to[0].hypot(m.to[1]) - 3.0, m.to[2] + r + 4.0];
            let (off, along) = (n * (c[1] - c[0]), n * (c[0] + c[1]));
            if along.abs() < r { off - (r * r - along * along).sqrt() } else { f64::INFINITY }
        };
        moves.iter().filter(|m| m.kind == MoveKind::Linear).map(gap).fold(f64::INFINITY, f64::min)
    };
    // As low as the ball has to go to touch the whole cone: the default bottom.
    let low = lowest_tip(&part, faces[0], r).unwrap();
    let touches = -4.0 - r * (1.0 - std::f64::consts::FRAC_1_SQRT_2);
    assert!((low - touches).abs() < 1e-4, "{low} against {touches}");
    let whole = cut(low);
    assert!(whole.findings.is_empty(), "{:?}", whole.findings);
    assert!(left(&whole.moves).abs() < 2.0 * TOL, "{} left", left(&whole.moves));

    // Stopped at the cone's bottom edge: what is left is said, as much as there is.
    let short = cut(-4.0);
    let said: Vec<Vec<f64>> = short
        .findings
        .iter()
        .filter_map(|f| match &f.kind {
            FindingKind::LeftUncut { why, lengths } if why == SHORT => Some(lengths.clone()),
            _ => None,
        })
        .collect();
    let [one] = &said[..] else { panic!("one line: {:?}", short.findings) };
    let stands = left(&short.moves);
    assert!(stands > 0.18 && stands < 0.24, "about .008 in is left: {stands}");
    assert!((one[1] - stands).abs() < 0.03, "said {} of {stands}", one[1]);
    assert!(one[0] == -4.0 && (one[2] - touches).abs() < TOL, "{one:?}");

    // A hair short of it leaves nothing worth a line; a bottom halfway down the cone is one set to stop there.
    assert!(cut(low + 0.1).findings.is_empty());
    let half = cut(-2.0);
    assert!(matches!(&half.findings[..], [f] if format!("{:?}", f.kind).contains(STOPS_NOTE)), "{:?}", half.findings);
}

#[test]
fn countersinks_are_cut_from_the_top_down_and_every_ring_the_same_way() {
    let (facets, part, faces) = countersinks(&[0.0, 40.0]);
    let stack = ball_stack(4.7625);
    let cutter = Cutters::one(cutter_of(&stack, 0).unwrap());
    let got = flow(&facets, &part, &faces, &stack, &cutter, &settings(0.25, FlowAlong::Longer), Stop::NEVER).unwrap();
    for x in [0.0, 40.0] {
        let cuts: Vec<[f64; 3]> = got
            .moves
            .windows(2)
            .filter(|w| w[1].kind == MoveKind::Linear && w[0].kind == MoveKind::Linear)
            .map(|w| w[1].to)
            .filter(|p| (p[0] - x).abs() < 15.0)
            .collect();
        assert!(cuts.len() > 200);
        let climbs = cuts.windows(2).map(|w| w[1][2] - w[0][2]).fold(0.0, f64::max);
        assert!(climbs < 2.0 * TOL, "the cone at {x} is cut from the top down: up {climbs}");
        // Climb milling round the inside of a hole runs counterclockwise, on every ring.
        let turns = |w: &[[f64; 3]]| (w[0][0] - x) * w[1][1] - (w[1][0] - x) * w[0][1];
        let back = cuts.windows(2).filter(|w| turns(w) < -1e-3).count();
        assert_eq!(back, 0, "a ring of the cone at {x} runs the other way");
    }
}

/// Where the passes of `got` come down on the part, x and y of every cutting move and their height.
fn cuts(got: &solidcraft_cam_surface::flow::Planned) -> Vec<[f64; 3]> {
    got.moves.iter().filter(|m| m.kind == MoveKind::Linear).map(|m| m.to).collect()
}

/// A block 40 by 20 by 10 with its top edge at y 0 rounded to 3, and the faces `which` takes by
/// their box: lowest and highest corner.
fn rounded_block(which: impl Fn([f64; 3], [f64; 3]) -> bool, post: bool) -> (Facets, Part3d, Vec<FlowFace>) {
    let body = ok(solidcraft_kernel::box_solid(Vec3::new(0.0, 0.0, 0.0), Vec3::new(40.0, 20.0, 10.0)));
    let mut body = ok(solidcraft_kernel::fillet_radii(&body, &[(Vec3::new(20.0, 0.0, 10.0), 3.0)]));
    if post {
        // Stands 3 past the end the passes run off at, and higher than the block.
        let post = ok(solidcraft_kernel::box_solid(Vec3::new(43.0, -10.0, -5.0), Vec3::new(50.0, 30.0, 20.0)));
        let foot = ok(solidcraft_kernel::box_solid(Vec3::new(0.0, -10.0, -5.0), Vec3::new(50.0, 30.0, 0.0)));
        body = ok(solidcraft_kernel::ops::boolean(&body, &foot, solidcraft_kernel::BoolOp::Union)).expect("foot");
        body = ok(solidcraft_kernel::ops::boolean(&body, &post, solidcraft_kernel::BoolOp::Union)).expect("post");
    }
    let rec = body.record();
    let part = Part3d::read(&[rec], &Frame::IDENTITY).unwrap();
    let out = outward_faces(&[rec]);
    let faces: Vec<FlowFace> = (0..rec.faces.len())
        .filter(|&i| part.patches.iter().filter(|p| p.face == i).map(|p| p.bounds).reduce(|a, b| a.union(&b)).is_some_and(|b| which(b.min, b.max)))
        .map(|face| FlowFace { face, outward: out[face] })
        .collect();
    (facets_of(&body), part, faces)
}

fn is_round(lo: [f64; 3], hi: [f64; 3]) -> bool {
    (lo[2] - 7.0).abs() < 1e-3 && (hi[1] - 3.0).abs() < 1e-3
}

fn is_top(lo: [f64; 3], hi: [f64; 3]) -> bool {
    (lo[2] - 10.0).abs() < 1e-3 && (hi[2] - 10.0).abs() < 1e-3
}

/// George, 2026-12-25: "can we get tangential exetention in flow?".
#[test]
fn an_extension_runs_each_pass_on_past_both_its_ends_in_line_with_the_face() {
    let (facets, part, faces) = rounded_block(is_round, false);
    assert_eq!(faces.len(), 1);
    let stack = ball_stack(4.0);
    let cutter = Cutters::one(cutter_of(&stack, 0).unwrap());
    let lengthways = |along: FlowAlong| {
        let l = &lines_on(&part, faces[0], &settings(0.5, along), &cutter)[1];
        (l[0][0] - l[l.len() - 1][0]).abs() > 30.0
    };
    let (long, round) = if lengthways(FlowAlong::U) { (FlowAlong::U, FlowAlong::V) } else { (FlowAlong::V, FlowAlong::U) };
    let run = |along: FlowAlong, extension: f64| {
        let s = Flow { extension, floor: 0.0, ..settings(0.5, along) };
        let got = flow(&facets, &part, &faces, &stack, &cutter, &s, Stop::NEVER).unwrap();
        assert!(got.findings.is_empty(), "{along:?} by {extension}: {:?}", got.findings);
        cuts(&got)
    };
    let reach = |c: &[[f64; 3]], k: usize| c.iter().fold([f64::INFINITY, f64::NEG_INFINITY], |[a, b], p| [a.min(p[k]), b.max(p[k])]);
    // Along the block: 5 past both ends, each pass as high out there as on the face.
    let (plain, on) = (run(long, 0.0), run(long, 5.0));
    let ([a, b], [c, d]) = (reach(&plain, 0), reach(&on, 0));
    assert!(a.abs() < 0.01 && (b - 40.0).abs() < 0.01 && (c + 5.0).abs() < 0.01 && (d - 45.0).abs() < 0.01, "{a} {b} {c} {d}");
    for p in on.iter().filter(|p| p[0] > 40.5) {
        let beside = on.iter().any(|q| q[0] < 0.5 && (q[1] - p[1]).abs() < 1e-3 && (q[2] - p[2]).abs() < 3.0 * TOL);
        assert!(beside, "{p:?} is not in line with its pass");
    }
    // Round the edge: level over the top, and straight down beside the wall, the ball on it.
    let (plain, on) = (run(round, 0.0), run(round, 2.0));
    let ([_, back], [low, _]) = (reach(&plain, 1), reach(&plain, 2));
    let ([front, far], [under, top]) = (reach(&on, 1), reach(&on, 2));
    assert!((far - back - 2.0).abs() < 0.01 && (low - under - 2.0).abs() < 0.05, "{back} {far} {low} {under}");
    assert!(top < 10.0 + 3.0 * TOL && front > -2.0 - 3.0 * TOL, "{top} {front}");
}

#[test]
fn an_extension_stops_where_another_picked_face_goes_on() {
    let (facets, part, both) = rounded_block(|lo, hi| is_round(lo, hi) || is_top(lo, hi), false);
    assert_eq!(both.len(), 2);
    let stack = ball_stack(4.0);
    let cutter = Cutters::one(cutter_of(&stack, 0).unwrap());
    let count = |c: &[[f64; 3]]| c.iter().filter(|p| p[0] > -0.01 && p[0] < 40.01 && p[1] > 3.2 && p[1] < 5.5 && (p[2] - 10.0).abs() < 0.01).count();
    for along in [FlowAlong::U, FlowAlong::V] {
        // On the round alone the passes that go up it run on over the top; not with the top picked too.
        let of = |extension: f64| {
            let s = Flow { extension, ..settings(1.0, along) };
            let got = flow(&facets, &part, &both, &stack, &cutter, &s, Stop::NEVER).unwrap();
            got.moves.iter().map(|m| m.to).collect::<Vec<_>>()
        };
        let (plain, on) = (of(0.0), of(2.0));
        assert_eq!(count(&plain), count(&on), "{along:?}: passes ran on over the other picked face");
        assert!(on.iter().any(|p| p[0] < -1.9 || p[2] < 5.0), "{along:?}: the open ends still run on");
    }
}

#[test]
fn an_extension_stays_out_of_what_stands_past_the_edge() {
    let (facets, part, faces) = rounded_block(is_round, true);
    assert_eq!(faces.len(), 1);
    let stack = ball_stack(4.0);
    let cutter = Cutters::one(cutter_of(&stack, 0).unwrap());
    let s = Flow { extension: 8.0, floor: 0.0, ..settings(0.5, FlowAlong::Longer) };
    // `flow` proves its moves clear of the part, or refuses.
    let got = flow(&facets, &part, &faces, &stack, &cutter, &s, Stop::NEVER).unwrap();
    let c = cuts(&got);
    let far = c.iter().map(|p| p[0]).fold(f64::NEG_INFINITY, f64::max);
    assert!(far <= 41.0 + TOL && far > 40.5, "{far}: up to the post, its side a radius off, and no farther");
    assert!(c.iter().all(|p| p[2] < 10.1), "nor up it");
    assert!(c.iter().any(|p| p[0] < -7.9), "the free end runs on");
}

/// Two blocks side by side with a gap between them: how far apart two picked faces may be and still
/// count as meeting (Vera, 2026-12-25: a gap of .001 and one of .010 in).
#[test]
fn an_extension_stops_at_a_neighbor_that_nearly_meets_and_runs_on_over_an_open_gap() {
    // On the tolerance .001 in the form starts at.
    for (gap, meets) in [(0.0254, true), (0.254, false)] {
        let left = ok(solidcraft_kernel::box_solid(Vec3::new(0.0, 0.0, 0.0), Vec3::new(20.0, 20.0, 10.0)));
        let right = ok(solidcraft_kernel::box_solid(Vec3::new(20.0 + gap, 0.0, 0.0), Vec3::new(40.0, 20.0, 10.0)));
        let recs = [left.record(), right.record()];
        let part = Part3d::read(&recs, &Frame::IDENTITY).unwrap();
        let out = outward_faces(&recs);
        let faces: Vec<FlowFace> = (0..out.len())
            .filter(|&i| {
                part.patches.iter().filter(|p| p.face == i).map(|p| p.bounds).reduce(|a, b| a.union(&b)).is_some_and(|b| is_top(b.min, b.max))
            })
            .map(|face| FlowFace { face, outward: out[face] })
            .collect();
        assert_eq!(faces.len(), 2);
        let tris = facets_of_all(&[&left, &right]);
        let stack = ball_stack(4.0);
        let cutter = Cutters::one(cutter_of(&stack, 0).unwrap());
        // Passes that go over a line 2 past the gap, on their way along X.
        let over = |along: FlowAlong, extension: f64| {
            let s = Flow { extension, floor: 0.0, tolerance: 0.0127, ..settings(1.0, along) };
            let got = flow(&tris, &part, &faces, &stack, &cutter, &s, Stop::NEVER).unwrap();
            cuts(&got).windows(2).filter(|w| (w[0][1] - w[1][1]).abs() < 1e-6 && (w[0][0] < 22.0) != (w[1][0] < 22.0)).count()
        };
        let mut seen = 0;
        for along in [FlowAlong::U, FlowAlong::V] {
            let (plain, on) = (over(along, 0.0), over(along, 3.0));
            if plain > 5 {
                seen += 1;
                assert_eq!(on == plain, meets, "a gap of {gap}: {along:?}, {plain} then {on}");
            }
        }
        assert_eq!(seen, 1);
    }
}

/// Passes along a round bar stand further apart at the tips of a ball than where it touches; round
/// the bar, on a flat, and with a flat end they stand as far apart at both.
#[test]
fn passes_stand_closer_on_a_round_bar_than_the_tips_of_a_ball() {
    let bar = ok(solidcraft_kernel::cylinder(Vec3::new(0.0, 0.0, 0.0), Vec3::new(1.0, 0.0, 0.0), 10.0, 60.0));
    let frame = Frame::new([0.0; 3], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]).unwrap();
    let record = bar.record();
    let round = record.faces.iter().position(|f| matches!(f.surface, Surface::Cylinder { .. })).unwrap();
    let part = Part3d::read_face(&record.faces[round], &frame).unwrap();
    let face = FlowFace { face: 0, outward: outward_faces(&[record])[round] };
    // Where the tip of a tool with a round end `corner` and a flat one `flat` stands, `a` round from the top.
    let tip = |x: f64, a: f64, corner: f64, flat: f64| [x, (10.0 + corner) * a.sin() + flat * a.sin().signum(), (10.0 + corner) * a.cos() - corner];
    let angles = [-0.6f64, -0.4, -0.2, 0.2, 0.4, 0.6];
    let mean = |cuts: Vec<[[f64; 3]; 2]>, corner: f64, flat: f64| {
        let [sum, run] = face_for_tip(&part, face, &cuts, (corner, flat), corner + flat);
        assert!(run > 0.0);
        sum / run
    };
    let along = |corner, flat| angles.iter().map(|a| [tip(20.0, *a, corner, flat), tip(40.0, *a, corner, flat)]).collect();
    let across = |corner, flat| angles.iter().map(|a| [tip(30.0, *a, corner, flat), tip(30.0, a + 0.02, corner, flat)]).collect();
    for (cuts, corner, flat, wanted) in [
        (along(5.0, 0.0), 5.0, 0.0, 10.0 / 15.0),
        (along(1.0, 4.0), 1.0, 4.0, 10.0 / 11.0),
        (across(5.0, 0.0), 5.0, 0.0, 1.0),
        (along(0.0, 5.0), 0.0, 5.0, 1.0),
    ] {
        let k = mean(cuts, corner, flat);
        assert!((k - wanted).abs() < 0.01, "{corner} {flat}: {k} against {wanted}");
    }
    // Nowhere near the bar: nothing is said.
    assert_eq!(face_for_tip(&part, face, &[[[0.0, 90.0, 0.0], [9.0, 90.0, 0.0]]], (5.0, 0.0), 5.0), [0.0; 2]);
}
