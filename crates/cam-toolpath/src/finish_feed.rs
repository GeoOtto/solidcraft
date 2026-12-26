//! A finishing toolpath's rapids kept out of the stock left before it.
//!
//! Finishing passes (Parallel, Steep and shallow) are planned against the part alone: each comes
//! down at a rapid to a little over its first point, which can be deep inside stock no roughing
//! has taken yet (Sid, 2026-12-10: 195 rapids into the stock on a plate, up to 16 mm deep, the
//! finishing running before the 3D Adaptive). A rapid into stock is a crash on the machine, so
//! [`feed_into_stock`] changes rapids only, against the conservative in-process stock before the
//! operation (Verify Vera: the only stock to decide from), read under each part of the tool, its
//! shank and holder too, at that part's own height:
//!
//! - **Down:** a rapid stops with the tool `clearance` over the stock and the rest is fed. Where the start of a
//!   pass touches a wall's leftover, the tool comes down instead in a column clear of the stock,
//!   on the pass's own path a little way on, or just off the start by `offset` (Verify Vera's
//!   offset column), and feeds across onto the start; with no such column it feeds from over the
//!   stock.
//! - **Sideways or slanted:** fed whole where the tool comes within [`SIDEWAYS_CLEAR`] of the
//!   stock anywhere along it. That is the tool cutting stock no roughing took, and it is said.
//! - **Up:** a retract never rapids up through stock over the tool's path: it is fed up out of it.
//!   With the stock left read, stock is read inside the tool and over its tip by `offset` (the wall
//!   or floor it just finished is not stock), and said; with [`RawTop`] it is fed up to the raw
//!   top plus `clearance`, with [`Unknown`] all the way up.
//!
//! Stock a plunge, sideways or up move goes through (read as for a retract) is said in
//! [`Fed::through`], with the stock left read only.
//!
//! Where the tool came across low ([`hop`]), the way on to a column is fed too, and only taken where
//! it keeps off the part.
//!
//! Nothing moves anywhere else: the same points, only some of the way at the feed, plus the
//! column's two rapids and its feed back onto the start.

use cad_geom::det::DetMath;
use solidcraft_cam_model::{Move, MoveKind, MoveRole};
use solidcraft_cam_surface::hop;

use crate::{Stop, ToolpathError};

/// How the stock left before the operation is read.
pub trait StockTops {
    /// `Some(top)` of the material within `r` of `(x, y)` (`Some(None)`: none there), `None` when
    /// it can't be told.
    fn top_near(&self, x: f64, y: f64, r: f64) -> Option<Option<f64>>;

    /// The top of all of it, where that is known: nothing [`StockTops::top_near`] says is higher.
    fn highest(&self) -> Option<f64> {
        None
    }

    /// Whether this is the stock left itself, not a stand-in for it ([`RawTop`], [`Unknown`]):
    /// only then are retracts read and stock cut through said.
    fn read(&self) -> bool {
        true
    }
}

/// The setup's raw stock top, everywhere (the stock left could not be read).
pub struct RawTop(pub f64);

impl StockTops for RawTop {
    fn top_near(&self, _x: f64, _y: f64, _r: f64) -> Option<Option<f64>> {
        Some(Some(self.0))
    }

    fn read(&self) -> bool {
        false
    }
}

/// Nothing could be read: every rapid down or up is fed.
pub struct Unknown;

impl StockTops for Unknown {
    fn top_near(&self, _x: f64, _y: f64, _r: f64) -> Option<Option<f64>> {
        None
    }

    fn read(&self) -> bool {
        false
    }
}

/// How far (mm) a sideways rapid's tip must stay over the stock it crosses to stay a rapid.
pub const SIDEWAYS_CLEAR: f64 = 0.25;

/// How far along a pass (in tool radii) a column clear of a wall's leftover is looked for, from
/// and to, and how far apart along a straight move.
const COLUMN_FROM: f64 = 0.25;
const COLUMN_TO: f64 = 3.0;
const COLUMN_STEP: f64 = 0.25;

/// How many directions an offset column is tried in round the start.
const OFFSET_DIRECTIONS: usize = 16;

/// The most points a sideways rapid is read at.
const MAX_RAPID_SAMPLES: usize = 2000;

/// The tool as [`feed_into_stock`] reads it.
pub struct FeedTool<'a> {
    /// How high over the tip each part of the tool starts (its shank and holder too) and its
    /// widest radius, the cutter first.
    pub parts: &'a [(f64, f64)],
    /// Whether a feed move at one height from the first point to the second keeps off the part
    /// (an offset column's feed onto a pass's start).
    pub part_clear: &'a dyn Fn([f64; 3], [f64; 3]) -> bool,
}

/// What [`feed_into_stock`] changed.
#[derive(Debug, Default, PartialEq)]
pub struct Fed {
    /// Rapids made (partly or wholly) feed moves, or come down in a column.
    pub changed: usize,
    /// Where the first rapid fed through stock starts (down, sideways, slanted or up): the
    /// finishing tool cuts stock no roughing took there.
    pub through: Option<[f64; 3]>,
    /// How far (mm) the rapids fed through stock run, all together.
    pub through_length: f64,
}

impl FeedTool<'_> {
    /// The cutter's radius.
    fn radius(&self) -> f64 {
        self.parts.first().map_or(0.0, |p| p.1)
    }
}

/// How high the tip has to stand at `(x, y)` for the whole tool to be over the stock: the highest
/// stock under each part of the tool (its radius less `inside`, never under zero, plus `extra`),
/// less how high over the tip that part starts. `Some(None)`: over none, or no higher than `low`,
/// which the caller stands over anyway. `None`: can't tell.
fn tip_over(tops: &dyn StockTops, tool: &FeedTool<'_>, x: f64, y: f64, low: f64, inside: f64, extra: f64) -> Option<Option<f64>> {
    let highest = tops.highest().unwrap_or(f64::INFINITY);
    let mut need: Option<f64> = None;
    for (k, &(lift, radius)) in tool.parts.iter().enumerate() {
        // A part no wider than one under it, or that starts over all the stock, asks for nothing.
        let hidden = tool.parts[..k].iter().any(|p| p.0 <= lift && p.1 >= radius);
        if hidden || highest - lift <= need.unwrap_or(low) {
            continue;
        }
        if let Some(top) = tops.top_near(x, y, (radius - inside).max(0.0) + extra)? {
            need = Some(need.map_or(top - lift, |n| n.max(top - lift)));
        }
    }
    Some(need)
}

/// As [`tip_over`] anywhere on the way across from `p` to `q`, `clearance` under `p`'s height
/// standing for its `low`. Samples a step apart each read a disc reaching half a step past the tool,
/// so nothing between two is missed.
fn tip_over_across(tops: &dyn StockTops, tool: &FeedTool<'_>, p: [f64; 3], q: [f64; 3], clearance: f64) -> Option<Option<f64>> {
    let r = tool.radius();
    let flat = flat_dist(p, q);
    let n = ((flat / r.max(0.1)).ceil() as usize).clamp(1, MAX_RAPID_SAMPLES);
    let extra = r.det_hypot(0.5 * flat / n as f64) - r;
    let mut highest: Option<f64> = None;
    for j in 0..=n {
        let t = j as f64 / n as f64;
        let (x, y) = (p[0] + t * (q[0] - p[0]), p[1] + t * (q[1] - p[1]));
        if let Some(need) = tip_over(tops, tool, x, y, p[2] - clearance, 0.0, extra)? {
            highest = Some(highest.map_or(need, |h| h.max(need)));
        }
    }
    Some(highest)
}

/// `moves` (a finishing toolpath) with its low hops ([`hop`]) kept `clearance` over the stock `tops`
/// all the way across, the whole tool read: one nearer than that goes over it, or up to the link
/// height `high` where that is quicker or the stock can't be told. Those that stay low cross at the
/// link feed for a cutting feed `cutting`. `clearance` is also how far over a pass's start the
/// rapid down stops. To be asked before [`feed_into_stock`].
///
/// # Errors
/// [`ToolpathError::Cancelled`] once `stop` is set.
pub fn hops_over_stock(
    moves: Vec<Move>,
    tops: &dyn StockTops,
    tool: &FeedTool<'_>,
    high: f64,
    clearance: f64,
    cutting: f64,
    stop: Stop<'_>,
) -> Result<Vec<Move>, ToolpathError> {
    let mut moves = hop::settle(moves, high, clearance, |h| {
        stop.check()?;
        let Some(need) = tip_over_across(tops, tool, [h.from[0], h.from[1], h.low], h.to, clearance) else { return Ok(None) };
        // The part is clear of the tool higher over the same line too.
        let over = need.map_or(h.low, |n| h.low.max(n + clearance));
        Ok::<_, ToolpathError>((over < high && hop::low_is_quicker(h.from, h.to, over, high, cutting)).then_some(over))
    })?;
    hop::feed_across(&mut moves, hop::link_feed(cutting));
    Ok(moves)
}

fn flat_dist(a: [f64; 3], b: [f64; 3]) -> f64 {
    (b[0] - a[0]).det_hypot(b[1] - a[1])
}

/// Whether a move at `p`'s height across to `(q, p[2])` keeps its tip `SIDEWAYS_CLEAR` over the
/// stock (read like a sideways rapid).
fn across_clear(tops: &dyn StockTops, tool: &FeedTool<'_>, p: [f64; 3], q: [f64; 2]) -> bool {
    let r = tool.radius();
    let flat = (q[0] - p[0]).det_hypot(q[1] - p[1]);
    let n = ((flat / r.max(0.1)).ceil() as usize).clamp(1, MAX_RAPID_SAMPLES);
    let half = 0.5 * flat / n as f64;
    let extra = r.det_hypot(half) - r;
    (0..=n).all(|j| {
        let t = j as f64 / n as f64;
        let (x, y) = (p[0] + t * (q[0] - p[0]), p[1] + t * (q[1] - p[1]));
        match tip_over(tops, tool, x, y, p[2] - SIDEWAYS_CLEAR, 0.0, extra) {
            Some(Some(need)) => need + SIDEWAYS_CLEAR <= p[2],
            Some(None) => true,
            None => false,
        }
    })
}

/// Whether a column at `q` down to `z` is `clearance` clear of the stock over the tool.
fn column_clear(tops: &dyn StockTops, tool: &FeedTool<'_>, q: [f64; 2], z: f64, clearance: f64) -> bool {
    match tip_over(tops, tool, q[0], q[1], z - clearance, 0.0, 0.0) {
        Some(Some(need)) => need + clearance <= z,
        Some(None) => true,
        None => false,
    }
}

/// `moves` (a finishing toolpath) with its rapids kept out of the stock `tops` (module docs).
/// `clearance`: how far over the stock a rapid down stops; `offset`: how far off a pass's
/// start an offset column may stand, and how far inside the tool a retract reads the stock (the
/// conservative copy's wall skin, the roughing's leftover and the stock to leave).
///
/// # Errors
/// [`ToolpathError::Cancelled`] once `stop` is set; `moves` is then empty.
#[allow(clippy::too_many_arguments)]
pub fn feed_into_stock(
    moves: &mut Vec<Move>,
    tops: &dyn StockTops,
    tool: &FeedTool<'_>,
    clearance: f64,
    offset: f64,
    plunge_feed: f64,
    stop: Stop<'_>,
) -> Result<Fed, ToolpathError> {
    let src = std::mem::take(moves);
    let mut out = Vec::with_capacity(src.len());
    let mut fed = Fed::default();
    let mut at: Option<[f64; 3]> = None;
    // The feed a low hop came across at, while the tool is still at its end.
    let mut low: Option<f64> = None;
    let r = tool.radius();
    for (i, m) in src.iter().cloned().enumerate() {
        stop.check()?;
        if matches!(m.kind, MoveKind::Section { .. }) {
            out.push(m);
            continue;
        }
        let from = at;
        at = Some(m.to);
        let came_low = low.take();
        if !matches!(m.kind, MoveKind::Rapid) {
            low = (m.role == MoveRole::Link).then_some(m.feed);
            out.push(m);
            continue;
        }
        let to = m.to;
        // The first move comes from wherever the tool is: taken as straight down from above.
        let p = from.unwrap_or([to[0], to[1], f64::INFINITY]);
        let flat = flat_dist(p, to);
        if flat <= 1e-9 && to[2] >= p[2] {
            // Straight up: through stock over the tool's path, fed up out of it. The stock left
            // is read inside the tool by `offset`, and more than `offset` over the tip (what the
            // pass itself just cut is not); a stand-in, over the whole tool (a pass may have fed
            // through stock nobody read, and ends buried in it).
            let (inside, over) = if tops.read() { (offset, offset.max(0.0)) } else { (0.0, 0.0) };
            let need = match tip_over(tops, tool, p[0], p[1], p[2] + over, inside, 0.0) {
                Some(Some(need)) if need > p[2] + over => Some(need),
                Some(_) => None,
                None => Some(f64::INFINITY),
            };
            match need {
                Some(need) => {
                    fed.changed += 1;
                    let out_at = (need + clearance).min(to[2]);
                    out.push(Move { kind: MoveKind::Linear, to: [to[0], to[1], out_at], feed: plunge_feed, role: MoveRole::Retract, ..m.clone() });
                    if tops.read() {
                        fed.through.get_or_insert(p);
                        fed.through_length += out_at - p[2];
                    }
                    if out_at < to[2] {
                        out.push(m);
                    }
                }
                None => out.push(m),
            }
            continue;
        }
        if flat <= 1e-9 {
            // Down: rapid to `clearance` over the stock over the whole tool, then the feed.
            let floor = match tip_over(tops, tool, to[0], to[1], to[2] - clearance, 0.0, 0.0) {
                Some(Some(need)) => need + clearance,
                Some(None) => f64::NEG_INFINITY,
                None => f64::INFINITY,
            };
            if to[2] >= floor {
                out.push(m);
                continue;
            }
            fed.changed += 1;
            // A column clear of the stock to come down in: on the pass's own path a little way
            // on (the pass goes there lower down, so the feed back at this height can't meet
            // the part), else just off the start where the feed across keeps off the part.
            if from.is_some() && p[2] > to[2] {
                let ahead = src.get(i + 1..).unwrap_or(&[]);
                // After a low hop only where the pass runs straight to it: a straight way there
                // cuts the corner a bend goes round, low enough to meet a fixture inside it.
                let column = path_column(tops, tool, p, to, ahead, clearance)
                    .filter(|(q, back)| came_low.is_none() || runs_straight(*q, back))
                    .or_else(|| offset_column(tops, tool, p, to, offset, clearance).map(|q| (q, vec![(MoveKind::Linear, to)])));
                let aside = |q: &[f64; 2]| [q[0], q[1], p[2]];
                if let Some((q, back)) = column.filter(|(q, _)| came_low.is_none() || (tool.part_clear)(p, aside(q))) {
                    out.push(match came_low {
                        Some(feed) => Move::linear(aside(&q), feed, MoveRole::Link),
                        None => Move { to: aside(&q), ..m.clone() },
                    });
                    out.push(Move { to: [q[0], q[1], to[2]], ..m.clone() });
                    out.extend(back.into_iter().map(|(kind, end)| Move { kind, to: end, feed: plunge_feed, role: MoveRole::LeadIn, ..m.clone() }));
                    continue;
                }
            }
            if floor < p[2] {
                out.push(Move { to: [to[0], to[1], floor], ..m.clone() });
            }
            // Fed down into stock over the tool's end (read as a retract reads it): said.
            let sunk = to[2] + offset.max(0.0);
            if tops.read() && tip_over(tops, tool, to[0], to[1], sunk, offset, 0.0).is_none_or(|n| n.is_some_and(|need| need > sunk)) {
                let start = floor.min(p[2]);
                if start.is_finite() {
                    fed.through.get_or_insert([to[0], to[1], start]);
                    fed.through_length += start - to[2];
                }
            }
            out.push(Move { kind: MoveKind::Linear, feed: plunge_feed, role: MoveRole::Plunge, ..m });
            continue;
        }
        // Sideways or slanted: fed whole where the tip comes near the stock anywhere along it.
        // Samples a step apart each read a disc reaching half a step past the tool both ways,
        // and the tip's lowest over that half step.
        let n = ((flat / r.max(0.1)).ceil() as usize).clamp(1, MAX_RAPID_SAMPLES);
        let half = 0.5 * flat / n as f64;
        let extra = r.det_hypot(half) - r;
        let sink = 0.5 * (to[2] - p[2]).abs() / n as f64;
        let low = (0..=n).any(|k| {
            let t = k as f64 / n as f64;
            let q = [p[0] + t * (to[0] - p[0]), p[1] + t * (to[1] - p[1]), p[2] + t * (to[2] - p[2])];
            if !q[2].is_finite() {
                return false;
            }
            match tip_over(tops, tool, q[0], q[1], q[2] - sink - SIDEWAYS_CLEAR, 0.0, extra) {
                Some(Some(need)) => q[2] - sink < need + SIDEWAYS_CLEAR,
                Some(None) => false,
                None => true,
            }
        });
        if low {
            fed.changed += 1;
            if tops.read() {
                fed.through.get_or_insert(p);
            }
            if tops.read() && p[2].is_finite() {
                fed.through_length += flat.det_hypot(to[2] - p[2]);
            }
            out.push(Move { kind: MoveKind::Linear, feed: plunge_feed, ..m });
        } else {
            out.push(m);
        }
    }
    *moves = out;
    Ok(fed)
}

/// Whether the way `back` from `q` ([`path_column`]) is one straight line, to a thousandth of a mm.
fn runs_straight(q: [f64; 2], back: &[(MoveKind, [f64; 3])]) -> bool {
    let Some((_, to)) = back.last() else { return true };
    let (ux, uy) = (to[0] - q[0], to[1] - q[1]);
    let long = ux.det_hypot(uy);
    let on = |p: &[f64; 3]| {
        let (x, y) = (p[0] - q[0], p[1] - q[1]);
        let along = (x * ux + y * uy) / long;
        (x * uy - y * ux).abs() <= 1e-3 * long && (-1e-3..=long + 1e-3).contains(&along)
    };
    long > 1e-9 && back.iter().all(|(kind, end)| *kind == MoveKind::Linear && on(end))
}

/// A point on the pass after `to` (`ahead`), between [`COLUMN_FROM`] and [`COLUMN_TO`] tool radii
/// along it, where a column down to `to`'s height is clear and a rapid across from `p` at its
/// height is clear; with the moves (kind, end) that feed from it back along the pass to `to`, at
/// `to`'s height. Only moves at or under `to`'s height count, straight or arcs about the tool
/// axis, up to the first other move.
fn path_column(
    tops: &dyn StockTops,
    tool: &FeedTool<'_>,
    p: [f64; 3],
    to: [f64; 3],
    ahead: &[Move],
    clearance: f64,
) -> Option<([f64; 2], Vec<(MoveKind, [f64; 3])>)> {
    let r = tool.radius();
    let z = to[2];
    let mut prev = [to[0], to[1]];
    let mut along = 0.0;
    let mut back: Vec<(MoveKind, [f64; 3])> = Vec::new();
    for m in ahead {
        if matches!(m.kind, MoveKind::Section { .. }) {
            continue;
        }
        if m.to[2] > z + 1e-9 {
            return None;
        }
        let end = [m.to[0], m.to[1]];
        let step = match &m.kind {
            MoveKind::Linear => (end[0] - prev[0]).det_hypot(end[1] - prev[1]),
            MoveKind::Arc { center, normal, ccw } if normal[0].abs() < 1e-9 && normal[1].abs() < 1e-9 => {
                let a0 = (prev[1] - center[1]).det_atan2(prev[0] - center[0]);
                let a1 = (end[1] - center[1]).det_atan2(end[0] - center[0]);
                let turns_ccw = *ccw == (normal[2] > 0.0);
                let mut sweep = if turns_ccw { a1 - a0 } else { a0 - a1 }.rem_euclid(std::f64::consts::TAU);
                if sweep < 1e-12 {
                    sweep = std::f64::consts::TAU;
                }
                (prev[0] - center[0]).det_hypot(prev[1] - center[1]) * sweep
            }
            _ => return None,
        };
        if step <= 1e-9 {
            prev = end;
            continue;
        }
        let kind = match &m.kind {
            MoveKind::Arc { center, normal, ccw } => MoveKind::Arc { center: [center[0], center[1], z], normal: *normal, ccw: !ccw },
            _ => MoveKind::Linear,
        };
        back.push((kind, [prev[0], prev[1], z]));
        let first = (along / (COLUMN_STEP * r)).floor() as usize + 1;
        let tries: Vec<[f64; 2]> = if matches!(m.kind, MoveKind::Linear) {
            (first..)
                .map(|k| k as f64 * COLUMN_STEP * r)
                .take_while(|d| *d <= (along + step).min(COLUMN_TO * r))
                .filter(|d| *d >= COLUMN_FROM * r)
                .map(|d| {
                    let t = (d - along) / step;
                    [prev[0] + t * (end[0] - prev[0]), prev[1] + t * (end[1] - prev[1])]
                })
                .collect()
        } else if along + step >= COLUMN_FROM * r && along + step <= COLUMN_TO * r {
            vec![end]
        } else {
            Vec::new()
        };
        for q in tries {
            if column_clear(tops, tool, q, z, clearance) && across_clear(tops, tool, p, q) {
                // The feed back starts where the column is: the piece of this move from `q` to
                // its start first, then the moves before it, last to first.
                back.reverse();
                return Some((q, back));
            }
        }
        along += step;
        prev = end;
        if along >= COLUMN_TO * r {
            return None;
        }
    }
    None
}

/// A point `offset` off `to` (tried in [`OFFSET_DIRECTIONS`] directions) where a column down to
/// `to`'s height is clear, a rapid across from `p` at its height is clear, and the feed across
/// onto `to` keeps off the part.
fn offset_column(tops: &dyn StockTops, tool: &FeedTool<'_>, p: [f64; 3], to: [f64; 3], offset: f64, clearance: f64) -> Option<[f64; 2]> {
    if !(offset > 0.0 && offset.is_finite()) {
        return None;
    }
    (0..OFFSET_DIRECTIONS).find_map(|k| {
        let (s, c) = (std::f64::consts::TAU * k as f64 / OFFSET_DIRECTIONS as f64).det_sin_cos();
        let q = [to[0] + offset * c, to[1] + offset * s];
        (column_clear(tops, tool, q, to[2], clearance) && across_clear(tops, tool, p, q) && (tool.part_clear)([q[0], q[1], to[2]], to)).then_some(q)
    })
}

/// Every rapid straight down in `moves` (the first move counts as one, from far above) stops
/// `clearance` above the stock within `radius` of it, and the rest of the way is fed at
/// `plunge_feed`; one that ends above that is left as it is, and so is every other move. For a
/// thread mill or a bore, which comes down in a hole that may not be open yet, or beside a boss.
/// The stock is read `inside` (mm) in from the tool's edge: what a wall already cut may show past
/// where it is, so a tool coming down beside one is not slowed. Where the stock can't be told, the
/// whole way down is fed. Answers how many rapids it changed.
pub fn feed_down(moves: &mut Vec<Move>, tops: &dyn StockTops, radius: f64, inside: f64, clearance: f64, plunge_feed: f64) -> usize {
    let reach = (radius - inside).max(0.0);
    let mut out = Vec::with_capacity(moves.len());
    let mut changed = 0;
    let mut at: Option<[f64; 3]> = None;
    for m in std::mem::take(moves) {
        let to = m.to;
        let first = at.is_none();
        let p = at.replace(to).unwrap_or([to[0], to[1], f64::INFINITY]);
        let down = matches!(m.kind, MoveKind::Rapid) && flat_dist(p, to) <= 1e-9 && to[2] < p[2];
        let floor = match tops.top_near(to[0], to[1], reach) {
            _ if !down => f64::NEG_INFINITY,
            Some(Some(top)) if to[2] < top => top + clearance,
            Some(_) => f64::NEG_INFINITY,
            // The first move is where the tool is brought to, over everything.
            None if first => f64::NEG_INFINITY,
            None => p[2],
        };
        if to[2] >= floor {
            out.push(m);
            continue;
        }
        changed += 1;
        if floor < p[2] {
            out.push(Move { to: [to[0], to[1], floor], ..m.clone() });
        }
        out.push(Move { kind: MoveKind::Linear, role: MoveRole::Plunge, feed: plunge_feed, ..m });
    }
    *moves = out;
    changed
}

/// Where `moves` come straight down, rapid or fed, from above the stock within `radius` into it:
/// the point at the stock's top and how deep under it they go (mm), once for each move that ends
/// lower. A descent that starts under the stock's top is inside what is already cut. Read over
/// the tool's whole disc (`radius` its own), the ring a pilot leaves counts, and so does an open
/// hole's own wall where the stock shows it close beside the tool.
pub fn comes_down_through(moves: &[Move], tops: &dyn StockTops, radius: f64) -> Vec<([f64; 3], f64)> {
    let mut through = Vec::new();
    let mut at: Option<[f64; 3]> = None;
    // Where the descent it is on began.
    let mut from = f64::INFINITY;
    for m in moves {
        let to = m.to;
        let straight = matches!(m.kind, MoveKind::Rapid | MoveKind::Linear);
        if !(straight && at.replace(to).is_none_or(|p| (to[0] - p[0]).det_hypot(to[1] - p[1]) <= 1e-9 && to[2] < p[2])) {
            at = Some(to);
            from = to[2];
        } else if let Some(Some(top)) = tops.top_near(to[0], to[1], radius)
            && to[2] < top
            && from >= top
        {
            through.push(([to[0], to[1], top], top - to[2]));
        }
    }
    through
}
