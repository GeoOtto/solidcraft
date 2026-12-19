//! `cam.post`'s check of the posted programs on the machine (plan "Machine simulation from the
//! posted program"): each program the post wrote is read back (`cam_post::haas::read_back`) and
//! replayed on the setup's machine (`cam_sim::machine::check_posted`).
//!
//! When the setup says where its work offset sits on the machine (`Setup.offset_place`, typed in
//! the setup form), the whole program is checked on the machine. Otherwise (the shop probes the
//! offset at the machine) the check gives the rotaries' travel exactly and, for each offset and
//! linear axis, the range the probed offset must fall in. Under George's go-through rule (2026-12-08) nothing here holds the post:
//! a rotary past its travel, or a program wider than an axis travels, is said in red; the ranges
//! and what the check rests on are plain warnings; lines it could not follow are red "not
//! checked" lines, never silent.

use solidcraft_cam_post as cam_post;
use solidcraft_cam_sheet::DisplayUnits;
use solidcraft_cam_sim::machine::{MachineFinding, NotChecked, OffsetWindow, PostedCheck, PostedOffsets, check_posted};
use solidcraft_doc::manufacture::Manufacture;
use solidcraft_doc::manufacture::model::{AxisKind, Machine, NcReadBack, Setup, WorkOffset};

use super::manufacture_output::length_words;

/// What the machine check says about one setup's programs.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct MachineLines {
    /// Problems, said in red: an axis past its travel, a program wider than an axis, a collision.
    pub(crate) alerts: Vec<String>,
    /// What was not checked, and why (red, like every check that did not run).
    pub(crate) unchecked: Vec<String>,
    /// The offset ranges and what the check rests on.
    pub(crate) notes: Vec<String>,
}

/// The posted `programs` of `setup` checked on its machine, in `units`, asking `cancel` as the
/// replay goes.
pub(crate) fn check_programs(
    m: &Manufacture,
    setup: &Setup,
    programs: &[cam_post::Program],
    units: DisplayUnits,
    cancel: &dyn Fn() -> bool,
) -> MachineLines {
    let mut out = MachineLines::default();
    if programs.is_empty() {
        return out;
    }
    let Some(machine) = setup.machine.as_deref().and_then(|id| m.machines.iter().find(|x| x.id == id)) else {
        return out;
    };
    if machine.post != "haas-ngc" {
        out.unchecked.push(format!("the program was not checked on the {}: only Haas programs are read back so far", machine.name));
        return out;
    }
    // Where the setup's offset sits on the machine, when typed (#433): the whole program is then
    // checked on the machine; else each offset's window.
    let offsets = setup.offset_place.as_ref().map(|p| vec![(setup.wcs.offset, p.at)]);
    // The probing ranges are gone then, so say where the check put the offset (Verify Vera, #445).
    if let Some(p) = &setup.offset_place {
        out.notes.push(format!(
            "Checked on the machine with {} at X {}, Y {}, Z {} (typed in the setup): the check holds only if the offset is set there",
            offset_name(setup.wcs.offset),
            length_words(p.at[0], units),
            length_words(p.at[1], units),
            length_words(p.at[2], units)
        ));
    }
    let names: Vec<&str> = setup.operations.iter().filter(|o| !o.suppressed).map(|o| o.name.as_str()).collect();
    for p in programs {
        // A setup with one program names no program; a hand-loaded tool's own program is named.
        let of = if programs.len() > 1 { format!("O{}: ", p.number) } else { String::new() };
        let read = cam_post::haas::read_back(&p.text, machine, &names);
        let base = check_reading(m, machine, &offsets, &read, &of, units, cancel);
        // Each offset's window, narrowed by every turned reading below (Verify Vera, #496):
        // the zero must fit the part as drawn and turned each way.
        let mut windows: Vec<Window> = base.windows.iter().map(|w| Window { w: w.clone(), low_turn: None, high_turn: None }).collect();
        // A program turned by a probed angle (G68 R#520 after its check) is also read with the
        // part turned each way as far as the check lets it, so fixtures and travel are checked
        // at the worst turn; only what that adds is said, with the turn it came from. Only the
        // ends are read: a point's coordinate peaks inside the range only within b of the axis,
        // by at most r b^2 / 2 (0.02 mm at 500 mm and 0.5 degrees), below the travel margins.
        let mut turned_lines = MachineLines::default();
        let mut stopped = false;
        for (v, b) in cam_post::haas::probed_turns(&p.text) {
            let mut whole = true;
            for turn in [b, -b] {
                let with = format!(" (with the part turned {}, the angle probe's tolerance)", degrees(turn));
                if stopped || cancel() {
                    stopped = true;
                    whole = false;
                    turned_lines.unchecked.push(format!("{of}the program was not checked with the part turned {}: stopped", degrees(turn)));
                    continue;
                }
                let read = cam_post::haas::read_back_probed(&p.text, machine, &names, &[(v, turn)]);
                let turned = check_reading(m, machine, &offsets, &read, &of, units, cancel);
                for a in turned.lines.alerts {
                    if !base.lines.alerts.contains(&a) {
                        let a = format!("{a}{with}");
                        if !turned_lines.alerts.contains(&a) {
                            turned_lines.alerts.push(a);
                        }
                    }
                }
                // A stretch the drawn reading also left out (the probe cycle, the turn itself)
                // is the same stretch, said once; anything else the turn could not check is said.
                for (at, u) in turned.unchecked {
                    let known = match at {
                        Some(at) => base.unchecked.iter().any(|(x, _)| *x == Some(at)),
                        None => base.unchecked.iter().any(|(_, x)| *x == u),
                    };
                    if !known {
                        whole = false;
                        turned_lines.unchecked.push(format!("{u}{with}"));
                    }
                }
                for t in turned.windows {
                    narrow(&mut windows, t, turn);
                }
            }
            if whole {
                turned_lines.notes.push(format!(
                    "{of}also checked with the part turned {} and {} (the angle probe's tolerance, #{v})",
                    degrees(b),
                    degrees(-b)
                ));
            }
        }
        merge(&mut out, base.lines);
        out.unchecked.extend(base.unchecked.into_iter().map(|(_, u)| u));
        for w in &windows {
            window_lines(&of, w, units, &mut out);
        }
        merge(&mut out, turned_lines);
        if stopped {
            return out;
        }
    }
    out
}

/// What one reading of a program gives: its lines, what it left out (with the stretch of the
/// program, when it is one) and each offset's window, said only once every reading is in.
struct Reading {
    lines: MachineLines,
    unchecked: Vec<(Option<(usize, usize)>, String)>,
    windows: Vec<OffsetWindow>,
}

/// An offset's window, and the turn that set each end when a turned reading did.
struct Window {
    w: OffsetWindow,
    low_turn: Option<f64>,
    high_turn: Option<f64>,
}

/// `windows` narrowed by `t`, the window a reading with the part turned `turn` gives.
fn narrow(windows: &mut Vec<Window>, t: OffsetWindow, turn: f64) {
    let Some(w) = windows.iter_mut().find(|w| w.w.offset == t.offset && w.w.axis == t.axis) else {
        windows.push(Window { low_turn: Some(turn), high_turn: Some(turn), w: t });
        return;
    };
    if t.lowest > w.w.lowest {
        w.w.lowest = t.lowest;
        w.w.low_line = t.low_line;
        w.low_turn = Some(turn);
    }
    if t.highest < w.w.highest {
        w.w.highest = t.highest;
        w.w.high_line = t.high_line;
        w.high_turn = Some(turn);
    }
}

/// The range an offset must be probed in, or the red line when none fits.
fn window_lines(of: &str, window: &Window, units: DisplayUnits, out: &mut MachineLines) {
    let w = &window.w;
    let offset = offset_name(w.offset);
    let turns: Vec<String> = [window.low_turn, window.high_turn].into_iter().flatten().map(degrees).fold(Vec::new(), |mut v, t| {
        if !v.contains(&t) {
            v.push(t);
        }
        v
    });
    if w.fits() {
        let narrowed = if turns.is_empty() { String::new() } else { format!(" (narrowed so the part turned {} also fits)", turns.join(" and ")) };
        out.notes.push(format!(
            "{of}{offset} {} must be probed between {} and {}{narrowed}",
            w.axis,
            length_words(w.lowest, units),
            length_words(w.highest, units)
        ));
    } else {
        let with =
            if turns.is_empty() { String::new() } else { format!(" (with the part turned {}, the angle probe's tolerance)", turns.join(" and ")) };
        out.alerts.push(format!(
            "{of}the program reaches farther along {} in {offset} than the machine travels (lines {} and {}): no {offset} {} fits{with}",
            w.axis, w.low_line, w.high_line, w.axis
        ));
    }
}

/// One reading of a program checked on `machine`, each line starting `of`.
fn check_reading(
    m: &Manufacture,
    machine: &Machine,
    offsets: &PostedOffsets,
    read: &NcReadBack,
    of: &str,
    units: DisplayUnits,
    cancel: &dyn Fn() -> bool,
) -> Reading {
    let mut out = Reading { lines: MachineLines::default(), unchecked: Vec::new(), windows: Vec::new() };
    let report = match check_posted(read, machine, &m.tools, offsets, None, cancel) {
        Ok(r) => r,
        Err(e) => {
            out.unchecked.push((None, format!("{of}the program could not be checked on the {}: {e}", machine.name)));
            return out;
        }
    };
    match &report.check {
        PostedCheck::Windows(fit) => {
            for past in &fit.past {
                out.lines.alerts.push(format!(
                    "{of}{} goes past its travel ({}) on line {}",
                    past.axis,
                    axis_value(machine, past.axis, past.limit, units),
                    past.line
                ));
            }
            out.windows = fit.windows.clone();
            not_checked_lines(of, &fit.not_checked, &mut out.unchecked);
        }
        PostedCheck::Full { check, not_checked } => {
            for f in &check.findings {
                match f {
                    MachineFinding::OutOfTravel { axis, value, line } => {
                        out.lines
                            .alerts
                            .push(format!("{of}{axis} goes past its travel ({}) on line {line}", axis_value(machine, *axis, *value, units)));
                    }
                    MachineFinding::NearLimit { axis, limit, line, .. } => {
                        out.lines
                            .notes
                            .push(format!("{of}{axis} comes near its travel ({}) on line {line}", axis_value(machine, *axis, *limit, units)));
                    }
                    MachineFinding::Collision { a, b, line, resolved, .. } => {
                        let may = if *resolved { "" } else { " (may: it could not be proved clear)" };
                        out.lines.alerts.push(format!("{of}{a} and {b} collide on line {line}{may}"));
                    }
                }
            }
            out.unchecked.extend(check.not_checked.iter().map(|b| (None, format!("{of}not checked on the machine: {b}"))));
            not_checked_lines(of, not_checked, &mut out.unchecked);
        }
    }
    for n in report.notes {
        if !out.lines.notes.contains(&n) {
            out.lines.notes.push(n);
        }
    }
    out
}

/// `from`'s lines added to `out`, each note once.
fn merge(out: &mut MachineLines, from: MachineLines) {
    out.alerts.extend(from.alerts);
    out.unchecked.extend(from.unchecked);
    for n in from.notes {
        if !out.notes.contains(&n) {
            out.notes.push(n);
        }
    }
}

/// An angle in degrees as a turn is written: "+0.5°", "-0.5°".
fn degrees(d: f64) -> String {
    format!("{d:+}°")
}

/// "Lines 80-95 not checked: <why>".
fn not_checked_lines(of: &str, stretches: &[NotChecked], out: &mut Vec<(Option<(usize, usize)>, String)>) {
    for n in stretches {
        let lines = if n.from == n.to { format!("Line {}", n.from) } else { format!("Lines {}-{}", n.from, n.to) };
        out.push((Some((n.from, n.to)), format!("{of}{lines} not checked on the machine: {}", n.why)));
    }
}

/// A joint value as the shop reads it: a linear axis in `units`, a rotary in degrees (the check
/// holds radians).
fn axis_value(machine: &Machine, axis: char, value: f64, units: DisplayUnits) -> String {
    let rotary = machine.head_axes.iter().chain(&machine.table_axes).any(|a| a.address == axis && a.kind == AxisKind::Rotary);
    if rotary { format!("{:.3}°", value.to_degrees()) } else { length_words(value, units) }
}

/// The offset as the program writes it.
fn offset_name(o: WorkOffset) -> String {
    match o {
        WorkOffset::Standard { number } => format!("G{number}"),
        WorkOffset::Extended { p } => format!("G154 P{p}"),
    }
}
