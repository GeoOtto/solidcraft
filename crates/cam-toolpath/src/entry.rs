//! How far down a descent may rapid over floor the same operation has already cut, so only the
//! last [`ENTRY_GAP`] is fed (SurfCAM row 18, 2026-12-23: 116 in fed down at 5 in/min through air,
//! 23 of 231 minutes).
//!
//! Only two things count as knowing the way is clear, both read from the moves before the descent:
//! - the tool itself has ended a feed move at this very point: whatever it holds (flutes, shank,
//!   holder) was there, so straight above it is open;
//! - every point under the tool, and [`ENTRY_ROOM`] round it, was passed over by earlier cuts, and
//!   nothing wider than the flutes comes down below the stock's top.
//!
//! Anywhere else the descent feeds from the feed height, as before.

use cad_values::{Seg2, Vec2};
use solidcraft_cam_model::{Move, MoveKind, Tool, ToolKind};
use solidcraft_math::prelude::*;

use crate::fixtures::Column;
use crate::geom2::TOL;

/// How far (mm) over floor already cut a descent goes on at the plunge feed: 0.02 in.
pub const ENTRY_GAP: f64 = 0.508;
/// How far (mm) past the flutes the floor must be cut for a rapid down between walls.
pub const ENTRY_ROOM: f64 = 0.1;
/// Points read across the tool's radius.
const ACROSS: f64 = 6.0;

/// The tool as a descent over cut floor sees it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ClearEntry {
    /// The flutes' radius, mm.
    radius: f64,
    /// How far over the tip the flutes are at their full radius (the corner radius): lower, a pass
    /// leaves cusps. `None` for a shape with no such height (a chamfer mill): only a point the tool
    /// has been at counts.
    full_at: Option<f64>,
    /// The lowest the tip may go between walls: nothing wider than the flutes is under the stock's
    /// top there.
    lowest: f64,
}

impl ClearEntry {
    /// For `tool` in stock whose top is at `stock_top` (`None` = not known). `None` for a cutter
    /// wider than what is above it (a slot, dovetail, lollipop or thread mill): where it cut, the
    /// way straight up need not be open.
    pub fn of(tool: &Tool, stock_top: Option<f64>) -> Option<ClearEntry> {
        let radius = tool.diameter / 2.0;
        let full_at = match tool.kind {
            ToolKind::FlatEndMill | ToolKind::BullNoseEndMill | ToolKind::FaceMill => Some(tool.corner_radius.max(0.0)),
            ToolKind::BallEndMill => Some(radius),
            ToolKind::ChamferMill => None,
            _ => return None,
        };
        // The first of the shank and holder wider than the flutes.
        let wider = Column::of(tool).bands.iter().filter(|b| b.radius > radius + TOL).map(|b| b.low).fold(f64::INFINITY, f64::min);
        let lowest = if wider.is_infinite() { f64::NEG_INFINITY } else { stock_top.map_or(f64::INFINITY, |top| top - wider) };
        (radius.is_finite() && radius > 0.0).then_some(ClearEntry { radius, full_at, lowest })
    }

    /// The Z a descent at `p` may rapid to, given the operation's `moves` so far. `None` when
    /// nothing says the way down is clear.
    fn down_to(&self, moves: &[Move], p: Vec2) -> Option<f64> {
        let at = |m: &Move| Vec2::new(m.to[0], m.to[1]);
        let been = moves.iter().filter(|m| matches!(m.kind, MoveKind::Linear | MoveKind::Arc { .. }) && at(m).dist(p) <= TOL).map(|m| m.to[2]);
        let been = been.fold(f64::INFINITY, f64::min);
        let floor = been.min(self.floor_under(moves, p).unwrap_or(f64::INFINITY));
        floor.is_finite().then_some(floor + ENTRY_GAP)
    }

    /// The height everything under the tool at `p` is cut down to, or `None`. The points read
    /// stand for the whole disc: each is taken as cut only when the pass reaches past it by as far
    /// as the next point can be.
    fn floor_under(&self, moves: &[Move], p: Vec2) -> Option<f64> {
        let full_at = self.full_at?;
        let step = self.radius / ACROSS;
        let share = step * std::f64::consts::FRAC_1_SQRT_2;
        let disc = self.radius + ENTRY_ROOM + share;
        let n = (disc / step).ceil() as i32;
        let mut points: Vec<(Vec2, f64)> = (-n..=n)
            .flat_map(|i| (-n..=n).map(move |j| Vec2::new(f64::from(i) * step, f64::from(j) * step)))
            .filter(|d| d.length() <= disc)
            .map(|d| (p + d, f64::INFINITY))
            .collect();
        let near = disc + self.radius;
        let mut from = moves.first()?.to;
        for m in moves {
            let (a, b, top) = (Vec2::new(from[0], from[1]), Vec2::new(m.to[0], m.to[1]), from[2].max(m.to[2]));
            from = m.to;
            let Some(cut) = plan_of(m, a, b) else { continue };
            // Away from the tool altogether: an arc lies within its own circle.
            let away = match cut {
                Seg2::Arc { center, radius, .. } => (center.dist(p) - radius).abs() > near,
                _ => p.x < a.x.min(b.x) - near || p.x > a.x.max(b.x) + near || p.y < a.y.min(b.y) - near || p.y > a.y.max(b.y) + near,
            };
            if away {
                continue;
            }
            for (q, low) in &mut points {
                if top < *low {
                    let off = if a.dist(b) > TOL || matches!(cut, Seg2::Arc { .. }) { cut.distance_to(*q) } else { q.dist(b) };
                    if off <= self.radius - share {
                        *low = top;
                    }
                }
            }
        }
        let floor = points.iter().map(|(_, low)| *low).fold(f64::NEG_INFINITY, f64::max) + full_at;
        (floor.is_finite() && floor >= self.lowest).then_some(floor)
    }
}

/// `moves` (one operation's, in its frame) with every straight-down feed that follows a rapid
/// going on at rapid as far as the way is known to be open, and feeding from there.
pub fn rapids_down(moves: Vec<Move>, entry: &ClearEntry) -> Vec<Move> {
    let mut out: Vec<Move> = Vec::with_capacity(moves.len());
    for m in moves {
        let straight = |a: &Move, b: &Move| Vec2::new(a.to[0], a.to[1]).dist(Vec2::new(b.to[0], b.to[1])) <= TOL;
        if m.kind == MoveKind::Linear
            && let Some(over) = out.last().filter(|o| o.kind == MoveKind::Rapid && straight(o, &m) && o.to[2] - m.to[2] > ENTRY_GAP)
            && let Some(clear) = entry.down_to(&out, Vec2::new(m.to[0], m.to[1])).map(|z| z.max(m.to[2] + ENTRY_GAP))
            && clear < over.to[2] - TOL
        {
            let down = Move { to: [over.to[0], over.to[1], clear], ..over.clone() };
            // One rapid down, not a stop at the feed height on the way.
            let before = out.len().checked_sub(2).and_then(|i| out.get(i));
            if before.is_some_and(|b| b.kind == MoveKind::Rapid && straight(b, &down) && b.to[2] > down.to[2]) {
                out.pop();
            }
            out.push(down);
        }
        out.push(m);
    }
    out
}

/// A feed move from `a` to `b` as seen from above.
fn plan_of(m: &Move, a: Vec2, b: Vec2) -> Option<Seg2> {
    match &m.kind {
        MoveKind::Linear => Some(Seg2::Line { a, b }),
        MoveKind::Arc { center, normal, ccw } => {
            let c = Vec2::new(center[0], center[1]);
            let (from, to) = (a - c, b - c);
            let turn = from.cross(to).atan2(from.dot(to));
            let round = std::f64::consts::TAU;
            // Seen from above; a whole turn ends where it starts.
            let left = *ccw == (normal[2] > 0.0);
            let turn = if left { turn } else { -turn };
            let turn = if turn <= 1e-9 { turn + round } else { turn };
            Some(Seg2::Arc { center: c, radius: from.length(), start: from.y.atan2(from.x), sweep: if left { turn } else { -turn } })
        }
        _ => None,
    }
}
