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
use solidcraft_cam_sheet::SheetUnits;
use solidcraft_cam_sim::machine::{MachineFinding, NotChecked, PostedCheck, PostedReport, TimeOptions, check_posted, program_time, tool_lengths};
use solidcraft_doc::manufacture::Manufacture;
use solidcraft_doc::manufacture::model::{AxisKind, FindingKind, Machine, NcMotion, NcTime, OffsetFrom, OffsetPlace, Setup, TOO_LONG, WorkOffset};

use super::manufacture_output::length_words;

/// A range to probe an offset in narrower than this (mm, .250 in) is easily missed, so it is said.
const TIGHT_RANGE: f64 = 6.35;

/// What the machine check says about one setup's programs.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct MachineLines {
    /// Problems, said in red: an axis past its travel, a program wider than an axis, a collision.
    pub(crate) alerts: Vec<String>,
    /// What was not checked, and why (red, like every check that did not run).
    pub(crate) unchecked: Vec<String>,
    /// What to look at: a tight range to probe an offset in, an axis near its travel.
    pub(crate) notes: Vec<String>,
    /// What the check rests on, and a range so wide any probed offset is in it. Nothing to do.
    pub(crate) details: Vec<String>,
    /// How long the programs take on the machine, one after the other. `None` with nothing
    /// posted, no machine, a control whose programs are not read back (only Haas so far), or the
    /// check stopped.
    pub(crate) time: Option<NcTime>,
}

/// Why a toolpath can't fit the machine its setup is on, wherever the part sits on the table: one
/// line for each of X and Y it goes further along than the machine travels. Only for a tool that
/// stands straight up all along (`Motion::xy_range` of a toolpath with no tilt): the setup's X and Y
/// are then the machine's.
pub(crate) fn past_travel(machine: &Machine, goes: [Option<(f64, f64)>; 2]) -> Vec<FindingKind> {
    let name = machine.name.replace("{}", "");
    ['X', 'Y']
        .into_iter()
        .zip(goes)
        .filter_map(|(axis, range)| {
            let (lo, hi) = range?;
            let travel = machine.travel(axis)?;
            (hi - lo > travel + SAME).then(|| {
                let text = format!("{TOO_LONG}{name}: it goes {{}} along {axis}, and the machine travels {{}}, wherever the part sits");
                FindingKind::note(text, &[hi - lo, travel])
            })
        })
        .collect()
}

/// Two lengths this close are the same one, mm.
const SAME: f64 = 1e-6;

/// Names each section's operation in `time`. `posted` says which operations (by id) are in the
/// program: one left out must not take the time of another of its name.
pub(crate) fn name_operations(time: &mut NcTime, setup: &Setup, posted: &dyn Fn(&str) -> bool) {
    let posted: Vec<(&str, String)> = setup
        .operations
        .iter()
        .filter(|o| !o.suppressed && posted(&o.id))
        .map(|o| (o.id.as_str(), cam_post::haas::operation_comment(&o.name)))
        .collect();
    time.name_operations(&posted);
}

/// The posted `programs` of `setup` checked on its machine, in `units`, asking `cancel` as the
/// replay goes.
pub(crate) fn check_programs(
    m: &Manufacture,
    setup: &Setup,
    programs: &[cam_post::Program],
    units: impl Into<SheetUnits>,
    cancel: &dyn Fn() -> bool,
) -> MachineLines {
    let units = units.into();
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
    // Where each offset the program runs in sits on the machine, when known (#433): the setup's
    // own, and in a setup cut in several vises each vise's (`RunOn::offset_place`). With every one
    // known the whole program is checked on the machine, each part in its own offset; else each
    // offset's window.
    let placed = placed_offsets(setup);
    let known: Vec<_> = placed.iter().filter_map(|(o, p)| p.map(|p| (*o, p))).collect();
    let offsets = (known.len() == placed.len()).then(|| known.iter().map(|(o, p)| (*o, p.at)).collect::<Vec<_>>());
    // A place worked out from a table nobody measured proves nothing: the ranges to probe the
    // offset in are given as well, and it is said in red.
    let from_table = |p: &OffsetPlace| matches!(p.from, OffsetFrom::Fixture { .. });
    let nominal = offsets.is_some()
        && known.iter().any(|(_, p)| from_table(p))
        && super::manufacture_on_machine::table(m, &machine.id).is_some_and(|t| !t.measured);
    if nominal {
        let names: Vec<String> = known.iter().filter(|(_, p)| from_table(p)).map(|(o, _)| offset_name(*o)).collect();
        out.unchecked.push(format!(
            "travel on the {} was checked with the maker's numbers for where its table is, not measured on this machine: probe {} inside the ranges given",
            machine.name,
            names.join(", ")
        ));
    }
    let places = if nominal { vec![offsets.clone(), None] } else { vec![offsets.clone()] };
    // Say where the check put each offset.
    if offsets.is_some() {
        for (o, p) in &known {
            out.details.push(format!(
                "{CHECKED_WITH}{} at X {}, Y {}, Z {} ({}): the check holds only if the offset is set there",
                offset_name(*o),
                length_words(p.at[0], units),
                length_words(p.at[1], units),
                length_words(p.at[2], units),
                match &p.from {
                    OffsetFrom::Typed => "typed in the setup".to_string(),
                    OffsetFrom::Fixture { use_id, .. } => {
                        let name = setup.workholding.iter().find(|u| u.use_id() == use_id).map_or(use_id.as_str(), |u| u.def.name.as_str());
                        format!("worked out from where {name} is set on the table")
                    }
                }
            ));
        }
    } else if !known.is_empty() {
        let missing: Vec<String> = placed.iter().filter(|(_, p)| p.is_none()).map(|(o, _)| offset_name(*o)).collect();
        out.notes.push(format!(
            "Not checked on the machine as a whole: where {} sits on the table is not known, so every offset gets the range it must be probed in",
            missing.join(", ")
        ));
    }
    let posted: Vec<_> = setup.operations.iter().filter(|o| !o.suppressed).map(|o| (o.name.as_str(), o.compensation)).collect();
    let timing = TimeOptions {
        timing: solidcraft_cam_kinematics::timing(machine),
        published_tool_change: solidcraft_cam_kinematics::published_tool_change(machine),
        offsets: offsets.clone().unwrap_or_default(),
        tool_lengths: tool_lengths(&m.tools).0,
    };
    for p in programs {
        // A setup with one program names no program; a hand-loaded tool's own program is named.
        let of = if programs.len() > 1 { format!("O{}: ", p.number) } else { String::new() };
        let read = cam_post::haas::read_back_posted(&p.text, machine, &posted);
        match (program_time(&read, machine, &timing, cancel), &mut out.time) {
            (Some(t), Some(all)) => all.join(t),
            (Some(t), all) => *all = Some(t),
            (None, all) => *all = None,
        }
        for offsets in &places {
            match check_posted(&read, machine, &m.tools, offsets, None, cancel) {
                Ok(report) => say(&mut out, report, nominal, &of, machine, &read.motions, units),
                Err(e) => out.unchecked.push(format!("{of}the program could not be checked on the {}: {e}", machine.name)),
            }
        }
    }
    // The two runs can say the same thing.
    for lines in [&mut out.alerts, &mut out.unchecked, &mut out.notes, &mut out.details] {
        let mut seen = std::collections::HashSet::new();
        lines.retain(|l| seen.insert(l.clone()));
    }
    out
}

/// Where an offset has to be probed, after its axis; and how the line of where the check put one starts.
pub(crate) const PROBE_BETWEEN: &str = " must be probed between ";
pub(crate) const CHECKED_WITH: &str = "Checked on the machine with ";

/// Puts what one run of the check found in words. `by_range`: a red line sends the reader to the
/// ranges, so each is said whatever its width.
fn say(out: &mut MachineLines, report: PostedReport, by_range: bool, of: &str, machine: &Machine, motions: &[NcMotion], units: SheetUnits) {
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
                    let said = if by_range || w.highest - w.lowest < TIGHT_RANGE { &mut out.notes } else { &mut out.details };
                    said.push(format!(
                        "{of}{offset} {}{PROBE_BETWEEN}{} and {}",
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
            not_checked_lines(of, &fit.not_checked, motions, &mut out.unchecked);
        }
        PostedCheck::Full { check, not_checked } => {
            for f in &check.findings {
                match f {
                    MachineFinding::OutOfTravel { axis, value, line } => {
                        out.alerts.push(format!("{of}{axis} goes past its travel ({}) on line {line}", axis_value(machine, *axis, *value, units)));
                    }
                    MachineFinding::NearLimit { axis, limit, line, .. } => {
                        out.notes.push(format!("{of}{axis} comes near its travel ({}) on line {line}", axis_value(machine, *axis, *limit, units)));
                    }
                    MachineFinding::Collision { a, b, line, resolved, .. } => {
                        let may = if *resolved { "" } else { " (may: it could not be proved clear)" };
                        out.alerts.push(format!("{of}{a} and {b} collide on line {line}{may}"));
                    }
                }
            }
            out.unchecked.extend(check.not_checked.iter().map(|b| format!("{of}not checked on the machine: {b}")));
            not_checked_lines(of, not_checked, motions, &mut out.unchecked);
        }
    }
    out.notes.extend(report.notes);
    out.details.extend(report.rests_on);
}

/// Each work offset the setup's programs run in, with where it sits on the machine when typed:
/// the setup's own first, then each other vise it cuts a copy in (as readers take the setup:
/// a vise left out of the runs is not posted, so not asked).
fn placed_offsets(setup: &Setup) -> Vec<(WorkOffset, Option<&OffsetPlace>)> {
    let mut out = vec![(setup.wcs.offset, setup.offset_place.as_ref())];
    for run in setup.runs().iter().skip(1) {
        let at = setup.run_on.iter().find(|r| r.use_id == run.use_id).and_then(|r| r.offset_place.as_ref());
        if !out.iter().any(|(o, _)| *o == run.offset) {
            out.push((run.offset, at));
        }
    }
    out
}

/// In a setup cut in several vises with the holding vise's offset place typed: each other vise
/// whose typed place is not where its copy stands from the holding vise's (more than 0.001 in
/// off, along the WCS axes, which the offsets share), said in words: the
/// machine check takes the typed places, so the copies would be checked, and cut, off their stock.
pub(crate) fn places_off_spacing(s: &crate::Session, setup: &Setup, units: SheetUnits) -> Vec<String> {
    let mut out = Vec::new();
    let su = solidcraft_doc::manufacture::setup_for_readers(&s.doc.manufacture.setups, setup);
    let Some(holder) = su.offset_place.as_ref().map(|p| p.at) else { return out };
    if su.runs().len() < 2 {
        return out;
    }
    let runs = super::manufacture_runs::Runs::of(s, &su, &mut Vec::new());
    let all = su.runs();
    for (name, id, motion) in runs.placed().skip(1) {
        let Some(typed) = su.run_on.iter().find(|r| r.use_id == id).and_then(|r| r.offset_place.as_ref()).map(|p| p.at) else { continue };
        let Some(offset) = all.iter().find(|r| r.use_id == id).map(|r| r.offset) else { continue };
        let want = [holder[0] + motion.origin[0], holder[1] + motion.origin[1], holder[2] + motion.origin[2]];
        let off = (0..3).map(|k| (typed[k] - want[k]).abs()).fold(0.0, f64::max);
        if off > SPACING_TOLERANCE {
            let xyz = |p: [f64; 3]| format!("X {}, Y {}, Z {}", length_words(p[0], units), length_words(p[1], units), length_words(p[2], units));
            out.push(format!(
                "{} is typed at {}, but {name} stands where its part needs {} at {} ({} off): check the typed place or where the vise stands in the setup",
                offset_name(offset),
                xyz(typed),
                offset_name(offset),
                xyz(want),
                length_words(off, units)
            ));
        }
    }
    out
}

/// How far a typed offset place may be from where its vise's copy stands, mm (0.001 in).
const SPACING_TOLERANCE: f64 = 0.0254;

/// "Lines 80-95 not checked: <why>", one line for each operation and reason: the stretches of
/// one operation with one reason fold into one line, which names the first stretch and how many
/// more there are (Finn's UMC-750 3+2 run, 2026-12-19: about 100 red lines "not checked ...
/// under G254" for want of the work offset's place on the machine). `motions` say which
/// operation a line is in.
pub(crate) fn not_checked_lines(of: &str, stretches: &[NotChecked], motions: &[NcMotion], out: &mut Vec<String>) {
    let op_of = |line: usize| -> Option<&str> {
        let at = motions.partition_point(|m| m.line < line);
        let here = motions.get(at).filter(|m| m.line == line).or_else(|| at.checked_sub(1).and_then(|i| motions.get(i)));
        here.and_then(|m| m.section.as_deref())
    };
    let mut groups: Vec<(Option<&str>, &str, Vec<&NotChecked>)> = Vec::new();
    for n in stretches {
        let op = op_of(n.from);
        match groups.iter_mut().find(|(o, why, _)| *o == op && *why == n.why) {
            Some((_, _, list)) => list.push(n),
            None => groups.push((op, n.why.as_str(), vec![n])),
        }
    }
    let span = |n: &NotChecked| if n.from == n.to { format!("Line {}", n.from) } else { format!("Lines {}-{}", n.from, n.to) };
    for (op, why, list) in groups {
        let Some(first) = list.first() else { continue };
        if list.len() == 1 {
            out.push(format!("{of}{} not checked on the machine: {why}", span(first)));
            continue;
        }
        let lines: usize = list.iter().map(|n| n.to.saturating_sub(n.from) + 1).sum();
        let last = list.iter().map(|n| n.to).max().unwrap_or(first.to);
        let op = op.map_or_else(|| "Before the first toolpath".to_string(), str::to_string);
        out.push(format!(
            "{of}{op}: {} and {} more stretches to line {last} ({lines} lines in all) not checked on the machine: {why}",
            span(first).to_lowercase(),
            list.len() - 1
        ));
    }
}

/// A joint value as the shop reads it: a linear axis in `units`, a rotary in degrees (the check
/// holds radians).
fn axis_value(machine: &Machine, axis: char, value: f64, units: SheetUnits) -> String {
    let rotary = machine.head_axes.iter().chain(&machine.table_axes).any(|a| a.address == axis && a.kind == AxisKind::Rotary);
    if rotary { format!("{:.3}°", value.to_degrees()) } else { length_words(value, units) }
}

/// The offset as the program writes it.
pub(super) fn offset_name(o: WorkOffset) -> String {
    match o {
        WorkOffset::Standard { number } => format!("G{number}"),
        WorkOffset::Extended { p } => format!("G154 P{p}"),
    }
}
