//! Straight down into the stock with a tool that has no cutting edge at its middle: what stands
//! under the middle is pushed on, not cut. A face mill, and any mill whose record says it isn't
//! center cutting.

use serde::{Deserialize, Serialize};
use solidcraft_cam_model::{Tool, ToolKind};
use solidcraft_math::Vec3Geom;

use crate::cutter::{Cutter, Piece, ToolPart};
use crate::motion::Span;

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
