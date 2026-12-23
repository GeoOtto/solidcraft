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
use solidcraft_cam_sim::machine::{MachineFinding, NotChecked, PostedCheck, TimeOptions, check_posted, program_time, tool_lengths};
use solidcraft_doc::manufacture::Manufacture;
use solidcraft_doc::manufacture::model::{AxisKind, Machine, NcTime, Setup, WorkOffset};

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
    /// How long the programs take on the machine, one after the other. `None` with nothing
    /// posted, no machine, a control whose programs are not read back (only Haas so far), or the
    /// check stopped.
    pub(crate) time: Option<NcTime>,
}

/// Names each section's operation in `time`: the program carries only the operation's comment, so
/// sections are matched in the order the operations are posted, and a name used twice goes to the
/// next operation of that name. Operations left out of the program are in no section.
fn name_operations(time: &mut NcTime, setup: &Setup) {
    let posted: Vec<(&str, String)> =
        setup.operations.iter().filter(|o| !o.suppressed).map(|o| (o.id.as_str(), cam_post::haas::operation_comment(&o.name))).collect();
    let mut next = 0;
    for s in &mut time.sections {
        let Some(name) = &s.name else { continue };
        // From after the last one found, else (a hand-loaded tool's own program) from the start.
        let at = (next..posted.len()).chain(0..next.min(posted.len())).find(|i| posted.get(*i).is_some_and(|(_, c)| c == name));
        if let Some((id, _)) = at.and_then(|i| posted.get(i)) {
            s.operation = Some((*id).to_string());
            next = at.map_or(next, |i| i + 1);
        }
    }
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
    let timing = TimeOptions {
        timing: solidcraft_cam_kinematics::timing(machine),
        offsets: offsets.clone().unwrap_or_default(),
        tool_lengths: tool_lengths(&m.tools).0,
    };
    for p in programs {
        // A setup with one program names no program; a hand-loaded tool's own program is named.
        let of = if programs.len() > 1 { format!("O{}: ", p.number) } else { String::new() };
        let read = cam_post::haas::read_back(&p.text, machine, &names);
        match (program_time(&read, machine, &timing, cancel), &mut out.time) {
            (Some(t), Some(all)) => all.join(t),
            (Some(t), all) => *all = Some(t),
            (None, all) => *all = None,
        }
        let report = match check_posted(&read, machine, &m.tools, &offsets, None, cancel) {
            Ok(r) => r,
            Err(e) => {
                out.unchecked.push(format!("{of}the program could not be checked on the {}: {e}", machine.name));
                continue;
            }
        };
        match &report.check {
            PostedCheck::Windows(fit) => {
                for past in &fit.past {
                    out.alerts.push(format!(
                        "{of}{} goes past its travel ({}) on line {}",
                        past.axis,
                        axis_value(machine, past.axis, past.limit, units),
                        past.line
                    ));
                }
                for w in &fit.windows {
                    let offset = offset_name(w.offset);
                    if w.fits() {
                        out.notes.push(format!(
                            "{of}{offset} {} must be probed between {} and {}",
                            w.axis,
                            length_words(w.lowest, units),
                            length_words(w.highest, units)
                        ));
                    } else {
                        out.alerts.push(format!(
                            "{of}the program reaches farther along {} in {offset} than the machine travels (lines {} and {}): no {offset} {} fits",
                            w.axis, w.low_line, w.high_line, w.axis
                        ));
                    }
                }
                not_checked_lines(&of, &fit.not_checked, &mut out.unchecked);
            }
            PostedCheck::Full { check, not_checked } => {
                for f in &check.findings {
                    match f {
                        MachineFinding::OutOfTravel { axis, value, line } => {
                            out.alerts
                                .push(format!("{of}{axis} goes past its travel ({}) on line {line}", axis_value(machine, *axis, *value, units)));
                        }
                        MachineFinding::NearLimit { axis, limit, line, .. } => {
                            out.notes
                                .push(format!("{of}{axis} comes near its travel ({}) on line {line}", axis_value(machine, *axis, *limit, units)));
                        }
                        MachineFinding::Collision { a, b, line, resolved, .. } => {
                            let may = if *resolved { "" } else { " (may: it could not be proved clear)" };
                            out.alerts.push(format!("{of}{a} and {b} collide on line {line}{may}"));
                        }
                    }
                }
                out.unchecked.extend(check.not_checked.iter().map(|b| format!("{of}not checked on the machine: {b}")));
                not_checked_lines(&of, not_checked, &mut out.unchecked);
            }
        }
        for n in report.notes {
            if !out.notes.contains(&n) {
                out.notes.push(n);
            }
        }
    }
    if let Some(t) = &mut out.time {
        name_operations(t, setup);
    }
    out
}

/// "Lines 80-95 not checked: <why>".
fn not_checked_lines(of: &str, stretches: &[NotChecked], out: &mut Vec<String>) {
    for n in stretches {
        let lines = if n.from == n.to { format!("Line {}", n.from) } else { format!("Lines {}-{}", n.from, n.to) };
        out.push(format!("{of}{lines} not checked on the machine: {}", n.why));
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
