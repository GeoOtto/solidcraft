//! Stop is heard by every 2.5D strategy: on a plate big enough that each one works for a while,
//! a stop set at several moments ends it soon after. Inch part: a 20 x 20 in plate, 1/8 in tool.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use solidcraft_cam_model::{
    Compensation, Coolant, DEFAULT_CHAMFER_CUSP, DrillCycle, EdgeProfile, Finding, FindingKind, HeavyBite, Operation, OperationKind, Passes, Setup,
    Side, Stock, Strategy, Tool, ToolKind, Wcs, WorkOffset,
};
use solidcraft_cam_toolpath::bore::BoreHole;
use solidcraft_cam_toolpath::fixtures::Fixtures;
use solidcraft_cam_toolpath::{Geometry, Hole, Loop2, Region2, Seg2, Stop, ThreadHole, ToolpathError, Vec2, generate_with};
use solidcraft_kernel::backend::Solidcore;
use solidcraft_math::prelude::*;

const IN: f64 = 25.4;
/// How long after a stop a strategy may still work.
const SOON: Duration = Duration::from_millis(1000);

fn v(x: f64, y: f64) -> Vec2 {
    Vec2::new(x, y)
}

fn closed(points: &[Vec2]) -> Loop2 {
    let next = points.iter().skip(1).chain(points.first());
    Loop2 { segs: points.iter().zip(next).map(|(a, b)| Seg2::Line { a: *a, b: *b }).collect() }
}

/// A 20 in square whose sides carry 1/4 in teeth, with a grid of 3/8 in round islands.
fn plate() -> Region2 {
    let side = 20.0 * IN;
    let teeth = 40;
    let step = side / f64::from(teeth);
    let mut points = Vec::new();
    for (from, along, out) in [
        (v(0.0, 0.0), v(1.0, 0.0), v(0.0, -1.0)),
        (v(side, 0.0), v(0.0, 1.0), v(1.0, 0.0)),
        (v(side, side), v(-1.0, 0.0), v(0.0, 1.0)),
        (v(0.0, side), v(0.0, -1.0), v(-1.0, 0.0)),
    ] {
        for i in 0..teeth {
            let at = from + along * (step * f64::from(i));
            points.push(at);
            points.push(at + along * (step * 0.5) + out * (0.25 * IN));
        }
    }
    let holes = grid(14).into_iter().map(|c| Loop2::circle(c, 0.1875 * IN).reversed()).collect();
    Region2 { outer: closed(&points), holes }
}

/// `n` by `n` places over the plate.
fn grid(n: u32) -> Vec<Vec2> {
    let step = 20.0 * IN / f64::from(n);
    (0..n * n).map(|i| v((f64::from(i % n) + 0.5) * step, (f64::from(i / n) + 0.5) * step)).collect()
}

fn passes() -> Passes {
    Passes {
        top: 0.0,
        bottom: -IN,
        stepdown: 0.05 * IN,
        stepover: 0.02 * IN,
        radial_stock_to_leave: 0.0,
        axial_stock_to_leave: 0.0,
        clearance_height: 0.6 * IN,
        retract_height: 0.2 * IN,
        ramp_angle: None,
        lead_radius: 0.05 * IN,
        helix_diameter: None,
        feed_height: None,
        height_refs: None,
        leads: None,
        overlap: 0.0,
    }
}

fn tool(kind: ToolKind, diameter: f64) -> Tool {
    Tool {
        id: "t1".into(),
        number: 1,
        length_offset: 1,
        diameter_offset: 1,
        kind,
        description: String::new(),
        vendor: None,
        product_id: None,
        diameter,
        corner_radius: 0.0,
        tip_angle: (kind == ToolKind::ChamferMill).then_some(90f64.to_radians()),
        flute_length: 1.5 * IN,
        shoulder_length: 1.6 * IN,
        body_length: 2.0 * IN,
        overall_length: 3.0 * IN,
        shaft_diameter: diameter,
        neck_diameter: None,
        shaft: Vec::new(),
        taper_angle: None,
        flutes: 3,
        thread_pitch: None,
        thread_teeth: None,
        centre_cutting: None,
        profile_angle: (kind == ToolKind::ThreadMill).then_some(60f64.to_radians()),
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

fn operation(strategy: Strategy) -> Operation {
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
    let side = 20.5 * IN;
    Setup {
        fixture_avoid: None,
        id: "s1".into(),
        name: "OP1".into(),
        op_number: Some(1),
        machine: None,
        wcs: Wcs { origin: [0.0; 3], x_axis: [1.0, 0.0, 0.0], z_axis: [0.0, 0.0, 1.0], offset: WorkOffset::G54 },
        stock: Stock::Box { min: [-0.5 * IN, -0.5 * IN, -1.5 * IN], max: [side, side, 0.05 * IN], tenon: None },
        stock_rule: None,
        fixture_bodies: vec![],
        zero_from: None,
        made_by: None,
        offset_place: None,
        run_on: vec![],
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

/// Toe clamps along the plate's edges, 1 in up.
struct Clamps;

impl Fixtures for Clamps {
    fn section(&self, _: f64, _: f64, tol: f64) -> Result<Vec<(String, Region2)>, String> {
        Ok((0..40)
            .map(|i| {
                let x = 0.5 * IN * f64::from(i);
                let (a, b) = (v(x - tol, -0.4 * IN - tol), v(x + 0.3 * IN + tol, 0.3 * IN + tol));
                (format!("clamp {i}"), Region2 { outer: closed(&[a, v(b.x, a.y), b, v(a.x, b.y)]), holes: vec![] })
            })
            .collect())
    }
    fn top(&self) -> Option<f64> {
        Some(1.0 * IN)
    }
    fn unchecked(&self) -> Vec<(String, String)> {
        Vec::new()
    }
    fn names(&self) -> Vec<String> {
        (0..40).map(|i| format!("clamp {i}")).collect()
    }
}

/// Sets the stop at several moments, the kernel's own right after it as the engine does (one
/// boolean over a whole plate runs for seconds and hears only that); the longest a strategy went on after one, and how long it
/// worked when it was done before the last. A wait over the limit is timed twice more and the
/// shortest counts: a busy PC holds up one try, a strategy that doesn't look is late every time.
fn longest_wait(name: &str, strategy: Strategy, tool: &Tool, geometry: &Geometry, clamped: bool) {
    let (setup, op) = (setup(), operation(strategy));
    let mut worst = (Duration::ZERO, 0.0);
    let mut moments: Vec<(f64, Option<Duration>, u32)> = [2.5, 1.2, 0.5, 0.15, 0.0].map(|after| (after, None, 1)).to_vec();
    while let Some((after, best, tries)) = moments.pop() {
        let flag = AtomicBool::new(after == 0.0);
        let kernel = solidcraft_kernel::Stop::new();
        let (made, waited, whole) = std::thread::scope(|sc| {
            let set = sc.spawn(|| {
                std::thread::sleep(Duration::from_secs_f64(after));
                flag.store(true, Ordering::Relaxed);
                kernel.stop();
                Instant::now()
            });
            let begun = Instant::now();
            let fixtures = clamped.then_some(&Clamps as &dyn Fixtures);
            let made = kernel.within(|| generate_with(&Solidcore, &setup, &op, tool, geometry, None, fixtures, Stop::on(&flag)));
            let ended = Instant::now();
            (made, ended.saturating_duration_since(set.join().unwrap()), ended - begun)
        });
        // Never an empty toolpath that says the geometry failed, which is what a boolean the stop
        // ended part way answers (Priya, 2026-12-23). A clamp in the way of all of it is a true reason.
        if let Ok(t) = &made {
            let failed = |f: &Finding| matches!(&f.kind, FindingKind::NotMade { why, .. } if !why.ends_with("in the way"));
            assert!(!t.findings.iter().any(failed), "{name}, clamps {clamped}: {:?}", t.findings);
        }
        match made {
            Err(ToolpathError::Cancelled) if flag.load(Ordering::Relaxed) => {}
            // Made to its end after the stop: how long that took counts. Empty, it is a stopped run
            // that says it finished.
            Ok(t) if !waited.is_zero() => {
                println!("{name} clamps {clamped}: stop at {after} s answered with {} moves after {waited:.2?}", t.moves.len());
                assert!(!t.moves.is_empty(), "{name}, clamps {clamped}: a stopped run kept as an empty toolpath");
            }
            Ok(t) => {
                println!(
                    "{name}{}: done in {whole:.2?}, {} moves, before the stop at {after} s; {:?}",
                    if clamped { " (clamps)" } else { "" },
                    t.moves.len(),
                    t.findings.first()
                );
                break;
            }
            Err(e) => panic!("{name}: {e}"),
        }
        if tries > 1 || waited >= SOON {
            println!("{name} clamps {clamped}: try {tries} of the stop at {after} s took {waited:.2?}");
        }
        let waited = best.map_or(waited, |b| b.min(waited));
        if waited >= SOON && tries < 3 {
            moments.push((after, Some(waited), tries + 1));
            continue;
        }
        if waited > worst.0 {
            worst = (waited, after);
        }
    }
    println!("{name}{}: longest wait {:.3?}, stop at {} s", if clamped { " (clamps)" } else { "" }, worst.0, worst.1);
    assert!(worst.0 < SOON, "{name}, clamps {clamped}: went on {:?} after a stop at {} s", worst.0, worst.1);
}

fn both(name: &str, strategy: Strategy, tool: &Tool, geometry: &Geometry) {
    for clamped in [false, true] {
        longest_wait(name, strategy.clone(), tool, geometry, clamped);
    }
}

fn mill() -> Tool {
    tool(ToolKind::FlatEndMill, 0.125 * IN)
}

fn of_regions() -> Geometry {
    Geometry { regions: vec![plate()], ..Geometry::default() }
}

#[test]
fn face_hears_stop() {
    let small = Passes { stepover: 0.01 * IN, stepdown: 0.01 * IN, ..passes() };
    both(
        "face",
        Strategy::Face { passes: small, ends: None, finish_depth: 0.0, direction: Default::default(), outline: Vec::new(), boundary: None },
        &mill(),
        &Geometry::default(),
    );
}

#[test]
fn contour_hears_stop() {
    let st = |side, stepovers| Strategy::Contour2d {
        open_chain: false,
        edges: vec![],
        passes: passes(),
        side,
        stepovers,
        finish_passes: 2,
        finish_stepover: 0.01 * IN,
        tabs: None,
        entry: None,
        sides: vec![],
        spring_pass: false,
        full_passes: false,
        silhouette: None,
    };
    both("contour outside", st(Side::Outside, 20), &mill(), &of_regions());
    both("contour inside", st(Side::Inside, 20), &mill(), &of_regions());
}

#[test]
fn pocket_hears_stop() {
    both("pocket", Strategy::Pocket2d { faces: vec![], passes: passes(), rest: false }, &mill(), &of_regions());
}

#[test]
fn adaptive_hears_stop() {
    let st = |from_outside| Strategy::Adaptive2d {
        faces: vec![],
        passes: passes(),
        optimal_load: 0.02 * IN,
        from_outside,
        heavy_bite: HeavyBite::default(),
        rest: false,
        new_passes: false,
        corner_to_leave: None,
    };
    both("adaptive", st(false), &mill(), &of_regions());
    both("adaptive from outside", st(true), &mill(), &of_regions());
}

/// A wave of 20 000 short lines, slotted and traced.
fn wave() -> Geometry {
    let points: Vec<Vec2> = (0..=20_000).map(|i| f64::from(i) * 0.001 * IN).map(|x| v(x, 5.0 * IN + 2.0 * IN * (x * 0.3).sin())).collect();
    let segs: Vec<Seg2> = points.iter().zip(points.iter().skip(1)).map(|(a, b)| Seg2::Line { a: *a, b: *b }).collect();
    Geometry { paths: vec![segs], ..Geometry::default() }
}

#[test]
fn slot_and_trace_hear_stop() {
    both("slot", Strategy::Slot { edges: vec![], passes: passes() }, &mill(), &wave());
    both("trace", Strategy::Trace { curves: vec![], sketch_curves: vec![], passes: passes(), axial_offset: 0.0, chamfer: None }, &mill(), &wave());
}

#[test]
fn chamfer_hears_stop() {
    let st = |profile| Strategy::Chamfer2d {
        open_chain: false,
        edges: vec![],
        width: 0.03 * IN,
        tip_offset: 0.01 * IN,
        profile,
        cusp: DEFAULT_CHAMFER_CUSP,
        leads: None,
        past_model: true,
    };
    both("chamfer", st(EdgeProfile::Chamfer), &tool(ToolKind::ChamferMill, 0.25 * IN), &of_regions());
}

#[test]
fn hole_strategies_hear_stop() {
    let at = grid(70);
    let holes = at.iter().map(|c| Hole { at: *c, top: 0.0, depth: 0.9 * IN, diameter: Some(0.125 * IN), open_depth: 0.0, standing: None }).collect();
    let drills = Strategy::Drill {
        holes: vec![],
        cycle: DrillCycle::Peck { peck: 0.02 * IN },
        chamfer: None,
        tip_through: false,
        break_through: 0.0,
        through_only: false,
        to_stock_bottom: false,
        bottom_face: None,
        feed_height: None,
        top: None,
    };
    both("drill", drills, &tool(ToolKind::Drill, 0.125 * IN), &Geometry { holes, ..Geometry::default() });

    let threads = at.iter().map(|c| ThreadHole { at: *c, top: 0.0, depth: 0.9 * IN, diameter: 0.2 * IN }).collect();
    let mills = Strategy::ThreadMill {
        feed_at: Default::default(),
        holes: vec![],
        internal: true,
        pitch: IN / 40.0,
        thread: None,
        hand: Default::default(),
        starts: 1,
        major_diameter: Some(0.225 * IN),
        thread_depth: None,
        top: None,
        bottom: None,
        teeth_per_step: None,
        radial_passes: 3,
        spring_pass: true,
        direction: Default::default(),
    };
    both("thread mill", mills, &tool(ToolKind::ThreadMill, 0.12 * IN), &Geometry { threads, ..Geometry::default() });
}

#[test]
fn bore_hears_stop() {
    let bores = Strategy::Bore {
        radial_passes: None,
        holes: vec![],
        internal: true,
        passes: Passes { stepdown: 0.002 * IN, ..passes() },
        pitch: None,
        break_through: None,
        finishing_passes: 3,
        spring_pass: true,
        direction: Default::default(),
    };
    let round = |c| BoreHole {
        at: c,
        diameter: 0.25 * IN,
        start_diameter: None,
        start_bottom: None,
        start_top: None,
        floor: false,
        cone: None,
        full: true,
        bottom: None,
        past_end: 0.0,
    };
    let holes = Geometry { bores: grid(70).into_iter().map(round).collect(), ..Geometry::default() };
    both("bore", bores.clone(), &mill(), &holes);
    // Walls that are no round hole: the plate's own outline, ramped down.
    both("bore walls", bores, &mill(), &Geometry { wall_loops: vec![Region2 { holes: vec![], ..plate() }], ..Geometry::default() });
}

/// Another body of very many outlines beside the cut is grown an outline at a time, and the stop is
/// looked at between them.
#[test]
fn a_stop_is_heard_while_the_outlines_of_another_body_are_grown() {
    let outline = |k: u32| {
        let t = f64::from(k) * 1e-3;
        let mut round: Vec<Vec2> = (0..=300).map(|i| 0.2 * f64::from(i)).map(|y| v(2.6 * IN + t + 0.5 * (0.4 * y + 3.0 * t).sin(), y)).collect();
        round.extend([v(5.0 * IN, 60.0), v(5.0 * IN, 0.0)]);
        round.reverse();
        Region2 { outer: closed(&round), holes: vec![] }
    };
    let other = (0..3000_u32)
        .map(|k| solidcraft_cam_toolpath::probe::Obstacle {
            kind: solidcraft_cam_toolpath::probe::ObstacleKind::Part,
            name: "Bracket".into(),
            regions: vec![outline(k)],
            bottom: -20.0,
            top: 5.0,
        })
        .collect();
    let plate = Region2 { outer: closed(&[v(0.0, 0.0), v(2.0 * IN, 0.0), v(2.0 * IN, 2.0 * IN), v(0.0, 2.0 * IN)]), holes: vec![] };
    let geometry = Geometry { regions: vec![plate], other_parts: other, top: Some(0.0), ..Default::default() };
    let strategy = Strategy::Contour2d {
        edges: vec![],
        passes: passes(),
        side: solidcraft_cam_model::Side::Outside,
        stepovers: 1,
        finish_passes: 0,
        finish_stepover: 0.25,
        tabs: None,
        entry: None,
        open_chain: false,
        sides: vec![],
        spring_pass: false,
        full_passes: false,
        silhouette: None,
    };
    longest_wait("contour beside a body of many outlines", strategy, &mill(), &geometry, false);
}
