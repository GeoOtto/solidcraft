//! A finish held to the part's own lower edge at each place, or a distance under it.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use cad_geom::det::DetMath;
use solidcraft_cam_model::toolpath::{Move, MoveKind};
use solidcraft_cam_model::{Coolant, CutDirection, Tool, ToolKind};
use solidcraft_cam_surface::facets::Facets;
use solidcraft_cam_surface::past::{PastPart, lowest_within};
use solidcraft_cam_surface::picked::TouchedWithin;
use solidcraft_cam_surface::steep::{SteepShallow, contours, steep_shallow};
use solidcraft_cam_surface::{Stack, Stop};

const TOL: f64 = 0.02;

/// A block 60 by 40, its top level at 20 and its underside climbing from 0 at x = -30 to `rise` at
/// x = 30.
fn wedge(rise: f64) -> Facets {
    let p = |x: f64, y: f64, up: bool| [x, y, if up { 20.0 } else { rise * (x + 30.0) / 60.0 }];
    let quad = |a: [f64; 3], b: [f64; 3], c: [f64; 3], d: [f64; 3]| [([a, b, c], 0usize), ([a, c, d], 0)];
    let round = [[-30.0, -20.0], [30.0, -20.0], [30.0, 20.0], [-30.0, 20.0]];
    let mut out = Vec::new();
    for up in [true, false] {
        let c = round.map(|q| p(q[0], q[1], up));
        out.extend(quad(c[0], c[1], c[2], c[3]));
    }
    for k in 0..4 {
        let (a, b) = (round[k], round[(k + 1) % 4]);
        out.extend(quad(p(a[0], a[1], false), p(b[0], b[1], false), p(b[0], b[1], true), p(a[0], a[1], true)));
    }
    Facets::new(out, 0.125 * TOL).unwrap()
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
        flute_length: 20.0,
        shoulder_length: 25.0,
        body_length: 40.0,
        overall_length: 75.0,
        shaft_diameter: d,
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
        spiral: false,
        wall_left: 0.0,
    }
}

/// Where every feed move at the cutting feed runs, a fine step apart.
fn cuts(moves: &[Move]) -> Vec<[f64; 3]> {
    let mut out = Vec::new();
    for w in moves.windows(2).filter(|w| w[1].kind == MoveKind::Linear && w[1].feed == 1000.0) {
        let (p, q) = (w[0].to, w[1].to);
        let n = ((q[0] - p[0]).det_hypot(q[1] - p[1]).max((q[2] - p[2]).abs()) / 0.2).ceil().max(1.0) as usize;
        out.extend((0..=n).map(|i| {
            let t = i as f64 / n as f64;
            [p[0] + (q[0] - p[0]) * t, p[1] + (q[1] - p[1]) * t, p[2] + (q[2] - p[2]) * t]
        }));
    }
    out
}

/// The lowest the part comes inside a circle is told exactly, over its slopes, edges and corners.
#[test]
fn the_lowest_of_the_part_inside_a_circle() {
    let part = wedge(12.0);
    let under = |x: f64| 12.0 * (x + 30.0) / 60.0;
    // Wholly inside: the underside at the circle's low end.
    assert!((lowest_within(&part, [5.0, 0.0], 4.0).unwrap() - under(1.0)).abs() < 1e-9);
    // Reaching past the low end, at the high end's edge, over a corner, and beside it.
    assert!(lowest_within(&part, [-28.0, 3.0], 4.0).unwrap().abs() < 1e-9);
    assert!((lowest_within(&part, [33.0, 0.0], 5.0).unwrap() - under(28.0)).abs() < 1e-9);
    assert!((lowest_within(&part, [33.0, 24.0], 5.0).unwrap() - 12.0).abs() < 1e-9);
    assert!((lowest_within(&part, [0.0, 23.0], 5.0).unwrap() - under(-4.0)).abs() < 1e-9);
    assert_eq!(lowest_within(&part, [33.0, 25.0], 5.0), None);
}

/// A part whose underside climbs to one side: with nothing asked its walls are cut down to the bottom
/// height all round. Held to the part, or 3 under it, no pass goes lower than that at any place, and
/// each side is still cut down to a stepdown of it.
#[test]
fn passes_stop_at_the_parts_own_lower_edge() {
    let part = wedge(12.0);
    let region = vec![vec![[-35.1, -25.1], [35.1, -25.1], [35.1, 25.1], [-35.1, 25.1]]];
    let s = SteepShallow { floor: -4.0, top: 21.0, stepdown: 2.0, ..settings() };
    let under = |x: f64| 12.0 * (x + 30.0) / 60.0;
    for (name, corner) in [("ball", 5.0), ("flat", 0.0)] {
        let kind = if corner > 0.0 { ToolKind::BallEndMill } else { ToolKind::FlatEndMill };
        let stack = Stack::of(&tool(kind, 10.0, corner), 0.0).unwrap();
        for (way, spiral) in [("steep and shallow", false), ("spiral", true), ("contour", false)] {
            let s = SteepShallow { spiral, ..s };
            let make = |past: Option<f64>| {
                let past = past.map(|past| PastPart { part: &part, past, off: 0.0 });
                let part = TouchedWithin { whole: &part, region: None, slopes: None, past };
                let made = if way == "contour" {
                    contours(&part, &stack, &region, &s, Stop::NEVER)
                } else {
                    steep_shallow(&part, &stack, &region, &s, Stop::NEVER)
                };
                made.unwrap()
            };
            // The lowest cut beside each end wall.
            let ends = |cuts: &[[f64; 3]]| {
                [-1.0, 1.0].map(|side| cuts.iter().filter(|p| p[0] * side > 34.0 && p[1].abs() < 15.0).map(|p| p[2]).fold(f64::INFINITY, f64::min))
            };
            let all = ends(&cuts(&make(None).moves));
            assert!(all.iter().all(|z| (z + 4.0).abs() < 0.1), "{name} {way}: {all:?}");
            for past in [0.0, 3.0] {
                let made = make(Some(past));
                let cuts = cuts(&made.moves);
                for p in &cuts {
                    let low = lowest_within(&part, [p[0], p[1]], 5.0 + 0.2).unwrap_or(f64::INFINITY) - past;
                    assert!(p[2] > low - 2.0 * TOL, "{name} {way}, {past} past: {p:?} under {low}");
                }
                let [low, high] = ends(&cuts);
                let (a, b) = (under(-30.0) - past, under(30.0) - past);
                assert!(low < a + 2.01 && high < b + 2.01 && high > low + 9.0, "{name} {way}, {past} past: {low} and {high} for {a} and {b}");
                assert!(
                    !made.findings.iter().any(|f| matches!(f.kind, solidcraft_cam_model::toolpath::FindingKind::Unreached)),
                    "{name} {way}: {:?}",
                    made.findings
                );
            }
        }
    }
}

/// Roughing goes, at each height, over what of the part comes that low and a set distance round it;
/// a level underside gives the height a cut held to the part ends at.
#[test]
fn the_outline_of_what_comes_that_low() {
    let part = wedge(12.0);
    let reach = |z: f64, past: f64| {
        let loops = PastPart { part: &part, past, off: 0.0 }.outline_at(z, 5.0, Stop::NEVER).unwrap();
        loops.iter().flatten().map(|p| p[0]).fold(f64::NEG_INFINITY, f64::max)
    };
    // The underside is at 6 halfway along; at 12 and over, all of the part.
    assert!((reach(6.0, 0.0) - 5.0).abs() < 0.7, "{}", reach(6.0, 0.0));
    assert!((reach(4.0, 2.0) - 5.0).abs() < 0.7, "{}", reach(4.0, 2.0));
    assert!((reach(12.1, 0.0) - 35.0).abs() < 0.7 && (reach(19.0, 0.0) - 35.0).abs() < 0.7);
    assert!(PastPart { part: &part, past: 1.0, off: 0.0 }.outline_at(-1.5, 5.0, Stop::NEVER).unwrap().is_empty());
    assert_eq!(PastPart { part: &part, past: 1.0, off: 0.0 }.stops(Stop::NEVER).unwrap(), Vec::<f64>::new());
    assert_eq!(PastPart { part: &wedge(0.0), past: 1.0, off: 0.0 }.stops(Stop::NEVER).unwrap(), vec![-1.0]);
    let stopped = std::sync::atomic::AtomicBool::new(true);
    assert!(PastPart { part: &part, past: 1.0, off: 0.0 }.stops(Stop::on(&stopped)).is_err());
}
