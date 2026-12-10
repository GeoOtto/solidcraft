//! Helical boring: the rings, the helix and the bottom circle, the direction table, the boss
//! entry, and what is skipped or refused. Expected values are worked in each comment from the
//! plan (`cam-plan/Plan - Bore and Trace (2026-12-06).md`).

use solidcraft_cam_model::{Coolant, FindingKind, Move, MoveKind, Passes, Tool, ToolKind};
use solidcraft_cam_toolpath::bore::{BoreHole, BoreSpec, LEAD_CLEARANCE, OVERLAP, bore, default_pitch, orbit_ccw, ring_edges, ring_engagement};
use solidcraft_cam_toolpath::{Feeds, Stop, ToolpathError, Vec2};

const FEEDS: Feeds = Feeds { spindle_rpm: 8000.0, cutting: 500.0, plunge: 150.0, ramp: 250.0, coolant: Coolant::Flood, feed_plane: None };
const AT: Vec2 = Vec2 { x: 30.0, y: -12.0 };

fn mill(diameter: f64) -> Tool {
    Tool {
        id: "em".into(),
        number: 3,
        length_offset: 3,
        diameter_offset: 3,
        kind: ToolKind::FlatEndMill,
        description: "end mill".into(),
        vendor: None,
        product_id: None,
        diameter,
        corner_radius: 0.0,
        tip_angle: None,
        flute_length: 30.0,
        shoulder_length: 30.0,
        body_length: 45.0,
        overall_length: 75.0,
        shaft_diameter: diameter,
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

/// Top 0, bottom -15, stepover 4, no stock, retract 3, clearance 20.
fn passes() -> Passes {
    Passes {
        top: 0.0,
        bottom: -15.0,
        stepdown: 0.0,
        stepover: 4.0,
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

fn spec(internal: bool) -> BoreSpec {
    BoreSpec { internal, pitch: Some(1.0), finishing_passes: 1, spring_pass: false, climb: true, ae_limit: None }
}

fn hole(diameter: f64, start: Option<f64>) -> BoreHole {
    BoreHole { at: AT, diameter, start_diameter: start, start_bottom: None, full: true }
}

fn dist(p: [f64; 3]) -> f64 {
    ((p[0] - AT.x).powi(2) + (p[1] - AT.y).powi(2)).sqrt()
}

/// The rings: runs of arcs about the hole's centre, as (radius, highest Z, lowest Z, ccw).
fn rings(moves: &[Move]) -> Vec<(f64, f64, f64, bool, usize)> {
    let mut out: Vec<(f64, f64, f64, bool, usize)> = Vec::new();
    let mut open = false;
    for (i, m) in moves.iter().enumerate() {
        let on_centre = matches!(m.kind, MoveKind::Arc { center, .. } if (center[0] - AT.x).abs() < 1e-9 && (center[1] - AT.y).abs() < 1e-9);
        let MoveKind::Arc { ccw, .. } = m.kind else {
            open = false;
            continue;
        };
        if !on_centre {
            open = false;
            continue;
        }
        let from = moves[i - 1].to;
        match out.last_mut() {
            Some(o) if open => {
                o.1 = o.1.max(m.to[2]);
                o.2 = o.2.min(m.to[2]);
                o.4 += 1;
            }
            _ => out.push((dist(m.to), from[2].max(m.to[2]), from[2].min(m.to[2]), ccw, 1)),
        }
        open = true;
    }
    out
}

fn run(holes: &[BoreHole], s: &BoreSpec, p: &Passes, tool: &Tool) -> (Vec<Move>, Vec<solidcraft_cam_model::Finding>) {
    bore(holes, s, p, tool, &FEEDS, Stop::NEVER).expect("toolpath")
}

#[test]
fn one_ring_goes_down_a_helix_then_round_flat_and_never_past_the_wall() {
    // A 20 mm hole drilled 16, 15 deep, a 10 mm mill, 1 mm a turn: edges 8 to 10 is one ring,
    // the tool's centre at 10 - 5 = 5. 15 turns are 30 half turns down, then 2 flat at -15.
    let (moves, findings) = run(&[hole(20.0, Some(16.0))], &spec(true), &passes(), &mill(10.0));
    assert!(findings.is_empty());
    let r = rings(&moves);
    assert_eq!(r.len(), 1);
    let (radius, high, low, ccw, arcs) = r[0];
    assert!((radius - 5.0).abs() < 1e-9 && (high - 0.0).abs() < 1e-9 && (low + 15.0).abs() < 1e-9 && ccw);
    assert_eq!(arcs, 32);
    for m in moves.iter().filter(|m| m.to[2] < 0.0) {
        assert!(dist(m.to) <= 5.0 + 1e-9, "{m:?}");
        if let MoveKind::Arc { center, .. } = m.kind {
            let rho = ((m.to[0] - center[0]).powi(2) + (m.to[1] - center[1]).powi(2)).sqrt();
            assert!(dist(center) + rho <= 5.0 + 1e-9, "{m:?}");
        }
    }
    let low = moves.iter().map(|m| m.to[2]).fold(f64::INFINITY, f64::min);
    assert!((low + 15.0).abs() < 1e-9);
    // 0.1 radial stock: the centre at 4.9. 0.2 axial stock: the bottom at -14.8.
    let mut p = passes();
    (p.radial_stock_to_leave, p.axial_stock_to_leave) = (0.1, 0.2);
    let (moves, _) = run(&[hole(20.0, Some(16.0))], &spec(true), &p, &mill(10.0));
    let r = rings(&moves);
    assert!((r[0].0 - 4.9).abs() < 1e-9 && (r[0].2 + 14.8).abs() < 1e-9, "{r:?}");
    assert!(moves.iter().all(|m| m.to[2] >= -14.8 - 1e-9));
    // The default pitch is 10% of the tool: 1 mm for a 10 mm mill, so the same 15 turns.
    assert!((default_pitch(10.0) - 1.0).abs() < 1e-12);
    let (moves, _) = run(&[hole(20.0, Some(16.0))], &BoreSpec { pitch: None, ..spec(true) }, &passes(), &mill(10.0));
    assert_eq!(rings(&moves)[0].4, 32);
}

#[test]
fn rings_step_out_at_most_the_stepover_and_always_overlap() {
    // Drilled 12 to 30 with a 10 mm mill, stepover 4: edges 6 to 15 in ceil(9 / 4) = 3 equal
    // steps: 9, 12, 15, centres 4, 7, 10.
    assert_eq!(ring_edges(6.0, 15.0, 4.0, 1), Some(vec![9.0, 12.0, 15.0]));
    let (moves, _) = run(&[hole(30.0, Some(12.0))], &spec(true), &passes(), &mill(10.0));
    let radii: Vec<f64> = rings(&moves).iter().map(|r| r.0).collect();
    assert_eq!(radii.len(), 3);
    for (got, want) in radii.iter().zip([4.0, 7.0, 10.0]) {
        assert!((got - want).abs() < 1e-9, "{radii:?}");
    }
    // A stepover wider than the tool is held under its diameter: from solid in a 40 mm hole,
    // first ring edge 1.5 r = 7.5 (centre 2.5 < r, so the centre is cut), then to 20 in steps
    // under 10 - OVERLAP. Every ring's disc reaches back over the one before: no band uncut.
    let mut p = passes();
    p.stepover = 30.0;
    let (moves, _) = run(&[hole(40.0, None)], &spec(true), &p, &mill(10.0));
    let radii: Vec<f64> = rings(&moves).iter().map(|r| r.0).collect();
    assert!(radii[0] < 5.0, "the first ring cuts the centre: {radii:?}");
    let mut reach = radii[0] + 5.0;
    for w in radii.windows(2) {
        assert!(w[1] - 5.0 <= reach + 1e-9 && w[1] + 5.0 - reach < 10.0 - OVERLAP + 1e-9, "{radii:?}");
        reach = w[1] + 5.0;
    }
    assert!((reach - 20.0).abs() < 1e-9);
    // Three finishing passes split the last span: 6 to 15 by 4 is 9, 12, then 13, 14, 15; a
    // spring pass repeats 15.
    assert_eq!(ring_edges(6.0, 15.0, 4.0, 3), Some(vec![9.0, 12.0, 13.0, 14.0, 15.0]));
    assert_eq!(ring_edges(0.0, 1e300, 1.0, 1), None);
    let s = BoreSpec { finishing_passes: 3, spring_pass: true, ..spec(true) };
    let (moves, _) = run(&[hole(30.0, Some(12.0))], &s, &passes(), &mill(10.0));
    let radii: Vec<f64> = rings(&moves).iter().map(|r| r.0).collect();
    assert_eq!(radii.len(), 6);
    assert!((radii[4] - 10.0).abs() < 1e-9 && (radii[5] - 10.0).abs() < 1e-9);
}

#[test]
fn climb_is_counter_clockwise_inside_and_clockwise_round_a_boss() {
    // With M03: inside climb G03, conventional G02; outside climb G02, conventional G03.
    for (internal, climb, ccw) in [(true, true, true), (true, false, false), (false, true, false), (false, false, true)] {
        assert_eq!(orbit_ccw(internal, climb), ccw);
        let h = if internal { hole(20.0, Some(16.0)) } else { hole(20.0, Some(24.0)) };
        let (moves, _) = run(&[h], &BoreSpec { climb, ..spec(internal) }, &passes(), &mill(10.0));
        let r = rings(&moves);
        assert!(!r.is_empty() && r.iter().all(|r| r.3 == ccw), "{internal} {climb}");
    }
}

#[test]
fn round_a_boss_the_tool_goes_down_clear_of_the_stock_and_says_it_assumes_it_cut() {
    // A 20 mm boss in a 30 mm outline: edges 15 to 10 in ceil(5 / 4) = 2 steps, 12.5 and 10,
    // centres 17.5 and 15. Every straight move down below the top is at least 15 + 5 + 0.5 from
    // the centre, at the plunge feed; a finding names the entry.
    let (moves, findings) = run(&[hole(20.0, Some(30.0))], &spec(false), &passes(), &mill(10.0));
    let radii: Vec<f64> = rings(&moves).iter().map(|r| r.0).collect();
    assert_eq!(radii.len(), 2);
    assert!((radii[0] - 17.5).abs() < 1e-9 && (radii[1] - 15.0).abs() < 1e-9, "{radii:?}");
    for (a, b) in moves.iter().zip(moves.iter().skip(1)) {
        let down =
            matches!(b.kind, MoveKind::Linear) && b.to[2] < a.to[2] - 1e-9 && (a.to[0] - b.to[0]).abs() < 1e-12 && (a.to[1] - b.to[1]).abs() < 1e-12;
        if down && b.to[2] <= 0.0 + 1e-9 {
            assert!(dist(b.to) >= 15.0 + 5.0 + LEAD_CLEARANCE - 1e-9, "{b:?}");
            assert!((b.feed - FEEDS.plunge).abs() < 1e-9, "{b:?}");
        }
    }
    assert!(matches!(findings.as_slice(), [f] if matches!(f.kind, FindingKind::Note { .. })));
}

#[test]
fn what_is_skipped_and_what_is_refused() {
    // A 10 mm mill in a 10 mm hole has no room to orbit: skipped, named.
    let (moves, findings) = run(&[hole(10.0, None)], &spec(true), &passes(), &mill(10.0));
    assert!(rings(&moves).is_empty());
    assert!(matches!(findings.as_slice(), [f] if matches!(f.kind, FindingKind::TooNarrow { needs } if needs > 10.0)));
    // A half hole is never bored as a whole one.
    let (moves, findings) = run(&[BoreHole { full: false, ..hole(20.0, None) }], &spec(true), &passes(), &mill(10.0));
    assert!(rings(&moves).is_empty());
    assert!(matches!(findings.as_slice(), [f] if f.kind == FindingKind::Unreached));
    // The holder would go below the top: skipped.
    let mut short = mill(10.0);
    short.body_length = 10.0;
    let (_, findings) = run(&[hole(20.0, None)], &spec(true), &passes(), &short);
    assert!(matches!(findings.as_slice(), [f] if f.kind == FindingKind::Unreached));
    // A drill, no depth, a zero pitch, no finishing pass: refused.
    let mut drill = mill(10.0);
    drill.kind = ToolKind::Drill;
    assert!(bore(&[hole(20.0, None)], &spec(true), &passes(), &drill, &FEEDS, Stop::NEVER).is_err());
    let mut flat = passes();
    flat.bottom = 0.0;
    assert!(matches!(bore(&[hole(20.0, None)], &spec(true), &flat, &mill(10.0), &FEEDS, Stop::NEVER), Err(ToolpathError::Parameter { .. })));
    for s in [BoreSpec { pitch: Some(0.0), ..spec(true) }, BoreSpec { finishing_passes: 0, ..spec(true) }] {
        assert!(bore(&[hole(20.0, None)], &s, &passes(), &mill(10.0), &FEEDS, Stop::NEVER).is_err());
    }
    assert!(matches!(bore(&[], &spec(true), &passes(), &mill(10.0), &FEEDS, Stop::NEVER), Err(ToolpathError::NoGeometry)));
}

#[test]
fn hostile_values_never_panic() {
    for x in [f64::NAN, f64::INFINITY, -1.0, 0.0, 1e300, 1e-300] {
        let mut p = passes();
        (p.top, p.stepover, p.lead_radius, p.radial_stock_to_leave) = (x, x, x, x);
        let _ = bore(&[hole(x, Some(x))], &BoreSpec { pitch: Some(x), ..spec(true) }, &p, &mill(x), &FEEDS, Stop::NEVER);
        let _ = bore(&[hole(20.0, Some(x))], &spec(false), &passes(), &mill(10.0), &FEEDS, Stop::NEVER);
        let _ = bore(&[hole(20.0, None)], &BoreSpec { pitch: Some(1e-9), ..spec(true) }, &passes(), &mill(10.0), &FEEDS, Stop::NEVER);
    }
}

#[test]
fn a_ring_wider_than_the_tool_takes_is_cut_and_named() {
    // From solid in a 30 mm hole, 10 mm mill, stepover 4: the first ring (edge 7.5) is a full
    // slot, 10 wide > 4: one EngagementOverLimit, angle pi, limit acos(1 - 4 / 5) = 78.46°. The
    // rings after it step 7.5 to 15 in ceil(7.5 / 4) = 2 steps of 3.75, under 4: no finding.
    let (_, findings) = run(&[hole(30.0, None)], &spec(true), &passes(), &mill(10.0));
    let over: Vec<_> = findings.iter().filter(|f| matches!(f.kind, FindingKind::EngagementOverLimit { .. })).collect();
    assert_eq!(over.len(), 1, "{findings:?}");
    let FindingKind::EngagementOverLimit { angle, limit, length } = over[0].kind else { unreachable!() };
    assert!((angle - std::f64::consts::PI).abs() < 1e-12 && (limit - 0.2f64.acos()).abs() < 1e-12);
    // The ring's orbit is 7.5 - 5 = 2.5 for 15 turns and the flat one: 2 pi 2.5 x 16.
    assert!((length - 2.0 * std::f64::consts::PI * 2.5 * 16.0).abs() < 1e-9, "{length}");
    // Drilled 12 to 30 by 4 (widths 3, 3, 3): none. With the tool's limit 2.5 all three are named.
    let (_, findings) = run(&[hole(30.0, Some(12.0))], &spec(true), &passes(), &mill(10.0));
    assert!(findings.is_empty(), "{findings:?}");
    let (_, findings) = run(&[hole(30.0, Some(12.0))], &BoreSpec { ae_limit: Some(2.5), ..spec(true) }, &passes(), &mill(10.0));
    assert_eq!(findings.iter().filter(|f| matches!(f.kind, FindingKind::EngagementOverLimit { .. })).count(), 3);
    // The angle for a ring 3 wide from an open 6 (orbit 4, r 5): the edge point at phi from
    // outward is in metal past 6 while 16 + 25 + 40 cos(phi) > 36, cos(phi) > -0.125: 97.18°,
    // more than a straight 3 mm cut's acos(1 - 3 / 5) = 66.42° (the wall curves round the tool).
    assert!((ring_engagement(true, 4.0, 5.0, Some(6.0)) - (-0.125f64).acos()).abs() < 1e-12);
    // Outside, round a boss from an outline of 12 to an edge of 9, orbit 14: metal within 12 while 196 + 25 - 140 cos(phi) < 144, cos(phi) > 0.55.
    assert!((ring_engagement(false, 14.0, 5.0, Some(12.0)) - 0.55f64.acos()).abs() < 1e-12);
    for bad in [0.0, -1.0, f64::NAN] {
        let got = bore(&[hole(30.0, None)], &BoreSpec { ae_limit: Some(bad), ..spec(true) }, &passes(), &mill(10.0), &FEEDS, Stop::NEVER);
        assert!(matches!(got, Err(ToolpathError::Parameter { .. })), "{bad}");
    }
}

#[test]
fn a_drilled_hole_short_of_the_bottom_is_bored_from_solid() {
    // A 12 mm drill to -5 in a 30 mm bore to -15: below -5 the centre is metal, so the rings
    // must not use the drilled hole: the first ring is the from-solid one (edge 7.5, orbit 2.5),
    // named as a full slot, and no move goes to the centre below -5 before that ring is cut.
    let shallow = BoreHole { start_bottom: Some(-5.0), ..hole(30.0, Some(12.0)) };
    let (moves, findings) = run(&[shallow], &spec(true), &passes(), &mill(10.0));
    let radii: Vec<f64> = rings(&moves).iter().map(|r| r.0).collect();
    assert!((radii[0] - 2.5).abs() < 1e-9, "{radii:?}");
    assert!(findings.iter().any(|f| matches!(f.kind, FindingKind::EngagementOverLimit { .. })));
    let first_deep = moves.iter().position(|m| m.to[2] < -5.0 - 1e-9).expect("goes deep");
    // The first move below the drill's bottom is the first ring's helix, on its orbit.
    assert!((dist(moves[first_deep].to) - 2.5).abs() < 1e-9, "{:?}", moves[first_deep]);
    // A drill to the bottom (or past it) is used: rings 9, 12, 15 from the 6 mm radius.
    for z in [-15.0, -16.0] {
        let deep = BoreHole { start_bottom: Some(z), ..hole(30.0, Some(12.0)) };
        let (moves, _) = run(&[deep], &spec(true), &passes(), &mill(10.0));
        assert!((rings(&moves)[0].0 - 4.0).abs() < 1e-9);
    }
}

#[test]
fn a_pilot_smaller_than_the_tool_never_puts_a_ring_past_the_wall() {
    // A 10 mm mill in a 12 mm hole over a 2 mm pilot: the pilot (radius 1) is inside the tool's
    // own radius, so it is bored as from solid: one ring at the wall (edge 6, orbit 1, since
    // 1.5 r = 7.5 is past it), named as a full-width cut. Before, finishing passes split 1 to 6
    // into rings with edges under r, whose orbits went negative and cut past the wall.
    // Every move, for pilots under and over the tool, finishing passes 1 to 3 and a small
    // stepover, keeps the tool's edge within the wall less the stock: dist + r <= wall - stock.
    for (hole_d, pilot) in [(12.0, 2.0), (12.0, 9.0), (30.0, 2.0), (30.0, 10.0), (30.0, 10.2), (30.0, 12.0)] {
        for finishing_passes in [1, 2, 3] {
            for (stepover, stock) in [(4.0, 0.0), (0.5, 0.0), (4.0, 0.3)] {
                let mut p = passes();
                (p.stepover, p.radial_stock_to_leave) = (stepover, stock);
                let s = BoreSpec { finishing_passes, ..spec(true) };
                let (moves, findings) = run(&[hole(hole_d, Some(pilot))], &s, &p, &mill(10.0));
                let wall = hole_d / 2.0 - stock;
                assert!(!rings(&moves).is_empty(), "{hole_d} {pilot}");
                for m in &moves {
                    assert!(dist(m.to) + 5.0 <= wall + 1e-9, "{hole_d} {pilot} {finishing_passes} {stepover}: {m:?}");
                    if let MoveKind::Arc { center, .. } = m.kind {
                        let rho = ((m.to[0] - center[0]).powi(2) + (m.to[1] - center[1]).powi(2)).sqrt();
                        assert!(dist(center) + rho + 5.0 <= wall + 1e-9, "{m:?}");
                    }
                }
                for (radius, ..) in rings(&moves) {
                    assert!(radius > 0.0, "{hole_d} {pilot}: an orbit of {radius}");
                }
                // A pilot under the tool's radius plus MIN_ORBIT leaves a full-width first ring.
                if pilot / 2.0 < 5.0 + 0.01 {
                    assert!(
                        findings.iter().any(
                            |f| matches!(f.kind, FindingKind::EngagementOverLimit { angle, .. } if (angle - std::f64::consts::PI).abs() < 1e-12)
                        ),
                        "{hole_d} {pilot}: {findings:?}"
                    );
                }
            }
        }
    }
}

/// A hole already drilled to the bore's own size (Bench Ben and Verify Vera on #468): one ring at
/// the wall, which takes no stock and so is never over the engagement limit; with radial stock
/// left, the ring is inside the hole and still takes none.
#[test]
fn a_hole_drilled_to_size_gets_one_ring_and_no_engagement_warning() {
    let mut s = spec(true);
    s.ae_limit = Some(1.0);
    let (moves, findings) = run(&[hole(20.0, Some(20.0))], &s, &passes(), &mill(10.0));
    assert!(findings.is_empty(), "{findings:?}");
    assert_eq!(rings(&moves).len(), 1);
    let mut p = passes();
    p.radial_stock_to_leave = 0.5;
    let (moves, findings) = run(&[hole(20.0, Some(20.0))], &s, &p, &mill(10.0));
    assert!(findings.is_empty(), "{findings:?}");
    assert_eq!(rings(&moves).len(), 1);
    // A smaller pilot still counts the stock the first ring takes: 8 to 10 is 2 over a 1 mm limit.
    let (_, findings) = run(&[hole(20.0, Some(16.0))], &s, &passes(), &mill(10.0));
    assert!(findings.iter().any(|f| matches!(f.kind, solidcraft_cam_model::FindingKind::EngagementOverLimit { .. })), "{findings:?}");
}
