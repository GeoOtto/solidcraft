//! The Haas Next Generation Control (NGC) mill post.
//!
//! Written from Haas's public mill programming documentation: the NGC mill operator's manual's
//! G-code and M-code chapters, and the code pages
//! <https://www.haascnc.com/service/codes-settings.type=gcode.machine=mill.value=G234.html> (TCPC)
//! and <https://www.haascnc.com/service/codes-settings.type=gcode.machine=mill.value=G254.html>
//! (DWO; its sample program re-states X Y, then Z, after each rotary move and before cutting). One post serves every Haas mill the
//! shop runs, the classic-control VM-3 included.
//!
//! What it writes, toolpath by toolpath:
//! - 3-axis: `G00 G53 Z0.` retract, the work offset (`G54`-`G59`, `G110`-`G129`, `G154 P1`-`P99`),
//!   spindle, `G43 H` with coolant, then the moves (`G00`/`G01`/`G02`/`G03`, arcs with
//!   incremental `I J K` in `G17`/`G18`/`G19`, helical arcs included) and canned cycles
//!   (`G81`/`G82`/`G83`/`G73`/`G84`/`G85`/`G89`, with `G98`).
//! - 3+2 on a machine with Dynamic Work Offset: rotaries positioned, then `G254`, then `X Y` and
//!   `Z` in separate blocks (Haas: an XY and a Z position must follow G254 before cutting). Under
//!   DWO the control shifts the origin for the pivots but does not rotate the coordinates, so the
//!   post writes each point as it stands once the table has turned (machine-aligned axes about
//!   the WCS origin). `G255` cancels it before any rotary move and at the end.
//! - Simultaneous 5-axis with Tool Center Point Control: rotaries at zero, `G234 H` (the H word
//!   must share G234's block), then tool-tip positions in the part's own coordinates, which turn
//!   with the table, with the rotary angles from [`RotaryKinematics`](crate::RotaryKinematics).
//!   Haas: do not program rapid moves while TCPC is active (tool-tip position is not held in
//!   rapid rotary moves), so every rapid in it is a straight `G01` at the machine's top feed.
//!   `G49` cancels it.
//! - A continuous rotary (C on the UMCs) keeps counting through a wrapped or spiral cut, past
//!   360 degrees, and is rewound once with `G91 G28 C0.` before the next rotary move or the end of
//!   the program, when it stands more than half a turn from zero. With Setting 108 (Quick Rotary
//!   G28) on, G28 returns a rotary to zero the shortest way (Haas, "Taking the Most Direct
//!   Route", <https://www.haas.co.uk/?p=1290>: from 10 degrees it turns -10 instead of 350); the
//!   shop runs its UMCs that way (George, 2026-12-07). A plain `C0.` would turn back through
//!   every turn wound.
//! - Rapids outside TCPC that move Z and XY go in two blocks, Z first going up and XY first
//!   going down, safe whether G00 runs as a straight line or a dog-leg (Haas Setting 335).
//! - A drilling cycle's R plane must be at or above the hole's top: the cycle reaches R at rapid.
//! - Contour smoothing `G187 P<level>` per section when [`PostOptions::smoothing`] is set.
//! - Cutter compensation (cam-plan "Plan - Cutter compensation"): Wear and Inverse wear post
//!   `G01 G41|G42 D<n> X Y` on each straight lead-in and `G01 G40 X Y` on each lead-out; Control
//!   posts the part-edge profile the same way once it is proved to be the checked tool-centre path
//!   offset by the tool radius. Computer (the default) posts no G41/G42.
//! - Engraved text as Haas's own cycle, `G47` (mill G-codes, "G47 Text Engraving (Group 00)"):
//!   `P0` the text as typed, `P1` a serial number the control counts up in macro variable #599,
//!   one `#` per digit; then `G80`. No date mode until a Haas page for one is cited.
//! - Probing with the Renishaw Inspection Plus macros (Renishaw H-2000-6222, the copy Haas
//!   publishes): `G65 P9832` probe on (p. 9-22), `G65 P9810` protected moves (p. 5-2), `P9811`
//!   surface (p. 7-2), `P9812` web or pocket (p. 7-5), `P9814` boss or bore (p. 7-9), each with
//!   `Q` overtravel and `S` naming the setup's work offset (p. 3-2), then `G65 P9833` (p. 9-23).

use cad_values::Vec3;
use solidcraft_cam_model::{
    AxisKind, CompSide, CompSpan, Compensation, Coolant, DrillCycle, EngraveContent, Machine, ManualAction, Move, MoveKind, ProbeAxis, ProbeCycle,
    ProbeUpdate, Tool, ToolKind, Toolpath, WorkOffset,
};
use solidcraft_math::Vec3Geom;

use crate::arc::Arc;
use crate::format::{comment_text, int, num};
use crate::writer::Writer;
use crate::{PostError, PostJob, Units};

/// The corner tolerance asked of the control (`G187 P3 E`) around engraved text with sharp
/// corners: 0.0005 in (0.0127 mm), this post's choice, small beside a letter's stroke.
const SHARP_CORNER_TOLERANCE: f64 = 0.0127;

/// One engraved text, as the toolpath gives it.
struct Engraving<'m> {
    content: &'m EngraveContent,
    height: f64,
    angle: f64,
    depth: f64,
    retract: f64,
    feed: f64,
    plunge_feed: f64,
    sharp_corners: bool,
}

pub(crate) const MM_PER_INCH: f64 = 25.4;

/// Whether `tp` is a Manual NC entry's toolpath (it holds a [`MoveKind::Manual`] move).
/// Why `tp` is left out, as the warning says it: for a Manual NC stop or optional stop, also that
/// the program does not stop there (Verify Vera on #313).
pub(crate) fn left_out_why(tp: &Toolpath, why: &str) -> String {
    let stop = tp.moves.iter().any(|m| matches!(m.kind, MoveKind::Manual { action: ManualAction::Stop { .. } | ManualAction::OptionalStop }));
    if stop { format!("{why}. The program does NOT stop here") } else { why.to_string() }
}

pub(crate) fn is_manual(tp: &Toolpath) -> bool {
    tp.moves.iter().any(|m| matches!(m.kind, MoveKind::Manual { .. }))
}
/// How far a unit vector may be from another and still count as the same direction.
const AXIS_TOLERANCE: f64 = 1.0e-7;

/// Post `job` for a Haas NGC mill as one program. A job with a hand-loaded tool makes several
/// programs and is refused here: use [`post_programs`].
pub fn post(job: &PostJob<'_>) -> Result<String, PostError> {
    post_with_warnings(job).map(|(text, _)| text)
}

/// [`post`], with the program's warnings ([`crate::PostWarning`]).
pub fn post_with_warnings(job: &PostJob<'_>) -> Result<(String, Vec<crate::PostWarning>), PostError> {
    let runs = runs(job)?;
    if runs.len() > 1 {
        return Err(PostError::SeveralPrograms(runs.len()));
    }
    post_one(job, None)
}

/// Post `job` for a Haas NGC mill as one or more programs. A tool marked
/// `manual_tool_change` gets a program of its own, with no tool change in it: the shop loads it
/// by hand before cycle start (George, 2026-12-05: "We typically post one program per tool in
/// that case and manually change the tool"). Machining order is kept: the toolpaths are cut into
/// programs wherever they switch between changer tools and a hand-loaded tool, numbered from
/// `program_number` up, one apart: the caller checks those numbers are free on the control.
///
/// The control still believes its last changer tool is in the spindle while a hand-loaded
/// program runs, so a hand-loaded program says at its start which tool to put away and at its
/// end which to put back before the next program; the post does not guess any other procedure.
pub fn post_programs(job: &PostJob<'_>) -> Result<Vec<crate::Program>, PostError> {
    post_programs_with(job, post_one)
}

/// One program of a job as text; the second argument is `Some` for a hand-loaded tool's program
/// and holds the changer tool the control believes is in the spindle, if any.
/// It returns the text and the program's warnings.
pub(crate) type PostOne = fn(&PostJob<'_>, Option<Option<u32>>) -> Result<(String, Vec<crate::PostWarning>), PostError>;

/// [`post_programs`] for any control: the split into programs is the same, and `post_one` writes
/// each in its control's words.
pub(crate) fn post_programs_with(job: &PostJob<'_>, post_one: PostOne) -> Result<Vec<crate::Program>, PostError> {
    let runs = runs(job)?;
    if runs.len() <= 1 && job.program_names.is_empty() {
        let hand = runs.first().and_then(|r| r.hand_loaded);
        let (text, warnings) = post_one(job, None)?;
        return Ok(vec![crate::Program {
            number: job.program_number,
            name: program_name(&job.comment, hand),
            text,
            hand_loaded_tool: hand,
            warnings,
        }]);
    }
    if !job.program_names.is_empty() && job.program_names.len() != runs.len() {
        return Err(PostError::ProgramNames { given: job.program_names.len(), pieces: runs.len() });
    }
    let mut out = Vec::with_capacity(runs.len());
    // The changer tool the control believes is in the spindle.
    let mut in_spindle: Option<u32> = None;
    for (i, run) in runs.iter().enumerate() {
        let given = job.program_names.get(i);
        let number = match given {
            Some((n, _)) => *n,
            None => u32::try_from(i).ok().and_then(|i| job.program_number.checked_add(i)).unwrap_or(u32::MAX),
        };
        if !(1..=99_999).contains(&number) {
            return Err(PostError::ProgramNumber(number));
        }
        if out.iter().any(|p: &crate::Program| p.number == number) {
            return Err(PostError::ProgramNumberTwice(number));
        }
        let mut setups = Vec::new();
        for (si, from, to) in &run.ranges {
            let (Some(s), true) = (job.setups.get(*si), from <= to) else { continue };
            if let Some(toolpaths) = s.toolpaths.get(*from..*to) {
                setups.push(crate::PostSetup { setup: s.setup, toolpaths });
            }
        }
        let name = match given {
            Some((_, n)) => n.clone(),
            None => program_name(&job.comment, run.hand_loaded),
        };
        let sub = PostJob {
            program_number: number,
            comment: name.clone(),
            program_names: Vec::new(),
            machine: job.machine,
            tools: job.tools,
            setups,
            kinematics: job.kinematics,
            options: job.options.clone(),
        };
        let (text, warnings) = post_one(&sub, if run.hand_loaded.is_some() { Some(in_spindle) } else { None })?;
        if run.hand_loaded.is_none() {
            in_spindle = last_tool(job, run).or(in_spindle);
        }
        out.push(crate::Program { number, name, text, hand_loaded_tool: run.hand_loaded, warnings });
    }
    Ok(out)
}

/// The programs [`post_programs`] would make of `job`, in order, without posting them: one per
/// stretch of changer tools and one per hand-loaded tool. A caller that numbers and names its
/// programs by its own rule counts them here, then passes one entry per piece in
/// [`PostJob::program_names`](crate::PostJob::program_names).
pub fn plan_programs(job: &PostJob<'_>) -> Result<Vec<crate::Piece>, PostError> {
    let runs = runs(job)?;
    let mut out = Vec::with_capacity(runs.len());
    for run in &runs {
        let mut tools: Vec<u32> = Vec::new();
        for (si, from, to) in &run.ranges {
            let Some(s) = job.setups.get(*si) else { continue };
            for tp in s.toolpaths.get(*from..*to).unwrap_or_default().iter().filter(|tp| !is_manual(tp)) {
                // A toolpath whose tool is missing is left out when posted.
                let Ok(n) = find_tool(job.tools, tp).map(|t| t.number) else { continue };
                if !tools.contains(&n) {
                    tools.push(n);
                }
            }
        }
        out.push(crate::Piece { hand_loaded_tool: run.hand_loaded, tools });
    }
    Ok(out)
}

/// The number of the last tool a run uses (Manual NC entries, which have none, are passed over).
fn last_tool(job: &PostJob<'_>, run: &Run) -> Option<u32> {
    run.ranges.iter().rev().find_map(|(si, from, to)| {
        let toolpaths = job.setups.get(*si)?.toolpaths.get(*from..*to)?;
        toolpaths.iter().rev().filter(|tp| !is_manual(tp)).find_map(|tp| job.tools.iter().find(|t| t.id == tp.tool).map(|t| t.number))
    })
}

fn program_name(comment: &str, hand: Option<u32>) -> String {
    match hand {
        Some(n) if comment.trim().is_empty() => format!("T{n} BY HAND"),
        Some(n) => format!("{comment} - T{n} BY HAND"),
        None => comment.to_string(),
    }
}

/// Toolpaths that go in one program: (setup index, first toolpath, one past the last).
pub(crate) struct Run {
    pub(crate) hand_loaded: Option<u32>,
    pub(crate) ranges: Vec<(usize, usize, usize)>,
}

/// The job's toolpaths in order, cut wherever the tool switches between the changer and a
/// hand-loaded tool, or between two hand-loaded tools.
pub(crate) fn runs(job: &PostJob<'_>) -> Result<Vec<Run>, PostError> {
    // Every entry point (post, post_programs, plan_programs) comes through here first.
    job.options.check().map_err(PostError::Options)?;
    let mut runs: Vec<Run> = Vec::new();
    // Manual NC entries before the first tool: they go at the top of the first program.
    let mut lead: Vec<(usize, usize, usize)> = Vec::new();
    let extend = |ranges: &mut Vec<(usize, usize, usize)>, si: usize, ti: usize| match ranges.last_mut() {
        Some((last_si, _, end)) if *last_si == si && *end == ti => *end = ti + 1,
        _ => ranges.push((si, ti, ti + 1)),
    };
    for (si, s) in job.setups.iter().enumerate() {
        for (ti, tp) in s.toolpaths.iter().enumerate() {
            // A Manual NC entry has no tool, and a toolpath with no moves or a missing tool is
            // left out when posted: each goes in the program of the operation before it, or at the top of the
            // first one, and splits nothing (plan "Manual NC"; Verify Vera on #327: no
            // near-empty program of its own).
            if is_manual(tp) || has_no_moves(tp) || find_tool(job.tools, tp).is_err() {
                match runs.last_mut() {
                    Some(run) => extend(&mut run.ranges, si, ti),
                    None => extend(&mut lead, si, ti),
                }
                continue;
            }
            let key = find_tool(job.tools, tp).ok().and_then(|tool| tool.manual_tool_change.then_some(tool.number));
            match runs.last_mut() {
                Some(run) if run.hand_loaded == key => extend(&mut run.ranges, si, ti),
                Some(_) => runs.push(Run { hand_loaded: key, ranges: vec![(si, ti, ti + 1)] }),
                None => {
                    let mut ranges = std::mem::take(&mut lead);
                    extend(&mut ranges, si, ti);
                    runs.push(Run { hand_loaded: key, ranges });
                }
            }
        }
    }
    // Only Manual NC entries (and toolpaths with no moves): one program of them.
    if runs.is_empty() && !lead.is_empty() {
        runs.push(Run { hand_loaded: None, ranges: lead });
    }
    Ok(runs)
}

/// One program. `handover` is `Some` for a hand-loaded tool's program: the changer tool the
/// control believes is in the spindle, if any.
fn post_one(job: &PostJob<'_>, handover: Option<Option<u32>>) -> Result<(String, Vec<crate::PostWarning>), PostError> {
    if !(1..=99_999).contains(&job.program_number) {
        return Err(PostError::ProgramNumber(job.program_number));
    }
    let mut p = Haas::new(job);
    p.handover = handover.flatten();
    p.program()?;
    Ok((p.w.finish(), p.warnings))
}

/// How a toolpath's own coordinates become the words posted.
#[derive(Clone, Debug)]
enum Frame {
    /// The setup's WCS as is.
    Wcs,
    /// A work plane (origin, X, Y, Z in WCS). `dwo` holds the rotary angles when the table turns
    /// for it under G254; `None` when the plane's Z is the spindle's already.
    Plane { origin: Vec3, x: Vec3, y: Vec3, z: Vec3, dwo: Option<Vec<f64>> },
    /// Simultaneous multi-axis under G234, optionally written in a work plane.
    Tcpc { plane: Option<(Vec3, Vec3, Vec3, Vec3)> },
}

impl Frame {
    fn plane_to_wcs(plane: &Option<(Vec3, Vec3, Vec3, Vec3)>, p: Vec3, is_point: bool) -> Vec3 {
        match plane {
            Some((o, x, y, z)) => {
                let v = *x * p.x + *y * p.y + *z * p.z;
                if is_point { *o + v } else { v }
            }
            None => p,
        }
    }
}

#[derive(Clone)]
struct Haas<'a> {
    job: &'a PostJob<'a>,
    w: Writer,
    units: Units,
    rotaries: Vec<char>,
    /// Per rotary (in `rotaries` order): it has no travel limits, so it winds past 360 degrees.
    continuous: Vec<bool>,
    motion: Option<&'static str>,
    plane_code: &'static str,
    lin: [Option<String>; 3],
    rot: Vec<Option<String>>,
    feed: Option<String>,
    cycle: Option<String>,
    tool: Option<u32>,
    coolant: Coolant,
    dwo: bool,
    smoothing: Option<u8>,
    /// Whether the smoothing level last asked for was the finishing one.
    finishing: bool,
    angles: Option<Vec<f64>>,
    /// The tool tip, in the current toolpath's own frame, when known.
    pos: Option<Vec3>,
    /// The tool axis in WCS, in a simultaneous toolpath.
    axis: Option<Vec3>,
    /// The spindle speed of the current toolpath, for tapping feeds.
    rpm: f64,
    /// Z is at machine home (`G53 Z0.`) and nothing has moved it since.
    retracted: bool,
    /// This toolpath has already said that a feed was cut to the machine's maximum.
    clamp_noted: bool,
    /// In a hand-loaded tool's program: the changer tool the control believes is in the spindle.
    handover: Option<u32>,
    /// The tool in the spindle was loaded by hand.
    hand_loaded: Option<u32>,
    /// The words the next `Linear` move carries: `G41 D<n>`/`G42 D<n>` on a lead-in, `G40` on a
    /// lead-out.
    comp_word: Option<Vec<String>>,
    /// A tool has been called in this program (so an optional stop before a tool change is due).
    tools_seen: bool,
    /// A Manual NC stop or optional stop was the last thing written: a tool change right after
    /// it writes no second `M01`.
    stopped: bool,
    /// The next tool to stage, written after the new tool's `G43 H` (or `G234 H`) block, as the
    /// shop's programs do, so the changer finds it while the spindle is already cutting.
    stage: Option<u32>,
    /// What the programmer must know about this program, in program order.
    warnings: Vec<crate::PostWarning>,
}

impl<'a> Haas<'a> {
    fn new(job: &'a PostJob<'a>) -> Self {
        let rotary_axes: Vec<&solidcraft_cam_model::Axis> =
            job.machine.head_axes.iter().chain(job.machine.table_axes.iter()).filter(|a| a.kind == AxisKind::Rotary).collect();
        let rotaries: Vec<char> = rotary_axes.iter().map(|a| a.address.to_ascii_uppercase()).collect();
        let continuous: Vec<bool> = rotary_axes.iter().map(|a| a.limits.min.is_none() && a.limits.max.is_none()).collect();
        let n = rotaries.len();
        Self {
            job,
            w: Writer::new(job.options.sequence_numbers),
            units: job.options.units,
            rotaries,
            continuous,
            motion: None,
            plane_code: "G17",
            lin: [None, None, None],
            rot: vec![None; n],
            feed: None,
            cycle: None,
            tool: None,
            coolant: Coolant::Off,
            dwo: false,
            smoothing: None,
            finishing: false,
            angles: None,
            pos: None,
            axis: None,
            rpm: 0.0,
            retracted: false,
            clamp_noted: false,
            handover: None,
            stage: None,
            hand_loaded: None,
            comp_word: None,
            tools_seen: false,
            stopped: false,
            warnings: Vec::new(),
        }
    }

    fn machine(&self) -> &'a Machine {
        self.job.machine
    }

    // ----- words -------------------------------------------------------------------------------

    fn len(&self, mm: f64) -> String {
        match self.units {
            Units::Inch => num(mm / MM_PER_INCH, 4),
            Units::Millimetre => num(mm, 3),
        }
    }

    fn feed_value(&self, mm_per_min: f64) -> String {
        let max = self.machine().max_feed;
        let f = if max.is_finite() && max > 0.0 { mm_per_min.min(max) } else { mm_per_min };
        match self.units {
            Units::Inch => num(f / MM_PER_INCH, 2),
            Units::Millimetre => num(f, 1),
        }
    }

    fn motion_word(&mut self, g: &'static str) -> String {
        if self.motion == Some(g) {
            String::new()
        } else {
            self.motion = Some(g);
            g.to_string()
        }
    }

    /// Says once per toolpath, in a comment, that a feed was cut to the machine's maximum.
    fn note_clamp(&mut self, mm_per_min: f64) {
        let max = self.machine().max_feed;
        if !self.clamp_noted && max.is_finite() && max > 0.0 && mm_per_min > max {
            let note = format!("FEED LIMITED TO MACHINE MAXIMUM F{}", self.feed_value(max));
            self.w.comment(&note);
            self.clamp_noted = true;
        }
    }

    fn feed_word(&mut self, mm_per_min: f64) -> String {
        self.note_clamp(mm_per_min);
        let f = self.feed_value(mm_per_min);
        if self.feed.as_deref() == Some(f.as_str()) {
            String::new()
        } else {
            self.feed = Some(f.clone());
            format!("F{f}")
        }
    }

    /// X, Y and Z words for `p` (mm, posted frame), only the ones that change unless `force`.
    fn lin_words(&mut self, p: Vec3, force: [bool; 3]) -> Vec<String> {
        self.axis_words(p, [true; 3], force)
    }

    /// X and Y words only, both always written.
    fn xy_words(&mut self, p: Vec3) -> Vec<String> {
        self.axis_words(p, [true, true, false], [true, true, false])
    }

    fn axis_words(&mut self, p: Vec3, include: [bool; 3], force: [bool; 3]) -> Vec<String> {
        let mut out = Vec::new();
        for (i, (letter, v)) in [('X', p.x), ('Y', p.y), ('Z', p.z)].into_iter().enumerate() {
            if !include.get(i).copied().unwrap_or(false) {
                continue;
            }
            let s = self.len(v);
            let slot = self.lin.get_mut(i);
            if let Some(slot) = slot
                && (force.get(i).copied().unwrap_or(false) || slot.as_deref() != Some(s.as_str()))
            {
                out.push(format!("{letter}{s}"));
                *slot = Some(s);
                if letter == 'Z' {
                    self.retracted = false;
                }
            }
        }
        out
    }

    /// Rotary words for `angles` (radians), only the ones that change unless `force`.
    fn rot_words(&mut self, angles: &[f64], force: bool) -> Vec<String> {
        let mut out = Vec::new();
        for (i, (letter, a)) in self.rotaries.clone().into_iter().zip(angles.iter()).enumerate() {
            let s = num(a.to_degrees(), 3);
            if let Some(slot) = self.rot.get_mut(i)
                && (force || slot.as_deref() != Some(s.as_str()))
            {
                out.push(format!("{letter}{s}"));
                *slot = Some(s);
            }
        }
        out
    }

    /// `G00 G53 Z0.` unless Z is there already; every later position is posted in full.
    fn retract_z(&mut self) {
        if !self.retracted {
            self.w.block(&["G00", "G53", "Z0."]);
        }
        self.retracted = true;
        self.motion = Some("G00");
        self.lin = [None, None, None];
    }

    /// Rewinds each continuous rotary standing more than half a turn from zero with `G91 G28` (Haas
    /// Setting 108, Quick Rotary G28: back to zero the shortest way), so the next rotary move
    /// does not turn back through every turn a wrapped cut wound. Z must be retracted first. The
    /// rotary's next word is then written in full.
    fn unwind(&mut self) {
        let Some(angles) = self.angles.clone() else { return };
        let mut words = Vec::new();
        for (i, a) in angles.iter().enumerate() {
            let (Some(letter), Some(true)) = (self.rotaries.get(i), self.continuous.get(i).copied()) else { continue };
            if a.abs() > std::f64::consts::PI + 1.0e-9 {
                words.push(format!("{letter}0."));
                if let Some(slot) = self.rot.get_mut(i) {
                    *slot = None;
                }
            }
        }
        if words.is_empty() {
            return;
        }
        self.w.comment("UNWIND - SETTING 108 QUICK ROTARY G28 MUST BE ON");
        // G91: G28's axis word is then an intermediate point "where it is now", so the only motion
        // is the Setting 108 return. Under G90 it would first be an ordinary absolute move to
        // work C0, the long wind-back itself (and work C0 is not machine C0 under a C offset).
        // The block after it always restates G90.
        let mut b = vec!["G91".to_string(), "G28".to_string()];
        b.extend(words);
        self.w.block(&b);
        self.motion = None;
        self.angles = Some(
            angles
                .iter()
                .enumerate()
                .map(|(i, a)| if self.continuous.get(i).copied() == Some(true) && a.abs() > std::f64::consts::PI + 1.0e-9 { 0.0 } else { *a })
                .collect(),
        );
    }

    fn zeros(&self) -> Vec<f64> {
        vec![0.0; self.rotaries.len()]
    }

    // ----- program -----------------------------------------------------------------------------

    fn program(&mut self) -> Result<(), PostError> {
        let job = self.job;
        // Every toolpath's tool, or why the toolpath is left out, before anything is written
        // (George, 2026-12-08: things go through by default; an operation is left out only where
        // the control has no correct code for it, and the rest is posted).
        // Per toolpath of the job: its tool, `None` for a Manual NC entry, or why it is left out.
        let mut order: Vec<Result<Option<&Tool>, String>> = Vec::new();
        for s in &job.setups {
            if let Some(m) = &s.setup.machine
                && m != &job.machine.id
            {
                // Posted for this machine as asked, with a warning (Verify Vera, go-through rule).
                self.warnings.push(crate::PostWarning {
                    operation: None,
                    text: format!("setup `{}` is set up for machine `{m}`, but this program is posted for `{}`", s.setup.name, job.machine.id),
                    left_out: false,
                });
            }
            // A work offset the control doesn't have: that setup's operations are left out, the
            // rest of the job posts.
            if let Err(e) = work_offset(s.setup.wcs.offset) {
                order.extend(s.toolpaths.iter().map(|_| Err(format!("setup `{}`: {e}", s.setup.name))));
                continue;
            }
            for tp in s.toolpaths {
                if has_no_moves(tp) {
                    order.push(Err(no_moves_why(tp)));
                    continue;
                }
                // A Manual NC entry has no tool (Ok(None)); one that doesn't check is left out.
                if is_manual(tp) {
                    order.push(validate(tp).map(|()| None));
                    continue;
                }
                let Ok(tool) = find_tool(job.tools, tp) else {
                    order.push(Err(format!("its tool `{}` is not in the job's tools", tp.tool)));
                    continue;
                };
                // Tools are told apart by number: two with one number get no M06 between them.
                if let Some(other) = order.iter().flatten().flatten().find(|t| t.number == tool.number && t.id != tool.id) {
                    let text = format!(
                        "tools `{}` and `{}` both have number T{}: the control can't tell them apart, changes no tool between them and uses one length offset for both, so the second cuts with the first one's length (wrong Z)",
                        other.id, tool.id, tool.number
                    );
                    if !self.warnings.iter().any(|w| w.text == text) {
                        self.warnings.push(crate::PostWarning::about(&tp.operation, text));
                    }
                }
                order.push(Ok(Some(tool)));
            }
        }
        // A toolpath can turn out to have no correct code only while it is written (its frame,
        // its moves). It is then marked left out and the program written again from the start,
        // so nothing before it (the next tool staged, the tool list) counts on it. Each pass
        // leaves out one more toolpath or is the last.
        let start = self.clone();
        loop {
            match self.write_program(&mut order)? {
                None => return Ok(()),
                Some((index, why)) => {
                    if let Some(slot) = order.get_mut(index) {
                        *slot = Err(why);
                    }
                    *self = start.clone();
                }
            }
        }
    }

    /// Writes the program with the toolpaths `order` leaves out. `Some((index, why))` when
    /// toolpath `index` (counted over the whole job) turned out to have no correct code.
    fn write_program(&mut self, order: &mut [Result<Option<&'a Tool>, String>]) -> Result<Option<(usize, String)>, PostError> {
        let job = self.job;
        self.w.raw("%");
        let name = comment_text(&job.comment);
        if name.is_empty() {
            self.w.raw(format!("O{:05}", job.program_number));
        } else {
            self.w.raw(format!("O{:05} ({name})", job.program_number));
        }
        self.w.comment(&job.machine.name);
        let mut listed: Vec<u32> = Vec::new();
        for t in order.iter().flatten().flatten() {
            if !listed.contains(&t.number) {
                listed.push(t.number);
                let line = format!("T{} D={} CR={} - {}", t.number, self.len(t.diameter), self.len(t.corner_radius), t.description);
                self.w.comment(&line);
            }
        }
        self.safe_start();

        let mut index = 0usize;
        for s in &job.setups {
            let op = match s.setup.op_number {
                Some(n) => format!("OP{n} - {}", s.setup.name),
                None => s.setup.name.clone(),
            };
            self.w.comment(&op);
            // Empty only for a setup whose operations are all left out (see above).
            let offset = work_offset(s.setup.wcs.offset).unwrap_or_default();
            for tp in s.toolpaths {
                let tool = match order.get(index) {
                    Some(Ok(Some(t))) => *t,
                    Some(Ok(None)) => {
                        index += 1;
                        if let Some(MoveKind::Manual { action }) = tp.moves.iter().map(|m| &m.kind).find(|k| matches!(k, MoveKind::Manual { .. })) {
                            self.manual(action);
                        }
                        continue;
                    }
                    Some(Err(why)) => {
                        index += 1;
                        self.leave_out(&tp.operation, left_out_why(tp, why));
                        continue;
                    }
                    None => return Err(PostError::Toolpath(tp.operation.clone(), "no tool".into())),
                };
                // The next tool is staged only if the changer holds it.
                let next = order
                    .iter()
                    .skip(index + 1)
                    .flatten()
                    .flatten()
                    .find(|t| t.number != tool.number)
                    .filter(|t| !t.manual_tool_change)
                    .map(|t| t.number);
                // A toolpath with no operation in the setup (a test, a hand-made file) is Computer.
                let comp = s.setup.operations.iter().find(|o| o.id == tp.operation).map_or(Compensation::Computer, |o| o.compensation);
                if let Err(e) = self.toolpath(tp, tool, next, &offset, comp) {
                    let why = match e {
                        PostError::Toolpath(_, why) => why,
                        other => other.to_string(),
                    };
                    return Ok(Some((index, why)));
                }
                index += 1;
            }
        }
        self.end();
        Ok(None)
    }

    /// A warning about `operation`, once.
    fn warn_once(&mut self, operation: &str, text: String) {
        if !self.warnings.iter().any(|w| w.operation.as_deref() == Some(operation) && w.text == text) {
            self.warnings.push(crate::PostWarning::about(operation, text));
        }
    }

    /// Operation `operation` is left out because `why`: a comment where it would have been, and
    /// a warning.
    fn leave_out(&mut self, operation: &str, why: String) {
        let w = crate::PostWarning::left_out(operation, why);
        self.w.long_comment(&w.comment());
        self.warnings.push(w);
    }

    /// The program's units and safe-start block: written at the top, and again after typed lines,
    /// which may have left any of these modes changed (Verify Vera on #313).
    fn safe_start(&mut self) {
        self.w.block(&[match self.units {
            Units::Inch => "G20",
            Units::Millimetre => "G21",
        }]);
        self.w.block(&["G00", "G17", "G40", "G49", "G80", "G90", "G94", "G98"]);
        self.motion = Some("G00");
        self.plane_code = "G17";
    }

    fn end(&mut self) {
        self.cancel_cycle();
        self.coolant_off();
        self.w.block(&["M05"]);
        if self.dwo {
            self.w.block(&["G255"]);
            self.dwo = false;
        }
        self.retract_z();
        if !self.rotaries.is_empty() {
            self.unwind();
            let zeros = self.zeros();
            let mut words = vec!["G00".to_string(), "G90".to_string()];
            words.extend(self.rot_words(&zeros, true));
            self.w.block(&words);
        }
        if self.job.options.park_table_forward {
            self.w.block(&["G53", "Y0."]);
        }
        if let Some(t) = self.hand_loaded {
            self.w.comment(&format!("REMOVE T{t} FROM THE SPINDLE"));
            if let Some(n) = self.handover {
                self.w.comment(&format!("PUT T{n} BACK BEFORE THE NEXT PROGRAM"));
            }
        }
        self.w.block(&["M30"]);
        self.w.raw("%");
    }

    // ----- one toolpath ------------------------------------------------------------------------

    fn toolpath(&mut self, tp: &Toolpath, tool: &Tool, next: Option<u32>, offset: &[String], comp: Compensation) -> Result<(), PostError> {
        let err = |m: String| PostError::Toolpath(tp.operation.clone(), m);
        validate(tp).map_err(err)?;
        let probes = tp.moves.iter().any(|m| matches!(m.kind, MoveKind::ProbeMove | MoveKind::Probe { .. }));
        if tool.kind == ToolKind::Probe || probes {
            return self.probe_toolpath(tp, tool, next, offset);
        }
        let rpm = tp.spindle_rpm;
        let max_rpm = self.machine().max_spindle_rpm;
        if !(rpm.is_finite() && rpm > 0.0) {
            return Err(err(format!("spindle speed {rpm} rpm is not a positive number")));
        }
        if max_rpm.is_finite() && max_rpm > 0.0 && rpm > max_rpm + 0.5 {
            // Posted as asked: the programmer answers for it (George, 2026-12-08).
            self.warnings.push(crate::PostWarning::about(
                &tp.operation,
                format!("spindle speed {rpm:.0} rpm is above the machine's {max_rpm:.0} rpm; posted as asked"),
            ));
        }
        if !(1..=200).contains(&tool.length_offset) {
            return Err(err(format!("tool T{} has length offset H{}; Haas takes H1 to H200", tool.number, tool.length_offset)));
        }
        if tool.number == 0 {
            return Err(err("tool number 0 cannot be called with M06".into()));
        }
        coolant_codes(tp.coolant).map_err(err)?;
        let Some(first) = tp.moves.iter().position(|m| !m.kind.is_marker()) else {
            self.w.comment(&format!("{} - NO MOVES", tp.operation));
            return Ok(());
        };
        let frame = self.classify(tp)?;
        let plan = self.comp_plan(tp, tool, comp, &frame).map_err(err)?;
        self.rpm = rpm;
        self.clamp_noted = false;

        let changed_tool = self.tool != Some(tool.number);
        if changed_tool {
            self.tool_change(tool, next);
        }
        self.w.comment(&tp.operation);
        // Sections before the first move still set the smoothing level.
        let lead_finishing = tp.moves.iter().take(first).rev().find_map(|m| match &m.kind {
            MoveKind::Section { finishing, .. } => Some(*finishing),
            _ => None,
        });
        let first_move = tp.moves.get(first).ok_or_else(|| err("no first move".into()))?;
        self.approach(tp, tool, &frame, first_move, offset, !changed_tool, lead_finishing.unwrap_or(false))?;

        // Control posts its profile (checked against `moves` in `comp_plan`); the moves before
        // the first lead-in are the same in both.
        for (i, m) in plan.moves.iter().enumerate().skip(first) {
            if plan.skip.contains(&i) {
                continue;
            }
            if let Some((_, code)) = plan.lead_ins.iter().find(|(at, _)| *at == i) {
                self.comp_word = Some(vec![(*code).to_string(), format!("D{}", tool.diameter_offset)]);
            } else if plan.lead_outs.contains(&i) {
                self.comp_word = Some(vec!["G40".to_string()]);
            }
            match &frame {
                Frame::Tcpc { plane } => self.tcpc_move(tp, m, plane)?,
                _ => self.move_3x(tp, tool, m, &frame)?,
            }
        }
        // A stop before this operation is behind us: the next tool change gets its own M01.
        self.stopped = false;
        self.cancel_cycle();
        if matches!(frame, Frame::Tcpc { .. }) {
            self.w.block(&["G49"]);
            self.retract_z();
            self.pos = None;
        }
        Ok(())
    }

    /// 3-axis, a work plane (3+2) or simultaneous.
    fn classify(&self, tp: &Toolpath) -> Result<Frame, PostError> {
        let err = |m: String| PostError::Toolpath(tp.operation.clone(), m);
        let plane = match &tp.work_plane {
            Some((o, x, z)) => Some(orthonormal(*o, *x, *z).map_err(err)?),
            None => None,
        };
        let up = Vec3::new(0.0, 0.0, 1.0);
        let tilted = tp.moves.iter().filter(|m| !m.kind.is_marker()).any(|m| Vec3::from(m.axis).normalized().is_some_and(|a| !same_dir(a, up)));
        if tilted {
            if self.rotaries.is_empty() || !self.machine().tcpc {
                return Err(err(format!(
                    "the tool axis changes within the toolpath, and machine `{}` has no tool center point control (G234)",
                    self.machine().id
                )));
            }
            if self.job.kinematics.is_none() {
                return Err(PostError::NoKinematics(tp.operation.clone(), self.machine().id.clone()));
            }
            return Ok(Frame::Tcpc { plane });
        }
        let Some((o, x, y, z)) = plane else { return Ok(Frame::Wcs) };
        if same_dir(z, up) {
            return Ok(Frame::Plane { origin: o, x, y, z, dwo: None });
        }
        if self.rotaries.is_empty() {
            return Err(err(format!("the work plane tilts the tool, and machine `{}` has no rotary axes", self.machine().id)));
        }
        if !self.machine().dynamic_work_offset {
            return Err(err(format!(
                "3+2 work planes are posted through dynamic work offset (G254), which machine `{}` does not have on",
                self.machine().id
            )));
        }
        let kin = self.job.kinematics.ok_or_else(|| PostError::NoKinematics(tp.operation.clone(), self.machine().id.clone()))?;
        let angles = self.solve(kin, tp, z)?;
        let turned = Vec3::from(kin.table_rotate(&angles, z.into()));
        if !same_dir(turned, up) {
            return Err(err("the rotary angles for this work plane do not bring its Z axis to the spindle".into()));
        }
        Ok(Frame::Plane { origin: o, x, y, z, dwo: Some(angles) })
    }

    fn solve(&self, kin: &dyn crate::RotaryKinematics, tp: &Toolpath, axis: Vec3) -> Result<Vec<f64>, PostError> {
        let angles = kin.solve(axis.into(), self.angles.as_deref()).map_err(|e| PostError::Unreachable(tp.operation.clone(), e))?;
        if angles.len() != self.rotaries.len() || angles.iter().any(|a| !a.is_finite()) {
            return Err(PostError::Unreachable(
                tp.operation.clone(),
                format!("the kinematics gave {} angles for {} rotary axes", angles.len(), self.rotaries.len()),
            ));
        }
        Ok(angles)
    }

    fn map_point(&self, frame: &Frame, p: Vec3) -> Vec3 {
        self.map(frame, p, true)
    }

    fn map(&self, frame: &Frame, p: Vec3, is_point: bool) -> Vec3 {
        match frame {
            Frame::Wcs => p,
            Frame::Plane { origin, x, y, z, dwo } => {
                let q = Frame::plane_to_wcs(&Some((*origin, *x, *y, *z)), p, is_point);
                match (dwo, self.job.kinematics) {
                    (Some(angles), Some(kin)) => kin.table_rotate(angles, q.into()).into(),
                    _ => q,
                }
            }
            Frame::Tcpc { plane } => Frame::plane_to_wcs(plane, p, is_point),
        }
    }

    // ----- tool change and approach ------------------------------------------------------------

    fn coolant_off(&mut self) {
        if let Ok((_, off)) = coolant_codes(self.coolant)
            && !off.is_empty()
        {
            self.w.block(&[off]);
        }
        self.coolant = Coolant::Off;
    }

    fn tool_change(&mut self, tool: &Tool, next: Option<u32>) {
        self.cancel_cycle();
        self.coolant_off();
        if self.dwo {
            self.w.block(&["G255"]);
            self.dwo = false;
        }
        self.retract_z();
        if self.job.options.optional_stop && self.tools_seen && !self.stopped {
            // Haas M01: stops like M00 (spindle and coolant off) only while Optional Stop is on.
            self.w.block(&["M01"]);
        }
        self.tools_seen = true;
        self.stopped = false;
        if tool.manual_tool_change {
            // Its own program (`post_programs`): the operator has put it in the spindle before
            // cycle start, so no T word and no M06. G43 H still takes its length offset.
            match self.handover {
                Some(n) => self.w.comment(&format!("PUT T{n} AWAY, LOAD T{} BY HAND", tool.number)),
                None => self.w.comment(&format!("LOAD T{} BY HAND", tool.number)),
            }
            self.w.comment(&format!("T{} IN THE SPINDLE - {}", tool.number, tool.description));
            self.hand_loaded = Some(tool.number);
            self.stage = None;
            self.tool = Some(tool.number);
            self.lin = [None, None, None];
            self.pos = None;
            return;
        }
        self.w.block(&[format!("T{}", tool.number), "M06".to_string()]);
        self.w.comment(&tool.description);
        self.stage = next.filter(|_| self.job.options.prestage_next_tool);
        self.tool = Some(tool.number);
        self.lin = [None, None, None];
        self.pos = None;
    }

    /// A Manual NC entry between two operations (plan "Manual NC", Verify Vera's rulings; Haas
    /// Mill Programming Workbook: `M00`/`M01` p. 19, `G04` p. 48, comments p. 23).
    ///
    /// A comment is written where it stands and changes nothing. Every other action first
    /// finishes the operation before it as before a tool change (cycle cancelled, coolant off,
    /// `M05`, `G255`, Z to machine home), writes itself, then forgets everything modal: the next
    /// operation writes its whole start again (work offset, rotaries, `S M03`, `G43 H`, coolant)
    /// from machine Z home, since the operator may jog, unclamp or change things during a stop.
    /// After typed lines the tool in the spindle is forgotten too (a typed `M06` or a macro may
    /// have changed it), so the next operation always writes `T M06`.
    fn manual(&mut self, action: &ManualAction) {
        if let ManualAction::Comment { text } = action {
            self.w.comment(text);
            return;
        }
        self.cancel_cycle();
        self.coolant_off();
        self.w.block(&["M05"]);
        if self.dwo {
            self.w.block(&["G255"]);
            self.dwo = false;
        }
        self.retract_z();
        match action {
            ManualAction::Comment { .. } => {}
            ManualAction::Stop { text } => {
                self.w.comment(text);
                self.w.block(&["M00"]);
                self.stopped = true;
            }
            ManualAction::OptionalStop => {
                self.w.block(&["M01"]);
                self.stopped = true;
            }
            // Always with a decimal point, so the control reads seconds, never milliseconds.
            ManualAction::Dwell { seconds } => self.w.block(&["G04".to_string(), format!("P{}", num(*seconds, 3))]),
            ManualAction::PassThrough { lines } => {
                self.w.comment(&format!("MANUAL NC - {} LINES AS TYPED", lines.len()));
                for line in lines {
                    self.w.typed(line.trim());
                }
                self.tool = None;
                self.stopped = false;
            }
        }
        // Typed lines may leave units, plane, comp, length offset, cycle, absolute/incremental,
        // feed mode or return plane changed: the safe-start block goes again.
        let typed = matches!(action, ManualAction::PassThrough { .. });
        // Forget everything modal: the next operation states it all again.
        self.motion = None;
        self.lin = [None, None, None];
        self.rot = vec![None; self.rotaries.len()];
        self.feed = None;
        self.cycle = None;
        self.coolant = Coolant::Off;
        self.smoothing = None;
        self.angles = None;
        self.pos = None;
        self.axis = None;
        if typed {
            self.safe_start();
        }
        // The operator may jog Z during a stop, and typed lines may move it: Z home is written
        // again before the next operation. A dwell moves nothing.
        self.retracted = matches!(action, ManualAction::Dwell { .. });
    }

    fn smoothing_block(&mut self, finishing: bool) {
        self.finishing = finishing;
        let Some(s) = self.job.options.smoothing else { return };
        let level = if finishing { s.finish } else { s.rough };
        if self.smoothing == Some(level) {
            return;
        }
        let mut words = vec!["G187".to_string(), format!("P{level}")];
        if let Some(e) = s.tolerance.filter(|e| e.is_finite() && *e > 0.0) {
            words.push(format!("E{}", self.len(e)));
        }
        self.w.block(&words);
        self.smoothing = Some(level);
    }

    #[allow(clippy::too_many_lines)]
    fn approach(
        &mut self,
        tp: &Toolpath,
        tool: &Tool,
        frame: &Frame,
        first: &Move,
        offset: &[String],
        retract: bool,
        finishing: bool,
    ) -> Result<(), PostError> {
        let err = |m: String| PostError::Toolpath(tp.operation.clone(), m);
        let start = match &first.kind {
            MoveKind::Rapid => Vec3::from(first.to),
            MoveKind::Cycle { retract, .. } => Vec3::new(first.to[0], first.to[1], *retract),
            _ => return Err(err("a toolpath must start with a rapid move (or a drilling cycle)".into())),
        };
        if self.dwo {
            self.w.block(&["G255"]);
            self.dwo = false;
        }
        if retract {
            self.cancel_cycle();
            self.retract_z();
        }
        let (on, _) = coolant_codes(tp.coolant).map_err(err)?;
        if self.coolant != tp.coolant {
            self.coolant_off();
        }
        let spindle = [format!("S{}", int(tp.spindle_rpm)), "M03".to_string()];
        let h = format!("H{}", tool.length_offset);

        // A rotary a wrapped cut wound past half a turn goes back the short way first.
        if !self.rotaries.is_empty() {
            self.unwind();
        }
        // Rotaries (to zero, or to the 3+2 angles) together with the work offset.
        let approach_angles = match frame {
            Frame::Plane { dwo: Some(a), .. } => a.clone(),
            _ => self.zeros(),
        };
        let mut head: Vec<String> = vec![self.force_motion("G00"), "G90".into()];
        head.extend(offset.iter().cloned());
        if !self.rotaries.is_empty() {
            head.extend(self.rot_words(&approach_angles, true));
            self.w.block(&head);
            head.clear();
            self.angles = Some(approach_angles);
        }
        if matches!(frame, Frame::Plane { dwo: Some(_), .. }) {
            self.w.block(&["G254"]);
            self.dwo = true;
        }

        match frame {
            Frame::Tcpc { plane } => {
                let p = Frame::plane_to_wcs(plane, start, true);
                let mut xy = head;
                xy.push(self.motion_word("G00"));
                xy.extend(self.xy_words(p));
                xy.extend(spindle);
                self.w.block(&xy);
                self.smoothing = None;
                self.smoothing_block(finishing);
                self.w.block(&["G234".to_string(), h]);
                let mut z = vec![self.force_motion("G00")];
                z.extend(self.lin_words(p, [true, true, true]));
                if !on.is_empty() {
                    z.push(on.to_string());
                }
                self.w.block(&z);
                self.coolant = tp.coolant;
                self.stage_next();
                // Turn to the first tool axis about the tool tip.
                let axis = Frame::plane_to_wcs(plane, Vec3::from(first.axis), false);
                let axis = axis.normalized().ok_or_else(|| err("a move's tool axis has no direction".into()))?;
                let kin = self.job.kinematics.ok_or_else(|| PostError::NoKinematics(tp.operation.clone(), self.machine().id.clone()))?;
                let angles = self.solve(kin, tp, axis)?;
                let rw = self.rot_words(&angles, false);
                if !rw.is_empty() {
                    let mut b = vec![self.motion_word("G01")];
                    b.extend(rw);
                    b.push(self.top_feed_word(tp)?);
                    self.w.block(&b);
                }
                self.angles = Some(angles);
                self.axis = Some(axis);
                self.pos = Some(start);
            }
            _ => {
                let p = self.map_point(frame, start);
                let mut xy = head;
                xy.push(self.motion_word("G00"));
                xy.extend(self.xy_words(p));
                xy.extend(spindle);
                self.w.block(&xy);
                self.smoothing = None;
                self.smoothing_block(finishing);
                let mut z = vec!["G43".to_string(), h];
                z.extend(self.lin_words(p, [false, false, true]));
                if !on.is_empty() {
                    z.push(on.to_string());
                }
                self.w.block(&z);
                self.coolant = tp.coolant;
                self.stage_next();
                self.pos = Some(start);
            }
        }
        Ok(())
    }

    /// The next tool's `T` word, once, after the length offset block that follows a tool change.
    fn stage_next(&mut self) {
        if let Some(n) = self.stage.take() {
            self.w.block(&[format!("T{n}")]);
        }
    }

    fn force_motion(&mut self, g: &'static str) -> String {
        self.motion = Some(g);
        g.to_string()
    }

    fn top_feed_word(&mut self, tp: &Toolpath) -> Result<String, PostError> {
        let m = self.machine();
        let top = if m.max_feed.is_finite() && m.max_feed > 0.0 { m.max_feed } else { m.rapid_feed };
        if !(top.is_finite() && top > 0.0) {
            return Err(PostError::Toolpath(tp.operation.clone(), "the machine has no top feed, needed for rotary moves under G234".into()));
        }
        let w = self.feed_word(top);
        Ok(if w.is_empty() { format!("F{}", self.feed_value(top)) } else { w })
    }

    fn cancel_cycle(&mut self) {
        // With G98 the tool is back at the level it started the cycle from, which `lin[2]`
        // still holds: the cycle blocks write their Z and R outside it.
        if self.cycle.take().is_some() {
            self.w.block(&["G80"]);
            self.motion = None;
        }
    }

    // ----- cutter compensation (cam-plan "Plan - Cutter compensation") ------------------------

    /// What a toolpath posts for its operation's compensation, or why it cannot be posted.
    /// - Computer: no markers and no control profile; the moves as they are.
    /// - Wear / Inverse wear: the moves (the tool centre at nominal size), with `G41`/`G42 D` on
    ///   each lead-in (Inverse wear the opposite code) and `G40` on each lead-out.
    /// - Control: the control profile, after proving it is the moves offset by the tool radius;
    ///   so the program that runs is the path every check read (George: "it should check as if
    ///   it is using computer").
    ///
    /// Each span: straight leads in the XY plane with no Z change, at least [`COMP_LEAD_MIN`]
    /// long (Control: the tool radius more); inside, only XY lines and XY arcs at the lead-in's
    /// Z, the tool axis up; not under TCPC; D1 to D200.
    fn comp_plan<'t>(&self, tp: &'t Toolpath, tool: &Tool, comp: Compensation, frame: &Frame) -> Result<CompPlan<'t>, String> {
        let spans = solidcraft_cam_model::compensation_spans(&tp.moves)?;
        let radius = tool.diameter / 2.0;
        let moves: &'t [Move] = match (comp, &tp.control_profile) {
            (Compensation::Computer, _) if !spans.is_empty() => {
                return Err("the toolpath has cutter compensation markers, but its operation's compensation is Computer".into());
            }
            (Compensation::Computer | Compensation::Wear | Compensation::InverseWear, Some(_)) => {
                return Err("a control profile is only for Control compensation".into());
            }
            (Compensation::Control, None) if !spans.is_empty() => {
                return Err("Control compensation needs the toolpath's control profile (the part edge the control offsets)".into());
            }
            (Compensation::Control, Some(profile)) => {
                solidcraft_cam_model::check_control_profile(&tp.moves, profile)?;
                profile
            }
            _ => &tp.moves,
        };
        if spans.is_empty() {
            return Ok(CompPlan { moves, lead_ins: Vec::new(), lead_outs: Vec::new(), skip: Vec::new() });
        }
        if matches!(frame, Frame::Tcpc { .. }) {
            return Err("cutter compensation is not posted with a tilting tool axis (TCPC)".into());
        }
        if !(1..=200).contains(&tool.diameter_offset) {
            return Err(format!("tool T{} has diameter offset D{}; Haas takes D1 to D200", tool.number, tool.diameter_offset));
        }
        let lead_min = match comp {
            Compensation::Control => radius + COMP_LEAD_MIN,
            _ => COMP_LEAD_MIN,
        };
        let up = Vec3::new(0.0, 0.0, 1.0);
        let mut lead_ins = Vec::new();
        let mut lead_outs = Vec::new();
        for span in &spans {
            // The tip before the lead-in: the last move that went somewhere.
            let before = moves.iter().take(span.lead_in).rev().find(|m| !m.kind.is_marker()).map(|m| Vec3::from(m.to));
            let Some(mut at) = before else {
                return Err(format!("move {}: compensation turns on before the tool has been anywhere", span.lead_in + 1));
            };
            let z = at.z;
            for (i, m) in moves.iter().enumerate().take(span.lead_out + 1).skip(span.lead_in) {
                if m.kind.is_marker() {
                    continue;
                }
                let n = i + 1;
                let to = Vec3::from(m.to);
                if !same_dir(Vec3::from(m.axis), up) {
                    return Err(format!("move {n}: the tool axis tilts while compensation is on"));
                }
                if (to.z - z).abs() > 1.0e-6 {
                    return Err(format!("move {n}: Z changes while compensation is on; each depth turns it on and off on its own leads"));
                }
                match &m.kind {
                    MoveKind::Linear => {
                        let len = Vec3::new(to.x - at.x, to.y - at.y, 0.0).len();
                        if (i == span.lead_in || i == span.lead_out) && len < lead_min - 1.0e-9 {
                            let which = if i == span.lead_in { "lead-in" } else { "lead-out" };
                            return Err(format!("move {n}: the compensation {which} is {len:.3} mm long; it must be at least {lead_min:.3} mm"));
                        }
                        if len < 1.0e-9 {
                            return Err(format!("move {n}: a move with no XY travel while compensation is on"));
                        }
                    }
                    MoveKind::Arc { center, normal, ccw } => {
                        let Some(("G17", sign)) = principal_plane(Vec3::from(*normal)) else {
                            return Err(format!("move {n}: an arc not in the XY plane while compensation is on"));
                        };
                        if comp == Compensation::Control {
                            let c = Vec3::from(*center);
                            let r = Vec3::new(at.x - c.x, at.y - c.y, 0.0).len();
                            if tool_inside_arc(span.side, *ccw, sign) && r <= radius + 1.0e-9 {
                                return Err(format!(
                                    "move {n}: an arc of radius {r:.3} mm with the tool on its inside, no larger than the tool's {radius:.3} mm radius"
                                ));
                            }
                        }
                    }
                    _ => return Err(format!("move {n}: only straight moves and arcs may run while compensation is on")),
                }
                at = to;
            }
            // With M03, Left is climb (G41); Inverse wear writes the opposite code.
            let left = span.side == CompSide::Left;
            let code = if left == (comp != Compensation::InverseWear) { "G41" } else { "G42" };
            lead_ins.push((span.lead_in, code));
            lead_outs.push(span.lead_out);
        }
        // Last, so a span's own rule (a lead too short, an arc too tight) is the reason given.
        let skip = if comp == Compensation::Control { check_profile_offset(&tp.moves, moves, &spans, radius)? } else { Vec::new() };
        Ok(CompPlan { moves, lead_ins, lead_outs, skip })
    }

    // ----- probing (Renishaw Inspection Plus macros) ---------------------------------------------

    /// A probing toolpath (plan: `cam-plan/Plan - Probing (2026-12-06).md`). After the tool change
    /// and `G43 H`: the setup's work offset again, `G65 P9832` (probe on, manual pp. 9-22), then
    /// every move as a protected move `G65 P9810` (p. 5-2) and each cycle as its macro, every
    /// one with `S` naming the setup's offset so the measured error lands in it (p. 3-2); last,
    /// `G65 P9833` (probe off, p. 9-23). No spindle, no coolant, no M19 (the shop's posted program
    /// on ProShop #18 has none: the macros orient the spindle).
    fn probe_toolpath(&mut self, tp: &Toolpath, tool: &Tool, next: Option<u32>, offset: &[String]) -> Result<(), PostError> {
        let err = |m: String| PostError::Toolpath(tp.operation.clone(), m);
        if tool.kind != ToolKind::Probe {
            return Err(err(format!("probe moves need a probe tool; T{} ({}) is not one", tool.number, tool.description)));
        }
        if !(tp.spindle_rpm.is_finite() && tp.spindle_rpm.abs() < f64::EPSILON) {
            return Err(err(format!("a probe is never run with the spindle on; the spindle speed must be 0, not {}", tp.spindle_rpm)));
        }
        if tp.coolant != Coolant::Off {
            return Err(err("a probe is never run with coolant on; set coolant off".into()));
        }
        if tool.number == 0 {
            return Err(err("tool number 0 cannot be called with M06".into()));
        }
        if !(1..=200).contains(&tool.length_offset) {
            return Err(err(format!("tool T{} has length offset H{}; Haas takes H1 to H200", tool.number, tool.length_offset)));
        }
        // The setup's own plane only: probing a turned plane under G254 waits for an agreed rule
        // for where the error lands (plan, Post: 3+2). A plane only shifted from the setup is fine.
        let shift = match &tp.work_plane {
            None => Vec3::new(0.0, 0.0, 0.0),
            Some((o, x, z)) => {
                let (o, x, _, z) = orthonormal(*o, *x, *z).map_err(err)?;
                if !(same_dir(x, Vec3::new(1.0, 0.0, 0.0)) && same_dir(z, Vec3::new(0.0, 0.0, 1.0))) {
                    return Err(err("probing on a work plane turned from the setup's is not posted yet".into()));
                }
                o
            }
        };
        let up = Vec3::new(0.0, 0.0, 1.0);
        for (i, m) in tp.moves.iter().enumerate() {
            match &m.kind {
                MoveKind::Section { .. } => continue,
                MoveKind::Rapid | MoveKind::ProbeMove | MoveKind::Probe { .. } => {}
                _ => {
                    return Err(err(format!(
                        "move {} is not a rapid, a protected probe move or a probe cycle; a probing toolpath holds only those",
                        i + 1
                    )));
                }
            }
            if !same_dir(Vec3::from(m.axis), up) {
                return Err(err(format!("move {} tilts the probe; probing with a tilted tool axis (TCPC) is not posted", i + 1)));
            }
        }
        let s = probe_offset_word(offset).map_err(err)?;
        // What each cycle updates is checked before any line is written.
        for (i, m) in tp.moves.iter().enumerate() {
            if let MoveKind::Probe { cycle, update, .. } = &m.kind {
                self.probe_update_words(cycle, update, &s).map_err(|why| err(format!("move {}: {why}", i + 1)))?;
            }
        }
        let Some(first) = tp.moves.iter().position(|m| !matches!(m.kind, MoveKind::Section { .. })) else {
            self.w.comment(&format!("{} - NO MOVES", tp.operation));
            return Ok(());
        };
        let first_move = tp.moves.get(first).ok_or_else(|| err("no first move".into()))?;
        if first_move.kind != MoveKind::Rapid {
            return Err(err("a probing toolpath must start with a rapid move".into()));
        }
        // Once the probe is on, a G00 that goes lower could drive the stylus into the part with
        // nothing to stop it: every move below the height it was turned on at is protected
        // (P9810), and a rapid may only stay at or above that height.
        let armed_z = first_move.to[2];
        for (i, m) in tp.moves.iter().enumerate().skip(first + 1) {
            if m.kind == MoveKind::Rapid && m.to[2] < armed_z - 1.0e-6 {
                return Err(err(format!(
                    "move {} is a rapid below the height the probe was turned on at; once the probe is on, a move lower than that must be a protected probe move",
                    i + 1
                )));
            }
        }

        if self.tool != Some(tool.number) {
            self.tool_change(tool, next);
        } else {
            self.cancel_cycle();
            self.coolant_off();
            if self.dwo {
                self.w.block(&["G255"]);
                self.dwo = false;
            }
            self.retract_z();
        }
        self.w.comment(&tp.operation);
        self.rpm = 0.0;
        self.clamp_noted = false;

        // Approach as any tool, without spindle or coolant: offset (and the rotaries at zero),
        // X Y, then G43 H with Z.
        let start = Vec3::from(first_move.to) + shift;
        let mut head: Vec<String> = vec![self.force_motion("G00"), "G90".into()];
        head.extend(offset.iter().cloned());
        if !self.rotaries.is_empty() {
            let zeros = self.zeros();
            head.extend(self.rot_words(&zeros, true));
            self.w.block(&head);
            head.clear();
            self.angles = Some(zeros);
        }
        let mut xy = head;
        xy.push(self.motion_word("G00"));
        xy.extend(self.xy_words(start));
        self.w.block(&xy);
        let mut z = vec!["G43".to_string(), format!("H{}", tool.length_offset)];
        z.extend(self.lin_words(start, [false, false, true]));
        self.w.block(&z);
        self.pos = Some(start);

        // The offset again right before the probe goes on, so the error lands in the offset this
        // setup cuts from (plan, Post).
        self.w.block(offset);
        self.w.block(&["G65", "P9832"]);
        self.after_macro();

        // While the probe is on, the shop moves only with protected moves (its VF-2SS programs,
        // ProShop #18): a rapid between spots goes as P9810 at the feed of the probe move that
        // follows it (else the one before), so a stylus that meets something stops.
        let probe_feed = |from: usize| {
            let is_probe = |m: &&Move| matches!(m.kind, MoveKind::ProbeMove | MoveKind::Probe { .. });
            tp.moves.iter().skip(from).find(is_probe).or_else(|| tp.moves.iter().take(from).rev().find(is_probe)).map(|m| m.feed)
        };
        for (i, m) in tp.moves.iter().enumerate().skip(first + 1) {
            let to = Vec3::from(m.to) + shift;
            match &m.kind {
                MoveKind::Section { name, .. } => self.w.comment(name),
                MoveKind::Rapid => match probe_feed(i) {
                    Some(feed) => self.protected(to, feed),
                    None => {
                        self.rapid(to);
                        self.pos = Some(to);
                    }
                },
                MoveKind::ProbeMove => self.protected(to, m.feed),
                MoveKind::Probe { cycle, overtravel, clearance, update, .. } => {
                    if self.pos.is_none_or(|p| (p - to).len() > 1.0e-6) {
                        self.protected(to, m.feed);
                    }
                    let updates = self.probe_update_words(cycle, update, &s).map_err(err)?;
                    let words = self.probe_cycle_words(cycle, *overtravel, *clearance, shift, &updates);
                    self.w.block(&words);
                    self.after_macro();
                    // Every cycle ends back at its start (the manual's cycles return to it).
                    self.pos = Some(to);
                    self.lin = [Some(self.len(to.x)), Some(self.len(to.y)), Some(self.len(to.z))];
                }
                _ => {}
            }
        }
        self.w.block(&["G65", "P9833"]);
        self.after_macro();
        Ok(())
    }

    /// `G65 P9810 X Y Z F`: a protected move (manual p. 5-2) to `p`, all three axes written.
    fn protected(&mut self, p: Vec3, feed: f64) {
        self.note_clamp(feed);
        let words = [
            "G65".to_string(),
            "P9810".to_string(),
            format!("X{}", self.len(p.x)),
            format!("Y{}", self.len(p.y)),
            format!("Z{}", self.len(p.z)),
            format!("F{}", self.feed_value(feed)),
        ];
        self.w.block(&words);
        self.after_macro();
        self.lin = [Some(self.len(p.x)), Some(self.len(p.y)), Some(self.len(p.z))];
        self.pos = Some(p);
        self.retracted = false;
    }

    /// A macro may leave the motion mode and feed changed: the next block states its own.
    fn after_macro(&mut self) {
        self.motion = None;
        self.feed = None;
    }

    /// One cycle's macro call (manual chapter 7). Q is the overtravel; R, the clearance outside an
    /// external feature (p. 3-3), is written for webs and bosses only; S names the offset.
    fn probe_cycle_words(&self, cycle: &ProbeCycle, overtravel: f64, clearance: f64, shift: Vec3, updates: &[String]) -> Vec<String> {
        let q = format!("Q{}", self.len(overtravel));
        let r = format!("R{}", self.len(clearance));
        let letter = |a: ProbeAxis| match a {
            ProbeAxis::X => 'X',
            ProbeAxis::Y => 'Y',
            ProbeAxis::Z => 'Z',
        };
        let mut w: Vec<String> = vec!["G65".into()];
        match *cycle {
            // P9811 X|Y|Z<expected surface> (p. 7-2).
            ProbeCycle::Surface { axis, target } => {
                let t = target
                    + match axis {
                        ProbeAxis::X => shift.x,
                        ProbeAxis::Y => shift.y,
                        ProbeAxis::Z => shift.z,
                    };
                w.extend(["P9811".into(), format!("{}{}", letter(axis), self.len(t)), q]);
            }
            // P9812 X|Y<width> Z<absolute height>: a web (pp. 7-5, 7-6).
            ProbeCycle::Web { axis, width, z } => {
                w.extend(["P9812".into(), format!("{}{}", letter(axis), self.len(width)), format!("Z{}", self.len(z + shift.z)), q, r]);
            }
            // P9812 X|Y<width>, no Z: a pocket (p. 7-5).
            ProbeCycle::Pocket { axis, width } => {
                w.extend(["P9812".into(), format!("{}{}", letter(axis), self.len(width)), q]);
            }
            // P9814 D<diameter> Z<absolute height>: a boss (pp. 7-9, 7-10).
            ProbeCycle::Boss { diameter, z } => {
                w.extend(["P9814".into(), format!("D{}", self.len(diameter)), format!("Z{}", self.len(z + shift.z)), q, r]);
            }
            // P9814 D<diameter>, no Z: a bore (p. 7-9).
            ProbeCycle::Bore { diameter } => {
                w.extend(["P9814".into(), format!("D{}", self.len(diameter)), q]);
            }
            // P9815 (internal, p. 7-13) or P9816 (external, p. 7-17) X Y: the corner's nominal
            // position. No I or J: two touches, the corner taken as square to the axes.
            ProbeCycle::Corner { internal, x, y } => {
                w.extend([
                    if internal { "P9815" } else { "P9816" }.into(),
                    format!("X{}", self.len(x + shift.x)),
                    format!("Y{}", self.len(y + shift.y)),
                    q,
                ]);
            }
        }
        w.extend(updates.iter().cloned());
        w
    }

    /// The words that say what a cycle's result updates: `S` for the setup's work offset, or
    /// `T<diameter offset>. V<null band>` for a tool's offset (manual p. 3-3: T "is the tool
    /// offset number to be updated", V "the tolerance zone where no tool offset adjustment
    /// occurs"; written with a decimal point as in the manual's P9814 line, p. 7-10). A tool
    /// offset is for a bore or a boss only, of a tool in the job that is not the probe, with a
    /// diameter offset the control has.
    fn probe_update_words(&self, cycle: &ProbeCycle, update: &ProbeUpdate, s: &str) -> Result<Vec<String>, String> {
        match update {
            ProbeUpdate::WorkOffset => Ok(vec![s.to_string()]),
            ProbeUpdate::ToolOffset { tool, null_band } => {
                if !matches!(cycle, ProbeCycle::Bore { .. } | ProbeCycle::Boss { .. }) {
                    return Err("a probe updates a tool offset only from a bore or a boss".into());
                }
                let Some(t) = self.job.tools.iter().find(|t| &t.id == tool) else {
                    return Err(format!("the tool whose offset the probe updates ({tool}) is not in the job"));
                };
                if t.kind == ToolKind::Probe {
                    return Err(format!("the probe cannot update its own offset (T{})", t.number));
                }
                if !(1..=200).contains(&t.diameter_offset) {
                    return Err(format!("tool T{} has diameter offset D{}; Haas takes D1 to D200", t.number, t.diameter_offset));
                }
                if !(null_band.is_finite() && *null_band >= 0.0) {
                    return Err(format!("the probe's null band must be a length not below 0, not {null_band}"));
                }
                Ok(vec![format!("T{}.", t.diameter_offset), format!("V{}", self.len(*null_band))])
            }
        }
    }

    // ----- moves -------------------------------------------------------------------------------

    fn section(&mut self, name: &str, finishing: bool) {
        self.w.comment(name);
        self.smoothing_block(finishing);
    }

    fn move_3x(&mut self, tp: &Toolpath, tool: &Tool, m: &Move, frame: &Frame) -> Result<(), PostError> {
        let err = |s: String| PostError::Toolpath(tp.operation.clone(), s);
        let to = Vec3::from(m.to);
        match &m.kind {
            MoveKind::Section { name, finishing } => self.section(name, *finishing),
            // Markers: `toolpath` turned them into the lead-in's and lead-out's words.
            MoveKind::Compensation { .. } => {}
            // Only in a probing toolpath, posted by `probe_toolpath`.
            MoveKind::ProbeMove | MoveKind::Probe { .. } => {
                return Err(err("a probe move outside a probing toolpath".into()));
            }
            // A Manual NC entry's toolpath never reaches here (`program` writes it).
            MoveKind::Manual { .. } => return Err(err("a Manual NC entry inside a toolpath that cuts".into())),
            MoveKind::TextEngrave { content, height, angle, depth, retract, plunge_feed, sharp_corners, strokes: _ } => {
                self.cancel_cycle();
                let e = Engraving {
                    content,
                    height: *height,
                    angle: *angle,
                    depth: *depth,
                    retract: *retract,
                    feed: m.feed,
                    plunge_feed: *plunge_feed,
                    sharp_corners: *sharp_corners,
                };
                self.engrave(&tp.operation, &e, to, frame).map_err(err)?;
            }
            MoveKind::Rapid => {
                self.cancel_cycle();
                let p = self.map_point(frame, to);
                self.rapid(p);
                self.pos = Some(to);
            }
            MoveKind::Linear => {
                self.cancel_cycle();
                let p = self.map_point(frame, to);
                match self.comp_word.take() {
                    // A lead-in or lead-out: always a whole block, X and Y stated, with its code.
                    Some(code) => {
                        let mut b = vec![self.force_motion("G01")];
                        b.extend(code);
                        b.extend(self.xy_words(p));
                        b.extend(self.lin_words(p, [false; 3]));
                        b.push(self.feed_word(m.feed));
                        self.w.block(&b);
                    }
                    None => self.linear(p, m.feed),
                }
                self.pos = Some(to);
            }
            MoveKind::Arc { center, normal, ccw } => {
                self.cancel_cycle();
                let start = self.pos.ok_or_else(|| err("an arc follows a drilling cycle or nothing; its start is unknown".into()))?;
                let arc = Arc::new(start, to, Vec3::from(*center), Vec3::from(*normal), *ccw).map_err(err)?;
                let n_out = self.map(frame, arc.normal, false);
                match principal_plane(n_out) {
                    Some((code, sign)) => {
                        let pieces = match self.job.options.max_arc_sweep {
                            Some(max) if max.is_finite() && max > 1.0e-3 => {
                                ((arc.sweep.abs() / max).ceil() as usize).clamp(1, crate::arc::MAX_SEGMENTS)
                            }
                            _ => 1,
                        };
                        let mut from = start;
                        let center_out = self.map_point(frame, arc.center);
                        for end in arc.ends(pieces) {
                            let s_out = self.map_point(frame, from);
                            let e_out = self.map_point(frame, end);
                            let ccw_out = (arc.sweep > 0.0) == (sign > 0.0);
                            let g = if ccw_out { "G03" } else { "G02" };
                            let ijk = center_out - s_out;
                            let mut b = Vec::new();
                            if self.plane_code != code {
                                b.push(code.to_string());
                                self.plane_code = code;
                            }
                            b.push(self.motion_word(g));
                            b.extend(self.lin_words(e_out, [false; 3]));
                            let (l1, v1, l2, v2) = match code {
                                "G18" => ('I', ijk.x, 'K', ijk.z),
                                "G19" => ('J', ijk.y, 'K', ijk.z),
                                _ => ('I', ijk.x, 'J', ijk.y),
                            };
                            b.push(format!("{l1}{}", self.len(v1)));
                            b.push(format!("{l2}{}", self.len(v2)));
                            b.push(self.feed_word(m.feed));
                            self.w.block(&b);
                            // A G02/G03 block always carries its motion word.
                            self.motion = None;
                            from = end;
                        }
                    }
                    None => {
                        let n = arc.segments(self.job.options.chord_tolerance).map_err(err)?;
                        for end in arc.ends(n) {
                            let p = self.map_point(frame, end);
                            self.linear(p, m.feed);
                        }
                    }
                }
                self.pos = Some(to);
            }
            MoveKind::Cycle { cycle, depth, retract } => {
                if !(depth.is_finite() && *depth > 0.0) {
                    return Err(err(format!("a drilling cycle's depth {depth} is not a positive number")));
                }
                // `retract` is the R plane's Z in the toolpath's frame. The cycle reaches R at rapid,
                // so an R below the hole's top would rapid the tool into the part.
                if !retract.is_finite() {
                    return Err(err(format!("a drilling cycle's R plane {retract} is not a number")));
                }
                if *retract < to.z - 1.0e-6 {
                    // Posted as asked, with a warning (George, 2026-12-08: the programmer answers for it).
                    self.warn_once(
                        &tp.operation,
                        format!(
                            "a drilling cycle's R plane (Z {}) is below the hole's top (Z {}): the cycle rapids into the part",
                            self.len(*retract),
                            self.len(to.z)
                        ),
                    );
                }
                let top = self.map_point(frame, to);
                let bottom = self.map_point(frame, to - Vec3::new(0.0, 0.0, *depth));
                let r = self.map_point(frame, Vec3::new(to.x, to.y, *retract));
                let (code, extra, feed) = match cycle {
                    DrillCycle::Drill { dwell_s } if *dwell_s > 0.0 => ("G82", format!("P{}", num(*dwell_s, 3)), m.feed),
                    DrillCycle::Drill { .. } => ("G81", String::new(), m.feed),
                    DrillCycle::Peck { peck } => ("G83", self.peck_word(tp, *peck)?, m.feed),
                    DrillCycle::ChipBreak { peck } => ("G73", self.peck_word(tp, *peck)?, m.feed),
                    DrillCycle::Tap { .. } => {
                        let feed = match tool.thread_pitch {
                            Some(pitch) if pitch.is_finite() && pitch > 0.0 => pitch * self.rpm,
                            _ => m.feed,
                        };
                        ("G84", String::new(), feed)
                    }
                    DrillCycle::Bore { dwell_s } if *dwell_s > 0.0 => ("G89", format!("P{}", num(*dwell_s, 3)), m.feed),
                    DrillCycle::Bore { .. } => ("G85", String::new(), m.feed),
                };
                if !(feed.is_finite() && feed > 0.0) {
                    return Err(err("a drilling cycle has no feed".into()));
                }
                // Tapping feed is pitch times speed exactly; never clamp it to the machine's top feed.
                let f = match self.units {
                    Units::Inch => num(feed / MM_PER_INCH, 4),
                    Units::Millimetre => num(feed, 2),
                };
                let f = if code == "G84" { f } else { self.feed_value(feed) };
                let signature = format!("{code} Z{} R{} {extra} F{f}", self.len(bottom.z), self.len(r.z));
                let mut b = Vec::new();
                if self.cycle.as_deref() == Some(signature.as_str()) {
                    b.extend(self.xy_words(top));
                } else {
                    b.push("G98".to_string());
                    b.push(code.to_string());
                    b.extend(self.xy_words(top));
                    b.push(format!("Z{}", self.len(bottom.z)));
                    self.retracted = false;
                    b.push(format!("R{}", self.len(r.z)));
                    b.push(extra);
                    b.push(format!("F{f}"));
                    self.feed = Some(f);
                    self.cycle = Some(signature);
                    self.motion = Some(code);
                }
                self.w.block(&b);
                self.pos = None;
            }
        }
        Ok(())
    }

    /// Haas G47 text engraving, one block: `G47 P0 (TEXT)` or `P1 (###)`, then the start `X Y`,
    /// the baseline turn `I` (degrees), the letter height `J`, the return plane `R`, the depth
    /// `Z` (absolute, like a drilling cycle's), the engraving feed `F` and the plunge feed `E`.
    /// `G80` follows, and `G187 P3 E<tight>` comes before it, with the program's own smoothing put
    /// back after, when the operation asks for sharp corners. The move's `strokes` are not posted:
    /// the control cuts the text in its own font.
    fn engrave(&mut self, op: &str, e: &Engraving, to: Vec3, frame: &Frame) -> Result<(), String> {
        solidcraft_cam_engrave::check_content(e.content).map_err(|x| x.to_string())?;
        if !(e.height.is_finite() && e.height >= solidcraft_cam_engrave::MIN_HEIGHT - 1.0e-9) {
            return Err(format!("the letter height {} mm is below the 0.001 in (0.0254 mm) Haas G47 takes", e.height));
        }
        if !(e.angle.is_finite() && e.angle.abs() <= solidcraft_cam_engrave::MAX_ANGLE + 1.0e-9) {
            return Err(format!("the text's angle {} rad is outside the -360 to 360 degrees Haas G47 takes", e.angle));
        }
        if !(e.depth.is_finite() && e.depth > 0.0) {
            return Err(format!("the engraving depth {} is not a positive number", e.depth));
        }
        // Like a drilling cycle, G47 reaches its R plane at rapid: an R below the face would
        // rapid the tool into the part.
        if !e.retract.is_finite() {
            return Err(format!("the engraving's R plane {} is not a number", e.retract));
        }
        if e.retract < to.z - 1.0e-6 {
            // Posted as asked, with a warning (George, 2026-12-08).
            self.warn_once(
                op,
                format!(
                    "the engraving's R plane (Z {}) is below the face (Z {}): the cycle rapids into the part",
                    self.len(e.retract),
                    self.len(to.z)
                ),
            );
        }
        for (name, f) in [("feed", e.feed), ("plunge feed", e.plunge_feed)] {
            if !(f.is_finite() && f > 0.0) {
                return Err(format!("the engraving {name} {f} is not a positive number"));
            }
        }
        let start = self.map_point(frame, to);
        let bottom = self.map_point(frame, to - Vec3::new(0.0, 0.0, e.depth));
        let r = self.map_point(frame, Vec3::new(to.x, to.y, e.retract));
        // The baseline's direction once posted. Under DWO the table's turn about the tool axis
        // turns it too; the angle keeps the operation's own value plus that turn, within the
        // +-360 degrees G47 takes.
        let along = Vec3::new(e.angle.cos(), e.angle.sin(), 0.0);
        let posted = self.map(frame, along, false);
        let turn = (posted.y.atan2(posted.x) - along.y.atan2(along.x)).to_degrees();
        let turn = turn - 360.0 * (turn / 360.0).round();
        let mut i_deg = e.angle.to_degrees() + turn;
        if i_deg > 360.0 {
            i_deg -= 360.0;
        } else if i_deg < -360.0 {
            i_deg += 360.0;
        }
        let i_word = num(if i_deg.abs() < 5.0e-4 { 0.0 } else { i_deg }, 3);
        let (p, text) = match e.content {
            EngraveContent::Text { text } => ("P0", text.clone()),
            EngraveContent::SerialNumber { digits } => ("P1", "#".repeat(usize::from(*digits))),
        };
        if e.sharp_corners {
            let tight = match self.units {
                Units::Inch => num(SHARP_CORNER_TOLERANCE / MM_PER_INCH, 4),
                Units::Millimetre => num(SHARP_CORNER_TOLERANCE, 3),
            };
            self.w.block(&["G187".to_string(), "P3".into(), format!("E{tight}")]);
        }
        self.note_clamp(e.feed);
        self.note_clamp(e.plunge_feed);
        let words = vec![
            "G47".to_string(),
            p.to_string(),
            format!("({text})"),
            format!("X{}", self.len(start.x)),
            format!("Y{}", self.len(start.y)),
            format!("I{i_word}"),
            format!("J{}", self.len(e.height)),
            format!("R{}", self.len(r.z)),
            format!("Z{}", self.len(bottom.z)),
            format!("F{}", self.feed_value(e.feed)),
            format!("E{}", self.feed_value(e.plunge_feed)),
        ];
        self.w.block(&words);
        self.w.block(&["G80"]);
        // The tool ends at the R plane over the text's last stroke: Z known, X and Y not. The
        // next motion, feed and smoothing words are written again.
        self.lin = [None, None, Some(self.len(r.z))];
        self.retracted = false;
        self.motion = None;
        self.feed = None;
        self.pos = None;
        if e.sharp_corners {
            self.smoothing = None;
            if self.job.options.smoothing.is_some() {
                self.smoothing_block(self.finishing);
            } else {
                self.w.block(&["G187"]);
            }
        }
        Ok(())
    }

    /// A rapid to `p` (posted frame). One that moves Z and XY is posted as two blocks, Z first
    /// when it rises and XY first when it falls, so the tool never crosses the part low whether
    /// the control runs G00 as a straight line or each axis at its own rate (Haas Setting 335).
    fn rapid(&mut self, p: Vec3) {
        let xy = [self.len(p.x), self.len(p.y)];
        let z = self.len(p.z);
        let xy_moves = xy.iter().zip(self.lin.iter()).any(|(v, cur)| cur.as_deref() != Some(v.as_str()));
        let z_moves = self.lin[2].as_deref() != Some(z.as_str());
        let mut blocks: Vec<[bool; 3]> = Vec::new();
        if xy_moves && z_moves {
            let cur = self.lin[2].as_deref().and_then(|s| s.parse::<f64>().ok());
            // An unknown Z follows only a G53 Z0., the highest the tool can be: across first.
            let rising = match (cur, z.parse::<f64>().ok()) {
                (Some(c), Some(n)) => n > c,
                _ => false,
            };
            if rising {
                blocks.push([false, false, true]);
                blocks.push([true, true, false]);
            } else {
                blocks.push([true, true, false]);
                blocks.push([false, false, true]);
            }
        } else {
            blocks.push([true; 3]);
        }
        for include in blocks {
            let words = self.axis_words(p, include, [false; 3]);
            if !words.is_empty() {
                let mut b = vec![self.motion_word("G00")];
                b.extend(words);
                self.w.block(&b);
            }
        }
    }

    fn peck_word(&self, tp: &Toolpath, peck: f64) -> Result<String, PostError> {
        if !(peck.is_finite() && peck > 0.0) {
            return Err(PostError::Toolpath(tp.operation.clone(), format!("a peck depth {peck} is not a positive number")));
        }
        Ok(format!("Q{}", self.len(peck)))
    }

    fn linear(&mut self, p: Vec3, feed: f64) {
        let words = self.lin_words(p, [false; 3]);
        if words.is_empty() {
            return;
        }
        let mut b = vec![self.motion_word("G01")];
        b.extend(words);
        b.push(self.feed_word(feed));
        self.w.block(&b);
    }

    fn tcpc_move(&mut self, tp: &Toolpath, m: &Move, plane: &Option<(Vec3, Vec3, Vec3, Vec3)>) -> Result<(), PostError> {
        let err = |s: String| PostError::Toolpath(tp.operation.clone(), s);
        let kin = self.job.kinematics.ok_or_else(|| PostError::NoKinematics(tp.operation.clone(), self.machine().id.clone()))?;
        let to = Vec3::from(m.to);
        match &m.kind {
            MoveKind::Section { name, finishing } => {
                self.section(name, *finishing);
                return Ok(());
            }
            MoveKind::Cycle { .. } => {
                return Err(err("drilling cycles cannot run under tool center point control; post them as a 3+2 toolpath".into()));
            }
            MoveKind::TextEngrave { .. } => {
                return Err(err("engraved text cannot run under tool center point control; engrave in a 3-axis or 3+2 toolpath".into()));
            }
            _ => {}
        }
        let axis_end =
            Frame::plane_to_wcs(plane, Vec3::from(m.axis), false).normalized().ok_or_else(|| err("a move's tool axis has no direction".into()))?;
        match &m.kind {
            // Probe moves never reach here: a toolpath holding one is posted by `probe_toolpath`.
            MoveKind::Section { .. }
            | MoveKind::Compensation { .. }
            | MoveKind::Cycle { .. }
            | MoveKind::TextEngrave { .. }
            | MoveKind::ProbeMove
            | MoveKind::Probe { .. }
            | MoveKind::Manual { .. } => {}
            MoveKind::Rapid | MoveKind::Linear => {
                let p = Frame::plane_to_wcs(plane, to, true);
                let angles = self.solve(kin, tp, axis_end)?;
                let lw = self.lin_words(p, [false; 3]);
                let rw = self.rot_words(&angles, false);
                if !lw.is_empty() || !rw.is_empty() {
                    // Haas G234: do not program rapid moves while TCPC is active. A rapid is a
                    // straight G01 at the machine's top feed, so the tool tip follows the line.
                    let rapid = matches!(m.kind, MoveKind::Rapid);
                    let mut b = vec![self.motion_word("G01")];
                    b.extend(lw);
                    b.extend(rw);
                    b.push(if rapid { self.top_feed_word(tp)? } else { self.feed_word(m.feed) });
                    self.w.block(&b);
                }
                self.angles = Some(angles);
                self.axis = Some(axis_end);
                self.pos = Some(to);
            }
            MoveKind::Arc { center, normal, ccw } => {
                let start = self.pos.ok_or_else(|| err("an arc's start is unknown".into()))?;
                let arc = Arc::new(start, to, Vec3::from(*center), Vec3::from(*normal), *ccw).map_err(err)?;
                let n = arc.segments(self.job.options.chord_tolerance).map_err(err)?;
                let axis_start = self.axis.unwrap_or(axis_end);
                for (i, end) in arc.ends(n).into_iter().enumerate() {
                    let t = (i + 1) as f64 / n as f64;
                    let axis = axis_start.lerp(axis_end, t).normalized().unwrap_or(axis_end);
                    let angles = self.solve(kin, tp, axis)?;
                    let p = Frame::plane_to_wcs(plane, end, true);
                    let lw = self.lin_words(p, [false; 3]);
                    let rw = self.rot_words(&angles, false);
                    if !lw.is_empty() || !rw.is_empty() {
                        let mut b = vec![self.motion_word("G01")];
                        b.extend(lw);
                        b.extend(rw);
                        b.push(self.feed_word(m.feed));
                        self.w.block(&b);
                    }
                    self.angles = Some(angles);
                }
                self.axis = Some(axis_end);
                self.pos = Some(to);
            }
        }
        Ok(())
    }
}

// ----- helpers -------------------------------------------------------------------------------------

/// A toolpath with nothing to cut: no move but section marks (Generate never refuses, so an
/// operation it could make nothing for still arrives here). It is left out of the program by
/// name, with no tool change or spindle block for it.
pub(crate) fn has_no_moves(tp: &Toolpath) -> bool {
    tp.moves.iter().all(|m| matches!(m.kind, MoveKind::Section { .. }))
}

/// The left-out warning for a toolpath with no moves.
pub(crate) fn no_moves_why(tp: &Toolpath) -> String {
    format!("{} has no moves", tp.operation)
}

pub(crate) fn find_tool<'t>(tools: &'t [Tool], tp: &Toolpath) -> Result<&'t Tool, PostError> {
    tools.iter().find(|t| t.id == tp.tool).ok_or_else(|| PostError::MissingTool { operation: tp.operation.clone(), tool: tp.tool.clone() })
}

/// The words that select a work offset: `G54`-`G59`, or `G154 P1`-`P99` for the extended ones.
fn work_offset(offset: WorkOffset) -> Result<Vec<String>, PostError> {
    if !offset.is_valid() {
        return Err(PostError::WorkOffset(format!("{offset:?}")));
    }
    Ok(match offset {
        WorkOffset::Standard { number } => vec![format!("G{number}")],
        WorkOffset::Extended { p } => vec!["G154".into(), format!("P{p}")],
    })
}

/// The macros' S word for the offset the setup cuts from (manual p. 3-2): S1-S6 for G54-G59,
/// S154.01-S154.99 for G154 P1-P99.
fn probe_offset_word(offset: &[String]) -> Result<String, String> {
    match offset {
        [g] => g
            .strip_prefix('G')
            .and_then(|n| n.parse::<u32>().ok())
            .filter(|n| (54..=59).contains(n))
            .map(|n| format!("S{}", n - 53))
            .ok_or_else(|| format!("work offset {g} cannot be updated by a probe")),
        [g, p] if g == "G154" => p
            .strip_prefix('P')
            .and_then(|n| n.parse::<u32>().ok())
            .filter(|n| (1..=99).contains(n))
            .map(|n| format!("S154.{n:02}"))
            .ok_or_else(|| format!("work offset G154 {p} cannot be updated by a probe")),
        _ => Err(format!("work offset {} cannot be updated by a probe", offset.join(" "))),
    }
}

/// Haas M-codes to turn a coolant on and off.
fn coolant_codes(c: Coolant) -> Result<(&'static str, &'static str), String> {
    match c {
        Coolant::Off => Ok(("", "")),
        Coolant::Flood => Ok(("M08", "M09")),
        Coolant::ThroughTool => Ok(("M88", "M89")),
        Coolant::Air => Ok(("M83", "M84")),
        // Through-Tool Air Blast: M73 on, M74 off (George, 2026-12-06: "Haas one is correct",
        // for the shop's Haas mills; GeoOtto/proshop-project#28). Off wherever flood goes off.
        Coolant::AirThroughTool => Ok(("M73", "M74")),
        Coolant::Mist => Err("Haas mills have no mist coolant code; choose flood, through-tool or air".into()),
    }
}

pub(crate) fn same_dir(a: Vec3, b: Vec3) -> bool {
    (a - b).len() < AXIS_TOLERANCE.sqrt()
}

/// The plane a normal is square to, and which way it points: (`G17`/`G18`/`G19`, +1 or -1).
pub(crate) fn principal_plane(n: Vec3) -> Option<(&'static str, f64)> {
    let n = n.normalized()?;
    let tol = 1.0e-9;
    if n.x.abs() < tol && n.y.abs() < tol {
        Some(("G17", n.z.signum()))
    } else if n.x.abs() < tol && n.z.abs() < tol {
        Some(("G18", n.y.signum()))
    } else if n.y.abs() < tol && n.z.abs() < tol {
        Some(("G19", n.x.signum()))
    } else {
        None
    }
}

/// A work plane's origin and unit X, Y, Z from the toolpath's origin, X and Z.
pub(crate) fn orthonormal(o: [f64; 3], x: [f64; 3], z: [f64; 3]) -> Result<(Vec3, Vec3, Vec3, Vec3), String> {
    let o = Vec3::from(o);
    let z = Vec3::from(z).normalized().ok_or_else(|| "the work plane's Z axis has no direction".to_string())?;
    let x = Vec3::from(x);
    let x = (x - z * x.dot(z)).normalized().ok_or_else(|| "the work plane's X axis is along its Z axis".to_string())?;
    let y = z.cross(x);
    if ![o.x, o.y, o.z].iter().all(|v| v.is_finite()) {
        return Err("the work plane's origin is not a number".into());
    }
    Ok((o, x, y, z))
}

/// What a toolpath posts for compensation (`comp_plan`): its moves, and the indices of each
/// lead-in (with its G41/G42) and lead-out.
struct CompPlan<'t> {
    moves: &'t [Move],
    lead_ins: Vec<(usize, &'static str)>,
    lead_outs: Vec<usize>,
    /// Control: the profile's corner arcs, which are not posted (`check_profile_offset`).
    skip: Vec<usize>,
}

/// Whether the tool runs on the inside of an XY arc: the side it sits on is the side the arc
/// turns toward. `sign` is the normal's Z sign (+1 up); `ccw` is seen from the normal.
fn tool_inside_arc(side: CompSide, ccw: bool, sign: f64) -> bool {
    let turns_left = ccw == (sign > 0.0);
    turns_left == (side == CompSide::Left)
}

/// The unit tangent and the unit normal toward the tool's side of an XY move at one of its ends
/// (`at_end`), from `from` to `to`: a line's own direction; an arc's direction about its centre,
/// whose normal is then radial. `None` for a move with no XY travel or an arc of no radius.
fn side_frame(kind: &MoveKind, from: Vec3, to: Vec3, at_end: bool, side: CompSide) -> Option<(Vec3, Vec3)> {
    let xy = |v: Vec3| Vec3::new(v.x, v.y, 0.0);
    let ccw_of = |v: Vec3| Vec3::new(-v.y, v.x, 0.0);
    let cw_of = |v: Vec3| Vec3::new(v.y, -v.x, 0.0);
    let t = match kind {
        MoveKind::Linear => xy(to - from).normalized()?,
        MoveKind::Arc { center, normal, ccw } => {
            let r = xy((if at_end { to } else { from }) - Vec3::from(*center)).normalized()?;
            let turns_left = *ccw == (normal[2] > 0.0);
            if turns_left { ccw_of(r) } else { cw_of(r) }
        }
        _ => return None,
    };
    let n = if side == CompSide::Left { ccw_of(t) } else { cw_of(t) };
    Some((t, n))
}

/// A Control profile is its toolpath's moves with each compensated point moved the tool radius
/// back across the tool's side (cam-plan "Plan - Cutter compensation", Post). Proved two ways:
/// - each move: along a line the centre path is `radius` from the profile's line on the tool's
///   side; each arc is concentric, `radius` larger with the tool outside it or smaller inside;
/// - each point, tied to its own profile point (Vera on #120): the centre point is the profile
///   point plus `radius` along the normal, on the tool's side, of the profile move ending there
///   and of the one starting there (the lead-in's end only by the move after it, the lead-out's
///   start only by the move before it, as the control turns compensation on and off). Where the
///   two normals differ the profile has a sharp corner: turning toward the tool, the centre
///   point is where the two offset moves meet (both move checks, on the tool's side of both
///   normals); turning away, the centre path must go round it on its own move, a corner arc of
///   the tool radius about the corner, which the profile carries as an arc of no radius there.
///
/// Outside the spans every point is the same in both. Returns the profile's corner arcs, which
/// are not posted: at an outside corner the control goes round by itself.
fn check_profile_offset(moves: &[Move], profile: &[Move], spans: &[CompSpan], radius: f64) -> Result<Vec<usize>, String> {
    let tol = PROFILE_TOLERANCE;
    let xy = |v: Vec3| Vec3::new(v.x, v.y, 0.0);
    let side_name = |s: CompSide| if s == CompSide::Left { "left" } else { "right" };
    let mut corners = Vec::new();
    let mut prev: Option<(Vec3, Vec3)> = None;
    for (i, (c, p)) in moves.iter().zip(profile).enumerate() {
        if c.kind.is_marker() {
            continue;
        }
        let n = i + 1;
        let (ct, pt) = (Vec3::from(c.to), Vec3::from(p.to));
        let span = spans.iter().find(|s| s.lead_in <= i && i < s.lead_out);
        match span {
            None => {
                if (ct - pt).len() > 1.0e-6 {
                    return Err(format!("move {n}: the control profile differs from the toolpath where compensation is off"));
                }
            }
            Some(s) if i == s.lead_in => {}
            Some(s) => {
                let Some((cs, ps)) = prev else {
                    return Err(format!("move {n}: compensated move with no start"));
                };
                match (&c.kind, &p.kind) {
                    (MoveKind::Linear, MoveKind::Linear) => {
                        let dir = xy(pt) - xy(ps);
                        let len = dir.len();
                        if len < 1.0e-9 {
                            return Err(format!("move {n}: a profile move with no XY travel"));
                        }
                        for point in [cs, ct] {
                            let rel = xy(point) - xy(ps);
                            let cross = dir.x * rel.y - dir.y * rel.x;
                            let off = cross / len;
                            let want = if s.side == CompSide::Left { radius } else { -radius };
                            if (off - want).abs() > tol {
                                return Err(format!(
                                    "move {n}: the tool centre is {:.4} mm from the profile on the {} side; it must be the tool radius {radius:.4} mm on the {} side",
                                    off.abs(),
                                    if off >= 0.0 { "left" } else { "right" },
                                    side_name(s.side)
                                ));
                            }
                        }
                    }
                    (MoveKind::Arc { center: cc, ccw, normal }, MoveKind::Arc { center: pc, .. }) => {
                        let (cc, pc) = (Vec3::from(*cc), Vec3::from(*pc));
                        if (xy(cc) - xy(pc)).len() > tol {
                            return Err(format!("move {n}: the profile's arc is not concentric with the toolpath's"));
                        }
                        let sign = Vec3::from(*normal).z.signum();
                        let rp = (xy(pt) - xy(pc)).len();
                        let rc = (xy(ct) - xy(cc)).len();
                        let inside = tool_inside_arc(s.side, *ccw, sign);
                        let want = if inside { rp - radius } else { rp + radius };
                        if (rc - want).abs() > tol {
                            return Err(format!(
                                "move {n}: the toolpath's arc radius {rc:.4} mm is not the profile's {rp:.4} mm offset by the tool radius"
                            ));
                        }
                        if rp <= tol {
                            // A corner arc: the profile stays on its corner while the centre
                            // goes round it, away from the tool, less than half a turn.
                            if (xy(ps) - xy(pc)).len() > tol || inside {
                                return Err(format!("move {n}: an arc of no radius in the profile that is not a corner the tool goes round"));
                            }
                            let (a, b) = (xy(cs) - xy(cc), xy(ct) - xy(cc));
                            let turn = (a.x * b.y - a.y * b.x).atan2(a.dot(b));
                            let sweep = if *ccw == (sign > 0.0) { turn } else { -turn };
                            if sweep < 0.0 {
                                return Err(format!("move {n}: the corner arc goes the long way round its corner"));
                            }
                            corners.push(i);
                        }
                    }
                    _ => return Err(format!("move {n}: the control profile's move is not the same kind as the toolpath's")),
                }
            }
        }
        prev = Some((ct, pt));
    }

    // Each compensated point against its own profile point.
    for s in spans {
        // The span's moves (index, centre end, profile end, profile kind), with the point before
        // the lead-in first, so each move's start is the entry before it.
        let before = moves.iter().zip(profile).take(s.lead_in).rev().find(|(m, _)| !m.kind.is_marker());
        let Some((bc, bp)) = before else {
            return Err(format!("move {}: compensation turns on before the tool has been anywhere", s.lead_in + 1));
        };
        let mut seq = vec![(s.lead_in, Vec3::from(bc.to), Vec3::from(bp.to), &bp.kind)];
        seq.extend(
            moves
                .iter()
                .zip(profile)
                .enumerate()
                .take(s.lead_out + 1)
                .skip(s.lead_in)
                .filter(|(_, (m, _))| !m.kind.is_marker())
                .map(|(i, (m, p))| (i, Vec3::from(m.to), Vec3::from(p.to), &p.kind)),
        );
        // seq[1] is the lead-in, the last entry the lead-out.
        let last = seq.len().saturating_sub(1);
        for k in 1..last {
            let (Some(&(_, _, ps, _)), Some(&(i, ct, pt, kind)), Some(&(o, _, po, kind_o))) = (seq.get(k - 1), seq.get(k), seq.get(k + 1)) else {
                break;
            };
            let n = i + 1;
            let rel = xy(ct) - xy(pt);
            let (corner_in, corner_out) = (corners.contains(&i), corners.contains(&o));
            if corner_in && corner_out {
                return Err(format!("move {n}: two corner arcs in a row"));
            }
            if (k == 1 && corner_out) || (k + 1 == last && corner_in) {
                return Err(format!("move {n}: a corner arc next to a compensation lead; the lead must meet a profile move"));
            }
            let incoming = if k == 1 || corner_in { None } else { side_frame(kind, ps, pt, true, s.side) };
            let outgoing = if k + 1 == last || corner_out { None } else { side_frame(kind_o, pt, po, false, s.side) };
            let at = |nn: Vec3| -> Result<(), String> {
                let miss = (rel - nn * radius).len();
                if miss > tol {
                    return Err(format!(
                        "move {n}: the tool centre is {miss:.4} mm from where the tool radius {radius:.4} mm puts it off this profile point, on the {} side",
                        side_name(s.side)
                    ));
                }
                Ok(())
            };
            match (incoming, outgoing) {
                (Some((t1, n1)), Some((t2, n2))) => {
                    if (n1 - n2).len() * radius <= tol {
                        at(n1)?;
                        at(n2)?;
                    } else if (t1.x * t2.y - t1.y * t2.x > 0.0) == (s.side == CompSide::Left) {
                        // Toward the tool: where the offset moves meet (checked above), on the
                        // tool's side of both.
                        if rel.dot(n1) <= 0.0 || rel.dot(n2) <= 0.0 {
                            return Err(format!("move {n}: at this inside corner the tool centre is not on the tool's side of the profile"));
                        }
                    } else {
                        return Err(format!(
                            "move {n}: the profile turns a sharp outside corner here; the toolpath must go round it on a corner arc of the tool radius"
                        ));
                    }
                }
                (Some((_, nn)), None) | (None, Some((_, nn))) => at(nn)?,
                (None, None) => return Err(format!("move {n}: a compensated point with no profile move to set its side")),
            }
        }
    }
    Ok(corners)
}

/// The shortest straight lead on which the control turns compensation on or off, beyond the tool
/// radius for Control (cam-plan "Plan - Cutter compensation": 0.1 in), mm.
pub(crate) const COMP_LEAD_MIN: f64 = 2.54;

/// How far a Control profile point may be from where the tool radius puts it, mm.
const PROFILE_TOLERANCE: f64 = 1.0e-3;

/// A toolpath that asks the control for cutter compensation (a compensation span or a Control
/// profile), refused by name, for a post that does not write G41/G42 yet (the Mazak's).
pub(crate) fn refuse_control_comp(tp: &Toolpath) -> Result<(), String> {
    let spans = solidcraft_cam_model::compensation_spans(&tp.moves)?;
    if !spans.is_empty() || tp.control_profile.is_some() {
        return Err("this toolpath asks the control for cutter compensation (G41/G42), which this post does not write yet; set the operation's compensation to Computer".into());
    }
    Ok(())
}

/// Every number a toolpath carries (its control profile's too) is finite, every feed move has a
/// feed, and its compensation markers sit where they may (`compensation_spans`).
pub(crate) fn validate(tp: &Toolpath) -> Result<(), String> {
    let finite = |v: &[f64; 3]| v.iter().all(|c| c.is_finite());
    if let Some((o, x, z)) = &tp.work_plane
        && !(finite(o) && finite(x) && finite(z))
    {
        return Err("the work plane has a coordinate that is not a number".into());
    }
    // A Manual NC entry's toolpath holds that one move (and sections), nothing that cuts.
    if is_manual(tp) {
        let others = tp.moves.iter().filter(|m| !matches!(m.kind, MoveKind::Section { .. })).count();
        if others != 1 {
            return Err("a Manual NC entry must be its toolpath's only move".into());
        }
        if let Some(ManualAction::Dwell { seconds }) = tp.moves.iter().find_map(|m| match &m.kind {
            MoveKind::Manual { action } => Some(action),
            _ => None,
        }) && !(seconds.is_finite() && (solidcraft_cam_model::DWELL_MIN..=solidcraft_cam_model::DWELL_MAX).contains(seconds))
        {
            return Err(format!("a dwell of {seconds} s is outside P.001 to P1000. (Haas)"));
        }
        return Ok(());
    }
    solidcraft_cam_model::compensation_spans(&tp.moves)?;
    validate_moves(&tp.moves)?;
    if let Some(profile) = &tp.control_profile {
        validate_moves(profile).map_err(|e| format!("control profile: {e}"))?;
    }
    Ok(())
}

fn validate_moves(moves: &[Move]) -> Result<(), String> {
    let finite = |v: &[f64; 3]| v.iter().all(|c| c.is_finite());
    for (i, m) in moves.iter().enumerate() {
        if m.kind.is_marker() {
            continue;
        }
        if !finite(&m.to) || !finite(&m.axis) {
            return Err(format!("move {} has a coordinate that is not a number", i + 1));
        }
        if Vec3::from(m.axis).normalized().is_none() {
            return Err(format!("move {}'s tool axis has no direction", i + 1));
        }
        match &m.kind {
            MoveKind::Linear | MoveKind::Arc { .. } if !(m.feed.is_finite() && m.feed > 0.0) => {
                return Err(format!("move {} is a cutting move without a feed", i + 1));
            }
            MoveKind::ProbeMove | MoveKind::Probe { .. } if !(m.feed.is_finite() && m.feed > 0.0) => {
                return Err(format!("move {} is a probe move without a feed", i + 1));
            }
            MoveKind::Probe { .. } => {
                if let Some(Err(why)) = m.probe_path() {
                    return Err(format!("move {} is a probe cycle the stylus cannot run: {why}", i + 1));
                }
            }
            MoveKind::Arc { center, normal, .. } if !(finite(center) && finite(normal)) => {
                return Err(format!("move {}'s arc centre or normal is not a number", i + 1));
            }
            _ => {}
        }
    }
    Ok(())
}
