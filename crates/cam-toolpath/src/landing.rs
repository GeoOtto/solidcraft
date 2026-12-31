//! Coming down at the link feed onto floor this same toolpath has cut, proved from its moves.
//!
//! The levels of a 3D Adaptive are worked out side by side, so none knows what the one above it
//! really cut: a place left out (no room to enter, a fixture) still stands. Each comes down to the
//! level above at the plunge feed; here, with every move in its order, the way down goes fast
//! where the moves before it cut the whole column.

use solidcraft_cam_model::{Move, MoveKind, MoveRole};
use solidcraft_math::prelude::*;

use crate::build::LANDING;
use crate::error::ToolpathError;
use crate::{Region2, Stop, Vec2};

/// Squares across the tool the column is read in: each counts as cut only where one move's floor
/// covers all of it.
const ACROSS: f64 = 24.0;

/// Heights closer than this (mm) are one.
const LEVEL: f64 = 1e-6;

/// Longest piece (mm) of an arc read as a straight line, in tool radii.
pub(crate) const CHORD: f64 = 0.1;

/// Room (mm) kept beside stock nothing has cut yet where the tool comes down at a rapid.
const ROOM_BESIDE: f64 = 2.54;

/// Room (mm) kept beside what was cut for the parts of the tool wider than its cutter: the cutter
/// itself goes where it, or one like it, has been.
const ROOM_WIDE: f64 = 0.25;

/// The top of a foot (mm) a lower move's flutes may miss: that high up it has no width to speak of.
const SLIVER: f64 = 0.05;

/// The tool coming straight down, and what may stand in its way.
pub(crate) struct Column<'a> {
    /// The cutter's radius and its corner's: only the flat of its end leaves a floor.
    pub radius: f64,
    pub corner: f64,
    /// How far up its flutes cut, from the tip: over that, a move leaves the foot of stock a rounded corner
    /// left on a wall further up. Infinite, not known.
    pub flutes: f64,
    /// The parts wider than the cutter (shank, holder, spindle): how high over the tip each begins, and
    /// its radius.
    pub wide: Vec<(f64, f64)>,
    /// The highest the stock stands.
    pub top: f64,
    /// The stock standing from a height up before these moves, no less of it than there is; `None`, not
    /// known: all of it stands.
    pub stock: &'a dyn Fn(f64) -> Option<Vec<Region2>>,
    /// What `stock` said, by height.
    pub asked: std::cell::RefCell<std::collections::BTreeMap<u64, Option<Vec<Region2>>>>,
}

impl<'a> Column<'a> {
    pub fn new(radius: f64, corner: f64, wide: Vec<(f64, f64)>, top: f64, stock: &'a dyn Fn(f64) -> Option<Vec<Region2>>) -> Self {
        Column { radius, corner, flutes: f64::INFINITY, wide, top, stock, asked: Default::default() }
    }

    /// The column of a tool whose flutes end `flutes` over its tip.
    pub fn with_flutes(self, flutes: f64) -> Self {
        Column { flutes, ..self }
    }

    /// Whether the whole tool may rapid straight down over `at` to [`LANDING`] above it: under every
    /// part of it, down to where that part ends, all is cut by the moves `cut` or never was stock. With
    /// `swept`, the floor under the cutter is known to be cut all the way out (a link runs there): the
    /// squares at its very rim, which can't tell, are left out.
    pub fn clear(&self, cut: &[Fed], at: [f64; 3], swept: bool) -> bool {
        let flat = self.radius - self.corner.max(0.0);
        let side = 2.0 * self.radius / ACROSS;
        if !(flat > side && self.radius.is_finite()) || self.corner > LANDING {
            return false;
        }
        self.disc_clear(cut, at, at[2] + LANDING, if swept { self.radius - 1.5 * side } else { self.radius }, flat, side)
            && self.wide.iter().all(|&(lift, r)| {
                let z = at[2] + lift.max(LANDING);
                // Squares as fine as the cutter's: what tells is how near its floors come to the edge.
                let r = r + ROOM_WIDE;
                self.disc_clear(cut, at, z, r, flat, side.max(2.0 * r / 64.0))
            })
    }

    /// Whether nothing stands under or beside the whole tool with its tip at `at`, or anywhere within
    /// `beside` of it, from there up.
    fn stands_open(&self, cut: &[Fed], at: [f64; 3], beside: f64) -> bool {
        let flat = self.radius - self.corner.max(0.0);
        let side = 2.0 * self.radius / ACROSS;
        if !(self.radius.is_finite() && self.radius > 0.0) {
            return false;
        }
        // A round end leaves no floor to go by: only where there was no stock.
        let cut = if flat > side { cut } else { &[] };
        self.disc_clear(cut, at, at[2], self.radius + beside, flat, side)
            && self.wide.iter().all(|&(lift, r)| {
                let r = r + ROOM_WIDE + beside;
                self.disc_clear(cut, at, at[2] + lift.max(0.0), r, flat, side.max(2.0 * r / 64.0))
            })
    }

    /// Whether nothing stands over the height `z` under a disc of radius `r` over `at`, read in squares of
    /// `side`: cut all the way up by the moves, whose flat is `flat`, or no stock there to begin with.
    fn disc_clear(&self, cut: &[Fed], at: [f64; 3], z: f64, r: f64, flat: f64, side: f64) -> bool {
        if z >= self.top {
            return true;
        }
        let half = side * std::f64::consts::FRAC_1_SQRT_2;
        let c = [at[0], at[1]];
        // The flat of a move has nothing left over it. Out to its full radius it cuts from over its corner to
        // the end of its flutes: higher up, only the moves up there took the stock away.
        let near: Vec<&Fed> = cut.iter().filter(|(a, b, high)| *high < self.top && apart(c, *a, *b) <= r + self.radius).collect();
        let under: Vec<&Fed> = near.iter().copied().filter(|(_, _, high)| *high <= z + LEVEL).collect();
        // How high it is cut over `q` without a break, from `z` up.
        let cut_to = |q: [f64; 2]| -> f64 {
            if under.iter().any(|&&(a, b, _)| apart(q, a, b) <= flat - half) {
                return f64::INFINITY;
            }
            let mut to = z;
            while to < self.top {
                let on = near
                    .iter()
                    .filter(|&&&(a, b, high)| high <= to + LEVEL && apart(q, a, b) <= self.radius - half)
                    .map(|&&(a, b, high)| match apart(q, a, b) <= flat - half {
                        true => f64::INFINITY,
                        false if high + self.corner <= to + SLIVER => high + self.flutes,
                        false => to,
                    })
                    .fold(to, f64::max);
                if on <= to + LEVEL {
                    break;
                }
                to = on;
            }
            to
        };
        let n = (2.0 * r / side).ceil() as usize;
        // The squares not cut all the way, and how high each is.
        let mut left: Vec<(Vec2, f64)> = Vec::new();
        for k in 0..n * n {
            let middle = |i: usize| (i as f64 + 0.5) * side - 0.5 * n as f64 * side;
            let (x, y) = (middle(k % n), middle(k / n));
            let nearest = |v: f64| (v.abs() - 0.5 * side).max(0.0);
            let q = [c[0] + x, c[1] + y];
            if nearest(x).det_hypot(nearest(y)) < r {
                let to = cut_to(q);
                if to < self.top {
                    left.push((Vec2::new(q[0], q[1]), to));
                }
            }
        }
        let middle = Vec2::new(c[0], c[1]);
        // By height: the stock there is asked for once.
        left.sort_by(|a, b| a.1.total_cmp(&b.1));
        left.chunk_by(|a, b| a.1 == b.1).all(|squares| {
            let mut asked = self.asked.borrow_mut();
            let Some(stock) = asked.entry(squares[0].1.to_bits()).or_insert_with(|| (self.stock)(squares[0].1)) else { return false };
            let mut edges: Vec<solidcraft_math::Seg2> = stock.iter().flat_map(|g| g.loops()).flat_map(|l| l.segs.iter().copied()).collect();
            edges.retain(|s| s.distance_to(middle) <= r + 2.0 * half + ROOM_BESIDE);
            squares.iter().all(|&(q, _)| {
                !stock.iter().any(|g| g.outer.contains(q) && !g.holes.iter().any(|h| h.contains(q)))
                    && edges.iter().all(|s| s.distance_to(q) > half + ROOM_BESIDE)
            })
        })
    }
}

/// [`crate::ramp_start::ramps_from_stock`] for the tool of `column`: over the stock it knows of, less what
/// the moves before each ramp cut.
///
/// # Errors
/// [`ToolpathError::Cancelled`] once `stop` is set.
pub(crate) fn ramps_from_stock(moves: &mut Vec<Move>, column: &Column<'_>, plunge: f64, stop: Stop) -> Result<(), ToolpathError> {
    // What the moves up to `read` cut, gone on with from ramp to ramp.
    let held: std::cell::RefCell<(usize, Vec<Fed>)> = Default::default();
    let open = |before: &[Move], at: [f64; 3], beside: f64| {
        let mut held = held.borrow_mut();
        let (read, cut) = &mut *held;
        // The way down to a ramp is written anew, so nothing it cut is counted.
        let whole = before.iter().rposition(|m| !matches!(m.kind, MoveKind::Rapid) && m.role == MoveRole::Cut).map_or(0, |k| k + 1);
        for k in (*read).max(1)..whole {
            if let (Some(a), Some(b)) = (before.get(k - 1), before.get(k))
                && !a.kind.is_marker()
                && !b.kind.is_marker()
            {
                feed_along(&b.kind, a.to, b.to, column.radius, cut);
            }
        }
        *read = whole.max(*read);
        column.stands_open(cut, at, beside)
    };
    crate::ramp_start::ramps_from_stock(moves, column.radius, plunge, &open, stop)
}

/// Every feed straight down that ends on floor the moves before it cut goes fast to [`LANDING`] above
/// its end, the rest at `plunge`: at a rapid where `column` proves the whole tool clear, at `fast`
/// where only the cutter is. One already split that way is made a rapid by the same proof. A ball leaves no floor, so its way down is left as it is, and so is that
/// of a corner taller than the landing. It must run last: a step that takes moves out afterwards (a
/// fixture's keep-out) takes out the cuts the way down is proved from.
pub(crate) fn land_fast(moves: &mut Vec<Move>, column: &Column<'_>, plunge: f64, fast: f64, stop: Stop) -> Result<(), ToolpathError> {
    let (radius, corner) = (column.radius, column.corner);
    let flat = radius - corner.max(0.0);
    // A square's half diagonal: a square whose middle is this far inside a floor is all on it.
    let side = 2.0 * radius / ACROSS;
    let reach = flat - side * std::f64::consts::FRAC_1_SQRT_2;
    if fast <= plunge || corner > LANDING || reach <= 0.0 || !radius.is_finite() {
        return Ok(());
    }
    let mut out: Vec<Move> = Vec::with_capacity(moves.len());
    // What was fed along so far: from, to, and the higher end's height.
    let mut cut: Vec<Fed> = Vec::new();
    let mut at: Option<[f64; 3]> = None;
    for m in std::mem::take(moves) {
        if m.kind.is_marker() {
            out.push(m);
            continue;
        }
        let to = m.to;
        let Some(p) = at.replace(to) else {
            out.push(m);
            continue;
        };
        let above = to[2] + LANDING;
        let down = matches!(m.kind, MoveKind::Linear) && p[0] == to[0] && p[1] == to[1] && p[2] > above + LEVEL && m.feed <= plunge;
        let mut m = m;
        if matches!(m.kind, MoveKind::Linear) && p[0] == to[0] && p[1] == to[1] && p[2] > to[2] + LEVEL && m.feed == fast {
            stop.check()?;
            if column.clear(&cut, [to[0], to[1], to[2] - LANDING], false) {
                (m.kind, m.feed, m.role) = (MoveKind::Rapid, 0.0, MoveRole::Auto);
            }
        } else if down {
            stop.check()?;
            if column.clear(&cut, to, false) {
                out.push(Move { kind: MoveKind::Rapid, to: [to[0], to[1], above], feed: 0.0, role: MoveRole::Auto, ..m.clone() });
            } else if covered(&cut, to, radius, side, reach) {
                out.push(Move { to: [to[0], to[1], above], feed: fast, ..m.clone() });
            }
        }
        feed_along(&m.kind, p, to, radius, &mut cut);
        out.push(m);
    }
    *moves = out;
    Ok(())
}

/// The feet of stock standing along the walls over the level at `z`, that nothing cuts any more: the
/// tool's rounded corner leaves one at every depth whose next is deeper than its flutes less that corner.
pub(crate) struct Feet<'a> {
    pub z: f64,
    /// The height of the highest one's top.
    pub top: f64,
    /// The tool's radius and its corner's: a foot is as wide as the corner.
    pub radius: f64,
    pub corner: f64,
    /// How far the levels' outlines may stand off each other, mm.
    pub slack: f64,
    /// Where the part lets the tool's center go at `z`: its edges are the walls.
    pub here: &'a [Region2],
    /// Where this level's cuts may put it.
    pub area: &'a [Region2],
    /// The stock at this level before it is cut; not known, all of it.
    pub stock: Option<&'a [Region2]>,
    pub cutting: f64,
    pub plunge: f64,
}

/// How far off a wall the tool goes before a lift, in shares of the least that clears its feet.
const OFF_WALL: [f64; 4] = [1.0, 1.5, 2.0, 3.0];

/// The `moves` of one level with every fast lift that starts by a wall with [`Feet`] on it stepped off
/// that wall first, over floor this level has cut: straight up, the flutes went through seven feet
/// .075 wide at a fast move (Bill on George's casting, 2026-12-25). With no such floor near, it goes
/// up past the feet at the cutting feed. A way down by such a wall goes at the plunge feed.
pub(crate) fn lifts_off_the_walls(moves: Vec<Move>, f: &Feet<'_>) -> Vec<Move> {
    let near = f.corner + f.slack;
    let holds = |of: &[Region2], p: Vec2| of.iter().any(|g| g.outer.contains(p) && !g.holes.iter().any(|h| h.contains(p)));
    let edges_of =
        |of: &'_ [Region2]| -> Vec<solidcraft_math::Seg2> { of.iter().flat_map(|g| g.loops()).flat_map(|l| l.segs.iter().copied()).collect() };
    let mut edges = edges_of(f.here);
    // Stock left standing beside this level's area has the same feet on it.
    edges.extend(edges_of(f.area).into_iter().filter(|e| {
        [0.1, 0.5, 0.9].into_iter().any(|t| {
            let Some(along) = (e.point_at(t + 0.05) - e.point_at(t - 0.05)).normalized() else { return false };
            let across = along.perp() * (f.radius + f.slack);
            [across, across * -1.0].into_iter().any(|by| {
                let q = e.point_at(t) + by;
                !holds(f.area, e.point_at(t) + by * 0.01) && f.stock.is_none_or(|s| holds(s, q))
            })
        })
    }));
    let off = |p: Vec2| edges.iter().map(|s| s.distance_to(p)).fold(f64::INFINITY, f64::min);
    let mut out: Vec<Move> = Vec::with_capacity(moves.len());
    let mut cut: Vec<Fed> = Vec::new();
    let mut at: Option<[f64; 3]> = None;
    // Where a lift moved off a wall would have gone up.
    let mut from: Option<[f64; 2]> = None;
    for mut m in moves {
        if m.kind.is_marker() {
            out.push(m);
            continue;
        }
        let to = m.to;
        let Some(mut p) = at.replace(to) else {
            out.push(m);
            continue;
        };
        // Down again in the same place: over it first, among the feet at the cutting feed.
        if let Some([x, y]) = from.take()
            && [to[0], to[1]] == [x, y]
        {
            p = [x, y, p[2]];
            out.push(if p[2] < f.top {
                Move { kind: MoveKind::Linear, to: p, feed: f.cutting, role: MoveRole::Link, ..m.clone() }
            } else {
                Move { kind: MoveKind::Rapid, to: p, ..m.clone() }
            });
        }
        let upright = p[0] == to[0] && p[1] == to[1];
        let here = Vec2::new(p[0], p[1]);
        let up = upright && (p[2] - f.z).abs() < LEVEL && to[2] > f.z + f.corner;
        if matches!(m.kind, MoveKind::Rapid) && up && off(here) < near {
            let by: Vec<&Fed> = cut.iter().filter(|(a, b, high)| *high <= f.z + LEVEL && apart([p[0], p[1]], *a, *b) <= 4.0 * f.radius).collect();
            // The whole end of the tool over floor cut here, or where no stock was.
            let open = |c: Vec2| {
                RIM.iter().all(|&(share, n)| {
                    (0..n).all(|k| {
                        let q = c + Vec2::from_angle(std::f64::consts::TAU * k as f64 / n as f64) * (share * f.radius);
                        by.iter().any(|(a, b, _)| apart([q.x, q.y], *a, *b) <= f.radius - f.corner + LEVEL) || f.stock.is_some_and(|s| !holds(s, q))
                    })
                })
            };
            let clear = OFF_WALL.iter().flat_map(|t| (0..WAYS_OFF).map(move |k| (*t, k))).find_map(|(t, k)| {
                let to = here + Vec2::from_angle(std::f64::consts::TAU * k as f64 / WAYS_OFF as f64) * (t * near);
                let mid = here.lerp(to, 0.5);
                (off(to) >= near && [mid, to].iter().all(|&q| holds(f.area, q) && holds(f.here, q)) && [mid, to].iter().all(|&q| open(q)))
                    .then_some(to)
            });
            let step = |to: [f64; 3], role| Move { kind: MoveKind::Linear, to, feed: f.cutting, role, ..m.clone() };
            match clear {
                Some(q) => {
                    out.push(step([q.x, q.y, p[2]], MoveRole::LeadOut));
                    m.to = [q.x, q.y, to[2]];
                    at = Some(m.to);
                    from = Some([p[0], p[1]]);
                }
                None if f.top < to[2] => out.push(step([p[0], p[1], f.top], MoveRole::Retract)),
                None => m = step(to, MoveRole::Retract),
            }
        } else if upright && matches!(m.kind, MoveKind::Linear) && to[2] < p[2] && m.feed > f.plunge && off(here) < near {
            m.feed = f.plunge;
        }
        feed_along(&m.kind, p, m.to, f.radius, &mut cut);
        out.push(m);
    }
    out
}

/// The ways off a wall tried for a lift, and the rings of points (shares of the tool's radius, how many)
/// that must lie over cut floor there.
const WAYS_OFF: usize = 24;
const RIM: [(f64, usize); 4] = [(0.0, 1), (0.5, 12), (0.8, 24), (0.97, 36)];

/// A straight stretch fed along: from, to, and the higher end's height.
pub(crate) type Fed = ([f64; 2], [f64; 2], f64);

/// Adds the feed move of `kind` from `p` to `to` to `cut`, an arc in chords.
pub(crate) fn feed_along(kind: &MoveKind, p: [f64; 3], to: [f64; 3], radius: f64, cut: &mut Vec<Fed>) {
    match kind {
        MoveKind::Linear => cut.push(([p[0], p[1]], [to[0], to[1]], p[2].max(to[2]))),
        MoveKind::Arc { center, normal, ccw } if normal[0] == 0.0 && normal[1] == 0.0 => {
            let c = [center[0], center[1]];
            let r = (p[0] - c[0]).det_hypot(p[1] - c[1]);
            let from = (p[1] - c[1]).det_atan2(p[0] - c[0]);
            let way = if *ccw == (normal[2] > 0.0) { 1.0 } else { -1.0 };
            let turn = std::f64::consts::TAU;
            let mut sweep = (way * ((to[1] - c[1]).det_atan2(to[0] - c[0]) - from)).rem_euclid(turn);
            if sweep < 1e-9 {
                sweep = turn;
            }
            let n = (sweep * r / (CHORD * radius)).ceil().clamp(1.0, 1e4) as usize;
            let on = |k: usize| {
                let a = from + way * sweep * k as f64 / n as f64;
                [c[0] + r * a.det_cos(), c[1] + r * a.det_sin()]
            };
            let high = p[2].max(to[2]);
            cut.extend((0..n).map(|k| (on(k), on(k + 1), high)));
        }
        _ => {}
    }
}

/// The rings of points looked at under the tool, as shares of its radius, and the points on each. The
/// outer one stands in from the edge: stock the tool only grazes on its way down is no hit.
const RINGS: [(f64, usize); 3] = [(0.0, 1), (0.45, 6), (0.8, 12)];

/// With this many of the points of [`RINGS`] on stock, the tool is on stock: about a tenth of its
/// end. (At 5, a quarter of it could come down on the ledge beside a bore with nothing said.)
const HITS: usize = 3;

/// The points of [`RINGS`] under the tool at `at`.
fn end_points(at: solidcraft_math::Vec2, radius: f64) -> impl Iterator<Item = solidcraft_math::Vec2> {
    RINGS.into_iter().flat_map(move |(share, n)| {
        (0..n).map(move |k| at + solidcraft_math::Vec2::from_angle(std::f64::consts::TAU * k as f64 / n as f64) * (share * radius))
    })
}

/// Whether the tool at `at` stands on stock ([`HITS`]), told which places have some.
pub(crate) fn end_on(at: solidcraft_math::Vec2, radius: f64, on_stock: &dyn Fn(solidcraft_math::Vec2) -> bool) -> bool {
    end_points(at, radius).filter(|q| on_stock(*q)).count() >= HITS
}

/// Stock no higher than this over the tip (mm) is a floor's skin, not a bite; a reader of the stock
/// that shows more than this over a cut floor says so ([`crate::Remaining::floor_skin`]).
const SKIN: f64 = 0.25;

/// Most halvings that find how high the stock stands under the tool.
const HALVINGS: usize = 8;

/// The worst way straight down in `moves` that ends in stock, as [`into_stock`] finds it, for a
/// caller that knows how high the stock stood over a point before them: `standing` (`None`: none
/// there). Under a pass the stock may already have been open there, with only a scrap standing over it that
/// the pass took: `between(low, high)` is the stock standing anywhere between two heights before the moves
/// (`None`, not known: it stands), asked only where a hit would otherwise be named. The bottom of the way
/// down, and how high stock stood over it.
///
/// # Errors
/// [`ToolpathError::Cancelled`] when `stop` is raised.
pub fn down_on_stock(
    moves: &[Move],
    radius: f64,
    skin: f64,
    standing: &dyn Fn([f64; 2]) -> Option<f64>,
    between: &dyn Fn(f64, f64) -> Option<Vec<solidcraft_math::Region2>>,
    stop: Stop,
) -> Result<Option<([f64; 3], f64)>, ToolpathError> {
    let mut worst: Option<([f64; 3], f64)> = None;
    if !(radius > 0.0 && radius.is_finite()) {
        return Ok(worst);
    }
    let skin = skin.max(SKIN);
    let mut cut: Vec<Fed> = Vec::new();
    let mut at: Option<[f64; 3]> = None;
    let mut coming = moves.iter().filter(|m| !m.kind.is_marker()).peekable();
    while let Some(m) = coming.next() {
        let to = m.to;
        let Some(p) = at.replace(to) else { continue };
        let straight = |a: [f64; 3], b: [f64; 3]| a[0] == b[0] && a[1] == b[1] && b[2] < a[2];
        if straight(p, to) && !coming.peek().is_some_and(|n| straight(to, n.to)) {
            stop.check()?;
            let near: Vec<&Fed> = cut.iter().filter(|(a, b, _)| apart([to[0], to[1]], *a, *b) <= 2.0 * radius).collect();
            let least = to[2] + worst.map_or(skin, |w| w.1.max(skin));
            // How high stock stands over each point, less what the moves so far took of it, and whether they did.
            let mut over: Vec<(f64, [f64; 2], bool)> = end_points(solidcraft_math::Vec2::new(to[0], to[1]), radius)
                .map(|q| [q.x, q.y])
                .filter(|q| !near.iter().any(|(a, b, high)| *high <= least && apart(*q, *a, *b) <= radius))
                .filter_map(|q| {
                    let stood = standing(q)?;
                    let left = near.iter().filter(|(a, b, _)| apart(q, *a, *b) <= radius).fold(stood, |least, (_, _, high)| least.min(*high));
                    Some((left, q, left < stood))
                })
                .filter(|(left, _, _)| *left > least)
                .collect();
            if over.len() >= HITS && over.iter().any(|(_, _, taken)| *taken) {
                let mut held: Vec<(f64, Option<Vec<solidcraft_math::Region2>>)> = Vec::new();
                over.retain(|(left, q, taken)| {
                    if !*taken {
                        return true;
                    }
                    let k = held.iter().position(|(high, _)| high == left).unwrap_or_else(|| {
                        held.push((*left, between((to[2] + skin).min(*left), *left)));
                        held.len() - 1
                    });
                    let q = solidcraft_math::Vec2::new(q[0], q[1]);
                    held.get(k).is_none_or(|(_, stands)| {
                        stands.as_ref().is_none_or(|g| g.iter().any(|g| g.outer.contains(q) && !g.holes.iter().any(|h| h.contains(q))))
                    })
                });
            }
            over.sort_by(|a, b| b.0.total_cmp(&a.0));
            if let Some((high, _, _)) = over.get(HITS - 1) {
                worst = Some((to, high - to[2]));
            }
        }
        feed_along(&m.kind, p, to, radius, &mut cut);
    }
    Ok(worst)
}

/// The worst place the tool comes straight down into stock ([`into_stock`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct IntoStock {
    /// The bottom of the way down.
    pub at: [f64; 3],
    /// How high stock stood there over it (mm), under as much of the tool as [`HITS`] asks for.
    pub depth: f64,
}

/// The worst way straight down in `moves` that ends in stock neither they nor an operation before
/// had cut. It is read from the moves alone, knowing nothing of why the tool came down there, so
/// it names a start let into stock by any fault. `stock(low, high)` is the stock standing anywhere from
/// `low` up to `high` before `moves` (`None`, not known: all of it stands), `top` its highest point, and
/// `skin` how far above a cut floor it may still show stock (mm). Over each point the stock is asked for
/// only up to where the moves so far left it: a scrap standing higher up, which they have cut, is no
/// stock to come down in.
pub(crate) fn into_stock(
    moves: &[Move],
    radius: f64,
    top: f64,
    skin: f64,
    stock: &dyn Fn(f64, f64) -> Option<Vec<solidcraft_math::Region2>>,
    stop: Stop,
) -> Result<Option<IntoStock>, ToolpathError> {
    let mut worst: Option<IntoStock> = None;
    if !(radius > 0.0 && radius.is_finite() && top.is_finite()) {
        return Ok(worst);
    }
    let skin = skin.max(SKIN);
    let mut cut: Vec<Fed> = Vec::new();
    // What stands from the lowest height the tool gets to holds what stands from any above it: a way
    // down clear of that (beside the block, most of them) is clear at its own, asked only once.
    let lowest = moves.iter().filter(|m| !m.kind.is_marker()).map(|m| m.to[2]).fold(top, f64::min);
    let mut all: Option<Option<Vec<solidcraft_math::Region2>>> = None;
    // The stock over the height last asked for, up to each height asked for: starts come level by level.
    let mut held: (f64, Vec<(f64, Option<Vec<solidcraft_math::Region2>>)>) = (f64::NAN, Vec::new());
    let mut at: Option<[f64; 3]> = None;
    let mut coming = moves.iter().filter(|m| !m.kind.is_marker()).peekable();
    while let Some(m) = coming.next() {
        let to = m.to;
        let Some(p) = at.replace(to) else { continue };
        let straight = |a: [f64; 3], b: [f64; 3]| a[0] == b[0] && a[1] == b[1] && b[2] < a[2];
        // A way down in several moves is looked at where it ends.
        let ends = !coming.peek().is_some_and(|n| straight(to, n.to));
        let least = to[2] + worst.map_or(skin, |w| w.depth.max(skin));
        if straight(p, to) && ends && least < top {
            stop.check()?;
            let near: Vec<&Fed> = cut.iter().filter(|(a, b, high)| *high < top && apart([to[0], to[1]], *a, *b) <= 2.0 * radius).collect();
            // The points of the tool's end, and how high the moves so far may have left stock over each.
            let over: Vec<(solidcraft_math::Vec2, f64)> = end_points(solidcraft_math::Vec2::new(to[0], to[1]), radius)
                .map(|q| {
                    let stands =
                        near.iter().filter(|(a, b, _)| apart([q.x, q.y], *a, *b) <= radius).fold(top, |least, (_, _, high)| least.min(*high));
                    (q, stands)
                })
                .collect();
            let inside = |standing: &Option<Vec<solidcraft_math::Region2>>, q| {
                standing.as_ref().is_none_or(|g| g.iter().any(|g| g.outer.contains(q) && !g.holes.iter().any(|h| h.contains(q))))
            };
            // Whether enough of the tool's end has stock over it from `z` up to where the moves left it.
            let mut on = |z: f64| {
                if held.0 != z {
                    held = (z, Vec::new());
                }
                let mut hits = 0;
                for (q, stands) in over.iter().filter(|(_, stands)| *stands > z) {
                    let k = held.1.iter().position(|(high, _)| high == stands).unwrap_or_else(|| {
                        held.1.push((*stands, stock(z, *stands)));
                        held.1.len() - 1
                    });
                    hits += usize::from(held.1.get(k).is_some_and(|(_, standing)| inside(standing, *q)));
                }
                hits >= HITS
            };
            // Only a place that may stand higher than the worst so far is worth asking the stock about.
            let may = |standing: &Option<Vec<solidcraft_math::Region2>>| {
                over.iter().filter(|(q, stands)| *stands > least && inside(standing, *q)).count() >= HITS
            };
            if may(&None) && may(all.get_or_insert_with(|| stock((lowest + skin).min(top), top))) {
                if on(to[2] + skin) {
                    // As high as the moves so far may have left it, or, where the stock was lower there
                    // to begin with, as high as that is, by halving.
                    let mut heights: Vec<f64> = over.iter().map(|(_, stands)| *stands).collect();
                    heights.sort_by(|a, b| b.total_cmp(a));
                    let (mut low, mut high) = (to[2] + skin, heights[HITS - 1]);
                    if on((high - SKIN).max(low)) {
                        low = high;
                    }
                    for _ in 0..HALVINGS {
                        if high - low <= SKIN {
                            break;
                        }
                        stop.check()?;
                        let mid = 0.5 * (low + high);
                        if on(mid) { low = mid } else { high = mid }
                    }
                    let depth = low - to[2];
                    if worst.is_none_or(|w| depth > w.depth) {
                        worst = Some(IntoStock { at: to, depth });
                    }
                }
            }
        }
        feed_along(&m.kind, p, to, radius, &mut cut);
    }
    Ok(worst)
}

/// Whether every square of `side` under the tool of `radius` over `at` lies within `reach` of one
/// of the moves `cut` no higher than `at`.
fn covered(cut: &[Fed], at: [f64; 3], radius: f64, side: f64, reach: f64) -> bool {
    let near: Vec<([f64; 2], [f64; 2])> = cut
        .iter()
        .filter(|(a, b, high)| *high <= at[2] + LEVEL && apart([at[0], at[1]], *a, *b) <= radius + reach)
        .map(|&(a, b, _)| (a, b))
        .collect();
    let n = ACROSS as usize;
    !near.is_empty()
        && (0..n * n).all(|k| {
            let middle = |i: usize| (i as f64 + 0.5) * side - radius;
            let (x, y) = (middle(k % n), middle(k / n));
            // Outside the tool, all of it.
            let nearest = |v: f64| (v.abs() - 0.5 * side).max(0.0);
            nearest(x).det_hypot(nearest(y)) >= radius || near.iter().any(|&(a, b)| apart([at[0] + x, at[1] + y], a, b) <= reach)
        })
}

/// How far `p` is from the straight way from `a` to `b`.
pub(crate) fn apart(p: [f64; 2], a: [f64; 2], b: [f64; 2]) -> f64 {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let l = dx * dx + dy * dy;
    let t = if l > 0.0 { (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / l).clamp(0.0, 1.0) } else { 0.0 };
    (p[0] - a[0] - t * dx).det_hypot(p[1] - a[1] - t * dy)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mv(kind: MoveKind, to: [f64; 3], feed: f64) -> Move {
        Move { kind, to, axis: [0.0, 0.0, 1.0], feed, role: Default::default() }
    }

    /// Three passes 4 mm apart at Z -5 with a 10 mm tool, then up, over and down at `x`, `y` to -5.
    fn landed(x: f64, y: f64, corner: f64) -> Vec<Move> {
        let mut moves = landed_all(x, y);
        let n = moves.len();
        land_fast(&mut moves, &Column::new(5.0, corner, vec![(10.0, 200.0)], 10.0, &|_| None), 100.0, 1500.0, Stop::NEVER).unwrap();
        moves.split_off(n - 1)
    }

    /// [`landed`], all of it, before the way down is made fast.
    fn landed_all(x: f64, y: f64) -> Vec<Move> {
        let mut moves = vec![mv(MoveKind::Rapid, [0.0, 0.0, 10.0], 0.0), mv(MoveKind::Linear, [0.0, 0.0, -5.0], 100.0)];
        for (k, y) in [0.0, 4.0, 8.0].into_iter().enumerate() {
            let (a, b) = if k % 2 == 0 { (0.0, 40.0) } else { (40.0, 0.0) };
            moves.push(mv(MoveKind::Linear, [a, y, -5.0], 500.0));
            moves.push(mv(MoveKind::Linear, [b, y, -5.0], 500.0));
        }
        moves.push(mv(MoveKind::Rapid, [40.0, 8.0, 10.0], 0.0));
        moves.push(mv(MoveKind::Rapid, [x, y, 10.0], 0.0));
        moves.push(mv(MoveKind::Linear, [x, y, -5.0], 100.0));
        moves
    }

    /// Down at the link feed to the landing over a column cut to its rim, and only there.
    #[test]
    fn a_way_down_goes_fast_only_over_floor_these_moves_cut() {
        let fast = landed(20.0, 4.0, 0.0);
        assert_eq!(fast.len(), 2, "{fast:?}");
        assert!(fast[0].feed == 1500.0 && fast[0].to[2] == -5.0 + LANDING && fast[1].feed == 100.0 && fast[1].to[2] == -5.0, "{fast:?}");
        // Half a millimetre of the tool over what the last pass left, and off the end of the passes.
        for (x, y) in [(20.0, 8.5), (45.5, 4.0), (20.0, 30.0)] {
            assert_eq!(landed(x, y, 0.0).len(), 1, "{x} {y}");
        }
        // A ball leaves ridges between its passes, not a floor.
        assert_eq!(landed(20.0, 4.0, 5.0).len(), 1);
    }

    /// At a rapid only where the whole tool is clear: the holder over what is still standing holds it to
    /// the feed, as does stock near the cutter that nothing has cut.
    #[test]
    fn a_way_down_is_a_rapid_only_where_the_whole_tool_is_clear() {
        let down = |x: f64, y: f64, wide: Vec<(f64, f64)>, high: f64, known: bool| {
            let mut moves = landed_all(x, y);
            let n = moves.len();
            let stock = |z: f64| if known { block(high)(z, high) } else { None };
            land_fast(&mut moves, &Column::new(5.0, 0.0, wide, high, &stock), 100.0, 1500.0, Stop::NEVER).unwrap();
            let last = moves.split_off(n - 1);
            assert!(last.last().unwrap().to[2] == -5.0 && last.last().unwrap().feed == 100.0, "{last:?}");
            last.first().map(|m| (m.kind.clone(), m.feed)).filter(|_| last.len() == 2)
        };
        let (rapid, fed) = (Some((MoveKind::Rapid, 0.0)), Some((MoveKind::Linear, 1500.0)));
        // The cutter alone, over the floor cut and over stock left beside it.
        assert_eq!(down(20.0, 4.0, vec![], 0.0, true), rapid);
        assert_eq!(down(20.0, 4.5, vec![], 0.0, true), rapid);
        assert_eq!(down(20.0, 8.5, vec![], 0.0, true), None);
        // A holder that ends over the stock's top, one that reaches into it, one whose stock isn't known.
        assert_eq!(down(20.0, 4.0, vec![(5.0, 30.0)], 0.0, true), rapid);
        assert_eq!(down(20.0, 4.0, vec![(4.0, 30.0)], 0.0, true), fed);
        assert_eq!(down(20.0, 4.0, vec![(4.0, 30.0)], 0.0, false), fed);
        // Beside the block, .100 off it and nearer.
        assert_eq!(down(-18.0, 40.0, vec![(4.0, 5.2)], 0.0, true), rapid);
        assert_eq!(down(-16.0, 40.0, vec![], 0.0, true), None);
    }

    /// By a wall, the lower of two levels takes off the foot the upper one's rounded corner left there only
    /// where its flutes reach that high: with shorter ones the foot stands, and the way down isn't a rapid.
    #[test]
    fn a_way_down_is_no_rapid_through_the_foot_a_corner_left_on_a_wall() {
        let first = |flutes: f64, y: f64| {
            let upper = landed_all(20.0, y);
            let n = upper.len();
            let mut moves = upper[..n - 2].to_vec();
            moves.extend(upper[1..].iter().map(|m| Move { to: [m.to[0], m.to[1], if m.to[2] < 0.0 { -10.0 } else { m.to[2] }], ..m.clone() }));
            let stock = |z: f64| block(0.0)(z, 0.0);
            let column = Column::new(5.0, 2.0, vec![], 0.0, &stock).with_flutes(flutes);
            let n = moves.len();
            land_fast(&mut moves, &column, 100.0, 1500.0, Stop::NEVER).unwrap();
            let last = moves.split_off(n - 1);
            assert_eq!(last.last().unwrap().to, [20.0, y, -10.0]);
            last.len() == 2 && last[0].kind == MoveKind::Rapid
        };
        // The wall is 5 off the first pass, at Y -5, and the feet are 2 wide and high on it.
        assert!(first(12.0, 1.0) && first(7.0, 1.0), "flutes over the foot");
        assert!(!first(6.0, 1.0), "flutes under its top");
        // Clear of the feet, the length of the flutes makes no difference.
        assert!(first(6.0, 4.0));
    }

    /// Stepped off the wall for a lift and down again where it was: back over that place at the
    /// cutting feed while the tool is still among the feet, fast only over them (asked by Vera).
    #[test]
    fn back_to_a_wall_among_its_feet_is_fed() {
        use solidcraft_math::{Loop2, Seg2};
        let c = [[0.0, -50.0], [60.0, -50.0], [60.0, 50.0], [0.0, 50.0]].map(|p| Vec2::new(p[0], p[1]));
        let room = [Region2 { outer: Loop2 { segs: (0..4).map(|k| Seg2::Line { a: c[k], b: c[(k + 1) % 4] }).collect() }, holes: Vec::new() }];
        let feet =
            Feet { z: -5.0, top: -2.0, radius: 5.0, corner: 1.0, slack: 0.1, here: &room, area: &room, stock: None, cutting: 500.0, plunge: 100.0 };
        for (up, fed) in [(-3.5, true), (10.0, false)] {
            let mut moves = vec![mv(MoveKind::Rapid, [8.0, -20.0, 10.0], 0.0), mv(MoveKind::Linear, [8.0, -20.0, -5.0], 100.0)];
            for (x, y) in [(8.0, 20.0), (4.0, 20.0), (4.0, -20.0), (0.0, -20.0), (0.0, 20.0), (0.0, 0.0)] {
                moves.push(mv(MoveKind::Linear, [x, y, -5.0], 500.0));
            }
            moves.push(mv(MoveKind::Rapid, [0.0, 0.0, up], 0.0));
            moves.push(mv(MoveKind::Linear, [0.0, 0.0, -5.0], 100.0));
            let made = lifts_off_the_walls(moves, &feet);
            let [.., off, lift, back, down] = made.as_slice() else { panic!("{made:?}") };
            assert!(off.role == MoveRole::LeadOut && off.to[0] >= 1.1 && lift.to == [off.to[0], off.to[1], up], "{made:?}");
            assert!(back.to == [0.0, 0.0, up] && down.to == [0.0, 0.0, -5.0], "{made:?}");
            assert_eq!(matches!(back.kind, MoveKind::Linear) && back.feed == 500.0, fed, "{back:?}");
        }
    }

    /// Floor cut higher than the way down ends is stock below: fed all the way.
    #[test]
    fn a_way_down_past_the_floor_cut_is_fed() {
        let mut moves = vec![
            mv(MoveKind::Rapid, [0.0, 0.0, 10.0], 0.0),
            mv(MoveKind::Linear, [0.0, 0.0, -2.0], 100.0),
            mv(MoveKind::Linear, [0.1, 0.0, -2.0], 500.0),
            mv(MoveKind::Rapid, [0.1, 0.0, 10.0], 0.0),
            mv(MoveKind::Rapid, [0.0, 0.0, 10.0], 0.0),
            mv(MoveKind::Linear, [0.0, 0.0, -5.0], 100.0),
        ];
        let before = moves.clone();
        land_fast(&mut moves, &Column::new(5.0, 0.0, vec![(10.0, 200.0)], 10.0, &|_| None), 100.0, 1500.0, Stop::NEVER).unwrap();
        assert_eq!(moves, before);
    }

    /// A block's stock from -9 to 100 mm in X and Y, standing up to `high`.
    fn block(high: f64) -> impl Fn(f64, f64) -> Option<Vec<solidcraft_math::Region2>> {
        move |z: f64, _: f64| {
            let c = [[-9.0, -9.0], [100.0, -9.0], [100.0, 100.0], [-9.0, 100.0]].map(|p| solidcraft_math::Vec2::new(p[0], p[1]));
            let segs = (0..4).map(|k| solidcraft_math::Seg2::Line { a: c[k], b: c[(k + 1) % 4] }).collect();
            let g = solidcraft_math::Region2 { outer: solidcraft_math::Loop2 { segs }, holes: Vec::new() };
            Some(if z < high { vec![g] } else { Vec::new() })
        }
    }

    /// A straight way down onto a pass is no hit; one onto what the passes left is, as deep as the stock over
    /// it, unless the stock is known to be gone from there.
    #[test]
    fn a_way_down_into_stock_is_found() {
        let (z, r) = (-5.0, 5.0);
        // The first way down, into the block's corner, is a hit of its own: left out here.
        let after = |x: f64, y: f64| landed_all(x, y).split_off(1);
        let found = |x: f64, y: f64, high: f64| into_stock(&after(x, y), r, 0.0, 0.0, &block(high), Stop::NEVER).unwrap();
        assert_eq!(found(20.0, 4.0, 0.0), None);
        let hit = found(20.0, 30.0, 0.0).unwrap();
        assert!(hit.at == [20.0, 30.0, z] && hit.depth == 5.0, "{hit:?}");
        assert_eq!(found(20.0, 30.0, z), None);
        assert!(into_stock(&after(20.0, 30.0), r, 0.0, 0.0, &|_, _| None, Stop::NEVER).unwrap().is_some());
    }

    /// A tool part over the block's edge, as over a ledge beside a bore, comes down into it; one that
    /// only grazes it doesn't.
    #[test]
    fn a_way_down_with_part_of_the_tool_on_stock_is_a_hit() {
        for k in 0..9 {
            let along = 20.0 + 0.3 * f64::from(k);
            let down = |over: f64| {
                let x = -9.0 - 5.0 + over;
                let moves = [mv(MoveKind::Rapid, [x, along, 10.0], 0.0), mv(MoveKind::Linear, [x, along, -5.0], 100.0)];
                into_stock(&moves, 5.0, 0.0, 0.0, &block(0.0), Stop::NEVER).unwrap()
            };
            // A fifth of the tool's end, and a fiftieth.
            assert!(down(2.6).is_some_and(|hit| hit.depth == 5.0));
            assert_eq!(down(0.5), None);
        }
    }

    /// The same told by heights: solid block, its edge, and a floor cut before it by the same moves.
    #[test]
    fn a_way_down_on_stock_is_found_by_its_height_too() {
        let block = |q: [f64; 2]| (q[0] >= -9.0).then_some(0.0);
        let down = |moves: &[Move]| down_on_stock(moves, 5.0, 0.0, &block, &|_, _| None, Stop::NEVER).unwrap();
        let go = |x: f64, z: f64| [mv(MoveKind::Rapid, [x, 30.0, 10.0], 0.0), mv(MoveKind::Linear, [x, 30.0, z], 100.0)];
        assert_eq!(down(&go(20.0, -5.0)), Some(([20.0, 30.0, -5.0], 5.0)));
        assert!(down(&go(-11.4, -5.0)).is_some());
        assert_eq!(down(&go(-13.5, -5.0)), None);
        assert_eq!(down(&go(20.0, 0.0)), None);
        // Down once, along, and down again on the floor that left: the first is the only one, and a
        // deeper second level goes in from that floor.
        let mut moves = go(20.0, -5.0).to_vec();
        moves.push(mv(MoveKind::Linear, [40.0, 30.0, -5.0], 100.0));
        moves.push(mv(MoveKind::Rapid, [40.0, 30.0, 10.0], 0.0));
        moves.extend(go(30.0, -5.0));
        assert_eq!(down(&moves), Some(([20.0, 30.0, -5.0], 5.0)));
        moves.push(mv(MoveKind::Linear, [30.0, 30.0, -12.0], 100.0));
        assert_eq!(down(&moves), Some(([30.0, 30.0, -12.0], 7.0)));
    }

    /// Told by heights, a scrap a pass took over a floor already open is no stock under that pass, and doesn't
    /// hide a way down into stock less deep; stock that did stand under the pass is still a hit.
    #[test]
    fn a_scrap_the_passes_took_is_not_a_hit_by_its_height_either() {
        let mut moves = landed_all(20.0, 4.0);
        moves.push(mv(MoveKind::Linear, [20.0, 4.0, -8.0], 100.0));
        let mut way = moves.split_off(1);
        let down = |moves: &[Move], open: bool| {
            let between = |low: f64, high: f64| if open && high <= -5.0 { Some(Vec::new()) } else { block(0.0)(low, high) };
            down_on_stock(moves, 5.0, 0.0, &|_| Some(0.0), &between, Stop::NEVER).unwrap()
        };
        assert_eq!(down(&way, true), None);
        assert_eq!(down(&way, false), Some(([20.0, 4.0, -8.0], 3.0)));
        way.push(mv(MoveKind::Rapid, [20.0, 4.0, 10.0], 0.0));
        way.push(mv(MoveKind::Rapid, [60.0, 60.0, 10.0], 0.0));
        way.push(mv(MoveKind::Linear, [60.0, 60.0, -2.0], 100.0));
        assert_eq!(down(&way, true), Some(([60.0, 60.0, -2.0], 2.0)));
    }

    /// Ways down beside the block ask for its stock once, however many heights they end at.
    #[test]
    fn ways_down_beside_the_stock_ask_for_it_once() {
        let mut moves = vec![mv(MoveKind::Rapid, [-30.0, 0.0, 10.0], 0.0)];
        for k in 1..20 {
            moves.push(mv(MoveKind::Linear, [-30.0, 0.0, -f64::from(k)], 100.0));
            moves.push(mv(MoveKind::Rapid, [-30.0, 0.0, 10.0], 0.0));
            moves.push(mv(MoveKind::Rapid, [-30.0, 20.0 * f64::from(k), 10.0], 0.0));
            moves.push(mv(MoveKind::Rapid, [-30.0, 0.0, 10.0], 0.0));
        }
        let asked = std::cell::Cell::new(0);
        let stock = |low: f64, high: f64| {
            asked.set(asked.get() + 1);
            block(0.0)(low, high)
        };
        assert_eq!(into_stock(&moves, 5.0, 0.0, 0.0, &stock, Stop::NEVER).unwrap(), None);
        assert_eq!(asked.get(), 1);
    }

    /// A scrap of stock that stood higher up, over a floor an operation before cut, is gone once a pass
    /// went through it: coming down from that pass to the next depth is no hit. Coming down where no
    /// pass took it is one, and so is coming down where stock stands under the pass.
    #[test]
    fn a_scrap_the_passes_took_higher_up_is_not_a_hit() {
        let mut moves = landed_all(20.0, 4.0);
        moves.push(mv(MoveKind::Linear, [20.0, 4.0, -8.0], 100.0));
        let mut way = moves.split_off(1);
        let scrap = |from: f64| move |low: f64, high: f64| Some(if low < -4.0 && high > from { block(0.0)(low, high).unwrap() } else { Vec::new() });
        let found = |moves: &[Move], from: f64| into_stock(moves, 5.0, 0.0, 0.0, &scrap(from), Stop::NEVER).unwrap();
        assert_eq!(found(&way, -5.0), None);
        assert!(found(&way, -7.0).is_some_and(|hit| hit.at == [20.0, 4.0, -8.0] && (hit.depth - 3.0).abs() <= SKIN), "{:?}", found(&way, -7.0));
        way.push(mv(MoveKind::Rapid, [20.0, 4.0, 10.0], 0.0));
        way.push(mv(MoveKind::Rapid, [60.0, 60.0, 10.0], 0.0));
        way.push(mv(MoveKind::Linear, [60.0, 60.0, -8.0], 100.0));
        assert!(found(&way, -5.0).is_some_and(|hit| hit.at == [60.0, 60.0, -8.0]));
        // Taken for a hit, the scrap would stand 7 deep: it must not hide a real one less deep.
        let n = way.len();
        way[n - 1].to[2] = -5.0;
        assert!(found(&way, -5.0).is_some_and(|hit| hit.at == [60.0, 60.0, -5.0] && hit.depth < 5.5), "{:?}", found(&way, -5.0));
        // Stock .4 high left on the floor under the pass is one too.
        let low = |low: f64, high: f64| Some(if low < -7.6 && high > -8.0 { block(0.0)(low, high).unwrap() } else { Vec::new() });
        assert!(into_stock(&way[..n - 3], 5.0, 0.0, 0.0, &low, Stop::NEVER).unwrap().is_some_and(|hit| hit.at == [20.0, 4.0, -8.0]));
    }

    /// Stock read a little high over a floor an operation before cut is that floor, not a hit.
    #[test]
    fn a_way_down_onto_a_floor_cut_before_is_not_a_hit() {
        let moves = landed_all(20.0, 30.0).split_off(1);
        let found = |skin: f64| into_stock(&moves, 5.0, 0.0, skin, &block(-4.5), Stop::NEVER).unwrap();
        assert_eq!(found(0.5), None);
        assert!(found(0.0).is_some());
    }

    /// The depth named is the stock standing there, not up to the stock's highest point; and the
    /// place with the most over it is the one named.
    #[test]
    fn the_stock_a_way_down_goes_into_is_measured_there() {
        let mut moves = landed_all(20.0, 30.0).split_off(1);
        let there = |high: f64| into_stock(&moves, 5.0, 40.0, 0.0, &block(high), Stop::NEVER).unwrap().unwrap();
        let hit = there(-2.0);
        assert!(hit.at == [20.0, 30.0, -5.0] && (hit.depth - 3.0).abs() <= SKIN, "{hit:?}");
        moves.push(mv(MoveKind::Rapid, [20.0, 30.0, 10.0], 0.0));
        moves.push(mv(MoveKind::Rapid, [60.0, 60.0, 10.0], 0.0));
        moves.push(mv(MoveKind::Linear, [60.0, 60.0, -8.0], 100.0));
        let hit = into_stock(&moves, 5.0, 40.0, 0.0, &block(-2.0), Stop::NEVER).unwrap().unwrap();
        assert!(hit.at == [60.0, 60.0, -8.0] && (hit.depth - 6.0).abs() <= SKIN, "{hit:?}");
    }
}
