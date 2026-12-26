//! How far down a descent may rapid over floor the same operation has already cut, so only the
//! last [`ENTRY_GAP`] is fed (SurfCAM row 18, 2026-12-23: 116 in fed down at 5 in/min through air,
//! 23 of 231 minutes).
//!
//! Three things count as knowing the way is clear, the first two read from the moves before the
//! descent:
//! - the tool itself has ended a feed move at this very point: whatever it holds (flutes, shank,
//!   holder) was there, so straight above it is open. Never down a finished wall: there it counts
//!   only for the start of a lead, where stock is left on, or where the operation cuts more off
//!   all round, or it is past the stock's edge (Verify Vera, 2026-12-23);
//! - every point under the tool, and [`ENTRY_ROOM`] round it, was passed over by earlier cuts, and
//!   nothing wider than the flutes comes down below the stock's top;
//! - the whole tool is outside the stock and the part, and clear of the fixtures
//!   ([`open_beside`](crate::open_air::open_beside)).
//!
//! A pass that goes deeper than the flutes under the cut over it (or the stock's top) leaves
//! metal above them, so it opens nothing.
//!
//! Anywhere else the descent feeds from the feed height, as before.

use cad_values::{Seg2, Vec2};
use solidcraft_cam_model::{Move, MoveKind, MoveRole, Tool, ToolKind};
use solidcraft_math::prelude::*;

use crate::Stop;
use crate::error::ToolpathError;
use crate::face::Rect;
use crate::fixtures::Column;
use crate::geom2::TOL;
use crate::uncut::from_above;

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
    /// The top of the stock (of the cut, where the stock's isn't known).
    top: f64,
    /// How deep the flutes cut in one pass.
    flutes: f64,
    /// Whether the operation leaves stock on its walls, so no start touches a finished one.
    stock_left: bool,
    /// The stock's outline, where it is known: past it there is no wall to touch.
    stock: Option<Rect>,
}

impl ClearEntry {
    /// For `tool` in stock whose top is at `stock_top` (`None` = not known) cutting from `top`,
    /// `leave` left on its walls; `stock` is its outline, where known. `None` for a cutter
    /// wider than what is above it (a slot, dovetail, lollipop or thread mill): where it cut, the
    /// way straight up need not be open.
    pub fn of(tool: &Tool, stock_top: Option<f64>, top: f64, leave: f64, stock: Option<Rect>) -> Option<ClearEntry> {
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
        let top = stock_top.map_or(top, |t| t.max(top));
        let clear = ClearEntry { radius, full_at, lowest, top, flutes: tool.flute_length, stock_left: leave >= ENTRY_ROOM, stock };
        (radius.is_finite() && radius > 0.0 && tool.flute_length.is_finite()).then_some(clear)
    }

    /// The Z the descent of `whole` (all the operation's moves) at `next` may rapid to, given the
    /// moves `before` it. `None` when nothing says the way down is clear.
    fn down_to(&self, before: &Placed<'_>, whole: &Placed<'_>, next: usize) -> Option<f64> {
        let at = |m: &Move| Vec2::new(m.to[0], m.to[1]);
        let p = whole.moves.get(next).map(at)?;
        let been = before.near(p, TOL).into_iter().filter_map(|i| before.moves.get(i)).filter(|m| fed(m) && at(m).dist(p) <= TOL);
        let been = been.fold(self.top, |low, m| self.opened(low, m.to[2]));
        let floor = self.floor_under(before, p, true).unwrap_or(f64::INFINITY);
        // Off a finished wall: a lead's start is as far off it as the lead is wide.
        let leads = || whole.moves.get(next + 1).is_some_and(|m| m.role == MoveRole::LeadIn && at(m).dist(p) > 2.0 * ENTRY_ROOM);
        let off_the_wall = || self.stock_left || leads() || self.floor_under(whole, p, false).is_some();
        let floor = if been < floor && been < self.top && off_the_wall() { been } else { floor };
        floor.is_finite().then_some(floor + ENTRY_GAP)
    }

    /// The height a place open down to `low` is open to after a pass at `z`: no lower when that
    /// pass takes more than the flutes are long.
    fn opened(&self, low: f64, z: f64) -> f64 {
        if z < low && low - z <= self.flutes + TOL { z } else { low }
    }

    /// The height everything under the tool at `p` is cut down to, or `None`. The points read
    /// stand for the whole disc: each is taken as cut only when the pass reaches past it by as far
    /// as the next point can be. Without `opening`, only whether all of it in the stock is cut
    /// at some time.
    fn floor_under(&self, feeds: &Placed<'_>, p: Vec2, opening: bool) -> Option<f64> {
        let full_at = self.full_at?;
        let (step, share, disc) = self.read();
        let n = (disc / step).ceil() as i32;
        let in_stock =
            |q: Vec2| self.stock.is_none_or(|([x0, y0], [x1, y1])| q.x > x0 - share && q.x < x1 + share && q.y > y0 - share && q.y < y1 + share);
        let mut points: Vec<(Vec2, f64)> = (-n..=n)
            .flat_map(|i| (-n..=n).map(move |j| Vec2::new(f64::from(i) * step, f64::from(j) * step)))
            .filter(|d| d.length() <= disc)
            .map(|d| (p + d, if opening { self.top } else { f64::INFINITY }))
            .filter(|(q, _)| opening || in_stock(*q))
            .collect();
        let reach = self.radius - share;
        if points.is_empty() {
            return Some(self.top);
        }
        let near = disc + self.radius;
        let cuts = feeds.near(p, near);
        let cut_at = |i: usize| Self::cut_near(feeds.moves.get(i.checked_sub(1)?)?, feeds.moves.get(i)?, p, near);
        // Where no pass can be deeper than the flutes are long, the order they were cut in says
        // nothing: read from the latest, the deepest so far, and each point only until it is
        // found cut. That is never lower than it was cut.
        if !opening || self.top - feeds.deepest <= self.flutes + TOL {
            let mut floor = f64::NEG_INFINITY;
            for &i in cuts.iter().rev() {
                let Some((cut, a, b, top)) = cut_at(i).filter(|c| !opening || c.3 < self.top) else { continue };
                let left = points.len();
                points.retain(|(q, _)| !passes_over(&cut, a, b, *q, reach));
                if points.len() < left {
                    floor = floor.max(top);
                }
                if points.is_empty() {
                    return (!opening || floor + full_at >= self.lowest).then_some(floor + full_at);
                }
            }
            return None;
        }
        for i in cuts {
            let Some((cut, a, b, top)) = cut_at(i) else { continue };
            for (q, low) in &mut points {
                if top < *low && passes_over(&cut, a, b, *q, reach) {
                    *low = self.opened(*low, top);
                }
            }
        }
        let floor = points.iter().map(|(_, low)| *low).fold(f64::NEG_INFINITY, f64::max);
        (floor < self.top && floor + full_at >= self.lowest).then_some(floor + full_at)
    }

    /// How far apart the points read under the tool are, how far any place is from one of them, and
    /// the radius of the disc they fill.
    fn read(&self) -> (f64, f64, f64) {
        let step = self.radius / ACROSS;
        let share = step * std::f64::consts::FRAC_1_SQRT_2;
        (step, share, self.radius + ENTRY_ROOM + share)
    }

    /// The feed `m` from the end of `from` as seen from above, its ends and its highest point,
    /// unless it stays more than `near` from `p`.
    fn cut_near(from: &Move, m: &Move, p: Vec2, near: f64) -> Option<(Seg2, Vec2, Vec2, f64)> {
        let (a, b) = (Vec2::new(from.to[0], from.to[1]), Vec2::new(m.to[0], m.to[1]));
        // Most are away from the tool altogether: an arc lies on its own circle.
        let away = match &m.kind {
            MoveKind::Arc { center, .. } => {
                let c = Vec2::new(center[0], center[1]);
                (c.dist(p) - c.dist(a)).abs() > near
            }
            _ => p.x < a.x.min(b.x) - near || p.x > a.x.max(b.x) + near || p.y < a.y.min(b.y) - near || p.y > a.y.max(b.y) + near,
        };
        if away {
            return None;
        }
        Some((from_above(from.to, m)?, a, b, from.to[2].max(m.to[2])))
    }
}

/// Whether `m` is a feed.
fn fed(m: &Move) -> bool {
    matches!(m.kind, MoveKind::Linear | MoveKind::Arc { .. })
}

/// Moves with boxes round runs of them as seen from above, and boxes round runs of those, so the
/// feeds by a point are found without reading them all (a 20 in pocket among clamps has tens of
/// thousands of ways down over hundreds of thousands of moves).
struct Placed<'a> {
    moves: std::borrow::Cow<'a, [Move]>,
    /// Round each [`RUN`] feeds, then round each `RUN` of those boxes.
    boxes: Vec<Extent>,
    outer: Vec<Extent>,
    /// The lowest point of `moves`.
    deepest: f64,
}

/// How many are boxed together.
const RUN: usize = 64;

/// The least and most X and Y of something seen from above.
#[derive(Clone, Copy)]
struct Extent([f64; 2], [f64; 2]);

impl Extent {
    const NOTHING: Extent = Extent([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);

    fn with(self, o: Extent) -> Extent {
        Extent([self.0[0].min(o.0[0]), self.0[1].min(o.0[1])], [self.1[0].max(o.1[0]), self.1[1].max(o.1[1])])
    }

    /// Round the feed `m` from `from`.
    fn of(from: [f64; 3], m: &Move) -> Extent {
        if !fed(m) {
            return Extent::NOTHING;
        }
        let [a, b] = [from, m.to].map(|p| Extent([p[0], p[1]], [p[0], p[1]]));
        let round = a.with(b);
        let Some((cut, radius, sweep)) =
            from_above(from, m).and_then(|c| if let Seg2::Arc { radius, sweep, .. } = c { Some((c, radius, sweep)) } else { None })
        else {
            return round;
        };
        // Each quarter of an arc stands off its own ends by r (1 - cos(sweep / 8)), at most this.
        let half = sweep / 8.0;
        let off = radius * half * half / 2.0;
        let quarters = [0.25, 0.5, 0.75].map(|t| cut.point_at(t));
        let all = quarters.into_iter().fold(round, |e, p| e.with(Extent([p.x, p.y], [p.x, p.y])));
        Extent([all.0[0] - off, all.0[1] - off], [all.1[0] + off, all.1[1] + off])
    }

    fn within(&self, p: Vec2, near: f64) -> bool {
        p.x >= self.0[0] - near && p.x <= self.1[0] + near && p.y >= self.0[1] - near && p.y <= self.1[1] + near
    }
}

impl<'a> Placed<'a> {
    fn new(moves: std::borrow::Cow<'a, [Move]>) -> Placed<'a> {
        let mut feeds = Placed { moves, boxes: Vec::new(), outer: Vec::new(), deepest: f64::INFINITY };
        for i in 0..feeds.moves.len() {
            feeds.box_in(i);
        }
        feeds
    }

    fn push(&mut self, m: Move) {
        self.moves.to_mut().push(m);
        self.box_in(self.moves.len() - 1);
    }

    fn box_in(&mut self, i: usize) {
        let Some(m) = self.moves.get(i) else { return };
        self.deepest = self.deepest.min(m.to[2]);
        let from = i.checked_sub(1).and_then(|b| self.moves.get(b)).map_or(m.to, |b| b.to);
        let feed = Extent::of(from, m);
        for (boxes, k) in [(&mut self.boxes, i / RUN), (&mut self.outer, i / RUN / RUN)] {
            if k >= boxes.len() {
                boxes.resize(k + 1, Extent::NOTHING);
            }
            if let Some(e) = boxes.get_mut(k) {
                *e = e.with(feed);
            }
        }
    }

    /// Every move in a box within `near` of `p`, by its place in the list, in order: all the feeds
    /// that come so near, and others.
    fn near(&self, p: Vec2, near: f64) -> Vec<usize> {
        let held = |boxes: &[Extent], k: usize| boxes.get(k).is_some_and(|e| e.within(p, near));
        (0..self.outer.len())
            .filter(|&k| held(&self.outer, k))
            .flat_map(|k| k * RUN..(k + 1) * RUN)
            .filter(|&k| held(&self.boxes, k))
            .flat_map(|k| k * RUN..(k + 1) * RUN)
            .take_while(|&i| i < self.moves.len())
            .collect()
    }
}

/// `moves` (one operation's, in its frame) with every straight-down feed that follows a rapid
/// going on at rapid as far as the way is known to be open, and feeding from there. `beside`: whether
/// the tool may come down at rapid over a place to just over a height, outside all the metal; there
/// a way down fed in several moves becomes one rapid and the last feed.
pub fn rapids_down(
    moves: &[Move],
    entry: &ClearEntry,
    beside: &dyn Fn(Vec2, f64) -> Result<bool, ToolpathError>,
    stop: Stop,
) -> Result<Vec<Move>, ToolpathError> {
    let whole = Placed::new(moves.into());
    let mut out = Placed::new(Vec::with_capacity(moves.len()).into());
    let straight = |a: &Move, b: &Move| Vec2::new(a.to[0], a.to[1]).dist(Vec2::new(b.to[0], b.to[1])) <= TOL;
    let mut skipped = 0;
    for (i, m) in moves.iter().enumerate() {
        if i < skipped {
            continue;
        }
        if m.kind == MoveKind::Linear
            && let Some(over) = out.moves.last().filter(|o| o.kind == MoveKind::Rapid && straight(o, m) && o.to[2] - m.to[2] > ENTRY_GAP)
        {
            stop.check()?;
            // A way down fed in more than one move is open all the way or as far as its first.
            let further = |w: &&[Move]| matches!(w, [a, b] if b.kind == MoveKind::Linear && straight(a, b) && b.to[2] < a.to[2]);
            let on_down = moves.get(i..).unwrap_or_default().windows(2).take_while(further).count();
            let (end, m) = match moves.get(i + on_down) {
                Some(last) if on_down > 0 && beside(Vec2::new(m.to[0], m.to[1]), last.to[2])? => (i + on_down, last),
                _ => (i, m),
            };
            let just_over = m.to[2] + ENTRY_GAP;
            let clear = match entry.down_to(&out, &whole, i).map(|z| z.max(just_over)) {
                Some(z) if z <= just_over => Some(z),
                _ if end > i || beside(Vec2::new(m.to[0], m.to[1]), m.to[2])? => Some(just_over),
                known => known,
            };
            if let Some(clear) = clear
                && clear < over.to[2] - TOL
            {
                let down = Move { to: [over.to[0], over.to[1], clear], ..over.clone() };
                // One rapid down, not a stop at the feed height on the way.
                let before = out.moves.len().checked_sub(2).and_then(|i| out.moves.get(i));
                if before.is_some_and(|b| b.kind == MoveKind::Rapid && straight(b, &down) && b.to[2] > down.to[2]) {
                    out.moves.to_mut().pop();
                }
                out.push(down);
            }
            skipped = end + 1;
            out.push(m.clone());
            continue;
        }
        out.push(m.clone());
    }
    Ok(out.moves.into_owned())
}

/// Whether the cut `cut` from `a` to `b` passes within `reach` of `q`.
fn passes_over(cut: &Seg2, a: Vec2, b: Vec2, q: Vec2, reach: f64) -> bool {
    match cut {
        // An arc is never nearer than its own circle: most are read off that alone.
        Seg2::Arc { center, radius, .. } => (center.dist(q) - radius).abs() <= reach && cut.distance_to(q) <= reach,
        _ if a.dist(b) > TOL => cut.distance_to(q) <= reach,
        _ => q.dist(b) <= reach,
    }
}
