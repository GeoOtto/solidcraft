//! Fast moves straight up and down kept off the feet of stock a rounded corner leaves on the walls.
//!
//! A corner radius leaves a foot along every wall over each depth's floor, as wide and as high as
//! itself. The next depth's flutes cut it away, unless the stepdown is deeper than the flutes less
//! the corner: then it stands for good, and a rapid straight up or down beside that wall drags the
//! tool through every one of them (Bill on George's casting, 2026-12-25). Read from the moves
//! alone, in their order, so it holds for any strategy that cuts level by level.

use solidcraft_cam_model::{Move, MoveKind, MoveRole};
use solidcraft_math::prelude::*;

use crate::error::ToolpathError;
use crate::face::Rect;
use crate::landing::{Fed, apart, feed_along};
use crate::{Stop, Vec2};

/// Heights closer than this (mm) are one.
const LEVEL: f64 = 1e-6;

/// A foot lower than this (mm) where the tool meets it is a cusp the tool only grazes.
const LEAST: f64 = 0.1;

/// How far over a foot (mm) the tool is before it goes fast again, and how far past the foot's
/// width it steps off a wall.
const OVER: f64 = 0.25;

/// How far (mm) the floor a step crosses may be from cut, on paper: the chords of its arcs.
const PAPER: f64 = 0.02;

/// How far off a wall the tool steps before a lift, in shares of the least that clears its feet.
const OFF: [f64; 4] = [1.0, 1.5, 2.0, 3.0];

/// The ways off tried, and the points read on each ring under the tool.
const WAYS: usize = 24;
const ROUND: usize = 36;

/// The tool as the feet see it, and its feeds.
pub(crate) struct Feet {
    pub radius: f64,
    pub corner: f64,
    pub flutes: f64,
    pub cutting: f64,
    pub plunge: f64,
    /// Over this nothing of the stock stands: the tool steps aside only for a lift that ends here or
    /// higher, so its next way across goes over everything.
    pub top: f64,
    /// The stock's outline where it is known: past it nothing stands.
    pub stock: Option<Rect>,
}

/// Whether the way from one place to another at a depth is free of the fixtures and other bodies.
pub(crate) type Free<'a> = &'a dyn Fn(Vec2, Vec2, f64) -> Result<bool, ToolpathError>;

/// The level cuts near one place, by height.
type Levels = Vec<(f64, Vec<([f64; 2], [f64; 2])>)>;

/// The level feeds so far, in squares as wide as the tool.
struct Cuts {
    side: f64,
    squares: std::collections::HashMap<(i64, i64), Vec<Fed>>,
}

impl Cuts {
    fn square(&self, v: f64) -> i64 {
        (v / self.side).floor() as i64
    }

    fn add(&mut self, (a, b, z): Fed) {
        // In pieces no longer than a square, so each is in few of them.
        let n = ((b[0] - a[0]).det_hypot(b[1] - a[1]) / self.side).ceil().clamp(1.0, 1e6) as usize;
        let on = |k: usize| {
            let t = k as f64 / n as f64;
            [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]
        };
        for k in 0..n {
            let (p, q) = (on(k), on(k + 1));
            for i in self.square(p[0].min(q[0]))..=self.square(p[0].max(q[0])) {
                for j in self.square(p[1].min(q[1]))..=self.square(p[1].max(q[1])) {
                    self.squares.entry((i, j)).or_default().push((p, q, z));
                }
            }
        }
    }

    fn near(&self, c: Vec2, within: f64) -> Levels {
        let mut out: Levels = Vec::new();
        for i in self.square(c.x - within)..=self.square(c.x + within) {
            for j in self.square(c.y - within)..=self.square(c.y + within) {
                for &(a, b, z) in self.squares.get(&(i, j)).into_iter().flatten() {
                    if apart([c.x, c.y], a, b) > within {
                        continue;
                    }
                    match out.iter_mut().find(|(h, _)| (h - z).abs() < LEVEL) {
                        Some((_, list)) => list.push((a, b)),
                        None => out.push((z, vec![(a, b)])),
                    }
                }
            }
        }
        out
    }
}

/// How far `q` is from the nearest of `cuts`.
fn nearest(cuts: &[([f64; 2], [f64; 2])], q: Vec2) -> f64 {
    cuts.iter().map(|&(a, b)| apart([q.x, q.y], a, b)).fold(f64::INFINITY, f64::min)
}

/// What stands on the walls round a place: the highest foot's top, and the way to them.
struct Standing {
    top: f64,
    toward: Vec2,
}

impl Feet {
    /// The points read under the tool: how far out, and the way there.
    fn points(&self) -> impl Iterator<Item = (f64, Vec2)> + '_ {
        let (r, c) = (self.radius, self.corner);
        [r - 0.05 * c, r - 0.25 * c, r - 0.5 * c, r - c, 0.5 * (r - c), 0.0].into_iter().flat_map(|out| {
            let n = if out > 0.0 { ROUND } else { 1 };
            (0..n).map(move |k| (out, Vec2::from_angle(std::f64::consts::TAU * k as f64 / n as f64)))
        })
    }

    fn in_stock(&self, q: Vec2) -> bool {
        self.stock.is_none_or(|([x0, y0], [x1, y1])| q.x > x0 && q.x < x1 && q.y > y0 && q.y < y1)
    }

    /// The feet the tool meets going between `low` and `high` over `c`.
    fn standing(&self, near: &Levels, c: Vec2, low: f64, high: f64) -> Option<Standing> {
        let (r, corner) = (self.radius, self.corner);
        let mut got: Option<Standing> = None;
        for (out, way) in self.points() {
            let q = c + way * out;
            if !self.in_stock(q) {
                continue;
            }
            let cut: Vec<(f64, f64)> = near.iter().map(|(z, cuts)| (*z, nearest(cuts, q))).filter(|(_, d)| *d <= r).collect();
            for &(z, d) in cut.iter().filter(|(z, _)| *z > low + LEVEL && *z < high - LEVEL) {
                let into = (d - (r - corner)).clamp(0.0, corner);
                let foot = corner - (corner * corner - into * into).max(0.0).sqrt();
                // The flutes of a deeper pass reach over it: at their full width a corner up from its floor.
                let gone = cut.iter().any(|&(deeper, d)| {
                    deeper < z - LEVEL && deeper + self.flutes >= z + corner - crate::FLUTE_SLACK && (z - deeper >= corner || d <= r - corner)
                });
                if foot < LEAST || gone {
                    continue;
                }
                let s = got.get_or_insert(Standing { top: z, toward: Vec2::new(0.0, 0.0) });
                s.top = s.top.max(z + foot);
                s.toward += way;
            }
        }
        got
    }

    /// Whether the tool over `c` on the floor at `z` cuts nothing but floor already cut there.
    fn on_cut_floor(&self, near: &Levels, c: Vec2, z: f64) -> bool {
        let floor: Vec<_> = near.iter().filter(|(h, _)| *h <= z + LEVEL).flat_map(|(_, cuts)| cuts.iter().copied()).collect();
        self.points().all(|(out, way)| nearest(&floor, c + way * out) <= out.max(self.radius - self.corner) + PAPER)
    }

    /// Where to step to from `c` on the floor at `z` for a way up to `high` that meets no foot, by a
    /// way that is `free`.
    fn off(&self, near: &Levels, c: Vec2, z: f64, high: f64, toward: Vec2, free: Free<'_>) -> Result<Option<Vec2>, ToolpathError> {
        if high < self.top - LEVEL {
            return Ok(None);
        }
        let mut ways: Vec<Vec2> = (0..WAYS).map(|k| Vec2::from_angle(std::f64::consts::TAU * k as f64 / WAYS as f64)).collect();
        // Straight away from the feet first.
        ways.sort_by(|a, b| a.dot(toward).total_cmp(&b.dot(toward)));
        for by in OFF.iter().flat_map(|t| ways.iter().map(move |w| *w * (t * (self.corner + OVER)))) {
            let to = c + by;
            if [1.0, 0.75, 0.5, 0.25].into_iter().all(|t| self.on_cut_floor(near, c + by * t, z))
                && self.standing(near, to, z, high).is_none()
                && free(c, to, z)?
            {
                return Ok(Some(to));
            }
        }
        Ok(None)
    }

    /// `moves` with every fast way up that meets a foot started off the wall, over floor cut at that
    /// depth, or, with no such floor near, gone up at the cutting feed as far as the feet stand; and
    /// every fast way down that meets one gone at the plunge feed from its top. `free` says
    /// whether the whole tool may go from one place to another at a depth: the holder is wider than
    /// the floor the flutes have cut.
    pub fn keep_off(&self, moves: Vec<Move>, free: Free<'_>, stop: Stop) -> Result<Vec<Move>, ToolpathError> {
        let level = |a: &Move, m: &Move| fed(m) && (a.to[2] - m.to[2]).abs() < LEVEL;
        let heights = moves.windows(2).filter(|w| matches!(w, [a, m] if level(a, m))).filter_map(|w| w.last()).map(|m| m.to[2]);
        let (low, high) = heights.fold((f64::INFINITY, f64::NEG_INFINITY), |(l, h), z| (l.min(z), h.max(z)));
        if self.corner <= 0.0
            || self.corner > self.radius
            || high - low <= self.flutes - self.corner + crate::FLUTE_SLACK
            || !(high - low).is_finite()
        {
            return Ok(moves);
        }
        let reach = 2.0 * self.radius + 3.0 * (self.corner + OVER);
        let mut cuts = Cuts { side: 2.0 * self.radius, squares: Default::default() };
        let mut out: Vec<Move> = Vec::with_capacity(moves.len());
        let mut at: Option<[f64; 3]> = None;
        // Where the tool is instead, after a lift moved off a wall.
        let mut aside: Option<Vec2> = None;
        let mut compensated = false;
        let mut fresh: Vec<Fed> = Vec::new();
        for mut m in moves {
            if let MoveKind::Compensation { side } = &m.kind {
                compensated = side.is_some();
            }
            if m.kind.is_marker() {
                out.push(m);
                continue;
            }
            let to = m.to;
            let Some(p) = at.replace(to) else {
                out.push(m);
                continue;
            };
            let here = Vec2::new(p[0], p[1]);
            let upright = p[0] == to[0] && p[1] == to[1];
            if let Some(q) = aside.take()
                && upright
            {
                if m.kind == MoveKind::Rapid && to[2] >= p[2] {
                    m.to = [q.x, q.y, to[2]];
                    aside = Some(q);
                    out.push(m);
                    continue;
                }
                out.push(Move { kind: MoveKind::Rapid, to: p, role: MoveRole::Auto, feed: 0.0, ..m.clone() });
            }
            let fast = m.kind == MoveKind::Rapid || (m.kind == MoveKind::Linear && m.feed > self.plunge && to[2] < p[2]);
            if upright && fast && (to[2] - p[2]).abs() > self.corner {
                stop.check()?;
                let near = cuts.near(here, reach);
                let (low, high) = (p[2].min(to[2]), p[2].max(to[2]));
                if let Some(feet) = self.standing(&near, here, low, high) {
                    let feed = |to: [f64; 3], feed: f64, role: MoveRole| Move { kind: MoveKind::Linear, to, feed, role, ..m.clone() };
                    let top = feet.top + OVER;
                    if to[2] < p[2] {
                        if top < p[2] {
                            out.push(Move { to: [to[0], to[1], top], ..m.clone() });
                        }
                        m = feed(to, self.plunge, m.role);
                    } else if let Some(q) = if compensated { None } else { self.off(&near, here, low, high, feet.toward, free)? } {
                        out.push(feed([q.x, q.y, p[2]], self.cutting, MoveRole::LeadOut));
                        m.to = [q.x, q.y, to[2]];
                        aside = Some(q);
                    } else if top < to[2] {
                        out.push(feed([p[0], p[1], top], self.cutting, MoveRole::Retract));
                    } else {
                        m = feed(to, self.cutting, MoveRole::Retract);
                    }
                }
            }
            if fed(&m) && (p[2] - to[2]).abs() < LEVEL {
                feed_along(&m.kind, p, to, self.radius, &mut fresh);
                fresh.drain(..).for_each(|f| cuts.add(f));
            }
            out.push(m);
        }
        Ok(out)
    }
}

/// Whether `m` is a feed.
fn fed(m: &Move) -> bool {
    matches!(m.kind, MoveKind::Linear | MoveKind::Arc { .. })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Three depths of a 30 mm wide floor cut to and fro along X, each ending by its wall, with a
    /// rapid up to `high` after the last.
    fn floor(high: f64) -> Vec<Move> {
        let mv = |kind: MoveKind, to: [f64; 3], feed: f64| Move { role: MoveRole::Auto, kind, to, axis: [0.0, 0.0, 1.0], feed };
        let mut out = vec![mv(MoveKind::Rapid, [0.0, 0.0, 10.0], 0.0)];
        for z in [-6.5, -13.0, -19.5] {
            out.push(mv(MoveKind::Linear, [0.0, 0.0, z], 300.0));
            for k in 0..=10 {
                let y = 2.0 * f64::from(k);
                let (a, b) = if k % 2 == 0 { (0.0, 60.0) } else { (60.0, 0.0) };
                out.push(mv(MoveKind::Linear, [a, y, z], 1000.0));
                out.push(mv(MoveKind::Linear, [b, y, z], 1000.0));
            }
            out.push(mv(MoveKind::Linear, [30.0, 20.0, z], 1000.0));
            let up = if z > -19.0 { 10.0 } else { high };
            out.push(mv(MoveKind::Rapid, [30.0, 20.0, up], 0.0));
            if z > -19.0 {
                out.push(mv(MoveKind::Rapid, [0.0, 0.0, 10.0], 0.0));
            }
        }
        out
    }

    /// The last way up of [`floor`]: whether it is stepped off the wall first, and whether it starts at feed.
    fn last_up(high: f64, free: bool) -> (bool, bool) {
        let feet = Feet { radius: 5.0, corner: 2.0, flutes: 7.0, cutting: 1000.0, plunge: 300.0, top: 0.0, stock: None };
        let out = feet.keep_off(floor(high), &|_, _, _| Ok(free), Stop::NEVER).unwrap();
        let last = out.iter().rposition(|m| (m.to[2] + 19.5).abs() < LEVEL).unwrap();
        assert!((out.last().unwrap().to[2] - high).abs() < LEVEL);
        (out[last].to[1] < 18.0, out[last + 1].kind == MoveKind::Linear)
    }

    #[test]
    fn a_lift_steps_off_the_wall_only_where_the_way_is_free_and_it_ends_over_the_stock() {
        assert_eq!(last_up(10.0, true), (true, false));
        assert_eq!(last_up(0.0, true), (true, false));
        // The holder would come by a clamp, or the way across from there goes through stock: up at feed.
        assert_eq!(last_up(10.0, false), (false, true));
        assert_eq!(last_up(-1.0, true), (false, true));
    }
}
