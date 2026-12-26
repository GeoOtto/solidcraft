//! A tool that is wrong for its drilling cycle or its depth, said in red.
//!
//! A tap has to turn back out at its pitch. A plain drilling cycle pulls it straight out and it
//! breaks. The same goes for a thread mill sent straight down, a spot drill taken as deep as the
//! hole, and a tap or reamer taken down onto the cone its drill left. Read off the moves that are
//! posted, not off a finding made with them, so a toolpath kept or imported from before says it
//! too. Post still writes the program.

use std::sync::Arc;

use solidcraft_cam_fixture::StockBox;
use solidcraft_cam_sheet::SheetUnits;
use solidcraft_doc::manufacture::Manufacture;
use solidcraft_doc::manufacture::model::{DrillCycle, MoveKind, Operation, Setup, Stock, Tool, ToolKind, Toolpath};
use solidcraft_math::prelude::*;

use super::manufacture_output::length_in;
use super::manufacture_toolpath::{Frame, toolpath_frame};
use crate::Session;

/// How far a tap's feed a turn may be from its pitch before it is said, as a part of the pitch:
/// room for a feed typed rounded, and less than between M8 x 1.25 and 5/16-20 (1.6%).
const FEED_OFF_PITCH: f64 = 0.01;

/// How far apart (mm) the middles of a drilled hole and of the tap after it may be and still be one.
const SAME_HOLE: f64 = 0.01;

/// How far (mm; .002 in) a depth may go past another before it is said: typed depths are rounded.
const DEEPER: f64 = 0.0508;

/// The point angle of a drill that gives none, degrees: the common one, and the line says so.
const USUAL_POINT: f64 = 118.0;

/// The smallest drill, in pitches under the tap's own size, whose hole counts as the tap's: a full
/// 60° thread takes 1.08, and a smaller pilot is opened by a later drill.
const DRILLED_FOR_TAP: f64 = 1.3;

/// The same for a reamer, and a tap with no pitch: as a part of its diameter.
const DRILLED_FOR: f64 = 0.8;

/// What is said of the drilling cycles of a setup.
#[derive(Default)]
pub(crate) struct Said {
    /// In red, each with the operation it is about.
    pub red: Vec<(String, String)>,
    /// Plain notes: nothing in the program is known to be wrong, but look.
    pub notes: Vec<String>,
}

/// One line about one toolpath by itself.
enum Line {
    Red(String),
    Note(String),
}

/// One operation as posted.
struct Cut<'a> {
    op: &'a Operation,
    tool: &'a Tool,
    path: &'a Toolpath,
}

/// A hole a drill made, in the setup's frame: its middle on top, which way the drill points, and
/// how far below that top it is drilled full size.
struct Drilled {
    /// The operation's place in the setup.
    nth: usize,
    top: [f64; 3],
    up: [f64; 3],
    full: f64,
}

/// The box in the WCS of a stock given as bodies or by an earlier setup, for [`said`]; a box, cylinder
/// or tube stock is its own (`None`).
pub(crate) fn held_stock(s: &Session, setup: &Setup) -> Option<StockBox> {
    match &setup.stock {
        Stock::Body { .. } | Stock::FromSetup { .. } => super::manufacture::stock_box("cam.operation.generate", s, &setup.wcs, &setup.stock, 0).ok(),
        _ => None,
    }
}

/// What is wrong, or worth a look, in the drilling cycles of `toolpaths`, in the setup's order.
/// `held` is the box of a stock given as bodies or by an earlier setup.
pub(crate) fn said(m: &Manufacture, setup: &Setup, held: Option<StockBox>, toolpaths: &[(String, Arc<Toolpath>)], units: SheetUnits) -> Said {
    let stock = held.map_or_else(|| setup.stock.clone(), |(min, max)| Stock::Box { min, max, tenon: None });
    let cuts: Vec<Cut<'_>> = toolpaths
        .iter()
        .filter_map(|(id, t)| {
            let op = setup.operations.iter().find(|o| o.id == *id)?;
            Some(Cut { op, tool: m.tool(&op.tool)?, path: t })
        })
        .collect();
    let mut out = Said::default();
    let follows = |c: &Cut<'_>| matches!(c.tool.kind, ToolKind::Tap | ToolKind::Reamer);
    let wcs = Frame::of_wcs(&setup.wcs).ok().filter(|_| cuts.iter().any(follows));
    let holes = wcs.as_ref().map_or_else(Vec::new, |wcs| drilled(&cuts, wcs));
    for (nth, c) in cuts.iter().enumerate() {
        let mut red = |line: String| out.red.push((c.op.id.clone(), format!("{}: {line}", c.op.name)));
        match by_itself(c.tool, c.path, units) {
            Some(Line::Red(line)) => red(line),
            Some(Line::Note(line)) => out.notes.push(format!("{}: {line}", c.op.name)),
            None => {}
        }
        match wcs.as_ref().filter(|_| follows(c)).and_then(|wcs| after_its_drill(&cuts, nth, &holes, wcs, &stock, units)) {
            Some(Line::Red(line)) => out.red.push((c.op.id.clone(), format!("{}: {line}", c.op.name))),
            Some(Line::Note(line)) => out.notes.push(format!("{}: {line}", c.op.name)),
            None => {}
        }
    }
    out
}

/// Every hole the drills of `cuts` make.
fn drilled(cuts: &[Cut<'_>], wcs: &Frame) -> Vec<Drilled> {
    let mut out = Vec::new();
    for (nth, c) in cuts.iter().enumerate().filter(|(_, c)| c.tool.kind == ToolKind::Drill) {
        let frame = toolpath_frame(wcs, c.path);
        let up = frame.dir_out([0.0, 0.0, 1.0]);
        let half = given_point(c.tool).unwrap_or(USUAL_POINT.to_radians()) / 2.0;
        let point = c.tool.diameter / 2.0 / half.det_tan();
        out.extend(c.path.moves.iter().filter_map(|m| match &m.kind {
            MoveKind::Cycle { depth, .. } => Some(Drilled { nth, top: frame.point_out(m.to), up, full: depth - point }),
            _ => None,
        }));
    }
    out
}

/// A tool's point angle where it gives one that can be.
fn given_point(tool: &Tool) -> Option<f64> {
    tool.tip_angle.filter(|a| a.is_finite() && *a > 1e-3 && *a <= std::f64::consts::PI)
}

/// A tap or reamer, the `nth` of `cuts`, that goes in before the drill for its hole, or past where
/// the drill before it cuts its whole diameter: the most it does in any hole. Nothing for a hole
/// no drill here made (an earlier setup may have), nor for one some other tool cut that deep, nor
/// under the stock's bottom, where there is only air: a through hole is tapped past it. A note
/// where the stock can't be measured.
fn after_its_drill(cuts: &[Cut<'_>], nth: usize, holes: &[Drilled], wcs: &Frame, stock: &Stock, units: SheetUnits) -> Option<Line> {
    let Cut { tool, path, .. } = &cuts[nth];
    let least = match tool.thread_pitch.filter(|p| tool.kind == ToolKind::Tap && p.is_finite() && *p > 0.0) {
        Some(pitch) => tool.diameter - DRILLED_FOR_TAP * pitch,
        None => DRILLED_FOR * tool.diameter,
    };
    let frame = toolpath_frame(wcs, path);
    // The lowest corner of the stock along the tool.
    let floor = solidcraft_cam_toolpath::face::stock_extent(stock, path.work_plane.as_ref()).ok().map(|(low, _)| low[2]).filter(|z| z.is_finite());
    // Some other tool before this one, not a pointed one, got down to `z` there. It walks their
    // moves, so it is asked last.
    let opened = |at: [f64; 3], z: f64| {
        let others =
            cuts[..nth].iter().filter(|c| !matches!(c.tool.kind, ToolKind::Drill | ToolKind::Tap | ToolKind::Probe) && c.tool.tip_angle.is_none());
        others.into_iter().any(|c| {
            let low = toolpath_frame(wcs, c.path).point_in(frame.point_out([at[0], at[1], z]));
            solidcraft_cam_toolpath::bore::reaches(&c.path.moves, c.tool.diameter / 2.0, low, tool.diameter / 2.0)
        })
    };
    let mut most: Option<(f64, &Tool)> = None;
    for m in &path.moves {
        let MoveKind::Cycle { depth, .. } = &m.kind else { continue };
        // Under the stock there is only air.
        let bottom = floor.unwrap_or(f64::NEG_INFINITY).max(m.to[2] - depth);
        // The lowest full size before it in this hole, and the first drill that comes after it.
        let (mut before, mut after): (Option<(f64, &Tool)>, Option<&Tool>) = (None, None);
        for h in holes.iter().filter(|h| cuts[h.nth].tool.diameter >= least) {
            let top = frame.point_in(h.top);
            if (top[0] - m.to[0]).det_hypot(top[1] - m.to[1]) > SAME_HOLE || frame.dir_in(h.up)[2] < 1.0 - 1e-9 {
                continue;
            }
            let (drill, low) = (cuts[h.nth].tool, top[2] - h.full);
            if h.nth > nth {
                after = after.or(Some(drill));
            } else if before.is_none_or(|(z, _)| low < z) {
                before = Some((low, drill));
            }
        }
        match (before, after) {
            (None, Some(drill)) if !opened(m.to, bottom + DEEPER) => {
                return Some(Line::Red(format!("T{} goes in before T{} drills the hole: move it after the drill", tool.number, drill.number)));
            }
            (Some((low, drill)), _) if low - bottom > most.map_or(DEEPER, |(d, _)| d) && !opened(m.to, bottom + DEEPER) => {
                most = Some((low - bottom, drill));
            }
            _ => {}
        }
    }
    let (past, drill) = most?;
    let taken = if given_point(drill).is_none() { format!(" (T{}'s point taken as {USUAL_POINT} degrees)", drill.number) } else { String::new() };
    let line = format!(
        "T{} goes {} past where T{} drills full size, down onto the cone its point leaves{taken}: drill deeper by at least that",
        tool.number,
        length_in(past, units),
        drill.number
    );
    Some(if floor.is_some() { Line::Red(line) } else { Line::Note(line) })
}

/// What this tool may not do in any drilling cycle, in shop words: it is sent straight down.
fn never_drills(kind: ToolKind) -> Option<&'static str> {
    Some(match kind {
        ToolKind::ThreadMill => "a thread mill",
        ToolKind::SlotMill => "a slot mill",
        ToolKind::LollipopMill => "a lollipop mill",
        ToolKind::DovetailMill => "a dovetail cutter",
        ToolKind::FaceMill => "a face mill",
        ToolKind::Probe => "a probe",
        _ => return None,
    })
}

/// A pointed tool that only starts or chamfers holes: its name, and how deep it goes (mm) before
/// its full body is in the hole.
fn starts_holes(tool: &Tool) -> Option<(&'static str, f64)> {
    let name = match tool.kind {
        ToolKind::SpotDrill => "a spot drill",
        ToolKind::CenterDrill => "a center drill",
        ToolKind::CounterSink => "a countersink",
        ToolKind::ChamferMill => "a chamfer mill",
        _ => return None,
    };
    // A center drill's angle may be its pilot's or its body's: its diameter is past both.
    let tip = given_point(tool).filter(|_| tool.kind != ToolKind::CenterDrill);
    Some((name, tip.map_or(tool.diameter, |a| tool.diameter / 2.0 / (a / 2.0).det_tan())))
}

/// What is wrong for `tool` in one toolpath by itself; `None` when nothing is.
fn by_itself(tool: &Tool, t: &Toolpath, units: SheetUnits) -> Option<Line> {
    let name = format!("T{}", tool.number);
    let tap = tool.kind == ToolKind::Tap;
    let mut tapping = None;
    let mut cuts = false;
    // The deepest a pointed tool that only starts holes goes.
    let mut deepest = 0.0_f64;
    for m in &t.moves {
        match &m.kind {
            MoveKind::Cycle { cycle: DrillCycle::Tap { .. }, .. } => tapping = tapping.or(Some(m.feed)),
            MoveKind::Cycle { cycle, .. } if tap => {
                let runs = match cycle {
                    DrillCycle::Peck { .. } => "a peck drilling cycle",
                    DrillCycle::ChipBreak { .. } => "a chip breaking cycle",
                    DrillCycle::Bore { .. } => "a boring cycle",
                    DrillCycle::Drill { .. } | DrillCycle::Tap { .. } => "a plain drilling cycle",
                };
                return Some(Line::Red(format!("{name} is a tap in {runs}, so it comes out without turning back and breaks: set Cycle to Tap")));
            }
            MoveKind::Cycle { cycle, depth, .. } => {
                if let Some(what) = never_drills(tool.kind) {
                    return Some(Line::Red(format!(
                        "{name} is {what} in a drilling cycle, which sends it straight down into the hole: use another toolpath or tool"
                    )));
                }
                deepest = deepest.max(*depth);
                if tool.kind == ToolKind::Reamer && matches!(cycle, DrillCycle::Peck { .. } | DrillCycle::ChipBreak { .. }) {
                    return Some(Line::Red(format!("{name} is a reamer in a pecking cycle: set Cycle to Bore, so it feeds in and out once")));
                }
            }
            MoveKind::Linear | MoveKind::Arc { .. } => cuts = true,
            _ => {}
        }
    }
    // Counted from the hole's top, which may have air under it (a counterbore), and a little past
    // the point is common: red only from half the diameter past it.
    if let Some((what, point)) = starts_holes(tool).filter(|(_, point)| deepest > point + DEEPER) {
        let far = deepest > point + tool.diameter / 2.0;
        let (depth, point) = (length_in(deepest, units), length_in(point, units));
        let line = format!("{name} is {what} and goes {depth} deep, past its {point} point: use a drill, or chamfer the hole with it");
        return Some(if far { Line::Red(line) } else { Line::Note(line) });
    }
    let Some(feed) = tapping else {
        return (tap && cuts).then(|| Line::Red(format!("{name} is a tap, and this toolpath feeds it sideways like a mill: use another tool")));
    };
    if !tap {
        return Some(Line::Red(format!("{name} runs the tapping cycle and is not set as a tap: change the tool or the Cycle")));
    }
    let turn = feed / t.spindle_rpm;
    match tool.thread_pitch.filter(|p| p.is_finite() && *p > 0.0) {
        // The posts then feed what was typed over the speed.
        None => Some(Line::Red(format!(
            "{name} has no pitch, so the program taps at the feed typed, {} a turn: set the tap's pitch",
            length_in(turn, units)
        ))),
        // The posts feed the pitch whatever was typed, so the program is right if the pitch is.
        Some(pitch) if (turn - pitch).abs() > FEED_OFF_PITCH * pitch => Some(Line::Note(format!(
            "the feed typed is {} a turn and {name}'s pitch is {}: the program taps at the pitch, so check it",
            length_in(turn, units),
            length_in(pitch, units)
        ))),
        Some(_) => None,
    }
}
