//! Trace: chains joined from picked curves, open chains there and back, closed chains round, the
//! chamfer depth (and no tip offset), the axial offset, the ramp on a short chain, and what is refused. Expected
//! values are worked in each comment from the plan (`cam-plan/Plan - Bore and Trace
//! (2026-12-06).md`).

use cad_geom::det::DetMath;
use solidcraft_cam_model::{Coolant, Move, MoveKind, Passes, Tool, ToolKind};
use solidcraft_cam_toolpath::trace::{JOIN_TOL, TraceSpec, join_chains, trace};
use solidcraft_cam_toolpath::{Feeds, Seg2, Stop, ToolpathError, Vec2};
use solidcraft_math::prelude::*;

const FEEDS: Feeds = Feeds {
    spindle_rpm: 8000.0,
    cutting: 500.0,
    plunge: 150.0,
    ramp: 250.0,
    coolant: Coolant::Flood,
    feed_plane: None,
    link: 0.0,
    link_gap: solidcraft_cam_toolpath::FREE_GAP,
    both_ways: false,
};

fn tool(diameter: f64, tip_angle: Option<f64>) -> Tool {
    Tool {
        id: "t".into(),
        number: 4,
        length_offset: 4,
        diameter_offset: 4,
        kind: if tip_angle.is_some() { ToolKind::ChamferMill } else { ToolKind::FlatEndMill },
        description: "tool".into(),
        vendor: None,
        product_id: None,
        diameter,
        corner_radius: 0.0,
        tip_angle,
        flute_length: 20.0,
        shoulder_length: 20.0,
        body_length: 30.0,
        overall_length: 60.0,
        shaft_diameter: diameter,
        neck_diameter: None,
        shaft: Vec::new(),
        taper_angle: None,
        flutes: 2,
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

/// Top 0, bottom -2, stepdown 1 (levels -1 and -2), retract 3, clearance 20.
fn passes() -> Passes {
    Passes {
        top: 0.0,
        bottom: -2.0,
        stepdown: 1.0,
        stepover: 0.0,
        radial_stock_to_leave: 0.0,
        axial_stock_to_leave: 0.0,
        clearance_height: 20.0,
        retract_height: 3.0,
        ramp_angle: None,
        lead_radius: 0.0,
        helix_diameter: None,
        feed_height: None,
        height_refs: None,
        leads: None,
    }
}

fn v(x: f64, y: f64) -> Vec2 {
    Vec2 { x, y }
}

fn line(a: Vec2, b: Vec2) -> Seg2 {
    Seg2::Line { a, b }
}

fn run(curves: &[Vec<Seg2>], spec: &TraceSpec, p: &Passes, t: &Tool) -> Vec<Move> {
    let (moves, findings) = trace(curves, spec, p, t, &FEEDS, Stop::NEVER).expect("toolpath");
    assert!(findings.is_empty());
    moves
}

fn cutting(moves: &[Move]) -> impl Iterator<Item = &Move> {
    moves.iter().filter(|m| !matches!(m.kind, MoveKind::Rapid | MoveKind::Section { .. }))
}

fn lowest(moves: &[Move]) -> f64 {
    moves.iter().map(|m| m.to[2]).fold(f64::INFINITY, f64::min)
}

#[test]
fn an_open_l_runs_there_and_back_without_lifting() {
    // An L: (0,0) to (10,0) to (10,5). Level -1 runs out to (10,5), level -2 back to (0,0); the
    // only rapids are the approach and the final lift, and nothing goes below -2.
    let l = vec![vec![line(v(0.0, 0.0), v(10.0, 0.0))], vec![line(v(10.0, 0.0), v(10.0, 5.0))]];
    let moves = run(&l, &TraceSpec::default(), &passes(), &tool(3.0, None));
    let first_feed = moves.iter().position(|m| m.kind == MoveKind::Linear).expect("a feed");
    let last_feed = moves.iter().rposition(|m| !matches!(m.kind, MoveKind::Rapid | MoveKind::Section { .. })).expect("a feed");
    assert!(moves[first_feed..=last_feed].iter().all(|m| m.kind != MoveKind::Rapid), "{moves:?}");
    let at = |z: f64| -> Vec<[f64; 3]> { cutting(&moves).filter(|m| (m.to[2] - z).abs() < 1e-9).map(|m| m.to).collect() };
    let one = at(-1.0);
    let two = at(-2.0);
    assert_eq!(one.last().map(|p| (p[0], p[1])), Some((10.0, 5.0)), "{one:?}");
    assert_eq!(two.last().map(|p| (p[0], p[1])), Some((0.0, 0.0)), "{two:?}");
    assert!((lowest(&moves) + 2.0).abs() < 1e-9);
    // No side offset: every point is on the L.
    for m in cutting(&moves) {
        let on = (m.to[1].abs() < 1e-9 && (0.0..=10.0).contains(&m.to[0])) || ((m.to[0] - 10.0).abs() < 1e-9 && (0.0..=5.0).contains(&m.to[1]));
        assert!(on, "{m:?}");
    }
}

#[test]
fn a_closed_circle_is_two_half_arcs_a_level() {
    // One full circle of radius 10: closed, so it runs round; split into two half arcs per level
    // (the post writes no full circle as one arc), the same way round at both levels.
    let circle = vec![vec![Seg2::Arc { center: v(5.0, 5.0), radius: 10.0, start: 0.0, sweep: std::f64::consts::TAU }]];
    let chains = join_chains(&circle);
    assert!(chains.len() == 1 && chains[0].closed);
    let moves = run(&circle, &TraceSpec::default(), &passes(), &tool(3.0, None));
    for z in [-1.0, -2.0] {
        let arcs: Vec<&Move> = moves.iter().filter(|m| matches!(m.kind, MoveKind::Arc { ccw: true, .. }) && (m.to[2] - z).abs() < 1e-9).collect();
        assert_eq!(arcs.len(), 2, "{z}: {moves:?}");
    }
    assert_eq!(moves.iter().filter(|m| matches!(m.kind, MoveKind::Arc { ccw: false, .. })).count(), 0);
}

#[test]
fn a_chamfer_mill_goes_to_the_chamfer2d_depth() {
    // A 90° chamfer mill (half angle 45°, tan 1), 6 mm across: width 0.5 puts the tip 0.5 / 1 =
    // 0.5 below the top, one level at stepdown 1. A tip offset would cut another width with the
    // axis on the edge (0.5 + 0.2 tan 45° = 0.7): refused by name.
    let edge = vec![vec![line(v(0.0, 0.0), v(20.0, 0.0))]];
    let cm = tool(6.0, Some(std::f64::consts::FRAC_PI_2));
    let moves = run(&edge, &TraceSpec { chamfer: Some((0.5, 0.0)), ..Default::default() }, &passes(), &cm);
    assert!((lowest(&moves) + 0.5).abs() < 1e-9, "{}", lowest(&moves));
    let offset = trace(&edge, &TraceSpec { chamfer: Some((0.5, 0.2)), ..Default::default() }, &passes(), &cm, &FEEDS, Stop::NEVER);
    assert_eq!(offset.map(|_| ()), Err(ToolpathError::Parameter { name: "chamfer tip offset (a trace has none)", value: 0.2 }));
    // A 60° spot (tan 30° = 0.57735): 0.5 / 0.57735 = 0.86603 deep.
    let spot = tool(6.0, Some(std::f64::consts::FRAC_PI_3));
    let moves = run(&edge, &TraceSpec { chamfer: Some((0.5, 0.0)), ..Default::default() }, &passes(), &spot);
    assert!((lowest(&moves) + 0.5 / (std::f64::consts::PI / 6.0).det_tan()).abs() < 1e-9);
    // A flat of 0.4 at the tip cuts 0.2 of the width by itself on the edge: 0.3 deep for the same
    // 0.5, and no width as small as the flat's own.
    let mut blunt = tool(6.0, Some(std::f64::consts::FRAC_PI_2));
    blunt.tip_diameter = Some(0.4);
    let moves = run(&edge, &TraceSpec { chamfer: Some((0.5, 0.0)), ..Default::default() }, &passes(), &blunt);
    assert!((lowest(&moves) + 0.3).abs() < 1e-9, "{}", lowest(&moves));
    assert!(moves.iter().all(|m| m.to[1].abs() < 1e-9), "the axis stays on the line: {moves:?}");
    assert!(trace(&edge, &TraceSpec { chamfer: Some((0.2, 0.0)), ..Default::default() }, &passes(), &blunt, &FEEDS, Stop::NEVER).is_err());
    // An axial offset of 0.3 takes the last level 0.3 lower: -2.3 without a chamfer.
    let moves = run(&edge, &TraceSpec { axial_offset: 0.3, ..Default::default() }, &passes(), &tool(3.0, None));
    assert!((lowest(&moves) + 2.3).abs() < 1e-9);
}

#[test]
fn curves_out_of_order_and_reversed_join_into_one_chain() {
    // A 10 square's four sides picked as top, left reversed, bottom, right reversed: one closed
    // chain of four lines. Two open lines 0.005 apart (under JOIN_TOL) join with a bridge line;
    // 0.05 apart they stay two chains.
    let (a, b, c, d) = (v(0.0, 0.0), v(10.0, 0.0), v(10.0, 10.0), v(0.0, 10.0));
    let picked = vec![vec![line(c, d)], vec![line(a, d)], vec![line(a, b)], vec![line(c, b)]];
    let chains = join_chains(&picked);
    assert_eq!(chains.len(), 1, "{chains:?}");
    assert!(chains[0].closed && chains[0].segs.len() == 4);
    for w in chains[0].segs.windows(2) {
        assert!(w[0].end().x == w[1].start().x && w[0].end().y == w[1].start().y);
    }
    let near = vec![vec![line(v(0.0, 0.0), v(5.0, 0.0))], vec![line(v(5.005, 0.0), v(9.0, 0.0))]];
    const { assert!(0.005 < JOIN_TOL) };
    let chains = join_chains(&near);
    assert!(chains.len() == 1 && !chains[0].closed && chains[0].segs.len() == 3, "{chains:?}");
    let far = vec![vec![line(v(0.0, 0.0), v(5.0, 0.0))], vec![line(v(5.05, 0.0), v(9.0, 0.0))]];
    assert_eq!(join_chains(&far).len(), 2);
    // The square cut round: it ends each level where it started, never lifting.
    let moves = run(&picked, &TraceSpec::default(), &passes(), &tool(3.0, None));
    let feeds: Vec<&Move> = cutting(&moves).collect();
    assert!(feeds.iter().all(|m| m.to[0].abs() < 1e-9 || (m.to[0] - 10.0).abs() < 1e-9 || m.to[1].abs() < 1e-9 || (m.to[1] - 10.0).abs() < 1e-9));
}

#[test]
fn a_short_open_chain_ramps_back_and_forth() {
    // A 3 mm line with a 5° ramp: dropping 1 mm needs 1 / tan 5° = 11.43 mm of ramp, so the
    // ramp zigzags along the 3 mm (four legs), Z never rising, then the level runs once flat.
    let short = vec![vec![line(v(0.0, 0.0), v(3.0, 0.0))]];
    let p = Passes { ramp_angle: Some(5f64.to_radians()), ..passes() };
    let moves = run(&short, &TraceSpec::default(), &p, &tool(3.0, None));
    let start = moves.iter().position(|m| m.kind == MoveKind::Linear && m.to[2] <= 0.0 + 1e-9).expect("at the top");
    let feeds: Vec<&Move> =
        moves[start..].iter().filter(|m| !matches!(m.kind, MoveKind::Section { .. })).take_while(|m| m.kind != MoveKind::Rapid).collect();
    for w in feeds.windows(2) {
        assert!(w[1].to[2] <= w[0].to[2] + 1e-9, "{w:?}");
        assert!(w[1].to[0] >= -1e-9 && w[1].to[0] <= 3.0 + 1e-9 && w[1].to[1].abs() < 1e-9);
    }
    // Every ramp move descends at 5° or less.
    let mut prev = moves[start].to;
    for m in &feeds[1..] {
        let run = ((m.to[0] - prev[0]).det_powi(2) + (m.to[1] - prev[1]).det_powi(2)).sqrt();
        assert!(prev[2] - m.to[2] <= run * 5f64.to_radians().det_tan() + 1e-9, "{m:?}");
        prev = m.to;
    }
    assert!((lowest(&moves) + 2.0).abs() < 1e-9);
    // No plunge: every feed down moves sideways too.
    assert!(feeds.windows(2).all(|w| w[1].to[2] >= w[0].to[2] - 1e-9 || (w[1].to[0] - w[0].to[0]).abs() > 1e-9));
}

#[test]
fn hostile_or_missing_input_is_refused_by_name() {
    let t = tool(3.0, None);
    let ok = vec![vec![line(v(0.0, 0.0), v(10.0, 0.0))]];
    let go = |c: &[Vec<Seg2>], s: &TraceSpec, p: &Passes, t: &Tool| trace(c, s, p, t, &FEEDS, Stop::NEVER).map(|_| ());
    assert_eq!(go(&[], &TraceSpec::default(), &passes(), &t), Err(ToolpathError::NoGeometry));
    assert_eq!(go(&[vec![]], &TraceSpec::default(), &passes(), &t), Err(ToolpathError::NoGeometry));
    let spline = vec![vec![Seg2::Cubic { p0: v(0.0, 0.0), p1: v(1.0, 1.0), p2: v(2.0, 1.0), p3: v(3.0, 0.0) }]];
    assert_eq!(go(&spline, &TraceSpec::default(), &passes(), &t), Err(ToolpathError::FreeForm));
    let nan = vec![vec![line(v(f64::NAN, 0.0), v(1.0, 0.0))]];
    assert!(matches!(go(&nan, &TraceSpec::default(), &passes(), &t), Err(ToolpathError::Parameter { .. })));
    // A chamfer needs a pointed tool.
    assert!(matches!(go(&ok, &TraceSpec { chamfer: Some((0.5, 0.0)), ..Default::default() }, &passes(), &t), Err(ToolpathError::Parameter { .. })));
    for bad in [f64::NAN, f64::INFINITY] {
        assert!(go(&ok, &TraceSpec { axial_offset: bad, ..Default::default() }, &passes(), &t).is_err());
        assert!(go(&ok, &TraceSpec { chamfer: Some((bad, 0.0)), ..Default::default() }, &passes(), &tool(6.0, Some(1.0))).is_err());
        assert!(go(&ok, &TraceSpec::default(), &Passes { stepdown: bad, ..passes() }, &t).is_err());
    }
    // An axial offset that lifts the last level above the top.
    assert!(go(&ok, &TraceSpec { axial_offset: -5.0, ..Default::default() }, &passes(), &t).is_err());
    // A chamfer wider than the cone reaches.
    assert_eq!(
        go(&ok, &TraceSpec { chamfer: Some((10.0, 0.0)), ..Default::default() }, &passes(), &tool(6.0, Some(std::f64::consts::FRAC_PI_2))),
        Err(ToolpathError::ToolDoesNotFit)
    );
    // Many tiny stepdowns.
    assert_eq!(go(&ok, &TraceSpec::default(), &Passes { stepdown: 1e-9, ..passes() }, &t), Err(ToolpathError::TooManyPasses));
}
