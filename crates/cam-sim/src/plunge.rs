//! Straight down into the stock with a tool that has no cutting edge at its middle: what stands
//! under the middle is pushed on, not cut. A face mill, and any mill whose record says it isn't
//! center cutting.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use solidcraft_cam_model::{Tool, ToolKind, Toolpath};
use solidcraft_math::{Vec3, Vec3Geom};

use crate::cutter::{Cutter, Piece, ToolPart};
use crate::motion::{Span, spans_through};

/// How far a move may lean off the tool's axis and still be straight down (about 1°): the cosine.
const STRAIGHT: f64 = 0.99985;
/// A move down shorter than this, or stock under the middle no higher, is no plunge, mm (.001 in).
const LEAST: f64 = 0.0254;
/// How far round the tool's middle is looked at, in the stock's cells: half a cell's diagonal and a
/// hair, so a column of it always stands there, and none that a small pilot hole's own wall leaves.
const MIDDLE: f64 = 0.7072;

/// How high a drill's 118° point leaves its cone for each mm out from the middle.
const POINT_SLOPE: f64 = 0.601;
/// What stands under the middle is never taken for a drill's cone past this, mm (.010 in).
const MOST_CONE: f64 = 0.254;

/// A feed move straight down into stock standing under the middle of a tool that can't cut there.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Plunge {
    pub move_index: usize,
    /// How much stock stood under the middle on the way down, mm.
    pub depth: f64,
    /// The tool tip where it comes to that stock.
    pub at: [f64; 3],
}

/// Whether `tool` has no cutting edge at its middle, as far as its record and its kind say. Never
/// of one that is made to go down a hole, or that has its own checks there (drills, taps, reamers,
/// boring bars, thread mills).
#[must_use]
pub fn no_center_edge(tool: &Tool) -> bool {
    match tool.kind {
        ToolKind::FaceMill => tool.centre_cutting != Some(true),
        ToolKind::FlatEndMill
        | ToolKind::BallEndMill
        | ToolKind::BullNoseEndMill
        | ToolKind::ChamferMill
        | ToolKind::SlotMill
        | ToolKind::LollipopMill
        | ToolKind::TaperedMill
        | ToolKind::DovetailMill
        | ToolKind::Other => tool.centre_cutting == Some(false),
        ToolKind::ThreadMill
        | ToolKind::Drill
        | ToolKind::SpotDrill
        | ToolKind::CenterDrill
        | ToolKind::CounterSink
        | ToolKind::CounterBore
        | ToolKind::Reamer
        | ToolKind::BoringBar
        | ToolKind::Tap
        | ToolKind::Probe => false,
    }
}

/// Whether `span` feeds straight down the tool's own axis.
fn straight_down(span: &Span) -> bool {
    let (way, long) = (span.to - span.from, span.length());
    !span.rapid && span.fixed_axis() && long > LEAST && -way.dot(span.axis_from) >= STRAIGHT * long
}

/// For each of `spans` that goes straight down, the room its tool's middle sweeps, over the end of
/// it, [`MIDDLE`] of the stock's `cell` wide. Nothing for a tool that cuts at its middle.
pub(crate) fn middles(tool: &Tool, spans: &[Span], cell: f64) -> Vec<Option<Cutter>> {
    if !no_center_edge(tool) {
        return Vec::new();
    }
    let middle = |s: &Span| {
        let wide = MIDDLE * cell;
        let room = Piece::Frustum { h0: 0.0, h1: s.length(), r0: wide, r1: wide };
        straight_down(s).then(|| Cutter::of_piece(tool, ToolPart::Flutes, room))
    };
    spans.iter().map(middle).collect()
}

/// How high the cone a drill's point left stands, at most, where the middle is looked at in a stock
/// of `cell`: at the very middle there is nothing, but the columns looked at stand beside it, and
/// each is as high as the cone is over its own square.
pub(crate) fn cone(cell: f64) -> f64 {
    (POINT_SLOPE * 2.0 * MIDDLE * cell).min(MOST_CONE)
}

/// The plunge `span` is, with `met` of its middle's room in stock and `skin` of that what the run
/// may only have kept over an earlier cut's floor. None when what is left is no higher than `cone`.
pub(crate) fn found(span: &Span, met: f64, skin: f64, cone: f64) -> Option<Plunge> {
    let depth = met - skin;
    let at = span.to + span.axis_from * met;
    (depth > LEAST.max(cone)).then_some(Plunge { move_index: span.move_index, depth, at: [at.x, at.y, at.z] })
}

/// How far `p` is from the piece of a move from `a` to `b`, seen from above.
fn beside(p: Vec3, a: Vec3, b: Vec3) -> f64 {
    let flat = |v: Vec3| Vec3::new(v.x, v.y, 0.0);
    let (way, to) = (flat(b - a), flat(p - a));
    let along = way.dot(way);
    let t = if along > 0.0 { (to.dot(way) / along).clamp(0.0, 1.0) } else { 0.0 };
    (to - way * t).length()
}

/// The most places a cut is remembered at by [`at_a_glance`]; past them the rest isn't looked at.
const MOST_PLACES: usize = 4_000_000;

/// The plunges of `toolpath`, the first to cut a stock whose top is `top` at an X and Y (`None`
/// beside the stock), told from its moves alone, for a program written before the stock was cut on
/// the screen. Stock within the tool's radius of its own earlier moves, and a hair more, counts as gone
/// down to them, so a plunge can be left out but none is named that isn't one. Only for an upright
/// tool: nothing is said of a tilted one, nor of a toolpath that can't be followed whole.
#[must_use]
pub fn at_a_glance(toolpath: &Toolpath, tool: &Tool, top: &dyn Fn(f64, f64) -> Option<f64>) -> Vec<Plunge> {
    let radius = tool.diameter / 2.0;
    if !no_center_edge(tool) || !(radius.is_finite() && radius > LEAST) {
        return Vec::new();
    }
    let Ok((spans, left_out)) = spans_through(toolpath, None, radius / 50.0) else { return Vec::new() };
    if !left_out.is_empty() || spans.iter().any(|s| !s.fixed_axis() || s.axis_from.z < STRAIGHT) {
        return Vec::new();
    }
    // Where the tool has been, as pieces of its moves no longer than half its radius, in squares
    // as wide as a piece can reach from its middle. The hair is more than an arc's chords cut off.
    let reach = radius * 1.03;
    let square = |p: Vec3| ((p.x / (reach + radius / 4.0)).floor() as i64, (p.y / (reach + radius / 4.0)).floor() as i64);
    let mut been: HashMap<(i64, i64), Vec<(Vec3, Vec3)>> = HashMap::new();
    let (mut places, mut out) = (0usize, Vec::new());
    for s in &spans {
        if straight_down(s)
            && let Some(top) = top(s.to.x, s.to.y)
        {
            let (i, j) = square(s.to);
            let near = (i - 1..=i + 1).flat_map(|i| (j - 1..=j + 1).map(move |j| (i, j))).filter_map(|at| been.get(&at)).flatten();
            let gone = near.filter(|(a, b)| beside(s.to, *a, *b) <= reach).map(|(a, b)| a.z.min(b.z));
            out.extend(found(s, gone.fold(top.min(s.from.z), f64::min) - s.to.z, 0.0, 0.0));
        }
        let steps = (s.length() / (radius / 2.0)).ceil().clamp(1.0, MOST_PLACES as f64) as usize;
        places = places.saturating_add(steps);
        if places > MOST_PLACES {
            break;
        }
        let mut last = s.at(0.0).tip;
        for k in 1..=steps {
            let at = s.at(k as f64 / steps as f64).tip;
            been.entry(square((last + at) * 0.5)).or_default().push((last, at));
            last = at;
        }
    }
    out
}
