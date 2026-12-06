//! Thread milling: the direction table, the axial steps, coverage of every start, the lead arcs,
//! the radial passes, the feed at the cutting edge, and what is refused or reported. Expected
//! values are worked from the plan (`cam-plan/Plan - Thread milling (2026-12-06).md`) in each
//! comment.

use solidcraft_cam_model::{Coolant, FindingKind, Move, MoveKind, ThreadDirection, ThreadHand, Tool, ToolKind};
use solidcraft_cam_toolpath::thread::{
    INTERNAL_DEPTH_PER_PITCH, LEAD_CLEARANCE, ThreadHeights, ThreadSpec, orbit, pass_radius, runs, step_slots, step_slots_up, thread_mill,
};
use solidcraft_cam_toolpath::{Feeds, Stop, ThreadHole, ToolpathError, Vec2};

const FEEDS: Feeds = Feeds { spindle_rpm: 6000.0, cutting: 400.0, plunge: 200.0, ramp: 200.0, coolant: Coolant::Flood };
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
        taper_angle: None,
        flutes: 3,
        thread_pitch: pitch,
        thread_teeth: Some(teeth),
        profile_angle: Some(60f64.to_radians()),
        material: None,
        coolant: Coolant::Flood,
        manual_tool_change: false,
        holder: None,
        presets: vec![],
        extra: Default::default(),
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
    }
}

/// A drilled hole (or a boss) at (20, 10), top at Z 0.
fn hole(diameter: f64, depth: f64) -> ThreadHole {
    ThreadHole { at: Vec2::new(20.0, 10.0), top: 0.0, depth, diameter }
}

/// One orbit: its radius about the hole, its start and end Z, its turn.
#[derive(Debug)]
struct Orbit {
    r: f64,
    z_from: f64,
    z_to: f64,
    ccw: bool,
    feed: f64,
}

/// The orbits: pairs of half-turn arcs about the hole's centre (lead arcs have other centres).
fn orbits(moves: &[Move], at: Vec2) -> Vec<Orbit> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < moves.len() {
        if let MoveKind::Arc { center, ccw, .. } = moves[i].kind
            && (center[0] - at.x).abs() < 1e-9
            && (center[1] - at.y).abs() < 1e-9
        {
            let second = &moves[i + 1];
            let r = ((second.to[0] - at.x).powi(2) + (second.to[1] - at.y).powi(2)).sqrt();
            out.push(Orbit { r, z_from: center[2], z_to: second.to[2], ccw, feed: moves[i].feed });
            i += 2;
        } else {
            i += 1;
        }
    }
    out
}

fn run(holes: &[ThreadHole], s: &ThreadSpec, tool: &Tool) -> (Vec<Move>, Vec<solidcraft_cam_model::Finding>) {
    thread_mill(holes, s, tool, &FEEDS, HEIGHTS, Stop::NEVER).expect("toolpath")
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
            assert!(((o.z_to - o.z_from).abs() - 1.5).abs() < 1e-9, "one lead per orbit");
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
    assert_eq!(runs(10, 1, 3, 3, true), vec![(0, 1), (3, 1), (6, 1), (7, 1)]);
    assert_eq!(runs(10, 1, 3, 3, false), vec![(7, 1), (6, 1), (3, 1), (0, 1)]);
    assert_eq!(runs(10, 1, 3, 2, true), vec![(8, 1), (6, 1), (4, 1), (2, 1), (0, 1)]);
    // A one-tooth mill cuts each start in one run: 10 slots, 3 starts: 4, 3 and 3 turns.
    assert_eq!(runs(10, 3, 1, 1, true), vec![(0, 4), (1, 3), (2, 3)]);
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

/// The slots one orbit sweeps: its tip slot and the `teeth - 1` above it, under `slots`.
fn swept(o: &Orbit, base: f64, pitch: f64, teeth: usize, slots: usize) -> Vec<usize> {
    let j0 = ((o.z_from.min(o.z_to) - base) / pitch).round() as usize;
    (j0..j0 + teeth).filter(|j| *j < slots).collect()
}

#[test]
fn every_start_is_cut_from_the_bottom_turn_to_the_top() {
    // A 3-start thread, pitch 1 (lead 3), 12 mm long in a 16 mm hole, with a 4-tooth mill
    // using 1, 2 and 4 teeth a step. Slots: base = -12 + 3/8, ceil((12 - 3/8) / 1) = 12. Slot j
    // is start j mod 3; every slot is swept by some orbit at full depth, and each orbit rises 3.
    let h = hole(16.0, 12.0);
    let base = -12.0 + 3.0 / 8.0;
    for m in [1, 2, 4] {
        let mut s = spec(true, 1.0);
        s.starts = 3;
        s.teeth_per_step = Some(m);
        let (moves, _) = run(&[h], &s, &mill(10.0, 4, Some(1.0)));
        let o = orbits(&moves, h.at);
        assert_eq!(o.len(), 12usize.div_ceil(m as usize));
        let mut covered = [false; 12];
        for o in &o {
            assert!(((o.z_to - o.z_from).abs() - 3.0).abs() < 1e-9);
            for j in swept(o, base, 1.0, m as usize, 12) {
                covered[j] = true;
            }
        }
        assert!(covered.iter().all(|c| *c), "m = {m}: {covered:?}");
        for start in 0..3 {
            assert!((start..12).step_by(3).all(|j| covered[j]), "start {start}");
        }
    }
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
    let e = thread_mill(&[hole(8.4, 10.0)], &spec(true, 1.5), &mill(6.0, 3, Some(1.25)), &FEEDS, HEIGHTS, Stop::NEVER).unwrap_err();
    assert!(matches!(e, ToolpathError::ToothPitch { .. }));
    // More teeth a step than the tool has, and an end mill, are refused.
    let mut s = spec(true, 1.5);
    s.teeth_per_step = Some(4);
    let e = thread_mill(&[hole(8.4, 10.0)], &s, &mill(6.0, 3, Some(1.5)), &FEEDS, HEIGHTS, Stop::NEVER).unwrap_err();
    assert!(matches!(e, ToolpathError::Parameter { .. }));
    let mut end_mill = mill(6.0, 1, None);
    end_mill.kind = ToolKind::FlatEndMill;
    let e = thread_mill(&[hole(8.4, 10.0)], &spec(true, 1.5), &end_mill, &FEEDS, HEIGHTS, Stop::NEVER).unwrap_err();
    assert!(matches!(e, ToolpathError::NotAThreadMill { .. }));
}

#[test]
fn hostile_values_never_panic() {
    for x in [f64::NAN, f64::INFINITY, -1.0, 0.0, 1e300, 1e-300] {
        let mut s = spec(true, x);
        let _ = thread_mill(&[hole(x, x)], &s, &mill(x, 1, None), &FEEDS, HEIGHTS, Stop::NEVER);
        s.pitch = 1.5;
        s.major_diameter = Some(x);
        s.thread_depth = Some(x);
        s.top = Some(x);
        s.bottom = Some(-x);
        let _ = thread_mill(&[hole(8.4, 10.0)], &s, &mill(6.0, 1, None), &FEEDS, HEIGHTS, Stop::NEVER);
        let _ = thread_mill(
            &[hole(8.4, 10.0)],
            &spec(false, 1.5),
            &mill(6.0, 1, None),
            &FEEDS,
            ThreadHeights { retract_above: x, clearance: x },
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
    assert_eq!(o.len(), 7);
    for w in o.windows(2) {
        assert!((w[1].z_from - w[0].z_to).abs() < 1e-9, "continuous");
    }
    let leads = moves.iter().filter(|m| matches!(m.kind, MoveKind::Arc { center, .. } if (center[0] - h.at.x).abs() > 1e-9)).count();
    assert_eq!(leads, 2);
}
