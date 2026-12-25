//! What an earlier setup's toolpaths leave on a side a vise is placed on, by the moves alone.

use solidcraft_cam_fixture::left_on::{Spot, left, take_off};
use solidcraft_cam_model::{Coolant, Move, MoveKind, Tool, ToolKind, Toolpath};
use solidcraft_math::Vec3;

const UP: Vec3 = Vec3 { x: 0.0, y: 0.0, z: 1.0 };
const FRONT: Vec3 = Vec3 { x: 0.0, y: -1.0, z: 0.0 };

fn mill(kind: ToolKind) -> Tool {
    let mut t: Tool = serde_json::from_value(serde_json::json!({
        "id": "T1", "number": 1, "length_offset": 1, "diameter_offset": 1, "kind": "flat_end_mill", "description": "", "vendor": null,
        "product_id": null, "diameter": 10.0, "corner_radius": 0.0, "tip_angle": null, "flute_length": 22.0, "shoulder_length": 25.0,
        "body_length": 40.0, "overall_length": 75.0, "shaft_diameter": 10.0, "flutes": 3, "thread_pitch": null, "material": "carbide",
        "coolant": "flood", "holder": null, "presets": []
    }))
    .unwrap();
    t.kind = kind;
    t
}

/// The tool brought to the first place, then cutting along the rest.
fn path(points: &[(f64, f64, f64)]) -> Toolpath {
    let moves = points.iter().enumerate().map(|(i, &(x, y, z))| Move {
        kind: if i == 0 { MoveKind::Rapid } else { MoveKind::Linear },
        to: Vec3::new(x, y, z).into(),
        axis: UP.into(),
        feed: 500.0,
        role: Default::default(),
    });
    Toolpath {
        operation: "op".into(),
        tool: "T1".into(),
        spindle_rpm: 0.0,
        coolant: Coolant::Off,
        work_plane: None,
        moves: moves.collect(),
        findings: vec![],
        control_profile: None,
    }
}

/// Places on a plate's front, y = 0, x 0 to 40, z -20 to 0.
fn front() -> Vec<Spot> {
    [5.0, 20.0, 35.0].iter().flat_map(|&x| [-18.0, -10.0, -2.0].map(|z| Spot::uncut(Vec3::new(x, 0.0, z)))).collect()
}

fn leaves(mut spots: Vec<Spot>, out: Vec3, path: &Toolpath, tool: &Tool) -> Option<f64> {
    take_off(&mut spots, out, path, tool);
    left(&spots)
}

fn near(a: Option<f64>, b: f64) -> bool {
    a.is_some_and(|a| (a - b).abs() < 1e-9)
}

#[test]
fn a_mill_along_a_side_leaves_what_it_stands_off_it() {
    let tool = mill(ToolKind::FlatEndMill);
    let along = |y: f64, z: f64| path(&[(-10.0, y, z), (50.0, y, z)]);
    assert!(near(leaves(front(), FRONT, &along(-5.0, -20.0), &tool), 0.0));
    assert!(near(leaves(front(), FRONT, &along(-5.762, -20.0), &tool), 0.762));
    // Not deep enough for all of it, not far enough along, or on its way there without cutting.
    assert_eq!(leaves(front(), FRONT, &along(-5.0, -15.0), &tool), None);
    assert_eq!(leaves(front(), FRONT, &path(&[(-10.0, -5.0, -20.0), (30.0, -5.0, -20.0)]), &tool), None);
    assert_eq!(leaves(front(), FRONT, &path(&[(50.0, -5.0, -20.0)]), &tool), None);
    // Two passes, the second closer: the last word is the closest.
    let mut spots = front();
    take_off(&mut spots, FRONT, &along(-5.762, -20.0), &tool);
    take_off(&mut spots, FRONT, &along(-5.0, -20.0), &tool);
    assert!(near(left(&spots), 0.0));
    // One corner still left thicker is what the jaw meets.
    let mut spots = front();
    take_off(&mut spots, FRONT, &along(-5.762, -20.0), &tool);
    take_off(&mut spots, FRONT, &path(&[(-10.0, -5.0, -20.0), (30.0, -5.0, -20.0)]), &tool);
    assert!(near(left(&spots), 0.762));
    // A pass along the part's back, 30 behind.
    assert_eq!(leaves(front(), FRONT, &along(35.0, -20.0), &tool), None);
    // A drill's flank leaves no flat.
    assert_eq!(leaves(front(), FRONT, &along(-5.0, -20.0), &mill(ToolKind::Drill)), None);
}

#[test]
fn a_mill_over_a_top_leaves_what_its_end_stands_above_it() {
    let tool = mill(ToolKind::FlatEndMill);
    let top = || [2.0, 6.0].iter().flat_map(|&y| [5.0, 20.0, 35.0].map(|x| Spot::uncut(Vec3::new(x, y, 0.0)))).collect::<Vec<_>>();
    let over = |z: f64| path(&[(-10.0, 4.0, z), (50.0, 4.0, z)]);
    assert!(near(leaves(top(), UP, &over(0.0), &tool), 0.0));
    assert!(near(leaves(top(), UP, &over(0.5), &tool), 0.5));
    // Beside it, nothing.
    assert_eq!(leaves(top(), UP, &path(&[(-10.0, 9.0, 0.0), (50.0, 9.0, 0.0)]), &tool), None);
}

#[test]
fn a_round_over_a_side_is_followed_the_way_it_turns() {
    // A half turn of radius 20 whose furthest point is beside the spot, one way round only.
    let spot = || vec![Spot::uncut(Vec3::new(0.0, 25.0, -5.0))];
    let turn = |ccw: bool| {
        let mut p = path(&[(20.0, 0.0, -10.0), (-20.0, 0.0, -10.0)]);
        p.moves[1].kind = MoveKind::Arc { center: Vec3::new(0.0, 0.0, -10.0).into(), normal: UP.into(), ccw };
        p
    };
    let tool = mill(ToolKind::FlatEndMill);
    // The side faces the middle of the turn: the tool's flank just reaches it.
    let by = leaves(spot(), FRONT, &turn(true), &tool);
    assert!(by.is_some_and(|by| by < 0.05), "{by:?}");
    let other = leaves(spot(), FRONT, &turn(false), &tool);
    assert!(other.is_none_or(|by| by > 20.0), "{other:?}");
}

/// The setup form asks this of every toolpath of the last setup: a long one of arcs far from the
/// side is passed over without following them.
#[test]
fn arcs_nowhere_near_the_side_are_not_followed() {
    let mut p = path(&[(0.0, 200.0, -10.0)]);
    for i in 0..200_000 {
        let x = if i % 2 == 0 { 10.0 } else { 0.0 };
        p.moves.push(Move {
            kind: MoveKind::Arc { center: Vec3::new(5.0, 200.0, -10.0).into(), normal: UP.into(), ccw: true },
            to: Vec3::new(x, 200.0, -10.0).into(),
            axis: UP.into(),
            feed: 500.0,
            role: Default::default(),
        });
    }
    // The side faces them from 200 away.
    let started = std::time::Instant::now();
    let back = Vec3::new(0.0, 1.0, 0.0);
    assert_eq!(leaves(front(), back, &p, &mill(ToolKind::FlatEndMill)), None);
    println!("{} ms", started.elapsed().as_millis());
}
