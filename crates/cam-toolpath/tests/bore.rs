//! Helical boring: the rings, the helix and the bottom circle, the direction table, the boss
//! entry, and what is skipped or refused. Expected values are worked in each comment from the
//! plan (`cam-plan/Plan - Bore and Trace (2026-12-06).md`).

use solidcraft_cam_model::{Coolant, Finding, FindingKind, Move, MoveKind, Passes, Tool, ToolKind};
use solidcraft_cam_toolpath::bore::{
    BoreComp, BoreHole, BoreSpec, LEAD_CLEARANCE, OVERLAP, bore, default_pitch, first_edge, orbit_ccw, passes_in, ring_edges, ring_engagement,
};
use solidcraft_cam_toolpath::bore_cone::{Cone, DEFAULT_CUSP, SPIRAL_TOLERANCE, cusp_pitch, swept_radius};
use solidcraft_cam_toolpath::{Feeds, Stop, ToolpathError, Vec2};

const FEEDS: Feeds = Feeds {
    spindle_rpm: 8000.0,
    cutting: 500.0,
    plunge: 150.0,
    ramp: 250.0,
    coolant: Coolant::Flood,
    feed_plane: None,
    light_cuts: 1.5,
    both_ways: false,
    link: None,
};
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
        overlap: 0.0,
    }
}

fn spec(internal: bool) -> BoreSpec {
    BoreSpec { internal, pitch: Some(1.0), radial_passes: None, finishing_passes: 1, spring_pass: false, climb: true, ae_limit: None }
}

fn hole(diameter: f64, start: Option<f64>) -> BoreHole {
    BoreHole { at: AT, diameter, start_diameter: start, start_bottom: None, start_top: None, floor: false, full: true, cone: None, bottom: None, past_end: 0.0 }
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
    bore(holes, s, p, tool, &FEEDS, None, Stop::NEVER).expect("toolpath")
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
    // first ring edge 1.95 r = 9.75 (centre 4.75 < r, so the centre is cut), then to 20 in steps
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
    // The holder would go below the top: skipped, with how much the tool is short.
    let mut short = mill(10.0);
    short.body_length = 10.0;
    let (_, findings) = run(&[hole(20.0, None)], &spec(true), &passes(), &short);
    let deep = passes().top - passes().bottom;
    assert!(
        matches!(findings.as_slice(), [f] if matches!(&f.kind, FindingKind::LeftUncut { lengths, .. } if *lengths == [deep - 10.0, deep, 10.0])),
        "{findings:?}"
    );
    // A drill, no depth, a zero pitch, no finishing pass: refused.
    let mut drill = mill(10.0);
    drill.kind = ToolKind::Drill;
    assert!(bore(&[hole(20.0, None)], &spec(true), &passes(), &drill, &FEEDS, None, Stop::NEVER).is_err());
    let mut flat = passes();
    flat.bottom = 0.0;
    assert!(matches!(bore(&[hole(20.0, None)], &spec(true), &flat, &mill(10.0), &FEEDS, None, Stop::NEVER), Err(ToolpathError::Parameter { .. })));
    for s in [BoreSpec { pitch: Some(0.0), ..spec(true) }, BoreSpec { finishing_passes: 0, ..spec(true) }] {
        assert!(bore(&[hole(20.0, None)], &s, &passes(), &mill(10.0), &FEEDS, None, Stop::NEVER).is_err());
    }
    assert!(matches!(bore(&[], &spec(true), &passes(), &mill(10.0), &FEEDS, None, Stop::NEVER), Err(ToolpathError::NoGeometry)));
}

#[test]
fn hostile_values_never_panic() {
    for x in [f64::NAN, f64::INFINITY, -1.0, 0.0, 1e300, 1e-300] {
        let mut p = passes();
        (p.top, p.stepover, p.lead_radius, p.radial_stock_to_leave) = (x, x, x, x);
        let _ = bore(&[hole(x, Some(x))], &BoreSpec { pitch: Some(x), ..spec(true) }, &p, &mill(x), &FEEDS, None, Stop::NEVER);
        let _ = bore(&[hole(20.0, Some(x))], &spec(false), &passes(), &mill(10.0), &FEEDS, None, Stop::NEVER);
        let _ = bore(&[hole(20.0, None)], &BoreSpec { pitch: Some(1e-9), ..spec(true) }, &passes(), &mill(10.0), &FEEDS, None, Stop::NEVER);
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
    let FindingKind::EngagementOverLimit { angle, limit, length, .. } = over[0].kind else { unreachable!() };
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
        let got = bore(&[hole(30.0, None)], &BoreSpec { ae_limit: Some(bad), ..spec(true) }, &passes(), &mill(10.0), &FEEDS, None, Stop::NEVER);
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
    // Only the 10 turns below the drill, and the flat one, are full width: down to -5 the ring is
    // 1.5 past the drilled hole. It was said for all 16 (a casting's bores, 2026-12-25).
    let over: Vec<_> = findings.iter().filter(|f| matches!(f.kind, FindingKind::EngagementOverLimit { .. })).collect();
    let [Finding { at, kind: FindingKind::EngagementOverLimit { length, .. } }] = over[..] else { panic!("{findings:?}") };
    assert!((length - 2.0 * std::f64::consts::PI * 2.5 * 11.0).abs() < 1e-9 && (at[2] + 5.0).abs() < 1e-12, "{length} {at:?}");
    // A 4 mm drill leaves the ring 5.5 to cut above its foot too, over the 4: said all the way.
    let (_, narrow) = run(&[BoreHole { start_bottom: Some(-5.0), ..hole(30.0, Some(4.0)) }], &spec(true), &passes(), &mill(10.0));
    let all = |f: &Finding| matches!(f.kind, FindingKind::EngagementOverLimit { length, .. } if (length - 2.0 * std::f64::consts::PI * 2.5 * 16.0).abs() < 1e-9 && f.at[2] == 0.0);
    assert!(narrow.iter().any(all), "{narrow:?}");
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
    // the widest first ring, 9.75, is past it), named as a full-width cut. Before, finishing passes split 1 to 6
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

/// How far the tool's centre travels at feed (mm), arcs along the arc.
fn cut_length(moves: &[Move]) -> f64 {
    let mut total = 0.0;
    for (a, b) in moves.iter().zip(moves.iter().skip(1)) {
        let (dx, dy, dz) = (b.to[0] - a.to[0], b.to[1] - a.to[1], b.to[2] - a.to[2]);
        total += match b.kind {
            MoveKind::Linear => (dx * dx + dy * dy + dz * dz).sqrt(),
            MoveKind::Arc { center, .. } => {
                // Every arc here is a half or a quarter turn: its chord says which.
                let r = ((a.to[0] - center[0]).powi(2) + (a.to[1] - center[1]).powi(2)).sqrt();
                let chord = (dx * dx + dy * dy).sqrt();
                let turn = if chord > 1.9 * r { std::f64::consts::PI } else { std::f64::consts::FRAC_PI_2 };
                ((r * turn).powi(2) + dz * dz).sqrt()
            }
            _ => 0.0,
        };
    }
    total
}

#[test]
fn a_counterbore_one_ring_clears_is_one_ring_and_a_finishing_pass_gives_the_wall_its_own() {
    // Comparison parts 6 and 9: a .394 in counterbore with a 1/4 end mill, from solid. The wall
    // is 5.0038 / 3.175 = 1.58 tool radii out: the wall's own ring reaches past the centre
    // (orbit 1.8288 < 3.175), so it is the only one.
    let (wide, tool) = (10.0076, mill(6.35));
    let mut p = passes();
    (p.bottom, p.stepover) = (-5.08, 3.0);
    let one = BoreSpec { pitch: Some(0.635), ..spec(true) };
    let (moves, findings) = run(&[hole(wide, None)], &one, &p, &tool);
    let r = rings(&moves);
    assert_eq!(r.len(), 1, "{r:?}");
    assert!((r[0].0 - 1.8288).abs() < 1e-9 && (r[0].2 + 5.08).abs() < 1e-9, "{r:?}");
    assert!(findings.iter().any(|f| matches!(f.kind, FindingKind::EngagementOverLimit { .. })), "a full-width cut is said: {findings:?}");
    assert!(!findings.iter().any(|f| matches!(f.kind, FindingKind::CoreLeft { .. })));
    // Two finishing passes: the ring from solid (edge 1.5 r) and light ones out to the wall.
    let (two, _) = run(&[hole(wide, None)], &BoreSpec { finishing_passes: 2, ..one }, &p, &tool);
    let radii: Vec<f64> = rings(&two).iter().map(|r| r.0).collect();
    assert!(radii.len() == 3 && (radii[0] - 1.5875).abs() < 1e-9 && (radii[2] - 1.8288).abs() < 1e-9, "{radii:?}");
    assert!(cut_length(&moves) < 0.4 * cut_length(&two), "{} {}", cut_length(&moves), cut_length(&two));
    // From solid the wall never passes the tool's edge faster than it did with the first ring at
    // half the tool's radius: 3 times the feed at the tool's centre.
    for d in [6.6, 8.0, 9.5, 9.53, 10.0076, 12.0, 12.38, 12.4, 25.0, 60.0] {
        let (moves, _) = run(&[hole(d, None)], &one, &p, &tool);
        let first = rings(&moves)[0].0;
        assert!(first <= 3.175 && (first >= 1.5875 - 1e-9 || first + 3.175 >= d / 2.0 - 1e-9), "{d}: {first}");
    }
    // A corner radius or a ball leaves a peak under the tool's middle past its flat: 0.95 of a
    // flat of 3.175 - 1 out, and for a ball half its radius as before.
    assert!((first_edge(3.175, 1.0) - (3.175 + 0.95 * 2.175)).abs() < 1e-12);
    assert!((first_edge(3.175, 3.175) - 1.5 * 3.175).abs() < 1e-12);
    // A hole already there: nothing changes.
    let (moves, _) = run(&[hole(30.0, Some(12.0))], &spec(true), &passes(), &mill(10.0));
    assert!((rings(&moves)[0].0 - 4.0).abs() < 1e-9);
}

#[test]
fn a_number_of_passes_counts_in_from_the_wall_and_names_the_core_it_leaves() {
    let count = |n: u32| BoreSpec { radial_passes: Some(n), ..spec(true) };
    let core = |f: &[solidcraft_cam_model::Finding]| {
        f.iter().find_map(|f| if let FindingKind::CoreLeft { diameter, loose } = f.kind { Some((diameter, loose)) } else { None })
    };
    // Comparison part 7: a .760 in bore over a .500 drilled hole, a 3/8 in end
    // mill, 2 passes .010 in apart: edges 9.398 and 9.652, and nothing left inside.
    let mut p = passes();
    p.stepover = 0.254;
    let (moves, findings) = run(&[hole(19.304, Some(12.7))], &count(2), &p, &mill(9.525));
    let radii: Vec<f64> = rings(&moves).iter().map(|r| r.0).collect();
    assert_eq!(radii.len(), 2, "{radii:?}");
    assert!((radii[0] - (9.398 - 4.7625)).abs() < 1e-9 && (radii[1] - (9.652 - 4.7625)).abs() < 1e-9, "{radii:?}");
    assert_eq!(core(&findings), None);
    // All of them, .010 in apart, is 12 or more.
    assert!(rings(&run(&[hole(19.304, Some(12.7))], &spec(true), &p, &mill(9.525)).0).len() >= 12);
    // More passes than there is stock for: none inside the hole that is there.
    let (moves, _) = run(&[hole(19.304, Some(18.796))], &count(9), &p, &mill(9.525));
    assert_eq!(rings(&moves).len(), 1);

    // One pass in a 30 mm hole from solid, a 10 mm mill: the orbit is 10, so what is inside 5 is
    // never touched: a core 10 across, loose on a through hole. The tool never comes nearer the
    // middle than its orbit less the lead's 0.254, goes down on the ring itself, and up at feed.
    for (n, floor) in [(1, false), (1, true), (2, false)] {
        let mut p = passes();
        p.stepover = 1.0;
        let h = BoreHole { floor, ..hole(30.0, None) };
        let (moves, findings) = run(&[h], &count(n), &p, &mill(10.0));
        let first = 10.0 - f64::from(n - 1);
        let r = rings(&moves);
        assert_eq!(r.len(), n as usize);
        assert!((r[0].0 - first).abs() < 1e-9 && (r[n as usize - 1].0 - 10.0).abs() < 1e-9, "{r:?}");
        let (d, loose) = core(&findings).expect("the core is named");
        assert!((d - 2.0 * (first - 5.0)).abs() < 1e-9 && loose == !floor, "{d}");
        assert!(findings.iter().any(|f| matches!(f.kind, FindingKind::EngagementOverLimit { .. })), "and the full-width cut");
        for m in &moves {
            if !matches!(m.kind, MoveKind::Section { .. }) {
                assert!(dist(m.to) >= first - 0.254 - 1e-9 && dist(m.to) <= 10.0 + 1e-9, "{m:?}");
            }
        }
        for (a, b) in moves.iter().zip(moves.iter().skip(1)) {
            let under = a.to[2] < -1e-9 || b.to[2] < -1e-9;
            assert!(!(under && matches!(b.kind, MoveKind::Rapid)), "a rapid in the cut: {b:?}");
        }
    }
    // The .4331 in hole with a 3/16 end mill: one pass leaves a core .058 in across; cleared
    // whole, none.
    let (_, findings) = run(&[hole(11.00074, None)], &count(1), &passes(), &mill(4.7625));
    assert!(core(&findings).is_some_and(|(d, _)| (d - (11.00074 - 9.525)).abs() < 1e-9), "{findings:?}");
    let (_, findings) = run(&[hole(11.00074, None)], &spec(true), &passes(), &mill(4.7625));
    assert_eq!(core(&findings), None);
    // A pilot wide enough for the core leaves none, whether or not the tool fits down it; one
    // that stops short does.
    for (start, bottom, left) in [(1.6, None, false), (1.4, None, true), (1.6, Some(-3.0), true)] {
        let h = BoreHole { start_bottom: bottom, ..hole(11.00074, Some(start)) };
        assert_eq!(core(&run(&[h], &count(1), &passes(), &mill(4.7625)).1).is_some(), left, "{start} {bottom:?}");
    }
    // Finishing passes split the last step: 1 pass of 1 mm in 2 is edges 14.5 and 15.
    let mut p = passes();
    p.stepover = 1.0;
    let (moves, _) = run(&[hole(30.0, None)], &BoreSpec { finishing_passes: 2, ..count(1) }, &p, &mill(10.0));
    let radii: Vec<f64> = rings(&moves).iter().map(|r| r.0).collect();
    assert!(radii.len() == 2 && (radii[0] - 9.5).abs() < 1e-9 && (radii[1] - 10.0).abs() < 1e-9, "{radii:?}");
    // None at all is refused; a boss is cleared whole and says so; hostile counts end.
    assert!(bore(&[hole(30.0, None)], &count(0), &passes(), &mill(10.0), &FEEDS, None, Stop::NEVER).is_err());
    let boss = BoreSpec { internal: false, ..count(1) };
    let (moves, findings) = run(&[hole(20.0, Some(30.0))], &boss, &passes(), &mill(10.0));
    assert_eq!((rings(&moves).len(), findings.len()), (2, 2), "{findings:?}");
    for x in [f64::NAN, f64::INFINITY, -1.0, 0.0, 1e300, 1e-300] {
        let mut p = passes();
        p.stepover = x;
        let _ = bore(&[hole(30.0, Some(x))], &count(u32::MAX), &p, &mill(10.0), &FEEDS, None, Stop::NEVER);
        let _ = bore(&[hole(x, None)], &count(u32::MAX), &passes(), &mill(10.0), &FEEDS, None, Stop::NEVER);
        let _ = first_edge(x, x);
    }
}

#[test]
fn a_hole_drilled_from_the_other_side_is_used_when_it_reaches_the_top() {
    // A 12 mm hole up from below, open at the bottom, its full diameter ending at `end`: at or
    // over the bore's top (0) the rings start from it; short of it the top is solid.
    for (end, orbit) in [(0.0, 4.0), (2.0, 4.0), (-1.0, 2.5), (f64::NAN, 2.5)] {
        let h = BoreHole { start_top: Some(end), ..hole(30.0, Some(12.0)) };
        let (moves, _) = run(&[h], &spec(true), &passes(), &mill(10.0));
        assert!((rings(&moves)[0].0 - orbit).abs() < 1e-9, "{end}: {:?}", rings(&moves));
    }
}

// ---- loops of walls (slot bore, George 2026-12-16) --------------------------------------------

/// A slot `w` wide and `l` long (centre to centre of its round ends), along X, centred on 0.
fn slot_area(w: f64, l: f64) -> solidcraft_cam_toolpath::Region2 {
    use solidcraft_cam_toolpath::{Loop2, Region2, Seg2};
    let r = w / 2.0;
    let h = l / 2.0;
    let segs = vec![
        Seg2::Line { a: Vec2::new(-h, -r), b: Vec2::new(h, -r) },
        Seg2::Arc { center: Vec2::new(h, 0.0), radius: r, start: -std::f64::consts::FRAC_PI_2, sweep: std::f64::consts::PI },
        Seg2::Line { a: Vec2::new(h, r), b: Vec2::new(-h, r) },
        Seg2::Arc { center: Vec2::new(-h, 0.0), radius: r, start: std::f64::consts::FRAC_PI_2, sweep: std::f64::consts::PI },
    ];
    Region2 { outer: Loop2 { segs }, holes: vec![] }
}

fn walls_spec(finishing: u32, spring: bool) -> BoreSpec {
    BoreSpec { internal: true, pitch: Some(1.0), radial_passes: None, finishing_passes: finishing, spring_pass: spring, climb: true, ae_limit: None }
}

/// Where the tool's centre is at each point of `moves` (sampled every 0.05 mm) at height `z`.
fn centres_at(moves: &[Move], z: f64) -> Vec<Vec2> {
    let mut at = [f64::NAN; 3];
    let mut out = Vec::new();
    for m in moves {
        if matches!(m.kind, MoveKind::Section { .. }) {
            continue;
        }
        if (at[2] - z).abs() < 1e-9 && (m.to[2] - z).abs() < 1e-9 {
            match &m.kind {
                MoveKind::Arc { center, ccw, .. } => {
                    let c = Vec2::new(center[0], center[1]);
                    let a0 = (at[1] - center[1]).atan2(at[0] - center[0]);
                    let mut a1 = (m.to[1] - center[1]).atan2(m.to[0] - center[0]);
                    if *ccw && a1 <= a0 + 1e-12 {
                        a1 += std::f64::consts::TAU;
                    }
                    if !*ccw && a1 >= a0 - 1e-12 {
                        a1 -= std::f64::consts::TAU;
                    }
                    let rad = ((at[0] - center[0]).powi(2) + (at[1] - center[1]).powi(2)).sqrt();
                    let n = (((a1 - a0).abs() * rad) / 0.05).ceil().max(1.0) as usize;
                    out.extend((0..=n).map(|i| {
                        let a = a0 + (a1 - a0) * i as f64 / n as f64;
                        Vec2::new(c.x + rad * a.cos(), c.y + rad * a.sin())
                    }));
                }
                _ => {
                    let len = ((m.to[0] - at[0]).powi(2) + (m.to[1] - at[1]).powi(2)).sqrt();
                    let n = (len / 0.05).ceil().max(1.0) as usize;
                    out.extend((0..=n).map(|i| {
                        let t = i as f64 / n as f64;
                        Vec2::new(at[0] + (m.to[0] - at[0]) * t, at[1] + (m.to[1] - at[1]) * t)
                    }));
                }
            }
        }
        at = m.to;
    }
    out
}

#[test]
fn a_slot_is_ramped_round_on_one_ring_at_the_tool_radius_and_cleared_to_its_walls() {
    use solidcraft_cam_toolpath::bore::wall_loops;
    use solidcraft_kernel::backend::Solidcore;
    // The trial part's slot in mm: 26.67 wide (1.05 in) with a 19.05 (0.75 in) end mill. The one
    // ring runs 3.81 off the slot's middle (0.15 in), no wider slot fits a second ring inside.
    let tool = mill(19.05);
    let slot = slot_area(26.67, 40.0);
    let (moves, found) = wall_loops(&Solidcore, std::slice::from_ref(&slot), &walls_spec(1, false), &passes(), &tool, &FEEDS, Stop::NEVER).unwrap();
    let bottom = centres_at(&moves, -15.0);
    assert!(!bottom.is_empty());
    let r = 19.05 / 2.0;
    for c in &bottom {
        // On the ring: 3.81 from the slot's middle line (sides) or round the ends' centres.
        let off = if c.x.abs() <= 20.0 { c.y.abs() } else { ((c.x.abs() - 20.0).powi(2) + c.y.powi(2)).sqrt() };
        assert!((off - (26.67 / 2.0 - r)).abs() < 1e-6, "{c:?} {off}");
    }
    // The ramp goes down at 1 mm a lap: never steeper.
    let lap = 2.0 * 40.0 + std::f64::consts::TAU * (26.67 / 2.0 - r);
    let mut at = [f64::NAN; 3];
    for m in &moves {
        if matches!(m.kind, MoveKind::Linear | MoveKind::Arc { .. }) && at[2] > m.to[2] + 1e-9 && at[2] <= 0.0 + 1e-9 {
            // Along the move seen from above: an arc's length, a line's.
            let chord = ((m.to[0] - at[0]).powi(2) + (m.to[1] - at[1]).powi(2)).sqrt();
            let run = match &m.kind {
                MoveKind::Arc { center, .. } => {
                    let rad = ((at[0] - center[0]).powi(2) + (at[1] - center[1]).powi(2)).sqrt();
                    2.0 * rad * (chord / (2.0 * rad)).clamp(-1.0, 1.0).asin()
                }
                _ => chord,
            };
            assert!(run > 0.0 && (at[2] - m.to[2]) / run <= 1.0 / lap * (1.0 + 1e-6) + 1e-9, "{at:?} -> {:?}", m.to);
        }
        if !matches!(m.kind, MoveKind::Section { .. }) {
            at = m.to;
        }
    }
    // From solid the ring is a full-width cut over the stepover: named.
    assert!(found.iter().any(|f| matches!(f.kind, FindingKind::EngagementOverLimit { .. })), "{found:?}");
}

#[test]
fn a_wide_pocket_is_bored_in_rings_inside_out_never_past_its_walls_and_all_cleared() {
    use solidcraft_cam_toolpath::bore::wall_loops;
    use solidcraft_cam_toolpath::{Loop2, Region2, Seg2};
    use solidcraft_kernel::backend::Solidcore;
    // An L-shaped pocket, arms 30 wide, with a 10 mm end mill, stepover 4, two finishing
    // passes and a spring pass.
    let pts = [(0.0, 0.0), (80.0, 0.0), (80.0, 30.0), (30.0, 30.0), (30.0, 70.0), (0.0, 70.0)];
    let segs = (0..pts.len())
        .map(|i| {
            let (a, b) = (pts[i], pts[(i + 1) % pts.len()]);
            Seg2::Line { a: Vec2::new(a.0, a.1), b: Vec2::new(b.0, b.1) }
        })
        .collect();
    let pocket = Region2 { outer: Loop2 { segs }, holes: vec![] };
    let tool = mill(10.0);
    let (moves, _) = wall_loops(&Solidcore, std::slice::from_ref(&pocket), &walls_spec(2, true), &passes(), &tool, &FEEDS, Stop::NEVER).unwrap();
    let bottom = centres_at(&moves, -15.0);
    // At least the tool's radius from every wall, inside the pocket.
    let walls: Vec<(Vec2, Vec2)> =
        (0..pts.len()).map(|i| (Vec2::new(pts[i].0, pts[i].1), Vec2::new(pts[(i + 1) % pts.len()].0, pts[(i + 1) % pts.len()].1))).collect();
    let inside = |p: Vec2| {
        let in_floor = (p.x <= 80.0 && p.y <= 30.0) || (p.x <= 30.0 && p.y <= 70.0);
        in_floor
            && walls.iter().all(|(a, b)| {
                let (dx, dy) = (b.x - a.x, b.y - a.y);
                let t = (((p.x - a.x) * dx + (p.y - a.y) * dy) / (dx * dx + dy * dy)).clamp(0.0, 1.0);
                ((a.x + dx * t - p.x).powi(2) + (a.y + dy * t - p.y).powi(2)).sqrt() >= 5.0 - 1e-6
            })
    };
    for c in &bottom {
        assert!(inside(*c), "the tool's centre {c:?} is closer than its radius to a wall");
    }
    // Every floor point is under the tool at the bottom, but for the pocket's own corners (the
    // tool's radius leaves them round): sampled every 0.5 mm, 0.6 mm or more in from each wall.
    let mut missed = Vec::new();
    for i in 0..=160 {
        for j in 0..=140 {
            let p = Vec2::new(i as f64 * 0.5, j as f64 * 0.5);
            let in_floor = (p.x <= 80.0 && p.y <= 30.0) || (p.x <= 30.0 && p.y <= 70.0);
            let near_corner =
                [(0.0, 0.0), (80.0, 0.0), (80.0, 30.0), (30.0, 70.0), (0.0, 70.0)].iter().any(|c| (p.x - c.0).abs() < 1.6 && (p.y - c.1).abs() < 1.6);
            let off_walls = p.x >= 0.6 && p.y >= 0.6 && (p.x <= 79.4 || p.y > 30.0) && (p.y <= 29.4 || p.x <= 29.4) && p.y <= 69.4;
            if in_floor && !near_corner && off_walls && !bottom.iter().any(|c| ((c.x - p.x).powi(2) + (c.y - p.y).powi(2)).sqrt() <= 5.0 + 0.05) {
                missed.push(p);
            }
        }
    }
    assert!(missed.is_empty(), "{} floor points left, first {:?}", missed.len(), missed.first());
}

#[test]
fn a_slot_narrower_than_the_tool_is_left_out_with_a_note() {
    use solidcraft_cam_toolpath::bore::wall_loops;
    use solidcraft_kernel::backend::Solidcore;
    let (moves, found) = wall_loops(&Solidcore, &[slot_area(8.0, 30.0)], &walls_spec(1, false), &passes(), &mill(10.0), &FEEDS, Stop::NEVER).unwrap();
    assert!(moves.iter().all(|m| m.to[2] >= 0.0 - 1e-9), "{moves:?}");
    assert!(found.iter().any(|f| matches!(&f.kind, FindingKind::Note { .. })), "{found:?}");
}

#[test]
fn an_open_slot_is_entered_from_beside_the_stock_and_bored_out_through_its_mouth() {
    use solidcraft_cam_toolpath::Seg2;
    use solidcraft_cam_toolpath::bore::{OPEN_RUN_OUT, OpenSlot, open_slots};
    use solidcraft_kernel::backend::Solidcore;
    use solidcraft_math::prelude::*;
    // The trial part's slot in mm: 26.67 wide, open through the part's side at y = -12.7 and
    // round at y = 10.67; the stock's edge is 3.175 further out. The walls as the part's outline
    // runs (metal on their left): up the left side, round the end, down the right side.
    let (w, mouth_y, end_y) = (26.67, -12.7, 10.67);
    let h = w / 2.0;
    let c = end_y - h;
    let walls = vec![
        Seg2::Line { a: Vec2::new(-h, mouth_y), b: Vec2::new(-h, c) },
        Seg2::Arc { center: Vec2::new(0.0, c), radius: h, start: std::f64::consts::PI, sweep: -std::f64::consts::PI },
        Seg2::Line { a: Vec2::new(h, c), b: Vec2::new(h, mouth_y) },
    ];
    let slot = OpenSlot { walls, out: Vec2::new(0.0, -1.0), beyond: 3.175, bottom: None };
    let tool = mill(19.05);
    let r = 19.05 / 2.0;
    let area = slot.opened(r).unwrap();
    let (moves, found) = open_slots(&Solidcore, &[(area, slot.out)], &walls_spec(1, false), &passes(), &tool, &FEEDS, Stop::NEVER).unwrap();
    assert!(!found.iter().any(|f| matches!(f.kind, FindingKind::Note { .. })), "{found:?}");
    // The tool comes down beside the stock: its first feed move down starts past the stock's
    // edge by the radius and the run-out.
    let first = moves.windows(2).find(|m| m[1].kind == MoveKind::Linear && m[1].to[2] < m[0].to[2]).unwrap();
    assert!(first[0].to[1] <= mouth_y - 3.175 - r - OPEN_RUN_OUT + 1e-6, "{:?}", first[0].to);
    // At the bottom the centre never passes the walls, and every point of the slot's floor is
    // within the radius of it.
    let bottom = centres_at(&moves, -15.0);
    assert!(!bottom.is_empty());
    for q in &bottom {
        let off = if q.y <= c { q.x.abs() } else { q.dist(Vec2::new(0.0, c)) };
        assert!(off <= h - r + 1e-6, "{q:?} past the wall");
    }
    let mut left = Vec::new();
    for i in 0..=53 {
        for j in 0..=47 {
            let q = Vec2::new(-h + 0.5 * i as f64, mouth_y + 0.5 * j as f64);
            let inside = if q.y <= c { q.x.abs() < h } else { q.dist(Vec2::new(0.0, c)) < h };
            if inside && !bottom.iter().any(|b| b.dist(q) <= r + 0.01) {
                left.push(q);
            }
        }
    }
    assert!(left.is_empty(), "{} floor points uncut, first {:?}", left.len(), left.first());
}

/// A .625 x .375 deep counterbore picked with a 1 in through hole (Bill's check, 2026-12-23): each
/// is bored to its own bottom at the pitch asked for; with one bottom typed, all go to that.
#[test]
fn holes_of_one_operation_each_stop_at_their_own_bottom() {
    const IN: f64 = 25.4;
    let p = Passes { bottom: -IN, ..passes() };
    let lowest = |h: BoreHole, p: &Passes| {
        let (moves, _) = run(&[hole(0.5 * IN, None), h], &spec(true), p, &mill(8.0));
        let (all, mine) = moves.split_at(moves.iter().rposition(|m| matches!(m.kind, MoveKind::Section { .. })).unwrap());
        let low = |m: &[Move]| m.iter().map(|m| m.to[2] / IN).fold(f64::INFINITY, f64::min);
        for w in mine.windows(2).filter(|w| matches!(w[1].kind, MoveKind::Arc { .. })) {
            assert!(w[0].to[2] - w[1].to[2] <= 0.5 + 1e-9, "more than half the 1 mm pitch in half a turn");
        }
        [low(all), low(mine)]
    };
    let own = |z: Option<f64>| BoreHole { bottom: z, ..hole(0.625 * IN, None) };
    let near = |a: [f64; 2], b: [f64; 2]| assert!((a[0] - b[0]).abs() < 1e-9 && (a[1] - b[1]).abs() < 1e-9, "{a:?} not {b:?}");
    near(lowest(own(Some(-0.375 * IN)), &p), [-1.0, -0.375]);
    near(lowest(own(None), &p), [-1.0, -1.0]);
    // The stock to leave stays on each floor.
    near(lowest(own(Some(-0.375 * IN)), &Passes { axial_stock_to_leave: 0.01 * IN, ..p.clone() }), [-0.99, -0.365]);
    // One that ends over the operation's top is left out and said; the others are cut.
    let (moves, found) = run(&[own(Some(IN)), own(Some(-0.375 * IN))], &spec(true), &p, &mill(8.0));
    let alone = rings(&run(&[own(Some(-0.375 * IN))], &spec(true), &p, &mill(8.0)).0).len();
    assert!(rings(&moves).len() == alone && found.iter().any(|f| matches!(f.kind, FindingKind::Note { .. })), "{found:?}");
    // A drilled hole down to the counterbore's own floor counts as through it.
    let open = BoreHole { start_diameter: Some(12.0), start_bottom: Some(-0.375 * IN), ..own(Some(-0.375 * IN)) };
    assert!(passes_in(&open, &spec(true), &p, &mill(8.0)) < passes_in(&BoreHole { bottom: None, ..open }, &spec(true), &p, &mill(8.0)));
}

/// The way past a hole's end is nobody's typed depth: a tool that just reaches that end still bores
/// the hole, as far past it as it goes, and says what its corner leaves tight (Verify Vera).
#[test]
fn a_tool_too_short_to_go_past_the_end_still_bores_the_hole() {
    let p = passes();
    let through = BoreHole { bottom: Some(p.bottom - 1.0), past_end: 1.0, ..hole(30.0, None) };
    let long = |body_length: f64| Tool { body_length, corner_radius: 0.8, kind: ToolKind::BullNoseEndMill, ..mill(12.0) };
    let deep = p.top - p.bottom;
    let lowest = |tool: &Tool| {
        let (moves, findings) = run(&[through.clone()], &spec(true), &p, tool);
        let tight = findings.iter().find_map(|f| match &f.kind {
            FindingKind::Note { text, lengths } if text.contains("too short") => Some(lengths[0]),
            _ => None,
        });
        let lost = findings.iter().any(|f| matches!(f.kind, FindingKind::LeftUncut { .. }));
        (moves.iter().map(|m| m.to[2]).fold(f64::INFINITY, f64::min), tight, lost)
    };
    let near = |a: f64, b: f64| (a - b).abs() < 1e-9;
    let (z, tight, lost) = lowest(&long(deep + 5.0));
    assert!(near(z, p.bottom - 1.0) && tight.is_none() && !lost, "{z} {tight:?}");
    let (z, tight, lost) = lowest(&long(deep + 0.3));
    assert!(near(z, p.bottom - 0.3) && tight.is_some_and(|t| near(t, 0.5)) && !lost, "{z} {tight:?}");
    // Past it by the whole corner: nothing stays tight, nothing to say.
    let (z, tight, lost) = lowest(&long(deep + 0.9));
    assert!(near(z, p.bottom - 0.9) && tight.is_none() && !lost, "{z} {tight:?}");
    // Too short for the hole itself: left out in red, as before.
    assert!(lowest(&long(deep - 1.0)).2);
}

/// The number a form shows for "All" is the number of rings cut, spring pass left out.
#[test]
fn the_number_of_passes_told_is_the_number_cut() {
    for (diameter, open) in [(10.0, None), (30.0, None), (30.0, Some(12.0)), (30.0, Some(4.0)), (9.0, Some(9.0)), (30.0, Some(29.0))] {
        for finishing_passes in [1, 3] {
            for radial_passes in [None, Some(1), Some(2)] {
                let s = BoreSpec { finishing_passes, radial_passes, ..spec(true) };
                let h = hole(diameter, open);
                let (moves, _) = run(&[h], &s, &passes(), &mill(8.0));
                assert_eq!(
                    passes_in(&h, &s, &passes(), &mill(8.0)),
                    Some(rings(&moves).len()),
                    "{diameter} {open:?} {finishing_passes} {radial_passes:?}"
                );
            }
        }
    }
    assert_eq!(passes_in(&hole(6.0, None), &spec(true), &passes(), &mill(8.0)), None, "too narrow");
    assert_eq!(passes_in(&hole(30.0, None), &spec(false), &passes(), &mill(8.0)), None, "a boss");
}

/// A hole too wide for one ring from solid: the first helix is only as wide as saves no ring, so
/// the way down the middle stays short (SurfCAM row 236, .4331 through a half inch plate).
#[test]
fn the_first_helix_of_two_is_as_small_as_leaves_no_ring_more() {
    let radii = |diameter: f64, stepover: f64, tool: &Tool| {
        let p = Passes { stepover, ..passes() };
        rings(&run(&[hole(diameter, None)], &spec(true), &p, tool).0).iter().map(|r| r.0).collect::<Vec<f64>>()
    };
    let is = |got: &[f64], want: &[f64]| {
        assert!(got.len() == want.len() && got.iter().zip(want).all(|(a, b)| (a - b).abs() < 1e-6), "{got:?} not {want:?}")
    };
    // 3/16 end mill: half its radius out, .047 in, not .089; the wall's ring is .1228 out.
    is(&radii(11.00074, 7.62, &mill(4.7625)), &[1.190625, 3.11912]);
    // 10 mm in a 30 mm hole, 4 a step: widest edge 9.75, two more rings from it, so edge 7 does.
    is(&radii(30.0, 4.0, &mill(10.0)), &[2.5, 6.25, 10.0]);
    is(&radii(34.0, 4.0, &mill(10.0)), &[4.0, 8.0, 12.0]);
    // One ring that clears the hole is still one ring.
    is(&radii(19.0, 4.0, &mill(10.0)), &[4.5]);
}

/// Wear comp with lead arcs of the hole's own size, for a tool of diameter `d`.
fn wear(d: f64, lead_radius: f64) -> solidcraft_cam_toolpath::comp::Comp {
    let p = Passes { lead_radius, ..passes() };
    solidcraft_cam_toolpath::comp::Comp::of(solidcraft_cam_model::Compensation::Wear, &p, d / 2.0).unwrap()
}

/// Every compensated stretch: its side, where the straight on starts and ends, the same off, and
/// the moves between.
type Span = (solidcraft_cam_model::CompSide, [[f64; 3]; 2], [[f64; 3]; 2], Vec<Move>);
fn spans(moves: &[Move]) -> Vec<Span> {
    let before = |i: usize| moves[..i].iter().rev().find(|m| !m.kind.is_marker()).unwrap().to;
    solidcraft_cam_model::compensation_spans(moves)
        .unwrap()
        .iter()
        .map(|s| {
            let within = moves[s.lead_in + 1..s.lead_out].iter().filter(|m| !m.kind.is_marker()).cloned().collect();
            (s.side, [before(s.lead_in), moves[s.lead_in].to], [before(s.lead_out), moves[s.lead_out].to], within)
        })
        .collect()
}

fn flat_len([a, b]: [[f64; 3]; 2]) -> f64 {
    assert!((a[2] - b[2]).abs() < 1e-12, "a sloped lead: {a:?} {b:?}");
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2)).sqrt()
}

#[test]
fn only_the_wall_ring_is_compensated_on_level_leads_and_an_arc_bigger_than_the_tool() {
    use solidcraft_cam_model::CompSide;
    // A 40 mm hole, a 10 mm mill, from solid, a spring pass: the wall ring's centre runs at 15.
    // The arc is half that, 7.5, over the 5.1 a 5 mm radius tool needs.
    for (climb, side) in [(true, CompSide::Left), (false, CompSide::Right)] {
        let s = BoreSpec { climb, spring_pass: true, ..spec(true) };
        let (moves, findings) =
            bore(&[hole(40.0, None)], &s, &passes(), &mill(10.0), &FEEDS, Some(BoreComp::all(&wear(10.0, 0.0))), Stop::NEVER).unwrap();
        assert!(!findings.iter().any(|f| matches!(f.kind, FindingKind::Note { .. })), "{findings:?}");
        let found = spans(&moves);
        assert_eq!(found.len(), 2, "the wall ring and its spring pass, each on its own leads");
        for (at, on, off, within) in found {
            assert_eq!(at, side);
            assert!((flat_len(on) - 2.54).abs() < 1e-9 && (flat_len(off) - 2.54).abs() < 1e-9);
            assert!((on[1][2] - 0.0).abs() < 1e-12 && (off[0][2] + 15.0).abs() < 1e-12);
            // The straight starts inside what the ring opens, never past the tool's own orbit.
            assert!(dist(on[0]) <= 15.0 && dist(off[1]) <= 15.0);
            // The arc on, 30 half turns down, two flat, the arc off: whole turns only.
            assert_eq!(within.len(), 34);
            let mut from = on[1];
            for (i, m) in within.iter().enumerate() {
                let MoveKind::Arc { center, ccw, .. } = m.kind else { panic!("{m:?}") };
                assert_eq!(ccw, climb);
                let r = ((from[0] - center[0]).powi(2) + (from[1] - center[1]).powi(2)).sqrt();
                let lead = i == 0 || i == 33;
                assert!((r - if lead { 7.5 } else { 15.0 }).abs() < 1e-9, "{i}: {r}");
                assert!(!lead || (m.to[2] - from[2]).abs() < 1e-12, "a level lead arc");
                from = m.to;
            }
        }
        // Without its markers it is the bore Computer cuts: the same rings, to the same depth.
        let (plain, _) = run(&[hole(40.0, None)], &s, &passes(), &mill(10.0));
        let wall = |m: &[Move]| rings(m).into_iter().filter(|r| (r.0 - 15.0).abs() < 1e-9).map(|r| (r.2, r.3, r.4)).collect::<Vec<_>>();
        assert_eq!(wall(&moves), wall(&plain));
    }
}

#[test]
fn a_small_hole_is_entered_square_and_one_barely_bigger_than_the_tool_is_named() {
    use solidcraft_cam_model::comp_notes;
    let note = |f: &[solidcraft_cam_model::Finding]| {
        f.iter()
            .filter_map(|f| match &f.kind {
                FindingKind::Note { text, .. } => Some((text.clone(), f.at)),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let cut = |d: f64, lead: f64| {
        bore(&[hole(d, None)], &spec(true), &passes(), &mill(10.0), &FEEDS, Some(BoreComp::all(&wear(10.0, lead))), Stop::NEVER).unwrap()
    };
    // 16 mm: the centre runs at 3, inside the smallest arc for this tool, 5.1. Straight from it, 3.
    let (moves, findings) = cut(16.0, 0.0);
    let found = spans(&moves);
    assert_eq!(found.len(), 1);
    assert!((flat_len(found[0].1) - 3.0).abs() < 1e-9 && (flat_len(found[0].2) - 3.0).abs() < 1e-9);
    assert!(dist(found[0].1[0]) < 1e-9 && dist(found[0].2[1]) < 1e-9, "from the centre and back to it");
    assert_eq!(note(&findings), vec![(solidcraft_cam_toolpath::bore::SQUARE_LEAD.to_string(), [AT.x, AT.y, 0.0])]);
    // 15 mm: the centre runs at 2.5, under the shortest straight (2.54): cut as Computer, named.
    let (moves, findings) = cut(15.0, 0.0);
    assert!(!moves.iter().any(|m| m.kind.is_marker() && matches!(m.kind, MoveKind::Compensation { .. })));
    assert_eq!(note(&findings), vec![(comp_notes::NO_ROOM.to_string(), [AT.x, AT.y, 0.0])]);
    assert_eq!(rings(&moves), rings(&run(&[hole(15.0, None)], &spec(true), &passes(), &mill(10.0)).0));
    // The smallest arc for this tool, 5.1, and the 2.54 straight start inside the ring from a centre
    // radius of (7.64^2 + 5.1^2) / (2 x 7.64) = 5.522: a 21.1 mm hole has the arc, a 21 mm one not.
    // A lead radius asked for under the tool's is made that big: never one the control can't offset.
    let lead_arc = |moves: &[Move]| {
        let (_, on, _, within) = &spans(moves)[0];
        let MoveKind::Arc { center, .. } = within[0].kind else { panic!("{:?}", within[0]) };
        (flat_len(*on), ((on[1][0] - center[0]).powi(2) + (on[1][1] - center[1]).powi(2)).sqrt(), dist(on[0]))
    };
    for (d, lead) in [(21.1, 0.0), (21.1, 1.0), (30.0, 0.0), (40.0, 3.0)] {
        let (moves, findings) = cut(d, lead);
        let (straight, arc, start) = lead_arc(&moves);
        assert!((straight - 2.54).abs() < 1e-9 && (arc - 5.1).abs() < 1e-9 && start <= d / 2.0 - 5.0, "{d}: {straight} {arc} {start}");
        assert!(note(&findings).is_empty(), "{findings:?}");
    }
    let (moves, findings) = cut(21.0, 0.0);
    assert!((flat_len(spans(&moves)[0].1) - 5.5).abs() < 1e-9 && note(&findings).len() == 1);
    // Beside a core left standing there is no way to the middle.
    let s = BoreSpec { radial_passes: Some(1), ..spec(true) };
    let (moves, findings) =
        bore(&[hole(60.0, None)], &s, &passes(), &mill(10.0), &FEEDS, Some(BoreComp::all(&wear(10.0, 0.0))), Stop::NEVER).unwrap();
    assert!(spans(&moves).is_empty() && note(&findings).iter().any(|(t, _)| t == comp_notes::NO_ROOM), "{findings:?}");
}

#[test]
fn a_compensated_boss_is_entered_from_outside_its_stock() {
    // A 20 mm boss in 26 mm stock, a 10 mm mill: the wall ring's centre at 15, the leads clear of
    // 13 + 5 = 18 by the clearance, on an arc over the tool's radius.
    let (moves, findings) =
        bore(&[hole(20.0, Some(26.0))], &spec(false), &passes(), &mill(10.0), &FEEDS, Some(BoreComp::all(&wear(10.0, 0.0))), Stop::NEVER).unwrap();
    assert!(!findings.iter().any(|f| matches!(&f.kind, FindingKind::Note { text, .. } if text == solidcraft_cam_model::comp_notes::NO_ROOM)));
    let found = spans(&moves);
    assert_eq!(found.len(), 1);
    let (side, on, off, within) = &found[0];
    assert_eq!(*side, solidcraft_cam_model::CompSide::Left);
    assert!((flat_len(*on) - 2.54).abs() < 1e-9 && (flat_len(*off) - 2.54).abs() < 1e-9);
    assert!(dist(on[0]) >= 18.0 + LEAD_CLEARANCE - 1e-9 && dist(off[1]) >= 18.0 + LEAD_CLEARANCE - 1e-9);
    // Climb round a boss is clockwise, and no move goes inside the ring.
    assert!(within.iter().skip(1).take(within.len() - 2).all(|m| matches!(m.kind, MoveKind::Arc { ccw: false, .. })));
    assert!(within.iter().all(|m| dist(m.to) >= 15.0 - 1e-9));
}

/// The turn at the bottom of the wall ring, and of its spring pass, runs on past its start by the overlap,
/// once round at most, and comes off there along the wall. The rings before it close where they began.
#[test]
fn the_wall_ring_runs_on_past_where_it_started() {
    let full = |r: f64| std::f64::consts::TAU * r;
    for (internal, at) in [(true, hole(60.0, Some(30.0))), (true, hole(24.0, None)), (false, hole(20.0, Some(26.0)))] {
        let wall = if internal { at.diameter / 2.0 - 5.0 } else { at.diameter / 2.0 + 5.0 };
        for (comp, spring, climb) in [(false, false, true), (false, true, false), (true, false, false), (true, true, true)] {
            let what = format!("inside {internal}, {} wide, comp {comp}, spring {spring}, climb {climb}", at.diameter);
            let made = |overlap: f64| {
                let s = BoreSpec { spring_pass: spring, climb, ..spec(internal) };
                let wear = wear(10.0, 0.0);
                let comp = comp.then(|| BoreComp::all(&wear));
                bore(&[at], &s, &Passes { overlap, ..passes() }, &mill(10.0), &FEEDS, comp, Stop::NEVER).unwrap().0
            };
            let (plain, with, far) = (made(0.0), made(1.27), made(1e6));
            // How far each ring's centre goes round flat at the bottom, ring by ring, by its radius.
            let flat = |moves: &[Move]| {
                let mut out: Vec<(f64, f64)> = Vec::new();
                let mut on = false;
                for w in moves.iter().filter(|m| !m.kind.is_marker()).collect::<Vec<_>>().windows(2) {
                    let (from, to) = (w[0].to, w[1].to);
                    let MoveKind::Arc { center, ccw, .. } = w[1].kind else {
                        on = false;
                        continue;
                    };
                    let own = (center[0] - AT.x).abs() < 1e-9 && (center[1] - AT.y).abs() < 1e-9;
                    if !own || (from[2] + 15.0).abs() > 1e-9 || (to[2] + 15.0).abs() > 1e-9 {
                        on = false;
                        continue;
                    }
                    let a = |p: [f64; 3]| (p[1] - AT.y).atan2(p[0] - AT.x);
                    let mut turn = if ccw { a(to) - a(from) } else { a(from) - a(to) };
                    if turn < 1e-9 {
                        turn += std::f64::consts::TAU;
                    }
                    if !on {
                        out.push((dist(to), 0.0));
                    }
                    if let Some(o) = out.last_mut() {
                        o.1 += turn * dist(to);
                    }
                    on = true;
                }
                out
            };
            let (was, now, most) = (flat(&plain), flat(&with), flat(&far));
            assert!(!was.is_empty() && was.len() == now.len() && was.len() == most.len(), "{what}: {was:?} {now:?} {most:?}");
            for ((was, now), most) in was.iter().zip(&now).zip(&most) {
                let on_the_wall = (was.0 - wall).abs() < 1e-9;
                let (on, all) = if on_the_wall { (1.27, full(was.0)) } else { (0.0, 0.0) };
                assert!((was.1 - full(was.0)).abs() < 1e-6, "{what}: {was:?}");
                assert!((now.1 - was.1 - on).abs() < 1e-6, "{what}: {was:?} then {now:?}");
                assert!((most.1 - was.1 - all).abs() < 1e-6, "{what}: {was:?} then {most:?}");
            }
            // Never past the wall, and no kink where it comes off: the arc off starts along the ring.
            for moves in [&with, &far] {
                let past = centres_at(moves, -15.0).iter().map(|p| dist([p.x, p.y, 0.0])).fold(if internal { 0.0 } else { f64::INFINITY }, if internal { f64::max } else { f64::min });
                assert!((past - wall).abs() < 1e-6, "{what}: {past}");
                let real: Vec<&Move> = moves.iter().filter(|m| !m.kind.is_marker()).collect();
                for w in real.windows(3) {
                    let (MoveKind::Arc { center: c0, .. }, MoveKind::Arc { center: c1, .. }) = (&w[1].kind, &w[2].kind) else { continue };
                    let at = w[1].to;
                    let (a, b) = ([c0[0] - at[0], c0[1] - at[1]], [c1[0] - at[0], c1[1] - at[1]]);
                    let off = (a[0] * b[1] - a[1] * b[0]) / (a[0].hypot(a[1]) * b[0].hypot(b[1]));
                    assert!(off.abs() < 1e-6, "{what}: a kink at {at:?}");
                }
            }
        }
    }
}

/// A cone beside a round hole in one compensated operation: the hole's wall ring is compensated,
/// the cone is cut to the same moves as Computer's and named at its place, so the post and a probe
/// that corrects the tool know.
#[test]
fn a_cone_is_never_compensated_beside_a_hole_that_is() {
    use solidcraft_cam_model::{comp_left_off, comp_notes};
    let c = cone_hole(cone(45.0, 2.0), Some(6.0));
    let round = BoreHole { at: Vec2::new(AT.x + 60.0, AT.y), ..hole(20.0, None) };
    let comp = wear(4.0, 0.0);
    let cut = |holes: &[BoreHole], comp| bore(holes, &spec(true), &passes(), &ball(4.0), &FEEDS, comp, Stop::NEVER).unwrap();
    let named = |found: &[solidcraft_cam_model::Finding]| -> Vec<[f64; 3]> {
        found.iter().filter(|f| matches!(&f.kind, FindingKind::Note { text, .. } if text == comp_notes::CONE)).map(|f| f.at).collect()
    };
    let (_, found) = cut(&[c, round], None);
    assert!(named(&found).is_empty() && !comp_left_off(&found), "{found:?}");
    let (both, found) = cut(&[c, round], Some(BoreComp::all(&comp)));
    assert_eq!(named(&found), [[AT.x, AT.y, passes().top]]);
    assert!(comp_left_off(&found));
    let on = spans(&both);
    assert_eq!(on.len(), 1);
    assert!((on[0].1[1][0] - round.at.x).abs() < 10.0, "{:?}", on[0].1);
    let (alone, found) = cut(&[c], Some(BoreComp::all(&comp)));
    assert_eq!((&alone, named(&found).len()), (&cut(&[c], None).0, 1));
    // A cone the tool can't go down isn't cut, so nothing says how it was.
    let (moves, found) = bore(&[c], &spec(true), &passes(), &ball(15.0), &FEEDS, Some(BoreComp::all(&wear(15.0, 0.0))), Stop::NEVER).unwrap();
    assert!(moves.is_empty() && named(&found).is_empty() && !comp_left_off(&found), "{found:?}");
}
/// A cone 10 mm across at height 0, its wall leaning `lean` degrees from upright, `depth` deep.
fn cone(lean: f64, depth: f64) -> Cone {
    Cone { top_diameter: 10.0, bottom_diameter: 10.0 - 2.0 * depth * lean.to_radians().tan(), top: 0.0, bottom: -depth, reach: None }
}

fn cone_hole(c: Cone, open: Option<f64>) -> BoreHole {
    BoreHole { cone: Some(c), ..hole(c.top_diameter, open) }
}

fn ball(diameter: f64) -> Tool {
    Tool { kind: ToolKind::BallEndMill, corner_radius: 0.0, ..mill(diameter) }
}

fn bull(diameter: f64, corner_radius: f64) -> Tool {
    Tool { kind: ToolKind::BullNoseEndMill, corner_radius, ..mill(diameter) }
}

/// The path's points in order, arcs and lines both sampled finely, with whether each is at feed.
fn sampled(moves: &[Move]) -> Vec<([f64; 3], bool)> {
    let mut out: Vec<([f64; 3], bool)> = Vec::new();
    let mut at: Option<[f64; 3]> = None;
    for m in moves {
        let feed = !matches!(m.kind, MoveKind::Rapid);
        if let Some(q) = at {
            match &m.kind {
                MoveKind::Section { .. } => continue,
                MoveKind::Arc { center, ccw, .. } => {
                    let (a0, a1) = ((q[1] - center[1]).atan2(q[0] - center[0]), (m.to[1] - center[1]).atan2(m.to[0] - center[0]));
                    let full = 2.0 * std::f64::consts::PI;
                    let sweep = if *ccw { (a1 - a0).rem_euclid(full) } else { -(a0 - a1).rem_euclid(full) };
                    let r = (q[0] - center[0]).hypot(q[1] - center[1]);
                    for i in 1..=64 {
                        let t = f64::from(i) / 64.0;
                        let a = a0 + sweep * t;
                        out.push(([center[0] + r * a.cos(), center[1] + r * a.sin(), q[2] + (m.to[2] - q[2]) * t], feed));
                    }
                }
                _ => {
                    for i in 1..=4 {
                        let t = f64::from(i) / 4.0;
                        out.push(([0, 1, 2].map(|k| q[k] + (m.to[k] - q[k]) * t), feed));
                    }
                }
            }
        }
        if !matches!(m.kind, MoveKind::Section { .. }) {
            at = Some(m.to);
        }
    }
    out
}

/// How far the tool, tip at `p`, stands off the cone's wall carried on both ways (mm; negative:
/// in the part), and the height it is nearest at. A ball or bull nose touches a cone round its own
/// axis with the corner circle straight out from the hole's axis: the distance from that circle's
/// middle to the wall's line, less the corner.
fn off_cone(p: [f64; 3], c: &Cone, tool: &Tool) -> (f64, f64) {
    let r = tool.diameter / 2.0;
    let corner = if tool.kind == ToolKind::BallEndMill { r } else { tool.corner_radius };
    let lean = (c.top_diameter - c.bottom_diameter) / 2.0 / (c.top - c.bottom);
    let (cos, sin) = (1.0 / (1.0 + lean * lean).sqrt(), lean / (1.0 + lean * lean).sqrt());
    let out = (p[0] - AT.x).hypot(p[1] - AT.y) + r - corner;
    let z = p[2] + corner;
    let wall = c.top_diameter / 2.0 + lean * (z - c.top);
    let d = (wall - out) * cos;
    (d - corner, z - d * sin)
}

/// 45 and 30 degree walls, a ball and a bull nose, wall to wall within the cusp and the lines'
/// .0002 in, and never past it: one lift for the hole, and no core.
#[test]
fn a_cone_is_cut_to_its_wall_and_never_past_it() {
    for (lean, depth) in [(45.0, 2.0), (30.0, 3.0)] {
        for tool in [ball(4.0), bull(4.0, 0.5)] {
            let c = cone(lean, depth);
            let s = BoreSpec { pitch: None, ..spec(true) };
            let (moves, found) = run(&[cone_hole(c, Some(c.bottom_diameter))], &s, &passes(), &tool);
            let at = sampled(&moves);
            let low = at.iter().map(|(p, _)| off_cone(*p, &c, &tool).0).fold(f64::INFINITY, f64::min);
            assert!(low > -1e-9, "{lean} {:?}: {low} into the wall", tool.kind);
            // The tip goes as deep as touching the bottom edge puts it: the corner's middle is
            // `corner` along the wall's normal, so `corner sin` up, and the tip `corner` under it.
            let corner = if tool.kind == ToolKind::BallEndMill { 2.0 } else { 0.5 };
            let deepest = at.iter().map(|(p, _)| p[2]).fold(f64::INFINITY, f64::min);
            assert!((deepest - (c.bottom - corner * (1.0 - lean.to_radians().sin()))).abs() < 1e-9, "{lean}: {deepest}");
            // The heights the wall is touched at, all the way round: within the tolerance of the
            // wall, no two a turn apart further than leaves the cusp between them.
            let pitch = cusp_pitch(corner, DEFAULT_CUSP, lean.to_radians().cos());
            for side in 0..8 {
                let mut touched: Vec<f64> = at
                    .iter()
                    .filter(|(p, feed)| {
                        let a = (p[1] - AT.y).atan2(p[0] - AT.x).rem_euclid(2.0 * std::f64::consts::PI);
                        *feed && (a / (std::f64::consts::PI / 4.0) - f64::from(side)).abs() < 0.2
                    })
                    .map(|(p, _)| off_cone(*p, &c, &tool))
                    .filter(|(d, _)| *d <= SPIRAL_TOLERANCE + 1e-9)
                    .map(|(_, z)| z)
                    .collect();
                touched.sort_by(f64::total_cmp);
                // Down to the bottom edge. Stepping off level, the tool's nearest point runs down the
                // wall by up to the tolerance while it is still that near it, cutting nothing.
                assert!((c.bottom - SPIRAL_TOLERANCE..=c.bottom + 1e-6).contains(&touched[0]), "{lean}: down to the bottom, {}", touched[0]);
                assert!(touched[touched.len() - 1] > c.top - pitch - 1e-6, "{lean}: up to the top");
                let gap = touched.windows(2).map(|w| w[1] - w[0]).fold(0.0, f64::max);
                assert!(gap <= pitch + 1e-6, "{lean} {side}: {gap} apart, {pitch} asked");
            }
            assert!(!found.iter().any(|f| matches!(f.kind, FindingKind::CoreLeft { .. } | FindingKind::Note { .. })), "{found:?}");
            let lifts = moves.windows(2).filter(|w| matches!(w[1].kind, MoveKind::Rapid) && w[1].to[2] > w[0].to[2] + 1e-9).count();
            assert!(lifts <= 2, "up to retract and clearance once: {lifts}");
        }
    }
}

/// The default pitch on a 1/4 ball and a 45 degree wall: 2 sqrt(.001 (.25 - .001)) = .03156 in
/// down the slope, .0223 in down Z.
#[test]
fn a_cones_default_pitch_leaves_a_thou() {
    let z = cusp_pitch(3.175, DEFAULT_CUSP, std::f64::consts::FRAC_1_SQRT_2) / 25.4;
    assert!((z - 0.022_315).abs() < 1e-5, "{z}");
}

/// A cone to a point: the tool's middle would reach the axis before its bottom, so it stops there
/// and says how much is left; what it can't cut at all is left out by name.
#[test]
fn a_cone_too_small_at_its_bottom_is_stopped_at_and_said() {
    let c = cone(45.0, 5.0);
    let (moves, found) = run(&[cone_hole(c, None)], &spec(true), &passes(), &ball(4.0));
    // The 2 mm corner's middle is on the axis 2 / sin 45 over the point; it touches 1 / sin 45
    // of that back down the wall: 2 sin 45 = 1.414 up from the point (0.01 more for the orbit).
    let left = 2.0 * std::f64::consts::FRAC_1_SQRT_2 + 0.01;
    assert!(
        found
            .iter()
            .any(|f| matches!(&f.kind, FindingKind::Note { text, lengths } if text.contains("too small") && (lengths[0] - left).abs() < 1e-9)),
        "{found:?}"
    );
    assert!(sampled(&moves).iter().all(|(p, _)| off_cone(*p, &c, &ball(4.0)).0 > -1e-9));
    // An 11 mm ball never fits.
    let (moves, found) = run(&[cone_hole(c, None)], &spec(true), &passes(), &ball(15.0));
    assert!(moves.is_empty() && found.iter().any(|f| matches!(f.kind, FindingKind::TooNarrow { .. })), "{found:?}");
    // A flat end mill, an upside-down cone, a boss.
    let (moves, found) = run(&[cone_hole(cone(45.0, 2.0), None)], &spec(true), &passes(), &mill(4.0));
    assert!(moves.is_empty() && matches!(&found[0].kind, FindingKind::Note { text, .. } if text.contains("ball or bull")), "{found:?}");
    let under = Cone { top_diameter: 6.0, bottom_diameter: 10.0, ..cone(45.0, 2.0) };
    let (moves, found) = run(&[cone_hole(under, None)], &spec(true), &passes(), &ball(4.0));
    assert!(moves.is_empty() && found.len() == 1, "{found:?}");
}

/// A floor under the bottom edge (the reach read from the part) stops the tool above it.
#[test]
fn a_floor_under_a_cone_is_not_cut() {
    // Floor at -2, the cone's own bottom: a 4 mm ball's tip is 2 (1 - sin 45) = 0.586 under
    // where it touches, so it stops touching at -1.414.
    let low = -2.0 + 2.0 * (1.0 - std::f64::consts::FRAC_1_SQRT_2);
    let c = Cone { reach: Some((low, 0.0)), ..cone(45.0, 2.0) };
    let (moves, found) = run(&[cone_hole(c, Some(6.0))], &spec(true), &passes(), &ball(4.0));
    let deepest = moves.iter().map(|m| m.to[2]).fold(f64::INFINITY, f64::min);
    assert!((deepest + 2.0).abs() < 1e-9, "{deepest}");
    assert!(found.iter().any(|f| matches!(&f.kind, FindingKind::Note { text, .. } if text.contains("under this cone"))), "{found:?}");
}

/// From solid: cleared whole from the middle out, or with a number of passes, round a core that
/// is named, never crossing it, and no rapid below the top.
#[test]
fn a_cone_in_solid_is_cleared_or_its_core_is_named() {
    let c = cone(45.0, 2.0);
    let p = Passes { stepover: 1.0, ..passes() };
    let (moves, found) = run(&[cone_hole(c, None)], &spec(true), &p, &ball(4.0));
    assert!(!found.iter().any(|f| matches!(f.kind, FindingKind::CoreLeft { .. })), "{found:?}");
    let first = sampled(&moves).iter().find(|(q, feed)| *feed && q[2] < -0.1).map(|(q, _)| (q[0] - AT.x).hypot(q[1] - AT.y));
    assert!(first.is_some_and(|rc| rc < 2.0), "the first ring cuts the centre: {first:?}");
    let big = Cone { top_diameter: 30.0, bottom_diameter: 26.0, ..c };
    let one = BoreSpec { radial_passes: Some(1), ..spec(true) };
    let (moves, found) = run(&[cone_hole(big, None)], &one, &p, &ball(4.0));
    // The middle goes round at 15 - 2 cos 45 = 13.586, its edge in to 11.586.
    let core = 2.0 * (15.0 - 2.0 * std::f64::consts::FRAC_1_SQRT_2 - 2.0);
    assert!(found.iter().any(|f| matches!(f.kind, FindingKind::CoreLeft { diameter, loose: true } if (diameter - core).abs() < 1e-9)), "{found:?}");
    for (q, feed) in sampled(&moves) {
        if q[2] < -1e-9 {
            assert!(feed, "a rapid at {q:?}");
            // Off the wall by at most the lead's .010 in, on top of the spiral's own way in.
            assert!((q[0] - AT.x).hypot(q[1] - AT.y) > 13.586 - 2.0 - 0.6, "{q:?}");
        }
    }
}

/// Stock to leave stands off the wall square to it; hostile numbers never panic.
#[test]
fn a_cones_stock_is_left_square_and_hostile_cones_never_panic() {
    let c = cone(45.0, 2.0);
    let p = Passes { radial_stock_to_leave: 0.2, axial_stock_to_leave: 0.2, ..passes() };
    let (moves, _) = run(&[cone_hole(c, Some(6.0))], &spec(true), &p, &ball(3.0));
    let low = sampled(&moves).iter().map(|(q, _)| off_cone(*q, &c, &ball(3.0)).0).fold(f64::INFINITY, f64::min);
    assert!((low - 0.4 * std::f64::consts::FRAC_1_SQRT_2).abs() < 1e-9, "{low}");
    for v in [f64::NAN, f64::INFINITY, 0.0, -1.0, 1e300, 1e-300] {
        for bad in [
            Cone { top_diameter: v, ..c },
            Cone { bottom_diameter: v, ..c },
            Cone { top: v, ..c },
            Cone { bottom: v, ..c },
            Cone { reach: Some((v, v)), ..c },
        ] {
            for s in [spec(true), BoreSpec { pitch: None, finishing_passes: 3, ..spec(true) }] {
                let _ = bore(&[BoreHole { diameter: 10.0, ..cone_hole(bad, Some(v)) }], &s, &passes(), &ball(4.0), &FEEDS, None, Stop::NEVER);
            }
        }
    }
}

/// Whether an earlier toolpath gets down to a bore's bottom on its centre: what tells a core that
/// stays put from one that drops loose when the hole is bored from both sides.
#[test]
fn an_earlier_toolpath_reaches_a_bore_s_bottom_only_near_its_centre_and_as_deep() {
    use solidcraft_cam_model::{DrillCycle, ManualAction};
    use solidcraft_cam_toolpath::bore::reaches;
    let at = |z: f64| [AT.x, AT.y, z];
    // One pass 10 deep in a 30 mm hole with a 10 mm mill.
    let mut p = passes();
    p.bottom = -10.0;
    let (ring, _) = run(&[hole(30.0, None)], &BoreSpec { radial_passes: Some(1), ..spec(true) }, &p, &mill(10.0));
    assert!(reaches(&ring, 5.0, at(-10.0), 15.0) && reaches(&ring, 5.0, at(-9.0), 15.0));
    assert!(!reaches(&ring, 5.0, at(-11.0), 15.0), "1 mm is left under it");
    // The same ring beside a hole 40 mm away.
    assert!(!reaches(&ring, 5.0, [AT.x + 40.0, AT.y, -5.0], 15.0));
    // The ring alone never crosses the middle: a 5 mm hole there is not touched.
    assert!(!reaches(&ring, 5.0, at(-5.0), 2.5));
    let drill = |x: f64| {
        vec![Move { kind: MoveKind::Cycle { cycle: DrillCycle::Drill { dwell_s: 0.0 }, depth: 12.0, retract: 2.0 }, ..Move::rapid([x, AT.y, 0.0]) }]
    };
    assert!(reaches(&drill(AT.x), 2.0, at(-12.0), 4.0) && !reaches(&drill(AT.x), 2.0, at(-12.5), 4.0));
    assert!(!reaches(&drill(AT.x + 7.0), 2.0, at(-5.0), 4.0));
    // A straight cut passing over between its ends.
    let across = [Move::rapid([AT.x - 50.0, AT.y + 3.0, -6.0]), Move::rapid([AT.x + 50.0, AT.y + 3.0, -6.0])];
    assert!(reaches(&across, 2.0, at(-6.0), 4.0) && !reaches(&across, 0.5, at(-6.0), 2.0));
    // Typed code can cut anywhere; a stop cuts nothing; a tilted tool isn't read.
    let manual = |action| [Move { kind: MoveKind::Manual { action }, ..Move::rapid(at(0.0)) }];
    assert!(reaches(&manual(ManualAction::PassThrough { lines: vec!["G1 Z-1.".into()] }), 5.0, at(-50.0), 1.0));
    assert!(!reaches(&manual(ManualAction::OptionalStop), 5.0, at(0.0), 1.0));
    assert!(reaches(&[Move { axis: [1.0, 0.0, 0.0], ..Move::rapid(at(9.0)) }], 1.0, at(-50.0), 1.0));
    assert!(!reaches(&[], 5.0, at(0.0), 1.0));
}

#[test]
fn a_ball_sweeps_past_the_edge_of_the_countersink_it_touches() {
    const IN: f64 = 25.4;
    // .42 in across at the top, 45 degrees.
    let c = Cone { top_diameter: 0.42 * IN, bottom_diameter: 0.26 * IN, top: 0.0, bottom: -0.08 * IN, reach: None };
    let past = |corner: f64| (0.21 + corner * (1.0 - std::f64::consts::FRAC_1_SQRT_2)) * IN;
    assert!((swept_radius(&c, &ball(0.25 * IN)) - past(0.125)).abs() < 1e-9);
    // A bull nose sticks out by its corner only; a square end mill touches no cone.
    let bull = Tool { kind: ToolKind::BullNoseEndMill, corner_radius: 0.03 * IN, ..mill(0.25 * IN) };
    assert!((swept_radius(&c, &bull) - past(0.03)).abs() < 1e-9);
    assert_eq!(swept_radius(&c, &mill(0.25 * IN)), 0.21 * IN);
}
