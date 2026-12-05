//! The 2.5D strategies on analytic parts: every expected value is worked out by hand from the
//! shape (rectangles, circles, islands), never taken from another CAM product.

use std::f64::consts::{PI, TAU};

use solidcraft_cam_model::{
    Coolant, DrillCycle, Move, MoveKind, Operation, OperationKind, Passes, Setup, Side, Stock, Strategy, Tool, ToolKind, Wcs,
};
use solidcraft_cam_toolpath::offset::{offset_regions, segment_band};
use solidcraft_cam_toolpath::{
    Cutter, Feeds, Geometry, Hole, Loop2, Region2, Seg2, ToolpathError, Vec2, contour, depth_levels, drill, face, generate, pocket,
};
use solidcraft_kernel::backend::Solidcore;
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
    Feeds { spindle_rpm: 8000.0, cutting: 1000.0, plunge: 300.0, ramp: 500.0, coolant: Coolant::Flood }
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
    let band = solidcraft_cam_toolpath::offset::union_all(&K, pieces).unwrap();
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
}

// ---- contour -------------------------------------------------------------------------------

#[test]
fn outside_contour_of_a_rectangle_is_its_perimeter_plus_one_tool_circle() {
    let r = [region(rect(0.0, 0.0, 100.0, 50.0), vec![])];
    let p = passes(0.0, -10.0, 4.0, 4.0);
    let moves = contour::contour(&K, &r, Cutter { radius: 5.0 }, Side::Outside, &p, &feeds()).unwrap();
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
    let moves = contour::contour(&K, &r, Cutter { radius: 5.0 }, Side::Inside, &p, &feeds()).unwrap();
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
    let moves = contour::contour(&K, &r, Cutter { radius: 5.0 }, Side::Outside, &p, &feeds()).unwrap();
    // Contour plus two quarter arcs of radius 3.
    let len = cut_length_at(&moves, -5.0);
    assert!((len - (300.0 + TAU * 5.0 + PI * 3.0)).abs() < 1e-6, "{len}");
    let arcs = moves.iter().filter(|m| matches!(m.kind, MoveKind::Arc { .. })).count();
    assert!(arcs >= 6, "{arcs}");
}

#[test]
fn a_ramped_contour_descends_steadily_then_cuts_the_whole_loop() {
    let r = [region(rect(0.0, 0.0, 100.0, 50.0), vec![])];
    let mut p = passes(0.0, -4.0, 4.0, 4.0);
    p.ramp_angle = Some(2f64.to_radians());
    let moves = contour::contour(&K, &r, Cutter { radius: 5.0 }, Side::Outside, &p, &feeds()).unwrap();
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

// ---- pocket --------------------------------------------------------------------------------

#[test]
fn a_round_pocket_clears_in_rings_one_stepover_apart() {
    let r = [region(circle(v(0.0, 0.0), 20.0), vec![])];
    let p = passes(0.0, -6.0, 6.0, 4.0);
    let moves = pocket::pocket(&K, &r, Cutter { radius: 5.0 }, &p, &feeds()).unwrap();
    // Rings at radius 15, 11, 7 and 3; the links between them, 4 mm each, stay down.
    let rings = TAU * (15.0 + 11.0 + 7.0 + 3.0);
    let len = cut_length_at(&moves, -6.0);
    assert!((len - (rings + 3.0 * 4.0)).abs() < 1e-6, "{len}");
    // One plunge, no retract inside the pocket.
    let rapids_low = moves.iter().filter(|m| m.kind == MoveKind::Rapid && m.to[2] < 0.0).count();
    assert_eq!(rapids_low, 0);
}

#[test]
fn a_pocket_with_an_island_never_comes_closer_than_the_tool_radius() {
    let r = [region(rect(0.0, 0.0, 80.0, 50.0), vec![circle(v(40.0, 25.0), 8.0)])];
    let mut p = passes(0.0, -10.0, 5.0, 3.0);
    p.radial_stock_to_leave = 0.25;
    let cutter = Cutter { radius: 3.0 };
    let moves = pocket::pocket(&K, &r, cutter, &p, &feeds()).unwrap();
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
    let moves = pocket::pocket(&K, &r, Cutter { radius: 5.0 }, &p, &feeds()).unwrap();
    let first_cut = moves.iter().find(|m| matches!(m.kind, MoveKind::Linear) && m.to[2] < 0.0).unwrap();
    // The innermost ring of a 60 x 40 pocket shrunk by 5 + 4k sits near the middle.
    assert!((first_cut.to[0] - 30.0).abs() < 20.0 && (first_cut.to[1] - 20.0).abs() < 10.0, "{:?}", first_cut.to);
}

#[test]
fn a_tool_too_big_for_the_pocket_is_refused() {
    let r = [region(circle(v(0.0, 0.0), 4.0), vec![])];
    let e = pocket::pocket(&K, &r, Cutter { radius: 5.0 }, &passes(0.0, -1.0, 1.0, 1.0), &feeds()).unwrap_err();
    assert_eq!(e, ToolpathError::ToolDoesNotFit);
}

// ---- face ----------------------------------------------------------------------------------

#[test]
fn facing_rows_cover_the_area_and_run_past_it() {
    let p = passes(1.0, 0.0, 2.0, 30.0);
    let moves = face::face(([0.0, 0.0], [100.0, 50.0]), Cutter { radius: 25.0 }, &p, &feeds()).unwrap();
    // Rows at y = 5 and y = 35 (the first takes 30 of the edge, the second reaches 60 >= 50).
    let ys: Vec<f64> = moves.iter().filter(|m| m.kind == MoveKind::Linear && m.to[2] == 0.0).map(|m| m.to[1]).collect();
    assert!(ys.contains(&5.0) && ys.contains(&35.0) && ys.iter().all(|y| *y == 5.0 || *y == 35.0));
    let row = 100.0 + 2.0 * (25.0 + face::RUN_OUT);
    assert!((cut_length_at(&moves, 0.0) - (2.0 * row + 30.0)).abs() < 1e-9);
}

// ---- drill ---------------------------------------------------------------------------------

#[test]
fn holes_are_drilled_nearest_first_with_one_cycle_each() {
    let holes = [
        Hole { at: v(0.0, 0.0), top: 0.0, depth: 10.0 },
        Hole { at: v(100.0, 0.0), top: 0.0, depth: 10.0 },
        Hole { at: v(10.0, 0.0), top: -5.0, depth: 8.0 },
    ];
    let moves = drill::drill(&holes, DrillCycle::Peck { peck: 2.0 }, 15.0, 2.5).unwrap();
    let cycles: Vec<&Move> = moves.iter().filter(|m| matches!(m.kind, MoveKind::Cycle { .. })).collect();
    assert_eq!(cycles.iter().map(|m| m.to[0]).collect::<Vec<_>>(), vec![0.0, 10.0, 100.0]);
    let MoveKind::Cycle { depth, retract, .. } = cycles[1].kind else { unreachable!() };
    assert_eq!((depth, retract, cycles[1].to[2]), (8.0, -2.5, -5.0));
    assert!(moves.iter().filter(|m| m.kind == MoveKind::Rapid).all(|m| m.to[2] == 15.0));
}

// ---- hostile input -------------------------------------------------------------------------

#[test]
fn hostile_params_never_panic() {
    let r = [region(rect(0.0, 0.0, 10.0, 10.0), vec![])];
    let c = Cutter { radius: 1.0 };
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
            let _ = pocket::pocket(&K, &r, c, &p, &feeds());
            let _ = contour::contour(&K, &r, c, Side::Outside, &p, &feeds());
            let _ = face::face(([0.0, 0.0], [10.0, 10.0]), c, &p, &feeds());
        }
        let _ = pocket::pocket(&K, &r, Cutter { radius: x }, &passes(0.0, -1.0, 1.0, 1.0), &feeds());
        let _ = drill::drill(&[Hole { at: v(x, 0.0), top: x, depth: x }], DrillCycle::Peck { peck: x }, x, x);
    }
    let free =
        [Region2 { outer: Loop2 { segs: vec![Seg2::Cubic { p0: v(0.0, 0.0), p1: v(1.0, 1.0), p2: v(2.0, 1.0), p3: v(0.0, 0.0) }] }, holes: vec![] }];
    assert_eq!(pocket::pocket(&K, &free, c, &passes(0.0, -1.0, 1.0, 1.0), &feeds()).unwrap_err(), ToolpathError::FreeForm);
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
        flutes: 3,
        thread_pitch: None,
        material: None,
        coolant: Coolant::Flood,
        holder: None,
        presets: vec![],
        extra: Default::default(),
    }
}

fn op(strategy: Strategy) -> Operation {
    Operation {
        id: "op1".into(),
        name: "op".into(),
        tool: "t1".into(),
        preset: None,
        spindle_rpm: 8000.0,
        cutting_feed: 1000.0,
        plunge_feed: 300.0,
        coolant: Coolant::Flood,
        kind: OperationKind::ThreeAxis(strategy),
        suppressed: false,
    }
}

fn setup() -> Setup {
    Setup {
        id: "s1".into(),
        name: "OP1".into(),
        op_number: Some(1),
        machine: None,
        wcs: Wcs { origin: [0.0; 3], x_axis: [1.0, 0.0, 0.0], z_axis: [0.0, 0.0, 1.0], offset: 54 },
        stock: Stock::Box { min: [0.0, 0.0, -20.0], max: [100.0, 50.0, 1.0] },
        fixture_bodies: vec![],
        part_bodies: vec![],
        operations: vec![],
    }
}

#[test]
fn generate_dispatches_and_names_what_is_not_built_yet() {
    let geo = Geometry { regions: vec![region(rect(0.0, 0.0, 100.0, 50.0), vec![])], holes: vec![] };
    let p = passes(0.0, -5.0, 5.0, 4.0);
    let tp = generate(&K, &setup(), &op(Strategy::Pocket2d { faces: vec![], passes: p.clone() }), &tool(), &geo).unwrap();
    assert_eq!((tp.operation.as_str(), tp.tool.as_str(), tp.spindle_rpm), ("op1", "t1", 8000.0));
    assert!(tp.moves.iter().all(|m| m.axis == [0.0, 0.0, 1.0]));
    // The post's approach goes to the first move's point: every toolpath starts with a rapid.
    assert_eq!(tp.moves[0].kind, MoveKind::Rapid);
    assert!(matches!(tp.moves[1].kind, MoveKind::Section { .. }));
    let face = generate(&K, &setup(), &op(Strategy::Face { passes: passes(1.0, 0.0, 1.0, 8.0) }), &tool(), &Geometry::default()).unwrap();
    assert_eq!(face.moves[0].kind, MoveKind::Rapid);
    let e = generate(&K, &setup(), &op(Strategy::Slot { edges: vec![], passes: p }), &tool(), &geo).unwrap_err();
    assert_eq!(e, ToolpathError::Unsupported("slot"));
    let mut with_preset = op(Strategy::Face { passes: passes(1.0, 0.0, 1.0, 8.0) });
    with_preset.preset = Some(3);
    assert!(matches!(generate(&K, &setup(), &with_preset, &tool(), &geo), Err(ToolpathError::NoPreset { .. })));
}
