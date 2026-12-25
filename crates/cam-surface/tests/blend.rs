//! Blend finishing on exact faces: passes that step in from the picked faces' outline.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use cad_geom::det::DetMath;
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
        order: BlendOrder::OutsideIn,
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

#[test]
fn passes_on_a_flat_step_in_evenly_and_reach_the_middle() {
    let (part, guide) = read(&block(), &|lo, _| lo[2] > 9.9);
    let stack = ball(3.0);
    let cutter = Cutters::one(cutter_of(&stack, 0).unwrap());
    let s = settings(1.7);
    let passes = lines_of(&guide, &s, &cutter);
    // Every place of a pass is as far in from the edge as the pass is, and passes close.
    for (l, _) in &passes {
        let depth = |p: &[f64; 3]| p[0].min(40.0 - p[0]).min(p[1]).min(30.0 - p[1]);
        let (lo, hi) = l.iter().map(depth).fold((f64::INFINITY, 0.0f64), |a, d| (a.0.min(d), a.1.max(d)));
        // Square corners come out a hair round.
        assert!(hi - lo < 0.15, "one pass is {lo} to {hi} in");
    }
    let far = farthest(&guide, &passes);
    // A square corner's middle is 0.59 of a stepover from the passes either side.
    assert!(far <= 0.5 * s.stepover * 1.22, "{far}");
    assert!(passes.len() < 14, "nine steps in, and a few short ones: {}", passes.len());
    let got = cut(&part, &guide, &stack, &s);
    assert!(got.findings.is_empty(), "{:?}", got.findings);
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
    // Passes only start or stop on the short ones where two sides meet, never at the seam.
    for (l, closed) in passes.iter().filter(|p| p.0.iter().any(|p| (p[0] - 36.0).abs() < 1e-6)) {
        assert!(*closed || l.iter().all(|p| p[1].min(30.0 - p[1]) > 2.0), "a pass stops at the seam");
    }
    let far = farthest(&guide, &passes);
    assert!(far <= 0.5 * s.stepover * 1.22, "{far}");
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
    // Each pass is level, and each the same way round the dome above the last.
    let mut last: Option<f64> = None;
    for (l, _) in &passes {
        let angle = |p: &[f64; 3]| (p[2] / 20.0).clamp(-1.0, 1.0).det_asin() * 20.0;
        let (lo, hi) = l.iter().map(angle).fold((f64::INFINITY, f64::NEG_INFINITY), |a, d| (a.0.min(d), a.1.max(d)));
        assert!(hi - lo < 0.08, "one pass runs from {lo} to {hi} up the dome");
        if let Some(b) = last {
            assert!(lo - b > 0.0 && hi - b <= 0.9 * 1.05, "{b} then {lo} to {hi}");
        }
        last = Some(0.5 * (lo + hi));
    }
    let far = farthest(&guide, &passes);
    assert!(far <= 0.5 * s.stepover * 1.03, "{far}");
    cut(&part, &guide, &stack, &s);
}

#[test]
fn passes_step_out_from_a_hole_as_they_step_in_from_the_outside() {
    let body = ok(solidcraft_kernel::ops::boolean(
        &block(),
        &ok(solidcraft_kernel::cylinder(Vec3::new(14.0, 13.0, -1.0), Vec3::new(0.0, 0.0, 1.0), 6.0, 12.0)),
        solidcraft_kernel::BoolOp::Cut,
    ))
    .expect("a hole");
    let (part, guide) = read(&body, &|lo, _| lo[2] > 9.9);
    let stack = ball(3.0);
    let cutter = Cutters::one(cutter_of(&stack, 0).unwrap());
    for order in [BlendOrder::OutsideIn, BlendOrder::InsideOut] {
        let s = Blend { order, ..settings(1.0) };
        let passes = lines_of(&guide, &s, &cutter);
        let far = farthest(&guide, &passes);
        assert!(far <= 0.5 * s.stepover * 1.22, "{far}");
        cut(&part, &guide, &stack, &s);
    }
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
fn passes_cut_one_way_step_over_to_the_next_one_in() {
    let (part, guide) = read(&block(), &|lo, hi| lo[2] > 9.9 && hi[2] < 10.1);
    let s = Blend { direction: CutDirection::Climb, ..settings(1.0) };
    let got = cut(&part, &guide, &ball(3.0), &s);
    let closed = lines_of(&guide, &s, &Cutters::one(cutter_of(&ball(3.0), 0).unwrap())).iter().filter(|l| l.1).count();
    let near = |a: [f64; 3], b: [f64; 3]| (a[0] - b[0]).det_hypot(a[1] - b[1]) < 2.0;
    // Up from a place and down again within two stepovers of it: a lift the step over saves.
    let mut wasted = 0;
    for (i, w) in got.moves.windows(2).enumerate() {
        if w[1].to[2] >= s.link_z - 1e-9 && w[0].to[2] < 20.0 {
            let down = got.moves[i + 2..].iter().find(|m| m.to[2] < 20.0);
            wasted += usize::from(down.is_some_and(|m| near(m.to, w[0].to)));
        }
    }
    assert!(closed > 10 && wasted <= 2, "{wasted} lifts between {closed} closed passes");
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
    assert!(far <= 0.5 * s.stepover * 1.22, "{far}");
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
        vec![(0..=2000).map(|k| (k as f64 * std::f64::consts::TAU / 2000.0).det_sin_cos()).map(|(s, c)| [x + r * c, r * s, 10.0]).collect()]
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
    let far = places.filter(|p| p[0].det_hypot(p[1]) > 2.0).map(|p| off(p, &passes)).fold(0.0, f64::max);
    assert!(far <= 0.5 * s.stepover * 1.01, "{far} in {} passes; {} with the corner", passes.len(), farthest(&guide, &passes));
    let got = cut(&part, &guide, &stack, &s);
    let cuts = got.moves.iter().filter(|m| m.kind == MoveKind::Linear);
    assert!(cuts.map(|m| m.to[2]).fold(f64::INFINITY, f64::min) > 9.99, "cut into the top");
}
