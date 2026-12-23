//! What can be checked of a posted program on its machine before anyone knows where its work
//! offsets sit on the table: the shop probes them at the machine, and no setup holds them yet.
//!
//! - The rotaries' joints do not depend on where an offset sits (their words are the joints), so
//!   B and C are checked against their travel exactly, line by line.
//! - A `G53` move is in machine coordinates, so it is checked against the travel exactly.
//! - A move in a work offset (`G54`..) reaches `O + w + L·Z` on each linear axis: the program fits
//!   the travel for every `O` inside a window, worked out per offset and axis from the farthest
//!   the program reaches each way. "G54 X must be between −737 and −117 mm" is a check the
//!   setup person can hold the probed offset to. A window with nothing in it (the program spans
//!   more than the axis travels) is a finding of its own.
//! - Under `G254` and `G234` the offset turns with the table, so where the head goes depends on
//!   the offset's place in every direction at once: those moves' linear axes are listed as not
//!   checked, with why. Their rotaries are still checked.
//!
//! Which joints count as machine positions is decided joint by joint ([`super::JointFrom`]): after
//! `G53 Z0.` the X and Y joints still hold the last work move's reach, and Z holds a machine value
//! until a work word sets it again (likewise after `G28` and a tool change).
//!
//! Arcs and turning moves are sampled as [`super::replay`] samples them, within `chord_tol`: each
//! window is shrunk by `chord_tol` at both ends, so it is never generous. The windows rest on the
//! tool lengths given ([`WINDOWS_ASSUME`] says so wherever they are shown).

use solidcraft_cam_model::{AxisKind, Machine, NcMode, NcReadBack, WorkOffset};

use super::replay::{JointFrom, NotChecked, ReplayOptions, replay};

/// Where an offset must sit on one linear axis (mm, machine coordinates as the control holds
/// it) for every move made in it to stay within that axis's travel.
#[derive(Clone, Debug, PartialEq)]
pub struct OffsetWindow {
    pub offset: WorkOffset,
    pub axis: char,
    /// The lowest and highest value the offset may hold. `lowest > highest` means no value fits:
    /// the program reaches farther along this axis than the axis travels.
    pub lowest: f64,
    pub highest: f64,
    /// The lines that reach farthest each way (the low end of travel, the high end).
    pub low_line: usize,
    pub high_line: usize,
}

impl OffsetWindow {
    /// Whether any offset value fits.
    pub fn fits(&self) -> bool {
        self.lowest <= self.highest
    }
}

/// An axis past its travel on a line, where that does not depend on the offsets.
#[derive(Clone, Debug, PartialEq)]
pub struct PastTravel {
    pub axis: char,
    /// The joint value (mm or radians) and the limit it passes.
    pub value: f64,
    pub limit: f64,
    pub line: usize,
}

/// Said beside the windows wherever they are shown: they rest on the tools' lengths as the tool
/// list gives them.
pub const WINDOWS_ASSUME: &str =
    "These ranges take each tool's length from the tool list; a tool set longer or shorter on the machine moves its Z range by the difference.";

/// The result of [`fit`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PostedFit {
    /// Rotaries, and linear axes under `G53`: each stretch past a limit, at its first line.
    pub past: Vec<PastTravel>,
    /// One per work offset used and linear axis, in the order the offsets are first used.
    pub windows: Vec<OffsetWindow>,
    pub not_checked: Vec<NotChecked>,
}

/// Checks `program` on `machine` with each length offset's tool length (`tool_lengths`, mm,
/// gauge line to tip), as far as it can without the offsets' places.
///
/// # Errors
/// A machine or options [`replay`] refuses.
pub fn fit(program: &NcReadBack, machine: &Machine, options: &ReplayOptions, cancel: &dyn Fn() -> bool) -> Result<PostedFit, String> {
    // Every offset at machine zero: a Work sample's linear joints are then the reach `w + L·Z`.
    let mut used: Vec<WorkOffset> = Vec::new();
    for m in &program.motions {
        if let NcMode::Work { offset } | NcMode::Dwo { offset } | NcMode::Tcpc { offset } = m.mode
            && !used.contains(&offset)
        {
            used.push(offset);
        }
    }
    let zeroed = ReplayOptions { offsets: used.iter().map(|o| (*o, [0.0; 3])).collect(), ..options.clone() };
    let r = replay(program, machine, &zeroed, cancel)?;

    let all: Vec<&solidcraft_cam_model::Axis> = machine.head_axes.iter().chain(machine.table_axes.iter()).collect();
    let mut out = PostedFit { not_checked: r.not_checked, ..PostedFit::default() };
    // Per axis, whether the last sample was past a limit (a stretch is reported once).
    let mut was_past = vec![false; all.len()];
    // Per (offset, axis index): lowest reach and its line, highest reach and its line.
    let mut reach: Vec<(WorkOffset, usize, (f64, usize), (f64, usize))> = Vec::new();
    let mut turned: Vec<usize> = Vec::new();
    for (k, (s, from)) in r.samples.iter().zip(&r.from).enumerate() {
        // A dogleg rapid's corner carries the joint sources from after the move, and every axis
        // stays between the move's two ends, so the corner adds nothing and is skipped (an arc's
        // samples stay: its far side reaches past its ends).
        if s.rapid && s.straight && r.samples.get(k + 1).is_some_and(|n| n.line == s.line && n.rapid && n.straight && !n.starts_run) {
            continue;
        }
        for (i, a) in all.iter().enumerate() {
            let v = s.joints[i];
            let from = from.get(i).copied();
            if a.kind == AxisKind::Rotary || from == Some(JointFrom::Machine) {
                let limit = match (a.limits.min, a.limits.max) {
                    (Some(lo), _) if v < lo - 1e-9 => Some(lo),
                    (_, Some(hi)) if v > hi + 1e-9 => Some(hi),
                    _ => None,
                };
                if let Some(limit) = limit
                    && !was_past[i]
                {
                    out.past.push(PastTravel { axis: a.address, value: v, limit, line: s.line });
                }
                was_past[i] = limit.is_some();
                continue;
            }
            was_past[i] = false;
            match from {
                Some(JointFrom::Offset(offset)) => {
                    // The joint is the offset plus the reach along the axis's own sign.
                    let sign = a.direction.iter().copied().find(|d| d.abs() > 0.5).unwrap_or(1.0).signum();
                    let w = v * sign;
                    match reach.iter_mut().find(|(o, k, ..)| *o == offset && *k == i) {
                        Some((_, _, lo, hi)) => {
                            if w < lo.0 {
                                *lo = (w, s.line);
                            }
                            if w > hi.0 {
                                *hi = (w, s.line);
                            }
                        }
                        None => reach.push((offset, i, (w, s.line), (w, s.line))),
                    }
                }
                _ => {
                    if !turned.contains(&s.line) {
                        turned.push(s.line);
                    }
                }
            }
        }
    }
    for line in turned {
        gap(&mut out.not_checked, line, "head positions under G254 or G234 (they need where the work offset sits on the machine)");
    }
    out.not_checked.sort_by_key(|n| (n.from, n.to));
    // Offsets in the order first used, axes in the machine's order.
    reach.sort_by_key(|(o, i, ..)| (used.iter().position(|u| u == o), *i));
    for (offset, i, lo, hi) in reach {
        let a = all[i];
        let sign = a.direction.iter().copied().find(|d| d.abs() > 0.5).unwrap_or(1.0).signum();
        // Travel in the offset's own direction along the axis.
        let (tmin, tmax) = match (a.limits.min, a.limits.max) {
            (Some(x), Some(y)) if sign > 0.0 => (x, y),
            (Some(x), Some(y)) => (-y, -x),
            _ => (f64::NEG_INFINITY, f64::INFINITY),
        };
        // Shrunk by the chord tolerance, so a sampled arc's far side never makes it generous.
        let tol = options.chord_tol;
        out.windows.push(OffsetWindow {
            offset,
            axis: a.address,
            lowest: tmin - lo.0 + tol,
            highest: tmax - hi.0 - tol,
            low_line: lo.1,
            high_line: hi.1,
        });
    }
    Ok(out)
}

/// Lists `line` for `why`, joined to a stretch for the same reason it runs on from.
fn gap(list: &mut Vec<NotChecked>, line: usize, why: &str) {
    if let Some(last) = list.iter_mut().rev().find(|n| n.why == why)
        && line <= last.to + 1
        && line >= last.from
    {
        last.to = last.to.max(line);
        return;
    }
    list.push(NotChecked { from: line, to: line, why: why.to_owned() });
}

#[cfg(test)]
mod tests {
    use solidcraft_cam_model::{Axis, NcAxes, NcMotion, NcMotionKind, RotaryLimits, Vec3};

    use super::*;

    const G54: WorkOffset = WorkOffset::Standard { number: 54 };
    const G55: WorkOffset = WorkOffset::Standard { number: 55 };

    fn axis(address: char, kind: AxisKind, direction: Vec3, min: f64, max: f64) -> Axis {
        Axis {
            address,
            kind,
            direction,
            pivot: [-300.0, -250.0, -450.0],
            limits: RotaryLimits { min: Some(min), max: Some(max) },
            model: None,
            near_limit: None,
        }
    }

    /// Head Z, Y, X travelling from home (0) down to −508, −508, −762 mm; with `table`, a UMC's B
    /// (−35 to +120 degrees) and C (continuous).
    fn machine(table: bool) -> Machine {
        let lin = |l, d, t: f64| axis(l, AxisKind::Linear, d, -t, 0.0);
        let mut table_axes = Vec::new();
        if table {
            table_axes.push(axis('B', AxisKind::Rotary, [0.0, -1.0, 0.0], -35f64.to_radians(), 120f64.to_radians()));
            let mut c = axis('C', AxisKind::Rotary, [0.0, 0.0, -1.0], 0.0, 0.0);
            c.limits = RotaryLimits { min: None, max: None };
            table_axes.push(c);
        }
        Machine {
            id: "m".into(),
            name: "test".into(),
            post: "haas-ngc".into(),
            head_axes: vec![lin('Z', [0.0, 0.0, 1.0], 508.0), lin('Y', [0.0, 1.0, 0.0], 508.0), lin('X', [1.0, 0.0, 0.0], 762.0)],
            table_axes,
            max_spindle_rpm: 8100.0,
            max_feed: 16510.0,
            rapid_feed: 25400.0,
            tool_change_position: None,
            tcpc: table,
            dynamic_work_offset: table,
            models: Vec::new(),
            rapid: Default::default(),
            spindle_gauge: [0.0; 3],
            pivot_measured: false,
            post_defaults: solidcraft_cam_model::PostOptions::default(),
            home_centre: None,
            proshop_resources: Vec::new(),
            tool_library: None,
            tool_setter: None,
            timing: Default::default(),
        }
    }

    fn mv(line: usize, mode: NcMode, x: f64, y: f64, z: f64, bc: Option<(f64, f64)>) -> NcMotion {
        let (b, c) = bc.map_or((None, None), |(b, c)| (Some(b.to_radians()), Some(c.to_radians())));
        NcMotion {
            line,
            section: None,
            kind: NcMotionKind::Linear,
            target: NcAxes { x: Some(x), y: Some(y), z: Some(z), b, c },
            mode,
            h: Some(1),
            feed: 500.0,
            spindle: 5000.0,
            spindle_on: true,
            tool: Some(1),
            unknown: Vec::new(),
        }
    }

    fn work(o: WorkOffset) -> NcMode {
        NcMode::Work { offset: o }
    }

    fn run(m: &Machine, motions: Vec<NcMotion>) -> PostedFit {
        let options = ReplayOptions { tool_lengths: vec![(1, 100.0)], ..ReplayOptions::default() };
        fit(&NcReadBack { motions, findings: Vec::new(), sections: Vec::new() }, m, &options, &|| false).unwrap()
    }

    fn near(w: &OffsetWindow, lowest: f64, highest: f64) -> bool {
        (w.lowest - lowest).abs() < 1e-9 && (w.highest - highest).abs() < 1e-9
    }

    fn window(f: &PostedFit, o: WorkOffset, axis: char) -> &OffsetWindow {
        f.windows.iter().find(|w| w.offset == o && w.axis == axis).unwrap()
    }

    #[test]
    fn each_offset_gets_the_window_it_must_be_probed_in_from_the_farthest_moves() {
        // G54: X from −50 to +100, Y 0 to 20, Z −10 to 50 with a 100 mm tool. X travels −762..0, so
        // G54 X fits from −762 + 50 = −712 up to 0 − 100 = −100. Z reaches 90..150: −598..−150.
        // Each end comes in by the 0.01 mm chord tolerance.
        let f = run(
            &machine(false),
            vec![mv(1, work(G54), -50.0, 0.0, 50.0, None), mv(2, work(G54), 100.0, 20.0, -10.0, None), mv(3, work(G55), 0.0, 0.0, 0.0, None)],
        );
        let x = window(&f, G54, 'X');
        assert!(near(x, -711.99, -100.01) && (x.low_line, x.high_line) == (1, 2), "{x:?}");
        assert!(x.fits());
        let z = window(&f, G54, 'Z');
        assert!(near(z, -597.99, -150.01) && (z.low_line, z.high_line) == (2, 1), "{z:?}");
        // G55's one move, at its own zero: X anywhere in the travel.
        assert!(near(window(&f, G55, 'X'), -761.99, -0.01));
        assert_eq!(f.windows.len(), 6);
        assert!(f.past.is_empty() && f.not_checked.is_empty());
    }

    #[test]
    fn a_program_wider_than_the_travel_has_no_window() {
        // 800 mm of X on a 762 mm axis.
        let f = run(&machine(false), vec![mv(1, work(G54), -400.0, 0.0, 0.0, None), mv(2, work(G54), 400.0, 0.0, 0.0, None)]);
        let x = window(&f, G54, 'X');
        assert!(!x.fits() && (x.lowest - x.highest - 38.02).abs() < 1e-9, "{x:?}");
    }

    #[test]
    fn g53_moves_and_the_rotaries_are_checked_exactly_once_per_stretch() {
        let m = machine(true);
        let mut up = mv(2, NcMode::Machine, 0.0, 0.0, 5.0, None);
        up.target = NcAxes { z: Some(5.0), ..NcAxes::default() };
        let f = run(
            &m,
            vec![
                mv(1, work(G54), 0.0, 0.0, 10.0, Some((0.0, 0.0))),
                up,
                mv(3, work(G54), 0.0, 0.0, 10.0, Some((130.0, 0.0))),
                mv(4, work(G54), 5.0, 0.0, 10.0, Some((130.0, 0.0))),
                mv(5, work(G54), 5.0, 0.0, 10.0, Some((90.0, 0.0))),
                mv(6, work(G54), 5.0, 0.0, 10.0, Some((-40.0, 720.0))),
            ],
        );
        let past: Vec<(char, usize)> = f.past.iter().map(|p| (p.axis, p.line)).collect();
        // G53 Z+5 is above home; B 130 on lines 3-4 once; B −40 on line 6. C has no limits.
        assert_eq!(past, vec![('Z', 2), ('B', 3), ('B', 6)]);
        assert!((f.past[1].limit - 120f64.to_radians()).abs() < 1e-12);
    }

    #[test]
    fn under_g254_and_g234_the_head_is_not_checked_but_the_rotaries_are() {
        let m = machine(true);
        let dwo = NcMode::Dwo { offset: G54 };
        let tcpc = NcMode::Tcpc { offset: G54 };
        // The table turns on a rapid (a feed that turns it under G254 is named on its own).
        let mut turn = mv(2, dwo, 0.0, 0.0, 10.0, Some((90.0, 0.0)));
        turn.kind = NcMotionKind::Rapid;
        let f = run(
            &m,
            vec![
                mv(1, work(G54), 0.0, 0.0, 10.0, Some((0.0, 0.0))),
                turn,
                mv(3, dwo, 10.0, 0.0, 10.0, Some((90.0, 0.0))),
                mv(4, tcpc, 10.0, 0.0, 10.0, Some((125.0, 0.0))),
            ],
        );
        assert_eq!(f.past.iter().map(|p| (p.axis, p.line)).collect::<Vec<_>>(), vec![('B', 4)]);
        assert_eq!(f.not_checked.len(), 1, "{:?}", f.not_checked);
        assert_eq!((f.not_checked[0].from, f.not_checked[0].to), (2, 4));
        assert!(f.not_checked[0].why.contains("G254 or G234"));
        // G54's window comes from line 1 alone.
        assert_eq!(window(&f, G54, 'X').high_line, 1);
    }

    fn g53_z0(line: usize) -> NcMotion {
        let mut up = mv(line, NcMode::Machine, 0.0, 0.0, 0.0, None);
        up.kind = NcMotionKind::Rapid;
        up.target = NcAxes { z: Some(0.0), ..NcAxes::default() };
        up
    }

    /// A work move that writes X and Y but not Z (as the reader leaves Z after G53, G28 or a
    /// tool change, until a Z word).
    fn xy(line: usize, x: f64, y: f64) -> NcMotion {
        let mut m = mv(line, work(G54), x, y, 0.0, None);
        m.target.z = None;
        m
    }

    #[test]
    fn g53_z0_checks_z_alone_and_leaves_x_and_y_to_the_window() {
        // X+100 in G54 (reach 100, past X's top of 0 if it were a machine value), then G53 Z0.
        let f = run(&machine(false), vec![mv(1, work(G54), 100.0, 0.0, 10.0, None), g53_z0(2)]);
        assert!(f.past.is_empty(), "{:?}", f.past);
        assert_eq!(window(&f, G54, 'X').high_line, 1);
        // A G28 home of Z alone is the same.
        let mut home = g53_z0(2);
        home.kind = NcMotionKind::Home { axes: vec!['Z'] };
        let f = run(&machine(false), vec![mv(1, work(G54), 100.0, 0.0, 10.0, None), home]);
        assert!(f.past.is_empty(), "{:?}", f.past);
    }

    #[test]
    fn z_at_home_after_g53_or_a_tool_change_is_not_counted_as_offset_reach() {
        // G54 Z50 with a 100 mm tool reaches 150 on Z; then Z goes home (machine 0) and the
        // program moves in X and Y with no Z word. Z's window stays from line 1 alone: up to
        // 0 − 150, never narrowed by the home Z of 0 counted as reach.
        let want = |f: &PostedFit| {
            let z = window(f, G54, 'Z');
            assert!(near(z, -508.0 - 150.0 + 0.01, -150.01) && (z.low_line, z.high_line) == (1, 1), "{z:?}");
        };
        want(&run(&machine(false), vec![mv(1, work(G54), 0.0, 0.0, 50.0, None), g53_z0(2), xy(3, 10.0, 10.0), xy(4, 20.0, 10.0)]));
        let mut change = g53_z0(2);
        change.kind = NcMotionKind::ToolChange { tool: 2, by_hand: false };
        change.mode = work(G54);
        change.target = NcAxes { x: Some(0.0), y: Some(0.0), z: None, ..NcAxes::default() };
        want(&run(&machine(false), vec![mv(1, work(G54), 0.0, 0.0, 50.0, None), change, xy(3, 10.0, 10.0)]));
        // And a Z word sets it back to offset reach: Z−10 widens the low end.
        let f = run(
            &machine(false),
            vec![mv(1, work(G54), 0.0, 0.0, 50.0, None), g53_z0(2), xy(3, 10.0, 10.0), mv(4, work(G54), 10.0, 10.0, -10.0, None)],
        );
        assert_eq!(window(&f, G54, 'Z').low_line, 4);
    }

    #[test]
    fn a_dogleg_corner_from_home_z_does_not_narrow_the_z_window() {
        // From G53 Z0 a rapid moves X, Y and Z together in G54: its corner, where Z is still on
        // its way down from home, is not counted as G54 reach (every axis stays between the ends).
        let mut down = mv(3, work(G54), 100.0, 20.0, 50.0, None);
        down.kind = NcMotionKind::Rapid;
        let f = run(&machine(false), vec![mv(1, work(G54), 0.0, 0.0, 50.0, None), g53_z0(2), down]);
        let z = window(&f, G54, 'Z');
        assert!(near(z, -508.0 - 150.0 + 0.01, -150.01), "{z:?}");
    }
}
