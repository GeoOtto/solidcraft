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
    AngleUse, AxisKind, CompSide, CompSpan, Compensation, Coolant, DrillCycle, EngraveContent, FindingKind, Machine, ManualAction, Move, MoveKind,
    OperationKind, Passes, PostLeftOut, ProbeAxis, ProbeCycle, ProbePrint, ProbeUpdate, Strategy, Tool, ToolKind, Toolpath, Visit, WorkOffset,
    post_slot,
};
use solidcraft_math::Vec3Geom;

use crate::arc::Arc;
use crate::format::{comment_text, int, num};
use crate::writer::Writer;
use crate::{ParkAtEnd, PostError, PostJob, Units};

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

pub use crate::haas_read::{CYCLE_DELTA_Z_IN, one_name_in_vises, operation_comment, read_back, read_back_posted, read_back_probed};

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
    let (corrections, held) = tool_corrections(job);
    let (text, mut warnings) = with_held_corrections(job, &held, |job| {
        if job.part_file.is_none() {
            return post_one(job, None, &Carry::default());
        }
        match split_programs(job, post_one)?.pop() {
            Some(p) => Ok((p.text, p.warnings)),
            None => post_one(job, None, &Carry::default()),
        }
    })?;
    warnings.extend(corrections);
    Ok((text, warnings))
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
    let (corrections, held) = tool_corrections(job);
    let mut programs = with_held_corrections(job, &held, |job| post_programs_with(job, post_one))?;
    // Over the whole job: the cut before the probe and the finish after it may be in different
    // programs. Each lands on the program its probe is in, the first when that isn't told apart.
    // Haas only: the Mazak post leaves every probing operation out.
    for w in corrections {
        let shown = w.operation.as_deref().map(|id| format!("({})", crate::op_name(&job.setups, id)));
        let at = programs.iter().position(|p| shown.as_deref().is_some_and(|s| p.text.contains(s))).unwrap_or(0);
        if let Some(p) = programs.get_mut(at) {
            p.warnings.push(w);
        }
    }
    Ok(programs)
}

/// One program of a job as text; the second argument is `Some` for a hand-loaded tool's program
/// and holds the changer tool the control believes is in the spindle, if any.
/// It returns the text and the program's warnings.
/// Posts one program: the job, the hand-loaded handover, and what carries between the programs of
/// a split job.
pub(crate) type PostOne = fn(&PostJob<'_>, Option<Option<u32>>, &Carry) -> Result<(String, Vec<crate::PostWarning>), PostError>;

/// What one program of a split job must know of the others, by its own setup index.
#[derive(Clone, Debug, Default)]
pub(crate) struct Carry {
    /// Setups whose angle was measured in an earlier program (so they start turned), with that
    /// angle probe's tolerance in degrees.
    pub turned: Vec<(usize, f64)>,
    /// Setups that go on in a later program (so the measured angle is kept, not cleared).
    pub continues: Vec<usize>,
    /// Setups whose work offset's C was turned by an angle measured in an earlier program, so
    /// this program takes it back off at the setup's end (unless the setup goes on).
    pub turned_c: Vec<usize>,
    /// Setups that can't run here at all: some of their toolpaths turn by an angle measured in
    /// another program, and some ran before it was measured or turn by another such angle.
    pub no_angle: Vec<usize>,
    /// In a split job, the probe this program's last tool stages for the next run: only the
    /// job's last program, and only when the job's first program starts with that probe. Unused
    /// (`split` false) in a job that is one program, which finds its own.
    pub next_run_probe: Option<u32>,
    pub split: bool,
}

/// Whether a cut follows the D a probe corrects.
#[derive(Clone, Copy, PartialEq, Eq)]
enum FollowsD {
    Yes,
    /// Inverse wear: more in D moves the tool toward the wall, against the probe's correction.
    Backwards,
    /// Its compensation is Computer.
    Computer,
    /// Compensation is asked for, but no cut of it got G41/G42 (no room for the leads, or a
    /// strategy that places none).
    NotPlaced,
}

/// What to know before a probe corrects a tool: the first run, and every way the correction
/// would be wrong or do nothing. A size measured off a cut the control didn't offset by the
/// tool's D holds the whole tool error, wear already in D included, so adding it corrects twice;
/// a finish that doesn't use D never sees it. With it, the probe operations whose correction no
/// later cut would use: they check the size and write nothing to the tool (Vera, 2026-12-23), or
/// D would carry it into the next job.
fn tool_corrections(job: &PostJob<'_>) -> (Vec<crate::PostWarning>, Vec<(String, Held)>) {
    let all: Vec<(&crate::PostSetup<'_>, &Toolpath)> =
        job.setups.iter().flat_map(|s| s.toolpaths.iter().map(move |tp| (s, tp))).filter(|(_, tp)| !has_no_moves(tp)).collect();
    let corrects = |tp: &Toolpath| {
        tp.moves.iter().find_map(|m| match &m.kind {
            MoveKind::Probe { update: ProbeUpdate::ToolOffset { tool, .. }, .. } => Some(tool.clone()),
            _ => None,
        })
    };
    let operation = |s: &crate::PostSetup<'_>, tp: &Toolpath| s.setup.operations.iter().find(|o| o.id == tp.operation).cloned();
    let strategy = |s: &crate::PostSetup<'_>, tp: &Toolpath| operation(s, tp).and_then(|o| o.kind.strategy().cloned());
    let cuts_walls = |s: &crate::PostSetup<'_>, tp: &Toolpath| strategy(s, tp).is_some_and(|k| k.wall_cut().is_some());
    let follows_d = |s: &crate::PostSetup<'_>, tp: &Toolpath| match operation(s, tp).map(|o| o.compensation) {
        None | Some(Compensation::Computer) => FollowsD::Computer,
        Some(_) if !solidcraft_cam_model::compensation_spans(&tp.moves).is_ok_and(|spans| !spans.is_empty()) => FollowsD::NotPlaced,
        Some(Compensation::InverseWear) => FollowsD::Backwards,
        Some(Compensation::Wear | Compensation::Control) => FollowsD::Yes,
    };
    // A cut with G41/G42 on some of its loops only: which of them the probe measures isn't known.
    let partly = |s: &crate::PostSetup<'_>, tp: &Toolpath| {
        matches!(follows_d(s, tp), FollowsD::Yes | FollowsD::Backwards) && solidcraft_cam_model::comp_left_off(&tp.findings)
    };
    let length = |mm: f64| match job.options.units {
        Units::Inch => format!("{} in", num(mm / MM_PER_INCH, 4)),
        Units::Millimetre => format!("{} mm", num(mm, 3)),
    };
    let mut out = Vec::new();
    let mut held = Vec::new();
    for (i, (probe_setup, tp)) in all.iter().enumerate() {
        let Some(id) = corrects(tp) else { continue };
        let Some(tool) = job.tools.iter().find(|t| t.id == id) else { continue };
        let (t, d) = (format!("T{}", tool.number), tool.diameter_offset);
        let mut warn = |text: String| out.push(crate::PostWarning::about(&tp.operation, text));
        // The cut that made the size, in a part file's whole setup: the last wall the tool cut
        // before the probe, or its last cut of any kind.
        let made_elsewhere = job.part_file.is_some_and(|part| {
            let here = all.iter().take(i).map(|(s, b)| (*s, *b, false));
            let gone = part.left_out.iter().filter(|b| !has_no_moves(b) && runs_before(probe_setup.setup, b, tp)).map(|b| (*probe_setup, b, true));
            let cuts: Vec<_> = here.chain(gone).filter(|(_, b, _)| b.tool == id).collect();
            let last = |walls: bool| {
                let of = cuts.iter().filter(|(s, b, _)| !walls || cuts_walls(s, b));
                of.max_by_key(|(s, b, _)| place_in(s.setup, b)).map(|(_, _, gone)| *gone)
            };
            last(true).or_else(|| last(false)).unwrap_or(true)
        });
        if made_elsewhere {
            warn(format!(
                "doesn't correct {t}: the cut it measures isn't in this program, and a correction made since would be made twice. The size is only checked"
            ));
            held.push((tp.operation.clone(), Held::CheckOnly));
            continue;
        }
        // The cuts the correction is for: the walls the tool cuts after the probe, or any cut of
        // it when none is known to be a wall.
        let later = |walls: bool| -> Vec<(FollowsD, &str)> {
            let cuts = all.iter().skip(i + 1).filter(|(s, a)| a.tool == id && (!walls || cuts_walls(s, a)));
            cuts.map(|(s, a)| (follows_d(s, a), crate::op_name(&job.setups, &a.operation))).collect()
        };
        let after = Some(later(true)).filter(|v| !v.is_empty()).unwrap_or_else(|| later(false));
        let ignores_d = |f: FollowsD| matches!(f, FollowsD::Computer | FollowsD::NotPlaced);
        let names = |cuts: &[(FollowsD, &str)]| cuts.iter().map(|(_, n)| format!("`{n}`")).collect::<Vec<_>>().join(", ");
        let ignoring: Vec<(FollowsD, &str)> = after.iter().copied().filter(|(f, _)| ignores_d(*f)).collect();
        if !after.is_empty() && ignoring.len() == after.len() {
            let placed = ignoring.iter().any(|(f, _)| *f == FollowsD::NotPlaced);
            let how = if placed { "it got no G41/G42 (its own note says why)" } else { "set its compensation to Wear" };
            warn(format!(
                "doesn't correct {t}: no cut by {t} after it uses cutter comp at the control ({}: {how}), so the correction would do nothing now and stay in D{d} for the next job. The size is only checked",
                names(&ignoring)
            ));
            held.push((tp.operation.clone(), Held::CheckOnly));
            continue;
        }
        // A thread's lead arcs are tight, and a correction past one has no room to come on. The
        // limit is on the whole size, so at half of it the tool moves half as far as the arc allows.
        if let Some(room) = tightest_thread_lead(&all, tool)
            && let Some((limit, null_band)) = correction_limit(tp)
            && limit > room + STOCK_LEFT_SAME
        {
            if room <= null_band {
                warn(format!(
                    "doesn't correct {t}: the tightest thread {t} cuts has room for {} of correction, no more than the probe's null band. The size is only checked",
                    length(room)
                ));
                held.push((tp.operation.clone(), Held::CheckOnly));
                continue;
            }
            warn(format!(
                "stops at a correction over {}, not the {} typed: the tightest thread {t} cuts has no room for more",
                length(room),
                length(limit)
            ));
            held.push((tp.operation.clone(), Held::Limit(room)));
        }
        warn(format!(
            "corrects {t}'s diameter offset D{d} at the machine: single-block the first run and check that D{d} moves the right way and by the right amount. The probe's own setup decides whether it writes a radius or a diameter, in wear or geometry, and that isn't confirmed for this machine"
        ));
        // The cut that made the size: the last wall the tool cut, or its last cut of any kind.
        let by_tool = |walls: bool| all.iter().take(i).rposition(|(s, b)| b.tool == id && (!walls || cuts_walls(s, b)));
        let before = by_tool(true).or_else(|| by_tool(false));
        let inverse = |name: &str| {
            format!(
                "corrects {t}, but `{name}` runs in Inverse wear: the correction goes the wrong way there (more in D{d} moves the tool toward the wall). Set that toolpath's compensation to Wear"
            )
        };
        match before.and_then(|b| all.get(b)) {
            None => warn(format!("corrects {t}, but {t} cuts nothing before this probe: the size it measures is another tool's")),
            Some((s, b)) => {
                let name = crate::op_name(&job.setups, &b.operation);
                match follows_d(s, b) {
                    FollowsD::Yes => {}
                    FollowsD::Backwards => warn(inverse(name)),
                    FollowsD::Computer => warn(format!(
                        "corrects {t} from a size cut by `{name}`, which doesn't use cutter comp at the control: wear already in D{d} would be corrected twice. Set that toolpath's compensation to Wear"
                    )),
                    FollowsD::NotPlaced => warn(format!(
                        "corrects {t} from a size cut by `{name}`, which got no G41/G42 (its own note says why): wear already in D{d} would be corrected twice"
                    )),
                }
                // The size expected is the finished one plus the stock that cut was to leave.
                let expected = match strategy(probe_setup, tp) {
                    Some(Strategy::Probe(p)) => Some(p.stock_left),
                    _ => None,
                };
                let left = strategy(s, b).and_then(|k| k.wall_cut().map(|(left, _)| left));
                if let (Some(expected), Some(left)) = (expected, left)
                    && (expected - left).abs() > STOCK_LEFT_SAME
                {
                    warn(format!(
                        "expects {} left on each wall, but `{name}` leaves {}: {t} would be corrected by twice the difference. Set the probe's Stock left to match",
                        length(expected),
                        length(left)
                    ));
                }
            }
        }
        if all.iter().take(i).skip(before.map_or(0, |b| b + 1)).any(|(_, b)| corrects(b).as_deref() == Some(id.as_str())) {
            warn(format!("corrects {t} a second time with no cut by {t} between: the same error would be added twice"));
        }
        if after.is_empty() {
            warn(format!("corrects {t}, but {t} cuts nothing after this probe: only the next part gets the correction"));
        }
        if !ignoring.is_empty() {
            warn(format!("corrects {t}, but not for {}: no G41/G42 there, so the correction doesn't change its size", names(&ignoring)));
        }
        for (_, name) in after.iter().filter(|(f, _)| *f == FollowsD::Backwards) {
            warn(inverse(name));
        }
        // The cut that made the size and the cuts it is for, with G41/G42 on only some loops.
        let some = all.iter().enumerate().filter(|(n, (s, b))| b.tool == id && (Some(*n) == before || *n > i) && partly(s, b));
        for (_, (_, b)) in some {
            let name = crate::op_name(&job.setups, &b.operation);
            warn(format!(
                "corrects {t}, but some loops of `{name}` got no G41/G42 (its own notes say which): if the size measured is on one of those, the correction is added twice or does nothing. Measure a loop that has G41/G42, or make room for the others"
            ));
        }
    }
    (out, held)
}

/// What is posted in place of a probe operation's own correction.
#[derive(Clone, Copy, Debug)]
enum Held {
    /// A check of the size, to the correction's own limit.
    CheckOnly,
    /// The correction, with this limit (mm).
    Limit(f64),
}

/// The limit and the null band (mm) of the correction the probe operation makes.
fn correction_limit(tp: &Toolpath) -> Option<(f64, f64)> {
    tp.moves.iter().find_map(|m| match &m.kind {
        MoveKind::Probe { update: ProbeUpdate::ToolOffset { limit, null_band, .. }, .. } => Some((*limit, *null_band)),
        _ => None,
    })
}

/// The radius (mm) of the tightest arc next to a compensation lead in the threads `tool` cuts, or
/// `None` when it isn't a thread mill or has no compensation.
fn tightest_thread_lead(all: &[(&crate::PostSetup<'_>, &Toolpath)], tool: &Tool) -> Option<f64> {
    if tool.kind != ToolKind::ThreadMill {
        return None;
    }
    let arcs = all.iter().filter(|(_, tp)| tp.tool == tool.id).flat_map(|(_, tp)| {
        let spans = solidcraft_cam_model::compensation_spans(&tp.moves).unwrap_or_default();
        spans.into_iter().flat_map(|span| {
            let inside = tp.moves.get(span.lead_in..span.lead_out).unwrap_or_default();
            inside.iter().filter_map(|m| match &m.kind {
                MoveKind::Arc { center, .. } => Some((m.to[0] - center[0]).hypot(m.to[1] - center[1])),
                _ => None,
            })
        })
    });
    arcs.reduce(f64::min)
}

/// Posts `job` with the corrections of the probe operations named in `held` as it says.
fn with_held_corrections<T>(job: &PostJob<'_>, held: &[(String, Held)], post: impl FnOnce(&PostJob<'_>) -> T) -> T {
    if held.is_empty() {
        return post(job);
    }
    let toolpaths: Vec<Vec<Toolpath>> = job
        .setups
        .iter()
        .map(|s| {
            let mut paths = s.toolpaths.to_vec();
            for tp in &mut paths {
                let Some((_, as_held)) = held.iter().find(|(id, _)| *id == tp.operation) else { continue };
                for m in &mut tp.moves {
                    if let MoveKind::Probe { update, .. } = &mut m.kind
                        && let ProbeUpdate::ToolOffset { limit, .. } = update
                    {
                        match as_held {
                            Held::CheckOnly => *update = ProbeUpdate::CheckSize { tolerance: *limit },
                            Held::Limit(held) => *limit = *held,
                        }
                    }
                }
            }
            paths
        })
        .collect();
    let setups = job.setups.iter().zip(&toolpaths).map(|(s, toolpaths)| crate::PostSetup { setup: s.setup, toolpaths }).collect();
    post(&PostJob {
        program_number: job.program_number,
        comment: job.comment.clone(),
        machine: job.machine,
        tools: job.tools,
        setups,
        kinematics: job.kinematics,
        options: job.options.clone(),
        program_names: job.program_names.clone(),
        part_file: job.part_file,
    })
}

/// Two lengths closer than this (mm) are the same: a value typed in inches comes back a
/// rounding away.
const STOCK_LEFT_SAME: f64 = 1.0e-3;

/// [`post_programs`] for any control: the split into programs is the same, and `post_one` writes
/// each in its control's words.
pub(crate) fn post_programs_with(job: &PostJob<'_>, post_one: PostOne) -> Result<Vec<crate::Program>, PostError> {
    split_programs(job, post_one)
}

fn split_programs(job: &PostJob<'_>, post_one: PostOne) -> Result<Vec<crate::Program>, PostError> {
    let runs = runs(job)?;
    if runs.len() <= 1 && job.program_names.is_empty() && (runs.is_empty() || job.part_file.is_none()) {
        let hand = runs.first().and_then(|r| r.hand_loaded);
        let (text, warnings) = post_one(job, None, &Carry::default())?;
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
    let mut angle_told = false;
    // The probe the job's first program starts with, if it does.
    let first_probe = runs.first().and_then(|r| first_tool(job, r)).filter(|t| t.kind == ToolKind::Probe && !t.manual_tool_change).map(|t| t.number);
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
        let mut carry = Carry { split: true, ..Carry::default() };
        if i + 1 == runs.len() {
            carry.next_run_probe = first_probe;
        }
        for (si, from, to) in &run.ranges {
            let (Some(s), true) = (job.setups.get(*si), from <= to) else { continue };
            if let Some(toolpaths) = s.toolpaths.get(*from..*to) {
                // An angle probe set to rotate in an earlier program of this setup: its angle is
                // still in the variable, and this program's operations turn by it too.
                let c_turns = c_square_to_z(job.machine) && work_offset(s.setup.wcs.offset).is_ok_and(|w| offset_register_words(&w).is_some());
                let before = s.toolpaths.get(..*from).unwrap_or_default();
                // The same goes for one left out of a part file.
                let (left_out, mixed) = job.part_file.map(|p| angles_left_out(s, *from..*to, p.left_out)).unwrap_or_default();
                if mixed {
                    carry.no_angle.push(setups.len());
                }
                if let Some(tol) = still_rotated(left_out.iter().copied().chain(before), c_turns) {
                    carry.turned.push((setups.len(), tol));
                }
                // An angle probe that turned the offset's C in an earlier program: still turned.
                if c_square_to_z(job.machine) && left_out.iter().copied().chain(before).any(turns_c) {
                    carry.turned_c.push(setups.len());
                }
                // The setup goes on in a later program: its angle is kept for it.
                if runs.iter().skip(i + 1).any(|r| r.ranges.iter().any(|(s2, f2, t2)| s2 == si && f2 < t2)) {
                    carry.continues.push(setups.len());
                }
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
            // Said once, at the top of the first.
            part_file: job.part_file.filter(|_| i == 0),
        };
        let (text, mut warnings) = post_one(&sub, if run.hand_loaded.is_some() { Some(in_spindle) } else { None }, &carry)?;
        if let Some(part) = job.part_file {
            // Told once: every program that stops waits for the same angle.
            if !angle_told && text.contains(ANGLE_FIRST) {
                angle_told = true;
                for tp in part.left_out.iter().filter(|tp| turns_by_angle(tp)) {
                    warnings.push(crate::PostWarning::about(&tp.operation, ANGLE_LEFT_OUT));
                }
            }
            if i == 0 {
                let again = job.setups.iter().flat_map(|s| part.left_out.iter().filter(|tp| measured_again(s, tp)));
                warnings.extend(again.map(|tp| crate::PostWarning::about(&tp.operation, ANGLE_AGAIN_LEFT_OUT)));
            }
        }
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

/// The numbers of the tools a Manual NC entry's typed lines call; none for any other toolpath.
pub(crate) fn typed_tools(tp: &Toolpath) -> Vec<u32> {
    tp.moves
        .iter()
        .filter_map(|m| match &m.kind {
            MoveKind::Manual { action: ManualAction::PassThrough { lines } } => Some(solidcraft_cam_model::manual::tools_called(lines)),
            _ => None,
        })
        .flatten()
        .collect()
}

/// The first tool a run uses (Manual NC entries, which have none, are passed over).
fn first_tool<'t>(job: &PostJob<'t>, run: &Run) -> Option<&'t Tool> {
    run.ranges.iter().find_map(|(si, from, to)| {
        let toolpaths = job.setups.get(*si)?.toolpaths.get(*from..*to)?;
        toolpaths.iter().filter(|tp| !is_manual(tp)).find_map(|tp| job.tools.iter().find(|t| t.id == tp.tool))
    })
}

/// The number of the last tool a run uses (Manual NC entries, which have none, are passed over).
fn last_tool(job: &PostJob<'_>, run: &Run) -> Option<u32> {
    run.ranges.iter().rev().find_map(|(si, from, to)| {
        let toolpaths = job.setups.get(*si)?.toolpaths.get(*from..*to)?;
        toolpaths.iter().rev().filter(|tp| !is_manual(tp)).find_map(|tp| job.tools.iter().find(|t| t.id == tp.tool).map(|t| t.number))
    })
}

/// The name of one program of a split job: the job's `comment`, with the hand-loaded tool's number.
pub fn program_name(comment: &str, hand: Option<u32>) -> String {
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
    job.options.check_for(job.machine).map_err(PostError::Options)?;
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
fn post_one(job: &PostJob<'_>, handover: Option<Option<u32>>, carry: &Carry) -> Result<(String, Vec<crate::PostWarning>), PostError> {
    if !(1..=99_999).contains(&job.program_number) {
        return Err(PostError::ProgramNumber(job.program_number));
    }
    let mut p = Haas::new(job);
    p.handover = handover.flatten();
    p.carry = carry.clone();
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
    /// A rapid held back while a drilling cycle is on, at the cycle's return level: if the next
    /// hole of the same cycle starts right under it, the cycle's own `X Y` block makes the move
    /// (the shop's programs: `G98 G81 X-.75 ...`, then `X.75`); anything else writes `G80` and
    /// then the rapid.
    held_rapid: Option<Vec3>,
    rot: Vec<Option<String>>,
    feed: Option<String>,
    cycle: Option<String>,
    tool: Option<u32>,
    coolant: Coolant,
    dwo: bool,
    smoothing: Option<u8>,
    /// Whether the smoothing level last asked for was the finishing one.
    finishing: bool,
    /// The toolpath being written is a facing operation's: with `ControlSmoothing::face` set,
    /// its whole smoothing is that level.
    facing: bool,
    /// The whole operation's smoothing, from its strategy ([`smoothing_class`]): `Some(true)`
    /// finishing, `Some(false)` roughing, held for every section of the toolpath. `None`: each
    /// section's own mark decides.
    op_finishing: Option<bool>,
    angles: Option<Vec<f64>>,
    /// The tool tip, in the current toolpath's own frame, when known.
    pos: Option<Vec3>,
    /// The tool axis in WCS, in a simultaneous toolpath.
    axis: Option<Vec3>,
    /// The spindle speed of the current toolpath as its S word posts it (whole rpm), for tapping
    /// feeds.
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
    /// The rotary brakes are released (they are normally engaged).
    brakes_released: bool,
    /// A tool has been called in this program (so an optional stop before a tool change is due).
    tools_seen: bool,
    /// A Manual NC stop or optional stop was the last thing written: a tool change right after
    /// it writes no second `M01`.
    stopped: bool,
    /// `M05` was the last spindle word written (a stop, typed lines or the end): the tool
    /// change before the next tool writes no second one.
    spindle_off: bool,
    /// The next tool to stage, written after the new tool's `G43 H` (or `G234 H`) block, as the
    /// shop's programs do, so the changer finds it while the spindle is already cutting.
    stage: Option<u32>,
    /// This setup's measured angle error is in [`ANGLE_VAR`] (an angle probe set to Rotate came
    /// before), so its cutting operations run under `G68`.
    rotate: bool,
    /// `G68` is in force (cancelled by `G69`).
    g68: bool,
    /// What this program of a split job knows of the others.
    carry: Carry,
    /// The tolerance (degrees) of the angle that turns the current setup, if one does, measured
    /// in this program or an earlier one: what a probe's touch off the zero may be out by.
    turn_tolerance: Option<f64>,
    /// The setup turns by an angle measured in an earlier program, and this program has not yet
    /// checked that the variable holds one.
    check_vacant: bool,
    /// A probe cycle has set this setup's work offset already (an angle probe should come first).
    offset_probed: bool,
    /// An angle probe in the current probing operation has added the part's angle to the work
    /// offset's C, and the table has not turned by it yet (it turns at the next toolpath).
    c_pending: bool,
    /// The operation whose angle turned C in this setup, and whether X and Y have been probed
    /// since the table turned (in a later operation).
    c_turned: Option<(String, [bool; 2])>,
    /// The work offset's C is turned by [`C_VAR`] (a G10 written, or carried from an earlier
    /// program): the `G10` register words that take it back off at the setup's end.
    c_register: Option<[String; 2]>,
    /// The machine's C turns the table about Z when every rotary is at 0, so an angle probed
    /// there is a turn about C.
    c_square: bool,
    /// What the programmer must know about this program, in program order.
    warnings: Vec<crate::PostWarning>,
    /// The work offset said after an operation's name while a setup that runs in several vises
    /// is written (`Setup::runs`), so the operator sees which part each pass is on.
    run_label: Option<String>,
    /// The setup being written runs in several vises: an angle that would turn the program is
    /// only checked (each part needs its own angle, and one variable serves the program).
    several_runs: bool,
    /// Of those, by tool: every vise is cut with a tool before any is measured.
    runs_by_tool: bool,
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
            w: Writer::new(job.options.sequence_numbers, job.options.sequence_start, job.options.spaces_between_words),
            units: job.options.units,
            rotaries,
            continuous,
            motion: None,
            plane_code: "G17",
            lin: [None, None, None],
            held_rapid: None,
            rot: vec![None; n],
            feed: None,
            cycle: None,
            tool: None,
            coolant: Coolant::Off,
            dwo: false,
            smoothing: None,
            finishing: false,
            facing: false,
            op_finishing: None,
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
            brakes_released: false,
            tools_seen: false,
            stopped: false,
            spindle_off: true,
            rotate: false,
            g68: false,
            carry: Carry::default(),
            turn_tolerance: None,
            check_vacant: false,
            offset_probed: false,
            c_pending: false,
            c_turned: None,
            c_register: None,
            c_square: c_square_to_z(job.machine),
            warnings: Vec::new(),
            run_label: None,
            several_runs: false,
            runs_by_tool: false,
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
            // Thousandths of an inch a minute, as the shop's programs write feeds (F38.197).
            Units::Inch => num(f / MM_PER_INCH, 3),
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

    /// With [`PostOptions::home_xy_before_index`](crate::PostOptions), `G00 G53 X0. Y0.` (Z home
    /// first) before the rotaries turn to `to`, unless they are known to be there already and no
    /// unwind is due. Called before [`Self::unwind`]: the unwind turns the table too.
    fn home_xy_before(&mut self, to: &[f64]) {
        if !self.job.options.home_xy_before_index || (self.angles.as_deref() == Some(to) && !self.unwind_due()) {
            return;
        }
        self.cancel_cycle();
        self.retract_z();
        self.w.block(&["G00", "G53", "X0.", "Y0."]);
        self.lin = [None, None, None];
        self.pos = None;
    }

    /// Haas brake codes per rotary, in machine order (4th, 5th): (engage, release).
    const BRAKES: [(&'static str, &'static str); 2] = [("M10", "M11"), ("M12", "M13")];

    /// With [`PostOptions::rotary_clamps`](crate::PostOptions), release every rotary's brake
    /// before the table turns.
    fn release_brakes(&mut self) {
        if self.job.options.rotary_clamps && !self.brakes_released && !self.rotaries.is_empty() {
            for (_, release) in Self::BRAKES.iter().take(self.rotaries.len()) {
                self.w.block(&[*release]);
            }
            self.brakes_released = true;
        }
    }

    /// Engage the brakes again once the table is where it cuts from.
    fn engage_brakes(&mut self) {
        if self.job.options.rotary_clamps && self.brakes_released {
            for (engage, _) in Self::BRAKES.iter().take(self.rotaries.len()) {
                self.w.block(&[*engage]);
            }
            self.brakes_released = false;
        }
    }

    /// Whether [`Self::unwind`] would write a block now.
    fn unwind_due(&self) -> bool {
        self.angles.as_ref().is_some_and(|angles| {
            angles.iter().enumerate().any(|(i, a)| {
                self.rotaries.get(i).is_some() && self.continuous.get(i).copied() == Some(true) && a.abs() > std::f64::consts::PI + 1.0e-9
            })
        })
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
        // The unwind turns the table: its brakes come off first.
        self.release_brakes();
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
        if job.options.rotary_clamps && self.rotaries.len() > Self::BRAKES.len() {
            return Err(PostError::Options(format!(
                "`rotary_clamps`: Haas has brake codes for the 4th and 5th axes only, and machine `{}` has {} rotaries",
                job.machine.id,
                self.rotaries.len()
            )));
        }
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
                // The shared left-out rule (cam-model `post_slot`, one rule for the post,
                // Simulate's check and its playback), in this post's words.
                let tool = match post_slot(tp, job.tools) {
                    Ok(Some(tool)) => tool,
                    // A Manual NC entry has no tool (Ok(None)); one that doesn't check is left out.
                    Ok(None) => {
                        order.push(validate(tp).and_then(|()| break_check_tool(job.machine, job.tools, tp)).map(|()| None));
                        continue;
                    }
                    Err(PostLeftOut::NoMoves) => {
                        order.push(Err(no_moves_why(crate::op_name(&job.setups, &tp.operation))));
                        continue;
                    }
                    Err(PostLeftOut::ToolMissing) => {
                        order.push(Err(format!("its tool `{}` is not in the job's tools", tp.tool)));
                        continue;
                    }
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
        if job.options.write_machine_name {
            self.w.comment(&job.machine.name);
        }
        for line in crate::part_file_lines(job) {
            self.w.long_comment(&line);
        }
        // Before the tool list, where the operator reads first: a tool on another tool's offsets.
        // The tools the program runs, and those whose diameter offset a probe corrects (`T`).
        let corrected = job.setups.iter().flat_map(|s| s.toolpaths).zip(order.iter()).filter(|(_, slot)| slot.is_ok()).flat_map(|(tp, _)| &tp.moves);
        let corrected = corrected.filter_map(|m| match &m.kind {
            MoveKind::Probe { update: ProbeUpdate::ToolOffset { tool, .. }, .. } => job.tools.iter().find(|t| t.id == *tool),
            _ => None,
        });
        let mut runs: Vec<&Tool> = order.iter().flatten().flatten().copied().chain(corrected).collect();
        runs.sort_by_key(|t| t.number);
        for w in runs.into_iter().filter_map(|t| crate::offset_warning(t, true)) {
            if !self.warnings.contains(&w) {
                self.w.long_comment(&format!("WARNING: {}", w.text));
                self.warnings.push(w);
            }
        }
        // Each tool's lowest tip Z over the program, per work offset (the shop's programs list
        // it, so the operator can check the stick-out): `None` once a toolpath of that tool on
        // that offset has no plain work Z. Z in one offset says nothing of Z in another, so a
        // tool used on several gets one per offset.
        let mut lowest: Vec<(u32, Vec<(String, Option<f64>)>)> = Vec::new();
        let paths = job.setups.iter().flat_map(|s| s.toolpaths.iter().map(move |tp| (s, tp)));
        for ((s, tp), slot) in paths.zip(order.iter()) {
            if let Ok(Some(t)) = slot {
                let z = lowest_z(tp);
                let tool = match lowest.iter_mut().position(|(n, _)| *n == t.number) {
                    Some(i) => &mut lowest[i].1,
                    None => {
                        lowest.push((t.number, Vec::new()));
                        let last = lowest.len() - 1;
                        &mut lowest[last].1
                    }
                };
                // Each run cuts the same numbers in its own offset.
                for run in s.setup.runs() {
                    let at = work_offset(run.offset).map(|w| w.join(" ")).unwrap_or_default();
                    match tool.iter_mut().find(|(o, _)| *o == at) {
                        Some((_, low)) => *low = low.zip(z).map(|(a, b)| a.min(b)),
                        None => tool.push((at, z)),
                    }
                }
            }
        }
        let mut listed: Vec<u32> = Vec::new();
        // By tool number, as the shop's programs list them.
        let used = order.iter().flatten().flatten().copied();
        // And the tools typed lines call, so the operator loads them too.
        let paths = job.setups.iter().flat_map(|s| s.toolpaths).zip(order.iter());
        let typed: Vec<u32> = paths.filter(|(_, slot)| slot.is_ok()).flat_map(|(tp, _)| typed_tools(tp)).collect();
        let mut used: Vec<(u32, Option<&Tool>)> =
            used.map(|t| (t.number, Some(t))).chain(typed.iter().map(|n| (*n, job.tools.iter().find(|t| t.number == *n)))).collect();
        used.sort_by_key(|(n, _)| *n);
        for (n, t) in used {
            let Some(t) = t else {
                if !listed.contains(&n) {
                    listed.push(n);
                    self.w.comment(&format!("T{n} - CALLED BY TYPED LINES, NOT IN THE TOOL LIST"));
                }
                continue;
            };
            if !listed.contains(&t.number) {
                listed.push(t.number);
                let mut line = format!("T{} D={} CR={}", t.number, self.len(t.diameter), self.len(t.corner_radius));
                if let Some(a) = t.tip_angle.filter(|a| a.is_finite() && *a > 0.0) {
                    line.push_str(&format!(" TIP={}DEG", num(a.to_degrees(), 1).trim_end_matches('.')));
                }
                // Left out when any of the tool's offsets has no plain work Z: a part list would
                // read as the whole. So is that of a tool typed lines call: how low they go isn't read.
                let per: Option<Vec<(&str, f64)>> = lowest
                    .iter()
                    .find(|(n, _)| *n == t.number && !typed.contains(n))
                    .and_then(|(_, offsets)| offsets.iter().map(|(o, z)| z.map(|z| (o.as_str(), z))).collect());
                match per.as_deref() {
                    Some([(_, z)]) => line.push_str(&format!(" - ZMIN={}", self.len(*z))),
                    Some(many @ [_, _, ..]) => {
                        let each: Vec<String> = many.iter().map(|(o, z)| format!("{} {o}", self.len(*z))).collect();
                        line.push_str(&format!(" - ZMIN={}", each.join(", ")));
                    }
                    _ => {}
                }
                line.push_str(&format!(" - {}", t.description));
                self.w.comment(&line);
            }
        }
        self.safe_start();
        self.restart_stop();

        let mut index = 0usize;
        for (si, s) in job.setups.iter().enumerate() {
            let op = match s.setup.op_number {
                Some(n) => format!("OP{n} - {}", s.setup.name),
                None => s.setup.name.clone(),
            };
            // A setup's measured angle turns only that setup's operations.
            self.rotation_off();
            let carried = self.carry.turned.iter().find(|(i, _)| *i == si).map(|(_, tol)| *tol);
            self.rotate = carried.is_some();
            self.check_vacant = carried.is_some();
            self.turn_tolerance = carried.or_else(|| s.toolpaths.iter().find_map(rotate_tolerance));
            self.offset_probed = false;
            if index > 0 {
                self.w.gap();
            }
            self.w.comment(&op);
            // Each run is the setup's part in one vise, in its own work offset (`Setup::runs`,
            // plan "Several parts per run"); one run is the setup as it always was. Empty only
            // for a setup whose operations are all left out (see above).
            let runs: Vec<(Vec<String>, Option<String>)> = {
                let runs = s.setup.runs();
                let several = runs.len() > 1;
                runs.iter().filter_map(|r| work_offset(r.offset).ok().map(|w| (w.clone(), several.then(|| w.join(" "))))).collect()
            };
            let runs = if runs.is_empty() { vec![(work_offset(s.setup.wcs.offset).unwrap_or_default(), None)] } else { runs };
            self.several_runs = runs.len() > 1;
            self.runs_by_tool = self.several_runs && s.setup.run_order == solidcraft_cam_model::RunOrder::ByTool;
            if self.several_runs {
                // Turning is left out (Verify Vera, #624): the angle probes are posted check-only.
                self.rotate = false;
                self.check_vacant = false;
                self.turn_tolerance = None;
                // Only the vises whose place on the table isn't known yet (all of them while the
                // setup's own isn't): with every place known, the machine check replays them all.
                let own_placed = s.setup.offset_place.is_some();
                let others: Vec<String> = s
                    .setup
                    .runs()
                    .iter()
                    .skip(1)
                    .filter(|r| !own_placed || !s.setup.run_on.iter().any(|o| o.use_id == r.use_id && o.offset_place.is_some()))
                    .filter_map(|r| work_offset(r.offset).ok().map(|w| w.join(" ")))
                    .collect();
                if !others.is_empty() {
                    let text = format!("{op}: {TRAVEL_NOT_CHECKED} ({})", others.join(", "));
                    if !self.warnings.iter().any(|w| w.text == text) {
                        self.warnings.push(crate::PostWarning { operation: None, text, left_out: false });
                    }
                }
            }
            // The offset's C was turned in an earlier program: check it was, and take it back off
            // at this setup's end. Never in several vises, where the angle is only checked.
            self.c_register = None;
            if !self.several_runs
                && self.carry.turned_c.contains(&si)
                && let Some(register) = runs.first().and_then(|(offset, _)| offset_register_words(offset))
            {
                self.w.block(&[format!("IF[{C_VAR}EQ#0]#3000=1{ANGLE_FIRST}")]);
                self.c_register = Some(register);
            }
            // (Several vises never turn by an angle, so none is missing there.)
            if !self.several_runs && self.carry.no_angle.contains(&si) {
                self.w.block(&[format!("#3000=1{ANGLE_FIRST}")]);
            }
            let base = index;
            let count = s.toolpaths.len();
            let visits = visits_of(order.get(base..base + count).unwrap_or_default(), runs.len(), s.setup.run_order);
            for (k, &(j, run)) in visits.iter().enumerate() {
                let (Some(tp), Some((offset, label))) = (s.toolpaths.get(j), runs.get(run)) else { continue };
                index = base + j;
                let tool = match order.get(index) {
                    Some(Ok(Some(t))) => *t,
                    Some(Ok(None)) => {
                        if let Some(MoveKind::Manual { action }) = tp.moves.iter().map(|m| &m.kind).find(|k| matches!(k, MoveKind::Manual { .. })) {
                            self.manual(&tp.operation, action);
                        }
                        continue;
                    }
                    Some(Err(why)) => {
                        self.leave_out(tp, left_out_why(tp, why));
                        continue;
                    }
                    None => return Err(PostError::Toolpath(tp.operation.clone(), "no tool".into())),
                };
                // The next tool is staged only if the changer holds it: the next visit's in this
                // setup, else the next operation's after it.
                let later_here = visits.iter().skip(k + 1).filter_map(|&(j2, _)| order.get(base + j2)).flatten().flatten();
                let after = order.iter().skip(base + count).flatten().flatten();
                let next = match later_here.chain(after).find(|t| t.number != tool.number) {
                    Some(t) => (!t.manual_tool_change).then_some(t.number),
                    None => probe_for_next_run(order, tool, &self.carry),
                };
                // A toolpath with no operation in the setup (a test, a hand-made file) is Computer.
                let comp = s.setup.operations.iter().find(|o| o.id == tp.operation).map_or(Compensation::Computer, |o| o.compensation);
                self.run_label = label.clone();
                let done = self.toolpath(tp, tool, next, offset, comp);
                self.run_label = None;
                if let Err(e) = done {
                    let why = match e {
                        PostError::Toolpath(_, why) => why,
                        other => other.to_string(),
                    };
                    return Ok(Some((index, why)));
                }
            }
            // The table turned by the angle about the C centre, which moves the part's zero unless
            // it sits there: X and Y must be probed after the turn.
            if let Some((op, probed)) = self.c_turned.take()
                && probed != [true; 2]
            {
                self.warn_once(&op, NOT_PROBED_AFTER_TURN.into());
            }
            index = base + count;
            // The setup's last operation in its last program: the angle is cleared, so a later
            // program can't turn by a part that is no longer there.
            if self.rotate && !self.carry.continues.contains(&si) {
                self.rotation_off();
                self.w.block(&[format!("{ANGLE_VAR}=#0")]);
            }
            // The offset's C goes back to the shop's own value after the setup's last operation,
            // so the next part is measured from it and #521 is that part's own angle.
            if !self.carry.continues.contains(&si)
                && let Some(register) = self.c_register.take()
            {
                self.restore_c(&register);
            }
        }
        self.end();
        Ok(None)
    }

    /// `G68 X0. Y0. R<angle>` about the setup's zero, before a cutting operation of a setup whose
    /// angle was measured (Haas G68 page: a positive R turns counterclockwise; with no centre the
    /// control turns about where the tool is, so X0. Y0. is always written). The setup's offset
    /// goes first, so X0. Y0. is its zero even at the top of a program.
    fn rotation_on(&mut self, offset: &[String]) {
        if self.rotate && !self.g68 {
            let mut words = vec!["G90".to_string()];
            words.extend(offset.iter().cloned());
            self.w.block(&words);
            if std::mem::take(&mut self.check_vacant) {
                self.w.block(&[format!("IF[{ANGLE_VAR}EQ#0]#3000=1{ANGLE_FIRST}")]);
            }
            if let Some(tol) = self.turn_tolerance {
                self.w.block(&[format!("IF[ABS[{ANGLE_VAR}]GT{}]#3000=2(ANGLE OUT OF TOLERANCE)", num(tol, 3))]);
            }
            self.w.block(&["G68".to_string(), "X0.".into(), "Y0.".into(), format!("R{ANGLE_VAR}")]);
            self.g68 = true;
        }
    }

    /// `G10 <register> G91 C-#521`, `G90`, `#521=#0`: the measured angle taken back off the work
    /// offset's C, which is then the shop's own again.
    fn restore_c(&mut self, register: &[String; 2]) {
        let mut g10 = vec!["G10".to_string()];
        g10.extend(register.iter().cloned());
        g10.extend(["G91".to_string(), format!("C-{C_VAR}")]);
        self.w.block(&g10);
        self.w.block(&["G90"]);
        self.w.block(&[format!("{C_VAR}=#0")]);
        self.c_pending = false;
    }

    /// `G69` if `G68` is in force.
    fn rotation_off(&mut self) {
        if self.g68 {
            self.w.block(&["G69"]);
            self.g68 = false;
        }
    }

    /// The warning on a probe that sets the work offset in a setup that turns by a measured
    /// angle, when it touches so far from the zero that a part turned by up to the angle
    /// probe's tolerance `tol` (degrees) moves what it sets by more than 0.0005 in: the probe
    /// measures unrotated, and the program turns about the zero.
    fn touch_far_from_zero(&self, cycle: &ProbeCycle, at: Vec3, shift: Vec3, tol: f64) -> Option<String> {
        let (across, sets) = match cycle {
            ProbeCycle::Surface { axis, .. } | ProbeCycle::Web { axis, .. } | ProbeCycle::Pocket { axis, .. } => match axis {
                ProbeAxis::X => (at.y.abs(), "X"),
                ProbeAxis::Y => (at.x.abs(), "Y"),
                ProbeAxis::Z => return None,
            },
            ProbeCycle::Bore { .. } | ProbeCycle::Boss { .. } => (at.x.hypot(at.y), "X and Y"),
            ProbeCycle::Corner { x, y, .. } => ((x + shift.x).hypot(y + shift.y), "X and Y"),
            ProbeCycle::Angle { .. } => return None,
        };
        let off = across * tol.to_radians().tan();
        (off > TOUCH_OFF_LIMIT).then(|| {
            format!(
                "touches {} from the zero: a part turned by up to {}° sets {sets} off by up to {}; touch near the zero",
                self.amount(across),
                num(tol, 3).trim_end_matches('.'),
                self.amount(off)
            )
        })
    }

    /// `mm` in the program's units, for a warning: "2.000 in" or "50.80 mm".
    fn amount(&self, mm: f64) -> String {
        match self.units {
            Units::Inch => format!("{:.3} in", mm / MM_PER_INCH),
            Units::Millimetre => format!("{mm:.2} mm"),
        }
    }

    /// A warning about `operation`, once.
    fn warn_once(&mut self, operation: &str, text: String) {
        if !self.warnings.iter().any(|w| w.operation.as_deref() == Some(operation) && w.text == text) {
            self.warnings.push(crate::PostWarning::about(operation, text));
        }
    }

    /// Operation `operation` is left out because `why`: a comment where it would have been, and
    /// a warning.
    /// Leaves `tp` out: a comment where it would have been, naming the operation by its name, and
    /// a warning naming it by its id (the caller shows its name).
    fn leave_out(&mut self, tp: &Toolpath, why: String) {
        let w = crate::PostWarning::left_out(&tp.operation, why);
        let shown = crate::PostWarning { operation: Some(self.name(tp).to_string()), ..w.clone() };
        self.w.gap();
        self.w.long_comment(&shown.comment());
        self.warnings.push(w);
    }

    /// The operation's name, for the program's comments.
    fn name<'t>(&self, tp: &'t Toolpath) -> &'t str
    where
        'a: 't,
    {
        crate::op_name(&self.job.setups, &tp.operation)
    }

    /// The lines over an operation's moves ([`crate::header_of`]). In a setup that runs in several
    /// vises its name has the vise's work offset after it (`FACE - G55`), or under it where the
    /// line has no room left.
    fn header_lines(&self, tp: &Toolpath) -> Vec<String> {
        let mut lines = crate::header_of(&self.job.setups, tp);
        if let (Some(label), Some(name)) = (&self.run_label, lines.first_mut()) {
            let whole = format!("{name} - {label}");
            let fits = whole.chars().count() <= crate::format::COMMENT_WIDTH;
            *name = comment_text(&whole);
            if !fits {
                lines.insert(1, label.clone());
            }
        }
        lines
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

    /// A program that goes on with a part a stopped one left on the machine: a turn of the
    /// coordinates that one may have left on goes off, the tool goes up to machine Z home and the
    /// program waits. `G69` with nothing to cancel is its group's default (Haas VF-2 Programming
    /// Workbook, G code list); it is only written where the setup turns its program.
    fn restart_stop(&mut self) {
        if self.job.part_file.is_none_or(|p| p.restart.is_none()) {
            return;
        }
        // By what the setup has, not by what is generated: the stopped program had its own.
        if self.job.setups.iter().flat_map(|s| &s.setup.operations).any(turns_by_g68) {
            self.w.block(&["G69"]);
        }
        self.retract_z();
        self.w.block(&["M00"]);
        // The operator may jog during the stop: Z home and `G00` are written again after it.
        self.retracted = false;
        self.motion = None;
    }

    /// Back to `G17` when an upright arc left `G18` or `G19` on. Every operation starts in it, and
    /// canned cycles, engraved text, `G68`, macros and typed lines are never run in another plane.
    fn flat_plane(&mut self) {
        if self.plane_code != "G17" {
            self.w.block(&["G17"]);
            self.plane_code = "G17";
        }
    }

    fn end(&mut self) {
        self.w.gap();
        self.cancel_cycle();
        self.coolant_off();
        self.w.block(&["M05"]);
        self.spindle_off = true;
        self.rotation_off();
        if self.dwo {
            self.w.block(&["G255"]);
            self.dwo = false;
        }
        self.retract_z();
        if !self.rotaries.is_empty() {
            let zeros = self.zeros();
            self.home_xy_before(&zeros);
            self.release_brakes();
            self.unwind();
            let mut words = vec!["G00".to_string(), "G90".to_string()];
            words.extend(self.rot_words(&zeros, true));
            self.w.block(&words);
            self.engage_brakes();
        }
        match self.job.options.park_at_end {
            ParkAtEnd::Stay => {}
            ParkAtEnd::TableForward => self.w.block(&["G53", "Y0."]),
            ParkAtEnd::TableCentre => {
                // `runs` refused a machine with no centre before anything was written.
                if let Some(c) = self.machine().home_centre {
                    let words = ["G00".to_string(), "G53".to_string(), format!("X{}", self.len(c[0])), format!("Y{}", self.len(c[1]))];
                    self.w.block(&words);
                }
            }
        }
        if let Some(t) = self.hand_loaded {
            self.w.comment(&format!("REMOVE T{t} FROM THE SPINDLE"));
            if let Some(n) = self.handover {
                self.w.comment(&format!("PUT T{n} BACK BEFORE THE NEXT PROGRAM"));
            }
        }
        self.flat_plane();
        self.w.block(&["M30"]);
        self.w.gap();
        self.w.raw("%");
    }

    // ----- one toolpath ------------------------------------------------------------------------

    fn toolpath(&mut self, tp: &Toolpath, tool: &Tool, next: Option<u32>, offset: &[String], comp: Compensation) -> Result<(), PostError> {
        let err = |m: String| PostError::Toolpath(tp.operation.clone(), m);
        validate(tp).map_err(err)?;
        self.facing = self.is_facing(tp);
        self.op_finishing = self.op_strategy(tp).and_then(smoothing_class);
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
            self.w.comment(&format!("{} - NO MOVES", self.name(tp)));
            return Ok(());
        };
        let frame = self.classify(tp)?;
        if self.rotate
            && let Some(why) = rotation_refuses(tp, &frame)
        {
            return Err(err(why));
        }
        // Compensation asked for, but none placed: posted as the tool centre's own path when the
        // toolpath says so itself (Vera, 2026-12-23). Under Control without that word, it may be
        // an old or imported path on the part's edge, which `comp_plan` leaves out.
        let placed = solidcraft_cam_model::compensation_spans(&tp.moves).map_err(err)?.len();
        let off = comp != Compensation::Computer && placed == 0 && tp.control_profile.is_none();
        let comp = if off && solidcraft_cam_model::comp_left_off(&tp.findings) { Compensation::Computer } else { comp };
        let plan = self.comp_plan(tp, tool, comp, &frame).map_err(err)?;
        if off {
            let text = "cut without G41: changing the wear offset won't change its size".to_string();
            self.warnings.push(crate::PostWarning::about(&tp.operation, text));
        } else if comp != Compensation::Computer && solidcraft_cam_model::comp_left_off(&tp.findings) {
            // Some of its holes or loops have G41 and some don't: which ones, by place, in one line.
            let mut places: Vec<String> = Vec::new();
            for f in tp.findings.iter().filter(|f| solidcraft_cam_model::comp_left_off(std::slice::from_ref(*f))) {
                let place = format!("X{} Y{}", self.len(f.at[0]), self.len(f.at[1]));
                if !places.contains(&place) {
                    places.push(place);
                }
            }
            let text = without_g41(&places, tp.work_plane.is_some());
            self.warnings.push(crate::PostWarning::about(&tp.operation, text));
        }
        self.rpm = rpm.round();
        self.clamp_noted = false;

        let changed_tool = self.tool != Some(tool.number);
        if changed_tool {
            self.tool_change(tool, next, tp);
        } else {
            self.w.header(&self.header_lines(tp));
        }
        if plan.helix {
            self.w.comment(COMP_HELIX_FIRST_RUN);
        }
        // Sections before the first move still set the smoothing level.
        let lead_finishing = tp.moves.iter().take(first).rev().find_map(|m| match &m.kind {
            MoveKind::Section { finishing, .. } => Some(*finishing),
            _ => None,
        });
        let first_move = tp.moves.get(first).ok_or_else(|| err("no first move".into()))?;
        self.flat_plane();
        self.rotation_on(offset);
        let finishing = self.op_finishing.or(lead_finishing).unwrap_or(false);
        self.approach(tp, tool, &frame, first_move, offset, !changed_tool, finishing)?;

        // Control posts its profile (checked against `moves` in `comp_plan`); the moves before
        // the first lead-in are the same in both.
        for (i, m) in plan.moves.iter().enumerate().skip(first) {
            if plan.skip.contains(&i) {
                continue;
            }
            if let Some((_, code)) = plan.lead_ins.iter().find(|(at, _)| *at == i) {
                // An upright arc before it leaves G18 or G19 on; comp works in G17.
                self.flat_plane();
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
            self.engage_brakes();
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

    /// The tool change before operation `operation`: its name goes before the optional stop
    /// and `M06` (the shop's programs), so the operator stopped there reads what comes next.
    fn tool_change(&mut self, tool: &Tool, next: Option<u32>, tp: &Toolpath) {
        self.cancel_cycle();
        self.coolant_off();
        // The spindle stops before Z goes home, as the shop's programs write it (M09, M05,
        // G53 Z0.); M06 would stop it too, but not before the retract.
        if !self.spindle_off {
            self.w.block(&["M05"]);
            self.spindle_off = true;
        }
        if self.dwo {
            self.w.block(&["G255"]);
            self.dwo = false;
        }
        // Haas's M06 moves Z to the tool change position and orients the spindle by itself (mill
        // M-code reference, M06), so a fast tool change leaves out G53 Z0. A hand-loaded tool has
        // no M06 and always retracts.
        let fast = self.job.options.fast_tool_change && !tool.manual_tool_change;
        if !fast {
            self.retract_z();
        }
        self.w.header(&self.header_lines(tp));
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
            self.spindle_off = false;
            self.stage = None;
            self.tool = Some(tool.number);
            self.lin = [None, None, None];
            self.pos = None;
            return;
        }
        self.w.block(&[format!("T{}", tool.number), "M06".to_string()]);
        self.spindle_off = false;
        if fast {
            // Z is where M06 left it: a later retract states G53 Z0. again.
            self.retracted = false;
        }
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
    fn manual(&mut self, operation: &str, action: &ManualAction) {
        if let ManualAction::Comment { text } = action {
            self.w.gap();
            self.w.comment(text);
            return;
        }
        self.cancel_cycle();
        self.coolant_off();
        self.w.block(&["M05"]);
        self.spindle_off = true;
        if self.dwo {
            self.w.block(&["G255"]);
            self.dwo = false;
        }
        self.retract_z();
        if matches!(action, ManualAction::PassThrough { .. } | ManualAction::BreakCheck { .. }) {
            self.flat_plane();
        }
        self.w.gap();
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
            // Renishaw H-2000-6223 (Haas VF controls), p. 6-2: `G65 P9853 B T H`, `B1.` the
            // length (pp. 5-10 to 5-12), `H` the breakage tolerance in program units; no `M`, so
            // a broken tool raises alarm 1099 BROKEN TOOL and stops the program (p. 7-3). The
            // cycle takes the tool from the changer (p. 5-9) and ends in a G28 that cancels the
            // length offset (p. 3-7): the tool is forgotten, so the next operation writes
            // `T M06` and `G43 H` again. The tool was found before anything was written.
            ManualAction::BreakCheck { tool, tolerance } => {
                // "Probe cycles cannot be used while co-ordinate rotation is in force"
                // (H-2000-6222, as for P9843): the next operation turns again from #520.
                self.rotation_off();
                if solidcraft_cam_kinematics::tool_setter(self.job.machine).is_none() {
                    let text = format!(
                        "nothing says whether {} has a tool setter on its table: without one, take the tool break check out",
                        self.job.machine.name
                    );
                    self.warnings.push(crate::PostWarning::about(operation, text));
                }
                // O9850 homes only Z and Y (H-2000-6223 p. 5-9): the table stays where the last
                // operation left it, and a tilted table or part can be in the tool's way to the
                // setter. Said, never moved on our own guess (Vera on #604).
                if self.angles.as_deref().is_some_and(|a| a.iter().any(|v| v.abs() > 1e-6)) {
                    let text = "the table is tilted when the tool goes to the tool setter; check the path";
                    self.warnings.push(crate::PostWarning::about(operation, text));
                }
                if let Some(t) = tool.as_deref().and_then(|id| self.job.tools.iter().find(|t| t.id == id)) {
                    self.w.comment(&format!("BREAK CHECK T{}", t.number));
                    self.w.block(&["G65".to_string(), "P9853".into(), "B1.".into(), format!("T{}.", t.number), format!("H{}", self.len(*tolerance))]);
                }
                self.tool = None;
                self.stopped = false;
            }
            ManualAction::PassThrough { lines } => {
                // Typed lines run unrotated; the next operation turns the program again.
                self.rotation_off();
                self.w.comment(&format!("MANUAL NC - {} LINES AS TYPED", lines.len()));
                for line in lines {
                    self.w.typed(line.trim());
                }
                self.tool = None;
                self.stopped = false;
                // A tool they called has run: the next tool change gets its optional stop.
                self.tools_seen |= !solidcraft_cam_model::manual::tools_called(lines).is_empty();
                // Typed lines may start the spindle: the next tool change writes M05.
                self.spindle_off = false;
            }
        }
        // Typed lines may leave units, plane, comp, length offset, cycle, absolute/incremental,
        // feed mode or return plane changed: the safe-start block goes again.
        let typed = matches!(action, ManualAction::PassThrough { .. } | ManualAction::BreakCheck { .. });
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

    /// The smoothing an operation starts with: its level, or for an operation that only drills
    /// (canned cycles, no contour), a bare `G187`, which puts the control's own setting back (the
    /// shop's programs do this before drilling).
    fn op_smoothing(&mut self, tp: &Toolpath, finishing: bool) {
        let drills_only = tp.moves.iter().any(|m| matches!(m.kind, MoveKind::Cycle { .. }))
            && tp.moves.iter().all(|m| m.kind.is_marker() || matches!(m.kind, MoveKind::Cycle { .. } | MoveKind::Rapid));
        if drills_only && self.job.options.smoothing.is_some() {
            self.finishing = finishing;
            self.w.block(&["G187"]);
            return;
        }
        self.smoothing_block(finishing);
    }

    /// Whether `tp` is a facing operation's (`Strategy::Face`, plain or on a 3+2 plane): its
    /// operation is found by id in the job's setups.
    fn is_facing(&self, tp: &Toolpath) -> bool {
        matches!(self.op_strategy(tp), Some(Strategy::Face { .. }))
    }

    /// The strategy of `tp`'s operation, plain or on a 3+2 plane, found by id in the job's setups.
    fn op_strategy(&self, tp: &Toolpath) -> Option<&'a Strategy> {
        self.job.setups.iter().flat_map(|s| s.setup.operations.iter()).find(|o| o.id == tp.operation).and_then(|o| match &o.kind {
            OperationKind::ThreeAxis(s) | OperationKind::Positional { strategy: s, .. } => Some(s),
            _ => None,
        })
    }

    fn smoothing_block(&mut self, finishing: bool) {
        self.finishing = finishing;
        let Some(s) = self.job.options.smoothing else { return };
        let level = match s.face {
            Some(face) if self.facing => face,
            _ if finishing => s.finish,
            _ => s.rough,
        };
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
        // Every toolpath states its whole start, its feed too: started at its tool change, the
        // control would cut at whatever feed ran last.
        self.feed = None;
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

        // Rotaries (to zero, or to the 3+2 angles) together with the work offset. X and Y go
        // home first when asked, before any turn (the unwind's too); then a rotary a wrapped cut
        // wound past half a turn goes back the short way.
        let approach_angles = match frame {
            Frame::Plane { dwo: Some(a), .. } => a.clone(),
            _ => self.zeros(),
        };
        if !self.rotaries.is_empty() {
            self.home_xy_before(&approach_angles);
            self.unwind();
        }
        let mut head: Vec<String> = vec![self.force_motion("G00"), "G90".into()];
        head.extend(offset.iter().cloned());
        if !self.rotaries.is_empty() {
            self.release_brakes();
            head.extend(self.rot_words(&approach_angles, true));
            self.w.block(&head);
            head.clear();
            self.angles = Some(approach_angles);
            // Under TCPC the table keeps turning: the brakes stay released until G49.
            if !matches!(frame, Frame::Tcpc { .. }) {
                self.engage_brakes();
            }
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
                self.spindle_off = false;
                self.smoothing = None;
                self.op_smoothing(tp, finishing);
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
                self.spindle_off = false;
                self.smoothing = None;
                self.op_smoothing(tp, finishing);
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
        if let Some(p) = self.held_rapid.take() {
            self.rapid(p);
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
    /// long (Control: the tool radius more); inside, only level XY lines and XY arcs, the tool
    /// axis up; not under TCPC; D1 to D200. Under Wear and Inverse wear an arc may also change Z
    /// (a bore's helix), so the lead-out may sit lower than the lead-in: Haas mill training manual
    /// (Productivity, "Mill Programming 2026"), pp. 21-22, programs O60023 and O60024, `G41 D01` on
    /// a straight and then `G03 X0.5 Y0 I0 J0.25 Z-0.5`, `G02 J-0.962 Z-1.0625`. Control's part
    /// edge is proven level by level, so its arcs stay level.
    fn comp_plan<'t>(&self, tp: &'t Toolpath, tool: &Tool, comp: Compensation, frame: &Frame) -> Result<CompPlan<'t>, String> {
        let spans = solidcraft_cam_model::compensation_spans(&tp.moves)?;
        let radius = tool.diameter / 2.0;
        let moves: &'t [Move] = match (comp, &tp.control_profile) {
            (Compensation::Computer, _) if !spans.is_empty() => {
                return Err("the toolpath has cutter compensation markers, but its compensation is set to Computer".into());
            }
            (Compensation::Computer | Compensation::Wear | Compensation::InverseWear, Some(_)) => {
                return Err("a control profile is only for Control compensation".into());
            }
            // With or without markers: posted plain, the nominal moves would run the tool's centre
            // on the part edge. A locked (imported) toolpath never has a profile, and until the
            // 2D strategies write one (cam-toolpath-comp, #406) no generated toolpath has either.
            (Compensation::Control, None) => {
                return Err("Control compensation needs the part edge the control offsets, and this toolpath has none: set its \
                     compensation to Computer or Wear (or make it again once Control compensation is built)"
                    .into());
            }
            (Compensation::Control, Some(profile)) => {
                solidcraft_cam_model::check_control_profile(&tp.moves, profile)?;
                profile
            }
            _ => &tp.moves,
        };
        if spans.is_empty() {
            return Ok(CompPlan { moves, lead_ins: Vec::new(), lead_outs: Vec::new(), skip: Vec::new(), helix: false });
        }
        if matches!(frame, Frame::Tcpc { .. }) {
            return Err("cutter compensation is not posted with a tilting tool axis (TCPC)".into());
        }
        if !(1..=200).contains(&tool.diameter_offset) {
            return Err(format!("tool T{} has diameter offset D{}; Haas takes D1 to D200", tool.number, tool.diameter_offset));
        }
        let lead_min = match comp {
            Compensation::Control => radius + COMP_LEAD_MIN,
            _ if tool.kind == ToolKind::ThreadMill => THREAD_COMP_LEAD_MIN,
            _ => COMP_LEAD_MIN,
        };
        let up = Vec3::new(0.0, 0.0, 1.0);
        let mut lead_ins = Vec::new();
        let mut lead_outs = Vec::new();
        let mut helix = false;
        for span in &spans {
            // The tip before the lead-in: the last move that went somewhere.
            let before = moves.iter().take(span.lead_in).rev().find(|m| !m.kind.is_marker()).map(|m| Vec3::from(m.to));
            let Some(mut at) = before else {
                return Err(format!("move {}: compensation turns on before the tool has been anywhere", span.lead_in + 1));
            };
            for (i, m) in moves.iter().enumerate().take(span.lead_out + 1).skip(span.lead_in) {
                if m.kind.is_marker() {
                    continue;
                }
                let n = i + 1;
                let to = Vec3::from(m.to);
                if !same_dir(Vec3::from(m.axis), up) {
                    return Err(format!("move {n}: the tool axis tilts while compensation is on"));
                }
                if (to.z - at.z).abs() > 1.0e-6 {
                    if comp == Compensation::Control {
                        return Err(format!("move {n}: Z changes while Control compensation is on; set the operation's compensation to Wear"));
                    }
                    if !matches!(m.kind, MoveKind::Arc { .. }) {
                        return Err(format!(
                            "move {n}: Z changes on a straight move while compensation is on; only an arc round the tool may go down"
                        ));
                    }
                    helix = true;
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
        Ok(CompPlan { moves, lead_ins, lead_outs, skip, helix })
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
                MoveKind::Section { .. } | MoveKind::Compensation { .. } => continue,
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
        // Printing the result is the operation's setting, written after each cycle's update.
        let print = match self.job.setups.iter().flat_map(|s| s.setup.operations.iter()).find(|o| o.id == tp.operation).map(|o| &o.kind) {
            Some(OperationKind::ThreeAxis(Strategy::Probe(p)) | OperationKind::Positional { strategy: Strategy::Probe(p), .. }) => p.print,
            _ => ProbePrint::Off,
        };
        // What each cycle updates is checked before any line is written.
        for (i, m) in tp.moves.iter().enumerate() {
            if let MoveKind::Probe { cycle, update, .. } = &m.kind {
                self.probe_update_words(cycle, update, &s).map_err(|why| err(format!("move {}: {why}", i + 1)))?;
            }
        }
        let Some(first) = tp.moves.iter().position(|m| !m.kind.is_marker()) else {
            self.w.comment(&format!("{} - NO MOVES", self.name(tp)));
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

        // "The Renishaw probe cycles cannot be used while co-ordinate rotation is in force"
        // (manual p. 9-40): the probe measures unrotated, and the next cutting operation turns
        // the program again. Off before the tool change, like any setting of the cut.
        self.rotation_off();
        if self.tool != Some(tool.number) {
            self.tool_change(tool, next, tp);
        } else {
            self.cancel_cycle();
            self.coolant_off();
            if self.dwo {
                self.w.block(&["G255"]);
                self.dwo = false;
            }
            self.retract_z();
            self.w.header(&self.header_lines(tp));
        }
        // A second angle that turns C measures from the shop's own C: the first comes off before
        // the approach states C0., so the table is back where the shop's C puts it.
        if self.c_square
            && tp
                .moves
                .iter()
                .any(|m| matches!(&m.kind, MoveKind::Probe { cycle: ProbeCycle::Angle { angle, .. }, .. } if angle.apply == AngleUse::TurnC))
            && let Some(register) = self.c_register.take()
        {
            self.restore_c(&register);
        }
        self.flat_plane();
        self.rpm = 0.0;
        self.clamp_noted = false;

        // The one at the machine is the one who must know (Verify Vera).
        if tp.findings.iter().any(|f| f.kind == FindingKind::ProbeEmptyFixture) {
            self.w.comment("FIXTURE MUST BE EMPTY - NO STOCK IN IT");
        }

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
        // The next tool called up while the probe works, as after any tool's G43 (the shop's
        // probing programs do the same).
        self.stage_next();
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
                    // Every vise's part was cut before the first is measured, so each vise's probe
                    // would correct the same tool offset again for the same error: only checked.
                    let checked;
                    let update = match update {
                        ProbeUpdate::ToolOffset { limit, .. } if self.runs_by_tool => {
                            self.warn_once(&tp.operation, CORRECTION_SEVERAL_RUNS.into());
                            checked = ProbeUpdate::CheckSize { tolerance: *limit };
                            &checked
                        }
                        other => other,
                    };
                    let mut updates = self.probe_update_words(cycle, update, &s).map_err(err)?;
                    // The manual's W (p. 3-3, "Print data"; each cycle's page, e.g. p. 7-15):
                    // W1. feature number +1, W2. component number +1 and feature number 1. The
                    // shop's bore checks end `T4. V0. W2.`.
                    match print {
                        ProbePrint::Off => {}
                        ProbePrint::NextFeature => updates.push("W1.".into()),
                        ProbePrint::NextComponent => updates.push("W2.".into()),
                    }
                    let words = self.probe_cycle_words(cycle, *overtravel, *clearance, shift, &updates).map_err(err)?;
                    if let ProbeCycle::Angle { angle, .. } = cycle
                        && angle.apply == AngleUse::TurnC
                        && self.c_square
                        && !self.several_runs
                        && offset_register_words(offset).is_some()
                    {
                        // A second angle in the same operation, before the table has turned by the
                        // first: only the last one turns it.
                        if let Some(register) = self.c_register.take() {
                            self.restore_c(&register);
                        }
                        // #521 is kept at power off: a run stopped between the G10 and the
                        // restore leaves the offset turned, and this stops the next run.
                        self.w.block(&[format!("IF[{C_VAR}NE#0]#3000=3(OFFSET C STILL TURNED BY LAST RUN)")]);
                    }
                    self.w.block(&words);
                    self.after_macro();
                    self.size_stop(cycle, update);
                    match cycle {
                        ProbeCycle::Angle { axis, nominal_deg, angle, .. } => {
                            // The manual's O9843 refuses a zero X or Y (alarm 91, "X0/Y0 INPUT NOT
                            // ALLOWED", p. 10-3); its pages don't say whether that applies here.
                            let word = format!("{}{}", if *axis == ProbeAxis::X { 'X' } else { 'Y' }, "0.");
                            if words.contains(&word) {
                                self.warn_once(&tp.operation, ANGLE_AT_ZERO.into());
                            }
                            match angle.apply {
                                AngleUse::CheckOnly => {}
                                AngleUse::Rotate | AngleUse::TurnC if self.several_runs => self.warn_once(&tp.operation, ANGLE_SEVERAL_RUNS.into()),
                                AngleUse::Rotate => {
                                    if self.offset_probed {
                                        self.warn_once(&tp.operation, ANGLE_NOT_FIRST.into());
                                    }
                                    // The measured angle from +X (#189, p. 9-39) less the nominal
                                    // (the cycle's A): how far the part is turned, counterclockwise
                                    // positive like G68's R. Kept in a variable no probe macro
                                    // writes, so later probe cycles leave it alone. An angle that
                                    // turns C, measured in this operation, has not turned the table
                                    // yet: what it will take out comes off this one.
                                    let turning = if self.c_pending { format!("-{C_VAR}") } else { String::new() };
                                    self.w.block(&[format!("{ANGLE_VAR}=[#189-{}{turning}]", num(*nominal_deg, 3))]);
                                    self.rotate = true;
                                    self.turn_tolerance = Some(angle.tolerance_deg);
                                    self.warn_once(&tp.operation, ROTATE_FIRST_RUN.into());
                                }
                                AngleUse::TurnC => match offset_register_words(offset) {
                                    Some(register) if self.c_square => {
                                        if self.offset_probed {
                                            self.warn_once(&tp.operation, ANGLE_NOT_FIRST.into());
                                        }
                                        // How far the part is turned, counterclockwise positive
                                        // (as for G68). C+ turns the platter clockwise seen from
                                        // above (George, 2026-12-05), so adding the angle to the
                                        // offset's C turns the part back square. Added here and
                                        // taken back off after the setup's last operation, so the
                                        // offset starts every run at the shop's value and #521
                                        // (and its tolerance check) is this part's own angle.
                                        // The tolerance comes first: #521 is only ever set when
                                        // the offset is turned too, which a later program and the
                                        // next run both take it to mean.
                                        let measured = format!("[#189-{}]", num(*nominal_deg, 3));
                                        self.w.block(&[format!("IF[ABS{measured}GT{}]#3000=2(ANGLE OUT OF TOLERANCE)", num(angle.tolerance_deg, 3))]);
                                        self.w.block(&[format!("{C_VAR}={measured}")]);
                                        let mut g10 = vec!["G10".to_string()];
                                        g10.extend(register.iter().cloned());
                                        g10.extend(["G91".to_string(), format!("C{C_VAR}")]);
                                        self.w.block(&g10);
                                        self.w.block(&["G90"]);
                                        // The table takes the part's whole angle out from here on: a
                                        // G68 by an angle measured before would turn it twice.
                                        if std::mem::take(&mut self.rotate) {
                                            self.check_vacant = false;
                                            self.w.block(&[format!("{ANGLE_VAR}=#0")]);
                                        }
                                        // The table turns when the next operation states its C.
                                        self.c_pending = true;
                                        self.c_register = Some(register);
                                        self.c_turned = Some((tp.operation.clone(), [false; 2]));
                                        self.warn_once(&tp.operation, TURN_C_FIRST_RUN.into());
                                    }
                                    _ if self.rotaries.contains(&'C') => self.warn_once(&tp.operation, ANGLE_NOT_SQUARE_TO_C.into()),
                                    _ => self.warn_once(&tp.operation, ANGLE_NO_C_TABLE.into()),
                                },
                            }
                        }
                        _ if matches!(update, ProbeUpdate::WorkOffset) => {
                            self.offset_probed = true;
                            if self.c_pending {
                                self.warn_once(&tp.operation, PROBED_BEFORE_TURN.into());
                            } else if let Some((_, probed)) = &mut self.c_turned {
                                let [x, y] = sets_xy(cycle);
                                probed[0] |= x;
                                probed[1] |= y;
                            }
                            if let Some(tol) = self.turn_tolerance
                                && let Some(text) = self.touch_far_from_zero(cycle, to, shift, tol)
                            {
                                self.warn_once(&tp.operation, text);
                            }
                        }
                        _ => {}
                    }
                    // Every cycle ends back at its start (the manual's cycles return to it).
                    self.pos = Some(to);
                    self.lin = [Some(self.len(to.x)), Some(self.len(to.y)), Some(self.len(to.z))];
                }
                _ => {}
            }
        }
        self.w.block(&["G65", "P9833"]);
        self.after_macro();
        self.c_pending = false;
        Ok(())
    }

    /// `G65 P9810 X Y Z F`: a protected move (manual p. 5-2) to `p`, all three axes written.
    fn protected(&mut self, p: Vec3, feed: f64) {
        // A move to where the probe already is moves nothing (the trial part: the toolpath rose to the
        // same clearance twice between the two webs).
        if self.pos.is_some_and(|q| (q - p).len() <= 1.0e-6) {
            return;
        }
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
    fn probe_cycle_words(&self, cycle: &ProbeCycle, overtravel: f64, clearance: f64, shift: Vec3, updates: &[String]) -> Result<Vec<String>, String> {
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
            // P9843 X|Y<face at the middle of the touches> D<touch spacing> A<face direction from
            // +X, degrees> B<tolerance, degrees>: an angle (manual p. 9-38). A and B are written
            // whatever the units; the control flags the angle out of tolerance past B in every
            // mode.
            ProbeCycle::Angle { axis, target, spacing, nominal_deg, angle } => {
                let t = target
                    + match axis {
                        ProbeAxis::X => shift.x,
                        ProbeAxis::Y => shift.y,
                        ProbeAxis::Z => return Err("an angle is probed in X or Y, not Z".into()),
                    };
                w.extend([
                    "P9843".into(),
                    format!("{}{}", letter(axis), self.len(t)),
                    format!("D{}", self.len(spacing)),
                    format!("A{}", num(nominal_deg, 3)),
                    format!("B{}", num(angle.tolerance_deg, 3)),
                    q,
                ]);
            }
        }
        w.extend(updates.iter().cloned());
        Ok(w)
    }

    /// The words that say what a cycle's result updates: `S` for the setup's work offset, `H<size
    /// tolerance>` for a size check that updates nothing (p. 3-2; no S beside it, which is alarm
    /// 91, p. 10-3), or `T<diameter offset>. V<null band> U<limit>` for a tool's offset (manual p. 3-3: T "is the tool
    /// offset number to be updated", V "the tolerance zone where no tool offset adjustment
    /// occurs", U the size error past which nothing is updated; written with a decimal point as in
    /// the manual's P9814 line, p. 7-10). A tool offset is for one measured size only, of a tool
    /// in the job that is not the probe, with a diameter offset the control has.
    fn probe_update_words(&self, cycle: &ProbeCycle, update: &ProbeUpdate, s: &str) -> Result<Vec<String>, String> {
        // O9843 sets no offset of its own (manual p. 9-38: no S or T input); what is done with the
        // angle is written after it.
        if matches!(cycle, ProbeCycle::Angle { .. }) {
            return match update {
                ProbeUpdate::WorkOffset => Ok(Vec::new()),
                ProbeUpdate::ToolOffset { .. } => Err("an angle probe does not update a tool offset".into()),
                ProbeUpdate::CheckSize { .. } => Err("an angle probe does not measure a size".into()),
            };
        }
        let sized = matches!(cycle, ProbeCycle::Bore { .. } | ProbeCycle::Boss { .. } | ProbeCycle::Web { .. } | ProbeCycle::Pocket { .. });
        match update {
            ProbeUpdate::WorkOffset => Ok(vec![s.to_string()]),
            ProbeUpdate::CheckSize { tolerance } => {
                if !sized {
                    return Err("a size is checked on a bore, a boss, a web or a pocket".into());
                }
                Ok(vec![format!("H{}", self.bound("size tolerance", *tolerance)?)])
            }
            ProbeUpdate::ToolOffset { tool, null_band, limit } => {
                if !sized {
                    return Err("a probe corrects a tool only from a bore, a boss, a web or a pocket".into());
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
                if *limit <= *null_band {
                    return Err(format!("the most the probe may correct a tool by must be above its null band {null_band}, not {limit}"));
                }
                Ok(vec![
                    format!("T{}.", t.diameter_offset),
                    format!("V{}", self.len(*null_band)),
                    format!("U{}", self.bound("limit on a tool correction", *limit)?),
                ])
            }
        }
    }

    /// A size error's bound in the program's units. Refused when it isn't a length above 0 once
    /// rounded: a bound of 0 would stop the machine on every part.
    fn bound(&self, name: &str, mm: f64) -> Result<String, String> {
        let word = self.len(mm);
        if mm.is_finite() && mm > 0.0 && word != self.len(0.0) {
            Ok(word)
        } else {
            Err(format!("the probe's {name} must be a length above 0, not {mm}"))
        }
    }

    /// The program's own stop after a cycle that checks a size or corrects a tool: the size the
    /// cycle measured (#188, manual p. 4-2) against the size it was given, so nothing hangs on
    /// how or with which sign the macro states its error. The macro's H and U stops can be set to
    /// only raise a flag (O9724's #170, Appendix C), and its stop past U goes on at Cycle Start
    /// with the tool uncorrected (chapter 10). So past the limit this is an alarm that needs a
    /// reset: the finish pass can't run on a bad measurement. A size out of tolerance is a
    /// message stop: the operator looks at the part and decides.
    fn size_stop(&mut self, cycle: &ProbeCycle, update: &ProbeUpdate) {
        let nominal = match *cycle {
            ProbeCycle::Bore { diameter } | ProbeCycle::Boss { diameter, .. } => diameter,
            ProbeCycle::Web { width, .. } | ProbeCycle::Pocket { width, .. } => width,
            _ => return,
        };
        let (bound, stop) = match update {
            ProbeUpdate::WorkOffset => return,
            ProbeUpdate::CheckSize { tolerance } => (*tolerance, "#3006=1(SIZE OUT OF TOLERANCE)"),
            ProbeUpdate::ToolOffset { limit, .. } => (*limit, "#3000=4(TOOL CORRECTION OVER LIMIT)"),
        };
        self.w.block(&[format!("IF[ABS[#188-{}]GT{}]{stop}", self.len(nominal), self.len(bound))]);
    }

    // ----- moves -------------------------------------------------------------------------------

    fn section(&mut self, name: &str, finishing: bool) {
        self.w.comment(name);
        self.smoothing_block(self.op_finishing.unwrap_or(finishing));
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
                self.flat_plane();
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
                let p = self.map_point(frame, to);
                // With G98 the cycle left the tool at its starting level, which `lin[2]` holds.
                if self.cycle.is_some() && self.held_rapid.is_none() && self.lin[2].as_deref() == Some(self.len(p.z).as_str()) {
                    self.held_rapid = Some(p);
                } else {
                    self.cancel_cycle();
                    self.rapid(p);
                }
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
                // Haas G68 page: the plane must not change while a rotation is in force, so an
                // upright arc is cut as short lines then.
                match principal_plane(n_out).filter(|(code, _)| *code == "G17" || !self.g68) {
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
                self.flat_plane();
                let top = self.map_point(frame, to);
                let bottom = self.map_point(frame, to - Vec3::new(0.0, 0.0, *depth));
                let r = self.map_point(frame, Vec3::new(to.x, to.y, *retract));
                let (code, extra, feed) = match cycle {
                    DrillCycle::Drill { dwell_s } if *dwell_s > 0.0 => ("G82", format!("P{}", num(*dwell_s, 3)), m.feed),
                    DrillCycle::Drill { .. } => ("G81", String::new(), m.feed),
                    DrillCycle::Peck { peck } => ("G83", self.peck_word(tp, *peck)?, m.feed),
                    DrillCycle::ChipBreak { peck } => ("G73", self.peck_word(tp, *peck)?, m.feed),
                    DrillCycle::Tap { .. } => {
                        // From the S word as posted, a whole number: the tap must feed one pitch a
                        // turn at the speed the control runs. With no pitch on the tool, the
                        // move's own feed a turn is kept.
                        let feed = match tool.thread_pitch {
                            Some(pitch) if pitch.is_finite() && pitch > 0.0 => pitch * self.rpm,
                            _ => m.feed / tp.spindle_rpm * self.rpm,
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
                if let Some(p) = self.held_rapid {
                    let under = self.len(p.x) == self.len(top.x) && self.len(p.y) == self.len(top.y);
                    if under && self.cycle.as_deref() == Some(signature.as_str()) {
                        self.held_rapid = None;
                    } else {
                        self.cancel_cycle();
                    }
                }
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
    tp.moves.iter().all(|m| m.kind.is_marker())
}

/// The left-out warning for a toolpath with no moves.
pub(crate) fn no_moves_why(name: &str) -> String {
    format!("{name} has no moves")
}

pub(crate) fn find_tool<'t>(tools: &'t [Tool], tp: &Toolpath) -> Result<&'t Tool, PostError> {
    tools.iter().find(|t| t.id == tp.tool).ok_or_else(|| PostError::MissingTool { operation: tp.operation.clone(), tool: tp.tool.clone() })
}

/// The probe a program starts with, staged by its last tool so the next run's probe is ready
/// (George, 2026-12-21: "always", as the shop's own programs do). Asked only after the
/// program's last tool, and only when the program's first tool is a probe the changer holds, and never the tool in the spindle.
/// A job split for hand-loaded tools stages it only at the end of its last program (Verify Vera).
fn probe_for_next_run(order: &[Result<Option<&Tool>, String>], tool: &Tool, carry: &Carry) -> Option<u32> {
    // A split job: only its last program stages, and only the probe its first program starts with.
    if carry.split {
        return carry.next_run_probe.filter(|&n| n != tool.number);
    }
    order
        .iter()
        .flatten()
        .flatten()
        .next()
        .filter(|t| t.kind == ToolKind::Probe && !t.manual_tool_change && t.number != tool.number)
        .map(|t| t.number)
}

/// The order a setup's operations are cut in over its runs, as (operation, run) pairs: the
/// shared [`solidcraft_cam_model::run_visits`], so the post and Simulate cut in one order. An
/// operation with a tool cuts in every run, a Manual NC entry is typed, an operation left out is
/// said once.
fn visits_of(order: &[Result<Option<&Tool>, String>], runs: usize, by: solidcraft_cam_model::RunOrder) -> Vec<(usize, usize)> {
    let slots: Vec<Visit> = order
        .iter()
        .map(|slot| match slot {
            Ok(Some(_)) => Visit::Cuts,
            Ok(None) => Visit::Typed,
            Err(_) => Visit::LeftOut,
        })
        .collect();
    solidcraft_cam_model::run_visits(&slots, runs, by)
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

/// The warning on an angle probe set to turn C on a machine with no C table (or an offset no
/// `G10` can write): the angle is measured and checked against its tolerance only.
pub(crate) const ANGLE_NO_C_TABLE: &str =
    "is set to turn C, but this machine has no C table: it measures the part's angle and stops the program past its tolerance only";

/// The first-run check for a program that turns C by a measured angle (angle plan step 6;
/// George 2026-12-19: tilted G254 programs cut square with the angle in the offset's C).
pub(crate) const TURN_C_FIRST_RUN: &str = "adds the part's measured angle to the work offset's C (G10), so every toolpath after it, G254 included, cuts from the turned table, and takes it back off after the setup's last toolpath: single-block the first run and check #189, #521 and the offset's C after the probe. The alarm OFFSET C STILL TURNED BY LAST RUN means a run stopped before the angle came back off: subtract #521 from the offset's C, then set #521 vacant (#521=#0) and run again";

/// An angle probe set to turn C where the probe's frame is not square to C (the C axis is not
/// along Z with every rotary at 0): #189 is not a turn about C, so it measures and checks only.
pub(crate) const ANGLE_NOT_SQUARE_TO_C: &str = "is set to turn C, but this machine's C is not square to the probe with the table at 0: it measures the part's angle and stops the program past its tolerance only";

/// An angle that turned C with X or Y not probed in a later operation of the setup.
pub(crate) const NOT_PROBED_AFTER_TURN: &str = "turns the table about the C centre, which moves the part's zero unless it sits on that centre, and X and Y are not both probed after it: probe them in a toolpath after the angle probe";

/// Whether `machine` has a C table axis along Z (either way) with every rotary at 0, so an angle
/// probed square to the table is a turn about C.
fn c_square_to_z(machine: &solidcraft_cam_model::Machine) -> bool {
    machine.table_axes.iter().any(|a| {
        a.kind == AxisKind::Rotary
            && a.address.eq_ignore_ascii_case(&'C')
            && Vec3::from(a.direction).normalized().is_some_and(|d| same_dir(d, Vec3::new(0.0, 0.0, 1.0)) || same_dir(d, Vec3::new(0.0, 0.0, -1.0)))
    })
}

/// Whether `tp` holds an angle probe set to turn C.
fn turns_c(tp: &Toolpath) -> bool {
    tp.moves.iter().any(|m| matches!(&m.kind, MoveKind::Probe { cycle: ProbeCycle::Angle { angle, .. }, .. } if angle.apply == AngleUse::TurnC))
}

/// Whether the toolpath measures an angle that the ones after it turn by, either way.
fn turns_by_angle(tp: &Toolpath) -> bool {
    tp.moves.iter().any(|m| matches!(&m.kind, MoveKind::Probe { cycle: ProbeCycle::Angle { angle, .. }, .. } if angle.apply != AngleUse::CheckOnly))
}

/// Whether `op` is an angle probe that the toolpaths after it turn by with `G68`.
fn turns_by_g68(op: &solidcraft_cam_model::Operation) -> bool {
    use solidcraft_cam_model::{ProbeKind, Strategy};
    let Some(Strategy::Probe(p)) = op.kind.strategy() else { return false };
    matches!(p.probe, ProbeKind::AngleX | ProbeKind::AngleY) && p.angle.apply == AngleUse::Rotate
}

/// Where `tp` stands in its setup's order; `None` for one the setup doesn't list.
fn place_in(setup: &solidcraft_cam_model::Setup, tp: &Toolpath) -> Option<usize> {
    setup.operations.iter().position(|o| o.id == tp.operation)
}

/// Whether `a` runs before `b` in the whole setup; one the setup doesn't list counts as before.
fn runs_before(setup: &solidcraft_cam_model::Setup, a: &Toolpath, b: &Toolpath) -> bool {
    place_in(setup, a) <= place_in(setup, b)
}

/// The angle probes among `left_out` that turn a toolpath of `s` in `run` (some of `s.toolpaths`,
/// which a part file holds): those above it in the whole setup, up to the first angle the file
/// measures itself. And whether no one angle is right for `run`: some of it runs straight or by
/// another angle, or an other program of the part file turns by another.
fn angles_left_out<'t>(s: &crate::PostSetup<'_>, run: std::ops::Range<usize>, left_out: &'t [Toolpath]) -> (Vec<&'t Toolpath>, bool) {
    let own = s.toolpaths.iter().position(turns_by_angle).unwrap_or(s.toolpaths.len());
    let above = |tp: &Toolpath| left_out.iter().filter(|l| turns_by_angle(l) && runs_before(s.setup, l, tp)).count();
    // How many of them stand above each toolpath: the last of those is the one it turns by.
    let angles = |r: std::ops::Range<usize>| -> Vec<usize> {
        s.toolpaths.get(r.start..r.end.min(own)).unwrap_or_default().iter().filter(|tp| !is_manual(tp)).map(above).collect()
    };
    let here = angles(run);
    let Some(last) = here.iter().copied().max().filter(|n| *n > 0) else { return (Vec::new(), false) };
    // Only one is kept at the control, for all the programs of the file.
    let mixed = here.iter().chain(angles(0..own).iter().filter(|n| **n > 0)).any(|n| *n != last);
    let mut turning: Vec<&Toolpath> = left_out.iter().filter(|l| turns_by_angle(l)).collect();
    turning.sort_by_key(|l| place_in(s.setup, l));
    turning.truncate(last);
    (turning, mixed)
}

/// Whether `left_out` measures the angle again, after one `s` measures itself and before a toolpath
/// of `s` that turns by it in the whole setup.
fn measured_again(s: &crate::PostSetup<'_>, left_out: &Toolpath) -> bool {
    if !turns_by_angle(left_out) || place_in(s.setup, left_out).is_none() {
        return false;
    }
    let (before, after): (Vec<&Toolpath>, Vec<&Toolpath>) = s.toolpaths.iter().partition(|tp| runs_before(s.setup, tp, left_out));
    before.iter().any(|tp| turns_by_angle(tp)) && after.iter().take_while(|tp| !turns_by_angle(tp)).any(|tp| !is_manual(tp))
}

/// Which of X and Y a probe cycle that sets the work offset sets.
fn sets_xy(cycle: &ProbeCycle) -> [bool; 2] {
    match cycle {
        ProbeCycle::Surface { axis, .. } | ProbeCycle::Web { axis, .. } | ProbeCycle::Pocket { axis, .. } => {
            [*axis == ProbeAxis::X, *axis == ProbeAxis::Y]
        }
        ProbeCycle::Bore { .. } | ProbeCycle::Boss { .. } | ProbeCycle::Corner { .. } => [true, true],
        ProbeCycle::Angle { .. } => [false, false],
    }
}

/// The alarm of a program that needs an angle measured in one before it.
const ANGLE_FIRST: &str = "(PROBE THE ANGLE FIRST)";

/// An angle probe that a part file goes without: a run that finished has cleared its angle.
pub(crate) const ANGLE_LEFT_OUT: &str = "measures the part's angle and isn't in this program, so the program stops before it cuts with PROBE THE ANGLE FIRST: tick it, if the edge it touches is still there";

/// An angle probe that a part file goes without, though it measures an angle of its own before it.
pub(crate) const ANGLE_AGAIN_LEFT_OUT: &str =
    "measures the part's angle again and isn't in this program: the toolpaths after it turn by the angle measured before it";

/// A probe that sets the work offset after the angle in the same probing operation: it measures
/// before the table turns.
pub(crate) const PROBED_BEFORE_TURN: &str =
    "sets X, Y or Z before the table turns by the measured angle (it turns at the next toolpath): probe them in a toolpath after the angle probe";

/// Where the measured angle error is kept for `G68 ... R`: the first of the user variables kept
/// at power off that Renishaw's macros leave alone (#520-#539, manual p. ii, Haas
/// recommendations).
pub(crate) const ANGLE_VAR: &str = "#520";

/// Where the angle added to a work offset's C is kept until it comes back off, kept at power off
/// too. Its own variable: a setup may turn C by one angle and the program (`G68`) by another, and
/// an angle left in [`ANGLE_VAR`] by a stopped run says nothing about the offset's C.
pub(crate) const C_VAR: &str = "#521";

/// How far (mm, 0.0005 in) a probe's setting may move under the measured angle before it warns.
const TOUCH_OFF_LIMIT: f64 = 0.0127;

/// Said before an operation that goes down a helix with compensation on: not proved at the shop's
/// machines yet (Verify Vera, 2026-12-23).
pub(crate) const COMP_HELIX_FIRST_RUN: &str = "CUTTER COMP ON A HELIX - SINGLE BLOCK THE FIRST RUN";

/// The first-run check for a program that turns by a measured angle.
pub(crate) const ROTATE_FIRST_RUN: &str = "turns the toolpaths after it by the part's measured angle (G68, needs the control's Rotation and Scaling option): single-block the first run and check #189 and #520 on the macro variables page after the probe";

/// An angle probe set to turn the program, in a setup that runs in several vises: one angle
/// variable serves the whole program, so the angle is only checked (Verify Vera, #624).
pub(crate) const ANGLE_SEVERAL_RUNS: &str = "the setup runs in several vises and each part would need its own angle, so turning by the measured angle is left out: the angle is only checked against its tolerance";

/// A probe set to correct a tool's diameter offset, in a setup that cuts every vise with a tool
/// before the next: each vise's probe would add the same error to that one offset.
pub(crate) const CORRECTION_SEVERAL_RUNS: &str = "the setup cuts every vise with a tool before the next, so each vise's probe would correct the same tool offset again: the size is only checked (against the most it may correct by). Run the setup by part to correct the tool";

/// A setup run in several vises: some vises' offsets have no place on the table yet (or the
/// setup's own hasn't), so nothing checks the program reaches them (Verify Vera, #624). With every
/// place typed the engine's machine check replays each offset (Sim Simone, #639) and this is not said.
pub(crate) const TRAVEL_NOT_CHECKED: &str =
    "travel is not checked in the other vises' work offsets until their places on the table are known: check the program reaches each part";

/// An angle probe set to rotate that comes after the setup's X, Y or Z were probed.
pub(crate) const ANGLE_NOT_FIRST: &str =
    "the part's angle is probed after its X, Y or Z: probe the angle first, so the other probes measure the part as it sits";

/// Whether a strategy's whole toolpath is smoothed as finishing (`Some(true)`) or roughing
/// (`Some(false)`), the way the shop's programs set G187 once per operation (the trial
/// part: P2 on the adaptive, P3 on the contours, the bore and the chamfer, a 3D pass that
/// leaves stock P2 and the one after it P3). Clearing strategies rough; contours, bores,
/// chamfers, engraving and 3D finishing finish unless they leave stock. `None` (facing, drilling,
/// probing, threads and the rest): each section's own mark decides, as before.
fn smoothing_class(s: &Strategy) -> Option<bool> {
    let leaves_stock = |p: &Passes| p.radial_stock_to_leave > 0.0 || p.axial_stock_to_leave > 0.0;
    match s {
        Strategy::Pocket2d { .. } | Strategy::Adaptive2d { .. } | Strategy::Slot { .. } | Strategy::Adaptive3d { .. } => Some(false),
        Strategy::Contour2d { passes, .. }
        | Strategy::Bore { passes, .. }
        | Strategy::Trace { passes, .. }
        | Strategy::Parallel3d { passes, .. }
        | Strategy::Flow3d { passes, .. }
        | Strategy::Blend3d { passes, .. }
        | Strategy::Scallop3d { passes, .. }
        | Strategy::Pencil3d { passes, .. }
        | Strategy::Contour3d { passes, .. }
        | Strategy::SteepShallow3d { passes, .. } => Some(!leaves_stock(passes)),
        Strategy::Chamfer2d { .. } | Strategy::Engrave(_) | Strategy::Scribe { .. } => Some(true),
        _ => None,
    }
}

/// An angle probe whose face is at X0 or Y0.
pub(crate) const ANGLE_AT_ZERO: &str =
    "the angle probe's face is at X0 or Y0, which the Renishaw cycle may refuse (alarm 91); check it on the first run";

/// The tolerance of the angle probe in `tp` that turns the operations after it (`G68`), if any.
fn rotate_tolerance(tp: &Toolpath) -> Option<f64> {
    tp.moves.iter().find_map(|m| match &m.kind {
        MoveKind::Probe { cycle: ProbeCycle::Angle { angle, .. }, .. } if angle.apply == AngleUse::Rotate => Some(angle.tolerance_deg),
        _ => None,
    })
}

/// The tolerance of the angle that still turns the program (`G68`) after `before`, if one does:
/// the last angle probe set to rotate, unless a later one turned C (`c_turns`: here it can).
fn still_rotated<'t>(before: impl Iterator<Item = &'t Toolpath>, c_turns: bool) -> Option<f64> {
    let mut last = None;
    for m in before.flat_map(|tp| &tp.moves) {
        if let MoveKind::Probe { cycle: ProbeCycle::Angle { angle, .. }, .. } = &m.kind {
            match angle.apply {
                AngleUse::Rotate => last = Some(angle.tolerance_deg),
                AngleUse::TurnC if c_turns => last = None,
                AngleUse::TurnC | AngleUse::CheckOnly => {}
            }
        }
    }
    last
}

/// Why an operation can't run under `G68` here: a turned work plane (G254) or the tool tip
/// control (G234), or engraving (G47), none of which the Haas G68 page says may run rotated.
fn rotation_refuses(tp: &Toolpath, frame: &Frame) -> Option<String> {
    let code = match frame {
        Frame::Tcpc { .. } => Some("G234"),
        Frame::Plane { dwo: Some(_), .. } => Some("G254"),
        _ => None,
    }
    .or_else(|| tp.moves.iter().any(|m| matches!(m.kind, MoveKind::TextEngrave { .. })).then_some("G47"))?;
    Some(format!("the part's measured angle turns this setup's program (G68), and the Haas G68 page does not say {code} may run rotated"))
}

/// The lowest Z the tool's tip reaches in `tp`, mm in the setup's work coordinates (the tool
/// list's `ZMIN`): a hole's bottom, a web's or boss's measuring height, and for an arc off the XY
/// plane its bottom where it passes it (it may dip below both ends). `None` for a toolpath on a turned
/// plane or with a tilted tool, where the program's Z is not the work Z, and for engraving (the
/// control's own letters).
fn lowest_z(tp: &Toolpath) -> Option<f64> {
    let up = Vec3::new(0.0, 0.0, 1.0);
    let shift = match &tp.work_plane {
        None => 0.0,
        Some((o, x, z)) => {
            let (o, x, _, z) = orthonormal(*o, *x, *z).ok()?;
            if !(same_dir(x, Vec3::new(1.0, 0.0, 0.0)) && same_dir(z, up)) {
                return None;
            }
            o.z
        }
    };
    let mut low: Option<f64> = None;
    let mut last: Option<Vec3> = None;
    for m in &tp.moves {
        let from = last;
        if !matches!(m.kind, MoveKind::Section { .. } | MoveKind::Manual { .. }) {
            last = Some(Vec3::from(m.to));
        }
        let z = match &m.kind {
            MoveKind::Section { .. } | MoveKind::Compensation { .. } | MoveKind::Manual { .. } => continue,
            MoveKind::TextEngrave { .. } => return None,
            _ if !same_dir(Vec3::from(m.axis), up) => return None,
            MoveKind::Cycle { depth, .. } => m.to[2] - depth,
            MoveKind::Probe { cycle: ProbeCycle::Web { z, .. } | ProbeCycle::Boss { z, .. }, .. } => z.min(m.to[2]),
            // Smoothed 3D passes are shallow arcs of many feet of radius: the bottom of the whole
            // circle is far below the part, so only the stretch cut counts.
            MoveKind::Arc { center, normal, ccw } if normal[2].abs() < 1.0 - 1.0e-9 => {
                let arc = from.and_then(|s| Arc::new(s, Vec3::from(m.to), Vec3::from(*center), Vec3::from(*normal), *ccw).ok());
                arc.map_or(m.to[2], |a| a.lowest_z().min(m.to[2]))
            }
            _ => m.to[2],
        };
        if !z.is_finite() {
            return None;
        }
        low = Some(low.map_or(z, |l| l.min(z)));
    }
    low.map(|l| l + shift)
}

/// The register words of `G10` for the offset the setup cuts from (Haas G10 page): `L2 P1`-`P6`
/// for G54-G59, `L20 P1`-`P99` for G154 P1-P99. `None` for anything else.
fn offset_register_words(offset: &[String]) -> Option<[String; 2]> {
    match offset {
        [g] => g
            .strip_prefix('G')
            .and_then(|n| n.parse::<u32>().ok())
            .filter(|n| (54..=59).contains(n))
            .map(|n| ["L2".to_string(), format!("P{}", n - 53)]),
        [g, p] if g == "G154" => {
            p.strip_prefix('P').and_then(|n| n.parse::<u32>().ok()).filter(|n| (1..=99).contains(n)).map(|n| ["L20".to_string(), format!("P{n}")])
        }
        _ => None,
    }
}

/// The macros' S word for the offset the setup cuts from (manual p. 3-2): S1.-S6. for G54-G59 (with the
/// decimal point the shop's probing programs write), S154.01-S154.99 for G154 P1-P99.
fn probe_offset_word(offset: &[String]) -> Result<String, String> {
    match offset {
        [g] => g
            .strip_prefix('G')
            .and_then(|n| n.parse::<u32>().ok())
            .filter(|n| (54..=59).contains(n))
            .map(|n| format!("S{}.", n - 53))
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

/// A tool break check's tool, as the job has it: why it is left out when the machine has no tool
/// setter, or when it names none (no tool
/// before it, plan "Manual NC finish"), one the job doesn't have, a probe (never sent to the
/// tool setter) or a hand-loaded tool (the cycle's O9850 takes the tool from the changer,
/// H-2000-6223 p. 5-9). Any other toolpath passes.
pub(crate) fn break_check_tool(machine: &Machine, tools: &[Tool], tp: &Toolpath) -> Result<(), String> {
    for m in &tp.moves {
        if let MoveKind::Manual { action: ManualAction::BreakCheck { tool, .. } } = &m.kind {
            if solidcraft_cam_kinematics::tool_setter(machine) == Some(false) {
                return Err(format!("the tool break check needs a tool setter on the table, and {} has none", machine.name));
            }
            match tool {
                None => return Err("the tool break check has no tool before it to check".into()),
                Some(id) => match tools.iter().find(|t| &t.id == id) {
                    None => return Err(format!("the tool break check's tool `{id}` is not in the job's tools")),
                    Some(t) if t.kind == ToolKind::Probe => {
                        return Err(format!("the tool break check can't check a probe (T{}): a probe never goes to the tool setter", t.number));
                    }
                    Some(t) if t.manual_tool_change => {
                        return Err(format!(
                            "the tool break check can't check a hand-loaded tool (T{}): the cycle takes the tool from the tool changer",
                            t.number
                        ));
                    }
                    Some(_) => {}
                },
            }
        }
    }
    Ok(())
}

/// What a toolpath posts for compensation (`comp_plan`): its moves, and the indices of each
/// lead-in (with its G41/G42) and lead-out.
struct CompPlan<'t> {
    moves: &'t [Move],
    lead_ins: Vec<(usize, &'static str)>,
    lead_outs: Vec<usize>,
    /// Control: the profile's corner arcs, which are not posted (`check_profile_offset`).
    skip: Vec<usize>,
    /// Whether an arc goes down with compensation on (a bore's helix).
    helix: bool,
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

/// The same for a thread mill under Wear, which has no room for more in a drilled hole (.020 in,
/// mm). [`tool_corrections`] holds what a probe may add to its offset under its lead arcs.
pub(crate) const THREAD_COMP_LEAD_MIN: f64 = 0.508;

/// How far a Control profile point may be from where the tool radius puts it, mm.
const PROFILE_TOLERANCE: f64 = 1.0e-3;

/// A toolpath that asks the control for cutter compensation (a compensation span or a Control
/// profile), refused by name, for a post that does not write G41/G42 yet (the Mazak's).
pub(crate) fn refuse_control_comp(tp: &Toolpath) -> Result<(), String> {
    let spans = solidcraft_cam_model::compensation_spans(&tp.moves)?;
    if !spans.is_empty() || tp.control_profile.is_some() {
        return Err(
            "this toolpath asks the control for cutter compensation (G41/G42), which this post does not write yet; set its compensation to Computer"
                .into(),
        );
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
        let others = tp.moves.iter().filter(|m| !m.kind.is_marker()).count();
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

/// The most places named in one warning.
const PLACES_NAMED: usize = 6;

/// The warning for the holes or loops cut without G41 while others of the same toolpath have it,
/// by `places` (each once). On a tilted plane the program's X and Y are turned, so only how many.
pub(crate) fn without_g41(places: &[String], tilted: bool) -> String {
    let which = match places {
        [_] if tilted => "one of its holes or loops is".to_string(),
        many if tilted => format!("{} of its holes or loops are", many.len()),
        [one] => format!("the one at {one} is"),
        many => {
            let named = many.iter().take(PLACES_NAMED).map(String::as_str).collect::<Vec<_>>().join(", ");
            match many.len().saturating_sub(PLACES_NAMED) {
                0 => format!("the {} at {named} are", many.len()),
                more => format!("{} holes or loops, at {named} and {more} more places, are", many.len()),
            }
        }
    };
    let size = if places.len() == 1 { "its size" } else { "their size" };
    format!("{which} cut without G41: changing the wear offset won't change {size}")
}
