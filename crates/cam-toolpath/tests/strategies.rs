//! The 2.5D strategies on analytic parts: every expected value is worked out by hand from the
//! shape (rectangles, circles, islands), never taken from another CAM product.

use std::f64::consts::{FRAC_1_SQRT_2, FRAC_PI_2, PI, SQRT_2, TAU};

use solidcraft_cam_model::{
    Compensation, Coolant, DEFAULT_CHAMFER_CUSP, DrillCycle, EdgeProfile, Engrave, EngraveContent, FaceDirection, Finding, FindingKind, HeavyBite,
    HoleChamfer, Leads, Move, MoveKind, MoveRole, Operation, OperationKind, Passes, Setup, Side, Stock, Strategy, TabPlacement, Tabs, Tool, ToolKind,
    Toolpath, Wcs, WorkOffset,
};
use solidcraft_cam_toolpath::fixtures::{OwnSection, corner_heights};
use solidcraft_cam_toolpath::offset::{offset_regions, segment_band};
use solidcraft_cam_toolpath::probe::Obstacle;
use solidcraft_cam_toolpath::uncut::uncut;
use solidcraft_cam_toolpath::{
    Cutter, Feeds, Geometry, Hole, Loop2, MIN_ARC_CHORD, Region2, Seg2, Stop, ThreadHole, ToolpathError, Vec2, adaptive, chamfer, contour,
    depth_levels, drill, engagement, face, generate, generate_until, generate_with, link, pocket, slot,
};
use solidcraft_kernel::backend::Solidcore;
use solidcraft_kernel_api::Backend;
use solidcraft_kernel_api::regions::{RegionPlace, Regions};
use solidcraft_math::prelude::*;

const K: Solidcore = Solidcore;

fn v(x: f64, y: f64) -> Vec2 {
    Vec2::new(x, y)
}

fn rect(x0: f64, y0: f64, x1: f64, y1: f64) -> Loop2 {
    let (a, b, c, d) = (v(x0, y0), v(x1, y0), v(x1, y1), v(x0, y1));
    Loop2 { segs: vec![Seg2::Line { a, b }, Seg2::Line { a: b, b: c }, Seg2::Line { a: c, b: d }, Seg2::Line { a: d, b: a }] }
}

fn circle(c: Vec2, r: f64) -> Loop2 {
    Loop2::circle(c, r)
}

fn region(outer: Loop2, holes: Vec<Loop2>) -> Region2 {
    Region2 { outer, holes: holes.into_iter().map(|h| h.reversed()).collect() }
}

fn area(regions: &[Region2]) -> f64 {
    regions.iter().map(|r| r.area()).sum()
}

fn feeds() -> Feeds {
    Feeds { spindle_rpm: 8000.0, cutting: 1000.0, plunge: 300.0, ramp: 500.0, coolant: Coolant::Flood, feed_plane: None, light_cuts: 1.5, both_ways: false, link: None }
}

fn passes(top: f64, bottom: f64, stepdown: f64, stepover: f64) -> Passes {
    Passes {
        top,
        bottom,
        stepdown,
        stepover,
        radial_stock_to_leave: 0.0,
        axial_stock_to_leave: 0.0,
        clearance_height: top + 15.0,
        retract_height: top + 5.0,
        ramp_angle: None,
        lead_radius: 0.0,
        helix_diameter: None,
        feed_height: None,
        height_refs: None,
        leads: None,
        overlap: 0.0,
    }
}

/// Length of a move starting at `from`.
fn move_length(from: [f64; 3], m: &Move) -> f64 {
    let d = |a: [f64; 3], b: [f64; 3]| ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt();
    match &m.kind {
        MoveKind::Arc { center, ccw, .. } => {
            let a0 = (from[1] - center[1]).atan2(from[0] - center[0]);
            let a1 = (m.to[1] - center[1]).atan2(m.to[0] - center[0]);
            let mut sweep = if *ccw { a1 - a0 } else { a0 - a1 };
            sweep = sweep.rem_euclid(TAU);
            if sweep < 1e-9 {
                sweep = TAU;
            }
            let r = ((from[0] - center[0]).powi(2) + (from[1] - center[1]).powi(2)).sqrt();
            (r * sweep).hypot(m.to[2] - from[2])
        }
        _ => d(from, m.to),
    }
}

/// The length cut at height `z`: feed moves that start and end there.
fn cut_length_at(moves: &[Move], z: f64) -> f64 {
    let mut at = [f64::NAN; 3];
    let mut total = 0.0;
    for m in moves {
        if let MoveKind::Linear | MoveKind::Arc { .. } = m.kind
            && (at[2] - z).abs() < 1e-9
            && (m.to[2] - z).abs() < 1e-9
        {
            total += move_length(at, m);
        }
        if !matches!(m.kind, MoveKind::Section { .. }) {
            at = m.to;
        }
    }
    total
}

/// Points every `step` mm along each cutting move at height `z` (arcs sampled on their circle).
fn cut_points_at(moves: &[Move], z: f64, step: f64) -> Vec<Vec2> {
    let mut at = [f64::NAN; 3];
    let mut out = Vec::new();
    for m in moves {
        let on = (at[2] - z).abs() < 1e-9 && (m.to[2] - z).abs() < 1e-9;
        match &m.kind {
            MoveKind::Linear if on => {
                let n = (move_length(at, m) / step).ceil().max(1.0) as usize;
                out.extend((0..=n).map(|i| v(at[0], at[1]).lerp(v(m.to[0], m.to[1]), i as f64 / n as f64)));
            }
            MoveKind::Arc { center, ccw, .. } if on => {
                let c = v(center[0], center[1]);
                let r = v(at[0], at[1]).dist(c);
                let a0 = (at[1] - center[1]).atan2(at[0] - center[0]);
                let len = move_length(at, m);
                let sweep = len / r * if *ccw { 1.0 } else { -1.0 };
                let n = (len / step).ceil().max(1.0) as usize;
                out.extend((0..=n).map(|i| c + Vec2::from_angle(a0 + sweep * i as f64 / n as f64) * r));
            }
            _ => {}
        }
        if !matches!(m.kind, MoveKind::Section { .. }) {
            at = m.to;
        }
    }
    out
}

/// Signed area of the polygon through the cut points (positive counter-clockwise).
fn turning(points: &[Vec2]) -> f64 {
    points.windows(2).map(|w| w[0].cross(w[1])).sum::<f64>() / 2.0
}

// ---- offsets -------------------------------------------------------------------------------

/// The one finding of an operation `generate` could not make: George's go-through rule (2026-12-08)
/// gives an empty toolpath with the reason, never a refusal.
/// The sentence of an operation that cut nothing: no moves, and its first finding a red
/// `NotMade` (Verify Vera on #324: work not done ranks red, never a plain note).
fn not_made(made: Result<Toolpath, ToolpathError>) -> String {
    let t = made.expect("generate never refuses");
    assert!(t.moves.is_empty(), "{:?}", t.moves);
    assert!(t.findings.iter().any(|f| f.kind.holds_post()), "{:?}", t.findings);
    match &t.findings[0].kind {
        FindingKind::NotMade { why, .. } => why.clone(),
        k => panic!("{k:?}"),
    }
}

#[test]
fn an_operation_that_cuts_nothing_always_carries_a_red_finding() {
    use solidcraft_cam_toolpath::not_made as empty;
    // A value it can't use, through generate: a tool of no diameter.
    let geo = Geometry { regions: vec![region(rect(0.0, 0.0, 40.0, 30.0), vec![])], ..Default::default() };
    let face =
        op(Strategy::Face { passes: passes(0.0, -1.0, 1.0, 5.0), ends: None, finish_depth: 0.0, direction: Default::default(), outline: Vec::new(), boundary: None });
    let mut thin = tool();
    thin.diameter = 0.0;
    assert!(not_made(generate(&K, &setup(), &face, &thin, &geo)).starts_with("Nothing cut: check the tool diameter"));
    // Nothing picked, through generate: thread milling with no holes, further down.
    // Picked, and none of it could be read.
    let hole = |holes| {
        op(Strategy::Drill {
            holes,
            cycle: DrillCycle::Drill { dwell_s: 0.0 },
            chamfer: None,
            tip_through: false,
            break_through: 0.0,
            through_only: false,
            to_stock_bottom: false,
            bottom_face: None,
            feed_height: None,
            top: None,
        })
    };
    let said = |o: &Operation| not_made(generate(&K, &setup(), o, &tool(), &Geometry::default()));
    assert_eq!(said(&hole(vec![])), "Nothing cut: nothing is picked");
    assert_eq!(said(&hole(vec!["body1:f:h1".into()])), "Nothing cut: none of the picks could be read. Pick them again");
    // Too narrow for the tool: the red finding first, its own kind kept at its place after it.
    let t = empty(&face, &tool(), &geo, &ToolpathError::TooNarrow { x: 3.0, y: 4.0, needs: 2.5 });
    assert!(t.moves.is_empty());
    assert!(
        matches!(&t.findings[..], [a, b]
        if matches!(&a.kind, FindingKind::NotMade { lengths, .. } if lengths == &[tool().diameter, 2.5]) && a.at[..2] == [3.0, 4.0]
            && matches!(b.kind, FindingKind::TooNarrow { needs } if needs == 2.5)),
        "{:?}",
        t.findings
    );
    for e in [
        ToolpathError::Parameter { name: "stepover", value: -1.0 },
        ToolpathError::NoGeometry,
        ToolpathError::TooNarrow { x: 0.0, y: 0.0, needs: 1.0 },
        ToolpathError::NoEntry { x: 0.0, y: 0.0, helix_diameter: 5.0 },
        ToolpathError::Unreached { x: 0.0, y: 0.0 },
    ] {
        let t = empty(&face, &tool(), &geo, &e);
        assert!(t.moves.is_empty() && t.findings.iter().any(|f| f.kind.holds_post()), "{e:?}: {:?}", t.findings);
    }
}

#[test]
fn offsets_of_a_rectangle_are_exact() {
    let r = [region(rect(0.0, 0.0, 100.0, 50.0), vec![])];
    let grown = offset_regions(&K, &r, 5.0).unwrap();
    // A rectangle grown by d: its area, d along each side, and a full disk of d at the corners.
    assert!((area(&grown) - (5000.0 + 5.0 * 300.0 + PI * 25.0)).abs() < 1e-6, "{}", area(&grown));
    let shrunk = offset_regions(&K, &r, -5.0).unwrap();
    // Shrunk by d: (100 - 2d) x (50 - 2d) with sharp corners.
    assert!((area(&shrunk) - 90.0 * 40.0).abs() < 1e-6, "{}", area(&shrunk));
    assert!(offset_regions(&K, &r, -25.0).unwrap().iter().all(|r| r.area() < 1e-6));
}

#[test]
fn offsets_of_a_circle_and_an_island_are_exact() {
    let disk = [region(circle(v(0.0, 0.0), 20.0), vec![])];
    let shrunk = offset_regions(&K, &disk, -5.0).unwrap();
    assert!((area(&shrunk) - PI * 225.0).abs() < 1e-6);
    // A 100 x 50 pocket with a radius-10 boss in the middle, shrunk by 5: the walls move in 5 and
    // the boss grows to radius 15.
    let with_island = [region(rect(0.0, 0.0, 100.0, 50.0), vec![circle(v(50.0, 25.0), 10.0)])];
    let shrunk = offset_regions(&K, &with_island, -5.0).unwrap();
    assert!((area(&shrunk) - (90.0 * 40.0 - PI * 225.0)).abs() < 1e-6, "{}", area(&shrunk));
}

#[test]
fn an_arc_band_covers_its_centre_when_the_tool_is_wider_than_the_arc() {
    let arc = Seg2::Arc { center: v(0.0, 0.0), radius: 3.0, start: 0.0, sweep: PI / 2.0 };
    let pieces = segment_band(&arc, 5.0).unwrap();
    let band = solidcraft_cam_toolpath::offset::union_all(&K, pieces, Stop::NEVER).unwrap();
    let place = |p| band.iter().map(|r| K.region_place(r, p).unwrap()).find(|p| *p != RegionPlace::Outside).unwrap_or(RegionPlace::Outside);
    assert_eq!(place(v(0.0, 0.0)), RegionPlace::Inside);
    assert_eq!(place(v(-4.0, -4.0)), RegionPlace::Outside);
    assert_eq!(place(v(5.5, 5.5)), RegionPlace::Inside);
}

// ---- depths --------------------------------------------------------------------------------

#[test]
fn depth_levels_are_even_and_end_on_the_floor_plus_stock() {
    let mut p = passes(0.0, -10.0, 4.0, 4.0);
    let z = depth_levels(&p).unwrap();
    assert_eq!(z.len(), 3);
    assert!((z[0] + 10.0 / 3.0).abs() < 1e-9 && (z[1] + 20.0 / 3.0).abs() < 1e-9 && z[2] == -10.0);
    p.axial_stock_to_leave = 0.5;
    assert_eq!(*depth_levels(&p).unwrap().last().unwrap(), -9.5);
    p.stepdown = 10.0;
    assert_eq!(depth_levels(&p).unwrap().len(), 1);
    // A stepdown of 0 is one pass at full depth (George); a negative one is still refused.
    p.stepdown = 0.0;
    assert_eq!(depth_levels(&p).unwrap(), vec![-9.5]);
    p.stepdown = -1.0;
    assert!(depth_levels(&p).is_err());
}

// ---- contour -------------------------------------------------------------------------------

#[test]
fn outside_contour_of_a_rectangle_is_its_perimeter_plus_one_tool_circle() {
    let r = [region(rect(0.0, 0.0, 100.0, 50.0), vec![])];
    let p = passes(0.0, -10.0, 4.0, 4.0);
    let moves = contour::contour(&K, &r, Cutter { radius: 5.0, centre_cutting: None, corner: 0.0 }, Side::Outside, &p, &feeds(), Stop::NEVER).unwrap();
    for z in depth_levels(&p).unwrap() {
        let len = cut_length_at(&moves, z);
        assert!((len - (300.0 + TAU * 5.0)).abs() < 1e-6, "z {z}: {len}");
    }
    // Climb milling round the outside of a part runs clockwise.
    let pts = cut_points_at(&moves, -10.0, 1.0);
    assert!(turning(&pts) < 0.0);
    // Never inside the part grown by the tool radius.
    let keep = offset_regions(&K, &r, 5.0 - 1e-6).unwrap();
    for q in pts {
        assert!(keep.iter().all(|k| K.region_place(k, q).unwrap() != RegionPlace::Inside), "{q:?}");
    }
}

#[test]
fn inside_contour_of_a_circle_runs_counter_clockwise_at_radius_minus_tool() {
    let r = [region(circle(v(10.0, 10.0), 20.0), vec![])];
    let mut p = passes(0.0, -5.0, 5.0, 4.0);
    p.radial_stock_to_leave = 0.5;
    let moves = contour::contour(&K, &r, Cutter { radius: 5.0, centre_cutting: None, corner: 0.0 }, Side::Inside, &p, &feeds(), Stop::NEVER).unwrap();
    let len = cut_length_at(&moves, -5.0);
    assert!((len - TAU * 14.5).abs() < 1e-6, "{len}");
    let pts = cut_points_at(&moves, -5.0, 1.0);
    assert!(turning(&pts) > 0.0);
    for q in pts {
        assert!((q.dist(v(10.0, 10.0)) - 14.5).abs() < 1e-6);
    }
}

#[test]
fn a_lead_arc_enters_and_leaves_tangentially_on_the_free_side() {
    let r = [region(rect(0.0, 0.0, 100.0, 50.0), vec![])];
    let mut p = passes(0.0, -5.0, 5.0, 4.0);
    p.lead_radius = 3.0;
    let moves = contour::contour(&K, &r, Cutter { radius: 5.0, centre_cutting: None, corner: 0.0 }, Side::Outside, &p, &feeds(), Stop::NEVER).unwrap();
    // Contour plus two quarter arcs of radius 3.
    let len = cut_length_at(&moves, -5.0);
    assert!((len - (300.0 + TAU * 5.0 + PI * 3.0)).abs() < 1e-6, "{len}");
    let arcs = moves.iter().filter(|m| matches!(m.kind, MoveKind::Arc { .. })).count();
    assert!(arcs >= 6, "{arcs}");
    // The lead meets the wall at a corner (George: a mid-face lead leaves a mark): the lead-in
    // ends in the middle of the tool's arc round a corner of the part, 45 degrees out.
    let first_arc = moves.iter().find(|m| matches!(m.kind, MoveKind::Arc { .. }) && (m.to[2] + 5.0).abs() < 1e-9).unwrap();
    let q = first_arc.to;
    let at_corner = [[0.0, 0.0], [100.0, 0.0], [100.0, 50.0], [0.0, 50.0]].iter().any(|c| {
        let (dx, dy) = (q[0] - c[0], q[1] - c[1]);
        (dx.hypot(dy) - 5.0).abs() < 1e-6 && (dx.abs() - dy.abs()).abs() < 1e-6
    });
    assert!(at_corner, "the lead meets the wall at {q:?}");
}

#[test]
fn an_outside_contour_goes_round_a_boss_picked_with_the_floor_it_stands_on() {
    // A 10 round boss on a 60 x 40 floor, both picked, with the 10 mm tool: round the floor 5 out,
    // and round the boss 5 off its wall. Two outlines side by side that touch are still one.
    let floor = || region(rect(0.0, 0.0, 60.0, 40.0), vec![]);
    let boss = Region2 { outer: Loop2::circle(Vec2::new(30.0, 20.0), 5.0), holes: Vec::new() };
    let round = |regions: &[Region2]| {
        let cutter = Cutter { radius: 5.0, centre_cutting: None, corner: 0.0 };
        contour::centre_loops(&K, regions, cutter, Side::Outside, 0.0, Stop::NEVER).unwrap().loops
    };
    for picks in [vec![floor(), boss.clone()], vec![boss, floor()]] {
        let loops = round(&picks);
        assert_eq!(loops.len(), 2);
        let near = |l: &Loop2| l.segs.iter().map(|s| s.start().dist(Vec2::new(30.0, 20.0))).fold(f64::INFINITY, f64::min);
        assert!(loops.iter().any(|l| (near(l) - 10.0).abs() < 1e-6), "round the boss");
        assert!(loops.iter().any(|l| near(l) > 24.0), "round the floor");
    }
    assert_eq!(round(&[floor(), region(rect(60.0, 0.0, 90.0, 40.0), vec![])]).len(), 1);
    // Both are led onto and off on an arc (Verify Vera, 2026-12-23: the boss, standing inside the
    // floor's outline, was gone straight down onto).
    let mut p = passes(0.0, -5.0, 5.0, 4.0);
    p.lead_radius = 2.0;
    let picks = [floor(), Region2 { outer: Loop2::circle(Vec2::new(30.0, 20.0), 5.0), holes: Vec::new() }];
    let moves = contour::contour(&K, &picks, Cutter { radius: 5.0, centre_cutting: None, corner: 0.0 }, Side::Outside, &p, &feeds(), Stop::NEVER).unwrap();
    let leads = |role| moves.iter().filter(|m| m.role == role && matches!(m.kind, MoveKind::Arc { .. }) && m.to[2] == -5.0).count();
    assert_eq!((leads(solidcraft_cam_model::MoveRole::LeadIn), leads(solidcraft_cam_model::MoveRole::LeadOut)), (2, 2));
}

#[test]
fn a_lead_round_a_boss_keeps_out_of_the_wall_round_its_floor() {
    // Verify Vera, 2026-12-23: a 40 x 40 floor with a 10 round boss in its middle, both picked, and
    // a wall all round it. The 10 mm tool goes round the boss with 5 to spare to the wall: a 2 mm
    // lead goes on and off on arcs, an 8 mm one would cut into the wall, so it is left out and said.
    let floor = rect(0.0, 0.0, 40.0, 40.0);
    let boss = Region2 { outer: Loop2::circle(Vec2::new(20.0, 20.0), 5.0), holes: Vec::new() };
    let wall = region(rect(-30.0, -30.0, 70.0, 70.0), vec![floor.clone()]);
    let make = |lead: f64| {
        let own = OwnSection { name: "Part".into(), regions: vec![wall.clone()], bottom: -5.0, top: 0.0, over: None };
        let geo = Geometry { regions: vec![region(floor.clone(), vec![]), boss.clone()], own_part: vec![own], ..Default::default() };
        let p = Passes { lead_radius: lead, ..passes(0.0, -5.0, 5.0, 4.0) };
        generate(&K, &setup(), &op(contour_outside(p)), &tool(), &geo).unwrap()
    };
    let leads = |tp: &Toolpath| {
        use solidcraft_cam_model::MoveRole::{LeadIn, LeadOut};
        tp.moves.iter().filter(|m| matches!(m.role, LeadIn | LeadOut) && matches!(m.kind, MoveKind::Arc { .. })).count()
    };
    let said =
        |tp: &Toolpath| tp.findings.iter().any(|f| matches!(&f.kind, FindingKind::Note { text, .. } if text.contains("no room for a ramp or lead")));
    let (short, long) = (make(2.0), make(8.0));
    assert!(leads(&short) == 2 && !said(&short), "{:?}", short.findings);
    assert!(leads(&long) == 0 && said(&long), "{:?}", long.findings);
    for tp in [&short, &long] {
        let low: Vec<_> = tp.moves.iter().filter(|m| m.to[2] < -4.9).collect();
        assert!(!low.is_empty(), "the boss is gone round");
        let out = low.iter().map(|m| (m.to[0] - 20.0).abs().max((m.to[1] - 20.0).abs())).fold(0.0, f64::max);
        assert!(out <= 15.0 + 0.02, "{} into the wall", out - 15.0);
    }
}

#[test]
fn a_contour_cuts_each_loop_on_its_own_side() {
    // George, 2026-12-26: "The side selection should be per loop." A 60 x 40 pocket wall from
    // inside, a 40 round boss beside it from outside, and a line round a third loop: one toolpath,
    // the same moves as a contour of each, one after the other.
    let loops = [
        (Side::Inside, region(rect(0.0, 0.0, 60.0, 40.0), vec![])),
        (Side::Outside, region(circle(v(120.0, 20.0), 20.0), vec![])),
        (Side::On, region(rect(200.0, 0.0, 240.0, 40.0), vec![])),
    ];
    let contour = |side: Side, tabs: Option<Tabs>, entry: Option<[f64; 3]>, on: bool| {
        let mut p = passes(0.0, -5.0, 5.0, 4.0);
        p.lead_radius = 2.0;
        p.radial_stock_to_leave = if on { 0.0 } else { 0.5 };
        let (stepovers, finish_passes) = if on { (1, 0) } else { (2, 1) };
        Strategy::Contour2d {
            edges: vec!["Part::e1".into()],
            passes: p,
            side,
            stepovers,
            finish_passes,
            finish_stepover: 0.25,
            tabs,
            entry,
            open_chain: false,
            sides: vec![],
            spring_pass: false,
            full_passes: false,
            silhouette: None,
        }
    };
    let make = |s: Strategy, comp: Compensation, g: &Geometry| generate(&K, &setup(), &comp_op(s, comp), &tool(), g).unwrap();
    let one = |r: &Region2| Geometry { regions: vec![r.clone()], ..Default::default() };
    let all = Geometry {
        by_side: loops.iter().map(|(side, r)| solidcraft_cam_toolpath::SideGroup { side: *side, geometry: one(r), body: "Part".into() }).collect(),
        ..Default::default()
    };
    let tab_at = |points: Vec<[f64; 3]>| Some(Tabs { placement: TabPlacement::At { points }, height: 1.0, width: 6.0, ramp: false });
    let (by_boss, by_line) = ([120.0, 40.0, 0.0], [220.0, 0.0, 0.0]);
    let start = [60.0, 30.0, 0.0];
    for comp in [Compensation::Computer, Compensation::Wear] {
        let whole = make(contour(Side::Outside, tab_at(vec![by_boss, by_line]), Some(start), false), comp, &all);
        let mut apart = Vec::new();
        for (side, r) in &loops {
            // The picked start goes to the pocket, each tab to the loop it is on; the line takes no
            // stock, no compensation and one pass.
            let on = *side == Side::On;
            let (tabs, entry) = match side {
                Side::Inside => (None, Some(start)),
                Side::Outside => (tab_at(vec![by_boss]), None),
                Side::On => (tab_at(vec![by_line]), None),
            };
            let alone = make(contour(*side, tabs, entry, on), if on { Compensation::Computer } else { comp }, &one(r));
            assert!(!alone.moves.is_empty(), "{side:?}: {:?}", alone.findings);
            apart.extend(alone.moves);
        }
        assert_eq!(whole.moves, apart, "{comp:?}");
        assert!(whole.control_profile.is_none_or(|p| p.len() == whole.moves.len()), "{comp:?}");
        let lost = |f: &Finding| matches!(f.kind, FindingKind::NotMade { .. } | FindingKind::LeftUncut { .. });
        assert!(!whole.findings.iter().any(lost), "{:?}", whole.findings);
    }
    // One loop the tool can't go into is said in red, and the others are still cut.
    let mut narrow = all.clone();
    narrow.by_side[0].geometry = one(&region(rect(0.0, 0.0, 60.0, 4.0), vec![]));
    let some = make(contour(Side::Outside, None, None, false), Compensation::Computer, &narrow);
    assert!(some.moves.iter().any(|m| m.to[0] > 90.0 && m.to[2] < -4.9), "the boss is still cut");
    let named = |f: &&Finding| matches!(f.kind, FindingKind::LeftUncut { .. } | FindingKind::TooNarrow { .. });
    let red = some.findings.iter().find(named).expect("the slot is named");
    assert!(red.at[0] <= 60.0, "{red:?}");
}

#[test]
fn a_boss_cut_from_outside_in_a_pocket_cut_from_inside_keeps_its_passes_in_the_pocket() {
    // Verify Vera, 2026-12-26: a 60 x 40 pocket and a 10 round boss in it, roughed round with many
    // stepovers. The outer passes run far past the pocket's walls: nothing is cut there.
    use solidcraft_cam_toolpath::SideGroup;
    let off = |p: [f64; 3], [x0, y0, x1, y1]: [f64; 4]| (x0 - p[0]).max(p[0] - x1).max(0.0).hypot((y0 - p[1]).max(p[1] - y1).max(0.0));
    let boss = |x: f64| region(circle(v(x, 20.0), 5.0), vec![]);
    let make = |stepovers: u32, wall: Geometry, x: f64| {
        let strategy = Strategy::Contour2d {
            edges: vec!["Part::e1".into()],
            passes: passes(0.0, -5.0, 5.0, 8.0),
            side: Side::Outside,
            stepovers,
            finish_passes: 0,
            finish_stepover: 0.0,
            tabs: None,
            entry: None,
            open_chain: false,
            sides: vec![],
            spring_pass: false,
            full_passes: false,
            silhouette: None,
        };
        let round = Geometry { regions: vec![boss(x)], top: Some(0.0), ..Default::default() };
        let group = |side, geometry| SideGroup { side, geometry, body: "Part".into() };
        let by_side = vec![group(Side::Inside, wall), group(Side::Outside, round)];
        generate(&K, &setup(), &op(strategy), &tool(), &Geometry { by_side, ..Default::default() }).unwrap()
    };
    let low = |tp: &Toolpath| tp.moves.iter().filter(|m| m.to[2] < -4.9).map(|m| m.to).collect::<Vec<_>>();
    let in_pocket = |tp: &Toolpath| {
        let low = low(tp);
        assert!(low.iter().any(|p| (p[0] - 15.0).hypot(p[1] - 20.0) < 10.1), "the boss is gone round: {:?}", tp.findings);
        for p in low {
            assert!(p[0] > 4.98 && p[0] < 55.02 && p[1] > 4.98 && p[1] < 35.02, "{p:?} is in the wall");
        }
    };
    let pocket = |outline: Loop2| Geometry { regions: vec![region(outline, vec![])], top: Some(0.0), ..Default::default() };
    let square = rect(0.0, 0.0, 60.0, 40.0);
    in_pocket(&make(6, pocket(square.clone()), 15.0));

    // The outline of another CAD's file: its corners miss each other by a hair, and still count. Of one
    // with a side missing it is said that nothing keeps the boss's pass out of its wall.
    let loose = |gap: f64| {
        let side = |s: &Seg2| Seg2::Line { a: s.start(), b: s.end() + (s.start() - s.end()).normalized().unwrap() * gap };
        Loop2 { segs: square.segs.iter().map(side).collect() }
    };
    in_pocket(&make(6, pocket(loose(0.004)), 15.0));
    let mut three_sides = square.clone();
    three_sides.segs.pop();
    let torn = make(1, pocket(three_sides), 15.0);
    let said = |f: &Finding| matches!(&f.kind, FindingKind::PartNotKept { .. });
    assert!(torn.findings.iter().any(said), "{:?}", torn.findings);

    // Open at the right: no wall is made up there, so the boss's passes run out over the open side
    // and round the ends of the part's own walls, which they keep off.
    let walls = [[-20.0, -20.0, 0.0, 60.0], [0.0, -20.0, 60.0, 0.0], [0.0, 40.0, 60.0, 60.0]];
    let corners = [(-20.0, -20.0), (60.0, -20.0), (60.0, 0.0), (0.0, 0.0), (0.0, 40.0), (60.0, 40.0), (60.0, 60.0), (-20.0, 60.0)];
    let part = region(Loop2::polygon(&corners.map(|(x, y)| v(x, y))), vec![]);
    let obstacle = Obstacle { kind: solidcraft_cam_toolpath::probe::ObstacleKind::Part, name: "Part".into(), regions: vec![part], bottom: -10.0, top: 0.0 };
    let open = Geometry { open_sides: vec![square.segs[1]], obstacles: vec![obstacle], ..pocket(square.clone()) };
    let tp = make(4, open, 45.0);
    let low = low(&tp);
    assert!(low.iter().any(|p| p[0] > 64.0 && (p[1] > 41.0 || p[1] < -1.0)), "cut round the walls' ends: {low:?}");
    for p in low {
        let near = walls.iter().map(|w| off(p, *w)).fold(f64::MAX, f64::min);
        assert!(near > 4.98, "{p:?} is {near} from the part");
    }
}

#[test]
fn an_inside_contour_with_a_lead_starts_at_a_corner_and_without_one_mid_side() {
    // A 60 x 40 pocket wall with the 10 mm tool. With a 2 mm lead the path starts by a corner of
    // the tool centre's rectangle (5..55 x 5..35); with no lead it plunges in the middle of a long
    // side, never against two walls at once (Bench Ben, #208).
    let r = [region(rect(0.0, 0.0, 60.0, 40.0), vec![])];
    let mut p = passes(0.0, -5.0, 5.0, 4.0);
    let first = |p: &Passes| {
        let moves = contour::contour(&K, &r, Cutter { radius: 5.0, centre_cutting: None, corner: 0.0 }, Side::Inside, p, &feeds(), Stop::NEVER).unwrap();
        moves.iter().find(|m| matches!(m.kind, MoveKind::Linear | MoveKind::Arc { .. }) && (m.to[2] + 5.0).abs() < 1e-9).unwrap().to
    };
    let plunge = first(&p);
    assert!((plunge[0] - 30.0).abs() < 1e-6 && ((plunge[1] - 5.0).abs() < 1e-6 || (plunge[1] - 35.0).abs() < 1e-6), "starts at {plunge:?}");
    p.lead_radius = 2.0;
    let moves = contour::contour(&K, &r, Cutter { radius: 5.0, centre_cutting: None, corner: 0.0 }, Side::Inside, &p, &feeds(), Stop::NEVER).unwrap();
    // The lead-in ends on the loop at its start: the first cutting move at depth after it.
    let leads: Vec<[f64; 3]> =
        moves.iter().filter(|m| matches!(m.kind, MoveKind::Arc { .. }) && (m.to[2] + 5.0).abs() < 1e-9).map(|m| m.to).collect();
    // A sharp inside corner has no room for the arc right in it (it would run back over the wall
    // before the corner), so the lead meets the wall a lead's width (4 mm) after the corner.
    let start = leads.first().copied().unwrap();
    let near = [[5.0, 5.0], [55.0, 5.0], [55.0, 35.0], [5.0, 35.0]].iter().any(|c| {
        let d = (start[0] - c[0]).hypot(start[1] - c[1]);
        (d - 4.0).abs() < 1e-6 && ((start[0] - c[0]).abs() < 1e-6 || (start[1] - c[1]).abs() < 1e-6)
    });
    assert!(near, "lead ends at {start:?}");
}

#[test]
fn a_ramped_contour_descends_steadily_then_cuts_the_whole_loop() {
    let r = [region(rect(0.0, 0.0, 100.0, 50.0), vec![])];
    let mut p = passes(0.0, -4.0, 4.0, 4.0);
    p.ramp_angle = Some(2f64.to_radians());
    let moves = contour::contour(&K, &r, Cutter { radius: 5.0, centre_cutting: None, corner: 0.0 }, Side::Outside, &p, &feeds(), Stop::NEVER).unwrap();
    // The full loop is cut at the floor whatever the ramp did.
    assert!((cut_length_at(&moves, -4.0) - (300.0 + TAU * 5.0)).abs() < 1e-6);
    let mut last = f64::INFINITY;
    let mut ramped = 0.0;
    let mut at = [f64::NAN; 3];
    for m in &moves {
        if matches!(m.kind, MoveKind::Linear | MoveKind::Arc { .. }) && at[2] <= 0.0 && m.to[2] < at[2] - 1e-12 {
            assert!(m.to[2] <= last + 1e-12);
            last = m.to[2];
            ramped += move_length(at, m);
        }
        if !matches!(m.kind, MoveKind::Section { .. }) {
            at = m.to;
        }
    }
    // 4 mm down at 2 degrees: 4 / tan 2deg along the path (to within the slope's own share).
    let run = 4.0 / 2f64.to_radians().tan();
    assert!((ramped - run.hypot(4.0)).abs() < 1e-6, "{ramped} vs {run}");
}

// ---- cutter compensation -------------------------------------------------------------------

/// `strategy` as an operation compensated by `comp`.
fn comp_op(strategy: Strategy, comp: Compensation) -> Operation {
    let mut o = op(strategy);
    o.compensation = comp;
    o
}

/// A one-pass outside contour of `edges` with lead radius `lead`, between `top` 0 and `bottom`.
fn one_pass_contour(bottom: f64, stepdown: f64, lead: f64, side: Side) -> Strategy {
    let mut p = passes(0.0, bottom, stepdown, 2.0);
    p.lead_radius = lead;
    Strategy::Contour2d {
        edges: vec![],
        passes: p,
        side,
        stepovers: 1,
        finish_passes: 0,
        finish_stepover: 0.0,
        tabs: None,
        entry: None,
        open_chain: false,
        sides: vec![],
        spring_pass: false,
        full_passes: false,
        silhouette: None,
    }
}

/// The pass along a pocket's wall runs on past where it started, with and without control comp, stepping
/// down or one ring deep; the passes inside it are the same, and nothing goes into the wall.
#[test]
fn a_pockets_wall_pass_runs_on_past_where_it_started() {
    const IN: f64 = 25.4;
    let mut mill = tool();
    (mill.diameter, mill.shaft_diameter) = (0.4 * IN, 0.4 * IN);
    for (name, half, boss) in [("one ring", 0.3, None), ("rings", 1.0, None), ("rings round a boss", 1.5, Some(0.4))] {
        let shape = region(rect(-half * IN, -half * IN, half * IN, half * IN), boss.map(|r: f64| circle(v(0.0, 0.0), r * IN)).into_iter().collect());
        let geo = Geometry { regions: vec![shape.clone()], ..Default::default() };
        for comp in [Compensation::Computer, Compensation::Wear] {
            for depths in [1, 2] {
                let what = format!("{name}, {comp:?}, {depths} depths");
                let made = |overlap: f64| {
                    let passes = Passes { overlap, ..passes(0.0, -0.4 * IN, 0.4 * IN / f64::from(depths), 0.16 * IN) };
                    let s = Strategy::Pocket2d { faces: vec![], passes, rest: false };
                    generate(&K, &setup(), &comp_op(s, comp), &mill, &geo).unwrap()
                };
                let (without, with) = (made(0.0), made(0.05 * IN));
                // How far the feed goes on the wall, half the tool from it.
                let gap = |p: Vec2| shape.loops().flat_map(|l| &l.segs).map(|s| s.distance_to(p)).fold(f64::INFINITY, f64::min);
                let along = |tp: &Toolpath| {
                    let (mut length, mut at) = (0.0, [0.0, 0.0, 50.0]);
                    for m in tp.moves.iter().filter(|m| !m.kind.is_marker()) {
                        let flat = !matches!(m.kind, MoveKind::Rapid) && at[2] == m.to[2] && m.to[2] < 0.0;
                        let on = [at, m.to].iter().all(|p| (gap(v(p[0], p[1])) - 0.2 * IN).abs() < 1e-6);
                        if flat {
                            assert!(gap(v(m.to[0], m.to[1])) >= 0.2 * IN - 1e-6, "{what}: into the wall at {:?}", m.to);
                        }
                        if flat && on && m.role == solidcraft_cam_model::MoveRole::Cut {
                            length += move_length(at, m);
                        }
                        at = m.to;
                    }
                    length
                };
                let walls = f64::from(depths) * if boss.is_some() { 2.0 } else { 1.0 };
                let more = along(&with) - along(&without);
                assert!((more - walls * 0.05 * IN).abs() < 1e-5, "{what}: {} thou more", more / IN * 1000.0);
            }
        }
    }
}

/// A closed contour runs on past its start before it comes off, round a boss and in a pocket, at every
/// depth and on every finish pass, whether the control or the program offsets the tool, and still goes
/// round and down between depths. The way off clears the wall from there. A long overlap goes farther,
/// once round at most.
#[test]
fn a_closed_contour_runs_on_past_where_it_started() {
    use solidcraft_cam_model::MoveRole;
    const IN: f64 = 25.4;
    let mut mill = tool();
    (mill.diameter, mill.shaft_diameter) = (0.4 * IN, 0.4 * IN);
    let shapes = [
        ("a round boss", region(circle(v(0.0, 0.0), 0.8 * IN), vec![]), Side::Outside),
        ("a square boss", region(rect(0.0, 0.0, 1.6 * IN, 1.6 * IN), vec![]), Side::Outside),
        ("a round pocket", region(circle(v(0.0, 0.0), 0.8 * IN), vec![]), Side::Inside),
        ("a square pocket", region(rect(0.0, 0.0, 2.0 * IN, 2.0 * IN), vec![]), Side::Inside),
    ];
    for (name, shape, side) in shapes {
        let geo = Geometry { regions: vec![shape.clone()], ..Default::default() };
        for comp in [Compensation::Computer, Compensation::Wear] {
            for (depths, finish) in [(1, 0), (2, 0), (2, 1)] {
                let made = |overlap: f64| {
                    let mut s = one_pass_contour(-0.4 * IN, 0.4 * IN / f64::from(depths), 0.25 * IN, side);
                    if let Strategy::Contour2d { passes, finish_passes, finish_stepover, .. } = &mut s {
                        (passes.overlap, *finish_passes, *finish_stepover) = (overlap, finish, 0.01 * IN);
                    }
                    generate(&K, &setup(), &comp_op(s, comp), &mill, &geo).unwrap()
                };
                let (without, with, long) = (made(0.0), made(0.05 * IN), made(1.0 * IN));
                let what = format!("{name}, {comp:?}, {depths} depths, {finish} finish");
                // The feed at depth between coming on and coming off, pass by pass.
                let laps = |tp: &Toolpath| {
                    let (mut laps, mut at, mut on) = (Vec::new(), [0.0; 3], false);
                    for m in tp.moves.iter().filter(|m| !m.kind.is_marker()) {
                        let cuts = m.role == MoveRole::Cut && !matches!(m.kind, MoveKind::Rapid) && at[2] == m.to[2];
                        if cuts && !on {
                            laps.push(0.0);
                        }
                        if cuts && let Some(l) = laps.last_mut() {
                            *l += move_length(at, m);
                        }
                        (at, on) = (m.to, cuts);
                    }
                    laps
                };
                let (was, now, far) = (laps(&without), laps(&with), laps(&long));
                assert_eq!(was.len(), (depths + finish) as usize, "{what}: {was:?}");
                assert_eq!((was.len(), was.len()), (now.len(), far.len()), "{what}");
                for ((was, now), far) in was.iter().zip(&now).zip(&far) {
                    assert!((now - was - 0.05 * IN).abs() < 1e-6, "{what}: {was} then {now}");
                    assert!(far - was > 0.2 * IN && far - was <= IN + 1e-6, "{what}: {was} then {far}");
                }
                let rapids = |tp: &Toolpath| tp.moves.iter().filter(|m| matches!(m.kind, MoveKind::Rapid)).count();
                assert_eq!(rapids(&with), rapids(&without), "{what}: a lift between depths");
                // Nothing goes into the wall.
                for tp in [&with, &long] {
                    let mut at = [0.0, 0.0, 50.0];
                    for m in tp.moves.iter().filter(|m| !m.kind.is_marker()) {
                        if m.to[2] < -1e-9 {
                            let gap = shape.outer.segs.iter().map(|s| s.distance_to(v(m.to[0], m.to[1]))).fold(f64::INFINITY, f64::min);
                            let mid = v(0.5 * (at[0] + m.to[0]), 0.5 * (at[1] + m.to[1]));
                            let gap = if matches!(m.kind, MoveKind::Linear) {
                                shape.outer.segs.iter().map(|s| s.distance_to(mid)).fold(gap, f64::min)
                            } else {
                                gap
                            };
                            assert!(gap >= 0.2 * IN - 1e-6, "{what}: {gap} at {:?}", m.to);
                        }
                        at = m.to;
                    }
                }
            }
        }
    }
}

/// Every span's lead-in and lead-out (from, to) in XY, and the move after the lead-in.
fn span_leads(moves: &[Move]) -> Vec<((Vec2, Vec2), (Vec2, Vec2), MoveKind, f64)> {
    let xy = |m: &Move| v(m.to[0], m.to[1]);
    let before = |i: usize| moves[..i].iter().rev().find(|m| !m.kind.is_marker()).map(xy).unwrap();
    solidcraft_cam_model::compensation_spans(moves)
        .unwrap()
        .iter()
        .map(|s| {
            assert_eq!(s.side, solidcraft_cam_model::CompSide::Left);
            let after = moves[s.lead_in + 1].kind.clone();
            ((before(s.lead_in), xy(&moves[s.lead_in])), (before(s.lead_out), xy(&moves[s.lead_out])), after, moves[s.lead_in].to[2])
        })
        .collect()
}

#[test]
fn wear_comp_enters_every_level_on_a_straight_then_an_arc_bigger_than_the_tool() {
    // Outside a 40 square, 10 mm tool, lead radius 8 (> 5 + 0.1): every level gets one span,
    // a straight of 2.54 mm then the 8 mm arc, and the same arc and straight off.
    let geo = Geometry { regions: vec![region(rect(0.0, 0.0, 40.0, 40.0), vec![])], ..Default::default() };
    for comp in [Compensation::Wear, Compensation::InverseWear] {
        let tp = generate(&K, &setup(), &comp_op(one_pass_contour(-10.0, 5.0, 8.0, Side::Outside), comp), &tool(), &geo).unwrap();
        assert!(tp.findings.is_empty(), "{:?}", tp.findings);
        assert!(tp.control_profile.is_none());
        let spans = span_leads(&tp.moves);
        assert_eq!(spans.iter().map(|s| s.3).collect::<Vec<_>>(), vec![-5.0, -10.0]);
        for ((a, b), (c, d), after, _) in spans {
            assert!((a.dist(b) - 2.54).abs() < 1e-9 && (c.dist(d) - 2.54).abs() < 1e-9, "{a:?} {b:?} {c:?} {d:?}");
            let MoveKind::Arc { center, .. } = after else { panic!("{after:?}") };
            assert!((b.dist(v(center[0], center[1])) - 8.0).abs() < 1e-9);
        }
        // Nothing changes Z while compensation is on.
        for s in solidcraft_cam_model::compensation_spans(&tp.moves).unwrap() {
            let z = tp.moves[s.lead_in].to[2];
            assert!(tp.moves[s.lead_in..=s.lead_out].iter().all(|m| (m.to[2] - z).abs() < 1e-12 || m.kind.is_marker()));
        }
    }
}

#[test]
fn a_lead_arc_no_bigger_than_the_tool_is_dropped_but_the_straight_is_not() {
    // Lead radius 3 < 5.1: the straight meets the wall square, 2.54 long, in and out.
    let geo = Geometry { regions: vec![region(rect(0.0, 0.0, 40.0, 40.0), vec![])], ..Default::default() };
    let tp = generate(&K, &setup(), &comp_op(one_pass_contour(-5.0, 5.0, 3.0, Side::Outside), Compensation::Wear), &tool(), &geo).unwrap();
    let spans = span_leads(&tp.moves);
    assert_eq!(spans.len(), 1);
    let ((a, b), (c, d), _, _) = spans[0];
    assert!((a.dist(b) - 2.54).abs() < 1e-9 && (c.dist(d) - 2.54).abs() < 1e-9);
    // Square to the wall: the lead runs straight at the part, the tool centre 5 off its edge.
    let edge = |q: Vec2| {
        let dx = (0.0 - q.x).max(q.x - 40.0).max(0.0);
        let dy = (0.0 - q.y).max(q.y - 40.0).max(0.0);
        dx.hypot(dy)
    };
    assert!((edge(b) - 5.0).abs() < 1e-9 && (edge(a) - 7.54).abs() < 1e-9, "{a:?} {b:?}");
    assert!(!tp.moves.iter().any(|m| matches!(m.kind, MoveKind::Arc { center, .. } if (b.dist(v(center[0], center[1])) - 3.0).abs() < 1e-6)));
}

#[test]
fn control_comp_posts_the_parts_edge_beside_the_tool_centre() {
    // Outside a 40 square: the profile of every compensated move lies on the square (its
    // corners for the tool's arcs round them), the lead arc's profile 5 bigger.
    let geo = Geometry { regions: vec![region(rect(0.0, 0.0, 40.0, 40.0), vec![])], ..Default::default() };
    let tp = generate(&K, &setup(), &comp_op(one_pass_contour(-5.0, 5.0, 8.0, Side::Outside), Compensation::Control), &tool(), &geo).unwrap();
    assert!(tp.findings.is_empty(), "{:?}", tp.findings);
    let profile = tp.control_profile.clone().expect("a profile");
    solidcraft_cam_model::check_control_profile(&tp.moves, &profile).unwrap();
    let spans = solidcraft_cam_model::compensation_spans(&tp.moves).unwrap();
    assert_eq!(spans.len(), 1);
    let s = spans[0];
    // Control's straight is the tool radius longer.
    let before = tp.moves[..s.lead_in].iter().rev().find(|m| !m.kind.is_marker()).unwrap().to;
    assert!(((before[0] - tp.moves[s.lead_in].to[0]).hypot(before[1] - tp.moves[s.lead_in].to[1]) - 7.54).abs() < 1e-9);
    let on_square = |q: [f64; 3]| {
        let (x, y) = (q[0], q[1]);
        let inside = (-1e-9..=40.0 + 1e-9).contains(&x) && (-1e-9..=40.0 + 1e-9).contains(&y);
        inside && (x.abs() < 1e-9 || (x - 40.0).abs() < 1e-9 || y.abs() < 1e-9 || (y - 40.0).abs() < 1e-9)
    };
    // The moves round the loop: after the lead arc, up to the lead-out arc.
    let inner = (s.lead_in + 2)..(s.lead_out - 2);
    assert!(inner.len() >= 8);
    for i in inner {
        assert!(on_square(profile[i].to), "move {i}: {:?} for {:?}", profile[i].to, tp.moves[i].to);
    }
    // Outside the span the profile is the toolpath.
    for (a, b) in tp.moves.iter().zip(&profile).take(s.lead_in) {
        assert_eq!(a.to, b.to);
    }
    assert_eq!(tp.moves[s.lead_out].to, profile[s.lead_out].to);
}

#[test]
fn control_comp_cuts_a_loop_it_cannot_offset_without_comp_and_says_so() {
    // Negative stock: the tool's arcs round the corners are 4.5, tighter than the tool, so the
    // part's edge can't be the tool centre less 5 there: no markers, no profile, one note.
    let geo = Geometry { regions: vec![region(rect(0.0, 0.0, 40.0, 40.0), vec![])], ..Default::default() };
    let mut s = one_pass_contour(-5.0, 5.0, 8.0, Side::Outside);
    if let Strategy::Contour2d { passes, .. } = &mut s {
        passes.radial_stock_to_leave = -0.5;
    }
    let tp = generate(&K, &setup(), &comp_op(s, Compensation::Control), &tool(), &geo).unwrap();
    assert!(tp.control_profile.is_none());
    assert!(!tp.moves.iter().any(|m| matches!(m.kind, MoveKind::Compensation { .. })));
    assert_eq!(tp.findings.len(), 1, "{:?}", tp.findings);
    // Wear still compensates it: the control only adds its small wear.
    let mut s = one_pass_contour(-5.0, 5.0, 8.0, Side::Outside);
    if let Strategy::Contour2d { passes, .. } = &mut s {
        passes.radial_stock_to_leave = -0.5;
    }
    let tp = generate(&K, &setup(), &comp_op(s, Compensation::Wear), &tool(), &geo).unwrap();
    assert_eq!(span_leads(&tp.moves).len(), 1);
}

#[test]
fn a_loop_with_no_room_for_the_straight_is_cut_without_comp_and_named() {
    // Inside a 14 mm circle, the 10 mm tool's centre runs a 2 mm circle: Control's 7.54 mm
    // straight has no room anywhere, so the loop is cut as Computer, with one note.
    let geo = Geometry { regions: vec![region(circle(v(20.0, 20.0), 7.0), vec![])], ..Default::default() };
    let tp = generate(&K, &setup(), &comp_op(one_pass_contour(-5.0, 5.0, 0.0, Side::Inside), Compensation::Control), &tool(), &geo).unwrap();
    assert!(!tp.moves.iter().any(|m| matches!(m.kind, MoveKind::Compensation { .. })));
    assert!(tp.control_profile.is_none());
    assert_eq!(tp.findings.len(), 1, "{:?}", tp.findings);
    assert!((cut_length_at(&tp.moves, -5.0) - TAU * 2.0).abs() < 1e-6);
}

#[test]
fn a_pocket_compensates_its_wall_ring_only() {
    // A 100 x 50 pocket with a round island: one span per wall loop per level (the wall and the
    // island), the tool centre 5 off the walls; the rings inside are never compensated.
    let geo = Geometry { regions: vec![region(rect(0.0, 0.0, 100.0, 50.0), vec![circle(v(50.0, 25.0), 6.0)])], ..Default::default() };
    let s = Strategy::Pocket2d { faces: vec![], passes: passes(0.0, -10.0, 5.0, 4.0), rest: false };
    let tp = generate(&K, &setup(), &comp_op(s, Compensation::Wear), &tool(), &geo).unwrap();
    assert!(tp.findings.is_empty(), "{:?}", tp.findings);
    let spans = solidcraft_cam_model::compensation_spans(&tp.moves).unwrap();
    assert_eq!(spans.len(), 4);
    let wall = |q: [f64; 3]| {
        let (x, y) = (q[0], q[1]);
        let to_box = x.min(100.0 - x).min(y).min(50.0 - y);
        let to_island = v(x, y).dist(v(50.0, 25.0)) - 6.0;
        to_box.min(to_island)
    };
    for s in &spans {
        // Round the loop (after the lead arc, before the lead-out arc): 5 off the nearest wall.
        for m in &tp.moves[s.lead_in + 2..s.lead_out - 2] {
            assert!((wall(m.to) - 5.0).abs() < 1e-6, "{:?}", m.to);
        }
        // The lead starts past the one-stepover strip the next ring in leaves at the wall, so
        // the tool comes down on cut stock (Bench Ben on #406): 5 off the wall plus the
        // stepover (4) at least.
        let start = tp.moves[..s.lead_in].iter().rev().find(|m| !m.kind.is_marker()).unwrap().to;
        assert!(wall(start) >= 9.0 - 1e-6, "{start:?} {}", wall(start));
    }
    // A vise out of the tool's way changes nothing (every real setup has one); one across a corner
    // of the pocket has the wall cut round it, as Computer, and says so.
    let s = Strategy::Pocket2d { faces: vec![], passes: passes(0.0, -10.0, 5.0, 4.0), rest: false };
    let held = |jaw: ([f64; 3], [f64; 3])| {
        let fx = Boxes(vec![("vise", jaw.0, jaw.1)], vec![]);
        generate_with(&K, &setup(), &comp_op(s.clone(), Compensation::Wear), &tool(), &geo, None, Some(&fx), Stop::NEVER).unwrap()
    };
    let far = held(([0.0, -60.0, -20.0], [100.0, -40.0, -5.0]));
    assert_eq!(solidcraft_cam_model::compensation_spans(&far.moves).unwrap().len(), 4);
    assert!(!solidcraft_cam_model::comp_left_off(&far.findings), "{:?}", far.findings);
    let across = held(([0.0, 0.0, -20.0], [20.0, 20.0, 5.0]));
    assert!(solidcraft_cam_model::compensation_spans(&across.moves).unwrap().is_empty());
    assert!(solidcraft_cam_model::comp_left_off(&across.findings), "{:?}", across.findings);
    // Computer places no markers.
    let plain =
        generate(&K, &setup(), &op(Strategy::Pocket2d { faces: vec![], passes: passes(0.0, -10.0, 5.0, 4.0), rest: false }), &tool(), &geo).unwrap();
    assert!(!plain.moves.iter().any(|m| matches!(m.kind, MoveKind::Compensation { .. })));
}

#[test]
fn comp_at_the_control_on_a_strategy_without_leads_is_cut_as_computer_and_named() {
    let geo = Geometry { regions: vec![region(rect(0.0, 0.0, 100.0, 50.0), vec![])], ..Default::default() };
    let s = Strategy::Face { passes: passes(1.0, 0.0, 1.0, 8.0), ends: None, finish_depth: 0.0, direction: Default::default(), outline: Vec::new(), boundary: None };
    let tp = generate(&K, &setup(), &comp_op(s.clone(), Compensation::Wear), &tool(), &geo).unwrap();
    let plain = generate(&K, &setup(), &op(s), &tool(), &geo).unwrap();
    assert_eq!(tp.moves, plain.moves);
    assert_eq!(tp.findings.len(), 1, "{:?}", tp.findings);
    assert!(tp.control_profile.is_none());
}

/// The heights the tool rises to between one compensated span and the next (mm).
fn lifts_between_spans(moves: &[Move]) -> Vec<f64> {
    let spans = solidcraft_cam_model::compensation_spans(moves).unwrap();
    spans.windows(2).map(|w| moves[w[0].lead_out..w[1].lead_in].iter().map(|m| m.to[2]).fold(f64::NEG_INFINITY, f64::max)).collect()
}

#[test]
fn a_chamfer_with_comp_at_two_heights_or_on_a_modelled_chamfer_leads_each_loop() {
    // Verify Vera (2026-12-23), in inches: a 2 x 2 plate at Z 0 with a boss 1 in across standing
    // .400 over it, and a 2 x 2 plate whose edge has a .020 chamfer in the model. A .250 90
    // degree chamfer mill, .010 wide, .040 tip offset, Wear.
    const INCH: f64 = 25.4;
    let mut t = tool();
    t.kind = ToolKind::ChamferMill;
    t.tip_angle = Some(PI / 2.0);
    t.diameter = 0.25 * INCH;
    let chamfer = Strategy::Chamfer2d {
        edges: vec![],
        width: 0.01 * INCH,
        tip_offset: 0.04 * INCH,
        leads: None,
        profile: EdgeProfile::Chamfer,
        cusp: DEFAULT_CHAMFER_CUSP,
        past_model: true,
        open_chain: false,
    };
    let plate = region(rect(-INCH, -INCH, INCH, INCH), vec![]);
    let boss = region(circle(v(0.0, 0.0), 0.5 * INCH), vec![]);
    let two = Geometry { regions: vec![plate.clone(), boss], region_tops: vec![0.0, 0.4 * INCH], top: Some(0.0), ..Default::default() };
    let modelled = Geometry { regions: vec![plate], region_chamfers: vec![0.02 * INCH], top: Some(0.0), ..Default::default() };
    // Each loop's depth: its own top, less the whole width and the tip offset.
    for (what, geo, depths) in [("two heights", two, vec![0.35, -0.05]), ("modelled chamfer", modelled, vec![-0.07])] {
        let tp = generate(&K, &setup(), &comp_op(chamfer.clone(), Compensation::Wear), &t, &geo).unwrap();
        assert!(!solidcraft_cam_model::comp_left_off(&tp.findings), "{what}: {:?}", tp.findings);
        let spans = solidcraft_cam_model::compensation_spans(&tp.moves).unwrap();
        let at: Vec<f64> = spans.iter().map(|s| tp.moves[s.lead_in].to[2] / INCH).collect();
        assert!(at.len() == depths.len() && at.iter().zip(&depths).all(|(a, d)| (a - d).abs() < 1e-9), "{what}: {at:?}");
        for ((a, b), (c, d), _, _) in span_leads(&tp.moves) {
            assert!((a.dist(b) - 0.1 * INCH).abs() < 1e-9 && (c.dist(d) - 0.1 * INCH).abs() < 1e-9, "{what}: {a:?} {b:?} {c:?} {d:?}");
        }
        for s in &spans {
            let z = tp.moves[s.lead_in].to[2];
            assert!(tp.moves[s.lead_in..=s.lead_out].iter().all(|m| m.kind.is_marker() || (m.to[2] - z).abs() < 1e-12), "{what}");
        }
        // Every cut is compensated: feeds outside the spans only go straight down.
        for (i, m) in tp.moves.iter().enumerate().filter(|(_, m)| matches!(m.kind, MoveKind::Linear | MoveKind::Arc { .. })) {
            let from = tp.moves[..i].iter().rev().find(|m| !m.kind.is_marker()).unwrap().to;
            let down = (m.to[0] - from[0]).abs() < 1e-9 && (m.to[1] - from[1]).abs() < 1e-9;
            assert!(down || spans.iter().any(|s| (s.lead_in..=s.lead_out).contains(&i)), "{what}: move {i} {m:?}");
        }
        // Between loops the tool is up at the retract height over the higher loop, the boss's top.
        let lifts = lifts_between_spans(&tp.moves);
        assert!(lifts.len() + 1 == spans.len() && lifts.iter().all(|z| (z - (0.4 * INCH + 15.0)).abs() < 1e-9), "{what}: {lifts:?}");
    }
}

#[test]
fn a_chamfer_takes_wear_comp_on_a_straight_lead_and_names_control() {
    // The plate outside and a 22 mm hole picked as an opening, with a .25 90° chamfer mill (d =
    // 1.016). Wear: one span round the outline and one inside the hole, each in and out on a
    // 2.54 straight (the shop's arc, D/4, is no bigger than the tool, so it is dropped).
    let mut t = tool();
    t.kind = ToolKind::ChamferMill;
    t.tip_angle = Some(PI / 2.0);
    t.diameter = 6.35;
    let plate = vec![region(rect(-41.0, -30.0, 41.0, 30.0), vec![])];
    let chamfer = Strategy::Chamfer2d {
        edges: vec![],
        width: 0.254,
        tip_offset: 1.016,
        leads: None,
        profile: EdgeProfile::Chamfer,
        cusp: 0.0254,
        past_model: true,
        open_chain: false,
    };
    let geo =
        |r: f64| Geometry { regions: plate.clone(), openings: vec![region(circle(v(-18.0, 4.0), r), vec![])], top: Some(0.0), ..Default::default() };
    let z = -(0.254 + 1.016);
    let tp = generate(&K, &setup(), &comp_op(chamfer.clone(), Compensation::Wear), &t, &geo(11.0)).unwrap();
    assert!(tp.findings.is_empty(), "{:?}", tp.findings);
    let spans = span_leads(&tp.moves);
    assert_eq!(spans.len(), 2);
    for ((a, b), (c, d), _, at) in &spans {
        assert!((a.dist(*b) - 2.54).abs() < 1e-9 && (c.dist(*d) - 2.54).abs() < 1e-9, "{a:?} {b:?} {c:?} {d:?}");
        assert!((at - z).abs() < 1e-9);
    }
    // The hole's lead starts inside it, on the tool centre's side, never closer to the wall.
    let hole = spans.iter().find(|s| s.0.1.dist(v(-18.0, 4.0)) < 11.0).unwrap();
    assert!((hole.0.1.dist(v(-18.0, 4.0)) - (11.0 - 1.016)).abs() < 1e-6 && (hole.0.0.dist(v(-18.0, 4.0)) - (11.0 - 1.016 - 2.54)).abs() < 1e-6);
    for s in solidcraft_cam_model::compensation_spans(&tp.moves).unwrap() {
        assert!(tp.moves[s.lead_in..=s.lead_out].iter().all(|m| (m.to[2] - z).abs() < 1e-12 || m.kind.is_marker()));
    }
    // A 2.2 mm hole leaves the tool centre a circle 2.37 across: no room for the straight, so it
    // is cut without comp and named; the outline still has its span.
    let tp = generate(&K, &setup(), &comp_op(chamfer.clone(), Compensation::Wear), &t, &geo(2.2)).unwrap();
    assert_eq!(span_leads(&tp.moves).len(), 1);
    assert!(matches!(tp.findings.as_slice(), [f] if format!("{:?}", f.kind).contains("No room")), "{:?}", tp.findings);
    // Control: the chamfer's centre isn't a tool radius off the edge, so no comp, one note, and
    // the same moves as Computer.
    let tp = generate(&K, &setup(), &comp_op(chamfer.clone(), Compensation::Control), &t, &geo(11.0)).unwrap();
    let plain = generate(&K, &setup(), &op(chamfer), &t, &geo(11.0)).unwrap();
    assert_eq!(tp.moves, plain.moves);
    assert!(tp.control_profile.is_none());
    assert!(matches!(tp.findings.as_slice(), [f] if format!("{:?}", f.kind).contains("Control comp isn't offered")), "{:?}", tp.findings);
}

/// The way on and off a chamfer's loops with no comp at the control: an arc and a straight, down at
/// their start and up at their end, in the air beside the edge (George, 2026-12-07).
#[test]
fn a_chamfer_leads_on_and_off_each_loop_and_goes_straight_down_only_where_there_is_no_room() {
    let mut t = tool();
    t.kind = ToolKind::ChamferMill;
    t.tip_angle = Some(PI / 2.0);
    t.diameter = 6.35;
    let leads = Leads::for_tool(6.35);
    let make = |leads: Option<Leads>, hole: f64, clamp: Option<Region2>| {
        let s = Strategy::Chamfer2d {
            edges: vec![],
            width: 0.254,
            tip_offset: 1.016,
            leads,
            profile: EdgeProfile::Chamfer,
            cusp: 0.0254,
            past_model: true,
            open_chain: false,
        };
        let geo = Geometry {
            regions: vec![region(rect(-41.0, -30.0, 41.0, 30.0), vec![])],
            openings: vec![region(circle(v(-18.0, 4.0), hole), vec![])],
            top: Some(0.0),
            own_part: clamp.map(|c| OwnSection { name: "Part".into(), regions: vec![c], bottom: -10.0, top: 5.0, over: None }).into_iter().collect(),
            ..Default::default()
        };
        generate(&K, &setup(), &op(s), &t, &geo).unwrap()
    };
    let z = -(0.254 + 1.016);
    // Where the tool goes down, and how far off the edge it cuts there.
    let downs = |tp: &Toolpath| -> Vec<Vec2> {
        let down = |w: &&[Move]| w[0].to[2] > z + 1.0 && (w[1].to[2] - z).abs() < 1e-9;
        tp.moves.windows(2).filter(down).map(|w| v(w[1].to[0], w[1].to[1])).collect()
    };
    let off_the_plate = |p: Vec2| (p.x.abs() - 41.0).max(0.0).hypot((p.y.abs() - 30.0).max(0.0));
    let in_the_hole = |p: Vec2| p.dist(v(-18.0, 4.0));
    let led = make(Some(leads), 11.0, None);
    assert!(led.findings.is_empty(), "{:?}", led.findings);
    let at = downs(&led);
    assert_eq!(at.len(), 2, "{at:?}");
    // The arc's own radius farther off the edge than the cut (1.016 off it), a quarter turn on.
    assert!(at.iter().any(|p| off_the_plate(*p) > 1.016 + leads.radius - 1e-6), "{at:?}");
    assert!(at.iter().any(|p| in_the_hole(*p) < 11.0 - 1.016 - leads.radius), "{at:?}");
    for role in [MoveRole::LeadIn, MoveRole::LeadOut] {
        assert_eq!(led.moves.iter().filter(|m| m.role == role && matches!(m.kind, MoveKind::Arc { .. })).count(), 2, "{role:?}");
    }
    // Nothing the leads add comes nearer an edge than the cut itself.
    for q in cut_points_at(&led.moves, z, 0.05) {
        let clear = if in_the_hole(q) < 13.5 { in_the_hole(q) <= 11.0 - 1.016 + 1e-6 } else { off_the_plate(q) >= 1.016 - 1e-6 };
        assert!(clear, "{q:?}");
    }
    // Saved with no leads: straight down on the cut, as before.
    let plain = make(None, 11.0, None);
    assert!(downs(&plain).iter().all(|p| (off_the_plate(*p) - 1.016).abs() < 1e-6 || (in_the_hole(*p) - (11.0 - 1.016)).abs() < 1e-6));
    // A 3 mm hole has room only for a smaller arc: it is still led on, inside the hole.
    let small = make(Some(leads), 1.5, None);
    assert!(small.findings.is_empty() && downs(&small).len() == 2, "{:?}", small.findings);
    assert!(cut_points_at(&small.moves, z, 0.05).iter().all(|q| in_the_hole(*q) <= 1.5 - 1.016 + 1e-6 || off_the_plate(*q) >= 1.016 - 1e-6));
    // A wall standing over one end: the loop is cut where it is clear of it, straight down, and the
    // hole still leads on.
    let walled = make(Some(leads), 11.0, Some(region(rect(38.0, -35.0, 60.0, 35.0), vec![])));
    assert!(walled.findings.iter().any(|f| matches!(f.kind, FindingKind::PartBlocked { .. })), "{:?}", walled.findings);
    assert!(cut_points_at(&walled.moves, z, 0.05).iter().all(|q| q.x <= 38.0));
    assert!(downs(&walled).iter().any(|p| in_the_hole(*p) < 11.0 - 1.016 - 0.5));
}

#[test]
fn a_chamfer_under_comp_has_a_span_at_each_height_and_a_stepped_one_has_none() {
    let mut t = tool();
    t.kind = ToolKind::ChamferMill;
    t.tip_angle = Some(PI / 2.0);
    t.diameter = 6.35;
    let chamfer = |profile: EdgeProfile| Strategy::Chamfer2d {
        edges: vec![],
        width: 1.0,
        tip_offset: 0.5,
        profile,
        cusp: 0.05,
        past_model: true,
        leads: None,
        open_chain: false,
    };
    // Two plates, the second 4 mm lower: each picked loop is entered with comp at its own height
    // (1.5 = width + tip offset below its edge, 90° tool).
    let geo = Geometry {
        regions: vec![region(rect(-40.0, -10.0, -10.0, 10.0), vec![]), region(rect(10.0, -10.0, 40.0, 10.0), vec![])],
        region_tops: vec![0.0, -4.0],
        top: Some(0.0),
        ..Default::default()
    };
    let tp = generate(&K, &setup(), &comp_op(chamfer(EdgeProfile::Chamfer), Compensation::Wear), &t, &geo).unwrap();
    assert!(tp.findings.is_empty(), "{:?}", tp.findings);
    let at: Vec<f64> = span_leads(&tp.moves).iter().map(|s| s.3).collect();
    assert!(at.len() == 2 && (at[0] + 1.5).abs() < 1e-9 && (at[1] + 5.5).abs() < 1e-9, "{at:?}");
    // A round cut in steps with a ball: no step's centre is offset the way the control offsets,
    // so it is cut exactly as Computer cuts it, with one note, under every kind of comp.
    let mut ball = tool();
    ball.kind = ToolKind::BallEndMill;
    ball.diameter = 6.0;
    ball.corner_radius = 3.0;
    ball.tip_angle = None;
    let plain = generate(&K, &setup(), &op(chamfer(EdgeProfile::Radius)), &ball, &geo).unwrap();
    for c in [Compensation::Wear, Compensation::InverseWear, Compensation::Control] {
        let tp = generate(&K, &setup(), &comp_op(chamfer(EdgeProfile::Radius), c), &ball, &geo).unwrap();
        assert_eq!(tp.moves, plain.moves);
        assert!(tp.control_profile.is_none());
        assert_eq!(tp.findings.len(), plain.findings.len() + 1, "{:?}", tp.findings);
        assert!(solidcraft_cam_model::comp_left_off(&tp.findings), "{:?}", tp.findings);
    }
}

#[test]
fn a_compensated_roughing_pass_that_meets_no_stock_is_left_out() {
    // A 40 square, three passes 4 apart (tool centres 5, 9 and 13 off it), its stock 1 or 5 out:
    // only the passes the 10 mm tool would touch it on are cut, each whole on its own leads.
    let geo = Geometry { regions: vec![region(rect(0.0, 0.0, 40.0, 40.0), vec![])], ..Default::default() };
    let mut s = one_pass_contour(-5.0, 5.0, 8.0, Side::Outside);
    let Strategy::Contour2d { passes, stepovers, .. } = &mut s else { panic!() };
    (passes.stepover, *stepovers) = (4.0, 3);
    for (out, cut) in [(1.0, 1), (5.0, 2)] {
        let stock = Slab(vec![region(rect(-out, -out, 40.0 + out, 40.0 + out), vec![])]);
        let tp = generate_with(&K, &setup(), &comp_op(s.clone(), Compensation::Wear), &tool(), &geo, Some(&stock), None, Stop::NEVER).unwrap();
        assert_eq!(span_leads(&tp.moves).len(), cut, "stock {out} out");
        assert!(!format!("{:?}", tp.findings).contains("Nothing to cut"), "{:?}", tp.findings);
    }
}

#[test]
fn a_contour_with_comp_at_the_control_lifts_between_its_depths() {
    // Outside a 4 x 2 in block, two depths .25 in apart, a .5 in tool on .3 in leads. As Computer
    // the tool goes round its lead circle and down; with G41/G42 it must go up to the retract
    // height and come down again with the compensation off, in one pass or with a finish pass.
    const INCH: f64 = 25.4;
    let geo = Geometry { regions: vec![region(rect(0.0, 0.0, 4.0 * INCH, 2.0 * INCH), vec![])], ..Default::default() };
    let mut t = tool();
    t.diameter = 0.5 * INCH;
    for finish in [0, 1] {
        let mut s = one_pass_contour(-0.5 * INCH, 0.25 * INCH, 0.3 * INCH, Side::Outside);
        let Strategy::Contour2d { passes, finish_passes, finish_stepover, .. } = &mut s else { panic!() };
        (*finish_passes, *finish_stepover) = (finish, 0.01 * INCH);
        let retract = passes.retract_height;
        let plain = generate(&K, &setup(), &op(s.clone()), &t, &geo).unwrap();
        let at = |m: &Move, z: f64| !m.kind.is_marker() && (m.to[2] - z * INCH).abs() < 1e-9;
        let first = plain.moves.iter().position(|m| at(m, -0.25)).unwrap();
        let second = plain.moves.iter().position(|m| at(m, -0.5)).unwrap();
        assert!(plain.moves[first..=second].iter().all(|m| m.to[2] <= -0.25 * INCH + 1e-9), "Computer goes round and down");
        for comp in [Compensation::Wear, Compensation::InverseWear, Compensation::Control] {
            let tp = generate(&K, &setup(), &comp_op(s.clone(), comp), &t, &geo).unwrap();
            assert!(tp.findings.is_empty(), "{comp:?}: {:?}", tp.findings);
            let lifts = lifts_between_spans(&tp.moves);
            assert_eq!(lifts.len(), 1 + finish as usize, "{comp:?}");
            assert!(lifts.iter().all(|z| *z >= retract - 1e-9), "{comp:?}: {lifts:?}");
            // Nothing changes Z while compensation is on.
            for sp in solidcraft_cam_model::compensation_spans(&tp.moves).unwrap() {
                let z = tp.moves[sp.lead_in].to[2];
                assert!(tp.moves[sp.lead_in..=sp.lead_out].iter().all(|m| m.kind.is_marker() || (m.to[2] - z).abs() < 1e-12));
            }
        }
    }
}

#[test]
fn an_edge_cut_in_steps_takes_no_comp_and_says_so() {
    // A ball rounds the edge in steps, each at its own offset: as Computer, with one note.
    let geo = Geometry { regions: vec![region(rect(0.0, 0.0, 40.0, 40.0), vec![])], top: Some(0.0), ..Default::default() };
    let mut t = tool();
    (t.kind, t.corner_radius) = (ToolKind::BallEndMill, t.diameter / 2.0);
    let s = Strategy::Chamfer2d {
        edges: vec![],
        width: 1.0,
        tip_offset: 0.0,
        leads: None,
        profile: EdgeProfile::Radius,
        cusp: 0.1,
        past_model: true,
        open_chain: false,
    };
    let tp = generate(&K, &setup(), &comp_op(s.clone(), Compensation::Wear), &t, &geo).unwrap();
    assert_eq!(tp.moves, generate(&K, &setup(), &op(s), &t, &geo).unwrap().moves);
    assert!(solidcraft_cam_model::comp_left_off(&tp.findings), "{:?}", tp.findings);
}

// ---- pocket --------------------------------------------------------------------------------

#[test]
fn a_round_pocket_clears_in_rings_one_stepover_apart() {
    let r = [region(circle(v(0.0, 0.0), 20.0), vec![])];
    let p = passes(0.0, -6.0, 6.0, 4.0);
    let moves = pocket::pocket(&K, &r, Cutter { radius: 5.0, centre_cutting: None, corner: 0.0 }, &p, &feeds(), Stop::NEVER).unwrap();
    // Rings at radius 15, 11, 7 and 3; the links between them, 4 mm each, stay down.
    let rings = TAU * (15.0 + 11.0 + 7.0 + 3.0);
    let len = cut_length_at(&moves, -6.0);
    assert!((len - (rings + 3.0 * 4.0)).abs() < 1e-6, "{len}");
    // One plunge, no retract inside the pocket.
    let rapids_low = moves.iter().filter(|m| m.kind == MoveKind::Rapid && m.to[2] < 0.0).count();
    assert_eq!(rapids_low, 0);
}

/// Each move with what it is shown as (George 2026-12-11: every kind of move its own color,
/// only cutting blue) and its length in the plane.
fn shown(moves: &[Move]) -> Vec<(solidcraft_cam_model::ShownMove, f64)> {
    let mut at = [0.0, 0.0, 0.0];
    let mut out = Vec::new();
    for m in moves {
        if matches!(m.kind, MoveKind::Section { .. }) {
            continue;
        }
        out.push((m.shown_role(at), (m.to[0] - at[0]).hypot(m.to[1] - at[1])));
        at = m.to;
    }
    out
}

#[test]
fn a_pocket_s_links_are_shown_as_links_not_cuts() {
    use solidcraft_cam_model::ShownMove;
    // The round pocket above: rings at radius 15, 11, 7 and 3, joined by three 4 mm links.
    let r = [region(circle(v(0.0, 0.0), 20.0), vec![])];
    let moves = pocket::pocket(&K, &r, Cutter { radius: 5.0, centre_cutting: None, corner: 0.0 }, &passes(0.0, -6.0, 6.0, 4.0), &feeds(), Stop::NEVER).unwrap();
    let kinds = shown(&moves);
    let links: f64 = kinds.iter().filter(|k| k.0 == ShownMove::Link).map(|k| k.1).sum();
    assert!((links - 12.0).abs() < 1e-6, "links {links}");
    // Straight down once, at the start (in two legs: to the feed height, then to depth).
    let first_cut = kinds.iter().position(|k| k.0 == ShownMove::Cut).unwrap();
    assert!(kinds.iter().any(|k| k.0 == ShownMove::Plunge));
    assert!(kinds[first_cut..].iter().all(|k| k.0 != ShownMove::Plunge), "{kinds:?}");
    assert!(kinds.iter().all(|k| matches!(k.0, ShownMove::Rapid | ShownMove::Plunge | ShownMove::Link | ShownMove::Cut)), "{kinds:?}");
}

#[test]
fn a_bore_s_leads_are_shown_as_leads_and_its_helix_as_cutting() {
    use solidcraft_cam_model::{CutDirection, ShownMove};
    use solidcraft_cam_toolpath::bore::BoreHole;
    let geo = Geometry {
        bores: vec![BoreHole {
            at: Vec2::new(30.0, 20.0),
            diameter: 20.0,
            start_diameter: None,
            start_bottom: None,
            start_top: None,
            floor: false,
            full: true,
            cone: None,
            bottom: None,
            past_end: 0.0,
        }],
        ..Default::default()
    };
    let s = Strategy::Bore {
        holes: vec![],
        internal: true,
        passes: passes(0.0, -10.0, 10.0, 2.0),
        pitch: None,
        radial_passes: None,
        finishing_passes: 1,
        spring_pass: false,
        direction: CutDirection::Climb,
        break_through: None,
    };
    let tp = generate(&K, &setup(), &op(s), &tool(), &geo).unwrap();
    let kinds = shown(&tp.moves);
    assert!(kinds.iter().any(|k| k.0 == ShownMove::LeadIn), "{kinds:?}");
    assert!(kinds.iter().any(|k| k.0 == ShownMove::LeadOut), "{kinds:?}");
    assert!(kinds.iter().any(|k| k.0 == ShownMove::Cut));
    // The helix down the bore cuts: none of it is shown as a ramp.
    assert!(!kinds.iter().any(|k| k.0 == ShownMove::Ramp), "{kinds:?}");
}

#[test]
fn a_pocket_with_an_island_never_comes_closer_than_the_tool_radius() {
    let r = [region(rect(0.0, 0.0, 80.0, 50.0), vec![circle(v(40.0, 25.0), 8.0)])];
    let mut p = passes(0.0, -10.0, 5.0, 3.0);
    p.radial_stock_to_leave = 0.25;
    let cutter = Cutter { radius: 3.0, centre_cutting: None, corner: 0.0 };
    let moves = pocket::pocket(&K, &r, cutter, &p, &feeds(), Stop::NEVER).unwrap();
    let allowed = offset_regions(&K, &r, -(3.25 - 1e-6)).unwrap();
    for z in depth_levels(&p).unwrap() {
        let pts = cut_points_at(&moves, z, 0.5);
        assert!(pts.len() > 100);
        for q in pts {
            let inside = allowed.iter().any(|a| K.region_place(a, q).unwrap() != RegionPlace::Outside);
            assert!(inside, "gouge at {q:?} z {z}");
        }
    }
}

#[test]
fn a_ramped_pocket_starts_in_the_middle() {
    let r = [region(rect(0.0, 0.0, 60.0, 40.0), vec![])];
    let mut p = passes(0.0, -3.0, 3.0, 4.0);
    p.ramp_angle = Some(3f64.to_radians());
    let moves = pocket::pocket(&K, &r, Cutter { radius: 5.0, centre_cutting: None, corner: 0.0 }, &p, &feeds(), Stop::NEVER).unwrap();
    let first_cut = moves.iter().find(|m| matches!(m.kind, MoveKind::Linear) && m.to[2] < 0.0).unwrap();
    // The innermost ring of a 60 x 40 pocket shrunk by 5 + 4k sits near the middle.
    assert!((first_cut.to[0] - 30.0).abs() < 20.0 && (first_cut.to[1] - 20.0).abs() < 10.0, "{:?}", first_cut.to);
}

#[test]
fn a_tool_too_big_for_the_pocket_is_refused() {
    let r = [region(circle(v(0.0, 0.0), 4.0), vec![])];
    let e = pocket::pocket(&K, &r, Cutter { radius: 5.0, centre_cutting: None, corner: 0.0 }, &passes(0.0, -1.0, 1.0, 1.0), &feeds(), Stop::NEVER).unwrap_err();
    assert_eq!(e, ToolpathError::ToolDoesNotFit);
}

/// Every move that goes down into material (below the floor every earlier depth level reached,
/// `top` for the first) runs at most `angle` steep: no straight plunge.
fn assert_no_plunge_below(moves: &[Move], top: f64, angle: f64) {
    let mut at = [f64::NAN; 3];
    let mut deepest = top;
    let mut floor = top;
    for (i, m) in moves.iter().enumerate() {
        if let MoveKind::Section { name, .. } = &m.kind
            && name.starts_with("depth")
        {
            floor = deepest;
            continue;
        }
        if matches!(m.kind, MoveKind::Linear | MoveKind::Arc { .. }) && m.to[2] < at[2] - 1e-9 && m.to[2] < floor - 1e-9 {
            let drop = at[2].min(floor) - m.to[2];
            let along = (move_length(at, m).powi(2) - (at[2] - m.to[2]).powi(2)).max(0.0).sqrt();
            assert!(along * angle.tan() >= drop * (1.0 - 1e-6), "move {i} to {:?} drops {drop} over {along}", m.to);
        }
        deepest = deepest.min(m.to[2]);
        at = m.to;
    }
}

#[test]
fn with_a_ramp_angle_every_entry_ramps_two_pockets_and_a_dumbbell_included() {
    let angle = 3f64.to_radians();
    let mut p = passes(0.0, -6.0, 3.0, 4.0);
    p.ramp_angle = Some(angle);
    let two = [region(rect(0.0, 0.0, 30.0, 30.0), vec![]), region(rect(50.0, 0.0, 80.0, 30.0), vec![])];
    let moves = pocket::pocket(&K, &two, Cutter { radius: 5.0, centre_cutting: None, corner: 0.0 }, &p, &feeds(), Stop::NEVER).unwrap();
    assert_no_plunge_below(&moves, 0.0, angle);
    // Each pocket is finished before the other: one crossing between them a level, no more.
    let crossings = moves.windows(2).filter(|w| (w[0].to[0] < 40.0) != (w[1].to[0] < 40.0) && !matches!(w[1].kind, MoveKind::Section { .. })).count();
    assert!(crossings <= 2 * 2, "{crossings}");
    // A dumbbell: two 30 mm squares joined by a 12 mm neck, whose inner rings split in two.
    let a = rect(0.0, 0.0, 30.0, 30.0);
    let neck = rect(29.0, 9.0, 61.0, 21.0);
    let b = rect(60.0, 0.0, 90.0, 30.0);
    let mut joined = K.region_boolean(&[region(a, vec![])], &[region(neck, vec![])], solidcraft_kernel_api::BoolOp::Union, 1e-6).unwrap();
    joined = K.region_boolean(&joined, &[region(b, vec![])], solidcraft_kernel_api::BoolOp::Union, 1e-6).unwrap();
    let moves = pocket::pocket(&K, &joined, Cutter { radius: 5.0, centre_cutting: None, corner: 0.0 }, &p, &feeds(), Stop::NEVER).unwrap();
    assert_no_plunge_below(&moves, 0.0, angle);
    // A 90 degree ramp is a plunge, and still no degenerate arc (below).
    p.ramp_angle = Some(std::f64::consts::FRAC_PI_2);
    let round = [region(circle(v(0.0, 0.0), 20.0), vec![])];
    assert_no_tiny_arcs(&pocket::pocket(&K, &round, Cutter { radius: 5.0, centre_cutting: None, corner: 0.0 }, &p, &feeds(), Stop::NEVER).unwrap());
}

/// No arc shorter than a post can tell from a full circle.
fn assert_no_tiny_arcs(moves: &[Move]) {
    let mut at = [f64::NAN; 3];
    for m in moves {
        if let MoveKind::Arc { .. } = m.kind {
            let chord = ((m.to[0] - at[0]).powi(2) + (m.to[1] - at[1]).powi(2)).sqrt();
            assert!(chord >= MIN_ARC_CHORD, "arc from {at:?} to {:?}", m.to);
        }
        if !matches!(m.kind, MoveKind::Section { .. }) {
            at = m.to;
        }
    }
}

#[test]
fn no_toolpath_holds_an_arc_a_post_would_round_to_a_full_circle() {
    for deg in [1.0, 3.0, 10.0, 45.0, 89.9, 90.0] {
        let mut p = passes(0.0, -3.0, 3.0, 4.0);
        p.ramp_angle = Some(f64::to_radians(deg));
        for r in [[region(circle(v(0.0, 0.0), 20.0), vec![])], [region(rect(0.0, 0.0, 40.0, 30.0), vec![circle(v(20.0, 15.0), 4.0)])]] {
            assert_no_tiny_arcs(&pocket::pocket(&K, &r, Cutter { radius: 5.0, centre_cutting: None, corner: 0.0 }, &p, &feeds(), Stop::NEVER).unwrap());
            assert_no_tiny_arcs(
                &contour::contour(&K, &r, Cutter { radius: 5.0, centre_cutting: None, corner: 0.0 }, Side::Outside, &p, &feeds(), Stop::NEVER).unwrap(),
            );
        }
    }
}

/// The cutting moves at height `z`, split into the closed loops cut one after another (a loop
/// ends where it started), each sampled every `step` mm.
fn cut_loops_at(moves: &[Move], z: f64, step: f64) -> Vec<Vec<Vec2>> {
    // A closed loop ends where it started; a stay-down link before it leads up to that start.
    let mut out: Vec<Vec<Vec2>> = Vec::new();
    let mut run: Vec<Move> = Vec::new();
    let mut at = [f64::NAN; 3];
    for m in moves {
        let on = (at[2] - z).abs() < 1e-9 && (m.to[2] - z).abs() < 1e-9 && matches!(m.kind, MoveKind::Linear | MoveKind::Arc { .. });
        if on {
            if run.is_empty() {
                run.push(Move { kind: MoveKind::Rapid, to: at, axis: m.axis, feed: 0.0, role: Default::default() });
            }
            run.push(m.clone());
            let end = v(m.to[0], m.to[1]);
            let back = (0..run.len().saturating_sub(2)).find(|&k| v(run[k].to[0], run[k].to[1]).dist(end) < 1e-6);
            if let Some(k) = back {
                let mut lp = run.split_off(k);
                lp[0].kind = MoveKind::Rapid;
                out.push(cut_points_at(&lp, z, step));
                run.clear();
            }
        } else {
            run.clear();
        }
        if !matches!(m.kind, MoveKind::Section { .. }) {
            at = m.to;
        }
    }
    out
}

/// Every piece cut at `z` in cutting order: each closed loop, and each open stretch between a
/// descent and a lift (stay-down links included), as points `step` apart.
fn cut_pieces_at(moves: &[Move], z: f64, step: f64) -> Vec<Vec<Vec2>> {
    let mut out: Vec<Vec<Vec2>> = Vec::new();
    let mut run: Vec<Move> = Vec::new();
    let mut at = [f64::NAN; 3];
    let flush = |run: &mut Vec<Move>, out: &mut Vec<Vec<Vec2>>| {
        if run.len() > 1 {
            out.push(cut_points_at(run, z, step));
        }
        run.clear();
    };
    for m in moves {
        let on = (at[2] - z).abs() < 1e-9 && (m.to[2] - z).abs() < 1e-9 && matches!(m.kind, MoveKind::Linear | MoveKind::Arc { .. });
        if on {
            if run.is_empty() {
                run.push(Move { kind: MoveKind::Rapid, to: at, axis: m.axis, feed: 0.0, role: Default::default() });
            }
            run.push(m.clone());
            let end = v(m.to[0], m.to[1]);
            if let Some(k) = (0..run.len().saturating_sub(2)).find(|&k| v(run[k].to[0], run[k].to[1]).dist(end) < 1e-6) {
                let mut lp = run.split_off(k);
                lp[0].kind = MoveKind::Rapid;
                flush(&mut run, &mut out);
                flush(&mut lp, &mut out);
            }
        } else if !matches!(m.kind, MoveKind::Section { .. }) {
            flush(&mut run, &mut out);
        }
        if !matches!(m.kind, MoveKind::Section { .. }) {
            at = m.to;
        }
    }
    flush(&mut run, &mut out);
    out
}

/// How many times the closed polygon `pts` winds round `c`.
fn winding(pts: &[Vec2], c: Vec2) -> i32 {
    let mut turn = 0.0;
    for w in pts.windows(2) {
        let (a, b) = (w[0] - c, w[1] - c);
        turn += a.cross(b).atan2(a.dot(b));
    }
    (turn / TAU).round() as i32
}

/// Cuts `floor` as a pocket at 2 mm deep with a 6 mm tool and a 2.4 mm stepover, and checks
/// the loops at the floor: no gouge (every cut point at least the tool radius inside), each loop
/// within the stepover of what was cut before it (Vera on the blend plan: engagement, corners
/// included), and every floor point the tool can reach within its radius of a loop.
fn check_pocket_loops(floor: &[Region2]) -> Vec<Vec<Vec2>> {
    let cutter = Cutter { radius: 3.0, centre_cutting: None, corner: 0.0 };
    let step = 2.4;
    let moves = pocket::pocket_with(&K, floor, cutter, &passes(0.0, -2.0, 2.0, step), &feeds(), true, None, Stop::NEVER).unwrap().0;
    let loops = cut_loops_at(&moves, -2.0, 0.1);
    let pieces = cut_pieces_at(&moves, -2.0, 0.1);
    assert!(!loops.is_empty());
    let allowed = offset_regions(&K, floor, -(3.0 - 1e-6)).unwrap();
    for q in pieces.iter().flatten() {
        assert!(allowed.iter().any(|a| K.region_place(a, *q).unwrap() != RegionPlace::Outside), "gouge at {q:?}");
    }
    // Engagement: each closed loop after the first pass's lies within the stepover (and the
    // sampling's half step) of the floor cut before it.
    let closed: Vec<bool> = pieces.iter().map(|pc| pc.len() > 2 && pc[0].dist(pc[pc.len() - 1]) < 1e-6).collect();
    let mut slots = 0;
    while slots < pieces.len() && !pieces[slots].iter().any(|q| pieces[..slots].iter().flatten().any(|c| c.dist(*q) <= step + 0.06)) {
        slots += 1;
    }
    for k in slots..pieces.len() {
        if !closed[k] {
            continue;
        }
        let before: Vec<Vec2> = pieces[..k].concat();
        let worst = pieces[k].iter().map(|q| before.iter().map(|c| c.dist(*q)).fold(f64::INFINITY, f64::min)).fold(0.0, f64::max);
        assert!(worst <= step + 0.06, "loop {k} of {} stands {worst:.3} mm off what was cut before it", pieces.len());
    }
    let cuts: Vec<Vec2> = pieces.concat();
    let reach = offset_regions(&K, &offset_regions(&K, floor, -3.0).unwrap(), 3.0).unwrap();
    let (mut lo, mut hi) = (v(f64::INFINITY, f64::INFINITY), v(f64::NEG_INFINITY, f64::NEG_INFINITY));
    for q in &cuts {
        lo = v(lo.x.min(q.x), lo.y.min(q.y));
        hi = v(hi.x.max(q.x), hi.y.max(q.y));
    }
    let mut left = Vec::new();
    let (nx, ny) = (((hi.x - lo.x + 6.0) / 0.5) as usize, ((hi.y - lo.y + 6.0) / 0.5) as usize);
    for i in 0..=nx {
        for j in 0..=ny {
            let q = v(lo.x - 3.0 + i as f64 * 0.5, lo.y - 3.0 + j as f64 * 0.5);
            if reach.iter().any(|a| K.region_place(a, q).unwrap() == RegionPlace::Inside) && !cuts.iter().any(|c| c.dist(q) <= 3.0 + 0.01) {
                left.push(q);
            }
        }
    }
    assert!(left.is_empty(), "{} floor points uncut, first {:?}", left.len(), left.first());
    loops
}

#[test]
fn a_pocket_round_a_boss_blends_its_passes_from_the_wall_to_the_boss() {
    // George, 2026-12-10: "this should blend from the outside to the inside profiles". A 100 x 60
    // pocket with a round boss of radius 10 off its middle: every pass is one loop round the boss,
    // cut from one pass in from the boss out to the wall, then the boss's own ring last as a light
    // pass (Bench Ben and Vera on the plan: no finish pass slots).
    let boss = v(62.0, 28.0);
    let loops = check_pocket_loops(&[region(rect(0.0, 0.0, 100.0, 60.0), vec![circle(boss, 10.0)])]);
    assert!(loops.len() >= 3, "{} loops", loops.len());
    for (k, lp) in loops.iter().enumerate() {
        assert_eq!(winding(lp, boss).abs(), 1, "loop {k} of {} does not go round the boss", loops.len());
    }
    let far = |lp: &Vec<Vec2>| lp.iter().map(|q| q.dist(boss)).fold(0.0, f64::max);
    let last = &loops[loops.len() - 1];
    assert!((far(last) - 13.0).abs() < 1e-6, "the last loop is the boss's ring: {}", far(last));
    assert!(far(&loops[0]) > 13.5, "the first loop is not the boss's ring");
    let wall = &loops[loops.len() - 2];
    assert!(wall.iter().all(|q| q.x > 3.0 - 1e-6 && q.x < 97.0 + 1e-6 && q.y > 3.0 - 1e-6 && q.y < 57.0 + 1e-6));
    assert!(wall.iter().any(|q| (q.x - 3.0).abs() < 1e-6) && wall.iter().any(|q| (q.y - 57.0).abs() < 1e-6), "the wall's ring next to last");
}

#[test]
fn a_blended_pocket_keeps_one_stepover_in_an_l_and_beside_a_boss_near_a_corner() {
    // Vera and Ben on the plan: where the wall and the island don't face each other the level sets
    // spread, and the wall's sharp corners stand off the rounded passes: a level is added there.
    let l_shape = K
        .region_boolean(
            &[region(rect(0.0, 0.0, 80.0, 30.0), vec![])],
            &[region(rect(0.0, 0.0, 30.0, 80.0), vec![])],
            solidcraft_kernel_api::BoolOp::Union,
            1e-6,
        )
        .unwrap();
    let l_island = K.region_boolean(&l_shape, &[region(circle(v(58.0, 15.0), 6.0), vec![])], solidcraft_kernel_api::BoolOp::Cut, 1e-6).unwrap();
    check_pocket_loops(&l_island);
    let corner = v(16.0, 15.0);
    let loops = check_pocket_loops(&[region(rect(0.0, 0.0, 100.0, 60.0), vec![circle(corner, 6.0)])]);
    assert!(loops.iter().all(|lp| winding(lp, corner).abs() == 1), "every pass goes round the boss");
}

#[test]
fn a_pocket_with_two_bosses_blends_round_both_and_one_without_islands_is_cut_in_rings_as_before() {
    let (a, b) = (v(30.0, 30.0), v(72.0, 30.0));
    let r = [region(rect(0.0, 0.0, 100.0, 60.0), vec![circle(a, 8.0), circle(b, 8.0)])];
    let cutter = Cutter { radius: 3.0, centre_cutting: None, corner: 0.0 };
    let p = passes(0.0, -2.0, 2.0, 2.4);
    let moves = pocket::pocket_with(&K, &r, cutter, &p, &feeds(), true, None, Stop::NEVER).unwrap().0;
    let loops = cut_loops_at(&moves, -2.0, 0.25);
    // Near the bosses a pass is a loop round one of them; further out one loop goes round both.
    let round = |c: Vec2| loops.iter().filter(|lp| winding(lp, c).abs() == 1).count();
    let both = loops.iter().filter(|lp| winding(lp, a).abs() == 1 && winding(lp, b).abs() == 1).count();
    assert!(round(a) >= 2 && round(b) >= 2 && both >= 1, "round a {}, round b {}, both {both}", round(a), round(b));
    assert!(loops.iter().all(|lp| winding(lp, a).abs() == 1 || winding(lp, b).abs() == 1), "every pass goes round a boss");
    // No island: the offset rings, move for move as without the blend.
    let plain = [region(rect(0.0, 0.0, 100.0, 60.0), vec![])];
    let blended = pocket::pocket_with(&K, &plain, cutter, &p, &feeds(), true, None, Stop::NEVER).unwrap().0;
    let rings = pocket::pocket(&K, &plain, cutter, &p, &feeds(), Stop::NEVER).unwrap();
    assert_eq!(blended, rings);
}

#[test]
fn the_pocket_floor_is_cleared_at_every_accepted_stepover() {
    // A 40 mm square, tool radius 5: every floor point a round tool can reach (the wall ring's
    // region grown by 5) is within 5 of a cut, at stepovers below r, between r and r*sqrt2,
    // and above r*sqrt2 (where ring corners and the middle used to stay uncut).
    let r = [region(rect(0.0, 0.0, 40.0, 40.0), vec![])];
    let reach = offset_regions(&K, &offset_regions(&K, &r, -5.0).unwrap(), 5.0).unwrap();
    for s in [3.0, 5.0, 7.0, 9.0, 10.0] {
        let p = passes(0.0, -2.0, 2.0, s);
        let moves = pocket::pocket(&K, &r, Cutter { radius: 5.0, centre_cutting: None, corner: 0.0 }, &p, &feeds(), Stop::NEVER).unwrap();
        let cuts = cut_points_at(&moves, -2.0, 0.1);
        let mut left = Vec::new();
        for i in 0..=80 {
            for j in 0..=80 {
                let q = v(i as f64 * 0.5, j as f64 * 0.5);
                if !reach.iter().any(|a| K.region_place(a, q).unwrap() == RegionPlace::Inside) {
                    continue;
                }
                if !cuts.iter().any(|c| c.dist(q) <= 5.0 + 0.01) {
                    left.push(q);
                }
            }
        }
        assert!(left.is_empty(), "stepover {s}: {} points uncut, first {:?}", left.len(), left.first());
    }
}

// ---- 2D adaptive ---------------------------------------------------------------------------

#[test]
fn an_adaptive_front_is_one_width_of_cut_beyond_the_centres_so_a_straight_one_cuts_acos_one_minus_ae_over_r() {
    // A 100 x 40 floor, tool radius 5: the centre region is 5..95 x 5..35. Centres so far fill
    // 10..20 x 5..35, so the cleared floor is 5..25 x 0..40. The next front is the region
    // 9..21 x 5..35: its new boundary is two open chains, each 1 mm along the bottom wall, the
    // line x = 9 or x = 21, and 1 mm along the top wall (the middle 10 mm of top and bottom are
    // the centres' own boundary, cut already), and along x = 21 the tool cuts exactly the 1 mm
    // beyond x = 25.
    let floor = [region(rect(0.0, 0.0, 100.0, 40.0), vec![])];
    let piece = region(rect(5.0, 5.0, 95.0, 35.0), vec![]);
    let prev = [region(rect(10.0, 5.0, 20.0, 35.0), vec![])];
    let (next, chains) = adaptive::next_front(&K, &prev, None, std::slice::from_ref(&piece), 1.0, Stop::NEVER).unwrap();
    assert!((area(&next) - 12.0 * 30.0).abs() < 1e-6, "{}", area(&next));
    assert_eq!(chains.len(), 2, "{chains:?}");
    for c in &chains {
        assert!(!c.closed);
        let len: f64 = c.segs.iter().map(|s| s.length()).sum();
        assert!((len - 32.0).abs() < 1e-6, "{len}");
        let side = c.segs.iter().find(|s| s.length() > 29.0).unwrap();
        let x = side.start().x;
        assert!((side.end().x - x).abs() < 1e-9 && ((x - 9.0).abs() < 1e-9 || (x - 21.0).abs() < 1e-9), "{side:?}");
        // Each chain ends on the centres' boundary (y = 5 or 35, x = 10 or 20): cut floor.
        for q in [c.segs[0].start(), c.segs.last().unwrap().end()] {
            assert!(K.region_place(&prev[0], q).unwrap() == RegionPlace::Boundary, "{q:?}");
        }
    }
    // Along x = 21, upward (climb: the material on the right).
    let right = chains.iter().flat_map(|c| &c.segs).find(|s| s.length() > 29.0 && (s.start().x - 21.0).abs() < 1e-9).unwrap();
    assert!(right.end().y > right.start().y);
    let cleared = offset_regions(&K, &prev, 5.0).unwrap();
    let material = K.region_boolean(&floor, &cleared, solidcraft_kernel_api::BoolOp::Cut, 1e-6).unwrap();
    let e = engagement::engagement(&K, &material, v(21.0, 20.0), 5.0, Some(v(0.0, 1.0))).unwrap();
    assert!((e - engagement::side_cut_angle(1.0, 5.0)).abs() < 1e-9, "{e}");
    // The first draft's "cleared region grown by ae" puts the centres one radius further out, at
    // x = 26: a side cut of ae + r = 6 mm, acos(-1/5), not 1 mm.
    let wrong = engagement::engagement(&K, &material, v(26.0, 20.0), 5.0, Some(v(0.0, 1.0))).unwrap();
    assert!((wrong - engagement::side_cut_angle(6.0, 5.0)).abs() < 1e-9, "{wrong}");
}

/// Adaptive moves for `floor` with a radius-5 tool at width `ae`, two levels, ramped.
fn adaptive_moves(floor: &[Region2], ae: f64) -> (Vec<Move>, Passes) {
    let mut p = passes(0.0, -6.0, 3.0, 4.0);
    p.ramp_angle = Some(3f64.to_radians());
    let (moves, _) = adaptive::adaptive(&K, floor, Cutter { radius: 5.0, centre_cutting: None, corner: 0.0 }, &p, ae, &feeds(), Stop::NEVER).unwrap();
    (moves, p)
}

/// Every descent below the floor of the level above either ramps at most `angle` steep or lands
/// on a point the tool has already cut at that height (so its whole disc is cleared there).
fn assert_descents_ramp_or_land_on_cut_floor(moves: &[Move], top: f64, angle: f64) {
    let mut at = [f64::NAN; 3];
    let mut deepest = top;
    let mut floor = top;
    for (i, m) in moves.iter().enumerate() {
        if let MoveKind::Section { name, .. } = &m.kind
            && name.starts_with("depth")
        {
            floor = deepest;
            continue;
        }
        if matches!(m.kind, MoveKind::Linear | MoveKind::Arc { .. }) && m.to[2] < at[2] - 1e-9 && m.to[2] < floor - 1e-9 {
            let drop = at[2].min(floor) - m.to[2];
            let along = (move_length(at, m).powi(2) - (at[2] - m.to[2]).powi(2)).max(0.0).sqrt();
            if along * angle.tan() < drop * (1.0 - 1e-6) {
                let to = lands(moves, i);
                let cut = cut_points_at(&moves[..i], to[2], 0.02);
                let q = v(to[0], to[1]);
                assert!(cut.iter().any(|c| c.dist(q) <= 0.011), "move {i} plunges to {:?} onto uncut floor", m.to);
            }
        }
        deepest = deepest.min(m.to[2]);
        at = m.to;
    }
}

/// Checks an adaptive toolpath of `floor` (tool radius 5, no stock): every cut centre in the
/// tool-centre region, the reachable floor covered, descents ramped or onto cut floor, no
/// degenerate arc; returns the moves.
fn check_adaptive(floor: &[Region2], ae: f64) -> Vec<Move> {
    let (moves, p) = adaptive_moves(floor, ae);
    let allowed = offset_regions(&K, floor, -(5.0 - 1e-6)).unwrap();
    let reach = offset_regions(&K, &offset_regions(&K, floor, -5.0).unwrap(), 5.0).unwrap();
    for z in depth_levels(&p).unwrap() {
        let pts = cut_points_at(&moves, z, 0.25);
        assert!(pts.len() > 50);
        for q in &pts {
            assert!(allowed.iter().any(|a| K.region_place(a, *q).unwrap() != RegionPlace::Outside), "gouge at {q:?} z {z}");
        }
        let (mut lo, mut hi) = (v(f64::INFINITY, f64::INFINITY), v(f64::NEG_INFINITY, f64::NEG_INFINITY));
        for r in floor {
            for s in &r.outer.segs {
                for q in [s.start(), s.mid()] {
                    lo = v(lo.x.min(q.x), lo.y.min(q.y));
                    hi = v(hi.x.max(q.x), hi.y.max(q.y));
                }
            }
        }
        let mut left = Vec::new();
        let n = ((hi.x - lo.x) / 0.5).ceil() as usize;
        let m = ((hi.y - lo.y) / 0.5).ceil() as usize;
        for i in 0..=n {
            for j in 0..=m {
                let q = v(lo.x + i as f64 * 0.5, lo.y + j as f64 * 0.5);
                if reach.iter().any(|a| K.region_place(a, q).unwrap() == RegionPlace::Inside) && !pts.iter().any(|c| c.dist(q) <= 5.0 + 0.13) {
                    left.push(q);
                }
            }
        }
        assert!(left.is_empty(), "z {z}: {} floor points uncut, first {:?}", left.len(), left.first());
    }
    assert_descents_ramp_or_land_on_cut_floor(&moves, 0.0, 3f64.to_radians());
    assert_no_tiny_arcs(&moves);
    moves
}

#[test]
fn adaptive_clears_a_square_a_round_pocket_an_island_an_l_and_two_pockets() {
    let l_shape = K
        .region_boolean(
            &[region(rect(0.0, 0.0, 50.0, 20.0), vec![])],
            &[region(rect(0.0, 0.0, 20.0, 50.0), vec![])],
            solidcraft_kernel_api::BoolOp::Union,
            1e-6,
        )
        .unwrap();
    let parts: Vec<(&str, Vec<Region2>)> = vec![
        ("square", vec![region(rect(0.0, 0.0, 40.0, 40.0), vec![])]),
        ("round", vec![region(circle(v(0.0, 0.0), 20.0), vec![])]),
        ("island", vec![region(rect(0.0, 0.0, 60.0, 40.0), vec![circle(v(30.0, 20.0), 6.0)])]),
        ("L", l_shape),
        ("two", vec![region(rect(0.0, 0.0, 30.0, 30.0), vec![]), region(rect(50.0, 0.0, 80.0, 30.0), vec![])]),
    ];
    for (name, floor) in &parts {
        eprintln!("part {name}");
        let moves = check_adaptive(floor, 1.0);
        eprintln!("{name}: {} moves", moves.len());
    }
}

#[test]
fn adaptive_engagement_is_measured_exactly_along_every_front() {
    // The first front grows from the helix (centre-path radius 2.5 round (0, 0), cleared out to
    // 7.5) by the width `concave_width` solves, so that a tool at radius a = 2.5 + w meets the
    // cleared circle R = 7.5 exactly at the straight-cut angle: by hand, the crossing angle from
    // the outward normal is acos((R^2 - a^2 - r^2) / (2 a r)), and it must equal acos(1 - 1/5).
    let floor = [region(circle(v(0.0, 0.0), 20.0), vec![])];
    // The sharp fronts (a blended piece has no fronts grown from the helix).
    let pieces =
        &adaptive::plan_with(&K, &floor, Cutter { radius: 5.0, centre_cutting: None, corner: 0.0 }, 0.0, 1.0, None, adaptive::FrontStyle::Sharp, Stop::NEVER)
            .unwrap()
            .pieces;
    assert_eq!(pieces.len(), 1);
    let piece = &pieces[0];
    assert!(piece.centre.len() < 1e-6 && (piece.helix - 2.5).abs() < 1e-12, "{:?} {}", piece.centre, piece.helix);
    let w = piece.fronts[0].width;
    let (a, r, big_r) = (2.5 + w, 5.0f64, 7.5f64);
    let hand = ((big_r * big_r - a * a - r * r) / (2.0 * a * r)).acos();
    assert!((hand - engagement::side_cut_angle(1.0, 5.0)).abs() < 1e-12, "w {w}: {hand}");
    assert!(w < 1.0 && (w - adaptive::concave_width(2.5, 5.0, 1.0)).abs() < 1e-12);
    let samples = adaptive::measure(&K, &floor, piece, 5.0, 1.0, Stop::NEVER).unwrap();
    let first: Vec<_> = samples.iter().filter(|s| s.front == 0).collect();
    assert!(!first.is_empty());
    // Midway round the first front the sweep so far has cleared everything behind the tool,
    // so only the front half of the arc in material counts.
    let mid = first[first.len() / 2];
    assert!((mid.angle - hand).abs() < 1e-6, "{} vs {hand}", mid.angle);
    let limit = engagement::side_cut_angle(1.0, 5.0);
    let mut worst = (0.0f64, v(0.0, 0.0));
    for s in &samples {
        if s.angle > worst.0 {
            worst = (s.angle, s.at);
        }
    }
    eprintln!(
        "round pocket r 20, tool r 5, ae 1: limit {:.2} deg, worst {:.2} deg at {:?}, {} samples",
        limit.to_degrees(),
        worst.0.to_degrees(),
        worst.1,
        samples.len()
    );
    // Fronts in a round pocket are all concentric arcs: the solved widths hold the limit everywhere.
    assert!(worst.0 <= limit + 1e-6, "{} > {}", worst.0.to_degrees(), limit.to_degrees());
}

#[test]
fn the_uncut_area_in_the_disc_is_exact() {
    // Material y >= 4 in front of a radius-5 tool at the origin: a segment 1 deep, the corner
    // rule's bound, 25 acos(0.8) - 4 * 3.
    let strip = [region(rect(-20.0, 4.0, 20.0, 30.0), vec![])];
    let a = engagement::uncut_area(&K, &strip, &[], &[], v(0.0, 0.0), 5.0).unwrap();
    assert!((a - (25.0 * 0.8f64.acos() - 12.0)).abs() < 1e-9, "{a}");
    assert!((adaptive::bound_area(5.0, 1.0) - a).abs() < 1e-9);
    // The same with x > 0 swept away by a tool centre run along the line x = 5 (its band reaches
    // x = 0): the half of the segment left of the y axis.
    let path = [Seg2::Line { a: v(5.0, -10.0), b: v(5.0, 40.0) }];
    let a = engagement::uncut_area(&K, &strip, &[], &path, v(0.0, 0.0), 5.0).unwrap();
    assert!((a - (25.0 * 0.8f64.acos() - 12.0) / 2.0).abs() < 1e-9, "{a}");
    // And with a removed disc of radius 2 round (0, 5) inside it: less pi 2^2 / 2 (its left half).
    let a2 = engagement::uncut_area(&K, &strip, &[region(circle(v(0.0, 5.0), 2.0), vec![])], &path, v(0.0, 0.0), 5.0).unwrap();
    // The removed disc reaches y = 3..7; in the material (y >= 4) and the tool disc (x^2 + y^2 <
    // 25) its left half loses the part with y >= 4: worked against an exact boolean instead.
    let left = K.region_boolean(&[region(circle(v(0.0, 0.0), 5.0), vec![])], &strip, solidcraft_kernel_api::BoolOp::Intersect, 1e-6).unwrap();
    let left = K.region_boolean(&left, &[region(rect(0.0, -30.0, 30.0, 30.0), vec![])], solidcraft_kernel_api::BoolOp::Cut, 1e-6).unwrap();
    let left = K.region_boolean(&left, &[region(circle(v(0.0, 5.0), 2.0), vec![])], solidcraft_kernel_api::BoolOp::Cut, 1e-6).unwrap();
    assert!((a2 - area(&left)).abs() < 1e-9, "{a2} vs {}", area(&left));
}

/// A piece of a pass with no length (a loop begun a hair past a corner) takes nothing and stops
/// nothing. It ended the whole toolpath with "the direction of travel 0 is not usable".
#[test]
fn a_piece_of_a_pass_with_no_length_stops_nothing() {
    let floor = [region(rect(0.0, 0.0, 40.0, 40.0), vec![])];
    let plan = adaptive::plan(&K, &floor, Cutter { radius: 5.0, centre_cutting: None, corner: 0.0 }, 0.0, 2.5, None, Stop::NEVER).unwrap();
    let measure = |p: &adaptive::Piece| adaptive::measure(&K, &floor, p, 5.0, 3.0, Stop::NEVER).unwrap();
    let as_planned = measure(&plan.pieces[0]);
    for length in [0.0, 1e-10] {
        let mut piece = plan.pieces[0].clone();
        for chain in piece.fronts.iter_mut().flat_map(|f| &mut f.chains) {
            let at = chain.segs[0].start();
            chain.segs.insert(0, Seg2::Line { a: at - v(length, 0.0), b: at });
        }
        let got = measure(&piece);
        assert_eq!(got.len(), as_planned.len(), "{length}");
        for (g, a) in got.iter().zip(&as_planned) {
            assert!(g.at.dist(a.at) < 1e-9 && (g.angle - a.angle).abs() < 1e-6 && (g.along - a.along).abs() < 1e-6, "{length}: {g:?} {a:?}");
        }
    }
}

#[test]
fn adaptive_closed_form_engagement_matches_the_boolean_measure() {
    // `measure` (closed form: the circle cut at every curve that can bound the material, each
    // piece placed) against `measure_by_booleans` (the material built by exact region booleans),
    // at every sample of a round pocket and of a square, where fronts meet straight walls.
    let parts = [(region(circle(v(0.0, 0.0), 20.0), vec![]), 1.0, 1.5), (region(rect(0.0, 0.0, 40.0, 40.0), vec![]), 2.5, 3.0)];
    for (floor, ae, spacing) in parts {
        let floor = [floor];
        let plan = adaptive::plan(&K, &floor, Cutter { radius: 5.0, centre_cutting: None, corner: 0.0 }, 0.0, ae, None, Stop::NEVER).unwrap();
        let mut piece = plan.pieces[0].clone();
        // The round pocket's last pass is its whole wall, so no ring is left to run after it: the
        // wall is put back here, for a ring to be measured.
        if piece.ring.is_empty() {
            let last = piece.fronts.iter().flat_map(|f| &f.chains).next_back().unwrap();
            let round = |s: &Seg2| matches!(s, Seg2::Arc { center, radius, .. } if center.len() < 1e-6 && (radius - 15.0).abs() < 1e-6);
            let length: f64 = last.segs.iter().map(|s| s.length()).sum();
            assert!(last.segs.iter().all(round) && (length - 30.0 * std::f64::consts::PI).abs() < 1e-6, "{last:?}");
            piece.ring = vec![last.clone()];
        }
        let piece = &piece;
        let fast = adaptive::measure(&K, &floor, piece, 5.0, spacing, Stop::NEVER).unwrap();
        let slow = adaptive::measure_by_booleans(&K, &floor, piece, 5.0, spacing, Stop::NEVER).unwrap();
        assert_eq!(fast.len(), slow.len());
        assert!(fast.iter().any(|s| s.front == piece.fronts.len()), "the ring is measured");
        for (f, b) in fast.iter().zip(&slow) {
            assert_eq!((f.at, f.front, f.chain), (b.at, b.front, b.chain));
            assert!((f.angle - b.angle).abs() < 1e-6, "{:?}: {} vs {}", f.at, f.angle, b.angle);
        }
    }
}

#[test]
fn adaptive_findings_name_the_square_corners_and_agree_with_a_dense_measure() {
    // Square 40, tool r 5, ae 1: the tool-centre region is the square 5..35, with four corners
    // of 90 degrees, where any tool that fills the corner engages at least pi - pi/2 (Vera's
    // corner theorem). The bound on the uncut area is a segment 1 deep in a radius-5 disc:
    // 25 acos(0.8) - 4 sqrt(9) = 25 acos(0.8) - 12.
    let floor = [region(rect(0.0, 0.0, 40.0, 40.0), vec![])];
    let (r, ae) = (5.0, 1.0);
    let plan = adaptive::plan(&K, &floor, Cutter { radius: r, centre_cutting: None, corner: 0.0 }, 0.0, ae, None, Stop::NEVER).unwrap();
    let piece = &plan.pieces[0];
    assert!(piece.unreached.is_none() && plan.no_entry.is_empty());
    let corners = adaptive::corners(&piece.region);
    assert_eq!(corners.len(), 4);
    // The finish ring is the tool-centre square's boundary once round: in a pocket this small,
    // going into the four corners alone would save no time.
    assert!((piece.ring.iter().flat_map(|c| &c.segs).map(|s| s.length()).sum::<f64>() - 120.0).abs() < 1e-9);
    for (c, turn) in &corners {
        assert!((turn - PI / 2.0).abs() < 1e-9 && [c.x, c.y].iter().all(|u| (u - 5.0).abs() < 1e-9 || (u - 35.0).abs() < 1e-9), "{c:?}");
    }
    let found = adaptive::findings(&K, &floor, &plan, r, ae, -3.0, Stop::NEVER).unwrap();
    let limit = engagement::side_cut_angle(ae, r);
    let bound = 25.0 * 0.8f64.acos() - 12.0;
    assert!((adaptive::bound_area(r, ae) - bound).abs() < 1e-12);
    let corner_found: Vec<_> = found.iter().filter(|f| matches!(f.kind, FindingKind::CornerEngagement { .. })).collect();
    assert_eq!(corner_found.len(), 4, "{found:?}");
    for f in &corner_found {
        let FindingKind::CornerEngagement { angle, area, bound_area, .. } = f.kind else { unreachable!() };
        assert!(angle >= PI / 2.0 - 1e-6 && area > 0.0 && (bound_area - bound).abs() < 1e-12 && f.at[2] == -3.0, "{f:?}");
        assert!(corners.iter().any(|(c, _)| c.dist(v(f.at[0], f.at[1])) < 1e-9));
    }
    // Vera's condition: what the findings report outside the corner zones agrees with a dense
    // measure (0.2 mm), within the plan's tolerance max(0.5 deg, 5% of the limit), and every
    // dense sample over the limit lies on a reported stretch.
    let tol = 0.5f64.to_radians().max(0.05 * limit);
    let zone = adaptive::corner_zone(ae);
    let outside = |p: Vec2| corners.iter().all(|(c, _)| c.dist(p) > zone);
    let walls: Vec<(Vec2, f64, f64)> = found
        .iter()
        .filter_map(|f| match f.kind {
            FindingKind::EngagementOverLimit { angle, limit: l, length, .. } => {
                assert!((l - limit).abs() < 1e-15 && angle > limit && length > 0.0 && outside(v(f.at[0], f.at[1])), "{f:?}");
                Some((v(f.at[0], f.at[1]), angle, length))
            }
            _ => None,
        })
        .collect();
    assert!(!walls.is_empty());
    let dense = adaptive::measure(&K, &floor, piece, r, 0.2, Stop::NEVER).unwrap();
    let dense_worst = dense.iter().filter(|s| outside(s.at)).map(|s| s.angle).fold(0.0, f64::max);
    let found_worst = walls.iter().map(|w| w.1).fold(0.0, f64::max);
    eprintln!(
        "square 40, r 5, ae 1: limit {:.2} deg; corners {:.2} deg; outside the zones worst {:.2} deg reported, {:.2} deg dense; {} stretches",
        limit.to_degrees(),
        corner_found
            .iter()
            .map(|f| match f.kind {
                FindingKind::CornerEngagement { angle, .. } => angle,
                _ => 0.0,
            })
            .fold(0.0, f64::max)
            .to_degrees(),
        found_worst.to_degrees(),
        dense_worst.to_degrees(),
        walls.len()
    );
    assert!((dense_worst - found_worst).abs() <= tol, "{} vs {}", dense_worst.to_degrees(), found_worst.to_degrees());
    for s in dense.iter().filter(|s| outside(s.at) && s.angle > limit + tol) {
        assert!(
            walls.iter().any(|(at, _, length)| at.dist(s.at) <= length + 2.0 * adaptive::sample_spacing(r)),
            "{:?} {} not reported",
            s.at,
            s.angle
        );
    }
}

#[test]
fn an_adaptive_clearing_names_its_over_limit_stretches_once() {
    // Square 40, r 5, ae 1: the sharp fronts bite over the limit where each meets a wall, a
    // stretch or more a front. The toolpath carries one finding for them all (the worst angle at
    // its place, the stretches' whole length); the per-stretch list stays with `findings`. A
    // stretch is named only where the feed is slowed for it.
    let floor = [region(rect(0.0, 0.0, 40.0, 40.0), vec![])];
    let (r, ae) = (5.0, 1.0);
    let limit = engagement::side_cut_angle(ae, r);
    let plan = adaptive::plan(&K, &floor, Cutter { radius: r, centre_cutting: None, corner: 0.0 }, 0.0, ae, None, Stop::NEVER).unwrap();
    let each: Vec<(f64, f64, [f64; 3])> = adaptive::findings(&K, &floor, &plan, r, ae, -3.0, Stop::NEVER)
        .unwrap()
        .iter()
        .filter_map(|f| match f.kind {
            FindingKind::EngagementOverLimit { angle, length, .. } => Some((angle, length, f.at)),
            _ => None,
        })
        .collect();
    assert!(each.len() > 10, "{}", each.len());
    assert!(each.iter().all(|e| e.0 > limit + adaptive::slow_tolerance(limit)), "a stretch named that is not slowed");
    let mut p = passes(0.0, -3.0, 3.0, 4.0);
    p.ramp_angle = Some(3f64.to_radians());
    let (_, found) = adaptive::adaptive(&K, &floor, Cutter { radius: r, centre_cutting: None, corner: 0.0 }, &p, ae, &feeds(), Stop::NEVER).unwrap();
    let over: Vec<_> = found.iter().filter(|f| matches!(f.kind, FindingKind::EngagementOverLimit { .. })).collect();
    assert_eq!(over.len(), 1, "{over:?}");
    let FindingKind::EngagementOverLimit { angle, length, limit: l, .. } = over[0].kind else { unreachable!() };
    let worst = each.iter().copied().fold((0.0, 0.0, [0.0; 3]), |a, b| if b.0 > a.0 { b } else { a });
    let total: f64 = each.iter().map(|e| e.1).sum();
    assert!((angle - worst.0).abs() < 1e-12 && (length - total).abs() < 1e-9 && (l - limit).abs() < 1e-12, "{angle} {length} vs {worst:?} {total}");
    assert_eq!(over[0].at, worst.2);
    // The other findings (the corners) are as they were, in their order.
    let rest = |v: &[solidcraft_cam_model::Finding]| {
        v.iter().filter(|f| !matches!(f.kind, FindingKind::EngagementOverLimit { .. })).cloned().collect::<Vec<_>>()
    };
    assert_eq!(rest(&found), rest(&adaptive::findings(&K, &floor, &plan, r, ae, -3.0, Stop::NEVER).unwrap()));
}

#[test]
fn a_level_cleared_with_progress_reports_upwards_to_one_and_cuts_the_same() {
    // A 60 x 40 tool-centre area round a 20 x 10 block: the progress climbs front by front,
    // never backwards, and ends at 1; the moves and findings are `clear_level`'s.
    let area = [region(rect(0.0, 0.0, 60.0, 40.0), vec![rect(20.0, 15.0, 40.0, 25.0)])];
    let entry = adaptive::Entry { from: 0.0, ramp_angle: None, helix_diameter: None, retract_height: 5.0, clearance_height: 10.0, radial_stock: 0.0 };
    let cutter = Cutter { radius: 3.0, centre_cutting: None, corner: 0.0 };
    let seen = std::sync::Mutex::new(Vec::new());
    let told = adaptive::clear_level_reporting(
        &K,
        adaptive::Area::ToolCentre(&area),
        None,
        cutter,
        -3.0,
        1.0,
        &feeds(),
        &entry,
        adaptive::FrontStyle::Sharp,
        Stop::NEVER,
        &|share| seen.lock().unwrap().push(share),
    )
    .unwrap();
    let seen = seen.into_inner().unwrap();
    assert!(seen.len() > 20, "{}", seen.len());
    assert!(seen.windows(2).all(|w| w[1] >= w[0]) && seen.iter().all(|s| (0.0..=1.0).contains(s)), "{seen:?}");
    assert_eq!(seen.last(), Some(&1.0));
    // Half way through the list it is well under way and not yet done.
    let mid = seen[seen.len() / 2];
    assert!(mid > 0.1 && mid < 0.8 + 1e-12, "{mid}");
    let plain = adaptive::clear_level(
        &K,
        adaptive::Area::ToolCentre(&area),
        None,
        cutter,
        -3.0,
        1.0,
        &feeds(),
        &entry,
        adaptive::FrontStyle::Sharp,
        Stop::NEVER,
    )
    .unwrap();
    assert_eq!(told, plain);
}

/// Runs the jobs on the kernel's own threads, as the engine does.
fn kernel_spread(n: usize, job: &(dyn Fn(usize) + Sync)) {
    let items: Vec<usize> = (0..n).collect();
    solidcraft_kernel::map_on_threads(&items, 4, |&i| job(i));
}

/// Separate pockets of one level (the tool-centre areas of `n` by 2 islands of floor).
fn pockets(n: usize, w: f64) -> Vec<Region2> {
    (0..n)
        .flat_map(|i| (0..2).map(move |j| (i, j)))
        .map(|(i, j)| region(rect(i as f64 * (w + 10.0), j as f64 * (w + 10.0), i as f64 * (w + 10.0) + w, j as f64 * (w + 10.0) + w), vec![]))
        .collect()
}

#[test]
fn a_level_of_separate_pieces_cut_on_several_threads_is_the_same_as_on_one() {
    // Six separate pockets: planned and measured at the same time, they give the very moves and
    // findings one thread gives, and the progress still climbs to 1 without going back.
    let area = pockets(3, 24.0);
    let entry = adaptive::Entry { from: 0.0, ramp_angle: None, helix_diameter: None, retract_height: 5.0, clearance_height: 10.0, radial_stock: 0.0 };
    let cutter = Cutter { radius: 3.0, centre_cutting: None, corner: 0.0 };
    let clear = |spread: Option<adaptive::Spread<'_>>, progress: &(dyn Fn(f64) + Sync)| {
        adaptive::clear_level_spread(
            &K,
            adaptive::Area::ToolCentre(&area),
            None,
            cutter,
            -3.0,
            1.0,
            &feeds(),
            &entry,
            adaptive::FrontStyle::Sharp,
            Stop::NEVER,
            progress,
            spread,
        )
        .unwrap()
    };
    let one = clear(None, &|_| {});
    let seen = std::sync::Mutex::new(Vec::new());
    let many = clear(Some(&kernel_spread), &|share| seen.lock().unwrap().push(share));
    assert_eq!(one, many);
    let seen = seen.into_inner().unwrap();
    assert!(seen.windows(2).all(|w| w[1] >= w[0]) && seen.last() == Some(&1.0), "{seen:?}");
    assert!(one.0.iter().filter(|m| m.to[2] < -3.0 + 1e-9 && matches!(m.kind, MoveKind::Linear | MoveKind::Arc { .. })).count() > 50);
}

#[test]
fn one_open_piece_measured_front_by_front_on_several_threads_is_the_same_as_on_one() {
    // One pocket round an island: a single piece, so its fronts' engagement is measured as jobs
    // of their own. The samples, and so the moves and findings, are those of one thread.
    let island = Loop2::circle(Vec2::new(25.0, 20.0), 6.0).reversed();
    let area = vec![region(rect(0.0, 0.0, 60.0, 40.0), vec![island])];
    let entry = adaptive::Entry { from: 0.0, ramp_angle: None, helix_diameter: None, retract_height: 5.0, clearance_height: 10.0, radial_stock: 0.0 };
    let cutter = Cutter { radius: 3.0, centre_cutting: None, corner: 0.0 };
    let plan = adaptive::plan(&K, &area, cutter, 0.0, 1.0, None, Stop::NEVER).unwrap();
    assert_eq!(plan.pieces.len(), 1);
    let piece = &plan.pieces[0];
    assert!(piece.fronts.len() > 10);
    let spacing = adaptive::sample_spacing(cutter.radius);
    let one = adaptive::measure(&K, &area, piece, cutter.radius, spacing, Stop::NEVER).unwrap();
    let many = adaptive::measure_spread(&K, &area, piece, cutter.radius, spacing, Stop::NEVER, Some(&kernel_spread)).unwrap();
    assert_eq!(one, many);
    let clear = |spread: Option<adaptive::Spread<'_>>| {
        adaptive::clear_level_spread(
            &K,
            adaptive::Area::ToolCentre(&area),
            None,
            cutter,
            -3.0,
            1.0,
            &feeds(),
            &entry,
            adaptive::FrontStyle::Sharp,
            Stop::NEVER,
            &|_| {},
            spread,
        )
        .unwrap()
    };
    assert_eq!(clear(None), clear(Some(&kernel_spread)));
}

/// `cargo test -p solidcraft-cam-toolpath --release --test strategies separate_pieces_timing -- --ignored --nocapture`
#[test]
#[ignore]
fn separate_pieces_timing() {
    let area = pockets(4, 60.0);
    let entry = adaptive::Entry { from: 0.0, ramp_angle: None, helix_diameter: None, retract_height: 5.0, clearance_height: 10.0, radial_stock: 0.0 };
    let cutter = Cutter { radius: 3.175, centre_cutting: None, corner: 0.0 };
    let clear = |spread: Option<adaptive::Spread<'_>>| {
        let t = std::time::Instant::now();
        let made = adaptive::clear_level_spread(
            &K,
            adaptive::Area::ToolCentre(&area),
            None,
            cutter,
            -3.0,
            0.635,
            &feeds(),
            &entry,
            adaptive::FrontStyle::Sharp,
            Stop::NEVER,
            &|_| {},
            spread,
        )
        .unwrap();
        (made, t.elapsed().as_secs_f64())
    };
    let (one, t1) = clear(None);
    let (many, t4) = clear(Some(&kernel_spread));
    assert_eq!(one, many);
    println!("8 pockets 60 mm, D 6.35, ae 0.635: one thread {t1:.1} s, four {t4:.1} s");
}

#[test]
fn the_2d_adaptive_operation_on_the_applications_threads_is_the_same_toolpath() {
    // `use_spreader` (the engine passes the kernel's threads) changes only how fast the separate
    // pockets are planned and measured, never the toolpath.
    let floor = pockets(3, 30.0);
    let p = passes(0.0, -3.0, 3.0, 0.635);
    let run = || adaptive::adaptive(&K, &floor, Cutter { radius: 3.175, centre_cutting: None, corner: 0.0 }, &p, 0.635, &feeds(), Stop::NEVER).unwrap();
    let one = run();
    adaptive::use_spreader(kernel_spread);
    let many = run();
    assert_eq!(one, many);
}

#[test]
fn adaptive_leaves_a_piece_with_no_room_for_the_helix_and_names_it() {
    // A 40 mm square beside an 11 mm slot: the slot's tool-centre strip is 1 mm wide and the
    // smallest helix needs 2.5. The square is cleared; the slot is left and named, never plunged.
    let floor = [region(rect(0.0, 0.0, 40.0, 40.0), vec![]), region(rect(60.0, 0.0, 71.0, 60.0), vec![])];
    let plan = adaptive::plan(&K, &floor, Cutter { radius: 5.0, centre_cutting: None, corner: 0.0 }, 0.0, 1.0, None, Stop::NEVER).unwrap();
    assert_eq!((plan.pieces.len(), plan.no_entry.len()), (1, 1));
    let n = plan.no_entry[0];
    assert!((n.helix_diameter - 12.5).abs() < 1e-9 && n.at.x >= 60.0 && n.at.x <= 71.0, "{n:?}");
    let mut p = passes(0.0, -3.0, 3.0, 4.0);
    p.ramp_angle = Some(3f64.to_radians());
    let (moves, found) = adaptive::adaptive(&K, &floor, Cutter { radius: 5.0, centre_cutting: None, corner: 0.0 }, &p, 1.0, &feeds(), Stop::NEVER).unwrap();
    assert!(cut_points_at(&moves, -3.0, 0.5).iter().all(|q| q.x < 40.0), "nothing cut in the slot");
    let named: Vec<_> = found.iter().filter(|f| matches!(f.kind, FindingKind::NoEntry { .. })).collect();
    assert_eq!(named.len(), 1);
    assert!(named[0].at[0] >= 60.0 && named[0].at[2] == -3.0, "{:?}", named[0]);
}

#[test]
fn adaptive_fronts_reach_the_wall_of_an_l_at_a_tenth_of_a_millimetre() {
    // A narrow width on an inside corner: the fronts are a few hundredths wide where they
    // pivot, and the exact end check (piece minus the last front, nothing wider than 1e-4 left)
    // must pass, not refuse with Unreached. Tool radius 2, arms 8 mm wide.
    let l_shape = K
        .region_boolean(
            &[region(rect(0.0, 0.0, 24.0, 8.0), vec![])],
            &[region(rect(0.0, 0.0, 8.0, 24.0), vec![])],
            solidcraft_kernel_api::BoolOp::Union,
            1e-6,
        )
        .unwrap();
    let pieces = &adaptive::plan(&K, &l_shape, Cutter { radius: 2.0, centre_cutting: None, corner: 0.0 }, 0.0, 0.1, None, Stop::NEVER).unwrap().pieces;
    assert_eq!(pieces.len(), 1);
    let last = &pieces[0].fronts.last().unwrap().region;
    let left = K.region_boolean(std::slice::from_ref(&pieces[0].region), last, solidcraft_kernel_api::BoolOp::Cut, 1e-6).unwrap();
    assert!(area(&left) < 1e-3, "{}", area(&left));
    assert!(pieces[0].fronts.iter().all(|f| f.width <= 0.1 * (1.0 + adaptive::THIN_WALL) + 1e-12));
    eprintln!("L at ae 0.1: {} fronts", pieces[0].fronts.len());
}

#[test]
fn adaptive_refuses_a_bad_width_and_a_piece_with_no_room_for_the_helix() {
    let floor = [region(rect(0.0, 0.0, 40.0, 40.0), vec![])];
    let p = passes(0.0, -3.0, 3.0, 4.0);
    for ae in [0.0, -1.0, 8.000001, f64::NAN, f64::INFINITY] {
        let e = adaptive::adaptive(&K, &floor, Cutter { radius: 5.0, centre_cutting: None, corner: 0.0 }, &p, ae, &feeds(), Stop::NEVER).unwrap_err();
        assert!(matches!(e, ToolpathError::Parameter { name: "radial width of cut", .. }), "{ae}: {e:?}");
    }
    // An 11 mm wide slot: the tool centre has 1 mm of room, the smallest helix needs 2.5.
    let strip = [region(rect(0.0, 0.0, 11.0, 60.0), vec![])];
    let mut ramped = p.clone();
    ramped.ramp_angle = Some(3f64.to_radians());
    let e = adaptive::adaptive(&K, &strip, Cutter { radius: 5.0, centre_cutting: None, corner: 0.0 }, &ramped, 1.0, &feeds(), Stop::NEVER).unwrap_err();
    assert!(matches!(e, ToolpathError::NoEntry { helix_diameter, .. } if (helix_diameter - 12.5).abs() < 1e-9), "{e:?}");
    // With no ramp angle the tool plunges: a ring of a sixteenth of the tool radius (0.3125)
    // fits the 1 mm of room, so the slot is cut, plunged in the middle of the strip.
    let (moves, found) = adaptive::adaptive(&K, &strip, Cutter { radius: 5.0, centre_cutting: None, corner: 0.0 }, &p, 1.0, &feeds(), Stop::NEVER).unwrap();
    assert!(!found.iter().any(|f| matches!(f.kind, FindingKind::NoEntry { .. })), "{found:?}");
    let ring = moves.iter().find_map(|m| match m.kind {
        MoveKind::Arc { center, .. } if m.to[2] == -3.0 => Some(((m.to[0] - center[0]).hypot(m.to[1] - center[1]), center)),
        _ => None,
    });
    let (radius, center) = ring.expect("the entry ring");
    assert!((radius - 0.3125).abs() < 1e-9 && (center[0] - 5.5).abs() < 0.5 - 0.3125, "{radius} {center:?}");
    // A tool known not to cut at its centre gets no smaller ring.
    let core = Cutter { radius: 5.0, centre_cutting: Some(false), corner: 0.0 };
    let e = adaptive::adaptive(&K, &strip, core, &p, 1.0, &feeds(), Stop::NEVER).unwrap_err();
    assert!(matches!(e, ToolpathError::NoEntry { helix_diameter, .. } if (helix_diameter - 12.5).abs() < 1e-9), "{e:?}");
    let e = adaptive::adaptive(
        &K,
        &[region(circle(v(0.0, 0.0), 4.0), vec![])],
        Cutter { radius: 5.0, centre_cutting: None, corner: 0.0 },
        &p,
        1.0,
        &feeds(),
        Stop::NEVER,
    )
    .unwrap_err();
    assert_eq!(e, ToolpathError::ToolDoesNotFit);
}

#[test]
fn a_narrow_slot_is_cut_in_circles_walking_up_it() {
    // George 2026-12-16 ("cut like Fusion"): a slot 1.5 tool diameters wide out of the top of a
    // triangle pocket is cut after the triangle, in whole circles each a stepover further up it,
    // not in flat sweeps wall to wall (which took about 140 degrees of the tool there).
    let (r, ae) = (3.0, 1.2);
    let pts = [(8.0, 4.0), (92.0, 4.0), (54.5, 40.0), (54.5, 58.0), (45.5, 58.0), (45.5, 40.0)];
    let outline = Loop2 {
        segs: (0..pts.len())
            .map(|i| {
                let (a, b) = (pts[i], pts[(i + 1) % pts.len()]);
                Seg2::Line { a: v(a.0, a.1), b: v(b.0, b.1) }
            })
            .collect(),
    };
    let cutter = Cutter { radius: r, centre_cutting: None, corner: 0.0 };
    let plan = adaptive::plan(&K, &[region(outline, vec![])], cutter, 0.0, ae, None, Stop::NEVER).unwrap();
    let piece = &plan.pieces[0];
    assert!(piece.unreached.is_none() && !piece.ring.is_empty());
    let circles: Vec<(Vec2, f64)> = piece
        .fronts
        .iter()
        .filter_map(|f| match f.chains.as_slice() {
            [c] if c.closed => match c.segs.first() {
                Some(Seg2::Arc { center, radius, .. }) if center.y > 41.0 => Some((*center, *radius)),
                _ => None,
            },
            _ => None,
        })
        .collect();
    assert!(circles.len() >= 10, "{} circles in the slot", circles.len());
    for w in circles.windows(2) {
        let step = w[1].0.y - w[0].0.y;
        assert!((w[1].0.x - 50.0).abs() < 1e-6 && step > 0.0 && step <= ae + 1e-9, "{w:?}");
        assert!(w[1].1 <= 1.5 + 1e-9, "inside the walls: {w:?}");
    }
    // The slot's circles come after every other front.
    let first = piece.fronts.iter().position(|f| {
        f.chains.len() == 1 && f.chains[0].closed && matches!(f.chains[0].segs.first(), Some(Seg2::Arc { center, .. }) if center.y > 41.0)
    });
    assert!(first.is_some_and(|i| piece.fronts[i..].iter().all(|f| f.chains.iter().all(|c| c.closed))));
}

/// A slot open at both ends is cut in passes from both walls that meet in the middle, one side
/// ahead of the other, so the tool also meets stock the other side has not taken yet. The feed
/// was set as if it were gone: .667 in bitten at full feed for a .15 in load (George's Preview,
/// 2026-12-23). The stock is followed here in small squares, so the check owes nothing to the
/// strategy's own measure.
#[test]
fn passes_meeting_in_an_open_slot_are_slowed_for_the_stock_the_other_side_left() {
    let (r, ae, w, l) = (9.525, 3.81, 101.6, 152.4);
    let out = 3.5 * r;
    let end = 0.6 * w;
    let floor = Loop2 {
        segs: vec![
            Seg2::Line { a: v(-out, 0.0), b: v(l + out, 0.0) },
            Seg2::Line { a: v(l + out, 0.0), b: v(l + out, end) },
            Seg2::Line { a: v(l + out, end), b: v(-out, w) },
            Seg2::Line { a: v(-out, w), b: v(-out, 0.0) },
        ],
    };
    let centres = offset_regions(&K, &[region(floor, vec![])], -(r + 0.254)).unwrap();
    let edge = r + 0.01;
    let air = [region(rect(-200.0, -200.0, -edge, 200.0), vec![]), region(rect(l + edge, -200.0, l + 200.0, 200.0), vec![])];
    let stock = [region(rect(0.0, -25.0, l, w + 25.0), vec![])];
    let entry = adaptive::Entry { from: 0.0, ramp_angle: None, helix_diameter: None, retract_height: 2.5, clearance_height: 15.0, radial_stock: 0.0 };
    let (moves, _) = adaptive::clear_level_air(
        &K,
        adaptive::Area::ToolCentre(&centres),
        Some(&stock),
        Cutter { radius: r, centre_cutting: None, corner: 0.0 },
        -6.35,
        ae,
        &feeds(),
        &entry,
        adaptive::FrontStyle::default(),
        Stop::NEVER,
        &|_| {},
        None,
        Some(&air),
    )
    .unwrap();

    let px = 0.25;
    let (nx, ny) = ((l / px) as usize, ((w + 50.0) / px) as usize);
    let mut left = vec![true; nx * ny];
    // What the tool takes at `at`, mm2.
    let mut take = |at: Vec2| {
        let span = |c: f64, n: usize| (((c - r) / px).floor().max(0.0) as usize)..(((c + r) / px).ceil().clamp(0.0, n as f64) as usize);
        let mut squares = 0;
        for j in span(at.y + 25.0, ny) {
            for i in span(at.x, nx) {
                let square = v((i as f64 + 0.5) * px, (j as f64 + 0.5) * px - 25.0);
                if left[j * nx + i] && square.dist(at) <= r {
                    left[j * nx + i] = false;
                    squares += 1;
                }
            }
        }
        squares as f64 * px * px
    };
    let full = feeds().cutting;
    let (mut from, mut widest) = ([0.0; 3], 0.0_f64);
    for m in &moves {
        if m.to[2] < -6.0 {
            let count = (move_length(from, m) / 0.8).ceil().max(1.0) as usize;
            let step = move_length(from, m) / count as f64;
            for k in 1..=count {
                let f = k as f64 / count as f64;
                let at = match m.kind {
                    MoveKind::Arc { center, ccw, .. } => {
                        let c = v(center[0], center[1]);
                        let (a, b) = (v(from[0], from[1]) - c, v(m.to[0], m.to[1]) - c);
                        let turn = (b.y.atan2(b.x) - a.y.atan2(a.x)).rem_euclid(TAU);
                        let turn = if ccw { turn } else { turn - TAU };
                        let (sin, cos) = (a.y.atan2(a.x) + f * turn).sin_cos();
                        c + v(cos, sin) * a.length()
                    }
                    _ => v(from[0] + (m.to[0] - from[0]) * f, from[1] + (m.to[1] - from[1]) * f),
                };
                let bite = take(at) / step.max(px);
                if m.feed > 0.97 * full {
                    widest = widest.max(bite);
                }
            }
        }
        from = m.to;
    }
    // The first touch of the stock's end faces is up to twice the load, for half a millimetre.
    assert!(widest < 2.5 * ae, "{widest:.2} mm bitten at the full feed for a load of {ae} mm");
}

/// A level entered from the air beside the stock round a square boss, in blended passes: no
/// pass takes more than the asked load (the corners of the stock and of the boss included), the
/// tool stays down but for a few lifts, and every cut stays on the tool-centre floor (Ben on the
/// blend plan: a square pocket's corners).
#[test]
fn an_open_face_at_a_fine_load_is_cut_all_the_way_in() {
    // A comparison part beside Fusion: a plate's face open all round (made-up sizes), a 3/8 end
    // mill at a .015 in load, from outside the stock. The rounder fronts stalled two thirds of the
    // way in and the middle was left uncut (named unreached); they now go on in plain fronts.
    let inch = 25.4;
    let r = 0.1875 * inch;
    let ae = 0.015 * inch;
    let (w, h, gap) = (3.3 * inch, 2.3 * inch, 0.25 * inch);
    let feeds =
        Feeds { spindle_rpm: 2546.0, cutting: 1901.6, plunge: 1901.6, ramp: 1901.6, coolant: Coolant::Flood, feed_plane: None, light_cuts: 1.5, both_ways: false, link: None };
    let floor = vec![region(rect(-r - gap, -r - gap, w + r + gap, h + r + gap), vec![])];
    let tc = offset_regions(&K, &floor, -r).unwrap();
    let air = vec![region(rect(-gap, -gap, w + gap, h + gap), vec![rect(-r - 0.01, -r - 0.01, w + r + 0.01, h + r + 0.01)])];
    let air = offset_regions(&K, &air, -0.001).unwrap();
    let material = vec![region(rect(0.0, 0.0, w, h), vec![])];
    let entry = adaptive::Entry { from: 0.0, ramp_angle: None, helix_diameter: None, retract_height: 5.0, clearance_height: 15.0, radial_stock: 0.0 };
    let (moves, _) = adaptive::clear_level_air(
        &K,
        adaptive::Area::ToolCentre(&tc),
        Some(&material),
        Cutter { radius: r, centre_cutting: None, corner: 0.0 },
        -0.75,
        ae,
        &feeds,
        &entry,
        adaptive::FrontStyle::default(),
        Stop::NEVER,
        &|_| {},
        None,
        Some(&air),
    )
    .unwrap();
    let cuts = cut_points_at(&moves, -0.75, 0.25);
    let mut left = Vec::new();
    for i in 0..=(w as usize) {
        for j in 0..=(h as usize) {
            let q = v(i as f64, j as f64);
            if !cuts.iter().any(|c| c.dist(q) <= r + 0.05) {
                left.push(q);
            }
        }
    }
    assert!(left.is_empty(), "{} points of the face left uncut, e.g. {:?}", left.len(), left.first());
}

/// Two sides of a face closing in on its middle, each farther than the tool's radius: the middle
/// is cut too, not left as a rib with no pass over it (George's step part, 2026-12-24: a 2 in face
/// mill at a 1.5 in load left one the length of the part).
#[test]
fn a_face_at_a_load_past_the_radius_leaves_no_rib_down_its_middle() {
    let (r, w) = (5.0, 80.0);
    for load in [1.2, 1.5, 1.6] {
        for h in [12.0, 14.0, 17.0, 20.0, 24.0, 30.0] {
            let tc = vec![region(rect(-2.0 * r, -2.0 * r, w + 2.0 * r, h + 2.0 * r), vec![])];
            let air = vec![region(rect(-2.0 * r, -2.0 * r, w + 2.0 * r, h + 2.0 * r), vec![rect(-r - 0.01, -r - 0.01, w + r + 0.01, h + r + 0.01)])];
            let entry =
                adaptive::Entry { from: 0.0, ramp_angle: None, helix_diameter: None, retract_height: 5.0, clearance_height: 15.0, radial_stock: 0.0 };
            let (moves, found) = adaptive::clear_level_air(
                &K,
                adaptive::Area::ToolCentre(&tc),
                Some(&[region(rect(0.0, 0.0, w, h), vec![])]),
                Cutter { radius: r, centre_cutting: None, corner: 0.0 },
                -1.0,
                load * r,
                &feeds(),
                &entry,
                adaptive::FrontStyle::Sharp,
                Stop::NEVER,
                &|_| {},
                None,
                Some(&air),
            )
            .unwrap();
            let cuts = cut_points_at(&moves, -1.0, 0.25);
            let left: Vec<Vec2> = (0..=w as usize)
                .flat_map(|i| (0..=(2.0 * h) as usize).map(move |j| v(i as f64, j as f64 / 2.0)))
                .filter(|q| !cuts.iter().any(|c| c.dist(*q) <= r + 0.05))
                .collect();
            assert!(left.is_empty(), "{h} wide at {load} of the radius: {} spots left, e.g. {:?}; {found:?}", left.len(), left[0]);
        }
    }
}

/// Both ways (George, 2026-12-23: "sometimes i will run them both ways"): the open passes of a step
/// are cut climb and conventional in turn, so the tool goes back less; the same passes are cut, a
/// pass along the wall still climbs, and a pass cut back is left and entered on its own cut floor.
#[test]
fn adaptive_both_ways_goes_back_less_and_still_climbs_along_the_wall() {
    let (r, ae, w) = (5.0, 1.5, 100.0);
    // A wall along y = 0, the stock 30 out from it, open on the other three sides.
    let tc = vec![region(rect(-3.0 * r, r, w + 3.0 * r, 30.0 + 1.5 * r), vec![])];
    let beside = [region(rect(-3.0 * r - 1.0, 0.0, w + 3.0 * r + 1.0, 30.0 + r + 0.01), vec![])];
    let air = K.region_boolean(&tc, &beside, solidcraft_kernel_api::BoolOp::Cut, 1e-6).unwrap();
    let material = vec![region(rect(-3.0 * r, 0.0, w + 3.0 * r, 30.0), vec![])];
    let entry = adaptive::Entry { from: 0.0, ramp_angle: None, helix_diameter: None, retract_height: 5.0, clearance_height: 15.0, radial_stock: 0.0 };
    let cut = |both_ways: bool| {
        adaptive::clear_level_air(
            &K,
            adaptive::Area::ToolCentre(&tc),
            Some(&material),
            Cutter { radius: r, centre_cutting: None, corner: 0.0 },
            -2.0,
            ae,
            &Feeds { both_ways, ..feeds() },
            &entry,
            adaptive::FrontStyle::default(),
            Stop::NEVER,
            &|_| {},
            None,
            Some(&air),
        )
        .unwrap()
        .0
    };
    let of = |moves: &[Move], role: solidcraft_cam_model::MoveRole| -> Vec<(Vec2, Vec2)> {
        moves
            .windows(2)
            .filter(|m| m[1].role == role && m[1].kind != MoveKind::Rapid && (m[0].to[2] - m[1].to[2]).abs() < 1e-9)
            .map(|m| (v(m[0].to[0], m[0].to[1]), v(m[1].to[0], m[1].to[1])))
            .collect()
    };
    let long = |m: &[(Vec2, Vec2)]| m.iter().map(|(a, b)| a.dist(*b)).sum::<f64>();
    let (climb, both) = (cut(false), cut(true));
    let (one, two) = (of(&climb, solidcraft_cam_model::MoveRole::Cut), of(&both, solidcraft_cam_model::MoveRole::Cut));
    assert!((long(&one) - long(&two)).abs() < 0.02 * long(&one), "{} cut one way, {} both ways", long(&one), long(&two));
    let (one_back, two_back) = (long(&of(&climb, solidcraft_cam_model::MoveRole::Link)), long(&of(&both, solidcraft_cam_model::MoveRole::Link)));
    assert!(two_back < 0.25 * one_back, "{one_back} of links one way, {two_back} both ways");
    // Along the wall the stock kept is on the right: +X here.
    let wall: Vec<_> = two.iter().filter(|(a, b)| (a.y - r).abs() < 1e-6 && (b.y - r).abs() < 1e-6 && a.dist(*b) > ae).collect();
    assert!(!wall.is_empty() && wall.iter().all(|(a, b)| b.x > a.x), "{wall:?}");
    let right = |(a, b): &(Vec2, Vec2)| a.x < b.x;
    let along = |m: &&(Vec2, Vec2)| (m.0.y - m.1.y).abs() < 1e-6 && m.0.dist(m.1) > 0.5 * w;
    let rows: Vec<bool> = two.iter().filter(along).map(right).collect();
    let (to, back) = (rows.iter().filter(|m| **m).count(), rows.iter().filter(|m| !**m).count());
    assert!(to + 1 >= back && back * 3 > to, "{to} passes one way, {back} back");
    // Every arc out of a pass or into one lies on the side it has cut: up here, away from the wall.
    for role in [solidcraft_cam_model::MoveRole::LeadOut, solidcraft_cam_model::MoveRole::LeadIn] {
        for w in both.windows(2).filter(|m| m[1].role == role && m[1].kind != MoveKind::Rapid) {
            let pass = two.iter().map(|(a, b)| a.y.min(b.y)).filter(|y| (y - w[0].to[1].min(w[1].to[1])).abs() < 0.5 * ae).fold(f64::INFINITY, f64::min);
            assert!(w[0].to[1].min(w[1].to[1]) >= pass - 1e-6, "{role:?} {:?} {:?} under its pass at {pass}", w[0].to, w[1].to);
        }
    }
}

/// An Adaptive's links run at three times the cutting feed until a feed is typed, a typed one is
/// used as typed (slower than the cut too), and the path is the same whichever it is.
#[test]
fn the_feed_when_not_cutting_is_worked_out_or_typed() {
    let geo = Geometry { regions: vec![region(rect(10.0, 5.0, 90.0, 45.0), vec![])], ..Default::default() };
    let s = Strategy::Adaptive2d {
        faces: vec![],
        passes: passes(0.0, -6.0, 6.0, 2.0),
        optimal_load: 2.0,
        from_outside: false,
        heavy_bite: Default::default(),
        rest: false,
        new_passes: false,
        corner_to_leave: None,
    };
    let made = |free: Option<f64>| {
        let tp = generate(&K, &setup(), &Operation { free_feed: free, ..op(s.clone()) }, &tool(), &geo).unwrap();
        let to: Vec<[f64; 3]> = tp.moves.iter().map(|m| m.to).collect();
        let links: Vec<f64> = tp.moves.iter().filter(|m| m.role == solidcraft_cam_model::MoveRole::Link && m.kind != MoveKind::Rapid).map(|m| m.feed).collect();
        (to, links)
    };
    let (path, links) = made(None);
    assert!(links.contains(&3000.0), "{links:?}");
    for typed in [9000.0, 600.0] {
        let (same, links) = made(Some(typed));
        assert!(links.contains(&typed) && !links.contains(&3000.0), "{typed}: {links:?}");
        assert_eq!(same.len(), path.len(), "{typed}");
        assert!(same.iter().zip(&path).all(|(a, b)| a == b), "{typed}: another path");
    }
    assert!(Feeds::of(&Operation { free_feed: Some(0.0), ..op(s.clone()) }, &tool()).is_err());
}

/// A typed feed a little over the cut's is the one run where a pass touches nothing: not a light
/// cut's, which would be faster than typed. Up a slot, the back of each loop touches nothing.
#[test]
fn a_typed_feed_near_the_cut_s_is_used_where_nothing_is_cut() {
    let geo = Geometry { regions: vec![region(rect(0.0, 0.0, 80.0, 16.0), vec![])], ..Default::default() };
    let s = Strategy::Adaptive2d {
        faces: vec![],
        passes: passes(0.0, -6.0, 6.0, 1.0),
        optimal_load: 1.0,
        from_outside: false,
        heavy_bite: Default::default(),
        rest: false,
        new_passes: false,
        corner_to_leave: None,
    };
    // How far the passes, not their links, run at the feed typed.
    let at_it = |typed: f64| {
        let op = Operation { free_feed: Some(typed), speed_up_light_cuts: true, ..op(s.clone()) };
        let moves = generate(&K, &setup(), &op, &tool(), &geo).unwrap().moves;
        let passes = moves.windows(2).filter(|m| m[1].role != solidcraft_cam_model::MoveRole::Link && m[1].kind != MoveKind::Rapid);
        let far = |m: &[Move]| v(m[0].to[0], m[0].to[1]).dist(v(m[1].to[0], m[1].to[1]));
        passes.filter(|m| (m[1].feed - typed).abs() < 1e-9).map(far).sum::<f64>()
    };
    let fast = at_it(3010.0);
    assert!(fast > 20.0, "{fast} mm of the passes touch nothing");
    let near = at_it(1230.0);
    assert!((near - fast).abs() < 0.01 * fast, "{near} mm at the typed feed, {fast} touch nothing");
}

/// Cut both ways, a pass turned round starts a step inside standing stock: the tool only gets there
/// down, on an arc, never straight down on that stock nor by a step into it wider than its cut.
/// A guard: the fault was only seen by reading, and the code before this rule passes it too.
#[test]
fn adaptive_both_ways_never_lands_nor_steps_sideways_into_stock() {
    let (r, ae) = (5.0, 1.5);
    // A channel closed at the left and along both sides, open at the right.
    for (w, h) in [(60.0, 24.0), (80.0, 40.0), (30.0, 60.0)] {
        let tc = vec![region(rect(r, r, w + 3.0 * r, h - r), vec![])];
        let air = [region(rect(w + r + 0.01, r, w + 3.0 * r, h - r), vec![])];
        let material = vec![region(rect(0.0, 0.0, w, h), vec![])];
        let entry = adaptive::Entry { from: 0.0, ramp_angle: None, helix_diameter: None, retract_height: 5.0, clearance_height: 15.0, radial_stock: 0.0 };
        let cut = |both_ways: bool| {
            adaptive::clear_level_air(
                &K,
                adaptive::Area::ToolCentre(&tc),
                Some(&material),
                Cutter { radius: r, centre_cutting: None, corner: 0.0 },
                -2.0,
                ae,
                &Feeds { both_ways, ..feeds() },
                &entry,
                adaptive::FrontStyle::default(),
                Stop::NEVER,
                &|_| {},
                None,
                Some(&air),
            )
            .unwrap()
            .0
        };
        // The stock as cells: what a move takes that no move before it took.
        const CELL: f64 = 0.25;
        let bites = |moves: &[Move]| {
            let mut left = std::collections::HashSet::new();
            for i in 0..(w / CELL) as i64 {
                for j in 0..(h / CELL) as i64 {
                    left.insert((i, j));
                }
            }
            let reach = (r / CELL) as i64 + 1;
            let mut take = |p: Vec2| -> usize {
                let (i, j) = ((p.x / CELL) as i64, (p.y / CELL) as i64);
                let mut n = 0;
                for a in i - reach..=i + reach {
                    for b in j - reach..=j + reach {
                        let at = v((a as f64 + 0.5) * CELL, (b as f64 + 0.5) * CELL);
                        n += usize::from(at.dist(p) < r - 0.05 && left.remove(&(a, b)));
                    }
                }
                n
            };
            let (mut plunged, mut linked) = (0.0f64, 0.0f64);
            for m in moves.windows(2) {
                let (a, b) = (v(m[0].to[0], m[0].to[1]), v(m[1].to[0], m[1].to[1]));
                if m[1].to[2] > -2.0 + 1e-9 {
                    continue;
                }
                if a.dist(b) < 1e-9 {
                    plunged = plunged.max(take(b) as f64 * CELL * CELL);
                    continue;
                }
                let n = (a.dist(b) / 0.5).ceil() as usize;
                for k in 1..=n {
                    let took = take(a + (b - a) * (k as f64 / n as f64)) as f64 * CELL * CELL / (a.dist(b) / n as f64);
                    if m[1].role == solidcraft_cam_model::MoveRole::Link && a.dist(b) > 0.5 {
                        linked = linked.max(took);
                    }
                }
            }
            (plunged, linked)
        };
        let ((p1, l1), (p2, l2)) = (bites(&cut(false)), bites(&cut(true)));
        // A landing takes no more than the cells' own error, a link no more width than a pass does.
        assert!(p2 <= p1.max(1.0), "{w} x {h}: {p2} mm2 under a landing, {p1} one way");
        assert!(l2 <= l1.max(ae), "{w} x {h}: a link {l2} wide, {l1} one way");
    }
}

/// At a load over the tool's radius the last pass along a wall leaves the tool some of its width:
/// the thin wall it would leave goes with it only up to half of what the load leaves of the tool
/// (George's 1.5 in on a 2 in tool, 2026-12-23: it took up to 2.25). A wall thicker than that gets a
/// pass of its own: come down beside, not on it, and none of it left standing.
#[test]
fn adaptive_last_pass_at_a_heavy_load_is_never_as_wide_as_the_tool() {
    let (r, ae, w) = (5.0, 7.5, 100.0);
    // What the strip along the wall is over the load: past the cap (1.25), up to half the load.
    for over in [1.5, 2.0, 3.0] {
        let h = ae + over;
        let tc = vec![region(rect(-3.0 * r, r, w + 3.0 * r, h + 3.0 * r), vec![])];
        let beside = [region(rect(-r - 0.01, 0.0, w + r + 0.01, h + r + 0.01), vec![])];
        let air = K.region_boolean(&tc, &beside, solidcraft_kernel_api::BoolOp::Cut, 1e-6).unwrap();
        let material = vec![region(rect(0.0, 0.0, w, h), vec![])];
        let entry = adaptive::Entry { from: 0.0, ramp_angle: None, helix_diameter: None, retract_height: 5.0, clearance_height: 15.0, radial_stock: 0.0 };
        let moves = adaptive::clear_level_air(
            &K,
            adaptive::Area::ToolCentre(&tc),
            Some(&material),
            Cutter { radius: r, centre_cutting: None, corner: 0.0 },
            -2.0,
            ae,
            &feeds(),
            &entry,
            adaptive::FrontStyle::default(),
            Stop::NEVER,
            &|_| {},
            None,
            Some(&air),
        )
        .unwrap()
        .0;
        // The stock as cells, and what each step takes that none before it took.
        const CELL: f64 = 0.25;
        let mut left: std::collections::HashSet<(i64, i64)> =
            (0..(w / CELL) as i64).flat_map(|i| (0..(h / CELL) as i64).map(move |j| (i, j))).collect();
        let reach = (r / CELL) as i64 + 1;
        let mut widest = 0.0f64;
        for m in moves.windows(2).filter(|m| m[1].to[2] <= -2.0 + 1e-9) {
            let (a, b) = (v(m[0].to[0], m[0].to[1]), v(m[1].to[0], m[1].to[1]));
            let n = (a.dist(b) / 0.5).ceil().max(1.0) as usize;
            for k in 1..=n {
                let p = a + (b - a) * (k as f64 / n as f64);
                let (i, j) = ((p.x / CELL) as i64, (p.y / CELL) as i64);
                let mut took = 0;
                for (i, j) in (i - reach..=i + reach).flat_map(|i| (j - reach..=j + reach).map(move |j| (i, j))) {
                    let at = v((i as f64 + 0.5) * CELL, (j as f64 + 0.5) * CELL);
                    took += usize::from(at.dist(p) < r && left.remove(&(i, j)));
                }
                let took = took as f64 * CELL * CELL;
                if a.dist(b) < 1e-9 {
                    assert!(took < 0.5, "{over}: {took} mm2 under a landing at {b:?}");
                } else if p.x > 2.0 * r && p.x < w - 2.0 * r {
                    widest = widest.max(took / (a.dist(b) / n as f64));
                }
            }
        }
        assert!(left.is_empty(), "{over}: {} cells left standing", left.len());
        assert!(widest < ae + (2.0 * r - ae) / 2.0 + 0.1, "{over}: a pass {widest} wide");
    }
}

/// Levels with the same area, stock and air share the passes worked out for the first of them, and
/// each still gives the moves and notes it gives on its own, at its own height; another area gets
/// its own passes.
#[test]
fn adaptive_levels_that_share_their_passes_cut_as_each_does_alone() {
    let r = 5.0;
    let entry =
        |from: f64| adaptive::Entry { from, ramp_angle: None, helix_diameter: None, retract_height: 5.0, clearance_height: 15.0, radial_stock: 0.0 };
    let block = |w: f64| {
        let tc = vec![region(rect(-3.0 * r, r, w + 3.0 * r, 40.0 + 1.5 * r), vec![])];
        let beside = [region(rect(-r - 0.01, 0.0, w + r + 0.01, 40.0 + r + 0.01), vec![])];
        let air = K.region_boolean(&tc, &beside, solidcraft_kernel_api::BoolOp::Cut, 1e-6).unwrap();
        (tc, vec![region(rect(0.0, 0.0, w, 40.0), vec![])], air)
    };
    let kept = adaptive::Kept::default();
    let cut = |w: f64, from: f64, z: f64, kept: &adaptive::Kept| {
        let (tc, material, air) = block(w);
        let area = adaptive::Area::ToolCentre(&tc);
        let cutter = Cutter { radius: r, centre_cutting: None, corner: 0.0 };
        let style = adaptive::FrontStyle::default();
        adaptive::clear_level_kept(
            &K,
            area,
            Some(&material),
            cutter,
            z,
            3.0,
            &feeds(),
            &entry(from),
            style,
            Stop::NEVER,
            &|_| {},
            None,
            Some(&air),
            kept,
        )
        .unwrap()
    };
    for (w, from, z) in [(60.0, 0.0, -2.0), (60.0, -2.0, -4.0), (45.0, -4.0, -6.0), (60.0, -6.0, -8.0)] {
        let alone = cut(w, from, z, &adaptive::Kept::default());
        let shared = cut(w, from, z, &kept);
        assert_eq!(shared, alone, "{w} wide at {z}");
        assert!(shared.moves.iter().filter(|m| m.kind != MoveKind::Rapid).any(|m| m.to[2] == z) && !shared.moves.iter().any(|m| m.to[2] < z));
    }
}

/// A hole roughed from one drilled a little smaller, with a 10 mm end mill at 2 degrees. The passes
/// leave a crumb a few thousandths long in a corner, a hair off the floor beside it, and the straight
/// way there clips the wall's corner by less than that. It was ramped into from the top, to and fro
/// over the crumb, for nearly all of the level's time.
#[test]
fn a_crumb_beside_cut_floor_is_stepped_into_not_ramped_down_to() {
    let v = Vec2::new;
    let arc = |center: Vec2, radius: f64, start: f64, sweep: f64| Seg2::Arc { center, radius, start, sweep };
    let line = |a: Vec2, b: Vec2| Seg2::Line { a, b };
    let piece = Region2 {
        outer: Loop2 {
            segs: vec![
                line(v(26.8649, 11.0516), v(26.9665, 11.0516)),
                arc(v(29.430779, 11.313268), 2.4781328256289235, -3.0358046917286563, 2.8051791098756054),
                line(v(31.8433, 10.7468), v(31.6401, 12.3724)),
                arc(v(29.1763, 11.0008), 2.819857620518867, 0.5079733948078051, 0.7610127542247958),
                line(v(30.0145, 13.6932), v(28.3889, 13.49)),
                arc(v(29.775014, 10.928229), 2.912728216862341, 2.066762667634472, 1.0324613412235015),
            ],
        },
        holes: vec![],
    };
    let (middle, z, r) = (v(29.4376, 11.2875), -16.0, 5.0);
    let material = vec![region(rect(5.0, -4.0, 71.0, 45.0), vec![circle(middle, 6.6)])];
    let air = vec![region(circle(middle, 1.588), vec![])];
    let entry = adaptive::Entry {
        from: 0.0,
        ramp_angle: Some(2f64.to_radians()),
        helix_diameter: None,
        retract_height: 5.0,
        clearance_height: 15.0,
        radial_stock: 0.0,
    };
    let (moves, _) = adaptive::clear_level_air(
        &K,
        adaptive::Area::ToolCentre(std::slice::from_ref(&piece)),
        Some(&material),
        Cutter { radius: r, centre_cutting: None, corner: 0.0 },
        z,
        0.889,
        &feeds(),
        &entry,
        adaptive::FrontStyle::Sharp,
        Stop::NEVER,
        &|_| {},
        None,
        Some(&air),
    )
    .unwrap();
    // No pass is ramped into, and each way down ends in the air or on floor the tool crossed at
    // this depth before.
    assert!(moves.iter().all(|m| m.role != solidcraft_cam_model::MoveRole::Ramp), "ramped in");
    let mut been: Vec<Vec2> = Vec::new();
    let mut crumb = f64::INFINITY;
    for w in moves.windows(2) {
        let to = v(w[1].to[0], w[1].to[1]);
        if w[1].to[2] == z && w[0].to[2] > z {
            let cut_before = been.iter().any(|p| p.dist(to) < 0.1);
            assert!(cut_before || to.dist(middle) <= 1.588 + 1e-6, "down into stock at {to:?}");
        }
        been.extend(cut_points_at(w, z, 0.05));
        if w[1].to[2] == z {
            crumb = crumb.min(to.dist(v(26.8914, 11.1544)));
        }
    }
    assert!(crumb < 0.05, "the crumb is left: {crumb}");
}

/// Verify Vera (2026-12-22, links at link feed): a link (round an island along its wall, or
/// straight) runs only where the tool has already cut, so feeding it faster never takes a bite.
/// A boss near one end of the stock: the fronts reach it and round it while the far end is still
/// uncut. At every link, the tool's whole disc on the stock is within the tool of where it has
/// already been at that depth.
#[test]
fn adaptive_links_run_only_over_floor_already_cut() {
    let r = 3.0;
    let ae = 1.2;
    let z = -2.0;
    let feeds =
        Feeds { spindle_rpm: 8000.0, cutting: 1000.0, plunge: 300.0, ramp: 500.0, coolant: Coolant::Flood, feed_plane: None, light_cuts: 1.5, both_ways: false, link: None };
    let stock = rect(0.0, 0.0, 100.0, 60.0);
    let boss = rect(15.0, 20.0, 30.0, 40.0);
    let floor = vec![region(rect(-r - 4.0, -r - 4.0, 100.0 + r + 4.0, 60.0 + r + 4.0), vec![boss.clone()])];
    let tc = offset_regions(&K, &floor, -r).unwrap();
    let air = vec![region(rect(-4.0, -4.0, 104.0, 64.0), vec![rect(-r - 0.01, -r - 0.01, 100.0 + r + 0.01, 60.0 + r + 0.01)])];
    let air = offset_regions(&K, &air, -0.001).unwrap();
    let material = vec![region(stock, vec![boss])];
    let entry = adaptive::Entry { from: 0.0, ramp_angle: None, helix_diameter: None, retract_height: 5.0, clearance_height: 15.0, radial_stock: 0.0 };
    let (moves, _) = adaptive::clear_level_air(
        &K,
        adaptive::Area::ToolCentre(&tc),
        Some(&material),
        Cutter { radius: r, centre_cutting: None, corner: 0.0 },
        z,
        ae,
        &feeds,
        &entry,
        adaptive::FrontStyle::default(),
        Stop::NEVER,
        &|_| {},
        None,
        Some(&air),
    )
    .unwrap();
    // Where the tool has been at this depth, in cells one tool radius wide.
    let cell = |q: Vec2| ((q.x / r).floor() as i64, (q.y / r).floor() as i64);
    let mut been: std::collections::HashMap<(i64, i64), Vec<Vec2>> = std::collections::HashMap::new();
    let near = |been: &std::collections::HashMap<(i64, i64), Vec<Vec2>>, q: Vec2| {
        let (i, j) = cell(q);
        (i - 1..=i + 1).any(|a| (j - 1..=j + 1).any(|b| been.get(&(a, b)).is_some_and(|ps| ps.iter().any(|c| c.dist(q) <= r + 0.05))))
    };
    let on_stock = |q: Vec2| material.iter().any(|m| K.region_place(m, q).unwrap() == RegionPlace::Inside);
    let (mut links, mut round, mut over) = (0, 0, Vec::new());
    for (i, m) in moves.iter().enumerate() {
        let pts = cut_points_at(&moves[i.saturating_sub(1)..=i], z, 0.5);
        let pts = if i == 0 { Vec::new() } else { pts };
        // A link stepping into the next pass takes its bite at the cutting feed: only the
        // stretches at the link feed must be over cut floor.
        if m.role == solidcraft_cam_model::MoveRole::Link && m.feed > feeds.cutting && !pts.is_empty() {
            links += 1;
            round += usize::from(matches!(m.kind, MoveKind::Arc { .. }));
            for p in &pts {
                for a in -6..=6 {
                    for b in -6..=6 {
                        let q = *p + v(a as f64, b as f64) * ((r - 0.05) / 6.0);
                        if q.dist(*p) <= r - 0.05 && on_stock(q) && !near(&been, q) {
                            over.push((i, q));
                        }
                    }
                }
            }
        }
        for p in pts {
            been.entry(cell(p)).or_default().push(p);
        }
    }
    assert!(links > 10, "{links} links");
    assert!(round > 0, "no link rounds the boss");
    assert!(over.is_empty(), "{} links points over uncut stock, first {:?}", over.len(), over.first());
}

/// George's clamp (2026-12-23): a long step between two walls, open to the air at its ends, was cut
/// in passes across it, each with its way back. It is cut along its length now: circles walk up
/// its middle, then long passes run up one side and down the other. An open floor little longer
/// than it is wide keeps its fronts.
#[test]
fn a_long_corridor_is_cut_along_its_length_from_a_lane_up_its_middle() {
    let (r, ae, z) = (3.0, 1.2, -2.0);
    let feeds =
        Feeds { spindle_rpm: 8000.0, cutting: 1000.0, plunge: 300.0, ramp: 500.0, coolant: Coolant::Flood, feed_plane: None, light_cuts: 1.5, both_ways: false, link: None };
    let entry = adaptive::Entry { from: 0.0, ramp_angle: None, helix_diameter: None, retract_height: 5.0, clearance_height: 15.0, radial_stock: 0.0 };
    // The circles, the feed time, and the cutting along and across, of a floor `long` x `wide`
    // between walls, the air off both ends; or off every side of the stock, two blocks standing in
    // it with the floor between them.
    let cut = |long: f64, wide: f64, blocks: bool, ae: f64, both_ways: bool| {
        let feeds = Feeds { both_ways, ..feeds };
        let floor = if blocks {
            let block = |low: f64| rect(1.0, low, long - 1.0, low + 20.0);
            [region(rect(-10.0, -30.0, long + 10.0, wide + 30.0), vec![block(-20.0), block(wide)])]
        } else {
            [region(rect(-10.0, 0.0, long + 10.0, wide), vec![])]
        };
        let tc = offset_regions(&K, &floor, -r).unwrap();
        let edge = r + 0.01;
        let air = if blocks {
            vec![region(rect(-90.0, -90.0, long + 90.0, 90.0), vec![rect(-edge, -20.0 - edge, long + edge, wide + 20.0 + edge)])]
        } else {
            vec![region(rect(-90.0, -90.0, -edge, 90.0), vec![]), region(rect(long + edge, -90.0, long + 90.0, 90.0), vec![])]
        };
        let material = [region(rect(0.0, -20.0, long, wide + 20.0), vec![])];
        let (moves, _) = adaptive::clear_level_air(
            &K,
            adaptive::Area::ToolCentre(&tc),
            Some(&material),
            Cutter { radius: r, corner: 0.0, centre_cutting: None },
            z,
            ae,
            &feeds,
            &entry,
            adaptive::FrontStyle::default(),
            Stop::NEVER,
            &|_| {},
            None,
            Some(&air),
        )
        .unwrap();
        let cuts = level_cuts(&moves, z);
        for i in 0..=(2.0 * long) as usize {
            for j in 0..=(2.0 * (wide - 0.2)) as usize {
                // Off the walls by .1: the tool's round leaves no stock there.
                let q = v(i as f64 / 2.0, 0.1 + j as f64 / 2.0);
                assert!(cuts.iter().any(|s| s.distance_to(q) <= r + 1e-6), "{long} x {wide}: {q:?} left uncut");
            }
        }
        let up_the_middle = |m: &&Move| match m.kind {
            MoveKind::Arc { center, .. } => {
                (center[1] - wide / 2.0).abs() < 1e-6 && ((m.to[0] - center[0]).hypot(m.to[1] - center[1]) - 0.75 * r).abs() < 1e-6
            }
            _ => false,
        };
        let circles = moves.iter().filter(up_the_middle).count();
        let (mut along, mut across) = (0.0, 0.0);
        for w in moves.windows(2) {
            let d = [w[1].to[0] - w[0].to[0], w[1].to[1] - w[0].to[1]];
            if w[1].role == solidcraft_cam_model::MoveRole::Cut && w[1].kind == MoveKind::Linear {
                along += d[0].abs();
                across += d[1].abs();
            }
        }
        (circles, along, across, lifts_and_minutes(&moves, 5.0).1)
    };
    let (circles, along, across, minutes) = cut(120.0, 30.0, false, ae, false);
    // A circle every stepover up the 120. Then a side at a time has 9.75 left for the tool's centre
    // (half of 24, less the 2.25 the circles took): 8 passes 1.2 apart and one along the wall, 18
    // for both. None is longer than 126 (the tool's radius past each end), and their ends round
    // back by less than the 12 across. The walls are not run along again.
    assert!(circles as f64 >= 0.9 * 120.0 / ae, "{circles} circles up the lane");
    assert!((18.0 * (126.0 - 24.0)..=18.0 * 126.0).contains(&along) && across < 0.1 * along, "{along} along, {across} across");
    // It took 5.49 min in passes across; a fifth less at least.
    assert!(minutes < 0.8 * 5.49, "{minutes} min");
    assert_eq!(cut(50.0, 40.0, false, ae, false).0, 0, "an open floor cut from a lane");
    let (circles, along, across, _) = cut(120.0, 30.0, true, ae, false);
    assert!(circles as f64 >= 0.9 * 120.0 / ae, "{circles} circles up the lane between blocks");
    assert!(across < 0.3 * along, "{along} along, {across} across");
    // Cut both ways its passes across have no way back to save, and past the tool's radius the
    // circles would load the tool past the load asked for: fronts for both.
    assert_eq!(cut(120.0, 30.0, false, ae, true).0, 0, "a lane for passes cut both ways");
    assert_eq!(cut(120.0, 30.0, false, 1.5 * r, false).0, 0, "a lane at a load past the radius");
}

/// Runs each job on its own thread, as the engine does on the kernel's.
fn on_own_threads(n: usize, job: &(dyn Fn(usize) + Sync)) {
    std::thread::scope(|s| {
        for i in 0..n {
            s.spawn(move || job(i));
        }
    });
}

/// `moves` at the depth `z` swept in order over the stock 0 to 100 along and `low` to `high` across, in
/// cells: no fast link, rapid or straight way down to that depth meets stock. Gives the cells of
/// `floor` left standing that a tool of radius `r`, its centre on `tc`, reaches.
#[allow(clippy::too_many_arguments)]
fn left_over_stock(name: &str, moves: &[Move], z: f64, r: f64, cutting: f64, (low, high): (f64, f64), floor: &Region2, tc: &[Region2]) -> Vec<Vec2> {
    // The stock in cells .5 across, by their middles.
    let (nx, ny) = (200usize, (2.0 * (high - low)) as usize);
    let mid = |i: usize, j: usize| v(0.25 + 0.5 * i as f64, low + 0.25 + 0.5 * j as f64);
    let mut stands = vec![true; nx * ny];
    let take = |stands: &mut Vec<bool>, p: Vec2, size: f64, cut: bool| {
        let mut met = 0;
        let span = |a: f64, n: usize| (((a - size) * 2.0).floor().max(0.0) as usize, (((a + size) * 2.0).ceil().max(0.0) as usize).min(n));
        let ((i0, i1), (j0, j1)) = (span(p.x, nx), span(p.y - low, ny));
        for i in i0..i1 {
            for j in j0..j1 {
                if stands[i * ny + j] && mid(i, j).dist(p) <= size {
                    met += 1;
                    stands[i * ny + j] = !cut;
                }
            }
        }
        met
    };
    for w in moves.windows(2) {
        let (from, m) = (w[0].to, &w[1]);
        let down = m.to[2] <= z + 1e-9 && from[2] > z + 1e-9 && (from[0] - m.to[0]).hypot(from[1] - m.to[1]) < 1e-9;
        let fast = m.kind == MoveKind::Rapid || (m.role != solidcraft_cam_model::MoveRole::Cut && m.feed > cutting);
        let points = if down { vec![v(m.to[0], m.to[1])] } else { cut_points_at(w, z, 0.25) };
        for p in points {
            if fast || down {
                assert_eq!(take(&mut stands, p, r - 0.3, false), 0, "{name}: {m:?} from {from:?} meets stock at {p:?}");
            }
            take(&mut stands, p, r + 1e-6, true);
        }
    }
    // The tool reaches a cell where its centre, off the walls, comes within its radius.
    let reached = |q: Vec2| {
        (0..36).any(|k| {
            (0..=6).any(|d| {
                let p = q + Vec2::from_angle(f64::from(k) * 10f64.to_radians()) * (f64::from(d) * (r - 0.1) / 6.0);
                tc.iter().any(|t| K.region_place(t, p).unwrap() == RegionPlace::Inside)
            })
        })
    };
    (0..nx)
        .flat_map(|i| (0..ny).map(move |j| (i, j)))
        .filter(|&(i, j)| stands[i * ny + j])
        .map(|(i, j)| mid(i, j))
        .filter(|&q| K.region_place(floor, q).unwrap() == RegionPlace::Inside && reached(q))
        .collect()
}

/// Verify Vera (2026-12-23): corridors that bend, end at a wall, stand side by side in the stock
/// round the part, or are met by the air at one small spot. Swept in order over a grid of the
/// stock: no fast link, rapid or straight way down meets stock, all the floor the tool reaches is
/// cut, and the moves are the same on one thread and on several.
#[test]
fn corridors_of_every_shape_are_cut_clean_and_never_entered_over_stock() {
    let (r, ae, z) = (3.0, 1.2, -2.0);
    let feeds =
        Feeds { spindle_rpm: 8000.0, cutting: 1000.0, plunge: 300.0, ramp: 500.0, coolant: Coolant::Flood, feed_plane: None, light_cuts: 1.5, both_ways: false, link: None };
    let ramp_angle = Some(3f64.to_radians());
    let entry = adaptive::Entry { from: 0.0, ramp_angle, helix_diameter: None, retract_height: 5.0, clearance_height: 15.0, radial_stock: 0.0 };
    let edge = r + 0.01;
    let poly = |p: &[(f64, f64)]| Loop2 {
        segs: (0..p.len()).map(|i| Seg2::Line { a: v(p[i].0, p[i].1), b: v(p[(i + 1) % p.len()].0, p[(i + 1) % p.len()].1) }).collect(),
    };
    let round = |low: f64, high: f64| vec![region(rect(-60.0, -60.0, 160.0, 160.0), vec![rect(-edge, low - edge, 100.0 + edge, high + edge)])];
    let ends = vec![region(rect(-60.0, -60.0, -edge, 160.0), vec![]), region(rect(100.0 + edge, -60.0, 160.0, 160.0), vec![])];
    let blocks = vec![rect(1.0, 0.0, 99.0, 12.0), rect(1.0, 32.0, 99.0, 44.0), rect(1.0, 68.0, 99.0, 80.0)];
    // The floor, the stock (0 to 100 along), the air for the tool's centre, and how many
    // corridors get a lane.
    let cases: Vec<(&str, Region2, (f64, f64), Vec<Region2>, usize)> = vec![
        ("bent", region(poly(&[(-9.0, 0.0), (50.0, 0.0), (109.0, 9.0), (109.0, 35.0), (50.0, 26.0), (-9.0, 26.0)]), vec![]), (-20.0, 60.0), ends, 1),
        ("blind", region(rect(-9.0, 0.0, 100.0, 26.0), vec![]), (-20.0, 60.0), vec![region(rect(-60.0, -60.0, -edge, 160.0), vec![])], 1),
        ("side by side", region(rect(-9.0, -9.0, 109.0, 89.0), blocks.clone()), (0.0, 80.0), round(0.0, 80.0), 2),
        // Air at the corridor's end too small to come down in: in by the helix, over no air.
        ("a small way in", region(rect(-7.0, 0.0, 100.0, 26.0), vec![]), (-20.0, 60.0), vec![region(rect(-3.5, 12.8, -edge, 13.2), vec![])], 0),
    ];
    for (name, floor, (low, high), air, lanes) in cases {
        let tc = offset_regions(&K, std::slice::from_ref(&floor), -r).unwrap();
        let material = [region(rect(0.0, low, 100.0, high), vec![])];
        let cut = |spread: Option<adaptive::Spread<'_>>| {
            adaptive::clear_level_air(
                &K,
                adaptive::Area::ToolCentre(&tc),
                Some(&material),
                Cutter { radius: r, corner: 0.0, centre_cutting: None },
                z,
                ae,
                &feeds,
                &entry,
                adaptive::FrontStyle::default(),
                Stop::NEVER,
                &|_| {},
                spread,
                Some(&air),
            )
            .unwrap()
        };
        let (moves, found) = cut(None);
        assert_eq!((moves.clone(), found), cut(Some(&on_own_threads)), "{name}: other moves on several threads");
        let lane_circle = |m: &&Move| match m.kind {
            MoveKind::Arc { center, .. } => ((m.to[0] - center[0]).hypot(m.to[1] - center[1]) - 0.75 * r).abs() < 1e-6,
            _ => false,
        };
        let circles = moves.iter().filter(lane_circle).count() as f64;
        assert!(if lanes == 0 { circles < 10.0 } else { circles >= 0.8 * lanes as f64 * 100.0 / ae }, "{name}: {circles} circles");
        let left = left_over_stock(name, &moves, z, r, feeds.cutting, (low, high), &floor, &tc);
        assert!(left.is_empty(), "{name}: {} cells left, first {:?}", left.len(), left.first());
    }
}

/// The same three blocks side by side, cut at two depths by one toolpath: at each, no fast link,
/// rapid or straight way down meets the stock that depth has left, and all it reaches is cut
/// (Verify Vera, 2026-12-24).
#[test]
fn corridors_side_by_side_are_cut_clean_at_two_depths() {
    let t = Tool { diameter: 6.0, shaft_diameter: 6.0, ..tool() };
    let mut s = setup();
    s.stock = Stock::Box { min: [0.0, 0.0, -20.0], max: [100.0, 80.0, 0.0], tenon: None };
    let blocks = vec![rect(1.0, 0.0, 99.0, 12.0), rect(1.0, 32.0, 99.0, 44.0), rect(1.0, 68.0, 99.0, 80.0)];
    let mut o = outside_op(passes(0.0, -4.0, 2.0, 1.2));
    if let solidcraft_cam_model::OperationKind::ThreeAxis(Strategy::Adaptive2d { optimal_load, .. }) = &mut o.kind {
        *optimal_load = 1.2;
    }
    let picked: Vec<Region2> = blocks.iter().map(|b| region(b.clone(), vec![])).collect();
    let tp = generate(&K, &s, &o, &t, &Geometry { regions: picked, ..Default::default() }).unwrap();
    let missed = |k: &FindingKind| matches!(k, FindingKind::Unreached | FindingKind::NoEntry { .. } | FindingKind::NotMade { .. });
    assert!(!tp.findings.iter().any(|f| missed(&f.kind)), "{:?}", tp.findings);
    let floor = region(rect(-9.0, -9.0, 109.0, 89.0), blocks);
    let tc = offset_regions(&K, std::slice::from_ref(&floor), -3.0).unwrap();
    let circles = tp
        .moves
        .iter()
        .filter(|m| matches!(m.kind, MoveKind::Arc { center, .. } if ((m.to[0] - center[0]).hypot(m.to[1] - center[1]) - 2.25).abs() < 1e-6))
        .count();
    assert!(circles as f64 >= 0.8 * 4.0 * 100.0 / 1.2, "two lanes a depth: {circles} circles");
    for z in [-2.0, -4.0] {
        let left = left_over_stock("two depths", &tp.moves, z, 3.0, o.cutting_feed, (0.0, 80.0), &floor, &tc);
        assert!(left.is_empty(), "{z}: {} cells left, first {:?}", left.len(), left.first());
    }
}

/// Verify Vera (2026-12-22): a rounder front that keeps stalling halves its round, and once half
/// is under one stepover goes straight to the round it falls back to; with none (no seed: 0) it
/// gets there in a few tries, not hundreds.
#[test]
fn a_stalled_rounder_front_drops_to_its_fallback_round_in_a_few_tries() {
    for (start, fallback, ae) in [(10.0, 0.0, 0.381), (10.0, 2.5, 1.2), (0.5, 0.0, 0.381)] {
        let mut round = start;
        let mut tries = 0;
        while round > fallback {
            round = adaptive::stalled_round(round, fallback, ae);
            tries += 1;
            assert!(round >= fallback && tries <= 8, "{start} {fallback} {ae}: {round} after {tries}");
        }
        assert_eq!(round, fallback);
    }
}

#[test]
fn a_blended_level_round_a_square_boss_holds_the_load_at_every_corner() {
    let r = 3.0;
    let ae = 1.2;
    let feeds =
        Feeds { spindle_rpm: 8000.0, cutting: 1000.0, plunge: 300.0, ramp: 500.0, coolant: Coolant::Flood, feed_plane: None, light_cuts: 1.5, both_ways: false, link: None };
    let stock = rect(0.0, 0.0, 100.0, 60.0);
    let boss = rect(40.0, 20.0, 60.0, 40.0);
    let floor = vec![region(rect(-r - 4.0, -r - 4.0, 100.0 + r + 4.0, 60.0 + r + 4.0), vec![boss.clone()])];
    let tc = offset_regions(&K, &floor, -r).unwrap();
    let air = vec![region(rect(-4.0, -4.0, 104.0, 64.0), vec![rect(-r - 0.01, -r - 0.01, 100.0 + r + 0.01, 60.0 + r + 0.01)])];
    let air = offset_regions(&K, &air, -0.001).unwrap();
    let material = vec![region(stock, vec![boss])];
    let entry = adaptive::Entry { from: 0.0, ramp_angle: None, helix_diameter: None, retract_height: 5.0, clearance_height: 15.0, radial_stock: 0.0 };
    let (moves, found) = adaptive::clear_level_air(
        &K,
        adaptive::Area::ToolCentre(&tc),
        Some(&material),
        Cutter { radius: r, centre_cutting: None, corner: 0.0 },
        -2.0,
        ae,
        &feeds,
        &entry,
        adaptive::FrontStyle::Blend,
        Stop::NEVER,
        &|_| {},
        None,
        Some(&air),
    )
    .unwrap();
    assert!(moves.len() > 100, "{} moves", moves.len());
    // Blended only near the part since George's card (2026-12-16): where the open stock's passes
    // stop at the band's edge the tool takes more than the load for a moment (slowed there, and
    // named), never near a slot's (half the tool round); the old growing passes took 143 degrees.
    let worst = found
        .iter()
        .filter_map(|f| match f.kind {
            FindingKind::EngagementOverLimit { angle, .. } => Some(angle),
            _ => None,
        })
        .fold(0.0, f64::max);
    assert!(worst < 110f64.to_radians(), "{found:?}");
    let lifts = moves.iter().filter(|m| m.kind == MoveKind::Rapid).count();
    assert!(lifts <= 20, "{lifts} lifts");
    for m in moves.iter().filter(|m| (m.to[2] + 2.0).abs() < 1e-9) {
        let p = v(m.to[0], m.to[1]);
        let on = tc.iter().any(|g| K.region_place(g, p).unwrap() != RegionPlace::Outside);
        assert!(on, "cut off the floor at {p:?}");
    }
}

#[test]
fn blended_passes_with_no_island_come_in_from_outside_and_open_from_the_helix_in_a_closed_pocket() {
    // George 2026-12-16: "the blended passes should be the only way it cuts". From outside the
    // stock with no island the passes blend toward a small circle at the deepest point; a closed
    // pocket entered by the helix blends from the helix's circle out to the wall. Every pass
    // climbs (M03: material on the tool's right), and the whole floor is cut.
    let r = 3.0;
    let ae = 1.2;
    let feeds =
        Feeds { spindle_rpm: 8000.0, cutting: 1000.0, plunge: 300.0, ramp: 500.0, coolant: Coolant::Flood, feed_plane: None, light_cuts: 1.5, both_ways: false, link: None };
    let entry = adaptive::Entry { from: 0.0, ramp_angle: None, helix_diameter: None, retract_height: 5.0, clearance_height: 15.0, radial_stock: 0.0 };
    // How far the floor cuts turn round the middle (50, 30): + counter-clockwise.
    let turn = |moves: &[Move]| {
        let (mut at, mut t) = ([f64::NAN; 3], 0.0);
        for m in moves {
            if !at[0].is_nan()
                && matches!(m.kind, MoveKind::Linear | MoveKind::Arc { .. })
                && (at[2] + 2.0).abs() < 1e-9
                && (m.to[2] + 2.0).abs() < 1e-9
            {
                t += (at[0] - 50.0) * (m.to[1] - 30.0) - (at[1] - 30.0) * (m.to[0] - 50.0);
            }
            if !matches!(m.kind, MoveKind::Section { .. }) {
                at = m.to;
            }
        }
        t
    };
    let uncut = |moves: &[Move], tc: &[Region2]| {
        let cuts = cut_points_at(moves, -2.0, 0.25);
        let mut left = 0;
        for i in 0..=100 {
            for j in 0..=60 {
                let q = v(i as f64, j as f64);
                if tc.iter().any(|g| K.region_place(g, q).unwrap() == RegionPlace::Inside) && !cuts.iter().any(|c| c.dist(q) <= r + 0.01) {
                    left += 1;
                }
            }
        }
        left
    };
    // From outside: the 100 x 60 stock with nothing on it.
    let stock = rect(0.0, 0.0, 100.0, 60.0);
    let floor = vec![region(rect(-r - 4.0, -r - 4.0, 100.0 + r + 4.0, 60.0 + r + 4.0), vec![])];
    let tc = offset_regions(&K, &floor, -r).unwrap();
    let air = vec![region(rect(-4.0, -4.0, 104.0, 64.0), vec![rect(-r - 0.01, -r - 0.01, 100.0 + r + 0.01, 60.0 + r + 0.01)])];
    let air = offset_regions(&K, &air, -0.001).unwrap();
    let material = vec![region(stock, vec![])];
    let cutter = Cutter { radius: r, centre_cutting: None, corner: 0.0 };
    let style = adaptive::FrontStyle::Blend;
    let (open, found) = adaptive::clear_level_air(
        &K,
        adaptive::Area::ToolCentre(&tc),
        Some(&material),
        cutter,
        -2.0,
        ae,
        &feeds,
        &entry,
        style,
        Stop::NEVER,
        &|_| {},
        None,
        Some(&air),
    )
    .unwrap();
    assert!(!found.iter().any(|f| matches!(f.kind, FindingKind::EngagementOverLimit { .. })), "{found:?}");
    assert!(turn(&open) < 0.0, "from outside the passes run clockwise round the uncut middle");
    // Blended only near the part since George's card (2026-12-16): with no part on the plate
    // there is nothing near to blend toward, so it comes in in fronts, and says nothing of it
    // (blended whole it took half as long again).
    assert!(!format!("{found:?}").contains("not blended passes"), "{found:?}");
    assert_eq!(uncut(&open, &tc), 0);
    // A closed pocket, 70 x 36 in the plate: the helix in the middle, passes out to the wall.
    let pocket = vec![region(rect(15.0, 12.0, 85.0, 48.0), vec![])];
    let plan = adaptive::plan_with(&K, &pocket, cutter, 0.0, ae, None, adaptive::FrontStyle::Blend, Stop::NEVER).unwrap();
    let piece = &plan.pieces[0];
    assert!(piece.blended && piece.fronts.len() > 5, "{} fronts", piece.fronts.len());
    let mut last = 0.0;
    for f in &piece.fronts {
        assert!(f.chains.len() == 1 && f.chains[0].closed);
        let l = Loop2 { segs: f.chains[0].segs.clone() };
        assert!(l.is_ccw() && l.contains(piece.centre) && l.signed_area() > last, "each pass round the last, counter-clockwise");
        last = l.signed_area();
    }
    let tc = offset_regions(&K, &pocket, -r).unwrap();
    let (closed, _) = adaptive::clear_level_air(
        &K,
        adaptive::Area::ToolCentre(&tc),
        Some(&material),
        cutter,
        -2.0,
        ae,
        &feeds,
        &entry,
        style,
        Stop::NEVER,
        &|_| {},
        None,
        None,
    )
    .unwrap();
    assert!(turn(&closed) > 0.0, "from the helix out the passes run counter-clockwise");
    assert_eq!(uncut(&closed, &tc), 0);
}

#[test]
fn round_an_island_one_side_runs_ahead_and_links_run_on_from_the_lead_arcs() {
    // George 2026-12-16 ("cut like Fusion"): in a closed pocket round an island the passes are
    // cut a side at a time, not hopping round the island every pass (links were longer than the
    // cutting), the lead arcs run straight on into the links where a straight link fits (a
    // routed link or a tight spot keeps a set arc), and the whole floor is cut.
    use solidcraft_cam_model::ShownMove;
    let r = 3.0;
    let ae = 1.2;
    let feeds =
        Feeds { spindle_rpm: 8000.0, cutting: 1000.0, plunge: 300.0, ramp: 500.0, coolant: Coolant::Flood, feed_plane: None, light_cuts: 1.5, both_ways: false, link: None };
    let entry = adaptive::Entry { from: 0.0, ramp_angle: None, helix_diameter: None, retract_height: 5.0, clearance_height: 15.0, radial_stock: 0.0 };
    let pocket = vec![region(rect(20.0, 4.0, 80.0, 56.0), vec![Loop2::circle(v(50.0, 30.0), 13.0)])];
    let tc = offset_regions(&K, &pocket, -r).unwrap();
    let material = vec![region(rect(0.0, 0.0, 100.0, 60.0), vec![Loop2::circle(v(50.0, 30.0), 13.0)])];
    let cutter = Cutter { radius: r, centre_cutting: None, corner: 0.0 };
    let (moves, _) = adaptive::clear_level_air(
        &K,
        adaptive::Area::ToolCentre(&tc),
        Some(&material),
        cutter,
        -2.0,
        ae,
        &feeds,
        &entry,
        adaptive::FrontStyle::default(),
        Stop::NEVER,
        &|_| {},
        None,
        None,
    )
    .unwrap();
    let (mut at, mut cut, mut links) = ([f64::NAN; 3], 0.0, 0.0);
    let (mut joins, mut smooth) = (0, 0);
    let mut out_end: Option<Vec2> = None;
    for m in &moves {
        let down = (at[2] + 2.0).abs() < 1e-9 && (m.to[2] + 2.0).abs() < 1e-9;
        if down && matches!(m.kind, MoveKind::Linear | MoveKind::Arc { .. }) {
            let d = v(m.to[0] - at[0], m.to[1] - at[1]).length();
            match m.shown_role(at) {
                ShownMove::Cut => cut += d,
                ShownMove::Link => links += d,
                _ => {}
            }
            // A lead-out arc's end direction against the straight link after it.
            if let (Some(t), ShownMove::Link, &MoveKind::Linear) = (out_end, m.shown_role(at), &m.kind)
                && let Some(l) = v(m.to[0] - at[0], m.to[1] - at[1]).normalized()
            {
                joins += 1;
                if t.dot(l) > 0.9998 {
                    smooth += 1;
                }
            }
            out_end = match (m.shown_role(at), &m.kind) {
                (ShownMove::LeadOut, &MoveKind::Arc { center, ccw, .. }) => {
                    let u = v(m.to[0] - center[0], m.to[1] - center[1]);
                    (if ccw { v(-u.y, u.x) } else { v(u.y, -u.x) }).normalized()
                }
                _ => None,
            };
        } else {
            out_end = None;
        }
        if !matches!(m.kind, MoveKind::Section { .. }) {
            at = m.to;
        }
    }
    assert!(links < 0.6 * cut, "links {links:.0} mm against {cut:.0} mm cutting");
    assert!(joins > 10 && smooth * 4 > joins, "{smooth} of {joins} links run on from their lead arc");
    let cuts = cut_points_at(&moves, -2.0, 0.25);
    for i in 0..=100 {
        for j in 0..=60 {
            let q = v(i as f64, j as f64);
            if tc.iter().any(|g| K.region_place(g, q).unwrap() == RegionPlace::Inside) {
                assert!(cuts.iter().any(|c| c.dist(q) <= r + 0.01), "uncut at {q:?}");
            }
        }
    }
}

// ---- face ----------------------------------------------------------------------------------

/// The ends of a 50 tool's passes with no arcs down and up.
fn straight() -> solidcraft_cam_model::FaceEnds {
    solidcraft_cam_model::FaceEnds { arc_radius: 0.0, ..solidcraft_cam_model::FaceEnds::for_tool(50.0) }
}

/// Inch stock 6 x `width` x 1 faced 0.1 deep in two depths by a 2 in tool.
fn inch_face(width: f64, ends: Option<solidcraft_cam_model::FaceEnds>, fx: Option<&dyn solidcraft_cam_toolpath::fixtures::Fixtures>) -> Toolpath {
    inch_face_on(&Geometry::default(), width, ends, fx)
}

/// [`inch_face`] on the face picked in `geometry`.
fn inch_face_on(
    geometry: &Geometry,
    width: f64,
    ends: Option<solidcraft_cam_model::FaceEnds>,
    fx: Option<&dyn solidcraft_cam_toolpath::fixtures::Fixtures>,
) -> Toolpath {
    const IN: f64 = 25.4;
    let mut su = setup();
    su.stock = Stock::Box { min: [0.0, 0.0, -IN], max: [6.0 * IN, width * IN, 0.0], tenon: None };
    let mut mill = tool();
    (mill.diameter, mill.shaft_diameter) = (2.0 * IN, 2.0 * IN);
    let passes = Passes { retract_height: 0.2 * IN, clearance_height: 0.6 * IN, ..passes(0.0, -0.1 * IN, 0.05 * IN, 1.4 * IN) };
    generate_with(
        &K,
        &su,
        &op(Strategy::Face { passes, ends, finish_depth: 0.0, direction: Default::default(), outline: Vec::new(), boundary: None }),
        &mill,
        geometry,
        None,
        fx,
        Stop::NEVER,
    )
    .unwrap()
}

/// The arcs a face comes down and goes up on (upright, not the turns between its rows).
fn upright_arcs(tp: &Toolpath) -> usize {
    tp.moves.iter().filter(|m| matches!(m.kind, MoveKind::Arc { normal, .. } if normal[1] != 0.0)).count()
}

#[test]
fn a_face_comes_down_and_goes_up_on_arcs_clear_of_the_stock() {
    const IN: f64 = 25.4;
    for (width, rows) in [(1.25, 1), (3.0, 3)] {
        let tp = inch_face(width, None, None);
        let (mut stepped, mut at) = (0, tp.moves[0].to);
        let (r, run) = (0.2 * IN, 1.2 * IN);
        for (i, m) in tp.moves.iter().enumerate() {
            let past = (-m.to[0]).max(m.to[0] - 6.0 * IN);
            if let MoveKind::Arc { center, normal, .. } = m.kind
                && normal[1] != 0.0
            {
                // A true quarter turn: both ends its radius from the centre, and on the pass's end
                // straight under it, so it runs into the pass with no corner.
                for p in [at, m.to] {
                    assert!(((p[0] - center[0]).hypot(p[2] - center[2]) - r).abs() < 1e-9, "move {i}");
                }
                let low = if at[2] < m.to[2] { at } else { m.to };
                assert!((low[0] - center[0]).abs() < 1e-9 && (center[2] - low[2] - r).abs() < 1e-9, "move {i}");
                assert!(((-low[0]).max(low[0] - 6.0 * IN) - run).abs() < 1e-9, "the arc is outside the extension: {low:?}");
            } else if m.kind == MoveKind::Linear && (m.to[2] - at[2]).abs() > 1e-9 {
                // Straight down out past the arc, and to the next depth where the last one ended,
                // the cutter off the stock: no arc up and down again (2026-12-26).
                let next = (past - run).abs() < 1e-9 && at[..2] == m.to[..2] && m.feed == feeds().cutting;
                stepped += usize::from(next);
                assert!(next || past >= run + r - 1e-9, "fed straight down at {:?}", m.to);
            }
            at = m.to;
        }
        assert_eq!((upright_arcs(&tp), stepped), (2, 1), "onto the first depth, straight to the second, and off it");
        let mut ys: Vec<f64> = tp.moves.iter().filter(|m| m.kind == MoveKind::Linear).map(|m| (m.to[1] * 1e6).round()).collect();
        ys.sort_by(f64::total_cmp);
        ys.dedup();
        assert_eq!(ys.len(), rows);
        if rows == 1 {
            assert!((ys[0] / 1e6 - 0.5 * width * IN).abs() < 1e-5, "one pass runs down the middle: {ys:?}");
        }
    }
}

/// The cutter still over the stock where a depth ends goes up and comes down again on its arcs: a
/// face picked smaller than the stock, or a short run-out.
#[test]
fn a_face_steps_straight_down_only_off_the_stock() {
    const IN: f64 = 25.4;
    let picked = |x0: f64, x1: f64| Geometry { regions: vec![region(rect(x0 * IN, 0.0, x1 * IN, 3.0 * IN), vec![])], ..Geometry::default() };
    let arcs = |g: &Geometry, ends| upright_arcs(&inch_face_on(g, 3.0, ends, None));
    assert_eq!(arcs(&picked(0.0, 6.0), None), 2);
    // Three rows end the first depth at the high end, where only the second face stops short.
    assert_eq!(arcs(&picked(1.0, 6.0), None), 2);
    assert_eq!(arcs(&picked(0.0, 5.0), None), 4);
    assert_eq!(arcs(&Geometry::default(), Some(solidcraft_cam_model::FaceEnds { extension: 0.9 * IN, arc_radius: 0.1 * IN })), 4);
}

/// A typed run-out under half the tool brings it down over the stock: allowed, and said (Verify
/// Vera). A face mill has no teeth in the middle.
#[test]
fn a_face_that_comes_down_over_the_stock_says_so() {
    const IN: f64 = 25.4;
    let said = |extension: Option<f64>| {
        let ends = extension.map(|e| solidcraft_cam_model::FaceEnds { extension: e * IN, arc_radius: 0.1 * IN });
        let tp = inch_face(3.0, ends, None);
        assert!(!tp.moves.is_empty());
        tp.findings.iter().filter(|f| matches!(&f.kind, FindingKind::Note { text, .. } if text.contains("over the stock"))).count()
    };
    assert_eq!([said(None), said(Some(1.0)), said(Some(0.99)), said(Some(0.0))], [0, 0, 1, 1]);
}

/// A picked face smaller than the stock (Verify Vera): the passes run past the pick, but the tool
/// comes down over the stock beside it, and that is said. Past the stock's edge by half the tool,
/// or above everything the stock holds, nothing is.
#[test]
fn a_picked_face_smaller_than_the_stock_says_the_tool_comes_down_on_it() {
    const IN: f64 = 25.4;
    let said = |x0: f64, extension: f64, bottom: f64| {
        let mut su = setup();
        su.stock = Stock::Box { min: [0.0, 0.0, -IN], max: [6.0 * IN, 3.0 * IN, 0.0], tenon: None };
        let mut mill = tool();
        (mill.diameter, mill.shaft_diameter) = (2.0 * IN, 2.0 * IN);
        let top = bottom + 0.1 * IN;
        let passes = Passes { retract_height: top + 0.2 * IN, clearance_height: top + 0.6 * IN, ..passes(top, bottom, 0.05 * IN, 1.4 * IN) };
        let ends = Some(solidcraft_cam_model::FaceEnds { extension: extension * IN, arc_radius: 0.0 });
        let geo = Geometry { regions: vec![region(rect(x0 * IN, 0.0, 6.0 * IN, 3.0 * IN), vec![])], ..Geometry::default() };
        let tp = generate_with(
            &K,
            &su,
            &op(Strategy::Face { passes, ends, finish_depth: 0.0, direction: Default::default(), outline: Vec::new(), boundary: None }),
            &mill,
            &geo,
            None,
            None,
            Stop::NEVER,
        )
        .unwrap();
        let notes = tp.findings.iter().filter_map(|f| if let FindingKind::Note { text, .. } = &f.kind { Some(text.as_str()) } else { None });
        notes.filter(|t| t.contains("smaller than the stock")).map(|t| t.contains("short of")).collect::<Vec<_>>()
    };
    assert_eq!(said(2.0, 1.1, -0.1 * IN), [true], "down on solid stock");
    assert_eq!(said(0.5, 1.1, -0.1 * IN), [false], "its edge over the stock");
    assert!(said(0.05, 1.1, -0.1 * IN).is_empty() && said(0.0, 1.1, -0.1 * IN).is_empty());
    assert!(said(2.0, 1.1, 0.0).is_empty(), "nothing stands there");
}

/// Stock that can't be read costs a picked face its note, never its toolpath; a stop that cut the
/// read short is still a stop (Verify Vera).
#[test]
fn a_picked_face_on_unreadable_stock_is_still_made_and_a_stopped_read_still_stops() {
    use std::sync::atomic::{AtomicBool, Ordering};
    /// Refuses its section, and sets the flag first when `stops`.
    struct Unreadable<'a> {
        flag: &'a AtomicBool,
        stops: bool,
    }
    impl solidcraft_cam_toolpath::remaining::Remaining for Unreadable<'_> {
        fn section(&self, _low: f64, _high: f64, _tol: f64) -> Result<Vec<Region2>, String> {
            self.flag.store(self.stops, Ordering::Relaxed);
            Err("no stock".into())
        }
        fn top(&self) -> Option<f64> {
            Some(0.0)
        }
    }
    const IN: f64 = 25.4;
    let mut su = setup();
    su.stock = Stock::Box { min: [0.0, 0.0, -IN], max: [6.0 * IN, 3.0 * IN, 0.0], tenon: None };
    let face = op(Strategy::Face {
        passes: passes(0.0, -0.1 * IN, 0.05 * IN, 0.3 * IN),
        ends: None,
        finish_depth: 0.0,
        direction: Default::default(),
        outline: Vec::new(),
        boundary: None,
    });
    let geo = Geometry { regions: vec![region(rect(2.0 * IN, 0.0, 6.0 * IN, 3.0 * IN), vec![])], ..Geometry::default() };
    let flag = AtomicBool::new(false);
    let made =
        |rem: Option<&dyn solidcraft_cam_toolpath::remaining::Remaining>| generate_with(&K, &su, &face, &tool(), &geo, rem, None, Stop::on(&flag));
    let read = made(None).unwrap();
    assert!(!read.moves.is_empty());
    assert_eq!(made(Some(&Unreadable { flag: &flag, stops: false })).unwrap().moves, read.moves);
    assert!(matches!(made(Some(&Unreadable { flag: &flag, stops: true })), Err(ToolpathError::Cancelled)));
}

/// A width of a whole number of stepovers: the last row still hangs over the far edge, so stock
/// a hair over size keeps no fin there, and no row is added. As wide as one stepover, one row.
#[test]
fn the_last_face_row_hangs_over_the_far_edge() {
    let ends = solidcraft_cam_model::FaceEnds { extension: 30.0, arc_radius: 0.0 };
    let cutter = Cutter { radius: 31.75, centre_cutting: None, corner: 0.0 };
    let rows = |width: f64| face::swept(([0.0, 0.0], [150.0, width]), cutter, 50.8, ends).unwrap();
    for width in [101.6, 152.4, 101.0, 90.0] {
        let (lo, hi) = rows(width);
        let (near, far) = (31.75 - lo[1], hi[1] + 31.75 - width);
        assert!(near >= 1.0 && far >= 1.0, "{width}: {near} {far}");
        assert!(lo[1] + 31.75 <= 50.8 + 0.02 * 63.5 + 1e-9, "{width}: the first cut is {} wide", lo[1] + 31.75);
        assert!(((hi[1] - lo[1]) / 50.8 - ((width / 50.8 - 1e-9).ceil() - 1.0)).abs() < 1e-9, "{width}: {lo:?} {hi:?}");
    }
    let (lo, hi) = rows(50.8);
    assert!(lo[1] == hi[1] && (lo[1] - 25.4).abs() < 1e-9, "{lo:?} {hi:?}");
}

/// A thin ring of stock roughing left round a boss whose top is picked is faced with it, by the flat of
/// a tool with a corner radius, on a round top and on a square one. Wider stock beside the pick is
/// stopped at, and so is any with part standing over the face.
#[test]
fn a_face_takes_the_stock_left_round_a_picked_top_with_it() {
    use solidcraft_cam_toolpath::remaining::Remaining;
    const IN: f64 = 25.4;
    struct Left(Vec<Region2>);
    impl Remaining for Left {
        fn section(&self, _low: f64, _high: f64, _tol: f64) -> Result<Vec<Region2>, String> {
            Ok(self.0.clone())
        }
        fn top(&self) -> Option<f64> {
            Some(0.05 * IN)
        }
    }
    let round = |r: f64| region(circle(v(0.0, 0.0), r), vec![]);
    let square = |r: f64| region(rect(-r, -r, r, r), vec![]);
    let half = 0.9 * IN;
    let mut mill = tool();
    (mill.diameter, mill.shaft_diameter, mill.corner_radius, mill.kind) = (0.8 * IN, 0.8 * IN, 0.15 * IN, ToolKind::BullNoseEndMill);
    let flat = 0.25 * IN;
    let mut su = setup();
    su.stock = Stock::Box { min: [-3.0 * IN, -3.0 * IN, -IN], max: [3.0 * IN, 3.0 * IN, 0.05 * IN], tenon: None };
    let made = |top: Region2, left: Region2, over: f64, direction: FaceDirection| {
        let passes = Passes { retract_height: 0.2 * IN, clearance_height: 0.6 * IN, ..passes(0.05 * IN, 0.0, 0.05 * IN, 0.56 * IN) };
        let face = Strategy::Face { passes, ends: None, finish_depth: 0.0, direction, outline: vec!["Part::top".into()], boundary: None };
        let geo = Geometry { regions: vec![top], part_top: Some(over), ..Default::default() };
        generate_with(&K, &su, &op(face), &mill, &geo, Some(&Left(vec![left])), None, Stop::NEVER).unwrap()
    };
    // Whether the flat of the tool goes over `p`.
    let faced = |tp: &Toolpath, p: Vec2| {
        tp.moves.windows(2).any(|w| {
            let ([ax, ay, az], [bx, by, bz]) = (w[0].to, w[1].to);
            let (dx, dy) = (bx - ax, by - ay);
            let t = (((p.x - ax) * dx + (p.y - ay) * dy) / (dx * dx + dy * dy).max(1e-12)).clamp(0.0, 1.0);
            w[1].kind == MoveKind::Linear && az.abs() < 1e-9 && bz.abs() < 1e-9 && (ax + t * dx - p.x).hypot(ay + t * dy - p.y) <= flat + 1e-9
        })
    };
    let ring = 0.045 * IN;
    // The rim of the leftover stock and its whole top, as points.
    let points = |is_round: bool, r: f64| {
        let n = 24;
        (-n..=n)
            .flat_map(move |i| (-n..=n).map(move |j| v(f64::from(i) * r / f64::from(n), f64::from(j) * r / f64::from(n))))
            .filter(move |p| !is_round || p.x.hypot(p.y) <= r)
    };
    for direction in [FaceDirection::AlongX, FaceDirection::AlongY, FaceDirection::Automatic] {
        for (is_round, shape) in [(true, &round as &dyn Fn(f64) -> Region2), (false, &square)] {
            let tp = made(shape(half), shape(half + ring), 0.0, direction);
            for p in points(is_round, half + ring) {
                assert!(faced(&tp, p), "{direction:?}, round {is_round}: a cusp at {p:?}");
            }
            // Stock going on for more than the tool, or part standing higher: no farther than the pick.
            let wide = made(shape(half), shape(half + 2.0 * IN), 0.0, direction);
            let higher = made(shape(half), shape(half + ring), IN, direction);
            for (tp, r) in [(&wide, half + IN), (&higher, half + ring)] {
                assert!(!points(is_round, r).all(|p| faced(tp, p)), "{direction:?}, round {is_round}");
            }
        }
    }
}

/// A kernel that refuses anywhere on the way there never ends a Face with stock left round its pick: at
/// worst that stock is stopped at the outline, and the pick itself is faced.
#[test]
fn a_face_the_kernel_refuses_beside_its_outline_still_faces_the_pick() {
    use solidcraft_cam_toolpath::remaining::Remaining;
    const IN: f64 = 25.4;
    struct Left(Vec<Region2>);
    impl Remaining for Left {
        fn section(&self, _low: f64, _high: f64, _tol: f64) -> Result<Vec<Region2>, String> {
            Ok(self.0.clone())
        }
        fn top(&self) -> Option<f64> {
            Some(0.05 * IN)
        }
    }
    let round = |r: f64| region(circle(v(0.0, 0.0), r), vec![]);
    let (half, ring) = (0.9 * IN, 0.045 * IN);
    let mut mill = tool();
    (mill.diameter, mill.shaft_diameter, mill.corner_radius, mill.kind) = (0.8 * IN, 0.8 * IN, 0.15 * IN, ToolKind::BullNoseEndMill);
    let mut su = setup();
    su.stock = Stock::Box { min: [-3.0 * IN, -3.0 * IN, -IN], max: [3.0 * IN, 3.0 * IN, 0.05 * IN], tenon: None };
    let passes = Passes { retract_height: 0.2 * IN, clearance_height: 0.6 * IN, ..passes(0.05 * IN, 0.0, 0.05 * IN, 0.35 * IN) };
    let face = Strategy::Face { passes, ends: None, finish_depth: 0.0, direction: FaceDirection::AlongX, outline: vec!["Part::top".into()], boundary: None };
    let geo = Geometry { regions: vec![round(half)], part_top: Some(0.0), ..Default::default() };
    // The ring round the pick, and a loose piece past the reach beside it.
    let left = Left(vec![round(half + ring), region(circle(v(2.5 * IN, 0.0), 0.2 * IN), vec![])]);
    // How far out along X the rows start, and in Y the outermost the flat of the tool covers.
    let reach = |tp: &Toolpath| {
        let at_depth = || tp.moves.iter().filter(|m| m.to[2].abs() < 1e-9);
        [at_depth().map(|m| m.to[0].abs()).fold(0.0, f64::max), at_depth().map(|m| m.to[1].abs()).fold(0.0, f64::max) + 0.25 * IN]
    };
    let asked = |after: usize| {
        let kernel = Refusing { asked: Default::default(), place: usize::MAX.into(), after, of: 1 };
        let tp = generate_with(&kernel, &su, &op(face.clone()), &mill, &geo, Some(&left), None, Stop::NEVER);
        (tp, kernel.asked.load(std::sync::atomic::Ordering::Relaxed))
    };
    let (whole, asks) = asked(usize::MAX - 1);
    let [x, y] = reach(&whole.unwrap());
    assert!(x >= half + ring && y >= half + ring - 1e-6, "{x} {y}");
    assert!(asks > 2, "{asks}");
    let mut stopped = 0;
    for after in 0..asks {
        let (tp, _) = asked(after);
        let [far, side] = reach(&tp.unwrap_or_else(|e| panic!("refused at {after}: {e:?}")));
        assert!(far >= half && side >= half - 1e-6, "refused at {after}: {far} {side}");
        stopped += usize::from(far < x - ring / 2.0);
    }
    assert!(stopped > 0, "no refusal reached the ring");
}

/// A tool given a corner radius after its stepover was set: no strip is left standing between two rows
/// or at the far edge, and it says what it stepped over by where the stepover was typed. A flat one, and one whose flat covers the
/// stepover, run at the stepover given.
#[test]
fn a_face_with_a_corner_radius_leaves_no_strips() {
    const IN: f64 = 25.4;
    let mut su = setup();
    su.stock = Stock::Box { min: [0.0, 0.0, -IN], max: [3.0 * IN, 2.2 * IN, 0.0], tenon: None };
    for (corner, step, said) in [(0.0, 0.56, false), (0.03, 0.56, false), (0.2, 0.56, false), (0.2, 0.6, true), (0.3, 0.6, true)] {
        let mut mill = tool();
        (mill.diameter, mill.shaft_diameter, mill.corner_radius) = (0.8 * IN, 0.8 * IN, corner * IN);
        mill.kind = if corner > 0.0 { ToolKind::BullNoseEndMill } else { ToolKind::FlatEndMill };
        let passes = Passes { retract_height: 0.2 * IN, clearance_height: 0.6 * IN, ..passes(0.0, -0.05 * IN, 0.05 * IN, step * IN) };
        let face =
            Strategy::Face { passes, ends: None, finish_depth: 0.0, direction: solidcraft_cam_model::FaceDirection::AlongX, outline: Vec::new(), boundary: None };
        let t = generate(&K, &su, &op(face), &mill, &Geometry::default()).unwrap();
        // The rows: the long moves along X at the depth.
        let long = t.moves.windows(2).filter(|w| w[1].kind == MoveKind::Linear && (w[0].to[0] - w[1].to[0]).abs() > 2.0 * IN);
        let mut rows: Vec<f64> = long.map(|w| w[1].to[1]).collect();
        rows.sort_by(f64::total_cmp);
        let flat = (0.4 - corner) * IN;
        assert!(rows[0] - flat <= 1e-9 && rows[rows.len() - 1] + flat >= 2.2 * IN - 1e-9, "{corner}: {rows:?}");
        assert!(rows.windows(2).all(|w| w[1] - w[0] <= 2.0 * flat - 1e-3), "{corner}: {rows:?}");
        assert_eq!(t.findings.iter().any(|f| format!("{:?}", f.kind).contains("Stepped over by")), said, "{corner}: {:?}", t.findings);
        if corner < 0.1 {
            assert!(rows.windows(2).all(|w| (w[1] - w[0] - 0.56 * IN).abs() < 1e-6), "{corner}: {rows:?}");
        }
    }
}

/// One core or all of them, in rows or in rings round a clamp: the same Face.
#[test]
fn a_face_is_the_same_on_one_core_and_on_all() {
    const IN: f64 = 25.4;
    let clamp = Boxes(vec![("clamp", [2.5 * IN, 1.2 * IN, -IN], [3.5 * IN, 1.8 * IN, IN])], vec![]);
    let run = || [inch_face(1.25, None, None), inch_face(3.0, None, None), inch_face(3.0, None, Some(&clamp))].map(|t| t.moves);
    let one = run();
    adaptive::use_spreader(kernel_spread);
    assert_eq!(one, run());
}

#[test]
fn a_face_pass_stops_short_of_a_clamp_past_the_stock_before_it_goes_to_rings() {
    // A clamp 2.3 in past the stock's end: a pass that only just leaves the stock clears it, one
    // run 1.5 in past does not.
    const IN: f64 = 25.4;
    let fx = Boxes(vec![("clamp", [8.3 * IN, 0.0, -IN], [8.7 * IN, IN, IN])], vec![]);
    let farthest = |tp: &Toolpath| tp.moves.iter().filter(|m| m.kind == MoveKind::Linear).map(|m| m.to[0] / IN).fold(0.0, f64::max);
    let ends = |extension| Some(solidcraft_cam_model::FaceEnds { extension: extension * IN, arc_radius: 0.1 * IN });
    let long = inch_face(1.25, ends(1.5), None);
    assert!((farthest(&long) - 7.5).abs() < 1e-9, "{}", farthest(&long));
    let tp = inch_face(1.25, ends(1.5), Some(&fx));
    let run = 7.0 + face::RUN_OUT / IN;
    let short = tp.findings.iter().any(|f| matches!(&f.kind, FindingKind::Note { text, .. } if text.starts_with("Passes end")));
    let rings = tp.findings.iter().any(|f| matches!(&f.kind, FindingKind::Note { text, .. } if text.starts_with("Faced in rings")));
    assert!(short && !rings, "{:?}", tp.findings);
    assert!((farthest(&tp) - run).abs() < 1e-9, "{}", farthest(&tp));
}

/// Low jaws under a face mill, closer than the distance kept off but not touched: straight rows all
/// the way down, and how close they run said. Rings stopped over the jaws and plunged, which a face
/// mill can't do (the trial part, 2026-12-25). It stops over a jaw it would touch.
#[test]
fn a_face_close_over_the_jaws_is_cut_in_rows_to_its_depth() {
    const IN: f64 = 25.4;
    let says = |tp: &Toolpath, words: &str| {
        let note = |f: &Finding| if let FindingKind::Note { text, lengths } = &f.kind { text.contains(words).then(|| lengths.clone()) } else { None };
        tp.findings.iter().find_map(note)
    };
    let free = inch_face(3.0, None, None);
    let floor = free.moves.iter().map(|m| m.to[2]).fold(f64::INFINITY, f64::min);
    let jaws = |under: f64| {
        let top = floor - under * IN;
        Boxes(vec![("jaw", [-IN, -IN, -3.0 * IN], [9.0 * IN, 0.3 * IN, top]), ("jaw", [-IN, 2.7 * IN, -3.0 * IN], [9.0 * IN, 4.0 * IN, top])], vec![])
    };
    let cuts = |tp: &Toolpath| -> Vec<_> { tp.moves.iter().filter(|m| m.kind != MoveKind::Rapid).map(|m| (m.to, m.kind.clone())).collect() };
    let close = inch_face(3.0, None, Some(&jaws(0.05)));
    assert_eq!(cuts(&close), cuts(&free), "the same rows as with nothing under them");
    let said = says(&close, "closer than").expect("how close is said");
    assert!((said[0] / IN - 0.05).abs() < 0.0035 && said[0] <= 0.05 * IN && (said[1] / IN - 0.1).abs() < 1e-9, "{said:?}");
    assert!(says(&close, "rings").is_none(), "{:?}", close.findings);
    let far = inch_face(3.0, None, Some(&jaws(0.12)));
    assert_eq!(cuts(&far), cuts(&free));
    assert!(says(&far, "closer than").is_none());
    // It would touch: straight rows to the depth over it, and in red that it stopped there.
    let into = inch_face(3.0, None, Some(&jaws(-0.01)));
    let low = into.moves.iter().map(|m| m.to[2]).fold(f64::INFINITY, f64::min);
    assert!((low + 0.05 * IN).abs() < 1e-9, "{low}");
    assert!(into.findings.iter().any(|f| matches!(&f.kind, FindingKind::FixtureBlocked { fixture, .. } if fixture == "jaw")), "{:?}", into.findings);
    assert!(says(&into, "rings").is_none(), "{:?}", into.findings);
    // Half a thou under it is touching too: no vise is placed that well.
    let level = inch_face(3.0, None, Some(&jaws(0.0005)));
    assert!(
        level.findings.iter().any(|f| matches!(&f.kind, FindingKind::FixtureBlocked { fixture, .. } if fixture == "jaw")),
        "{:?}",
        level.findings
    );
    assert!(level.moves.iter().all(|m| m.to[2] > floor + 0.01 * IN), "{:?}", level.findings);
    let two = says(&inch_face(3.0, None, Some(&jaws(0.002))), "closer than").expect("two thou clears");
    assert!(two[0] > 0.0, "{two:?}");
    // Jaws as high as the stock: no row clears them at any depth, so the face goes round them.
    assert!(says(&inch_face(3.0, None, Some(&jaws(-0.2))), "Faced in rings").is_some());
}

/// Bill on small-49, 2026-12-26: jaws higher than the stock, and the face mill went round between them
/// in rings, fed straight down onto the stock's edge. It runs straight passes between the jaws,
/// along them whichever way they stand, comes down off the stock, and says what is left beside them.
#[test]
fn a_face_mill_between_jaws_higher_than_the_stock_runs_straight_passes_from_off_it() {
    const IN: f64 = 25.4;
    let jaws = |across: bool, over: f64| {
        let jaw = |a: [f64; 2], b: [f64; 2]| {
            let (a, b) = if across { ([a[1], a[0]], [b[1], b[0]]) } else { (a, b) };
            ("jaw", [a[0] * IN, a[1] * IN, -3.0 * IN], [b[0] * IN, b[1] * IN, 0.5 * IN])
        };
        Boxes(vec![jaw([0.0, -2.0], [5.0, over]), jaw([0.0, 5.0 - over], [5.0, 7.0])], vec![])
    };
    let made = |kind: ToolKind, fx: &Boxes| {
        let mut su = setup();
        su.stock = Stock::Box { min: [0.0, 0.0, -IN], max: [5.0 * IN, 5.0 * IN, 0.0], tenon: None };
        let mut mill = tool();
        (mill.kind, mill.diameter, mill.shaft_diameter) = (kind, 2.0 * IN, 2.0 * IN);
        let passes = Passes { retract_height: 0.2 * IN, clearance_height: 0.6 * IN, ..passes(0.0, -0.05 * IN, 0.025 * IN, 1.4 * IN) };
        let op = op(Strategy::Face { passes, ends: None, finish_depth: 0.0, direction: Default::default(), outline: Vec::new(), boundary: None });
        generate_with(&K, &su, &op, &mill, &Geometry::default(), None, Some(fx), Stop::NEVER).unwrap()
    };
    let says = |tp: &Toolpath, words: &str| tp.findings.iter().any(|f| matches!(&f.kind, FindingKind::Note { text, .. } if text.contains(words)));
    for across in [false, true] {
        for over in [0.0, 0.3] {
            let tp = made(ToolKind::FaceMill, &jaws(across, over));
            assert!(!says(&tp, "rings"), "{:?}", tp.findings);
            let (mut at, mut low) = (tp.moves[0].to, 0);
            for m in &tp.moves {
                // Along the jaws, and from one to the other.
                let split = |p: [f64; 3]| if across { [p[1] / IN, p[0] / IN] } else { [p[0] / IN, p[1] / IN] };
                let (from, to) = (split(at), split(m.to));
                if m.to[2] < 0.0 {
                    low += 1;
                    assert!(to[1] > over + 1.1 - 1e-6 && to[1] < 3.9 - over + 1e-6, "{to:?} is nearer a jaw than the .1 kept off");
                    // Down only where the whole tool is off the stock.
                    let off = |p: [f64; 2]| p[0] < -1.0 + 1e-6 || p[0] > 6.0 - 1e-6;
                    assert!(m.to[2] > at[2] - 1e-9 || (off(from) && off(to)), "down from {from:?} to {to:?}");
                }
                at = m.to;
            }
            assert!(low > 6, "{:?}", tp.moves);
            // What the tool can't reach beside each jaw: the .1 kept off it, and what it stands over.
            let left = tp.findings.iter().find_map(|f| match &f.kind {
                FindingKind::LeftUncut { why, lengths } if why.contains("is left along it") => lengths.first().copied(),
                _ => None,
            });
            assert!((left.expect("the strip is said in red") / IN - over - 0.1).abs() < 0.003, "{left:?}");
            let red = tp.findings.iter().filter(|f| matches!(&f.kind, FindingKind::FixtureBlocked { .. })).count();
            assert_eq!(red, 2, "one beside each jaw: {:?}", tp.findings);
        }
    }
    // An end mill can ramp in, and goes round as before; so does a face mill round a clamp in the middle.
    assert!(says(&made(ToolKind::FlatEndMill, &jaws(false, 0.0)), "Faced in rings"));
    let clamp = Boxes(vec![("clamp", [2.4 * IN, 2.4 * IN, -IN], [2.6 * IN, 2.6 * IN, 0.5 * IN])], vec![]);
    assert!(says(&made(ToolKind::FaceMill, &clamp), "Faced in rings"));
}

/// Verify Vera, 2026-12-26: what a face mill does beside a fixture higher than the stock, one way each.
#[test]
fn a_face_mill_beside_what_stands_there_takes_the_free_way_and_the_free_side() {
    const IN: f64 = 25.4;
    let fixture = |name: &'static str, [x0, y0, x1, y1]: [f64; 4], top: f64| (name, [x0 * IN, y0 * IN, -3.0 * IN], [x1 * IN, y1 * IN, top * IN]);
    let made_at = |step: f64, deep: f64, face: Option<[f64; 4]>, ends: Option<solidcraft_cam_model::FaceEnds>, fx: Vec<_>| {
        let mut su = setup();
        su.stock = Stock::Box { min: [0.0, 0.0, -IN], max: [5.0 * IN, deep * IN, 0.0], tenon: None };
        let mut mill = tool();
        (mill.kind, mill.diameter, mill.shaft_diameter) = (ToolKind::FaceMill, 2.0 * IN, 2.0 * IN);
        let passes = Passes { retract_height: 0.2 * IN, clearance_height: 0.6 * IN, ..passes(0.0, -0.05 * IN, step * IN, 1.4 * IN) };
        let picked = face.map(|[a, b, c, d]| region(rect(a * IN, b * IN, (c - a) * IN, (d - b) * IN), vec![]));
        let geometry = Geometry { regions: picked.into_iter().collect(), ..Default::default() };
        generate_with(
            &K,
            &su,
            &op(Strategy::Face { passes, ends, finish_depth: 0.0, direction: Default::default(), outline: Vec::new(), boundary: None }),
            &mill,
            &geometry,
            None,
            Some(&Boxes(fx, vec![])),
            Stop::NEVER,
        )
        .unwrap()
    };
    let made = |deep: f64, face: Option<[f64; 4]>, ends: Option<solidcraft_cam_model::FaceEnds>, fx: Vec<_>| made_at(0.05, deep, face, ends, fx);
    let says = |tp: &Toolpath, words: &str| {
        let note = |f: &Finding| match &f.kind {
            FindingKind::Note { text, lengths } | FindingKind::LeftUncut { why: text, lengths } => text.contains(words).then(|| lengths.clone()),
            _ => None,
        };
        tp.findings.iter().find_map(note)
    };
    let red = |tp: &Toolpath| -> Vec<String> {
        let name = |f: &Finding| if let FindingKind::FixtureBlocked { fixture, .. } = &f.kind { Some(fixture.clone()) } else { None };
        tp.findings.iter().filter_map(name).collect()
    };
    // The long passes at depth, in inches: from, to.
    let long = |tp: &Toolpath| -> Vec<[[f64; 2]; 2]> {
        let (mut at, mut out) = (tp.moves[0].to, Vec::new());
        for m in &tp.moves {
            if m.kind == MoveKind::Linear && m.to[2] < -1.0 && at[2] < -1.0 {
                out.push([[at[0] / IN, at[1] / IN], [m.to[0] / IN, m.to[1] / IN]]);
            }
            at = m.to;
        }
        assert!(!out.is_empty(), "{:?}", tp.findings);
        out
    };
    let stops = || vec![fixture("stop", [-1.0, 0.0, -0.5, 5.0], 0.5), fixture("stop", [5.5, 0.0, 6.0, 5.0], 0.5)];

    // 1. Stops past both X ends: rows along Y, clear of them, the whole face, nothing in red.
    let tp = made(5.0, None, None, stops());
    assert!(long(&tp).iter().all(|[a, b]| (a[0] - b[0]).abs() < 1e-9), "along Y: {:?}", long(&tp));
    let xs: Vec<f64> = long(&tp).iter().map(|p| p[0][0]).collect();
    let (least, most) = (xs.iter().copied().fold(9.0, f64::min), xs.iter().copied().fold(0.0, f64::max));
    assert!(least <= 1.0 && most >= 4.0, "{xs:?}");
    assert!(red(&tp).is_empty() && says(&tp, "rings").is_none() && says(&tp, "is left along it").is_none(), "{:?}", tp.findings);

    // Their tops between the two depths: still the way that is clear at both, not a stop over them.
    let between = |x0: f64, x1: f64| fixture("stop", [x0, 0.0, x1, 5.0], -0.035);
    let tp = made_at(0.025, 5.0, None, None, vec![between(-1.0, -0.5), between(5.5, 6.0)]);
    assert!(long(&tp).iter().all(|[a, b]| (a[0] - b[0]).abs() < 1e-9), "along Y: {:?}", long(&tp));
    assert!(red(&tp).is_empty(), "{:?}", tp.findings);
    let low = tp.moves.iter().map(|m| m.to[2]).fold(0.0, f64::min);
    assert!((low + 0.05 * IN).abs() < 1e-9, "{low}");

    // 2. One jaw high, the other .050 under the face: over the low one, and how close is said.
    let low_jaw = || fixture("low jaw", [0.0, 4.7, 5.0, 7.0], -0.1);
    let tp = made(5.0, None, None, vec![fixture("jaw", [0.0, -2.0, 5.0, 0.0], 0.5), low_jaw()]);
    assert_eq!(red(&tp), ["jaw"], "{:?}", tp.findings);
    let said = says(&tp, "closer than").expect("how close is said");
    assert!((said[0] / IN - 0.05).abs() < 0.0035, "{said:?}");
    // 4. It starts at the low jaw's side with one stepover, and ends beside the high one.
    let rows = long(&tp);
    assert!((rows[0][0][1] - 4.6).abs() < 0.03, "{rows:?}");
    assert!((rows[rows.len() - 1][0][1] - 1.1).abs() < 0.01, "{rows:?}");
    assert!(says(&tp, "first pass").is_none(), "{:?}", tp.findings);
    // The other way round it starts low.
    let tp = made(5.0, None, None, vec![fixture("jaw", [0.0, 5.0, 5.0, 7.0], 0.5)]);
    let rows = long(&tp);
    assert!((rows[0][0][1] - 0.4).abs() < 0.03 && (rows[rows.len() - 1][0][1] - 3.9).abs() < 0.01, "{rows:?}");
    // Both sides taken: the first pass is the cutter's whole width, and said.
    let both = vec![fixture("jaw", [0.0, -2.0, 5.0, 0.0], 0.5), fixture("jaw", [0.0, 5.0, 5.0, 7.0], 0.5)];
    let said = says(&made(5.0, None, None, both.clone()), "first pass").expect("a full cut is said");
    assert!((said[0] / IN - 2.0).abs() < 0.01, "{said:?}");

    // 3. A picked face smaller than the stock: the tool comes down on metal, said as without jaws. A stop
    // just past the end takes the short ends, said too.
    let tp = made(5.0, Some([2.0, 0.0, 3.0, 5.0]), None, both.clone());
    assert!(says(&tp, "smaller than the stock").is_some(), "{:?}", tp.findings);
    let mut near = both;
    near.push(fixture("stop", [8.0, 0.0, 8.3, 5.0], 0.5));
    let long_ends = solidcraft_cam_model::FaceEnds { extension: 1.5 * IN, arc_radius: 0.1 * IN };
    let tp = made(5.0, None, Some(long_ends), near);
    assert!(says(&tp, "Passes end").is_some() && says(&tp, "rings").is_none(), "{:?}", tp.findings);

    // 5. Stock narrower than the cutter, a jaw at one side: the one pass moves over, off the jaw. At
    // 1.5 in the free face takes two passes, and beside the jaw one does it.
    for deep in [1.2, 1.5] {
        for far in [false, true] {
            let jaw = if far { [0.0, deep, 5.0, deep + 2.0] } else { [0.0, -2.0, 5.0, 0.0] };
            let tp = made(deep, None, None, vec![fixture("jaw", jaw, 0.5)]);
            assert!(says(&tp, "rings").is_none(), "{:?}", tp.findings);
            let (rows, y) = (long(&tp), if far { deep - 1.1 } else { 1.1 });
            assert!(rows.len() == 1 && rows[0].iter().all(|p| (p[1] - y).abs() < 0.01), "{rows:?}");
            assert_eq!(red(&tp), ["jaw"]);
        }
    }
}

/// A clamp beside the face, its top between the two depths: rows down to the depth over it, and in
/// red that it stopped there. Going round it in rings below its top left the rest uncut anyway, with
/// plunges.
#[test]
fn a_face_beside_a_clamp_stops_at_the_depth_over_it() {
    const IN: f64 = 25.4;
    let depths = |tp: &Toolpath| {
        let mut z: Vec<i64> = tp.moves.iter().filter(|m| m.kind == MoveKind::Linear).map(|m| (m.to[2] / IN * 1000.0).round() as i64).collect();
        z.sort_unstable();
        z.dedup();
        z
    };
    assert!(depths(&inch_face(3.0, None, None)).contains(&-100));
    let clamp = Boxes(vec![("clamp", [2.5 * IN, -0.7 * IN, -IN], [3.5 * IN, -0.1 * IN, -0.075 * IN])], vec![]);
    let tp = inch_face(3.0, None, Some(&clamp));
    let made = depths(&tp);
    assert!(made.contains(&-50) && made.iter().all(|z| *z >= -50), "{made:?}");
    assert!(tp.findings.iter().any(|f| matches!(&f.kind, FindingKind::FixtureBlocked { fixture, .. } if fixture == "clamp")), "{:?}", tp.findings);
    assert!(!tp.findings.iter().any(|f| matches!(&f.kind, FindingKind::Note { text, .. } if text.starts_with("Faced in rings"))));
    // How high the face is left, in red.
    let left = tp.findings.iter().find_map(|f| if let FindingKind::LeftUncut { lengths, .. } = &f.kind { Some(lengths.clone()) } else { None });
    let left = left.expect("said in red");
    assert!((left[0] / IN + 0.05).abs() < 1e-9 && (left[1] / IN - 0.05).abs() < 1e-9, "{left:?}");
}

/// Beside a jaw the short ends of a small cutter are its own run-out, never longer (Verify Vera):
/// a .500 tool leaves the stock by .05 in, which clears a jaw .06 in and the avoid distance past
/// the whole cutter there, and its arc is left off. One row wide: a turn between rows would
/// reach further.
#[test]
fn a_small_cutters_face_pass_ends_short_of_a_jaw_just_past_the_stock() {
    const IN: f64 = 25.4;
    let mut su = setup();
    su.stock = Stock::Box { min: [0.0, 0.0, -IN], max: [6.0 * IN, 0.3 * IN, 0.0], tenon: None };
    let mut mill = tool();
    (mill.diameter, mill.shaft_diameter) = (0.5 * IN, 0.5 * IN);
    let passes = Passes { retract_height: 0.2 * IN, clearance_height: 0.6 * IN, ..passes(0.0, -0.05 * IN, 0.05 * IN, 0.35 * IN) };
    let jaw = |past: f64| {
        let x = (6.5 + past) * IN + solidcraft_cam_model::FixtureAvoid::DEFAULT.radial;
        Boxes(vec![("jaw", [x, -IN, -IN], [x + IN, 2.0 * IN, IN])], vec![])
    };
    let made = |fx: &Boxes| {
        generate_with(
            &K,
            &su,
            &op(Strategy::Face { passes: passes.clone(), ends: None, finish_depth: 0.0, direction: Default::default(), outline: Vec::new(), boundary: None }),
            &mill,
            &Geometry::default(),
            None,
            Some(fx),
            Stop::NEVER,
        )
        .unwrap()
    };
    let says = |tp: &Toolpath, start: &str| tp.findings.iter().any(|f| matches!(&f.kind, FindingKind::Note { text, .. } if text.starts_with(start)));
    let tp = made(&jaw(0.06));
    assert!(says(&tp, "Passes end") && !says(&tp, "Faced in rings"), "{:?}", tp.findings);
    let far = tp.moves.iter().filter(|m| m.kind == MoveKind::Linear).map(|m| m.to[0]).fold(0.0, f64::max);
    assert!((far - 6.3 * IN).abs() < 1e-9, "{far}");
    // Nearer than the cutter's own run-out: rings.
    assert!(says(&made(&jaw(0.04)), "Faced in rings"));
}

#[test]
fn facing_rows_cover_the_area_and_run_past_it() {
    let p = passes(1.0, 0.0, 2.0, 30.0);
    let moves = face::face(([0.0, 0.0], [100.0, 50.0]), Cutter { radius: 25.0, centre_cutting: None, corner: 0.0 }, &p, straight(), &feeds()).unwrap();
    // Rows at y = 5 and y = 35 (the first takes 30 of the edge, the second reaches 60 >= 50).
    let ys: Vec<f64> = moves.iter().filter(|m| m.kind == MoveKind::Linear && m.to[2] == 0.0).map(|m| m.to[1]).collect();
    assert!(ys.contains(&5.0) && ys.contains(&35.0) && ys.iter().all(|y| *y == 5.0 || *y == 35.0));
    let row = 100.0 + 2.0 * (25.0 + 5.0);
    // The rows joined by a half circle past the end (George 2026-12-22: no square corners), not a
    // straight 30 step.
    assert!((cut_length_at(&moves, 0.0) - (2.0 * row + PI * 15.0)).abs() < 1e-9);
    let turn: Vec<&Move> = moves.iter().filter(|m| matches!(m.kind, MoveKind::Arc { .. })).collect();
    assert_eq!(turn.len(), 1);
    assert!(
        matches!(turn[0].kind, MoveKind::Arc { center, ccw: true, .. } if (center[0] - (100.0 + 25.0 + 5.0)).abs() < 1e-9 && (center[1] - 20.0).abs() < 1e-9)
    );
    // The fixture check's rectangle reaches the turn's far side.
    let (lo, hi) = face::swept(([0.0, 0.0], [100.0, 50.0]), Cutter { radius: 25.0, centre_cutting: None, corner: 0.0 }, 30.0, straight()).unwrap();
    assert!((hi[0] - (100.0 + 25.0 + 5.0 + 15.0)).abs() < 1e-9 && (lo[0] + 25.0 + 5.0 + 15.0).abs() < 1e-9);
}

/// An L with an opening in its foot, picked to face inside of: every spot of it is faced, no pass
/// runs on over the empty corner, and only an opening the stock shows as air is gone over at rapid,
/// come down into clear of all stock. Along X as along Y, at one depth and at two.
#[test]
fn a_face_inside_a_picked_outline_stops_its_passes_there_and_hops_the_openings() {
    use solidcraft_cam_toolpath::remaining::Remaining;
    let ell = |hole: bool| {
        let at = [v(0.0, 0.0), v(150.0, 0.0), v(150.0, 60.0), v(60.0, 60.0), v(60.0, 140.0), v(0.0, 140.0)];
        let segs = (0..6).map(|i| Seg2::Line { a: at[i], b: at[(i + 1) % 6] }).collect();
        region(Loop2 { segs }, if hole { vec![rect(60.0, 15.0, 110.0, 48.0)] } else { vec![] })
    };
    struct Left(Vec<Region2>);
    impl Remaining for Left {
        fn section(&self, _low: f64, _high: f64, _tol: f64) -> Result<Vec<Region2>, String> {
            Ok(self.0.clone())
        }
        fn top(&self) -> Option<f64> {
            Some(1.0)
        }
    }
    let mut su = setup();
    su.stock = Stock::Box { min: [-2.0, -2.0, -20.0], max: [152.0, 142.0, 1.0], tenon: None };
    let made = |outline: bool, left: Option<&Left>, direction: FaceDirection, bottom: f64| {
        let s = Strategy::Face {
            passes: passes(1.0, bottom, 1.0, 6.0),
            ends: None,
            finish_depth: 0.0,
            direction,
            outline: if outline { vec!["Part::face".into()] } else { Vec::new() },
            boundary: None,
        };
        let geo = Geometry { regions: if outline { vec![ell(true)] } else { vec![] }, ..Default::default() };
        generate_with(&K, &su, &op(s), &tool(), &geo, left.map(|l| l as &dyn Remaining), None, Stop::NEVER).unwrap()
    };
    let r = tool().diameter / 2.0;
    let down = |tp: &Toolpath| tp.moves.windows(2).filter(|w| w[0].kind == MoveKind::Rapid && w[1].kind != MoveKind::Rapid).count();
    let faced = |tp: &Toolpath, p: Vec2, z: f64| {
        tp.moves.windows(2).any(|w| {
            let ([ax, ay, az], [bx, by, bz]) = (w[0].to, w[1].to);
            let (dx, dy) = (bx - ax, by - ay);
            let t = (((p.x - ax) * dx + (p.y - ay) * dy) / (dx * dx + dy * dy).max(1e-12)).clamp(0.0, 1.0);
            w[1].kind == MoveKind::Linear
                && (az - z).abs() < 1e-9
                && (bz - z).abs() < 1e-9
                && (ax + t * dx - p.x).hypot(ay + t * dy - p.y) <= r + 1e-9
        })
    };
    let open = Left(vec![ell(true)]);
    let solid = Left(vec![ell(false)]);
    for direction in [FaceDirection::AlongX, FaceDirection::AlongY, FaceDirection::Automatic] {
        for (bottom, depths) in [(0.0, 1), (-1.0, 2)] {
            let whole = made(false, None, direction, bottom);
            let hopped = made(true, Some(&open), direction, bottom);
            let across = made(true, Some(&solid), direction, bottom);
            let unknown = made(true, None, direction, bottom);
            for (tp, hole) in [(&hopped, true), (&across, false), (&unknown, false)] {
                assert!(tp.findings.is_empty(), "{:?}", tp.findings);
                for k in 0..depths {
                    let z = -f64::from(k);
                    for i in 0..=30 {
                        for j in 0..=28 {
                            let p = v(f64::from(i) * 5.0, f64::from(j) * 5.0);
                            let (inside, in_hole) = (p.x <= 60.0 || p.y <= 60.0, p.x > 60.0 && p.x < 110.0 && p.y > 15.0 && p.y < 48.0);
                            if inside && !in_hole {
                                assert!(faced(tp, p, z), "{direction:?}: {p:?} is left at {z}");
                            }
                            if hole && p.x == 85.0 && (p.y == 30.0 || p.y == 35.0) {
                                assert!(!faced(tp, p, z), "{direction:?}: cuts the opening's middle");
                            }
                        }
                    }
                }
                // Never over the empty corner, past the ends' run out and a turn.
                let far = |p: &[f64; 3]| p[2] < 1.0 - 1e-9 && p[0] > 60.0 + 3.0 * r && p[1] > 60.0 + 3.0 * r;
                assert!(tp.moves.iter().all(|m| !far(&m.to)), "{direction:?}");
                assert!(
                    tp.moves.windows(2).all(|w| w[1].kind != MoveKind::Rapid || w[0].to[2] >= 1.0 || w[1].to[2] >= w[0].to[2]),
                    "rapid under the stock's top"
                );
            }
            let (all, over, hop) = (cut_length_at(&whole.moves, 0.0), cut_length_at(&across.moves, 0.0), cut_length_at(&hopped.moves, 0.0));
            assert!(over < 0.85 * all && hop < over - 60.0, "{direction:?}: {all} whole, {over} inside the outline, {hop} over its opening at rapid");
            // One patch of rows after another, not a hop on every row.
            assert!(down(&hopped) <= 5 * depths as usize, "{direction:?}: comes down {} times", down(&hopped));
            assert!((cut_length_at(&unknown.moves, 0.0) - over).abs() < 1e-6);
        }
    }
    // Stock all round the outline: it stops there all the same, and the way down is said.
    let round = Left(vec![region(rect(-2.0, -2.0, 152.0, 142.0), vec![])]);
    let mut wide = tool();
    wide.diameter = 20.0;
    let s = Strategy::Face {
        passes: passes(1.0, 0.0, 1.0, 6.0),
        ends: None,
        finish_depth: 0.0,
        direction: FaceDirection::AlongX,
        outline: vec!["Part::face".into()],
        boundary: None,
    };
    let geo = Geometry { regions: vec![ell(false)], ..Default::default() };
    let tp =
        generate_with(&K, &su, &op(s.clone()), &wide, &geo, Some(&Left(vec![region(rect(-40.0, -40.0, 190.0, 180.0), vec![])])), None, Stop::NEVER)
            .unwrap();
    let said = |tp: &Toolpath| {
        tp.findings
            .iter()
            .filter(|f| matches!(&f.kind, FindingKind::Note { text, .. } if text.contains("Stock stands beside the picked outline")))
            .count()
    };
    assert_eq!(said(&tp), 1, "{:?}", tp.findings);
    // A little stock past the outline is run off as any stock's edge is.
    let tp = generate_with(
        &K,
        &su,
        &op(s.clone()),
        &tool(),
        &Geometry { regions: vec![region(rect(0.0, 0.0, 150.0, 140.0), vec![])], ..Default::default() },
        Some(&round),
        None,
        Stop::NEVER,
    )
    .unwrap();
    assert!(!tp.moves.is_empty());
    // No pick that could be read: nothing is cut, not the whole stock.
    let tp = generate_with(&K, &su, &op(s.clone()), &tool(), &Geometry::default(), Some(&round), None, Stop::NEVER).unwrap();
    assert!(tp.moves.is_empty(), "{:?}", tp.findings);
    // Nothing standing in it: said, and nothing cut.
    let tp = generate_with(&K, &su, &op(s), &tool(), &geo, Some(&Left(vec![])), None, Stop::NEVER).unwrap();
    assert!(tp.moves.is_empty() && !tp.findings.is_empty(), "{:?}", tp.findings);
}

#[test]
fn facing_steps_down_where_each_level_ends_and_runs_back() {
    // A look-alike of the trial part: ten .010 steps on a face one row wide. The shop
    // zigzags down at the row's ends; we used to rapid back and come down at the start each step.
    let p = passes(0.0, -2.5, 0.25, 30.0);
    let moves = face::face(([0.0, 0.0], [100.0, 20.0]), Cutter { radius: 25.0, centre_cutting: None, corner: 0.0 }, &p, straight(), &feeds()).unwrap();
    let first_cut = moves.iter().position(|m| m.kind == MoveKind::Linear).unwrap();
    let last_cut = moves.iter().rposition(|m| m.kind == MoveKind::Linear).unwrap();
    assert!(moves[first_cut..=last_cut].iter().all(|m| m.kind != MoveKind::Rapid), "no rapid between the levels");
    // Each level's row runs the other way from the one above.
    let ends: Vec<f64> = (1..=10)
        .map(|k| {
            let z = -0.25 * f64::from(k);
            moves.iter().rev().find(|m| m.kind == MoveKind::Linear && (m.to[2] - z).abs() < 1e-9).unwrap().to[0]
        })
        .collect();
    assert!(ends.windows(2).all(|w| (w[0] - w[1]).abs() > 100.0), "{ends:?}");
    // Every level is cut the whole row, past both ends.
    let row = 100.0 + 2.0 * (25.0 + 5.0);
    for k in 1..=10 {
        assert!((cut_length_at(&moves, -0.25 * f64::from(k)) - row).abs() < 1e-9, "level {k}");
    }
}

#[test]
fn facing_in_steps_with_no_workholding_says_nothing_of_it() {
    // George's card (2026-12-25): "No line at all" where the setup has no vise or fixture.
    let face_op = |bottom: f64| {
        let s = Strategy::Face {
            passes: passes(0.0, bottom, 0.25, 2.0),
            ends: None,
            finish_depth: 0.0,
            direction: Default::default(),
            outline: Vec::new(),
            boundary: None,
        };
        generate(&K, &setup(), &op(s), &tool(), &Geometry::default()).unwrap()
    };
    let unchecked = |tp: &Toolpath| tp.findings.iter().filter(|f| matches!(f.kind, FindingKind::FixtureUnchecked { .. })).count();
    let tp = face_op(-1.0);
    assert_eq!(unchecked(&tp), 0, "{:?}", tp.findings);
}

// ---- slot ----------------------------------------------------------------------------------

#[test]
fn a_slot_runs_its_centreline_at_every_level_back_and_forth() {
    let line = vec![Seg2::Line { a: v(0.0, 0.0), b: v(50.0, 0.0) }];
    let p = passes(0.0, -6.0, 3.0, 1.0);
    let moves = slot::slot(&[line], &p, &feeds(), Stop::NEVER).unwrap();
    for z in [-3.0, -6.0] {
        assert!((cut_length_at(&moves, z) - 50.0).abs() < 1e-9, "z {z}");
        assert!(cut_points_at(&moves, z, 1.0).iter().all(|q| q.y.abs() < 1e-9));
    }
    // Back and forth: level 1 ends at x = 50, level 2 at x = 0; one retract-free run.
    let last = moves.iter().rev().find(|m| m.kind == MoveKind::Linear).unwrap();
    assert_eq!(last.to[0], 0.0);
    assert_eq!(moves.iter().filter(|m| m.kind == MoveKind::Rapid && m.to[2] < 0.0).count(), 0);
}

#[test]
fn a_ramped_slot_never_plunges_and_follows_arcs() {
    let angle = 2f64.to_radians();
    // A 20 mm line then a quarter arc of radius 10: 20 + 5 pi long. 3 mm at 2 degrees needs
    // 86 mm of ramp, so the ramp turns at the chain's ends more than once.
    let chain =
        vec![Seg2::Line { a: v(0.0, 0.0), b: v(20.0, 0.0) }, Seg2::Arc { center: v(20.0, 10.0), radius: 10.0, start: -PI / 2.0, sweep: PI / 2.0 }];
    let mut p = passes(0.0, -3.0, 3.0, 1.0);
    p.ramp_angle = Some(angle);
    let moves = slot::slot(&[chain], &p, &feeds(), Stop::NEVER).unwrap();
    assert_no_plunge_below(&moves, 0.0, angle);
    assert_no_tiny_arcs(&moves);
    // The whole chain is cut at the floor at least once.
    assert!(cut_length_at(&moves, -3.0) >= 20.0 + 5.0 * PI - 1e-6);
    let pts = cut_points_at(&moves, -3.0, 0.5);
    for q in pts {
        let on_line = q.y.abs() < 1e-6 && (-1e-6..=20.0 + 1e-6).contains(&q.x);
        let on_arc = (q.dist(v(20.0, 10.0)) - 10.0).abs() < 1e-6 && q.x >= 20.0 - 1e-6 && q.y <= 10.0 + 1e-6;
        assert!(on_line || on_arc, "{q:?} off the centreline");
    }
}

#[test]
fn a_broken_slot_chain_is_refused() {
    let gap = vec![Seg2::Line { a: v(0.0, 0.0), b: v(10.0, 0.0) }, Seg2::Line { a: v(10.5, 0.0), b: v(20.0, 0.0) }];
    assert!(matches!(slot::slot(&[gap], &passes(0.0, -1.0, 1.0, 1.0), &feeds(), Stop::NEVER), Err(ToolpathError::Parameter { .. })));
}

// ---- chamfer -------------------------------------------------------------------------------

#[test]
fn chamfer_depth_and_offset_follow_the_tool_angle() {
    // 90 degree tool: a 1 mm chamfer, tip 0.5 below it: tip 1.5 down, centre 0.5 off the edge.
    let (h, d) = chamfer::chamfer_geometry(1.0, 0.5, PI / 4.0, 5.0, 0.0).unwrap();
    assert!((h - 1.5).abs() < 1e-12 && (d - 0.5).abs() < 1e-12);
    // 60 degree tool (half angle 30): tip 1/tan30 + 0.2 down, centre 0.2 tan30 off.
    let t = (PI / 6.0).tan();
    let (h, d) = chamfer::chamfer_geometry(1.0, 0.2, PI / 6.0, 5.0, 0.0).unwrap();
    assert!((h - (1.0 / t + 0.2)).abs() < 1e-12 && (d - 0.2 * t).abs() < 1e-12);
    // A cone of radius 1 can't reach a chamfer that needs 1.5 at the top face.
    assert_eq!(chamfer::chamfer_geometry(1.0, 0.5, PI / 4.0, 1.0, 0.0).unwrap_err(), ToolpathError::ToolDoesNotFit);
    // A flat of radius 0.2 at the tip: as deep, and 0.2 farther off the edge. 1.7 at the top face,
    // so a tool of 1.6 can't.
    let (h, d) = chamfer::chamfer_geometry(1.0, 0.5, PI / 4.0, 5.0, 0.2).unwrap();
    assert!((h - 1.5).abs() < 1e-12 && (d - 0.7).abs() < 1e-12);
    assert_eq!(chamfer::chamfer_geometry(1.0, 0.5, PI / 4.0, 1.6, 0.2).unwrap_err(), ToolpathError::ToolDoesNotFit);
    assert!(chamfer::chamfer_geometry(1.0, 0.5, PI / 4.0, 5.0, -0.2).is_err());
}

/// A chamfer mill with a flat at its tip cuts the width asked for, not half the flat more: at the
/// top face its cone reaches just the chamfer's width into the part, outside and in a hole.
#[test]
fn a_chamfer_mill_with_a_flat_tip_cuts_the_width_asked_for() {
    let geo = Geometry {
        regions: vec![region(rect(-41.0, -30.0, 41.0, 30.0), vec![])],
        openings: vec![region(circle(v(-18.0, 4.0), 11.0), vec![])],
        top: Some(0.0),
        ..Default::default()
    };
    let make = |flat: Option<f64>, leads: Option<Leads>, geo: &Geometry| {
        let mut t = tool();
        t.kind = ToolKind::ChamferMill;
        t.tip_angle = Some(PI / 2.0);
        t.tip_diameter = flat;
        t.diameter = 6.35;
        let s = Strategy::Chamfer2d {
            edges: vec![],
            width: 0.5,
            tip_offset: 0.3,
            leads,
            profile: EdgeProfile::Chamfer,
            cusp: 0.0254,
            past_model: true,
            open_chain: false,
        };
        generate(&K, &setup(), &op(s), &t, geo).unwrap()
    };
    let led = Some(Leads::for_tool(6.35));
    // No flat and a flat of 0 are the same tool.
    assert_eq!(make(None, led, &geo).moves, make(Some(0.0), led, &geo).moves);
    // A center drill's tip diameter is its pilot, which goes ahead of the cone.
    let flat_of = |kind: ToolKind| solidcraft_cam_toolpath::chamfer::tip_flat(&Tool { kind, tip_diameter: Some(0.8), ..tool() });
    assert_eq!((flat_of(ToolKind::ChamferMill), flat_of(ToolKind::CenterDrill)), (0.4, 0.0));
    for (flat, leads) in [(None, None), (Some(0.8), None), (None, led), (Some(0.8), led)] {
        let tp = make(flat, leads, &geo);
        assert!(tp.findings.is_empty(), "{:?}", tp.findings);
        let at = cut_points_at(&tp.moves, -0.8, 0.05);
        let reach = flat.unwrap_or(0.0) / 2.0 + 0.8;
        let outside = at.iter().map(|q| v((q.x.abs() - 41.0).max(0.0), (q.y.abs() - 30.0).max(0.0)).length()).filter(|d| *d > 0.0);
        let nearest = outside.fold(f64::INFINITY, f64::min);
        assert!((reach - nearest - 0.5).abs() < 1e-6, "{flat:?}: {} wide outside", reach - nearest);
        let hole = at.iter().map(|q| q.dist(v(-18.0, 4.0))).filter(|d| *d < 11.0).fold(0.0, f64::max);
        assert!((hole + reach - 11.0 - 0.5).abs() < 1e-6, "{flat:?}: {} wide in the hole", hole + reach - 11.0);
    }
    // A hole of radius 0.6 takes the sharp tip (0.3 off its edge) and not the flat one (0.7): that
    // hole is named, and the plate's own edge is still cut.
    let small = Geometry { openings: vec![region(circle(v(-18.0, 4.0), 0.6), vec![])], ..geo };
    assert!(make(None, led, &small).findings.is_empty());
    let tp = make(Some(0.8), led, &small);
    let narrow = |f: &&Finding| matches!(f.kind, FindingKind::TooNarrow { needs } if (needs - 1.4).abs() < 1e-9);
    let named: Vec<&Finding> = tp.findings.iter().filter(narrow).collect();
    assert!(named.len() == 1 && v(named[0].at[0], named[0].at[1]).dist(v(-18.0, 4.0)) < 1.0, "{:?}", tp.findings);
    assert!(cut_points_at(&tp.moves, -0.8, 0.05).iter().all(|q| q.x.abs() > 41.0 || q.y.abs() > 30.0));
}

#[test]
fn a_chamfer_runs_round_the_outside_and_inside_every_hole() {
    let mut t = tool();
    t.kind = ToolKind::ChamferMill;
    t.tip_angle = Some(PI / 2.0);
    let r = [region(rect(0.0, 0.0, 40.0, 40.0), vec![circle(v(20.0, 20.0), 5.0)])];
    let heights = chamfer::ChamferHeights { top: 0.0, retract: 2.5, clearance: 15.0 };
    let (moves, found) = chamfer::chamfer(&K, &r, &t, 1.0, 0.5, heights, &feeds(), Stop::NEVER).unwrap();
    assert!(found.is_empty(), "{found:?}");
    // Outside: the square grown by 0.5 (160 + pi); the hole shrunk by 0.5 (2 pi 4.5).
    let len = cut_length_at(&moves, -1.5);
    assert!((len - (160.0 + PI + TAU * 4.5)).abs() < 1e-6, "{len}");
    let pts = cut_points_at(&moves, -1.5, 0.5);
    let hole: Vec<Vec2> = pts.iter().copied().filter(|q| q.dist(v(20.0, 20.0)) < 10.0).collect();
    let outside: Vec<Vec2> = pts.iter().copied().filter(|q| q.dist(v(20.0, 20.0)) >= 10.0).collect();
    // Climb: clockwise round the outside, counter-clockwise inside the hole.
    assert!(turning(&outside) < 0.0 && turning(&hole) > 0.0);
    assert!(hole.iter().all(|q| (q.dist(v(20.0, 20.0)) - 4.5).abs() < 1e-6));
    // A hole of radius 0.3 has no room for a tool centre 0.5 off its edge: the outside is
    // chamfered as before, and the hole is left uncut and named once (George's rule: cut what is
    // safe, name the rest).
    let tiny = [region(rect(0.0, 0.0, 40.0, 40.0), vec![circle(v(10.0, 10.0), 0.3)])];
    let (moves, found) = chamfer::chamfer(&K, &tiny, &t, 1.0, 0.5, heights, &feeds(), Stop::NEVER).unwrap();
    assert!((cut_length_at(&moves, -1.5) - (160.0 + PI)).abs() < 1e-6);
    assert_eq!(found.len(), 1, "{found:?}");
    let at = v(found[0].at[0], found[0].at[1]);
    assert!(at.dist(v(10.0, 10.0)) < 0.3 + 1e-6 && found[0].at[2] == 0.0, "{found:?}");
    assert!(matches!(found[0].kind, FindingKind::TooNarrow { needs } if (needs - 1.0).abs() < 1e-12), "{found:?}");
    // A 0.8 mm notch in the edge, narrower than the 1 mm the tool centre needs: named too.
    let notched = K
        .region_boolean(
            &[region(rect(0.0, 0.0, 40.0, 40.0), vec![])],
            &[region(rect(19.6, 35.0, 20.4, 41.0), vec![])],
            solidcraft_kernel_api::BoolOp::Cut,
            1e-6,
        )
        .unwrap();
    let (_, found) = chamfer::chamfer(&K, &notched, &t, 1.0, 0.5, heights, &feeds(), Stop::NEVER).unwrap();
    assert!(found.len() == 1 && matches!(found[0].kind, FindingKind::TooNarrow { .. }) && found[0].at[1] > 35.0 - 1e-6, "{found:?}");
    // With a 0.1 tip offset (d = 0.1, room 0.2) the same notch is chamfered.
    assert!(chamfer::chamfer(&K, &notched, &t, 1.0, 0.1, heights, &feeds(), Stop::NEVER).unwrap().1.is_empty());
    // A flat end mill has no tip angle: refused.
    assert!(chamfer::chamfer(&K, &r, &tool(), 1.0, 0.5, heights, &feeds(), Stop::NEVER).is_err());
}

// ---- stepped chamfer and edge radius (ball, bull, flat end mill) ---------------------------

/// The ridge left above the ideal face at each of `samples` points of it (its distance along the
/// face's normal to the nearest tool), for steps cut by a tool of radius `radius` and corner
/// `rc`, in the edge's cross-section (part at x <= 0, z <= 0). Negative is a gouge.
fn edge_ridges(profile: EdgeProfile, w: f64, rc: f64, radius: f64, steps: &[chamfer::EdgeStep], samples: usize) -> Vec<f64> {
    (0..=samples)
        .map(|i| {
            let t = i as f64 / samples as f64;
            let (q, n) = match profile {
                EdgeProfile::Chamfer => ((-w * (1.0 - t), -w * t), (FRAC_1_SQRT_2, FRAC_1_SQRT_2)),
                EdgeProfile::Radius => {
                    let a = FRAC_PI_2 * (1.0 - t);
                    ((-w + w * a.cos(), -w + w * a.sin()), (a.cos(), a.sin()))
                }
            };
            steps
                .iter()
                .map(|s| {
                    // The corner circle's centre (x, z) for this step.
                    let c = (s.offset - (radius - rc), -s.depth + rc);
                    if rc > 0.0 {
                        // Along the normal from q to the corner circle (and the flat bottom /
                        // the side beyond it, which only matter when the normal points past it).
                        let (dx, dz) = (q.0 - c.0, q.1 - c.1);
                        let b = dx * n.0 + dz * n.1;
                        let cc = dx * dx + dz * dz - rc * rc;
                        let disc = b * b - cc;
                        if disc < 0.0 { f64::INFINITY } else { -b - disc.sqrt() }
                    } else {
                        // A sharp corner: the tool takes the quadrant x >= c.0, z >= c.1.
                        let tx = if n.0 > 1e-12 {
                            (c.0 - q.0) / n.0
                        } else if q.0 >= c.0 {
                            f64::NEG_INFINITY
                        } else {
                            f64::INFINITY
                        };
                        let tz = if n.1 > 1e-12 {
                            (c.1 - q.1) / n.1
                        } else if q.1 >= c.1 {
                            f64::NEG_INFINITY
                        } else {
                            f64::INFINITY
                        };
                        tx.max(tz)
                    }
                })
                .fold(f64::INFINITY, f64::min)
        })
        .collect()
}

fn check_edge_steps(profile: EdgeProfile, w: f64, cusp: f64, radius: f64, rc: f64) -> usize {
    let (steps, left) = chamfer::edge_steps(profile, w, cusp, radius, rc).unwrap();
    assert!(left <= cusp + 1e-12, "{profile:?} w {w} rc {rc}: ridge {left} over cusp {cusp}");
    let ridges = edge_ridges(profile, w, rc, radius, &steps, 20_000);
    let (lo, hi) = ridges.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), r| (a.min(*r), b.max(*r)));
    assert!(lo >= -1e-9, "{profile:?} w {w} rc {rc}: gouges the face by {}", -lo);
    assert!(hi <= cusp + 1e-6, "{profile:?} w {w} rc {rc}: leaves {hi} over the cusp {cusp}");
    // The legs come out at the size: the first and last steps touch the face at its ends.
    assert!(ridges[0].abs() < 1e-9 && ridges[ridges.len() - 1].abs() < 1e-9, "{profile:?}: legs {} {}", ridges[0], ridges[ridges.len() - 1]);
    steps.len()
}

#[test]
fn a_ball_chamfer_comes_out_the_size_asked_within_the_cusp_and_never_gouges() {
    // 1/4 in ball, 0.040 in chamfer, 0.001 in cusp (George's default).
    let n = check_edge_steps(EdgeProfile::Chamfer, 1.016, 0.0254, 3.175, 3.175);
    assert!((3..=20).contains(&n), "{n} steps");
    // Finer cusp, more steps.
    assert!(check_edge_steps(EdgeProfile::Chamfer, 1.016, 0.005, 3.175, 3.175) > n);
}

#[test]
fn an_edge_radius_is_cut_round_within_the_cusp_by_a_ball_a_bull_and_a_flat_end_mill() {
    // 0.060 in radius: a ball bigger than it, a ball smaller, a bull (rc < R), a flat end mill.
    check_edge_steps(EdgeProfile::Radius, 1.524, 0.0254, 3.175, 3.175);
    check_edge_steps(EdgeProfile::Radius, 1.524, 0.0254, 0.5, 0.5);
    check_edge_steps(EdgeProfile::Radius, 1.524, 0.0254, 6.35, 0.762);
    let flat = check_edge_steps(EdgeProfile::Radius, 1.524, 0.0254, 6.35, 0.0);
    assert!(flat <= chamfer::MAX_EDGE_STEPS, "{flat}");
}

#[test]
fn a_flat_end_mill_steps_a_chamfer_in_stairs_no_higher_than_the_cusp() {
    // Verify Vera: stairs on 45° leave half the step, so the steps are two cusps apart.
    let n = check_edge_steps(EdgeProfile::Chamfer, 1.016, 0.0254, 6.35, 0.0);
    let expected = (1.016 * SQRT_2 / (2.0 * 0.0254)).ceil() as usize + 1;
    assert_eq!(n, expected);
}

#[test]
fn a_chamfer_too_fine_for_the_step_cap_is_spread_evenly_and_says_the_ridge_left() {
    let (steps, left) = chamfer::edge_steps(EdgeProfile::Chamfer, 20.0, 1e-4, 6.35, 0.0).unwrap();
    assert_eq!(steps.len(), chamfer::MAX_EDGE_STEPS + 1);
    assert!(left > 1e-4);
    let mut t = tool();
    let plate = [region(rect(0.0, 0.0, 60.0, 40.0), vec![])];
    let heights = chamfer::ChamferHeights { top: 0.0, retract: 2.5, clearance: 15.0 };
    t.diameter = 6.35;
    let (_, found) =
        chamfer::chamfer_stepped(&K, &plate, &[], &[], &t, EdgeProfile::Chamfer, 2.0, 1e-4, heights, None, None, &feeds(), Stop::NEVER).unwrap();
    assert!(found.iter().any(|f| matches!(&f.kind, FindingKind::Note { text, .. } if text.contains("the most allowed"))), "{found:?}");
}

#[test]
fn a_bad_cusp_is_refused_and_a_pointed_tool_cannot_round_an_edge() {
    for cusp in [0.0, -1.0, 2.0, f64::NAN] {
        assert!(chamfer::edge_steps(EdgeProfile::Chamfer, 1.0, cusp, 3.0, 3.0).is_err(), "{cusp}");
    }
    let mut t = tool();
    t.kind = ToolKind::ChamferMill;
    t.tip_angle = Some(PI / 2.0);
    let geo = Geometry { regions: vec![region(rect(0.0, 0.0, 40.0, 30.0), vec![])], top: Some(0.0), ..Default::default() };
    let s = Strategy::Chamfer2d {
        past_model: true,
        edges: vec![],
        width: 1.0,
        tip_offset: 0.5,
        leads: None,
        profile: EdgeProfile::Radius,
        cusp: DEFAULT_CHAMFER_CUSP,
        open_chain: false,
    };
    assert!(not_made(generate(&K, &setup(), &op(s), &t, &geo)).contains("pointed tool"));
}

/// Whether `(x, y, z)` is inside an ideally chamfered (45°, `w`) L-shaped plate whose top is at
/// 0, by more than `tol`: inside its outline, below its top, and past the chamfer.
fn in_l_plate(l: &[Vec2], x: f64, y: f64, z: f64, w: f64, tol: f64) -> bool {
    let p = v(x, y);
    let n = l.len();
    let mut inside = false;
    let mut e = f64::INFINITY;
    for i in 0..n {
        let (a, b) = (l[i], l[(i + 1) % n]);
        if (a.y > y) != (b.y > y) && x < a.x + (y - a.y) * (b.x - a.x) / (b.y - a.y) {
            inside = !inside;
        }
        let ab = b - a;
        let t = ((p - a).dot(ab) / ab.dot(ab)).clamp(0.0, 1.0);
        e = e.min(p.dist(a + ab * t));
    }
    inside && e > tol && -z > tol && e - z > w + tol
}

#[test]
fn a_ball_chamfer_round_an_inside_corner_never_cuts_into_the_part() {
    // Verify Vera: an L-shaped plate (one inside corner), 1 mm chamfer with a 6 mm ball. Every
    // point of the ball, at every 0.25 mm of its path, stays out of the chamfered plate.
    let l = [v(0.0, 0.0), v(40.0, 0.0), v(40.0, 15.0), v(15.0, 15.0), v(15.0, 30.0), v(0.0, 30.0)];
    let outline = Loop2 { segs: (0..6).map(|i| Seg2::Line { a: l[i], b: l[(i + 1) % 6] }).collect() };
    let mut t = tool();
    t.kind = ToolKind::BallEndMill;
    t.diameter = 6.0;
    t.corner_radius = 3.0;
    let heights = chamfer::ChamferHeights { top: 0.0, retract: 2.5, clearance: 15.0 };
    let (moves, found) = chamfer::chamfer_stepped(
        &K,
        &[region(outline, vec![])],
        &[],
        &[],
        &t,
        EdgeProfile::Chamfer,
        1.0,
        0.0254,
        heights,
        None,
        None,
        &feeds(),
        Stop::NEVER,
    )
    .unwrap();
    assert!(found.is_empty(), "{found:?}");
    let mut at: Option<[f64; 3]> = None;
    let mut checked = 0;
    for m in &moves {
        if let (Some(a), MoveKind::Linear | MoveKind::Arc { .. }) = (at, &m.kind) {
            // Points along the move: on the arc itself for an arc.
            let point_at = |s: f64| -> [f64; 3] {
                let z = a[2] + (m.to[2] - a[2]) * s;
                match m.kind {
                    MoveKind::Arc { center, normal, ccw } => {
                        let a0 = (a[1] - center[1]).atan2(a[0] - center[0]);
                        let a1 = (m.to[1] - center[1]).atan2(m.to[0] - center[0]);
                        let turn = if ccw == (normal[2] > 0.0) { 1.0 } else { -1.0 };
                        let mut sweep = (turn * (a1 - a0)).rem_euclid(TAU);
                        if sweep < 1e-9 {
                            sweep = TAU;
                        }
                        let r = (a[0] - center[0]).hypot(a[1] - center[1]);
                        let an = a0 + turn * sweep * s;
                        [center[0] + r * an.cos(), center[1] + r * an.sin(), z]
                    }
                    _ => [a[0] + (m.to[0] - a[0]) * s, a[1] + (m.to[1] - a[1]) * s, z],
                }
            };
            let len = ((m.to[0] - a[0]).hypot(m.to[1] - a[1])).max((m.to[2] - a[2]).abs())
                + if matches!(m.kind, MoveKind::Arc { .. }) { 10.0 } else { 0.0 };
            let k = (len / 0.25).ceil().max(1.0) as usize;
            for i in 0..=k {
                let tip = point_at(i as f64 / k as f64);
                let c = [tip[0], tip[1], tip[2] + 3.0];
                for p in 0..12 {
                    for q in 0..24 {
                        let (pol, az) = (FRAC_PI_2 + FRAC_PI_2 * p as f64 / 11.0, TAU * q as f64 / 24.0);
                        let (x, y, z) = (c[0] + 3.0 * pol.sin() * az.cos(), c[1] + 3.0 * pol.sin() * az.sin(), c[2] + 3.0 * pol.cos());
                        assert!(!in_l_plate(&l, x, y, z, 1.0, 2e-3), "the ball at {tip:?} cuts the part at ({x}, {y}, {z})");
                    }
                }
                checked += 1;
            }
        }
        at = Some(m.to);
    }
    assert!(checked > 100, "{checked}");
}

#[test]
fn a_ball_chamfer_steps_down_round_the_loop_without_lifting_between_steps() {
    let mut t = tool();
    t.kind = ToolKind::BallEndMill;
    t.diameter = 6.35;
    t.corner_radius = 3.175;
    let geo = Geometry { regions: vec![region(rect(0.0, 0.0, 40.0, 30.0), vec![])], top: Some(0.0), ..Default::default() };
    let s = Strategy::Chamfer2d {
        past_model: true,
        edges: vec![],
        width: 1.016,
        tip_offset: 0.5,
        leads: None,
        profile: EdgeProfile::Chamfer,
        cusp: 0.0254,
        open_chain: false,
    };
    let tp = generate(&K, &setup(), &op(s), &t, &geo).unwrap();
    let (steps, _) = chamfer::edge_steps(EdgeProfile::Chamfer, 1.016, 0.0254, 3.175, 3.175).unwrap();
    // The deepest tip: the last step, at the wall leg.
    let deepest = tp.moves.iter().map(|m| m.to[2]).fold(f64::INFINITY, f64::min);
    assert!((deepest + steps[steps.len() - 1].depth).abs() < 1e-9, "{deepest}");
    let low_rapids = tp.moves.iter().filter(|m| matches!(m.kind, MoveKind::Rapid) && m.to[2] < 0.0).count();
    assert_eq!(low_rapids, 0);
    let downs = tp.moves.windows(2).filter(|w| matches!(w[1].kind, MoveKind::Rapid) && w[1].to[2] > w[0].to[2] + 1.0).count();
    assert!(downs <= 1, "{downs} lifts for {} steps", steps.len());
}

/// With leads every step goes on and off beside the edge, and down to the next one there: never on
/// the edge, and never nearer it than the step itself. Round a plate and round its hole.
#[test]
fn a_ball_chamfer_led_on_and_off_goes_down_between_its_steps_clear_of_the_edge() {
    let mut t = tool();
    t.kind = ToolKind::BallEndMill;
    t.diameter = 6.35;
    t.corner_radius = 3.175;
    let (steps, _) = chamfer::edge_steps(EdgeProfile::Chamfer, 1.016, 0.0254, 3.175, 3.175).unwrap();
    let leads = Leads::for_tool(6.35);
    let made = |hole: bool| {
        let geo = Geometry {
            regions: if hole { vec![] } else { vec![region(rect(0.0, 0.0, 40.0, 30.0), vec![])] },
            openings: if hole { vec![region(circle(v(0.0, 0.0), 15.0), vec![])] } else { vec![] },
            top: Some(0.0),
            ..Default::default()
        };
        let s = Strategy::Chamfer2d {
            past_model: true,
            edges: vec![],
            width: 1.016,
            tip_offset: 0.5,
            leads: Some(leads),
            profile: EdgeProfile::Chamfer,
            cusp: 0.0254,
            open_chain: false,
        };
        generate(&K, &setup(), &op(s), &t, &geo).unwrap()
    };
    for hole in [false, true] {
        // How far off the edge, on the free side; negative over the plate.
        let off = |p: Vec2| {
            if hole {
                return 15.0 - p.len();
            }
            let (x, y) = ((p.x - 20.0).abs() - 20.0, (p.y - 15.0).abs() - 15.0);
            x.max(0.0).hypot(y.max(0.0)) + x.max(y).min(0.0)
        };
        let tp = made(hole);
        assert!(tp.findings.is_empty(), "{:?}", tp.findings);
        for step in &steps {
            let z = -step.depth;
            let points = cut_points_at(&tp.moves, z, 0.05);
            assert!(!points.is_empty() && points.iter().all(|p| off(*p) >= step.offset - 1e-6), "hole {hole}, step at {z}");
        }
        let mut downs = 0;
        for w in tp.moves.windows(2) {
            let (a, b) = (w[0].to, w[1].to);
            if b[2] < a[2] - 1e-9 && b[2] < 0.0 {
                downs += 1;
                assert!(off(v(b[0], b[1])) > steps[0].offset + leads.radius - 1e-6, "down on the edge at {b:?}");
            }
        }
        assert!(downs >= steps.len(), "{downs}");
        let lifts = tp.moves.windows(2).filter(|w| matches!(w[1].kind, MoveKind::Rapid) && w[1].to[2] > w[0].to[2] + 1.0).count();
        assert!(lifts <= 1, "{lifts} lifts for {} steps, hole {hole}", steps.len());
    }
    // A thin-walled hole beside a small boss, the wall not picked (Verify Vera): from one to the other
    // over the top, never straight through what stands between. Here the way off the hole ends next to
    // the boss's way on.
    let turn = 165f64.to_radians();
    let boss = v(12.0 * turn.cos(), 12.0 * turn.sin());
    let geo = Geometry {
        regions: vec![region(circle(boss, 3.0), vec![])],
        openings: vec![region(circle(v(0.0, 0.0), 6.0), vec![])],
        top: Some(0.0),
        ..Default::default()
    };
    let s = Strategy::Chamfer2d {
        past_model: true,
        edges: vec![],
        width: 1.016,
        tip_offset: 0.5,
        leads: Some(leads),
        profile: EdgeProfile::Chamfer,
        cusp: 0.0254,
        open_chain: false,
    };
    let tp = generate(&K, &setup(), &op(s), &t, &geo).unwrap();
    let in_hole = |p: [f64; 3]| p[0].hypot(p[1]) < 6.0;
    // The arcs and runs on and off are short; a longer straight at depth goes from one to the other.
    let through = |a: [f64; 3], b: [f64; 3]| in_hole(a) != in_hole(b) && a[2].min(b[2]) <= 0.0 && (a[0] - b[0]).hypot(a[1] - b[1]) > 0.7;
    let jumps: Vec<_> = tp.moves.windows(2).filter(|w| matches!(w[1].kind, MoveKind::Linear) && through(w[0].to, w[1].to)).collect();
    assert!(jumps.is_empty(), "{jumps:?}");
}

/// Metal at the edge's own height across a slot from it: the way on and off keeps off it (Verify Vera),
/// smaller or from a side with room, and has none where nothing fits.
#[test]
fn a_chamfers_way_on_and_off_keeps_off_metal_across_a_slot() {
    let mut ball = tool();
    ball.kind = ToolKind::BallEndMill;
    ball.diameter = 6.35;
    ball.corner_radius = 3.175;
    let mut mill = tool();
    mill.kind = ToolKind::ChamferMill;
    mill.diameter = 6.35;
    mill.corner_radius = 0.0;
    mill.tip_angle = Some(FRAC_PI_2);
    let plate = rect(0.0, 0.0, 40.0, 30.0);
    let off_plate = |p: [f64; 3]| (-p[0]).max(p[0] - 40.0).max(-p[1]).max(p[1] - 30.0);
    for t in [ball, mill] {
        // Walls all round the plate `slot` away, or only along its right side.
        let made_under = |compensation: Compensation, slot: f64, all_round: bool, known: bool| {
            let far = 80.0;
            let wall = if all_round {
                region(rect(-far, -far, 40.0 + far, 30.0 + far), vec![rect(-slot, -slot, 40.0 + slot, 30.0 + slot)])
            } else {
                region(rect(40.0 + slot, -far, 40.0 + far, 30.0 + far), vec![])
            };
            let at = |z: f64| OwnSection {
                name: "Part".into(),
                regions: vec![region(plate.clone(), vec![]), wall.clone()],
                bottom: z,
                top: z,
                over: Some(0.0),
            };
            let geo = Geometry {
                regions: vec![region(plate.clone(), vec![])],
                top: Some(0.0),
                beside: if known { vec![at(-0.02), at(-0.5)] } else { vec![] },
                ..Default::default()
            };
            let s = Strategy::Chamfer2d {
                past_model: true,
                edges: vec![],
                width: 0.75,
                tip_offset: 0.5,
                leads: Some(Leads::for_tool(6.35)),
                profile: EdgeProfile::Chamfer,
                cusp: 0.0254,
                open_chain: false,
            };
            generate(&K, &setup(), &Operation { compensation, ..op(s) }, &t, &geo).unwrap()
        };
        let made = |slot: f64, all_round: bool, known: bool| made_under(Compensation::Computer, slot, all_round, known);
        // How far the tool stays off the wall at depth, at the height just under the top; below 0 it cuts it.
        let room = |tp: &Toolpath, slot: f64, all_round: bool| {
            let gap = |p: [f64; 3]| if all_round { slot - off_plate(p) } else { 40.0 + slot - p[0] };
            let wide = |up: f64| if t.tip_angle.is_some() { up } else { (up * (6.35 - up)).max(0.0).sqrt() };
            tp.moves.iter().filter(|m| m.to[2] < -0.02).map(|m| gap(m.to) - wide(-0.02 - m.to[2])).fold(f64::INFINITY, f64::min)
        };
        let leads = |tp: &Toolpath| tp.moves.iter().filter(|m| matches!(m.role, MoveRole::LeadIn | MoveRole::LeadOut)).count();
        let slots = if t.tip_angle.is_some() { [12.0, 4.0, 2.5] } else { [12.0, 7.0, 5.5] };
        for (slot, all_round) in [(slots[0], true), (slots[1], true), (slots[1], false), (slots[2], false)] {
            let tp = made(slot, all_round, true);
            assert!(leads(&tp) > 0, "{:?} {slot} {all_round}", t.kind);
            assert!(room(&tp, slot, all_round) >= -1e-3, "{:?} {slot} {all_round}: {}", t.kind, room(&tp, slot, all_round));
        }
        // Room for the pass and little more: on and off as far as that goes, where not knowing the wall
        // the way off cuts it.
        let tight = slots[2];
        let (known, unknown) = (made(tight, true, true), made(tight, true, false));
        assert!(room(&unknown, tight, true) < -0.1, "{:?}: {}", t.kind, room(&unknown, tight, true));
        assert!(room(&known, tight, true) >= -1e-3, "{:?}: {}", t.kind, room(&known, tight, true));
        // Wear comp's way on and off the same: from the side with room, and none where nothing fits.
        if t.tip_angle.is_some() {
            for wear in [Compensation::Wear, Compensation::InverseWear] {
                let tp = made_under(wear, tight, false, true);
                assert!(leads(&tp) > 0 && room(&tp, tight, false) >= -1e-3, "{wear:?}: {}", room(&tp, tight, false));
                let (known, unknown) = (made_under(wear, tight, true, true), made_under(wear, tight, true, false));
                assert!(room(&unknown, tight, true) < -0.1, "{wear:?}: {}", room(&unknown, tight, true));
                assert!(room(&known, tight, true) >= -1e-3, "{wear:?}: {}", room(&known, tight, true));
                assert_eq!(leads(&known), 0, "{wear:?}");
                assert!(!known.findings.is_empty(), "{wear:?}");
            }
        }
        // With the wall far off nothing changes.
        assert_eq!(made(30.0, true, true).moves, made(30.0, true, false).moves);
    }
}

/// A chamfer already on the model, cut past its width: the part's own outline just under the top stands
/// farther from the pass by that much and is still the edge being cut, so with nothing else near the
/// moves are the same as without it (Verify Vera). A hole's comes in two halves.
#[test]
fn a_modelled_chamfers_own_outline_takes_no_lead_away() {
    let half = |r: f64, a: f64| Seg2::Arc { center: v(20.0, 15.0), radius: r, start: a, sweep: PI };
    let hole = |r: f64| Loop2 { segs: vec![half(r, 0.0), half(r, PI)] };
    let pocket = |cut: f64| rect(3.0 - cut, 3.0 - cut, 12.0 + cut, 27.0 + cut);
    // The tool's own lead, and one smaller than the width cut past the model's chamfer: beside a
    // pocket's corner that one stays nearer the next side than the cone is wide.
    let small = Leads { radius: 0.1, straight: 0.1, ..Leads::for_tool(6.35) };
    for (compensation, leads) in [Compensation::Computer, Compensation::Wear].into_iter().flat_map(|c| [(c, Leads::for_tool(6.35)), (c, small)]) {
        for modelled in [0.0, 0.762] {
            let made = |known: bool| {
                // At `z` the model's chamfer has cut the plate back, and the hole open, by what is left of it.
                let at = |z: f64| {
                    let cut = (modelled + z).max(0.0);
                    let part = region(rect(cut, cut, 40.0 - cut, 30.0 - cut), vec![hole(6.0 + cut), pocket(cut)]);
                    OwnSection { name: "Part".into(), regions: vec![part], bottom: z, top: z, over: Some(0.0) }
                };
                let geo = Geometry {
                    regions: vec![region(rect(0.0, 0.0, 40.0, 30.0), vec![])],
                    region_tops: vec![0.0],
                    region_chamfers: vec![modelled],
                    openings: vec![region(hole(6.0), vec![]), region(pocket(0.0), vec![])],
                    opening_tops: vec![0.0; 2],
                    opening_chamfers: vec![modelled; 2],
                    top: Some(0.0),
                    beside: if known { vec![at(-0.02), at(-0.6), at(-1.2)] } else { vec![] },
                    ..Default::default()
                };
                let mut mill = tool();
                mill.kind = ToolKind::ChamferMill;
                mill.diameter = 6.35;
                mill.corner_radius = 0.0;
                mill.tip_angle = Some(FRAC_PI_2);
                let s = Strategy::Chamfer2d {
                    past_model: true,
                    edges: vec![],
                    width: 0.254,
                    tip_offset: 0.3,
                    leads: Some(leads),
                    profile: EdgeProfile::Chamfer,
                    cusp: 0.0254,
                    open_chain: false,
                };
                generate(&K, &setup(), &Operation { compensation, ..op(s) }, &mill, &geo).unwrap()
            };
            let (with, without) = (made(true), made(false));
            assert!(with.moves.iter().any(|m| m.role == MoveRole::LeadIn), "{compensation:?} {modelled} {leads:?}");
            assert_eq!(with.moves, without.moves, "{compensation:?} {modelled} {leads:?}");
        }
    }
}

/// A lead arc with no room anywhere beside a loop leaves a short straight: said once, at the edge, and
/// not where the arc fits (Bill, 2026-12-25).
#[test]
fn a_chamfers_lead_arc_with_no_room_is_said_once() {
    let mut mill = tool();
    mill.kind = ToolKind::ChamferMill;
    mill.diameter = 6.35;
    mill.corner_radius = 0.0;
    mill.tip_angle = Some(FRAC_PI_2);
    let mut ball = tool();
    ball.kind = ToolKind::BallEndMill;
    ball.diameter = 6.35;
    ball.corner_radius = 3.175;
    let geo = Geometry { openings: vec![region(rect(0.0, 0.0, 9.0, 9.0), vec![])], top: Some(0.0), ..Default::default() };
    for (t, radius, said) in [(&mill, 40.0, 1), (&ball, 40.0, 1), (&mill, 1.0, 0), (&ball, 1.0, 0), (&mill, 0.0, 0)] {
        let s = Strategy::Chamfer2d {
            past_model: true,
            edges: vec![],
            width: 0.75,
            tip_offset: 0.5,
            leads: Some(Leads { radius, ..Leads::for_tool(6.35) }),
            profile: EdgeProfile::Chamfer,
            cusp: 0.0254,
            open_chain: false,
        };
        let tp = generate(&K, &setup(), &op(s), t, &geo).unwrap();
        let notes = tp.findings.iter().filter(|f| format!("{:?}", f.kind).contains("does not fit beside this edge")).count();
        assert_eq!(notes, said, "{:?} {radius}: {:?}", t.kind, tp.findings);
    }
}

// ---- engagement ----------------------------------------------------------------------------

#[test]
fn engagement_of_a_side_cut_is_acos_one_minus_ae_over_r() {
    let r = 5.0;
    for ae in [0.5, 1.0, 2.5, 5.0, 8.0] {
        // Material from x = r - ae outward; the tool at the origin runs along +Y.
        let wall = [region(rect(r - ae, -100.0, 100.0, 100.0), vec![])];
        let front = engagement::engagement(&K, &wall, v(0.0, 0.0), r, Some(v(0.0, 1.0))).unwrap();
        assert!((front - engagement::side_cut_angle(ae, r)).abs() < 1e-9, "ae {ae}: {front}");
        // Without a direction the whole circle counts: twice that.
        let all = engagement::engagement(&K, &wall, v(0.0, 0.0), r, None).unwrap();
        assert!((all - 2.0 * (1.0 - ae / r).acos()).abs() < 1e-9);
    }
}

#[test]
fn engagement_of_a_slot_a_corner_and_air() {
    let r = 5.0;
    // Plunging forward into a half plane: the whole front half.
    let ahead = [region(rect(-100.0, 0.0, 100.0, 100.0), vec![])];
    assert!((engagement::engagement(&K, &ahead, v(0.0, 0.0), r, Some(v(0.0, 1.0))).unwrap() - PI).abs() < 1e-9);
    // An inside corner: material where x >= 4 or y >= 4. On the front half (0 to pi) it holds
    // [0, acos 0.8] and [asin 0.8, pi - asin 0.8].
    let corner = K
        .region_boolean(
            &[region(rect(4.0, -100.0, 100.0, 100.0), vec![])],
            &[region(rect(-100.0, 4.0, 100.0, 100.0), vec![])],
            solidcraft_kernel_api::BoolOp::Union,
            1e-6,
        )
        .unwrap();
    let want = 0.8f64.acos() + (PI - 2.0 * 0.8f64.asin());
    let got = engagement::engagement(&K, &corner, v(0.0, 0.0), r, Some(v(0.0, 1.0))).unwrap();
    assert!((got - want).abs() < 1e-9, "{got} vs {want}");
    // A round island the tool circle crosses: a disk of radius 3 at (5, 0) meets the circle
    // where cos t = 0.82, so the circle holds the arc |t| <= acos 0.82.
    let island = [region(circle(v(5.0, 0.0), 3.0), vec![])];
    let got = engagement::engagement(&K, &island, v(0.0, 0.0), r, None).unwrap();
    assert!((got - 2.0 * 0.82f64.acos()).abs() < 1e-9, "{got}");
    // Air.
    assert_eq!(engagement::engagement(&K, &[], v(0.0, 0.0), r, Some(v(1.0, 0.0))).unwrap(), 0.0);
    // Hostile.
    for x in [f64::NAN, f64::INFINITY, -1.0, 0.0] {
        let _ = engagement::engagement(&K, &ahead, v(x, 0.0), x, Some(v(x, x)));
    }
}

// ---- drill ---------------------------------------------------------------------------------

#[test]
fn holes_are_drilled_nearest_first_with_one_cycle_each() {
    let holes = [
        Hole { at: v(0.0, 0.0), top: 0.0, depth: 10.0, diameter: None, open_depth: 0.0, standing: None },
        Hole { at: v(100.0, 0.0), top: 0.0, depth: 10.0, diameter: None, open_depth: 0.0, standing: None },
        Hole { at: v(10.0, 0.0), top: -5.0, depth: 8.0, diameter: None, open_depth: 0.0, standing: None },
    ];
    let moves = drill::drill(&holes, DrillCycle::Peck { peck: 2.0 }, 15.0, 2.5, 300.0).unwrap();
    let cycles: Vec<&Move> = moves.iter().filter(|m| matches!(m.kind, MoveKind::Cycle { .. })).collect();
    assert_eq!(cycles.iter().map(|m| m.to[0]).collect::<Vec<_>>(), vec![0.0, 10.0, 100.0]);
    let MoveKind::Cycle { depth, retract, .. } = cycles[1].kind else { unreachable!() };
    assert_eq!((depth, retract, cycles[1].to[2], cycles[1].feed), (8.0, -2.5, -5.0, 300.0));
    assert!(moves.iter().filter(|m| m.kind == MoveKind::Rapid).all(|m| m.to[2] == 15.0));
}

/// A hole that runs on into air below (a countersink or counterbore from the other side) is
/// drilled past its floor without the blind-hole note while the extra depth stays in that air;
/// deeper than the air, the note says how deep the opening is (Verify Vera, 2026-12-21, after
/// the trial part's check). The numbers ride in `lengths`, filled where the note is read.
#[test]
fn a_deeper_cycle_into_an_opening_below_is_noted_only_past_the_opening() {
    let hole = |open_depth: f64| Hole { at: v(0.0, 0.0), top: 0.0, depth: 10.0, diameter: Some(6.0), open_depth, standing: None };
    let inch = |mm: f64| format!("{:.4}\"", mm / 25.4);
    // Blind: noted.
    let found = drill::through_findings(&[hole(0.0)], 1.8, -20.0);
    let [Finding { at, kind: FindingKind::Note { text, lengths } }] = found.as_slice() else { panic!("{found:?}") };
    assert_eq!(*at, [0.0, 0.0, -10.0]);
    assert_eq!(solidcraft_cam_model::note_text(text, lengths, inch), "Goes 0.0709\" deeper than the hole is modeled");
    // A countersink from below 3 deep: the 1.8 extra stays in air, nothing said.
    assert!(drill::through_findings(&[hole(3.0)], 1.8, -20.0).is_empty());
    // Only 1 of air: the extra runs 0.8 into the part beyond it.
    let found = drill::through_findings(&[hole(1.0)], 1.8, -20.0);
    let [Finding { kind: FindingKind::Note { text, lengths }, .. }] = found.as_slice() else { panic!("{found:?}") };
    assert_eq!(solidcraft_cam_model::note_text(text, lengths, inch), "Drilled 0.0709\" past the floor; the opening below is only 0.0394\" deep");
    // Open below and drilled out through the stock's bottom: what was asked for, nothing said.
    let low = Hole { top: -15.0, depth: 4.0, ..hole(10.0) };
    assert!(drill::through_findings(&[low], 3.0, -20.0).is_empty());
}

/// A flat reamer has no point to put through the bottom: it goes as deep as the hole, and makes a
/// toolpath. A drill that gives no angle has the usual 118 degree point, as in "Hole depth".
#[test]
fn a_tool_with_no_tip_angle_goes_through_with_no_point() {
    use solidcraft_cam_toolpath::drill::extra_depth;
    let cycle = DrillCycle::Drill { dwell_s: 0.0 };
    let with = |kind: ToolKind, tip_angle: Option<f64>| Tool { kind, tip_angle, ..tool() };
    assert!((extra_depth(cycle, true, 1.5, &with(ToolKind::Reamer, None)).unwrap() - 1.5).abs() < 1e-9);
    let point = with(ToolKind::Drill, None).diameter / 2.0 / 59f64.to_radians().det_tan();
    for drill in [with(ToolKind::Drill, None), with(ToolKind::Drill, Some(118f64.to_radians()))] {
        assert!((extra_depth(cycle, true, 0.0, &drill).unwrap() - point).abs() < 1e-9);
    }
    assert!(extra_depth(cycle, true, 0.0, &with(ToolKind::Drill, Some(0.0))).is_err());
}

#[test]
fn drilling_rapids_clear_the_stock_top_not_just_the_holes() {
    // Holes at the floors of two 30 mm deep pockets, stock top at 0: the rapid between them
    // must pass above the wall between the pockets.
    let geo = Geometry {
        regions: vec![],
        holes: vec![
            Hole { at: v(10.0, 10.0), top: -30.0, depth: 5.0, diameter: None, open_depth: 0.0, standing: None },
            Hole { at: v(70.0, 10.0), top: -30.0, depth: 5.0, diameter: None, open_depth: 0.0, standing: None },
        ],
        ..Default::default()
    };
    let mut s = setup();
    s.stock = Stock::Box { min: [0.0, 0.0, -40.0], max: [100.0, 50.0, 0.0], tenon: None };
    let tp = generate(
        &K,
        &s,
        &op(Strategy::Drill {
            holes: vec![],
            cycle: DrillCycle::Drill { dwell_s: 0.0 },
            chamfer: None,
            tip_through: false,
            break_through: 0.0,
            through_only: false,
            to_stock_bottom: false,
            bottom_face: None,
            feed_height: None,
            top: None,
        }),
        &tool(),
        &geo,
    )
    .unwrap();
    for m in tp.moves.iter().filter(|m| m.kind == MoveKind::Rapid) {
        assert!(m.to[2] >= 0.0 + drill::DEFAULT_CLEARANCE_ABOVE - 1e-9, "{:?}", m.to);
    }
    // Every cycle carries the operation's plunge feed (a post refuses a cycle with none).
    let cycles: Vec<&Move> = tp.moves.iter().filter(|m| matches!(m.kind, MoveKind::Cycle { .. })).collect();
    assert_eq!(cycles.len(), 2);
    assert!(cycles.iter().all(|m| m.feed == 300.0), "{cycles:?}");
    let e = drill::drill(&geo.holes, DrillCycle::Drill { dwell_s: 0.0 }, 15.0, 2.5, 0.0).unwrap_err();
    assert_eq!(e, ToolpathError::Parameter { name: "drilling feed", value: 0.0 });
    // A clearance below a hole's R plane is refused.
    assert!(drill::drill(&geo.holes, DrillCycle::Drill { dwell_s: 0.0 }, -29.0, 2.5, 300.0).is_err());
}

/// The cycle's R plane is the operation's feed height above each hole's top (2.5 mm in an older
/// file, which has none), and the rapids between holes never run below it.
#[test]
fn a_drills_r_plane_is_its_feed_height_and_through_holes_can_reach_the_stocks_bottom() {
    let hole = |x: f64, open_depth: f64| Hole { at: v(x, 10.0), top: -2.0, depth: 10.0, diameter: None, open_depth, standing: None };
    // Three holes 10 deep from Z -2: blind, open to under the part, and open for less than the
    // 8 mm of stock left under them (a cross bore).
    let geo = Geometry { holes: vec![hole(10.0, 0.0), hole(40.0, drill::OPEN_ALL), hole(70.0, 3.0)], ..Default::default() };
    let mut s = setup();
    s.stock = Stock::Box { min: [0.0, 0.0, -20.0], max: [100.0, 50.0, 0.0], tenon: None };
    let run = |feed_height: Option<f64>, to_stock_bottom: bool, break_through: f64| {
        let st = Strategy::Drill {
            holes: vec![],
            cycle: DrillCycle::Drill { dwell_s: 0.0 },
            chamfer: None,
            tip_through: false,
            break_through,
            through_only: false,
            to_stock_bottom,
            bottom_face: None,
            feed_height,
            top: None,
        };
        generate(&K, &s, &op(st), &tool(), &geo).unwrap()
    };
    let cycles = |tp: &Toolpath| -> Vec<(f64, f64, f64)> {
        let mut c: Vec<(f64, f64, f64)> = tp
            .moves
            .iter()
            .filter_map(|m| if let MoveKind::Cycle { depth, retract, .. } = m.kind { Some((m.to[0], depth, retract)) } else { None })
            .collect();
        c.sort_by(|a, b| a.0.total_cmp(&b.0));
        c
    };
    let near = |a: f64, b: f64| (a - b).abs() < 1e-9;
    assert!(cycles(&run(None, false, 0.0)).iter().all(|(_, d, r)| near(*d, 10.0) && near(*r, 0.5)), "as before");
    let tp = run(Some(7.62), true, 1.0);
    let c = cycles(&tp);
    assert!(c.iter().all(|(_, _, r)| near(*r, 5.62)), "{c:?}");
    // Only the hole that runs through goes on to Z -20; the break through is past each bottom.
    assert!(near(c[0].1, 11.0) && near(c[1].1, 19.0) && near(c[2].1, 11.0), "{c:?}");
    // A feed height above the usual clearance lifts the rapids with it.
    let high = run(Some(40.0), false, 0.0);
    assert!(high.moves.iter().filter(|m| m.kind == MoveKind::Rapid).all(|m| m.to[2] >= 38.0 - 1e-9));
    // Material left over a hole's top: the feed height is above that, and the depth is not.
    let mut under = geo.clone();
    under.holes[0].standing = Some(drill::Standing { top: 6.0, skin: 0.1 });
    let st = Strategy::Drill {
        holes: vec![],
        cycle: DrillCycle::Drill { dwell_s: 0.0 },
        chamfer: None,
        tip_through: false,
        break_through: 0.0,
        through_only: false,
        to_stock_bottom: true,
        bottom_face: None,
        feed_height: Some(7.62),
        top: None,
    };
    let c = cycles(&generate(&K, &s, &op(st), &tool(), &under).unwrap());
    assert!(near(c[0].2, 13.62) && near(c[0].1, 10.0) && near(c[1].2, 5.62), "{c:?}");
}

#[test]
fn a_3_plus_2_operation_takes_its_stock_defaults_in_the_tilted_plane() {
    // Box stock 100 x 50 x 40 (WCS Z -40 to 0). A side plane on its right face: origin
    // (100, 0, -40), X = WCS Y, Z = WCS X out of the face, so Y = Z x X = WCS Z. Seen from that
    // plane the stock spans X 0..50 (WCS Y), Y 0..40 (WCS Z from -40), Z -100..0: its top is the
    // right face at Z 0, not the WCS top.
    let stock = Stock::Box { min: [0.0, 0.0, -40.0], max: [100.0, 50.0, 0.0], tenon: None };
    let plane = ([100.0, 0.0, -40.0], [0.0, 1.0, 0.0], [1.0, 0.0, 0.0]);
    assert_eq!(face::stock_extent(&stock, Some(&plane)).unwrap(), ([0.0, 0.0, -100.0], [50.0, 40.0, 0.0]));
    assert_eq!(face::stock_outline(&stock, Some(&plane)).unwrap(), ([0.0, 0.0], [50.0, 40.0]));
    assert_eq!(face::stock_top(&stock, Some(&plane)).unwrap(), 0.0);
    assert_eq!(face::stock_top(&stock, None).unwrap(), 0.0);
    // The same plane moved 10 out from the face: the top is 10 below it.
    let out = ([110.0, 0.0, -40.0], [0.0, 1.0, 0.0], [1.0, 0.0, 0.0]);
    assert_eq!(face::stock_top(&stock, Some(&out)).unwrap(), -10.0);
    // A cylinder r 10 along WCS Z from -20 to 0, seen from a side plane through its axis: X (WCS
    // Y) -10..10, Y (WCS Z) -20..0, Z (WCS X) -10..10. Tilted 45 degrees about WCS Y instead,
    // the top along (1, 0, 1)/sqrt 2 is the rim's far point: (0 + 0) / sqrt 2 + 10 / sqrt 2.
    let cyl = Stock::Cylinder { center: [0.0, 0.0, 0.0], radius: 10.0, z_min: -20.0, z_max: 0.0 };
    let side = ([0.0; 3], [0.0, 1.0, 0.0], [1.0, 0.0, 0.0]);
    let (lo, hi) = face::stock_extent(&cyl, Some(&side)).unwrap();
    for (a, b) in lo.iter().zip([-10.0, -20.0, -10.0]).chain(hi.iter().zip([10.0, 0.0, 10.0])) {
        assert!((a - b).abs() < 1e-12, "{lo:?} {hi:?}");
    }
    let h = std::f64::consts::FRAC_1_SQRT_2;
    let tilted = ([0.0; 3], [h, 0.0, -h], [h, 0.0, h]);
    assert!((face::stock_top(&cyl, Some(&tilted)).unwrap() - 10.0 * h).abs() < 1e-12);
    // Axes not at right angles, or zero, are refused.
    assert!(face::stock_top(&stock, Some(&([0.0; 3], [1.0, 0.0, 0.0], [1.0, 0.0, 1.0]))).is_err());
    assert!(face::stock_top(&stock, Some(&([0.0; 3], [0.0; 3], [0.0, 0.0, 1.0]))).is_err());

    // Through generate: facing with no area faces the right face's outline, and drilling's
    // rapids clear the right face, both in the plane's frame.
    let mut s = setup();
    s.stock = stock;
    let positional = |strategy| {
        let mut o = op(strategy);
        o.kind = OperationKind::Positional {
            origin: plane.0,
            x_axis: plane.1,
            z_axis: plane.2,
            strategy: match o.kind {
                OperationKind::ThreeAxis(st) => st,
                _ => unreachable!(),
            },
        };
        o
    };
    let face_op = positional(Strategy::Face {
        passes: passes(0.0, -1.0, 1.0, 8.0),
        ends: None,
        finish_depth: 0.0,
        direction: Default::default(),
        outline: Vec::new(),
        boundary: None,
    });
    let tp = generate(&K, &s, &face_op, &tool(), &Geometry::default()).unwrap();
    assert_eq!(tp.work_plane, Some(plane));
    let rows: Vec<&Move> = tp.moves.iter().filter(|m| m.kind == MoveKind::Linear && m.to[2] == -1.0).collect();
    assert!(!rows.is_empty());
    // Rows run along X past 0..50 and lie between Y 0 and 40 (a WCS outline would give 0..50 by 0..100).
    assert!(rows.iter().all(|m| (0.0..=40.0 + 5.0).contains(&m.to[1])), "{rows:?}");
    assert!(rows.iter().any(|m| m.to[0] > 50.0) && rows.iter().all(|m| m.to[0] < 50.0 + 5.0 + 1.016 + 1e-9));
    let geo = Geometry {
        holes: vec![Hole { at: v(25.0, 20.0), top: 0.0, depth: 5.0, diameter: None, open_depth: 0.0, standing: None }],
        ..Default::default()
    };
    let tp = generate(
        &K,
        &s,
        &positional(Strategy::Drill {
            holes: vec![],
            cycle: DrillCycle::Drill { dwell_s: 0.0 },
            chamfer: None,
            tip_through: false,
            break_through: 0.0,
            through_only: false,
            to_stock_bottom: false,
            bottom_face: None,
            feed_height: None,
            top: None,
        }),
        &tool(),
        &geo,
    )
    .unwrap();
    let rapid_z: Vec<f64> = tp.moves.iter().filter(|m| m.kind == MoveKind::Rapid).map(|m| m.to[2]).collect();
    assert!(
        rapid_z.iter().all(|z| *z >= drill::DEFAULT_CLEARANCE_ABOVE - 1e-9)
            && rapid_z.iter().any(|z| (*z - drill::DEFAULT_CLEARANCE_ABOVE).abs() < 1e-9),
        "{rapid_z:?}"
    );
}

#[test]
fn a_stop_request_ends_generation() {
    let flag = std::sync::atomic::AtomicBool::new(true);
    let geo = Geometry { regions: vec![region(rect(0.0, 0.0, 100.0, 50.0), vec![])], holes: vec![], ..Default::default() };
    let e = generate_until(
        &K,
        &setup(),
        &op(Strategy::Pocket2d { faces: vec![], passes: passes(0.0, -5.0, 5.0, 0.5), rest: false }),
        &tool(),
        &geo,
        Stop::on(&flag),
    )
    .unwrap_err();
    assert_eq!(e, ToolpathError::Cancelled);
}

// ---- hostile input -------------------------------------------------------------------------

#[test]
fn hostile_params_never_panic() {
    let r = [region(rect(0.0, 0.0, 10.0, 10.0), vec![])];
    let c = Cutter { radius: 1.0, centre_cutting: None, corner: 0.0 };
    let bad = [f64::NAN, f64::INFINITY, -1.0, 0.0, 1e300];
    for x in bad {
        for field in 0..6 {
            let mut p = passes(0.0, -1.0, 1.0, 1.0);
            match field {
                0 => p.stepdown = x,
                1 => p.stepover = x,
                2 => p.top = x,
                3 => p.radial_stock_to_leave = x,
                4 => p.ramp_angle = Some(x),
                _ => p.lead_radius = x,
            }
            let _ = pocket::pocket(&K, &r, c, &p, &feeds(), Stop::NEVER);
            let _ = contour::contour(&K, &r, c, Side::Outside, &p, &feeds(), Stop::NEVER);
            let _ = face::face(([0.0, 0.0], [10.0, 10.0]), c, &p, solidcraft_cam_model::FaceEnds::for_tool(10.0), &feeds());
            for ends in [(x, 1.0), (1.0, x), (x, x)].map(|(extension, arc_radius)| solidcraft_cam_model::FaceEnds { extension, arc_radius }) {
                let _ = face::face(([0.0, 0.0], [10.0, 10.0]), c, &p, ends, &feeds());
                let _ = face::swept(([0.0, 0.0], [10.0, 10.0]), c, p.stepover, ends);
            }
            let _ = slot::slot(&[vec![Seg2::Line { a: v(0.0, 0.0), b: v(x, 1.0) }]], &p, &feeds(), Stop::NEVER);
            let _ = adaptive::adaptive(&K, &r, c, &p, 0.3, &feeds(), Stop::NEVER);
        }
        let _ = pocket::pocket(&K, &r, Cutter { radius: x, centre_cutting: None, corner: 0.0 }, &passes(0.0, -1.0, 1.0, 1.0), &feeds(), Stop::NEVER);
        let _ = chamfer::chamfer_geometry(x, x, x, x, x);
        let _ = adaptive::adaptive(&K, &r, c, &passes(0.0, -1.0, 1.0, 1.0), x, &feeds(), Stop::NEVER);
        let _ = adaptive::adaptive(&K, &r, Cutter { radius: x, centre_cutting: None, corner: 0.0 }, &passes(0.0, -1.0, 1.0, 1.0), 0.3, &feeds(), Stop::NEVER);
        let _ = drill::drill(
            &[Hole { at: v(x, 0.0), top: x, depth: x, diameter: None, open_depth: 0.0, standing: None }],
            DrillCycle::Peck { peck: x },
            x,
            x,
            x,
        );
        let path = [Seg2::Line { a: v(x, 0.0), b: v(1.0, x) }];
        let _ = engagement::engagement_after(&K, &r, &[], &path, v(x, 1.0), x, v(x, 0.0));
        let _ = engagement::engagement_after(&K, &r, &r, &path, v(5.0, 5.0), 1.0, v(1.0, x));
        let _ = engagement::uncut_area(&K, &r, &[], &path, v(x, x), x);
        let _ = adaptive::bound_area(x, x);
    }
    let free =
        [Region2 { outer: Loop2 { segs: vec![Seg2::Cubic { p0: v(0.0, 0.0), p1: v(1.0, 1.0), p2: v(2.0, 1.0), p3: v(0.0, 0.0) }] }, holes: vec![] }];
    assert_eq!(pocket::pocket(&K, &free, c, &passes(0.0, -1.0, 1.0, 1.0), &feeds(), Stop::NEVER).unwrap_err(), ToolpathError::FreeForm);
    assert!(matches!(depth_levels(&passes(0.0, -1e9, 1e-9, 1.0)), Err(ToolpathError::TooManyPasses)));
}

// ---- dispatch ------------------------------------------------------------------------------

fn tool() -> Tool {
    Tool {
        id: "t1".into(),
        number: 1,
        length_offset: 1,
        diameter_offset: 1,
        kind: ToolKind::FlatEndMill,
        description: "10 mm flat end mill".into(),
        vendor: None,
        product_id: None,
        diameter: 10.0,
        corner_radius: 0.0,
        tip_angle: None,
        flute_length: 25.0,
        shoulder_length: 30.0,
        body_length: 40.0,
        overall_length: 75.0,
        shaft_diameter: 10.0,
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
        manual_tool_change: false,
        holder: None,
        presets: vec![],
        extra: Default::default(),
        source: None,
    }
}

fn op(strategy: Strategy) -> Operation {
    Operation {
        fixture_avoid: None,
        fixtures_ignored: Vec::new(),
        model: None,
        id: "op1".into(),
        name: "op".into(),
        tool: "t1".into(),
        preset: None,
        spindle_rpm: 8000.0,
        cutting_feed: 1000.0,
        plunge_feed: 300.0,
        coolant: Coolant::Flood,
        compensation: Compensation::Computer,
        kind: OperationKind::ThreeAxis(strategy),
        suppressed: false,
        edits: Vec::new(),
        feeds_source: Default::default(),
        feeds_filled: Vec::new(),
        imported: None,
        copy_of: None,
        speed_up_light_cuts: true,
        pasted: None,
        both_ways: false,
        free_feed: None,
        note: String::new(),
        formulas: Vec::new(),
        auto: Vec::new(),
        same_size: None,
    }
}

fn setup() -> Setup {
    Setup {
        fixture_avoid: None,
        id: "s1".into(),
        name: "OP1".into(),
        op_number: Some(1),
        machine: None,
        wcs: Wcs { origin: [0.0; 3], x_axis: [1.0, 0.0, 0.0], z_axis: [0.0, 0.0, 1.0], offset: WorkOffset::G54 },
        stock: Stock::Box { min: [0.0, 0.0, -20.0], max: [100.0, 50.0, 1.0], tenon: None },
        stock_rule: None,
        fixture_bodies: vec![],
        zero_from: None,
        made_by: None,
        offset_place: None,
        run_on: Vec::new(),
        run_order: Default::default(),
        workholding: vec![],
        fixture_links: vec![],
        stock_piece: None,
        stock_typed: None,
        copy_of: None,
        findings: vec![],
        part_bodies: vec![],
        operations: vec![],
        material: None,
        material_text: None,
    }
}

#[test]
fn generate_dispatches_and_names_what_is_not_built_yet() {
    let geo = Geometry { regions: vec![region(rect(0.0, 0.0, 100.0, 50.0), vec![])], holes: vec![], ..Default::default() };
    let p = passes(0.0, -5.0, 5.0, 4.0);
    let tp = generate(&K, &setup(), &op(Strategy::Pocket2d { faces: vec![], passes: p.clone(), rest: false }), &tool(), &geo).unwrap();
    assert_eq!((tp.operation.as_str(), tp.tool.as_str(), tp.spindle_rpm), ("op1", "t1", 8000.0));
    assert!(tp.moves.iter().all(|m| m.axis == [0.0, 0.0, 1.0]));
    // The post's approach goes to the first move's point: every toolpath starts with a rapid.
    assert_eq!(tp.moves[0].kind, MoveKind::Rapid);
    assert!(matches!(tp.moves[1].kind, MoveKind::Section { .. }));
    let face = generate(
        &K,
        &setup(),
        &op(Strategy::Face { passes: passes(1.0, 0.0, 1.0, 8.0), ends: None, finish_depth: 0.0, direction: Default::default(), outline: Vec::new(), boundary: None }),
        &tool(),
        &Geometry::default(),
    )
    .unwrap();
    assert_eq!(face.moves[0].kind, MoveKind::Rapid);
    let tp = generate(
        &K,
        &setup(),
        &op(Strategy::Adaptive2d {
            faces: vec![],
            passes: p.clone(),
            optimal_load: 1.0,
            from_outside: false,
            heavy_bite: Default::default(),
            rest: false,
            new_passes: false,
            corner_to_leave: None,
        }),
        &tool(),
        &geo,
    )
    .unwrap();
    assert_eq!(tp.moves[0].kind, MoveKind::Rapid);
    let e = generate(
        &K,
        &setup(),
        &op(Strategy::ThreadMill {
            holes: vec![],
            internal: true,
            pitch: 1.5,
            thread: None,
            hand: Default::default(),
            starts: 1,
            major_diameter: None,
            thread_depth: None,
            top: None,
            bottom: None,
            teeth_per_step: None,
            radial_passes: 1,
            spring_pass: false,
            direction: Default::default(),
            feed_at: Default::default(),
        }),
        &tool(),
        &geo,
    );
    // Thread milling is built: with no holes to thread there is nothing to cut.
    assert!(not_made(e).starts_with("Nothing cut: nothing is "));
    let engrave = Engrave {
        content: EngraveContent::Text { text: "A".into() },
        start: [0.0, 0.0],
        top: 0.0,
        face: None,
        height: 3.0,
        depth: 0.1,
        angle: 0.0,
        clearance: 2.0,
        sharp_corners: true,
    };
    let e = not_made(generate(&K, &setup(), &op(Strategy::Engrave(engrave)), &tool(), &geo));
    assert_eq!(e, "Nothing cut: this can't be made yet: engraving here (the engraving crate makes it)");
    // A tapered tool cuts nothing, naming it; a taper of exactly 0 is a straight tool.
    let mut tapered = tool();
    tapered.taper_angle = Some(1f64.to_radians());
    let e = generate(&K, &setup(), &op(Strategy::Pocket2d { faces: vec![], passes: passes(0.0, -5.0, 5.0, 4.0), rest: false }), &tapered, &geo);
    assert_eq!(not_made(e), "Nothing cut: tool 1 is tapered, and this toolpath needs a straight one");
    tapered.taper_angle = Some(0.0);
    assert!(
        generate(&K, &setup(), &op(Strategy::Pocket2d { faces: vec![], passes: passes(0.0, -5.0, 5.0, 4.0), rest: false }), &tapered, &geo).is_ok()
    );
    let mut with_preset =
        op(Strategy::Face { passes: passes(1.0, 0.0, 1.0, 8.0), ends: None, finish_depth: 0.0, direction: Default::default(), outline: Vec::new(), boundary: None });
    with_preset.preset = Some(3);
    assert!(not_made(generate(&K, &setup(), &with_preset, &tool(), &geo)).starts_with("Nothing cut: tool 1 no longer has the speeds and feeds"));
}

#[test]
fn adaptive_honours_a_set_helix_diameter_and_enters_by_helix_when_asked_from_outside() {
    let geo = Geometry { regions: vec![region(rect(0.0, 0.0, 100.0, 50.0), vec![])], holes: vec![], ..Default::default() };
    let p = passes(0.0, -5.0, 5.0, 4.0);
    // From outside with the stock given as a body: no box to enter beside yet, so it cuts what
    // the helix entry cuts, with one note saying why.
    let outside = Strategy::Adaptive2d {
        faces: vec![],
        passes: p.clone(),
        optimal_load: 1.0,
        from_outside: true,
        heavy_bite: Default::default(),
        rest: false,
        new_passes: false,
        corner_to_leave: None,
    };
    let inside = Strategy::Adaptive2d {
        faces: vec![],
        passes: p.clone(),
        optimal_load: 1.0,
        from_outside: false,
        heavy_bite: Default::default(),
        rest: false,
        new_passes: false,
        corner_to_leave: None,
    };
    let mut body = setup();
    body.stock = Stock::Body { body: "Stock".into(), also: Vec::new(), tenon: None };
    let a = generate(&K, &body, &op(outside), &tool(), &geo).unwrap();
    let b = generate(&K, &body, &op(inside), &tool(), &geo).unwrap();
    assert_eq!(a.moves, b.moves);
    assert_eq!(a.findings.len(), b.findings.len() + 1);
    assert!(matches!(&a.findings.last().unwrap().kind, FindingKind::Note { text, .. } if text.starts_with("Entered by helix")));
    // Not above the tool diameter (10), or above twice it (a core left uncut): refused.
    for bad in [f64::NAN, 10.0, 4.0, 20.5] {
        let mut q = p.clone();
        q.ramp_angle = Some(3f64.to_radians());
        q.helix_diameter = Some(bad);
        let s = Strategy::Adaptive2d {
            faces: vec![],
            passes: q,
            optimal_load: 1.0,
            from_outside: false,
            heavy_bite: Default::default(),
            rest: false,
            new_passes: false,
            corner_to_leave: None,
        };
        assert!(not_made(generate(&K, &setup(), &op(s), &tool(), &geo)).starts_with("Nothing cut: check the helix diameter"), "{bad}");
    }
    // A 16 mm hole with a 10 mm tool: the helix's centre path has radius 3.
    let mut q = p.clone();
    q.ramp_angle = Some(3f64.to_radians());
    q.helix_diameter = Some(16.0);
    let s = Strategy::Adaptive2d {
        faces: vec![],
        passes: q.clone(),
        optimal_load: 1.0,
        from_outside: false,
        heavy_bite: Default::default(),
        rest: false,
        new_passes: false,
        corner_to_leave: None,
    };
    let tp = generate(&K, &setup(), &op(s), &tool(), &geo).unwrap();
    let first_arc = tp.moves.iter().find_map(|m| match m.kind {
        MoveKind::Arc { center, .. } => Some(((m.to[0] - center[0]).hypot(m.to[1] - center[1]), center)),
        _ => None,
    });
    let (radius, _) = first_arc.unwrap();
    assert!((radius - 3.0).abs() < 1e-9, "{radius}");
    // Without a ramp angle the entry plunges and the helix diameter is not read.
    let mut plunge = q.clone();
    plunge.ramp_angle = None;
    plunge.helix_diameter = Some(19.0);
    let pieces =
        &adaptive::plan(&K, &geo.regions, Cutter { radius: 5.0, centre_cutting: None, corner: 0.0 }, 0.0, 1.0, None, Stop::NEVER).unwrap().pieces;
    let s = Strategy::Adaptive2d {
        faces: vec![],
        passes: plunge,
        optimal_load: 1.0,
        from_outside: false,
        heavy_bite: Default::default(),
        rest: false,
        new_passes: false,
        corner_to_leave: None,
    };
    assert!(generate(&K, &setup(), &op(s), &tool(), &geo).is_ok());
    assert!((pieces[0].helix - 2.5).abs() < 1e-12);
    // A set helix that doesn't fit is made smaller to fit, with a note, never the area left uncut
    // (George's screenshot 2026-12-09): a 19 mm wide strip leaves the centre 9 mm of room, and a
    // 19.5 mm hole needs a centre circle of radius 4.75 (9.5 across); a tenth less fits.
    let strip = [region(rect(0.0, 0.0, 19.0, 80.0), vec![])];
    let plan = adaptive::plan(&K, &strip, Cutter { radius: 5.0, centre_cutting: None, corner: 0.0 }, 0.0, 1.0, Some(4.75), Stop::NEVER).unwrap();
    assert!(plan.no_entry.is_empty() && (plan.pieces[0].helix - 4.275).abs() < 1e-12, "{plan:?}");
    let mut q = p.clone();
    q.ramp_angle = Some(3f64.to_radians());
    q.helix_diameter = Some(19.5);
    let s = Strategy::Adaptive2d {
        faces: vec![],
        passes: q,
        optimal_load: 1.0,
        from_outside: false,
        heavy_bite: Default::default(),
        rest: false,
        new_passes: false,
        corner_to_leave: None,
    };
    let strip_geo = Geometry { regions: strip.to_vec(), ..Default::default() };
    let tp = generate(&K, &setup(), &op(s), &tool(), &strip_geo).unwrap();
    assert!(!tp.moves.is_empty() && !tp.findings.iter().any(|f| matches!(f.kind, FindingKind::NoEntry { .. })), "{:?}", tp.findings);
    assert!(
        tp.findings.iter().any(|f| matches!(&f.kind, FindingKind::Note { text, lengths } if text.starts_with("Entry helix made smaller")
            && (lengths[0] - 18.55).abs() < 1e-9 && (lengths[1] - 19.5).abs() < 1e-9)),
        "{:?}",
        tp.findings
    );
    // A tool known not to cut at its centre keeps the helix it was given (Vera: a smaller orbit
    // can leave a post its dead centre rides down onto): the strip is left uncut and named.
    let core = Cutter { radius: 5.0, centre_cutting: Some(false), corner: 0.0 };
    let e = adaptive::plan(&K, &strip, core, 0.0, 1.0, Some(4.75), Stop::NEVER).unwrap_err();
    assert!(matches!(e, ToolpathError::NoEntry { helix_diameter, .. } if (helix_diameter - 19.5).abs() < 1e-9), "{e:?}");
    let mut q = p.clone();
    q.ramp_angle = Some(3f64.to_radians());
    q.helix_diameter = Some(19.5);
    let s = Strategy::Adaptive2d {
        faces: vec![],
        passes: q,
        optimal_load: 1.0,
        from_outside: false,
        heavy_bite: Default::default(),
        rest: false,
        new_passes: false,
        corner_to_leave: None,
    };
    let mut no_centre = tool();
    no_centre.centre_cutting = Some(false);
    // Its only piece has no entry, so nothing is cut: refused here, or (once every strategy goes
    // through) an empty toolpath; never a smaller helix.
    match generate(&K, &setup(), &op(s), &no_centre, &strip_geo) {
        Err(e) => assert!(matches!(e, ToolpathError::NoEntry { helix_diameter, .. } if (helix_diameter - 19.5).abs() < 1e-9), "{e:?}"),
        Ok(tp) => assert!(tp.moves.iter().all(|m| !matches!(m.kind, MoveKind::Arc { .. })), "{:?}", tp.findings),
    }
    // Even the smallest helix (a quarter of the tool radius, a 12.5 mm hole) needs 2.5 mm of
    // room: a 12 mm strip leaves 2, so that piece is left uncut, named by the smallest tried.
    let narrow = [region(rect(0.0, 0.0, 12.0, 80.0), vec![])];
    let e = adaptive::plan(&K, &narrow, Cutter { radius: 5.0, centre_cutting: None, corner: 0.0 }, 0.0, 1.0, Some(4.75), Stop::NEVER).unwrap_err();
    assert!(matches!(e, ToolpathError::NoEntry { helix_diameter, .. } if (helix_diameter - 12.5).abs() < 1e-9), "{e:?}");
}

#[test]
fn findings_named_again_on_each_level_are_listed_once() {
    use solidcraft_cam_model::Finding;
    let at = |x: f64, z: f64| [x, 0.0, z];
    let corner = |a: f64| FindingKind::CornerEngagement { angle: a.to_radians(), area: 1.0, bound_area: 1.0, limit: None };
    let over = |l: f64, mean: f64| FindingKind::EngagementOverLimit {
        angle: 2.0,
        limit: 0.6,
        length: l,
        mean: Some(mean),
        load: Some(1.0),
        spots: 1,
        longest: 0.0,
    };
    let levels = vec![
        Finding { at: at(10.0, -2.0), kind: corner(60.0) },
        Finding { at: at(30.0, -2.0), kind: corner(45.0) },
        Finding { at: at(50.0, -2.0), kind: over(2.0, 1.0) },
        Finding { at: at(10.0, -4.0), kind: corner(75.0) },
        Finding { at: at(30.0, -4.0), kind: corner(45.0) },
        Finding { at: at(50.0, -4.0), kind: over(6.0, 1.4) },
        Finding { at: at(70.0, -4.0), kind: FindingKind::NoEntry { helix_diameter: 12.5 } },
        // A lower floor left uncut at the same spot is another area: kept (Vera).
        Finding { at: at(70.0, -6.0), kind: FindingKind::NoEntry { helix_diameter: 12.5 } },
    ];
    let once = adaptive::across_levels(levels);
    assert_eq!(once.len(), 5, "{once:?}");
    assert!(matches!(once[0].kind, FindingKind::CornerEngagement { angle, .. } if (angle - 75f64.to_radians()).abs() < 1e-12));
    assert!(matches!(once[2].kind, FindingKind::EngagementOverLimit { length, mean: Some(m), .. } if (length - 8.0).abs() < 1e-12 && (m - 1.3).abs() < 1e-12));
    // The two stretches are counted, with the longer one, so short bites read as short.
    assert!(matches!(once[2].kind, FindingKind::EngagementOverLimit { spots: 2, longest, .. } if (longest - 6.0).abs() < 1e-12), "{:?}", once[2]);
    let folded = FindingKind::EngagementOverLimit { angle: 2.5, limit: 0.6, length: 9.0, mean: None, load: None, spots: 3, longest: 6.0 };
    let mixed = adaptive::grouped(vec![
        Finding { at: at(1.0, -2.0), kind: over(1.5, 1.0) },
        Finding { at: at(2.0, -2.0), kind: folded },
        Finding { at: at(3.0, -2.0), kind: over(2.0, 1.0) },
    ]);
    assert_eq!((mixed.len(), mixed[0].at), (1, at(2.0, -2.0)), "the worst stretch's place");
    let FindingKind::EngagementOverLimit { spots, longest, length, .. } = mixed[0].kind else { panic!("{mixed:?}") };
    assert!(spots == 5 && (longest - 6.0).abs() < 1e-12 && (length - 12.5).abs() < 1e-12, "{mixed:?}");
}

/// The four parts the rounded fronts were measured on (`Plan - 2D adaptive rounded fronts`):
/// square 40, 100 x 50, an L of two 50 x 20 arms, and 60 x 40 round a 12 mm island.
fn rounded_front_parts() -> Vec<(&'static str, Vec<Region2>)> {
    let l_shape = K
        .region_boolean(
            &[region(rect(0.0, 0.0, 50.0, 20.0), vec![])],
            &[region(rect(0.0, 0.0, 20.0, 50.0), vec![])],
            solidcraft_kernel_api::BoolOp::Union,
            1e-6,
        )
        .unwrap();
    vec![
        ("square", vec![region(rect(0.0, 0.0, 40.0, 40.0), vec![])]),
        ("100 x 50", vec![region(rect(0.0, 0.0, 100.0, 50.0), vec![])]),
        ("L", l_shape),
        ("island", vec![region(rect(0.0, 0.0, 60.0, 40.0), vec![circle(v(30.0, 20.0), 6.0)])]),
    ]
}

#[test]
fn adaptive_rounded_fronts_keep_the_walls_within_the_limit() {
    // Before the rounded fronts, a front met a wall at a sharp left turn and the tool there
    // engaged the limit plus that turn: 78.7 deg on the square, 102 on 100 x 50 (r 5, ae 1, limit
    // acos(0.8) = 36.87 deg). The acceptance (Vera, on the plan): nothing unreached, and outside
    // the corner zones the worst engagement within max(0.5 deg, 5%) of the limit.
    let (r, ae) = (5.0, 1.0);
    let limit = engagement::side_cut_angle(ae, r);
    let tol = 0.5f64.to_radians().max(0.05 * limit);
    for (name, floor) in rounded_front_parts() {
        let t = std::time::Instant::now();
        let plan =
            adaptive::plan_with(&K, &floor, Cutter { radius: r, centre_cutting: None, corner: 0.0 }, 0.0, ae, None, adaptive::FrontStyle::Rounded, Stop::NEVER)
                .unwrap();
        let took = t.elapsed().as_secs_f64();
        let found = adaptive::findings(&K, &floor, &plan, r, ae, 0.0, Stop::NEVER).unwrap();
        assert!(plan.no_entry.is_empty() && plan.pieces.iter().all(|p| p.unreached.is_none()), "{name}: {found:?}");
        assert!(!found.iter().any(|f| matches!(f.kind, FindingKind::Unreached | FindingKind::NoEntry { .. })), "{name}");
        let worst = found
            .iter()
            .filter_map(|f| match f.kind {
                FindingKind::EngagementOverLimit { angle, .. } => Some(angle),
                _ => None,
            })
            .fold(limit, f64::max);
        let fronts: usize = plan.pieces.iter().map(|p| p.fronts.len()).sum();
        let path: f64 =
            plan.pieces.iter().flat_map(|p| p.fronts.iter().flat_map(|f| &f.chains).chain(&p.ring)).flat_map(|c| &c.segs).map(|s| s.length()).sum();
        eprintln!("{name}: planned in {took:.1} s, {fronts} fronts, {path:.0} mm of cut; worst outside the corners {:.2} deg", worst.to_degrees());
        assert!(worst <= limit + tol, "{name}: {} deg", worst.to_degrees());
    }
}

/// The sharp turns of `moves` between two cutting moves on the level `z`, in radians: the turn
/// from each cut's end direction to the next cut's start direction.
fn sharp_cut_turns(moves: &[Move], z: f64, sharper_than: f64) -> Vec<([f64; 3], f64)> {
    let dir = |m: &Move, from: [f64; 3], at_end: bool| -> Vec2 {
        let p = if at_end { m.to } else { from };
        match m.kind {
            MoveKind::Arc { center, ccw, .. } => {
                let (dx, dy) = (p[0] - center[0], p[1] - center[1]);
                if ccw { v(-dy, dx) } else { v(dy, -dx) }
            }
            _ => v(m.to[0] - from[0], m.to[1] - from[1]),
        }
    };
    let mut out = Vec::new();
    let mut at = [0.0, 0.0, 0.0];
    let mut last: Option<(Vec2, solidcraft_cam_model::ShownMove)> = None;
    for m in moves {
        if matches!(m.kind, MoveKind::Section { .. }) {
            continue;
        }
        let role = m.shown_role(at);
        let on = (at[2] - z).abs() < 1e-9 && (m.to[2] - z).abs() < 1e-9 && (m.to[0] - at[0]).hypot(m.to[1] - at[1]) > 1e-6;
        if on && role == solidcraft_cam_model::ShownMove::Cut {
            if let Some((d0, solidcraft_cam_model::ShownMove::Cut)) = last {
                let d1 = dir(m, at, false);
                let turn = d0.cross(d1).atan2(d0.dot(d1)).abs();
                if turn > sharper_than {
                    out.push((at, turn));
                }
            }
            last = Some((dir(m, at, true), role));
        } else {
            last = Some((v(0.0, 0.0), role));
        }
        at = m.to;
    }
    out
}

#[test]
fn adaptive_from_outside_the_stock_rounds_the_corners_it_follows() {
    // George 2026-12-11: entering from outside, today's passes followed the stock's sharp
    // corners, and a sharp corner makes the control slow down. A 100 x 60 block round a
    // 20 x 20 square boss, a 6 mm tool coming down in the air beside it: no two cutting moves
    // meet at a turn sharper than 20 degrees; the corners are round (a quarter of the tool's
    // diameter) instead. Today's code turns 90 degrees at every corner of every pass.
    let r = 3.0;
    let stock = rect(0.0, 0.0, 100.0, 60.0);
    let boss = rect(40.0, 20.0, 60.0, 40.0);
    let floor = vec![region(rect(-r - 4.0, -r - 4.0, 100.0 + r + 4.0, 60.0 + r + 4.0), vec![boss.clone()])];
    let tc = offset_regions(&K, &floor, -r).unwrap();
    let air = vec![region(rect(-4.0, -4.0, 104.0, 64.0), vec![rect(-r - 0.01, -r - 0.01, 100.0 + r + 0.01, 60.0 + r + 0.01)])];
    let air = offset_regions(&K, &air, -0.001).unwrap();
    let material = vec![region(stock, vec![boss])];
    let feeds =
        Feeds { spindle_rpm: 8000.0, cutting: 1000.0, plunge: 300.0, ramp: 500.0, coolant: Coolant::Flood, feed_plane: None, light_cuts: 1.5, both_ways: false, link: None };
    let entry = adaptive::Entry { from: 0.0, ramp_angle: None, helix_diameter: None, retract_height: 5.0, clearance_height: 15.0, radial_stock: 0.0 };
    let (moves, _) = adaptive::clear_level_air(
        &K,
        adaptive::Area::ToolCentre(&tc),
        Some(&material),
        Cutter { radius: r, centre_cutting: None, corner: 0.0 },
        -2.0,
        1.2,
        &feeds,
        &entry,
        adaptive::FrontStyle::default(),
        Stop::NEVER,
        &|_| {},
        None,
        Some(&air),
    )
    .unwrap();
    assert!(shown(&moves).iter().any(|(k, _)| *k == solidcraft_cam_model::ShownMove::Cut));
    // Over the stock (the tool-centre region's own outer edge lies out in the air), and away
    // from the boss, where a front meets the boss's wall at whatever angle it comes in.
    // Since George's card (2026-12-16) the passes round the boss are blended in a band one tool
    // diameter and two stepovers wide; the open stock's passes stop at its edge.
    let band = 2.0 * r + 2.0 * 1.2;
    let off_boss = |p: [f64; 3]| (p[0] - 50.0).abs().max((p[1] - 30.0).abs()) > 10.0 + r + band + 1.0;
    let sharp: Vec<_> = sharp_cut_turns(&moves, -2.0, 20f64.to_radians())
        .into_iter()
        .filter(|(p, _)| p[0] > 0.0 && p[0] < 100.0 && p[1] > 0.0 && p[1] < 60.0 && off_boss(*p))
        .collect();
    assert!(sharp.is_empty(), "{} sharp turns, first {:?}", sharp.len(), sharp.first());
}

#[test]
fn adaptive_each_front_holds_the_last_and_lies_within_its_width_of_it() {
    // The floor-coverage lemma's two conditions on every front: F(k) inside F(k+1), and F(k+1)
    // inside F(k) grown by the front's width (a micron of slack, so the kernel meets no
    // coincident edges), within the piece, both exactly by booleans; where the kernel refuses to
    // grow F(k), the second by distance instead.
    let (r, ae) = (5.0, 1.0);
    for (name, floor) in rounded_front_parts().into_iter().filter(|(n, _)| *n != "100 x 50") {
        let plan =
            adaptive::plan_with(&K, &floor, Cutter { radius: r, centre_cutting: None, corner: 0.0 }, 0.0, ae, None, adaptive::FrontStyle::Rounded, Stop::NEVER)
                .unwrap();
        let (mut checked, mut refused) = (0, Vec::new());
        for piece in &plan.pieces {
            let piece_region = std::slice::from_ref(&piece.region);
            let mut last = vec![region(circle(piece.centre, piece.helix), vec![])];
            for (k, front) in piece.fronts.iter().enumerate() {
                // A front reaches past the stepover only by the thin walls it takes with it.
                assert!(front.width > 0.0 && front.width <= ae * (1.0 + adaptive::THIN_WALL) + 1e-12, "{name} front {k}: width {}", front.width);
                let both = K.region_boolean(&front.region, &last, solidcraft_kernel_api::BoolOp::Union, 1e-6).unwrap();
                let a = area(&front.region);
                assert!(area(&both) - a <= 1e-6 * a, "{name} front {k} lost {} mm2 of the last", area(&both) - a);
                // A little more slack where the kernel refuses edges touching to rounding; a
                // front whose last the kernel cannot grow at all is counted, and must stay rare.
                let beyond = [1e-6, 1e-5, 1e-4, 1e-3].iter().find_map(|slack| {
                    let reach = offset_regions(&K, &last, front.width + slack).ok()?;
                    let reach = K.region_boolean(&reach, piece_region, solidcraft_kernel_api::BoolOp::Intersect, 1e-6).ok()?;
                    K.region_boolean(&front.region, &reach, solidcraft_kernel_api::BoolOp::Cut, 1e-6).ok()
                });
                match beyond {
                    Some(beyond) => {
                        assert!(area(&beyond) <= 1e-6 * a, "{name} front {k} reaches {} mm2 past its width", area(&beyond));
                        checked += 1;
                    }
                    None => {
                        // Then by the distance from the last front, which is 1-Lipschitz: at
                        // samples 0.02 apart along the front's boundary within the width, it is
                        // within the width plus 0.01 between them (the farthest point of a region
                        // from another lies on its boundary).
                        let last_segs: Vec<Seg2> = last.iter().flat_map(|r| r.loops()).flat_map(|l| l.segs.iter().copied()).collect();
                        for s in front.region.iter().flat_map(|r| r.loops()).flat_map(|l| l.segs.iter()) {
                            let n = (s.length() / 0.02).ceil().max(1.0) as usize;
                            for i in 0..=n {
                                let p = s.point_at(i as f64 / n as f64);
                                let inside = last.iter().any(|r| K.region_place(r, p).unwrap() != RegionPlace::Outside);
                                let d = last_segs.iter().map(|q| q.distance_to(p)).fold(f64::INFINITY, f64::min);
                                assert!(inside || d <= front.width + 1e-6, "{name} front {k}: {p:?} is {d} from the last front");
                            }
                        }
                        refused.push(k);
                    }
                }
                last = front.region.clone();
            }
        }
        eprintln!("{name}: {checked} fronts checked within their width by booleans, {refused:?} by distance (the kernel refused the booleans)");
        assert!(refused.len() * 5 <= checked, "{name}: refused on {refused:?}");
    }
}

#[test]
fn adaptive_rounded_fronts_have_no_left_turn_tighter_than_their_rounding() {
    // Vera's first note on the plan: uniting each front with the last adds nothing but where the
    // rounding changed. A front is the new core grown by its rounding (open at it: shrunk by it
    // and grown back it is unchanged) united with the last, so what of it is tighter than its
    // rounding can only be what the last front already had: that area never grows, and it is
    // nothing while the rounding has not risen.
    let (r, ae) = (5.0, 1.0);
    // A hair smaller rounding where the kernel refuses edges touching to rounding.
    let tight = |f: &[Region2], rho: f64| {
        [1.0, 1.0 - 1e-6, 1.0 - 1e-4]
            .iter()
            .find_map(|s| Some(area(f) - area(&offset_regions(&K, &offset_regions(&K, f, -rho * s).ok()?, rho * s).ok()?)))
            .unwrap_or_else(|| panic!("the kernel refused to open a front at {rho}"))
    };
    for (name, floor) in rounded_front_parts().into_iter().filter(|(n, _)| *n == "square" || *n == "L") {
        let plan =
            adaptive::plan_with(&K, &floor, Cutter { radius: r, centre_cutting: None, corner: 0.0 }, 0.0, ae, None, adaptive::FrontStyle::Rounded, Stop::NEVER)
                .unwrap();
        let fronts = &plan.pieces[0].fronts;
        let mut rounded = 0;
        let mut lowest = f64::INFINITY;
        for k in 1..fronts.len() {
            let rho = fronts[k].rounding;
            if rho <= 0.0 {
                continue;
            }
            let a = area(&fronts[k].region);
            let now = tight(&fronts[k].region, rho);
            let before = tight(&fronts[k - 1].region, rho);
            // Each opening is a chain of booleans on a few hundred edges: a hundred-thousandth of
            // the front's area is their rounding (about 0.005 mm2 on the L).
            let tol = 1e-5 * a;
            assert!(now <= before.max(0.0) + tol, "{name} front {k}: {now} mm2 tighter than {rho}, the last front {before}");
            if rho <= lowest {
                assert!(now <= tol, "{name} front {k}: {now} mm2 tighter than {rho}");
            }
            lowest = lowest.min(rho);
            rounded += 1;
        }
        assert!(rounded > 10, "{name}: {rounded} rounded fronts");
    }
}

#[test]
fn adaptive_sharp_fronts_are_the_default() {
    // The fronts before the rounded-fronts plan, the default (George's pick), the rounded ones an option: no front rounded, the square
    // cleared with nothing unreached, and its walls over the limit as before (the turn adds to it).
    let floor = [region(rect(0.0, 0.0, 40.0, 40.0), vec![])];
    let (r, ae) = (5.0, 1.0);
    let plan = adaptive::plan(&K, &floor, Cutter { radius: r, centre_cutting: None, corner: 0.0 }, 0.0, ae, None, Stop::NEVER).unwrap();
    assert!(plan.pieces[0].fronts.iter().all(|f| f.rounding == 0.0));
    assert!(plan.pieces[0].unreached.is_none());
    let limit = engagement::side_cut_angle(ae, r);
    let found = adaptive::findings(&K, &floor, &plan, r, ae, 0.0, Stop::NEVER).unwrap();
    let worst = found
        .iter()
        .filter_map(|f| match f.kind {
            FindingKind::EngagementOverLimit { angle, .. } => Some(angle),
            _ => None,
        })
        .fold(0.0, f64::max);
    assert!(worst > limit + 20f64.to_radians(), "{}", worst.to_degrees());
    let mut p = passes(0.0, -3.0, 3.0, 1.0);
    p.ramp_angle = Some(3f64.to_radians());
    let (sharp, _) = adaptive::adaptive(&K, &floor, Cutter { radius: r, centre_cutting: None, corner: 0.0 }, &p, ae, &feeds(), Stop::NEVER).unwrap();
    let (rounded, _) =
        adaptive::adaptive_with(&K, &floor, Cutter { radius: r, centre_cutting: None, corner: 0.0 }, &p, ae, &feeds(), adaptive::FrontStyle::Rounded, Stop::NEVER)
            .unwrap();
    assert!(!sharp.is_empty() && sharp != rounded);
}

/// How far `p` is from the plan path of the feed move `m` that starts at `from`.
fn distance_to_move(from: [f64; 3], m: &Move, p: Vec2) -> f64 {
    let (a, b) = (Vec2::new(from[0], from[1]), Vec2::new(m.to[0], m.to[1]));
    match m.kind {
        MoveKind::Arc { center, ccw, .. } => {
            let c = Vec2::new(center[0], center[1]);
            let r = a.dist(c);
            let (sa, sb, sp) = ((a - c).angle(), (b - c).angle(), (p - c).angle());
            let sweep = if ccw { (sb - sa).rem_euclid(TAU) } else { (sa - sb).rem_euclid(TAU) };
            let sweep = if sweep < 1e-12 { TAU } else { sweep };
            let along = if ccw { (sp - sa).rem_euclid(TAU) } else { (sa - sp).rem_euclid(TAU) };
            if along <= sweep { (p.dist(c) - r).abs() } else { p.dist(a).min(p.dist(b)) }
        }
        _ => Seg2::Line { a, b }.distance_to(p),
    }
}

#[test]
fn adaptive_slows_the_feed_only_where_the_bite_goes_over_the_limit() {
    // George (2026-12-05): adjust only the spots that need it. Where a sample's engagement is over
    // the limit (by more than the tolerance), the feed of the cut through it is at most
    // limit / angle of the cutting feed (or the floor); and the floor cuts take at most a quarter
    // longer.
    for floor in [
        vec![region(rect(0.0, 0.0, 40.0, 40.0), vec![])],
        vec![region(rect(0.0, 0.0, 60.0, 40.0), vec![Loop2::circle(Vec2::new(30.0, 20.0), 6.0).reversed()])],
    ] {
        let (r, ae) = (5.0, 1.0);
        let mut p = passes(0.0, -3.0, 3.0, 1.0);
        p.ramp_angle = Some(3f64.to_radians());
        let f = feeds();
        // The sharp fronts. Light cuts go faster ([`adaptive::FEED_UP_MAX`]), on every style
        // since George's "undo that" (2026-12-16).
        let sharp = adaptive::FrontStyle::Sharp;
        let (moves, _) = adaptive::adaptive_with(&K, &floor, Cutter { radius: r, centre_cutting: None, corner: 0.0 }, &p, ae, &f, sharp, Stop::NEVER).unwrap();
        let plan = adaptive::plan_with(&K, &floor, Cutter { radius: r, centre_cutting: None, corner: 0.0 }, 0.0, ae, None, sharp, Stop::NEVER).unwrap();
        let limit = engagement::side_cut_angle(ae, r);
        // The feed moves on the floor, each with its start.
        let mut cuts: Vec<([f64; 3], &Move)> = Vec::new();
        let mut at: Option<[f64; 3]> = None;
        for m in &moves {
            if let (Some(from), MoveKind::Linear | MoveKind::Arc { .. }) = (at, &m.kind)
                && (from[2] + 3.0).abs() < 1e-9
                && (m.to[2] + 3.0).abs() < 1e-9
            {
                cuts.push((from, m));
            }
            if !matches!(m.kind, MoveKind::Section { .. }) {
                at = Some(m.to);
            }
        }
        let (mut over, mut slow_time, mut full_time) = (0, 0.0, 0.0);
        for (from, m) in &cuts {
            let len = Vec2::new(from[0], from[1]).dist(Vec2::new(m.to[0], m.to[1]));
            // Links over cut floor run at the link feed (George 2026-12-22), and so do the arcs
            // easing out of a pass and into the next over it; stepping into the stock they run at
            // the cutting feed, or slower where that bites more than the load.
            use solidcraft_cam_model::MoveRole::{LeadIn, LeadOut, Link};
            if matches!(m.role, Link | LeadIn | LeadOut) {
                let slowed = m.feed >= adaptive::SLOW_MIN * f.cutting - 1e-9 && m.feed <= f.cutting + 1e-9;
                assert!((m.feed - adaptive::link_feed(f.cutting)).abs() < 1e-9 || slowed, "{}", m.feed);
                continue;
            }
            assert!(m.feed >= adaptive::SLOW_MIN * f.cutting - 1e-9 && m.feed <= adaptive::link_feed(f.cutting) + 1e-9, "{}", m.feed);
            full_time += len / f.cutting;
            slow_time += len / m.feed;
        }
        for piece in &plan.pieces {
            for s in adaptive::measure(&K, &floor, piece, r, adaptive::sample_spacing(r), Stop::NEVER).unwrap() {
                if s.angle <= limit + adaptive::slow_tolerance(limit) {
                    continue;
                }
                over += 1;
                let bound = (limit / s.angle).max(adaptive::SLOW_MIN) * f.cutting + 1e-9;
                let through: Vec<f64> = cuts.iter().filter(|(from, m)| distance_to_move(*from, m, s.at) <= 1e-6).map(|(_, m)| m.feed).collect();
                assert!(!through.is_empty(), "no cut through {:?}", s.at);
                assert!(through.iter().any(|&feed| feed <= bound), "{:?} at {:.1} deg cut at {through:?}, bound {bound}", s.at, s.angle.to_degrees());
            }
        }
        assert!(over > 0, "the sharp fronts go over the limit at the walls");
        // Measured 2026-12-05: the floor cuts take 4% (square) and 20% (island) longer; with the
        // links and ramps the whole cycle 2% and 9% (the plan's budget is 15%).
        assert!(slow_time < 1.25 * full_time, "{slow_time} min vs {full_time} min at the cutting feed");
    }
}

#[test]
fn adaptive_heavy_bite_picks_slowed_fast_fronts_or_even_bite_fronts() {
    // George (2026-12-06): "choose either". SlowFeed (the default) is the feed slowed over the
    // heavy spots, cut in passes grown from the entry since George 2026-12-16 ("cut like
    // Fusion", his card; blended passes for a few hours before that); EvenBite is the rounded
    // fronts. Each matches adaptive_with in that style, and each names its spots as findings.
    let floor = vec![region(rect(0.0, 0.0, 40.0, 40.0), vec![])];
    let geo = Geometry { regions: floor.clone(), holes: vec![], ..Default::default() };
    let mut p = passes(0.0, -3.0, 3.0, 1.0);
    p.ramp_angle = Some(3f64.to_radians());
    let run = |heavy_bite: HeavyBite| {
        let s = Strategy::Adaptive2d {
            faces: vec![],
            passes: p.clone(),
            optimal_load: 1.0,
            from_outside: false,
            heavy_bite,
            rest: false,
            new_passes: false,
            corner_to_leave: None,
        };
        generate(&K, &setup(), &op(s), &tool(), &geo).unwrap()
    };
    let (slow, even) = (run(HeavyBite::SlowFeed), run(HeavyBite::EvenBite));
    assert_eq!(HeavyBite::default(), HeavyBite::SlowFeed);
    let cutter = Cutter { radius: tool().diameter / 2.0, centre_cutting: None, corner: 0.0 };
    for (tp, style) in [(&slow, adaptive::FrontStyle::Sharp), (&even, adaptive::FrontStyle::Rounded)] {
        let (moves, _) = adaptive::adaptive_with(&K, &floor, cutter, &p, 1.0, &feeds(), style, Stop::NEVER).unwrap();
        let cuts = |ms: &[Move]| ms.iter().filter(|m| matches!(m.kind, MoveKind::Linear | MoveKind::Arc { .. })).count();
        assert_eq!(cuts(&tp.moves), cuts(&moves), "{style:?}");
    }
    assert!(slow.moves.iter().any(|m| matches!(m.kind, MoveKind::Linear | MoveKind::Arc { .. }) && m.feed < feeds().cutting - 1e-9));
    assert!(slow.moves.len() != even.moves.len());
    // No blending asked, so no note that it fell back.
    assert!(!format!("{:?}", slow.findings).contains("not blended passes"));
}

#[test]
fn adaptive_clear_level_is_one_level_of_adaptive_from_a_floor_or_a_tool_centre_region() {
    // For 3D adaptive roughing: one slice at z, coming down from `from`. From the floor it is
    // adaptive_with's single level; from the tool-centre region (the floor offset by r, as is)
    // the same cut; a material that is a superset only slows, never moves, the path.
    let floor = vec![region(rect(0.0, 0.0, 40.0, 30.0), vec![])];
    let (r, ae) = (5.0, 1.0);
    let cutter = Cutter { radius: r, centre_cutting: None, corner: 0.0 };
    let mut p = passes(0.0, -3.0, 3.0, ae);
    p.ramp_angle = Some(3f64.to_radians());
    let entry = adaptive::Entry {
        from: 0.0,
        ramp_angle: p.ramp_angle,
        helix_diameter: None,
        retract_height: p.retract_height,
        clearance_height: p.clearance_height,
        radial_stock: 0.0,
    };
    let style = adaptive::FrontStyle::Sharp;
    let (whole, whole_found) = adaptive::adaptive_with(&K, &floor, cutter, &p, ae, &feeds(), style, Stop::NEVER).unwrap();
    let (from_floor, floor_found) =
        adaptive::clear_level(&K, adaptive::Area::Floor(&floor), None, cutter, -3.0, ae, &feeds(), &entry, style, Stop::NEVER).unwrap();
    assert_eq!(whole, from_floor);
    assert_eq!(whole_found, floor_found);
    let centres = offset_regions(&K, &floor, -r).unwrap();
    // Measured against the same material it is the same cut; without one, the material is the
    // tool-centre region grown by r (here the floor with its corners rounded), so only the
    // slowed spans in the corners differ, never the plan.
    let (from_centres, _) =
        adaptive::clear_level(&K, adaptive::Area::ToolCentre(&centres), Some(&floor), cutter, -3.0, ae, &feeds(), &entry, style, Stop::NEVER)
            .unwrap();
    let xyz = |ms: &[Move]| ms.iter().map(|m| m.to).collect::<Vec<_>>();
    assert_eq!(xyz(&from_centres).len(), xyz(&whole).len());
    for (a, b) in xyz(&from_centres).iter().zip(xyz(&whole).iter()) {
        assert!((0..3).all(|i| (a[i] - b[i]).abs() < 1e-6), "{a:?} vs {b:?}");
    }
    let (rounded, _) =
        adaptive::clear_level(&K, adaptive::Area::ToolCentre(&centres), None, cutter, -3.0, ae, &feeds(), &entry, style, Stop::NEVER).unwrap();
    let slowed = |ms: &[Move]| ms.iter().filter(|m| m.feed > 0.0 && m.feed < feeds().cutting - 1e-9).count();
    assert!(!rounded.is_empty() && slowed(&rounded) <= slowed(&whole));
    // Material only on the left half: the same path, the right half never slowed (its light
    // cuts may go faster: George 2026-12-16, on every Adaptive).
    let left = vec![region(rect(-1.0, -1.0, 20.0, 31.0), vec![])];
    let (on_left, _) =
        adaptive::clear_level(&K, adaptive::Area::Floor(&floor), Some(&left), cutter, -3.0, ae, &feeds(), &entry, style, Stop::NEVER).unwrap();
    // The same path: slowed and sped-up spans only split moves, so every point of the cut on the
    // left-only material lies on a move of the whole cut, in order.
    let on_move = |q: [f64; 3], from: [f64; 3], m: &Move| -> bool {
        if (q[2] - m.to[2]).abs() > 1e-9 || (q[2] - from[2]).abs() > 1e-9 && !matches!(m.kind, MoveKind::Linear | MoveKind::Rapid) {
            return (0..3).all(|i| (q[i] - m.to[i]).abs() < 1e-9);
        }
        match m.kind {
            MoveKind::Arc { center, .. } => {
                let rr = v(m.to[0], m.to[1]).dist(v(center[0], center[1]));
                (v(q[0], q[1]).dist(v(center[0], center[1])) - rr).abs() < 1e-6
            }
            _ => Seg2::Line { a: v(from[0], from[1]), b: v(m.to[0], m.to[1]) }.distance_to(v(q[0], q[1])) < 1e-6,
        }
    };
    let mut k = 0;
    let mut at = [f64::NAN; 3];
    for q in xyz(&on_left) {
        while k < whole.len() && !(at[0].is_finite() && on_move(q, at, &whole[k])) && !(0..3).all(|i| (q[i] - whole[k].to[i]).abs() < 1e-9) {
            if !matches!(whole[k].kind, MoveKind::Section { .. }) {
                at = whole[k].to;
            }
            k += 1;
        }
        assert!(k < whole.len(), "{q:?} is not on the whole cut");
    }
    assert!(slowed(&on_left) <= slowed(&whole) && slowed(&whole) > 0);
    // A level above where it comes down from is refused.
    let mut high = entry;
    high.from = -4.0;
    assert!(matches!(
        adaptive::clear_level(&K, adaptive::Area::Floor(&floor), None, cutter, -3.0, ae, &feeds(), &high, style, Stop::NEVER),
        Err(ToolpathError::Parameter { .. })
    ));
}

/// Material left as fixed sections, for the rest-machining tests.
struct Left(Vec<Region2>);

impl solidcraft_cam_toolpath::remaining::Remaining for Left {
    fn section(&self, _low: f64, _high: f64, _tol: f64) -> Result<Vec<Region2>, String> {
        Ok(self.0.clone())
    }
    fn top(&self) -> Option<f64> {
        (!self.0.is_empty()).then_some(0.0)
    }
}

#[test]
fn rest_clears_only_where_the_cutter_could_touch_material_left() {
    use solidcraft_cam_toolpath::remaining::{Nothing, Remaining, section_of, to_clear};
    // Tool-centre area 0..60 x 0..40; material left only in the corner 0..10 x 0..10. A cutter of
    // radius 5 standing anywhere within 5 of that corner could touch it: the area to clear is the
    // corner grown by 5 (a rounded square), cut by the area.
    let centres = vec![region(rect(0.0, 0.0, 60.0, 40.0), vec![])];
    let left = Left(vec![region(rect(0.0, 0.0, 10.0, 10.0), vec![])]);
    let got = to_clear(&K, &centres, &section_of(&left, 0.0, 1.0, 0.01).unwrap(), 5.0).unwrap();
    // (10 + 5)² less the outer rounded corner's missing quarter (5² - pi 5²/4) on the far corner;
    // the near sides are cut off by the area.
    let want = 15.0 * 15.0 - (25.0 - PI * 25.0 / 4.0);
    assert!((area(&got) - want).abs() < 1e-6, "area {} want {want}", area(&got));
    // No material: nothing to clear. Bad values are refused by name.
    assert!(to_clear(&K, &centres, &section_of(&Nothing, 0.0, 1.0, 0.01).unwrap(), 5.0).unwrap().is_empty());
    assert!(Nothing.top().is_none() && left.top() == Some(0.0));
    for (low, high, tol) in [(f64::NAN, 1.0, 0.01), (0.0, f64::INFINITY, 0.01), (2.0, 1.0, 0.01), (0.0, 1.0, 0.0), (0.0, 1.0, f64::INFINITY)] {
        assert!(matches!(section_of(&left, low, high, tol), Err(ToolpathError::Parameter { .. })), "{low} {high} {tol}");
    }
    for r in [-1.0, f64::INFINITY, f64::NAN] {
        assert!(matches!(to_clear(&K, &centres, &left.0, r), Err(ToolpathError::Parameter { .. })), "{r}");
    }
    // A section that can't be read is an error naming it, never "nothing left".
    struct Broken;
    impl Remaining for Broken {
        fn section(&self, _low: f64, _high: f64, _tol: f64) -> Result<Vec<Region2>, String> {
            Err("no stock".into())
        }
        fn top(&self) -> Option<f64> {
            None
        }
    }
    assert!(matches!(section_of(&Broken, 0.0, 1.0, 0.01), Err(ToolpathError::Remaining(_))));
}

/// Lifts (moves up to the retract height) and a cycle estimate (feed lengths over their feeds,
/// rapids free) of a toolpath.
fn lifts_and_minutes(moves: &[Move], retract: f64) -> (usize, f64) {
    let mut at = [f64::NAN; 3];
    let (mut lifts, mut minutes) = (0, 0.0);
    for m in moves {
        match m.kind {
            MoveKind::Rapid if (m.to[2] - retract).abs() < 1e-9 && at[2] < retract - 1e-9 => lifts += 1,
            MoveKind::Linear | MoveKind::Arc { .. } if at[0].is_finite() && m.feed > 0.0 => minutes += move_length(at, m) / m.feed,
            _ => {}
        }
        if !matches!(m.kind, MoveKind::Section { .. }) {
            at = m.to;
        }
    }
    (lifts, minutes)
}

fn reference_floors() -> Vec<(&'static str, Vec<Region2>)> {
    let l_shape = K
        .region_boolean(
            &[region(rect(0.0, 0.0, 50.0, 20.0), vec![])],
            &[region(rect(0.0, 0.0, 20.0, 50.0), vec![])],
            solidcraft_kernel_api::BoolOp::Union,
            1e-6,
        )
        .unwrap();
    vec![
        ("square", vec![region(rect(0.0, 0.0, 40.0, 40.0), vec![])]),
        ("round", vec![region(circle(v(0.0, 0.0), 20.0), vec![])]),
        ("island", vec![region(rect(0.0, 0.0, 60.0, 40.0), vec![circle(v(30.0, 20.0), 6.0)])]),
        ("L", l_shape),
        ("two", vec![region(rect(0.0, 0.0, 30.0, 30.0), vec![]), region(rect(50.0, 0.0, 80.0, 30.0), vec![])]),
    ]
}

#[test]
fn a_link_round_an_inside_corner_goes_by_the_corner() {
    // An L of tool centres: from (15, 5) to (5, 15) the straight link touches the inside corner
    // (10, 10), so the route goes by that corner moved TOL_LINK into the region along its
    // bisector: (10 - d, 10 - d), d = TOL_LINK / sqrt 2, length 2 sqrt((5 + d)^2 + (5 - d)^2).
    let l = [region(Loop2::polygon(&[v(0.0, 0.0), v(20.0, 0.0), v(20.0, 10.0), v(10.0, 10.0), v(10.0, 20.0), v(0.0, 20.0)]), vec![])];
    let (a, b) = (v(15.0, 5.0), v(5.0, 15.0));
    let pts = link::route(&K, &l, None, a, b, 100.0).unwrap().unwrap();
    let d = link::TOL_LINK / 2f64.sqrt();
    assert_eq!(pts.len(), 2, "{pts:?}");
    assert!(pts[0].dist(v(10.0 - d, 10.0 - d)) < 1e-9, "{pts:?}");
    assert_eq!(pts[1], b);
    let want = 2.0 * ((5.0 + d).powi(2) + (5.0 - d).powi(2)).sqrt();
    let got = a.dist(pts[0]) + pts[0].dist(b);
    assert!((got - want).abs() < 1e-9, "{got} {want}");
    // Not worth it within a shorter budget; a straight link inside needs no corner.
    assert!(link::route(&K, &l, None, a, b, want - 0.01).unwrap().is_none());
    assert_eq!(link::route(&K, &l, None, a, v(15.0, 8.0), 100.0).unwrap(), Some(vec![v(15.0, 8.0)]));
    // The budget against a lift: a 10 mm descent at plunge 300 is worth 10 x 1000 / 300 mm of
    // cutting at 1000.
    assert!((link::stay_down_budget(10.0, 1000.0, 300.0) - 100.0 / 3.0).abs() < 1e-12);
}

#[test]
fn a_link_round_an_island_hugs_it_on_tangent_lines() {
    // From (10, 20) to (30, 20) past a round island r 5 at (20, 20): the shortest way is the two
    // tangents (each sqrt(10^2 - 5^2)) and the arc between their touching points, 5 (pi - 2 acos
    // (5 / 10)); the route on tangent lines round the island is a little longer, never shorter,
    // and every leg stays clear of the island.
    let floor = [region(rect(0.0, 0.0, 40.0, 40.0), vec![circle(v(20.0, 20.0), 5.0)])];
    let (a, b) = (v(10.0, 20.0), v(30.0, 20.0));
    let pts = link::route(&K, &floor, None, a, b, 100.0).unwrap().unwrap();
    let mut len = 0.0;
    let mut at = a;
    for &p in &pts {
        assert!(link::clear(&K, &floor, at, p).unwrap(), "{at:?} {p:?}");
        // No leg comes nearer the island's centre than its radius.
        let t = ((v(20.0, 20.0) - at).dot(p - at) / (p - at).dot(p - at)).clamp(0.0, 1.0);
        assert!(at.lerp(p, t).dist(v(20.0, 20.0)) >= 5.0, "{at:?} {p:?}");
        len += at.dist(p);
        at = p;
    }
    let exact = 2.0 * 75f64.sqrt() + 5.0 * (PI - 2.0 * 0.5f64.acos());
    assert!(len >= exact && len < exact + 0.05, "{len} {exact}");
}

#[test]
fn stay_down_links_cut_lifts_keep_the_tool_in_cut_material_and_never_slow_a_cycle() {
    // Measured on cam 5bd5482a before routing (tool r 5, ae 1, two levels to -6, 3° ramps,
    // retract 5, feeds 1000 / plunge 300): adaptive lifts and minutes, pocket lifts and minutes.
    let before: [(&str, usize, f64, usize, f64); 5] = [
        ("square", 52, 5.1928, 0, 0.8773),
        ("round", 0, 2.7546, 0, 0.7346),
        ("island", 115, 9.9873, 3, 1.3406),
        ("L", 84, 7.5842, 0, 0.8243),
        ("two", 83, 6.5059, 3, 1.1702),
    ];
    for ((name, floor), (bname, a_lifts, a_min, p_lifts, p_min)) in reference_floors().into_iter().zip(before) {
        assert_eq!(name, bname);
        // check_adaptive holds every cut point at a level inside the tool-centre region (no
        // gouge), the floor cleared, and every descent a ramp or a landing on cut floor.
        let moves = check_adaptive(&floor, 1.0);
        let (l, m) = lifts_and_minutes(&moves, 5.0);
        let mut pp = passes(0.0, -6.0, 3.0, 4.0);
        pp.ramp_angle = Some(3f64.to_radians());
        let pm = pocket::pocket(&K, &floor, Cutter { radius: 5.0, centre_cutting: None, corner: 0.0 }, &pp, &feeds(), Stop::NEVER).unwrap();
        let (pl, pmin) = lifts_and_minutes(&pm, pp.retract_height);
        eprintln!("{name}: adaptive lifts {a_lifts} -> {l}, min {a_min:.4} -> {m:.4}; pocket lifts {p_lifts} -> {pl}, min {p_min:.4} -> {pmin:.4}");
        // George 2026-12-16: Adaptive cuts only blended passes (round, evenly spaced) that ease
        // out of and into the cut on 45° arcs of twice the tool radius. Measured on these
        // floors: the island (115 lifts -> 0) takes 0.2% longer, the L (84 -> 6) 1.6%; the pass
        // shape is his call, so up to 2.5% longer is allowed while the lifts must not grow.
        assert!(l <= a_lifts && m <= a_min * 1.025 + 1e-4, "{name} adaptive");
        assert!(pl <= p_lifts && pmin <= p_min + 1e-4, "{name} pocket");
        let allowed = offset_regions(&K, &floor, -(5.0 - 1e-6)).unwrap();
        for z in depth_levels(&pp).unwrap() {
            for q in cut_points_at(&pm, z, 0.25) {
                assert!(allowed.iter().any(|a| K.region_place(a, q).unwrap() != RegionPlace::Outside), "{name} pocket gouge at {q:?}");
            }
        }
    }
}

/// Points every 0.25 mm in XY along one feed move from `at` (arcs and helixes on their circle).
fn move_samples(at: [f64; 3], m: &Move) -> Vec<Vec2> {
    let from = v(at[0], at[1]);
    match &m.kind {
        MoveKind::Linear => {
            let to = v(m.to[0], m.to[1]);
            let n = (from.dist(to) / 0.25).ceil().max(1.0) as usize;
            (0..=n).map(|i| from.lerp(to, i as f64 / n as f64)).collect()
        }
        MoveKind::Arc { center, ccw, .. } => {
            let c = v(center[0], center[1]);
            let r = from.dist(c);
            let a0 = (at[1] - center[1]).atan2(at[0] - center[0]);
            let a1 = (m.to[1] - center[1]).atan2(m.to[0] - center[0]);
            let mut sweep = if *ccw { a1 - a0 } else { a0 - a1 };
            sweep = sweep.rem_euclid(TAU);
            if sweep < 1e-9 {
                sweep = TAU;
            }
            let signed = if *ccw { sweep } else { -sweep };
            let n = (r * sweep / 0.25).ceil().max(1.0) as usize;
            (0..=n).map(|i| c + Vec2::from_angle(a0 + signed * i as f64 / n as f64) * r).collect()
        }
        _ => Vec::new(),
    }
}

/// Whether `q` lies on one of `segs` (within 1e-6 mm).
fn on_segs(q: Vec2, segs: &[Seg2]) -> bool {
    segs.iter().any(|s| match *s {
        Seg2::Line { a, b } => {
            let d = b - a;
            let t = ((q - a).dot(d) / d.dot(d).max(1e-30)).clamp(0.0, 1.0);
            (a + d * t).dist(q) <= 1e-6
        }
        Seg2::Arc { center, radius, start, sweep } => {
            let ang = (q - center).angle();
            let rel = if sweep >= 0.0 { (ang - start).rem_euclid(TAU) } else { (start - ang).rem_euclid(TAU) };
            (q.dist(center) - radius).abs() <= 1e-6 && rel <= sweep.abs() + 1e-9
        }
        _ => false,
    })
}

/// Bench Ben's buried-link check (#145): walking the moves in order, no stretch of LINK moves
/// (level feed moves off every cut path in `cuts`) runs farther than `r + 0.3` (in XY) from
/// every earlier feed move that ended at or below the link's height for longer than `band` (one
/// stepover, or one adaptive front width) plus 0.3: such a stretch would bury the tool in uncut
/// stock. Moves above the link's level cut nothing at it, so they do not count (Ben: counting
/// them hid every buried link on the second level). Cut paths themselves are the strategy's own
/// business (a pocket ring in a gap with no ring inside it slots, as every pocket does). Each
/// buried link is listed in `bad`, so one failing case does not hide the others.
fn buried_links(moves: &[Move], cuts: &[Seg2], r: f64, band: f64, what: &str, bad: &mut Vec<String>) -> usize {
    use std::collections::HashMap;
    let near = r + 0.3;
    let cell = |p: Vec2| ((p.x / near).floor() as i64, (p.y / near).floor() as i64);
    let mut grid: HashMap<(i64, i64), Vec<(Vec2, f64)>> = HashMap::new();
    let mut at = [f64::NAN; 3];
    let mut run = 0.0;
    let mut links = 0;
    for (i, m) in moves.iter().enumerate() {
        if matches!(m.kind, MoveKind::Section { .. }) {
            continue;
        }
        let feed = matches!(m.kind, MoveKind::Linear | MoveKind::Arc { .. }) && at[0].is_finite();
        if !feed {
            run = 0.0;
            at = m.to;
            continue;
        }
        let pts = move_samples(at, m);
        let level = matches!(m.kind, MoveKind::Linear) && (m.to[2] - at[2]).abs() < 1e-9;
        let link = level && !on_segs(v(at[0], at[1]).lerp(v(m.to[0], m.to[1]), 0.5), cuts);
        if link {
            links += 1;
            for w in pts.windows(2) {
                let q = w[1];
                let (cx, cy) = cell(q);
                let close = (cx - 1..=cx + 1)
                    .flat_map(|x| (cy - 1..=cy + 1).map(move |y| (x, y)))
                    .any(|k| grid.get(&k).is_some_and(|ps| ps.iter().any(|(p, pz)| *pz <= m.to[2] + 1e-9 && p.dist(q) <= near)));
                run = if close { 0.0 } else { run + w[0].dist(q) };
                if run > band + 0.3 {
                    bad.push(format!("{what}: link move {i} from {at:?} to {:?} buried for {run:.2} mm (band {band})", m.to));
                    break;
                }
            }
        } else {
            run = 0.0;
        }
        for p in pts {
            grid.entry(cell(p)).or_default().push((p, m.to[2]));
        }
        at = m.to;
    }
    links
}

#[test]
fn no_stay_down_link_buries_the_tool_in_uncut_stock() {
    // Five floors, three tools: Ben found a buried link on the island at r 2 stepover 1.5 (new
    // in the first push of #145) and at r 3 stepover 2.5 (the straight link already on cam).
    let mut bad = Vec::new();
    for (r, stepover, ae) in [(5.0, 4.0, 1.0), (3.0, 2.5, 1.0), (2.0, 1.5, 0.8)] {
        for (name, floor) in reference_floors() {
            let cutter = Cutter { radius: r, centre_cutting: None, corner: 0.0 };
            let mut p = passes(0.0, -6.0, 3.0, stepover);
            p.ramp_angle = Some(3f64.to_radians());
            let pm = pocket::pocket(&K, &floor, cutter, &p, &feeds(), Stop::NEVER).unwrap();
            let rings = pocket::rings(&K, &floor, cutter, &p, Stop::NEVER).unwrap();
            let ring_segs: Vec<Seg2> =
                rings.rings.iter().flat_map(|(_, rs)| rs.iter().flat_map(|r| r.loops().flat_map(|l| l.segs.clone()))).collect();
            let n = buried_links(&pm, &ring_segs, r, stepover, &format!("pocket {name} r {r}"), &mut bad);
            let (am, _) = adaptive::adaptive(&K, &floor, cutter, &p, ae, &feeds(), Stop::NEVER).unwrap();
            let plan = adaptive::plan(&K, &floor, cutter, 0.0, ae, None, Stop::NEVER).unwrap();
            let mut front_segs = Vec::new();
            for piece in &plan.pieces {
                for f in &piece.fronts {
                    front_segs.extend(f.chains.iter().flat_map(|c| c.segs.clone()));
                }
                front_segs.extend(piece.ring.iter().flat_map(|c| c.segs.clone()));
            }
            let na = buried_links(&am, &front_segs, r, ae, &format!("adaptive {name} r {r}"), &mut bad);
            eprintln!("{name} r {r}: {n} pocket links, {na} adaptive links checked");
        }
    }
    assert!(bad.is_empty(), "{} buried link(s):\n{}", bad.len(), bad.join("\n"));
}

#[test]
fn a_rest_pocket_or_adaptive_cuts_nothing_and_says_why_until_generate_is_given_the_stock() {
    let geo = Geometry { regions: vec![region(rect(0.0, 0.0, 40.0, 40.0), vec![])], holes: vec![], ..Default::default() };
    let p = passes(0.0, -5.0, 5.0, 4.0);
    for s in [
        Strategy::Pocket2d { faces: vec![], passes: p.clone(), rest: true },
        Strategy::Adaptive2d {
            faces: vec![],
            passes: p.clone(),
            optimal_load: 1.0,
            from_outside: false,
            heavy_bite: Default::default(),
            rest: true,
            new_passes: false,
            corner_to_leave: None,
        },
    ] {
        assert!(not_made(generate(&K, &setup(), &op(s), &tool(), &geo)).starts_with("Nothing cut: this can't be made yet: rest machining"));
    }
}

#[test]
fn generate_with_the_stock_left_cuts_a_rest_pocket_or_adaptive_only_near_it() {
    // The right half of a 60 x 40 pocket is left (x 30..60, full depth): with the stock given,
    // a rest pocket cuts only with its centre within the tool radius of it, and without rest the
    // same operation cuts the left half too. An adaptive comes down on the cut half just clear of
    // what is left, 2 mm at most, and does no more there than come in.
    use solidcraft_cam_toolpath::remaining::Remaining;
    struct RightHalf;
    impl Remaining for RightHalf {
        fn section(&self, _low: f64, _high: f64, _tol: f64) -> Result<Vec<Region2>, String> {
            Ok(vec![region(rect(30.0, 0.0, 60.0, 40.0), vec![])])
        }
        fn top(&self) -> Option<f64> {
            Some(0.0)
        }
    }
    let geo = Geometry { regions: vec![region(rect(0.0, 0.0, 60.0, 40.0), vec![])], holes: vec![], ..Default::default() };
    let p = passes(0.0, -5.0, 5.0, 4.0);
    let r = tool().diameter / 2.0;
    let min_x = |moves: &[Move]| {
        moves
            .iter()
            .filter(|m| matches!(m.kind, MoveKind::Linear | MoveKind::Arc { .. }) && m.to[2] < -1e-9)
            .map(|m| m.to[0])
            .fold(f64::INFINITY, f64::min)
    };
    for rest in [true, false] {
        for s in [
            Strategy::Pocket2d { faces: vec![], passes: p.clone(), rest },
            Strategy::Adaptive2d {
                faces: vec![],
                passes: p.clone(),
                optimal_load: 1.0,
                from_outside: false,
                heavy_bite: Default::default(),
                rest,
                new_passes: false,
                corner_to_leave: None,
            },
        ] {
            let adaptive = matches!(s, Strategy::Adaptive2d { .. });
            let tp = generate_with(&K, &setup(), &op(s), &tool(), &geo, Some(&RightHalf), None, Stop::NEVER).unwrap();
            let x = min_x(&tp.moves);
            assert!(x.is_finite());
            if rest && adaptive {
                assert!(x >= 30.0 - r - 2.0, "rest cut at x {x}");
                let beside = |m: &Move| m.to[2] < -1e-9 && m.to[0] < 30.0 - r - 0.02;
                let run = |w: &[Move]| (w[1].to[0] - w[0].to[0]).hypot(w[1].to[1] - w[0].to[1]);
                let out: f64 = tp.moves.windows(2).filter(|w| beside(&w[0]) && beside(&w[1])).map(run).sum();
                assert!(out < 4.0 * r, "{out} mm of air run beside what is left");
            } else if rest {
                assert!(x >= 30.0 - r - 0.02, "rest cut at x {x}");
            } else {
                assert!(x < 30.0 - r - 1.0, "full cut reached only x {x}");
            }
        }
    }
}

#[test]
fn a_contour_inside_a_slot_open_at_both_ends_runs_the_walls_out_past_the_stock() {
    // A look-alike of the trial part: a slot across the part, 30 wide, contoured by its
    // walls. Its floor runs y 0 to 40 and is open at both ends; the stock reaches y 0 to 50. The
    // passes run each wall off both ends, out past the stock, never round the floor's ends.
    use solidcraft_cam_toolpath::probe::{Obstacle, ObstacleKind};
    let floor = rect(20.0, 0.0, 50.0, 40.0);
    let open = vec![floor.segs[0], floor.segs[2]];
    // The part beside the slot, from its floor (z -5) to the top (0).
    let part = |extra: Vec<Region2>| Obstacle {
        kind: ObstacleKind::Part,
        name: "Part".into(),
        regions: [region(rect(0.0, 0.0, 20.0, 40.0), vec![]), region(rect(50.0, 0.0, 70.0, 40.0), vec![])].into_iter().chain(extra).collect(),
        bottom: -5.0,
        top: 0.0,
    };
    let contour = |open: Vec<Seg2>, obstacles: Vec<Obstacle>| {
        let geo = Geometry { regions: vec![region(floor.clone(), vec![])], open_sides: open, obstacles, ..Default::default() };
        let s = Strategy::Contour2d {
            edges: vec![],
            passes: passes(0.0, -5.0, 5.0, 2.0),
            side: Side::Inside,
            stepovers: 1,
            finish_passes: 0,
            finish_stepover: 0.0,
            tabs: None,
            entry: None,
            open_chain: false,
            sides: vec![],
            spring_pass: false,
            full_passes: false,
            silhouette: None,
        };
        generate(&K, &setup(), &op(s), &tool(), &geo).unwrap()
    };
    let r = tool().diameter / 2.0;
    let span = |tp: &Toolpath, x: f64| {
        let ys: Vec<f64> =
            tp.moves.iter().filter(|m| matches!(m.kind, MoveKind::Linear) && m.to[2] < 0.0 && (m.to[0] - x).abs() < 1e-6).map(|m| m.to[1]).collect();
        (ys.iter().copied().fold(f64::INFINITY, f64::min), ys.iter().copied().fold(f64::NEG_INFINITY, f64::max))
    };
    let tp = contour(open.clone(), vec![part(Vec::new())]);
    for x in [20.0 + r, 50.0 - r] {
        let (lo, hi) = span(&tp, x);
        assert!(lo < 0.0 - r && hi > 50.0 + r, "the wall at x {x} runs y {lo} to {hi}");
    }
    // Nothing cut inside the walls' own width but the two wall passes and the crossings past
    // the stock: no cut across the floor between y 0 and 50.
    for m in tp.moves.iter().filter(|m| matches!(m.kind, MoveKind::Linear) && m.to[2] < 0.0) {
        let across = m.to[0] > 20.0 + r + 1e-6 && m.to[0] < 50.0 - r - 1e-6;
        assert!(!across || m.to[1] < 0.0 || m.to[1] > 50.0, "a cut across the floor at {:?}", m.to);
    }
    // It comes down out on a run-out, in the air past the stock (Verify Vera on #541).
    let down = tp.moves.iter().find(|m| matches!(m.kind, MoveKind::Linear) && m.to[2] < 0.0).unwrap();
    assert!(down.to[1] < 0.0 || down.to[1] > 50.0, "first cut down at {:?}", down.to);
    // Nothing said of a vise the setup doesn't have (George's card, 2026-12-25).
    assert!(!tp.findings.iter().any(|f| matches!(f.kind, FindingKind::FixtureUnchecked { .. })), "{:?}", tp.findings);
    // Without the open sides, the loop runs round the floor's ends, short of them by r.
    let (lo, hi) = span(&contour(Vec::new(), Vec::new()), 20.0 + r);
    assert!(lo >= r - 1e-6 && hi <= 40.0 - r + 1e-6, "{lo} {hi}");
    // A boss in the run-out past the high end (y 44 to 47, inside the stock): that end stays a
    // wall, with a note, and nothing cuts into the boss; the low end still runs out.
    let boss = rect(30.0, 44.0, 38.0, 47.0);
    let tp = contour(open, vec![part(vec![region(boss, vec![])])]);
    let (lo, hi) = span(&tp, 20.0 + r);
    assert!(lo < 0.0 - r && hi <= 40.0 - r + 1e-6, "{lo} {hi}");
    for m in tp.moves.iter().filter(|m| !matches!(m.kind, MoveKind::Rapid | MoveKind::Section { .. }) && m.to[2] < 0.0) {
        let (x, y) = (m.to[0], m.to[1]);
        let dx = (30.0 - x).max(x - 38.0).max(0.0);
        let dy = (44.0 - y).max(y - 47.0).max(0.0);
        assert!(dx.det_hypot(dy) >= r - 1e-6 || y < 40.0, "the tool at {:?} reaches the boss", m.to);
    }
    assert!(tp.findings.iter().any(|f| matches!(&f.kind, FindingKind::Note { text, .. } if text.contains("cut as a wall"))), "{:?}", tp.findings);
    // Part standing over the run-out only above the contour's top (z 0 to 10, where the shank
    // and holder pass): that end stays a wall too (Verify Vera on #541).
    let over = Obstacle {
        kind: ObstacleKind::Part,
        name: "Part".into(),
        regions: vec![region(rect(30.0, 44.0, 38.0, 47.0), vec![])],
        bottom: 0.0,
        top: 10.0,
    };
    let tp = contour(vec![floor.segs[0], floor.segs[2]], vec![part(Vec::new()), over]);
    let (lo, hi) = span(&tp, 20.0 + r);
    assert!(lo < 0.0 - r && hi <= 40.0 - r + 1e-6, "{lo} {hi}");
}

#[test]
fn a_contour_roughs_in_steps_at_every_depth_and_finishes_at_the_final_one() {
    // Outside a 40 square with tool radius r, three roughing passes 2 apart and two finishing
    // passes 0.25 apart: the right-hand sides of the tool-centre loops run at
    // x = 40 + r + 0.5 + {4, 2, 0} at both depths, then 40 + r + {0.25, 0} at the last only.
    let geo = Geometry { regions: vec![region(rect(0.0, 0.0, 40.0, 40.0), vec![])], ..Default::default() };
    let s = Strategy::Contour2d {
        edges: vec![],
        passes: passes(0.0, -5.0, 2.5, 2.0),
        side: Side::Outside,
        stepovers: 3,
        finish_passes: 2,
        finish_stepover: 0.25,
        tabs: None,
        entry: None,
        open_chain: false,
        sides: vec![],
        spring_pass: false,
        full_passes: false,
        silhouette: None,
    };
    let tp = generate(&K, &setup(), &op(s), &tool(), &geo).unwrap();
    let r = tool().diameter / 2.0;
    // The x of each straight right-hand side cut (a line from x to the same x, going +Y or -Y).
    let mut seen: Vec<(f64, f64)> = Vec::new();
    let mut at = [f64::NAN; 3];
    for m in &tp.moves {
        if matches!(m.kind, MoveKind::Linear) && m.to[0] > 40.0 && (m.to[0] - at[0]).abs() < 1e-9 && (m.to[1] - at[1]).abs() > 1.0 && m.to[2] < 0.0 {
            let x = (m.to[0] * 1e6).round() / 1e6;
            if seen.last() != Some(&(x, m.to[2])) {
                seen.push((x, m.to[2]));
            }
        }
        if !matches!(m.kind, MoveKind::Section { .. }) {
            at = m.to;
        }
    }
    let rough = [4.5, 2.5, 0.5].map(|d| (40.0 + r + d, 0.0));
    let want: Vec<(f64, f64)> =
        [-2.5, -5.0].iter().flat_map(|&z| rough.iter().map(move |&(x, _)| (x, z))).chain([0.25, 0.0].iter().map(|d| (40.0 + r + d, -5.0))).collect();
    assert_eq!(seen.len(), want.len(), "{seen:?}");
    for (g, w) in seen.iter().zip(&want) {
        assert!((g.0 - w.0).abs() < 1e-6 && (g.1 - w.1).abs() < 1e-9, "{seen:?} vs {want:?}");
    }
    // One pass and no finishing pass is the plain contour.
    let one = Strategy::Contour2d {
        edges: vec![],
        passes: passes(0.0, -5.0, 2.5, 2.0),
        side: Side::Outside,
        stepovers: 1,
        finish_passes: 0,
        finish_stepover: 0.0,
        tabs: None,
        entry: None,
        open_chain: false,
        sides: vec![],
        spring_pass: false,
        full_passes: false,
        silhouette: None,
    };
    let f = Feeds::of(&op(one.clone()), &tool()).unwrap();
    let plain =
        contour::contour(&K, &geo.regions, Cutter { radius: r, centre_cutting: None, corner: 0.0 }, Side::Outside, &passes(0.0, -5.0, 2.5, 2.0), &f, Stop::NEVER)
            .unwrap();
    // With no lead its second depth starts on the wall it has just finished: fed the whole way.
    assert!(!plain.iter().any(|m| m.kind == MoveKind::Rapid && m.to[2] < 0.0));
    assert_eq!(generate(&K, &setup(), &op(one), &tool(), &geo).unwrap().moves, plain);
}

#[test]
fn contour_passes_that_cannot_fit_or_leave_stock_standing_are_named() {
    let contour = |side: Side, stepovers: u32| Strategy::Contour2d {
        edges: vec![],
        passes: passes(0.0, -5.0, 2.5, 2.0),
        side,
        stepovers,
        finish_passes: 0,
        finish_stepover: 0.0,
        tabs: None,
        entry: None,
        open_chain: false,
        sides: vec![],
        spring_pass: false,
        full_passes: false,
        silhouette: None,
    };
    // Inside a 40 square with a 10 mm tool and no radial stock, nine passes 2 apart: the
    // outermost (16 from the edge, centres 21 in) has no room and is dropped with one finding;
    // the other eight are cut, the innermost 1 from the middle.
    let square = vec![region(rect(0.0, 0.0, 40.0, 40.0), vec![])];
    let tp = generate(&K, &setup(), &op(contour(Side::Inside, 9)), &tool(), &Geometry { regions: square.clone(), ..Default::default() }).unwrap();
    assert!(
        matches!(tp.findings.as_slice(), [f] if matches!(&f.kind, FindingKind::Note { text, .. } if text.starts_with("1 contour pass left out")) && (f.at[2] + 5.0).abs() < 1e-9),
        "{:?}",
        tp.findings
    );
    let deepest_in =
        tp.moves.iter().filter(|m| m.to[2] < 0.0).map(|m| (m.to[0] - 20.0).abs().max((m.to[1] - 20.0).abs())).fold(f64::INFINITY, f64::min);
    assert!((deepest_in - (20.0 - 5.0 - 14.0)).abs() < 1e-6, "innermost pass at {deepest_in} from the middle");
    // Outside the same square in the 100 x 50 stock: two passes leave stock standing past the
    // outermost; a part filling the stock does not.
    let tp = generate(&K, &setup(), &op(contour(Side::Outside, 2)), &tool(), &Geometry { regions: square, ..Default::default() }).unwrap();
    assert!(
        matches!(tp.findings.as_slice(), [f] if matches!(&f.kind, FindingKind::Note { text, .. } if text.starts_with("Stock stands"))),
        "{:?}",
        tp.findings
    );
    let full = vec![region(rect(0.0, 0.0, 100.0, 50.0), vec![])];
    let tp = generate(&K, &setup(), &op(contour(Side::Outside, 2)), &tool(), &Geometry { regions: full, ..Default::default() }).unwrap();
    assert!(tp.findings.is_empty(), "{:?}", tp.findings);
}

#[test]
fn a_finish_lead_follows_the_roughings_or_fits_in_what_it_cleared() {
    // Outside a 40 square, one roughing pass and one finish pass beside it, lead radius 5.
    let geo = Geometry { regions: vec![region(rect(0.0, 0.0, 40.0, 40.0), vec![])], ..Default::default() };
    let r = tool().diameter / 2.0;
    let contour = |finish_stepover: f64, ramp_angle: Option<f64>| {
        let mut p = passes(0.0, -5.0, 2.5, 2.0);
        (p.lead_radius, p.ramp_angle) = (5.0, ramp_angle);
        let s = Strategy::Contour2d {
            edges: vec![],
            passes: p,
            side: Side::Outside,
            stepovers: 1,
            finish_passes: 1,
            finish_stepover,
            tabs: None,
            entry: None,
            open_chain: false,
            sides: vec![],
            spring_pass: false,
            full_passes: false,
            silhouette: None,
        };
        generate(&K, &setup(), &op(s), &tool(), &geo).unwrap()
    };
    let off = |to: [f64; 3]| {
        let dx = ((to[0] - 20.0).abs() - 20.0).max(0.0);
        let dy = ((to[1] - 20.0).abs() - 20.0).max(0.0);
        dx.hypot(dy)
    };
    // Where each lead in starts, as the finish section and the depths before it have them.
    let ins = |tp: &Toolpath| {
        let start = tp.moves.iter().position(|m| matches!(&m.kind, MoveKind::Section { name, .. } if name == "finish")).unwrap();
        let at =
            |k: usize| tp.moves[k].role == solidcraft_cam_model::MoveRole::LeadIn && tp.moves[k - 1].role != solidcraft_cam_model::MoveRole::LeadIn;
        let (rough, finish): (Vec<usize>, Vec<usize>) = (1..tp.moves.len()).filter(|k| at(*k)).partition(|k| *k < start);
        (rough.iter().map(|k| tp.moves[k - 1].to).collect::<Vec<_>>(), finish.iter().map(|k| tp.moves[k - 1].to).collect::<Vec<_>>())
    };
    // The roughing came in on its own lead at both depths: the finish comes in on the same arc,
    // the finish stepover nearer the wall, and starts where that one has cut.
    for step in [0.0, 0.25, 0.5] {
        let tp = contour(step, None);
        let (rough, finish) = ins(&tp);
        assert_eq!((rough.len(), finish.len()), (2, 1), "{step}");
        assert!((finish[0][0] - rough[0][0]).hypot(finish[0][1] - rough[0][1]) <= step + 1e-6, "{step}: {rough:?} {finish:?}");
        assert!(off(finish[0]) >= r + 4.9, "{step}: {finish:?}");
        assert!(tp.findings.is_empty(), "{:?}", tp.findings);
    }
    // The roughing came down a ramp: it cleared only 0.5 past the finish path, so the finish lead is
    // cut down to fit and no finish move strays farther than r + 0.5 from the square. The loop starts
    // at a corner, where a quarter lead strays farthest from the path.
    let tp = contour(0.5, Some(3f64.to_radians()));
    let start = tp.moves.iter().position(|m| matches!(&m.kind, MoveKind::Section { name, .. } if name == "finish")).unwrap();
    let finish: Vec<&Move> = tp.moves[start..].iter().filter(|m| m.to[2] < -5.0 + 1e-9 && !matches!(m.kind, MoveKind::Section { .. })).collect();
    assert!(!finish.is_empty());
    assert!(finish.iter().all(|m| off(m.to) <= r + 0.5 + 1e-6), "{:?}", finish.iter().map(|m| off(m.to)).fold(0.0, f64::max));
    assert!(tp.findings.is_empty(), "{:?}", tp.findings);
}

/// The cutting stretches of a toolpath as (height, xy length) runs: consecutive feed moves at
/// one height joined, straight lifts and drops left out.
fn runs_at_heights(tp: &solidcraft_cam_model::Toolpath) -> Vec<(f64, f64)> {
    let mut out: Vec<(f64, f64)> = Vec::new();
    let mut at = [f64::NAN; 3];
    for m in &tp.moves {
        if matches!(m.kind, MoveKind::Section { .. }) {
            continue;
        }
        let level = (m.to[2] - at[2]).abs() < 1e-9;
        if matches!(m.kind, MoveKind::Linear | MoveKind::Arc { .. }) && level {
            let d = match m.kind {
                MoveKind::Arc { center, .. } => {
                    let r = ((at[0] - center[0]).powi(2) + (at[1] - center[1]).powi(2)).sqrt();
                    let a0 = (at[1] - center[1]).atan2(at[0] - center[0]);
                    let a1 = (m.to[1] - center[1]).atan2(m.to[0] - center[0]);
                    let mut sweep = (a1 - a0).abs();
                    if sweep > PI {
                        sweep = TAU - sweep;
                    }
                    r * sweep
                }
                _ => ((m.to[0] - at[0]).powi(2) + (m.to[1] - at[1]).powi(2)).sqrt(),
            };
            match out.last_mut() {
                Some(last) if (last.0 - m.to[2]).abs() < 1e-9 => last.1 += d,
                _ => out.push((m.to[2], d)),
            }
        } else if !level {
            out.push((m.to[2], 0.0));
        }
        at = m.to;
    }
    out.retain(|r| r.1 > 1e-9);
    out
}

fn tabbed(passes: Passes, tabs: Tabs) -> Strategy {
    Strategy::Contour2d {
        edges: vec![],
        passes,
        side: Side::Outside,
        stepovers: 1,
        finish_passes: 0,
        finish_stepover: 0.0,
        tabs: Some(tabs),
        entry: None,
        open_chain: false,
        sides: vec![],
        spring_pass: false,
        full_passes: false,
        silhouette: None,
    }
}

#[test]
fn a_contour_lifts_over_each_holding_tab_at_the_depths_below_its_top() {
    // Outside a 40 square with a 10 mm tool, cut 5 deep in two steps; four 6 wide, 1 tall square
    // tabs. The tool centre stays up over 6 + 10 = 16 at each tab, at -4, only at the -5 depth;
    // the -2.5 depth runs round without a lift. The tabs sit in the middle of the sides (the
    // loop starts at a corner), so each raised run is a straight 16.
    let geo = Geometry { regions: vec![region(rect(0.0, 0.0, 40.0, 40.0), vec![])], ..Default::default() };
    let tabs = Tabs { placement: TabPlacement::Even { count: 4 }, width: 6.0, height: 1.0, ramp: false };
    let tp = generate(&K, &setup(), &op(tabbed(passes(0.0, -5.0, 2.5, 1.0), tabs)), &tool(), &geo).unwrap();
    let runs = runs_at_heights(&tp);
    let raised: Vec<f64> = runs.iter().filter(|r| (r.0 + 4.0).abs() < 1e-9).map(|r| r.1).collect();
    assert_eq!(raised.len(), 4, "{runs:?}");
    assert!(raised.iter().all(|l| (l - 16.0).abs() < 1e-6), "{raised:?}");
    let lap = 4.0 * 40.0 + TAU * 5.0;
    let at = |z: f64| runs.iter().filter(|r| (r.0 - z).abs() < 1e-9).map(|r| r.1).sum::<f64>();
    assert!((at(-2.5) - lap).abs() < 1e-6, "{runs:?}");
    assert!((at(-5.0) - (lap - 4.0 * 16.0)).abs() < 1e-6, "{runs:?}");
    assert!(tp.findings.is_empty(), "{:?}", tp.findings);
    // Taller than the cut: every depth lifts.
    let tall = Tabs { placement: TabPlacement::Even { count: 4 }, width: 6.0, height: 3.0, ramp: false };
    let tp = generate(&K, &setup(), &op(tabbed(passes(0.0, -5.0, 2.5, 1.0), tall)), &tool(), &geo).unwrap();
    let runs = runs_at_heights(&tp);
    assert_eq!(runs.iter().filter(|r| (r.0 + 2.0).abs() < 1e-9).count(), 8, "{runs:?}");
}

#[test]
fn ramped_tabs_climb_at_45_degrees_and_a_tab_at_the_way_in_is_left_out_and_named() {
    // One depth, -5; a 1 tall ramped tab picked on the middle of the right-hand side and one
    // picked at the loop's start (a corner): the first rises over 1 either side at 45 degrees
    // (a climb of 1 over 1 mm), the second is left out with a note.
    let geo = Geometry { regions: vec![region(rect(0.0, 0.0, 40.0, 40.0), vec![])], ..Default::default() };
    let tool = tool();
    let p = passes(0.0, -5.0, 5.0, 1.0);
    let plain = generate(
        &K,
        &setup(),
        &op(Strategy::Contour2d {
            edges: vec![],
            passes: p.clone(),
            side: Side::Outside,
            stepovers: 1,
            finish_passes: 0,
            finish_stepover: 0.0,
            tabs: None,
            entry: None,
            open_chain: false,
            sides: vec![],
            spring_pass: false,
            full_passes: false,
            silhouette: None,
        }),
        &tool,
        &geo,
    )
    .unwrap();
    let start = plain.moves.iter().find(|m| matches!(m.kind, MoveKind::Linear | MoveKind::Arc { .. }) && m.to[2] < -4.0).map(|m| m.to).unwrap();
    let tabs =
        Tabs { placement: TabPlacement::At { points: vec![[45.0, 20.0, -5.0], [start[0], start[1], -5.0]] }, width: 6.0, height: 1.0, ramp: true };
    let tp = generate(&K, &setup(), &op(tabbed(p, tabs)), &tool, &geo).unwrap();
    let climbs: Vec<&Move> =
        tp.moves.iter().filter(|m| matches!(m.kind, MoveKind::Linear) && (m.to[2] + 4.0).abs() < 1e-9 && m.to[0] > 44.9).collect();
    assert!(!climbs.is_empty(), "{:?}", tp.moves);
    let top: Vec<[f64; 3]> = tp.moves.iter().filter(|m| (m.to[2] + 4.0).abs() < 1e-9).map(|m| m.to).collect();
    let ys: Vec<f64> = top.iter().map(|q| q[1]).collect();
    let (lo, hi) = (ys.iter().cloned().fold(f64::INFINITY, f64::min), ys.iter().cloned().fold(f64::NEG_INFINITY, f64::max));
    assert!((hi - lo - 16.0).abs() < 1e-6 && ((lo + hi) / 2.0 - 20.0).abs() < 1e-6, "{top:?}");
    // The climb starts 1 before the raised stretch, from -5.
    assert!(
        tp.moves.iter().any(|m| (m.to[2] + 5.0).abs() < 1e-9
            && (m.to[0] - 45.0).abs() < 1e-9
            && ((m.to[1] - (lo - 1.0)).abs() < 1e-6 || (m.to[1] - (hi + 1.0)).abs() < 1e-6)),
        "{:?}",
        tp.moves
    );
    assert_eq!(tp.findings.len(), 1, "{:?}", tp.findings);
    assert!(matches!(&tp.findings[0].kind, FindingKind::Note { text, .. } if text.starts_with("Tab left out")), "{:?}", tp.findings);
}

/// The (x, y) of every move that ends at the tabs' top `z`.
fn at_height(tp: &Toolpath, z: f64) -> Vec<[f64; 2]> {
    tp.moves.iter().filter(|m| !matches!(m.kind, MoveKind::Section { .. }) && (m.to[2] - z).abs() < 1e-9).map(|m| [m.to[0], m.to[1]]).collect()
}

fn notes(tp: &Toolpath) -> Vec<String> {
    tp.findings.iter().filter_map(|f| if let FindingKind::Note { text, .. } = &f.kind { Some(text.clone()) } else { None }).collect()
}

#[test]
fn a_picked_tab_spot_is_in_design_coordinates_and_follows_a_moved_work_zero() {
    // The work zero sits at design (100, 50, 0): a spot picked at design (145, 70) is the middle
    // of the square's right-hand tool path, (45, 20) in the operation's frame.
    let geo = Geometry { regions: vec![region(rect(0.0, 0.0, 40.0, 40.0), vec![])], ..Default::default() };
    let mut moved = setup();
    moved.wcs.origin = [100.0, 50.0, 0.0];
    let tabs = Tabs { placement: TabPlacement::At { points: vec![[145.0, 70.0, -5.0]] }, width: 6.0, height: 1.0, ramp: false };
    let tp = generate(&K, &moved, &op(tabbed(passes(0.0, -5.0, 5.0, 1.0), tabs)), &tool(), &geo).unwrap();
    let up = at_height(&tp, -4.0);
    assert!(!up.is_empty() && up.iter().all(|q| (q[0] - 45.0).abs() < 1e-6 && (q[1] - 20.0).abs() <= 8.0 + 1e-6), "{up:?}");
}

#[test]
fn a_finish_pass_lifts_over_the_tabs_too() {
    let geo = Geometry { regions: vec![region(rect(0.0, 0.0, 40.0, 40.0), vec![])], ..Default::default() };
    let tabs = Tabs { placement: TabPlacement::Even { count: 4 }, width: 6.0, height: 1.0, ramp: true };
    let s = Strategy::Contour2d {
        edges: vec![],
        passes: passes(0.0, -5.0, 5.0, 2.0),
        side: Side::Outside,
        stepovers: 2,
        finish_passes: 1,
        finish_stepover: 0.5,
        tabs: Some(tabs),
        entry: None,
        open_chain: false,
        sides: vec![],
        spring_pass: false,
        full_passes: false,
        silhouette: None,
    };
    let tp = generate(&K, &setup(), &op(s), &tool(), &geo).unwrap();
    let start = tp.moves.iter().position(|m| matches!(&m.kind, MoveKind::Section { name, .. } if name == "finish")).unwrap();
    let lifted = tp.moves[start..].iter().filter(|m| (m.to[2] + 4.0).abs() < 1e-9).count();
    assert!(lifted >= 4, "the finish pass rises over every tab: {lifted}");
}

#[test]
fn far_tall_and_crowded_tabs_are_named_and_a_left_out_tab_is_cut_by_no_pass() {
    let geo = Geometry { regions: vec![region(rect(0.0, 0.0, 40.0, 40.0), vec![])], ..Default::default() };
    let run = |tabs: Tabs, stepovers: u32| {
        let s = Strategy::Contour2d {
            edges: vec![],
            passes: passes(0.0, -5.0, 5.0, 2.0),
            side: Side::Outside,
            stepovers,
            finish_passes: 0,
            finish_stepover: 0.0,
            tabs: Some(tabs),
            entry: None,
            open_chain: false,
            sides: vec![],
            spring_pass: false,
            full_passes: false,
            silhouette: None,
        };
        generate(&K, &setup(), &op(s), &tool(), &geo).unwrap()
    };
    let size = |placement| Tabs { placement, width: 6.0, height: 1.0, ramp: false };
    // Picked far from the contour: no tab, named.
    let tp = run(size(TabPlacement::At { points: vec![[200.0, 200.0, 0.0]] }), 1);
    assert!(at_height(&tp, -4.0).is_empty());
    assert!(notes(&tp).iter().any(|t| t.starts_with("Picked tab spot")), "{:?}", tp.findings);
    // As tall as the cut.
    let tall = run(Tabs { height: 5.0, ..size(TabPlacement::Even { count: 4 }) }, 1);
    assert!(notes(&tall).iter().any(|t| t.starts_with("Tabs stand")), "{:?}", tall.findings);
    // Twenty 16 mm stretches on a 191 mm loop cover it.
    let crowded = run(size(TabPlacement::Even { count: 20 }), 1);
    assert!(notes(&crowded).iter().any(|t| t.starts_with("Tabs cover the whole loop")), "{:?}", crowded.findings);
    // Picked at a pass's way in, with two roughing passes: left out of both, named once.
    let plain = run(size(TabPlacement::Even { count: 1 }), 2);
    let start = plain.moves.iter().find(|m| matches!(m.kind, MoveKind::Linear) && m.to[2] < -4.5).map(|m| m.to).unwrap();
    let tp = run(size(TabPlacement::At { points: vec![[start[0], start[1], -5.0]] }), 2);
    assert_eq!(notes(&tp).iter().filter(|t| t.starts_with("Tab left out")).count(), 1, "{:?}", tp.findings);
    assert!(at_height(&tp, -4.0).is_empty(), "no pass lifts over a tab that was left out");
    // On a wall deeper than the flutes, whose finish goes round at several depths: still once.
    let deep = |placement| {
        let s = Strategy::Contour2d {
            edges: vec![],
            passes: passes(0.0, -50.0, 0.0, 2.0),
            side: Side::Outside,
            stepovers: 1,
            finish_passes: 1,
            finish_stepover: 0.5,
            tabs: Some(size(placement)),
            entry: None,
            open_chain: false,
            sides: vec![],
            spring_pass: false,
            full_passes: false,
            silhouette: None,
        };
        generate(&K, &setup(), &op(s), &tool(), &geo).unwrap()
    };
    let plain = deep(TabPlacement::Even { count: 1 });
    let finish = plain.moves.iter().position(|m| matches!(&m.kind, MoveKind::Section { name, .. } if name == "finish")).unwrap();
    let start = plain.moves[finish..].iter().find(|m| matches!(m.kind, MoveKind::Linear) && m.to[2] < -1.0).map(|m| m.to).unwrap();
    let tp = deep(TabPlacement::At { points: vec![[start[0], start[1], -50.0]] });
    assert!(notes(&tp).iter().any(|t| t.contains("depths")), "{:?}", tp.findings);
    assert_eq!(notes(&tp).iter().filter(|t| t.starts_with("Tab left out")).count(), 1, "{:?}", tp.findings);
}

#[test]
fn a_hole_picked_on_its_own_is_chamfered_from_inside() {
    // A plate's outline and its 22 mm hole (made-up sizes) picked as separate edges, with a .25 90°
    // chamfer mill (width 0.254, tip offset 1.016, so d = 1.016). The hole comes as an
    // opening (material outside): the tool runs inside it on the circle of radius 11 - 1.016,
    // counter-clockwise (climb), and the outline is still chamfered from outside. A hole
    // narrower than 2d across is a finding and the outline is still cut.
    let mut t = tool();
    t.kind = ToolKind::ChamferMill;
    t.tip_angle = Some(PI / 2.0);
    t.diameter = 6.35;
    let plate = [region(rect(-41.0, -30.0, 41.0, 30.0), vec![])];
    let hole = [region(circle(v(-18.0, 4.0), 11.0), vec![])];
    let heights = chamfer::ChamferHeights { top: 0.0, retract: 2.5, clearance: 15.0 };
    let (moves, found) = chamfer::chamfer_with_openings(&K, &plate, &hole, &t, 0.254, 1.016, heights, &feeds(), Stop::NEVER).unwrap();
    assert!(found.is_empty(), "{found:?}");
    let z = -(0.254 + 1.016);
    let low: Vec<&Move> = moves.iter().filter(|m| (m.to[2] - z).abs() < 1e-9).collect();
    let on_hole: Vec<&&Move> = low.iter().filter(|m| (v(m.to[0], m.to[1]).dist(v(-18.0, 4.0)) - (11.0 - 1.016)).abs() < 1e-6).collect();
    assert!(!on_hole.is_empty(), "no pass inside the hole");
    assert!(on_hole.iter().all(|m| match m.kind {
        MoveKind::Arc { ccw, .. } => ccw,
        _ => true,
    }));
    assert!(low.iter().any(|m| (m.to[0] - (41.0 + 1.016)).abs() < 1e-6 || (m.to[1] - (30.0 + 1.016)).abs() < 1e-6), "outline not cut");
    let tiny = [region(circle(v(-18.0, 4.0), 0.8), vec![])];
    let (moves, found) = chamfer::chamfer_with_openings(&K, &plate, &tiny, &t, 0.254, 1.016, heights, &feeds(), Stop::NEVER).unwrap();
    assert!(matches!(found.as_slice(), [f] if matches!(f.kind, FindingKind::TooNarrow { .. })), "{found:?}");
    assert!(moves.iter().all(|m| v(m.to[0], m.to[1]).dist(v(-18.0, 4.0)) > 5.0 || m.to[2] > z + 1e-9));
    // Through generate: the opening rides in Geometry.openings.
    let geo = Geometry { regions: plate.to_vec(), openings: hole.to_vec(), top: Some(0.0), ..Default::default() };
    let op = op(Strategy::Chamfer2d {
        past_model: true,
        edges: vec![],
        width: 0.254,
        tip_offset: 1.016,
        leads: None,
        profile: EdgeProfile::Chamfer,
        cusp: DEFAULT_CHAMFER_CUSP,
        open_chain: false,
    });
    let tp = generate(&K, &setup(), &op, &t, &geo).unwrap();
    assert!(tp.findings.is_empty(), "{:?}", tp.findings);
}

/// Fixtures as named boxes, `[x0, y0, z0]..[x1, y1, z1]`, and fixtures named as unchecked.
struct Boxes(Vec<(&'static str, [f64; 3], [f64; 3])>, Vec<(&'static str, &'static str)>);

impl solidcraft_cam_toolpath::fixtures::Fixtures for Boxes {
    fn section(&self, low: f64, high: f64, tol: f64) -> Result<Vec<(String, Region2)>, String> {
        Ok(self
            .0
            .iter()
            .filter(|(_, a, b)| a[2] <= high && b[2] >= low)
            .map(|(n, a, b)| (n.to_string(), region(rect(a[0] - tol, a[1] - tol, b[0] + tol, b[1] + tol), vec![])))
            .collect())
    }
    fn top(&self) -> Option<f64> {
        self.0.iter().map(|(_, _, b)| b[2]).reduce(f64::max)
    }
    fn unchecked(&self) -> Vec<(String, String)> {
        self.1.iter().map(|(n, w)| (n.to_string(), w.to_string())).collect()
    }
    fn names(&self) -> Vec<String> {
        self.0.iter().map(|(n, _, _)| n.to_string()).collect()
    }
}

/// [`Boxes`] with the operation's own avoid distances.
struct Avoiding(Boxes, solidcraft_cam_model::FixtureAvoid);

impl solidcraft_cam_toolpath::fixtures::Fixtures for Avoiding {
    fn section(&self, low: f64, high: f64, tol: f64) -> Result<Vec<(String, Region2)>, String> {
        self.0.section(low, high, tol)
    }
    fn top(&self) -> Option<f64> {
        self.0.top()
    }
    fn unchecked(&self) -> Vec<(String, String)> {
        self.0.unchecked()
    }
    fn names(&self) -> Vec<String> {
        self.0.names()
    }
    fn avoid(&self) -> solidcraft_cam_model::FixtureAvoid {
        self.1
    }
}

#[test]
fn area_clearing_keeps_the_operations_own_avoid_distances_off_a_jaw() {
    // The pocket and jaw of the test below, with the avoid distances set: 5 mm sideways keeps
    // the tool centre r + 5 off the jaw (not r + the .100" default), and 8 mm axial lifts the
    // retract and clearance heights 8 mm over the jaw's top. A bad value reads as the default.
    use solidcraft_cam_model::FixtureAvoid;
    let geo = Geometry { regions: vec![region(rect(0.0, 0.0, 60.0, 40.0), vec![])], ..Default::default() };
    let jaw = ("vise", [-20.0, -10.0, -50.0], [80.0, 1.0, -3.0]);
    let r = tool().diameter / 2.0;
    let s = Strategy::Pocket2d { faces: vec![], passes: passes(0.0, -10.0, 5.0, 4.0), rest: false };
    let nearest = |fx: &dyn solidcraft_cam_toolpath::fixtures::Fixtures| {
        let tp = generate_with(&K, &setup(), &op(s.clone()), &tool(), &geo, None, Some(fx), Stop::NEVER).unwrap();
        let low = tp.moves.iter().filter(|m| matches!(m.kind, MoveKind::Linear | MoveKind::Arc { .. }) && m.to[2] < -3.0 - 1e-9);
        let near = low.map(|m| outside_box(m.to, jaw.1, jaw.2)).fold(f64::INFINITY, f64::min);
        let high = tp.moves.iter().map(|m| m.to[2]).fold(f64::NEG_INFINITY, f64::max);
        (near, high)
    };
    let (near, high) = nearest(&Avoiding(Boxes(vec![jaw], vec![]), FixtureAvoid { radial: 5.0, axial: 8.0 }));
    assert!(near >= r + 5.0 - 1e-6 && near <= r + 5.0 + 0.5, "nearest {near}");
    assert!(high >= -3.0 + 8.0 - 1e-9, "highest {high}");
    let (near, _) = nearest(&Boxes(vec![jaw], vec![]));
    assert!(near >= r + FixtureAvoid::DEFAULT.radial - 1e-6 && near < r + 5.0 - 1e-3, "default nearest {near}");
    let (near, _) = nearest(&Avoiding(Boxes(vec![jaw], vec![]), FixtureAvoid { radial: f64::NAN, axial: -1.0 }));
    assert!(near >= r + FixtureAvoid::DEFAULT.radial - 1e-6, "bad value nearest {near}");
}

/// How far (x, y) lies outside the box's plan rectangle (0 inside).
fn outside_box(p: [f64; 3], a: [f64; 3], b: [f64; 3]) -> f64 {
    let dx = (a[0] - p[0]).max(p[0] - b[0]).max(0.0);
    let dy = (a[1] - p[1]).max(p[1] - b[1]).max(0.0);
    dx.hypot(dy)
}

#[test]
fn area_clearing_keeps_the_tool_centre_out_of_a_vise_jaw_and_names_it() {
    // A 60 x 40 pocket 10 deep with a jaw along its low-Y side reaching 1 mm over the floor's
    // edge (y -10..1, top 3 below the pocket's top). The 10 mm tool's centre must stay the tool
    // radius plus the 1 mm clearance off the jaw at every level, and the jaw is named once.
    let geo = Geometry { regions: vec![region(rect(0.0, 0.0, 60.0, 40.0), vec![])], ..Default::default() };
    let jaw = ("vise", [-20.0, -10.0, -50.0], [80.0, 1.0, -3.0]);
    let fx = Boxes(vec![jaw], vec![]);
    let keep = tool().diameter / 2.0 + solidcraft_cam_toolpath::fixtures::FIXTURE_CLEARANCE;
    for s in [
        Strategy::Pocket2d { faces: vec![], passes: passes(0.0, -10.0, 5.0, 4.0), rest: false },
        Strategy::Adaptive2d {
            faces: vec![],
            passes: passes(0.0, -10.0, 5.0, 4.0),
            optimal_load: 1.0,
            from_outside: false,
            heavy_bite: Default::default(),
            rest: false,
            new_passes: false,
            corner_to_leave: None,
        },
    ] {
        let tp = generate_with(&K, &setup(), &op(s), &tool(), &geo, None, Some(&fx), Stop::NEVER).unwrap();
        let cuts: Vec<&Move> = tp.moves.iter().filter(|m| matches!(m.kind, MoveKind::Linear | MoveKind::Arc { .. }) && m.to[2] < -1e-9).collect();
        assert!(!cuts.is_empty());
        for m in &cuts {
            let d = outside_box(m.to, jaw.1, jaw.2);
            assert!(d >= keep - 0.01, "a cut at {:?} is {d} from the jaw", m.to);
        }
        let named: Vec<_> =
            tp.findings.iter().filter(|f| matches!(&f.kind, FindingKind::FixtureBlocked { fixture, .. } if fixture == "vise")).collect();
        assert_eq!(named.len(), 1, "{:?}", tp.findings);
        // The rest of the floor is still cut: the far side reaches y = 40 - r.
        let far = cuts.iter().map(|m| m.to[1]).fold(f64::NEG_INFINITY, f64::max);
        assert!(far > 34.9, "{far}");
    }
}

#[test]
fn the_wall_clearance_holds_beside_a_jaw_and_the_floor_clearance_over_it() {
    // George, 2026-12-29: separate Wall and Floor. The pocket's floor runs 2 mm over one jaw's top
    // (the low one, along Y 0) and 7 mm under the other's (the tall one, along Y 40).
    use solidcraft_cam_model::FixtureAvoid;
    let geo = Geometry { regions: vec![region(rect(0.0, 0.0, 60.0, 40.0), vec![])], ..Default::default() };
    let (low, tall) = (("low", [-20.0, -10.0, -50.0], [80.0, 1.0, -12.0]), ("tall", [-20.0, 39.0, -50.0], [80.0, 50.0, -3.0]));
    let r = tool().diameter / 2.0;
    let mut p = passes(0.0, -10.0, 20.0, 4.0);
    p.axial_stock_to_leave = 0.0;
    let s = Strategy::Pocket2d { faces: vec![], passes: p, rest: false };
    let nearest = |radial: f64, axial: f64| {
        let fx = Avoiding(Boxes(vec![low, tall], vec![]), FixtureAvoid { radial, axial });
        let tp = generate_with(&K, &setup(), &op(s.clone()), &tool(), &geo, None, Some(&fx), Stop::NEVER).unwrap();
        let ends: Vec<[f64; 3]> =
            tp.moves.iter().filter(|m| matches!(m.kind, MoveKind::Linear | MoveKind::Arc { .. }) && m.to[2] < -9.99).map(|m| m.to).collect();
        assert!(!ends.is_empty());
        let near = |j: (&str, [f64; 3], [f64; 3])| ends.iter().map(|p| outside_box(*p, j.1, j.2)).fold(f64::INFINITY, f64::min);
        (near(low), near(tall))
    };
    // Floor 5 is more than the 2 there are: off the low jaw too, but only by Wall.
    let (over, beside) = nearest(0.5, 5.0);
    assert!(over >= r + 0.5 - 1e-6 && beside >= r + 0.5 - 1e-6 && beside < r + 1.5, "low {over}, tall {beside}");
    // Floor .5 is less: over the low jaw as if it weren't there, still Wall 5 off the tall one.
    let (over, beside) = nearest(5.0, 0.5);
    assert!(over < r && beside >= r + 5.0 - 1e-6 && beside < r + 6.0, "low {over}, tall {beside}");
}

/// [`Avoiding`] whose vise has a name and jaws, as a setup's has.
struct Named(Avoiding);

impl solidcraft_cam_toolpath::fixtures::Fixtures for Named {
    fn section(&self, low: f64, high: f64, tol: f64) -> Result<Vec<(String, Region2)>, String> {
        self.0.section(low, high, tol)
    }
    fn top(&self) -> Option<f64> {
        self.0.top()
    }
    fn unchecked(&self) -> Vec<(String, String)> {
        self.0.unchecked()
    }
    fn names(&self) -> Vec<String> {
        self.0.names()
    }
    fn avoid(&self) -> solidcraft_cam_model::FixtureAvoid {
        self.0.avoid()
    }
    fn piece(&self, name: &str, at: Vec2, reach: f64, low: f64, high: f64) -> Option<String> {
        let gap = |a: &[f64; 3], b: &[f64; 3]| (a[0] - at.x).max(at.x - b[0]).max(0.0).hypot((a[1] - at.y).max(at.y - b[1]).max(0.0));
        let met = |(n, a, b): &&(&str, [f64; 3], [f64; 3])| *n == name && gap(a, b) <= reach && a[2] <= high && b[2] >= low;
        self.0.0.0.iter().find(met).map(|(_, a, _)| format!("4 in vise {} jaw", if a[1] < 0.0 { "fixed" } else { "moving" }))
    }
}

#[test]
fn a_vise_just_under_the_cut_is_called_by_its_name() {
    // George's trial part (2026-12-24): jaws .0036" under the cut, inside the clearance but not
    // touched. Contour, Pocket, Face and Chamfer said the vise's id in the setup, only Adaptive its name.
    let geo = Geometry { regions: vec![region(rect(0.0, 0.0, 60.0, 40.0), vec![])], ..Default::default() };
    let top = -10.0 - 0.0036 * 25.4;
    let jaws = Boxes(vec![("vise", [-20.0, -40.0, -60.0], [80.0, 1.0, top]), ("vise", [-20.0, 39.0, -60.0], [80.0, 80.0, top])], vec![]);
    let fx = Named(Avoiding(jaws, solidcraft_cam_model::FixtureAvoid { radial: 2.54, axial: 2.54 }));
    let mut p = passes(0.0, -10.0, 5.0, 4.0);
    p.axial_stock_to_leave = 0.0;
    let contour = contour_outside(p.clone());
    let pocket = Strategy::Pocket2d { faces: vec![], passes: p.clone(), rest: false };
    let adaptive = Strategy::Adaptive2d {
        faces: vec![],
        passes: p,
        optimal_load: 1.0,
        from_outside: true,
        heavy_bite: Default::default(),
        rest: false,
        new_passes: false,
        corner_to_leave: None,
    };
    for s in [contour, pocket, adaptive] {
        let t = generate_with(&K, &setup(), &op(s.clone()), &tool(), &geo, None, Some(&fx), Stop::NEVER).unwrap();
        let blocked = |f: &Finding| if let FindingKind::FixtureBlocked { fixture, .. } = &f.kind { Some(fixture.clone()) } else { None };
        let called: Vec<String> = t.findings.iter().filter_map(blocked).collect();
        assert!(!called.is_empty() && called.iter().all(|n| n.starts_with("4 in vise ") && n.ends_with(" jaw")), "{s:?}: {called:?}");
    }
}

#[test]
fn a_cut_kept_off_low_jaws_names_the_clearance_that_cuts_it() {
    // A look-alike of George's trial part (2026-12-24): cut from outside down to .0036" over the vise's
    // jaws, which reach under both long sides; the .100" default left those sides uncut.
    let geo = Geometry { regions: vec![region(rect(0.0, 0.0, 60.0, 40.0), vec![])], ..Default::default() };
    let (gap, inch) = (0.0036 * 25.4, 25.4);
    let jaws = |top: f64| Boxes(vec![("vise", [-20.0, -40.0, -60.0], [80.0, 1.0, top]), ("vise", [-20.0, 39.0, -60.0], [80.0, 80.0, top])], vec![]);
    let run = |strategy: &Strategy, top: f64, off: f64| {
        let fx = Avoiding(jaws(top), solidcraft_cam_model::FixtureAvoid { radial: off, axial: off });
        generate_with(&K, &setup(), &op(strategy.clone()), &tool(), &geo, None, Some(&fx), Stop::NEVER).unwrap()
    };
    let said = |t: &Toolpath| -> Vec<Vec<f64>> {
        let less = t.findings.iter().filter_map(|f| match &f.kind {
            FindingKind::Note { text, lengths } if text.contains("Clearance to fixtures (Floor) is {}. At {} the tool runs over vise and this is cut") => Some(lengths.clone()),
            _ => None,
        });
        less.collect()
    };
    let blocked = |t: &Toolpath| t.findings.iter().filter(|f| matches!(f.kind, FindingKind::FixtureBlocked { .. })).count();
    let mut p = passes(0.0, -10.0, 5.0, 4.0);
    p.axial_stock_to_leave = 0.0;
    let pocket = Strategy::Pocket2d { faces: vec![], passes: p.clone(), rest: false };
    let outside = Strategy::Adaptive2d {
        faces: vec![],
        passes: p,
        optimal_load: 1.0,
        from_outside: true,
        heavy_bite: Default::default(),
        rest: false,
        new_passes: false,
        corner_to_leave: None,
    };
    for s in [pocket, outside] {
        let kept = run(&s, -10.0 - gap, 0.1 * inch);
        assert_eq!(blocked(&kept), 1, "{:?}", kept.findings);
        let less = said(&kept);
        assert!(less.len() == 1 && (less[0][0] - 0.1 * inch).abs() < 1e-9 && (less[0][1] - 0.003 * inch).abs() < 1e-9, "{less:?}");
        // And so it is: at that clearance nothing is left out and nothing more is said.
        let cut = run(&s, -10.0 - gap, less[0][1]);
        assert!(blocked(&cut) == 0 && said(&cut).is_empty(), "{:?}", cut.findings);
        // Jaws above the cut, or less than .001" under it: no clearance is named.
        for top in [-6.0, -10.0, -10.0 - 0.0005 * inch] {
            let t = run(&s, top, 0.1 * inch);
            assert!(blocked(&t) > 0 && said(&t).is_empty(), "{top}: {:?}", t.findings);
        }
    }
}

#[test]
fn a_clamp_taller_than_the_retract_height_lifts_every_link_over_it() {
    // A clamp beside the pocket standing 30 high (the retract height is 5, the clearance 15):
    // nothing is taken from the floor, the moves come down and go up as before, and every move
    // above the stock top runs at the clamp top plus the clearance or higher.
    let geo = Geometry { regions: vec![region(rect(0.0, 0.0, 60.0, 40.0), vec![])], ..Default::default() };
    let fx = Boxes(vec![("clamp", [70.0, 0.0, -20.0], [80.0, 40.0, 30.0])], vec![]);
    let s = Strategy::Pocket2d { faces: vec![], passes: passes(0.0, -10.0, 5.0, 4.0), rest: false };
    let with = generate_with(&K, &setup(), &op(s.clone()), &tool(), &geo, None, Some(&fx), Stop::NEVER).unwrap();
    let without = generate(&K, &setup(), &op(s), &tool(), &geo).unwrap();
    let high = 30.0 + solidcraft_cam_toolpath::fixtures::FIXTURE_CLEARANCE;
    // A descent stops at the feed height on its way down (straight down, where it would have
    // passed anyway): every other move above the stock top runs at the clamp top plus the
    // clearance or higher, so nothing goes sideways below it.
    let mut at = [f64::NAN; 3];
    for m in &with.moves {
        let between = m.to[2] > 1e-9 && m.to[2] < high - 1e-9;
        let straight_down = (m.to[0] - at[0]).abs() < 1e-9 && (m.to[1] - at[1]).abs() < 1e-9 && m.to[2] < at[2];
        assert!(!between || straight_down, "a move between the stock and the clamp top: {at:?} -> {:?}", m.to);
        at = m.to;
    }
    // The only finding: this tool has no holder, so only its flutes and shank were kept out.
    assert!(
        with.findings.iter().all(|f| matches!(&f.kind, FindingKind::Note { text, .. } if text.starts_with("The tool has no holder"))),
        "{:?}",
        with.findings
    );
    assert_eq!(with.findings.len(), 1);
    let cut = |t: &Toolpath| t.moves.iter().filter(|m| m.to[2] < -1e-9).count();
    assert_eq!(cut(&with), cut(&without));
}

#[test]
fn an_unchecked_fixture_is_named_and_the_moves_are_as_without_it() {
    let geo = Geometry { regions: vec![region(rect(0.0, 0.0, 60.0, 40.0), vec![])], ..Default::default() };
    let fx = Boxes(vec![], vec![("step clamp", "its model is missing")]);
    let s = Strategy::Pocket2d { faces: vec![], passes: passes(0.0, -10.0, 5.0, 4.0), rest: false };
    let with = generate_with(&K, &setup(), &op(s.clone()), &tool(), &geo, None, Some(&fx), Stop::NEVER).unwrap();
    let without = generate(&K, &setup(), &op(s), &tool(), &geo).unwrap();
    assert_eq!(with.moves, without.moves);
    assert!(
        with.findings
            .iter()
            .any(|f| matches!(&f.kind, FindingKind::FixtureUnchecked { fixture, reason } if fixture == "step clamp" && reason.contains("missing")))
    );
    // Named where the operation starts cutting, never at the origin (Bench Ben, #209).
    assert!(with.findings.iter().all(|f| f.at != [0.0; 3]), "{:?}", with.findings);
}

/// Every point a cutting move passes through, its lines sampled every 0.1 mm.
fn cut_points(tp: &Toolpath, below: f64) -> Vec<[f64; 3]> {
    let mut out = Vec::new();
    let mut at = [f64::NAN; 3];
    for m in &tp.moves {
        if matches!(m.kind, MoveKind::Section { .. }) {
            continue;
        }
        if matches!(m.kind, MoveKind::Linear | MoveKind::Arc { .. }) && m.to[2] < below && at[0].is_finite() {
            let n = ((m.to[0] - at[0]).hypot(m.to[1] - at[1]) / 0.1).ceil().max(1.0) as usize;
            for k in 0..=n {
                let t = k as f64 / n as f64;
                if matches!(m.kind, MoveKind::Linear) || k == n {
                    out.push([at[0] + (m.to[0] - at[0]) * t, at[1] + (m.to[1] - at[1]) * t, at[2] + (m.to[2] - at[2]) * t]);
                }
            }
        }
        at = m.to;
    }
    out
}

#[test]
fn pocket_rings_with_radial_stock_never_close_over_a_thin_finger() {
    // A 2 mm wide clamp finger standing in a 60 x 40 pocket, radial stock 3 (more than the 1 mm
    // clearance): the rings run on the tool centres closed by r + 3, which would fill the finger's
    // 2 + 2 x 6 = 14 wide notch (narrower than 2 x 8); the keep-out grown by r + 3 keeps every
    // tool centre r + 1 off the finger at every level (Bench Ben, #209).
    let geo = Geometry { regions: vec![region(rect(0.0, 0.0, 60.0, 40.0), vec![])], ..Default::default() };
    let finger = ("finger", [29.0, 25.0, -50.0], [31.0, 45.0, 10.0]);
    let fx = Boxes(vec![finger], vec![]);
    let mut p = passes(0.0, -10.0, 5.0, 4.0);
    p.radial_stock_to_leave = 3.0;
    let s = Strategy::Pocket2d { faces: vec![], passes: p, rest: false };
    let tp = generate_with(&K, &setup(), &op(s), &tool(), &geo, None, Some(&fx), Stop::NEVER).unwrap();
    let keep = tool().diameter / 2.0 + solidcraft_cam_toolpath::fixtures::FIXTURE_CLEARANCE;
    let pts = cut_points(&tp, -1e-9);
    assert!(!pts.is_empty());
    for q in &pts {
        let d = outside_box(*q, finger.1, finger.2);
        assert!(d >= keep - 0.01, "a cut at {q:?} is {d} from the finger");
    }
}

#[test]
fn facing_rings_say_they_go_in_by_a_ramp_or_plunge() {
    let geo = Geometry::default();
    let fx = Boxes(vec![("clamp", [40.0, 20.0, 1.0], [60.0, 30.0, 10.0])], vec![]);
    let tp = generate_with(
        &K,
        &setup(),
        &op(Strategy::Face { passes: passes(1.0, 0.0, 1.0, 6.0), ends: None, finish_depth: 0.0, direction: Default::default(), outline: Vec::new(), boundary: None }),
        &tool(),
        &geo,
        None,
        Some(&fx),
        Stop::NEVER,
    )
    .unwrap();
    assert!(tp.findings.iter().any(|f| matches!(&f.kind, FindingKind::Note { text, .. } if text.contains("face mill can't"))), "{:?}", tp.findings);
}

#[test]
fn a_strategy_that_does_not_keep_out_yet_names_every_fixture_as_unchecked() {
    // Every 2.5D strategy built here keeps out now; the words a later one would carry.
    let fx = Boxes(vec![("vise", [-20.0, -10.0, -50.0], [80.0, -2.0, -3.0])], vec![]);
    let found = solidcraft_cam_toolpath::fixtures::not_checked_by(&fx, "bore", [0.0; 3]);
    assert!(
        found.iter().any(|f| matches!(&f.kind, FindingKind::FixtureUnchecked { fixture, reason } if fixture == "vise" && reason.contains("bore")))
    );
}

#[test]
fn a_slot_under_a_clamp_is_cut_either_side_of_it_and_the_stretch_named() {
    // A slot along y = 20 from x 0 to 100; a clamp (x 45..55, y 25..40, top -3) keeps the tool
    // centre k = 5 + c + 0.05 off it (radius, clearance c, section tolerance): the path is inside
    // that from x = 45 - sqrt(k^2 - 5^2) to 55 + the same, so 10 + 2 sqrt(k^2 - 25) is left out
    // (to 0.1: the grown corner is the kernel's offset).
    let geo = Geometry { paths: vec![vec![Seg2::Line { a: v(0.0, 20.0), b: v(100.0, 20.0) }]], ..Default::default() };
    let clamp = ("clamp", [45.0, 25.0, -50.0], [55.0, 40.0, -3.0]);
    let fx = Boxes(vec![clamp], vec![]);
    let mut p = passes(0.0, -5.0, 2.5, 1.0);
    p.ramp_angle = Some(5f64.to_radians());
    let s = Strategy::Slot { edges: vec![], passes: p };
    let tp = generate_with(&K, &setup(), &op(s), &tool(), &geo, None, Some(&fx), Stop::NEVER).unwrap();
    let keep = tool().diameter / 2.0 + solidcraft_cam_toolpath::fixtures::FIXTURE_CLEARANCE;
    let cuts: Vec<&Move> = tp.moves.iter().filter(|m| matches!(m.kind, MoveKind::Linear | MoveKind::Arc { .. }) && m.to[2] < -2.0).collect();
    assert!(!cuts.is_empty());
    for m in &cuts {
        assert!(outside_box(m.to, clamp.1, clamp.2) >= keep - 0.01, "a cut at {:?}", m.to);
    }
    // Both sides are cut to full depth.
    assert!(tp.moves.iter().any(|m| m.to[2] <= -5.0 + 1e-9 && m.to[0] < 40.0));
    assert!(tp.moves.iter().any(|m| m.to[2] <= -5.0 + 1e-9 && m.to[0] > 60.0));
    let lens: Vec<f64> = tp
        .findings
        .iter()
        .filter_map(|f| match &f.kind {
            FindingKind::FixtureBlocked { fixture, length } if fixture == "clamp" => Some(*length),
            _ => None,
        })
        .collect();
    let k = 5.0 + solidcraft_cam_toolpath::fixtures::FIXTURE_CLEARANCE + 0.05;
    let expect = 10.0 + 2.0 * (k * k - 25.0).sqrt();
    assert!(matches!(lens.as_slice(), [l] if (l - expect).abs() < 0.1), "{lens:?}, expected {expect}");
    assert!(!tp.findings.iter().any(|f| matches!(&f.kind, FindingKind::FixtureUnchecked { .. })));
}

#[test]
fn a_chamfer_by_a_clamp_leaves_out_the_edge_under_it_and_lifts_over_it() {
    // A 40 mm square plate (top 0) with a clamp standing past its +Y edge (y 44..60, top 0.5):
    // the chamfer along that edge is left out and named; every cut keeps clear of the clamp, and
    // every move over the clamp is above its top plus the clearance.
    let mut t = tool();
    t.kind = ToolKind::ChamferMill;
    t.tip_angle = Some(PI / 2.0);
    let geo = Geometry { regions: vec![region(rect(0.0, 0.0, 40.0, 40.0), vec![])], top: Some(0.0), ..Default::default() };
    let clamp = ("clamp", [-20.0, 44.0, -50.0], [60.0, 60.0, 0.5]);
    let fx = Boxes(vec![clamp], vec![]);
    let s = Strategy::Chamfer2d {
        past_model: true,
        edges: vec![],
        width: 0.5,
        tip_offset: 1.0,
        leads: None,
        profile: EdgeProfile::Chamfer,
        cusp: DEFAULT_CHAMFER_CUSP,
        open_chain: false,
    };
    let tp = generate_with(&K, &setup(), &op(s), &t, &geo, None, Some(&fx), Stop::NEVER).unwrap();
    let clear = solidcraft_cam_toolpath::fixtures::FIXTURE_CLEARANCE;
    let cuts: Vec<&Move> = tp.moves.iter().filter(|m| matches!(m.kind, MoveKind::Linear | MoveKind::Arc { .. }) && m.to[2] < 0.0).collect();
    assert!(!cuts.is_empty());
    for m in &cuts {
        assert!(outside_box(m.to, clamp.1, clamp.2) >= clear - 0.01, "a cut at {:?}", m.to);
        assert!(m.to[1] < 40.0 + 5.0, "a cut along the clamped edge at {:?}", m.to);
    }
    for m in &tp.moves {
        if outside_box(m.to, clamp.1, clamp.2) < 1e-9 {
            assert!(m.to[2] >= clamp.2[2] + clear - 1e-9, "over the clamp at {:?}", m.to);
        }
    }
    assert!(tp.findings.iter().any(|f| matches!(&f.kind, FindingKind::FixtureBlocked { fixture, length } if fixture == "clamp" && *length > 40.0)));
    assert!(!tp.findings.iter().any(|f| matches!(&f.kind, FindingKind::FixtureUnchecked { .. })));
}

/// With a flat at the tip the tool runs half of it farther out, so a clamp beside the edge must stand
/// that much farther off for the edge to be cut, and the cuts keep as clear of it.
#[test]
fn a_chamfer_with_a_flat_tip_keeps_clear_of_a_clamp_from_where_it_really_runs() {
    let geo = Geometry { regions: vec![region(rect(0.0, 0.0, 40.0, 40.0), vec![])], top: Some(0.0), ..Default::default() };
    let made = |flat: Option<f64>, from: f64| {
        let t = Tool { kind: ToolKind::ChamferMill, tip_angle: Some(PI / 2.0), tip_diameter: flat, ..tool() };
        let s = Strategy::Chamfer2d {
            past_model: true,
            edges: vec![],
            width: 0.5,
            tip_offset: 1.0,
            leads: None,
            profile: EdgeProfile::Chamfer,
            cusp: DEFAULT_CHAMFER_CUSP,
            open_chain: false,
        };
        let fx = Boxes(vec![("clamp", [-20.0, from, -50.0], [60.0, 70.0, 0.5])], vec![]);
        generate_with(&K, &setup(), &op(s), &t, &geo, None, Some(&fx), Stop::NEVER).unwrap()
    };
    let far_side = |tp: &Toolpath| {
        let cuts = tp.moves.iter().filter(|m| matches!(m.kind, MoveKind::Linear | MoveKind::Arc { .. }) && m.to[2] < 0.0);
        cuts.map(|m| m.to[1]).fold(f64::NEG_INFINITY, f64::max)
    };
    // The nearest a clamp may stand with the edge at Y 40 still cut, and how far out that cut runs.
    let nearest = |flat: Option<f64>| {
        (0..400).map(|i| 41.0 + 0.05 * f64::from(i)).find_map(|from| {
            let tp = made(flat, from);
            let whole = !tp.findings.iter().any(|f| matches!(f.kind, FindingKind::FixtureBlocked { .. }));
            whole.then(|| (from, far_side(&tp)))
        })
    };
    let (sharp, flat) = (nearest(None).unwrap(), nearest(Some(1.0)).unwrap());
    assert!((flat.1 - sharp.1 - 0.5).abs() < 0.01, "the cut runs {sharp:?} sharp, {flat:?} flat");
    assert!((flat.0 - sharp.0 - 0.5).abs() < 0.11, "the clamp may stand {sharp:?} sharp, {flat:?} flat");
}

/// A 40 mm square held in a vise whose jaws (top -3) stand 2 mm off its -Y and +Y sides.
fn vise_jaws() -> Boxes {
    Boxes(vec![("vise", [-20.0, -12.0, -50.0], [60.0, -2.0, -3.0]), ("vise", [-20.0, 42.0, -50.0], [60.0, 52.0, -3.0])], vec![])
}

fn contour_in_vise(p: Passes) -> Toolpath {
    let geo = Geometry { regions: vec![region(rect(0.0, 0.0, 40.0, 40.0), vec![])], ..Default::default() };
    let s = Strategy::Contour2d {
        edges: vec![],
        passes: p,
        side: Side::Outside,
        stepovers: 1,
        finish_passes: 0,
        finish_stepover: 0.0,
        tabs: None,
        entry: None,
        open_chain: false,
        sides: vec![],
        spring_pass: false,
        full_passes: false,
        silhouette: None,
    };
    generate_with(&K, &setup(), &op(s), &tool(), &geo, None, Some(&vise_jaws()), Stop::NEVER).unwrap()
}

/// Every cut point at or below the jaws' reach is the tool radius plus the clearance off both.
fn assert_clear_of_jaws(tp: &Toolpath) {
    let keep = tool().diameter / 2.0 + solidcraft_cam_toolpath::fixtures::FIXTURE_CLEARANCE;
    let jaws = vise_jaws().0;
    let cuts: Vec<&Move> = tp.moves.iter().filter(|m| matches!(m.kind, MoveKind::Linear | MoveKind::Arc { .. }) && m.to[2] < -2.0 + 1e-9).collect();
    assert!(!cuts.is_empty());
    for m in cuts {
        for j in &jaws {
            assert!(outside_box(m.to, j.1, j.2) >= keep - 0.01, "a cut at {:?}", m.to);
        }
    }
}

#[test]
fn a_contour_in_a_vise_leaves_out_the_stretches_by_the_jaws_and_names_each() {
    // The tool centre runs 5 mm off the square; the jaws (2 mm off it) keep it 5 + c off them
    // (clearance c), to y = 3 + c and y = 37 - c (and the fixture section's tolerance, 0.05). By
    // each jaw it leaves out the whole 40 mm side, both corner arcs and 3 + c up each side:
    // 40 + 2 x 7.854 + 2 (3 + c).
    let tp = contour_in_vise(passes(0.0, -5.0, 5.0, 1.0));
    assert_clear_of_jaws(&tp);
    let blocked: Vec<(f64, f64)> = tp
        .findings
        .iter()
        .filter_map(|f| match &f.kind {
            FindingKind::FixtureBlocked { fixture, length } if fixture == "vise" => Some((f.at[1], *length)),
            _ => None,
        })
        .collect();
    assert_eq!(blocked.len(), 2, "{:?}", tp.findings);
    let expect = 40.0 + 5.0 * std::f64::consts::PI + 2.0 * (3.0 + solidcraft_cam_toolpath::fixtures::FIXTURE_CLEARANCE);
    for (_, len) in &blocked {
        assert!((len - expect).abs() < 0.15, "left out {len}, expected {expect}");
    }
    assert!(blocked.iter().any(|b| b.0 < 20.0) && blocked.iter().any(|b| b.0 > 20.0));
    // The sides between the jaws are cut at full depth.
    assert!(tp.moves.iter().any(|m| m.to[2] <= -5.0 + 1e-9 && (m.to[0] + 5.0).abs() < 1e-6 && m.to[1] > 4.0 && m.to[1] < 36.0));
    assert!(!tp.findings.iter().any(|f| matches!(&f.kind, FindingKind::FixtureUnchecked { .. })));
}

/// Stock seen from above, from `z` -10 to 0.
struct Slab(Vec<Region2>);

impl solidcraft_cam_toolpath::remaining::Remaining for Slab {
    fn section(&self, low: f64, high: f64, _tol: f64) -> Result<Vec<Region2>, String> {
        Ok(if low <= 0.0 && high >= -10.0 { self.0.clone() } else { Vec::new() })
    }
    fn top(&self) -> Option<f64> {
        Some(0.0)
    }
}

/// Whether a contour runs in the air decides a note alone: a kernel that can't say where its last
/// pass lies loses the note, never the passes.
#[test]
fn a_contour_the_kernel_cannot_place_in_its_stock_is_cut_all_the_same() {
    // The stock is a frame all round the part, out of the tool's reach. Its opening has a corner
    // level with the middle of the part's side, where only the kernel can say what lies inside.
    let at = [(-30.0, -30.0), (70.0, -30.0), (75.0, 20.0), (70.0, 70.0), (-30.0, 70.0)].map(|(x, y)| Vec2::new(x, y));
    let opening = Loop2 { segs: (0..5).map(|k| Seg2::Line { a: at[k], b: at[(k + 1) % 5] }).collect() };
    let frame = region(rect(-60.0, -60.0, 100.0, 100.0), vec![opening]);
    let stock = Slab(vec![frame]);
    let s = Strategy::Contour2d {
        edges: vec![],
        passes: passes(0.0, -5.0, 2.5, 2.0),
        side: Side::Outside,
        stepovers: 5,
        finish_passes: 0,
        finish_stepover: 0.0,
        tabs: None,
        entry: None,
        open_chain: false,
        sides: vec![],
        spring_pass: false,
        full_passes: false,
        silhouette: None,
    };
    let geo = Geometry { regions: vec![region(rect(0.0, 0.0, 40.0, 40.0), vec![])], ..Default::default() };
    let made = |place: usize| {
        let kernel = Refusing { asked: 0.into(), place: place.into(), after: usize::MAX, of: 0 };
        let tp = generate_with(&kernel, &setup(), &op(s.clone()), &tool(), &geo, Some(&stock), None, Stop::NEVER);
        (tp, place.wrapping_sub(kernel.place.load(std::sync::atomic::Ordering::Relaxed)))
    };
    let said = |tp: &Toolpath| format!("{:?}", tp.findings).contains("Nothing to cut here");
    let (whole, places) = made(usize::MAX);
    let whole = whole.unwrap();
    assert!(said(&whole) && places > 0, "{places} {:?}", whole.findings);
    let (cut, _) = made(places - 1);
    let cut = cut.unwrap();
    assert!(!said(&cut), "{:?}", cut.findings);
    assert_eq!(cut.moves, whole.moves);
}

#[test]
fn a_contour_trimmed_to_its_stock_among_jaws_and_tabs_leaves_only_what_full_laps_leave() {
    // The 40 mm square in the vise, its stock 1 mm out on three sides and 9 mm on +X: the outer
    // passes meet stock only there. Two 6 mm tabs hold the part.
    let geo = Geometry { regions: vec![region(rect(0.0, 0.0, 40.0, 40.0), vec![])], ..Default::default() };
    let tabs = Tabs { placement: TabPlacement::Even { count: 2 }, width: 6.0, height: 1.0, ramp: false };
    let s = Strategy::Contour2d {
        edges: vec![],
        passes: passes(0.0, -5.0, 2.5, 2.0),
        side: Side::Outside,
        stepovers: 5,
        finish_passes: 0,
        finish_stepover: 0.0,
        tabs: Some(tabs),
        entry: None,
        open_chain: false,
        sides: vec![],
        spring_pass: false,
        full_passes: false,
        silhouette: None,
    };
    let stock = Slab(vec![region(rect(-1.0, -1.0, 49.0, 41.0), vec![])]);
    let made = |rem: Option<&dyn solidcraft_cam_toolpath::remaining::Remaining>| {
        generate_with(&K, &setup(), &op(s.clone()), &tool(), &geo, rem, Some(&vise_jaws()), Stop::NEVER).unwrap()
    };
    let (full, trimmed) = (made(None), made(Some(&stock)));
    assert_clear_of_jaws(&trimmed);
    // Each jaw is named once, as full laps name it.
    let blocked = |t: &Toolpath| t.findings.iter().filter(|f| matches!(f.kind, FindingKind::FixtureBlocked { .. })).count();
    assert_eq!((blocked(&trimmed), blocked(&full)), (2, 2), "{:?}", trimmed.findings);
    let r = tool().diameter / 2.0;
    let (whole, kept) = (cut_points_at(&full.moves, -5.0, 0.5), cut_points_at(&trimmed.moves, -5.0, 0.5));
    assert!(kept.len() < whole.len() * 3 / 4, "{} of {}", kept.len(), whole.len());
    let clears = |cuts: &[Vec2], p: Vec2, r: f64| cuts.iter().any(|c| c.dist(p) <= r);
    let (mut cleared, mut missed) = (0, 0);
    for i in 0..=100 {
        for j in 0..=84 {
            let p = Vec2::new(-1.0 + 0.5 * f64::from(i), -1.0 + 0.5 * f64::from(j));
            if clears(&whole, p, r - 0.01) {
                cleared += 1;
                missed += usize::from(!clears(&kept, p, r + 0.02));
            }
        }
    }
    assert!(cleared > 500, "{cleared}");
    assert_eq!(missed, 0, "of {cleared}");
}

/// The length of the feed moves at depth `z` of a toolpath.
fn fed_at(tp: &Toolpath, z: f64) -> f64 {
    let mut at = [f64::NAN; 3];
    let mut fed = 0.0;
    for m in tp.moves.iter().filter(|m| !matches!(m.kind, MoveKind::Section { .. })) {
        if matches!(m.kind, MoveKind::Linear | MoveKind::Arc { .. }) && (at[2] - z).abs() < 1e-9 && (m.to[2] - z).abs() < 1e-9 {
            fed += move_length(at, m);
        }
        at = m.to;
    }
    fed
}

/// A pass goes round the part's square corner on an arc, so it comes nearer the stock's square
/// corner than its side is to the stock's side. A pass 3 mm out of a stock 2 mm out passes its
/// corners 0.17 mm clear and is left out, not cut at the corners with the sides fed across in
/// the air (Bill's engine run, 2026-12-23: 2.7 laps for 2). One 2.6 mm out does cut the corners'
/// tips, 0.23 mm deep, and is kept there.
#[test]
fn a_contour_pass_that_only_goes_near_the_stocks_corners_is_left_out_and_one_that_cuts_them_is_kept() {
    let geo = Geometry { regions: vec![region(rect(0.0, 0.0, 60.0, 40.0), vec![])], ..Default::default() };
    let made = |stepover: f64, stepovers: u32, stock: Option<&dyn solidcraft_cam_toolpath::remaining::Remaining>| {
        let s = Strategy::Contour2d {
            edges: vec![],
            passes: passes(0.0, -5.0, 5.0, stepover),
            side: Side::Outside,
            stepovers,
            finish_passes: 0,
            finish_stepover: 0.0,
            tabs: None,
            entry: None,
            open_chain: false,
            sides: vec![],
            spring_pass: false,
            full_passes: false,
            silhouette: None,
        };
        generate_with(&K, &setup(), &op(s), &tool(), &geo, stock, None, Stop::NEVER).unwrap()
    };
    let stock = Slab(vec![region(rect(-2.0, -2.0, 62.0, 42.0), vec![])]);
    let r = tool().diameter / 2.0;
    let lap = |out: f64| 200.0 + 2.0 * PI * (r + out);
    // Passes 7.5, 6, 4.5, 3, 1.5 and 0 out: the last two only, each a whole lap.
    let tp = made(1.5, 6, Some(&stock));
    let fed = fed_at(&tp, -5.0);
    // (And the short step in from one to the other, as two passes with no stock to look at have.)
    let two = fed_at(&made(1.5, 2, None), -5.0);
    assert!((fed - two).abs() < 0.01 && (0.0..6.0).contains(&(fed - lap(1.5) - lap(0.0))), "{fed} for {two}: {} and {}", lap(1.5), lap(0.0));
    // Passes 2.6 and 0 out: the first cuts the four tips (2.83 mm out) and is not left out.
    let (full, tp) = (made(2.6, 2, None), made(2.6, 2, Some(&stock)));
    assert!(fed_at(&tp, -5.0) > lap(0.0) + 4.0, "{} for a lap of {}", fed_at(&tp, -5.0), lap(0.0));
    let clears = |tp: &Toolpath, p: Vec2| cut_points_at(&tp.moves, -5.0, 0.05).iter().any(|c| c.dist(p) <= r + 0.001);
    for p in [Vec2::new(-1.9, -1.9), Vec2::new(61.9, -1.9), Vec2::new(61.9, 41.9), Vec2::new(-1.9, 41.9)] {
        assert!(clears(&full, p) && clears(&tp, p), "the corner at {p:?}");
    }
}

/// A [`Slab`] shown by a reader whose walls stand this far out and whose sections add `.14`.
struct SkinnedSlab(Vec<Region2>, f64);

impl solidcraft_cam_toolpath::remaining::Remaining for SkinnedSlab {
    fn section(&self, low: f64, high: f64, tol: f64) -> Result<Vec<Region2>, String> {
        Slab(self.0.clone()).section(low, high, tol)
    }
    fn top(&self) -> Option<f64> {
        Some(0.0)
    }
    fn wall_skin(&self) -> f64 {
        self.1
    }
    fn section_spread(&self, _tol: f64) -> f64 {
        0.14
    }
}

#[test]
fn a_contour_pass_that_only_touches_what_the_stocks_reader_adds_is_left_out() {
    // Stock 2 mm out, shown 2.2 out: its tips stand 2.83 mm from the part's corners and show at
    // 3.11, so the pass 3 mm out went down at each corner to cut air. A pass 1.5 out still cuts.
    let geo = Geometry { regions: vec![region(rect(0.0, 0.0, 60.0, 40.0), vec![])], ..Default::default() };
    let s = Strategy::Contour2d {
        edges: vec![],
        passes: passes(0.0, -10.0, 5.0, 1.5),
        side: Side::Outside,
        stepovers: 6,
        finish_passes: 0,
        finish_stepover: 0.0,
        tabs: None,
        entry: None,
        open_chain: false,
        sides: vec![],
        spring_pass: false,
        full_passes: false,
        silhouette: None,
    };
    let made = |stock: &dyn solidcraft_cam_toolpath::remaining::Remaining| {
        generate_with(&K, &setup(), &op(s.clone()), &tool(), &geo, Some(stock), None, Stop::NEVER).unwrap().moves
    };
    let shown = SkinnedSlab(vec![region(rect(-2.2, -2.2, 62.2, 42.2), vec![])], 0.1);
    assert_eq!(made(&shown), made(&Slab(vec![region(rect(-2.0, -2.0, 62.0, 42.0), vec![])])));
    assert!(made(&Slab(shown.0.clone())) != made(&shown), "read as it is shown, the tips are cut");
}

#[test]
fn the_last_roughing_pass_before_a_finish_is_cut_where_stock_may_stand() {
    // Verify Vera, 2026-12-23: three roughing passes and a .010 in finish, the stock shown .02 in
    // outside what the last roughing pass cuts, less than its reader adds. The finish takes the
    // wall's whole height at once, so that pass goes round; those farther out cut air and do not.
    let geo = Geometry { regions: vec![region(rect(0.0, 0.0, 60.0, 40.0), vec![])], ..Default::default() };
    let s = Strategy::Contour2d {
        edges: vec![],
        passes: passes(0.0, -10.0, 5.0, 1.5),
        side: Side::Outside,
        stepovers: 3,
        finish_passes: 1,
        finish_stepover: 0.254,
        tabs: None,
        entry: None,
        open_chain: false,
        sides: vec![],
        spring_pass: false,
        full_passes: false,
        silhouette: None,
    };
    let out = 0.254 + 0.508;
    let shown = SkinnedSlab(vec![region(rect(-out, -out, 60.0 + out, 40.0 + out), vec![])], 0.4);
    let tp = generate_with(&K, &setup(), &op(s), &tool(), &geo, Some(&shown), None, Stop::NEVER).unwrap();
    let r = tool().diameter / 2.0;
    let lap = 200.0 + 2.0 * PI * (r + 0.254);
    let fed = fed_at(&tp, -5.0);
    assert!((lap - 0.01..lap + 1.0).contains(&fed), "one lap at the first depth: {fed} for {lap}");
}

/// A contour round a 60 x 40 block, `deep` down with this `stepdown` and these finishing passes,
/// by a 10 mm tool with 25 mm of flute (changed by `with`).
fn deep_contour(deep: f64, stepdown: f64, finish_passes: u32, with: impl Fn(&mut Tool)) -> Toolpath {
    let s = Strategy::Contour2d {
        edges: vec![],
        passes: Passes { lead_radius: 2.0, ..passes(0.0, -deep, stepdown, 1.0) },
        side: Side::Outside,
        stepovers: 2,
        finish_passes,
        finish_stepover: 0.254,
        tabs: None,
        entry: None,
        open_chain: false,
        sides: vec![],
        spring_pass: false,
        full_passes: false,
        silhouette: None,
    };
    let mut t = tool();
    with(&mut t);
    let geo = Geometry { regions: vec![region(rect(0.0, 0.0, 60.0, 40.0), vec![])], ..Default::default() };
    generate(&K, &setup(), &op(s), &t, &geo).unwrap()
}

/// The depths `moves` cut the bottom side at, in order, each with how far off the part.
fn passes_along_the_bottom(moves: &[Move]) -> Vec<(f64, f64)> {
    let along = |w: &[Move]| w[1].kind == MoveKind::Linear && (w[0].to[0] - w[1].to[0]).abs() > 50.0 && w[1].to[1] < 0.0;
    let round = |v: f64| (v * 1e4).round() / 1e4;
    moves.windows(2).filter(|w| along(w)).map(|w| (round(w[1].to[2]), round(-w[1].to[1] - 5.0))).collect()
}

/// George, 2026-12-23: a stepdown is never deeper than the flutes unless it is typed, and then it
/// is cut as typed and said in red. One pass wherever the flutes reach the bottom.
#[test]
fn a_contour_left_alone_goes_down_in_as_few_even_passes_as_the_flutes_reach() {
    let ours =
        |f: &solidcraft_cam_model::Finding| matches!(&f.kind, FindingKind::Note { text, .. } if text.contains("flute") || text.contains("shank"));
    let notes = |tp: &Toolpath| tp.findings.iter().filter(|f| ours(f)).count();
    let depths = |tp: &Toolpath| {
        let mut z: Vec<f64> = passes_along_the_bottom(&tp.moves).into_iter().map(|(z, _)| z).collect();
        z.dedup();
        z
    };
    let thin = |t: &mut Tool| t.shaft_diameter = 9.0;
    for (deep, want) in [(25.0, vec![-25.0]), (25.005, vec![-25.005]), (30.0, vec![-15.0, -30.0]), (60.0, vec![-20.0, -40.0, -60.0])] {
        let tp = deep_contour(deep, 0.0, 0, thin);
        assert_eq!(depths(&tp), want, "{deep} deep");
        assert!(!tp.findings.iter().any(|f| f.kind.holds_post()) && notes(&tp) == 0, "{deep}: {:?}", tp.findings);
    }
    // With a corner radius the depth under each pass cuts away what the corner left of the wall above:
    // at the full flutes it stayed there, a rib at every depth. One pass that does it all is one.
    let bull = |t: &mut Tool| (t.kind, t.corner_radius, t.shaft_diameter) = (ToolKind::BullNoseEndMill, 1.0, 9.0);
    let ball = |t: &mut Tool| (t.kind, t.shaft_diameter) = (ToolKind::BallEndMill, 9.0);
    for (deep, want) in [(25.0, vec![-25.0]), (48.0, vec![-24.0, -48.0]), (50.0, vec![-50.0 / 3.0, -100.0 / 3.0, -50.0])] {
        for tp in [deep_contour(deep, 0.0, 0, bull), deep_contour(deep, 0.0, 2, bull)] {
            let z = depths(&tp);
            let last = &z[z.len() - want.len()..];
            assert!(last.iter().zip(&want).all(|(a, b)| (a - b).abs() < 1e-3), "{deep} deep: {z:?}");
        }
    }
    assert_eq!(depths(&deep_contour(40.0, 0.0, 0, ball)), [-20.0, -40.0]);
    assert_eq!(depths(&deep_contour(41.0, 0.0, 0, ball)).len(), 3);
    // Typed past the flutes: one pass as typed, in red with both numbers.
    let tp = deep_contour(30.0, 30.0, 0, thin);
    assert_eq!(depths(&tp), [-30.0]);
    let red: Vec<_> = tp.findings.iter().filter(|f| f.kind.holds_post()).map(|f| f.kind.clone()).collect();
    assert_eq!(red, [FindingKind::DeeperThanFlutes { cut: 30.0, flutes: 25.0 }]);
    // No flute length on record: one pass, and it says the depth is not checked.
    let tp = deep_contour(30.0, 0.0, 0, |t| t.flute_length = 0.0);
    assert_eq!((depths(&tp), notes(&tp)), (vec![-30.0], 1), "{:?}", tp.findings);
}

/// What `tp` says in red, and how many of its notes are on the flutes or the shank.
fn on_the_flutes(tp: &Toolpath) -> (Vec<FindingKind>, usize) {
    let red = tp.findings.iter().filter(|f| f.kind.holds_post()).map(|f| f.kind.clone()).collect();
    let ours = |k: &FindingKind| matches!(k, FindingKind::Note { text, .. } if text.contains("flute") || text.contains("shank"));
    (red, tp.findings.iter().filter(|f| ours(&f.kind)).count())
}

/// A bore goes a pitch down a turn, so its flutes are held against that and not the hole's depth. A shank
/// as wide as the cutter still runs beside the wall above them.
#[test]
fn a_bore_says_when_a_turn_goes_past_the_flutes_or_the_shank_runs_beside_the_wall() {
    use solidcraft_cam_toolpath::bore::BoreHole;
    let bored = |pitch: f64, internal: bool, shank: f64, hole: BoreHole| {
        let s = Strategy::Bore {
            holes: vec![],
            internal,
            passes: passes(0.0, -20.0, 0.0, 4.0),
            break_through: None,
            pitch: Some(pitch),
            radial_passes: None,
            finishing_passes: 1,
            spring_pass: false,
            direction: solidcraft_cam_model::CutDirection::Climb,
        };
        let t = Tool { flute_length: 6.0, shoulder_length: 6.0, shaft_diameter: shank, ..tool() };
        on_the_flutes(&generate(&K, &setup(), &op(s), &t, &Geometry { bores: vec![hole], ..Default::default() }).unwrap())
    };
    let hole = BoreHole {
        at: v(0.0, 0.0),
        diameter: 20.0,
        start_diameter: Some(16.0),
        start_bottom: None,
        start_top: None,
        floor: false,
        full: true,
        cone: None,
        bottom: None,
        past_end: 0.0,
    };
    for internal in [true, false] {
        let hole = BoreHole { start_diameter: Some(if internal { 16.0 } else { 24.0 }), ..hole };
        assert_eq!(bored(1.0, internal, 9.0, hole), (vec![], 0), "a relieved shank, internal {internal}");
        assert_eq!(bored(1.0, internal, 10.0, hole), (vec![], 1), "a full shank, internal {internal}");
        assert_eq!(bored(8.0, internal, 9.0, hole), (vec![FindingKind::DeeperThanFlutes { cut: 8.0, flutes: 6.0 }], 0), "internal {internal}");
        // The hole's own bottom, above the end of the flutes.
        assert_eq!(bored(8.0, internal, 10.0, BoreHole { bottom: Some(-5.0), ..hole }), (vec![], 0), "internal {internal}");
    }
}

/// A trace and a chamfer go as deep in one pass as they are asked to, the chamfer's tip being its depth.
#[test]
fn a_trace_and_a_chamfer_say_when_one_pass_goes_past_the_flutes() {
    let t = Tool { flute_length: 6.0, shoulder_length: 6.0, shaft_diameter: 9.0, ..tool() };
    let traced = |stepdown: f64, axial_offset: f64| {
        let s = Strategy::Trace { curves: vec![], sketch_curves: vec![], passes: passes(0.0, -9.0, stepdown, 1.0), axial_offset, chamfer: None };
        let geo = Geometry { paths: vec![vec![Seg2::Line { a: v(0.0, 0.0), b: v(50.0, 0.0) }]], ..Default::default() };
        on_the_flutes(&generate(&K, &setup(), &op(s), &t, &geo).unwrap())
    };
    let past = |cut| (vec![FindingKind::DeeperThanFlutes { cut, flutes: 6.0 }], 0);
    assert_eq!((traced(5.0, 0.0), traced(0.0, 0.0), traced(0.0, 1.0)), ((vec![], 0), past(9.0), past(10.0)));

    let pointed = Tool { kind: ToolKind::ChamferMill, tip_angle: Some(PI / 2.0), flute_length: 3.0, ..tool() };
    let broken = |width: f64, t: &Tool| {
        let s = Strategy::Chamfer2d {
            edges: vec![],
            width,
            tip_offset: 1.0,
            leads: None,
            profile: EdgeProfile::Chamfer,
            cusp: 0.0254,
            past_model: true,
            open_chain: false,
        };
        let geo = Geometry { regions: vec![region(rect(0.0, 0.0, 60.0, 40.0), vec![])], top: Some(0.0), ..Default::default() };
        on_the_flutes(&generate(&K, &setup(), &op(s), t, &geo).unwrap())
    };
    assert_eq!(broken(1.5, &pointed), (vec![], 0));
    let (red, notes) = broken(2.5, &pointed);
    assert!(matches!(red[..], [FindingKind::DeeperThanFlutes { cut, flutes: 3.0 }] if (cut - 3.5).abs() < 1e-9) && notes == 0, "{red:?}");
    // In steps each pass takes a hair.
    assert_eq!(broken(3.5, &Tool { kind: ToolKind::BallEndMill, corner_radius: 5.0, flute_length: 3.0, ..tool() }), (vec![], 0));
}

/// The metal past the flutes can't be cut by a shank: a finish on a wall deeper than they are goes
/// all the way down in even depths, one finishing pass after the other, on the same line at each
/// depth, after every roughing depth (Verify Vera, 2026-12-23). A shank as wide as the cutter
/// beside the wall just finished is said.
#[test]
fn a_finish_on_a_wall_deeper_than_the_flutes_goes_round_at_even_depths() {
    let tp = deep_contour(30.0, 0.0, 3, |_| {});
    let cut = passes_along_the_bottom(&tp.moves);
    let (rough, finish) = cut.split_at(4);
    assert!(rough.iter().all(|(_, off)| *off > 0.7), "{cut:?}");
    let want: Vec<(f64, f64)> = [0.508, 0.254, 0.0].into_iter().flat_map(|off| [(-15.0, off), (-30.0, off)]).collect();
    assert_eq!(finish, want);
    let said = |tp: &Toolpath, words: &str| {
        let note = tp.findings.iter().find_map(|f| match &f.kind {
            FindingKind::Note { text, lengths } if text.contains(words) => Some(lengths.clone()),
            _ => None,
        });
        note.map(|l| l.iter().map(|v| (v * 1e3).round() / 1e3).collect::<Vec<_>>())
    };
    assert_eq!(said(&tp, "in 2 depths"), Some(vec![15.0, 25.0]), "{:?}", tp.findings);
    assert_eq!(said(&tp, "The shank is as wide"), Some(vec![5.0]), "{:?}", tp.findings);
    let thin = deep_contour(30.0, 0.0, 3, |t| t.shaft_diameter = 9.0);
    assert_eq!(said(&thin, "The shank is as wide"), None, "a thinner shank clears it");
    let neck = deep_contour(60.0, 0.0, 3, |t| (t.neck_diameter, t.shoulder_length) = (Some(9.0), 50.0));
    assert_eq!(said(&neck, "The shank is as wide"), Some(vec![10.0]), "only the shank above the neck");
    // Within the flutes: once round at the full depth, as before.
    let once = passes_along_the_bottom(&deep_contour(20.0, 0.0, 3, |_| {}).moves);
    assert_eq!(once[2..], [(-20.0, 0.508), (-20.0, 0.254), (-20.0, 0.0)]);
}

/// The moves after the first one 5 mm down to the first one 10 mm down, of a contour round a 60 x
/// 40 block in two depths on 2 mm leads.
fn between_two_depths(ramp: Option<f64>, chain: bool, fixtures: Option<&Boxes>) -> Vec<Move> {
    let block = region(rect(0.0, 0.0, 60.0, 40.0), vec![]);
    let p = Passes { lead_radius: 2.0, ramp_angle: ramp, ..passes(0.0, -10.0, 5.0, 1.0) };
    let s = Strategy::Contour2d {
        edges: vec![],
        passes: p,
        side: Side::Outside,
        stepovers: 1,
        finish_passes: 0,
        finish_stepover: 0.0,
        tabs: None,
        entry: None,
        open_chain: chain,
        sides: vec![],
        spring_pass: false,
        full_passes: false,
        silhouette: None,
    };
    let geo = if chain {
        let front = vec![Seg2::Line { a: Vec2::new(0.0, 0.0), b: Vec2::new(60.0, 0.0) }];
        let open = solidcraft_cam_toolpath::open_chain::OpenChain { area: block, chain: front, outside_area: true, on: false };
        Geometry { open_chains: vec![open], ..Default::default() }
    } else {
        Geometry { regions: vec![block], ..Default::default() }
    };
    let keep = fixtures.map(|f| f as &dyn solidcraft_cam_toolpath::fixtures::Fixtures);
    let tp = generate_with(&K, &setup(), &op(s), &tool(), &geo, None, keep, Stop::NEVER).unwrap();
    let moves: Vec<Move> = tp.moves.into_iter().filter(|m| !matches!(m.kind, MoveKind::Section { .. })).collect();
    let next = moves.iter().position(|m| (m.to[2] + 10.0).abs() < 1e-9).unwrap();
    let first = moves.iter().position(|m| (m.to[2] + 5.0).abs() < 1e-9).unwrap();
    moves[first + 1..=next].to_vec()
}

/// George, 2026-12-23, on lifting between depths: "Go round and down". One fed arc down and off
/// the part, never a rapid; and a lift, as before, where there is no whole pass or no way round.
#[test]
fn a_contour_goes_round_and_down_between_depths_and_lifts_where_it_cannot() {
    let lifts = |moves: &[Move]| moves.iter().any(|m| m.to[2] > -5.0 + 1e-6);
    let round = between_two_depths(None, false, None);
    let down = round.last().unwrap();
    assert!(!lifts(&round) && round.iter().all(|m| m.kind != MoveKind::Rapid), "{round:?}");
    assert!(matches!(down.kind, MoveKind::Arc { .. }) && down.role == solidcraft_cam_model::MoveRole::LeadIn, "{down:?}");
    // 5 mm down over half a 2 mm circle, 8.0 mm of arc: slowed so it drops at the plunge feed.
    let along = (4.0 * PI * PI + 25.0).sqrt();
    assert!((down.feed * 5.0 / along - feeds().plunge).abs() < 1e-6, "{}", down.feed);
    assert!(lifts(&between_two_depths(Some(0.05), false, None)), "a ramp starts from the depth above");
    assert!(lifts(&between_two_depths(None, true, None)), "an open chain ends away from where it starts");
    // Clamps off the block's corners, clear of the pass and its leads by 1 mm and more but in the
    // way of the far side of the lead circle, 9 mm out on the diagonal.
    let out = |far: f64| (far + 5.0 + solidcraft_cam_toolpath::fixtures::FIXTURE_CLEARANCE) * std::f64::consts::FRAC_1_SQRT_2;
    let at_corners = |d: f64| {
        let far = |lo: f64, hi: f64, high: bool| if high { (hi + d, hi + d + 10.0) } else { (lo - d - 10.0, lo - d) };
        let clamp = |x: bool, y: bool| {
            let ((x0, x1), (y0, y1)) = (far(0.0, 60.0, x), far(0.0, 40.0, y));
            ("clamp", [x0, y0, -50.0], [x1, y1, 5.0])
        };
        Boxes(vec![clamp(false, false), clamp(true, false), clamp(true, true), clamp(false, true)], vec![])
    };
    let (near, clear) = (at_corners(out(8.0)), at_corners(out(9.5)));
    let lifted = between_two_depths(None, false, Some(&near));
    assert!(lifts(&lifted), "a clamp stands in the way round: {lifted:?}");
    let round = between_two_depths(None, false, Some(&clear));
    assert!(!lifts(&round), "no clamp in the way round: {round:?}");
}

#[test]
fn a_contour_comes_back_in_past_a_jaw_on_a_lead_clear_of_it() {
    // A lead of 2 mm right where the side leaves the keep-out would start inside it from behind (its
    // start is 2 back and 2 out): it comes in from ahead, so only what the jaw is in the way of is
    // left out, and the lead starts 2 mm further up the side.
    let mut p = passes(0.0, -5.0, 5.0, 1.0);
    p.lead_radius = 2.0;
    let tp = contour_in_vise(p);
    assert_clear_of_jaws(&tp);
    // A lead arc comes in at full depth on the left side, 2 mm outside the path.
    let mut leads = 0;
    for w in tp.moves.windows(2) {
        if matches!(w[1].kind, MoveKind::Arc { .. }) && w[0].to[2] <= -5.0 + 1e-9 && (w[0].to[0] + 7.0).abs() < 1e-6 {
            leads += 1;
            assert!(w[0].to[1] >= 6.0 - 1e-6, "lead starts at {:?}", w[0].to);
        }
    }
    assert!(leads >= 1);
    let lens: Vec<f64> = tp
        .findings
        .iter()
        .filter_map(|f| match &f.kind {
            FindingKind::FixtureBlocked { length, .. } => Some(*length),
            _ => None,
        })
        .collect();
    let plain = 40.0 + 5.0 * std::f64::consts::PI + 2.0 * (3.0 + solidcraft_cam_toolpath::fixtures::FIXTURE_CLEARANCE);
    assert_eq!(lens.len(), 2);
    assert!(lens.iter().all(|l| (l - plain).abs() < 0.15), "{lens:?}");
}

#[test]
fn a_contour_plunging_back_in_by_a_clamp_corner_keeps_the_whole_column_clear() {
    // A clamp (top -3) stands off the square's +X+Y corner; the path round that corner is left
    // out. With no lead and no ramp the tool goes straight down where it comes back in, at the
    // rounded corner of the clamp's keep-out: every move below the clamp's top plus the
    // clearance (feeds, plunges and rapids) is the tool radius plus the clearance off it (Vera,
    // step 3 condition 2).
    let geo = Geometry { regions: vec![region(rect(0.0, 0.0, 40.0, 40.0), vec![])], ..Default::default() };
    let clamp = ("clamp", [44.0, 44.0, -50.0], [60.0, 60.0, -3.0]);
    let fx = Boxes(vec![clamp], vec![]);
    let mut p = passes(0.0, -5.0, 5.0, 1.0);
    p.lead_radius = 0.0;
    let s = Strategy::Contour2d {
        edges: vec![],
        passes: p,
        side: Side::Outside,
        stepovers: 1,
        finish_passes: 0,
        finish_stepover: 0.0,
        tabs: None,
        entry: None,
        open_chain: false,
        sides: vec![],
        spring_pass: false,
        full_passes: false,
        silhouette: None,
    };
    let tp = generate_with(&K, &setup(), &op(s), &tool(), &geo, None, Some(&fx), Stop::NEVER).unwrap();
    let keep = tool().diameter / 2.0 + solidcraft_cam_toolpath::fixtures::FIXTURE_CLEARANCE;
    let near = |q: [f64; 3]| q[2] < clamp.2[2] + solidcraft_cam_toolpath::fixtures::FIXTURE_CLEARANCE - 1e-9;
    let mut from = tp.moves[0].to;
    let mut plunges = 0;
    for m in &tp.moves {
        if matches!(m.kind, MoveKind::Section { .. }) {
            continue;
        }
        for q in [from, m.to] {
            if near(q) {
                assert!(outside_box(q, clamp.1, clamp.2) >= keep - 0.01, "{:?} reaches {q:?}", m.kind);
            }
        }
        if matches!(m.kind, MoveKind::Linear) && (from[0] - m.to[0]).abs() < 1e-9 && (from[1] - m.to[1]).abs() < 1e-9 && m.to[2] <= -5.0 + 1e-9 {
            plunges += 1;
            assert!(outside_box(m.to, clamp.1, clamp.2) >= keep - 0.01);
        }
        from = m.to;
    }
    assert!(plunges >= 1, "{plunges}");
    assert!(tp.findings.iter().any(|f| matches!(&f.kind, FindingKind::FixtureBlocked { fixture, .. } if fixture == "clamp")));
}

#[test]
fn a_contour_with_a_ramp_ramps_back_in_past_a_jaw_never_plunging_to_depth() {
    // Steps of 1 mm: from -3 down the jaws are in the way; each stretch between them is entered
    // down a 10 degree ramp from the depth above, never straight down to its own depth.
    let mut p = passes(0.0, -5.0, 1.0, 1.0);
    p.ramp_angle = Some(10f64.to_radians());
    let tp = contour_in_vise(p);
    assert_clear_of_jaws(&tp);
    for w in tp.moves.windows(2) {
        let (a, b) = (w[0].to, w[1].to);
        let vertical = matches!(w[1].kind, MoveKind::Linear) && (a[0] - b[0]).abs() < 1e-9 && (a[1] - b[1]).abs() < 1e-9 && b[2] < a[2] - 1e-9;
        if vertical {
            assert!(b[2] > -5.0 + 1e-6, "straight down to the final depth at {b:?}");
        }
    }
    assert!(!tp.findings.iter().any(|f| matches!(&f.kind, FindingKind::Note { .. }) && format!("{:?}", f.kind).contains("straight down")));
    assert!(tp.findings.iter().any(|f| matches!(&f.kind, FindingKind::FixtureBlocked { .. })));
}

#[test]
fn facing_round_a_clamp_on_the_stock_cuts_rings_clear_of_it() {
    // The stock is 100 x 50, top 1; a clamp sits on it (x 40..60, y 20..30, up to 10). The face
    // comes as rings round it, every cut the tool radius plus the clearance off it, with a note.
    let geo = Geometry::default();
    let clamp = ("clamp", [40.0, 20.0, 1.0], [60.0, 30.0, 10.0]);
    let fx = Boxes(vec![clamp], vec![]);
    let s = Strategy::Face { passes: passes(1.0, 0.0, 1.0, 6.0), ends: None, finish_depth: 0.0, direction: Default::default(), outline: Vec::new(), boundary: None };
    let tp = generate_with(&K, &setup(), &op(s), &tool(), &geo, None, Some(&fx), Stop::NEVER).unwrap();
    let keep = tool().diameter / 2.0 + solidcraft_cam_toolpath::fixtures::FIXTURE_CLEARANCE;
    let cuts: Vec<&Move> = tp.moves.iter().filter(|m| matches!(m.kind, MoveKind::Linear | MoveKind::Arc { .. }) && m.to[2] < 1.0 - 1e-9).collect();
    assert!(!cuts.is_empty());
    for m in &cuts {
        assert!(outside_box(m.to, clamp.1, clamp.2) >= keep - 0.01, "a cut at {:?}", m.to);
    }
    assert!(tp.findings.iter().any(|f| matches!(&f.kind, FindingKind::FixtureBlocked { fixture, .. } if fixture == "clamp")));
    assert!(tp.findings.iter().any(|f| matches!(&f.kind, FindingKind::Note { .. })));
}

#[test]
fn facing_rows_past_the_stock_end_keep_clear_of_a_clamp_there() {
    // The stock is 100 x 50; a clamp stands just past its +X end (x 106.5..115), more than the
    // tool radius plus the clearance off the stock but where the rows run out (to x 107). The
    // face must see it and keep every cut the tool radius plus the clearance off it (Vera, #209).
    let geo = Geometry::default();
    let clamp = ("end clamp", [106.5, 20.0, -20.0], [115.0, 30.0, 10.0]);
    let fx = Boxes(vec![clamp], vec![]);
    let s = Strategy::Face { passes: passes(1.0, 0.0, 1.0, 6.0), ends: None, finish_depth: 0.0, direction: Default::default(), outline: Vec::new(), boundary: None };
    let tp = generate_with(&K, &setup(), &op(s), &tool(), &geo, None, Some(&fx), Stop::NEVER).unwrap();
    let keep = tool().diameter / 2.0 + solidcraft_cam_toolpath::fixtures::FIXTURE_CLEARANCE;
    let cuts: Vec<&Move> = tp.moves.iter().filter(|m| matches!(m.kind, MoveKind::Linear | MoveKind::Arc { .. }) && m.to[2] < 1.0 - 1e-9).collect();
    assert!(!cuts.is_empty());
    for m in &cuts {
        assert!(outside_box(m.to, clamp.1, clamp.2) >= keep - 0.01, "a cut at {:?}", m.to);
    }
    assert!(tp.findings.iter().any(|f| matches!(&f.kind, FindingKind::Note { text, .. } if text.starts_with("Faced in rings"))), "{:?}", tp.findings);
}

#[test]
fn a_stock_too_thin_to_ring_is_faced_only_when_its_rows_clear_the_fixtures() {
    // A stock 0 wide in Y (a single row): a clamp where the row runs out past its +X end leaves
    // it unfaced and named; with the clamp moved away it is faced as one row (Vera, #209).
    let mut thin = setup();
    thin.stock = Stock::Box { min: [0.0, 10.0, -20.0], max: [100.0, 10.0, 1.0], tenon: None };
    let s = Strategy::Face { passes: passes(1.0, 0.0, 1.0, 6.0), ends: None, finish_depth: 0.0, direction: Default::default(), outline: Vec::new(), boundary: None };
    let run = |x: f64| {
        let fx = Boxes(vec![("end clamp", [x, 0.0, -20.0], [x + 8.0, 20.0, 10.0])], vec![]);
        generate_with(&K, &thin, &op(s.clone()), &tool(), &Geometry::default(), None, Some(&fx), Stop::NEVER).unwrap()
    };
    let blocked = run(106.5);
    assert!(!blocked.moves.iter().any(|m| matches!(m.kind, MoveKind::Linear | MoveKind::Arc { .. })), "{:?}", blocked.moves);
    assert!(blocked.findings.iter().any(|f| matches!(&f.kind, FindingKind::FixtureBlocked { fixture, .. } if fixture == "end clamp")));
    let clear = run(130.0);
    assert!(clear.moves.iter().any(|m| matches!(m.kind, MoveKind::Linear) && m.to[2] <= 1e-9));
    assert!(!clear.findings.iter().any(|f| matches!(&f.kind, FindingKind::FixtureBlocked { .. })));
}

#[test]
fn a_floor_just_above_a_parallel_is_kept_off_it() {
    // A 60 x 40 pocket 10 deep over a parallel (y 5..15) whose top is 0.5 mm under the floor:
    // within the clearance, so the floor over it is not cut and the parallel is named. With its
    // top half a millimetre more than the clearance under the floor it is clear and nothing is
    // named (Vera, #209).
    let geo = Geometry { regions: vec![region(rect(0.0, 0.0, 60.0, 40.0), vec![])], ..Default::default() };
    let keep = tool().diameter / 2.0 + solidcraft_cam_toolpath::fixtures::FIXTURE_CLEARANCE;
    let run = |top: f64| {
        let parallel = ("parallel", [-10.0, 5.0, -30.0], [70.0, 15.0, top]);
        let s = Strategy::Pocket2d { faces: vec![], passes: passes(0.0, -10.0, 5.0, 4.0), rest: false };
        (parallel, generate_with(&K, &setup(), &op(s), &tool(), &geo, None, Some(&Boxes(vec![parallel], vec![])), Stop::NEVER).unwrap())
    };
    let (parallel, near) = run(-10.5);
    let named = |tp: &Toolpath| tp.findings.iter().any(|f| matches!(&f.kind, FindingKind::FixtureBlocked { fixture, .. } if fixture == "parallel"));
    assert!(named(&near), "{:?}", near.findings);
    for m in near.moves.iter().filter(|m| matches!(m.kind, MoveKind::Linear | MoveKind::Arc { .. }) && (m.to[2] + 10.0).abs() < 1e-9) {
        assert!(outside_box(m.to, parallel.1, parallel.2) >= keep - 0.01, "a cut at {:?}", m.to);
    }
    let (_, clear) = run(-10.5 - solidcraft_cam_toolpath::fixtures::FIXTURE_CLEARANCE);
    assert!(!named(&clear), "{:?}", clear.findings);
}

// ---- picked contour start ------------------------------------------------------------------

fn picked(passes: Passes, side: Side, entry: [f64; 3]) -> Strategy {
    Strategy::Contour2d {
        edges: vec![],
        passes,
        side,
        stepovers: 1,
        finish_passes: 0,
        finish_stepover: 0.0,
        tabs: None,
        entry: Some(entry),
        open_chain: false,
        sides: vec![],
        spring_pass: false,
        full_passes: false,
        silhouette: None,
    }
}

#[test]
fn a_picked_start_is_in_design_coordinates_and_every_depth_goes_in_there() {
    // The work zero sits at design (100, 50, 0): a start picked at design (145, 70, -3) is the
    // middle of the square's right-hand tool path, (45, 20) in the operation's frame (the pick's
    // height does not matter: it is projected along the tool axis).
    let geo = Geometry { regions: vec![region(rect(0.0, 0.0, 40.0, 40.0), vec![])], ..Default::default() };
    let mut moved = setup();
    moved.wcs.origin = [100.0, 50.0, 0.0];
    let tp = generate(&K, &moved, &op(picked(passes(0.0, -4.0, 2.0, 1.0), Side::Outside, [145.0, 70.0, -3.0])), &tool(), &geo).unwrap();
    // No lead: each depth plunges at the pick.
    for z in [-2.0, -4.0] {
        let down = tp.moves.iter().find(|m| !matches!(m.kind, MoveKind::Section { .. }) && (m.to[2] - z).abs() < 1e-9).unwrap();
        assert!((down.to[0] - 45.0).abs() < 1e-6 && (down.to[1] - 20.0).abs() < 1e-6, "depth {z} goes in at {:?}", down.to);
    }
    assert!(tp.findings.is_empty(), "{:?}", tp.findings);
}

#[test]
fn a_picked_start_takes_its_lead_there_or_says_there_is_no_room() {
    // A 60 x 40 pocket wall, 10 mm tool, 2 mm lead. Picked mid-side, the lead-in ends there.
    let geo = Geometry { regions: vec![region(rect(0.0, 0.0, 60.0, 40.0), vec![])], ..Default::default() };
    let mut p = passes(0.0, -5.0, 5.0, 1.0);
    p.lead_radius = 2.0;
    let lead_end = |tp: &Toolpath| tp.moves.iter().find(|m| matches!(m.kind, MoveKind::Arc { .. }) && (m.to[2] + 5.0).abs() < 1e-9).unwrap().to;
    let mid = generate(&K, &setup(), &op(picked(p.clone(), Side::Inside, [30.0, 40.0, 0.0])), &tool(), &geo).unwrap();
    let q = lead_end(&mid);
    assert!((q[0] - 30.0).abs() < 1e-6 && (q[1] - 35.0).abs() < 1e-6, "lead ends at {q:?}");
    assert!(mid.findings.is_empty(), "{:?}", mid.findings);
    // Picked in a sharp corner, the arc has no room right in it: like a corner the strategy
    // chooses, the lead meets the wall two lead radii (4 mm) along the side after the corner.
    let corner = generate(&K, &setup(), &op(picked(p.clone(), Side::Inside, [0.0, 0.0, 0.0])), &tool(), &geo).unwrap();
    let q = lead_end(&corner);
    assert!(
        ((q[0] - 9.0).abs() < 1e-6 && (q[1] - 5.0).abs() < 1e-6) || ((q[0] - 5.0).abs() < 1e-6 && (q[1] - 9.0).abs() < 1e-6),
        "lead ends at {q:?}"
    );
    // A pocket only 0.2 mm wider than the tool: no lead fits at all, so the tool goes straight
    // down at the pick and that is named.
    let narrow = Geometry { regions: vec![region(rect(0.0, 0.0, 60.0, 10.2), vec![])], ..Default::default() };
    let tight = generate(&K, &setup(), &op(picked(p, Side::Inside, [30.0, 10.2, 0.0])), &tool(), &narrow).unwrap();
    let down = tight.moves.iter().find(|m| !matches!(m.kind, MoveKind::Section { .. }) && (m.to[2] + 5.0).abs() < 1e-9).unwrap().to;
    assert!((down[0] - 30.0).abs() < 1e-6 && (down[1] - 5.2).abs() < 1e-6, "goes in at {down:?}");
    assert!(notes(&tight).iter().any(|n| n.starts_with("No room for the lead at the picked start")), "{:?}", tight.findings);
}

#[test]
fn generate_bores_a_picked_hole_and_cuts_nothing_both_ways_saying_why() {
    // A 20 mm hole at (30, 20), 10 deep, from solid, with the 10 mm mill: the tool centre never
    // goes past radius 5 from the hole's centre, and it reaches it at the bottom.
    use solidcraft_cam_model::CutDirection;
    use solidcraft_cam_toolpath::bore::BoreHole;
    let geo = Geometry {
        bores: vec![BoreHole {
            at: Vec2::new(30.0, 20.0),
            diameter: 20.0,
            start_diameter: None,
            start_bottom: None,
            start_top: None,
            floor: false,
            full: true,
            cone: None,
            bottom: None,
            past_end: 0.0,
        }],
        ..Default::default()
    };
    let bore = |direction| Strategy::Bore {
        holes: vec![],
        internal: true,
        passes: passes(0.0, -10.0, 10.0, 2.0),
        pitch: None,
        radial_passes: None,
        finishing_passes: 1,
        spring_pass: false,
        direction,
        break_through: None,
    };
    let tp = generate(&K, &setup(), &op(bore(CutDirection::Climb)), &tool(), &geo).unwrap();
    let reach = |m: &Move| (m.to[0] - 30.0).hypot(m.to[1] - 20.0);
    let cuts: Vec<&Move> = tp.moves.iter().filter(|m| matches!(m.kind, MoveKind::Linear | MoveKind::Arc { .. })).collect();
    assert!(!cuts.is_empty());
    assert!(cuts.iter().all(|m| reach(m) <= 5.0 + 1e-6), "a move past the wall");
    assert!(cuts.iter().any(|m| (reach(m) - 5.0).abs() < 1e-6 && (m.to[2] + 10.0).abs() < 1e-6), "the wall not reached at the bottom");
    assert!(
        not_made(generate(&K, &setup(), &op(bore(CutDirection::Both)), &tool(), &geo))
            .starts_with("Nothing cut: this can't be made yet: a bore cutting")
    );
}

#[test]
fn a_bore_takes_wear_comp_on_its_round_holes_and_names_control_and_the_pocket_walls() {
    use solidcraft_cam_model::{CutDirection, comp_notes};
    use solidcraft_cam_toolpath::bore::BoreHole;
    let round = |x: f64| BoreHole {
        at: Vec2::new(x, 20.0),
        diameter: 40.0,
        start_diameter: None,
        start_bottom: None,
        start_top: None,
        floor: true,
        full: true,
        cone: None,
        bottom: None,
        past_end: 0.0,
    };
    let s = Strategy::Bore {
        holes: vec![],
        internal: true,
        passes: passes(0.0, -10.0, 10.0, 2.0),
        pitch: None,
        radial_passes: None,
        finishing_passes: 1,
        spring_pass: false,
        direction: CutDirection::Climb,
        break_through: None,
    };
    let notes = |tp: &solidcraft_cam_model::Toolpath| {
        tp.findings
            .iter()
            .filter_map(|f| match &f.kind {
                FindingKind::Note { text, .. } => Some(text.clone()),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let geo = Geometry { bores: vec![round(30.0), round(90.0)], ..Default::default() };
    for comp in [Compensation::Wear, Compensation::InverseWear] {
        let tp = generate(&K, &setup(), &comp_op(s.clone(), comp), &tool(), &geo).unwrap();
        assert_eq!(solidcraft_cam_model::compensation_spans(&tp.moves).unwrap().len(), 2, "one ring a hole");
        assert!(notes(&tp).is_empty() && tp.control_profile.is_none(), "{:?}", tp.findings);
    }
    let plain = generate(&K, &setup(), &op(s.clone()), &tool(), &geo).unwrap();
    let tp = generate(&K, &setup(), &comp_op(s.clone(), Compensation::Control), &tool(), &geo).unwrap();
    assert_eq!(notes(&tp), [comp_notes::NOT_BUILT]);
    assert_eq!(tp.moves, plain.moves);
    // A pocket's walls beside the hole: the hole is compensated, the walls are not, and said so.
    let geo = Geometry { bores: vec![round(30.0)], wall_loops: vec![region(rect(60.0, 0.0, 100.0, 40.0), vec![])], ..Default::default() };
    let tp = generate(&K, &setup(), &comp_op(s, Compensation::Wear), &tool(), &geo).unwrap();
    assert_eq!(solidcraft_cam_model::compensation_spans(&tp.moves).unwrap().len(), 1);
    assert!(notes(&tp).contains(&comp_notes::NOT_BUILT.to_string()), "{:?}", tp.findings);
}

#[test]
fn generate_traces_picked_curves() {
    let geo = Geometry { paths: vec![vec![Seg2::Line { a: Vec2::new(0.0, 0.0), b: Vec2::new(30.0, 0.0) }]], ..Default::default() };
    let s = Strategy::Trace { curves: vec![], sketch_curves: vec![], passes: passes(0.0, -1.0, 1.0, 1.0), axial_offset: 0.0, chamfer: None };
    let tp = generate(&K, &setup(), &op(s), &tool(), &geo).unwrap();
    assert!(tp.moves.iter().any(|m| matches!(m.kind, MoveKind::Linear) && (m.to[0] - 30.0).abs() < 1e-6 && (m.to[2] + 1.0).abs() < 1e-6));
}

/// A trace or a slot asked to leave stock on its sides cuts on the line as before and says so
/// (Integrator Iggy, 2026-12-23, from the shop's first SurfCAM jobs); with none asked, nothing said.
#[test]
fn a_trace_or_a_slot_says_its_side_stock_was_not_used() {
    let geo = Geometry { paths: vec![vec![Seg2::Line { a: Vec2::new(0.0, 0.0), b: Vec2::new(76.2, 0.0) }]], ..Default::default() };
    let make = |slot: bool, stock: f64| {
        let mut p = passes(0.0, -2.54, 2.54, 1.0);
        p.radial_stock_to_leave = stock;
        let s = if slot {
            Strategy::Slot { edges: vec![], passes: p }
        } else {
            Strategy::Trace { curves: vec![], sketch_curves: vec![], passes: p, axial_offset: 0.0, chamfer: None }
        };
        generate(&K, &setup(), &op(s), &tool(), &geo).unwrap()
    };
    let said =
        |tp: &Toolpath| tp.findings.iter().any(|f| matches!(&f.kind, FindingKind::Note { text, .. } if text.contains("stock to leave on the sides")));
    for slot in [false, true] {
        let (none, some) = (make(slot, 0.0), make(slot, 0.254));
        assert!(!said(&none) && said(&some), "slot {slot}: {:?}", some.findings);
        assert_eq!(none.moves, some.moves);
    }
}

#[test]
fn a_chamfer_picked_at_two_heights_cuts_each_at_its_own() {
    // George (2026-12-07): a plate's top edge and a hole in it at Z 0, and a boss's top edge at
    // Z 10, in one 2D chamfer. Each loop is chamfered at its own height, the boss first, and
    // the move between the levels goes over the boss.
    let mut t = tool();
    t.kind = ToolKind::ChamferMill;
    t.tip_angle = Some(PI / 2.0);
    t.diameter = 6.35;
    let plate = region(rect(-20.0, -20.0, 20.0, 20.0), vec![]);
    let boss = region(circle(v(0.0, 0.0), 5.0), vec![]);
    let hole = region(circle(v(12.0, 12.0), 3.0), vec![]);
    let s = Strategy::Chamfer2d {
        past_model: true,
        edges: vec![],
        width: 0.5,
        tip_offset: 0.5,
        leads: None,
        profile: EdgeProfile::Chamfer,
        cusp: DEFAULT_CHAMFER_CUSP,
        open_chain: false,
    };
    let one = Geometry { regions: vec![plate.clone()], top: Some(0.0), ..Default::default() };
    let flat = generate(&K, &setup(), &op(s.clone()), &t, &one).unwrap();
    let depth =
        -flat.moves.iter().filter(|m| matches!(m.kind, MoveKind::Linear | MoveKind::Arc { .. })).map(|m| m.to[2]).fold(f64::INFINITY, f64::min);
    assert!(depth > 0.0 && depth < 2.0, "{depth}");
    let geo = Geometry {
        regions: vec![plate, boss],
        region_tops: vec![0.0, 10.0],
        openings: vec![hole],
        opening_tops: vec![0.0],
        top: Some(0.0),
        ..Default::default()
    };
    let tp = generate(&K, &setup(), &op(s), &t, &geo).unwrap();
    let cuts: Vec<&Move> = tp.moves.iter().filter(|m| matches!(m.kind, MoveKind::Linear | MoveKind::Arc { .. })).collect();
    let at = |z: f64| cuts.iter().filter(|m| (m.to[2] - z).abs() < 1e-9).count();
    assert!(at(10.0 - depth) > 0, "the boss is chamfered at its own top");
    assert!(at(-depth) > 0, "the plate and the hole at theirs");
    // Every cut is at one of the two levels (or going down to one), and the boss comes first.
    let first = cuts.iter().find(|m| (m.to[2] - (10.0 - depth)).abs() < 1e-9 || (m.to[2] + depth).abs() < 1e-9).unwrap();
    assert!((first.to[2] - (10.0 - depth)).abs() < 1e-9, "{:?}", first.to);
    // The plate's loop round the boss: its tool centre stays at the plate's radius, never on the boss.
    let on_boss_at_plate = cuts.iter().any(|m| (m.to[2] + depth).abs() < 1e-9 && m.to[0].hypot(m.to[1]) < 6.0);
    assert!(!on_boss_at_plate, "the boss loop cut at the plate's height");
    // Every rapid above the boss's top.
    for m in tp.moves.iter().filter(|m| matches!(m.kind, MoveKind::Rapid)) {
        assert!(m.to[2] > 10.0, "{:?}", m.to);
    }
}

#[test]
fn a_chamfer_on_a_modelled_chamfer_cuts_its_width_past_the_model() {
    // George (2026-12-22, like Fusion): on an edge already chamfered in the model, the width is
    // cut past the modelled chamfer; width 0 cuts it as modelled. A 0.5 mm modelled chamfer with
    // width 0.25 is the same cut as a 0.75 mm chamfer on the sharp edge, and a sharp edge beside
    // it in the same operation keeps the plain 0.25.
    let mut t = tool();
    t.kind = ToolKind::ChamferMill;
    t.tip_angle = Some(PI / 2.0);
    t.diameter = 6.35;
    let plate = region(rect(-20.0, -20.0, 20.0, 20.0), vec![]);
    let chamfer = |width: f64| Strategy::Chamfer2d {
        past_model: true,
        edges: vec![],
        width,
        tip_offset: 0.5,
        leads: None,
        profile: EdgeProfile::Chamfer,
        cusp: DEFAULT_CHAMFER_CUSP,
        open_chain: false,
    };
    let sharp = Geometry { regions: vec![plate.clone()], top: Some(0.0), ..Default::default() };
    let modelled = Geometry { regions: vec![plate.clone()], region_chamfers: vec![0.5], top: Some(0.0), ..Default::default() };
    let whole = generate(&K, &setup(), &op(chamfer(0.75)), &t, &sharp).unwrap();
    let past = generate(&K, &setup(), &op(chamfer(0.25)), &t, &modelled).unwrap();
    assert_eq!(whole.moves, past.moves);
    // Width 0 on it cuts exactly the modelled 0.5.
    let as_modelled = generate(&K, &setup(), &op(chamfer(0.0)), &t, &modelled).unwrap();
    assert_eq!(generate(&K, &setup(), &op(chamfer(0.5)), &t, &sharp).unwrap().moves, as_modelled.moves);
    // A sharp hole beside the modelled outline: its own depth, the plain width's.
    let hole = region(circle(v(0.0, 0.0), 5.0), vec![]);
    let both = Geometry { regions: vec![plate], region_chamfers: vec![0.5], openings: vec![hole], top: Some(0.0), ..Default::default() };
    let tp = generate(&K, &setup(), &op(chamfer(0.25)), &t, &both).unwrap();
    let depths: Vec<f64> = tp.moves.iter().filter(|m| matches!(m.kind, MoveKind::Linear | MoveKind::Arc { .. })).map(|m| m.to[2]).collect();
    let deep = depths.iter().copied().fold(f64::INFINITY, f64::min);
    let shallow = depths.iter().copied().filter(|z| *z < -1e-9).fold(f64::NEG_INFINITY, f64::max);
    // A 90° mill: depth = width + tip offset.
    assert!((deep + 1.25).abs() < 1e-9 && (shallow + 0.75).abs() < 1e-9, "{deep} {shallow}");
}

#[test]
fn a_chamfer_saved_before_width_meant_past_the_model_is_cut_as_before_and_shown_red() {
    // An operation saved before George's 2026-12-22 card ("extra like Fusion") carries the
    // modelled chamfer's own width in `width`, which the old form filled in. Read as extra it
    // would cut the chamfer twice as wide: it is cut as it was, `width` from the sharp edge, and
    // a red finding asks for the operation to be checked and saved. A sharp edge says nothing.
    let mut t = tool();
    t.kind = ToolKind::ChamferMill;
    t.tip_angle = Some(PI / 2.0);
    t.diameter = 6.35;
    let plate = region(rect(-20.0, -20.0, 20.0, 20.0), vec![]);
    let chamfer = |width: f64, past_model: bool| Strategy::Chamfer2d {
        past_model,
        edges: vec![],
        width,
        tip_offset: 0.5,
        leads: None,
        profile: EdgeProfile::Chamfer,
        cusp: DEFAULT_CHAMFER_CUSP,
        open_chain: false,
    };
    let sharp = Geometry { regions: vec![plate.clone()], top: Some(0.0), ..Default::default() };
    let modelled = Geometry { regions: vec![plate], region_chamfers: vec![0.5], top: Some(0.0), ..Default::default() };
    let old = generate(&K, &setup(), &op(chamfer(0.5, false)), &t, &modelled).unwrap();
    let plain = generate(&K, &setup(), &op(chamfer(0.5, true)), &t, &sharp).unwrap();
    assert_eq!(old.moves, plain.moves, "cut as before: 0.5 from the sharp edge, not 1.0");
    let red: Vec<_> = old.findings.iter().filter(|f| matches!(f.kind, FindingKind::ChamferWidthUnconfirmed { .. })).collect();
    assert_eq!(red.len(), 1, "{:?}", old.findings);
    assert!(matches!(red[0].kind, FindingKind::ChamferWidthUnconfirmed { width, modelled } if width == 0.5 && modelled == 0.5));
    assert!(red[0].kind.holds_post(), "shown red");
    assert!(red[0].at.iter().all(|c| c.is_finite()));
    // The same old operation on a sharp edge: nothing to confirm.
    let old_sharp = generate(&K, &setup(), &op(chamfer(0.5, false)), &t, &sharp).unwrap();
    assert_eq!(old_sharp.moves, plain.moves);
    assert!(!old_sharp.findings.iter().any(|f| matches!(f.kind, FindingKind::ChamferWidthUnconfirmed { .. })));
    // The shared rule the part check reads too.
    assert_eq!(solidcraft_cam_model::chamfer_whole_width(0.25, 0.5, true), 0.75);
    assert_eq!(solidcraft_cam_model::chamfer_whole_width(0.5, 0.5, false), 0.5);
}

#[test]
fn a_chamfer_at_two_heights_keeps_clear_of_a_clamp_at_each_levels_own_height() {
    // Vera's condition on the chamfer levels: the fixture keep-out is read at every level's own
    // cutting height. A block 10 high and a plate at 0 stand side by side, both against a low
    // clamp past their +Y edges (top 0.5). The block's edge is cut whole, high above the clamp;
    // the plate's edge by the clamp is left out and named.
    let mut t = tool();
    t.kind = ToolKind::ChamferMill;
    t.tip_angle = Some(PI / 2.0);
    let block = region(rect(0.0, 0.0, 40.0, 40.0), vec![]);
    let plate = region(rect(60.0, 0.0, 100.0, 40.0), vec![]);
    let geo = Geometry { regions: vec![block, plate], region_tops: vec![10.0, 0.0], top: Some(0.0), ..Default::default() };
    let clamp = ("clamp", [-20.0, 44.0, -50.0], [120.0, 60.0, 0.5]);
    let fx = Boxes(vec![clamp], vec![]);
    let s = Strategy::Chamfer2d {
        past_model: true,
        edges: vec![],
        width: 0.5,
        tip_offset: 1.0,
        leads: None,
        profile: EdgeProfile::Chamfer,
        cusp: DEFAULT_CHAMFER_CUSP,
        open_chain: false,
    };
    let tp = generate_with(&K, &setup(), &op(s), &t, &geo, None, Some(&fx), Stop::NEVER).unwrap();
    let clear = solidcraft_cam_toolpath::fixtures::FIXTURE_CLEARANCE;
    let cuts: Vec<&Move> = tp.moves.iter().filter(|m| matches!(m.kind, MoveKind::Linear | MoveKind::Arc { .. })).collect();
    let high: Vec<&&Move> = cuts.iter().filter(|m| m.to[2] > 5.0 && m.to[2] < 10.0).collect();
    let low: Vec<&&Move> = cuts.iter().filter(|m| m.to[2] < 0.0).collect();
    assert!(!high.is_empty() && !low.is_empty());
    // The block's +Y edge is cut although it stands over the clamp's keep-out at the plate's height.
    assert!(high.iter().any(|m| m.to[1] > 40.0 && m.to[0] < 45.0), "the block's edge by the clamp left out");
    for m in &low {
        assert!(m.to[0] > 50.0, "the block cut at the plate's height at {:?}", m.to);
        assert!(outside_box(m.to, clamp.1, clamp.2) >= clear - 0.01, "a cut at {:?}", m.to);
        assert!(m.to[1] < 40.0 + 5.0, "a cut along the clamped edge at {:?}", m.to);
    }
    let blocked: Vec<_> = tp.findings.iter().filter(|f| matches!(&f.kind, FindingKind::FixtureBlocked { .. })).collect();
    assert!(matches!(blocked.as_slice(), [f] if f.at[0] > 50.0), "{blocked:?}");
    for m in &tp.moves {
        if outside_box(m.to, clamp.1, clamp.2) < 1e-9 {
            assert!(m.to[2] >= clamp.2[2] + clear - 1e-9, "over the clamp at {:?}", m.to);
        }
    }
}

#[test]
fn a_hole_rim_chamfered_with_no_tip_offset_runs_on_the_rim() {
    // The Generate thread's plate: a 6 mm hole picked as an opening, chamfered 0.5 wide with a
    // 90° chamfer mill and tip offset 0. The tool centre runs on the rim itself (radius 3), the
    // tip 0.5 deep; nothing is refused or named.
    let mut t = tool();
    t.kind = ToolKind::ChamferMill;
    t.tip_angle = Some(PI / 2.0);
    t.diameter = 6.35;
    let plate = [region(rect(-20.0, -20.0, 20.0, 20.0), vec![])];
    let hole = [region(circle(v(0.0, 0.0), 3.0), vec![])];
    let heights = chamfer::ChamferHeights { top: 0.0, retract: 2.5, clearance: 15.0 };
    let (moves, found) = chamfer::chamfer_with_openings(&K, &plate, &hole, &t, 0.5, 0.0, heights, &feeds(), Stop::NEVER).unwrap();
    assert!(found.is_empty(), "{found:?}");
    let low: Vec<&Move> = moves.iter().filter(|m| (m.to[2] + 0.5).abs() < 1e-9).collect();
    assert!(low.iter().any(|m| (v(m.to[0], m.to[1]).dist(v(0.0, 0.0)) - 3.0).abs() < 1e-6), "no pass on the rim");
    let geo = Geometry { regions: plate.to_vec(), openings: hole.to_vec(), top: Some(0.0), ..Default::default() };
    let tp = generate(
        &K,
        &setup(),
        &op(Strategy::Chamfer2d {
            past_model: true,
            edges: vec![],
            width: 0.5,
            tip_offset: 0.0,
            leads: None,
            profile: EdgeProfile::Chamfer,
            cusp: DEFAULT_CHAMFER_CUSP,
            open_chain: false,
        }),
        &t,
        &geo,
    )
    .unwrap();
    assert!(tp.findings.is_empty(), "{:?}", tp.findings);
}

/// A bore rapids down to the feed height over the material and feeds only from there (SurfCAM row
/// 196, 2026-12-22: retract 5.9 in up, fed all the way, 5.8 minutes over 10 holes), whether it
/// goes round a hole or a slot's walls.
#[test]
fn a_bore_rapids_down_to_the_feed_height_and_feeds_only_from_there() {
    let hole = solidcraft_cam_toolpath::bore::BoreHole {
        at: Vec2::new(20.0, 20.0),
        diameter: 20.0,
        start_diameter: None,
        start_bottom: None,
        start_top: None,
        floor: true,
        full: true,
        cone: None,
        bottom: None,
        past_end: 0.0,
    };
    let round = Geometry { bores: vec![hole, solidcraft_cam_toolpath::bore::BoreHole { at: Vec2::new(60.0, 20.0), ..hole }], ..Default::default() };
    let slot = Geometry { wall_loops: vec![region(rect(0.0, 0.0, 40.0, 24.0), vec![])], ..Default::default() };
    // The stock's top is 1 over the bore's top; the heights the feed down must start at.
    let cases = [
        (&round, None, None, 1.0 + 5.08),
        (&round, Some(2.0), None, 3.0),
        (&slot, None, None, 1.0 + 5.08),
        // Down in a counterbore already cut: over what stands there, never under the bore's top.
        (&round, Some(2.0), Some(f64::NEG_INFINITY), 2.0),
        (&round, Some(2.0), Some(-4.0), 2.0),
        (&round, Some(2.0), Some(7.0), 9.0),
        // Over the retract height: fed from there, as before.
        (&round, Some(200.0), None, 150.0),
    ];
    for (geo, feed_height, over, from) in cases {
        let mut p = passes(0.0, -5.0, 5.0, 4.0);
        p.retract_height = 150.0;
        p.clearance_height = 160.0;
        p.feed_height = feed_height;
        let bore = Strategy::Bore {
            holes: vec![],
            internal: true,
            passes: p,
            pitch: Some(1.0),
            radial_passes: None,
            finishing_passes: 1,
            spring_pass: false,
            direction: solidcraft_cam_model::CutDirection::Climb,
            break_through: None,
        };
        let geo = Geometry { bore_material_top: over, ..geo.clone() };
        let tp = generate(&K, &setup(), &op(bore), &tool(), &geo).unwrap();
        let mut at = [f64::NAN; 3];
        let mut downs = 0;
        for m in tp.moves.iter().filter(|m| !matches!(m.kind, MoveKind::Section { .. })) {
            if matches!(m.kind, MoveKind::Linear) && m.to[2] < at[2] - 1e-9 && m.to[0] == at[0] && m.to[1] == at[1] {
                assert!((at[2] - from).abs() < 1e-9, "fed down from {} not {from} ({feed_height:?} {over:?})", at[2]);
                downs += 1;
            }
            at = m.to;
        }
        assert!(downs >= 1, "{feed_height:?} {over:?}: {:?}", tp.findings);
    }
}

#[test]
fn descents_rapid_to_the_feed_height_then_feed() {
    // A pocket with its retract 25 above the top; the stock's top is 1 above the top. With no
    // feed height set, each descent rapids down to 1 + 5.08 and feeds from there; with 2 set,
    // to 1 + 2. No rapid goes below the stock's top, and the feed down is shorter than from
    // the retract height. A negative feed height is refused by name.
    let geo = Geometry { regions: vec![region(rect(0.0, 0.0, 40.0, 40.0), vec![])], ..Default::default() };
    let run = |feed_height: Option<f64>| {
        let mut p = passes(0.0, -5.0, 5.0, 4.0);
        p.retract_height = 25.0;
        p.clearance_height = 30.0;
        p.feed_height = feed_height;
        generate(&K, &setup(), &op(Strategy::Pocket2d { faces: vec![], passes: p, rest: false }), &tool(), &geo)
    };
    // (lowest rapid end, longest run of straight-down feed moves).
    let measure = |moves: &[Move]| {
        let mut at = [f64::NAN; 3];
        let (mut low, mut plunge, mut run) = (f64::INFINITY, 0.0f64, 0.0f64);
        for m in moves {
            match m.kind {
                MoveKind::Rapid => {
                    low = low.min(m.to[2]);
                    run = 0.0;
                }
                MoveKind::Linear if m.to[0] == at[0] && m.to[1] == at[1] && m.to[2] < at[2] => {
                    run += at[2] - m.to[2];
                    plunge = plunge.max(run);
                }
                MoveKind::Section { .. } => {}
                _ => run = 0.0,
            }
            if !matches!(m.kind, MoveKind::Section { .. }) {
                at = m.to;
            }
        }
        (low, plunge)
    };
    let (low, plunge) = measure(&run(None).unwrap().moves);
    assert!((low - (1.0 + 5.08)).abs() < 1e-9, "lowest rapid {low}");
    assert!((plunge - (1.0 + 5.08 + 5.0)).abs() < 1e-9, "plunge {plunge}");
    let (low, plunge) = measure(&run(Some(2.0)).unwrap().moves);
    assert!((low - 3.0).abs() < 1e-9 && (plunge - 8.0).abs() < 1e-9, "{low} {plunge}");
    // Refused by name, through as an empty toolpath with a red finding under George's go-through
    // rule (#324), never an error.
    let refused = run(Some(-1.0)).unwrap();
    assert!(
        refused.moves.is_empty()
            && matches!(refused.findings.first().map(|f| &f.kind), Some(FindingKind::NotMade { why, .. }) if why.contains("feed height")),
        "{:?}",
        refused.findings
    );
}

#[test]
fn the_feed_height_stands_above_carried_stock_left_higher_than_the_top() {
    // OP2's stock comes from OP1, which left a boss up to Z 8 right where the pocket enters; the
    // pocket's own top is 0 and its retract 25. The rapid down stops at the boss's top + 5.08,
    // never at the pocket's top + 5.08 (Vera, #184).
    use solidcraft_cam_toolpath::remaining::Remaining;
    struct Boss;
    impl Remaining for Boss {
        fn section(&self, _low: f64, _high: f64, _tol: f64) -> Result<Vec<Region2>, String> {
            Ok(vec![region(rect(0.0, 0.0, 40.0, 40.0), vec![])])
        }
        fn top(&self) -> Option<f64> {
            Some(8.0)
        }
    }
    let geo = Geometry { regions: vec![region(rect(0.0, 0.0, 40.0, 40.0), vec![])], ..Default::default() };
    let mut s = setup();
    s.stock = Stock::FromSetup { setup: "s0".into(), cuts: vec![], tenon: None };
    let mut p = passes(0.0, -5.0, 5.0, 4.0);
    p.retract_height = 25.0;
    p.clearance_height = 30.0;
    let pocket = op(Strategy::Pocket2d { faces: vec![], passes: p, rest: false });
    let tp = generate_with(&K, &s, &pocket, &tool(), &geo, Some(&Boss), None, Stop::NEVER).unwrap();
    let low = tp.moves.iter().filter(|m| m.kind == MoveKind::Rapid).map(|m| m.to[2]).fold(f64::INFINITY, f64::min);
    assert!((low - (8.0 + 5.08)).abs() < 1e-9, "lowest rapid {low}");
    // With nothing passed for the carried stock, its top is unknown: feed from the retract.
    let tp = generate(&K, &s, &pocket, &tool(), &geo).unwrap();
    let low = tp.moves.iter().filter(|m| m.kind == MoveKind::Rapid).map(|m| m.to[2]).fold(f64::INFINITY, f64::min);
    assert!((low - 25.0).abs() < 1e-9, "lowest rapid {low}");
}

/// Stock standing higher than a 2D Adaptive's top: nothing says the column over the first level is
/// open, so the way down to the top runs at the plunge feed. Over the levels already cut it is
/// fast to a landing above the last floor (Vera, 2026-12-23).
#[test]
fn an_adaptive_comes_down_fast_only_over_levels_it_has_cut() {
    use solidcraft_cam_toolpath::remaining::Remaining;
    struct Tall;
    impl Remaining for Tall {
        fn section(&self, _low: f64, _high: f64, _tol: f64) -> Result<Vec<Region2>, String> {
            Ok(vec![region(rect(0.0, 0.0, 140.0, 40.0), vec![])])
        }
        fn top(&self) -> Option<f64> {
            Some(8.0)
        }
    }
    // Two pockets, so each level is entered over the last after a lift.
    let two = vec![region(rect(0.0, 0.0, 40.0, 40.0), vec![]), region(rect(100.0, 0.0, 140.0, 40.0), vec![])];
    let geo = Geometry { regions: two, ..Default::default() };
    let mut s = setup();
    s.stock = Stock::FromSetup { setup: "s0".into(), cuts: vec![], tenon: None };
    let mut p = passes(0.0, -30.0, 10.0, 4.0);
    p.retract_height = 25.0;
    p.clearance_height = 30.0;
    let clear = op(Strategy::Adaptive2d {
        faces: vec![],
        passes: p,
        optimal_load: 1.0,
        from_outside: false,
        heavy_bite: Default::default(),
        rest: false,
        new_passes: false,
        corner_to_leave: None,
    });
    let tp = generate_with(&K, &s, &clear, &tool(), &geo, Some(&Tall), None, Stop::NEVER).unwrap();
    let plunge = tp.moves.iter().filter(|m| m.kind == MoveKind::Linear).map(|m| m.feed).fold(f64::INFINITY, f64::min);
    let mut at = [f64::NAN; 3];
    let (mut first, mut fast) = (None, 0);
    // The deepest floor cut in each pocket so far; before any, the stock's top.
    let mut floor = [8.0_f64; 2];
    for m in tp.moves.iter().filter(|m| !m.kind.is_marker()) {
        let floor = &mut floor[usize::from(m.to[0] > 70.0)];
        if m.to[0] == at[0] && m.to[1] == at[1] && m.to[2] < at[2] - 1e-6 {
            let rapid = m.kind == MoveKind::Rapid;
            if !rapid {
                first.get_or_insert(m.feed);
            }
            if rapid || m.feed > plunge {
                // Never below the landing over the floor already cut.
                let over = if *floor < 0.0 { *floor + 2.54 } else { *floor };
                assert!(m.to[2] >= over - 1e-6, "{at:?} {m:?} over {over}");
                fast += usize::from(!rapid && m.to[2] < 0.0);
            }
        } else if m.kind != MoveKind::Rapid {
            *floor = floor.min(m.to[2]);
        }
        at = m.to;
    }
    assert_eq!(first, Some(plunge), "the first way down, through stock over the top");
    assert!(fast > 0, "no way down over a cut level went fast");
}

#[test]
fn a_hole_under_a_clamp_is_skipped_whole_and_the_others_are_drilled() {
    let geo = Geometry {
        holes: vec![
            Hole { at: v(20.0, 20.0), top: 0.0, depth: 10.0, diameter: None, open_depth: 0.0, standing: None },
            Hole { at: v(60.0, 20.0), top: 0.0, depth: 10.0, diameter: None, open_depth: 0.0, standing: None },
        ],
        ..Default::default()
    };
    let fx = Boxes(vec![("strap clamp", [55.0, 15.0, 0.0], [65.0, 25.0, 30.0])], vec![]);
    let s = Strategy::Drill {
        holes: vec![],
        cycle: DrillCycle::Drill { dwell_s: 0.0 },
        chamfer: None,
        tip_through: false,
        break_through: 0.0,
        through_only: false,
        to_stock_bottom: false,
        bottom_face: None,
        feed_height: None,
        top: None,
    };
    let tp = generate_with(&K, &setup(), &op(s), &tool(), &geo, None, Some(&fx), Stop::NEVER).unwrap();
    let cycles: Vec<[f64; 3]> = tp.moves.iter().filter(|m| matches!(m.kind, MoveKind::Cycle { .. })).map(|m| m.to).collect();
    assert_eq!(cycles.len(), 1, "{cycles:?}");
    assert!((cycles[0][0] - 20.0).abs() < 1e-9 && (cycles[0][1] - 20.0).abs() < 1e-9);
    let blocked: Vec<[f64; 3]> = tp
        .findings
        .iter()
        .filter(|f| matches!(&f.kind, FindingKind::FixtureBlocked { fixture, .. } if fixture == "strap clamp"))
        .map(|f| f.at)
        .collect();
    assert_eq!(blocked.len(), 1, "{:?}", tp.findings);
    assert!((blocked[0][0] - 60.0).abs() < 1e-9 && blocked[0][2] > 0.0, "named where the tool would start: {blocked:?}");
    // The clamp stands 30 high: every rapid runs above it plus the clearance.
    let top = 30.0 + solidcraft_cam_toolpath::fixtures::FIXTURE_CLEARANCE;
    assert!(tp.moves.iter().filter(|m| matches!(m.kind, MoveKind::Rapid)).all(|m| m.to[2] >= top - 1e-9));
    assert!(!tp.findings.iter().any(|f| matches!(&f.kind, FindingKind::FixtureUnchecked { .. })), "{:?}", tp.findings);
    // With every hole under it, the operation is still made: no moves, each hole named.
    let geo_all = Geometry {
        holes: vec![Hole { at: v(60.0, 20.0), top: 0.0, depth: 10.0, diameter: None, open_depth: 0.0, standing: None }],
        ..Default::default()
    };
    let s = Strategy::Drill {
        holes: vec![],
        cycle: DrillCycle::Drill { dwell_s: 0.0 },
        chamfer: None,
        tip_through: false,
        break_through: 0.0,
        through_only: false,
        to_stock_bottom: false,
        bottom_face: None,
        feed_height: None,
        top: None,
    };
    let none = generate_with(&K, &setup(), &op(s), &tool(), &geo_all, None, Some(&fx), Stop::NEVER).unwrap();
    assert!(!none.moves.iter().any(|m| matches!(m.kind, MoveKind::Cycle { .. })));
    assert_eq!(none.findings.iter().filter(|f| matches!(&f.kind, FindingKind::FixtureBlocked { .. })).count(), 1);
    // It says so before anything else: never an empty toolpath that looks made (George, 2026-12-24).
    assert!(
        matches!(&none.findings[0].kind, FindingKind::NotMade { why, .. } if why == "Nothing cut: strap clamp is in the way"),
        "{:?}",
        none.findings
    );
}

/// A plate on parallels in a vise (George, 2026-12-24: a Drill through it made nothing, with Tip
/// through off too). Every hole is drilled to its bottom: into the parallel it is red with how
/// far, and resting on it or clear of it nothing is said.
#[test]
fn a_through_hole_over_a_parallel_is_drilled_and_says_how_far_into_it() {
    const IN: f64 = 25.4;
    // Parallels 1/8 wide under a .5 in plate: one hole over the middle of one, one clear of both.
    let parallel = |y: f64| ("parallel", [-IN, (y - 0.0625) * IN, -1.5 * IN], [4.0 * IN, (y + 0.0625) * IN, -0.5 * IN]);
    let fx = Boxes(vec![parallel(0.25), parallel(1.75)], vec![]);
    let hole =
        |y: f64| Hole { at: v(IN, y * IN), top: 0.0, depth: 0.5 * IN, diameter: Some(0.1875 * IN), open_depth: drill::OPEN_ALL, standing: None };
    let mut t = tool();
    t.kind = ToolKind::Drill;
    t.tip_angle = Some(118.0_f64.to_radians());
    (t.diameter, t.shaft_diameter, t.flute_length, t.body_length) = (0.1875 * IN, 0.1875 * IN, 2.0 * IN, 2.5 * IN);
    let run = |holes: Vec<Hole>, break_through: f64| {
        let s = Strategy::Drill {
            holes: vec![],
            cycle: DrillCycle::Drill { dwell_s: 0.0 },
            chamfer: None,
            tip_through: false,
            break_through,
            through_only: false,
            to_stock_bottom: false,
            bottom_face: None,
            feed_height: None,
            top: None,
        };
        let geo = Geometry { holes, ..Default::default() };
        generate_with(&K, &setup(), &op(s), &t, &geo, None, Some(&fx), Stop::NEVER).unwrap()
    };
    let cycles = |tp: &Toolpath| -> Vec<f64> {
        tp.moves.iter().filter_map(|m| if let MoveKind::Cycle { depth, .. } = m.kind { Some(depth / IN) } else { None }).collect()
    };
    let into = |tp: &Toolpath| -> Vec<f64> {
        tp.findings.iter().filter_map(|f| if let FindingKind::DrillsIntoFixture { depth, .. } = f.kind { Some(depth / IN) } else { None }).collect()
    };
    let close = |tp: &Toolpath| {
        tp.findings.iter().filter(|f| matches!(&f.kind, FindingKind::Note { text, .. } if text.contains("kept off fixtures"))).count()
    };
    // To the plate's bottom, resting on the parallel: nothing to say.
    let rests = run(vec![hole(0.25), hole(1.0), hole(1.75)], 0.0);
    assert_eq!(cycles(&rests), [0.5; 3]);
    assert_eq!((into(&rests).len(), close(&rests)), (0, 0), "{:?}", rests.findings);
    // Through it by .060.
    let through = run(vec![hole(0.25), hole(1.0)], 0.06 * IN);
    assert_eq!(cycles(&through).len(), 2);
    assert!(matches!(into(&through)[..], [d] if (d - 0.06).abs() < 0.004), "{:?}", through.findings);
    assert!(through.findings.iter().any(|f| f.kind.holds_post()));
    // The one between the parallels says nothing.
    let clear = run(vec![hole(1.0)], 0.06 * IN);
    assert_eq!((cycles(&clear).len(), into(&clear).len(), close(&clear)), (1, 0, 0), "{:?}", clear.findings);
}

/// A drill beside a clamp that stands over the hole's top: nearer than half of what is kept off
/// fixtures a person has to look at the clamp, past that it is only worth knowing, and past all of it
/// nothing is said.
#[test]
fn a_hole_beside_a_clamp_warns_only_nearer_than_half_of_what_is_kept_off() {
    let mut t = tool();
    t.kind = ToolKind::Drill;
    t.tip_angle = Some(118.0_f64.to_radians());
    (t.diameter, t.shaft_diameter, t.flute_length, t.body_length) = (6.0, 6.0, 40.0, 60.0);
    let level = |gap: f64| {
        let fx = Boxes(vec![("clamp", [23.0 + gap, 0.0, -5.0], [60.0, 40.0, 5.0])], vec![]);
        let s = Strategy::Drill {
            holes: vec![],
            cycle: DrillCycle::Drill { dwell_s: 0.0 },
            chamfer: None,
            tip_through: false,
            break_through: 0.0,
            through_only: false,
            to_stock_bottom: false,
            bottom_face: None,
            feed_height: None,
            top: None,
        };
        let hole = Hole { at: v(20.0, 20.0), top: 0.0, depth: 10.0, diameter: Some(6.0), open_depth: drill::OPEN_ALL, standing: None };
        let geo = Geometry { holes: vec![hole], ..Default::default() };
        let tp = generate_with(&K, &setup(), &op(s), &t, &geo, None, Some(&fx), Stop::NEVER).unwrap();
        assert!(tp.moves.iter().any(|m| matches!(m.kind, MoveKind::Cycle { .. })), "{:?}", tp.findings);
        let mut near = tp.findings.iter().filter(|f| matches!(&f.kind, FindingKind::Note { text, .. } if text.contains("kept off fixtures")));
        let level = near.next().map(|f| f.kind.level());
        assert!(near.next().is_none(), "{:?}", tp.findings);
        level
    };
    let kept = solidcraft_cam_model::FixtureAvoid::DEFAULT.radial;
    // A fixture is read up to .05 larger than it is, so it may only be said as nearer, never as farther.
    assert_eq!(level(0.5 * kept - 0.05), Some(solidcraft_cam_model::Level::Yellow));
    assert_eq!(level(0.5 * kept + 0.1), Some(solidcraft_cam_model::Level::Quiet));
    assert_eq!(level(kept + 0.1), None);
}

/// Holes .150 in from the sides (made-up sizes), a .220 drill, jaws tight on both sides and
/// parallels .100 thick with their tops at the bottom. The drill runs .040 from a jaw
/// inside the part all the way down: every hole is drilled and nothing is said.
#[test]
fn holes_close_inside_the_jaws_of_a_vise_are_drilled_and_say_nothing() {
    const IN: f64 = 25.4;
    let across = |name: &'static str, y: [f64; 2], z: [f64; 2]| (name, [-IN, y[0] * IN, z[0] * IN], [4.0 * IN, y[1] * IN, z[1] * IN]);
    let vise = vec![
        across("fixed jaw", [-1.0, 0.0], [-2.0, -0.15]),
        across("moving jaw", [1.2, 2.2], [-2.0, -0.15]),
        across("parallel", [0.0, 0.1], [-1.6, -0.6]),
        across("parallel", [1.1, 1.2], [-1.6, -0.6]),
    ];
    let holes = [(0.4, 0.15), (1.1, 1.05), (1.9, 0.15)];
    let hole = |(x, y): (f64, f64)| Hole {
        at: v(x * IN, y * IN),
        top: 0.0,
        depth: 0.6 * IN,
        diameter: Some(0.22 * IN),
        open_depth: drill::OPEN_ALL,
        standing: None,
    };
    let mut t = tool();
    t.kind = ToolKind::Drill;
    t.tip_angle = Some(118.0_f64.to_radians());
    (t.diameter, t.shaft_diameter, t.flute_length, t.body_length) = (0.22 * IN, 0.22 * IN, 2.0 * IN, 2.5 * IN);
    t.holder = Some(solidcraft_cam_model::Holder {
        description: "collet".into(),
        product_id: None,
        segments: vec![solidcraft_cam_model::HolderSegment { height: 3.0 * IN, lower_diameter: 1.5 * IN, upper_diameter: 1.5 * IN }],
    });
    let run = |fixtures: Vec<(&'static str, [f64; 3], [f64; 3])>, break_through: f64| {
        let s = Strategy::Drill {
            holes: vec![],
            cycle: DrillCycle::Drill { dwell_s: 0.0 },
            chamfer: None,
            tip_through: false,
            break_through,
            through_only: false,
            to_stock_bottom: false,
            bottom_face: None,
            feed_height: None,
            top: None,
        };
        let geo = Geometry { holes: holes.map(hole).to_vec(), ..Default::default() };
        let fx = Boxes(fixtures, vec![]);
        generate_with(&K, &setup(), &op(s), &t, &geo, None, Some(&fx), Stop::NEVER).unwrap()
    };
    let cycles = |tp: &Toolpath| tp.moves.iter().filter(|m| matches!(m.kind, MoveKind::Cycle { .. })).count();
    let about = |tp: &Toolpath| -> Vec<FindingKind> {
        let fixture = |k: &FindingKind| match k {
            FindingKind::DrillsIntoFixture { .. } | FindingKind::FixtureBlocked { .. } => true,
            FindingKind::Note { text, .. } => text.contains("fixtures"),
            _ => false,
        };
        tp.findings.iter().map(|f| f.kind.clone()).filter(fixture).collect()
    };
    let tight = run(vise.clone(), 0.0);
    assert_eq!((cycles(&tight), about(&tight)), (3, vec![]));
    // Out through the bottom by .100: into the parallels, never the jaws.
    let through = run(vise.clone(), 0.1 * IN);
    assert_eq!(cycles(&through), 3);
    let found = about(&through);
    assert_eq!(found.len(), 3, "{found:?}");
    assert!(
        found
            .iter()
            .all(|k| matches!(k, FindingKind::DrillsIntoFixture { fixture, depth } if fixture == "parallel" && (depth / IN - 0.1).abs() < 0.004)),
        "{found:?}"
    );
    // A clamp standing .050 off the drill over the part is still named, once, and the hole drilled.
    let mut clamped = vise;
    clamped.push(("clamp", [0.0, 0.31 * IN, 0.0], [IN, 0.5 * IN, 0.5 * IN]));
    let beside = run(clamped, 0.0);
    assert_eq!(cycles(&beside), 3);
    let found = about(&beside);
    assert!(matches!(found.as_slice(), [FindingKind::Note { text, .. }] if text.contains("clamp")), "{found:?}");
}

#[test]
fn a_thread_mill_orbit_is_checked_against_a_clamp_not_only_the_hole_axis() {
    // A 20 mm hole at (30, 30), a clamp 0.5 mm past its wall (x from 40.5). A 10 mm drill on the
    // axis stays 4.5 mm clear of the clamp grown by its radius and the clearance: drilled. An
    // 8 mm thread mill orbits about 7 mm out, inside the clamp grown by 4 + 1: skipped.
    let clamp = ("toe clamp", [40.5, 20.0, 0.0], [50.0, 40.0, 10.0]);
    let fx = Boxes(vec![clamp], vec![]);
    let drilled = generate_with(
        &K,
        &setup(),
        &op(Strategy::Drill {
            holes: vec![],
            cycle: DrillCycle::Drill { dwell_s: 0.0 },
            chamfer: None,
            tip_through: false,
            break_through: 0.0,
            through_only: false,
            to_stock_bottom: false,
            bottom_face: None,
            feed_height: None,
            top: None,
        }),
        &tool(),
        &Geometry {
            holes: vec![Hole { at: v(30.0, 30.0), top: 0.0, depth: 10.0, diameter: None, open_depth: 0.0, standing: None }],
            ..Default::default()
        },
        None,
        Some(&fx),
        Stop::NEVER,
    )
    .unwrap();
    assert_eq!(drilled.moves.iter().filter(|m| matches!(m.kind, MoveKind::Cycle { .. })).count(), 1, "{:?}", drilled.findings);
    let mut mill = tool();
    mill.kind = ToolKind::ThreadMill;
    mill.diameter = 8.0;
    mill.shaft_diameter = 8.0;
    mill.thread_teeth = Some(1);
    mill.profile_angle = Some(60f64.to_radians());
    let s = Strategy::ThreadMill {
        holes: vec![],
        internal: true,
        pitch: 1.5,
        thread: None,
        hand: Default::default(),
        starts: 1,
        major_diameter: None,
        thread_depth: None,
        top: None,
        bottom: None,
        teeth_per_step: None,
        radial_passes: 1,
        spring_pass: false,
        direction: Default::default(),
        feed_at: Default::default(),
    };
    let threads = Geometry { threads: vec![ThreadHole { at: v(30.0, 30.0), top: 0.0, depth: 10.0, diameter: 20.0 }], ..Default::default() };
    let open = generate_with(&K, &setup(), &op(s.clone()), &mill, &threads, None, None, Stop::NEVER).unwrap();
    assert!(open.moves.iter().any(|m| matches!(m.kind, MoveKind::Arc { .. })), "threaded without the clamp");
    let tp = generate_with(&K, &setup(), &op(s), &mill, &threads, None, Some(&fx), Stop::NEVER).unwrap();
    assert!(!tp.moves.iter().any(|m| matches!(m.kind, MoveKind::Arc { .. })), "never threaded partway");
    assert!(
        tp.findings.iter().any(|f| matches!(&f.kind, FindingKind::FixtureBlocked { fixture, .. } if fixture == "toe clamp")),
        "{:?}",
        tp.findings
    );
}

#[test]
fn a_drill_op_with_a_chamfer_plunges_each_hole_as_deep_as_the_chamfer_needs() {
    // A 90 degree chamfer mill 10 mm across, sharp, over a 6 mm hole: a 0.5 mm chamfer is 7 mm
    // across at the top, so the point goes 3.5 deep; a top diameter of 8 is 4 deep; with a 1 mm
    // flat the 0.5 chamfer is (7 - 1) / 2 = 3 deep. The cycle is the op's, its depth the chamfer's.
    let mut t = tool();
    t.kind = ToolKind::ChamferMill;
    t.tip_angle = Some(PI / 2.0);
    let geo = Geometry {
        holes: vec![Hole { at: v(20.0, 20.0), top: 0.0, depth: 12.0, diameter: Some(6.0), open_depth: 0.0, standing: None }],
        ..Default::default()
    };
    let run = |t: &Tool, c: HoleChamfer| {
        let s = Strategy::Drill {
            holes: vec![],
            cycle: DrillCycle::Drill { dwell_s: 0.2 },
            chamfer: Some(c),
            tip_through: false,
            break_through: 0.0,
            through_only: false,
            to_stock_bottom: false,
            bottom_face: None,
            feed_height: None,
            top: None,
        };
        generate(&K, &setup(), &op(s), t, &geo).unwrap()
    };
    let depth = |tp: &Toolpath| {
        tp.moves
            .iter()
            .find_map(|m| match m.kind {
                MoveKind::Cycle { depth, cycle: DrillCycle::Drill { .. }, .. } => Some(depth),
                _ => None,
            })
            .unwrap()
    };
    let w = run(&t, HoleChamfer::Width { width: 0.5 });
    assert!((depth(&w) - 3.5).abs() < 1e-9, "{}", depth(&w));
    assert!(w.findings.is_empty(), "{:?}", w.findings);
    assert!((depth(&run(&t, HoleChamfer::TopDiameter { diameter: 8.0 })) - 4.0).abs() < 1e-9);
    let mut flat = t.clone();
    flat.tip_diameter = Some(1.0);
    assert!((depth(&run(&flat, HoleChamfer::Width { width: 0.5 })) - 3.0).abs() < 1e-9);
}

#[test]
fn a_hole_chamfer_the_tool_cant_make_is_named_never_refused() {
    let mut t = tool();
    t.kind = ToolKind::ChamferMill;
    t.tip_angle = Some(PI / 2.0);
    let hole = |d: Option<f64>| Hole { at: v(20.0, 20.0), top: 0.0, depth: 12.0, diameter: d, open_depth: 0.0, standing: None };
    let run = |holes: Vec<Hole>, c: HoleChamfer, cycle: DrillCycle| {
        let s = Strategy::Drill {
            holes: vec![],
            cycle,
            chamfer: Some(c),
            tip_through: false,
            break_through: 0.0,
            through_only: false,
            to_stock_bottom: false,
            bottom_face: None,
            feed_height: None,
            top: None,
        };
        generate(&K, &setup(), &op(s), &t, &Geometry { holes, ..Default::default() })
    };
    let dwell = DrillCycle::Drill { dwell_s: 0.0 };
    let notes = |tp: &Toolpath| tp.findings.iter().filter(|f| matches!(f.kind, FindingKind::Note { .. })).count();
    let cycles = |tp: &Toolpath| tp.moves.iter().filter(|m| matches!(m.kind, MoveKind::Cycle { .. })).count();
    // Wider than the tool: cut as wide as the tool goes (5 deep), and named.
    let wide = run(vec![hole(Some(6.0))], HoleChamfer::TopDiameter { diameter: 12.0 }, dwell).unwrap();
    assert!(wide.moves.iter().any(|m| matches!(m.kind, MoveKind::Cycle { depth, .. } if (depth - 5.0).abs() < 1e-9)));
    assert_eq!(notes(&wide), 1);
    // Two holes too wide for it: one note counting both.
    let two = run(vec![hole(Some(6.0)), Hole { at: v(40.0, 20.0), ..hole(Some(6.0)) }], HoleChamfer::TopDiameter { diameter: 12.0 }, dwell).unwrap();
    assert_eq!((cycles(&two), notes(&two)), (2, 1));
    let counted = two.findings.iter().any(|f| matches!(&f.kind, FindingKind::Note { text, .. } if text.contains("2 holes")));
    assert!(counted, "{:?}", two.findings);
    // No diameter to measure a width from, and a top no bigger than the hole: left out, named.
    let none = run(vec![hole(None), hole(Some(6.0))], HoleChamfer::Width { width: 0.5 }, dwell).unwrap();
    assert_eq!((cycles(&none), notes(&none)), (1, 1));
    let small = run(vec![hole(Some(6.0))], HoleChamfer::TopDiameter { diameter: 5.0 }, dwell).unwrap();
    assert_eq!((cycles(&small), notes(&small)), (0, 1));
    // A tapping cycle can't make a chamfer: nothing is cut, and that ranks red.
    let tap = run(vec![hole(Some(6.0))], HoleChamfer::Width { width: 0.5 }, DrillCycle::Tap { rigid: true }).unwrap();
    assert!(tap.moves.is_empty() && matches!(tap.findings.first().map(|f| &f.kind), Some(FindingKind::NotMade { .. })), "{:?}", tap.findings);
    // A top no wider than the tool's flat: left out, named.
    let mut flat = t.clone();
    flat.tip_diameter = Some(8.0);
    let s = Strategy::Drill {
        holes: vec![],
        cycle: dwell,
        chamfer: Some(HoleChamfer::TopDiameter { diameter: 7.0 }),
        tip_through: false,
        break_through: 0.0,
        through_only: false,
        to_stock_bottom: false,
        bottom_face: None,
        feed_height: None,
        top: None,
    };
    let tp = generate(&K, &setup(), &op(s), &flat, &Geometry { holes: vec![hole(Some(6.0))], ..Default::default() }).unwrap();
    assert_eq!((cycles(&tp), notes(&tp)), (0, 1));
    // A flat wider than the hole (8 over a 6 mm hole) would cut a ledge in the top face round
    // it at any depth: that hole is left out and named, a wider hole beside it chamfered.
    let s = Strategy::Drill {
        holes: vec![],
        cycle: dwell,
        chamfer: Some(HoleChamfer::TopDiameter { diameter: 9.5 }),
        tip_through: false,
        break_through: 0.0,
        through_only: false,
        to_stock_bottom: false,
        bottom_face: None,
        feed_height: None,
        top: None,
    };
    let holes = vec![hole(Some(6.0)), Hole { at: v(40.0, 20.0), ..hole(Some(9.0)) }];
    let tp = generate(&K, &setup(), &op(s), &flat, &Geometry { holes, ..Default::default() }).unwrap();
    assert_eq!((cycles(&tp), notes(&tp)), (1, 1));
    assert!(tp.moves.iter().any(|m| matches!(m.kind, MoveKind::Cycle { .. } if (m.to[0] - 40.0).abs() < 1e-9)));
    // A tool with no point (an end mill): every hole left out with one finding, never plunged.
    let mut mill = t.clone();
    mill.kind = ToolKind::FlatEndMill;
    mill.tip_angle = None;
    let s = Strategy::Drill {
        holes: vec![],
        cycle: dwell,
        chamfer: Some(HoleChamfer::Width { width: 0.5 }),
        tip_through: false,
        break_through: 0.0,
        through_only: false,
        to_stock_bottom: false,
        bottom_face: None,
        feed_height: None,
        top: None,
    };
    let tp = generate(&K, &setup(), &op(s), &mill, &Geometry { holes: vec![hole(Some(6.0)), hole(Some(8.0))], ..Default::default() }).unwrap();
    assert_eq!((cycles(&tp), notes(&tp)), (0, 1));
}

/// Bored and thread-milled holes go the way drilled ones do (George, 2026-12-24): a jaw .050 past
/// the wall and a parallel the hole ends on say nothing, a parallel a bore feeds into is red with
/// how far, and only a clamp over the hole leaves it out, or a parallel a thread mill would rapid
/// into down the drilled hole (Vera). A boss with the jaw as near still is left out.
#[test]
fn a_bored_or_thread_milled_hole_is_cut_with_a_vise_round_it() {
    use solidcraft_cam_model::CutDirection;
    use solidcraft_cam_toolpath::bore::BoreHole;
    const IN: f64 = 25.4;
    // A 1.0 hole, 1.0 deep, at x 2.0; the jaw stands from .050 past its wall to .5 under the top.
    let at = v(2.0 * IN, IN);
    let jaw = ("jaw", [2.55 * IN, 0.0, -3.0 * IN], [4.0 * IN, 2.0 * IN, -0.5 * IN]);
    let parallel = |top: f64| ("parallel", [1.0 * IN, 0.9 * IN, -3.0 * IN], [3.0 * IN, 1.1 * IN, top * IN]);
    let clamp = ("clamp", [1.9 * IN, 0.9 * IN, 0.0], [2.1 * IN, 3.0 * IN, 0.75 * IN]);
    let mut p = passes(0.0, -IN, IN, 0.1 * IN);
    p.ramp_angle = None;
    let bore = |internal: bool| Strategy::Bore {
        holes: vec![],
        internal,
        passes: p.clone(),
        pitch: Some(0.1 * IN),
        radial_passes: None,
        finishing_passes: 1,
        spring_pass: false,
        direction: CutDirection::Climb,
        break_through: None,
    };
    let bores = Geometry {
        bores: vec![BoreHole { at, diameter: IN, start_diameter: None, start_bottom: None, start_top: None, floor: false, full: true, cone: None, bottom: None, past_end: 0.0 }],
        ..Default::default()
    };
    let thread = Strategy::ThreadMill {
        holes: vec![],
        internal: true,
        pitch: IN / 12.0,
        thread: None,
        hand: Default::default(),
        starts: 1,
        major_diameter: None,
        thread_depth: None,
        top: None,
        bottom: None,
        teeth_per_step: None,
        radial_passes: 1,
        spring_pass: false,
        direction: Default::default(),
        feed_at: Default::default(),
    };
    let threads = Geometry { threads: vec![ThreadHole { at, top: 0.0, depth: IN, diameter: 0.9 * IN }], ..Default::default() };
    let mut mill = tool();
    mill.kind = ToolKind::ThreadMill;
    mill.thread_teeth = Some(1);
    mill.profile_angle = Some(60f64.to_radians());
    mill.flute_length = 1.5 * IN;
    mill.body_length = 2.0 * IN;
    for (what, s, tool, geo) in [("bore", bore(true), tool(), &bores), ("thread", thread, mill, &threads)] {
        let run = |boxes: Vec<_>| {
            let tp = generate_with(&K, &setup(), &op(s.clone()), &tool, geo, None, Some(&Boxes(boxes, vec![])), Stop::NEVER).unwrap();
            let bad: Vec<FindingKind> = tp.findings.iter().map(|f| f.kind.clone()).filter(|k| k.holds_post()).collect();
            (tp.moves.iter().filter(|m| matches!(m.kind, MoveKind::Arc { .. })).count(), bad)
        };
        let (open, none) = run(vec![]);
        assert!(open > 0 && none.is_empty(), "{what}: {open} arcs, {none:?}");
        let (cut, found) = run(vec![jaw, parallel(-1.0)]);
        assert_eq!((cut, found.len()), (open, 0), "{what}: {found:?}");
        let (cut, found) = run(vec![jaw, parallel(-0.9)]);
        assert_eq!(cut, open, "{what}");
        assert!(
            matches!(found.as_slice(), [FindingKind::DrillsIntoFixture { fixture, depth }] if fixture == "parallel" && (depth / IN - 0.1).abs() < 0.004),
            "{what}: {found:?}"
        );
        let (cut, found) = run(vec![clamp]);
        assert_eq!(cut, 0, "{what}");
        assert!(matches!(found.as_slice(), [FindingKind::NotMade { why, .. }] if why == "Nothing cut: clamp is in the way"), "{what}: {found:?}");
    }
    let boss = generate_with(&K, &setup(), &op(bore(false)), &tool(), &bores, None, Some(&Boxes(vec![jaw], vec![])), Stop::NEVER).unwrap();
    assert!(boss.findings.iter().any(|f| matches!(&f.kind, FindingKind::FixtureBlocked { fixture, .. } if fixture == "jaw")), "{:?}", boss.findings);
}

#[test]
fn a_bore_that_goes_into_a_clamp_is_cut_and_named_in_red() {
    // Two 20 mm holes, 10 deep, with the 10 mm mill: one at (30, 20) in the open, one at
    // (80, 20) with a clamp (x 86..100, top -2) reaching 4 mm in past its wall: both are cut, and
    // the second says it goes 8 mm down into the clamp.
    use solidcraft_cam_model::CutDirection;
    use solidcraft_cam_toolpath::bore::BoreHole;
    let hole = |x: f64| BoreHole {
        at: Vec2::new(x, 20.0),
        diameter: 20.0,
        start_diameter: None,
        start_bottom: None,
        start_top: None,
        floor: false,
        full: true,
        cone: None,
        bottom: None,
        past_end: 0.0,
    };
    let geo = Geometry { bores: vec![hole(30.0), hole(80.0)], ..Default::default() };
    let clamp = ("clamp", [86.0, 0.0, -50.0], [100.0, 40.0, -2.0]);
    let fx = Boxes(vec![clamp], vec![]);
    let s = Strategy::Bore {
        holes: vec![],
        internal: true,
        passes: passes(0.0, -10.0, 10.0, 2.0),
        pitch: None,
        radial_passes: None,
        finishing_passes: 1,
        spring_pass: false,
        direction: CutDirection::Climb,
        break_through: None,
    };
    let tp = generate_with(&K, &setup(), &op(s.clone()), &tool(), &geo, None, Some(&fx), Stop::NEVER).unwrap();
    for x in [30.0, 80.0] {
        assert!(tp.moves.iter().any(|m| m.to[2] < -9.9 && (m.to[0] - x).abs() < 10.0), "the hole at {x} is cut");
    }
    let named: Vec<_> = tp.findings.iter().filter(|f| f.kind.holds_post()).collect();
    assert_eq!(named.len(), 1, "{:?}", tp.findings);
    assert!(
        matches!(&named[0].kind, FindingKind::DrillsIntoFixture { fixture, depth } if fixture == "clamp" && (depth - 8.0).abs() < 0.1),
        "{:?}",
        named[0]
    );
    assert!((named[0].at[0] - 80.0).abs() < 1e-9);
    // Between the holes it still goes over the clamp.
    let keep = tool().diameter / 2.0;
    for m in tp.moves.iter().filter(|m| m.kind == MoveKind::Rapid && (m.to[0] - 80.0).abs() > 10.0) {
        assert!(outside_box(m.to, clamp.1, clamp.2) >= keep || m.to[2] >= clamp.2[2], "{:?}", m.to);
    }
    // With G41 its leads stay inside the hole, no nearer the clamp: both holes keep it, and the
    // same is said.
    let wear = generate_with(&K, &setup(), &comp_op(s, Compensation::Wear), &tool(), &geo, None, Some(&fx), Stop::NEVER).unwrap();
    assert_eq!(solidcraft_cam_model::compensation_spans(&wear.moves).unwrap().len(), 2, "{:?}", wear.findings);
    assert_eq!(wear.findings.iter().filter(|f| f.kind.holds_post()).collect::<Vec<_>>(), named);
}

#[test]
fn a_boss_by_a_jaw_with_no_room_for_comp_leads_is_cut_without_them_and_named() {
    // Two 20 mm bosses, 10 deep, with the 10 mm mill: the ring's centre at 15, so Computer's moves
    // reach a little past that. Wear's arc is over the tool's radius and its straight 2.54 more, so
    // they reach past 22. A jaw whose keep-out starts between the two is clear of the cut alone.
    use solidcraft_cam_model::{CutDirection, comp_notes};
    use solidcraft_cam_toolpath::bore::BoreHole;
    let boss = |x: f64| BoreHole {
        at: Vec2::new(x, 20.0),
        diameter: 20.0,
        start_diameter: None,
        start_bottom: None,
        start_top: None,
        floor: false,
        full: true,
        cone: None,
        bottom: None,
        past_end: 0.0,
    };
    let geo = Geometry { bores: vec![boss(30.0), boss(130.0)], ..Default::default() };
    let s = Strategy::Bore {
        holes: vec![],
        internal: false,
        passes: passes(0.0, -10.0, 10.0, 2.0),
        pitch: None,
        radial_passes: None,
        finishing_passes: 1,
        spring_pass: false,
        direction: CutDirection::Climb,
        break_through: None,
    };
    let run = |comp, jaw: f64| {
        let fx = Boxes(vec![("jaw", [130.0 + jaw, 0.0, -50.0], [190.0, 40.0, -2.0])], vec![]);
        generate_with(&K, &setup(), &comp_op(s.clone(), comp), &tool(), &geo, None, Some(&fx), Stop::NEVER).unwrap()
    };
    let blocked = |tp: &solidcraft_cam_model::Toolpath| tp.findings.iter().any(|f| matches!(f.kind, FindingKind::FixtureBlocked { .. }));
    // The nearest the jaw may stand for Computer to cut the second boss, and for Wear to keep its
    // leads there, to the millimetre.
    let spans = |tp: &solidcraft_cam_model::Toolpath| solidcraft_cam_model::compensation_spans(&tp.moves).unwrap().len();
    let near = (20..60).map(f64::from).find(|j| !blocked(&run(Compensation::Computer, *j))).unwrap();
    let far = (20..60).map(f64::from).find(|j| spans(&run(Compensation::Wear, *j)) == 2).unwrap();
    assert!(near < far, "{near} {far}");
    let tp = run(Compensation::Wear, near);
    let plain = run(Compensation::Computer, near);
    assert!(!blocked(&tp), "{:?}", tp.findings);
    assert_eq!(spans(&tp), 1, "the boss in the clear keeps its G41");
    let at = |tp: &solidcraft_cam_model::Toolpath| tp.moves.iter().filter(|m| !m.kind.is_marker() && m.to[0] > 80.0).cloned().collect::<Vec<_>>();
    assert!(at(&tp).iter().any(|m| (m.to[2] + 10.0).abs() < 1e-9), "the boss by the jaw is cut");
    assert_eq!(at(&tp), at(&plain), "as Computer cuts it");
    let named: Vec<[f64; 3]> =
        tp.findings.iter().filter(|f| matches!(&f.kind, FindingKind::Note { text, .. } if text == comp_notes::NO_ROOM)).map(|f| f.at).collect();
    assert_eq!(named, [[130.0, 20.0, 0.0]]);
    // Nearer than Computer can cut: left out, and named once, as before.
    let tp = run(Compensation::Wear, near - 1.0);
    assert_eq!(tp.findings.iter().filter(|f| matches!(f.kind, FindingKind::FixtureBlocked { .. })).count(), 1);
    assert!(at(&tp).is_empty());
}

#[test]
fn a_trace_under_a_clamp_is_cut_either_side_of_it_and_the_stretch_named() {
    // The slot test's line and clamp, traced: the same stretch is left out and named.
    let geo = Geometry { paths: vec![vec![Seg2::Line { a: v(0.0, 20.0), b: v(100.0, 20.0) }]], ..Default::default() };
    let clamp = ("clamp", [45.0, 25.0, -50.0], [55.0, 40.0, -3.0]);
    let fx = Boxes(vec![clamp], vec![]);
    let mut p = passes(0.0, -5.0, 2.5, 1.0);
    p.ramp_angle = Some(5f64.to_radians());
    let s = Strategy::Trace { curves: vec![], sketch_curves: vec![], passes: p, axial_offset: 0.0, chamfer: None };
    let tp = generate_with(&K, &setup(), &op(s), &tool(), &geo, None, Some(&fx), Stop::NEVER).unwrap();
    let keep = tool().diameter / 2.0 + solidcraft_cam_toolpath::fixtures::FIXTURE_CLEARANCE;
    let cuts: Vec<&Move> = tp.moves.iter().filter(|m| matches!(m.kind, MoveKind::Linear | MoveKind::Arc { .. }) && m.to[2] < -2.0).collect();
    assert!(!cuts.is_empty());
    for m in &cuts {
        assert!(outside_box(m.to, clamp.1, clamp.2) >= keep - 0.01, "a cut at {:?}", m.to);
    }
    assert!(tp.moves.iter().any(|m| m.to[2] <= -5.0 + 1e-9 && m.to[0] < 40.0));
    assert!(tp.moves.iter().any(|m| m.to[2] <= -5.0 + 1e-9 && m.to[0] > 60.0));
    let lens: Vec<f64> = tp
        .findings
        .iter()
        .filter_map(|f| match &f.kind {
            FindingKind::FixtureBlocked { fixture, length } if fixture == "clamp" => Some(*length),
            _ => None,
        })
        .collect();
    let k = 5.0 + solidcraft_cam_toolpath::fixtures::FIXTURE_CLEARANCE + 0.05;
    let expect = 10.0 + 2.0 * (k * k - 25.0).sqrt();
    assert!(matches!(lens.as_slice(), [l] if (l - expect).abs() < 0.1), "{lens:?}, expected {expect}");
    assert!(!tp.findings.iter().any(|f| matches!(&f.kind, FindingKind::FixtureUnchecked { .. })));
}

/// The cutting moves at level `z` (both ends on it) as plan pieces: lines, and arcs about
/// their centres (a move back to its own start is a whole circle).
fn level_cuts(moves: &[Move], z: f64) -> Vec<Seg2> {
    let mut out = Vec::new();
    for w in moves.windows(2) {
        let (a, m) = (w[0].to, &w[1]);
        if (a[2] - z).abs() > 1e-9 || (m.to[2] - z).abs() > 1e-9 {
            continue;
        }
        let (p, q) = (v(a[0], a[1]), v(m.to[0], m.to[1]));
        match &m.kind {
            MoveKind::Linear if p.dist(q) > 0.0 => out.push(Seg2::Line { a: p, b: q }),
            MoveKind::Arc { center, normal, ccw } => {
                let c = v(center[0], center[1]);
                let ccw = *ccw == (normal[2] > 0.0);
                let (s, e) = ((p.y - c.y).atan2(p.x - c.x), (q.y - c.y).atan2(q.x - c.x));
                let mut sweep = if ccw { (e - s).rem_euclid(TAU) } else { -(s - e).rem_euclid(TAU) };
                if sweep.abs() < 1e-12 {
                    sweep = if ccw { TAU } else { -TAU };
                }
                out.push(Seg2::Arc { center: c, radius: p.dist(c), start: s, sweep });
            }
            _ => {}
        }
    }
    out
}

/// Asked by the review of the exact trims (they made the plate level's path 20% shorter): the
/// shorter path still cuts the whole level. The floor is sampled every 0.25 mm; every sample the
/// fronts plan to clear (within the tool radius of the last front of its piece) lies within the
/// radius of a cutting move at the level. Slow (the plate level and about 800 000 samples), so
/// run by hand.
#[test]
#[ignore = "slow: the 254 x 203 mm plate level; run by hand"]
fn the_plate_level_cuts_every_point_the_fronts_plan_to_clear() {
    let (w, h, d, ae, z) = (254.0, 203.0, 12.7, 1.27, -3.0);
    let floor = vec![region(rect(0.0, 0.0, w, h), vec![circle(v(0.3 * w, 0.5 * h), 0.1 * h), rect(0.6 * w, 0.3 * h, 0.75 * w, 0.7 * h)])];
    let cutter = Cutter { radius: d / 2.0, centre_cutting: None, corner: 0.0 };
    let r = cutter.radius;
    let entry = adaptive::Entry { from: 0.0, ramp_angle: None, helix_diameter: None, retract_height: 5.0, clearance_height: 10.0, radial_stock: 0.0 };
    let plan = adaptive::plan(&K, &floor, cutter, 0.0, ae, None, Stop::NEVER).unwrap();
    let cleared: Vec<Region2> = plan.pieces.iter().filter_map(|p| p.fronts.last()).flat_map(|f| f.region.iter().cloned()).collect();
    let (moves, found) =
        adaptive::clear_level(&K, adaptive::Area::Floor(&floor), None, cutter, z, ae, &feeds(), &entry, adaptive::FrontStyle::Sharp, Stop::NEVER)
            .unwrap();
    let cuts = level_cuts(&moves, z);
    assert!(!cuts.is_empty());
    // The cuts by cell (a cut in every cell its box grown by the radius meets), so a sample
    // looks only at its own cell's cuts.
    let cell = r;
    let (nx, ny) = ((w / cell).ceil() as usize + 1, (h / cell).ceil() as usize + 1);
    let mut grid: Vec<Vec<usize>> = vec![Vec::new(); nx * ny];
    let reach = r + 1e-6;
    let at = |x: f64, n: usize| ((x / cell).floor().max(0.0) as usize).min(n - 1);
    for (k, s) in cuts.iter().enumerate() {
        let b = s.bounds();
        for i in at(b.min.x - reach, nx)..=at(b.max.x + reach, nx) {
            for j in at(b.min.y - reach, ny)..=at(b.max.y + reach, ny) {
                grid[i * ny + j].push(k);
            }
        }
    }
    let boundary: Vec<Seg2> = cleared.iter().flat_map(|g| g.loops().flat_map(|l| l.segs.iter().copied())).collect();
    let planned = |p: Vec2| cleared.iter().any(|g| g.contains(p)) || boundary.iter().any(|s| s.distance_to(p) <= r);
    let step = 0.25;
    let (mut samples, mut swept, mut missed, mut outside) = (0usize, 0usize, Vec::new(), 0usize);
    let mut y = step / 2.0;
    while y < h {
        let mut x = step / 2.0;
        while x < w {
            let p = v(x, y);
            if floor[0].contains(p) {
                samples += 1;
                let cut = grid[at(x, nx) * ny + at(y, ny)].iter().any(|&k| cuts[k].distance_to(p) <= reach);
                if cut {
                    swept += 1;
                } else if planned(p) {
                    missed.push(p);
                } else {
                    outside += 1;
                }
            }
            x += step;
        }
        y += step;
    }
    let len: f64 = cuts.iter().map(|s| s.length()).sum();
    let slow: Vec<&Move> =
        moves.iter().filter(|m| m.kind != MoveKind::Rapid && m.feed < feeds().cutting - 1e-9 && (m.to[2] - z).abs() < 1e-9).collect();
    let kinds: Vec<String> = found.iter().map(|f| format!("{:?}", f.kind).chars().take(24).collect()).collect();
    println!("SLOWED level moves {}, findings {kinds:?}", slow.len());
    println!(
        "COVERAGE samples {samples}, within the radius of a cut {swept}, planned but missed {}, not planned and not cut {outside}; cut length at the level {len:.1} mm, moves {}, findings {}",
        missed.len(),
        moves.len(),
        found.len()
    );
    assert!(missed.is_empty(), "{} planned samples not cut, first {:?}", missed.len(), missed.iter().take(5).collect::<Vec<_>>());
}

/// 2D adaptive from outside the stock (cam-plan "Plan - 2D adaptive from outside the stock";
/// George, 2026-12-09): a 40 x 30 part (x 30..70, y 10..40) in the 100 x 50 box, the 10 mm mill.
fn outside_op(p: Passes) -> Operation {
    op(Strategy::Adaptive2d {
        faces: vec![],
        passes: p,
        optimal_load: 2.0,
        from_outside: true,
        heavy_bite: Default::default(),
        rest: false,
        new_passes: false,
        corner_to_leave: None,
    })
}

/// Where a straight way down through `moves[i]` ends: past a change of feed partway.
fn lands(moves: &[Move], i: usize) -> [f64; 3] {
    let mut at = moves[i].to;
    for m in moves.iter().skip(i + 1) {
        if !matches!(m.kind, MoveKind::Linear) || m.to[0] != at[0] || m.to[1] != at[1] || m.to[2] >= at[2] {
            break;
        }
        at = m.to;
    }
    at
}

/// The first move down of each level (after its section marker): where the level is entered.
fn level_entries(tp: &Toolpath) -> Vec<[f64; 3]> {
    let mut out = Vec::new();
    let mut want = false;
    for (i, w) in tp.moves.windows(2).enumerate() {
        if matches!(w[1].kind, MoveKind::Section { .. }) {
            want = true;
            continue;
        }
        let (a, b) = (w[0].to, w[1].to);
        if want && b[2] < a[2] - 1e-9 && (a[0] - b[0]).hypot(a[1] - b[1]) < 1e-9 && b[2] < 1.0 {
            out.push(lands(&tp.moves, i + 1));
            want = false;
        }
    }
    out
}

fn cuts_at(tp: &Toolpath, z: f64) -> Vec<[f64; 3]> {
    tp.moves.iter().filter(|m| matches!(m.kind, MoveKind::Linear | MoveKind::Arc { .. }) && (m.to[2] - z).abs() < 1e-9).map(|m| m.to).collect()
}

#[test]
fn adaptive_from_outside_comes_down_beside_the_stock_and_clears_round_the_part() {
    let geo = Geometry { regions: vec![region(rect(30.0, 10.0, 70.0, 40.0), vec![rect(45.0, 20.0, 55.0, 30.0)])], ..Default::default() };
    let tp = generate(&K, &setup(), &outside_op(passes(0.0, -6.0, 3.0, 4.0)), &tool(), &geo).unwrap();
    // One entry per level, every one in the air: the whole tool clear of the box.
    let entries = level_entries(&tp);
    assert_eq!(entries.len(), 2, "{entries:?}");
    // Down through the air at the link feed, the plunge feed only for the last .1 in.
    for e in &entries {
        let i = tp.moves.iter().position(|m| m.to == *e).unwrap();
        let (air, land) = (&tp.moves[i - 1], &tp.moves[i]);
        assert!((land.feed, air.feed) == (300.0, 3000.0) && (air.to[2] - land.to[2] - 2.54).abs() < 1e-9, "{air:?} {land:?}");
    }
    for e in &entries {
        assert!(outside_box(*e, [0.0, 0.0, 0.0], [100.0, 50.0, 0.0]) >= 5.0, "an entry over the stock at {e:?}");
    }
    // No helix: no arc that changes height.
    assert!(!tp.moves.windows(2).any(|w| matches!(w[1].kind, MoveKind::Arc { .. }) && (w[1].to[2] - w[0].to[2]).abs() > 1e-9));
    // The stock round the part is cut, the part (and the pocket inside it) never.
    let bottom = cuts_at(&tp, -6.0);
    assert!(bottom.iter().any(|p| p[0] < 10.0) && bottom.iter().any(|p| p[0] > 90.0), "round the part");
    for p in bottom.iter().chain(cuts_at(&tp, -3.0).iter()) {
        assert!(outside_box(*p, [30.0, 10.0, 0.0], [70.0, 40.0, 0.0]) >= 5.0 - 1e-6, "into the part at {p:?}");
    }
    // No lap round the floor's outer edge out in the air (George: no wasted circles when the cut
    // is open): every arc cut at a level touches the stock (tool radius 5). The arc that rolls the
    // tool in from the air (fast up to the stock, then at the cutting feed) starts out there.
    let rolls = |m: &solidcraft_cam_model::Move| m.role == solidcraft_cam_model::MoveRole::LeadIn;
    let far = |p: [f64; 3]| outside_box(p, [0.0, 0.0, 0.0], [100.0, 50.0, 0.0]) >= 5.0;
    let rolled = tp.moves.windows(2).filter(|w| rolls(&w[1]) && far(w[0].to) && far(w[1].to));
    assert!(rolled.count() <= entries.len(), "more than one way in a level");
    for w in tp.moves.windows(2) {
        if matches!(w[1].kind, MoveKind::Arc { .. }) && !rolls(&w[1]) && (w[1].to[2] - w[0].to[2]).abs() < 1e-9 {
            let off = outside_box(w[0].to, [0.0, 0.0, 0.0], [100.0, 50.0, 0.0]).min(outside_box(w[1].to, [0.0, 0.0, 0.0], [100.0, 50.0, 0.0]));
            assert!(off < 5.0, "an arc in the air from {:?} to {:?}", w[0].to, w[1].to);
        }
    }
    // Nothing said of a vise the setup doesn't have (George's card, 2026-12-25).
    assert!(!tp.findings.iter().any(|f| matches!(f.kind, FindingKind::FixtureUnchecked { .. })), "{:?}", tp.findings);
    // A helix set for it changes nothing out there, and isn't said to have been made smaller.
    let set = Passes { ramp_angle: Some(2f64.to_radians()), helix_diameter: Some(19.0), ..passes(0.0, -6.0, 3.0, 4.0) };
    let set = generate(&K, &setup(), &outside_op(set), &tool(), &geo).unwrap();
    assert_eq!(level_entries(&set), entries);
    assert!(!set.findings.iter().any(|f| matches!(&f.kind, FindingKind::Note { text, .. } if text.contains("helix"))), "{:?}", set.findings);
}

#[test]
fn adaptive_from_outside_keeps_off_the_part_below_its_picked_faces() {
    // A look-alike of the trial part: a slot across the part's top splits the picked top
    // in two (x 30..45 and 55..70); below the slot floor the part is whole (x 30..70). The part's
    // own prisms (the engine reads them) are kept as well as the picks: no cut at the bottom
    // level comes within the tool's radius of the whole part, and with the prisms left out
    // the slot's floor is cut (so the test tells the two apart).
    use solidcraft_cam_toolpath::probe::{Obstacle, ObstacleKind};
    let picks = vec![region(rect(30.0, 10.0, 45.0, 40.0), vec![]), region(rect(55.0, 10.0, 70.0, 40.0), vec![])];
    let whole = Obstacle {
        kind: ObstacleKind::Part,
        name: "Part".into(),
        regions: vec![region(rect(30.0, 10.0, 70.0, 40.0), vec![])],
        bottom: -20.0,
        top: -3.0,
    };
    let top = Obstacle { kind: ObstacleKind::Part, name: "Part".into(), regions: picks.clone(), bottom: -3.0, top: 0.0 };
    let geo = Geometry { regions: picks.clone(), obstacles: vec![whole, top], ..Default::default() };
    let tp = generate(&K, &setup(), &outside_op(passes(0.0, -6.0, 3.0, 4.0)), &tool(), &geo).unwrap();
    let bottom = cuts_at(&tp, -6.0);
    assert!(!bottom.is_empty());
    for p in &bottom {
        assert!(outside_box(*p, [30.0, 10.0, 0.0], [70.0, 40.0, 0.0]) >= 5.0 - 1e-6, "into the part below the slot at {p:?}");
    }
    let picks_only = Geometry { regions: picks, ..Default::default() };
    let tp = generate(&K, &setup(), &outside_op(passes(0.0, -6.0, 3.0, 4.0)), &tool(), &picks_only).unwrap();
    assert!(cuts_at(&tp, -6.0).iter().any(|p| outside_box(*p, [30.0, 10.0, 0.0], [70.0, 40.0, 0.0]) < 5.0 - 1e-6), "the picks alone open the slot");
}

#[test]
fn adaptive_from_outside_in_a_vise_comes_in_from_the_open_ends() {
    // Jaws flush along the box's -Y and +Y sides (top -2): the entries come from -X or +X, every
    // cut below the jaws' top keeps the tool off them, and nothing is unchecked.
    let jaws = Boxes(vec![("vise", [-30.0, -15.0, -50.0], [130.0, 0.0, -2.0]), ("vise", [-30.0, 50.0, -50.0], [130.0, 65.0, -2.0])], vec![]);
    let geo = Geometry { regions: vec![region(rect(30.0, 10.0, 70.0, 40.0), vec![])], ..Default::default() };
    let tp = generate_with(&K, &setup(), &outside_op(passes(0.0, -6.0, 3.0, 4.0)), &tool(), &geo, None, Some(&jaws), Stop::NEVER).unwrap();
    let keep = 5.0 + solidcraft_cam_toolpath::fixtures::FIXTURE_CLEARANCE;
    let entries = level_entries(&tp);
    assert!(!entries.is_empty());
    for e in &entries {
        assert!(e[0] <= -5.0 || e[0] >= 105.0, "an entry not from an open end at {e:?}");
        for j in &jaws.0 {
            assert!(outside_box(*e, j.1, j.2) >= keep - 0.01, "an entry by the jaw at {e:?}");
        }
    }
    for p in cuts_at(&tp, -6.0).iter().chain(cuts_at(&tp, -3.0).iter()) {
        for j in &jaws.0 {
            assert!(outside_box(*p, j.1, j.2) >= keep - 0.01, "a cut by the jaw at {p:?}");
        }
    }
    assert!(!tp.findings.iter().any(|f| matches!(&f.kind, FindingKind::FixtureUnchecked { .. })), "{:?}", tp.findings);
}

#[test]
fn adaptive_from_outside_keeps_a_wide_shank_off_the_stock_wall_when_deep() {
    // Flutes 10 long, shank 16 across (radius 8, wider than the 5 mm cutting radius), 40 out of
    // the holder: at the level 15 below the stock top (top 1, level -14) the shank comes down
    // beside the stock too, so that entry stands off by the shank's radius; at -7 (8 below the
    // top, within the flutes) by the cutting radius (Verify Vera's #147 rule, every tool part).
    let mut t = tool();
    t.flute_length = 10.0;
    t.shaft_diameter = 16.0;
    t.body_length = 40.0;
    let geo = Geometry { regions: vec![region(rect(30.0, 10.0, 70.0, 40.0), vec![])], ..Default::default() };
    let tp = generate(&K, &setup(), &outside_op(passes(0.0, -14.0, 7.0, 4.0)), &t, &geo).unwrap();
    let entries = level_entries(&tp);
    assert_eq!(entries.len(), 2, "{entries:?}");
    let off = |e: [f64; 3]| outside_box(e, [0.0, 0.0, 0.0], [100.0, 50.0, 0.0]);
    let deep = entries.iter().find(|e| (e[2] + 14.0).abs() < 1e-9).expect("the deep level's entry");
    assert!(off(*deep) >= 8.0, "the shank against the stock at {deep:?}");
    let shallow = entries.iter().find(|e| (e[2] + 7.0).abs() < 1e-9).expect("the first level's entry");
    assert!(off(*shallow) >= 5.0, "{shallow:?}");
}

#[test]
fn an_adaptive_load_past_the_most_is_cut_at_the_most_and_said() {
    // A comparison part: a 2D adaptive whose optimal load is more than its tool's
    // radius refused "the radial width of cut is not usable". Now one up to 1.6 of the radius is cut
    // as typed, and one past that is cut at that and said (George's go-through rule).
    let t = tool();
    let r = t.diameter / 2.0;
    let geo = Geometry { regions: vec![region(rect(0.0, 0.0, 60.0, 40.0), vec![])], ..Default::default() };
    let adaptive = |load: f64| Strategy::Adaptive2d {
        faces: vec![],
        passes: passes(0.0, -3.0, 3.0, 0.0),
        optimal_load: load,
        from_outside: false,
        heavy_bite: Default::default(),
        rest: false,
        new_passes: false,
        corner_to_leave: None,
    };
    let over = generate(&K, &setup(), &op(adaptive(3.0 * r)), &t, &geo).unwrap();
    let at = generate(&K, &setup(), &op(adaptive(1.6 * r)), &t, &geo).unwrap();
    assert_eq!(over.moves, at.moves);
    let said: Vec<&Vec<f64>> = over
        .findings
        .iter()
        .filter_map(|f| {
            if let FindingKind::Note { text, lengths } = &f.kind {
                (text == solidcraft_cam_toolpath::LOAD_OVER_MOST_NOTE).then_some(lengths)
            } else {
                None
            }
        })
        .collect();
    assert_eq!(said, vec![&vec![3.0 * r, 1.6 * r]]);
    // The most typed a rounding over is the most: not refused, and nothing said.
    let just = generate(&K, &setup(), &op(adaptive((1.6 * r).next_up())), &t, &geo).unwrap();
    assert_eq!(just.moves, at.moves);
    for tp in [&at, &just] {
        assert!(
            tp.findings.iter().all(|f| !matches!(&f.kind, FindingKind::Note { text, .. } if text == solidcraft_cam_toolpath::LOAD_OVER_MOST_NOTE))
        );
    }
}

#[test]
fn an_adaptive_load_wider_than_the_flat_of_the_tool_says_its_ridges() {
    // Verify Vera, 2026-12-23: a .75 in bull nose with a .12 in corner at .600 in passes over .09 in
    // of floor with its corners alone, and leaves .0088 in there. By hand: .12 - sqrt(.12^2 - .045^2).
    let i = 25.4;
    assert!((adaptive::floor_ridge(0.375 * i, 0.12 * i, 0.6 * i) / i - 0.008_757).abs() < 1e-6);
    // A ball .5 in across at .1 in: .25 - sqrt(.25^2 - .05^2).
    assert!((adaptive::floor_ridge(0.25 * i, 0.25 * i, 0.1 * i) / i - 0.005_051).abs() < 1e-6);
    let geo = Geometry { regions: vec![region(rect(0.0, 0.0, 6.0 * i, 4.0 * i), vec![])], ..Default::default() };
    let ridge = |corner: f64, load: f64, floor_stock: f64| {
        let mut t = tool();
        (t.diameter, t.shaft_diameter, t.corner_radius) = (0.75 * i, 0.75 * i, corner * i);
        t.kind = if corner > 0.0 { ToolKind::BullNoseEndMill } else { ToolKind::FlatEndMill };
        let s = Strategy::Adaptive2d {
            faces: vec![],
            passes: Passes { axial_stock_to_leave: floor_stock * i, ..passes(0.0, -6.0, 3.0, 0.0) },
            optimal_load: load * i,
            from_outside: false,
            heavy_bite: Default::default(),
            rest: false,
            new_passes: false,
            corner_to_leave: None,
        };
        let tp = generate(&K, &setup(), &op(s), &t, &geo).unwrap();
        let said: Vec<(f64, f64)> = tp
            .findings
            .iter()
            .filter_map(|f| match &f.kind {
                FindingKind::Note { text, lengths } if text == adaptive::FLOOR_RIDGE_NOTE => Some((lengths[0] / i, f.at[2])),
                _ => None,
            })
            .collect();
        said
    };
    let said = ridge(0.12, 0.6, 0.0);
    assert!(said.len() == 1 && (said[0].0 - 0.008_757).abs() < 1e-6 && said[0].1 == -6.0, "{said:?}");
    assert!(ridge(0.12, 0.5, 0.0).is_empty() && ridge(0.0, 0.6, 0.0).is_empty());
    // A finish takes .010 in left on the floor, and the ridges with it.
    assert!(ridge(0.12, 0.6, 0.01).is_empty());
}

/// A ball coming down on a ring leaves a peak in the ring's middle (`.67` mm on a 10 mm ball on a
/// 5 mm ring): nothing on the floor may stand higher than the ridges between passes.
#[test]
fn a_ball_leaves_no_peak_in_the_middle_of_its_way_down() {
    let geo = Geometry { regions: vec![region(rect(0.0, 0.0, 60.0, 40.0), vec![])], ..Default::default() };
    let (r, load, floor) = (5.0, 1.0, -4.0);
    let highest = |ramp: Option<f64>, corner: f64| {
        let t = Tool { kind: if corner == r { ToolKind::BallEndMill } else { ToolKind::BullNoseEndMill }, corner_radius: corner, ..tool() };
        let s = Strategy::Adaptive2d {
            faces: vec![],
            passes: Passes { ramp_angle: ramp, ..passes(0.0, floor, 2.0, 0.0) },
            optimal_load: load,
            from_outside: false,
            heavy_bite: Default::default(),
            rest: false,
            new_passes: false,
            corner_to_leave: None,
        };
        let tp = generate(&K, &setup(), &op(s), &t, &geo).unwrap();
        let at = cut_points_at(&tp.moves, floor, 0.1);
        let mut most = 0.0f64;
        for (x, y) in (12..=96).flat_map(|i| (12..=56).map(move |j| (0.5 * f64::from(i) + 3.0, 0.5 * f64::from(j) + 3.0))) {
            let near = at.iter().map(|p| p.dist(v(x, y))).fold(f64::INFINITY, f64::min);
            let past = (near - (r - corner)).clamp(0.0, corner);
            most = most.max(corner - (corner * corner - past * past).sqrt());
        }
        most
    };
    for (ramp, corner) in [(Some(3f64.to_radians()), 5.0), (None, 5.0), (Some(3f64.to_radians()), 4.5)] {
        let most = highest(ramp, corner);
        assert!(most <= 0.06, "{most} mm stands, ramp {ramp:?}, corner {corner}");
    }
}

/// Taking off that peak the tool only ever steps inwards: a ramp ends anywhere on its ring, and from
/// the far side a line to the next ring would go straight across the peak at the full feed.
#[test]
fn a_ball_steps_inwards_to_its_peak_from_wherever_the_ramp_ends() {
    let geo = Geometry { regions: vec![region(rect(0.0, 0.0, 60.0, 40.0), vec![])], ..Default::default() };
    let t = Tool { kind: ToolKind::BallEndMill, corner_radius: 5.0, ..tool() };
    let (mut far, mut steps) = (0, 0);
    for helix_diameter in [None, Some(19.5)] {
        for ramp in [2.0f64, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0, 9.0] {
            let s = Strategy::Adaptive2d {
                faces: vec![],
                passes: Passes { ramp_angle: Some(ramp.to_radians()), helix_diameter, ..passes(0.0, -2.0, 2.0, 0.0) },
                optimal_load: 1.0,
                from_outside: false,
                heavy_bite: Default::default(),
                rest: false,
                new_passes: false,
                corner_to_leave: None,
            };
            let tp = generate(&K, &setup(), &op(s), &t, &geo).unwrap();
            let first = tp.moves.iter().position(|m| matches!(m.kind, MoveKind::Arc { .. })).unwrap();
            let MoveKind::Arc { center, .. } = tp.moves[first].kind else { unreachable!() };
            let c = v(center[0], center[1]);
            let from = |p: [f64; 3]| v(p[0], p[1]).dist(c);
            let ring = from(tp.moves[first].to);
            let down = tp.moves.iter().position(|m| m.to[2] <= -2.0 + 1e-9).unwrap();
            far += usize::from(tp.moves[down].to[0] < c.x - 0.5 * ring);
            for w in tp.moves[down..].windows(2) {
                let (a, b) = (w[0].to, w[1].to);
                if w[1].kind != MoveKind::Linear || from(b) > ring - 0.5 {
                    continue;
                }
                steps += 1;
                let near = (0..=100).map(|i| from([0, 1, 2].map(|k| a[k] + (b[k] - a[k]) * f64::from(i) / 100.0))).fold(f64::INFINITY, f64::min);
                assert!(near > from(b) - 1e-6, "ramp {ramp}, helix {helix_diameter:?}: {a:?} to {b:?} passes {near} from the middle");
            }
        }
    }
    assert!(far > 0 && steps > 16, "{far} ramps ended on the far side, {steps} steps in");
}

/// Another part body of the setup as one box prism, `a..b`.
fn other_part(name: &str, a: [f64; 3], b: [f64; 3]) -> solidcraft_cam_toolpath::probe::Obstacle {
    solidcraft_cam_toolpath::probe::Obstacle {
        kind: solidcraft_cam_toolpath::probe::ObstacleKind::Part,
        name: name.into(),
        regions: vec![region(rect(a[0], a[1], b[0], b[1]), vec![])],
        bottom: a[2],
        top: b[2],
    }
}

/// The nearest any move of `tp` (its lines and flat arcs, sampled) comes to the box `a..b` in
/// plan while the tip is below its top.
fn nearest_below(tp: &Toolpath, a: [f64; 3], b: [f64; 3]) -> f64 {
    let mut near = f64::INFINITY;
    for w in tp.moves.windows(2) {
        let (from, m) = (w[0].to, &w[1]);
        for i in 0..=40 {
            let t = f64::from(i) / 40.0;
            let mut p = [0, 1, 2].map(|k| from[k] + (m.to[k] - from[k]) * t);
            if let MoveKind::Arc { center, ccw, .. } = &m.kind {
                let (r, a0) = ((from[0] - center[0]).hypot(from[1] - center[1]), (from[1] - center[1]).atan2(from[0] - center[0]));
                let mut sweep = (m.to[1] - center[1]).atan2(m.to[0] - center[0]) - a0;
                match ccw {
                    true if sweep <= 1e-9 => sweep += TAU,
                    false if sweep >= -1e-9 => sweep -= TAU,
                    _ => {}
                }
                p = [center[0] + r * (a0 + sweep * t).cos(), center[1] + r * (a0 + sweep * t).sin(), p[2]];
            }
            if p[2] < b[2] - 0.02 {
                near = near.min(outside_box(p, a, b));
            }
        }
    }
    near
}

fn contour_outside(p: Passes) -> Strategy {
    Strategy::Contour2d {
        edges: vec![],
        passes: p,
        side: Side::Outside,
        stepovers: 1,
        finish_passes: 0,
        finish_stepover: 0.0,
        tabs: None,
        entry: None,
        open_chain: false,
        sides: vec![],
        spring_pass: false,
        full_passes: false,
        silhouette: None,
    }
}

#[test]
fn every_strategy_keeps_out_of_another_part_body_and_names_it_in_red() {
    // George's comparison part 3 (2026-12-22): a plate with two corner bodies beside it, in one
    // setup with nothing modelled to hold it, and the contour ran through them. Each strategy
    // here would cut through a second part body; it must keep its radius off it, cut the rest and
    // name the body once or more, in red, as a part and never as a fixture. A drill makes its hole all
    // the same.
    use solidcraft_cam_model::CutDirection;
    use solidcraft_cam_toolpath::bore::BoreHole;
    let plate = || region(rect(0.0, 0.0, 100.0, 50.0), vec![]);
    let line = || vec![vec![Seg2::Line { a: v(0.0, 25.0), b: v(100.0, 25.0) }]];
    let (corner, middle) = (([80.0, 40.0, -20.0], [115.0, 65.0, 0.0]), ([45.0, 20.0, -20.0], [55.0, 30.0, 0.0]));
    let hole = |x: f64| Hole { at: v(x, 25.0), top: 0.0, depth: 10.0, diameter: Some(10.0), open_depth: 0.0, standing: None };
    let bore = |x: f64| BoreHole {
        at: v(x, 25.0),
        diameter: 20.0,
        start_diameter: None,
        start_bottom: None,
        start_top: None,
        floor: false,
        full: true,
        cone: None,
        bottom: None,
        past_end: 0.0,
    };
    let regions = || Geometry { regions: vec![plate()], ..Default::default() };
    let p = passes(0.0, -5.0, 5.0, 4.0);
    let cases = [
        ("contour", contour_outside(p.clone()), regions(), corner),
        (
            "face",
            Strategy::Face { passes: passes(1.0, -1.0, 2.0, 6.0), ends: None, finish_depth: 0.0, direction: Default::default(), outline: Vec::new(), boundary: None },
            Geometry::default(),
            middle,
        ),
        ("pocket", Strategy::Pocket2d { faces: vec![], passes: p.clone(), rest: false }, regions(), middle),
        (
            "adaptive",
            Strategy::Adaptive2d {
                faces: vec![],
                passes: p.clone(),
                optimal_load: 2.0,
                from_outside: false,
                heavy_bite: Default::default(),
                rest: false,
                new_passes: false,
                corner_to_leave: None,
            },
            regions(),
            middle,
        ),
        ("slot", Strategy::Slot { edges: vec![], passes: p.clone() }, Geometry { paths: line(), ..Default::default() }, middle),
        (
            "trace",
            Strategy::Trace { curves: vec![], sketch_curves: vec![], passes: p.clone(), axial_offset: 0.0, chamfer: None },
            Geometry { paths: line(), ..Default::default() },
            middle,
        ),
        (
            "drill",
            Strategy::Drill {
                holes: vec![],
                cycle: DrillCycle::Drill { dwell_s: 0.0 },
                chamfer: None,
                tip_through: false,
                break_through: 0.0,
                through_only: false,
                to_stock_bottom: false,
                bottom_face: None,
                feed_height: None,
                top: None,
            },
            Geometry { holes: vec![hole(20.0), hole(50.0)], ..Default::default() },
            middle,
        ),
        (
            "bore",
            Strategy::Bore {
                holes: vec![],
                internal: true,
                passes: p.clone(),
                pitch: None,
                radial_passes: None,
                finishing_passes: 1,
                spring_pass: false,
                direction: CutDirection::Climb,
                break_through: None,
            },
            Geometry { bores: vec![bore(20.0), bore(50.0)], ..Default::default() },
            middle,
        ),
    ];
    let r = tool().diameter / 2.0;
    for (what, s, mut geo, (a, b)) in cases {
        let through = generate(&K, &setup(), &op(s.clone()), &tool(), &geo).unwrap();
        let cycles = |t: &Toolpath| t.moves.iter().filter(|m| matches!(m.kind, MoveKind::Cycle { .. })).count();
        match what {
            "drill" => assert_eq!(cycles(&through), 2),
            _ => assert!(nearest_below(&through, a, b) < r - 1.0, "{what}: the body is not in the way to begin with"),
        }
        geo.other_parts = vec![other_part("Corner", a, b)];
        let tp = generate(&K, &setup(), &op(s), &tool(), &geo).unwrap();
        let near = nearest_below(&tp, a, b);
        match what {
            "drill" => assert_eq!(cycles(&tp), 2),
            _ => assert!(near >= r - 0.02 && near.is_finite(), "{what}: {near} from the other body"),
        }
        let names = |k: &FindingKind| match k {
            FindingKind::PartBlocked { body, .. } => what != "drill" && body == "Corner",
            FindingKind::DrillsIntoPart { body, depth } => what == "drill" && body == "Corner" && (depth - 10.0).abs() < 0.1,
            _ => false,
        };
        let named: Vec<&Finding> = tp.findings.iter().filter(|f| names(&f.kind)).collect();
        assert!(!named.is_empty() && named.iter().all(|f| f.kind.holds_post()), "{what}: {:?}", tp.findings);
        assert!(!tp.findings.iter().any(|f| matches!(&f.kind, FindingKind::FixtureBlocked { .. })), "{what}: {:?}", tp.findings);
    }
}

#[test]
fn a_through_hole_is_drilled_down_to_another_part_body_it_rests_on() {
    // Two plates one on the other: the top one's through holes stop on the lower one.
    let geo = Geometry {
        holes: vec![Hole { at: v(50.0, 25.0), top: 0.0, depth: 10.0, diameter: Some(10.0), open_depth: drill::OPEN_ALL, standing: None }],
        other_parts: vec![other_part("Lower", [0.0, 0.0, -20.0], [100.0, 50.0, -10.0])],
        ..Default::default()
    };
    let drill = |break_through: f64| Strategy::Drill {
        holes: vec![],
        cycle: DrillCycle::Drill { dwell_s: 0.0 },
        chamfer: None,
        tip_through: false,
        break_through,
        through_only: false,
        to_stock_bottom: false,
        bottom_face: None,
        feed_height: None,
        top: None,
    };
    let run = |through: f64| generate(&K, &setup(), &op(drill(through)), &tool(), &geo).unwrap();
    let cycles = |t: &Toolpath| t.moves.iter().filter(|m| matches!(m.kind, MoveKind::Cycle { .. })).count();
    let rests = run(0.0);
    assert_eq!(cycles(&rests), 1, "{:?}", rests.findings);
    // Into it: drilled all the same, and how far it goes in is said.
    let into = run(1.0);
    assert_eq!(cycles(&into), 1, "{:?}", into.findings);
    let far = into.findings.iter().find_map(|f| match &f.kind {
        FindingKind::DrillsIntoPart { body, depth } if body == "Lower" => Some(*depth),
        _ => None,
    });
    assert!(far.is_some_and(|d| (d - 1.0).abs() < 0.1), "{:?}", into.findings);
}

/// With through and blind holes in one drilling, the point and the break through go past the through
/// ones only: no farther than each is open, and past nothing where even the point would meet the part.
/// A fixture close under a through hole is still said.
#[test]
fn a_drilling_goes_past_only_the_holes_open_below() {
    let hole = |x: f64, open_depth: f64| Hole { at: v(x, 25.0), top: 0.0, depth: 10.0, diameter: Some(10.0), open_depth, standing: None };
    let holes = vec![hole(10.0, drill::OPEN_ALL), hole(30.0, 0.0), hole(50.0, 3.5), hole(70.0, 2.0)];
    let mill = Tool { kind: ToolKind::Drill, tip_angle: Some(118f64.to_radians()), ..tool() };
    let point = mill.diameter / 2.0 / 59f64.to_radians().tan();
    assert!(point > 2.0 && point < 3.5 && point + 1.27 > 3.5, "{point}");
    let run = |tip_through: bool, through_only: bool, others: Vec<_>| {
        let drill = Strategy::Drill {
            holes: vec![],
            cycle: DrillCycle::Drill { dwell_s: 0.0 },
            chamfer: None,
            tip_through,
            break_through: 1.27,
            through_only,
            to_stock_bottom: false,
            bottom_face: None,
            feed_height: None,
            top: None,
        };
        let geo = Geometry { holes: holes.clone(), other_parts: others, ..Default::default() };
        let mut su = setup();
        su.stock = Stock::Box { min: [0.0, 0.0, -30.0], max: [100.0, 50.0, 0.0], tenon: None };
        let tp = generate(&K, &su, &op(drill), &mill, &geo).unwrap();
        let mut deep: Vec<(f64, f64)> =
            tp.moves.iter().filter_map(|m| if let MoveKind::Cycle { depth, .. } = m.kind { Some((m.to[0], depth - 10.0)) } else { None }).collect();
        deep.sort_by(|a, b| a.0.total_cmp(&b.0));
        (deep.into_iter().map(|(_, d)| d).collect::<Vec<_>>(), tp.findings)
    };
    let is = |got: &[f64], want: [f64; 4]| {
        assert!(got.len() == 4 && got.iter().zip(want).all(|(g, w)| (g - w).abs() < 1e-9), "{got:?}, not {want:?}");
    };
    let is_past = |f: &&Finding| matches!(&f.kind, FindingKind::Note { text, .. } if text.contains("past the floor") || text.contains("deeper than the hole"));
    let past = |found: &[Finding]| found.iter().filter(is_past).count();
    let (deep, found) = run(true, true, Vec::new());
    is(&deep, [point + 1.27, 0.0, 3.5, 0.0]);
    assert_eq!(past(&found), 0, "{found:?}");
    let (deep, _) = run(false, true, Vec::new());
    is(&deep, [1.27, 0.0, 1.27, 0.0]);
    // As older files go: past every one of them.
    let (deep, found) = run(true, false, Vec::new());
    is(&deep, [point + 1.27; 4]);
    assert_eq!(past(&found), 3, "{found:?}");
    let (_, found) = run(true, true, vec![other_part("Lower", [0.0, 0.0, -30.0], [20.0, 50.0, -12.0])]);
    assert!(found.iter().any(|f| matches!(&f.kind, FindingKind::DrillsIntoPart { body, .. } if body == "Lower")), "{found:?}");
}

#[test]
fn a_tool_far_too_big_for_its_hole_is_said_and_not_the_part_it_meets() {
    let at = |x: f64| Hole { at: v(x, 25.0), top: 0.0, depth: 10.0, diameter: Some(8.0), open_depth: drill::OPEN_ALL, standing: None };
    // A rib standing 8 mm past the second hole.
    let geo = Geometry {
        holes: vec![at(20.0), at(80.0)],
        other_parts: vec![other_part("Rib", [92.0, 0.0, -20.0], [100.0, 50.0, 15.0])],
        ..Default::default()
    };
    let run = |tool: Tool, cycle: DrillCycle, chamfer: Option<HoleChamfer>| {
        let drill = Strategy::Drill {
            holes: vec![],
            cycle,
            chamfer,
            tip_through: false,
            break_through: 0.0,
            through_only: false,
            to_stock_bottom: false,
            bottom_face: None,
            feed_height: None,
            top: None,
        };
        generate(&K, &setup(), &op(drill), &tool, &geo).unwrap()
    };
    let plain = DrillCycle::Drill { dwell_s: 0.0 };
    let cycles = |t: &Toolpath| t.moves.iter().filter(|m| matches!(m.kind, MoveKind::Cycle { .. })).count();
    let of = |kind: ToolKind, d: f64| Tool { kind, diameter: d, shaft_diameter: d, tip_angle: Some(PI / 2.0), ..tool() };
    let wide = |t: &Toolpath| -> Vec<(bool, bool)> {
        t.findings.iter().filter_map(|f| if let FindingKind::WiderThanHole { drill, cut, .. } = f.kind { Some((drill, cut)) } else { None }).collect()
    };
    let part = |t: &Toolpath| t.findings.iter().any(|f| matches!(f.kind, FindingKind::PartBlocked { .. } | FindingKind::DrillsIntoPart { .. }));
    // The face mill meets the rib over the second hole: that hole is left out, for the tool's size.
    let mill = run(of(ToolKind::FaceMill, 40.0), plain, None);
    assert_eq!((cycles(&mill), wide(&mill), part(&mill)), (1, vec![(false, true), (false, false)], false), "{:?}", mill.findings);
    // The drill that fits, and one opening the hole up a little, make both holes and say nothing.
    for d in [8.0, 9.5] {
        let fits = run(of(ToolKind::Drill, d), plain, None);
        assert_eq!((cycles(&fits), fits.findings.as_slice()), (2, &[][..]), "{d}");
    }
    assert_eq!(wide(&run(of(ToolKind::Drill, 20.0), plain, None)), vec![(true, true); 2]);
    // A body under the hole is met by a tool of the hole's own size too: both are said.
    let under =
        Geometry { holes: vec![at(20.0)], other_parts: vec![other_part("Base", [0.0, 0.0, -20.0], [100.0, 50.0, -7.0])], ..Default::default() };
    let drill = Strategy::Drill {
        holes: vec![],
        cycle: plain,
        chamfer: None,
        tip_through: false,
        break_through: 0.0,
        through_only: false,
        to_stock_bottom: false,
        bottom_face: None,
        feed_height: None,
        top: None,
    };
    let deep = generate(&K, &setup(), &op(drill), &of(ToolKind::FlatEndMill, 8.03), &under).unwrap();
    let into =
        deep.findings.iter().any(|f| matches!(&f.kind, FindingKind::DrillsIntoPart { body, depth } if body == "Base" && (depth - 3.0).abs() < 0.1));
    assert_eq!((cycles(&deep), wide(&deep), into), (1, vec![(false, true)], true), "{:?}", deep.findings);
    // What belongs in a smaller hole: a tap, a spot drill, a chamfer.
    assert!(wide(&run(of(ToolKind::Tap, 10.0), DrillCycle::Tap { rigid: true }, None)).is_empty());
    assert!(wide(&run(of(ToolKind::SpotDrill, 12.0), plain, None)).is_empty());
    assert!(wide(&run(of(ToolKind::ChamferMill, 12.0), plain, Some(HoleChamfer::Width { width: 0.5 }))).is_empty());
}

/// A kernel that refuses every boolean.
fn no_booleans() -> Refusing {
    Refusing { asked: 0.into(), place: usize::MAX.into(), after: 0, of: usize::MAX }
}

#[test]
fn bodies_whose_outlines_the_kernel_cannot_join_are_kept_off_all_the_same() {
    // George's bar (2026-12-23): six touching bodies in one setup, whose slabs the kernel would not
    // join, lost him the whole contour. Here a corner body stands as overlapping pieces and the
    // kernel joins none of them: the contour is cut, and keeps off every piece.
    let (a, b) = ([80.0, 40.0, -20.0], [115.0, 65.0, 0.0]);
    let mut corner = other_part("Corner", a, b);
    corner.regions = vec![region(rect(80.0, 40.0, 100.0, 65.0), vec![]), region(rect(95.0, 40.0, 115.0, 65.0), vec![])];
    let lower = Obstacle { regions: vec![region(rect(80.0, 45.0, 115.0, 60.0), vec![])], bottom: -30.0, top: -2.0, ..corner.clone() };
    let geo = Geometry {
        regions: vec![region(rect(0.0, 0.0, 100.0, 50.0), vec![])],
        other_parts: vec![corner, lower],
        ..Default::default()
    };
    let r = tool().diameter / 2.0;
    let tp = generate(&no_booleans(), &setup(), &op(contour_outside(passes(0.0, -5.0, 5.0, 4.0))), &tool(), &geo).unwrap();
    let near = nearest_below(&tp, a, b);
    assert!((r - 0.02..r + 0.5).contains(&near), "{near} from the corner body");
    let far = tp.moves.iter().filter(|m| m.kind != MoveKind::Rapid && m.to[2] < -4.9 && m.to[0] < 0.0).count();
    assert!(far > 0, "the far side is cut");
    assert!(tp.findings.iter().any(|f| matches!(&f.kind, FindingKind::PartBlocked { body, .. } if body == "Corner")), "{:?}", tp.findings);
    assert!(!tp.findings.iter().any(|f| matches!(&f.kind, FindingKind::PartNotKept { .. })), "{:?}", tp.findings);
}

#[test]
fn a_body_whose_outline_cannot_be_grown_is_named_in_red_and_the_contour_is_cut() {
    let with = |outline: &[(f64, f64)]| {
        let other = Obstacle { regions: vec![region(poly(outline), vec![])], ..other_part("Tie", [80.0, 40.0, -20.0], [115.0, 65.0, 0.0]) };
        let geo = Geometry { regions: vec![region(rect(0.0, 0.0, 100.0, 50.0), vec![])], other_parts: vec![other], ..Default::default() };
        generate(&no_booleans(), &setup(), &op(contour_outside(passes(0.0, -5.0, 5.0, 4.0))), &tool(), &geo).unwrap()
    };
    // One that crosses itself, of more sides than are looked through: nothing says where the tool must not go.
    let tie = [(80.0, 40.0), (115.0, 65.0), (115.0, 40.0), (80.0, 65.0)];
    let short = |i: usize| {
        let (a, b, t) = (tie[i / 260], tie[(i / 260 + 1) % 4], (i % 260) as f64 / 260.0);
        (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t)
    };
    let tp = with(&(0..1040).map(short).collect::<Vec<_>>());
    assert!(tp.moves.iter().any(|m| m.kind != MoveKind::Rapid && m.to[2] < -4.9), "nothing cut");
    let named: Vec<&Finding> = tp.findings.iter().filter(|f| matches!(&f.kind, FindingKind::PartNotKept { body, .. } if body == "Tie")).collect();
    assert!(named.len() == 1 && named[0].kind.holds_post(), "{:?}", tp.findings);
    // With its four sides it is kept off all the same, both its halves.
    let tp = with(&tie);
    assert!(!tp.findings.iter().any(|f| matches!(&f.kind, FindingKind::PartNotKept { .. })), "{:?}", tp.findings);
    let r = tool().diameter / 2.0;
    let sides = [((80.0, 40.0), (115.0, 65.0)), ((115.0, 65.0), (115.0, 40.0)), ((115.0, 40.0), (80.0, 65.0)), ((80.0, 65.0), (80.0, 40.0))]
        .map(|(a, b)| Seg2::Line { a: v(a.0, a.1), b: v(b.0, b.1) });
    let deep: Vec<Vec2> = tp.moves.iter().filter(|m| m.to[2] < -4.9).map(|m| v(m.to[0], m.to[1])).collect();
    let near = |p: &Vec2| sides.iter().map(|s| (s.point_at(s.closest_param(*p)) - *p).len()).fold(f64::MAX, f64::min);
    assert!(!deep.is_empty() && deep.iter().all(|p| near(p) > r - 0.02), "{:?}", deep.iter().map(near).fold(f64::MAX, f64::min));
}

#[test]
fn an_outline_shaped_like_a_figure_eight_is_kept_off_in_the_middle_of_both_its_halves() {
    // Gone round one way and then the other, the halves' areas come to nothing. The big ones have room for
    // the whole tool in the middle.
    for size in [1.0, 3.0] {
        let (x0, x1, y0, y1) = (80.0, 80.0 + 35.0 * size, 25.0 - 12.5 * size, 25.0 + 12.5 * size);
        let tie = [(x0, y0), (x1, y1), (x1, y0), (x0, y1)];
        let other = Obstacle { regions: vec![region(poly(&tie), vec![])], ..other_part("Tie", [x0, y0, -20.0], [x1, y1, 0.0]) };
        let geo = Geometry { regions: vec![region(rect(0.0, 0.0, 88.0, 50.0), vec![])], other_parts: vec![other], ..Default::default() };
        let o = op(contour_outside(passes(0.0, -5.0, 5.0, 4.0)));
        for tp in [generate(&K, &setup(), &o, &tool(), &geo), generate(&no_booleans(), &setup(), &o, &tool(), &geo)] {
            let tp = tp.unwrap();
            assert!(!tp.findings.iter().any(|f| matches!(&f.kind, FindingKind::PartNotKept { .. })), "{size}: {:?}", tp.findings);
            let (half, middle, r) = (17.5 * size, x0 + 17.5 * size, tool().diameter / 2.0);
            let inside = |p: Vec2| p.x > x0 && p.x < x1 && (p.y - 25.0).abs() < 12.5 * size * (p.x - middle).abs() / half;
            let sides = [((x0, y0), (x1, y1)), ((x1, y1), (x1, y0)), ((x1, y0), (x0, y1)), ((x0, y1), (x0, y0))]
                .map(|(a, b)| Seg2::Line { a: v(a.0, a.1), b: v(b.0, b.1) });
            let deep: Vec<Vec2> = tp.moves.iter().filter(|m| m.to[2] < -4.9).map(|m| v(m.to[0], m.to[1])).collect();
            assert!(!deep.is_empty(), "{size}: nothing cut");
            for p in deep {
                let near = sides.iter().map(|s| (s.point_at(s.closest_param(p)) - p).len()).fold(f64::MAX, f64::min);
                assert!(!inside(p) && near > r - 0.02, "{size}: {p:?} is {near} from the sides");
            }
        }
    }
}

#[test]
fn a_bored_wall_loop_is_cut_with_another_part_body_behind_the_wall() {
    // Verify Vera (2026-12-22): a pocket's walls cut with Bore were left out whole when another
    // body stood within a tool radius behind a wall. 1 mm behind it, the loop is cut; one standing
    // 1 mm into where the tool goes leaves it out, named.
    let walls = region(rect(0.0, 0.0, 40.0, 30.0), vec![]);
    let bore = Strategy::Bore {
        holes: vec![],
        internal: true,
        passes: passes(0.0, -5.0, 5.0, 4.0),
        pitch: Some(2.0),
        radial_passes: None,
        finishing_passes: 1,
        spring_pass: false,
        direction: solidcraft_cam_model::CutDirection::Climb,
        break_through: None,
    };
    let make = |x: f64| {
        let geo = Geometry {
            wall_loops: vec![walls.clone()],
            other_parts: vec![other_part("Next", [x, 0.0, -20.0], [x + 30.0, 30.0, 0.0])],
            ..Default::default()
        };
        generate(&K, &setup(), &op(bore.clone()), &tool(), &geo).unwrap()
    };
    let cuts = |t: &Toolpath| t.moves.iter().any(|m| m.kind != MoveKind::Rapid && m.to[2] < -4.9);
    let blocked = |t: &Toolpath| t.findings.iter().any(|f| matches!(&f.kind, FindingKind::PartBlocked { body, .. } if body == "Next"));
    let behind = make(41.0);
    assert!(cuts(&behind) && !blocked(&behind), "{:?}", behind.findings);
    let inside = make(39.0);
    assert!(!cuts(&inside) && blocked(&inside), "{:?}", inside.findings);
}

#[test]
fn a_part_body_beside_or_under_the_cut_is_touched_not_kept_off() {
    // The plate's contour, 5 deep, with a body flush against its right side whose front face
    // carries on the plate's own: the front is still cut to the plate's end. The fixture avoid
    // distance is not used: that body would lose the cut .1" short of it.
    let r = tool().diameter / 2.0;
    let flush = ([100.0, 0.0, -20.0], [140.0, 50.0, 0.0]);
    let geo = Geometry { regions: vec![region(rect(0.0, 0.0, 100.0, 50.0), vec![])], ..Default::default() };
    let with = |parts| Geometry { other_parts: parts, ..geo.clone() };
    let s = contour_outside(passes(0.0, -5.0, 5.0, 4.0));
    let make = |g: &Geometry| generate(&K, &setup(), &op(s.clone()), &tool(), g).unwrap();
    let tp = make(&with(vec![other_part("Flush", flush.0, flush.1)]));
    assert!(tp.moves.iter().any(|m| m.to[2] < -4.0 && m.to[0] >= 100.0 - 1e-6 && (m.to[1] + r).abs() < 1e-6), "the front is cut to its end");
    assert!(nearest_below(&tp, flush.0, flush.1) >= r - 0.02);
    // A body whose top is the contour's floor, and one 6 mm off (more than the tool's radius,
    // less than radius and avoid distance): the same toolpath as with neither.
    let under = other_part("Under", [-20.0, -20.0, -40.0], [120.0, 70.0, -5.0]);
    let beside = other_part("Beside", [0.0, -30.0, -20.0], [100.0, -10.5, 0.0]);
    let (plain, near) = (make(&geo), make(&with(vec![under, beside])));
    assert!(near.findings.is_empty(), "{:?}", near.findings);
    let cuts = |t: &Toolpath| t.moves.iter().filter(|m| m.kind != MoveKind::Rapid).map(|m| m.to).collect::<Vec<_>>();
    assert_eq!(cuts(&plain), cuts(&near));
}

#[test]
fn a_floor_left_uncut_is_seen_whole_or_in_part_and_a_cut_one_is_not() {
    // A 60 x 40 pocket with a round boss in it, 5 deep in two levels: cut whole it says nothing;
    // without the last level, all of it is left; without the last level's cuts on one side, that
    // part is. A pocket as wide as the tool and a hair, whose corners it can't fill, is cut.
    let r = tool().diameter / 2.0;
    let floor = region(rect(0.0, 0.0, 60.0, 40.0), vec![circle(Vec2::new(30.0, 20.0), 6.0)]);
    let seen = |f: &Region2, moves: &[Move]| uncut(&K, f, moves, r, -5.0);
    let pocket = |f: &Region2| {
        let geo = Geometry { regions: vec![f.clone()], ..Default::default() };
        generate(&K, &setup(), &op(Strategy::Pocket2d { faces: vec![], passes: passes(0.0, -5.0, 2.5, 4.0), rest: false }), &tool(), &geo)
            .unwrap()
            .moves
    };
    let whole = pocket(&floor);
    assert_eq!(seen(&floor, &whole), None);
    let raised = |keep: &dyn Fn(&Move) -> bool| -> Vec<Move> {
        whole
            .iter()
            .cloned()
            .map(|mut m| {
                if m.to[2] < -4.0 && !keep(&m) {
                    m.to[2] = -2.5;
                }
                m
            })
            .collect()
    };
    assert!(seen(&floor, &raised(&|_| false)).is_some_and(|u| u.most));
    let part = seen(&floor, &raised(&|m| m.to[0] < 45.0)).expect("the right end is left");
    assert!(!part.most && part.at.x > 40.0, "{part:?}");
    // A small patch on a big floor is seen too (Verify Vera, 2026-12-23): 762 x 508 (30 x 20 in)
    // cut in rows but for one 50 x 50 patch, well under 1% of it.
    let big = region(rect(0.0, 0.0, 762.0, 508.0), vec![]);
    let row = |x: f64, y: f64, rapid: bool| Move {
        to: [x, y, if rapid { 5.0 } else { -5.0 }],
        kind: if rapid { MoveKind::Rapid } else { MoveKind::Linear },
        feed: 1000.0,
        ..whole[0].clone()
    };
    let rows = |patch: bool| -> Vec<Move> {
        let ys = (0..=125).map(|k| 4.0 + 4.0 * f64::from(k));
        ys.flat_map(|y| {
            match patch && (300.0..350.0).contains(&y) {
                true => vec![(0.0, false), (400.0, false), (400.0, true), (450.0, true), (450.0, false), (762.0, false), (762.0, true), (0.0, true)],
                false => vec![(0.0, false), (762.0, false), (762.0, true), (0.0, true)],
            }
            .into_iter()
            .map(move |(x, rapid)| row(x, y, rapid))
        })
        .collect()
    };
    assert_eq!(seen(&big, &rows(false)), None);
    let patch = seen(&big, &rows(true)).expect("the patch is left");
    assert!(!patch.most && (400.0..450.0).contains(&patch.at.x) && (290.0..360.0).contains(&patch.at.y), "{patch:?}");
    let tight = region(rect(0.0, 0.0, 2.0 * r + 0.1, 2.0 * r + 0.1), vec![]);
    assert_eq!(seen(&tight, &pocket(&tight)), None);
}

/// A 100 x 50 part, 5 mm over `floor` where `walls` stand, in its stock (3 mm round it).
fn open_floor(floor: Region2, walls: Vec<Region2>) -> (Setup, Geometry) {
    use solidcraft_cam_toolpath::probe::{Obstacle, ObstacleKind};
    let mut setup = setup();
    setup.stock = Stock::Box { min: [-3.0, -3.0, -20.0], max: [103.0, 53.0, 0.0], tenon: None };
    let part = |regions, bottom, top| Obstacle { kind: ObstacleKind::Part, name: "Part".into(), regions, bottom, top };
    let whole = region(rect(0.0, 0.0, 100.0, 50.0), vec![]);
    let obstacles = vec![part(vec![whole], -20.0, -5.0), part(walls, -5.0, 0.0)];
    (setup, Geometry { regions: vec![floor], floors: vec![solidcraft_cam_toolpath::FloorSides::Open], obstacles, ..Default::default() })
}

/// A step's floor on a part from another CAD, whose faces, sections and box each have the corners a
/// hair off (by up to .0004 mm), is run off its three open sides like the same step drawn exactly.
#[test]
fn a_step_floor_with_loose_corners_is_run_off_its_open_sides() {
    let r = tool().diameter / 2.0;
    let mut n = 3_u32;
    for (by, times) in [(0.0, 1), (2e-6, 8), (1e-5, 8), (1e-4, 8), (4e-4, 8)] {
        for time in 0..times {
            let mut near = |x: f64| {
                n = n.wrapping_mul(1_103_515_245).wrapping_add(12345);
                x + by * (f64::from((n >> 16) & 1023) / 511.5 - 1.0)
            };
            let mut loose = |x0: f64, y0: f64, x1: f64, y1: f64| {
                let at = [(x0, y0), (x1, y0), (x1, y1), (x0, y1)].map(|(x, y)| v(near(x), near(y)));
                region(Loop2::polygon(&at), vec![])
            };
            let (mut setup, mut geo) = open_floor(loose(0.0, 0.0, 100.0, 30.0), vec![loose(0.0, 30.0, 100.0, 50.0), loose(0.0, 30.0, 100.0, 50.0)]);
            geo.obstacles[0].regions = vec![loose(0.0, 0.0, 100.0, 50.0), loose(0.0, 0.0, 100.0, 50.0)];
            setup.stock = Stock::Box { min: [near(-3.0), near(-3.0), -20.0], max: [near(103.0), near(53.0), 0.0], tenon: None };
            let s = Strategy::Pocket2d { faces: vec![], passes: passes(0.0, -5.0, 5.0, 4.0), rest: false };
            let tp = generate(&K, &setup, &op(s), &tool(), &geo).unwrap();
            let deep: Vec<[f64; 3]> = tp.moves.iter().filter(|m| (m.to[2] + 5.0).abs() < 1e-9).map(|m| m.to).collect();
            let most = |k: usize| deep.iter().fold((f64::MAX, f64::MIN), |(a, b), p| (a.min(p[k]), b.max(p[k])));
            let ((x0, x1), (y0, y1)) = (most(0), most(1));
            assert!(x0 < 0.0 && x1 > 100.0 && y0 < 0.0, "{by} {time}: {x0} {x1} {y0} {:?}", tp.findings);
            assert!((y1 - (30.0 - r)).abs() < 0.01, "{by} {time}: along the wall {y1}");
            assert!(tp.findings.is_empty(), "{by} {time}: {:?}", tp.findings);
        }
    }
}

/// The same step with a lower floor in front of it, drawn square and turned: the corners off its open
/// sides are cleared too, however loose the outlines are. A turned one the kernel can't work out is
/// cut as if it had walls, and says so.
#[test]
fn a_loose_step_over_a_lower_floor_is_cleared_past_its_outside_corners() {
    let mut n = 3_u32;
    let mut walled = 0;
    for (by, times) in [(0.0, 1), (1e-5, 8), (1e-4, 8), (4e-4, 12)] {
        for (time, turn) in (0..times).flat_map(|t| [(t, 0.0_f64), (t, 30.0)]) {
            let (sin, cos) = (turn.to_radians().det_sin(), turn.to_radians().det_cos());
            let turned = |x: f64, y: f64| [x * cos - y * sin, x * sin + y * cos];
            let mut near = |x: f64| {
                n = n.wrapping_mul(1_103_515_245).wrapping_add(12345);
                x + by * (f64::from((n >> 16) & 1023) / 511.5 - 1.0)
            };
            let mut loose = |x0: f64, y0: f64, x1: f64, y1: f64| {
                let at = [(x0, y0), (x1, y0), (x1, y1), (x0, y1)].map(|(x, y)| turned(x, y)).map(|[x, y]| v(near(x), near(y)));
                region(Loop2::polygon(&at), vec![])
            };
            let (mut setup, mut geo) = open_floor(loose(0.0, 0.0, 100.0, 30.0), vec![loose(0.0, 30.0, 100.0, 50.0)]);
            geo.obstacles[0].regions = vec![loose(0.0, 0.0, 100.0, 50.0), loose(0.0, -20.0, 100.0, 50.0)];
            let corners = [(-3.0, -23.0), (103.0, -23.0), (103.0, 53.0), (-3.0, 53.0)].map(|(x, y)| turned(x, y));
            let most = |k: usize| corners.iter().fold((f64::MAX, f64::MIN), |(a, b), p| (a.min(p[k]), b.max(p[k])));
            let ((x0, x1), (y0, y1)) = (most(0), most(1));
            setup.stock = Stock::Box { min: [near(x0), near(y0), -20.0], max: [near(x1), near(y1), 0.0], tenon: None };
            let s = Strategy::Pocket2d { faces: vec![], passes: passes(0.0, -5.0, 5.0, 4.0), rest: false };
            let tp = generate(&K, &setup, &op(s), &tool(), &geo).unwrap();
            // How near the tool's center comes, at the floor, to a place just off each outside corner.
            let nearest = |[x, y]: [f64; 2]| {
                let cuts = tp.moves.windows(2).filter(|w| w.iter().all(|m| (m.to[2] + 5.0).abs() < 1e-9));
                cuts.map(|w| Seg2::Line { a: v(w[0].to[0], w[0].to[1]), b: v(w[1].to[0], w[1].to[1]) })
                    .filter(|s| s.length() > 1e-9)
                    .map(|s| (s.point_at(s.closest_param(v(x, y))) - v(x, y)).len())
                    .fold(f64::MAX, f64::min)
            };
            let said = |f: &Finding| matches!(&f.kind, FindingKind::Note { text, .. } if text.contains("so they are cut as walls"));
            if turn > 0.0 && tp.findings.iter().any(said) {
                walled += 1;
                continue;
            }
            for (x, y) in [(-2.5, -2.5), (102.5, -2.5)] {
                let off = nearest(turned(x, y));
                assert!(off < tool().diameter / 2.0, "{by} {time} turned {turn}: {off} off the corner at {x} {y}: {:?}", tp.findings);
            }
        }
    }
    assert!(walled <= 3, "{walled}");
}

/// A floor whose bottom is set .25 below it on purpose is still cleared off its open ends:
/// the metal under it is what is cut, not a wall. What stands beside it is kept,
/// also a shelf lower than the floor and higher than the cut.
#[test]
fn a_floor_cut_into_on_purpose_is_cleared_off_its_open_ends_but_not_into_a_shelf() {
    use solidcraft_cam_toolpath::FloorSides;
    let r = tool().diameter / 2.0;
    // A slot X 30 to 60 right across, or up to Y 40 with a shelf from there .1 below the floor.
    let run = |to: f64| {
        let slot = region(rect(30.0, 0.0, 60.0, to), vec![]);
        let sides = vec![region(rect(0.0, 0.0, 30.0, 50.0), vec![]), region(rect(60.0, 0.0, 100.0, 50.0), vec![])];
        let (setup, mut geo) = open_floor(slot, sides);
        geo.floors = vec![FloorSides::CutInto];
        if to < 50.0 {
            // The part up to -5 is the floor and all but the shelf; the shelf's own slab ends at -5.1.
            let (low, mut up) = (geo.obstacles[0].clone(), geo.obstacles[0].clone());
            let u = Loop2::polygon(
                &[(0.0, 0.0), (100.0, 0.0), (100.0, 50.0), (60.0, 50.0), (60.0, to), (30.0, to), (30.0, 50.0), (0.0, 50.0)]
                    .map(|(x, y)| Vec2::new(x, y)),
            );
            (up.regions, up.bottom) = (vec![region(u, vec![])], -5.1);
            geo.obstacles[0].top = -5.1;
            assert_eq!(low.top, up.top);
            geo.obstacles.push(up);
        }
        let s = Strategy::Pocket2d { faces: vec![], passes: passes(0.0, -5.25, 5.25, 4.0), rest: false };
        let tp = generate(&K, &setup, &op(s), &tool(), &geo).unwrap();
        let deep: Vec<[f64; 3]> = tp.moves.iter().filter(|m| (m.to[2] + 5.25).abs() < 1e-9).map(|m| m.to).collect();
        assert!(!deep.is_empty(), "{:?}", tp.findings);
        assert!(deep.iter().filter(|p| p[1] > 0.0 && p[1] < 50.0).all(|p| p[0] > 30.0 + r - 0.01 && p[0] < 60.0 - r + 0.01), "off the walls");
        deep.iter().fold((f64::MAX, f64::MIN), |(a, b), p| (a.min(p[1]), b.max(p[1])))
    };
    let (y0, y1) = run(50.0);
    assert!(y0 < 0.0 && y1 > 50.0, "{y0} {y1}");
    let (y0, y1) = run(40.0);
    assert!(y0 < 0.0 && y1 < 40.0 - r + 0.01, "{y0} {y1}");
}

/// The same where the open ends are round: the part, read a hair larger than it is, stands past the
/// pick's own arcs in a thin strip, which is no wall. A real step
/// there still is one.
#[test]
fn a_floor_cut_into_on_purpose_is_cleared_off_round_open_ends() {
    use solidcraft_cam_toolpath::FloorSides;
    let r = tool().diameter / 2.0;
    // A slot X 35 to 65 through a round part of radius 25, read `past` larger than it is.
    let (c, big, half) = (Vec2::new(50.0, 25.0), 25.0_f64, 15.0_f64);
    let run = |past: f64| {
        let (y, angle) = ((big * big - half * half).sqrt(), (half / big).det_asin());
        let up = std::f64::consts::FRAC_PI_2;
        let slot = Loop2 {
            segs: vec![
                Seg2::Arc { center: c, radius: big, start: -up - angle, sweep: 2.0 * angle },
                Seg2::Line { a: Vec2::new(c.x + half, c.y - y), b: Vec2::new(c.x + half, c.y + y) },
                Seg2::Arc { center: c, radius: big, start: up - angle, sweep: 2.0 * angle },
                Seg2::Line { a: Vec2::new(c.x - half, c.y + y), b: Vec2::new(c.x - half, c.y - y) },
            ],
        };
        // Beside the slot, up to the top: what the slot leaves of the part.
        let (beyond, turn) = (big + past, (half / (big + past)).det_asin());
        let h = (beyond * beyond - half * half).sqrt();
        let beside = |side: f64| {
            let start = if side > 0.0 { turn - up } else { up + turn };
            let sweep = std::f64::consts::PI - 2.0 * turn;
            let x = c.x + side * half;
            let flat = Seg2::Line { a: Vec2::new(x, c.y + side * h), b: Vec2::new(x, c.y - side * h) };
            region(Loop2 { segs: vec![Seg2::Arc { center: c, radius: beyond, start, sweep }, flat] }, vec![])
        };
        let (mut setup, mut geo) = open_floor(region(slot, vec![]), vec![beside(1.0), beside(-1.0)]);
        setup.stock = Stock::Box { min: [23.0, -3.0, -20.0], max: [77.0, 53.0, 0.0], tenon: None };
        geo.obstacles[0].regions = vec![region(circle(c, beyond), vec![])];
        geo.floors = vec![FloorSides::CutInto];
        let s = Strategy::Pocket2d { faces: vec![], passes: passes(0.0, -5.25, 5.25, 4.0), rest: false };
        let tp = generate(&K, &setup, &op(s), &tool(), &geo).unwrap();
        let deep: Vec<[f64; 3]> = tp.moves.iter().filter(|m| (m.to[2] + 5.25).abs() < 1e-9).map(|m| m.to).collect();
        assert!(!deep.is_empty(), "{:?}", tp.findings);
        // Every place of the tool stays off the slot's walls, their ends too.
        let off = |p: &[f64; 3]| {
            let out = ((p[1] - c.y).abs() - y).max(0.0);
            (half - (p[0] - c.x).abs()).det_hypot(out)
        };
        let least = deep.iter().map(off).fold(f64::MAX, f64::min);
        assert!(least > r - 0.01, "read {past} larger: {least} off the walls");
        deep.iter().fold((f64::MAX, f64::MIN), |(a, b), p| (a.min(p[1]), b.max(p[1])))
    };
    for past in [0.0, 0.002, 0.03] {
        let (y0, y1) = run(past);
        assert!(y0 < 0.0 && y1 > 50.0, "read {past} larger: {y0} {y1}");
    }
    let (y0, y1) = run(1.0);
    assert!(y0 > 0.0 && y1 < 50.0, "a real step: {y0} {y1}");
}

/// Open all the way round, a hub standing in the middle (a turned flange's floor): the outside is
/// one whole circle, and its thin ring is no wall either.
#[test]
fn a_floor_cut_into_on_purpose_is_cleared_off_all_round_a_hub() {
    use solidcraft_cam_toolpath::FloorSides;
    let r = tool().diameter / 2.0;
    let (c, big, hub) = (Vec2::new(50.0, 25.0), 25.0_f64, 8.0_f64);
    let run = |past: f64| {
        let step = if past > 0.5 { vec![region(circle(c, big + past), vec![circle(c, big)])] } else { vec![] };
        let walls = [vec![region(circle(c, hub), vec![])], step].concat();
        let (mut setup, mut geo) = open_floor(region(circle(c, big), vec![circle(c, hub)]), walls);
        setup.stock = Stock::Box { min: [23.0, -3.0, -20.0], max: [77.0, 53.0, 0.0], tenon: None };
        geo.obstacles[0].regions = vec![region(circle(c, big + past), vec![])];
        geo.floors = vec![FloorSides::CutInto];
        let s = Strategy::Pocket2d { faces: vec![], passes: passes(0.0, -5.25, 5.25, 4.0), rest: false };
        let tp = generate(&K, &setup, &op(s), &tool(), &geo).unwrap();
        let deep: Vec<Vec2> = tp.moves.iter().filter(|m| (m.to[2] + 5.25).abs() < 1e-9).map(|m| Vec2::new(m.to[0], m.to[1])).collect();
        assert!(!deep.is_empty(), "{:?}", tp.findings);
        let near = deep.iter().map(|p| p.dist(c)).fold(f64::MAX, f64::min);
        assert!(near > hub + r - 0.01, "read {past} larger: {near} from the hub's middle");
        // The farthest out the tool gets in each eighth of the way round.
        let mut out = [0.0_f64; 8];
        for p in &deep {
            let eighth = ((p.y - c.y).det_atan2(p.x - c.x) / std::f64::consts::FRAC_PI_4 + 8.0) as usize % 8;
            out[eighth] = out[eighth].max(p.dist(c));
        }
        out
    };
    for past in [0.0, 0.002, 0.03] {
        let out = run(past);
        assert!(out.iter().all(|&d| d > big), "read {past} larger: {out:?}");
    }
    let out = run(1.0);
    assert!(out.iter().all(|&d| d < big - r + 0.01), "a real step: {out:?}");
}

#[test]
fn a_floor_with_open_sides_is_cleared_off_them_and_never_into_the_part() {
    // George's SurfCAM bar (2026-12-22). Three floors 5 mm down: a slot right across the part, a
    // ledge narrower than the tool along one wall (2D Pocket said the tool doesn't fit), and a
    // corner floor against an L of walls, the part's own corner rounded. Pocket and Adaptive cut
    // each whole, the tool never nearer a wall than its radius, and Adaptive comes down only
    // beside the stock, whether From outside is on or not.
    let r = tool().diameter / 2.0;
    let across =
        (region(rect(30.0, 0.0, 60.0, 50.0), vec![]), vec![region(rect(0.0, 0.0, 30.0, 50.0), vec![]), region(rect(60.0, 0.0, 100.0, 50.0), vec![])]);
    let ledge = (region(rect(0.0, 0.0, 100.0, 7.0), vec![]), vec![region(rect(0.0, 7.0, 100.0, 50.0), vec![])]);
    let l = Loop2::polygon(&[(0.0, 0.0), (40.0, 0.0), (40.0, 20.0), (100.0, 20.0), (100.0, 50.0), (0.0, 50.0)].map(|(x, y)| Vec2::new(x, y)));
    let mut corner = Loop2::polygon(&[(40.0, 0.0), (94.0, 0.0), (100.0, 6.0), (100.0, 20.0), (40.0, 20.0)].map(|(x, y)| Vec2::new(x, y)));
    corner.segs[1] = Seg2::Arc { center: Vec2::new(94.0, 6.0), radius: 6.0, start: -std::f64::consts::FRAC_PI_2, sweep: std::f64::consts::FRAC_PI_2 };
    let corner = (region(corner, vec![]), vec![region(l, vec![])]);
    let p = || passes(0.0, -5.0, 5.0, 4.0);
    let adaptive = |from_outside| Strategy::Adaptive2d {
        faces: vec![],
        passes: p(),
        optimal_load: 2.0,
        from_outside,
        heavy_bite: Default::default(),
        rest: false,
        new_passes: false,
        corner_to_leave: None,
    };
    let cases = [
        ("slot", across, vec![[0.0, 0.0, 30.0, 50.0], [60.0, 0.0, 100.0, 50.0]]),
        ("ledge", ledge, vec![[0.0, 7.0, 100.0, 50.0]]),
        ("corner", corner, vec![[0.0, 0.0, 40.0, 50.0], [0.0, 20.0, 100.0, 50.0]]),
    ];
    for (name, (floor, walls), boxes) in cases {
        let (setup, geo) = open_floor(floor.clone(), walls);
        for s in [Strategy::Pocket2d { faces: vec![], passes: p(), rest: false }, adaptive(true), adaptive(false)] {
            let is_adaptive = matches!(s, Strategy::Adaptive2d { .. });
            let tp = generate(&K, &setup, &op(s), &tool(), &geo).unwrap();
            assert!(!tp.findings.iter().any(|f| matches!(f.kind, FindingKind::NotMade { .. })), "{name}: {:?}", tp.findings);
            assert_eq!(uncut(&K, &floor, &tp.moves, r, -5.0), None, "{name}");
            // Nothing said of a vise the setup doesn't have (George's card, 2026-12-25).
            assert!(!tp.findings.iter().any(|f| matches!(f.kind, FindingKind::FixtureUnchecked { .. })), "{name}: {:?}", tp.findings);
            // Arcs sampled as well: the tool's center never nearer a wall than its radius.
            for w in &boxes {
                let near = nearest_below(&tp, [w[0], w[1], -5.0], [w[2], w[3], 0.0]);
                assert!(near >= r - 0.02, "{name}: {near} from {w:?}");
            }
            let mut at = [0.0, 0.0, 50.0];
            for (i, m) in tp.moves.iter().enumerate() {
                let down = at[2] > m.to[2] + 1e-6 && m.to[2] < -0.01;
                if is_adaptive && down {
                    let beside = m.to[0] < -3.0 - r || m.to[0] > 103.0 + r || m.to[1] < -3.0 - r || m.to[1] > 53.0 + r;
                    // Or where a pass ran, to finish a stretch of wall no pass did.
                    let ran = || level_cuts(&tp.moves[..i], -5.0).iter().any(|s| s.distance_to(v(m.to[0], m.to[1])) < 0.05);
                    assert!(beside || ran(), "{name}: comes down in the stock, {m:?}");
                }
                at = m.to;
            }
        }
    }
    // The same slot with the part standing on the pick (its floor is higher): cut as picked.
    let (setup, mut geo) = open_floor(region(rect(30.0, 0.0, 60.0, 50.0), vec![]), vec![region(rect(0.0, 0.0, 100.0, 50.0), vec![])]);
    let pocket = op(Strategy::Pocket2d { faces: vec![], passes: p(), rest: false });
    let stood_on = generate(&K, &setup, &pocket, &tool(), &geo).unwrap();
    geo.floors.clear();
    assert_eq!(stood_on, generate(&K, &setup, &pocket, &tool(), &geo).unwrap());
}

#[test]
fn a_contour_keeps_out_of_the_picked_part_standing_over_its_edges() {
    // George's comparison part 8 (2026-12-22): a floor's outline followed all the way round runs
    // through the part standing at the floor's end (x 100..140 here, 5 over the floor).
    let r = tool().diameter / 2.0;
    let (a, b) = ([100.0, 0.0, -5.0], [140.0, 50.0, 0.0]);
    let plain = Geometry { regions: vec![region(rect(0.0, 0.0, 100.0, 50.0), vec![])], ..Default::default() };
    let make = |g: &Geometry| generate(&K, &setup(), &op(contour_outside(passes(0.0, -5.0, 5.0, 4.0))), &tool(), g).unwrap();
    assert!(nearest_below(&make(&plain), a, b) < r - 1.0, "the part is not in the way to begin with");
    let own = OwnSection { name: "Part".into(), regions: vec![region(rect(100.0, 0.0, 140.0, 50.0), vec![])], bottom: -5.0, top: 0.0, over: None };
    let tp = make(&Geometry { own_part: vec![own.clone()], ..plain.clone() });
    let near = nearest_below(&tp, a, b);
    assert!(near.is_finite() && near >= r - 0.02, "{near} from the part");
    assert!(tp.findings.iter().any(|f| matches!(&f.kind, FindingKind::PartBlocked { body, .. } if body == "Part")), "{:?}", tp.findings);
    // Picked with an edge higher up, it says from which height, and what to do; else not.
    let note = |tp: &Toolpath| {
        tp.findings
            .iter()
            .any(|f| matches!(&f.kind, FindingKind::Note { text, lengths } if text.contains("one Contour for each height") && lengths == &[-5.0]))
    };
    let two = make(&Geometry { own_part: vec![own], lowest_pick: Some(-5.0), ..plain.clone() });
    assert!(note(&two) && !note(&tp), "{:?}", two.findings);
    assert_eq!(two.moves, tp.moves);
    assert!(!note(&make(&Geometry { lowest_pick: Some(-5.0), ..plain })), "nothing left out, nothing said");
}

#[test]
fn a_contour_keeps_a_face_mill_and_a_tools_shank_off_the_picked_part_over_its_edges() {
    // George's weldment (2026-12-23): 32 contours with a face mill ran into the part where it
    // stood over the picked edge, .689 in at worst, and rapids crossed it there.
    let plain = Geometry { regions: vec![region(rect(0.0, 0.0, 100.0, 50.0), vec![])], ..Default::default() };
    let r = tool().diameter / 2.0;
    let short = Tool { flute_length: 4.0, ..tool() };
    let face_mill = Tool { kind: ToolKind::FaceMill, ..short.clone() };
    let necked = Tool { shaft_diameter: 2.0 * r - 2.0, ..short.clone() };
    // The part beside the floor's end from the floor up, and hanging over it from 6 up, past the
    // flutes. A neck 1 mm in from the cutter lets it that much closer.
    for (what, tool, bottom, off) in [
        ("face mill at a wall", &face_mill, -5.0, r),
        ("face mill under an overhang", &face_mill, 1.0, r),
        ("end mill's shank under an overhang", &short, 1.0, r),
        ("end mill's neck under an overhang", &necked, 1.0, r - 1.0),
    ] {
        let (a, b) = ([100.0, 0.0, bottom], [140.0, 50.0, 30.0]);
        let own = OwnSection { name: "Part".into(), regions: vec![region(rect(100.0, 0.0, 140.0, 50.0), vec![])], bottom, top: 30.0, over: None };
        let make = |g: &Geometry| generate(&K, &setup(), &op(contour_outside(passes(0.0, -5.0, 5.0, 4.0))), tool, g).unwrap();
        assert!(nearest_below(&make(&plain), a, b) < off - 1.0, "{what}: the part is not in the way to begin with");
        let tp = make(&Geometry { own_part: vec![own], ..plain.clone() });
        let near = nearest_below(&tp, a, b);
        assert!(near.is_finite() && near >= off - 0.02, "{what}: {near} from the part");
        assert!(near < off + 0.5, "{what}: {near}, further off than it needs to be");
        assert!(tp.findings.iter().any(|f| matches!(&f.kind, FindingKind::PartBlocked { body, .. } if body == "Part")), "{what}: {:?}", tp.findings);
    }
}

/// Verify Vera (2026-12-23): each cutter is kept off the picked part by its own outline, up its
/// flutes and body. One pass 5 deep round a 100 x 50 floor, its middle 5 off the end at X 100, and
/// the part standing from a height over the tip up, beyond a gap.
#[test]
fn a_contour_keeps_each_cutter_off_the_picked_part_by_its_own_outline() {
    let floor = region(rect(0.0, 0.0, 100.0, 50.0), vec![]);
    let of = |kind: ToolKind, more: &dyn Fn(&mut Tool)| {
        let mut t = Tool { kind, ..tool() };
        more(&mut t);
        t
    };
    let made = |tool: &Tool, own: Vec<OwnSection>| {
        let g = Geometry { regions: vec![floor.clone()], own_part: own, ..Default::default() };
        generate(&K, &setup(), &op(contour_outside(passes(0.0, -5.0, 5.0, 4.0))), tool, &g).unwrap()
    };
    let blocked = |tp: &Toolpath| tp.findings.iter().any(|f| matches!(f.kind, FindingKind::PartBlocked { .. } | FindingKind::PartNotKept { .. }));
    let lollipop = of(ToolKind::LollipopMill, &|t| (t.flute_length, t.shaft_diameter) = (10.0, 4.0));
    let thread = of(ToolKind::ThreadMill, &|t| (t.flute_length, t.shaft_diameter) = (6.0, 6.0));
    let arbor = of(ToolKind::FaceMill, &|t| (t.flute_length, t.shoulder_length, t.shaft_diameter) = (4.0, 10.0, 4.0));
    let no_shoulder = Tool { shoulder_length: 0.0, ..arbor.clone() };
    let neck = of(ToolKind::FlatEndMill, &|t| (t.flute_length, t.neck_diameter, t.shaft_diameter) = (6.0, Some(9.0), 6.0));
    // From this far over the tip, the part begins this far from the tool's middle.
    for (what, tool, up, gap, hit) in [
        ("a straight mill with room beside it", &tool(), 4.0, 5.5, false),
        ("a lollipop's ball", &lollipop, 2.0, 4.8, true),
        ("a lollipop's neck", &lollipop, 9.5, 3.5, false),
        ("a thread mill's teeth", &thread, 4.0, 4.5, true),
        ("a thread mill's shank", &thread, 7.0, 3.5, false),
        ("a face mill's body under its shoulder", &arbor, 6.0, 4.5, true),
        ("a face mill's arbor over its shoulder", &arbor, 11.0, 3.0, false),
        ("a face mill of no given shoulder", &no_shoulder, 11.0, 3.0, true),
        ("a neck wider than the shank", &neck, 7.0, 4.0, true),
    ] {
        let x = 105.0 + gap;
        let regions = vec![region(rect(x, 0.0, 150.0, 50.0), vec![])];
        let wall = OwnSection { name: "Part".into(), regions, bottom: up - 5.0, top: up - 5.0 + 20.0, over: None };
        let tp = made(tool, vec![wall]);
        assert_eq!(blocked(&tp), hit, "{what}: {:?}", tp.findings);
    }
}

/// Fixtures the operation ignores: cuts are not kept off them.
struct Ignoring(Boxes);

impl solidcraft_cam_toolpath::fixtures::Fixtures for Ignoring {
    fn section(&self, _: f64, _: f64, _: f64) -> Result<Vec<(String, Region2)>, String> {
        Ok(Vec::new())
    }
    fn top(&self) -> Option<f64> {
        None
    }
    fn unchecked(&self) -> Vec<(String, String)> {
        Vec::new()
    }
    fn names(&self) -> Vec<String> {
        Vec::new()
    }
    fn ignored(&self) -> Option<&dyn solidcraft_cam_toolpath::fixtures::Fixtures> {
        Some(&self.0)
    }
}

#[test]
fn a_contour_round_the_part_links_over_a_clamp_it_ignores() {
    // Two blocks contoured in turn, with the part itself to keep off (Verify Vera, 2026-12-23: the
    // fixtures and the part are handed on together there) and a clamp 40 high between them that the
    // operation ignores: no rapid across is lower than the clamp's top and the axial avoid.
    let block = |x: f64| region(rect(x, 0.0, x + 30.0, 30.0), vec![]);
    let own = OwnSection { name: "Part".into(), regions: vec![region(rect(-40.0, 0.0, -20.0, 30.0), vec![])], bottom: -5.0, top: 0.0, over: None };
    let clamp = Ignoring(Boxes(vec![("clamp", [40.0, 0.0, -5.0], [60.0, 30.0, 40.0])], vec![]));
    let over = 40.0 + solidcraft_cam_model::FixtureAvoid::DEFAULT.axial;
    for own_part in [vec![], vec![own]] {
        let geo = Geometry { regions: vec![block(0.0), block(80.0)], own_part, ..Default::default() };
        let contour = op(contour_outside(passes(0.0, -5.0, 5.0, 4.0)));
        let lowest = |fx: Option<&dyn solidcraft_cam_toolpath::fixtures::Fixtures>| {
            let tp = generate_with(&K, &setup(), &contour, &tool(), &geo, None, fx, Stop::NEVER).unwrap();
            let across = |w: &&[Move]| w[1].kind == MoveKind::Rapid && (w[1].to[0] - w[0].to[0]).hypot(w[1].to[1] - w[0].to[1]) > 1.0;
            tp.moves.windows(2).filter(across).map(|w| w[0].to[2].min(w[1].to[2])).fold(f64::INFINITY, f64::min)
        };
        let (without, with) = (lowest(None), lowest(Some(&clamp)));
        assert!(without < 40.0, "the clamp is in the way to begin with, or there is no rapid across: {without}");
        assert!(with.is_finite() && with >= over - 1e-9, "a rapid across at {with}, {over} asked for");
    }
}

#[test]
fn a_contour_with_negative_stock_cuts_that_far_into_its_wall_and_no_further() {
    // Verify Vera, 2026-12-23: -.01 in typed on the foot edge of a boss. The pass goes .01 into
    // the wall; where the part stands out .02 past the wall the tool stays out of it.
    const INCH: f64 = 25.4;
    let wall = rect(0.0, 0.0, 40.0, 40.0);
    let bump = rect(39.0, 10.0, 40.0 + 0.02 * INCH, 30.0);
    let make = |stock: f64, regions: Vec<Region2>| {
        let own = OwnSection { name: "Part".into(), regions, bottom: -5.0, top: 0.0, over: None };
        let geo = Geometry { regions: vec![region(wall.clone(), vec![])], own_part: vec![own], ..Default::default() };
        let p = Passes { radial_stock_to_leave: stock, ..passes(0.0, -5.0, 5.0, 4.0) };
        generate(&K, &setup(), &op(contour_outside(p)), &tool(), &geo).unwrap()
    };
    let blocked = |tp: &Toolpath| tp.findings.iter().any(|f| matches!(f.kind, FindingKind::PartBlocked { .. }));
    let r = tool().diameter / 2.0;
    let whole = make(-0.01 * INCH, vec![region(wall.clone(), vec![])]);
    assert!(!blocked(&whole), "{:?}", whole.findings);
    let near = nearest_below(&whole, [0.0, 0.0, -5.0], [40.0, 40.0, 0.0]);
    assert!((near - (r - 0.01 * INCH)).abs() < 1e-6, "{near} from the wall");
    let short = make(-0.01 * INCH, vec![region(wall.clone(), vec![]), region(bump, vec![])]);
    assert!(blocked(&short), "{:?}", short.findings);
    let near = nearest_below(&short, [39.0, 10.0, -5.0], [40.0 + 0.02 * INCH, 30.0, 0.0]);
    assert!(near >= r - 0.01 * INCH - 0.02, "{near} from what stands out");
}

#[test]
fn a_chamfer_on_a_floor_keeps_out_of_the_wall_at_the_floors_end() {
    // George's comparison part 10 (2026-12-22): one open edge of a pocket's floor picked, and the
    // chamfer carried on round the floor's whole outline, into the wall at its end (x 40..60
    // here, 10 over the floor). A second pick at the wall's own top is cut all the way round.
    let mut t = tool();
    t.kind = ToolKind::ChamferMill;
    t.tip_angle = Some(PI / 2.0);
    let s = Strategy::Chamfer2d {
        past_model: true,
        edges: vec![],
        width: 0.5,
        tip_offset: 1.0,
        leads: None,
        profile: EdgeProfile::Chamfer,
        cusp: DEFAULT_CHAMFER_CUSP,
        open_chain: false,
    };
    let (floor, wall) = (rect(0.0, 0.0, 40.0, 40.0), rect(40.0, 0.0, 60.0, 40.0));
    let make = |own_part: Vec<OwnSection>| {
        let geo = Geometry {
            regions: vec![region(floor.clone(), vec![]), region(wall.clone(), vec![])],
            region_tops: vec![-10.0, 0.0],
            own_part,
            ..Default::default()
        };
        generate(&K, &setup(), &op(s.clone()), &t, &geo).unwrap()
    };
    // Cut below the floor, how far into the wall's side of x 40 the axis goes, and the wall's
    // own chamfer, whose axis runs 1 mm outside it.
    let low = |tp: &Toolpath| {
        let low = |m: &&Move| m.kind != MoveKind::Rapid && m.to[2] < -10.0 && (-0.01..40.01).contains(&m.to[1]);
        tp.moves.iter().filter(low).map(|m| m.to[0]).fold(0.0, f64::max)
    };
    let round_the_top = |tp: &Toolpath| tp.moves.iter().any(|m| (-3.0..0.0).contains(&m.to[2]) && (m.to[0] - 39.0).abs() < 1e-6);
    assert!(low(&make(vec![])) > 40.5, "the wall is in the way to begin with");
    let own = OwnSection { name: "Part".into(), regions: vec![region(wall.clone(), vec![])], bottom: -10.0, top: 0.0, over: Some(-10.0) };
    let tp = make(vec![own]);
    assert!(low(&tp) <= 40.0 - t.diameter / 2.0 + 0.02, "{} into the wall", low(&tp));
    assert!(tp.moves.iter().any(|m| m.to[2] < -10.0 && (m.to[0] + 1.0).abs() < 1e-6), "the picked side is cut");
    assert!(round_the_top(&tp), "the wall's own top is chamfered all round");
    assert!(tp.findings.iter().any(|f| matches!(&f.kind, FindingKind::PartBlocked { body, .. } if body == "Part")), "{:?}", tp.findings);
}

#[test]
fn a_chamfer_round_a_top_edge_is_cut_past_a_section_read_a_hair_over_it() {
    // Verify Vera, 2026-12-23: a .010 chamfer with a 1/4 90 degree mill, its tip .040 past, round
    // a flat top made no moves: the part's own outline, read a hair over the edges, was in its way.
    // One read .5 mm over them is a wall, and does keep the tool out.
    let mut t = tool();
    t.kind = ToolKind::ChamferMill;
    t.diameter = 6.35;
    t.tip_angle = Some(PI / 2.0);
    let s = Strategy::Chamfer2d {
        past_model: true,
        edges: vec![],
        width: 0.254,
        tip_offset: 1.016,
        leads: None,
        profile: EdgeProfile::Chamfer,
        cusp: DEFAULT_CHAMFER_CUSP,
        open_chain: false,
    };
    let make = |over: Option<f64>| {
        let outline = region(rect(0.0, 0.0, 60.0, 40.0), vec![]);
        let read = |h: f64| OwnSection { name: "Part".into(), regions: vec![outline.clone()], bottom: h, top: h, over: Some(0.0) };
        let own_part = over.map(read).into_iter().collect();
        let geo = Geometry { regions: vec![outline.clone()], region_tops: vec![0.0], own_part, ..Default::default() };
        generate(&K, &setup(), &op(s.clone()), &t, &geo).unwrap()
    };
    let free = make(None);
    assert!(free.moves.iter().any(|m| m.kind != MoveKind::Rapid && m.to[2] < -1.0), "it is cut to begin with");
    let hair = make(Some(0.005));
    assert_eq!(hair.moves, free.moves);
    assert_eq!(hair.findings, free.findings);
    let wall = make(Some(0.5));
    assert!(wall.findings.iter().any(|f| matches!(&f.kind, FindingKind::PartBlocked { body, .. } if body == "Part")), "{:?}", wall.findings);
    assert!(wall.moves.iter().all(|m| m.kind == MoveKind::Rapid || m.to[2] > -1.0), "nothing is cut through the wall");
}

/// Two counterbored holes chamfered where each hole meets its counterbore's floor, the floors 5
/// and 6 down and the tip 1.5 under its edge (Fusion comparison part 9, 2026-12-24: the look of it).
/// Each edge is kept off what stands over it: the higher one was kept off what stands over the
/// lower, which is the higher one's own floor, and was left out whole.
#[test]
fn chamfers_picked_at_two_close_heights_are_each_kept_off_what_stands_over_them() {
    let mut t = tool();
    t.kind = ToolKind::ChamferMill;
    t.diameter = 6.0;
    t.tip_angle = Some(PI / 2.0);
    let s = Strategy::Chamfer2d {
        edges: vec![],
        width: 0.25,
        tip_offset: 1.25,
        profile: EdgeProfile::default(),
        cusp: DEFAULT_CHAMFER_CUSP,
        past_model: true,
        leads: None,
        open_chain: false,
    };
    // The plate (0..60, 0..30) at a height: the holes there, by what they are across.
    let circle = |x: f64, r: f64| Loop2::circle(Vec2::new(x, 15.0), r);
    let plate = |a: f64, b: f64| vec![region(rect(0.0, 0.0, 60.0, 30.0), vec![circle(15.0, a).reversed(), circle(45.0, b).reversed()])];
    let (hole, bore) = (3.0, 5.0);
    let own = |over: f64, bottom: f64, top: f64, regions| OwnSection { name: "Part".into(), regions, bottom, top, over: Some(over) };
    let own_part = vec![own(-6.0, -6.0, -5.0, plate(hole, bore)), own(-6.0, -5.0, 0.0, plate(bore, bore)), own(-5.0, -5.0, 0.0, plate(bore, bore))];
    let geo = Geometry {
        openings: vec![region(circle(15.0, hole), vec![]), region(circle(45.0, hole), vec![])],
        opening_tops: vec![-5.0, -6.0],
        own_part,
        ..Default::default()
    };
    let tp = generate(&K, &setup(), &op(s), &t, &geo).unwrap();
    assert!(!tp.findings.iter().any(|f| matches!(f.kind, FindingKind::PartBlocked { .. } | FindingKind::NotMade { .. })), "{:?}", tp.findings);
    for (x, z) in [(15.0, -6.5), (45.0, -7.5)] {
        let round = tp.moves.iter().any(|m| matches!(m.kind, MoveKind::Arc { .. }) && (m.to[0] - x).abs() < hole && (m.to[2] - z).abs() < 1e-6);
        assert!(round, "the hole at x {x} is cut");
    }
}

#[test]
fn a_bull_nose_is_not_kept_out_of_the_fillet_it_cuts() {
    // A 40 x 30 boss 20 tall with a 3 mm fillet round its foot, followed at its wall: a 3 mm bull
    // nose sits exactly in the fillet, so nothing is left out. A flat end mill the same size cuts
    // the fillet away, so it is kept out.
    let fillet = 3.0_f64;
    let own: Vec<OwnSection> = corner_heights(fillet)
        .into_iter()
        .map(|h| {
            let out = fillet - (fillet * fillet - (fillet - h).max(0.0).powi(2)).sqrt();
            let z = -20.0 + h;
            let boss = [region(rect(0.0, 0.0, 40.0, 30.0), vec![])];
            let regions = if out > 1e-3 { offset_regions(&K, &boss, out).unwrap() } else { boss.to_vec() };
            OwnSection { name: "Part".into(), regions, bottom: z, top: z, over: None }
        })
        .collect();
    let geo = Geometry { regions: vec![region(rect(0.0, 0.0, 40.0, 30.0), vec![])], own_part: own, ..Default::default() };
    let mut bull = tool();
    bull.kind = ToolKind::BullNoseEndMill;
    bull.corner_radius = fillet;
    bull.flute_length = 25.0;
    let make = |t: &Tool| generate(&K, &setup(), &op(contour_outside(passes(0.0, -20.0, 20.0, 4.0))), t, &geo).unwrap();
    let left_out = |t: &Toolpath| t.findings.iter().any(|f| matches!(f.kind, FindingKind::PartBlocked { .. }));
    let tp = make(&bull);
    assert!(!left_out(&tp), "{:?}", tp.findings);
    let r = bull.diameter / 2.0;
    assert!(tp.moves.iter().any(|m| m.to[2] < -19.9 && (m.to[1] + r).abs() < 1e-6), "the wall is followed at the tool's radius");
    let flat = Tool { kind: ToolKind::FlatEndMill, corner_radius: 0.0, ..bull };
    assert!(left_out(&make(&flat)));
}

#[test]
fn a_chamfer_runs_along_an_edge_with_another_part_body_close_beside_it() {
    // A 45 degree chamfer mill, 10 mm across, 0.5 mm wide 1 mm up its point: at the edge's
    // height the point is 1.5 mm out from its axis, which runs 1 mm outside the wall. A body 3 mm
    // off the wall is clear of it; one 1 mm off is cut into, so that side is left out.
    let mut t = tool();
    t.kind = ToolKind::ChamferMill;
    t.tip_angle = Some(PI / 2.0);
    let s = Strategy::Chamfer2d {
        past_model: true,
        edges: vec![],
        width: 0.5,
        tip_offset: 1.0,
        leads: None,
        profile: EdgeProfile::Chamfer,
        cusp: DEFAULT_CHAMFER_CUSP,
        open_chain: false,
    };
    let make = |gap: f64| {
        let geo = Geometry {
            regions: vec![region(rect(0.0, 0.0, 40.0, 40.0), vec![])],
            top: Some(0.0),
            other_parts: vec![other_part("Next", [-20.0, 40.0 + gap, -20.0], [60.0, 80.0, 0.0])],
            ..Default::default()
        };
        generate(&K, &setup(), &op(s.clone()), &t, &geo).unwrap()
    };
    let blocked = |tp: &Toolpath| tp.findings.iter().any(|f| matches!(&f.kind, FindingKind::PartBlocked { body, .. } if body == "Next"));
    let (clear, close) = (make(3.0), make(1.0));
    assert!(!blocked(&clear), "{:?}", clear.findings);
    assert!(clear.moves.iter().any(|m| m.to[2] < 0.0 && m.to[1] > 40.0));
    assert!(blocked(&close), "{:?}", close.findings);
}

/// Cuts a 0.5 mm grid of `setup`'s stock (100 x 50, top 1) with `moves` and a flat tool of radius
/// 5, and says how far each rapid's tool ran into stock still there (the deepest), and how much of
/// the straight-down travel was fed.
fn rapids_in_stock_and_fed_down(moves: &[Move]) -> (f64, f64) {
    let (nx, ny, r) = (201usize, 101usize, 5.0);
    let mut top = vec![1.0f64; nx * ny];
    let under = |p: Vec2, reach: f64| {
        let cells = |c: f64, n: usize| ((c - reach) * 2.0).ceil().max(0.0) as usize..((((c + reach) * 2.0).floor() + 1.0).max(0.0) as usize).min(n);
        cells(p.x, nx)
            .flat_map(move |i| cells(p.y, ny).map(move |j| (i, j)))
            .filter(move |&(i, j)| v(i as f64 / 2.0, j as f64 / 2.0).dist(p) <= reach)
            .map(|(i, j)| i * ny + j)
            .collect::<Vec<_>>()
    };
    let (mut worst, mut fed) = (0.0f64, 0.0);
    let mut from = moves[0].to;
    for m in moves {
        let (a, b) = (v(from[0], from[1]), v(m.to[0], m.to[1]));
        let points: Vec<(Vec2, f64)> = match m.kind {
            MoveKind::Rapid | MoveKind::Linear => {
                let n = (a.dist(b) / 0.25).ceil().max(1.0) as usize;
                (0..=n).map(|k| k as f64 / n as f64).map(|t| (a + (b - a) * t, from[2] + (m.to[2] - from[2]) * t)).collect()
            }
            MoveKind::Arc { center, ccw, .. } => {
                let c = v(center[0], center[1]);
                let (s, e) = ((a - c).y.atan2((a - c).x), (b - c).y.atan2((b - c).x));
                let turn = if ccw { (e - s).rem_euclid(TAU) } else { -(s - e).rem_euclid(TAU) };
                let turn = if turn.abs() < 1e-9 { if ccw { TAU } else { -TAU } } else { turn };
                let radius = a.dist(c);
                let n = (radius * turn.abs() / 0.25).ceil().max(1.0) as usize;
                (0..=n)
                    .map(|k| k as f64 / n as f64)
                    .map(|t| (c + v((s + turn * t).cos(), (s + turn * t).sin()) * radius, from[2] + (m.to[2] - from[2]) * t))
                    .collect()
            }
            _ => continue,
        };
        if m.kind == MoveKind::Rapid {
            for (p, z) in points {
                for k in under(p, r - 0.3) {
                    worst = worst.max(top[k] - z);
                }
            }
        } else {
            if a.dist(b) < 1e-9 {
                fed += (from[2] - m.to[2]).max(0.0);
            }
            for (p, z) in points {
                for k in under(p, r) {
                    top[k] = top[k].min(z);
                }
            }
        }
        from = m.to;
    }
    (worst, fed)
}

#[test]
fn a_descent_rapids_down_over_floor_already_cut_and_never_into_stock() {
    // SurfCAM row 18 (2026-12-23): 116 in fed straight down at 5 in/min, nearly all of it through
    // air, since every descent fed from 0.2 over the stock. Four levels 4 deep each.
    let part = Geometry { regions: vec![region(rect(35.0, 18.0, 65.0, 32.0), vec![])], ..Default::default() };
    let pocket = Geometry { regions: vec![region(rect(5.0, 5.0, 95.0, 45.0), vec![rect(45.0, 20.0, 55.0, 30.0)])], ..Default::default() };
    let p = Passes { lead_radius: 2.0, ..passes(0.0, -16.0, 4.0, 4.0) };
    let contour = |tabs| Strategy::Contour2d {
        edges: vec![],
        passes: p.clone(),
        side: Side::Outside,
        stepovers: 3,
        finish_passes: 1,
        finish_stepover: 0.5,
        tabs,
        entry: None,
        open_chain: false,
        sides: vec![],
        spring_pass: false,
        full_passes: false,
        silhouette: None,
    };
    let tabs = Tabs { placement: TabPlacement::Even { count: 3 }, width: 6.0, height: 6.0, ramp: false };
    let adaptive = |from_outside| Strategy::Adaptive2d {
        faces: vec![],
        passes: p.clone(),
        optimal_load: 1.5,
        from_outside,
        heavy_bite: Default::default(),
        rest: false,
        new_passes: false,
        corner_to_leave: None,
    };
    // How many times the descents drop 20 or so from the feed height, fed before.
    for (name, s, geo) in [
        ("contour", contour(None), &part),
        ("contour with tabs", contour(Some(tabs)), &part),
        ("pocket", Strategy::Pocket2d { faces: vec![], passes: p.clone(), rest: false }, &pocket),
        ("adaptive", adaptive(false), &pocket),
        ("adaptive from outside", adaptive(true), &part),
    ] {
        let mut long = tool();
        (long.flute_length, long.shoulder_length, long.body_length) = (22.0, 25.0, 40.0);
        let tp = generate(&K, &setup(), &op(s.clone()), &long, geo).unwrap();
        let (worst, fed) = rapids_in_stock_and_fed_down(&tp.moves);
        assert!(worst <= 1e-6, "{name}: a rapid runs {worst} into stock");
        let down =
            |m: &[Move]| m[0].to[0] == m[1].to[0] && m[0].to[1] == m[1].to[1] && m[1].kind == MoveKind::Linear && m[1].to[2] < m[0].to[2] - 1e-9;
        let descents = tp.moves.windows(2).filter(|m| down(m)).count();
        println!("{name}: {descents} descents, {fed:.2} fed down");
        // Fed from 6.08 to the first level's 4 deep once per ring at most; past it only the gap.
        let first = tp.moves.windows(2).filter(|m| down(m) && m[0].to[2] > 1.0).count();
        assert!(first < descents, "{name}: every descent of {descents} fed from over the stock");
        // A stubby tool in a fat holder goes down only where it has been.
        let mut stub = long.clone();
        stub.body_length = 6.0;
        stub.flute_length = 6.0;
        stub.holder = Some(solidcraft_cam_model::Holder {
            description: "fat".into(),
            product_id: None,
            segments: vec![solidcraft_cam_model::HolderSegment { height: 50.0, lower_diameter: 40.0, upper_diameter: 40.0 }],
        });
        let tp = generate(&K, &setup(), &op(s), &stub, geo).unwrap();
        for (i, m) in tp.moves.iter().enumerate().filter(|(_, m)| m.kind == MoveKind::Rapid && m.to[2] < -5.0) {
            let been = tp.moves[..i].iter().any(|b| {
                matches!(b.kind, MoveKind::Linear | MoveKind::Arc { .. }) && v(b.to[0], b.to[1]).dist(v(m.to[0], m.to[1])) < 1e-6 && b.to[2] < m.to[2]
            });
            // Up out of the cut is where it has just been.
            assert!(been, "{name}: the holder is rapided down at {:?}", m.to);
        }
    }
}

#[test]
fn no_rapid_down_a_finished_wall_or_under_metal_the_flutes_never_reached() {
    // Verify Vera, 2026-12-23. Four levels 4 deep, a contour with no lead: every descent is at
    // one point on the wall it has just finished, so it is fed. With stock left on it comes down at
    // rapid; so it does with a lead where a depth's first pass is not its last, and with one pass
    // it goes round and down on the lead circle, never lifting.
    let geo = Geometry { regions: vec![region(rect(35.0, 18.0, 65.0, 32.0), vec![])], ..Default::default() };
    let rapids = |lead: f64, leave: f64, stepovers: u32, t: &Tool| {
        let s = Strategy::Contour2d {
            edges: vec![],
            passes: Passes { lead_radius: lead, radial_stock_to_leave: leave, ..passes(0.0, -16.0, 4.0, 4.0) },
            side: Side::Outside,
            stepovers,
            finish_passes: 0,
            finish_stepover: 0.5,
            tabs: None,
            entry: None,
            open_chain: false,
            sides: vec![],
            spring_pass: false,
            full_passes: false,
            silhouette: None,
        };
        let moves = generate(&K, &setup(), &op(s), t, &geo).unwrap().moves;
        moves.windows(2).filter(|w| w[1].kind == MoveKind::Rapid && w[1].to[2] < w[0].to[2] && w[1].to[2] < 0.0).count()
    };
    assert_eq!(rapids(0.0, 0.0, 1, &tool()), 0);
    assert_eq!(rapids(0.0, 0.3, 1, &tool()), 3);
    assert_eq!(rapids(2.0, 0.0, 2, &tool()), 3);
    assert_eq!(rapids(2.0, 0.0, 1, &tool()), 0);
    // Two passes with no lead: the outer one runs against stock nothing takes away. Fed too.
    assert_eq!(rapids(0.0, 0.0, 2, &tool()), 0);
    // Flutes shorter than a level leave metal over them: nothing it cut is open.
    let mut stub = tool();
    stub.flute_length = 3.0;
    assert_eq!(rapids(2.0, 0.3, 2, &stub), 0);
}

#[test]
fn an_open_floor_runs_out_only_beside_the_pick_and_as_far_as_each_side_needs() {
    // Verify Vera, 2026-12-23. 50 of extra stock in front, for the vise. A floor open in front,
    // where the part ends, and on its right over a lower floor: cut out to the stock's edge in
    // front, a tool's width over the lower floor, never in front of the wall on its left. And one
    // beside a rib 4 thick that ends at the part's edge: nothing behind the rib is touched.
    let r = tool().diameter / 2.0;
    let wall = |x0: f64, x1: f64| region(rect(x0, 0.0, x1, 50.0), vec![]);
    let p = || passes(0.0, -5.0, 5.0, 4.0);
    let adaptive = |from_outside| Strategy::Adaptive2d {
        faces: vec![],
        passes: p(),
        optimal_load: 2.0,
        from_outside,
        heavy_bite: Default::default(),
        rest: false,
        new_passes: false,
        corner_to_leave: None,
    };
    for (name, floor, walls, left, right) in
        [("lower floor", wall(20.0, 50.0), vec![wall(0.0, 20.0)], 20.0, 50.0), ("rib", wall(40.0, 100.0), vec![wall(36.0, 40.0)], 40.0, 100.0)]
    {
        for (kind, s) in [
            ("pocket", Strategy::Pocket2d { faces: vec![], passes: p(), rest: false }),
            ("adaptive", adaptive(false)),
            ("adaptive from outside", adaptive(true)),
        ] {
            let (mut setup, geo) = open_floor(floor.clone(), walls.clone());
            setup.stock = Stock::Box { min: [-3.0, -50.0, -20.0], max: [103.0, 53.0, 0.0], tenon: None };
            let tp = generate(&K, &setup, &op(s), &tool(), &geo).unwrap();
            let cut = cut_points_at(&tp.moves, -5.0, 0.5);
            let (x0, x1) = cut.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), q| (a.min(q.x), b.max(q.x)));
            let (y0, y1) = cut.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), q| (a.min(q.y), b.max(q.y)));
            assert!(x0 >= left + r - 0.02, "{name}, {kind}: at x {x0}, past the wall at {left}");
            assert!(x1 <= right + 25.0, "{name}, {kind}: out to x {x1}, {right} is where the pick ends");
            // Every bit of stock beside the pick is gone, out to its edges.
            assert!(y0 - r < -50.0 && y1 + r > 53.0, "{name}, {kind}: y {y0} to {y1}");
            for i in 0..=20 {
                for j in 0..=50 {
                    let q = v(left + 0.5 + (right - left - 0.5) * f64::from(i) / 20.0, -49.5 + 102.0 * f64::from(j) / 50.0);
                    assert!(cut.iter().any(|c| c.dist(q) <= r + 0.05), "{name}, {kind}: uncut at {q:?}");
                }
            }
        }
    }
}

/// A floor whose open side is a curve drawn as hundreds of short sides, as other CAD writes one,
/// between a wall and a thin rib (Verify Vera on #830): the strips past it were joined one side at
/// a time, which took up to 20 s and was then refused, so the stock past it was left.
#[test]
fn an_open_side_of_hundreds_of_short_sides_is_run_off_and_its_walls_kept() {
    let r = tool().diameter / 2.0;
    let edge = |x: f64| 0.5 * (TAU * (x - 20.0) / 60.0).det_cos() - 0.5;
    let under = |x0: f64, x1: f64, sides: usize| {
        let mut pts: Vec<Vec2> = (0..=sides).map(|i| x0 + (x1 - x0) * i as f64 / sides as f64).map(|x| v(x, edge(x))).collect();
        pts.extend([v(x1, 50.0), v(x0, 50.0)]);
        region(Loop2::polygon(&pts), vec![])
    };
    let adaptive = |passes| Strategy::Adaptive2d {
        faces: vec![],
        passes,
        optimal_load: 2.0,
        from_outside: false,
        heavy_bite: Default::default(),
        rest: false,
        new_passes: false,
        corner_to_leave: None,
    };
    let pocket = |passes| Strategy::Pocket2d { faces: vec![], passes, rest: false };
    for (kind, z, s) in [("pocket", -5.0, pocket(passes(0.0, -5.0, 5.0, 4.0))), ("adaptive", -5.0, adaptive(passes(0.0, -5.0, 5.0, 4.0)))] {
        let (mut setup, mut geo) = open_floor(under(20.0, 80.0, 300), vec![under(0.0, 20.0, 100), under(80.0, 84.0, 20)]);
        setup.stock = Stock::Box { min: [-3.0, -30.0, -20.0], max: [103.0, 53.0, 0.0], tenon: None };
        geo.obstacles[0].regions = vec![under(0.0, 100.0, 500)];
        let tp = generate(&K, &setup, &op(s), &tool(), &geo).unwrap();
        assert!(!tp.findings.iter().any(|f| matches!(f.kind, FindingKind::Note { .. })), "{kind}: {:?}", tp.findings);
        let cut = cut_points_at(&tp.moves, z, 0.5);
        let (x0, x1) = cut.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), q| (a.min(q.x), b.max(q.x)));
        // Square off the curve's first short side, which leans .02 over the 40 out to the stock's edge.
        assert!(x0 >= 20.0 + r - 0.04 && x1 <= 80.0 - r + 0.04, "{kind}: x {x0} to {x1}, past a wall");
        for (i, j) in (0..=20).flat_map(|i| (0..=40).map(move |j| (f64::from(i), f64::from(j)))) {
            let q = v(20.5 + 59.0 * i / 20.0, -29.5 + 82.0 * j / 40.0);
            assert!(cut.iter().any(|c| c.dist(q) <= r + 0.05), "{kind}: uncut at {q:?}");
        }
    }
}

/// Small sides that go round a corner of the floor close beside a wall, and right round a ring
/// (Verify Vera, 2026-12-25): cleared past them all round, never in front of the wall.
#[test]
fn hundreds_of_short_sides_round_a_corner_or_a_ring_are_run_off_all_round() {
    let r = tool().diameter / 2.0;
    let arc = |c: Vec2, r: f64, from: f64, to: f64, n: usize| -> Vec<Vec2> {
        let at = |i: usize| from + (to - from) * i as f64 / n as f64;
        (0..=n).map(|i| v(c.x + r * at(i).det_cos(), c.y + r * at(i).det_sin())).collect()
    };
    // From the wall along the front, round the corner, and up the left side.
    let mut corner: Vec<Vec2> = (0..20).map(|i| v(60.0 - 0.5 * f64::from(i), 0.0)).collect();
    corner.extend(arc(v(50.0, 4.0), 4.0, 1.5 * PI, PI, 60));
    corner.extend((1..=92).map(|i| v(46.0, 4.0 + 0.5 * f64::from(i))));
    corner.push(v(60.0, 50.0));
    let wall = region(rect(60.0, 0.0, 100.0, 50.0), vec![]);
    let c = v(50.0, 25.0);
    let mut round = arc(c, 22.0, 0.0, TAU, 500);
    round.pop();
    let ring = region(Loop2::polygon(&round), vec![circle(c, 8.0)]);
    let corner = region(Loop2::polygon(&corner), vec![]);
    for (name, floor, walls, right) in [("corner", corner, vec![wall], 60.0), ("ring", ring, vec![], 103.0)] {
        for (kind, s) in [
            ("pocket", Strategy::Pocket2d { faces: vec![], passes: passes(0.0, -5.0, 5.0, 4.0), rest: false }),
            (
                "adaptive",
                Strategy::Adaptive2d {
                    faces: vec![],
                    passes: passes(0.0, -5.0, 5.0, 4.0),
                    optimal_load: 2.0,
                    from_outside: false,
                    heavy_bite: Default::default(),
                    rest: false,
                    new_passes: false,
                    corner_to_leave: None,
                },
            ),
        ] {
            let (mut setup, mut geo) = open_floor(floor.clone(), walls.clone());
            setup.stock = Stock::Box { min: [20.0, -10.0, -20.0], max: [103.0, 53.0, 0.0], tenon: None };
            geo.obstacles[0].regions = walls.iter().cloned().chain([region(floor.outer.clone(), vec![])]).collect();
            let tp = generate(&K, &setup, &op(s), &tool(), &geo).unwrap();
            assert!(!tp.findings.iter().any(|f| matches!(f.kind, FindingKind::Note { .. })), "{name}, {kind}: {:?}", tp.findings);
            let cut = cut_points_at(&tp.moves, -5.0, 0.5);
            let most = cut.iter().map(|q| q.x).fold(f64::NEG_INFINITY, f64::max);
            assert!(walls.is_empty() || most <= right - r + 0.02, "{name}, {kind}: at x {most}, past the wall");
            for (i, j) in (0..=20).flat_map(|i| (0..=30).map(move |j| (f64::from(i), f64::from(j)))) {
                let q = v(20.5 + (right - 21.0) * i / 20.0, -9.5 + 62.0 * j / 30.0);
                assert!(cut.iter().any(|c| c.dist(q) <= r + 0.05), "{name}, {kind}: uncut at {q:?}");
            }
        }
    }
}

/// Where the kernel won't work the open sides out, a floor with nothing standing near is grown past
/// the stock all round instead (Verify Vera, 2026-12-25); beside a wall it is cut as picked, and said.
#[test]
fn an_open_floor_the_kernel_refuses_is_grown_all_round_unless_a_wall_stands_near() {
    let r = tool().diameter / 2.0;
    let wall = region(rect(0.0, 0.0, 40.0, 50.0), vec![]);
    for walls in [vec![], vec![wall]] {
        let left = if walls.is_empty() { 0.0 } else { 40.0 };
        let (setup, geo) = open_floor(region(rect(left, 0.0, 100.0, 50.0), vec![]), walls.clone());
        let kernel = Refusing { asked: 0.into(), place: usize::MAX.into(), after: 0, of: if walls.is_empty() { 1 } else { 2 } };
        let s = Strategy::Pocket2d { faces: vec![], passes: passes(0.0, -5.0, 5.0, 4.0), rest: false };
        let tp = generate(&kernel, &setup, &op(s), &tool(), &geo).unwrap();
        let said = tp.findings.iter().any(|f| format!("{:?}", f.kind).contains("could not be worked out"));
        assert_eq!(said, !walls.is_empty(), "{:?}", tp.findings);
        let cut = cut_points_at(&tp.moves, -5.0, 0.5);
        let (y0, y1) = cut.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), q| (a.min(q.y), b.max(q.y)));
        if walls.is_empty() {
            assert!(y0 - r < -3.0 && y1 + r > 53.0, "y {y0} to {y1}");
        } else {
            assert!(cut.iter().all(|q| q.x >= left + r - 0.02), "into the wall");
        }
    }
}

/// Verify Vera's shapes for an open side of many short sides (2026-12-25): the part read a little
/// over the pick beside a leaning wall, a curve out over a ledge and then past the part, three
/// quarters of a round floor, and a curve that turns in between two walls.
#[test]
fn an_open_side_of_short_sides_leaves_no_stock_beside_a_leaning_wall_or_past_a_ledge() {
    let r = tool().diameter / 2.0;
    let edge = |x: f64| 0.5 * (TAU * (x - 20.0) / 60.0).det_cos() - 0.5;
    let front = |x0: f64, x1: f64, sides: usize| -> Vec<Vec2> {
        (0..=sides).map(|i| x0 + (x1 - x0) * i as f64 / sides as f64).map(|x| v(x, edge(x))).collect()
    };
    let shape = |mut pts: Vec<Vec2>, back: &[Vec2]| {
        pts.extend(back);
        region(Loop2::polygon(&pts), vec![])
    };
    let wall = |x0: f64, x1: f64| region(rect(x0, 0.0, x1, 50.0), vec![]);
    let arc = |c: Vec2, r: f64, from: f64, to: f64, n: usize| -> Vec<Vec2> {
        let at = |i: usize| from + (to - from) * i as f64 / n as f64;
        (0..=n).map(|i| v(c.x + r * at(i).det_cos(), c.y + r * at(i).det_sin())).collect()
    };
    let cut = |floor: &Region2, walls: Vec<Region2>, whole: Vec<Region2>, stock_y: f64| {
        let (mut setup, mut geo) = open_floor(floor.clone(), walls);
        setup.stock = Stock::Box { min: [-3.0, stock_y, -20.0], max: [103.0, 53.0, 0.0], tenon: None };
        geo.obstacles[0].regions = whole;
        let s = Strategy::Pocket2d { faces: vec![], passes: passes(0.0, -5.0, 5.0, 4.0), rest: false };
        let tp = generate(&K, &setup, &op(s), &tool(), &geo).unwrap();
        assert!(!tp.findings.iter().any(|f| matches!(f.kind, FindingKind::Note { .. })), "{:?}", tp.findings);
        cut_points_at(&tp.moves, -5.0, 0.5)
    };
    let gone = |cut: &[Vec2], q: Vec2| cut.iter().any(|c| c.dist(q) <= r + 0.05);

    // A wall leaning out over the floor by .4: as near it as with the front as one line.
    let whole = || vec![shape(front(0.0, 100.0, 500), &[v(100.0, 50.0), v(0.0, 50.0)])];
    let near = |cut: &[Vec2]| cut.iter().filter(|q| (10.0..45.0).contains(&q.y)).map(|q| q.x).fold(f64::INFINITY, f64::min);
    let many = cut(&shape(front(20.0, 80.0, 300), &[v(80.0, 50.0), v(20.0, 50.0)]), vec![wall(0.0, 20.4)], whole(), -30.0);
    let line = cut(&region(rect(20.0, 0.0, 80.0, 50.0), vec![]), vec![wall(0.0, 20.4)], vec![region(rect(0.0, 0.0, 100.0, 50.0), vec![])], -30.0);
    assert!((near(&many) - near(&line)).abs() < 0.02, "{} beside the wall, {} with one line", near(&many), near(&line));

    // The part ends past the first 40% of the front; past the rest lies a ledge 15 wide, which the
    // stock stands 25 past: out to the stock's edge beside it, 40 (Verify Vera on #850).
    let ledge = region(rect(44.0, -15.0, 100.0, 1.0), vec![]);
    let floors = [
        (shape(front(20.0, 80.0, 300), &[v(80.0, 50.0), v(20.0, 50.0)]), whole()),
        (region(rect(20.0, 0.0, 80.0, 50.0), vec![]), vec![region(rect(0.0, 0.0, 100.0, 50.0), vec![])]),
    ];
    for (floor, part) in floors {
        let over = cut(&floor, vec![wall(0.0, 20.0)], part.into_iter().chain([ledge.clone()]).collect(), -40.0);
        for (i, j) in (0..=20).flat_map(|i| (0..=40).map(move |j| (f64::from(i), f64::from(j)))) {
            let (past, on) = (v(20.5 + 21.5 * i / 20.0, -39.9 * j / 40.0), v(44.5 + 35.0 * i / 20.0, -10.0 * j / 40.0));
            assert!(gone(&over, past), "past the part, uncut at {past:?}");
            assert!(gone(&over, on), "over the ledge, uncut at {on:?}");
        }
    }

    // Past more of the part farther out lies nothing to clear.
    let front = vec![region(rect(0.0, 0.0, 100.0, 50.0), vec![]), region(rect(0.0, -50.0, 100.0, -35.0), vec![])];
    let notch = cut(&region(rect(20.0, 0.0, 80.0, 50.0), vec![]), vec![wall(0.0, 20.0)], front, -90.0);
    let farthest = notch.iter().map(|q| q.y).fold(0.0, f64::min);
    assert!(gone(&notch, v(50.0, -20.0)) && farthest > -50.0, "{farthest}, past the far side of the gap");

    // A round floor, the part standing over the quarter beside its back right.
    let c = v(50.0, 25.0);
    let mut round = arc(c, 22.0, 0.0, TAU, 500);
    round.pop();
    let mut block = arc(c, 22.0, 0.0, FRAC_PI_2, 125);
    block.extend([v(50.0, 50.0), v(100.0, 50.0), v(100.0, 25.0)]);
    let block = region(Loop2::polygon(&block), vec![]);
    let floor = shape(round, &[]);
    let three = cut(&floor, vec![block.clone()], vec![floor.clone(), block], -3.0);
    for (i, j) in (0..=30).flat_map(|i| (0..=20).map(move |j| (f64::from(i), f64::from(j)))) {
        let (left, below) = (v(-2.5 + 52.0 * i / 30.0, -2.5 + 55.0 * j / 20.0), v(50.0 + 52.5 * i / 30.0, -2.5 + 27.0 * j / 20.0));
        assert!(gone(&three, left), "round floor, uncut at {left:?}");
        assert!(gone(&three, below), "round floor, uncut at {below:?}");
    }
    let into = three.iter().filter(|q| q.x > 50.0 && q.y > 25.0).map(|q| q.dist(c)).fold(0.0, f64::max);
    assert!(into <= 22.0 - r + 0.05, "{into} from the middle of the round floor, into the block");

    // A bite out of the floor's front, with a wall each side of its mouth.
    let mut bite = vec![v(0.0, 0.0)];
    bite.extend(arc(v(50.0, 8.0), 20.0, PI + 0.4, -0.4, 300));
    let floor = shape(bite, &[v(100.0, 0.0), v(100.0, 50.0), v(0.0, 50.0)]);
    let low = 8.0 - 20.0 * 0.4f64.det_sin();
    let half = 20.0 * 0.4f64.det_cos();
    let sides = vec![region(rect(0.0, -20.0, 50.0 - half, 0.0), vec![]), region(rect(50.0 + half, -20.0, 100.0, 0.0), vec![])];
    let whole = [vec![floor.clone()], sides.clone()].concat();
    let turned = cut(&floor, sides.clone(), whole, -40.0);
    for (i, j) in (0..=20).flat_map(|i| (0..=30).map(move |j| (f64::from(i), f64::from(j)))) {
        let q = v(50.0 + (half - 2.0) * (i / 10.0 - 1.0), low + 0.5 + (27.0 - low) * j / 30.0);
        assert!(gone(&turned, q), "in the bite, uncut at {q:?}");
    }
    for q in turned.iter().filter(|q| (-20.0..0.0).contains(&q.y) && (10.0..90.0).contains(&q.x)) {
        assert!((q.x - 50.0).abs() <= half - r + 0.05, "at {q:?}, into a wall beside the bite");
    }
}

/// The stock over a hole in an open floor goes with the floor, and a boss standing in one stays.
#[test]
fn an_open_floor_is_cleared_over_its_holes_too() {
    let r = tool().diameter / 2.0;
    let c = v(50.0, 25.0);
    let floor = region(rect(20.0, 0.0, 100.0, 50.0), vec![circle(c, 8.0)]);
    let left = region(rect(0.0, 0.0, 20.0, 50.0), vec![]);
    let boss = region(circle(c, 8.0), vec![]);
    for (standing, over) in [(vec![left.clone()], true), (vec![left, boss], false)] {
        for (kind, s) in [
            ("pocket", Strategy::Pocket2d { faces: vec![], passes: passes(0.0, -5.0, 5.0, 4.0), rest: false }),
            (
                "adaptive",
                Strategy::Adaptive2d {
                    faces: vec![],
                    passes: passes(0.0, -5.0, 5.0, 4.0),
                    optimal_load: 2.0,
                    from_outside: false,
                    heavy_bite: Default::default(),
                    rest: false,
                    new_passes: false,
                    corner_to_leave: None,
                },
            ),
        ] {
            let (setup, geo) = open_floor(floor.clone(), standing.clone());
            let tp = generate(&K, &setup, &op(s), &tool(), &geo).unwrap();
            let cut = cut_points_at(&tp.moves, -5.0, 0.5);
            let near = cut.iter().map(|q| q.dist(c)).fold(f64::INFINITY, f64::min);
            if over {
                for (q, a) in (0..=8).flat_map(|k| (0..24).map(move |j| (f64::from(k), TAU * f64::from(j) / 24.0))) {
                    let p = v(c.x + q * a.det_cos(), c.y + q * a.det_sin());
                    assert!(cut.iter().any(|m| m.dist(p) <= r + 0.05), "{kind}: stock left over the hole at {p:?}");
                }
            } else {
                assert!(near >= 8.0 + r - 0.02, "{kind}: {near} from the middle of the boss");
            }
        }
    }
}

#[test]
fn a_contour_helix_that_goes_all_the_way_round_cuts_at_the_cutting_feed() {
    // SurfCAM row 39 (2026-12-23): an outside helix ran its whole 3,861 in at the plunge feed, 128
    // min in place of 43. With no preset the ramp feed is the plunge feed.
    let part = Geometry { regions: vec![region(rect(0.0, 0.0, 100.0, 50.0), vec![])], ..Default::default() };
    let slow = |angle: f64, tabs: Option<Tabs>| {
        let p = Passes { ramp_angle: Some(angle.to_radians()), ..passes(0.0, -12.0, 12.0, 4.0) };
        let s = Strategy::Contour2d {
            edges: vec![],
            passes: p,
            side: Side::Outside,
            stepovers: 1,
            finish_passes: 0,
            finish_stepover: 0.5,
            tabs,
            entry: None,
            open_chain: false,
            sides: vec![],
            spring_pass: false,
            full_passes: false,
            silhouette: None,
        };
        let tp = generate(&K, &setup(), &op(s), &tool(), &part).unwrap();
        // How far it runs along the wall slower than the cutting feed of 1000, and the fastest it
        // goes down on the way (mm/min).
        tp.moves.windows(2).filter(|w| w[1].feed > 0.0).fold((0.0f64, 0.0f64), |(slow, down), w| {
            let (a, b) = (w[0].to, w[1].to);
            let along = (a[0] - b[0]).hypot(a[1] - b[1]);
            let fall = (a[2] - b[2]).max(0.0);
            let down = if along > 1.0 { down.max(w[1].feed * fall / along.hypot(fall)) } else { down };
            (slow + if along > 1.0 && w[1].feed < 999.0 { along } else { 0.0 }, down)
        })
    };
    // 4.5 laps down at half a degree, with and without tabs in the last: none of it slow.
    let tabs = Tabs { placement: TabPlacement::Even { count: 3 }, width: 6.0, height: 2.0, ramp: false };
    for tabs in [None, Some(tabs)] {
        let (at_plunge, down) = slow(0.5, tabs);
        assert!(at_plunge < 1e-9 && down < 300.0, "{at_plunge} mm slow, {down} down");
    }
    // Down in part of a lap is a way in: at the ramp feed.
    assert!(slow(5.0, None).0 > 100.0);
}

/// The R plane sits over material still standing on the hole; the depth stays the hole's own.
/// Inches, as millimetres: a hole 0.296 down in a counterbore not cut yet.
#[test]
fn a_drills_r_plane_clears_the_material_standing_over_the_hole() {
    const IN: f64 = 25.4;
    let hole = |standing: Option<drill::Standing>| Hole {
        at: v(0.0, 0.0),
        top: -0.296 * IN,
        depth: 0.704 * IN,
        diameter: Some(0.266 * IN),
        open_depth: 0.0,
        standing,
    };
    let stands = |top: f64| Some(drill::Standing { top: top * IN, skin: 0.01 * IN });
    let cycle = DrillCycle::Peck { peck: 2.0 };
    let start = |h: Hole| {
        let moves = drill::drill(&[h], cycle, 2.0 * IN, 0.1 * IN, 100.0).unwrap();
        moves
            .iter()
            .find_map(|m| if let MoveKind::Cycle { depth, retract, .. } = &m.kind { Some((m.to[2] / IN, depth / IN, retract / IN)) } else { None })
            .unwrap()
    };
    let near = |a: (f64, f64, f64), b: (f64, f64, f64)| (a.0 - b.0).abs() < 1e-9 && (a.1 - b.1).abs() < 1e-9 && (a.2 - b.2).abs() < 1e-9;
    assert!(near(start(hole(stands(0.0))), (-0.296, 0.704, 0.1)), "not cut");
    assert!(near(start(hole(stands(-0.29))), (-0.296, 0.704, -0.196)), "cut: only the reader's skin shows");
    assert!(near(start(hole(None)), (-0.296, 0.704, -0.196)), "nothing read");
    // A feed height thinner than the skin still never lands inside what may be there.
    assert!((hole(stands(-0.29)).r_plane(0.001 * IN) / IN + 0.29).abs() < 1e-9);
}

/// Finn's block (2026-12-22): fronts walking down a channel between two walls. Each front used to
/// step along the wall from the last one's end to its own line, head on into the uncut floor:
/// about 100 degrees engaged (the pass itself takes under 40), at a third of the feed. Eased onto
/// the pass past that step, the tool, measured on a grid of the floor, never bites like that.
#[test]
fn a_pass_across_a_channel_is_eased_in_at_the_wall_not_stepped_along_it() {
    let (r, ae, long) = (3.0, 0.6, 24.0);
    let feeds =
        Feeds { spindle_rpm: 8000.0, cutting: 1000.0, plunge: 300.0, ramp: 500.0, coolant: Coolant::Flood, feed_plane: None, light_cuts: 1.5, both_ways: false, link: None };
    // A channel 11 wide (5 of tool-centre floor), open at x = 0, its stock from there on.
    let tc = vec![region(rect(-r - 2.0, 0.0, long, 5.0), vec![])];
    let air = vec![region(rect(-r - 2.0, 0.0, -r - 0.01, 5.0), vec![])];
    let material = vec![region(rect(0.0, -r, long + r, 5.0 + r), vec![])];
    let entry = adaptive::Entry { from: 0.0, ramp_angle: None, helix_diameter: None, retract_height: 5.0, clearance_height: 15.0, radial_stock: 0.0 };
    let (moves, _) = adaptive::clear_level_air(
        &K,
        adaptive::Area::ToolCentre(&tc),
        Some(&material),
        Cutter { radius: r, centre_cutting: None, corner: 0.0 },
        -2.0,
        ae,
        &feeds,
        &entry,
        adaptive::FrontStyle::Sharp,
        Stop::NEVER,
        &|_| {},
        None,
        Some(&air),
    )
    .unwrap();
    // The stock on a grid of 0.05, cleared by the tool as it goes; how much of the tool's edge is
    // in it at each point of the path.
    let cell = 0.05;
    let (nx, ny) = (((long + r) / cell) as usize, ((5.0 + 2.0 * r) / cell) as usize);
    let mut stock = vec![true; nx * ny];
    let at = |i: usize, j: usize| v((i as f64 + 0.5) * cell, (j as f64 + 0.5) * cell - r);
    let mut bites = 0;
    let mut cut_length = 0.0;
    let step = 0.1;
    for p in cut_points_at(&moves, -2.0, step) {
        let edge = (0..180)
            .filter(|k| {
                let a = (*k as f64 * 2.0).to_radians();
                let q = v(p.x + (r - 0.08) * a.cos(), p.y + (r - 0.08) * a.sin());
                let (i, j) = (q.x / cell, (q.y + r) / cell);
                i >= 0.0 && j >= 0.0 && (i as usize) < nx && (j as usize) < ny && stock[j as usize * nx + i as usize]
            })
            .count() as f64
            * 2.0;
        if edge > 0.0 {
            cut_length += step;
        }
        if edge > 75.0 {
            bites += 1;
        }
        for j in 0..ny {
            for i in (((p.x - r) / cell).max(0.0) as usize)..((((p.x + r) / cell).max(0.0) as usize + 1).min(nx)) {
                if at(i, j).dist(p) <= r {
                    stock[j * nx + i] = false;
                }
            }
        }
    }
    let left = (0..nx * ny).filter(|k| stock[*k] && at(k % nx, k / nx).x < long).count() as f64 * cell * cell;
    assert!(left < 0.5, "{left} mm2 left");
    assert!(f64::from(bites) * step < 0.02 * cut_length, "{} bites in {cut_length:.0} mm", bites);
}

/// The fast moves of an adaptive that take metal, each with how many grid points (`CELL` apart)
/// it takes: the stock cut move by move, a move faster than any cut ([`adaptive::FEED_UP_MAX`]
/// over the cutting feed) taking nothing deeper than a grid step.
fn fast_moves_in_metal(
    moves: &[Move],
    levels: &[f64],
    r: f64,
    lo: Vec2,
    hi: Vec2,
    cutting: f64,
) -> Vec<([f64; 3], [f64; 3], solidcraft_cam_model::MoveRole, usize)> {
    const CELL: f64 = 0.1;
    let (nx, ny) = (((hi.x - lo.x) / CELL) as usize + 1, ((hi.y - lo.y) / CELL) as usize + 1);
    let mut bad = Vec::new();
    for &z in levels {
        let mut metal = vec![true; nx * ny];
        let mut at = [f64::NAN; 3];
        for m in moves {
            let from = at;
            if matches!(m.kind, MoveKind::Section { .. }) {
                continue;
            }
            at = m.to;
            if !matches!(m.kind, MoveKind::Linear | MoveKind::Arc { .. }) || (m.to[2] - z).abs() > 1e-9 {
                continue;
            }
            let level = (from[2] - z).abs() <= 1e-9;
            let fast = m.feed > adaptive::FEED_UP_MAX * cutting * (1.0 + 1e-9);
            let mut taken = 0;
            for q in if level { move_samples(from, m) } else { vec![v(m.to[0], m.to[1])] } {
                let row = |y: f64| (((y - lo.y) / CELL).max(0.0) as usize).min(ny);
                for j in row(q.y - r)..row(q.y + r + CELL) {
                    let dy = lo.y + j as f64 * CELL - q.y;
                    let mut take = |rr: f64, count: bool| {
                        let half = rr * rr - dy * dy;
                        if half <= 0.0 {
                            return;
                        }
                        let col = |x: f64| (((x - lo.x) / CELL).ceil().max(0.0) as usize).min(nx);
                        for c in &mut metal[j * nx..][col(q.x - half.sqrt())..col(q.x + half.sqrt())] {
                            taken += usize::from(count && *c);
                            *c = false;
                        }
                    };
                    if fast {
                        take(r - CELL, true);
                    }
                    take(r, false);
                }
            }
            if taken > 0 {
                bad.push((from, m.to, m.role, taken));
            }
        }
    }
    bad
}

/// A link (or an easing arc, or the clear side of a loop) at the link feed never touches metal
/// (row 39 of the SurfCAM comparison: 16 of 3,067 in did, 2026-12-22).
#[test]
fn nothing_faster_than_a_cut_takes_metal() {
    for (name, floor) in reference_floors() {
        for ae in [0.6, 1.0, 2.0] {
            let (moves, p) = adaptive_moves(&floor, ae);
            let bad = fast_moves_in_metal(&moves, &depth_levels(&p).unwrap(), 5.0, v(-25.0, -25.0), v(85.0, 55.0), 1000.0);
            assert!(bad.is_empty(), "{name} at {ae}: {} moves take metal, {:?}", bad.len(), &bad[..bad.len().min(4)]);
        }
    }
    // Round parts in open stock, the tool in from outside.
    let parts = [
        ("one", vec![region(rect(30.0, 10.0, 70.0, 40.0), vec![])]),
        ("boss", vec![region(circle(v(50.0, 25.0), 9.0), vec![])]),
        ("two", vec![region(rect(12.0, 14.0, 34.0, 36.0), vec![]), region(circle(v(68.0, 24.0), 11.0), vec![])]),
    ];
    for (name, regions) in parts {
        let geo = Geometry { regions, ..Default::default() };
        for load in [0.8, 2.0] {
            let mut o = outside_op(passes(0.0, -6.0, 6.0, 4.0));
            if let OperationKind::ThreeAxis(Strategy::Adaptive2d { optimal_load, .. }) = &mut o.kind {
                *optimal_load = load;
            }
            let tp = generate(&K, &setup(), &o, &tool(), &geo).unwrap();
            let bad = fast_moves_in_metal(&tp.moves, &[-6.0], 5.0, v(0.0, 0.0), v(100.0, 50.0), 1000.0);
            assert!(bad.is_empty(), "{name} at {load}: {} moves take metal, {:?}", bad.len(), &bad[..bad.len().min(4)]);
        }
    }
}

/// With the speed-up of light cuts off, nothing that takes metal runs faster than the typed feed
/// (SurfCAM row 39, 2026-12-23: 3,218 in ran at up to 1.5 times it and nothing said so); heavy
/// bites still slow down. On, some do run faster.
#[test]
fn light_cuts_hold_the_typed_feed_when_their_speed_up_is_off() {
    let geo = Geometry { regions: vec![region(circle(v(50.0, 25.0), 9.0), vec![])], ..Default::default() };
    let run = |speed_up: bool| {
        let mut o = outside_op(passes(0.0, -6.0, 6.0, 4.0));
        o.speed_up_light_cuts = speed_up;
        let feed = o.cutting_feed;
        (generate(&K, &setup(), &o, &tool(), &geo).unwrap().moves, feed)
    };
    // Moves over 1.5 times two thirds of the feed: over the typed feed itself.
    let over =
        |(moves, feed): &(Vec<Move>, f64)| fast_moves_in_metal(moves, &[-6.0], 5.0, v(0.0, 0.0), v(100.0, 50.0), feed / adaptive::FEED_UP_MAX).len();
    let (on, off) = (run(true), run(false));
    assert!(over(&on) > 10, "only {} light cuts sped up", over(&on));
    assert_eq!(over(&off), 0);
    let slowest = |(moves, _): &(Vec<Move>, f64)| {
        moves
            .iter()
            .filter(|m| {
                matches!(m.role, solidcraft_cam_model::MoveRole::Cut | solidcraft_cam_model::MoveRole::Auto)
                    && matches!(m.kind, MoveKind::Linear | MoveKind::Arc { .. })
            })
            .map(|m| m.feed)
            .fold(f64::INFINITY, f64::min)
    };
    assert_eq!(slowest(&on), slowest(&off), "heavy bites slow down either way");
}

mod open_chains {
    use super::*;
    use solidcraft_cam_toolpath::open_chain::{OpenChain, RunOut, edge_path, open_chain_passes};
    use solidcraft_cam_toolpath::probe::{Obstacle, ObstacleKind};

    /// The block 100 x 50 (the area), its front edge picked: the area lies left of the chain.
    fn front(outside: bool, on: bool) -> OpenChain {
        let r = region(rect(0.0, 0.0, 100.0, 50.0), vec![]);
        OpenChain { area: r, chain: vec![Seg2::Line { a: v(0.0, 0.0), b: v(100.0, 0.0) }], outside_area: outside, on }
    }

    fn stock_box() -> Option<face::Rect> {
        Some(([-5.0, -5.0], [105.0, 55.0]))
    }

    /// The cutting moves at `z`, as (from, to) in XY.
    fn cuts(moves: &[Move], z: f64) -> Vec<([f64; 2], [f64; 2], bool)> {
        let mut out = Vec::new();
        let mut at = [0.0; 3];
        for m in moves {
            let cutting = matches!(m.kind, MoveKind::Linear | MoveKind::Arc { .. });
            if cutting && (at[2] - z).abs() < 1e-9 && (m.to[2] - z).abs() < 1e-9 {
                out.push(([at[0], at[1]], [m.to[0], m.to[1]], matches!(m.kind, MoveKind::Arc { .. })));
            }
            at = m.to;
        }
        out
    }

    fn run(oc: &[OpenChain], lead: f64, part: &[&Obstacle]) -> (Vec<Move>, Vec<solidcraft_cam_model::Finding>) {
        run_passes(oc, lead, part, 1)
    }

    fn run_passes(oc: &[OpenChain], lead: f64, part: &[&Obstacle], stepovers: u32) -> (Vec<Move>, Vec<solidcraft_cam_model::Finding>) {
        run_leaving(oc, lead, part, stepovers, 0.0)
    }

    fn run_leaving(
        oc: &[OpenChain],
        lead: f64,
        part: &[&Obstacle],
        stepovers: u32,
        leave: f64,
    ) -> (Vec<Move>, Vec<solidcraft_cam_model::Finding>) {
        let mut p = passes(0.0, -10.0, 10.0, 1.0);
        p.lead_radius = lead;
        p.radial_stock_to_leave = leave;
        let run = RunOut { stock: stock_box(), part, whole_part: true, floor: -10.0 };
        open_chain_passes(
            &K,
            oc,
            Cutter { radius: 5.0, centre_cutting: None, corner: 0.0 },
            &p,
            stepovers,
            0,
            0.0,
            None,
            &run,
            None,
            None,
            false,
            None,
            &feeds(),
            Stop::NEVER,
        )
        .unwrap()
    }

    /// A part wall standing just past the chain's right end (where the climbing pass starts).
    fn wall_past_start() -> Obstacle {
        Obstacle {
            kind: ObstacleKind::Part,
            name: "part".into(),
            regions: vec![region(rect(106.0, -20.0, 108.0, 10.0), vec![])],
            bottom: -10.0,
            top: 0.0,
        }
    }

    pub(super) fn note_texts(findings: &[solidcraft_cam_model::Finding]) -> Vec<String> {
        findings.iter().filter_map(|f| if let FindingKind::Note { text, .. } = &f.kind { Some(text.clone()) } else { None }).collect()
    }

    fn near(a: [f64; 2], b: [f64; 2]) -> bool {
        (a[0] - b[0]).abs() < 1e-6 && (a[1] - b[1]).abs() < 1e-6
    }

    /// Edges picked on their own are led on and off like a loop, with a pointed tool and in a ball's
    /// steps. Beside a wall nobody picked the way on takes only what room there is.
    #[test]
    fn a_chamfer_on_an_open_edge_leads_on_and_off_and_keeps_off_a_wall_beside_its_end() {
        let made = |ball: bool, walled: bool, leads: bool| {
            let mut t = tool();
            t.diameter = 6.35;
            if ball {
                (t.kind, t.corner_radius) = (ToolKind::BallEndMill, 3.175);
            } else {
                (t.kind, t.tip_angle) = (ToolKind::ChamferMill, Some(PI / 2.0));
            }
            let s = Strategy::Chamfer2d {
                edges: vec![],
                width: 1.0,
                tip_offset: 0.5,
                leads: leads.then(|| Leads::for_tool(6.35)),
                profile: EdgeProfile::Chamfer,
                cusp: 0.0254,
                past_model: true,
                open_chain: true,
            };
            let mut oc = front(true, false);
            if walled {
                let at = [v(0.0, 0.0), v(100.0, 0.0), v(100.0, -30.0), v(130.0, -30.0), v(130.0, 50.0), v(0.0, 50.0)];
                oc.area = region(Loop2 { segs: (0..6).map(|i| Seg2::Line { a: at[i], b: at[(i + 1) % 6] }).collect() }, vec![]);
            }
            generate(&K, &setup(), &op(s), &t, &Geometry { open_chains: vec![oc], top: Some(0.0), ..Default::default() }).unwrap()
        };
        let low = |tp: &Toolpath| tp.moves.iter().map(|m| m.to[2]).fold(f64::INFINITY, f64::min);
        // Where the tool comes down from over the plate.
        let downs = |tp: &Toolpath| -> Vec<Vec2> {
            tp.moves.windows(2).filter(|w| w[0].to[2] > 0.0 && w[1].to[2] < 0.0).map(|w| v(w[1].to[0], w[1].to[1])).collect()
        };
        let arcs = |tp: &Toolpath, role| tp.moves.iter().filter(|m| m.role == role && matches!(m.kind, MoveKind::Arc { .. })).count();
        let radius = Leads::for_tool(6.35).radius;
        for ball in [false, true] {
            let (plain, led) = (made(ball, false, false), made(ball, false, true));
            assert_eq!(led.findings, plain.findings);
            let on_cut = downs(&plain).iter().map(|p| p.y).fold(f64::INFINITY, f64::min);
            assert!(!downs(&led).is_empty() && downs(&led).iter().all(|p| p.y < on_cut - radius + 1.5), "{:?}", downs(&led));
            assert!(arcs(&led, MoveRole::LeadIn) >= 1 && arcs(&led, MoveRole::LeadIn) == arcs(&led, MoveRole::LeadOut));
            // The same cut, the same depth: the ways on and off come no nearer the edge than it.
            assert!((low(&led) - low(&plain)).abs() < 1e-9);
            let nearest = |tp: &Toolpath| cut_points_at(&tp.moves, low(tp), 0.05).iter().map(|p| p.y).fold(f64::NEG_INFINITY, f64::max);
            assert!((nearest(&led) - nearest(&plain)).abs() < 1e-6, "{} {}", nearest(&led), nearest(&plain));

            let (plain, led) = (made(ball, true, false), made(ball, true, true));
            let right = |tp: &Toolpath| cut_points_at(&tp.moves, low(tp), 0.05).iter().map(|p| p.x).fold(f64::NEG_INFINITY, f64::max);
            assert!(right(&plain) < 100.0 && right(&led) <= right(&plain) + 1e-6, "ball {ball}: {} {}", right(&led), right(&plain));
            assert!(arcs(&led, MoveRole::LeadOut) >= 1);
        }
    }

    /// Whole holes picked with a run, Outside (Verify Vera on #577): each hole is cut inside, one the
    /// tool is too big for is left out red, and the run is cut as it was.
    #[test]
    fn holes_beside_an_open_chain_are_cut_inside_and_a_small_one_is_left_out() {
        let hole = |x: f64, r: f64| region(rect(x - r, 25.0 - r, x + r, 25.0 + r), vec![]);
        let s = Strategy::Contour2d {
            edges: vec![],
            passes: passes(0.0, -10.0, 10.0, 1.0),
            side: Side::Outside,
            stepovers: 1,
            finish_passes: 0,
            finish_stepover: 0.0,
            tabs: None,
            entry: None,
            open_chain: true,
            sides: vec![],
            spring_pass: false,
            full_passes: false,
            silhouette: None,
        };
        let made = |open: Vec<OpenChain>, openings: Vec<Region2>| {
            let geo = Geometry { open_chains: open, openings, ..Default::default() };
            generate(&K, &setup(), &op(s.clone()), &tool(), &geo).unwrap()
        };
        let left_out = |tp: &Toolpath| tp.findings.iter().filter(|f| matches!(f.kind, FindingKind::PickLeftOut { .. })).count();
        let r = tool().diameter / 2.0;
        let inside = |p: &[f64; 2]| p[1] > 25.0 - 12.0 + r - 1e-6 && p[1] < 25.0 + 12.0 - r + 1e-6 && (p[0] - 30.0).abs() < 12.0 - r + 1e-6;
        for (open, holes, runs, out) in
            [(vec![front(true, false)], vec![hole(30.0, 12.0), hole(70.0, 1.0)], true, 1), (vec![], vec![hole(30.0, 12.0)], false, 0)]
        {
            let tp = made(open, holes);
            assert_eq!(left_out(&tp), out, "{:?}", tp.findings);
            let ends: Vec<[f64; 2]> = cuts(&tp.moves, -10.0).iter().map(|c| c.1).collect();
            assert!(ends.iter().any(inside));
            assert_eq!(ends.iter().any(|p| p[1] < 0.0), runs);
            assert!(ends.iter().all(|p| inside(p) || p[1] <= -r + 1e-6), "{ends:?}");
        }
    }

    /// One wall of a 14 mm slot with a 10 mm tool (Verify Vera, 2026-12-23): a roughing pass 3 mm
    /// farther off has no room and is left out with a note, and the pass on the wall is still cut at
    /// every depth. With a finish the wall keeps its last pass alone at the bottom. A tool too big for
    /// the slot leaves the wall out in red.
    #[test]
    fn a_pass_with_no_room_beside_an_open_edge_is_left_out_and_the_rest_is_cut() {
        let slot = |width: f64| {
            let area = region(rect(0.0, 0.0, 100.0, width), vec![]);
            OpenChain { chain: vec![Seg2::Line { a: Vec2::new(0.0, 0.0), b: Vec2::new(100.0, 0.0) }], area, outside_area: false, on: false }
        };
        let made = |width: f64, stepovers: u32, finish: u32, by: f64| {
            let mut p = passes(0.0, -10.0, 5.0, 3.0);
            p.lead_radius = 0.0;
            let run = RunOut { stock: stock_box(), part: &[], whole_part: true, floor: -10.0 };
            open_chain_passes(
                &K,
                &[slot(width)],
                Cutter { radius: 5.0, centre_cutting: None, corner: 0.0 },
                &p,
                stepovers,
                finish,
                by,
                None,
                &run,
                None,
                None,
                false,
                None,
                &feeds(),
                Stop::NEVER,
            )
            .unwrap()
        };
        // Where the passes run along the wall, off it, at depth `z`.
        let offs = |moves: &[Move], z: f64| {
            let mut ys: Vec<f64> =
                cuts(moves, z).iter().filter(|(a, b, _)| (a[0] - b[0]).abs() > 50.0).map(|(a, _, _)| (a[1] * 1e6).round() / 1e6).collect();
            ys.dedup();
            ys
        };
        let noted = |f: &[solidcraft_cam_model::Finding]| {
            note_texts(f).iter().filter(|t| *t == solidcraft_cam_toolpath::open_chain::PASS_LEFT_OUT_NOTE).count()
        };
        let red = |f: &[solidcraft_cam_model::Finding]| f.iter().filter(|f| matches!(f.kind, FindingKind::PickLeftOut { .. })).count();

        let (moves, found) = made(30.0, 2, 0, 0.0);
        assert_eq!((offs(&moves, -5.0), offs(&moves, -10.0)), (vec![8.0, 5.0], vec![8.0, 5.0]));
        assert_eq!((noted(&found), red(&found)), (0, 0), "{found:?}");

        let (moves, found) = made(14.0, 2, 0, 0.0);
        assert_eq!((offs(&moves, -5.0), offs(&moves, -10.0)), (vec![5.0], vec![5.0]));
        assert_eq!((noted(&found), red(&found)), (1, 0), "{found:?}");

        // Only the finish fits: it goes down every depth, then once more at the bottom.
        let (moves, found) = made(14.0, 1, 1, 2.5);
        assert_eq!(offs(&moves, -5.0), vec![5.0]);
        assert_eq!(offs(&moves, -10.0), vec![5.0]);
        assert_eq!((noted(&found), red(&found)), (1, 0), "{found:?}");

        let (moves, found) = made(9.0, 2, 0, 0.0);
        assert!(moves.is_empty());
        assert_eq!((noted(&found), red(&found)), (0, 1), "{found:?}");
    }

    /// A whole outline picked beside a run, with tabs on (Verify Vera on #695): the outline keeps
    /// its tabs, and the run, which can't carry any, is named in red. A picked spot belongs to the
    /// nearer of the two, and so does a picked start.
    #[test]
    fn tabs_stay_on_an_outline_beside_an_open_chain_and_the_run_says_it_has_none() {
        let made = |placement: TabPlacement, entry: Option<[f64; 3]>| {
            let s = Strategy::Contour2d {
                edges: vec![],
                passes: passes(0.0, -10.0, 10.0, 1.0),
                side: Side::Outside,
                stepovers: 1,
                finish_passes: 0,
                finish_stepover: 0.0,
                tabs: Some(Tabs { placement, width: 6.0, height: 1.0, ramp: false }),
                entry,
                open_chain: true,
                sides: vec![],
                spring_pass: false,
                full_passes: false,
                silhouette: None,
            };
            // The outline stands well behind the run along Y 0.
            let regions = vec![region(rect(20.0, 100.0, 80.0, 140.0), vec![])];
            let geo = Geometry { open_chains: vec![front(true, false)], regions, ..Default::default() };
            generate(&K, &setup(), &op(s), &tool(), &geo).unwrap()
        };
        // Raised runs at the tabs' top, on the outline or on the run: one straight each (an even tab
        // also takes in a corner's arc).
        let over = |tp: &Toolpath, outline: bool| cuts(&tp.moves, -9.0).iter().filter(|c| !c.2 && (c.1[1] > 50.0) == outline).count();
        let red = |tp: &Toolpath| -> Vec<[f64; 3]> {
            tp.findings.iter().filter(|f| matches!(&f.kind, FindingKind::PickLeftOut { why, .. } if why.contains("tabs"))).map(|f| f.at).collect()
        };
        let even = made(TabPlacement::Even { count: 4 }, None);
        assert_eq!((over(&even, true), over(&even, false)), (4, 0), "{:?}", cuts(&even.moves, -9.0));
        assert_eq!(red(&even).len(), 1, "{:?}", even.findings);
        assert!(red(&even)[0][1].abs() < 1e-9, "at the run");

        let on_outline = made(TabPlacement::At { points: vec![[50.0, 140.0, 0.0]] }, Some([20.0, 120.0, 0.0]));
        assert_eq!((over(&on_outline, true), red(&on_outline).len()), (1, 0), "{:?}", on_outline.findings);
        assert!(!note_texts(&on_outline.findings).iter().any(|t| t.contains("start")), "{:?}", on_outline.findings);

        let on_run = made(TabPlacement::At { points: vec![[50.0, 0.0, 0.0]] }, Some([50.0, 0.0, 0.0]));
        assert_eq!((over(&on_run, true), over(&on_run, false)), (0, 0));
        assert!((red(&on_run)[0][0] - 50.0).abs() < 1e-9, "at the picked spot: {:?}", on_run.findings);
        assert!(note_texts(&on_run.findings).iter().any(|t| t.contains("picked start is not used")), "{:?}", on_run.findings);
    }

    /// Compensated at the control beside a run cut end to end: the loop round the outline has its
    /// G41/G42 leads, the run has none and says so. A run alone is named the same way.
    #[test]
    fn a_loop_beside_an_open_chain_is_compensated_and_the_run_is_named() {
        let made = |regions: Vec<Region2>| {
            let mut s = one_pass_contour(-10.0, 10.0, 0.0, Side::Outside);
            if let Strategy::Contour2d { open_chain, .. } = &mut s {
                *open_chain = true;
            }
            let geo = Geometry { open_chains: vec![front(true, false)], regions, ..Default::default() };
            generate(&K, &setup(), &comp_op(s, Compensation::Wear), &tool(), &geo).unwrap()
        };
        let named = |tp: &Toolpath| note_texts(&tp.findings).iter().filter(|t| t.contains("Open chain")).count();
        let both = made(vec![region(rect(20.0, 100.0, 80.0, 140.0), vec![])]);
        let spans = solidcraft_cam_model::compensation_spans(&both.moves).unwrap();
        assert_eq!(spans.len(), 1);
        assert!(both.moves[spans[0].lead_in..=spans[0].lead_out].iter().all(|m| m.to[1] > 50.0), "round the outline");
        assert_eq!(named(&both), 1, "{:?}", both.findings);
        let alone = made(vec![]);
        assert!(solidcraft_cam_model::compensation_spans(&alone.moves).unwrap().is_empty());
        assert_eq!(named(&alone), 1, "{:?}", alone.findings);
        assert!(solidcraft_cam_model::comp_left_off(&alone.findings));
    }

    /// Two whole bosses .3 in apart picked with a run, with a .394 in tool: they are cut round as one
    /// outline, so the pass round one never goes between them into the other (Verify Vera,
    /// 2026-12-23).
    #[test]
    fn bosses_closer_than_the_tool_beside_an_open_chain_are_not_cut_into() {
        let gap = 0.3 * 25.4;
        let bosses = [(20.0, 40.0), (40.0 + gap, 70.0)];
        let s = Strategy::Contour2d {
            edges: vec![],
            passes: passes(0.0, -10.0, 10.0, 1.0),
            side: Side::Outside,
            stepovers: 1,
            finish_passes: 0,
            finish_stepover: 0.0,
            tabs: None,
            entry: None,
            open_chain: true,
            sides: vec![],
            spring_pass: false,
            full_passes: false,
            silhouette: None,
        };
        let regions = bosses.iter().map(|(a, b)| region(rect(*a, 30.0, *b, 40.0), vec![])).collect();
        let geo = Geometry { open_chains: vec![front(true, false)], regions, ..Default::default() };
        let tp = generate(&K, &setup(), &op(s), &tool(), &geo).unwrap();
        let r = tool().diameter / 2.0;
        let c = cuts(&tp.moves, -10.0);
        assert!(c.iter().any(|c| c.1[1] > 40.0) && c.iter().any(|c| c.1[1] < 0.0), "both are cut: {c:?}");
        for (a, b) in bosses {
            let clear = |p: [f64; 2]| {
                let (dx, dy) = ((a - p[0]).max(p[0] - b).max(0.0), (30.0 - p[1]).max(p[1] - 40.0).max(0.0));
                dx * dx + dy * dy >= (r - 1e-6) * (r - 1e-6)
            };
            for m in &c {
                assert!(clear(m.0) && clear(m.1), "{m:?} is in the boss at {a}");
                // Along a straight side too (an arc's chord is nearer its corner than the arc).
                if (m.0[0] - m.1[0]).abs() < 1e-9 || (m.0[1] - m.1[1]).abs() < 1e-9 {
                    assert!(clear([(m.0[0] + m.1[0]) / 2.0, (m.0[1] + m.1[1]) / 2.0]), "{m:?}");
                }
            }
        }
    }

    /// The foot of a slot narrower than the tool picked with the front edge: the slot's edge is left
    /// out in red and the front is cut as it was alone.
    #[test]
    fn an_open_edge_the_tool_does_not_fit_beside_is_left_out_and_the_rest_cut() {
        let slot = OpenChain {
            area: region(rect(40.0, 0.0, 47.0, 50.0), vec![]),
            chain: vec![Seg2::Line { a: v(40.0, 50.0), b: v(40.0, 0.0) }],
            outside_area: false,
            on: false,
        };
        let (alone, _) = run(&[front(true, false)], 0.0, &[]);
        let left_out = |f: &solidcraft_cam_model::Finding| matches!(f.kind, FindingKind::PickLeftOut { .. });
        for oc in [[slot.clone(), front(true, false)], [front(true, false), slot.clone()]] {
            let (moves, findings) = run_passes(&oc, 0.0, &[], 1);
            assert_eq!(moves, alone);
            let at: Vec<[f64; 3]> = findings.iter().filter(|f| left_out(f)).map(|f| f.at).collect();
            assert_eq!(at, [[40.0, 50.0, -10.0]], "{findings:?}");
        }
        assert!(run(&[slot], 0.0, &[]).0.is_empty());
    }

    #[test]
    fn an_open_chain_is_cut_one_radius_off_on_the_air_side_climbing_and_runs_out_past_the_stock() {
        let (moves, findings) = run(&[front(true, false)], 0.0, &[]);
        assert!(findings.is_empty(), "{findings:?}");
        let c = cuts(&moves, -10.0);
        // Stock reaches 5 past each end; the tool runs a radius and 1 mm further: x 111 -> -11.
        // Climb with the metal above: the tool goes -X (metal on its right).
        let (first, last) = (c[0], c[c.len() - 1]);
        assert!(near(first.0, [111.0, -5.0]), "{c:?}");
        assert!(near(last.1, [-11.0, -5.0]), "{c:?}");
        assert!(c.iter().all(|s| (s.0[1] + 5.0).abs() < 1e-6 && (s.1[1] + 5.0).abs() < 1e-6), "{c:?}");
    }

    #[test]
    fn an_open_chain_on_the_edge_cuts_on_the_edge_itself() {
        let (moves, _) = run(&[front(true, true)], 0.0, &[]);
        let c = cuts(&moves, -10.0);
        assert!(near(c[0].0, [-11.0, 0.0]), "{c:?}");
        assert!(near(c[c.len() - 1].1, [111.0, 0.0]), "{c:?}");
    }

    #[test]
    fn an_open_chain_round_an_outside_corner_comes_round_it_on_an_arc() {
        let mut oc = front(true, false);
        oc.chain.push(Seg2::Line { a: v(100.0, 0.0), b: v(100.0, 50.0) });
        let (moves, _) = run(&[oc], 0.0, &[]);
        let c = cuts(&moves, -10.0);
        // Reversed for climb: from above the right side down round the corner and off left.
        assert!(near(c[0].0, [105.0, 61.0]), "{c:?}");
        assert!(near(c[c.len() - 1].1, [-11.0, -5.0]), "{c:?}");
        assert_eq!(c.iter().filter(|s| s.2).count(), 1, "{c:?}");
    }

    #[test]
    fn an_open_chain_leads_in_and_out_on_the_air_side() {
        let (moves, _) = run(&[front(true, false)], 2.0, &[]);
        let c = cuts(&moves, -10.0);
        assert!(c[0].2 && c[c.len() - 1].2, "{c:?}");
        // The lead starts 2 below and 2 right of the pass start (air side), ends on it.
        assert!(near(c[0].0, [113.0, -7.0]), "{c:?}");
        assert!(near(c[0].1, [111.0, -5.0]), "{c:?}");
        assert!(near(c[c.len() - 1].1, [-13.0, -7.0]), "{c:?}");
    }

    /// One 10 mm piece in the middle of the front edge: straight on would run 50 mm and more along
    /// edges nobody picked, so the pass curves off toward the air and out.
    #[test]
    fn a_short_edge_on_a_long_part_leaves_by_the_near_side_of_the_stock() {
        let mut oc = front(true, false);
        oc.chain = vec![Seg2::Line { a: v(45.0, 0.0), b: v(55.0, 0.0) }];
        let (moves, findings) = run(&[oc], 0.0, &[]);
        assert!(findings.is_empty(), "{findings:?}");
        let c = cuts(&moves, -10.0);
        // A quarter arc of the tool's radius and 1 mm (6) from each end of the piece to y -11,
        // where the tool is 1 mm clear of the stock (front at -5), and 1 mm straight out.
        assert!(near(c[0].0, [61.0, -12.0]) && near(c[c.len() - 1].1, [39.0, -12.0]), "{c:?}");
        assert_eq!(c.iter().filter(|s| s.2).count(), 2, "{c:?}");
        assert!(c.iter().all(|s| s.0[1] <= -5.0 + 1e-6 && s.1[1] <= -5.0 + 1e-6), "{c:?}");
    }

    /// A chamfer tool's centre along one edge, off it or over the part, runs from beside one end of
    /// the edge to beside the other, climbing.
    #[test]
    fn a_chamfer_along_one_edge_runs_from_end_to_end_beside_it() {
        for d in [1.0, 0.0, -1.0] {
            let segs = edge_path(&K, &front(true, false), d, Stop::NEVER).unwrap();
            let (a, b) = (segs[0].start(), segs[segs.len() - 1].end());
            assert!(near([a.x, a.y], [100.0, -d]) && near([b.x, b.y], [0.0, -d]), "{d}: {segs:?}");
        }
    }

    /// An edge that ends where the outline turns toward the tool: the centre stops with its radius at
    /// the top face off the next edge, not its offset, so that edge gets no nick. The open end, and a
    /// turn too slight to stop short of, stay as they are.
    #[test]
    fn a_chamfer_stops_short_of_the_next_edge_at_an_inside_corner() {
        use solidcraft_cam_toolpath::open_chain::off_next_edge;
        let (d, reach) = (1.27_f64, 1.397_f64);
        let most = (reach * reach - d * d).sqrt();
        for outside in [true, false] {
            let up = if outside { 1.0 } else { -1.0 };
            let ends = |corner: [f64; 2]| {
                // The part over the edge (or, inside an opening, under it), its outline counterclockwise.
                let mut pts =
                    vec![v(0.0, 0.0), v(60.0, 0.0), v(corner[0], -corner[1] * up), v(100.0, -20.0 * up), v(100.0, 50.0 * up), v(0.0, 50.0 * up)];
                let edge = Seg2::Line { a: v(0.0, 0.0), b: v(60.0, 0.0) };
                let chain = if outside { edge } else { edge.reversed() };
                if !outside {
                    pts.reverse();
                }
                let oc = OpenChain { area: region(Loop2::polygon(&pts), vec![]), chain: vec![chain], outside_area: true, on: false };
                let path = off_next_edge(&oc, edge_path(&K, &oc, d, Stop::NEVER).unwrap(), reach, most);
                let mut x = [path[0].start().x, path[path.len() - 1].end().x];
                x.sort_by(f64::total_cmp);
                x
            };
            let square = ends([60.0, 20.0]);
            assert!(square[0].abs() < 1e-6 && (square[1] - (60.0 - reach)).abs() < 1e-6, "{outside}: {square:?}");
            let slight = ends([99.0, 2.0]);
            assert!(slight[0].abs() < 1e-6 && slight[1] > 60.0 - 0.1, "{outside}: {slight:?}");
        }
    }

    /// Half of the front edge chamfered .03 in wide, the tip .05 in below it: the tool's round
    /// (radius .08 in at the top, its axis .05 in off the edge) reaches .0624 in past the end the
    /// edge goes on from, said in orange; the end at the corner has nothing past it.
    #[test]
    fn a_chamfer_that_stops_along_a_smooth_edge_says_how_far_its_round_reaches() {
        let mut t = tool();
        t.kind = ToolKind::ChamferMill;
        t.tip_angle = Some(std::f64::consts::FRAC_PI_2);
        let heights = chamfer::ChamferHeights { top: 0.0, retract: 2.5, clearance: 15.0 };
        let notes = |to: f64| {
            let mut oc = front(true, false);
            oc.chain = vec![Seg2::Line { a: v(0.0, 0.0), b: v(to, 0.0) }];
            let (_, found) =
                chamfer::chamfer_around(&K, &[], &[], &[oc], &t, 0.03 * 25.4, 0.05 * 25.4, heights, None, (None, None), &feeds(), Stop::NEVER).unwrap();
            found
        };
        assert!(notes(100.0).is_empty());
        let half = notes(50.0);
        let [solidcraft_cam_model::Finding { at, kind: FindingKind::Note { lengths, .. } }] = &half[..] else { panic!("{half:?}") };
        assert!((at[0] - 50.0).abs() < 1e-9 && (lengths[0] / 25.4 - 0.0624).abs() < 1e-4, "{half:?}");
    }

    /// A wall past the start that straight on would hit, with room to curve off before it.
    #[test]
    fn a_part_past_an_end_is_curved_away_from_where_there_is_room() {
        let mut wall = wall_past_start();
        wall.regions = vec![region(rect(112.0, -20.0, 114.0, 10.0), vec![])];
        let (moves, findings) = run(&[front(true, false)], 0.0, &[&wall]);
        assert!(findings.is_empty(), "{findings:?}");
        let c = cuts(&moves, -10.0);
        assert!(near(c[0].0, [106.0, -12.0]), "{c:?}");
        assert!(near(c[c.len() - 1].1, [-11.0, -5.0]), "{c:?}");
    }

    #[test]
    fn a_part_past_an_end_stops_the_pass_there_and_says_so() {
        let wall = Obstacle {
            kind: ObstacleKind::Part,
            name: "part".into(),
            regions: vec![region(rect(-8.0, -20.0, -6.0, 10.0), vec![])],
            bottom: -10.0,
            top: 0.0,
        };
        let (moves, findings) = run(&[front(true, false)], 0.0, &[&wall]);
        let c = cuts(&moves, -10.0);
        assert!(near(c[c.len() - 1].1, [0.0, -5.0]), "{c:?}");
        assert!(near(c[0].0, [111.0, -5.0]), "{c:?}");
        assert_eq!(findings.len(), 1, "{findings:?}");
    }

    #[test]
    fn a_pass_whose_start_the_part_stops_names_its_plunge_into_stock() {
        let wall = wall_past_start();
        let (moves, findings) = run(&[front(true, false)], 0.0, &[&wall]);
        let c = cuts(&moves, -10.0);
        assert!(near(c[0].0, [100.0, -5.0]), "{c:?}");
        let plunge: Vec<_> =
            findings.iter().filter(|f| matches!(&f.kind, FindingKind::Note { text, .. } if text.contains("straight down into stock"))).collect();
        assert_eq!(plunge.len(), 1, "{findings:?}");
        assert!(
            (plunge[0].at[0] - 100.0).abs() < 1e-6 && (plunge[0].at[1] + 5.0).abs() < 1e-6 && (plunge[0].at[2] + 10.0).abs() < 1e-6,
            "{plunge:?}"
        );
        // A stopped end where the pass lifts off is not a plunge.
        let wall_end = Obstacle { regions: vec![region(rect(-8.0, -20.0, -6.0, 10.0), vec![])], ..wall_past_start() };
        let (_, findings) = run(&[front(true, false)], 0.0, &[&wall_end]);
        assert!(!note_texts(&findings).iter().any(|t| t.contains("straight down")), "{findings:?}");
    }

    #[test]
    fn a_lead_arc_that_would_meet_the_part_is_left_out_and_named() {
        // The wall 1 mm off the tool at the chain end: the quarter arc swings 2 mm toward it.
        let wall = Obstacle { regions: vec![region(rect(106.0, -20.0, 108.0, 10.0), vec![])], ..wall_past_start() };
        let (moves, findings) = run(&[front(true, false)], 2.0, &[&wall]);
        let c = cuts(&moves, -10.0);
        // No lead in at the stopped start: the pass starts on the chain end; the far end keeps its arc.
        assert!(!c[0].2 && near(c[0].0, [100.0, -5.0]), "{c:?}");
        assert!(c[c.len() - 1].2, "{c:?}");
        let level = |findings: &[solidcraft_cam_model::Finding]| {
            findings
                .iter()
                .find(|f| matches!(&f.kind, FindingKind::Note { text, .. } if text.contains("lead arc")))
                .map(|f| f.kind.level())
        };
        // On the finished wall it can leave a mark; with stock left on the wall nobody has to look.
        assert_eq!(level(&findings), Some(solidcraft_cam_model::Level::Yellow), "{findings:?}");
        let (_, findings) = run_leaving(&[front(true, false)], 2.0, &[&wall], 1, 0.25);
        assert_eq!(level(&findings), Some(solidcraft_cam_model::Level::Quiet), "{findings:?}");
    }

    #[test]
    fn several_passes_on_the_edge_cut_one_pass_and_say_so() {
        let (moves, findings) = run_passes(&[front(true, true)], 0.0, &[], 3);
        let c = cuts(&moves, -10.0);
        assert!(c.iter().all(|s| s.0[1].abs() < 1e-6 && s.1[1].abs() < 1e-6), "{c:?}");
        assert_eq!(c.len(), 3, "one pass: run-in, edge, run-out {c:?}");
        assert!(note_texts(&findings).iter().any(|t| t.contains("One pass on the edge")), "{findings:?}");
    }
}

#[test]
fn the_passes_of_a_contour_run_on_into_each_other_at_one_depth() {
    // SurfCAM row 18 (2026-12-23): six passes a depth lifted and came straight down six times.
    let l = Loop2 {
        segs: [v(0.0, 0.0), v(60.0, 0.0), v(60.0, 25.0), v(25.0, 25.0), v(25.0, 60.0), v(0.0, 60.0)]
            .windows(2)
            .map(|w| Seg2::Line { a: w[0], b: w[1] })
            .chain([Seg2::Line { a: v(0.0, 60.0), b: v(0.0, 0.0) }])
            .collect(),
    };
    for (name, part, side, ramp, lead) in [
        ("round outside", circle(v(0.0, 0.0), 30.0), Side::Outside, None, 2.0),
        ("square outside", rect(0.0, 0.0, 60.0, 40.0), Side::Outside, None, 2.0),
        ("square outside, no lead", rect(0.0, 0.0, 60.0, 40.0), Side::Outside, None, 0.0),
        ("L outside", l, Side::Outside, None, 2.0),
        ("round inside", circle(v(0.0, 0.0), 45.0), Side::Inside, None, 2.0),
        ("square inside", rect(0.0, 0.0, 90.0, 80.0), Side::Inside, None, 2.0),
        ("round, ramped", circle(v(0.0, 0.0), 30.0), Side::Outside, Some(0.05), 2.0),
    ] {
        let regions = [region(part, vec![])];
        let cutter = Cutter { radius: 5.0, centre_cutting: None, corner: 0.0 };
        let p = Passes { lead_radius: lead, ramp_angle: ramp, ..passes(0.0, -6.0, 3.0, 4.0) };
        let (moves, found) = contour::contour_passes(&K, &regions, cutter, side, &p, 4, 0, 0.0, None, None, &feeds(), Stop::NEVER).unwrap();
        assert!(found.is_empty(), "{name}: {found:?}");
        for z in [-3.0, -6.0] {
            let at: Vec<usize> =
                (0..moves.len()).filter(|&i| moves[i].role == solidcraft_cam_model::MoveRole::Cut && (moves[i].to[2] - z).abs() < 1e-9).collect();
            let (first, last) = (at[0], at[at.len() - 1]);
            assert!(moves[first..=last].iter().all(|m| m.kind != MoveKind::Rapid && m.to[2] < z + 1e-9), "{name}: lifts at {z}");
            // Every pass is still cut the whole way round, and nothing nearer the part.
            let cut = cut_points_at(&moves, z, 0.05);
            for k in 0..4 {
                let ring = contour::centre_loops(&K, &regions, cutter, side, 4.0 * f64::from(k), Stop::NEVER).unwrap();
                for s in ring.loops.iter().flat_map(|lp| &lp.segs) {
                    let n = (s.length() / 0.5).ceil() as usize;
                    for q in (0..=n).map(|i| s.point_at(i as f64 / n as f64)) {
                        let off = cut.iter().map(|c| c.dist(q)).fold(f64::INFINITY, f64::min);
                        assert!(off < 0.06, "{name}: pass {k} at {z} misses {q:?} by {off}");
                    }
                }
            }
            let near = cut
                .iter()
                .map(|q| regions[0].outer.segs.iter().map(|s| s.distance_to(*q)).fold(f64::INFINITY, f64::min))
                .fold(f64::INFINITY, f64::min);
            assert!(near > 5.0 - 1e-6, "{name}: {near} from the wall");
        }
        // The turns between are arcs no tighter than half the tool.
        assert!(!moves.windows(2).any(|w| w[0].to[2] < 0.0 && w[1].kind == MoveKind::Rapid && w[1].to[2] < 0.0), "{name}");
    }
}

#[test]
fn a_contour_wall_starts_where_its_start_is_picked() {
    // Verify Vera, 2026-12-23: with no finish pass the last pass is the wall, and stepping into it
    // from the pass before moved its start off the point the person picked.
    let part = region(rect(0.0, 0.0, 60.0, 40.0), vec![]);
    let pick = v(30.0, 0.0);
    let p = Passes { lead_radius: 2.0, ..passes(0.0, -6.0, 3.0, 4.0) };
    let cutter = Cutter { radius: 5.0, centre_cutting: None, corner: 0.0 };
    let (moves, _) = contour::contour_passes(&K, &[part], cutter, Side::Outside, &p, 3, 0, 0.0, None, Some(pick), &feeds(), Stop::NEVER).unwrap();
    for z in [-3.0, -6.0] {
        // The lead-in's end is where the wall pass starts.
        let start = moves.windows(2).any(|w| {
            use solidcraft_cam_model::MoveRole;
            w[0].role == MoveRole::LeadIn
                && w[1].role == MoveRole::Cut
                && v(w[0].to[0], w[0].to[1]).dist(v(30.0, -5.0)) < 1e-6
                && (w[0].to[2] - z).abs() < 1e-9
        });
        assert!(start, "the wall at {z} does not start at the pick");
    }
}

#[test]
fn a_contour_lifts_over_a_pass_that_was_left_out() {
    // A big room and a small one joined by a 12 wide neck. 8 off the wall only the big room holds
    // the 10 mm tool, 4 off it both do but not the neck (left out: two loops), and the wall pass
    // goes round it all: 8 across at full depth, through what the pass left out never cut.
    let pts = [
        (0.0, 0.0),
        (60.0, 0.0),
        (60.0, 24.0),
        (80.0, 24.0),
        (80.0, 19.0),
        (102.0, 19.0),
        (102.0, 41.0),
        (80.0, 41.0),
        (80.0, 36.0),
        (60.0, 36.0),
        (60.0, 60.0),
        (0.0, 60.0),
    ];
    let area = region(Loop2::polygon(&pts.map(|(x, y)| v(x, y))), vec![]);
    let p = Passes { lead_radius: 0.0, ..passes(0.0, -3.0, 3.0, 4.0) };
    let cutter = Cutter { radius: 5.0, centre_cutting: None, corner: 0.0 };
    let (moves, found) = contour::contour_passes(&K, &[area], cutter, Side::Inside, &p, 3, 0, 0.0, None, None, &feeds(), Stop::NEVER).unwrap();
    assert!(open_chains::note_texts(&found).iter().any(|t| t.contains("1 contour pass left out")), "{found:?}");
    let entries = moves.windows(2).filter(|w| w[0].to[2] > -1.0 && (w[1].to[2] + 3.0).abs() < 1e-9).count();
    assert_eq!(entries, 2);
}

/// The outline through `p`, straight from each to the next.
fn poly(p: &[(f64, f64)]) -> Loop2 {
    let q: Vec<Vec2> = p.iter().map(|&(x, y)| v(x, y)).collect();
    Loop2 { segs: (0..q.len()).map(|i| Seg2::Line { a: q[i], b: q[(i + 1) % q.len()] }).collect() }
}

#[test]
fn an_adaptive_goes_round_a_wall_its_passes_ran_along_no_second_time() {
    // The Fusion comparison of 2026-12-23: with one or two passes of stock round the part, the
    // finish ring nearly doubled the length cut. Now a block takes as many laps as its stock is
    // passes thick, and the corners, which stand out farther than the sides: a square corner past
    // the round the tool's middle turns on is (sqrt(2) - 1) of what is behind it, r + the stock,
    // and is cut in passes across it. Under .6 of a lap for all of it (a lap more before). Every
    // bit of the wall is still cut.
    let r = tool().diameter / 2.0;
    let half_turns = |w: f64, h: f64| 2.0 * (w + h) + TAU * r;
    let block = |m: f64| region(rect(m, m, 100.0 - m, 50.0 - m), vec![]);
    for (margin, passes_taken) in [(2.0, 1.0), (4.0, 2.0), (3.5, 2.0), (8.0, 4.0)] {
        let picked = block(margin);
        let wall = half_turns(100.0 - 2.0 * margin, 50.0 - 2.0 * margin);
        let o = outside_op(passes(0.0, -3.0, 3.0, 0.0));
        let tp = generate(&K, &setup(), &o, &tool(), &Geometry { regions: vec![picked.clone()], ..Default::default() }).unwrap();
        let cuts = level_cuts(&tp.moves, -3.0);
        let cut: f64 = tp
            .moves
            .windows(2)
            .filter(|w| w[1].role == solidcraft_cam_model::MoveRole::Cut && w.iter().all(|m| (m.to[2] + 3.0).abs() < 1e-9))
            .map(|w| level_cuts(w, -3.0).iter().map(|s| s.length()).sum::<f64>())
            .sum();
        let most = passes_taken * half_turns(100.0, 50.0) + 0.6 * wall;
        assert!(cut <= most, "margin {margin}: {cut} over {most}");
        assert_eq!(wall_missed(&cuts, &picked, true, r), None, "margin {margin}");
    }
}

/// A point of the way round `picked`'s walls, for the middle of a tool of radius `r`, that no cut
/// runs along, looked for every .5 mm: on the picked side of the walls, or outside when `outside`.
/// One between two cuts so close together that no more than .0025 mm (.0001 in) stands at the wall
/// there is no miss.
fn wall_missed(cuts: &[Seg2], picked: &Region2, outside: bool, r: f64) -> Option<Vec2> {
    let edge: Vec<Seg2> = picked.loops().flat_map(|l| l.segs.iter().copied()).collect();
    let mut looked = 0;
    for s in &edge {
        let n = (s.length() / 0.5).ceil() as usize;
        for i in 0..=n {
            let t = i as f64 / n as f64;
            let (p, along) = match *s {
                Seg2::Line { a, b } => (a + (b - a) * t, b - a),
                Seg2::Arc { center, radius, start, sweep } => {
                    let a = start + sweep * t;
                    (center + v(a.cos(), a.sin()) * radius, v(-a.sin(), a.cos()))
                }
                _ => panic!("a wall of lines and arcs"),
            };
            let off = v(-along.y, along.x) * (1.0 / along.dist(v(0.0, 0.0)));
            // The tool's side of the wall, where another wall leaves it room.
            for c in [p + off * r, p - off * r] {
                if picked.contains(c) == outside || edge.iter().any(|e| e.distance_to(c) < r - 1e-9) {
                    continue;
                }
                looked += 1;
                let stands = || cuts.iter().map(|q| q.distance_to(p)).fold(f64::INFINITY, f64::min) - r;
                if cuts.iter().all(|q| q.distance_to(c) >= 1e-6) && stands() > 0.0025 {
                    return Some(c);
                }
            }
        }
    }
    assert!(looked > 100, "only {looked} points of the wall looked at");
    None
}

#[test]
fn an_adaptive_finishes_the_whole_wall_of_a_round_boss_and_of_a_pocket_with_an_island() {
    // The finish lap leaves out only wall a pass ran along: what is left of it and the passes
    // together still go all the way round, whatever the stock.
    let r = tool().diameter / 2.0;
    for radius in [23.0, 21.0, 19.5, 16.0] {
        let picked = region(circle(v(50.0, 25.0), radius), vec![]);
        let o = outside_op(passes(0.0, -3.0, 3.0, 0.0));
        let tp = generate(&K, &setup(), &o, &tool(), &Geometry { regions: vec![picked.clone()], ..Default::default() }).unwrap();
        assert_eq!(wall_missed(&level_cuts(&tp.moves, -3.0), &picked, true, r), None, "a boss of radius {radius}");
    }
    for island in [circle(v(50.0, 25.0), 6.0), rect(44.0, 21.0, 56.0, 29.0), circle(v(38.0, 25.0), 5.0)] {
        let picked = region(rect(15.0, 5.0, 85.0, 45.0), vec![island]);
        let passes = passes(0.0, -3.0, 3.0, 0.0);
        let o = op(Strategy::Adaptive2d {
            faces: vec![],
            passes,
            optimal_load: 2.0,
            from_outside: false,
            heavy_bite: Default::default(),
            rest: false,
            new_passes: false,
            corner_to_leave: None,
        });
        let tp = generate(&K, &setup(), &o, &tool(), &Geometry { regions: vec![picked.clone()], ..Default::default() }).unwrap();
        assert_eq!(wall_missed(&level_cuts(&tp.moves, -3.0), &picked, false, r), None, "{:?}", picked.holes);
    }
}

/// A point of stock 3 deep a tool of radius `r` could reach and `tp` leaves, looked for every
/// .4 mm: inside `picked`, or in the stock round it when `outside`.
fn left_standing(tp: &solidcraft_cam_model::Toolpath, picked: &Region2, outside: bool, r: f64) -> Option<Vec2> {
    left_standing_over(tp, picked, outside, r, 1e-6)
}

/// [`left_standing`], a skin up to `skin` thick not counted.
fn left_standing_over(tp: &solidcraft_cam_model::Toolpath, picked: &Region2, outside: bool, r: f64, skin: f64) -> Option<Vec2> {
    let cuts = level_cuts(&tp.moves, -3.0);
    let edge: Vec<Seg2> = picked.loops().flat_map(|l| l.segs.iter().copied()).collect();
    // Where the tool's centre may go: on the floor and its radius off every wall.
    let free = |c: Vec2| picked.contains(c) != outside && edge.iter().all(|s| s.distance_to(c) >= r - 1e-6);
    // Stock no centre reaches (an inside corner) stays.
    let reached = |p: Vec2| {
        (0..72).any(|a| {
            let a = f64::from(a) * 5f64.to_radians();
            (0..=5).any(|d| free(p + v(a.cos(), a.sin()) * (r * f64::from(d) / 5.0)))
        })
    };
    let step = 0.4;
    let (w, h) = if outside { (100.0, 50.0) } else { (100.0, 90.0) };
    (0..(w / step) as usize)
        .flat_map(|i| (0..(h / step) as usize).map(move |j| v((i as f64 + 0.5) * step, (j as f64 + 0.5) * step)))
        .find(|&p| picked.contains(p) != outside && !cuts.iter().any(|s| s.distance_to(p) <= r + skin) && reached(p))
}

#[test]
fn a_heavy_adaptive_load_leaves_no_stock_standing() {
    // George's side load of .600 in on a .75 in tool is 1.6 of the tool's radius. Past the radius,
    // passes meeting at a corner of the stock can leave a post between them: before the fronts were
    // made narrower there, the step below left 19 mm2 at 1.5 and the L a post at (19.1, 79.9). At
    // 1.0 the two passes meeting along the middle of the stock beside the round part left 43 mm2:
    // the thin strip they took with them made them reach farther than the tool.
    let r = tool().diameter / 2.0;
    let ell = poly(&[(0.0, 0.0), (100.0, 0.0), (100.0, 40.0), (40.0, 40.0), (40.0, 90.0), (0.0, 90.0)]);
    let step = poly(&[(25.0, 5.0), (75.0, 5.0), (75.0, 20.0), (50.0, 20.0), (50.0, 45.0), (25.0, 45.0)]);
    let cases = [
        ("L", ell, false, 1.5),
        ("square", rect(0.0, 0.0, 80.0, 60.0), false, 1.6),
        ("outside a step", step.clone(), true, 1.5),
        ("outside a step", step, true, 1.6),
        ("outside a round", circle(v(50.0, 25.0), 16.0), true, 1.0),
    ];
    let jobs: Vec<_> = cases
        .into_iter()
        .map(|(name, outline, outside, load)| {
            std::thread::spawn(move || {
                let mut o = outside_op(passes(0.0, -3.0, 3.0, 4.0));
                if let solidcraft_cam_model::OperationKind::ThreeAxis(Strategy::Adaptive2d { optimal_load, from_outside, .. }) = &mut o.kind {
                    *optimal_load = load * r;
                    *from_outside = outside;
                }
                let picked = region(outline, vec![]);
                let tp = generate(&K, &setup(), &o, &tool(), &Geometry { regions: vec![picked.clone()], ..Default::default() }).unwrap();
                let left = left_standing(&tp, &picked, outside, r);
                assert!(left.is_none(), "{name} at {load} of the radius: stock left standing at {left:?}");
            })
        })
        .collect();
    for job in jobs {
        job.join().unwrap();
    }
}

/// The trial switch of 2D Adaptive: closed and open pockets, with islands and round a part, come out
/// cleared at both depths with the tool's edge never past a wall, and by other moves than today's.
#[test]
fn the_new_adaptive_passes_clear_what_todays_do_and_stay_off_the_part() {
    let r = tool().diameter / 2.0;
    let step = poly(&[(25.0, 5.0), (75.0, 5.0), (75.0, 20.0), (50.0, 20.0), (50.0, 45.0), (25.0, 45.0)]);
    let cases = [
        ("closed", region(rect(15.0, 5.0, 85.0, 45.0), vec![]), false),
        ("closed, island", region(rect(15.0, 5.0, 85.0, 45.0), vec![circle(v(50.0, 25.0), 6.0)]), false),
        ("L", region(poly(&[(0.0, 0.0), (100.0, 0.0), (100.0, 40.0), (40.0, 40.0), (40.0, 90.0), (0.0, 90.0)]), vec![]), false),
        ("round boss", region(circle(v(50.0, 25.0), 16.0), vec![]), true),
        ("step", region(step, vec![]), true),
    ];
    let jobs: Vec<_> = cases
        .into_iter()
        .map(|(name, picked, outside)| {
            std::thread::spawn(move || {
                let made = |trial: bool| {
                    let mut o = outside_op(passes(0.0, -6.0, 3.0, 4.0));
                    if let solidcraft_cam_model::OperationKind::ThreeAxis(Strategy::Adaptive2d { new_passes, from_outside, optimal_load, .. }) =
                        &mut o.kind
                    {
                        (*new_passes, *from_outside, *optimal_load) = (trial, outside, 1.5);
                    }
                    generate(&K, &setup(), &o, &tool(), &Geometry { regions: vec![picked.clone()], ..Default::default() }).unwrap()
                };
                let (new, old) = (made(true), made(false));
                assert_ne!(new.moves, old.moves, "{name}");
                assert!(
                    !new.findings.iter().any(|f| matches!(&f.kind, FindingKind::Note { text, .. } if text.contains("new Adaptive"))),
                    "{name}: {:?}",
                    new.findings
                );
                // They leave up to .0006 in on a wall.
                let left = left_standing_over(&new, &picked, outside, r, 0.0165);
                assert!(left.is_none(), "{name}: stock left standing at {left:?}");
                for z in [-3.0, -6.0] {
                    let cuts = level_cuts(&new.moves, z);
                    assert!(!cuts.is_empty(), "{name}: nothing at {z}");
                    for p in cuts.iter().flat_map(|s| (0..=4).map(move |k| s.point_at(f64::from(k) / 4.0))) {
                        let off = picked.loops().flat_map(|l| l.segs.iter()).map(|s| s.distance_to(p)).fold(f64::INFINITY, f64::min);
                        // Fitted arcs come within .0001 in.
                        assert!(off >= r - 2.54e-3 && picked.contains(p) != outside, "{name}: into the part at {p:?}, {off} off");
                    }
                }
            })
        })
        .collect();
    for job in jobs {
        job.join().unwrap();
    }
}

/// The kernel, refusing every region boolean from the `after`th on for `of` of them.
struct Refusing {
    asked: std::sync::atomic::AtomicUsize,
    /// How many more times it says where a point lies before it refuses once.
    place: std::sync::atomic::AtomicUsize,
    after: usize,
    of: usize,
}

impl Backend for Refusing {
    type Form = <Solidcore as Backend>::Form;
    type Error = <Solidcore as Backend>::Error;
    const ID: solidcraft_kernel_api::BackendId = <Solidcore as Backend>::ID;
    fn version(&self) -> &'static str {
        K.version()
    }
    fn supports(&self, op: solidcraft_kernel_api::OpKind) -> solidcraft_kernel_api::Support {
        K.supports(op)
    }
    fn import(&self, record: &solidcraft_kernel_api::record::brep::Brep) -> Result<Self::Form, Self::Error> {
        K.import(record)
    }
    fn export(&self, form: &Self::Form) -> Result<solidcraft_kernel_api::Exported, Self::Error> {
        K.export(form)
    }
}

type Refused = <Refusing as Backend>::Error;
type RefusingForm = <Refusing as Backend>::Form;

impl Regions for Refusing {
    fn region_boolean(&self, a: &[Region2], b: &[Region2], op: solidcraft_kernel_api::BoolOp, tolerance: f64) -> Result<Vec<Region2>, Refused> {
        let n = self.asked.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        // No tolerance at all is refused.
        K.region_boolean(a, b, op, if n >= self.after && n < self.after + self.of { f64::NAN } else { tolerance })
    }
    fn offset_loop(&self, lp: &Loop2, distance: f64) -> Result<Vec<Option<Seg2>>, Refused> {
        K.offset_loop(lp, distance)
    }
    fn region_place(&self, region: &Region2, p: Vec2) -> Result<RegionPlace, Refused> {
        if self.place.fetch_sub(1, std::sync::atomic::Ordering::Relaxed) == 0 {
            // No tolerance at all is refused.
            K.region_boolean(std::slice::from_ref(region), &[], solidcraft_kernel_api::BoolOp::Union, f64::NAN)?;
        }
        K.region_place(region, p)
    }
    fn region_reach_lower(&self, region: &Region2, from: Vec2, along: solidcraft_kernel_api::PlaneDirection) -> Option<f64> {
        K.region_reach_lower(region, from, along)
    }
    fn planar_faces_on(
        &self,
        body: &RefusingForm,
        plane: &solidcraft_kernel_api::Plane,
        tolerance: f64,
    ) -> Result<Vec<solidcraft_kernel_api::PlanarFaceOn>, Refused> {
        K.planar_faces_on(body, plane, tolerance)
    }
    fn plane_section_regions(&self, body: &RefusingForm, plane: &solidcraft_kernel_api::Plane, tolerance: f64) -> Result<Vec<Region2>, Refused> {
        K.plane_section_regions(body, plane, tolerance)
    }
    fn parallel_faces(&self, body: &RefusingForm, plane: &solidcraft_kernel_api::Plane) -> Result<solidcraft_kernel_api::ParallelFaces, Refused> {
        K.parallel_faces(body, plane)
    }
    fn regions_overlap(&self, a: &Region2, b: &Region2, eps: f64) -> Option<bool> {
        K.regions_overlap(a, b, eps)
    }
}

#[test]
fn a_heavy_adaptive_load_the_kernel_refuses_partway_names_what_it_leaves() {
    // When the kernel refuses a front, the fronts go back to an earlier one and on from there
    // (Verify Vera, 2026-12-23): that front too must leave no post, or the spot is named. Refused
    // here at every place the kernel is asked, outside the step at loads round George's 1.6 of the
    // radius (most of the plan is worked out without asking it).
    let r = tool().diameter / 2.0;
    let step = poly(&[(25.0, 5.0), (75.0, 5.0), (75.0, 20.0), (50.0, 20.0), (50.0, 45.0), (25.0, 45.0)]);
    let jobs: Vec<_> = [1.2, 1.4, 1.6, 1.8]
        .map(|load| {
            let picked = region(step.clone(), vec![]);
            std::thread::spawn(move || {
                let mut refused = 0;
                for after in 0..24 {
                    let mut o = outside_op(passes(0.0, -3.0, 3.0, 4.0));
                    if let solidcraft_cam_model::OperationKind::ThreeAxis(Strategy::Adaptive2d { optimal_load, .. }) = &mut o.kind {
                        *optimal_load = load * r;
                    }
                    let kernel = Refusing { asked: 0.into(), place: usize::MAX.into(), after, of: 12 };
                    let geo = Geometry { regions: vec![picked.clone()], ..Default::default() };
                    let made = generate(&kernel, &setup(), &o, &tool(), &geo);
                    if kernel.asked.load(std::sync::atomic::Ordering::Relaxed) <= after {
                        break;
                    }
                    let Ok(tp) = made else { continue };
                    refused += 1;
                    let named = tp.findings.iter().any(|f| match &f.kind {
                        FindingKind::Unreached | FindingKind::NotMade { .. } => true,
                        FindingKind::Note { text, .. } => text == adaptive::POST_UNMEASURED_NOTE,
                        _ => false,
                    });
                    assert!(
                        named || left_standing(&tp, &picked, true, r).is_none(),
                        "load {load}, refused after {after}: stock left and not named: {:?}",
                        tp.findings
                    );
                }
                refused
            })
        })
        .into_iter()
        .collect();
    let refused: usize = jobs.into_iter().map(|j| j.join().unwrap()).sum();
    assert!(refused > 6, "the kernel was only made to refuse {refused} times");
}

#[test]
fn a_post_left_standing_is_named_at_its_spot() {
    // A post no narrower front got rid of is a red spot, one that could not be measured is said.
    let floor = [region(rect(0.0, 0.0, 60.0, 40.0), vec![])];
    let cutter = Cutter { radius: 5.0, centre_cutting: None, corner: 0.0 };
    let mut plan = adaptive::plan_with(&K, &floor, cutter, 0.0, 8.0, None, adaptive::FrontStyle::Sharp, Stop::NEVER).unwrap();
    let before = adaptive::findings(&K, &floor, &plan, 5.0, 8.0, -3.0, Stop::NEVER).unwrap();
    assert!(!before.iter().any(|f| f.kind == FindingKind::Unreached));
    plan.pieces[0].fronts[0].post = Some(adaptive::Post::Standing(v(20.0, 10.0)));
    plan.pieces[0].fronts[1].post = Some(adaptive::Post::Unmeasured(v(30.0, 12.0)));
    let after = adaptive::findings(&K, &floor, &plan, 5.0, 8.0, -3.0, Stop::NEVER).unwrap();
    assert!(after.iter().any(|f| f.kind == FindingKind::Unreached && f.at == [20.0, 10.0, -3.0]), "{after:?}");
    assert!(after.iter().any(|f| f.at == [30.0, 12.0, -3.0] && f.kind == FindingKind::note(adaptive::POST_UNMEASURED_NOTE, &[])), "{after:?}");
}

#[test]
fn an_open_contour_runs_out_past_pieces_that_overlap() {
    // The run-outs are held off the part's prisms, whose pieces may overlap (a face's box over the
    // section beside it): the booleans refuse those, and the whole open contour was lost with them
    // (George's bar, 2026-12-23). One body stands in the way of the right end, in two pieces.
    use solidcraft_cam_toolpath::open_chain::OpenChain;
    let block = region(rect(0.0, 0.0, 100.0, 50.0), vec![]);
    let chain = vec![Seg2::Line { a: v(0.0, 0.0), b: v(100.0, 0.0) }];
    let mut post = other_part("Post", [104.0, -30.0, -20.0], [130.0, 20.0, 0.0]);
    post.regions = vec![region(rect(104.0, -30.0, 120.0, 20.0), vec![]), region(rect(110.0, -30.0, 130.0, 20.0), vec![])];
    let make = |obstacles: Vec<Obstacle>| {
        let geo = Geometry {
            open_chains: vec![OpenChain { area: block.clone(), chain: chain.clone(), outside_area: true, on: false }],
            obstacles,
            ..Default::default()
        };
        let mut s = contour_outside(passes(0.0, -5.0, 5.0, 4.0));
        if let Strategy::Contour2d { open_chain, .. } = &mut s {
            *open_chain = true;
        }
        generate(&no_booleans(), &setup(), &op(s), &tool(), &geo).unwrap()
    };
    let r = tool().diameter / 2.0;
    let cuts =
        |t: &Toolpath| t.moves.iter().filter(|m| m.kind != MoveKind::Rapid && m.to[2] < -4.9).map(|m| m.to[0]).fold(f64::NEG_INFINITY, f64::max);
    assert!(cuts(&make(Vec::new())) > 100.0 + r, "nothing in the way");
    let held = make(vec![post]);
    let near = nearest_below(&held, [104.0, -30.0, -20.0], [130.0, 20.0, 0.0]);
    assert!(near.is_finite() && near >= 4.0 - 0.02, "{near} from the post");
}

/// The form says when a tool is too big for the picks before anything is made (values that follow,
/// 2026-12-23): the inside corners it can't reach into, a neck it can't pass, and no room at all.
#[test]
fn a_tool_too_big_for_a_corner_or_a_pocket_is_found() {
    use solidcraft_cam_toolpath::fit::{ToolFit, tool_fit};
    // Widths to the thousandth of a millimetre they are measured to.
    let fit = |r: &[Region2], side: Side, radius: f64, stock: f64, open: &[Seg2]| {
        let f = tool_fit(&K, r, side, radius, stock, open, Stop::NEVER).unwrap();
        let near = |x: Option<(usize, f64)>| x.map(|(n, w)| (n, (w * 100.0).round() / 100.0));
        ToolFit { shut: near(f.shut), necked: near(f.necked), ..f }
    };
    let inside = |r: &Region2, radius: f64, stock: f64| fit(std::slice::from_ref(r), Side::Inside, radius, stock, &[]);
    let round = |r: f64| {
        let (w, h) = (60.0, 40.0);
        let arc = |c: Vec2, start: f64| Seg2::Arc { center: c, radius: r, start, sweep: PI / 2.0 };
        let line = |a: Vec2, b: Vec2| Seg2::Line { a, b };
        region(
            Loop2 {
                segs: vec![
                    line(v(r, 0.0), v(w - r, 0.0)),
                    arc(v(w - r, r), -PI / 2.0),
                    line(v(w, r), v(w, h - r)),
                    arc(v(w - r, h - r), 0.0),
                    line(v(w - r, h), v(r, h)),
                    arc(v(r, h - r), PI / 2.0),
                    line(v(0.0, h - r), v(0.0, r)),
                    arc(v(r, r), PI),
                ],
            },
            vec![],
        )
    };
    let one = ToolFit { pockets: 1, ..Default::default() };
    let sharp = |n: usize| ToolFit { sharp: n, cornered: 1, ..one };
    assert_eq!(inside(&round(3.0), 6.0, 0.0), ToolFit { tight: Some((4, 3.0)), cornered: 1, ..one });
    assert_eq!(inside(&round(6.35), 6.35, 0.0), one, "a .250 corner takes a .500 tool");
    assert_eq!(inside(&round(6.35), 6.35, 0.254), ToolFit { tight: Some((4, 6.35)), cornered: 1, ..one }, "not with stock left");
    let square = region(rect(0.0, 0.0, 60.0, 40.0), vec![]);
    assert_eq!(inside(&square, 1.0, 0.0), sharp(4));
    // Open to the right, the tool runs out: two corners, and only the walls' width counts.
    let right = Seg2::Line { a: v(60.0, 0.0), b: v(60.0, 40.0) };
    assert_eq!(fit(std::slice::from_ref(&square), Side::Inside, 1.0, 0.0, &[right]), sharp(2));
    let step = region(rect(0.0, 0.0, 8.0, 40.0), vec![]);
    let out = Seg2::Line { a: v(8.0, 0.0), b: v(8.0, 40.0) };
    assert_eq!(inside(&step, 5.0, 0.0).shut, Some((1, 8.0)), "between two walls");
    assert_eq!(fit(std::slice::from_ref(&step), Side::Inside, 5.0, 0.0, &[out]), sharp(2), "off its open side");
    // A plain pocket too narrow all over: how wide it is, and no word of its corners.
    let narrow = region(rect(0.0, 100.0, 60.0, 109.52), vec![]);
    assert_eq!(inside(&narrow, 6.35, 0.0), ToolFit { shut: Some((1, 9.52)), ..one });
    assert_eq!(inside(&narrow, 4.7, 0.254).shut, Some((1, 9.52)), "it fits only without the stock left");
    // An hourglass: both ends take the tool, the 6 mm between them does not.
    let pts = [
        (0.0, 0.0),
        (20.0, 0.0),
        (20.0, 7.0),
        (40.0, 7.0),
        (40.0, 0.0),
        (60.0, 0.0),
        (60.0, 20.0),
        (40.0, 20.0),
        (40.0, 13.0),
        (20.0, 13.0),
        (20.0, 20.0),
        (0.0, 20.0),
    ];
    let glass = region(Loop2::polygon(&pts.map(|(x, y)| v(x, y))), vec![]);
    assert_eq!(inside(&glass, 5.0, 0.0), ToolFit { necked: Some((1, 6.0)), ..sharp(8) });
    assert_eq!(inside(&glass, 2.0, 0.0), sharp(8));
    // Round an island 10 mm from one wall and more from the others.
    let island = region(rect(0.0, 0.0, 60.0, 50.0), vec![rect(20.0, 10.0, 40.0, 30.0)]);
    assert_eq!(inside(&island, 4.0, 0.0), sharp(4), "the island's own corners stand out");
    assert_eq!(inside(&island, 6.0, 0.0).necked, Some((1, 10.0)));
    // Several pockets are counted.
    let all = fit(&[square, narrow, round(15.0)], Side::Inside, 6.35, 0.0, &[]);
    assert_eq!(all, ToolFit { pockets: 3, shut: Some((1, 9.52)), sharp: 4, cornered: 1, ..one });
    // Round the outside of a part only the inside corner of its notch counts.
    let pts = [(0.0, 0.0), (60.0, 0.0), (60.0, 20.0), (30.0, 20.0), (30.0, 40.0), (0.0, 40.0)];
    let ell = region(Loop2::polygon(&pts.map(|(x, y)| v(x, y))), vec![]);
    assert_eq!(fit(&[ell], Side::Outside, 5.0, 0.0, &[]), sharp(1));
    // A round hole has no corner, whatever the tool.
    assert_eq!(inside(&region(circle(v(0.0, 0.0), 10.0), vec![]), 9.0, 0.0), one);
}

/// What the links between a level's passes take of the stock: the links' whole length at depth, how
/// much of it cuts more than a sliver, the longest such stretch in one go, and how much of the
/// passes meets nothing (mm).
struct LinkCuts {
    links: f64,
    cutting: f64,
    longest: f64,
    air: f64,
}

/// [`LinkCuts`] of a path with a tool of radius `r`, every move cutting a grid of `stock`
/// `[x0, y0, x1, y1]` in the order written.
fn link_cuts(tp: &Toolpath, stock: [f64; 4], r: f64) -> LinkCuts {
    const CELL: f64 = 0.2;
    let (nx, ny) = (((stock[2] - stock[0]) / CELL) as usize, ((stock[3] - stock[1]) / CELL) as usize);
    let mut left: std::collections::BTreeMap<i64, Vec<bool>> = Default::default();
    let mut out = LinkCuts { links: 0.0, cutting: 0.0, longest: 0.0, air: 0.0 };
    let mut run = 0.0;
    for w in tp.moves.windows(2) {
        let (a, m) = (w[0].to, &w[1]);
        if matches!(m.kind, MoveKind::Rapid | MoveKind::Section { .. }) || m.to[2] > -0.01 || (a[2] - m.to[2]).abs() > 1e-6 {
            run = 0.0;
            continue;
        }
        let grid = left.entry((m.to[2] * 1000.0).round() as i64).or_insert_with(|| vec![true; nx * ny]);
        let len = move_length(a, m);
        let n = (len / 0.4).ceil().max(1.0) as usize;
        for k in 1..=n {
            let t = k as f64 / n as f64;
            let p = match &m.kind {
                MoveKind::Arc { center, ccw, .. } => {
                    let from = v(a[0] - center[0], a[1] - center[1]);
                    let mut sweep = (m.to[1] - center[1]).atan2(m.to[0] - center[0]) - from.y.atan2(from.x);
                    if *ccw && sweep <= 1e-9 {
                        sweep += TAU;
                    } else if !*ccw && sweep >= -1e-9 {
                        sweep -= TAU;
                    }
                    let at = from.y.atan2(from.x) + sweep * t;
                    v(center[0] + from.length() * at.cos(), center[1] + from.length() * at.sin())
                }
                _ => v(a[0] + (m.to[0] - a[0]) * t, a[1] + (m.to[1] - a[1]) * t),
            };
            let cell = |x: f64, lo: f64, most: usize| (((x - lo) / CELL).max(0.0) as usize).min(most);
            let mut cut = 0;
            for j in cell(p.y - r, stock[1], ny)..cell(p.y + r + CELL, stock[1], ny) {
                for i in cell(p.x - r, stock[0], nx)..cell(p.x + r + CELL, stock[0], nx) {
                    let q = v(stock[0] + (i as f64 + 0.5) * CELL, stock[1] + (j as f64 + 0.5) * CELL);
                    if q.dist(p) < r && std::mem::take(&mut grid[j * nx + i]) {
                        cut += 1;
                    }
                }
            }
            let step = len / n as f64;
            let wide = cut as f64 * CELL * CELL / step.max(1e-6);
            if m.role == solidcraft_cam_model::MoveRole::Link {
                out.links += step;
                run = if wide > 0.2 * r { run + step } else { 0.0 };
                out.cutting += if wide > 0.2 * r { step } else { 0.0 };
                out.longest = out.longest.max(run);
            } else {
                run = 0.0;
                out.air += if wide < 0.01 * r { step } else { 0.0 };
            }
        }
    }
    out
}

/// Every arc starts and ends on one circle: a move written from the wrong place breaks it.
fn arcs_stand(tp: &Toolpath) {
    for w in tp.moves.windows(2) {
        if let MoveKind::Arc { center, .. } = &w[1].kind {
            let [a, b] = [w[0].to, w[1].to].map(|p| v(p[0], p[1]).dist(v(center[0], center[1])));
            assert!((a - b).abs() < 1e-6, "an arc from {:?} to {:?} about {center:?}: {a} and {b}", w[0].to, w[1].to);
        }
    }
}

/// A link back to a pass's start never runs along metal still to cut. Along the back wall of a part
/// the way back took the last pass the wrong way round and the pass after it cut air (Toolpath
/// Theo, 2026-12-23: 58.6 of 60 mm in one link, 188 of 214 mm on the longer part). Off the floor
/// cut before it, a link is a step into its pass, no longer than the tool is wide.
#[test]
fn adaptive_2d_links_do_not_cut_the_pass_they_go_back_for() {
    let r = 5.0;
    for (len, over, load) in [(60.0, 10.0, 4.0), (60.0, 17.0, 4.0), (200.0, 17.0, 7.5)] {
        let mut p = passes(0.0, -1.25, 1.25, 4.0);
        p.clearance_height = 25.0;
        let stock = [-0.5, -0.5, len + 0.5, 40.0 + over];
        let mut su = setup();
        su.stock = Stock::Box { min: [stock[0], stock[1], -20.0], max: [stock[2], stock[3], 0.0], tenon: None };
        let part = Geometry { regions: vec![region(rect(0.0, 0.0, len, 40.0), vec![])], ..Default::default() };
        let s = Strategy::Adaptive2d {
            faces: vec![],
            passes: p,
            optimal_load: load,
            from_outside: true,
            heavy_bite: Default::default(),
            rest: false,
            new_passes: false,
            corner_to_leave: None,
        };
        let tp = generate(&K, &su, &op(s), &tool(), &part).unwrap();
        arcs_stand(&tp);
        let got = link_cuts(&tp, stock, r);
        let say = format!("{len} long, {over} over, load {load}: {:.1} of {:.1} mm of links cut, {:.1} at once, {:.1} of passes in air", got.cutting, got.links, got.longest, got.air);
        println!("{say}");
        assert!(got.longest <= 2.0 * r && got.cutting <= 3.0 * r, "{say}");
        assert!(got.air < 0.4 * len + 40.0, "{say}");
    }
}

/// Round a boss the passes make full rings (George 2026-12-16), and the links that close them run
/// over floor cut already.
#[test]
fn adaptive_links_round_a_boss_run_over_cut_floor() {
    let r = 5.0;
    let boss = v(50.0, 40.0);
    let floor = Geometry { regions: vec![region(rect(0.0, 0.0, 100.0, 80.0), vec![circle(boss, 14.0)])], ..Default::default() };
    for load in [2.0, 4.0] {
        let s = Strategy::Adaptive2d {
            faces: vec![],
            passes: passes(0.0, -2.0, 2.0, 4.0),
            optimal_load: load,
            from_outside: false,
            heavy_bite: Default::default(),
            rest: false,
            new_passes: false,
            corner_to_leave: None,
        };
        let tp = generate(&K, &setup(), &op(s), &tool(), &floor).unwrap();
        arcs_stand(&tp);
        let got = link_cuts(&tp, [0.0, 0.0, 100.0, 80.0], r);
        let lifts = tp.moves.windows(2).filter(|w| w[1].to[2] > 0.0 && w[0].to[2] < -0.5).count();
        println!("boss, load {load}: {:.1} of {:.1} mm of links cut, {:.1} at once, {lifts} lifts", got.cutting, got.links, got.longest);
        assert!(got.longest <= 2.0 * r && got.cutting <= 0.1 * got.links.max(20.0 * r), "load {load}: {:.1} of {:.1} mm, {:.1} at once", got.cutting, got.links, got.longest);
    }
}

/// George's comparison part 8 (2026-12-23): beside the part standing at a floor's end, a contour
/// slid its lead along the wall and left what it slid past, a lead's width (.250 with a .500 tool),
/// uncut. It comes in from the open side there, and only what the part is in the way of is left.
#[test]
fn a_contour_cuts_its_wall_right_up_to_the_part_standing_beside_it() {
    const IN: f64 = 25.4;
    let r = 0.25 * IN;
    let mill = Tool { diameter: 2.0 * r, shaft_diameter: 2.0 * r, flute_length: 1.25 * IN, ..tool() };
    // A 1 x 1 floor .2 down, the part standing from x 1 on, set in .15 from both its sides.
    let (a, b) = ([IN, 0.15 * IN, -0.2 * IN], [2.0 * IN, 0.85 * IN, 0.0]);
    let own = OwnSection { name: "Part".into(), regions: vec![region(rect(a[0], a[1], b[0], b[1]), vec![])], bottom: a[2], top: b[2], over: None };
    let g = Geometry { regions: vec![region(rect(0.0, 0.0, IN, IN), vec![])], own_part: vec![own], ..Default::default() };
    // Below the part's side at y .15 the centre may come to y .15 - r, on the arc round the floor's
    // corner (1, 0): left out are the end and that much of the arcs at both its corners.
    let meet = v(IN + (r * r - (0.1 * IN).powi(2)).sqrt(), -0.1 * IN);
    let through = IN + 2.0 * r * (0.1 * IN / r).asin();
    for lead in [0.0, 0.05, 0.125] {
        let mut p = passes(0.0, a[2], 0.2 * IN, 4.0);
        p.lead_radius = lead * IN;
        let tp = generate(&K, &setup(), &op(contour_outside(p)), &mill, &g).unwrap();
        let near = nearest_below(&tp, a, b);
        assert!((r - 0.02..r + 0.02).contains(&near), "lead {lead}: {} from the part", near / IN);
        let left = blocked_by_part(&tp);
        assert!(left.len() == 1 && (left[0] - through).abs() < 0.002 * IN, "lead {lead}: {left:?}, not {through}");
        // Both ends of what is cut reach the part.
        for q in [meet, v(meet.x, IN - meet.y)] {
            let short = cut_points_at(&tp.moves, a[2], 0.05).iter().map(|c| c.dist(q)).fold(f64::INFINITY, f64::min);
            assert!(short < 0.004 * IN, "lead {lead}: the cut ends {} short of the part", short / IN);
        }
    }
}

/// How long each stretch of `tp` left out for the part standing in the way is.
fn blocked_by_part(tp: &Toolpath) -> Vec<f64> {
    let of = |f: &Finding| if let FindingKind::PartBlocked { length, .. } = f.kind { Some(length) } else { None };
    tp.findings.iter().filter_map(of).collect()
}

/// The lead from ahead runs at depth beside the first of the wall, so
/// it is not taken where a tab begins there; nor is one from behind over a tab just slid past.
#[test]
fn a_lead_beside_the_part_cuts_into_no_tab() {
    const IN: f64 = 25.4;
    let r = 0.25 * IN;
    let mill = Tool { diameter: 2.0 * r, shaft_diameter: 2.0 * r, flute_length: 1.25 * IN, ..tool() };
    // A 3 x 1 floor .2 down, the part standing right across its end from x 3 on.
    let own = OwnSection {
        name: "Part".into(),
        regions: vec![region(rect(3.0 * IN, -IN, 4.0 * IN, 2.0 * IN), vec![])],
        bottom: -0.2 * IN,
        top: 0.0,
        over: None,
    };
    let g = Geometry { regions: vec![region(rect(0.0, 0.0, 3.0 * IN, IN), vec![])], own_part: vec![own], ..Default::default() };
    let (width, height, bottom) = (0.1 * IN, 0.05 * IN, -0.2 * IN);
    let mut whole = 0;
    for i in 0..60 {
        // A tab with its middle here on both long sides, from beside the part to well clear of it.
        let x = (2.95 - 0.02 * f64::from(i)) * IN;
        let mut p = passes(0.0, bottom, 0.2 * IN, 4.0);
        p.lead_radius = 0.125 * IN;
        let mut s = contour_outside(p);
        if let Strategy::Contour2d { tabs, .. } = &mut s {
            *tabs = Some(Tabs { placement: TabPlacement::At { points: vec![[x, 0.0, bottom], [x, IN, bottom]] }, width, height, ramp: false });
        }
        let tp = generate(&K, &setup(), &op(s), &mill, &g).unwrap();
        // The tab crosses the slot the tool cuts, 2 r wide: whole when every cut at the bottom
        // stays the tool's radius off it.
        let left_out = tp.findings.iter().any(|f| matches!(&f.kind, FindingKind::Note { text, .. } if text.starts_with("Tab left out")));
        if left_out {
            continue;
        }
        whole += 1;
        for (y, a, b) in [(0.0, -2.0 * r, 0.0), (IN, IN, IN + 2.0 * r)] {
            let near = cut_points_at(&tp.moves, bottom, 0.02)
                .iter()
                .map(|c| c.dist(v(c.x.clamp(x - width / 2.0, x + width / 2.0), c.y.clamp(a, b))))
                .fold(f64::INFINITY, f64::min);
            assert!(near >= r - 0.001 * IN, "tab at {:.2}, y {}: a cut {:.4} in from it", x / IN, y / IN, near / IN);
        }
    }
    assert!(whole > 30, "{whole}");
}

/// The most stock, mm of height, a fast move straight up or down of `moves` goes through with a tool of
/// radius `r`, corner `c` and `flutes`: what every feed before it left is kept as heights at points
/// round the tool, read from the moves alone. `stock` is the block, corner to corner.
fn fast_through_stock(moves: &[Move], r: f64, c: f64, flutes: f64, stock: ([f64; 3], [f64; 3])) -> (f64, [f64; 3], usize) {
    // How high the tool's end is, `d` out from its center.
    let end = |d: f64| if d <= r - c { 0.0 } else { c - (c * c - (d - r + c).powi(2)).max(0.0).sqrt() };
    let mut fed: Vec<(Vec2, f64)> = Vec::new();
    let mut at = moves[0].to;
    let (mut worst, mut seen) = ((0.0, [0.0; 3]), 0);
    for m in moves.iter().filter(|m| !m.kind.is_marker()) {
        let upright = m.to[0] == at[0] && m.to[1] == at[1] && (m.to[2] - at[2]).abs() > c;
        let fast = m.kind == MoveKind::Rapid || (m.to[2] < at[2] && m.feed > 300.0);
        if upright && fast && at[2].min(m.to[2]) < stock.1[2] {
            seen += 1;
            let here = v(at[0], at[1]);
            let near: Vec<&(Vec2, f64)> = fed.iter().filter(|(p, _)| p.dist(here) < 2.0 * r).collect();
            for k in 0..72 {
                for out in [r - 0.05, r - 0.3 * c, r - 0.7 * c] {
                    let q = here + Vec2::from_angle(TAU * k as f64 / 72.0) * out;
                    if q.x < stock.0[0] || q.x > stock.1[0] || q.y < stock.0[1] || q.y > stock.1[1] {
                        continue;
                    }
                    let low = at[2].min(m.to[2]) + end(out);
                    let mut left = vec![(low, stock.1[2])];
                    for (p, z) in &near {
                        let d = p.dist(q);
                        if d < r {
                            let (a, b) = (z + end(d), z + flutes);
                            left = left.into_iter().flat_map(|(l, h)| [(l, h.min(a)), (l.max(b), h)]).filter(|(l, h)| h - l > 1e-9).collect();
                        }
                    }
                    let through: f64 = left.iter().map(|(l, h)| h - l).sum();
                    if through > worst.0 {
                        worst = (through, m.to);
                    }
                }
            }
        }
        if m.kind != MoveKind::Rapid && (m.to[2] - at[2]).abs() < 1e-9 {
            fed.extend(move_samples(at, m).into_iter().map(|p| (p, m.to[2])));
        } else if m.kind != MoveKind::Rapid {
            fed.push((v(m.to[0], m.to[1]), m.to[2]));
        }
        at = m.to;
    }
    (worst.0, worst.1, seen)
}

/// With a corner radius and a stepdown deeper than the flutes less that corner, each depth leaves the
/// corner's foot on the walls for good. A rapid straight up beside them went through every one (Sully,
/// 2026-12-25, from Bill on George's casting); now the tool steps off first, or goes up at feed.
#[test]
fn no_fast_way_up_or_down_goes_through_the_foot_a_corner_radius_leaves_on_the_wall() {
    let (r, c, flutes) = (5.0, 2.0, 7.0);
    let bull = Tool { kind: ToolKind::BullNoseEndMill, corner_radius: c, flute_length: flutes, shaft_diameter: 9.0, ..tool() };
    let mut s = setup();
    let block = ([0.0, 0.0, -20.0], [100.0, 50.0, 0.0]);
    s.stock = Stock::Box { min: block.0, max: block.1, tenon: None };
    let p = |lead: f64| Passes { lead_radius: lead, ..passes(0.0, -19.5, 6.5, 3.0) };
    let adaptive = |from_outside| Strategy::Adaptive2d {
        faces: vec![],
        passes: p(0.0),
        optimal_load: 2.0,
        from_outside,
        heavy_bite: Default::default(),
        rest: false,
        new_passes: false,
        corner_to_leave: None,
    };
    let contour = |lead: f64, side| Strategy::Contour2d {
        edges: vec![],
        passes: p(lead),
        side,
        stepovers: 1,
        finish_passes: 0,
        finish_stepover: 0.254,
        tabs: None,
        entry: None,
        open_chain: false,
        sides: vec![],
        spring_pass: false,
        full_passes: false,
        silhouette: None,
    };
    let inside = || vec![region(rect(10.0, 8.0, 90.0, 42.0), vec![])];
    let post = || vec![region(rect(20.0, 15.0, 80.0, 35.0), vec![])];
    let cases = [
        ("adaptive inside", adaptive(false), inside()),
        ("adaptive from outside", adaptive(true), post()),
        ("pocket", Strategy::Pocket2d { faces: vec![], passes: p(0.0), rest: false }, inside()),
        ("contour outside", contour(0.0, Side::Outside), post()),
        ("contour inside", contour(0.0, Side::Inside), inside()),
        ("contour, short lead", contour(1.0, Side::Inside), inside()),
        ("contour, long lead", contour(3.0, Side::Outside), post()),
    ];
    let mut bad = Vec::new();
    for (name, strategy, regions) in cases {
        let geo = Geometry { regions, ..Default::default() };
        let tp = generate(&K, &s, &op(strategy.clone()), &bull, &geo).unwrap();
        let cuts = |t: &Toolpath| t.moves.iter().filter(|m| matches!(m.kind, MoveKind::Arc { .. } | MoveKind::Linear)).count();
        assert!(cuts(&tp) > 6, "{name}: {:?}", tp.findings);
        let (through, at, seen) = fast_through_stock(&tp.moves, r, c, flutes, block);
        eprintln!("{name}: {seen} fast ways, the worst through {through:.3}");
        assert!(seen > 0, "{name}");
        if through > 0.15 {
            bad.push(format!("{name}: {through:.2} mm at {at:?}"));
        }
        // Stepping off cuts nothing that was to stay: the sides are where they were.
        let sharp = Tool { flute_length: 25.0, ..bull.clone() };
        let before = generate(&K, &s, &op(strategy), &sharp, &geo).unwrap();
        let sides = |t: &Toolpath| {
            let mut at = t.moves[0].to;
            let mut b = [f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY];
            for m in t.moves.iter().filter(|m| !m.kind.is_marker()) {
                if m.kind != MoveKind::Rapid {
                    for q in move_samples(at, m) {
                        b = [b[0].min(q.x), b[1].min(q.y), b[2].max(q.x), b[3].max(q.y)];
                    }
                }
                at = m.to;
            }
            b
        };
        for (a, b) in sides(&tp).into_iter().zip(sides(&before)) {
            assert!((a - b).abs() < 1e-6, "{name}: {:?} for {:?}", sides(&tp), sides(&before));
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// A face with a finish depth ends on one pass that deep over the whole face, the depths above it
/// even; at 0 nothing changes, and one as deep as the whole cut is the only pass.
#[test]
fn a_face_takes_its_finish_depth_as_the_last_pass() {
    let mill = tool();
    let depths = |finish: f64| {
        let face = op(Strategy::Face {
            passes: passes(3.0, 0.0, 1.0, 8.0),
            ends: None,
            finish_depth: finish,
            direction: Default::default(),
            outline: Vec::new(),
            boundary: None,
        });
        let made = generate(&K, &setup(), &face, &mill, &Geometry::default()).unwrap();
        let mut at: Vec<f64> = made.moves.iter().filter(|m| m.role == MoveRole::Cut).map(|m| m.to[2]).collect();
        at.dedup_by(|a, b| (*a - *b).abs() < 1e-9);
        at
    };
    let near = |got: &[f64], want: &[f64]| got.len() == want.len() && got.iter().zip(want).all(|(a, b)| (a - b).abs() < 1e-9);
    assert!(near(&depths(0.0), &[2.0, 1.0, 0.0]));
    assert!(near(&depths(0.3), &[2.1, 1.2, 0.3, 0.0]), "{:?}", depths(0.3));
    assert!(near(&depths(5.0), &[0.0]), "{:?}", depths(5.0));
}

/// A face's passes along Y are its passes along X of the work turned a quarter; Automatic takes the
/// quicker way, and never one that comes down on the stock or leaves some of it to save time.
#[test]
fn a_face_runs_along_x_along_y_or_the_quicker_way() {
    use solidcraft_cam_model::FaceDirection::{self, AlongX, AlongY, Automatic};
    const IN: f64 = 25.4;
    let mut mill = tool();
    (mill.diameter, mill.shaft_diameter) = (2.0 * IN, 2.0 * IN);
    let run = |x: f64, y: f64, direction: FaceDirection, geometry: &Geometry, fx: Option<&dyn solidcraft_cam_toolpath::fixtures::Fixtures>| {
        let mut su = setup();
        su.stock = Stock::Box { min: [0.0, 0.0, -IN], max: [x * IN, y * IN, 0.0], tenon: None };
        let passes = Passes { retract_height: 0.2 * IN, clearance_height: 0.6 * IN, ..passes(0.0, -0.1 * IN, 0.05 * IN, 1.4 * IN) };
        let face = op(Strategy::Face { passes, ends: None, finish_depth: 0.0, direction, outline: Vec::new(), boundary: None });
        generate_with(&K, &su, &face, &mill, geometry, None, fx, Stop::NEVER).unwrap()
    };
    let none = Geometry::default();
    let small =
        |tp: &Toolpath| tp.findings.iter().any(|f| matches!(&f.kind, FindingKind::Note { text, .. } if text.contains("smaller than the stock")));
    // How far the cuts reach in X and in Y.
    let long = |tp: &Toolpath| {
        let cuts = || tp.moves.iter().filter(|m| m.role == MoveRole::Cut).map(|m| m.to);
        let over = |k: usize| cuts().map(|p| p[k]).fold(f64::NEG_INFINITY, f64::max) - cuts().map(|p| p[k]).fold(f64::INFINITY, f64::min);
        over(0) > over(1)
    };
    // Whatever the direction the whole of it is the other's, turned about the corner at zero.
    let (y, x) = (run(3.0, 11.0, AlongY, &none, None), run(11.0, 3.0, AlongX, &none, None));
    assert_eq!(y.moves.len(), x.moves.len());
    for (a, b) in y.moves.iter().zip(&x.moves) {
        // The turned stock lies over X from 0 to 11 and Y from -3 to 0.
        let want = [3.0 * IN - b.to[1], b.to[0], b.to[2]];
        assert!((0..3).all(|k| (a.to[k] - want[k]).abs() < 1e-9), "{:?} for {want:?}", a.to);
        if let (MoveKind::Arc { center: c, normal: n, ccw }, MoveKind::Arc { center: d, normal: m, ccw: w }) = (&a.kind, &b.kind) {
            assert!((c[0] - (3.0 * IN - d[1])).abs() < 1e-9 && (c[1] - d[0]).abs() < 1e-9 && ccw == w);
            assert!((n[0] + m[1]).abs() < 1e-9 && (n[1] - m[0]).abs() < 1e-9 && (n[2] - m[2]).abs() < 1e-9);
        }
    }
    assert!(!long(&y));
    assert!(!long(&run(3.0, 11.0, Automatic, &none, None)) && long(&run(11.0, 3.0, Automatic, &none, None)));
    assert_eq!(run(5.0, 5.0, Automatic, &none, None).moves, run(5.0, 5.0, AlongX, &none, None).moves);
    // A picked strip across the stock's whole width in Y, long in X but ending inside it: along X the
    // tool would come down on the stock.
    let strip = Geometry { regions: vec![region(rect(3.0 * IN, 0.0, 9.0 * IN, 3.0 * IN), vec![])], ..Geometry::default() };
    assert!(small(&run(12.0, 3.0, AlongX, &strip, None)));
    assert!(!small(&run(12.0, 3.0, Automatic, &strip, None)));
    // A clamp just past one end is in the turned way's way too, at its own place.
    let clamp = Boxes(vec![("clamp", [0.5 * IN, 11.0 * IN, -IN], [2.5 * IN, 14.0 * IN, 0.5 * IN])], vec![]);
    let other = Boxes(vec![("clamp", [11.0 * IN, 0.5 * IN, -IN], [14.0 * IN, 2.5 * IN, 0.5 * IN])], vec![]);
    let (y, x) = (run(3.0, 11.0, AlongY, &none, Some(&clamp)), run(11.0, 3.0, AlongX, &none, Some(&other)));
    assert_eq!(y.moves.len(), x.moves.len());
    assert_eq!(y.findings.len(), x.findings.len());
    let north = |tp: &Toolpath, k: usize| tp.moves.iter().map(|m| m.to[k]).fold(f64::NEG_INFINITY, f64::max);
    assert!((north(&y, 1) - north(&x, 0)).abs() < 1e-9 && north(&y, 1) < north(&run(3.0, 11.0, AlongY, &none, None), 1) + 1e-9);
}

/// An open edge in two steps over and two depths, run both ways: every other roughing pass comes back
/// the way the one before went, the tool stays down between them out past the stock, and the wall and
/// the finishing pass stay where they are. Where the part stands past an end, the passes
/// stop in the stock there and it lifts.
#[test]
fn an_open_contour_cut_both_ways_comes_back_along_every_other_pass_and_stays_down() {
    let front = vec![Seg2::Line { a: Vec2::new(0.0, 0.0), b: Vec2::new(60.0, 0.0) }];
    let cut = |both_ways: bool, past_the_end: bool| {
        let s = Strategy::Contour2d {
            edges: vec![],
            passes: Passes { lead_radius: 2.0, ..passes(0.0, -10.0, 5.0, 1.0) },
            side: Side::Outside,
            stepovers: 2,
            finish_passes: 1,
            finish_stepover: 0.25,
            tabs: None,
            entry: None,
            open_chain: true,
            sides: vec![],
            spring_pass: false,
            full_passes: true,
            silhouette: None,
        };
        let block = region(rect(0.0, 0.0, 60.0, 40.0), vec![]);
        let open = solidcraft_cam_toolpath::open_chain::OpenChain { area: block, chain: front.clone(), outside_area: true, on: false };
        let post = solidcraft_cam_toolpath::probe::Obstacle {
            kind: solidcraft_cam_toolpath::probe::ObstacleKind::Part,
            name: "Part".into(),
            regions: vec![region(rect(60.0, -40.0, 90.0, 40.0), vec![])],
            bottom: -20.0,
            top: 0.0,
        };
        let obstacles = if past_the_end { vec![post] } else { Vec::new() };
        let geo = Geometry { open_chains: vec![open], obstacles, ..Default::default() };
        let o = Operation { both_ways, ..op(s) };
        let mut setup = setup();
        setup.stock = Stock::Box { min: [-10.0, -20.0, -20.0], max: [100.0, 50.0, 1.0], tenon: None };
        generate(&K, &setup, &o, &tool(), &geo).unwrap().moves
    };
    // The cuts along the wall, where they cross its middle, as (y, z, toward +x).
    let along = |moves: &[Move]| -> Vec<(i64, i64, bool)> {
        let mut out = Vec::new();
        for w in moves.windows(2) {
            let (a, b) = (w[0].to, w[1].to);
            if w[1].kind == MoveKind::Linear && (a[0] < 30.0) != (b[0] < 30.0) {
                out.push(((b[1] * 100.0).round() as i64, (b[2] * 100.0).round() as i64, b[0] > a[0]));
            }
        }
        out
    };
    let lifts = |moves: &[Move]| moves.windows(2).filter(|w| w[0].to[2] < 0.0 && w[1].to[2] > 0.0).count();
    let (one, both) = (cut(false, false), cut(true, false));
    let places = |v: Vec<(i64, i64, bool)>| v.into_iter().map(|(y, z, _)| (y, z)).collect::<Vec<_>>();
    assert_eq!(places(along(&one)), places(along(&both)), "the passes are the same ones");
    let ways: Vec<bool> = along(&one).iter().map(|p| p.2).collect();
    assert_eq!(ways, [ways[0]; 5], "one way: all alike");
    let climb = ways[0];
    let ways: Vec<bool> = along(&both).iter().map(|p| p.2).collect();
    assert_eq!(ways, [climb, !climb, climb, !climb, climb], "there and back, and the finishing pass climbs");
    assert_eq!((lifts(&one), lifts(&both)), (5, 1), "down from the first pass to the last");
    // Every move over to the next pass is out past the stock by the tool's radius.
    let r = tool().diameter / 2.0;
    let over: Vec<&Move> = both.iter().filter(|m| m.role == solidcraft_cam_model::MoveRole::Link && m.to[2] < 0.0).collect();
    assert!(!over.is_empty());
    for m in over {
        assert!(m.kind == MoveKind::Linear && (m.to[0] <= -10.0 - r + 1e-6 || m.to[0] >= 100.0 + r - 1e-6), "{:?}", m.to);
    }
    // The passes stop at the post, in stock: from there it lifts, and from the open end it doesn't.
    let (one, both) = (cut(false, true), cut(true, true));
    assert_eq!(places(along(&one)), places(along(&both)));
    assert_eq!((lifts(&one), lifts(&both)), (5, 3), "{both:?}");
    let blocked = |m: &&Move| m.role == solidcraft_cam_model::MoveRole::Link && m.to[2] < 0.0 && m.to[0] > 0.0;
    assert!(!both.iter().any(|m| blocked(&m)));
}

/// The stock before an operation: one outline from `low` to `high`.
struct Before(Vec<Region2>, f64, f64);

impl solidcraft_cam_toolpath::remaining::Remaining for Before {
    fn section(&self, low: f64, high: f64, _tol: f64) -> Result<Vec<Region2>, String> {
        Ok(if high >= self.1 && low <= self.2 { self.0.clone() } else { Vec::new() })
    }
    fn top(&self) -> Option<f64> {
        Some(self.2)
    }
}

/// With a ramp angle set, an adaptive cutting what is left goes down a helix only where the stock
/// is closed all round: else it comes straight down clear of the stock, past the edge of it or
/// over floor already cut.
#[test]
fn an_adaptive_on_what_is_left_ramps_only_where_the_stock_is_closed_all_round() {
    use solidcraft_cam_toolpath::remaining::Remaining;
    let area = |x0: f64, y0: f64, x1: f64, y1: f64| region(rect(x0, y0, x1, y1), vec![]);
    let ring = |outer: [f64; 4], hole: [f64; 4]| {
        let [a, b] = [outer, hole].map(|[x0, y0, x1, y1]| rect(x0, y0, x1, y1));
        region(a, vec![b])
    };
    let made = |setup: &Setup, geo: &Geometry, tool: &Tool, from_outside: bool, stock: &Before| {
        let p = Passes { ramp_angle: Some(2f64.to_radians()), ..passes(0.0, -5.0, 2.5, 4.0) };
        let faces = Vec::new();
        let s = Strategy::Adaptive2d {
            faces,
            passes: p,
            optimal_load: 2.0,
            from_outside,
            heavy_bite: Default::default(),
            rest: true,
            new_passes: false,
            corner_to_leave: None,
        };
        generate_with(&K, setup, &op(s), tool, geo, Some(stock as &dyn Remaining), None, Stop::NEVER).unwrap()
    };
    let ramps = |tp: &Toolpath| tp.moves.windows(2).any(|w| matches!(w[1].kind, MoveKind::Arc { .. }) && w[1].to[2] < w[0].to[2] - 1e-9);
    // Down at each depth, the tool's center at least `clear` from the stock.
    let clear_of = |tp: &Toolpath, stock: &Before, clear: f64| {
        let ins = level_entries(tp);
        assert_eq!(ins.len(), 2, "{ins:?}");
        for p in ins {
            let segs = stock.0.iter().flat_map(|r| r.loops()).flat_map(|lp| lp.segs.iter());
            let off = segs.map(|s| s.distance_to(v(p[0], p[1]))).fold(f64::INFINITY, f64::min);
            assert!(off >= clear && stock.0.iter().all(|r| K.region_place(r, v(p[0], p[1])).unwrap() == RegionPlace::Outside), "{p:?}: {off}");
        }
    };
    let r = tool().diameter / 2.0;

    // A step open on three sides, in stock 3 past the part, then with that cut away before.
    let (setup_step, step) = open_floor(area(0.0, 0.0, 100.0, 30.0), vec![area(0.0, 30.0, 100.0, 50.0)]);
    for by in [3.0, 0.0] {
        let stock = Before(vec![area(-by, -by, 100.0 + by, 50.0 + by)], -20.0, 0.0);
        let tp = made(&setup_step, &step, &tool(), false, &stock);
        assert!(!ramps(&tp), "{by}");
        clear_of(&tp, &stock, r);
    }
    // Round a boss from outside the stock.
    let boss = Geometry { regions: vec![area(30.0, 10.0, 70.0, 40.0)], ..Default::default() };
    let stock = Before(vec![area(0.0, 0.0, 100.0, 50.0)], -20.0, 0.0);
    let tp = made(&setup(), &boss, &tool(), true, &stock);
    assert!(!ramps(&tp));
    clear_of(&tp, &stock, r);

    // A pocket walled all round: the helix while it is full, its cleared middle once it has one.
    let walls = ring([0.0, 0.0, 100.0, 50.0], [20.0, 5.0, 80.0, 45.0]);
    let (setup_pocket, pocket) = open_floor(area(20.0, 5.0, 80.0, 45.0), vec![walls]);
    assert!(ramps(&made(&setup_pocket, &pocket, &tool(), false, &stock)));
    let cut = Before(vec![ring([0.0, 0.0, 100.0, 50.0], [24.0, 9.0, 76.0, 41.0])], -5.0, 0.0);
    let tp = made(&setup_pocket, &pocket, &tool(), false, &cut);
    assert!(!ramps(&tp));
    clear_of(&tp, &cut, r);
    // A shank wider than the flutes, reaching under the stock's top, stays off the stock too.
    let mut wide = tool();
    (wide.flute_length, wide.shaft_diameter) = (2.0, 4.0 * r);
    let tp = made(&setup_pocket, &pocket, &wide, false, &cut);
    let deep = level_entries(&tp).last().copied().unwrap();
    assert!((24.0 + 2.0 * r..=76.0 - 2.0 * r).contains(&deep[0]) && (9.0 + 2.0 * r..=41.0 - 2.0 * r).contains(&deep[1]), "{deep:?}");
}

/// Stock left in the four corners of a floor, with a shank that stands wide over the flutes: the tool
/// comes down where the shank is clear and goes in to each corner by one way, and the air it cuts on
/// the way stays small.
#[test]
fn an_adaptive_on_what_is_left_cuts_little_air_under_a_wide_shank() {
    let (wide, long, corner) = (62.0, 41.0, 6.5);
    let left = [(0.0, 0.0), (wide - corner, 0.0), (wide - corner, long - corner), (0.0, long - corner)];
    let left: Vec<Region2> = left.iter().map(|&(x, y)| region(rect(x, y, x + corner, y + corner), vec![])).collect();
    let stock = Before(left.clone(), -5.0, 0.0);
    let geo = Geometry { regions: vec![region(rect(0.0, 0.0, wide, long), vec![])], top: Some(0.0), ..Default::default() };
    for new_passes in [false, true] {
        let cut = |reach: f64| {
            let mut t = tool();
            (t.diameter, t.shaft_diameter) = (6.0, 2.0 * reach);
            t.flute_length = if reach > 3.0 { 2.0 } else { t.flute_length };
            let p = Passes { ramp_angle: Some(2f64.to_radians()), ..passes(0.0, -5.0, 5.0, 4.0) };
            let s = Strategy::Adaptive2d {
                faces: vec![],
                passes: p,
                optimal_load: 1.0,
                from_outside: false,
                heavy_bite: Default::default(),
                rest: true,
                new_passes,
                corner_to_leave: None,
            };
            let tp = generate_with(&K, &setup(), &op(s), &t, &geo, Some(&stock), None, Stop::NEVER).unwrap();
            // The first way down by each corner comes down clear of all that is left: later ones may be
            // over floor cut since.
            let downs: Vec<Vec2> =
                tp.moves.windows(2).filter(|w| w[1].to[2] < -4.9 && w[0].to[2] > -4.9).map(|w| v(w[1].to[0], w[1].to[1])).collect();
            let off = |r: &Region2, p: Vec2| r.loops().flat_map(|lp| lp.segs.iter()).map(|s| s.distance_to(p)).fold(f64::INFINITY, f64::min);
            for corner in &left {
                let by = downs.iter().find(|p| left.iter().all(|r| off(corner, **p) <= off(r, **p) + 1e-3)).unwrap();
                assert!(off(corner, *by) >= reach, "{reach}: down {} from what is left", off(corner, *by));
            }
            let deep = |w: &&[Move]| w[0].to[2] < -4.9 && w[1].to[2] < -4.9;
            tp.moves.windows(2).filter(deep).map(|w| (w[1].to[0] - w[0].to[0]).hypot(w[1].to[1] - w[0].to[1])).sum::<f64>()
        };
        let slim = cut(3.0);
        for reach in [4.5, 7.0, 12.0] {
            let run = cut(reach);
            assert!(run < 1.4 * slim, "{reach}: {run} mm at depth, {slim} with a slim shank");
        }
    }
}

/// Another body whose walls lean and wave, read at many heights, stands against a plate: each of its
/// outlines is grown once, for every depth and every step of a chamfer mill's cone, and none is
/// joined to the next. The tool keeps off all of them.
#[test]
fn a_free_form_body_beside_the_cut_is_not_joined_up_again_at_every_depth() {
    let (deep, outlines) = (12.0, 40_u32);
    let wall = |k: u32| {
        let t = f64::from(k) / f64::from(outlines);
        let side = (0..=60).map(|i| {
            let y = -30.0 + 2.0 * f64::from(i);
            v(66.0 + 1.5 * t + 0.6 * (0.3 * y + 2.0 * t).sin(), y)
        });
        let mut round: Vec<Vec2> = side.collect();
        round.extend([v(110.0, 90.0), v(110.0, -30.0)]);
        Region2 { outer: Loop2::polygon(&round.into_iter().rev().collect::<Vec<_>>()), holes: vec![] }
    };
    let other: Vec<Obstacle> = (0..outlines)
        .map(|k| {
            let at = |k: u32| 6.0 - (deep + 6.0) * f64::from(k) / f64::from(outlines);
            Obstacle {
                kind: solidcraft_cam_toolpath::probe::ObstacleKind::Part,
                name: "Bracket".into(),
                regions: vec![wall(k)],
                bottom: at(k + 1),
                top: at(k),
            }
        })
        .collect();
    let plate = region(rect(0.0, 0.0, 60.0, 50.0), vec![]);
    let geo = Geometry { regions: vec![plate], other_parts: other.clone(), top: Some(0.0), ..Default::default() };
    let cone = Tool { kind: ToolKind::ChamferMill, tip_angle: Some(PI / 2.0), diameter: 9.0, shaft_diameter: 9.0, ..tool() };
    let edge = Strategy::Chamfer2d {
        past_model: true,
        edges: vec![],
        width: 0.5,
        tip_offset: 0.5,
        leads: None,
        profile: EdgeProfile::Chamfer,
        cusp: DEFAULT_CHAMFER_CUSP,
        open_chain: false,
    };
    for (what, strategy, tool) in [("contour", contour_outside(passes(0.0, -deep, 1.0, 4.0)), tool()), ("chamfer", edge, cone)] {
        let kernel = Refusing { asked: Default::default(), place: usize::MAX.into(), after: usize::MAX, of: 0 };
        let tp = generate(&kernel, &setup(), &op(strategy), &tool, &geo).unwrap();
        // Joined up, one depth alone asked for more than one join an outline.
        let joins = kernel.asked.load(std::sync::atomic::Ordering::Relaxed);
        assert!(joins < outlines as usize, "{what}: {joins} joins");
        assert!(tp.moves.iter().any(|m| m.kind != MoveKind::Rapid), "{what}: {:?}", tp.findings);
        let blocked = |f: &Finding| matches!(&f.kind, FindingKind::PartBlocked { body, .. } if body == "Bracket");
        assert_eq!(tp.findings.iter().any(blocked), what == "contour", "{what}: {:?}", tp.findings);
        // The flutes at the tip's own height, and the widest of the cone where it is wide.
        let mut at: Option<[f64; 3]> = None;
        for m in &tp.moves {
            if let Some(from) = at.replace(m.to).filter(|p| p[2].min(m.to[2]) < 0.0) {
                for i in 0..=20 {
                    let t = f64::from(i) / 20.0;
                    let p = [0, 1, 2].map(|k| from[k] + (m.to[k] - from[k]) * t);
                    for o in other.iter().filter(|o| o.top > p[2] + 0.02) {
                        let up = (o.top - p[2]).max(0.0);
                        let r = if what == "contour" { tool.diameter / 2.0 } else { up.min(tool.diameter / 2.0) };
                        let near = o.regions[0].outer.segs.iter().map(|s| s.distance_to(v(p[0], p[1]))).fold(f64::INFINITY, f64::min);
                        assert!(near > r - 0.05, "{what}: {near} from the bracket at {p:?}, {up} under its top");
                    }
                }
            }
        }
    }
}

/// A body inside the floor whose outlines, one over the other, lean by less than the kernel tells
/// apart: a pocket and a face still go round it.
#[test]
fn an_area_is_cut_round_a_body_of_outlines_that_are_all_but_alike() {
    let other: Vec<Obstacle> = (0..24_u32)
        .map(|k| {
            let round = |i: u32| v(31.0, 26.0) + Vec2::from_angle(TAU * f64::from(i) / 72.0 + 0.02) * (8.5 + 4e-6 * f64::from(k));
            let at = |k: u32| 6.0 - 0.7 * f64::from(k);
            Obstacle {
                kind: solidcraft_cam_toolpath::probe::ObstacleKind::Part,
                name: "Bracket".into(),
                regions: vec![Region2 { outer: Loop2::polygon(&(0..72).map(round).collect::<Vec<_>>()), holes: vec![] }],
                bottom: at(k + 1),
                top: at(k),
            }
        })
        .collect();
    let geo = Geometry { regions: vec![region(rect(0.0, 0.0, 62.0, 52.0), vec![])], other_parts: other, top: Some(0.0), ..Default::default() };
    let pocket = Strategy::Pocket2d { faces: vec![], passes: passes(0.0, -4.0, 4.0, 4.0), rest: false };
    let face =
        Strategy::Face { passes: passes(0.0, -2.0, 2.0, 5.0), ends: None, finish_depth: 0.0, direction: Default::default(), outline: Vec::new(), boundary: None };
    for strategy in [pocket, face] {
        let tp = generate(&K, &setup(), &op(strategy), &tool(), &geo).unwrap();
        assert!(tp.moves.iter().any(|m| m.kind != MoveKind::Rapid), "{:?}", tp.findings);
        for m in tp.moves.iter().filter(|m| m.to[2] < -1e-6) {
            assert!(v(m.to[0], m.to[1]).dist(v(31.0, 26.0)) > 8.5 + 5.0 - 0.05, "{:?}", m.to);
        }
    }
}

/// A shank or holder far wider than the flutes comes down clear of what stands, or on a ramp as with no
/// open place; and later at that depth fast only where it is clear or the tool has been.
#[test]
fn a_wide_shank_comes_down_clear_of_every_shape_left() {
    let bar = |x0: f64, x1: f64| region(rect(x0, 0.0, x1, 60.0), vec![]);
    let block = |x0: f64, y0: f64| region(rect(x0, y0, x0 + 6.0, y0 + 15.0), vec![]);
    let corner = poly(&[(0.0, 14.0), (40.0, 14.0), (40.0, 60.0), (34.0, 60.0), (34.0, 20.0), (0.0, 20.0)]);
    let ring = region(rect(80.0, 5.0, 126.0, 55.0), vec![rect(92.0, 20.0, 114.0, 40.0)]);
    let cases: Vec<(&str, f64, Vec<Region2>)> = vec![
        ("two bars", 100.0, vec![bar(60.0, 66.0), bar(84.0, 90.0)]),
        ("a bar by the wall", 90.0, vec![bar(60.0, 66.0), bar(84.0, 90.0)]),
        ("bars a tool apart", 100.0, vec![bar(50.0, 56.0), bar(66.0, 72.0)]),
        ("a corner and a ring", 130.0, vec![region(rect(0.0, 0.0, 6.5, 6.5), vec![]), ring]),
        ("an L", 60.0, vec![region(corner, vec![])]),
        ("four blocks", 120.0, vec![block(50.0, 10.0), block(66.0, 10.0), block(50.0, 35.0), block(66.0, 35.0)]),
    ];
    for (what, wide, left) in cases {
        let stock = Before(left.clone(), -5.0, 0.0);
        let geo = Geometry { regions: vec![region(rect(0.0, 0.0, wide, 60.0), vec![])], top: Some(0.0), ..Default::default() };
        let off = |p: Vec2| {
            let from = |r: &Region2| match K.region_place(r, p).unwrap() {
                RegionPlace::Outside => r.loops().flat_map(|l| l.segs.iter()).map(|s| s.distance_to(p)).fold(f64::INFINITY, f64::min),
                _ => 0.0,
            };
            left.iter().map(from).fold(f64::INFINITY, f64::min)
        };
        for (new_passes, reach) in [(false, 5.5), (false, 12.0), (true, 5.5), (true, 12.0)] {
            let t = Tool { diameter: 6.0, shaft_diameter: 2.0 * reach, flute_length: 2.0, ..tool() };
            let passes = Passes { ramp_angle: Some(2f64.to_radians()), ..passes(0.0, -5.0, 5.0, 4.0) };
            let s = Strategy::Adaptive2d {
                faces: vec![],
                passes,
                optimal_load: 1.0,
                from_outside: false,
                heavy_bite: Default::default(),
                rest: true,
                new_passes,
                corner_to_leave: None,
            };
            let made = generate_with(&K, &setup(), &op(s), &t, &geo, Some(&stock), None, Stop::NEVER).unwrap();
            let at = |m: &Move| v(m.to[0], m.to[1]);
            let mut been: Vec<Seg2> = Vec::new();
            let mut downs = 0;
            for w in made.moves.windows(2) {
                let (a, b) = (at(&w[0]), at(&w[1]));
                let (from, to) = (w[0].to[2], w[1].to[2]);
                if to < -4.99 && from > -4.99 && a.dist(b) < 1e-6 {
                    let clear = off(b) >= reach - 1e-6;
                    assert!(clear || downs > 0, "{what}, new {new_passes}, {reach}: first down {} off at {b:?}", off(b));
                    let was = been.iter().any(|s| s.distance_to(b) <= 1.0);
                    // A fast way down stops a little over the floor and goes on at the plunge feed.
                    let slow = from > -0.01 && w[1].kind != MoveKind::Rapid && w[1].feed <= feeds().plunge + 1e-9;
                    assert!(clear || was || slow, "{what}, new {new_passes}, {reach}: fast down {} off at {b:?}", off(b));
                }
                downs += usize::from(to < -4.99 && from > -4.99);
                if to < -4.99 && from < -4.99 {
                    been.push(match &w[1].kind {
                        MoveKind::Arc { center, ccw, .. } => {
                            let c = v(center[0], center[1]);
                            let (radius, start) = (c.dist(a), (a - c).angle());
                            let sweep = move_length(w[0].to, &w[1]) / radius;
                            Seg2::Arc { center: c, radius, start, sweep: if *ccw { sweep } else { -sweep } }
                        }
                        _ => Seg2::Line { a, b },
                    });
                }
            }
        }
    }
}

/// What `moves` leave of stock up to `top` at each place of `low..high`, as heights on a grid of `CELL`, with every
/// rapid that goes through what stood there. The cutter is a flat end mill of radius `r`.
fn cut_heights(moves: &[Move], r: f64, top: impl Fn([f64; 2]) -> f64, low: [f64; 2], high: [f64; 2]) -> (Heights, Vec<String>) {
    let n = [((high[0] - low[0]) / CELL).round() as usize, ((high[1] - low[1]) / CELL).round() as usize];
    let mut stock = Heights { low, n, z: vec![0.0; n[0] * n[1]] };
    stock.z = (0..n[0] * n[1]).map(|i| top(stock.middle(i % n[0], i / n[0]))).collect();
    let mut bad = Vec::new();
    let mut at = [0.0, 0.0, 50.0];
    for m in moves.iter().filter(|m| !m.kind.is_marker()) {
        let steps = (move_length(at, m) / 0.25).ceil().max(1.0) as usize;
        let mut through = false;
        for i in 1..=steps {
            let t = i as f64 / steps as f64;
            let p = match &m.kind {
                MoveKind::Arc { center, ccw, .. } => {
                    let (a, b) = ((at[1] - center[1]).atan2(at[0] - center[0]), (m.to[1] - center[1]).atan2(m.to[0] - center[0]));
                    let mut turn = b - a;
                    if !*ccw && turn >= -1e-9 {
                        turn -= 2.0 * PI;
                    }
                    if *ccw && turn <= 1e-9 {
                        turn += 2.0 * PI;
                    }
                    let (s, c) = (a + turn * t).sin_cos();
                    let rad = (at[0] - center[0]).hypot(at[1] - center[1]);
                    [center[0] + rad * c, center[1] + rad * s, at[2] + (m.to[2] - at[2]) * t]
                }
                _ => [0, 1, 2].map(|k| at[k] + (m.to[k] - at[k]) * t),
            };
            let span = |k: usize| {
                let to = |v: f64| ((v - low[k]) / CELL).max(0.0) as usize;
                to(p[k] - r)..(to(p[k] + r) + 1).min(n[k])
            };
            for y in span(1) {
                for x in span(0) {
                    let q = stock.middle(x, y);
                    let d = (q[0] - p[0]).hypot(q[1] - p[1]);
                    let z = &mut stock.z[y * n[0] + x];
                    if d < r && *z > p[2] {
                        through |= m.kind == MoveKind::Rapid && d < r - 0.1 && *z > p[2] + 1e-6;
                        *z = p[2];
                    }
                }
            }
        }
        if through {
            bad.push(format!("rapid {at:?} to {:?}", m.to));
        }
        at = m.to;
    }
    (stock, bad)
}

const CELL: f64 = 0.2;

struct Heights {
    low: [f64; 2],
    n: [usize; 2],
    z: Vec<f64>,
}

impl Heights {
    fn middle(&self, x: usize, y: usize) -> [f64; 2] {
        [self.low[0] + (x as f64 + 0.5) * CELL, self.low[1] + (y as f64 + 0.5) * CELL]
    }
    fn at(&self, p: [f64; 2]) -> f64 {
        let i = |k: usize| ((p[k] - self.low[k]) / CELL) as usize;
        self.z[i(1) * self.n[0] + i(0)]
    }
}

/// How high (mm) the metal of a radius `m` stands `d` off the wall.
fn radius_height(m: f64, d: f64) -> f64 {
    if d >= m { 0.0 } else { m - (m * m - (m - d) * (m - d)).sqrt() }
}

fn leaving(p: Passes, corner: f64) -> Strategy {
    Strategy::Adaptive2d {
        faces: vec![],
        passes: p,
        optimal_load: 2.0,
        from_outside: false,
        heavy_bite: Default::default(),
        rest: false,
        new_passes: false,
        corner_to_leave: Some(corner),
    }
}

/// The metal left along the line from `wall` in the direction `into`, against a radius of `m`: never
/// under it, and no more than `ridge` over it, square to it.
fn like_a_radius(stock: &Heights, wall: [f64; 2], into: [f64; 2], floor: f64, m: f64, ridge: f64) {
    for i in 1..(m / CELL) as usize + 8 {
        let d = (i as f64 + 0.5) * CELL;
        let z = stock.at([wall[0] + into[0] * d, wall[1] + into[1] * d]) - floor;
        assert!(z >= radius_height(m, d + CELL) - 1e-6, "{z} at {d} off the wall cuts into the radius");
        if d < m && z < m {
            let off = m - (m - d).hypot(m - z);
            assert!(off > -ridge - CELL, "{z} at {d} off the wall stands {} off the radius", -off);
        } else {
            assert!(z <= ridge.max(radius_height(m, d - CELL)) + 1e-6, "{z} at {d} off the wall is left standing");
        }
    }
}

#[test]
fn adaptive_leaves_a_corner_radius_bigger_than_the_tools() {
    let geo = Geometry { regions: vec![region(rect(20.0, 5.0, 80.0, 45.0), vec![])], ..Default::default() };
    for (stepdown, ramp, steered) in [(12.0, None, false), (5.0, Some(3f64.to_radians()), false), (12.0, None, true)] {
        let mut p = passes(0.0, -12.0, stepdown, 4.0);
        p.ramp_angle = ramp;
        p.radial_stock_to_leave = 0.5;
        let mut s = leaving(p.clone(), 3.0);
        if let Strategy::Adaptive2d { new_passes, .. } = &mut s {
            *new_passes = steered;
        }
        let tp = generate(&K, &setup(), &op(s), &tool(), &geo).unwrap();
        let (stock, bad) = cut_heights(&tp.moves, 5.0, |_| 0.0, [15.0, 0.0], [85.0, 50.0]);
        assert!(tp.findings.iter().all(|f| !matches!(f.kind, FindingKind::LeftUncut { .. } | FindingKind::Unreached)), "{:?}", tp.findings);
        assert!(bad.is_empty(), "{bad:?}");
        for (wall, into) in [([20.5, 25.0], [1.0, 0.0]), ([79.5, 25.0], [-1.0, 0.0]), ([50.0, 5.5], [0.0, 1.0]), ([50.0, 44.5], [0.0, -1.0])] {
            like_a_radius(&stock, wall, into, -12.0, 3.0, 0.15);
        }
        // Up the wall over the radius it is cut right to the stock left on it, as without a radius.
        assert!(stock.at([20.7, 25.0]) < -8.9, "{}", stock.at([20.7, 25.0]));
        // The tool's own corner, or less, asks for nothing.
        let plain = generate(&K, &setup(), &op(leaving(p, 0.0)), &tool(), &geo).unwrap();
        assert!(plain.moves.len() < tp.moves.len());
    }
}

#[test]
fn a_corner_radius_to_leave_goes_round_a_boss_cut_from_outside() {
    // The part stands up in the middle of the stock box; the walls left are its outside.
    let geo = Geometry { regions: vec![region(rect(35.0, 18.0, 65.0, 32.0), vec![])], ..Default::default() };
    let mut s = leaving(passes(1.0, -10.0, 11.0, 4.0), 3.0);
    if let Strategy::Adaptive2d { from_outside, .. } = &mut s {
        *from_outside = true;
    }
    let tp = generate(&K, &setup(), &op(s), &tool(), &geo).unwrap();
    let air = |p: [f64; 2]| if (0.0..100.0).contains(&p[0]) && (0.0..50.0).contains(&p[1]) { 1.0 } else { -20.0 };
    let (stock, bad) = cut_heights(&tp.moves, 5.0, air, [-20.0, -20.0], [120.0, 70.0]);
    assert!(bad.is_empty(), "{bad:?}");
    for (wall, into) in [([35.0, 25.0], [-1.0, 0.0]), ([65.0, 25.0], [1.0, 0.0]), ([50.0, 18.0], [0.0, -1.0]), ([50.0, 32.0], [0.0, 1.0])] {
        like_a_radius(&stock, wall, into, -10.0, 3.0, 0.15);
    }
    assert!(stock.at([3.0, 3.0]) < -9.999 && stock.at([97.0, 47.0]) < -9.999, "the corners of the stock are cleared");
}

#[test]
fn a_corner_radius_to_leave_keeps_off_a_jaw_and_cuts_only_what_is_left() {
    use solidcraft_cam_toolpath::remaining::Remaining;
    let geo = Geometry { regions: vec![region(rect(0.0, 0.0, 60.0, 40.0), vec![])], ..Default::default() };
    let jaw = ("vise", [-20.0, -10.0, -50.0], [80.0, 1.0, -3.0]);
    let fx = Boxes(vec![jaw], vec![]);
    let s = leaving(passes(0.0, -10.0, 10.0, 4.0), 3.0);
    let tp = generate_with(&K, &setup(), &op(s.clone()), &tool(), &geo, None, Some(&fx), Stop::NEVER).unwrap();
    let keep = 5.0 + solidcraft_cam_toolpath::fixtures::FIXTURE_CLEARANCE;
    for m in tp.moves.iter().filter(|m| !m.kind.is_marker() && m.to[2] < -3.0) {
        assert!(outside_box(m.to, jaw.1, jaw.2) >= keep - 0.01, "{:?}", m.to);
    }
    assert_eq!(tp.findings.iter().filter(|f| matches!(f.kind, FindingKind::FixtureBlocked { .. })).count(), 1, "{:?}", tp.findings);
    let (stock, bad) = cut_heights(&tp.moves, 5.0, |_| 0.0, [-10.0, -10.0], [70.0, 50.0]);
    assert!(bad.is_empty(), "{bad:?}");
    like_a_radius(&stock, [30.0, 40.0], [0.0, -1.0], -10.0, 3.0, 0.15);

    // The right half is left by the toolpaths before: only that is cut, and stepped up.
    struct RightHalf;
    impl Remaining for RightHalf {
        fn section(&self, _low: f64, _high: f64, _tol: f64) -> Result<Vec<Region2>, String> {
            Ok(vec![region(rect(30.0, 0.0, 60.0, 40.0), vec![])])
        }
        fn top(&self) -> Option<f64> {
            Some(0.0)
        }
    }
    let mut s = s;
    if let Strategy::Adaptive2d { rest, .. } = &mut s {
        *rest = true;
    }
    let tp = generate_with(&K, &setup(), &op(s), &tool(), &geo, Some(&RightHalf), None, Stop::NEVER).unwrap();
    let cut = |p: [f64; 2]| if p[0] < 30.0 { -10.0 } else { 0.0 };
    let (stock, bad) = cut_heights(&tp.moves, 5.0, cut, [0.0, 0.0], [60.0, 40.0]);
    assert!(bad.is_empty(), "{bad:?}");
    like_a_radius(&stock, [60.0, 20.0], [-1.0, 0.0], -10.0, 3.0, 0.15);
    let left = tp.moves.iter().filter(|m| matches!(m.kind, MoveKind::Linear | MoveKind::Arc { .. }) && m.to[2] < 0.0).map(|m| m.to[0]);
    assert!(left.fold(f64::MAX, f64::min) > 20.0, "it stays by what is left");
}

#[test]
fn a_corner_radius_to_leave_in_a_narrow_pocket_and_where_the_part_has_its_own() {
    // 14 wide: 4 for the middle of a 10 mm tool, under the 6 that a radius of 3 on both sides takes.
    let narrow = Geometry { regions: vec![region(rect(20.0, 15.0, 80.0, 29.0), vec![])], ..Default::default() };
    let p = passes(0.0, -10.0, 10.0, 4.0);
    let tp = generate(&K, &setup(), &op(leaving(p.clone(), 3.0)), &tool(), &narrow).unwrap();
    let (stock, bad) = cut_heights(&tp.moves, 5.0, |_| 0.0, [15.0, 10.0], [85.0, 34.0]);
    assert!(bad.is_empty(), "{bad:?}");
    let up = stock.at([50.0, 15.3]) + 10.0;
    assert!(up >= radius_height(3.0, 0.5) - 1e-6 && up < 3.1, "cut to the wall over the radius: {up}");
    let said =
        |tp: &Toolpath| tp.findings.iter().filter(|f| matches!(&f.kind, FindingKind::LeftUncut { why, .. } if why.contains("too narrow"))).count();
    assert_eq!(said(&tp), 1, "{:?}", tp.findings);
    // A wide pocket with that slot off its end: the slot alone is short of the floor.
    let pts = [(20.0, 5.0), (60.0, 5.0), (60.0, 18.0), (90.0, 18.0), (90.0, 32.0), (60.0, 32.0), (60.0, 45.0), (20.0, 45.0)];
    let slot = Loop2 { segs: (0..8).map(|i| Seg2::Line { a: v(pts[i].0, pts[i].1), b: v(pts[(i + 1) % 8].0, pts[(i + 1) % 8].1) }).collect() };
    let slotted = Geometry { regions: vec![region(slot, vec![])], ..Default::default() };
    let tp = generate(&K, &setup(), &op(leaving(p.clone(), 3.0)), &tool(), &slotted).unwrap();
    assert_eq!(said(&tp), 1, "{:?}", tp.findings);
    let (stock, bad) = cut_heights(&tp.moves, 5.0, |_| 0.0, [15.0, 0.0], [95.0, 50.0]);
    assert!(bad.is_empty(), "{bad:?}");
    like_a_radius(&stock, [20.0, 25.0], [1.0, 0.0], -10.0, 3.0, 0.15);
    assert!((0.05..3.0).contains(&(stock.at([75.0, 25.0]) + 10.0)), "{}", stock.at([75.0, 25.0]));
    // Beside another pocket the narrow one, too tight to come down in at first, changes nothing there.
    let both =
        Geometry { regions: vec![region(rect(2.0, 2.0, 40.0, 48.0), vec![]), region(rect(50.0, 15.0, 98.0, 29.0), vec![])], ..Default::default() };
    let tp = generate(&K, &setup(), &op(leaving(p.clone(), 3.0)), &tool(), &both).unwrap();
    let (stock, bad) = cut_heights(&tp.moves, 5.0, |_| 0.0, [0.0, 0.0], [100.0, 50.0]);
    assert!(bad.is_empty(), "{bad:?}");
    like_a_radius(&stock, [2.0, 25.0], [1.0, 0.0], -10.0, 3.0, 0.15);
    assert!((0.05..3.0).contains(&(stock.at([75.0, 22.0]) + 10.0)), "{}", stock.at([75.0, 22.0]));
    // Drawn with a radius of its own: the toolpath is what it is without one, and says so.
    let own =
        Geometry { feet: solidcraft_cam_toolpath::Feet::Drawn, regions: vec![region(rect(20.0, 5.0, 80.0, 45.0), vec![])], ..Default::default() };
    let with = generate(&K, &setup(), &op(leaving(p.clone(), 3.0)), &tool(), &own).unwrap();
    let plain = generate(&K, &setup(), &op(leaving(p.clone(), 0.0)), &tool(), &own).unwrap();
    assert_eq!(with.moves, plain.moves);
    assert!(notes(&with).iter().any(|n| n.contains("its own radius")) && notes(&plain).is_empty(), "{:?}", with.findings);
    let through = generate(&K, &setup(), &op(leaving(p, 3.0)), &tool(), &Geometry { feet: solidcraft_cam_toolpath::Feet::NoFloor, ..own }).unwrap();
    assert_eq!(through.moves, plain.moves);
    assert!(notes(&through).iter().any(|n| n.contains("no floor")), "{:?}", through.findings);
}

#[test]
fn a_low_ledge_round_the_foot_is_not_read_as_cut_by_a_step_up() {
    use solidcraft_cam_toolpath::probe::{Obstacle, ObstacleKind};
    // A boss 30 x 14 on a ledge 4 (then 12) wide all round and `tall` high over the bottom.
    for (wide, tall) in [(4.0, 1.0), (12.0, 1.0), (4.0, 2.0), (12.0, 2.0), (1.5, 1.0)] {
        for steered in [false, true] {
            let prism = |r: Region2, bottom: f64, top: f64| Obstacle { name: "Part".into(), kind: ObstacleKind::Part, regions: vec![r], bottom, top };
            let ledge = region(rect(35.0 - wide, 18.0 - wide, 65.0 + wide, 32.0 + wide), vec![]);
            let boss = region(rect(35.0, 18.0, 65.0, 32.0), vec![]);
            let geo = Geometry {
                regions: vec![boss.clone()],
                obstacles: vec![prism(ledge, -20.0, -10.0 + tall), prism(boss, -10.0 + tall, 1.0)],
                ..Default::default()
            };
            let mut s = leaving(passes(1.0, -10.0, 11.0, 4.0), 3.0);
            if let Strategy::Adaptive2d { from_outside, new_passes, .. } = &mut s {
                *from_outside = true;
                *new_passes = steered;
            }
            let tp = generate(&K, &setup(), &op(s), &tool(), &geo).unwrap();
            let air = |p: [f64; 2]| if (0.0..100.0).contains(&p[0]) && (0.0..50.0).contains(&p[1]) { 1.0 } else { -20.0 };
            let (stock, bad) = cut_heights(&tp.moves, 5.0, air, [-20.0, -20.0], [120.0, 70.0]);
            assert!(bad.is_empty(), "ledge {wide} x {tall}: {bad:?}");
            // Nothing stands over the ledge at the full height of the stock.
            for i in 0..80 {
                let d = 0.3 + 0.2 * i as f64;
                let z = stock.at([35.0 - d, 25.0]) + 10.0;
                assert!(
                    z < tall + 3.2,
                    "ledge {wide} x {tall}, steered {steered}: {z} left standing {d} off the boss, and only {:?} said",
                    tp.findings
                );
            }
        }
    }
}

#[test]
fn a_foot_drawn_with_its_own_radius_and_a_low_ledge_by_an_open_floor_leave_no_stock_unsaid() {
    use solidcraft_cam_toolpath::probe::{Obstacle, ObstacleKind};
    let prism = |r: Region2, bottom: f64, top: f64| Obstacle { name: "Part".into(), kind: ObstacleKind::Part, regions: vec![r], bottom, top };
    let steered = |s: &Strategy, on: bool| {
        let mut s = s.clone();
        if let Strategy::Adaptive2d { new_passes, .. } = &mut s {
            *new_passes = on;
        }
        s
    };
    // A boss cut from outside, its foot drawn with a 2 mm radius, read as slabs: 3 mm go on top of it.
    let round = |z: f64, m: f64| m - (m * m - (m - z).max(0.0).powi(2)).sqrt();
    let boss = |by: f64| region(rect(35.0 - by, 18.0 - by, 65.0 + by, 32.0 + by), vec![]);
    let slabs = 8;
    let height = |k: usize| 2.0 * k as f64 / slabs as f64;
    let mut obstacles: Vec<Obstacle> =
        (0..slabs).map(|k| prism(boss(round(height(k), 2.0).min(1.99)), -10.0 + height(k), -10.0 + height(k + 1))).collect();
    obstacles.push(prism(boss(0.0), -8.0, 1.0));
    let geo = Geometry { regions: vec![boss(0.0)], obstacles, ..Default::default() };
    let mut s = leaving(passes(1.0, -10.0, 11.0, 4.0), 3.0);
    if let Strategy::Adaptive2d { from_outside, .. } = &mut s {
        *from_outside = true;
    }
    let air = |p: [f64; 2]| if (0.0..100.0).contains(&p[0]) && (0.0..50.0).contains(&p[1]) { 1.0 } else { -20.0 };
    for on in [false, true] {
        let tp = generate(&K, &setup(), &op(steered(&s, on)), &tool(), &geo).unwrap();
        let (stock, bad) = cut_heights(&tp.moves, 5.0, air, [-20.0, -20.0], [120.0, 70.0]);
        assert!(bad.is_empty(), "{bad:?}");
        for i in 0..80 {
            let d = 0.3 + 0.2 * i as f64;
            let z = stock.at([35.0 - d, 25.0]) + 10.0;
            assert!(z >= radius_height(2.0, d + CELL) - 1e-6, "steered {on}: {z} at {d} is into the part's own radius");
            // Both radii at once, with the slabs' and the steps' heights over them.
            let most = (0..300).map(|k| k as f64 * 0.01).rfind(|h| round((h - 0.25).max(0.0), 2.0) + round(*h, 3.0) >= d - 2.0 * CELL).unwrap_or(0.0);
            assert!(z <= most + 0.6, "steered {on}: {z} left standing at {d}, {most} at the most");
        }
    }

    // A picked open floor whose wall stands on a ledge 6 wide and 1 high: the ledge is not this floor's,
    // so what stands on it is what stands there with no radius left.
    let (setup, mut geo) = open_floor(region(rect(0.0, 0.0, 100.0, 24.0), vec![]), vec![region(rect(0.0, 30.0, 100.0, 50.0), vec![])]);
    geo.obstacles.push(prism(region(rect(0.0, 24.0, 100.0, 30.0), vec![]), -5.0, -4.0));
    let air = |p: [f64; 2]| if (-3.0..103.0).contains(&p[0]) && (-3.0..53.0).contains(&p[1]) { 0.0 } else { -20.0 };
    let made = |s: Strategy| {
        let tp = generate(&K, &setup, &op(s), &tool(), &geo).unwrap();
        let (stock, bad) = cut_heights(&tp.moves, 5.0, air, [-20.0, -20.0], [120.0, 70.0]);
        assert!(bad.is_empty(), "{bad:?}");
        stock
    };
    let s = leaving(passes(0.0, -5.0, 5.0, 4.0), 2.0);
    for on in [false, true] {
        let (plain, stock) = (made(steered(&leaving(passes(0.0, -5.0, 5.0, 4.0), 0.0), on)), made(steered(&s, on)));
        like_a_radius(&stock, [50.0, 24.0], [0.0, -1.0], -5.0, 2.0, 0.15);
        for i in 0..28 {
            let at = [50.0, 24.3 + 0.2 * i as f64];
            assert!(
                stock.at(at) >= -4.0 - 1e-6 && stock.at(at) <= plain.at(at) + 1e-6,
                "steered {on}, at {at:?}: {} and {}",
                stock.at(at),
                plain.at(at)
            );
        }
    }
}

/// Vises along both sides of a plate `w` by `h`, each a base, two jaws, a ledge outside each jaw and bolts
/// of their own heights on it.
fn stepped_vises(w: f64, h: f64) -> Boxes {
    let mut boxes = Vec::new();
    for (i, name) in ["vise 1", "vise 2", "vise 3"].into_iter().enumerate() {
        let x = (i as f64 + 0.5) * w / 3.0;
        let mut add = |x0: f64, y0: f64, x1: f64, y1: f64, top: f64| boxes.push((name, [x + x0, y0, -150.0], [x + x1, y1, top]));
        add(-70.0, -90.0, 70.0, h + 90.0, -80.0);
        for (jaw, ledge, bolt) in [([-24.0, -0.5], [-44.0, -24.0], -40.0), ([h + 0.5, h + 24.0], [h + 24.0, h + 44.0], h + 30.0)] {
            add(-70.0, jaw[0], 70.0, jaw[1], -13.0);
            add(-70.0, ledge[0], 70.0, ledge[1], -26.0);
            for k in 0..4 {
                let k = f64::from(k);
                add(-60.0 + 35.0 * k, bolt, -45.0 + 35.0 * k, bolt + 8.0, -20.0 - 0.5 * k);
            }
        }
    }
    Boxes(boxes, vec![])
}

/// A step across a plate, open on three sides, its wall drawn in short sides: the plate held in vises.
fn waving_step(sides: usize) -> (Setup, Geometry, f64, f64) {
    use solidcraft_cam_toolpath::probe::ObstacleKind;
    let (w, h) = (640.0, 260.0);
    let mut setup = setup();
    setup.stock = Stock::Box { min: [-2.0, -2.0, -60.0], max: [w + 2.0, h + 2.0, 0.0], tenon: None };
    let wall: Vec<Vec2> = (0..=sides).map(|i| w * i as f64 / sides as f64).map(|x| v(x, 130.0 + 20.0 * (x / 70.0).det_sin())).collect();
    let mut floor = vec![v(0.0, 0.0), v(w, 0.0)];
    floor.extend(wall.iter().rev());
    let mut high = wall;
    high.extend([v(w, h), v(0.0, h)]);
    let part = |r: Loop2, bottom, top| Obstacle { kind: ObstacleKind::Part, name: "Plate".into(), regions: vec![region(r, vec![])], bottom, top };
    let obstacles = vec![part(rect(0.0, 0.0, w, h), -60.0, -24.0), part(Loop2::polygon(&high), -24.0, 0.0)];
    let floors = vec![solidcraft_cam_toolpath::FloorSides::Open];
    (setup, Geometry { regions: vec![region(Loop2::polygon(&floor), vec![])], floors, obstacles, ..Default::default() }, w, h)
}

/// A pocket beside a wall of many short sides, and a contour, in vises of many steps: a depth that meets
/// what the one before met asks the kernel nothing more (one ring took seconds, asked for again at every
/// depth). The tool keeps off every vise.
#[test]
fn a_big_open_pocket_and_a_contour_in_vises_are_worked_out_once_for_all_depths() {
    let (setup, step, w, h) = waving_step(200);
    let vises = stepped_vises(w, h);
    let mill = Tool { diameter: 12.0, shaft_diameter: 12.0, flute_length: 30.0, shoulder_length: 30.0, body_length: 50.0, ..tool() };
    let whole = Geometry { regions: vec![region(rect(0.0, 0.0, w, h), vec![])], ..Default::default() };
    let pocket = |p| Strategy::Pocket2d { faces: vec![], passes: p, rest: false };
    let asked = |s: Strategy, geo: &Geometry| {
        let kernel = Refusing { asked: Default::default(), place: usize::MAX.into(), after: usize::MAX, of: 0 };
        let made = generate_with(&kernel, &setup, &op(s), &mill, geo, None, Some(&vises), Stop::NEVER).unwrap();
        let cuts: Vec<&Move> = made.moves.iter().filter(|m| matches!(m.kind, MoveKind::Linear | MoveKind::Arc { .. })).collect();
        assert!(cuts.iter().any(|m| (m.to[2] + 24.0).abs() < 1e-9), "{:?}", made.findings);
        let keep = 6.0 + solidcraft_cam_toolpath::fixtures::FIXTURE_CLEARANCE - 0.01;
        for m in cuts {
            for (name, low, high) in vises.0.iter().filter(|b| b.2[2] > m.to[2]) {
                assert!(outside_box(m.to, *low, *high) >= keep, "{name} is met at {:?}", m.to);
            }
        }
        kernel.asked.load(std::sync::atomic::Ordering::Relaxed)
    };
    for (what, few, many, geo) in [
        ("pocket", pocket(passes(0.0, -24.0, 8.0, 5.0)), pocket(passes(0.0, -24.0, 1.0, 5.0)), &step),
        ("contour", contour_outside(passes(0.0, -24.0, 8.0, 5.0)), contour_outside(passes(0.0, -24.0, 1.0, 5.0)), &whole),
    ] {
        let (few, many) = (asked(few, geo), asked(many, geo));
        assert!(few < 100 && many < 100, "{what}: the kernel is asked {few} times for 3 depths, {many} for 24");
    }
}

/// A stepover over half the tool clears an open step beside a wall of many short sides: whether the wide
/// rings leave floor was asked of the kernel, which refused, and nothing was cut.
#[test]
fn a_wide_stepover_beside_a_wall_of_many_sides_is_cut() {
    let (setup, step, _, _) = waving_step(200);
    let p = passes(0.0, -24.0, 24.0, 7.0);
    let made = generate(&K, &setup, &op(Strategy::Pocket2d { faces: vec![], passes: p, rest: false }), &tool(), &step).unwrap();
    assert!(made.findings.is_empty(), "{:?}", made.findings);
    assert!(made.moves.iter().filter(|m| (m.to[2] + 24.0).abs() < 1e-9).count() > 1000);
}

/// What is kept off for a vise of many steps is what is kept off for each step by itself, joined: none
/// left out for lying in another reaches past it.
#[test]
fn a_vise_of_many_steps_is_kept_off_as_all_its_steps_are() {
    use solidcraft_cam_toolpath::fixtures::KeepOut;
    let segment = |height, d| solidcraft_cam_model::HolderSegment { height, lower_diameter: d, upper_diameter: d };
    let segments = vec![segment(6.0, 24.0), segment(20.0, 44.0), segment(10.0, 30.0)];
    let holder = Some(solidcraft_cam_model::Holder { description: String::new(), product_id: None, segments });
    let mill = Tool { holder, ..tool() };
    let vises = stepped_vises(640.0, 260.0);
    let apart = Boxes(vises.0.iter().enumerate().map(|(i, b)| (&*Box::leak(format!("step {i}").into_boxed_str()), b.1, b.2)).collect(), vec![]);
    let p = passes(0.0, -40.0, 5.0, 4.0);
    let joined = |sets: Vec<(String, Vec<Region2>)>| {
        sets.into_iter()
            .fold(Vec::new(), |all, (_, k)| solidcraft_cam_toolpath::remaining::combine(&K, &all, &k, solidcraft_kernel_api::BoolOp::Union).unwrap())
    };
    for z in [-1.0, -12.0, -19.0, -21.0, -30.0, -40.0] {
        let of = |f: &Boxes| joined(KeepOut::new(f, &mill, &p).together_at(&K, z).unwrap());
        let (got, whole) = (of(&vises), of(&apart));
        assert_eq!(got.is_empty(), whole.is_empty(), "at {z}");
        for (a, b, what) in [(&got, &whole, "too much"), (&whole, &got, "too little")] {
            let over = if a.is_empty() { Vec::new() } else { K.region_boolean(a, b, solidcraft_kernel_api::BoolOp::Cut, 1e-6).unwrap() };
            assert!(area(&over) < 1e-3, "at {z}: {} mm2 {what}", area(&over));
        }
    }
}

/// The floor that rings farther apart than the tool's radius leave is the floor less a band of that
/// radius round every ring.
#[test]
fn the_floor_wide_rings_leave_is_what_no_ring_reaches() {
    use solidcraft_cam_toolpath::offset::boundary_band;
    use solidcraft_kernel_api::BoolOp;
    let cutter = Cutter { radius: 3.0, centre_cutting: None, corner: 0.0 };
    let floors = [
        region(rect(0.0, 0.0, 100.0, 60.0), vec![circle(v(62.0, 28.0), 10.0)]),
        region(Loop2::polygon(&[v(0.0, 0.0), v(70.0, 0.0), v(40.0, 45.0), v(12.0, 50.0)]), vec![]),
        region(rect(0.0, 0.0, 41.3, 23.7), vec![]),
    ];
    let mut found = 0;
    for floor in &floors {
        for step in [3.4, 4.4, 5.3] {
            // The rings as asked for, whether or not they leave floor.
            let at = |k: i32| offset_regions(&K, std::slice::from_ref(floor), -(3.0 + step * f64::from(k))).unwrap();
            let rings: Vec<(f64, Vec<Region2>)> = (0..40).map(|k| (3.0 + step * f64::from(k), at(k))).take_while(|r| !r.1.is_empty()).collect();
            let got = pocket::leftover(&K, &rings, cutter.radius, Stop::NEVER).unwrap();
            let mut left = offset_regions(&K, &rings[0].1, 3.0).unwrap();
            for (_, ring) in &rings {
                left = K.region_boolean(&left, &boundary_band(&K, ring, 3.0, Stop::NEVER).unwrap(), BoolOp::Cut, 1e-6).unwrap();
            }
            assert!((got - area(&left)).abs() < 1e-3, "{step}: {got}, not {}", area(&left));
            found += usize::from(got > 0.1);
        }
    }
    assert!(found > 3, "{found} leave floor");
}

/// A tap drill is a little over a hole drawn at the thread's inside diameter, and a drill named in
/// the other unit is off by its rounding: both fit. More than that opens the hole up.
#[test]
fn a_tap_drill_fits_a_hole_drawn_at_the_thread_s_inside_diameter() {
    use solidcraft_cam_toolpath::drill::{DrillFit, drill_fit};
    const IN: f64 = 25.4;
    // The usual tap drill and the thread's least inside diameter: 4-40, 6-32, 10-32, 1/4-20, 1/2-13
    // in inches, then M3, M6 and M12.
    for (drill, hole) in [(0.089, 0.0813), (0.1065, 0.0997), (0.159, 0.1517), (0.201, 0.1959), (0.4219, 0.4167)] {
        assert_eq!(drill_fit(drill * IN, hole * IN), DrillFit::Fits, "{drill} in {hole}");
    }
    for (drill, hole) in [(2.5, 2.459), (5.0, 4.917), (10.2, 10.106), (5.0, 5.00126), (4.0, 6.0)] {
        assert_eq!(drill_fit(drill, hole), DrillFit::Fits, "{drill} in {hole}");
    }
    // A 3/4-10's drill is .015 in over its inside diameter: said, unless the hole is known to be
    // threaded. So is the next 64th up in a half inch hole, however big the hole.
    assert_eq!(drill_fit(0.6562 * IN, 0.6417 * IN), DrillFit::Opens);
    assert_eq!(drill_fit(0.5156 * IN, 0.5 * IN), DrillFit::Opens);
    assert_eq!(drill_fit(1.05 * IN, IN), DrillFit::Opens);
    assert_eq!(drill_fit(5.6, 5.0), DrillFit::Opens);
    assert_eq!(drill_fit(7.0, 5.0), DrillFit::FarTooBig);
    for bad in [f64::NAN, f64::INFINITY, 0.0, -1.0] {
        assert_eq!(drill_fit(5.0, bad), DrillFit::Fits);
        assert_eq!(drill_fit(bad, 5.0), DrillFit::Fits);
    }
}
