//! Thread milling: the direction table, the axial steps, coverage of every start, the lead arcs,
//! the radial passes, the feed at the cutting edge, and what is refused or reported. Expected
//! values are worked from the plan (`cam-plan/Plan - Thread milling (2026-12-06).md`) in each
//! comment.

use solidcraft_cam_model::{CompSide, Coolant, FindingKind, Move, MoveKind, ThreadDirection, ThreadFeed, ThreadHand, Tool, ToolKind, comp_notes};
use solidcraft_cam_toolpath::thread::{
    EXTERNAL_DEPTH_PER_PITCH, INTERNAL_DEPTH_PER_PITCH, LEAD_CLEARANCE, Run, ThreadComp, ThreadHeights, ThreadSpec, orbit, pass_radius, runs,
    step_slots, step_slots_up, thread_mill,
};
use solidcraft_cam_toolpath::{Feeds, Stop, ThreadHole, ToolpathError, Vec2};
use std::f64::consts::TAU;

const FEEDS: Feeds =
    Feeds { spindle_rpm: 6000.0, cutting: 400.0, plunge: 200.0, ramp: 200.0, coolant: Coolant::Flood, feed_plane: None, light_cuts: 1.5, both_ways: false, link: None };
const HEIGHTS: ThreadHeights = ThreadHeights { retract_above: 2.5, clearance: 15.0 };

fn mill(diameter: f64, teeth: u32, pitch: Option<f64>) -> Tool {
    Tool {
        id: "tm".into(),
        number: 7,
        length_offset: 7,
        diameter_offset: 7,
        kind: ToolKind::ThreadMill,
        description: "thread mill".into(),
        vendor: None,
        product_id: None,
        diameter,
        corner_radius: 0.0,
        tip_angle: None,
        flute_length: 20.0,
        shoulder_length: 20.0,
        body_length: 40.0,
        overall_length: 70.0,
        shaft_diameter: diameter,
        neck_diameter: None,
        shaft: Vec::new(),
        taper_angle: None,
        flutes: 3,
        thread_pitch: pitch,
        thread_teeth: Some(teeth),
        centre_cutting: None,
        profile_angle: Some(60f64.to_radians()),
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

fn spec(internal: bool, pitch: f64) -> ThreadSpec {
    ThreadSpec {
        internal,
        pitch,
        hand: ThreadHand::Right,
        starts: 1,
        major_diameter: None,
        thread_depth: None,
        top: None,
        bottom: None,
        teeth_per_step: None,
        radial_passes: 1,
        spring_pass: false,
        direction: ThreadDirection::Climb,
        feed_at: ThreadFeed::CuttingEdge,
    }
}

/// A drilled hole (or a boss) at (20, 10), top at Z 0.
fn hole(diameter: f64, depth: f64) -> ThreadHole {
    ThreadHole { at: Vec2::new(20.0, 10.0), top: 0.0, depth, diameter }
}

/// One pass round the hole: its radius, start and end Z, the angle it starts at about the hole
/// and how far it turns (radians, counter-clockwise positive), and its feed.
#[derive(Debug)]
struct Orbit {
    r: f64,
    z_from: f64,
    z_to: f64,
    a0: f64,
    sweep: f64,
    ccw: bool,
    feed: f64,
}

/// The passes: runs of arcs about the hole's centre (lead arcs have other centres).
fn orbits(moves: &[Move], at: Vec2) -> Vec<Orbit> {
    let mut out: Vec<Orbit> = Vec::new();
    let mut open = false;
    for (i, m) in moves.iter().enumerate() {
        let MoveKind::Arc { center, ccw, .. } = m.kind else {
            open = false;
            continue;
        };
        if (center[0] - at.x).abs() > 1e-9 || (center[1] - at.y).abs() > 1e-9 {
            open = false;
            continue;
        }
        let from = moves[i - 1].to;
        let a_from = (from[1] - at.y).atan2(from[0] - at.x);
        let a_to = (m.to[1] - at.y).atan2(m.to[0] - at.x);
        let mut sweep = (a_to - a_from).rem_euclid(TAU);
        if !ccw {
            sweep -= TAU;
        }
        if sweep.abs() < 1e-9 {
            sweep = if ccw { TAU } else { -TAU };
        }
        let r = ((m.to[0] - at.x).powi(2) + (m.to[1] - at.y).powi(2)).sqrt();
        match out.last_mut() {
            Some(o) if open => {
                o.z_to = m.to[2];
                o.sweep += sweep;
            }
            _ => out.push(Orbit { r, z_from: from[2], z_to: m.to[2], a0: a_from, sweep, ccw, feed: m.feed }),
        }
        open = true;
    }
    out
}

/// The toolpath and its findings, less the feed note every thread carries
/// ([`the_feed_at_the_other_place_is_named_once_a_size`]) and the note that a defaulted major was
/// assumed (most specs here leave the major out; [`a_hole_with_no_major_given_names_the_major_it_assumed`] checks it).
fn run(holes: &[ThreadHole], s: &ThreadSpec, tool: &Tool) -> (Vec<Move>, Vec<solidcraft_cam_model::Finding>) {
    let (moves, mut findings) = thread_mill(holes, s, tool, &FEEDS, HEIGHTS, None, Stop::NEVER).expect("toolpath");
    findings.retain(|f| !assumed_major(f) && !feed_said(f));
    (moves, findings)
}

fn assumed_major(f: &solidcraft_cam_model::Finding) -> bool {
    matches!(&f.kind, FindingKind::Note { text, .. } if text.contains("tap drill"))
}

fn feed_said(f: &solidcraft_cam_model::Finding) -> bool {
    matches!(&f.kind, FindingKind::Note { text, .. } if text.contains("a minute"))
}

#[test]
fn a_hole_with_no_major_given_names_the_major_it_assumed() {
    // M12x1.5 drilled 10.4 with no major: the major is 10.4 + 2 x 0.5413 x 1.5, named once on
    // each hole at its top (Verify Vera on #437: a hole modelled at 12 would be cut oversize).
    let holes = [hole(10.4, 12.0), ThreadHole { at: Vec2::new(50.0, 10.0), ..hole(10.4, 12.0) }];
    let s = spec(true, 1.5);
    let (_, findings) = thread_mill(&holes, &s, &mill(6.0, 1, None), &FEEDS, HEIGHTS, None, Stop::NEVER).unwrap();
    let notes: Vec<_> = findings.iter().filter(|f| assumed_major(f)).collect();
    assert_eq!(notes.len(), 2, "{findings:?}");
    for (f, h) in notes.iter().zip(&holes) {
        let FindingKind::Note { lengths, .. } = &f.kind else { unreachable!() };
        assert!((lengths[0] - (10.4 + 2.0 * 0.5413 * 1.5)).abs() < 1e-9 && f.at == [h.at.x, h.at.y, 0.0], "{f:?}");
    }
    // A major given, or an outside thread (the boss is its major): nothing said.
    let given = ThreadSpec { major_diameter: Some(12.0), ..s };
    assert!(thread_mill(&holes, &given, &mill(6.0, 1, None), &FEEDS, HEIGHTS, None, Stop::NEVER).unwrap().1.iter().all(feed_said));
    let boss = thread_mill(&[hole(12.0, 12.0)], &spec(false, 1.5), &mill(6.0, 1, None), &FEEDS, HEIGHTS, None, Stop::NEVER).unwrap().1;
    assert!(!boss.iter().any(assumed_major), "{boss:?}");
}

#[test]
fn the_eight_directions_keep_the_hand() {
    // The plan's table: internal RH climb G03 up, conventional G02 down; internal LH climb G03
    // down, conventional G02 up; external RH climb G02 down, conventional G03 up; external LH
    // climb G02 up, conventional G03 down.
    let table = [
        (true, ThreadHand::Right, ThreadDirection::Climb, true, true),
        (true, ThreadHand::Right, ThreadDirection::Conventional, false, false),
        (true, ThreadHand::Left, ThreadDirection::Climb, true, false),
        (true, ThreadHand::Left, ThreadDirection::Conventional, false, true),
        (false, ThreadHand::Right, ThreadDirection::Climb, false, false),
        (false, ThreadHand::Right, ThreadDirection::Conventional, true, true),
        (false, ThreadHand::Left, ThreadDirection::Climb, false, true),
        (false, ThreadHand::Left, ThreadDirection::Conventional, true, false),
    ];
    for (internal, hand, direction, ccw, up) in table {
        assert_eq!(orbit(internal, hand, direction), (ccw, up), "{internal} {hand:?} {direction:?}");
        let mut s = spec(internal, 1.5);
        (s.hand, s.direction) = (hand, direction);
        let h = hole(if internal { 10.4 } else { 12.0 }, 12.0);
        let (moves, findings) = run(&[h], &s, &mill(6.0, 1, None));
        assert!(findings.is_empty());
        let o = orbits(&moves, h.at);
        assert!(!o.is_empty());
        for o in &o {
            assert_eq!(o.ccw, ccw);
            // The groove the tooth traces: rising counter-clockwise is a right-hand helix.
            let right_hand = (o.z_to > o.z_from) == o.ccw;
            assert_eq!(right_hand, hand == ThreadHand::Right, "{internal} {hand:?} {direction:?}");
            assert!(((o.z_to - o.z_from).abs() - 1.5 * o.sweep.abs() / TAU).abs() < 1e-9, "one lead per orbit");
        }
    }
}

#[test]
fn steps_are_slots_over_teeth_per_step() {
    // M12x1.5 in a 10.4 mm hole 15 deep: base = -15 + 1.5/8 = -14.8125, slots =
    // ceil(14.8125 / 1.5) = 10. A 3-tooth mill: ceil(10/3) = 4 steps. Using all three teeth
    // they run the way the orbit goes (up: 0, 3, 6, 7); using fewer, from the top down.
    assert_eq!(step_slots(10, 3), vec![7, 4, 1, 0]);
    assert_eq!(step_slots_up(10, 3), vec![0, 3, 6, 7]);
    assert_eq!(step_slots(10, 1).len(), 10);
    assert_eq!(step_slots(10, 5), vec![5, 0]);
    assert_eq!(step_slots(2, 5), vec![0]);
    assert_eq!(step_slots_up(2, 5), vec![0]);
    let step = |slot| Run { slot, back: 0, turns: 1 };
    assert_eq!(runs(10, 1, 3, 3, true), vec![step(0), step(3), step(6), step(7)]);
    assert_eq!(runs(10, 1, 3, 3, false), vec![step(7), step(6), step(3), step(0)]);
    assert_eq!(runs(10, 1, 3, 2, true), vec![step(8), step(6), step(4), step(2), step(0)]);
    // Three starts: after the slot-0 step, the bottom pieces of starts 2 and 1.
    let piece = |s| Run { slot: s, back: s, turns: 0 };
    assert_eq!(runs(10, 3, 3, 2, true), vec![step(8), step(6), step(4), step(2), step(0), piece(2), piece(1)]);
    // A one-tooth mill cuts each start in one run from base: 10 slots, 3 starts: start s from
    // s/3 of a turn before slot s, then 4, 3 and 3 turns.
    assert_eq!(
        runs(10, 3, 1, 1, true),
        vec![Run { slot: 0, back: 0, turns: 4 }, Run { slot: 1, back: 1, turns: 3 }, Run { slot: 2, back: 2, turns: 3 }]
    );
    let h = hole(10.4, 15.0);
    let base = -15.0 + 1.5 / 8.0;
    for (m, steps) in [(None, 4), (Some(3), 4), (Some(2), 5), (Some(1), 10)] {
        let mut s = spec(true, 1.5);
        s.teeth_per_step = m;
        let (moves, _) = run(&[h], &s, &mill(8.0, 3, Some(1.5)));
        let o = orbits(&moves, h.at);
        assert_eq!(o.len(), steps, "{m:?}");
        let lows: Vec<f64> = o.iter().map(|o| (o.z_from.min(o.z_to) - base) / 1.5).collect();
        // Every step's tip sits on a slot, the lowest at slot 0 and none above slot 10 - m.
        let highest = 10.0 - f64::from(m.unwrap_or(3));
        assert!(lows.iter().all(|j| (j - j.round()).abs() < 1e-9 && *j >= -1e-9 && *j <= highest + 1e-9), "{lows:?}");
        assert!(lows.iter().any(|j| j.abs() < 1e-9));
        // Fewer teeth than the tool has: from the top down; all of them: up, as the orbit goes.
        let down = lows.windows(2).all(|w| w[1] < w[0]);
        assert_eq!(down, matches!(m, Some(1) | Some(2)), "{m:?}: {lows:?}");
    }
}

/// Whether a tooth crest of some full-depth pass goes through the groove point at angle `a`
/// and height `z`: a pass at angle `phi` (within its turn) has its tip at its start Z plus the
/// lead's share of the turn, and tooth `i` is `i` pitches above it.
fn crest_at(o: &[Orbit], a: f64, z: f64, lead: f64, pitch: f64, teeth: usize) -> bool {
    o.iter().any(|o| {
        let dir = o.sweep.signum();
        let rise_per_rad = (o.z_to - o.z_from) / o.sweep.abs();
        // Every turn the pass makes through angle a.
        let first = (dir * (a - o.a0)).rem_euclid(TAU);
        // At the pass's own start angle (to rounding), from its start.
        let mut t = if TAU - first < 1e-9 { 0.0 } else { first };
        while t <= o.sweep.abs() + 1e-9 {
            let tip = o.z_from + rise_per_rad * t;
            if (0..teeth).any(|i| (tip + i as f64 * pitch - z).abs() < 1e-6) {
                return true;
            }
            t += TAU;
        }
        let _ = lead;
        false
    })
}

#[test]
fn every_start_is_cut_from_the_bottom_turn_to_the_top() {
    // A 3-start right-hand thread, pitch 1 (lead 3), 12 mm long in a 16 mm hole: base = -12 +
    // 3/8. Start s's groove is at height base + s + 3 a / 360° + 3 k at angle a, so it is at base
    // at -120° s. Every start, at 24 angles round the hole, must be cut by a tooth crest at every
    // groove height from base up to the top, with one-tooth and 4-tooth mills, using 1, 2 and 4
    // teeth a step, climbing (up) and conventional (down), right and left hand.
    let h = hole(16.0, 12.0);
    let base = -12.0 + 3.0 / 8.0;
    for (teeth, m) in [(1, 1), (4, 1), (4, 2), (4, 4)] {
        for direction in [ThreadDirection::Climb, ThreadDirection::Conventional] {
            for hand in [ThreadHand::Right, ThreadHand::Left] {
                let mut s = spec(true, 1.0);
                (s.starts, s.teeth_per_step, s.direction, s.hand) = (3, Some(m), direction, hand);
                let g = if hand == ThreadHand::Right { 1.0 } else { -1.0 };
                let (moves, _) = run(&[h], &s, &mill(10.0, teeth, if teeth > 1 { Some(1.0) } else { None }));
                let o = orbits(&moves, h.at);
                for start in 0..3 {
                    for k in 0..24 {
                        let a = TAU * k as f64 / 24.0;
                        // The lowest groove height of this start at a, at or above base.
                        let mut z = base + (start as f64 + 3.0 * g * a / TAU).rem_euclid(3.0);
                        while z < -1e-9 {
                            assert!(
                                crest_at(&o, a, z, 3.0, 1.0, teeth as usize),
                                "{teeth} teeth, {m} a step, {direction:?} {hand:?}: start {start} uncut at {}° Z {z}",
                                15 * k
                            );
                            z += 3.0;
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn a_thread_ending_below_the_top_says_how_high_the_teeth_cut() {
    // M12x1.5 in a 10.4 hole 15 deep, thread only up to Z -5 (material above), 3-tooth mill
    // 2 teeth a step: the top step's third tooth (and the last turn's rise) cut thread above
    // -5, so a finding names the height. Up to the hole's top, nothing is said.
    let h = hole(10.4, 15.0);
    let mut s = spec(true, 1.5);
    s.teeth_per_step = Some(2);
    s.top = Some(-5.0);
    let (_, findings) = run(&[h], &s, &mill(8.0, 3, Some(1.5)));
    assert!(
        matches!(findings.as_slice(), [f] if matches!(f.kind, FindingKind::Note { .. }) && f.at[2] > -5.0 + 1.5 && f.at[2] <= 0.0),
        "{findings:?}"
    );
    s.top = None;
    let (_, findings) = run(&[h], &s, &mill(8.0, 3, Some(1.5)));
    assert!(findings.is_empty());
}

#[test]
fn a_blind_hole_is_never_cut_below_the_bottom() {
    // Blind M8x1.25 drilled 6.8 mm, 12 deep: every move stays at or above Z -12, lead arcs
    // included, climbing up and conventional down.
    let h = hole(6.8, 12.0);
    for direction in [ThreadDirection::Climb, ThreadDirection::Conventional] {
        let mut s = spec(true, 1.25);
        s.direction = direction;
        s.radial_passes = 2;
        let (moves, _) = run(&[h], &s, &mill(5.0, 1, None));
        let low = moves.iter().map(|m| m.to[2]).fold(f64::INFINITY, f64::min);
        assert!(low >= -12.0 - 1e-9, "{direction:?}: {low}");
        // The orbit of slot 0 runs to within an eighth of a lead of the bottom.
        let o = orbits(&moves, h.at);
        let lowest = o.iter().map(|o| o.z_from.min(o.z_to)).fold(f64::INFINITY, f64::min);
        assert!((lowest - (-12.0 + 1.25 / 8.0)).abs() < 1e-9);
    }
}

#[test]
fn inside_nothing_goes_past_the_full_depth_orbit() {
    // M10x1.5 in an 8.4 mm hole with a 6 mm mill: major radius = 4.2 + 0.5413 * 1.5, full
    // orbit radius = that - 3. Every point of every move, lead arcs and their straight runs
    // included, is within it of the hole's centre.
    let h = hole(8.4, 10.0);
    let (moves, _) = run(&[h], &spec(true, 1.5), &mill(6.0, 1, None));
    let full = 4.2 + INTERNAL_DEPTH_PER_PITCH * 1.5 - 3.0;
    let mut prev: Option<[f64; 3]> = None;
    for m in &moves {
        let below_top = m.to[2] < 0.0;
        if below_top {
            let d = ((m.to[0] - h.at.x).powi(2) + (m.to[1] - h.at.y).powi(2)).sqrt();
            assert!(d <= full + 1e-9, "{m:?}");
            if let MoveKind::Arc { center, .. } = m.kind {
                // An arc's farthest point from the hole is its centre's distance plus its radius.
                let rho = ((m.to[0] - center[0]).powi(2) + (m.to[1] - center[1]).powi(2)).sqrt();
                let c = ((center[0] - h.at.x).powi(2) + (center[1] - h.at.y).powi(2)).sqrt();
                assert!(c + rho <= full + 1e-9, "{m:?}");
            }
            if let (MoveKind::Rapid, Some(p)) = (&m.kind, prev) {
                // No rapid inside the hole except straight up its centre.
                assert!((p[0] - m.to[0]).abs() < 1e-9 && (m.to[0] - h.at.x).abs() < 1e-9, "{m:?}");
            }
        }
        prev = Some(m.to);
    }
}

#[test]
fn radial_passes_share_the_chip_and_a_spring_pass_repeats_the_last() {
    // Equal chip area: tooth radius start + (end - start) sqrt(k / n). Three passes and a
    // spring pass: four orbits a step, the last two at full depth.
    assert!((pass_radius(4.0, 5.0, 1, 4) - 4.5).abs() < 1e-12);
    let h = hole(8.4, 6.0);
    let mut s = spec(true, 1.5);
    s.radial_passes = 3;
    s.spring_pass = true;
    // A 2-tooth mill: 6 deep is ceil((6 - 1.5/8) / 1.5) = 4 slots, two steps.
    let (moves, _) = run(&[h], &s, &mill(6.0, 2, Some(1.5)));
    let o = orbits(&moves, h.at);
    assert_eq!(o.len(), 8);
    let (start, end) = (4.2, 4.2 + INTERNAL_DEPTH_PER_PITCH * 1.5);
    let want: Vec<f64> = [1, 2, 3, 3].iter().map(|k| pass_radius(start, end, *k, 3) - 3.0).collect();
    assert_eq!(o.len() % 4, 0);
    for step in o.chunks(4) {
        for (o, w) in step.iter().zip(&want) {
            assert!((o.r - w).abs() < 1e-9, "{} vs {w}", o.r);
        }
    }
}

#[test]
fn the_feed_at_the_other_place_is_named_once_a_size() {
    // A 6-32 (major .138 in) with a .1007 in mill at 5 in/min, the numbers of George's comparison
    // part: the center goes round at 5 x (.138 - .1007) / .138 = 1.351 in/min.
    let (inch, major, tool) = (25.4, 0.138, 0.1007);
    let feeds = Feeds { cutting: 5.0 * inch, ..FEEDS };
    let six = |x: f64| ThreadHole { at: Vec2::new(x, 0.0), top: 0.0, depth: 0.3 * inch, diameter: 0.1065 * inch };
    let holes = [six(0.0), six(inch)];
    let edge = ThreadSpec { major_diameter: Some(major * inch), ..spec(true, inch / 32.0) };
    let cut = |s: &ThreadSpec| thread_mill(&holes, s, &mill(tool * inch, 1, None), &feeds, HEIGHTS, None, Stop::NEVER).unwrap();
    let said = |findings: &[solidcraft_cam_model::Finding]| {
        let notes: Vec<_> = findings.iter().filter(|f| feed_said(f)).collect();
        assert_eq!(notes.len(), 1, "two holes of one size: {findings:?}");
        let FindingKind::Note { lengths, .. } = &notes[0].kind else { unreachable!() };
        lengths.iter().map(|mm| mm / inch).collect::<Vec<_>>()
    };
    let centre = 5.0 * (major - tool) / major;
    assert!((centre - 1.351).abs() < 1e-3);
    let near = |a: &[f64], b: &[f64]| a.len() == b.len() && a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-9);
    let (moves, findings) = cut(&edge);
    assert!(near(&said(&findings), &[centre, 5.0]), "{findings:?}");
    let o = orbits(&moves, holes[0].at);
    assert!(!o.is_empty() && o.iter().all(|o| (o.feed / inch - centre).abs() < 1e-9));
    // At the tool's center the program carries the 5 as typed, and the note says what the edge does.
    let (moves, findings) = cut(&ThreadSpec { feed_at: ThreadFeed::ToolCenter, ..edge });
    assert!(near(&said(&findings), &[5.0 * major / (major - tool), 5.0]), "{findings:?}");
    let o = orbits(&moves, holes[0].at);
    assert!(!o.is_empty() && o.iter().all(|o| (o.feed / inch - 5.0).abs() < 1e-9));
}

/// Comparison part 5's 6-32: the turns a pass takes go down with the teeth the tool has, and
/// every groove height from the bottom turn to the top is still cut all the way round.
#[test]
fn a_three_tooth_mill_cuts_a_6_32_in_fewer_turns_to_full_depth() {
    let (inch, p) = (25.4, 25.4 / 32.0);
    // .3125 in deep: base = -.3125 + p/8, so ceil((.3125 - .0039) x 32) = 10 threads.
    let h = ThreadHole { at: Vec2::new(0.0, 0.0), top: 0.0, depth: 0.3125 * inch, diameter: 0.1065 * inch };
    let base = -h.depth + p / 8.0;
    let s = ThreadSpec { major_diameter: Some(0.138 * inch), ..spec(true, p) };
    for (teeth, pitch, turns) in [(1, None, 10.0), (3, Some(p), 4.0)] {
        let (moves, findings) = run(&[h], &s, &mill(0.1007 * inch, teeth, pitch));
        assert!(findings.is_empty(), "{findings:?}");
        let o = orbits(&moves, h.at);
        let made: f64 = o.iter().map(|o| o.sweep.abs() / TAU).sum();
        assert!((made - turns).abs() < 1e-9, "{teeth} teeth: {made} turns");
        for k in 0..36 {
            let a = TAU * f64::from(k) / 36.0;
            let mut z = base + p * a / TAU;
            while z < -1e-9 {
                assert!(crest_at(&o, a, z, p, p, teeth as usize), "{teeth} teeth: uncut at {}° Z {z}", 10 * k);
                z += p;
            }
        }
    }
}

#[test]
fn a_mill_with_no_tooth_count_says_it_cuts_as_one_tooth() {
    let h = hole(10.4, 15.0);
    let mut unknown = mill(8.0, 1, Some(1.5));
    let (one, said) = run(&[h], &spec(true, 1.5), &unknown);
    assert!(said.is_empty(), "one tooth given: {said:?}");
    unknown.thread_teeth = None;
    let (moves, said) = run(&[h], &spec(true, 1.5), &unknown);
    assert_eq!(moves, one);
    assert!(matches!(said.as_slice(), [f] if matches!(&f.kind, FindingKind::Note { text, .. } if text.contains("how many teeth"))), "{said:?}");
}

#[test]
fn the_posted_feed_is_the_feed_at_the_cutting_edge() {
    // Inside, M10 (major 10) with a 6 mm mill: 400 * (10 - 6) / 10 = 160. Outside, a 10 mm boss
    // with a 6 mm mill: 400 * (10 + 6) / 10 = 640.
    let mut s = spec(true, 1.5);
    s.major_diameter = Some(10.0);
    let (moves, _) = run(&[hole(8.4, 6.0)], &s, &mill(6.0, 1, None));
    let o = orbits(&moves, hole(8.4, 6.0).at);
    assert!(!o.is_empty() && o.iter().all(|o| (o.feed - 160.0).abs() < 1e-9));
    let (moves, _) = run(&[hole(10.0, 6.0)], &spec(false, 1.5), &mill(6.0, 1, None));
    let o = orbits(&moves, hole(10.0, 6.0).at);
    assert!(!o.is_empty() && o.iter().all(|o| (o.feed - 640.0).abs() < 1e-9));
}

#[test]
fn outside_the_tool_starts_and_ends_clear_of_the_boss() {
    // A 12 mm boss: the tool goes down beside it, at least LEAD_CLEARANCE off its surface.
    let h = hole(12.0, 10.0);
    let (moves, _) = run(&[h], &spec(false, 1.75), &mill(8.0, 1, None));
    let clear = 6.0 + LEAD_CLEARANCE + 4.0 - 1e-9;
    for (a, b) in moves.iter().zip(moves.iter().skip(1)) {
        let straight_down_below_top = matches!(b.kind, MoveKind::Linear | MoveKind::Rapid)
            && b.to[2] < 0.0
            && (a.to[0] - b.to[0]).abs() < 1e-12
            && (a.to[1] - b.to[1]).abs() < 1e-12;
        if straight_down_below_top {
            let d = ((b.to[0] - h.at.x).powi(2) + (b.to[1] - h.at.y).powi(2)).sqrt();
            assert!(d >= clear, "{b:?}");
        }
    }
    // Full depth: the minor radius 6 - 0.6134 * 1.75 plus the tool radius.
    let full = 6.0 - 0.6134 * 1.75 + 4.0;
    let o = orbits(&moves, h.at);
    assert!(!o.is_empty() && o.iter().all(|o| (o.r - full).abs() < 1e-9));
}

#[test]
fn what_is_reported_and_what_is_refused() {
    // A 10 mm mill cannot go down an 8 mm hole: the hole is skipped and named, the toolpath made.
    let (moves, findings) = run(&[hole(8.0, 10.0)], &spec(true, 1.25), &mill(10.0, 1, None));
    assert!(orbits(&moves, hole(8.0, 10.0).at).is_empty());
    assert!(matches!(findings.as_slice(), [f] if matches!(f.kind, FindingKind::TooNarrow { needs } if needs > 10.0)));
    // A neck the size of the shank (10 mm) 5 mm above the tip of a 6 mm mill, 20 mm down an
    // 8.4 mm hole: the neck would rub the minor diameter, so the hole is skipped and named.
    let mut necked = mill(6.0, 1, None);
    (necked.flute_length, necked.shoulder_length, necked.shaft_diameter) = (5.0, 5.0, 10.0);
    let (_, findings) = run(&[hole(8.4, 20.0)], &spec(true, 1.5), &necked);
    assert!(matches!(findings.as_slice(), [f] if matches!(f.kind, FindingKind::TooNarrow { .. })));
    // The holder would go into the hole: Unreached.
    let mut short = mill(6.0, 1, None);
    short.body_length = 8.0;
    let (_, findings) = run(&[hole(8.4, 20.0)], &spec(true, 1.5), &short);
    assert!(matches!(findings.as_slice(), [f] if f.kind == FindingKind::Unreached));
    // A multi-tooth mill of another pitch would cut a wrong thread: refused.
    let e = thread_mill(&[hole(8.4, 10.0)], &spec(true, 1.5), &mill(6.0, 3, Some(1.25)), &FEEDS, HEIGHTS, None, Stop::NEVER).unwrap_err();
    assert!(matches!(e, ToolpathError::ToothPitch { .. }));
    // More teeth a step than the tool has, and an end mill, are refused.
    let mut s = spec(true, 1.5);
    s.teeth_per_step = Some(4);
    let e = thread_mill(&[hole(8.4, 10.0)], &s, &mill(6.0, 3, Some(1.5)), &FEEDS, HEIGHTS, None, Stop::NEVER).unwrap_err();
    assert!(matches!(e, ToolpathError::Parameter { .. }));
    let mut end_mill = mill(6.0, 1, None);
    end_mill.kind = ToolKind::FlatEndMill;
    let e = thread_mill(&[hole(8.4, 10.0)], &spec(true, 1.5), &end_mill, &FEEDS, HEIGHTS, None, Stop::NEVER).unwrap_err();
    assert!(matches!(e, ToolpathError::NotAThreadMill { .. }));
    // A 55° (Whitworth) mill with the 60° default depth is refused; given a depth, it cuts.
    let mut whitworth = mill(6.0, 1, None);
    whitworth.profile_angle = Some(55f64.to_radians());
    let e = thread_mill(&[hole(8.4, 10.0)], &spec(true, 1.5), &whitworth, &FEEDS, HEIGHTS, None, Stop::NEVER).unwrap_err();
    assert!(matches!(e, ToolpathError::ProfileAngle { degrees, .. } if (degrees - 55.0).abs() < 1e-9));
    let mut s = spec(true, 1.5);
    s.thread_depth = Some(0.96);
    assert!(thread_mill(&[hole(8.4, 10.0)], &s, &whitworth, &FEEDS, HEIGHTS, None, Stop::NEVER).is_ok());
    // Within half a degree of 60 is a 60° mill.
    whitworth.profile_angle = Some(60.4f64.to_radians());
    assert!(thread_mill(&[hole(8.4, 10.0)], &spec(true, 1.5), &whitworth, &FEEDS, HEIGHTS, None, Stop::NEVER).is_ok());
}

#[test]
fn hostile_values_never_panic() {
    for x in [f64::NAN, f64::INFINITY, -1.0, 0.0, 1e300, 1e-300] {
        let mut s = spec(true, x);
        let _ = thread_mill(&[hole(x, x)], &s, &mill(x, 1, None), &FEEDS, HEIGHTS, None, Stop::NEVER);
        s.pitch = 1.5;
        s.major_diameter = Some(x);
        s.thread_depth = Some(x);
        s.top = Some(x);
        s.bottom = Some(-x);
        let _ = thread_mill(&[hole(8.4, 10.0)], &s, &mill(6.0, 1, None), &FEEDS, HEIGHTS, None, Stop::NEVER);
        let _ = thread_mill(
            &[hole(8.4, 10.0)],
            &spec(false, 1.5),
            &mill(6.0, 1, None),
            &FEEDS,
            ThreadHeights { retract_above: x, clearance: x },
            Some(ThreadComp { without: &[] }),
            Stop::NEVER,
        );
    }
}

#[test]
fn a_one_tooth_mill_cuts_each_start_in_one_helix() {
    // Single-start M10x1.5, 8.4 drilled, 10 deep: slots ceil((10 - 1.5/8) / 1.5) = 7, so one
    // lead arc in, 7 turns rising 1.5 each without a break, one lead arc out.
    let h = hole(8.4, 10.0);
    let (moves, _) = run(&[h], &spec(true, 1.5), &mill(6.0, 1, None));
    let o = orbits(&moves, h.at);
    assert_eq!(o.len(), 1, "one helix");
    assert!((o[0].sweep - 7.0 * TAU).abs() < 1e-9 && (o[0].z_to - o[0].z_from - 7.0 * 1.5).abs() < 1e-9);
    let leads = moves.iter().filter(|m| matches!(m.kind, MoveKind::Arc { center, .. } if (center[0] - h.at.x).abs() > 1e-9)).count();
    assert_eq!(leads, 2);
}

/// The moves between compensation going on and off, with where the tool was when it went on.
fn compensated(moves: &[Move]) -> Vec<(CompSide, [f64; 3], Vec<Move>)> {
    let (mut runs, mut on, mut pos) = (Vec::new(), None, [0.0; 3]);
    for m in moves {
        match (&m.kind, on.take()) {
            (MoveKind::Compensation { side: Some(side) }, None) => on = Some((*side, pos, Vec::new())),
            (MoveKind::Compensation { side: None }, Some(run)) => runs.push(run),
            (MoveKind::Compensation { .. }, open) => panic!("on twice or off twice: {open:?}"),
            (_, Some((side, from, mut cut))) => {
                cut.push(m.clone());
                on = Some((side, from, cut));
            }
            (_, None) => {}
        }
        pos = m.to;
    }
    assert!(on.is_none(), "it never goes off");
    runs
}

#[test]
fn wear_goes_on_over_a_level_straight_for_the_orbits_that_size_the_thread() {
    // Two radial passes and a spring pass: the first pass is as without compensation, the other
    // two carry it. The orbits themselves don't move.
    let h = hole(8.4, 6.0);
    let mut s = spec(true, 1.5);
    s.radial_passes = 2;
    s.spring_pass = true;
    let tool = mill(6.0, 1, None);
    let cut = |s: &ThreadSpec| thread_mill(&[h], s, &tool, &FEEDS, HEIGHTS, Some(ThreadComp { without: &[] }), Stop::NEVER).unwrap();
    let (moves, found) = cut(&s);
    assert!(!found.iter().any(|f| f.kind == FindingKind::note(comp_notes::NO_ROOM, &[])), "{found:?}");
    let (plain, _) = run(&[h], &s, &tool);
    let (a, b) = (orbits(&moves, h.at), orbits(&plain, h.at));
    assert_eq!(a.len(), b.len());
    assert!(a.iter().zip(&b).all(|(a, b)| (a.r - b.r).abs() < 1e-12 && (a.z_to - b.z_to).abs() < 1e-12 && (a.sweep - b.sweep).abs() < 1e-12));
    let full = 4.2 + INTERNAL_DEPTH_PER_PITCH * 1.5 - 3.0;
    let runs = compensated(&moves);
    assert_eq!(runs.len(), 2);
    for (side, from, run) in &runs {
        assert_eq!(*side, CompSide::Left, "a climb cut inside, right-hand cutter");
        // On along a level straight as long as the orbit's radius, square to the lead arc's start.
        let on = &run[0];
        assert!(matches!(on.kind, MoveKind::Linear) && on.to[2] == from[2], "{on:?}");
        let d = [on.to[0] - from[0], on.to[1] - from[1]];
        assert!((d[0].hypot(d[1]) - full).abs() < 1e-9, "{d:?}");
        let MoveKind::Arc { center, .. } = run[1].kind else { panic!("{:?}", run[1]) };
        assert!((d[0] * (center[0] - on.to[0]) + d[1] * (center[1] - on.to[1])).abs() < 1e-9, "the arc doesn't go on from the straight");
        assert!(matches!(run.last().unwrap().kind, MoveKind::Arc { .. }), "off only after the arc off");
        // Everything stays inside the finished orbit.
        assert!((from[0] - h.at.x).hypot(from[1] - h.at.y) < full);
    }
    // It goes off over a level straight too.
    for i in moves.iter().enumerate().filter(|(_, m)| matches!(m.kind, MoveKind::Compensation { side: None })).map(|(i, _)| i) {
        assert!(matches!(moves[i + 1].kind, MoveKind::Linear) && moves[i + 1].to[2] == moves[i - 1].to[2]);
    }
    s.direction = ThreadDirection::Conventional;
    assert!(compensated(&cut(&s).0).iter().all(|(side, ..)| *side == CompSide::Right));
}

#[test]
fn wear_outside_comes_on_clear_of_the_boss() {
    let h = hole(20.0, 6.0);
    let tool = mill(12.0, 1, None);
    let s = spec(false, 2.0);
    let cut = |without: &[ThreadHole]| thread_mill(&[h], &s, &tool, &FEEDS, HEIGHTS, Some(ThreadComp { without }), Stop::NEVER).unwrap();
    let (moves, found) = cut(&[]);
    // The lead arc is half the orbit (10 - .6134 * 2 + 6), more than .100 in, and the straight is
    // as long.
    assert!((wear_room(&found) - (16.0 - EXTERNAL_DEPTH_PER_PITCH * 2.0) / 2.0).abs() < 1e-9);
    let runs = compensated(&moves);
    assert_eq!(runs.len(), 1);
    let (side, from, run) = &runs[0];
    assert_eq!(*side, CompSide::Left);
    assert!(((run[0].to[0] - from[0]).hypot(run[0].to[1] - from[1]) - wear_room(&found)).abs() < 1e-9);
    assert!((from[0] - h.at.x).hypot(from[1] - h.at.y) > 10.0 + 6.0, "over the boss: {from:?}");
    // With a fixture where those leads go: the moves of no compensation, and it is said.
    let (moves, found) = cut(&[h]);
    assert_eq!(moves, run_plain(&h, &s, &tool));
    assert!(found.iter().any(|f| f.kind == FindingKind::note(comp_notes::NO_ROOM, &[])));
}

fn run_plain(h: &ThreadHole, s: &ThreadSpec, tool: &Tool) -> Vec<Move> {
    run(std::slice::from_ref(h), s, tool).0
}

#[test]
fn an_orbit_too_small_for_the_straight_is_cut_without_wear_and_named() {
    // An 8.4 mm hole with an 8 mm mill: the orbit is .2 + .5413 * .5 = .47 mm, under .508.
    let h = hole(8.4, 4.0);
    let s = spec(true, 0.5);
    let tool = mill(8.0, 1, None);
    let (moves, found) = thread_mill(&[h], &s, &tool, &FEEDS, HEIGHTS, Some(ThreadComp { without: &[] }), Stop::NEVER).unwrap();
    assert_eq!(moves, run_plain(&h, &s, &tool));
    assert!(found.iter().any(|f| f.kind == FindingKind::note(comp_notes::NO_ROOM, &[])));
}

/// How much wear the toolpath says it has room for.
fn wear_room(found: &[solidcraft_cam_model::Finding]) -> f64 {
    let rooms: Vec<f64> = found
        .iter()
        .filter_map(|f| match &f.kind {
            FindingKind::Note { text, lengths } if text == comp_notes::WEAR_ROOM => Some(lengths[0]),
            _ => None,
        })
        .collect();
    assert_eq!(rooms.len(), 1, "said once: {found:?}");
    rooms[0]
}

#[test]
fn the_smallest_thread_says_how_much_wear_there_is_room_for() {
    // Orbits of 1.2 + .8120 and .7 + .8120 mm: the lead arc of the smaller is half of it.
    let holes = [hole(8.4, 6.0), ThreadHole { at: Vec2::new(60.0, 10.0), ..hole(7.4, 6.0) }];
    let (_, found) =
        thread_mill(&holes, &spec(true, 1.5), &mill(6.0, 1, None), &FEEDS, HEIGHTS, Some(ThreadComp { without: &[] }), Stop::NEVER).unwrap();
    assert!((wear_room(&found) - (0.7 + INTERNAL_DEPTH_PER_PITCH * 1.5) / 2.0).abs() < 1e-9);
}

#[test]
fn wear_goes_off_before_every_lift_for_each_start_hand_and_side() {
    let wear = Some(ThreadComp { without: &[] });
    for (internal, hand, starts, direction, teeth) in [
        (true, ThreadHand::Right, 2, ThreadDirection::Climb, 1),
        (true, ThreadHand::Left, 1, ThreadDirection::Climb, 1),
        (true, ThreadHand::Left, 2, ThreadDirection::Conventional, 3),
        (false, ThreadHand::Right, 2, ThreadDirection::Climb, 3),
        (false, ThreadHand::Left, 1, ThreadDirection::Conventional, 1),
        (false, ThreadHand::Left, 2, ThreadDirection::Climb, 1),
    ] {
        let mut s = spec(internal, 1.5);
        (s.hand, s.starts, s.direction, s.spring_pass) = (hand, starts, direction, true);
        let what = format!("{internal} {hand:?} {starts} {direction:?} {teeth}");
        let h = if internal { hole(16.0, 12.0) } else { hole(20.0, 12.0) };
        let tool = mill(10.0, teeth, (teeth > 1).then_some(1.5));
        let (moves, found) = thread_mill(&[h], &s, &tool, &FEEDS, HEIGHTS, wear, Stop::NEVER).unwrap();
        let spans = solidcraft_cam_model::compensation_spans(&moves).unwrap_or_else(|e| panic!("{what}: {e}"));
        // Every pass here is at full depth.
        assert_eq!(spans.len(), orbits(&moves, h.at).len(), "{what}");
        assert!(!spans.is_empty(), "{what}");
        let side = if direction == ThreadDirection::Climb { CompSide::Left } else { CompSide::Right };
        let room = wear_room(&found);
        for (got, from, run) in compensated(&moves) {
            assert_eq!(got, side, "{what}");
            // The level straight is at least as long as the lead arc is round, and Z changes only
            // on arcs until compensation is off.
            assert!((run[0].to[0] - from[0]).hypot(run[0].to[1] - from[1]) >= room - 1e-9, "{what}");
            let mut z = from[2];
            for m in &run {
                assert!(matches!(m.kind, MoveKind::Arc { .. }) || (matches!(m.kind, MoveKind::Linear) && m.to[2] == z), "{what}: {m:?}");
                z = m.to[2];
            }
            // The lead arcs turn toward the side the tool is on, so wear tightens them.
            for i in [1, run.len() - 1] {
                let MoveKind::Arc { ccw, .. } = run[i].kind else { panic!("{what}: {:?}", run[i]) };
                assert_eq!(ccw, side == CompSide::Left, "{what}");
            }
        }
    }
}
