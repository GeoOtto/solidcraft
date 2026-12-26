//! Blend finishing on exact faces: passes from one edge of the picked faces to the opposite one.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use solidcraft_cam_model::{Coolant, CutDirection, MoveKind, Tool, ToolKind};
use solidcraft_cam_par::with_threads;
use solidcraft_cam_surface::blend::{Blend, BlendOrder, GuideFacet, OFF_FACES_NOTE, UNJOINED_NOTE, blend, lines_of};
use solidcraft_cam_surface::facets::Facets;
use solidcraft_cam_surface::flow::{Cutters, cutter_of};
use solidcraft_cam_surface::search::Surface;
use solidcraft_cam_surface::{Frame, Offset, Part3d, Stack, Stop};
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

fn settings(stepover: f64) -> Blend {
    Blend {
        stepover,
        cusp: None,
        between: None,
        extension: 0.0,
        order: BlendOrder::StartToEnd,
        turned: false,
        floor: -100.0,
        tolerance: TOL,
        link_z: 50.0,
        plunge_from: 2.0,
        direction: CutDirection::Climb,
        feed: 1000.0,
        plunge_feed: 300.0,
        smoothing: None,
    }
}

fn ball(r: f64) -> Stack {
    Stack::of(&tool(ToolKind::BallEndMill, 2.0 * r, r), 0.0).unwrap()
}

fn sub(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn len(a: [f64; 3]) -> f64 {
    (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt()
}

/// The body as the tool is dropped on it, and the facets of the faces `pick` chooses by their box.
fn read(body: &solidcraft_kernel::Body, pick: &dyn Fn([f64; 3], [f64; 3]) -> bool) -> (Facets, Vec<GuideFacet>) {
    let chord = 0.125 * TOL;
    let m = body.mesh(&solidcraft_kernel::MeshTolerance::chord(chord)).unwrap();
    let p = |i: u32| {
        let p = m.positions[i as usize];
        [p.x, p.y, p.z]
    };
    let n = |i: u32| {
        let p = m.normals[i as usize];
        [p.x, p.y, p.z]
    };
    let part = Part3d::read(&[body.record()], &Frame::IDENTITY).unwrap();
    let picked: Vec<bool> = (0..body.record().faces.len())
        .map(|f| part.patches.iter().filter(|q| q.face == f).map(|q| q.bounds).reduce(|a, b| a.union(&b)).is_some_and(|b| pick(b.min, b.max)))
        .collect();
    let guide = m
        .triangles
        .iter()
        .zip(&m.tri_face)
        .filter(|(_, f)| picked[**f as usize])
        .map(|(t, f)| GuideFacet { face: *f as usize, p: t.map(p), n: t.map(n) })
        .collect();
    (Facets::new(m.triangles.iter().map(|t| (t.map(p), 0)), chord).unwrap(), guide)
}

/// How far `p` is from the nearest of the passes.
fn off(p: [f64; 3], passes: &[(Vec<[f64; 3]>, bool)]) -> f64 {
    let mut best = f64::INFINITY;
    for (l, _) in passes {
        for w in l.windows(2) {
            let (e, q) = (sub(w[1], w[0]), sub(p, w[0]));
            let ee = e[0] * e[0] + e[1] * e[1] + e[2] * e[2];
            let t = if ee > 0.0 { ((q[0] * e[0] + q[1] * e[1] + q[2] * e[2]) / ee).clamp(0.0, 1.0) } else { 0.0 };
            best = best.min(len([q[0] - t * e[0], q[1] - t * e[1], q[2] - t * e[2]]));
        }
    }
    best
}

/// The farthest any place of the picked faces is from a pass: half a stepover leaves nothing.
fn farthest(guide: &[GuideFacet], passes: &[(Vec<[f64; 3]>, bool)]) -> f64 {
    let mut worst: f64 = 0.0;
    for f in guide {
        let longest = (0..3).map(|k| len(sub(f.p[(k + 1) % 3], f.p[k]))).fold(0.0, f64::max);
        let n = (longest / 0.7).ceil().clamp(1.0, 60.0) as usize;
        for i in 0..=n {
            for j in 0..=n - i {
                let (a, b) = (i as f64 / n as f64, j as f64 / n as f64);
                let c = 1.0 - a - b;
                let p = [0, 1, 2].map(|k| c * f.p[0][k] + a * f.p[1][k] + b * f.p[2][k]);
                let d = off(p, passes);
                if d > worst {
                    worst = d;
                }
            }
        }
    }
    worst
}

fn bits(m: &[solidcraft_cam_model::Move]) -> Vec<[u64; 3]> {
    m.iter().map(|m| m.to.map(f64::to_bits)).collect()
}

/// The same moves on one core and on four, and some of them.
fn cut(part: &Facets, guide: &[GuideFacet], stack: &Stack, s: &Blend) -> solidcraft_cam_surface::flow::Planned {
    let cutter = Cutters::one(cutter_of(stack, 0).unwrap());
    let one = with_threads(1, || blend(part, guide, stack, &cutter, s, Stop::NEVER)).unwrap();
    let four = with_threads(4, || blend(part, guide, stack, &cutter, s, Stop::NEVER)).unwrap();
    assert_eq!(bits(&one.moves), bits(&four.moves));
    assert!(one.moves.iter().any(|m| m.kind == MoveKind::Linear));
    one
}

fn block() -> solidcraft_kernel::Body {
    ok(solidcraft_kernel::box_solid(Vec3::new(0.0, 0.0, 0.0), Vec3::new(40.0, 30.0, 10.0)))
}

/// George, 2026-12-25: "in blend i dont ever want inside to out or outside to in, i want one edge to
/// the next".
#[test]
fn passes_on_a_flat_go_from_one_long_side_to_the_other() {
    let (part, guide) = read(&block(), &|lo, _| lo[2] > 9.9);
    let stack = ball(3.0);
    let cutter = Cutters::one(cutter_of(&stack, 0).unwrap());
    let s = settings(1.7);
    let passes = lines_of(&guide, &s, &cutter);
    let mut last = -1.7;
    for (l, closed) in &passes {
        let (lo, hi) = l.iter().map(|p| p[1]).fold((f64::INFINITY, f64::NEG_INFINITY), |a, d| (a.0.min(d), a.1.max(d)));
        assert!(!closed && hi - lo < 0.05 && ends_at(l, 0, [0.0, 40.0]), "{lo} to {hi}");
        assert!(lo > last && hi - last < 1.7 * 1.01, "each a step on from the last: {last} then {lo}");
        last = lo;
    }
    assert_eq!(passes.len(), 19, "30 in steps of 1.7, and one more");
    let far = farthest(&guide, &passes);
    assert!(far <= 0.5 * s.stepover * 1.01, "{far}");
    let got = cut(&part, &guide, &stack, &s);
    assert!(got.findings.is_empty(), "{:?}", got.findings);
}

/// Whether the pass goes all the way between these two places along axis `k`.
fn ends_at(l: &[[f64; 3]], k: usize, [from, to]: [f64; 2]) -> bool {
    let (a, b) = (l[0][k], l[l.len() - 1][k]);
    (a.min(b) - from).abs() < 0.02 && (a.max(b) - to).abs() < 0.02
}

#[test]
fn passes_run_on_across_the_seam_from_a_top_onto_its_fillet() {
    let body = ok(solidcraft_kernel::fillet_radii(&block(), &[(Vec3::new(40.0, 15.0, 10.0), 4.0)]));
    let (part, guide) = read(&body, &|lo, hi| lo[2] > 5.9 && hi[2] > 9.9);
    assert!(guide.iter().any(|f| f.face != guide[0].face));
    let stack = ball(3.0);
    let cutter = Cutters::one(cutter_of(&stack, 0).unwrap());
    let s = settings(0.8);
    let passes = lines_of(&guide, &s, &cutter);
    // Every one runs from the top's far edge over the seam and down the fillet.
    for (l, closed) in &passes {
        assert!(!closed && ends_at(l, 0, [0.0, 40.0]) && l.iter().any(|p| p[2] < 6.01), "a pass stops short");
    }
    let far = farthest(&guide, &passes);
    assert!(far <= 0.5 * s.stepover * 1.01, "{far}");
    cut(&part, &guide, &stack, &s);
}

#[test]
fn passes_on_a_dome_are_a_stepover_apart_on_the_dome() {
    let body = ok(solidcraft_kernel::ops::boolean(
        &ok(solidcraft_kernel::sphere(Vec3::new(0.0, 0.0, 0.0), 20.0)),
        &ok(solidcraft_kernel::box_solid(Vec3::new(-30.0, -30.0, -30.0), Vec3::new(30.0, 30.0, 8.0))),
        solidcraft_kernel::BoolOp::Cut,
    ))
    .expect("a dome");
    let (part, guide) = read(&body, &|_, hi| hi[2] > 19.0);
    let stack = ball(3.0);
    let cutter = Cutters::one(cutter_of(&stack, 0).unwrap());
    let s = settings(0.9);
    let passes = lines_of(&guide, &s, &cutter);
    // Straight across from edge to edge, never round, each a stepover on from the last over the dome.
    let over = |p: &[f64; 3]| (p[1] / 20.0).clamp(-1.0, 1.0).asin() * 20.0;
    let (mut last, mut short): (Option<f64>, usize) = (None, 0);
    for (l, closed) in &passes {
        let (a, b) = (l[0], l[l.len() - 1]);
        // Short ones by the edge, half way between two, where the edge runs off at a slant.
        if len(sub(a, b)) < 12.0 && last.is_some_and(|b| over(&l[0]) - b < 0.7) {
            short += 1;
            continue;
        }
        assert!(!closed && (a[2] - 8.0).abs() < 0.05 && (b[2] - 8.0).abs() < 0.05, "from edge to edge: {a:?} {b:?}");
        let (lo, hi) = l.iter().map(over).fold((f64::INFINITY, f64::NEG_INFINITY), |a, d| (a.0.min(d), a.1.max(d)));
        assert!(hi - lo < 0.15, "straight: {lo} to {hi}");
        if let Some(b) = last {
            assert!(lo > b && hi - b < 0.9 * 1.2, "{b} then {lo} to {hi}");
        }
        last = Some(0.5 * (lo + hi));
    }
    assert!((50..=54).contains(&(passes.len() - short)) && short <= 12, "{} passes, {short} of them short", passes.len());
    let far = farthest(&guide, &passes);
    assert!(far <= 0.5 * s.stepover * 1.22, "{far}");
    cut(&part, &guide, &stack, &s);
}

#[test]
fn passes_run_straight_on_past_a_hole_in_a_plate() {
    let body = ok(solidcraft_kernel::ops::boolean(
        &block(),
        &ok(solidcraft_kernel::cylinder(Vec3::new(14.0, 13.0, -1.0), Vec3::new(0.0, 0.0, 1.0), 6.0, 12.0)),
        solidcraft_kernel::BoolOp::Cut,
    ))
    .expect("a hole");
    let (part, guide) = read(&body, &|lo, _| lo[2] > 9.9);
    let stack = ball(3.0);
    let cutter = Cutters::one(cutter_of(&stack, 0).unwrap());
    let s = settings(1.0);
    let passes = lines_of(&guide, &s, &cutter);
    for (l, closed) in &passes {
        assert!(!closed && l.iter().all(|p| (p[1] - l[0][1]).abs() < 0.1), "no pass bends round the hole");
    }
    assert!(passes[0].0.iter().all(|p| p[1] < 0.05) && passes[passes.len() - 1].0.iter().all(|p| p[1] > 29.95));
    let far = farthest(&guide, &passes);
    assert!(far <= 0.5 * s.stepover * 1.05, "{far}");
    cut(&part, &guide, &stack, &s);
}

#[test]
fn an_extension_carries_on_in_line_with_a_slope_past_its_edge() {
    // A block with its top sloping 45 degrees up along x.
    let body = ok(solidcraft_kernel::chamfer(&block(), &[Vec3::new(40.0, 15.0, 10.0)], 8.0));
    let (part, guide) = read(&body, &|lo, hi| hi[2] > 9.9 && (hi[2] - lo[2]) > 7.0 && lo[0] > 31.0 && hi[0] > 39.9 && lo[2] > 1.0);
    assert!(!guide.is_empty());
    let stack = ball(3.0);
    let cutter = Cutters::one(cutter_of(&stack, 0).unwrap());
    let s = Blend { extension: 5.0, ..settings(1.0) };
    let passes = lines_of(&guide, &s, &cutter);
    // The extension is past the faces: the faces themselves are covered the same without it.
    for (with, l) in [(true, &passes), (false, &lines_of(&guide, &settings(1.0), &cutter))] {
        let far = farthest(&guide, l);
        assert!(far <= 0.6 + TOL, "extension {with}: {far} from a pass");
    }
    let r = 0.5f64.sqrt();
    let mut most: f64 = 0.0;
    for p in passes.iter().flat_map(|p| &p.0) {
        assert!((p[0] - 32.0 + p[2] - 10.0).abs() < 1e-6, "{p:?} is off the slope");
        // How far past the slope's four edges.
        most = most.max(((32.0 - p[0]) / r).max((p[0] - 40.0) / r).max(-p[1]).max(p[1] - 30.0));
    }
    assert!((most - 5.0).abs() < 1e-6, "the last pass is {most} past the edge");
    // At the slope's top edge the part's own top is in the way: the tool never goes into it.
    let got = cut(&part, &guide, &stack, &s);
    assert!(got.moves.iter().any(|m| m.kind == MoveKind::Linear && m.to[1] < -4.0), "passes run past the side");
}

#[test]
fn an_extension_stays_out_of_a_post_that_stands_past_the_edge() {
    // The block on a wide base, and on the base a post taller than the block, 3 mm past its end.
    let mut body = block();
    for (lo, hi) in [([-20.0, -20.0, -5.0], [70.0, 50.0, 0.0]), ([43.0, 10.0, 0.0], [50.0, 20.0, 25.0])] {
        let b = ok(solidcraft_kernel::box_solid(Vec3::new(lo[0], lo[1], lo[2]), Vec3::new(hi[0], hi[1], hi[2])));
        body = ok(solidcraft_kernel::ops::boolean(&body, &b, solidcraft_kernel::BoolOp::Union)).expect("one body");
    }
    let (part, guide) = read(&body, &|lo, hi| lo[2] > 9.9 && hi[2] < 10.1);
    let stack = ball(3.0);
    let s = Blend { extension: 8.0, ..settings(1.0) };
    let past = lines_of(&guide, &s, &Cutters::one(cutter_of(&stack, 0).unwrap()));
    assert!(past.iter().flat_map(|l| &l.0).any(|p| p[0] > 44.0 && (12.0..18.0).contains(&p[1])), "the passes as laid run through the post");
    let got = cut(&part, &guide, &stack, &s);
    let mut from: Option<[f64; 3]> = None;
    for m in &got.moves {
        let a = from.unwrap_or(m.to);
        let n = (len(sub(m.to, a)) / 0.5).ceil().max(1.0) as usize;
        for k in 0..=n {
            let p = [0, 1, 2].map(|i| a[i] + (m.to[i] - a[i]) * k as f64 / n as f64);
            let low = part.drop(&stack, p[0], p[1], TOL, Stop::NEVER).unwrap().z.unwrap_or(f64::NEG_INFINITY);
            assert!(p[2] >= low - 1.5 * TOL, "{p:?} is under {low}");
        }
        from = Some(m.to);
    }
    // It still runs past the other sides.
    assert!(got.moves.iter().any(|m| m.kind == MoveKind::Linear && m.to[0] < -7.0));
}

#[test]
fn a_face_in_a_group_with_more_stock_is_cut_at_its_own_height() {
    // A step: the high top keeps .010 in more than the operation's nothing, the low one none.
    let (more, r) = (0.254, 3.0);
    let low = ok(solidcraft_kernel::box_solid(Vec3::new(0.0, 30.0, 0.0), Vec3::new(40.0, 60.0, 4.0)));
    let body = ok(solidcraft_kernel::ops::boolean(&block(), &low, solidcraft_kernel::BoolOp::Union)).expect("a step");
    let (_, guide) = read(&body, &|lo, hi| (lo[2] > 9.9 && hi[2] < 10.1) || (lo[2] > 3.9 && hi[2] < 4.1));
    let high = |p: &[[f64; 3]; 3]| p.iter().all(|c| c[2] > 9.9);
    let m = body.mesh(&solidcraft_kernel::MeshTolerance::chord(0.125 * TOL)).unwrap();
    let corner = |i: u32| [m.positions[i as usize].x, m.positions[i as usize].y, m.positions[i as usize].z];
    let part = Facets::new(m.triangles.iter().map(|t| t.map(corner)).map(|p| (p, usize::from(high(&p)))), 0.125 * TOL).unwrap();
    let keep = Offset { radial: more, axial: more, holder: 0.0 };
    let stack = Stack::grouped(&tool(ToolKind::BallEndMill, 2.0 * r, r), Offset::default(), &[keep]).unwrap();
    let faces = guide.iter().map(|g| (g.face, usize::from(high(&g.p))));
    let cutters = Cutters::of_groups(&stack, faces.collect::<std::collections::BTreeMap<_, _>>()).unwrap();
    let got = blend(&part, &guide, &stack, &cutters, &settings(1.0), Stop::NEVER).unwrap();
    let cuts: Vec<_> = got.moves.windows(2).filter(|w| w[1].kind == MoveKind::Linear).map(|w| (w[0].to, w[1].to)).collect();
    // Every place of both tops has a pass within half a stepover, at that top's own height.
    for (y, z) in [(0.0, 10.0 + more), (30.0 + r + more + 1.0, 4.0)] {
        for i in 0..=40 {
            for j in 0..=(if z > 9.0 { 30 } else { 25 }) {
                let p = [i as f64, y + j as f64, z];
                let near = cuts
                    .iter()
                    .map(|(a, b)| {
                        let ab = sub(*b, *a);
                        let l = ab.iter().map(|c| c * c).sum::<f64>().max(1e-12);
                        let t = ((0..3).map(|k| (p[k] - a[k]) * ab[k]).sum::<f64>() / l).clamp(0.0, 1.0);
                        len(sub(p, [0, 1, 2].map(|k| a[k] + ab[k] * t)))
                    })
                    .fold(f64::INFINITY, f64::min);
                assert!(near < 0.65, "{p:?} is {near} from any cut");
            }
        }
    }
}

#[test]
fn passes_step_over_to_the_next_without_a_lift() {
    let (boss, fillet) = fillet_round_a_boss();
    let block = read(&block(), &|lo, hi| lo[2] > 9.9 && hi[2] < 10.1);
    // Round a boss one way; back and forth across a flat.
    for (what, (part, guide), direction) in [("ring", (boss, fillet), CutDirection::Climb), ("flat", block, CutDirection::Both)] {
        let s = Blend { direction, ..settings(0.5) };
        let got = cut(&part, &guide, &ball(3.0), &s);
        let count = lines_of(&guide, &s, &Cutters::one(cutter_of(&ball(3.0), 0).unwrap())).len();
        let near = |a: [f64; 3], b: [f64; 3]| (a[0] - b[0]).hypot(a[1] - b[1]) < 2.0;
        // Up from a place and down again within two stepovers of it: a lift the step over saves.
        let mut wasted = 0;
        for (i, w) in got.moves.windows(2).enumerate() {
            if w[1].to[2] >= s.link_z - 1e-9 && w[0].to[2] < 20.0 {
                let down = got.moves[i + 2..].iter().find(|m| m.to[2] < 20.0);
                wasted += usize::from(down.is_some_and(|m| near(m.to, w[0].to)));
            }
        }
        assert!(count > 9 && wasted <= 1, "{what}: {wasted} lifts between {count} passes");
    }
}

/// A plate with a boss of radius 8 on it, and the fillet of 4 round the boss's foot.
fn fillet_round_a_boss() -> (Facets, Vec<GuideFacet>) {
    let plate = ok(solidcraft_kernel::box_solid(Vec3::new(-30.0, -30.0, -5.0), Vec3::new(30.0, 30.0, 0.0)));
    let boss = ok(solidcraft_kernel::cylinder(Vec3::new(0.0, 0.0, -1.0), Vec3::new(0.0, 0.0, 1.0), 8.0, 11.0));
    let body = ok(solidcraft_kernel::ops::boolean(&plate, &boss, solidcraft_kernel::BoolOp::Union)).expect("plate and boss");
    let body = ok(solidcraft_kernel::fillet_radii(&body, &[(Vec3::new(8.0, 0.0, 0.0), 4.0)]));
    let got = read(&body, &|lo, hi| lo[2].abs() < 1e-3 && (hi[2] - 4.0).abs() < 1e-3);
    assert!(!got.1.is_empty());
    got
}

#[test]
fn a_fillet_round_a_boss_is_cut_round_and_round_from_its_top_edge_down() {
    let (part, guide) = fillet_round_a_boss();
    let stack = ball(3.0);
    let cutter = Cutters::one(cutter_of(&stack, 0).unwrap());
    let s = settings(0.5);
    let passes = lines_of(&guide, &s, &cutter);
    let mut last = 4.1;
    for (l, closed) in &passes {
        let (lo, hi) = l.iter().map(|p| p[2]).fold((f64::INFINITY, f64::NEG_INFINITY), |a, d| (a.0.min(d), a.1.max(d)));
        assert!(*closed && hi - lo < 0.02 && hi < last, "level, and under the last: {last} then {lo} to {hi}");
        last = lo;
    }
    assert!(passes[0].0[0][2] > 3.99 && last < 0.01);
    let far = farthest(&guide, &passes);
    assert!(far <= 0.5 * s.stepover * 1.03, "{far}");
    cut(&part, &guide, &stack, &s);
    // With an extension, passes carry on up the boss and out over the plate, and the fillet is
    // covered as it was.
    let past = lines_of(&guide, &Blend { extension: 1.0, ..s.clone() }, &cutter);
    assert!((farthest(&guide, &past) - far).abs() < 1e-9);
    let tip =
        |f: fn(f64, f64) -> f64, k: usize, a: f64| past.iter().flat_map(|l| &l.0).map(|p| if k == 2 { p[2] } else { p[0].hypot(p[1]) }).fold(a, f);
    assert!((tip(f64::max, 2, 0.0) - 5.0).abs() < 0.02 && (tip(f64::max, 0, 0.0) - 13.0).abs() < 0.02);
}

/// The top of a block 10 high on this outline.
fn top_of(c: &[[f64; 2]]) -> (Facets, Vec<GuideFacet>) {
    let c: Vec<Vec2> = c.iter().map(|p| Vec2::new(p[0], p[1])).collect();
    top(Loop2 { segs: (0..c.len()).map(|k| Seg2::Line { a: c[k], b: c[(k + 1) % c.len()] }).collect() }, vec![])
}

/// The top of a block 10 high on this outline, with these holes through it.
fn top(outer: Loop2, holes: Vec<Loop2>) -> (Facets, Vec<GuideFacet>) {
    let region = solidcraft_kernel_api::record::Region2 { outer, holes };
    let body = ok(solidcraft_kernel::extrude(&Plane::named("XY").unwrap(), &[region], 0.0, 10.0)).remove(0);
    read(&body, &|lo, _| lo[2] > 9.9)
}

#[test]
fn the_two_edges_are_the_strips_long_sides_whatever_its_ends_look_like() {
    let stack = ball(3.0);
    let cutter = Cutters::one(cutter_of(&stack, 0).unwrap());
    let s = settings(1.0);
    let round: Vec<[f64; 2]> =
        (0..=24).map(|k| (k as f64 - 12.0) * std::f64::consts::PI / 24.0).map(|a| [30.0 + 6.0 * a.cos(), 6.0 + 6.0 * a.sin()]).collect();
    let mut slot = vec![[0.0, 0.0], [30.0, 0.0]];
    slot.extend(&round[1..24]);
    slot.extend([[30.0, 12.0], [0.0, 12.0]]);
    // What it looks like, its outline, and a place on the middle of each long side.
    let shapes: [(&str, Vec<[f64; 2]>, [[f64; 2]; 2]); 5] = [
        ("one corner cut off", vec![[0.0, 0.0], [40.0, 0.0], [40.0, 9.0], [37.0, 12.0], [0.0, 12.0]], [[20.0, 0.0], [20.0, 12.0]]),
        ("standing up", vec![[0.0, 0.0], [12.0, 0.0], [12.0, 40.0], [0.0, 40.0]], [[0.0, 20.0], [12.0, 20.0]]),
        ("a round end", slot, [[15.0, 0.0], [15.0, 12.0]]),
        ("an L", vec![[0.0, 0.0], [40.0, 0.0], [40.0, 40.0], [34.0, 40.0], [34.0, 6.0], [0.0, 6.0]], [[40.0, 0.0], [34.0, 6.0]]),
        ("a wedge", vec![[0.0, 0.0], [40.0, -5.0], [40.0, 5.0]], [[20.0, -2.5], [20.0, 2.5]]),
    ];
    for (what, outline, [a, b]) in shapes {
        let (part, guide) = top_of(&outline);
        let passes = lines_of(&guide, &s, &cutter);
        assert!(passes.iter().all(|p| !p.1), "{what}");
        let near = |p: [f64; 2], l: &(Vec<[f64; 3]>, bool)| off([p[0], p[1], 10.0], std::slice::from_ref(l));
        let (first, last) = (&passes[0], &passes[passes.len() - 1]);
        assert!(
            near(a, first).min(near(b, first)) < 0.02 && near(a, last).min(near(b, last)) < 0.02,
            "{what}: the first and last pass run along the long sides"
        );
        let far = farthest(&guide, &passes);
        assert!(far <= 0.5 * s.stepover * 1.05, "{what}: {far}");
        cut(&part, &guide, &stack, &s);
    }
}

/// A T, a cross, a face with a slot out of one side, and a washer with bolt holes between its edges.
#[test]
fn tops_that_branch_or_are_slotted_or_drilled_are_covered_from_edge_to_edge() {
    let stack = ball(1.0);
    let s = settings(1.0);
    let round =
        |x: f64, y: f64, r: f64| Loop2 { segs: vec![Seg2::Arc { center: Vec2::new(x, y), radius: r, start: 0.0, sweep: std::f64::consts::TAU }] };
    let bolts = (0..4).map(|k| [[17.0, 0.0], [0.0, 17.0], [-17.0, 0.0], [0.0, -17.0]][k]).map(|c| round(c[0], c[1], 1.5));
    let washer = top(round(0.0, 0.0, 20.0), std::iter::once(round(0.0, 0.0, 14.0)).chain(bolts).collect());
    let shapes = [
        ("a T", top_of(&[[0.0, 0.0], [40.0, 0.0], [40.0, 10.0], [25.0, 10.0], [25.0, 35.0], [15.0, 35.0], [15.0, 10.0], [0.0, 10.0]])),
        (
            "a cross",
            top_of(&[
                [0.0, 15.0],
                [15.0, 15.0],
                [15.0, 0.0],
                [25.0, 0.0],
                [25.0, 15.0],
                [40.0, 15.0],
                [40.0, 25.0],
                [25.0, 25.0],
                [25.0, 40.0],
                [15.0, 40.0],
                [15.0, 25.0],
                [0.0, 25.0],
            ]),
        ),
        ("a slot out one side", top_of(&[[0.0, 0.0], [18.0, 0.0], [18.0, 14.0], [22.0, 14.0], [22.0, 0.0], [40.0, 0.0], [40.0, 20.0], [0.0, 20.0]])),
        ("a washer with bolt holes", washer),
    ];
    for (what, (part, guide)) in shapes {
        let passes = lines_of(&guide, &s, &Cutters::one(cutter_of(&stack, 0).unwrap()));
        let far = farthest(&guide, &passes);
        assert!(far <= 0.5 * s.stepover * 1.05, "{what}: {far}");
        let got = cut(&part, &guide, &stack, &s);
        assert!(got.findings.is_empty(), "{what}: {:?}", got.findings);
    }
}

#[test]
fn faces_that_do_not_meet_each_get_their_own_two_edges() {
    // Two strips, one along x and one along y.
    let mut body = strip([8.0, 8.0]);
    for (lo, hi) in [([0.0, 0.0, 0.0], [70.0, 50.0, 4.0]), ([50.0, 0.0, 0.0], [58.0, 45.0, 10.0])] {
        let b = ok(solidcraft_kernel::box_solid(Vec3::new(lo[0], lo[1], lo[2]), Vec3::new(hi[0], hi[1], hi[2])));
        body = ok(solidcraft_kernel::ops::boolean(&body, &b, solidcraft_kernel::BoolOp::Union)).expect("one body");
    }
    let (part, guide) = read(&body, &|lo, _| lo[2] > 9.9);
    let cutter = Cutters::one(cutter_of(&ball(3.0), 0).unwrap());
    let passes = lines_of(&guide, &settings(1.0), &cutter);
    assert_eq!(passes.len(), 18);
    for (l, _) in &passes {
        assert!(if l[0][0] < 45.0 { ends_at(l, 0, [0.0, 40.0]) } else { ends_at(l, 1, [0.0, 45.0]) });
    }
    let got = cut(&part, &guide, &ball(3.0), &settings(1.0));
    assert!(got.findings.is_empty(), "{:?}", got.findings);
}

#[test]
fn the_edges_blend_finds_give_the_passes_the_same_edges_picked_by_hand_do() {
    let (part, guide) = read(&strip([20.0, 12.0]), &|lo, _| lo[2] > 9.9);
    let sides = [vec![vec![[0.0, 0.0, 10.0], [40.0, 0.0, 10.0]]], vec![vec![[0.0, 20.0, 10.0], [40.0, 12.0, 10.0]]]];
    let by_hand = cut(&part, &guide, &ball(3.0), &Blend { between: Some(sides), ..settings(1.0) });
    assert_eq!(bits(&cut(&part, &guide, &ball(3.0), &settings(1.0)).moves), bits(&by_hand.moves));
}

#[test]
fn passes_stop_where_a_wall_keeps_the_tool_off_the_floor() {
    let body = ok(solidcraft_kernel::ops::boolean(
        &block(),
        &ok(solidcraft_kernel::box_solid(Vec3::new(0.0, 0.0, 10.0), Vec3::new(10.0, 30.0, 25.0))),
        solidcraft_kernel::BoolOp::Union,
    ))
    .expect("a step");
    let (part, guide) = read(&body, &|lo, hi| lo[2] > 9.9 && hi[2] < 10.1);
    let stack = ball(3.0);
    let got = cut(&part, &guide, &stack, &settings(1.0));
    let mut before = false;
    for m in &got.moves {
        let feed = m.kind == MoveKind::Linear;
        assert!(!(feed && before) || m.to[2] < 10.1, "no pass climbs the wall: {:?}", m.to);
        before = feed;
    }
    assert_eq!(got.findings.len(), 1, "{:?}", got.findings);
}

#[test]
fn a_closed_skin_with_no_edges_is_cut_down_to_where_it_turns_under() {
    let body = ok(solidcraft_kernel::sphere(Vec3::new(0.0, 0.0, 0.0), 10.0));
    let (part, guide) = read(&body, &|_, _| true);
    let stack = ball(3.0);
    let cutter = Cutters::one(cutter_of(&stack, 0).unwrap());
    let s = settings(1.0);
    let passes = lines_of(&guide, &s, &cutter);
    let above: Vec<GuideFacet> = guide.iter().filter(|f| f.p.iter().all(|p| p[2] > 0.0)).copied().collect();
    let far = farthest(&above, &passes);
    assert!(far <= 0.5 * s.stepover * 1.05, "{far}");
    let got = cut(&part, &guide, &stack, &s);
    assert!(got.moves.iter().any(|m| m.kind == MoveKind::Linear && m.to[2] > 9.5));
    assert_eq!(got.findings.len(), 1, "the undercut half is said once: {:?}", got.findings);
}

#[test]
fn a_sharp_corner_is_filled_between_the_passes() {
    // A wedge with a 28 degree point.
    let c = [Vec2::new(0.0, 0.0), Vec2::new(40.0, 0.0), Vec2::new(40.0, 21.27)];
    let outer = Loop2 { segs: (0..3).map(|k| Seg2::Line { a: c[k], b: c[(k + 1) % 3] }).collect() };
    let body =
        ok(solidcraft_kernel::extrude(&Plane::named("XY").unwrap(), &[solidcraft_kernel_api::record::Region2 { outer, holes: vec![] }], 0.0, 10.0))
            .remove(0);
    let (part, guide) = read(&body, &|lo, _| lo[2] > 9.9);
    let stack = ball(3.0);
    let cutter = Cutters::one(cutter_of(&stack, 0).unwrap());
    let s = settings(1.0);
    let passes = lines_of(&guide, &s, &cutter);
    let far = farthest(&guide, &passes);
    assert!(far <= 0.5 * s.stepover * 1.05, "{far}");
    cut(&part, &guide, &stack, &s);
}

/// A block 10 high whose top is a strip along x, `wide[0]` across at x 0 and `wide[1]` at x 40.
fn strip(wide: [f64; 2]) -> solidcraft_kernel::Body {
    let c = [Vec2::new(0.0, 0.0), Vec2::new(40.0, 0.0), Vec2::new(40.0, wide[1]), Vec2::new(0.0, wide[0])];
    let outer = Loop2 { segs: (0..4).map(|k| Seg2::Line { a: c[k], b: c[(k + 1) % 4] }).collect() };
    ok(solidcraft_kernel::extrude(&Plane::named("XY").unwrap(), &[solidcraft_kernel_api::record::Region2 { outer, holes: vec![] }], 0.0, 10.0))
        .remove(0)
}

#[test]
fn between_two_curves_the_passes_turn_from_one_into_the_other() {
    let (part, guide) = read(&strip([20.0, 12.0]), &|lo, _| lo[2] > 9.9);
    let sides = [vec![vec![[0.0, 0.0, 10.0], [40.0, 0.0, 10.0]]], vec![vec![[0.0, 20.0, 10.0], [40.0, 12.0, 10.0]]]];
    let stack = ball(3.0);
    let cutters = Cutters::one(cutter_of(&stack, 0).unwrap());
    let s = Blend { between: Some(sides.clone()), ..settings(1.0) };
    let passes = lines_of(&guide, &s, &cutters);
    // Every one goes end to end; the first along one side, the last along the other.
    assert!((20..=23).contains(&passes.len()), "{} passes", passes.len());
    for (l, closed) in &passes {
        let (lo, hi) = l.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |a, p| (a.0.min(p[0]), a.1.max(p[0])));
        assert!(!closed && lo < 0.01 && hi > 39.99, "a pass from {lo} to {hi}");
    }
    let (first, last) = (&passes[0].0, &passes[passes.len() - 1].0);
    assert!(first.iter().all(|p| p[1].abs() < 0.02));
    assert!(last.iter().all(|p| (p[1] - (20.0 - 0.2 * p[0])).abs() < 0.02));
    let far = farthest(&guide, &passes);
    assert!(far <= 0.5 * s.stepover * 1.01, "{far}");
    let got = cut(&part, &guide, &stack, &s);
    assert!(got.findings.is_empty(), "{:?}", got.findings);
    // With an extension the ends run past, and the sides stay where they were.
    let got = cut(&part, &guide, &stack, &Blend { extension: 5.0, ..s });
    let cuts: Vec<_> = got.moves.iter().filter(|m| m.kind == MoveKind::Linear).map(|m| m.to).collect();
    let most = |k: usize, sign: f64| cuts.iter().map(|p| sign * p[k]).fold(f64::NEG_INFINITY, f64::max);
    assert!((44.0..45.1).contains(&most(0, 1.0)) && (4.0..5.1).contains(&most(0, -1.0)), "{} {}", most(0, 1.0), most(0, -1.0));
    assert!(most(1, -1.0) < 0.1 && most(1, 1.0) < 21.2);
}

#[test]
fn between_the_two_ends_of_a_boss_side_the_passes_close() {
    // The flat ring round a hole: from its rim out to a round edge.
    let disk = ok(solidcraft_kernel::cylinder(Vec3::new(0.0, 0.0, 0.0), Vec3::new(0.0, 0.0, 1.0), 20.0, 10.0));
    let hole = ok(solidcraft_kernel::cylinder(Vec3::new(4.0, 0.0, -1.0), Vec3::new(0.0, 0.0, 1.0), 8.0, 12.0));
    let body = ok(solidcraft_kernel::ops::boolean(&disk, &hole, solidcraft_kernel::BoolOp::Cut)).expect("a ring");
    let (part, guide) = read(&body, &|lo, _| lo[2] > 9.9);
    let round = |x: f64, r: f64| {
        vec![(0..=2000).map(|k| (k as f64 * std::f64::consts::TAU / 2000.0).sin_cos()).map(|(s, c)| [x + r * c, r * s, 10.0]).collect()]
    };
    let s = Blend { between: Some([round(4.0, 8.0), round(0.0, 20.0)]), direction: CutDirection::Climb, ..settings(1.0) };
    let stack = ball(3.0);
    let passes = lines_of(&guide, &s, &Cutters::one(cutter_of(&stack, 0).unwrap()));
    assert!(passes.iter().all(|p| p.1), "every pass goes right round");
    let far = farthest(&guide, &passes);
    assert!(far <= 0.5 * s.stepover * 1.03, "{far}");
    cut(&part, &guide, &stack, &s);
}

#[test]
fn a_picked_face_the_two_curves_do_not_join_is_named_red() {
    let low = ok(solidcraft_kernel::box_solid(Vec3::new(0.0, 20.0, 0.0), Vec3::new(40.0, 40.0, 4.0)));
    let body = ok(solidcraft_kernel::ops::boolean(&strip([20.0, 20.0]), &low, solidcraft_kernel::BoolOp::Union)).expect("a step");
    let (part, guide) = read(&body, &|lo, hi| lo[2] > 9.9 || (lo[2] > 3.9 && hi[2] < 4.1));
    let sides = [vec![vec![[0.0, 0.0, 10.0], [40.0, 0.0, 10.0]]], vec![vec![[0.0, 20.0, 10.0], [40.0, 20.0, 10.0]]]];
    let got = cut(&part, &guide, &ball(3.0), &Blend { between: Some(sides), ..settings(1.0) });
    assert!(got.findings.iter().any(|f| format!("{:?}", f.kind).contains(UNJOINED_NOTE)), "{:?}", got.findings);
    let cutters = Cutters::one(cutter_of(&ball(3.0), 0).unwrap());
    let nowhere = Blend { between: Some([vec![vec![[0.0, 9.0, 10.0], [40.0, 9.0, 10.0]]], vec![]]), ..settings(1.0) };
    assert!(blend(&part, &guide, &ball(3.0), &cutters, &nowhere, Stop::NEVER).is_err());
}

#[test]
fn a_picked_edge_that_is_not_on_the_faces_is_named_red() {
    let (part, guide) = read(&strip([20.0, 20.0]), &|lo, _| lo[2] > 9.9);
    let good = vec![[0.0, 0.0, 10.0], [40.0, 0.0, 10.0]];
    // The strip's bottom edge, on the wall under the picked top.
    let under = vec![[0.0, 0.0, 0.0], [40.0, 0.0, 0.0]];
    let end = vec![vec![[0.0, 20.0, 10.0], [40.0, 20.0, 10.0]]];
    let named = |start| {
        let got = cut(&part, &guide, &ball(3.0), &Blend { between: Some([start, end.clone()]), ..settings(1.0) });
        got.findings.iter().any(|f| format!("{:?}", f.kind).contains(OFF_FACES_NOTE))
    };
    assert!(named(vec![good.clone(), under]));
    assert!(!named(vec![good]));
}

#[test]
fn the_same_edge_for_both_curves_is_refused_in_plain_words() {
    let (part, guide) = read(&strip([20.0, 20.0]), &|lo, _| lo[2] > 9.9);
    let edge = vec![vec![[0.0, 0.0, 10.0], [40.0, 0.0, 10.0]]];
    let cutters = Cutters::one(cutter_of(&ball(3.0), 0).unwrap());
    let s = Blend { between: Some([edge.clone(), edge]), ..settings(1.0) };
    let got = blend(&part, &guide, &ball(3.0), &cutters, &s, Stop::NEVER);
    assert!(matches!(got, Err(solidcraft_cam_surface::SurfaceError::SameCurve)));
}

#[test]
fn two_curves_that_share_a_corner_fan_out_of_it() {
    // Two sides of a flat top that meet at the origin: the passes turn from one to the other
    // about that corner.
    let (part, guide) = read(&strip([20.0, 20.0]), &|lo, _| lo[2] > 9.9);
    let sides = [vec![vec![[0.0, 0.0, 10.0], [40.0, 0.0, 10.0]]], vec![vec![[0.0, 0.0, 10.0], [0.0, 20.0, 10.0]]]];
    let stack = ball(3.0);
    let s = Blend { between: Some(sides), ..settings(1.0) };
    let cutters = Cutters::one(cutter_of(&stack, 0).unwrap());
    let passes = lines_of(&guide, &s, &cutters);
    assert!(passes.len() >= 20, "{} passes", passes.len());
    // Everywhere but within two passes of the corner, half a stepover holds.
    let places = (0..=80).flat_map(|i| (0..=40).map(move |j| [0.5 * f64::from(i), 0.5 * f64::from(j), 10.0]));
    let far = places.filter(|p| p[0].hypot(p[1]) > 2.0).map(|p| off(p, &passes)).fold(0.0, f64::max);
    assert!(far <= 0.5 * s.stepover * 1.01, "{far} in {} passes; {} with the corner", passes.len(), farthest(&guide, &passes));
    let got = cut(&part, &guide, &stack, &s);
    let cuts = got.moves.iter().filter(|m| m.kind == MoveKind::Linear);
    assert!(cuts.map(|m| m.to[2]).fold(f64::INFINITY, f64::min) > 9.99, "cut into the top");
}

/// Vera, 2026-12-25: the same edges each time, whatever order the faces come in, and the other two
/// for a tick.
#[test]
fn a_square_goes_the_same_way_each_time_and_the_other_way_when_turned() {
    let cutter = Cutters::one(cutter_of(&ball(3.0), 0).unwrap());
    // Square, and a hair (under 1%) longer each way.
    for [x, y] in [[20.0, 20.0], [20.0, 20.15], [20.15, 20.0]] {
        let (_, guide) = top_of(&[[0.0, 0.0], [x, 0.0], [x, y], [0.0, y]]);
        let way = |g: &[GuideFacet], turned: bool| {
            let passes = lines_of(g, &Blend { turned, ..settings(1.0) }, &cutter);
            assert!(farthest(&guide, &passes) <= 0.5 * 1.05, "{x} by {y}");
            usize::from(passes.iter().all(|(l, _)| (l[0][0] - l[l.len() - 1][0]).abs() < 0.01))
        };
        let mut back = guide.clone();
        back.reverse();
        assert_eq!([way(&guide, false), way(&back, false), way(&guide, true)], [0, 0, 1], "{x} by {y}");
    }
    // A strip turned over has short passes across it; a ring has no other two edges.
    let (_, guide) = read(&strip([20.0, 12.0]), &|lo, _| lo[2] > 9.9);
    let passes = lines_of(&guide, &Blend { turned: true, ..settings(1.0) }, &cutter);
    // The longer side is 40.8 long.
    assert_eq!(passes.len(), 42);
    assert!(farthest(&guide, &passes) <= 0.5 * 1.05);
    let ring = fillet_round_a_boss().1;
    assert_eq!(lines_of(&ring, &Blend { turned: true, ..settings(0.5) }, &cutter), lines_of(&ring, &settings(0.5), &cutter));
}

/// Vera, 2026-12-25: where the faces narrow the passes don't bunch up and rub.
#[test]
fn where_a_face_narrows_every_other_pass_ends() {
    let (part, guide) = read(&strip([20.0, 1.0]), &|lo, _| lo[2] > 9.9);
    let stack = ball(3.0);
    let cutter = Cutters::one(cutter_of(&stack, 0).unwrap());
    for extension in [0.0, 3.0] {
        let s = Blend { extension, ..settings(1.0) };
        let passes = lines_of(&guide, &s, &cutter);
        let far = farthest(&guide, &passes);
        assert!(far <= 0.5 * 1.05, "{far}");
        let through = |x: f64| {
            passes
                .iter()
                .filter(|(l, _)| {
                    l.iter().any(|p| p[0] <= x) && l.iter().any(|p| p[0] >= x) && l.iter().any(|p| p[1] > -0.01) && l.iter().any(|p| p[1] < 20.1)
                })
                .count()
        };
        let (wide, narrow) = (through(1.0), through(39.5));
        assert!(wide >= 20 && narrow <= 9, "{wide} passes at the wide end, {narrow} at the narrow one");
        // One that ends on the face is not carried on past where it ends.
        let whole = lines_of(&guide, &settings(1.0), &cutter);
        if extension > 0.0 {
            assert!(whole.iter().filter(|(l, _)| l.iter().all(|p| p[0] < 38.0)).count() > 5);
            assert_eq!(
                whole.iter().filter(|(l, _)| l.iter().all(|p| p[0] < 38.0)).count(),
                passes.iter().filter(|(l, _)| l.iter().all(|p| p[0] < 38.0)).count()
            );
        }
        let got = cut(&part, &guide, &stack, &s);
        assert!(got.findings.is_empty(), "{:?}", got.findings);
    }
}

/// Vera, 2026-12-25: at a hole's rim the tool stays level, and never goes down over it.
#[test]
fn over_a_hole_the_tool_stays_at_the_plates_top() {
    let hole = ok(solidcraft_kernel::cylinder(Vec3::new(20.0, 15.0, -1.0), Vec3::Z, 6.0, 12.0));
    let body = ok(solidcraft_kernel::ops::boolean(&block(), &hole, solidcraft_kernel::BoolOp::Cut)).expect("a hole");
    let (part, guide) = read(&body, &|lo, _| lo[2] > 9.9);
    for extension in [0.0, 4.0] {
        let got = cut(&part, &guide, &ball(3.0), &Blend { extension, floor: 0.0, ..settings(1.0) });
        let low = got.moves.iter().map(|m| m.to[2]).fold(f64::INFINITY, f64::min);
        assert!(low > 10.0 - 2.0 * TOL, "extension {extension}: down to {low}");
        assert!(got.findings.is_empty(), "{:?}", got.findings);
    }
}

/// Vera, 2026-12-25: past an edge with a lower step beyond it, the tool goes no lower than the plane.
#[test]
fn an_extension_does_not_drop_onto_a_lower_step() {
    let foot = ok(solidcraft_kernel::box_solid(Vec3::new(-20.0, -20.0, -5.0), Vec3::new(60.0, 50.0, 4.0)));
    let body = ok(solidcraft_kernel::ops::boolean(&block(), &foot, solidcraft_kernel::BoolOp::Union)).expect("one body");
    let (part, guide) = read(&body, &|lo, _| lo[2] > 9.9);
    let got = cut(&part, &guide, &ball(3.0), &Blend { extension: 6.0, floor: 0.0, ..settings(1.0) });
    let low = got.moves.iter().map(|m| m.to[2]).fold(f64::INFINITY, f64::min);
    assert!(low > 10.0 - 2.0 * TOL, "down to {low}");
    assert!(got.moves.iter().any(|m| m.to[0] > 45.9), "and it runs its whole length");
}

/// Vera, 2026-12-25: next to the two points of a round face, no moves under .010 in.
#[test]
fn a_round_faces_first_and_last_passes_are_not_dabs() {
    let c: Vec<[f64; 2]> = (0..90).map(|k| k as f64 * std::f64::consts::PI / 45.0).map(|a| [15.0 * a.cos(), 15.0 * a.sin()]).collect();
    let (part, guide) = top_of(&c);
    let stack = ball(3.0);
    let s = settings(1.0);
    let passes = lines_of(&guide, &s, &Cutters::one(cutter_of(&stack, 0).unwrap()));
    let far = farthest(&guide, &passes);
    assert!(far <= 0.6 * 1.05, "{far}");
    let short = passes.iter().map(|(l, _)| l.windows(2).map(|w| len(sub(w[1], w[0]))).sum::<f64>()).fold(f64::INFINITY, f64::min);
    assert!(short > 1.0, "the shortest pass is {short}");
    let got = cut(&part, &guide, &stack, &s);
    let mut least = f64::INFINITY;
    let mut at: Option<[f64; 3]> = None;
    for m in &got.moves {
        if let Some(a) = at.filter(|_| m.kind == MoveKind::Linear && m.to[0].abs().max(m.to[1].abs()) > 13.0) {
            least = least.min(len(sub(m.to, a)));
        }
        at = Some(m.to);
    }
    assert!(least > 0.254, "a move of {least}");
}
