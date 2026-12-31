//! 2.5D rest machining on hand-made stock: every expected value follows from the shapes.

use solidcraft_cam_model::{Coolant, Finding, FindingKind, Move, MoveKind, MoveRole, Passes, Side};
use solidcraft_cam_toolpath::adaptive::FrontStyle;
use solidcraft_cam_toolpath::contour::{Laps, contour_passes_around};
use solidcraft_cam_toolpath::offset::offset_regions;
use solidcraft_cam_toolpath::open_chain::{OpenChain, RunOut, open_chain_passes};
use solidcraft_cam_toolpath::remaining::{Nothing, Remaining};
use solidcraft_cam_toolpath::rest::{adaptive_rest, pocket_rest};
use solidcraft_cam_toolpath::{Cutter, Feeds, Loop2, Region2, Seg2, Stop, Vec2};
use solidcraft_kernel::backend::Solidcore;
use solidcraft_kernel_api::BoolOp;
use solidcraft_kernel_api::regions::{RegionPlace, Regions};
use solidcraft_math::prelude::*;

const K: Solidcore = Solidcore;
const FEEDS: Feeds = Feeds {
    spindle_rpm: 8000.0,
    cutting: 1000.0,
    plunge: 300.0,
    ramp: 500.0,
    coolant: Coolant::Flood,
    feed_plane: None,
    light_cuts: 1.5,
    both_ways: false,
    link: None,
};
const R: f64 = 5.0;

fn v(x: f64, y: f64) -> Vec2 {
    Vec2::new(x, y)
}

fn rect(x0: f64, y0: f64, x1: f64, y1: f64) -> Region2 {
    let (a, b, c, d) = (v(x0, y0), v(x1, y0), v(x1, y1), v(x0, y1));
    Region2 {
        outer: Loop2 { segs: vec![Seg2::Line { a, b }, Seg2::Line { a: b, b: c }, Seg2::Line { a: c, b: d }, Seg2::Line { a: d, b: a }] },
        holes: vec![],
    }
}

fn passes() -> Passes {
    Passes {
        top: 0.0,
        bottom: -6.0,
        stepdown: 3.0,
        stepover: 4.0,
        radial_stock_to_leave: 0.0,
        axial_stock_to_leave: 0.0,
        clearance_height: 15.0,
        retract_height: 5.0,
        ramp_angle: Some(3f64.to_radians()),
        lead_radius: 0.0,
        helix_diameter: None,
        feed_height: None,
        height_refs: None,
        leads: None,
        overlap: 0.0,
    }
}

/// Material in plan view between two heights.
struct Block {
    shape: Vec<Region2>,
    low: f64,
    high: f64,
}

impl Remaining for Block {
    fn section(&self, low: f64, high: f64, _tol: f64) -> Result<Vec<Region2>, String> {
        Ok(if high >= self.low && low <= self.high { self.shape.clone() } else { Vec::new() })
    }
    fn top(&self) -> Option<f64> {
        Some(self.high)
    }
}

/// Points every 0.25 mm along the level cutting moves at `z`.
fn cut_points_at(moves: &[Move], z: f64) -> Vec<Vec2> {
    let mut at = [f64::NAN; 3];
    let mut out = Vec::new();
    for m in moves {
        let on = (at[2] - z).abs() < 1e-9 && (m.to[2] - z).abs() < 1e-9;
        match &m.kind {
            MoveKind::Linear if on => {
                let (a, b) = (v(at[0], at[1]), v(m.to[0], m.to[1]));
                let n = (a.dist(b) / 0.25).ceil().max(1.0) as usize;
                out.extend((0..=n).map(|i| a.lerp(b, i as f64 / n as f64)));
            }
            MoveKind::Arc { center, ccw, .. } if on => {
                let c = v(center[0], center[1]);
                let r = v(at[0], at[1]).dist(c);
                let a0 = (at[1] - center[1]).atan2(at[0] - center[0]);
                let a1 = (m.to[1] - center[1]).atan2(m.to[0] - center[0]);
                let mut sweep = if *ccw { a1 - a0 } else { a0 - a1 };
                sweep = sweep.rem_euclid(std::f64::consts::TAU);
                if sweep < 1e-9 {
                    sweep = std::f64::consts::TAU;
                }
                let signed = if *ccw { sweep } else { -sweep };
                let n = (r * sweep / 0.25).ceil().max(1.0) as usize;
                out.extend((0..=n).map(|i| c + Vec2::from_angle(a0 + signed * i as f64 / n as f64) * r));
            }
            _ => {}
        }
        if !matches!(m.kind, MoveKind::Section { .. }) {
            at = m.to;
        }
    }
    out
}

fn inside(regions: &[Region2], q: Vec2) -> bool {
    regions.iter().any(|r| K.region_place(r, q).unwrap() != RegionPlace::Outside)
}

#[test]
fn rest_clears_only_near_the_material_left_and_all_of_it() {
    // A 60 x 40 pocket whose left half an earlier operation cleared: the material left is the
    // right half, x 30..60, full depth. Rest with r 5 cuts only with the tool centre within 5 of
    // it (x >= 25) and inside the tool-centre region (5..55 x 5..35), and reaches every point of
    // the right half the tool can reach (the floor grown back from its tool-centre region).
    let floor = [rect(0.0, 0.0, 60.0, 40.0)];
    let left = Block { shape: vec![rect(30.0, 0.0, 60.0, 40.0)], low: -6.0, high: 0.0 };
    let (moves, findings) = adaptive_rest(
        &K,
        &floor,
        Cutter { radius: R, centre_cutting: None, corner: 0.0 },
        &passes(),
        1.0,
        &FEEDS,
        FrontStyle::Sharp,
        &left,
        Stop::NEVER,
    )
    .unwrap();
    assert!(findings.iter().all(|f| !matches!(f.kind, solidcraft_cam_model::FindingKind::NoEntry { .. })), "{findings:?}");
    let centres = offset_regions(&K, &floor, -(R - 1e-6)).unwrap();
    let reach = offset_regions(&K, &offset_regions(&K, &floor, -R).unwrap(), R).unwrap();
    for z in [-3.0, -6.0] {
        let pts = cut_points_at(&moves, z);
        assert!(pts.len() > 50, "z {z}");
        for q in &pts {
            assert!(q.x >= 25.0 - 0.02, "z {z}: {q:?} is not within the tool radius of the material");
            assert!(inside(&centres, *q), "z {z}: gouge at {q:?}");
        }
        for i in 0..=60 {
            for j in 0..=80 {
                let q = v(30.0 + i as f64 * 0.5, j as f64 * 0.5);
                if K.region_place(&reach[0], q).unwrap() == RegionPlace::Inside {
                    assert!(pts.iter().any(|c| c.dist(q) <= R + 0.13), "z {z}: {q:?} left uncut");
                }
            }
        }
    }
}

#[test]
fn rest_with_nothing_left_makes_no_moves() {
    let floor = [rect(0.0, 0.0, 60.0, 40.0)];
    let (moves, findings) = adaptive_rest(
        &K,
        &floor,
        Cutter { radius: R, centre_cutting: None, corner: 0.0 },
        &passes(),
        1.0,
        &FEEDS,
        FrontStyle::Sharp,
        &Nothing,
        Stop::NEVER,
    )
    .unwrap();
    assert!(moves.is_empty() && findings.is_empty());
}

#[test]
fn a_ledge_left_between_two_levels_is_cleared_at_the_lower_one() {
    // Material only between -4.5 and -3.5: the band of the level at -3 (from -3 up to 0) holds
    // none, the band of the level at -6 (from -6 up to -3) holds it all.
    let floor = [rect(0.0, 0.0, 60.0, 40.0)];
    let ledge = Block { shape: vec![rect(30.0, 0.0, 60.0, 40.0)], low: -4.5, high: -3.5 };
    let (moves, _) = adaptive_rest(
        &K,
        &floor,
        Cutter { radius: R, centre_cutting: None, corner: 0.0 },
        &passes(),
        1.0,
        &FEEDS,
        FrontStyle::Sharp,
        &ledge,
        Stop::NEVER,
    )
    .unwrap();
    assert!(cut_points_at(&moves, -3.0).is_empty());
    assert!(cut_points_at(&moves, -6.0).len() > 50);
}

#[test]
fn corners_left_by_a_bigger_tool_are_cut_near_the_corners_only() {
    // A 40 square cleared by a r 5 tool leaves its four corners: the square minus the square
    // opened by 5. A r 2 rest cuts only with its centre within 2 of those corners, and never
    // errs when a corner has no room for its helix (that is a finding).
    let floor = [rect(0.0, 0.0, 40.0, 40.0)];
    let opened = offset_regions(&K, &offset_regions(&K, &floor, -5.0).unwrap(), 5.0).unwrap();
    let corners = K.region_boolean(&floor, &opened, BoolOp::Cut, 1e-6).unwrap();
    assert_eq!(corners.len(), 4);
    let left = Block { shape: corners.clone(), low: -6.0, high: 0.0 };
    let r = 2.0;
    let (moves, _) = adaptive_rest(
        &K,
        &floor,
        Cutter { radius: r, centre_cutting: None, corner: 0.0 },
        &passes(),
        0.5,
        &FEEDS,
        FrontStyle::Sharp,
        &left,
        Stop::NEVER,
    )
    .unwrap();
    let near = offset_regions(&K, &corners, r + 0.02).unwrap();
    let centres = offset_regions(&K, &floor, -(r - 1e-6)).unwrap();
    for z in [-3.0, -6.0] {
        let pts = cut_points_at(&moves, z);
        for q in &pts {
            assert!(inside(&near, *q), "z {z}: {q:?} is not near a corner");
            assert!(inside(&centres, *q), "z {z}: gouge at {q:?}");
        }
        for (cx, cy) in [(0.0, 0.0), (40.0, 0.0), (40.0, 40.0), (0.0, 40.0)] {
            assert!(pts.iter().any(|q| q.dist(v(cx, cy)) < 5.0), "z {z}: corner ({cx}, {cy}) not cut");
        }
    }
}

#[test]
fn pocket_rest_clears_only_near_the_material_left_and_all_of_it() {
    // The adaptive case above, by pocket rings (stepover 4 within the r 5: the rings cover).
    let floor = [rect(0.0, 0.0, 60.0, 40.0)];
    let left = Block { shape: vec![rect(30.0, 0.0, 60.0, 40.0)], low: -6.0, high: 0.0 };
    let (moves, findings) =
        pocket_rest(&K, &floor, Cutter { radius: R, centre_cutting: None, corner: 0.0 }, &passes(), &FEEDS, &left, Stop::NEVER).unwrap();
    assert!(findings.is_empty(), "{findings:?}");
    let centres = offset_regions(&K, &floor, -(R - 1e-6)).unwrap();
    let reach = offset_regions(&K, &offset_regions(&K, &floor, -R).unwrap(), R).unwrap();
    for z in [-3.0, -6.0] {
        let pts = cut_points_at(&moves, z);
        assert!(pts.len() > 50, "z {z}");
        for q in &pts {
            assert!(q.x >= 25.0 - 0.02, "z {z}: {q:?} is not within the tool radius of the material");
            assert!(inside(&centres, *q), "z {z}: gouge at {q:?}");
        }
        for i in 0..=60 {
            for j in 0..=80 {
                let q = v(30.0 + i as f64 * 0.5, j as f64 * 0.5);
                if K.region_place(&reach[0], q).unwrap() == RegionPlace::Inside {
                    assert!(pts.iter().any(|c| c.dist(q) <= R + 0.13), "z {z}: {q:?} left uncut");
                }
            }
        }
    }
    // Every descent is a ramp from the level above, never a rapid below the retract height.
    let mut at = [f64::NAN; 3];
    for m in &moves {
        if matches!(m.kind, MoveKind::Rapid) {
            assert!(m.to[2] >= passes().retract_height - 1e-9, "rapid to {:?}", m.to);
        }
        if !matches!(m.kind, MoveKind::Section { .. }) {
            at = m.to;
        }
    }
    assert!(at[2].is_finite());
}

#[test]
fn pocket_rest_with_nothing_left_makes_no_moves_and_a_ledge_is_cut_at_the_lower_level() {
    let floor = [rect(0.0, 0.0, 60.0, 40.0)];
    let (moves, findings) =
        pocket_rest(&K, &floor, Cutter { radius: R, centre_cutting: None, corner: 0.0 }, &passes(), &FEEDS, &Nothing, Stop::NEVER).unwrap();
    assert!(moves.is_empty() && findings.is_empty());
    let ledge = Block { shape: vec![rect(30.0, 0.0, 60.0, 40.0)], low: -4.5, high: -3.5 };
    let (moves, _) =
        pocket_rest(&K, &floor, Cutter { radius: R, centre_cutting: None, corner: 0.0 }, &passes(), &FEEDS, &ledge, Stop::NEVER).unwrap();
    assert!(cut_points_at(&moves, -3.0).is_empty());
    assert!(cut_points_at(&moves, -6.0).len() > 50);
}

#[test]
fn pocket_rest_cuts_every_corner_a_bigger_tool_left_and_nothing_else() {
    // The corners of a 40 square after a r 5 tool, by a r 2 pocket rest (stepover 1.5): each
    // corner gets cut (rings ramp in, so no helix room is needed), only near the corners, and
    // every corner point the r 2 tool can reach is reached.
    let floor = [rect(0.0, 0.0, 40.0, 40.0)];
    let opened = offset_regions(&K, &offset_regions(&K, &floor, -5.0).unwrap(), 5.0).unwrap();
    let corners = K.region_boolean(&floor, &opened, BoolOp::Cut, 1e-6).unwrap();
    let left = Block { shape: corners.clone(), low: -6.0, high: 0.0 };
    let r = 2.0;
    let mut p = passes();
    p.stepover = 1.5;
    let (moves, findings) = pocket_rest(&K, &floor, Cutter { radius: r, centre_cutting: None, corner: 0.0 }, &p, &FEEDS, &left, Stop::NEVER).unwrap();
    assert!(findings.is_empty(), "{findings:?}");
    let near = offset_regions(&K, &corners, r + 0.02).unwrap();
    let centres = offset_regions(&K, &floor, -(r - 1e-6)).unwrap();
    let reach = offset_regions(&K, &offset_regions(&K, &floor, -r).unwrap(), r).unwrap();
    for z in [-3.0, -6.0] {
        let pts = cut_points_at(&moves, z);
        for q in &pts {
            assert!(inside(&near, *q), "z {z}: {q:?} is not near a corner");
            assert!(inside(&centres, *q), "z {z}: gouge at {q:?}");
        }
        for (cx, cy) in [(0.0, 0.0), (40.0, 0.0), (40.0, 40.0), (0.0, 40.0)] {
            assert!(pts.iter().any(|q| q.dist(v(cx, cy)) < 5.0), "z {z}: corner ({cx}, {cy}) not cut");
        }
        for i in 0..=80 {
            for j in 0..=80 {
                let q = v(i as f64 * 0.5, j as f64 * 0.5);
                if inside(&corners, q) && K.region_place(&reach[0], q).unwrap() == RegionPlace::Inside {
                    assert!(pts.iter().any(|c| c.dist(q) <= r + 0.13), "z {z}: {q:?} left uncut");
                }
            }
        }
    }
}

fn ring(x0: f64, y0: f64, x1: f64, y1: f64, holes: &[[f64; 4]]) -> Region2 {
    let mut r = rect(x0, y0, x1, y1);
    r.holes = holes.iter().map(|h| rect(h[0], h[1], h[2], h[3]).outer.reversed()).collect();
    r
}

fn disc(x: f64, y: f64, r: f64) -> Region2 {
    let half = |start: f64| Seg2::Arc { center: v(x, y), radius: r, start, sweep: std::f64::consts::PI };
    Region2 { outer: Loop2 { segs: vec![half(0.0), half(std::f64::consts::PI)] }, holes: vec![] }
}

/// What two sets of regions share is read off without the kernel only where their boundaries
/// stay apart, and is then the kernel's answer: the same area, and the same places inside.
#[test]
fn regions_whose_boundaries_stay_apart_share_what_the_kernel_says_they_share() {
    use solidcraft_cam_toolpath::remaining::{meet, meet_apart};
    let area = |rs: &[Region2]| rs.iter().map(|r| r.area()).sum::<f64>();
    let frame = ring(0.0, 0.0, 100.0, 80.0, &[[40.0, 30.0, 60.0, 50.0]]);
    let cases: Vec<(&str, Vec<Region2>, Vec<Region2>, Option<f64>)> = vec![
        ("side by side", vec![rect(0.0, 0.0, 10.0, 10.0)], vec![rect(20.0, 0.0, 30.0, 10.0), disc(50.0, 50.0, 5.0)], Some(0.0)),
        (
            "one inside the other",
            vec![rect(0.0, 0.0, 100.0, 80.0)],
            vec![rect(10.0, 10.0, 20.0, 20.0), disc(50.0, 50.0, 5.0)],
            Some(100.0 + std::f64::consts::PI * 25.0),
        ),
        ("the other way round", vec![disc(50.0, 50.0, 5.0)], vec![rect(0.0, 0.0, 100.0, 80.0)], Some(std::f64::consts::PI * 25.0)),
        ("inside a hole", vec![frame.clone()], vec![rect(45.0, 35.0, 55.0, 45.0)], Some(0.0)),
        ("beside a hole", vec![frame.clone()], vec![rect(5.0, 5.0, 30.0, 70.0)], Some(25.0 * 65.0)),
        ("around a hole", vec![frame.clone()], vec![rect(30.0, 20.0, 70.0, 60.0)], Some(40.0 * 40.0 - 20.0 * 20.0)),
        ("a hole in a hole's place", vec![frame.clone()], vec![ring(30.0, 20.0, 70.0, 60.0, &[[45.0, 35.0, 55.0, 45.0]])], None),
        (
            "a hole around a hole",
            vec![frame.clone()],
            vec![ring(20.0, 10.0, 80.0, 70.0, &[[35.0, 25.0, 65.0, 55.0]])],
            Some(60.0 * 60.0 - 30.0 * 30.0),
        ),
        ("crossing", vec![rect(0.0, 0.0, 10.0, 10.0)], vec![rect(5.0, 5.0, 30.0, 30.0)], None),
        ("touching", vec![rect(0.0, 0.0, 10.0, 10.0)], vec![rect(10.0, 0.0, 30.0, 10.0)], None),
        ("a hair apart", vec![rect(0.0, 0.0, 10.0, 10.0)], vec![rect(10.005, 0.0, 30.0, 10.0)], None),
        ("a circle a hair inside a square", vec![rect(0.0, 0.0, 10.0, 10.0)], vec![disc(5.0, 5.0, 4.995)], None),
        ("nothing", vec![], vec![rect(0.0, 0.0, 10.0, 10.0)], Some(0.0)),
    ];
    for (name, a, b, expect) in cases {
        for (a, b) in [(&a, &b), (&b, &a)] {
            let quick = meet_apart(a, b);
            assert_eq!(quick.is_some(), expect.is_some(), "{name}");
            let kernel = if a.is_empty() || b.is_empty() { Vec::new() } else { K.region_boolean(a, b, BoolOp::Intersect, 1e-6).unwrap() };
            let both = meet(&K, a, b).unwrap();
            assert!((area(&both) - area(&kernel)).abs() < 1e-6, "{name}: {} against the kernel's {}", area(&both), area(&kernel));
            let Some(quick) = quick else { continue };
            assert!((area(&quick) - expect.unwrap()).abs() < 1e-6, "{name}: {}", area(&quick));
            assert!((area(&quick) - area(&kernel)).abs() < 1e-6, "{name}: {} against the kernel's {}", area(&quick), area(&kernel));
            for i in 0..40 {
                for j in 0..32 {
                    let q = v(1.3 + 2.5 * i as f64, 1.3 + 2.5 * j as f64);
                    assert_eq!(inside(&quick, q), inside(&kernel, q), "{name} at {q:?}");
                }
            }
        }
    }
}

/// A part's end: a rectangle with one side bulging out in an arc, `x` 0 to 76.2 + the bulge.
fn arc_end() -> Region2 {
    let (a, b, c, d) = (v(0.0, 0.0), v(76.2, 0.0), v(76.2, 50.8), v(0.0, 50.8));
    let end = Seg2::Arc { center: v(76.2, 25.4), radius: 25.4, start: -std::f64::consts::FRAC_PI_2, sweep: std::f64::consts::PI };
    Region2 { outer: Loop2 { segs: vec![Seg2::Line { a, b }, end, Seg2::Line { a: c, b: d }, Seg2::Line { a: d, b: a }] }, holes: vec![] }
}

/// The arc end's contour, `stepovers` passes 0.025 in apart, 0.010 in left, in the box stock that
/// just holds the part.
fn arc_end_contour(remaining: Option<&dyn Remaining>, stepovers: u32, finish_passes: u32) -> (Vec<Move>, Vec<String>) {
    let p = Passes { stepdown: 6.0, stepover: 0.635, radial_stock_to_leave: 0.254, ramp_angle: None, lead_radius: 1.0, ..passes() };
    let (moves, found) = contour_passes_around(
        &K,
        &[arc_end()],
        Cutter { radius: 6.35, centre_cutting: Some(true), corner: 0.0 },
        solidcraft_cam_model::Side::Outside,
        &p,
        stepovers,
        finish_passes,
        0.1,
        None,
        None,
        None,
        None,
        None,
        remaining,
        false,
        &FEEDS,
        Stop::NEVER,
    )
    .unwrap();
    (moves, texts(&found))
}

fn texts(found: &[Finding]) -> Vec<String> {
    let text = |f: &Finding| match &f.kind {
        FindingKind::Note { text, .. } => text.clone(),
        other => format!("{other:?}"),
    };
    found.iter().map(text).collect()
}

/// The arc end's two sides and its end as one open run, cut as [`arc_end_contour`] cuts it whole.
fn arc_end_open(remaining: Option<&dyn Remaining>, stepovers: u32, finish_passes: u32, full_passes: bool) -> (Vec<Move>, Vec<Finding>) {
    let p = Passes { stepdown: 6.0, stepover: 0.635, radial_stock_to_leave: 0.254, ramp_angle: None, lead_radius: 1.0, ..passes() };
    let area = arc_end();
    let oc = OpenChain { chain: area.outer.segs[..3].to_vec(), area, outside_area: true, on: false };
    let run = RunOut { stock: Some(([0.0, 0.0], [101.6, 50.8])), part: &[], whole_part: true, floor: p.bottom };
    let cutter = Cutter { radius: 6.35, centre_cutting: Some(true), corner: 0.0 };
    open_chain_passes(&K, &[oc], cutter, &p, stepovers, finish_passes, 0.1, None, &run, None, remaining, full_passes, None, &FEEDS, Stop::NEVER)
        .unwrap()
}

/// The stock the arc end is cut from: nothing past its sides, square corners round its arc.
fn arc_end_stock() -> Block {
    Block { shape: vec![rect(0.0, 0.0, 101.6, 50.8)], low: -6.0, high: 0.0 }
}

/// Feed length along the level at `z`.
fn feed_at(moves: &[Move], z: f64) -> f64 {
    let mut at = [f64::NAN; 3];
    let mut sum = 0.0;
    for m in moves {
        if (at[2] - z).abs() < 1e-9 && (m.to[2] - z).abs() < 1e-9 {
            let (a, b) = (v(at[0], at[1]), v(m.to[0], m.to[1]));
            sum += match &m.kind {
                MoveKind::Linear => a.dist(b),
                MoveKind::Arc { center, ccw, .. } => {
                    let c = v(center[0], center[1]);
                    let turn = (b - c).angle() - (a - c).angle();
                    let turn = if *ccw { turn } else { -turn };
                    turn.rem_euclid(std::f64::consts::TAU) * a.dist(c)
                }
                _ => 0.0,
            };
        }
        if !m.kind.is_marker() {
            at = m.to;
        }
    }
    sum
}

#[test]
fn a_contour_stepping_in_cuts_only_the_corners_the_stock_has_and_leaves_what_full_laps_leave() {
    let stock = arc_end_stock();
    let (full, _) = arc_end_contour(None, 16, 0);
    let (trimmed, notes) = arc_end_contour(Some(&stock), 16, 0);
    assert!(notes.is_empty(), "every pass cuts some of the corners: {notes:?}");
    trimmed_as_full(&full, &trimmed, &arc_end_contour(None, 1, 0).0);
    // The same of the open run: its sides and its end, off both ends of the stock.
    let (full, _) = arc_end_open(None, 16, 0, false);
    let (trimmed, notes) = arc_end_open(Some(&stock), 16, 0, false);
    assert!(notes.is_empty(), "{notes:?}");
    trimmed_as_full(&full, &trimmed, &arc_end_open(None, 1, 0, false).0);
    assert_eq!(arc_end_open(Some(&stock), 16, 0, true).0, full, "asked for full passes");
}

/// `trimmed`, 16 passes round the arc end cut only where the stock is, is far shorter than `full`,
/// leaves nothing `full` clears and comes down off the stock; `one` is the wall pass alone.
fn trimmed_as_full(full: &[Move], trimmed: &[Move], one: &[Move]) {
    let (long, short) = (feed_at(full, -6.0), feed_at(trimmed, -6.0));
    // One whole lap is left: the last, which makes the wall.
    let lap = feed_at(one, -6.0);
    assert!(long > 15.0 * lap, "{long} {lap}");
    assert!(short < 0.45 * long, "{short} of {long}");
    // Every point of the stock the full laps clear, the trimmed passes clear: 0.4 mm grid.
    let clears = |cuts: &[Vec2], p: Vec2| cuts.iter().any(|c| c.dist(p) <= 6.35 + 0.01);
    let (whole, kept) = (cut_points_at(full, -6.0), cut_points_at(trimmed, -6.0));
    let (mut cleared, mut missed) = (0, 0);
    for i in 0..=254 {
        for j in 0..=127 {
            let p = v(0.4 * f64::from(i), 0.4 * f64::from(j));
            if clears(&whole, p) {
                cleared += 1;
                missed += usize::from(!clears(&kept, p));
            }
        }
    }
    assert!(cleared > 500, "{cleared}");
    assert_eq!(missed, 0, "of {cleared}");
    // Every descent that is not the wall lap's comes down clear of the stock.
    let inside = |p: Vec2| (0.0..=101.6).contains(&p.x) && (0.0..=50.8).contains(&p.y);
    let mut at = [f64::NAN; 3];
    let mut down: Vec<Vec2> = Vec::new();
    for m in trimmed.iter().filter(|m| !m.kind.is_marker()) {
        if m.to[2] < -5.9 && at[2] > -5.9 {
            down.push(v(m.to[0], m.to[1]));
        }
        at = m.to;
    }
    down.pop();
    assert!(!down.is_empty());
    for p in &down {
        let near = v(p.x.clamp(0.0, 101.6), p.y.clamp(0.0, 50.8));
        assert!(!inside(*p) && near.dist(*p) >= 6.35, "down at {p:?}");
    }
}

/// Too few passes for the stock: the first takes the square corners in one bite, and it is said with
/// its width, whether the contour is picked whole or as an open run.
#[test]
fn a_contour_pass_that_bites_far_more_than_its_stepover_is_said() {
    let stock = arc_end_stock();
    let heavy = |found: &[Finding]| -> Vec<([f64; 3], Vec<f64>)> {
        let of = |f: &Finding| match &f.kind {
            FindingKind::Note { text, lengths } if text.starts_with("A roughing pass cuts up to") => Some((f.at, lengths.clone())),
            _ => None,
        };
        found.iter().filter_map(of).collect()
    };
    // The corners stand 25.4 √2 from the arc's centre, and the outer one of 5 passes cuts to
    // 25.4 + 0.254 + 4 x 0.635 from it: 7.73 is left for it there.
    let width = 25.4 * std::f64::consts::SQRT_2 - 28.194;
    let (_, open) = arc_end_open(Some(&stock), 5, 0, false);
    let (_, full) = arc_end_open(Some(&stock), 5, 0, true);
    for found in [&open, &full] {
        let said = heavy(found);
        assert!(said.len() == 1 && found.len() == 1, "{found:?}");
        let (at, lengths) = &said[0];
        assert!((lengths[0] - width).abs() < 0.05 && lengths[1] == 0.635, "{lengths:?} for {width}");
        // Heavy past twice the stepover: from 30.4 to 59.6 degrees round each corner, both of them.
        assert!((lengths[2] - 35.2).abs() < 3.2, "{lengths:?}");
        assert!(at[0] > 85.0, "at a corner: {at:?}");
        // Passes 0 to 16 meet the corner (below): 17 of them.
        assert!(texts(found)[0].ends_with("17 roughing passes would keep it to its stepover"), "{found:?}");
    }
    let (_, closed) = arc_end_contour(Some(&stock), 5, 0);
    assert!(closed.len() == 1 && closed[0].starts_with("A roughing pass cuts up to"), "{closed:?}");
    // Passes enough, and stock nobody can say anything of: nothing said.
    assert!(heavy(&arc_end_open(Some(&stock), 16, 0, false).1).is_empty());
    assert!(heavy(&arc_end_open(None, 5, 0, false).1).is_empty());
}

/// More passes than the open run's stock needs: the ones that meet none are left out.
#[test]
fn an_open_contours_passes_past_the_stock_are_left_out() {
    let nothing = "Nothing to cut here: the setup's stock, less what the toolpaths before cut, doesn't reach this toolpath";
    // Pass k (0 at the wall) cuts to 25.654 + 0.635 k from the arc's centre, and the corner stands
    // 35.92 from it: passes 0 to 16 meet it, 17 to 29 don't.
    // Past the stock is no news.
    let (short, found) = arc_end_open(Some(&arc_end_stock()), 30, 0, false);
    assert!(texts(&found).is_empty(), "{:?}", texts(&found));
    assert_eq!(short, arc_end_open(Some(&arc_end_stock()), 17, 0, false).0);
    // No stock left: the wall pass alone, or the finishing ones.
    let lap = feed_at(&arc_end_open(None, 1, 0, false).0, -6.0);
    let (gone, found) = arc_end_open(Some(&Nothing), 9, 0, false);
    assert_eq!(texts(&found), [nothing]);
    assert!((feed_at(&gone, -6.0) - lap).abs() < 1e-6);
    let (finish, found) = arc_end_open(Some(&Nothing), 9, 2, false);
    assert_eq!(texts(&found), [nothing]);
    assert!((feed_at(&finish, -6.0) / lap - 2.0).abs() < 0.05);
}

#[test]
fn a_contour_pass_with_no_stock_is_left_out_and_the_wall_and_finishing_passes_are_whole() {
    let (one, _) = arc_end_contour(None, 1, 0);
    let (gone, said) = arc_end_contour(Some(&Nothing), 16, 0);
    let nothing = "Nothing to cut here: the setup's stock, less what the toolpaths before cut, doesn't reach this toolpath";
    assert_eq!(said, [nothing], "the wall pass stays");
    assert!((feed_at(&gone, -6.0) - feed_at(&one, -6.0)).abs() < 1e-6, "only the last pass");
    // With finishing passes every roughing pass goes, and the finishing ones are as they were.
    let (finish, said) = arc_end_contour(Some(&Nothing), 16, 2);
    assert_eq!(said, [nothing]);
    let lap = feed_at(&one, -6.0);
    let got = feed_at(&finish, -6.0);
    assert!(got > 1.9 * lap && got < 2.1 * lap, "{got} {lap}");
    // Stock all round changes nothing.
    let all = Block { shape: vec![rect(-100.0, -100.0, 200.0, 200.0)], low: -6.0, high: 0.0 };
    let (cut, said) = arc_end_contour(Some(&all), 16, 1);
    assert_eq!(cut, arc_end_contour(None, 16, 1).0);
    assert!(said.len() == 1 && said[0].starts_with("A roughing pass cuts up to"), "a slot, the first one: {said:?}");
    // Stock 5 mm past the part all round. Its square corner stands 30.4 √2 = 42.99 from the arc's
    // centre, and pass k (0 at the wall) runs 25.4 + 6.35 + 0.254 + 0.635 k from it: it touches the
    // corner while that is under 42.99 + 6.35, so passes 0 to 27 do and 12 of 40 don't.
    let near = Block { shape: vec![rect(-5.0, -5.0, 106.6, 55.8)], low: -6.0, high: 0.0 };
    let (short, said) = arc_end_contour(Some(&near), 40, 0);
    assert!(said.is_empty(), "{said:?}");
    assert_eq!(short, arc_end_contour(Some(&near), 28, 0).0);
    // One roughing pass is never trimmed.
    assert_eq!(arc_end_contour(Some(&Nothing), 1, 0).0, one);
}

/// A round pocket finished from the inside out: the first pass goes round a spot the tool never
/// covers, narrower than the tool. It is said where stock stands on it, and not where the tool goes
/// over the middle, where nothing is left there, or round a middle wider than the tool.
#[test]
fn a_spot_left_standing_in_the_middle_of_a_round_pocket_is_said() {
    let passes = |stepover: f64| Passes { top: 0.13, bottom: 0.0, stepdown: 5.0, stepover, ramp_angle: None, lead_radius: 0.0, ..passes() };
    let note = |wide: f64, stepover: f64, stock: &dyn Remaining| {
        let cutter = Cutter { radius: 9.0, centre_cutting: Some(true), corner: 0.0 };
        let (_, found) = contour_passes_around(
            &K,
            &[disc(0.0, 0.0, wide)],
            cutter,
            solidcraft_cam_model::Side::Inside,
            &passes(stepover),
            2,
            0,
            0.0,
            None,
            None,
            None,
            None,
            None,
            Some(stock),
            false,
            &FEEDS,
            Stop::NEVER,
        )
        .unwrap();
        texts(&found).into_iter().find(|t| t.contains("standing in the middle"))
    };
    let film = |r: f64| Block { shape: vec![disc(0.0, 0.0, r)], low: 0.0, high: 0.13 };
    // Passes with the tool's middle at 18 and 12 out: 3 out from the center is never cut.
    assert!(note(27.0, 6.0, &film(27.0)).is_some());
    assert_eq!(note(27.0, 9.5, &film(27.0)), None, "the tool goes over the middle");
    assert_eq!(note(27.0, 6.0, &Nothing), None, "nothing stands there");
    assert_eq!(note(45.0, 6.0, &film(45.0)), None, "a middle wider than the tool");
}

/// Two squares contoured by one operation, 16 passes at each of two depths. A pass is left out only
/// when it cuts nothing round either square, and is counted once at each depth, not once a square.
#[test]
fn a_contour_pass_that_cuts_round_one_of_two_parts_is_not_counted_as_left_out() {
    let said = |stock: Vec<Region2>| {
        let p = Passes { stepdown: 3.0, stepover: 0.635, radial_stock_to_leave: 0.254, ramp_angle: None, lead_radius: 1.0, ..passes() };
        let stock = Block { shape: stock, low: -6.0, high: 0.0 };
        let (_, found) = contour_passes_around(
            &K,
            &[rect(0.0, 0.0, 20.0, 20.0), rect(100.0, 0.0, 120.0, 20.0)],
            Cutter { radius: 6.35, centre_cutting: Some(true), corner: 0.0 },
            solidcraft_cam_model::Side::Outside,
            &p,
            16,
            0,
            0.1,
            None,
            None,
            None,
            None,
            None,
            Some(&stock),
            false,
            &FEEDS,
            Stop::NEVER,
        )
        .unwrap();
        found.iter().map(|f| format!("{:?}", f.kind)).collect::<Vec<_>>()
    };
    let round_both = vec![rect(-30.0, -30.0, 150.0, 50.0)];
    // The first pass is a slot, and that is all there is to say.
    let slot = |found: Vec<String>| found.len() == 1 && found[0].contains("A roughing pass cuts up to");
    assert!(slot(said(round_both)));
    // Stock all round the first square and none round the second: every pass cuts something.
    assert!(slot(said(vec![rect(-30.0, -30.0, 50.0, 50.0)])));
    // Stock 5 mm past the first square only. Its corner stands 5 √2 = 7.07 from the part's, and
    // pass k goes round that at 6.35 + 0.254 + 0.635 k: passes 0 to 10 touch it, 11 to 15 don't.
    let near = said(vec![rect(-5.0, -5.0, 25.0, 25.0)]);
    assert!(near.is_empty(), "the second square is cut in air, the first isn't: {near:?}");
}

/// Stock that can't be read.
struct Unreadable;

impl Remaining for Unreadable {
    fn section(&self, _low: f64, _high: f64, _tol: f64) -> Result<Vec<Region2>, String> {
        Err("no stock".into())
    }
    fn top(&self) -> Option<f64> {
        Some(0.0)
    }
}

#[test]
fn a_contour_whose_stock_cannot_be_read_cuts_full_laps_and_says_so() {
    let (full, none) = arc_end_contour(None, 4, 0);
    let (moves, notes) = arc_end_contour(Some(&Unreadable), 4, 0);
    assert_eq!(moves, full);
    assert!(none.is_empty());
    assert!(notes.len() == 1 && notes[0].contains("full laps"), "{notes:?}");
}

/// A pocket's outline in the face an open edge is picked on, its corner drawn as a spline that
/// misses the next side by a hair: the kernel refuses the whole face for it, though the pick is
/// nowhere near. Closed, it is read.
#[test]
fn one_corner_that_misses_by_a_hair_does_not_lose_the_whole_face() {
    let corner = |miss: f64| Seg2::Cubic { p0: v(10.0, 14.0), p1: v(10.0, 11.8), p2: v(11.8, 10.0), p3: v(14.0 + miss, 10.0) };
    let round = |miss: f64| {
        let ends = [v(14.0, 10.0), v(30.0, 10.0), v(30.0, 25.0), v(10.0, 25.0), v(10.0, 14.0)];
        let sides = ends.windows(2).map(|w| Seg2::Line { a: w[0], b: w[1] });
        Loop2 { segs: sides.chain([corner(miss)]).collect() }
    };
    let face = |miss: f64| vec![Region2 { outer: rect(0.0, 0.0, 60.0, 40.0).outer, holes: vec![round(miss)] }];
    let strip = [rect(0.5, -0.5, 5.0, 0.5)];
    let met = |of: &[Region2]| K.region_boolean(&strip, of, BoolOp::Intersect, 1e-7).map(|r| r.len()).map_err(|e| e.to_string());
    assert_eq!(met(&face(0.0)), Ok(1));
    assert!(met(&face(1.7e-6)).is_err_and(|e| e.contains("does not close")), "the kernel closes it itself now");
    for miss in [1.7e-6, 1e-4, 5e-3] {
        assert_eq!(met(&solidcraft_cam_toolpath::resolve::closed(face(miss))), Ok(1), "{miss} open");
    }
}

/// A bottom height a rounding under the floor it stands for is on that floor: the passes run out
/// past both ends of the edge, and nothing is said. A floor a thousandth over it is part.
#[test]
fn a_floor_a_hair_over_the_bottom_is_no_wall_at_the_ends_of_an_open_edge() {
    use solidcraft_cam_toolpath::probe::{Obstacle, ObstacleKind};
    let run = |over: f64| {
        let area = rect(0.0, 0.0, 60.0, 40.0);
        let oc = OpenChain { chain: vec![area.outer.segs[0]], area, outside_area: true, on: false };
        let p = Passes { top: 5.0, bottom: 0.0, ..passes() };
        // The floor the edge stands on, past it on every side.
        let floor = Obstacle {
            name: "Part".into(),
            kind: ObstacleKind::Part,
            regions: vec![rect(-30.0, -30.0, 120.0, 100.0)],
            bottom: -10.0,
            top: p.bottom + over,
        };
        let run = RunOut { stock: Some(([0.0, 0.0], [60.0, 40.0])), part: &[&floor], whole_part: true, floor: p.bottom };
        let cutter = Cutter { radius: 5.0, centre_cutting: Some(true), corner: 0.0 };
        let (moves, found) = open_chain_passes(&K, &[oc], cutter, &p, 1, 0, 0.1, None, &run, None, None, false, None, &FEEDS, Stop::NEVER).unwrap();
        let xs = || moves.iter().filter(|m| m.role == solidcraft_cam_model::MoveRole::Cut).map(|m| m.to[0]);
        let ends = xs().fold(f64::NEG_INFINITY, f64::max) - xs().fold(f64::INFINITY, f64::min);
        (ends, texts(&found).iter().filter(|t| t.contains("stands past this end")).count())
    };
    for over in [0.0, 5e-6, 2e-3] {
        let (long, said) = run(over);
        assert!(long > 60.0 && said == 0, "{over} over: {long} long, said {said} times");
    }
    let (long, said) = run(0.0254);
    assert!(long < 60.0 + 1e-6 && said == 2, "{long} long, said {said} times");
}

/// The repeat of the finish: the last pass once more on the very same line at the full depth, with
/// finishing passes and without, on a closed contour and an open one, inside, outside and on it.
#[test]
fn a_repeated_finish_runs_the_last_pass_twice() {
    let cutter = Cutter { radius: 6.35, centre_cutting: Some(true), corner: 0.0 };
    let laps = |repeat_finish: bool| Laps { full_passes: false, repeat_finish };
    // The feed moves at the full depth, by where they end.
    let deep = |moves: &[Move]| -> Vec<[i64; 2]> {
        let low = moves.iter().map(|m| m.to[2]).fold(f64::INFINITY, f64::min);
        moves
            .iter()
            .filter(|m| m.role == MoveRole::Cut && (m.to[2] - low).abs() < 1e-9)
            .map(|m| [m.to[0], m.to[1]].map(|v| (v * 1e6).round() as i64))
            .collect()
    };
    let check = |what: &str, once: &[Move], twice: &[Move]| {
        let (one, two) = (deep(once), deep(twice));
        let more = &two[one.len()..];
        assert!(two.starts_with(&one) && !more.is_empty() && one.ends_with(more), "{what}: {one:?} {two:?}");
        assert!(twice.len() > once.len(), "{what}");
    };
    for lead_radius in [0.0, 1.0] {
        let p = Passes { stepdown: 6.0, stepover: 0.635, radial_stock_to_leave: 0.254, ramp_angle: None, lead_radius, ..passes() };
        for (stepovers, finish) in [(1, 0), (3, 0), (1, 1), (3, 2)] {
            let what = format!("lead {lead_radius}, {stepovers} and {finish}");
            for side in [Side::Outside, Side::Inside] {
                let run = |repeat: bool| {
                    let r = [arc_end()];
                    contour_passes_around(
                        &K,
                        &r,
                        cutter,
                        side,
                        &p,
                        stepovers,
                        finish,
                        0.1,
                        None,
                        None,
                        None,
                        None,
                        None,
                        None,
                        laps(repeat),
                        &FEEDS,
                        Stop::NEVER,
                    )
                    .unwrap()
                    .0
                };
                check(&format!("{side:?}, {what}"), &run(false), &run(true));
            }
            let area = arc_end();
            let run = RunOut { stock: Some(([0.0, 0.0], [101.6, 50.8])), part: &[], whole_part: true, floor: p.bottom };
            for on in [false, true] {
                let oc = OpenChain { chain: area.outer.segs[..3].to_vec(), area: area.clone(), outside_area: true, on };
                let open = |repeat: bool| {
                    let oc = std::slice::from_ref(&oc);
                    open_chain_passes(&K, oc, cutter, &p, stepovers, finish, 0.1, None, &run, None, None, laps(repeat), None, &FEEDS, Stop::NEVER)
                        .unwrap()
                        .0
                };
                check(&format!("open, on {on}, {what}"), &open(false), &open(true));
            }
        }
    }
}
