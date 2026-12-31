//! Adaptive clearing of one level, steered by the stock really standing.
//!
//! [`crate::adaptive`] draws the fronts first and measures the bite after. Here the tool itself is
//! steered: a step at a time it turns towards the stock, on its right (climb), as far as the asked
//! load allows. A pass ends where nothing is left ahead of it; the next begins at the nearest place
//! where stock meets floor already cut. Tight slots, islands, uneven castings and stock left by
//! another tool need no case of their own, as each is only stock that stands.
//!
//! What stands is asked two ways, and always so that it errs high. Small squares say where to look
//! and answer where a whole square is one or the other; near an edge the stock's own outline and the
//! path decide. The squares only propose: every pass and link is measured again on its fitted lines
//! and arcs with [`crate::engagement`], and its feed set by that.
//!
//! 3D Adaptive cuts its levels with it where the trial switch asks ([`crate::rough3d::Rough3d::steered`]);
//! everything else still uses [`crate::adaptive`].

use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::f64::consts::TAU;

use cad_values::{Region2, Seg2, Vec2};
use solidcraft_cam_model::{Finding, FindingKind, Move, MoveKind, MoveRole};
use solidcraft_cam_smooth::{Arc, Fitted, Guard, fit_run};
use solidcraft_kernel_api::regions::{RegionPlace, Regions};
use solidcraft_math::prelude::*;

use crate::adaptive::{Cleared, Entry, FEED_UP_MAX, sample_spacing, slow_factor, slow_tolerance};
use crate::build::{Path, v3};
use crate::engagement::{SegGrid, engagement_by_spans, side_cut_angle};
use crate::geom2::{TOL, check_regions};
use crate::place::Places;
use crate::{Cutter, Feeds, Stop, ToolpathError};

/// A step of the tool along a pass, as a share of its radius.
const STEP: f64 = 0.05;
/// The same where it runs straight, or nearly: turning less than [`CALM`] (radians) for each radius
/// of the way, a few steps long.
const LONG_STEP: f64 = 0.1;
const CALM: f64 = 0.15;
/// The tightest bend of a pass off the walls, as a share of the tool's radius.
const BEND: f64 = 0.25;
/// Squares to the load, and to the tool's radius at the least.
const SQUARES_PER_LOAD: f64 = 6.0;
const SQUARES_PER_RADIUS: f64 = 10.0;
/// More than so many to the radius a light load gets no finer squares, down to so many to the load:
/// they cost the most time and held it no better.
const FINE_FOR_THE_TOOL: f64 = 60.0;
const SQUARES_PER_LIGHT_LOAD: f64 = 3.0;
/// The most squares a level is laid out in; a bigger one is laid out coarser.
const MOST_SQUARES: f64 = 4.0e6;
/// How many squares at a time the way over open floor is looked for.
const STRIDE: usize = 4;
/// How many squares each way are counted together, to pass over floor that is all cut at once.
const BLOCK: usize = 8;
/// A level of up to so many squares, at [`SQUARES_PER_LOAD`], is worked out several ways: straight at
/// it, with a slot down the middle first, and in a narrow gap with one pass along its middle first. The
/// slot's middle lies up to this share of the tool's radius to either side.
const MOST_FOR_TWO: f64 = 4.0e5;
const SLOT: f64 = 0.4;
/// The one pass runs this near the gap's middle (a share of the tool's radius), and is tried where the
/// tool's centre has up to this much room to either side: in a wider gap passes at the load pay.
const ONE_PASS: f64 = 0.06;
const NARROW: f64 = 1.5;
/// A bite over this (radians) has stock all across the tool.
const FULL_WIDTH: f64 = 2.8;
/// How much of a level's work its passes are, by the stock they take; the rest is measuring them.
const PASSES_SHARE: f64 = 0.75;
/// How near each other a straight link is looked at, at the least, as a share of the tool's radius.
const LINK_LOOK: f64 = 0.01;
/// A pass that takes less than this share of the load, over all its length, is not worth its way.
const NEXT_TO_NOTHING: f64 = 0.1;
/// Every which square, each way, is looked at for how much stock is left by a place.
const STOCK_APART: usize = 3;
/// A place no pass could begin at is tried again once stock went this near it (tool radii).
const TRIED_AGAIN: f64 = 3.5;
/// Another way than straight at it is taken where it saves at least this share of the time.
const WORTH_IT: f64 = 0.02;
/// And one with a pass over the load where it saves at least this.
const WORTH_FULL_WIDTH: f64 = 0.15;
/// How far (mm) a pass keeps inside the area, so that its fitted arcs do not leave it.
const KEEP_IN: f64 = 0.006;
/// How far (mm) the fitted lines and arcs may lie from the steps.
const FIT: f64 = 0.004;
/// An arc is asked for in places so near each other that it bows out no farther (mm) between them: one
/// asked every .01 went .0015 over a drawn outline.
const BOW: f64 = 2e-4;
/// Lines and arcs shorter than this (mm, .010 in) make a control stutter.
const CRUMB: f64 = 0.254;
/// A line or arc no longer than this goes nowhere.
const SHORTEST: f64 = 10.0 * TOL;
/// A bite under this (radians) is none.
const NO_BITE: f64 = 0.02;
/// A pass ends where all it still takes is this thick (mm, .0003 in): less than is cut along a wall.
const SKIN: f64 = 0.008;
/// What a place with no bite, but nearer than a link's gap to stock, is told as (radians).
const BESIDE: f64 = 2e-6;
/// The bite (radians) a link may have where it is made straight over a corner a hair wide: it runs
/// at the cutting feed there.
const GRAZE: f64 = 0.15;
/// How near under the load a step is steered, as a share of it.
const AIM_WITHIN: f64 = 0.01;
/// A load is light where its bite is under this (radians): .030 in with a 3/4 tool. At more, the way a
/// step turns is too little of the bite to tell.
const LIGHT: f64 = 0.4;
/// Stock this thick (mm, .0004 in) left on a wall is cut along it at the end.
const WALL_STEP: f64 = 0.0102;
/// A pass along a wall shorter than this (tool radii) that takes a thin hair is none of its own.
const HAIR: f64 = 0.26;
/// Rays a bite is looked at by, over the front half of the tool: a number four goes into.
const RAYS: usize = 36;
/// How much (radians) a pass may turn into the stock as it starts, from along the stock's edge.
const TURN_IN: f64 = 1.45;

/// The least stock (tool radii squared) by a place to begin that is worth trying when no other is any good:
/// less is what a light load leaves along its passes, and is come to anyway.
const ELSEWHERE: f64 = 0.1;

/// How far (radians) a pass turns into the stock at its tightest without finding the load.
const MOST_ROUND: f64 = 3.4;

/// How far apart, at the most, the places are that are looked at for slivers (mm, .002 in).
const LOOK: f64 = 0.0508;

/// The tool stands clear of stock where the squares have it nearer by up to this share of one: on a
/// slanted edge their middles lie that far to either side of it, and passes would begin at each step
/// of the stairs.
const SLACK: f64 = 0.3;

/// Where the area is no wider than this share of the tool's radius to either side of its middle, a
/// pass across it would be shorter than its own bends: the tool goes along it, full width, slowed.
const TIGHT: f64 = 0.12;
/// A pass at the load at least this long (tool radii) in such a place runs along it, not across.
const ALONG: f64 = 3.0;

/// The squares a level is laid out in.
struct Squares {
    size: f64,
    low: Vec2,
    nx: usize,
    ny: usize,
}

impl Squares {
    fn at(&self, k: usize) -> Vec2 {
        Vec2::new(self.low.x + (k % self.nx) as f64 * self.size, self.low.y + (k / self.nx) as f64 * self.size)
    }

    /// The square holding `p`, or the nearest at the edge.
    fn of(&self, p: Vec2) -> usize {
        // Cut off a half over: rounding is a call on most computers, and this is asked by the million.
        let i = ((p.x - self.low.x) / self.size + 0.5) as usize;
        let j = ((p.y - self.low.y) / self.size + 0.5) as usize;
        j.min(self.ny - 1) * self.nx + i.min(self.nx - 1)
    }

    const ROUND: [(i64, i64); 8] = [(1, 0), (1, 1), (0, 1), (-1, 1), (-1, 0), (-1, -1), (0, -1), (1, -1)];

    /// The block of squares `k` is in: which of them, row by row.
    fn block(&self, k: usize) -> usize {
        k / self.nx / BLOCK * self.nx.div_ceil(BLOCK) + k % self.nx / BLOCK
    }

    fn beside(&self, k: usize) -> impl Iterator<Item = usize> + '_ {
        let (i, j) = ((k % self.nx) as i64, (k / self.nx) as i64);
        Squares::ROUND.into_iter().filter_map(move |(a, b)| {
            let (x, y) = (i + a, j + b);
            (x >= 0 && y >= 0 && x < self.nx as i64 && y < self.ny as i64).then_some(y as usize * self.nx + x as usize)
        })
    }

    /// Columns and rows (from, to, both in) that hold everything within `d` of `lo`..`hi`.
    fn window(&self, lo: Vec2, hi: Vec2, d: f64) -> [usize; 4] {
        let c = |v: f64, l: f64, n: usize, up: bool| {
            let t = (v - l) / self.size;
            let down = t as usize;
            (down + usize::from(up && t > down as f64)).min(n - 1)
        };
        [
            c(lo.x - d, self.low.x, self.nx, false),
            c(lo.y - d, self.low.y, self.ny, false),
            c(hi.x + d, self.low.x, self.nx, true),
            c(hi.y + d, self.low.y, self.ny, true),
        ]
    }

    /// How far the squares of the tiles `by` are from the nearest one of `on`: how many of `least` (in
    /// squares, squared, small to big) each is off, for every tile where one is not as `was` told. It
    /// may be farther off than `was`, never nearer. `whole` tells the tiles all of whose squares `was`
    /// tells the same.
    ///
    /// A tile's distance to the nearest one with any of `on` tells most of them whole: at a light load
    /// the squares are small, and the band a pass moves is hundreds of them wide but changes at its
    /// edges alone. Only the squares about those edges are asked one by one.
    fn steps_off(
        &self,
        on: &(dyn Fn(usize) -> bool + Sync),
        by: &[bool],
        least: &[usize],
        (was, whole): (&(dyn Fn(usize) -> u8 + Sync), &[Option<u8>]),
        gone: Option<&[bool]>,
    ) -> Vec<(usize, [[u8; TILE]; TILE])> {
        let nx = self.nx;
        let (tx, ty) = (nx.div_ceil(TILE), self.ny.div_ceil(TILE));
        let used = |j: &usize| by[j * tx..(j + 1) * tx].contains(&true);
        let (Some(top), Some(end), Some(most)) = ((0..ty).find(used), (0..ty).rfind(used), least.last()) else { return Vec::new() };
        let more = ((*most as f64).sqrt() as usize + 1).div_ceil(TILE);
        let (top, end) = (top.saturating_sub(more), (end + more).min(ty - 1));
        // The same of the columns: a pass is short, and all beyond is farther off than is asked.
        let column = |i: &usize| (top..=end).any(|j| by[j * tx + i]);
        let (Some(first), Some(last)) = ((0..tx).find(column), (0..tx).rfind(column)) else { return Vec::new() };
        let (left, right) = (first.saturating_sub(more) * TILE, ((last + more + 1) * TILE).min(nx));
        // How many squares off the nearest one of `on` in its row each is; and which tiles hold any.
        let rows = solidcraft_cam_par::map(end + 1 - top, |t| {
            let from = (top + t) * TILE * nx;
            let mut off = vec![u16::MAX; TILE.min(self.ny - (top + t) * TILE) * nx];
            let mut holds = vec![false; tx];
            for (j, row) in off.chunks_mut(nx).enumerate() {
                let mut n = u16::MAX;
                for (i, o) in row.iter_mut().enumerate().take(right).skip(left) {
                    n = if on(from + j * nx + i) { 0 } else { n.saturating_add(1) };
                    holds[i / TILE] |= n == 0;
                    *o = n;
                }
                for o in row[left..right].iter_mut().rev() {
                    n = n.saturating_add(1).min(*o);
                    *o = n;
                }
            }
            (off, holds)
        });
        let tiles_off = distances(&|i, j| j >= top && rows.get(j - top).is_some_and(|r| r.1[i]), tx, ty, TILE as f64);
        // A place in a tile and one in another are nearer or farther than the tiles by this at the most.
        let either = std::f64::consts::SQRT_2 * (TILE - 1) as f64 + 1e-6;
        let known = |t: usize, by: f64| least.iter().filter(|l| tiles_off[t] + by >= (**l as f64).sqrt()).count() as u8;
        // Nearer to one of `on` that still stands than to any that went: as it was.
        let gone_off = gone.map(|g| distances(&|i, j| g[j * tx + i], tx, ty, TILE as f64));
        let other = |t: &usize| gone_off.as_ref().is_none_or(|g| g[*t] - either < tiles_off[*t] + either && g[*t] - either <= (*most as f64).sqrt());
        let ask: Vec<(usize, u8, u8)> = (0..tx * ty)
            .filter(|t| by[*t] && other(t))
            .map(|t| (t, known(t, -either), known(t, either)))
            .filter(|(t, low, high)| low != high || whole[*t] != Some(*low))
            .collect();
        let row = |j: usize| (j / TILE).checked_sub(top).and_then(|t| rows.get(t)).and_then(|r| r.0.chunks(nx).nth(j % TILE));
        let some = |n: usize| {
            let tile = |(t, low, high): &(usize, u8, u8)| Some((*t, self.tile_off(*t, (*low, *high), least, was, &row)?));
            ask[n * 32..].iter().take(32).filter_map(tile).collect::<Vec<_>>()
        };
        solidcraft_cam_par::map(ask.len().div_ceil(32), some).into_iter().flatten().collect()
    }

    /// [`Squares::steps_off`] for the tile `t`, known to be from `low` to `high`; `None` where it is
    /// as it was. `row` tells how far each square is from the nearest one of its own row.
    fn tile_off<'r>(
        &self,
        t: usize,
        (low, high): (u8, u8),
        least: &[usize],
        was: &dyn Fn(usize) -> u8,
        row: &dyn Fn(usize) -> Option<&'r [u16]>,
    ) -> Option<[[u8; TILE]; TILE]> {
        let tx = self.nx.div_ceil(TILE);
        let (x, y) = (t % tx * TILE, t / tx * TILE);
        let (wide, high_by) = (TILE.min(self.nx - x), TILE.min(self.ny - y));
        let mut before = [[0; TILE]; TILE];
        for (j, b) in before.iter_mut().enumerate().take(high_by) {
            for (i, b) in b.iter_mut().enumerate().take(wide) {
                *b = was((y + j) * self.nx + x + i);
            }
        }
        let mut now = before;
        for n in now.iter_mut().take(high_by).flat_map(|n| &mut n[..wide]) {
            *n = (*n).clamp(low, high);
        }
        // The rows up to so many above and below, this tile's stretch of each.
        let reach = |step: u8| (least[usize::from(step)].saturating_sub(1) as f64).sqrt() as usize;
        let most = if low < high { reach(high - 1) } else { return (now != before).then_some(now) };
        let mut near_rows = vec![[u16::MAX; TILE]; 2 * most + TILE];
        for (n, to) in near_rows.iter_mut().enumerate() {
            if let Some(off) = (y + n).checked_sub(most).and_then(row) {
                to[..wide].copy_from_slice(&off[x..x + wide]);
            }
        }
        for step in low..high {
            let Some(within) = least[usize::from(step)].checked_sub(1) else {
                now.iter_mut().flatten().filter(|n| **n == step).for_each(|n| *n += 1);
                continue;
            };
            // Nearer than that: so many rows up or down, no more than this to the side.
            let rows_off = reach(step);
            let to_side: Vec<u16> = (0..=2 * rows_off)
                .map(|n| n.abs_diff(rows_off))
                .map(|d| within.checked_sub(d * d).map_or(0, |w| (w as f64).sqrt().min(f64::from(u16::MAX - 1)) as u16))
                .collect();
            // Where the last row found one near, the next mostly does: so many at a time from there out.
            const SOME: usize = 8;
            let mut first = rows_off / SOME;
            let parts = to_side.len().div_ceil(SOME);
            for (j, now) in now.iter_mut().enumerate().take(high_by) {
                // Those not known to be past this step are asked.
                let mut near = [u16::MAX; TILE];
                for (n, _) in near.iter_mut().zip(now.iter()).take(wide).filter(|(_, now)| **now == step) {
                    *n = 0;
                }
                let rows = &near_rows[most + j - rows_off..][..to_side.len()];
                let from = first;
                'found: for d in 0..parts {
                    for part in [from.checked_add(d), from.checked_sub(d)].into_iter().flatten().filter(|p| *p < parts) {
                        if near.iter().fold(u16::MAX, |a, n| a & n) == u16::MAX {
                            break 'found;
                        }
                        let these = part * SOME..((part + 1) * SOME).min(to_side.len());
                        for (off, side) in rows[these.clone()].iter().zip(&to_side[these]) {
                            for (n, o) in near.iter_mut().zip(off) {
                                *n |= if o <= side { u16::MAX } else { 0 };
                            }
                        }
                        first = part;
                    }
                }
                for (now, near) in now.iter_mut().zip(&near).take(wide) {
                    *now += u8::from(*near == 0);
                }
            }
        }
        (now != before).then_some(now)
    }

    /// Sets `what` on the squares whose middles lie in `regions`.
    fn fill(&self, regions: &[Region2], marks: &mut Marks, what: u16) {
        for region in regions {
            for j in 0..self.ny {
                // A hair off the row, so that no corner lies on it.
                let y = self.low.y + j as f64 * self.size + 1.234e-7;
                let mut xs: Vec<f64> = Vec::new();
                for s in region.loops().flat_map(|l| &l.segs) {
                    crossings_at(s, y, &mut xs);
                }
                xs.sort_by(f64::total_cmp);
                for pair in xs.as_chunks::<2>().0 {
                    let a = ((pair[0] - self.low.x) / self.size).ceil().max(0.0) as usize;
                    let b = ((pair[1] - self.low.x) / self.size).floor();
                    if b < 0.0 {
                        continue;
                    }
                    for i in a..=(b as usize).min(self.nx - 1) {
                        marks.set(j * self.nx + i, what, true);
                    }
                }
            }
        }
    }

    /// Sets `what` on the squares within `d` of a side of `regions`.
    fn near_sides(&self, regions: &[Region2], d: f64, marks: &mut Marks, what: u16) {
        for s in regions.iter().flat_map(|g| g.loops()).flat_map(|l| &l.segs) {
            let n = (s.length() / (0.5 * self.size)).ceil().max(1.0) as usize;
            for t in 0..=n {
                let p = s.point_at(t as f64 / n as f64);
                let [i0, j0, i1, j1] = self.window(p, p, d + 0.5 * self.size);
                for j in j0..=j1 {
                    for i in i0..=i1 {
                        marks.set(j * self.nx + i, what, true);
                    }
                }
            }
        }
    }
}

/// What is known of each square, a bit each: a big plate has millions of them.
struct Marks(Vec<u16>);

/// The tool's centre may stand there.
const MAY: u16 = 1;
/// So near a side of the area that the area is asked itself.
const SIDE: u16 = 1 << 1;
/// Stock there to begin with; near its outline.
const SOLID: u16 = 1 << 2;
const EDGE: u16 = 1 << 3;
/// Wholly cut; touched by the tool at all; still to cut (its middle).
const CUT: u16 = 1 << 4;
const TOUCHED: u16 = 1 << 5;
const LEFT: u16 = 1 << 6;
/// Its middle was cut but a sliver of it stands: gone only once it is wholly cut.
const SLIVER: u16 = 1 << 7;
/// The area is too narrow there for passes across it.
const TIGHT_THERE: u16 = 1 << 8;
/// The tool gets to all of it.
const WITHIN: u16 = 1 << 9;
/// The tool may come straight down there.
const AIR: u16 = 1 << 10;
/// For the while something is worked out.
const FOR_NOW: u16 = 1 << 11;
/// Floor the tool stands clear on beside stock: held in [`Level::front`].
const FRONT: u16 = 1 << 12;
/// Still to cut, but out of the tool's reach while it is kept in a part of the area.
const LATER: u16 = 1 << 13;

impl Marks {
    /// Whether `k` has any of `what`.
    fn has(&self, k: usize, what: u16) -> bool {
        self.0[k] & what != 0
    }

    fn set(&mut self, k: usize, what: u16, on: bool) {
        if on { self.0[k] |= what } else { self.0[k] &= !what }
    }

    /// Sets `what` on every square farther than `limit` (mm) from the nearest of those with (or, for
    /// `without`, without) `of`; or, for `within`, on those no farther. It is taken off the others.
    fn set_by_distance(&mut self, sq: &Squares, (of, without): (u16, bool), limit: f64, within: bool, what: u16) {
        let tx = sq.nx.div_ceil(TILE);
        let tiles = tx * sq.ny.div_ceil(TILE);
        let least = if limit < 0.0 { 0 } else { ((limit / sq.size) * (limit / sq.size)) as usize + 1 };
        let off = sq.steps_off(&|k| self.has(k, of) != without, &vec![true; tiles], &[least], (&|_| 0, &vec![Some(0); tiles]), None);
        for k in 0..self.0.len() {
            self.set(k, what, within);
        }
        for (t, off) in off {
            let (x, y) = (t % tx * TILE, t / tx * TILE);
            for (j, off) in (y..sq.ny).zip(&off) {
                for (i, off) in (x..sq.nx).zip(off) {
                    self.set(j * sq.nx + i, what, (*off == 0) == within);
                }
            }
        }
    }
}

/// How far off stock a square is, as [`Level::off`] holds it. The tool stands clear of it there.
const CLEAR: u8 = 1;
/// Clear by a square and more.
const WELL_CLEAR: u8 = 2;
/// Clear by more than a link's gap.
const IN_THE_OPEN: u8 = 3;
/// As far as is asked.
const FAR_OFF: u8 = 4;
/// Squares each way that [`Level::off`] is brought up to date by at a time.
const TILE: usize = 16;

/// How far each square is on a way being looked for and the one before it, endless where it has not
/// been: only the stretches of squares a search gets to are held.
struct WayBack {
    /// Where each stretch is held in `held`, `u32::MAX` for none.
    places: Vec<u32>,
    held: Vec<(f64, u32)>,
}

impl WayBack {
    const STRETCH: usize = 1024;

    fn new(count: usize) -> WayBack {
        WayBack { places: vec![u32::MAX; count / WayBack::STRETCH + 1], held: Vec::new() }
    }

    fn get(&self, k: usize) -> (f64, u32) {
        match self.places[k / WayBack::STRETCH] {
            u32::MAX => (f64::INFINITY, u32::MAX),
            at => self.held[at as usize * WayBack::STRETCH + k % WayBack::STRETCH],
        }
    }

    fn set(&mut self, k: usize, to: (f64, u32)) {
        let place = &mut self.places[k / WayBack::STRETCH];
        if *place == u32::MAX {
            *place = (self.held.len() / WayBack::STRETCH) as u32;
            self.held.resize(self.held.len() + WayBack::STRETCH, (f64::INFINITY, u32::MAX));
        }
        self.held[*place as usize * WayBack::STRETCH + k % WayBack::STRETCH] = to;
    }
}

/// Where the level line `y` crosses `s`.
fn crossings_at(s: &Seg2, y: f64, xs: &mut Vec<f64>) {
    match *s {
        Seg2::Line { a, b } if (a.y > y) != (b.y > y) => xs.push(a.x + (y - a.y) / (b.y - a.y) * (b.x - a.x)),
        Seg2::Arc { center, radius, start, sweep } => {
            let h = y - center.y;
            let w2 = radius * radius - h * h;
            if w2 > 0.0 {
                let w = w2.sqrt();
                for x in [-w, w] {
                    let a = h.det_atan2(x);
                    let along = if sweep > 0.0 { (a - start).rem_euclid(TAU) } else { (start - a).rem_euclid(TAU) };
                    if along < sweep.abs() {
                        xs.push(center.x + x);
                    }
                }
            }
        }
        _ => {}
    }
}

/// How far each of `nx` by `ny` squares of `size` is from the nearest one of `on`, exactly (between
/// middles): two passes of the lower envelope of parabolas.
fn distances(on: &dyn Fn(usize, usize) -> bool, nx: usize, ny: usize, size: f64) -> Vec<f64> {
    const FAR: f64 = 1e12;
    let mut f = vec![FAR; nx * ny];
    for j in 0..ny {
        for i in 0..nx {
            if on(i, j) {
                f[j * nx + i] = 0.0;
            }
        }
    }
    let n = nx.max(ny);
    let (mut line, mut out, mut low, mut from) = (vec![0.0; n], vec![0.0; n], vec![0usize; n], vec![0.0; n + 1]);
    let mut envelope = |line: &[f64], out: &mut [f64]| {
        let n = line.len();
        let mut k = 0;
        low[0] = 0;
        from[0] = f64::NEG_INFINITY;
        for q in 1..n {
            loop {
                let p = low[k];
                let s = ((line[q] + (q * q) as f64) - (line[p] + (p * p) as f64)) / (2.0 * (q - p) as f64);
                if s > from[k] {
                    k += 1;
                    low[k] = q;
                    from[k] = s;
                    break;
                }
                if k == 0 {
                    low[0] = q;
                    break;
                }
                k -= 1;
            }
        }
        let last = k;
        k = 0;
        for (q, o) in out.iter_mut().enumerate().take(n) {
            while k < last && from[k + 1] < q as f64 {
                k += 1;
            }
            let d = q as f64 - low[k] as f64;
            *o = d * d + line[low[k]];
        }
    };
    for i in 0..nx {
        for j in 0..ny {
            line[j] = f[j * nx + i];
        }
        envelope(&line[..ny], &mut out[..ny]);
        for j in 0..ny {
            f[j * nx + i] = out[j];
        }
    }
    for row in f.chunks_mut(nx) {
        line[..nx].copy_from_slice(row);
        envelope(&line[..nx], &mut out[..nx]);
        row.copy_from_slice(&out[..nx]);
    }
    f.iter().map(|d| d.sqrt() * size).collect()
}

/// How long the way along `points` is.
fn length(points: &[Vec2]) -> f64 {
    points.windows(2).map(|w| w[0].dist(w[1])).sum()
}

/// Where the tool's centre has been, a point a step.
struct Been {
    size: f64,
    low: Vec2,
    nx: usize,
    ny: usize,
    /// Per bucket: from its low corner, as a plate takes a million of them.
    held: Vec<Vec<[f32; 2]>>,
    /// A bit for each bucket with anything in it, `words` to a row.
    any: Vec<u64>,
    words: usize,
}

impl Been {
    fn new(low: Vec2, high: Vec2, size: f64) -> Been {
        let n = |a: f64, b: f64| ((b - a) / size).ceil().max(1.0) as usize + 1;
        let (nx, ny) = (n(low.x, high.x), n(low.y, high.y));
        let words = nx / 64 + 1;
        Been { size, low, nx, ny, held: vec![Vec::new(); nx * ny], any: vec![0; words * ny], words }
    }

    fn cell(&self, p: Vec2) -> (i64, i64) {
        (((p.x - self.low.x) / self.size).floor() as i64, ((p.y - self.low.y) / self.size).floor() as i64)
    }

    fn add(&mut self, p: Vec2) {
        let (i, j) = self.cell(p);
        if i >= 0 && j >= 0 && (i as usize) < self.nx && (j as usize) < self.ny {
            let q = p - self.low - Vec2::new(i as f64, j as f64) * self.size;
            self.held[j as usize * self.nx + i as usize].push([q.x as f32, q.y as f32]);
            self.any[j as usize * self.words + i as usize / 64] |= 1 << (i % 64);
        }
    }

    /// Every place added.
    #[cfg(test)]
    fn all(&self) -> Vec<Vec2> {
        let low = |k: usize| self.low + Vec2::new((k % self.nx) as f64, (k / self.nx) as f64) * self.size;
        let of = |(k, held): (usize, &Vec<[f32; 2]>)| held.iter().map(|h| low(k) + Vec2::new(f64::from(h[0]), f64::from(h[1]))).collect::<Vec<_>>();
        self.held.iter().enumerate().flat_map(of).collect()
    }

    /// Takes back the last place added in the bucket of `p`.
    fn drop_last(&mut self, p: Vec2) {
        let (i, j) = self.cell(p);
        if i >= 0 && j >= 0 && (i as usize) < self.nx && (j as usize) < self.ny {
            let held = &mut self.held[j as usize * self.nx + i as usize];
            held.pop();
            if held.is_empty() {
                self.any[j as usize * self.words + i as usize / 64] &= !(1 << (i % 64));
            }
        }
    }

    /// A place nearer to `p` than `r`, if there is any.
    fn within(&self, p: Vec2, r: f64) -> Option<Vec2> {
        let (q, r2) = (p - self.low, r * r);
        let at = |v: f64, n: usize| ((v / self.size) as usize).min(n - 1);
        for y in at(q.y - r, self.ny)..=at(q.y + r, self.ny) {
            // From the row's near side to `p`, and to its far side.
            let (low, high) = (y as f64 * self.size - q.y, (y + 1) as f64 * self.size - q.y);
            let near = low.max(-high).max(0.0);
            let far = (-low).max(high);
            let half = r2 - near * near;
            if half <= 0.0 {
                continue;
            }
            let half = half.sqrt();
            let (x0, x1) = (at(q.x - half, self.nx), at(q.x + half, self.nx));
            for w in x0 / 64..=x1 / 64 {
                let mut bits = self.any[y * self.words + w];
                if w == x0 / 64 {
                    bits &= u64::MAX << (x0 % 64);
                }
                if w == x1 / 64 {
                    bits &= u64::MAX >> (63 - x1 % 64);
                }
                while bits != 0 {
                    let x = w * 64 + bits.trailing_zeros() as usize;
                    bits &= bits - 1;
                    let left = x as f64 * self.size - q.x;
                    let wide = (-left).max(left + self.size);
                    // The whole bucket lies nearer, or one of its places does.
                    let cuts = |h: &[f32; 2]| {
                        let (dx, dy) = (left + f64::from(h[0]), low + f64::from(h[1]));
                        dx * dx + dy * dy < r2
                    };
                    let held = &self.held[y * self.nx + x];
                    let one = if wide * wide + far * far < r2 { held.first() } else { held.iter().find(|h| cuts(h)) };
                    if let Some(h) = one {
                        return Some(p + Vec2::new(left + f64::from(h[0]), low + f64::from(h[1])));
                    }
                }
            }
        }
        None
    }
}

/// One stretch of the way: a pass or a link, as steps and then as fitted lines and arcs.
struct Run {
    link: bool,
    /// Reached with a lift, not from where the run before ended.
    lifted: bool,
    /// Comes down into the stock here, round this circle's middle (its radius 0 for a plunge).
    down: Option<(Vec2, f64)>,
    points: Vec<Vec2>,
    /// Whether nothing stands near the tool at each place its bites are measured at, for those of a
    /// link in turn; empty where nobody looked.
    open: Vec<bool>,
}

/// The squares `area` is laid out in: the lowest corner, how wide and high, and the size of one.
fn laid_out(area: &[Region2], r: f64, ae: f64) -> Option<(Vec2, Vec2, f64)> {
    let mut bounds = area.iter().flat_map(|g| &g.outer.segs).map(|s| s.bounds());
    let first = bounds.next()?;
    let (low, high) = bounds
        .fold((first.min, first.max), |(a, b), c| (Vec2::new(a.x.min(c.min.x), a.y.min(c.min.y)), Vec2::new(b.x.max(c.max.x), b.y.max(c.max.y))));
    let rim = Vec2::new(r + 1.0, r + 1.0);
    let (low, wide) = (low - rim, high - low + rim * 2.0);
    let light = (r / FINE_FOR_THE_TOOL).min(ae / SQUARES_PER_LIGHT_LOAD);
    let size = (ae / SQUARES_PER_LOAD).max(light).min(r / SQUARES_PER_RADIUS);
    Some((low, wide, size.max((wide.x * wide.y / MOST_SQUARES).sqrt())))
}

/// One level being cleared.
struct Level<'a, K> {
    kernel: &'a K,
    room: Vec<Places<'a>>,
    room_sides: SegGrid,
    stock: Vec<Places<'a>>,
    r: f64,
    gap: f64,
    sq: Squares,
    marks: Marks,
    /// How far the nearest square still to cut is: how many of [`Level::steps_off`] it is off.
    off: Vec<u8>,
    /// The same of each tile of them, where all of its squares are as far.
    whole: Vec<Option<u8>>,
    /// The squares a side of the least distance, squared, that counts as each of [`CLEAR`],
    /// [`WELL_CLEAR`], [`IN_THE_OPEN`] and [`FAR_OFF`].
    steps_off: [usize; 4],
    /// The sine and cosine of the angle between two of the [`RAYS`].
    ray: (f64, f64),
    /// How many squares have been cut.
    taken: usize,
    /// How many squares of each [`BLOCK`] by [`BLOCK`] of them hold stock that is not wholly cut.
    standing: Vec<u16>,
    far: f64,
    been: Been,
    /// What each step of the pass in hand changed, to take back the steps it does not keep: the
    /// place, and its squares as they were.
    steps: Vec<(Vec2, Vec<(u32, u16)>)>,
    /// Whether the last pass ended where its bite came over the most it may take.
    held_back: bool,
    /// The last place marked, unless it was taken back.
    last: Option<Vec2>,
    /// The squares passes can begin from, with the way along the stock and whether it is an end.
    front: std::collections::BTreeMap<usize, Option<(Vec2, bool)>>,
    /// How many times it was looked for.
    looked: usize,
    /// What [`Level::stock_by`] last said of a square, at most as much now: stock is only taken.
    /// Emptied where some is put back, but not by [`Level::unmark`]: that gives back only what stood
    /// there when it was asked. With when it was asked ([`Level::asked`]).
    by: std::collections::HashMap<usize, (usize, u32)>,
    /// How many times [`Level::starts`] was asked, and how many when stock was last taken in each [`TILE`].
    asked: u32,
    taken_at: Vec<u32>,
    /// In which [`TILE`]s any was taken since [`Level::off`] was last up to date.
    gone: Vec<bool>,
    /// As much stock as this (sq mm) by a place is worth going to.
    crumb: f64,
}

/// How a pass is held: the bite it aims at, the most it may take, and its tightest bend.
#[derive(Clone, Copy)]
struct Hold {
    aim: f64,
    most: f64,
    bend: f64,
}

impl<'a, K: Regions> Level<'a, K> {
    /// The squares of a level: `area` for the tool's centre, `material` the stock, `air` where it
    /// may come down.
    #[allow(clippy::too_many_arguments)]
    fn new(
        kernel: &'a K,
        area: &'a [Region2],
        material: &'a [Region2],
        air: &[Region2],
        r: f64,
        ae: f64,
        gap: f64,
        stop: Stop,
    ) -> Result<Level<'a, K>, ToolpathError> {
        let Some((low, wide, size)) = laid_out(area, r, ae) else { return Err(ToolpathError::NoGeometry) };
        let sq = Squares { size, low, nx: (wide.x / size) as usize + 2, ny: (wide.y / size) as usize + 2 };
        stop.check()?;
        let n = sq.nx * sq.ny;
        let mut marks = Marks(vec![0; n]);
        sq.fill(area, &mut marks, MAY);
        sq.near_sides(area, KEEP_IN + size, &mut marks, SIDE);
        sq.fill(material, &mut marks, SOLID);
        sq.near_sides(material, size, &mut marks, EDGE);
        sq.fill(air, &mut marks, AIR);
        // Stock no tool can get at is none of its work.
        // (All of a square, seen as closely as slivers are looked for; along the walls the walls are asked.)
        let whole = r - std::f64::consts::FRAC_1_SQRT_2 * (size + LOOK) - 0.05 * size;
        marks.set_by_distance(&sq, (MAY, false), whole, true, WITHIN);
        marks.set_by_distance(&sq, (MAY, false), r - size, true, LEFT);
        // Open the area by a disc: what no disc reaches is tight.
        let disc = TIGHT * r + 0.5 * size;
        marks.set_by_distance(&sq, (MAY, true), disc, false, FOR_NOW);
        let bend = TIGHT * r + BEND * r;
        marks.set_by_distance(&sq, (FOR_NOW, false), bend, false, TIGHT_THERE);
        for m in &mut marks.0 {
            for (what, needs) in [(LEFT, SOLID), (TIGHT_THERE, MAY)] {
                if *m & needs == 0 {
                    *m &= !what;
                }
            }
        }
        let mut room_sides = SegGrid::new(r);
        for s in area.iter().flat_map(|g| g.loops()).flat_map(|l| &l.segs) {
            room_sides.push(*s);
        }
        let far = r + gap + 3.0 * size;
        let mut standing = vec![0; sq.nx.div_ceil(BLOCK) * sq.ny.div_ceil(BLOCK)];
        for (k, _) in marks.0.iter().enumerate().filter(|(_, m)| **m & (SOLID | EDGE) != 0) {
            standing[sq.block(k)] += 1;
        }
        Ok(Level {
            kernel,
            room: area.iter().map(Places::new).collect(),
            room_sides,
            stock: material.iter().map(Places::new).collect(),
            r,
            gap,
            marks,
            off: vec![0; n],
            whole: vec![Some(0); sq.nx.div_ceil(TILE) * sq.ny.div_ceil(TILE)],
            steps_off: [r - SLACK * size, r + size, r + gap + size, far].map(|d| ((d.max(0.0) / size) * (d.max(0.0) / size)).ceil() as usize),
            ray: (std::f64::consts::PI / RAYS as f64).det_sin_cos(),
            taken: 0,
            crumb: ae * r,
            standing,
            far,
            been: Been::new(low, low + wide, r / 3.0),
            steps: Vec::new(),
            held_back: false,
            last: None,
            front: Default::default(),
            looked: 0,
            by: Default::default(),
            asked: 0,
            gone: vec![false; sq.nx.div_ceil(TILE) * sq.ny.div_ceil(TILE)],
            taken_at: vec![0; sq.nx.div_ceil(TILE) * sq.ny.div_ceil(TILE)],
            sq,
        })
    }
}

impl<'a, K: Regions> Level<'a, K> {
    /// Keeps the tool's centre in `area` from here on. What lies in its outermost `slack` of reach is
    /// left for later.
    fn keep_in(&mut self, area: &'a [Region2], slack: f64) {
        self.by.clear();
        for m in &mut self.marks.0 {
            *m &= !(MAY | SIDE);
        }
        self.sq.fill(area, &mut self.marks, MAY);
        self.sq.near_sides(area, KEEP_IN + self.sq.size, &mut self.marks, SIDE);
        let (r, size) = (self.r, self.sq.size);
        self.marks.set_by_distance(&self.sq, (MAY, false), r - size - slack, true, FOR_NOW);
        for m in &mut self.marks.0 {
            if *m & (LEFT | LATER) != 0 {
                *m = *m & !(LEFT | LATER) | if *m & FOR_NOW != 0 { LEFT } else { LATER };
            }
        }
        self.room = area.iter().map(Places::new).collect();
        self.room_sides = SegGrid::new(self.r);
        for s in area.iter().flat_map(|g| g.loops()).flat_map(|l| &l.segs) {
            self.room_sides.push(*s);
        }
        self.refresh_all();
    }

    /// Whether the tool's centre may stand at `p`, `keep` inside the area's sides.
    fn may_stand(&self, p: Vec2, keep: f64) -> Result<bool, ToolpathError> {
        if self.marks.0[self.sq.of(p)] & (MAY | SIDE) == MAY {
            return Ok(true);
        }
        let mut inside = false;
        for g in &self.room {
            inside |= g.place(self.kernel, p)? != RegionPlace::Outside;
        }
        Ok(inside && (keep <= 0.0 || self.room_sides.near(p, keep).is_empty()))
    }

    /// Whether so much stock is left to cut under the area's piece `i` that it is worth coming down
    /// into it: more than `least` (mm²) of its squares near it.
    fn stands_in(&self, i: usize, least: f64, touching: bool) -> bool {
        let in_piece = |k: &usize| {
            self.marks.has(*k, MAY)
                && (if touching { self.marks.has(*k, LEFT) } else { self.off[*k] < CLEAR })
                && self.room.get(i).is_some_and(|g| g.around(self.sq.at(*k)) != 0)
        };
        let most = (least / (self.sq.size * self.sq.size)) as usize;
        (0..self.off.len()).filter(in_piece).nth(most).is_some()
    }

    fn stands(&self, p: Vec2) -> Result<bool, ToolpathError> {
        self.stands_by(p, self.r)
    }

    /// Whether stock stands at `p`, where its square alone tells.
    fn plainly(&self, p: Vec2) -> Option<bool> {
        let m = self.marks.0[self.sq.of(p)];
        if m & CUT != 0 || m & (SOLID | EDGE) == 0 { Some(false) } else { (m & (EDGE | TOUCHED) == 0).then_some(true) }
    }

    /// Whether stock stands at `p` after a tool of radius `r` has been where this one was.
    fn stands_by(&self, p: Vec2, r: f64) -> Result<bool, ToolpathError> {
        let k = self.sq.of(p);
        if self.marks.has(k, CUT) || !self.marks.has(k, EDGE | SOLID) {
            return Ok(false);
        }
        if self.marks.has(k, EDGE) {
            let mut inside = false;
            for g in &self.stock {
                inside |= g.place(self.kernel, p)? == RegionPlace::Inside;
            }
            if !inside {
                return Ok(false);
            }
        }
        Ok(!self.marks.has(k, TOUCHED) || self.been.within(p, r).is_none())
    }

    /// Whether no stock at all, not a sliver either, stands within `d` of `p`; or, `roughly`, in no
    /// block of squares that near.
    fn open(&self, p: Vec2, d: f64, roughly: bool) -> bool {
        let sq = &self.sq;
        let [i0, j0, i1, j1] = sq.window(p, p, d + sq.size);
        let near = d + std::f64::consts::FRAC_1_SQRT_2 * sq.size;
        let wide = sq.nx.div_ceil(BLOCK);
        (j0 / BLOCK..=j1 / BLOCK).all(|y| {
            (i0 / BLOCK..=i1 / BLOCK).filter(|x| self.standing[y * wide + x] != 0).all(|x| {
                !roughly
                    && (j0.max(y * BLOCK)..=j1.min((y + 1) * BLOCK - 1)).all(|j| {
                        (i0.max(x * BLOCK)..=i1.min((x + 1) * BLOCK - 1)).all(|i| {
                            let k = j * sq.nx + i;
                            !self.marks.has(k, SOLID | EDGE) || self.marks.has(k, CUT) || sq.at(k).dist(p) > near
                        })
                    })
            })
        })
    }

    /// A link along `points` from here on: its lines and arcs, and where nothing stands near it.
    fn linked(&self, points: Vec<Vec2>, lifted: bool) -> (Run, Vec<Seg2>) {
        let mut segs = without_crumbs(self, points.windows(2).map(|w| Seg2::Line { a: w[0], b: w[1] }).collect());
        segs.retain(|s| s.length() > SHORTEST);
        let open = segs.iter().flat_map(|s| sampled(s, self.r).map(|t| self.open(s.point_at(t), self.r + self.gap, false))).collect();
        (Run { link: true, lifted, down: None, points, open }, segs)
    }

    /// How much of the front half of the tool's edge is in stock at `at`, going along `way`.
    fn bite(&self, at: Vec2, way: Vec2) -> Result<f64, ToolpathError> {
        let step = std::f64::consts::PI / RAYS as f64;
        let (sin, cos) = self.ray;
        // A hair inside, so that an edge the tool runs along is not counted.
        let r = self.r * 0.9999;
        let mut rays = [Vec2::new(way.y, -way.x); RAYS + 1];
        for i in 0..RAYS {
            rays[i + 1] = Vec2::new(rays[i].x * cos - rays[i].y * sin, rays[i].x * sin + rays[i].y * cos);
        }
        // What the squares alone tell; between two rays in stock a few apart no cut floor hides, as
        // the tool that cut it is as wide as this one.
        let mut told = [None; RAYS + 1];
        for (t, u) in told.iter_mut().zip(&rays) {
            *t = self.plainly(at + *u * r);
        }
        let asked = |t: Option<bool>, u: Vec2| t.map_or_else(|| self.stands(at + u * r), Ok);
        const APART: usize = 4;
        for i in (0..=RAYS).step_by(APART) {
            told[i] = Some(asked(told[i], rays[i])?);
            if i > 0 {
                let both = told[i - APART] == Some(true) && told[i] == Some(true);
                for j in i - APART + 1..i {
                    told[j] = Some(if both { told[j].unwrap_or(true) } else { asked(told[j], rays[j])? });
                }
            }
        }
        let mut sum = 0.0;
        for i in 0..RAYS {
            sum += step
                * match (told[i], told[i + 1]) {
                    (Some(true), Some(true)) => 1.0,
                    (Some(true), _) => self.edge_between(at, r, rays[i], rays[i + 1])?,
                    (_, Some(true)) => self.edge_between(at, r, rays[i + 1], rays[i])?,
                    _ => 0.0,
                };
        }
        Ok(sum)
    }

    /// How much of the way from `on` to `off`, two near rays of a tool of radius `r` at `at`, stock
    /// stands: it does at `on`, not at `off`.
    fn edge_between(&self, at: Vec2, r: f64, on: Vec2, off: Vec2) -> Result<f64, ToolpathError> {
        let cross = |a: Vec2, b: Vec2| a.x * b.y - a.y * b.x;
        let wide = cross(on, off);
        // From the ray in cut floor to where the place that cut it reaches no farther; there another
        // may have, and so on, until a hair more is all it brings.
        let (mut u, mut end) = (off, 1.0);
        for _ in 0..8 {
            let Some(q) = self.been.within(at + u * r, self.r) else {
                if end < 1.0 && self.stands(at + u * r)? {
                    return Ok(end);
                }
                break;
            };
            let v = at - q;
            let len = v.length().max(TOL);
            let along = (self.r * self.r - r * r - len * len) / (2.0 * r * len);
            let up = 1.0 - along * along;
            if up <= 0.0 {
                break;
            }
            // The end of what it cut that lies toward `on`.
            let (x, y) = (v * (along / len), Vec2::new(-v.y, v.x) * (up.sqrt() / len));
            let share = |u: Vec2| cross(on, u) / wide;
            let ends = [x + y, x - y].into_iter().filter(|e| e.dot(on) > 0.0 && share(*e) < end);
            let Some(next) = ends.max_by(|a, b| share(*a).total_cmp(&share(*b))) else { break };
            let was = end;
            end = share(next);
            if end <= 0.0 {
                break;
            }
            if was < 1.0 && was - end < 0.004 {
                return Ok(end);
            }
            u = next + (on - off) * 1e-4;
            u = u * (1.0 / u.length());
        }
        // Not the edge of cut floor, or too many cuts met there.
        let (mut a, mut b) = (0.0, 1.0);
        for _ in 0..8 {
            let m = 0.5 * (a + b);
            let u = on * (1.0 - m) + off * m;
            if self.stands(at + u * (r / u.length()))? { a = m } else { b = m }
        }
        Ok(a)
    }

    /// The tool has been at `c`.
    fn mark(&mut self, c: Vec2) {
        self.been.add(c);
        let mut were = Vec::with_capacity(256);
        let near = 0.75 * self.sq.size;
        let [i0, j0, i1, j1] = self.sq.window(c, c, self.r + near);
        let r2 = [self.r - near, self.r, self.r + near].map(|r| r * r);
        // What the step before cut wholly needs no look: only the rim ahead of it is new.
        let before = self.last.replace(c);
        let (blocks, tiles) = (self.sq.nx.div_ceil(BLOCK), self.sq.nx.div_ceil(TILE));
        for j in j0..=j1 {
            let y = self.sq.low.y + j as f64 * self.sq.size;
            // The row's stretch the tool reaches, a square over; the window's corners are out of it.
            let half = r2[2] - (y - c.y) * (y - c.y);
            if half < 0.0 {
                continue;
            }
            let (half, mid) = (half.sqrt() / self.sq.size + 1.0, (c.x - self.sq.low.x) / self.sq.size);
            let (i0, i1) = (i0.max((mid - half).max(0.0) as usize), i1.min((mid + half).max(0.0) as usize));
            let done = before.and_then(|b| {
                let up = y - b.y;
                let half = (r2[0] - up * up).sqrt() / self.sq.size - 1.0;
                let mid = (b.x - self.sq.low.x) / self.sq.size;
                (half > 1.0).then(|| ((mid - half).ceil().max(0.0) as usize, (mid + half).floor().max(0.0) as usize))
            });
            let (gap, on) = done.map_or((i1 + 1, i1 + 1), |(a, b)| (a.clamp(i0, i1 + 1), (b + 1).clamp(i0, i1 + 1)));
            for i in (i0..gap).chain(on.max(gap)..i1 + 1) {
                let k = j * self.sq.nx + i;
                let was = self.marks.0[k];
                if was & CUT != 0 {
                    continue;
                }
                let to = Vec2::new(self.sq.low.x + i as f64 * self.sq.size, y) - c;
                let d2 = to.dot(to);
                if d2 <= r2[2] {
                    let mut now = was | TOUCHED;
                    if d2 <= r2[0] {
                        now |= CUT;
                        self.standing[j / BLOCK * blocks + i / BLOCK] -= u16::from(was & (SOLID | EDGE) != 0);
                    }
                    if was & (LEFT | LATER) != 0 && d2 <= if was & SLIVER != 0 { r2[0] } else { r2[1] } {
                        now &= !(LEFT | LATER);
                        self.taken += 1;
                        self.taken_at[j / TILE * tiles + i / TILE] = self.asked;
                        self.gone[j / TILE * tiles + i / TILE] = true;
                    }
                    if was != now {
                        were.push((k as u32, was));
                        self.marks.0[k] = now;
                    }
                }
            }
        }
        // A pass keeps all of its steps, and most change few squares.
        were.shrink_to_fit();
        self.steps.push((c, were));
    }

    /// Takes back all but the first `keep` steps marked since [`Level::steps`] was emptied.
    fn unmark(&mut self, keep: usize) {
        while self.steps.len() > keep {
            let Some((c, were)) = self.steps.pop() else { break };
            self.been.drop_last(c);
            self.last = None;
            for (k, was) in were {
                let k = k as usize;
                self.taken -= usize::from(was & (LEFT | LATER) != 0 && !self.marks.has(k, LEFT | LATER));
                self.standing[self.sq.block(k)] += u16::from(self.marks.has(k, CUT) && was & CUT == 0 && was & (SOLID | EDGE) != 0);
                self.marks.0[k] = was;
            }
        }
    }

    /// Looks closely at every square that is not wholly cut though its middle is: slivers between
    /// passes, thinner than a square. A square is cut only where each of the places looked at is, by
    /// a tool half the way between two of them smaller. Whether any were found.
    fn look_for_slivers(&mut self, stop: Stop) -> Result<bool, ToolpathError> {
        self.by.clear();
        let sides = (self.sq.size / LOOK).ceil().max(1.0) as usize;
        let apart = self.sq.size / sides as f64;
        let r = self.r - std::f64::consts::FRAC_1_SQRT_2 * apart;
        let mut found = false;
        for k in 0..self.off.len() {
            let m = self.marks.0[k];
            if m & (LEFT | SLIVER | CUT) != 0 || m & (TOUCHED | WITHIN) != TOUCHED | WITHIN || m & (SOLID | EDGE) == 0 {
                continue;
            }
            stop.check()?;
            let part = |i: usize| (i as f64 + 0.5) * apart - 0.5 * self.sq.size;
            for i in 0..sides * sides {
                let p = self.sq.at(k) + Vec2::new(part(i % sides), part(i / sides));
                if self.stands_by(p, r)? {
                    self.marks.0[k] |= LEFT | SLIVER;
                    found = true;
                    break;
                }
            }
        }
        Ok(found)
    }

    /// The tool has been along `segs`.
    fn mark_along(&mut self, segs: &[Seg2]) {
        for s in segs {
            let n = (s.length() / (STEP * self.r)).ceil().max(1.0) as usize;
            for i in 0..=n {
                self.mark(s.point_at(i as f64 / n as f64));
            }
        }
        self.steps.clear();
    }

    /// The way from `at` over cut floor to beside the squares `group`, and the cut from there that
    /// takes them.
    fn over_sliver(&mut self, group: &[usize], at: Option<Vec2>) -> Result<Option<(Vec<Vec2>, bool, Vec<Seg2>)>, ToolpathError> {
        let n = group.len().max(1) as f64;
        let mid = group.iter().fold(Vec2::new(0.0, 0.0), |m, k| m + self.sq.at(*k)) * (1.0 / n);
        let wide = group.iter().map(|k| self.sq.at(*k).dist(mid)).fold(0.0, f64::max) + 0.75 * self.sq.size;
        if wide > 0.5 * self.r {
            return Ok(None);
        }
        let near = self.r + 4.0 * self.sq.size + wide;
        let Some((link, lifted)) = self.over_to(at, mid, near)? else { return Ok(None) };
        let Some(&from) = link.last() else { return Ok(None) };
        let Some(u) = (mid - from).normalized() else { return Ok(None) };
        let to = from + u * (from.dist(mid) - self.r + wide).max(self.sq.size);
        let steps = (from.dist(to) / self.sq.size).ceil().max(1.0) as usize;
        for i in 1..=steps {
            if !self.may_stand(from + (to - from) * (i as f64 / steps as f64), 0.0)? {
                return Ok(None);
            }
        }
        Ok(Some((link, lifted, vec![Seg2::Line { a: from, b: to }])))
    }

    /// The way from `at` to an end of a long thin strip, the squares `group`, and a cut down its
    /// middle. `None` for a short one, or where the tool can't run along it.
    fn along_sliver(&mut self, group: &[usize], at: Option<Vec2>) -> Result<Option<(Vec<Vec2>, bool, Vec<Seg2>)>, ToolpathError> {
        let (Some(at), Some(&first)) = (at, group.first()) else { return Ok(None) };
        // How many squares along each is, from one end: the farthest from anywhere is an end.
        let ours: std::collections::HashSet<usize> = group.iter().copied().collect();
        let steps_from = |k: usize| {
            let mut seen = std::collections::HashSet::from([k]);
            let mut out = vec![(k, 0usize)];
            let mut next = 0;
            while let Some(&(k, d)) = out.get(next) {
                next += 1;
                out.extend(self.sq.beside(k).filter(|n| ours.contains(n) && seen.insert(*n)).map(|n| (n, d + 1)));
            }
            out
        };
        let end = steps_from(first).last().map_or(first, |e| e.0);
        let along = steps_from(end);
        let each = (0.5 * self.r / self.sq.size).ceil().max(1.0) as usize;
        let count = along.last().map_or(0, |a| a.1) / each + 1;
        if count < 2 {
            return Ok(None);
        }
        let mut sums = vec![(Vec2::new(0.0, 0.0), 0.0); count];
        for (k, d) in &along {
            let s = &mut sums[d / each];
            *s = (s.0 + self.sq.at(*k), s.1 + 1.0);
        }
        let mut middle: Vec<Vec2> = std::iter::once(self.sq.at(end)).chain(sums.iter().map(|s| s.0 * (1.0 / s.1))).collect();
        middle.extend(along.last().map(|a| self.sq.at(a.0)));
        if middle[0].dist(at) > middle[middle.len() - 1].dist(at) {
            middle.reverse();
        }
        for w in middle.windows(2) {
            let n = (w[0].dist(w[1]) / self.sq.size).ceil().max(1.0) as usize;
            for i in 0..=n {
                if !self.may_stand(w[0] + (w[1] - w[0]) * (i as f64 / n as f64), 0.0)? {
                    return Ok(None);
                }
            }
        }
        let (start, near) = (middle[0], self.r + 4.0 * self.sq.size);
        let Some((link, lifted)) = self.over_to(Some(at), start, near)? else { return Ok(None) };
        let Some(&from) = link.last() else { return Ok(None) };
        let n = (from.dist(start) / self.sq.size).ceil().max(1.0) as usize;
        for i in 0..=n {
            if !self.may_stand(from + (start - from) * (i as f64 / n as f64), 0.0)? {
                return Ok(None);
            }
        }
        let points: Vec<Vec2> = std::iter::once(from).chain(middle).collect();
        Ok(Some((link, lifted, points.windows(2).filter(|w| w[0].dist(w[1]) > TOL).map(|w| Seg2::Line { a: w[0], b: w[1] }).collect())))
    }

    /// Brings [`Level::off`] up to date after a pass along `points`.
    fn refresh_along(&mut self, points: &[Vec2]) {
        let (nx, ny) = (self.sq.nx.div_ceil(TILE), self.sq.ny.div_ceil(TILE));
        let mut by = vec![false; nx * ny];
        // Places half a tile apart are close enough together.
        let apart = 0.5 * TILE as f64 * self.sq.size;
        let mut last: Option<Vec2> = None;
        for (i, p) in points.iter().enumerate() {
            if i + 1 < points.len() && last.is_some_and(|l| l.dist(*p) < apart) {
                continue;
            }
            last = Some(*p);
            let [i0, j0, i1, j1] = self.sq.window(*p, *p, self.r + self.far + apart);
            for j in j0 / TILE..=j1 / TILE {
                by[j * nx + i0 / TILE..=j * nx + i1 / TILE].fill(true);
            }
        }
        for t in self.refresh(&by, true) {
            let (i, j) = (t % nx * TILE, t / nx * TILE);
            self.front_in([i.saturating_sub(1), j.saturating_sub(1), (i + TILE).min(self.sq.nx - 1), (j + TILE).min(self.sq.ny - 1)]);
        }
    }

    /// Brings [`Level::off`] up to date everywhere.
    fn refresh_all(&mut self) {
        self.off.fill(0);
        self.whole.fill(Some(0));
        let tiles = self.sq.nx.div_ceil(TILE) * self.sq.ny.div_ceil(TILE);
        self.refresh(&vec![true; tiles], false);
        self.front_in([0, 0, self.sq.nx - 1, self.sq.ny - 1]);
    }

    /// Brings [`Level::off`] up to date in the tiles `by`, where stock was only taken since they were
    /// last; the ones where the tool stands clear in other squares than before.
    fn refresh(&mut self, by: &[bool], only: bool) -> Vec<usize> {
        let (nx, ny) = (self.sq.nx, self.sq.ny);
        let tx = nx.div_ceil(TILE);
        let found = self.sq.steps_off(&|k| self.marks.has(k, LEFT), by, &self.steps_off, (&|k| self.off[k], &self.whole), only.then_some(&self.gone));
        self.gone.fill(false);
        let mut changed = Vec::new();
        for (t, now) in found {
            let (x, y) = (t % tx * TILE, t / tx * TILE);
            let one = now[0][0];
            self.whole[t] = now.iter().flatten().all(|n| *n == one).then_some(one);
            let mut other = false;
            for (j, now) in (y..ny).zip(&now) {
                for (i, n) in (x..nx).zip(now) {
                    let was = std::mem::replace(&mut self.off[j * nx + i], *n);
                    other |= (was >= CLEAR) != (*n >= CLEAR);
                }
            }
            if other {
                changed.push(t);
            }
        }
        changed
    }

    /// Whether the tool stands clear of stock in square `k`.
    fn clear(&self, k: usize) -> bool {
        self.marks.has(k, MAY) && self.off[k] >= CLEAR
    }

    /// The next step of a pass standing at `at` and going along `heading`: where to, the heading
    /// there and its bite. It turns right, into the stock, by at most `right` and as far as the
    /// load allows, or left, off it, as tightly as a pass may, or tighter where the area's edge
    /// does. `None` where the area lets it nowhere. `guess` is the heading tried first.
    fn next(&self, at: Vec2, heading: f64, right: f64, guess: f64, hold: Hold, s: f64) -> Result<Option<(Vec2, f64, f64)>, ToolpathError> {
        let to = |h: f64| at + Vec2::from_angle(h) * s;
        let (mut a, mut b) = (heading - right, heading + s / hold.bend);
        if !self.may_stand(to(a), KEEP_IN)? {
            loop {
                if a > heading + 2.6 {
                    return Ok(None);
                }
                a += 0.05;
                if self.may_stand(to(a), KEEP_IN)? {
                    break;
                }
            }
            let mut out = a - 0.05;
            for _ in 0..12 {
                let m = 0.5 * (out + a);
                if self.may_stand(to(m), KEEP_IN)? { a = m } else { out = m }
            }
            b = b.max(a);
        }
        // At a light load, where it curves into the stock, the bite is along the curve and not along
        // the step: half a step's turn farther round, which is a tenth of that load.
        let lean = if hold.aim < LIGHT { 0.5 * (guess - heading).min(0.0) } else { 0.0 };
        let bite = |h: f64| {
            let way = Vec2::from_angle(h);
            self.bite(at + way * s, if lean == 0.0 { way } else { Vec2::from_angle(h + lean) })
        };
        // Mostly the turn goes on as it was.
        let tried = if guess > a && guess < b { Some(bite(guess)?) } else { None };
        if let Some(t) = tried.filter(|t| *t <= hold.aim && hold.aim - t <= AIM_WITHIN * hold.aim) {
            return Ok(Some((to(guess), guess, t)));
        }
        let mut over = match tried {
            Some(t) if t > hold.aim => {
                a = guess;
                t
            }
            _ => bite(a)?,
        };
        if over <= hold.aim {
            return Ok(Some((to(a), a, over)));
        }
        let mut took = match tried {
            Some(t) if t <= hold.aim => {
                b = guess;
                t
            }
            _ => bite(b)?,
        };
        if took <= hold.aim {
            // Between the two, where a straight line has the bite a hair under the load.
            let want = hold.aim * (1.0 - 0.5 * AIM_WITHIN);
            for i in 0..12 {
                if hold.aim - took <= AIM_WITHIN * hold.aim || b - a <= 1e-5 {
                    break;
                }
                let share = if i % 3 == 2 { 0.5 } else { ((over - want) / (over - took)).clamp(0.05, 0.95) };
                let m = a + (b - a) * share;
                let t = bite(m)?;
                if t > hold.aim {
                    (a, over) = (m, t);
                } else {
                    (b, took) = (m, t);
                }
            }
        }
        Ok(Some((to(b), b, took)))
    }

    /// How far a pass may turn into the stock as it begins and still come round to run along it
    /// under its most: straight at a long side, the bite is twice what it is along it. The less it
    /// turns in, the longer the wedge it leaves for the next. `None`: not at all.
    fn turn_in(&self, from: Vec2, way: Vec2, hold: Hold) -> Result<Option<f64>, ToolpathError> {
        let steps = (2.0 * TURN_IN * hold.bend / (STEP * self.r)).ceil() as usize;
        'turn: for share in [1.0, 0.8, 0.6, 0.45, 0.3, 0.15, 0.0] {
            let bend = STEP * self.r / hold.bend;
            let (mut at, mut heading) = (from, way.angle());
            let mut turn = 0.0;
            for i in 0..steps {
                let right = if i == 0 { (TURN_IN * share).max(bend) } else { bend };
                let Some((to, h, took)) = self.next(at, heading, right, heading + turn, hold, STEP * self.r)? else { break };
                if took > hold.most {
                    continue 'turn;
                }
                turn = h - heading;
                (at, heading) = (to, h);
            }
            return Ok(Some(TURN_IN * share));
        }
        Ok(None)
    }

    /// A pass from `from`, going along `way` to begin with, stock on its right.
    fn pass(&mut self, from: Vec2, way: Vec2, hold: Hold, stop: Stop, told: &dyn Fn(usize)) -> Result<Vec<Vec2>, ToolpathError> {
        self.stepped(from, way, hold, None, stop, told)
    }

    /// [`Level::pass`]; one that is only `tried` goes no farther than that, and all of it can be
    /// taken back.
    fn stepped(
        &mut self,
        from: Vec2,
        way: Vec2,
        hold: Hold,
        tried: Option<f64>,
        stop: Stop,
        told: &dyn Fn(usize),
    ) -> Result<Vec<Vec2>, ToolpathError> {
        let mut s = STEP * self.r;
        let mut calm = 0;
        let bend = s / hold.bend;
        self.steps.clear();
        self.held_back = false;
        let Some(turn) = self.turn_in(from, way, hold)? else { return Ok(Vec::new()) };
        let mut right = turn.max(bend);
        let (mut at, mut heading) = (from, way.angle());
        let mut out = vec![from];
        let mut kept = 1;
        let (mut idle, mut gone) = (0.0, 0.0);
        let no_bite = side_cut_angle(SKIN.min(self.r), self.r).max(NO_BITE);
        let mut turn = 0.0;
        let mut tight = 0.0;
        loop {
            if out.len() % 64 == 0 {
                stop.check()?;
                told(self.taken);
            }
            // Longer steps where it runs straight, till the next one is no longer like the last.
            let long = LONG_STEP * self.r;
            let mut found = None;
            if calm >= 4 {
                found = self.next(at, heading, long / hold.bend, heading + turn * long / s, hold, long)?;
                found = found.filter(|(_, h, took)| (h - heading).abs() < CALM * LONG_STEP && *took > 0.5 * hold.aim && *took <= hold.most);
            }
            let step = if found.is_some() { long } else { STEP * self.r };
            if found.is_none() {
                found = self.next(at, heading, right, heading + turn * step / s, hold, step)?;
            }
            s = step;
            let Some((to, h, took)) = found else { break };
            calm = if (h - heading).abs() * self.r < CALM * s && took > NO_BITE { calm + 1 } else { 0 };
            right = bend;
            self.held_back = took > hold.most;
            if self.held_back || !self.may_stand(to, 0.0)? {
                break;
            }
            turn = h - heading;
            (at, heading) = (to, h);
            // Turning in as tightly as it can and still under the load: off the end of the stock, or
            // round a corner of it. Farther round than the sharpest corner it only circles there.
            tight = if turn < -0.9 * s / hold.bend && took < 0.9 * hold.aim { tight - turn } else { 0.0 };
            if tight > MOST_ROUND {
                break;
            }
            self.mark(at);
            out.push(at);
            gone += s;
            if took < no_bite {
                idle += s;
                if idle > 0.6 * self.r {
                    break;
                }
            } else {
                idle = 0.0;
            }
            if took > no_bite {
                kept = out.len();
                if tried.is_some_and(|enough| gone >= enough) {
                    break;
                }
            }
        }
        // The first point is where it begins, not a step. The steps kept can still be taken back, all
        // of them: whoever asked for the pass may leave it out.
        self.unmark(kept - 1);
        out.truncate(kept);
        Ok(out)
    }

    /// Where a pass held by `hold` runs along a tight place, longer than any across it: from the start
    /// found there, or from a little farther along the stock where there is no room to turn in.
    fn beside_a_strip(&mut self, (from, way): (usize, Vec2), hold: Hold, stop: Stop) -> Result<Option<(usize, Vec2)>, ToolpathError> {
        let far = |k: usize| self.sq.at(k).dist(self.sq.at(from));
        let mut run = vec![from];
        let mut seen = std::collections::HashSet::from([from]);
        let mut next = 0;
        while let Some(&k) = run.get(next) {
            next += 1;
            run.extend(self.sq.beside(k).filter(|n| self.front.contains_key(n) && far(*n) <= 0.7 * ALONG * self.r && seen.insert(*n)));
        }
        run.sort_by(|a, b| far(*a).total_cmp(&far(*b)).then(a.cmp(b)));
        let mut tries = vec![(from, way)];
        for k in run {
            let apart = |t: &(usize, Vec2)| self.sq.at(t.0).dist(self.sq.at(k)) >= BEND * self.r;
            if let Some((way, _)) = self.front.get(&k).copied().flatten().filter(|_| tries.iter().all(apart)) {
                tries.push((k, way));
            }
        }
        for (k, way) in tries {
            stop.check()?;
            // A hair farther than asked, whatever its steps round to.
            let long = length(&self.pass_undone(self.sq.at(k), way, hold, 1.01 * ALONG * self.r, stop)?);
            if long >= ALONG * self.r {
                return Ok(Some((k, way)));
            }
        }
        Ok(None)
    }

    /// The pass [`Level::pass`] would make, as far as `enough`, with nothing cut.
    fn pass_undone(&mut self, from: Vec2, way: Vec2, hold: Hold, enough: f64, stop: Stop) -> Result<Vec<Vec2>, ToolpathError> {
        let points = self.stepped(from, way, hold, Some(enough), stop, &|_| {});
        self.unmark(0);
        points
    }

    /// Looks again at the squares of `w` for the front: floor the tool stands clear on beside stock.
    fn front_in(&mut self, w: [usize; 4]) {
        self.looked += 1;
        let sq = &self.sq;
        let ahead = |n: usize| self.marks.has(n, MAY) && !self.clear(n);
        let mut now = Vec::new();
        for j in w[1]..=w[3] {
            for i in w[0]..=w[2] {
                let k = j * sq.nx + i;
                let on = self.clear(k) && sq.beside(k).any(ahead);
                if on || self.marks.has(k, FRONT) {
                    now.push((k, on));
                }
            }
        }
        for (k, on) in now {
            self.marks.set(k, FRONT, on);
            if on {
                self.front.insert(k, None);
            } else {
                self.front.remove(&k);
            }
        }
        // Which way the stock runs there, it lying to the right, and whether any front is behind.
        let sq = &self.sq;
        let ahead = |n: usize| self.marks.has(n, MAY) && !self.clear(n);
        let mut found = Vec::new();
        let reach = 5;
        for j in w[1].saturating_sub(reach)..=(w[3] + reach).min(sq.ny - 1) {
            for (&k, _) in self.front.range(j * sq.nx + w[0].saturating_sub(reach)..=j * sq.nx + (w[2] + reach).min(sq.nx - 1)) {
                let p = sq.at(k);
                let mut to = Vec2::new(0.0, 0.0);
                let [i0, j0, i1, j1] = sq.window(p, p, 3.0 * sq.size);
                for n in (j0..=j1).flat_map(|j| (i0..=i1).map(move |i| (i, j))).map(|(i, j)| j * sq.nx + i).filter(|n| ahead(*n)) {
                    to += sq.at(n) - p;
                }
                let Some(way) = to.normalized().map(|u| Vec2::new(-u.y, u.x)) else { continue };
                let [i0, j0, i1, j1] = sq.window(p, p, 4.0 * sq.size);
                let behind = (j0..=j1).flat_map(|j| (i0..=i1).map(move |i| (i, j))).map(|(i, j)| j * sq.nx + i).any(|n| {
                    let d = sq.at(n) - p;
                    n != k && d.dot(way) < -0.5 * d.length() && self.marks.has(n, FRONT)
                });
                found.push((k, (way, !behind)));
            }
        }
        for (k, f) in found {
            self.front.insert(k, Some(f));
        }
    }

    /// How much stock is left within reach of a tool half as wide again standing in square `k`: how
    /// many of the places looked at.
    fn stock_by(&self, k: usize) -> usize {
        const APART: usize = STOCK_APART;
        let (p, d) = (self.sq.at(k), 1.5 * self.r);
        let [i0, j0, i1, j1] = self.sq.window(p, p, d);
        if let Some(&(n, asked)) = self.by.get(&k) {
            let tiles = self.sq.nx.div_ceil(TILE);
            // None was taken near it since.
            if (j0 / TILE..=j1 / TILE).all(|j| self.taken_at[j * tiles + i0 / TILE..=j * tiles + i1 / TILE].iter().all(|t| *t < asked)) {
                return n;
            }
        }
        let looked = (j0..=j1).step_by(APART).flat_map(|j| (i0..=i1).step_by(APART).map(move |i| j * self.sq.nx + i));
        looked.filter(|n| self.marks.has(*n, LEFT) && self.sq.at(*n).dist(p) <= d).count()
    }

    /// Whether more than a crumb (or that `share` of one) stands within reach of a tool in square `k`.
    fn much_by(&self, k: usize, share: f64) -> bool {
        self.stock_by(k) > self.few(share)
    }

    /// The most places [`Level::stock_by`] may count for no more than that `share` of a crumb.
    fn few(&self, share: f64) -> usize {
        (share * self.crumb / ((STOCK_APART * STOCK_APART) as f64 * self.sq.size * self.sq.size)) as usize
    }

    /// Which of the squares `run` has most stock by it ([`Level::stock_by`]), the first of those that
    /// have as much. Only the squares that may still have most are looked at again, and none that has no
    /// more than `least` ([`Level::few`]).
    fn most_stock(&mut self, run: &[usize], least: usize) -> Option<usize> {
        const AT_ONCE: usize = 32;
        let most_of = |by: &std::collections::HashMap<usize, (usize, u32)>, i: usize| by.get(&run[i]).map_or(usize::MAX, |b| b.0);
        let mut order: Vec<usize> = (0..run.len()).collect();
        order.sort_by_cached_key(|i| (Reverse(most_of(&self.by, *i)), *i));
        let new = order.iter().take_while(|i| most_of(&self.by, **i) == usize::MAX).count();
        let mut most: Option<(usize, usize)> = None;
        let mut next = 0;
        while next < order.len() {
            let these = &order[next..order.len().min(next.max(new) + AT_ONCE)];
            // The rest have less, or as much and come later in `run`.
            let done = |i: usize| {
                let n = most_of(&self.by, i);
                n <= least && least > 0 || most.is_some_and(|m| n < m.0 || n == m.0 && i > m.1)
            };
            if these.first().is_some_and(|i| done(*i)) {
                break;
            }
            next += these.len();
            let found = solidcraft_cam_par::map(these.len(), |j| self.stock_by(run[these[j]]));
            for (&i, n) in these.iter().zip(found) {
                self.by.insert(run[i], (n, self.asked));
                if most.is_none_or(|(m, at)| n > m || n == m && i < at) {
                    most = Some((n, i));
                }
            }
        }
        most.map(|m| m.1)
    }

    /// Where passes can begin: per stretch of the front, its end the stock lies ahead of on the
    /// right, and the way along the stock there. All the way round an island or a hole: where
    /// most stock lies.
    fn starts(&mut self, elsewhere: Option<&[usize]>) -> Vec<(usize, Vec2)> {
        let mut seen = std::collections::HashSet::new();
        let mut out = Vec::new();
        self.asked += 1;
        let keys: Vec<usize> = self.front.keys().copied().collect();
        for k0 in keys {
            if !seen.insert(k0) {
                continue;
            }
            let mut run = vec![k0];
            let mut next = 0;
            while let Some(&k) = run.get(next) {
                next += 1;
                run.extend(self.sq.beside(k).filter(|n| self.front.contains_key(n) && seen.insert(*n)));
            }
            if run.len() < 2 {
                continue;
            }
            let run: Vec<(usize, Vec2, bool)> =
                run.iter().filter_map(|k| self.front.get(k).copied().flatten().map(|(way, first)| (*k, way, first))).collect();
            let before = out.len();
            out.extend(run.iter().filter(|f| f.2).map(|f| (f.0, f.1)));
            if out.len() == before {
                // Not at a corner of the stock, which a pass would go straight over.
                let most = self.most_stock(&run.iter().map(|f| f.0).collect::<Vec<_>>(), 0);
                out.extend(most.map(|i| (run[i].0, run[i].1)));
            }
            // Tried in vain: where most stock lies farther along, more than a crumb of it.
            if let Some(tried) = elsewhere {
                let far = |k: usize, d: f64| tried.iter().all(|t| self.sq.at(*t).dist(self.sq.at(k)) >= d);
                if out[before..].iter().all(|s| !far(s.0, 2.5 * self.sq.size)) {
                    let run: Vec<_> = run.iter().filter(|f| far(f.0, self.r)).collect();
                    let share = (0.25_f64).max(ELSEWHERE * self.r * self.r / self.crumb);
                    let most = self.most_stock(&run.iter().map(|f| f.0).collect::<Vec<_>>(), self.few(share));
                    out.extend(most.map(|i| (run[i].0, run[i].1)).filter(|s| self.much_by(s.0, share)));
                }
            }
        }
        out
    }

    /// The shortest way over floor the tool stands clear on, from `from` to the nearest square that
    /// `there` takes, up to `most` off: the squares in turn, that one last. It takes none farther
    /// than `aims.1` from every place of `aims.0`, which are looked for first; with none, all round.
    fn way(&self, from: Vec2, most: f64, aims: (&[Vec2], f64), there: &dyn Fn(&Squares, usize) -> bool) -> Option<Vec<usize>> {
        // All round, or where wide strides find none: square by square.
        let strides = if aims.0.is_empty() { None } else { self.way_by(true, from, most, aims, there) };
        strides.or_else(|| self.way_by(false, from, most, aims, there))
    }

    /// [`Level::way`], and with `strides` [`STRIDE`] squares at a time where the floor is open: on the
    /// lines that far apart there, the squares between only leading to them.
    fn way_by(&self, strides: bool, from: Vec2, most: f64, aims: (&[Vec2], f64), there: &dyn Fn(&Squares, usize) -> bool) -> Option<Vec<usize>> {
        let sq = &self.sq;
        let mut open_ends = BinaryHeap::new();
        let micro = |d: f64| (d * 1e6) as u64;
        // How much farther it is at the least: from square to square, straight and slantwise.
        let by_squares = |p: Vec2, a: Vec2| {
            let (x, y) = ((a.x - p.x).abs(), (a.y - p.y).abs());
            x.max(y) + (std::f64::consts::SQRT_2 - 1.0) * x.min(y)
        };
        // A rough edge has hundreds of places to begin at: each tile asks only those that may be the
        // nearest to a square of it.
        let tx = sq.nx.div_ceil(TILE);
        let near_tile: Vec<std::cell::OnceCell<Vec<Vec2>>> = vec![std::cell::OnceCell::new(); tx * sq.ny.div_ceil(TILE)];
        let half = 0.5 * (TILE - 1) as f64 * sq.size;
        let about = |t: usize| {
            let middle = sq.at(t / tx * TILE * sq.nx + t % tx * TILE) + Vec2::new(half, half);
            let nearest = aims.0.iter().map(|a| by_squares(middle, *a)).fold(f64::INFINITY, f64::min);
            let most = nearest + 2.0 * std::f64::consts::SQRT_2 * half + 1e-9;
            aims.0.iter().copied().filter(|a| by_squares(middle, *a) <= most).collect()
        };
        let ahead = |k: usize| {
            let p = sq.at(k);
            let t = k / sq.nx / TILE * tx + k % sq.nx / TILE;
            let near = near_tile[t].get_or_init(|| about(t)).iter().map(|a| by_squares(p, *a)).fold(f64::INFINITY, f64::min);
            // A slant is at most 1.083 times as far by squares.
            if aims.0.is_empty() { 0.0 } else { (near - 1.083 * aims.1).max(0.0) }
        };
        let first = sq.of(from);
        let mut back = WayBack::new(self.off.len());
        let mut end = None;
        back.set(first, (0.0, u32::MAX));
        open_ends.push((Reverse(micro(ahead(first))), 0, first));
        // Of two as good, the one nearer its end first.
        while let Some((Reverse(w), _, k)) = open_ends.pop() {
            let d = back.get(k).0;
            let whole = d + ahead(k);
            if w > micro(whole) {
                continue;
            }
            if whole > most {
                break;
            }
            if there(sq, k) {
                end = Some(k);
                break;
            }
            let (x, y) = (k % sq.nx, k / sq.nx);
            let open = strides && self.off[k] >= FAR_OFF && ahead(k) > 2.0 * STRIDE as f64 * sq.size;
            let on = [x % STRIDE == 0, y % STRIDE == 0];
            // By an edge of the area the squares between lead everywhere too.
            let any = !open || on != [true; 2] && sq.beside(k).any(|n| !self.clear(n));
            for (i, j) in Squares::ROUND {
                if !any && on != [true; 2] && (on[0] != (i == 0) || on[1] != (j == 0)) {
                    continue;
                }
                let step = |n: usize| {
                    let (x, y) = (x as i64 + i * n as i64, y as i64 + j * n as i64);
                    (x >= 0 && y >= 0 && x < sq.nx as i64 && y < sq.ny as i64).then_some(y as usize * sq.nx + x as usize).filter(|n| self.clear(*n))
                };
                let far = if open && on == [true; 2] && (2..=STRIDE).all(|n| step(n).is_some()) { STRIDE } else { 1 };
                let one = if i != 0 && j != 0 { std::f64::consts::SQRT_2 } else { 1.0 } * sq.size;
                let mut to = d;
                let mut last = None;
                for n in 1..=far {
                    last = step(n);
                    let Some(n) = last else { break };
                    // A little farther off the stock and the walls is quicker.
                    to += self.slowness(n) * one;
                }
                if let Some(n) = last
                    && to + 1e-9 < back.get(n).0
                {
                    back.set(n, (to, k as u32));
                    open_ends.push((Reverse(micro(to + ahead(n))), micro(to), n));
                }
            }
        }
        let mut out = Vec::new();
        while let Some(k) = end {
            out.push(k);
            let before = back.get(k).1;
            end = (before != u32::MAX).then_some(before as usize);
        }
        out.reverse();
        (!out.is_empty()).then_some(out)
    }

    /// Down by `start` and over to it: where the tool stands well clear, on floor it has cut or in
    /// the air, and the way from there.
    fn landing(&mut self, start: Vec2) -> Option<Vec<Vec2>> {
        let most = 6.0 * self.r;
        let [i0, j0, i1, j1] = self.sq.window(start, start, most);
        let squares = (j0..=j1).flat_map(|j| (i0..=i1).map(move |i| (i, j))).map(|(i, j)| j * self.sq.nx + i);
        let lands: std::collections::HashSet<usize> = squares.filter(|k| self.off[*k] >= WELL_CLEAR && self.marks.has(*k, AIR | CUT)).collect();
        // On the spot, or far enough off that the way in is no crumb of a move; else anywhere.
        let (own, off) = (self.sq.of(start), 1.2 * CRUMB);
        let w = self
            .way(start, most, (&[], 0.0), &|sq, k| lands.contains(&k) && (k == own || sq.at(k).dist(start) >= off))
            .or_else(|| self.way(start, most, (&[], 0.0), &|_, k| lands.contains(&k)))?;
        Some(w.into_iter().rev().map(|k| self.sq.at(k)).collect())
    }

    /// The way from `at` over cut floor to a square within `near` of `p`; else down by there, and
    /// then `true`.
    fn over_to(&mut self, at: Option<Vec2>, p: Vec2, near: f64) -> Result<Option<(Vec<Vec2>, bool)>, ToolpathError> {
        let there = |sq: &Squares, k: usize| sq.at(k).dist(p) <= near;
        if let Some(at) = at
            && let Some(way) = self.way(at, 40.0 * self.r, (&[p], near), &there)
        {
            let link: Vec<Vec2> = std::iter::once(at).chain(way.iter().skip(1).map(|k| self.sq.at(*k))).collect();
            return Ok(Some((self.pulled(&link)?, false)));
        }
        let Some(k) = self.clear_by(p, near) else { return Ok(None) };
        let Some(link) = self.landing(self.sq.at(k)) else { return Ok(None) };
        Ok(Some((self.pulled(&link)?, true)))
    }

    /// The clear square nearest `p`, no farther than `near`.
    fn clear_by(&self, p: Vec2, near: f64) -> Option<usize> {
        let [i0, j0, i1, j1] = self.sq.window(p, p, near);
        let clear = (j0..=j1).flat_map(|j| (i0..=i1).map(move |i| (i, j))).map(|(i, j)| j * self.sq.nx + i).filter(|k| self.clear(*k));
        let k = clear.min_by(|a, b| self.sq.at(*a).dist(p).total_cmp(&self.sq.at(*b).dist(p)).then(a.cmp(b)))?;
        (self.sq.at(k).dist(p) <= near).then_some(k)
    }

    /// Whether the tool goes straight from `a` to `b` without touching stock or leaving the area.
    fn straight(&self, a: Vec2, b: Vec2, most: f64) -> Result<bool, ToolpathError> {
        let Some(way) = (b - a).normalized() else { return Ok(true) };
        let step = self.sq.size.max(LINK_LOOK * self.r);
        let n = (a.dist(b) / step).ceil().max(1.0) as usize;
        // Up to which place all the floor round about is known to be cut.
        let mut open = 0;
        for i in 1..=n {
            let p = a + (b - a) * (i as f64 / n as f64);
            if i > open && i % 4 == 1 && self.open(p, 2.0 * self.r, true) {
                open = i + (self.r / step) as usize;
            }
            if !self.may_stand(p, 0.0)? || i > open && self.bite(p, way)? > most {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// How much longer a link takes over square `k` than in the open: within its gap of stock or a
    /// wall it runs at the feed of a light cut.
    fn slowness(&self, k: usize) -> f64 {
        let (nx, ny) = (self.sq.nx as i64, self.sq.ny as i64);
        let (x, y) = (k as i64 % nx, k as i64 / nx);
        let n = (self.gap / self.sq.size).ceil() as i64;
        let by_wall = || {
            Squares::ROUND.iter().any(|(i, j)| {
                let (x, y) = (x + i * n, y + j * n);
                x >= 0 && y >= 0 && x < nx && y < ny && !self.marks.has((y * nx + x) as usize, MAY)
            })
        };
        if self.off[k] < IN_THE_OPEN || by_wall() { 2.0 } else { 1.0 }
    }

    /// The squares `way` goes through as few straight legs, none of them slower than what it stands
    /// for: a leg pulled tight against the stock is shorter, and takes longer.
    fn pulled(&self, way: &[Vec2]) -> Result<Vec<Vec2>, ToolpathError> {
        let mut out: Vec<Vec2> = way.first().copied().into_iter().collect();
        let mut takes = vec![0.0; way.len()];
        for i in 1..way.len() {
            takes[i] = takes[i - 1] + self.slowness(self.sq.of(way[i])) * way[i - 1].dist(way[i]);
        }
        let quick = |i: usize, j: usize| {
            let (a, b) = (way[i], way[j]);
            let n = (a.dist(b) / self.sq.size).ceil().max(1.0) as usize;
            let slow: f64 = (1..=n).map(|k| self.slowness(self.sq.of(a + (b - a) * (k as f64 / n as f64)))).sum();
            slow / n as f64 * a.dist(b) <= takes[j] - takes[i] + self.sq.size
        };
        let mut i = 0;
        while i + 1 < way.len() {
            let (mut good, mut hop) = (i + 1, 2);
            while i + hop < way.len() && quick(i, i + hop) && self.straight(way[i], way[i + hop], 0.0)? {
                good = i + hop;
                hop *= 2;
            }
            let mut bad = (i + hop).min(way.len());
            while bad - good > 1 {
                let m = (good + bad) / 2;
                if quick(i, m) && self.straight(way[i], way[m], 0.0)? { good = m } else { bad = m }
            }
            out.push(way[good]);
            i = good;
        }
        // Squares in a row the check would not leap over, and corners a hair apart, as one.
        let mut i = 1;
        while i + 1 < out.len() {
            let (a, b, c) = (out[i - 1], out[i], out[i + 1]);
            let on = (c - a).normalized().is_some_and(|u| ((b - a).dot(u.perp())).abs() < 1e-6 && (b - a).dot(u) > 0.0 && (c - b).dot(u) > 0.0);
            if on || (a.dist(b).min(b.dist(c)) < CRUMB && self.straight(a, c, GRAZE)?) {
                out.remove(i);
                i = i.saturating_sub(1).max(1);
            } else {
                i += 1;
            }
        }
        // A hair of a last leg, up to stock where the pass begins, begins a little sooner.
        if let [.., a, b, c] = out[..]
            && b.dist(c) < CRUMB
            && let (Some(back), Some(on)) = ((a - b).normalized(), (c - b).normalized())
        {
            let short = a.dist(b) <= 3.0 * CRUMB;
            let from = if short { a } else { b + back * (2.0 * CRUMB) };
            if self.straight(from, c, self.bite(c, on)? + GRAZE)? {
                let last = out.len() - 2;
                if short {
                    out.remove(last);
                } else {
                    out[last] = from;
                }
            }
        }
        Ok(out)
    }
}

/// Keeps the fitted lines and arcs of a pass inside the area.
struct InRoom<'b, 'a, K>(&'b Level<'a, K>);

impl<K: Regions> Guard for InRoom<'_, '_, K> {
    fn line(&self, from: [f64; 3], to: [f64; 3]) -> bool {
        let (a, b) = (Vec2::new(from[0], from[1]), Vec2::new(to[0], to[1]));
        let n = (a.dist(b) / (0.5 * self.0.sq.size)).ceil().max(1.0) as usize;
        (1..=n).all(|i| self.0.may_stand(a + (b - a) * (i as f64 / n as f64), 0.0).unwrap_or(false))
    }

    fn arc(&self, from: [f64; 3], arc: &Arc) -> bool {
        arc.points(from, BOW).iter().all(|p| self.0.may_stand(Vec2::new(p[0], p[1]), 0.0).unwrap_or(false))
    }
}

/// How far the middle of an arc from `a` through `b` to `c` lies off the chord `a`..`b`, and that
/// middle.
fn bulge(a: Vec2, b: Vec2, c: Vec2) -> Option<(f64, Vec2)> {
    let (u, v) = (b - a, c - b);
    let side = u.perp().normalized()?;
    // The turn from chord to chord is the arc's sweep over half of each: as much as over the first,
    // were they as long.
    let turn = (u.x * v.y - u.y * v.x).det_atan2(u.dot(v)) * 2.0 * u.length() / (u.length() + v.length()).max(TOL);
    let off = 0.5 * u.length() * (0.25 * turn).det_tan();
    Some((off, a + u * 0.5 - side * off))
}

/// `points` with more of them put in where the steps go round a bend, so that they lie within
/// [`FIT`] of its arc: a step across the tightest bend is too long for an arc to be told from it.
fn rounded<K: Regions>(level: &Level<'_, K>, points: &[Vec2]) -> Result<Vec<Vec2>, ToolpathError> {
    let mut now = points.to_vec();
    for _ in 0..4 {
        let mut out = Vec::with_capacity(2 * now.len());
        for i in 0..now.len() {
            out.push(now[i]);
            let Some(&to) = now.get(i + 1) else { break };
            // Both neighbours tell the same bend, or it is a corner.
            let after = now.get(i + 2).and_then(|c| bulge(now[i], to, *c));
            let before = i.checked_sub(1).and_then(|k| bulge(to, now[i], now[k])).map(|(off, m)| (-off, m));
            let found = match (before, after) {
                (Some(a), Some(b)) => ((a.0 - b.0).abs() <= 0.5 * FIT + 0.25 * b.0.abs()).then_some((0.5 * (a.0 + b.0), (a.1 + b.1) * 0.5)),
                (a, b) => a.or(b),
            };
            if let Some((off, mid)) = found
                && off.abs() > 0.25 * FIT
                && level.may_stand(mid, 0.0)?
            {
                out.push(mid);
            }
        }
        if out.len() == now.len() {
            break;
        }
        now = out;
    }
    Ok(now)
}

/// `points` with those that run along a wall, held [`KEEP_IN`] off it, on the wall itself: the lines
/// and arcs along it are then the wall's own and leave nothing. The first stays, as the way in ends
/// there.
fn onto_walls<K: Regions>(level: &Level<'_, K>, points: &[Vec2]) -> Result<Vec<Vec2>, ToolpathError> {
    points
        .iter()
        .enumerate()
        .map(|(i, &p)| {
            if i == 0 || level.marks.0[level.sq.of(p)] & (MAY | SIDE) == MAY {
                return Ok(p);
            }
            let near = level.room_sides.near(p, 1.5 * KEEP_IN).into_iter().map(|s| s.point_at(s.closest_param(p)));
            let Some(on) = near.min_by(|a, b| a.dist(p).total_cmp(&b.dist(p))) else { return Ok(p) };
            Ok(if level.may_stand(on, 0.0)? { on } else { p })
        })
        .collect()
}

/// `points` as lines and arcs within [`FIT`].
fn fitted<K: Regions>(level: &Level<'_, K>, points: &[Vec2], stop: Stop) -> Result<Vec<Seg2>, ToolpathError> {
    let points = onto_walls(level, points)?;
    let flat: Vec<[f64; 3]> = rounded(level, &points)?.iter().map(|p| [p.x, p.y, 0.0]).collect();
    let runs = fit_run(&flat, FIT, &InRoom(level), &|| stop.check().is_err()).map_err(|_| ToolpathError::Cancelled)?;
    let mut at = flat.first().copied().unwrap_or_default();
    let mut out = Vec::new();
    for f in runs {
        let from = Vec2::new(at[0], at[1]);
        let to = match f {
            Fitted::Kept(i) => flat.get(i).copied().unwrap_or(at),
            Fitted::Line(p) => p,
            Fitted::Arc(a) => {
                let c = Vec2::new(a.center[0], a.center[1]);
                match a.sweep(at) {
                    Some(sweep) if a.normal[2] != 0.0 => {
                        out.push(Seg2::Arc { center: c, radius: from.dist(c), start: (from - c).angle(), sweep });
                    }
                    _ => out.push(Seg2::Line { a: from, b: Vec2::new(a.to[0], a.to[1]) }),
                }
                at = a.to;
                continue;
            }
        };
        out.push(Seg2::Line { a: from, b: Vec2::new(to[0], to[1]) });
        at = to;
    }
    Ok(without_crumbs(level, out))
}

/// Two pieces are joined by the arc through their middle, or a flatter one where that would dip into
/// the wall the pass runs along.
const BULGES: [f64; 5] = [1.0, 0.75, 0.5, 0.25, 0.0];

/// The line or arc from the start of `a` to the end of `b`, by the middle of the two, which `bulge`
/// under 1 brings that much nearer the straight way.
fn as_one(a: &Seg2, b: &Seg2, bulge: f64) -> Option<Seg2> {
    let (la, lb) = (a.length(), b.length());
    let half = 0.5 * (la + lb);
    let mid = if la >= half { a.point_at(half / la) } else { b.point_at((half - la) / lb) };
    let (from, to) = (a.start(), b.end());
    let half_way = (from + to) * 0.5;
    let mid = half_way + (mid - half_way) * bulge;
    let (u, v) = (mid - from, to - from);
    let cross = u.x * v.y - u.y * v.x;
    let chord = v.length();
    if chord <= TOL || cross.abs() / chord <= 0.25 * FIT {
        return (chord > TOL && u.dot(v) > 0.0).then_some(Seg2::Line { a: from, b: to });
    }
    let (uu, vv) = (u.dot(u), v.dot(v));
    let c = Vec2::new(v.y * uu - u.y * vv, u.x * vv - v.x * uu) * (0.5 / cross);
    let center = from + c;
    let radius = c.length();
    let start = (from - center).angle();
    let round = ((to - center).angle() - start).rem_euclid(TAU);
    // The middle to the right of the chord: round to the left.
    let sweep = if cross < 0.0 { round - TAU } else { round };
    (radius < 1000.0).then_some(Seg2::Arc { center, radius, start, sweep })
}

/// `segs` with every piece too short for a control to run smoothly joined to the one before it or
/// after it, where one line or arc lies within a few times [`FIT`] of both.
fn without_crumbs<K: Regions>(level: &Level<'_, K>, mut segs: Vec<Seg2>) -> Vec<Seg2> {
    let near = |one: &Seg2, s: &Seg2| {
        let n = (s.length() / (STEP * level.r)).ceil().max(1.0) as usize * 2;
        (0..=n).all(|i| one.distance_to(s.point_at(i as f64 / n as f64)) <= 3.0 * FIT)
    };
    let in_room = |one: &Seg2| {
        let bowed = if let Seg2::Arc { radius, .. } = one { (8.0 * radius * BOW).sqrt() } else { f64::INFINITY };
        let n = (one.length() / bowed.min(0.5 * level.sq.size)).ceil().max(1.0) as usize;
        (1..=n).all(|i| level.may_stand(one.point_at(i as f64 / n as f64), 0.0).unwrap_or(false))
    };
    let mut i = 0;
    while i < segs.len() {
        if segs[i].length() >= CRUMB {
            i += 1;
            continue;
        }
        let join = |a: usize| {
            let (a, b) = (segs.get(a)?, segs.get(a + 1)?);
            let fits = |one: &Seg2| near(one, a) && near(one, b) && one.length() < 1.2 * (a.length() + b.length()) && in_room(one);
            BULGES.into_iter().find_map(|bulge| as_one(a, b, bulge).filter(fits))
        };
        let found = i.checked_sub(1).and_then(|p| join(p).map(|one| (p, one))).or_else(|| join(i).map(|one| (i, one)));
        match found {
            Some((k, one)) => {
                segs[k] = one;
                segs.remove(k + 1);
                i = k;
            }
            None => {
                // Too sharp a bend for the whole of either neighbour: just enough of one of them.
                let short = segs[i].length();
                let with_some = |of: usize, ahead: bool| {
                    let (crumb, other) = (segs.get(i)?, segs.get(of)?);
                    let whole = other.length();
                    [1.02 * CRUMB - short, CRUMB, 2.0 * CRUMB].into_iter().filter(|take| whole - take > 1.02 * CRUMB).find_map(|take| {
                        let at = if ahead { take / whole } else { 1.0 - take / whole };
                        let (first, second) = (other.part(0.0, at), other.part(at, 1.0));
                        let (bit, rest) = if ahead { (first, second) } else { (second, first) };
                        let fits = |one: &Seg2| {
                            one.length() >= CRUMB && near(one, crumb) && near(one, &bit) && one.length() < 1.2 * (short + take) && in_room(one)
                        };
                        let one = BULGES.into_iter().find_map(|bulge| {
                            let one = if ahead { as_one(crumb, &bit, bulge) } else { as_one(&bit, crumb, bulge) };
                            one.filter(fits)
                        });
                        one.map(|one| (one, rest))
                    })
                };
                if let Some((one, rest)) = i.checked_sub(1).and_then(|p| with_some(p, false)) {
                    segs[i - 1] = rest;
                    segs[i] = one;
                } else if let Some((one, rest)) = with_some(i + 1, true) {
                    segs[i] = one;
                    segs[i + 1] = rest;
                }
                i += 1;
            }
        }
    }
    segs
}

/// The bite along runs in the order they are cut, exactly, on their lines and arcs.
struct Exact<'a, K> {
    kernel: &'a K,
    walls: SegGrid,
    swept: SegGrid,
    places: Vec<Places<'a>>,
    r: f64,
}

/// One place a bite is measured at: how far along its run, on which segment and where on it.
struct Sample {
    run: usize,
    done: f64,
    seg: usize,
    t: f64,
    /// Nothing stands near the tool there.
    open: bool,
}

/// Where along `s` a tool of radius `r` has its bites measured, 0 to 1.
fn sampled(s: &Seg2, r: f64) -> impl Iterator<Item = f64> + use<> {
    let n = (s.length() / sample_spacing(r)).ceil().max(1.0) as usize;
    (1..=n).map(move |j| j as f64 / n as f64)
}

impl<'a, K: Regions> Exact<'a, K> {
    /// `runs` cut one after another through `material`.
    fn new<'s>(kernel: &'a K, material: &'a [Region2], r: f64, gap: f64, runs: impl Iterator<Item = &'s Vec<Seg2>>) -> Exact<'a, K> {
        let mut walls = SegGrid::new(2.0 * r + gap);
        for s in material.iter().flat_map(|g| g.loops()).flat_map(|l| &l.segs) {
            walls.push(*s);
        }
        let mut swept = SegGrid::new(2.0 * r + gap);
        for s in runs.flatten() {
            swept.push(*s);
        }
        Exact { kernel, walls, swept, places: material.iter().map(Places::new).collect(), r }
    }

    /// The bite of the tool, or of a circle of `radius`, at `at` going along `way`, once the first
    /// `count` segments and `last` have been cut; `among` lists those near it, if it is known.
    fn bite(&self, radius: f64, at: Vec2, way: Vec2, (count, among): (usize, Option<&[usize]>), last: Option<Seg2>) -> Result<f64, ToolpathError> {
        engagement_by_spans(self.kernel, &self.places, &self.walls, (&self.swept, count, last), among, at, [radius, self.r], way)
    }

    /// The bites at `samples`, one after another on their segments, as [`Exact::at`].
    fn all(&self, samples: &[Sample], gap: f64) -> Result<Vec<(f64, f64)>, ToolpathError> {
        let mut out = Vec::with_capacity(samples.len());
        // Those side by side on one segment have the same cuts round them, looked up once.
        for some in samples.chunk_by(|a, b| a.seg == b.seg) {
            for some in some.chunks(16) {
                let mut places = some.iter().filter(|s| !s.open).filter_map(|s| Some(self.swept.segs.get(s.seg)?.point_at(s.t)));
                let Some(first) = places.next() else {
                    out.extend(some.iter().map(|s| (s.done, 0.0)));
                    continue;
                };
                let round = places.fold([first, first], |[a, b], p| [Vec2::new(a.x.min(p.x), a.y.min(p.y)), Vec2::new(b.x.max(p.x), b.y.max(p.y))]);
                let near = self.swept.about_box(round, 2.0 * self.r + gap + 1e-6, some[0].seg);
                for s in some {
                    out.push(self.at(s, gap, &near)?);
                }
            }
        }
        Ok(out)
    }

    fn at(&self, s: &Sample, gap: f64, near: &[usize]) -> Result<(f64, f64), ToolpathError> {
        let Some(seg) = self.swept.segs.get(s.seg).filter(|_| !s.open) else { return Ok((s.done, 0.0)) };
        let len = seg.length();
        let behind = s.t - (1e-3 / len.max(TOL)).min(s.t);
        let last = (behind * len > 1e-4).then(|| seg.part(0.0, behind));
        let (at, way) = (seg.point_at(s.t), seg.derivative(s.t));
        let before = (s.seg, Some(near));
        let mut bite = self.bite(self.r, at, way, before, last)?;
        if bite <= 1e-6 {
            let near = self.bite(self.r + gap, at, way, before, last)? + self.bite(self.r + gap, at, way * -1.0, before, last)?;
            bite = if near > 1e-6 { BESIDE } else { 0.0 };
        }
        Ok((s.done, bite))
    }

    /// `(how far along, bite)` every so often along each of `runs`, those it was made with, on all
    /// cores. A bite of nothing is told as 0 only where the tool is `gap` off everything too, else
    /// as a hair over it. `each` gets them run by run. With each run, where [`Run::open`] says nothing
    /// stands.
    fn along<'s>(
        &self,
        runs: impl Iterator<Item = (&'s [bool], &'s Vec<Seg2>)>,
        gap: f64,
        stop: Stop,
        mut each: impl FnMut(usize, &[(f64, f64)]),
    ) -> Result<(), ToolpathError> {
        const AT_ONCE: usize = 1 << 14;
        let mut measure = |samples: &mut Vec<Sample>, runs: std::ops::Range<usize>| -> Result<(), ToolpathError> {
            let chunks: Vec<&[Sample]> = samples.chunks(64).collect();
            let bites = solidcraft_cam_par::try_map(chunks.len(), |i| {
                stop.check()?;
                self.all(chunks.get(i).copied().unwrap_or_default(), gap)
            })?;
            let bites: Vec<(f64, f64)> = bites.into_iter().flatten().collect();
            let mut from = 0;
            for run in runs {
                let to = from + samples[from..].iter().take_while(|s| s.run == run).count();
                each(run, &bites[from..to]);
                from = to;
            }
            samples.clear();
            Ok(())
        };
        let mut samples: Vec<Sample> = Vec::new();
        let (mut seg, mut first, mut count) = (0, 0, 0);
        for (run, (open, segs)) in runs.enumerate() {
            let (mut before, mut nth) = (0.0, 0);
            for s in segs {
                let len = s.length();
                for t in sampled(s, self.r) {
                    samples.push(Sample { run, done: before + t * len, seg, t, open: open.get(nth).is_some_and(|o| *o) });
                    nth += 1;
                }
                before += len;
                seg += 1;
            }
            count = run + 1;
            if samples.len() > AT_ONCE {
                measure(&mut samples, first..count)?;
                first = count;
            }
        }
        measure(&mut samples, first..count)
    }
}

/// A pass along a wall, where more than a step is left on it.
struct OnWall {
    segs: Vec<Seg2>,
    /// The pieces of the same wall just before it, the nearest first.
    before: Vec<Seg2>,
}

/// How many pieces before a pass along a wall are kept: some more than the tool's radius.
const LEAD: usize = 8;

/// The stretches of `area`'s edges along which more than [`WALL_STEP`] of stock is left once `cut`
/// has run: where one pass began or ended beside the next. Each is a pass along the wall, climb.
/// One with a bite over `most` (radians) anywhere is not given: the passes are not done there.
fn steps_on_walls<K: Regions>(
    kernel: &K,
    area: &[Region2],
    material: &[Region2],
    cut: &[(Run, Vec<Seg2>)],
    (r, most): (f64, f64),
    stop: Stop,
) -> Result<Vec<OnWall>, ToolpathError> {
    let exact = Exact::new(kernel, material, r, 0.0, cut.iter().map(|c| &c.1));
    let least = side_cut_angle(WALL_STEP.min(r), r);
    let mut out = Vec::new();
    for l in area.iter().flat_map(|g| g.loops()) {
        // Pieces a little longer than a step is wide, and which of them have stock ahead.
        // The last piece of a side is asked at its end too: what is left in a corner lies ahead of
        // the side that runs into it, and behind the one that runs out.
        let mut parts: Vec<Seg2> = Vec::new();
        let mut ends: Vec<bool> = Vec::new();
        for s in &l.segs {
            let n = (s.length() / (0.15 * r)).ceil().max(1.0) as usize;
            parts.extend((0..n).map(|i| s.part(i as f64 / n as f64, (i + 1) as f64 / n as f64)));
            ends.extend((1..=n).map(|i| i == n));
        }
        let bites = solidcraft_cam_par::try_map(parts.len(), |i| {
            stop.check()?;
            let Some(part) = parts.get(i) else { return Ok(0.0) };
            let end = ends.get(i).copied().unwrap_or(false).then_some(1.0);
            let mut worst = 0.0_f64;
            for t in [0.0, 0.5].into_iter().chain(end) {
                worst = worst.max(exact.bite(r, part.point_at(t), part.derivative(t), (usize::MAX, None), None)?);
                if worst > least && most == f64::INFINITY {
                    break;
                }
            }
            Ok(worst)
        })?;
        let pieces: Vec<(Seg2, f64)> = parts.into_iter().zip(bites).collect();
        // From a piece with nothing, so that no stretch is cut in two at the loop's joint.
        let n = pieces.len();
        let first = pieces.iter().position(|p| p.1 <= least).unwrap_or(0);
        let on = |i: usize| pieces[(first + i) % n].1 > least;
        let mut run: Vec<Seg2> = Vec::new();
        // One that ends before piece `end`, `len` pieces long; those before it lead up to it.
        let done = |run: &mut Vec<Seg2>, end: usize| {
            let start = end - run.len();
            if (start..end).any(|i| pieces[(first + i) % n].1 > most) {
                run.clear();
                return None;
            }
            let before = (1..=LEAD.min(n - run.len())).map(|b| pieces[(first + start + n - b) % n].0).collect();
            Some(OnWall { segs: crate::adaptive::merge_runs(&std::mem::take(run), false), before })
        };
        for i in 0..n {
            // The piece before a stretch leads into it, the one after out, and short gaps are run over.
            if on(i) || (1..=3).any(|d| i + d < n && on(i + d)) && (!run.is_empty() || i + 1 < n && on(i + 1)) || (i > 0 && on(i - 1)) {
                run.push(pieces[(first + i) % n].0);
            } else if !run.is_empty() {
                out.extend(done(&mut run, i));
            }
        }
        if !run.is_empty() {
            out.extend(done(&mut run, n));
        }
    }
    Ok(out)
}

/// Passes along the walls where `cut` left steps, added to it, the nearest to `at` first; with `most`
/// only those the tool gets to over cut floor and whose bite is nowhere over it (radians), as the
/// passes are not done yet. Gives those it can't get to.
fn along_walls<K: Regions>(
    kernel: &K,
    area: &[Region2],
    material: &[Region2],
    level: &mut Level<'_, K>,
    (cut, at): (&mut Vec<(Run, Vec<Seg2>)>, &mut Option<Vec2>),
    most: Option<f64>,
    stop: Stop,
) -> Result<Vec<Vec<Seg2>>, ToolpathError> {
    let near = 2.0 * level.sq.size;
    let mut steps = steps_on_walls(kernel, area, material, cut, (level.r, most.unwrap_or(f64::INFINITY)), stop)?;
    let begin = |s: &[Seg2]| s.first().map(|s| s.start());
    let mut missed: Vec<Vec<Seg2>> = Vec::new();
    while !steps.is_empty() {
        stop.check()?;
        let far = |s: &[Seg2]| begin(s).zip(*at).map_or(0.0, |(a, b)| a.dist(b));
        let Some(i) = (0..steps.len()).min_by(|a, b| far(&steps[*a].segs).total_cmp(&far(&steps[*b].segs)).then(a.cmp(b))) else { break };
        let OnWall { mut segs, before } = steps.remove(i);
        let Some(mut from) = begin(&segs) else { continue };
        // Over cut floor to a square beside it, and in from there. In a gap no wider than the tool
        // no square is clear: from farther back along the same wall, then.
        let mut way = level.over_to(*at, from, near)?;
        for s in before {
            if way.is_some() {
                break;
            }
            from = s.start();
            segs.insert(0, s);
            way = level.over_to(*at, from, near)?;
        }
        let r = level.r;
        // All the way round, as a hole's wall is, it can begin anywhere on it.
        if way.is_none() && segs.first().zip(segs.last()).is_some_and(|(a, b)| a.start().dist(b.end()) < TOL) {
            let round = std::mem::take(&mut segs);
            for (i, t) in round.iter().enumerate().flat_map(|(i, s)| {
                let n = (s.length() / (0.15 * r)).ceil().max(1.0) as usize;
                (0..n).map(move |k| (i, k as f64 / n as f64))
            }) {
                from = round[i].point_at(t);
                stop.check()?;
                // With no clear floor there, and the tool not beside it already, the way over is not
                // looked for.
                let beside = at.is_some_and(|a| level.sq.at(level.sq.of(a)).dist(from) <= near);
                if !beside && level.clear_by(from, near).is_none() {
                    continue;
                }
                way = level.over_to(*at, from, near)?;
                if way.is_some() {
                    segs.extend((t > 0.0).then(|| round[i].part(t, 1.0)));
                    segs.extend(round[i + usize::from(t > 0.0)..].iter().chain(&round[..i]).copied());
                    segs.extend((t > 0.0).then(|| round[i].part(0.0, t)));
                    break;
                }
            }
            if segs.is_empty() {
                segs = round;
            }
        }
        let Some((mut link, lifted)) = way.filter(|w| most.is_none() || !w.1) else {
            missed.push(segs);
            continue;
        };
        link.push(from);
        *at = segs.last().map(|s| s.end());
        cut.push(level.linked(link, lifted));
        level.mark_along(&segs);
        cut.push((Run { link: false, lifted: false, down: None, points: Vec::new(), open: Vec::new() }, segs));
    }
    Ok(missed)
}

/// `segs` with a last line or arc shorter than [`CRUMB`] run on to that length, where there is room.
fn with_end_run_out<K: Regions>(level: &Level<'_, K>, mut segs: Vec<Seg2>) -> Vec<Seg2> {
    if let Some(last) = segs.last_mut().filter(|l| l.length() < CRUMB && l.length() > 0.5 * CRUMB) {
        let more = 1.02 * CRUMB / last.length();
        let longer = match last {
            Seg2::Line { a, b } => Seg2::Line { a: *a, b: *a + (*b - *a) * more },
            Seg2::Arc { center, radius, start, sweep } => Seg2::Arc { center: *center, radius: *radius, start: *start, sweep: *sweep * more },
            _ => return segs,
        };
        if (1..=4).all(|i| level.may_stand(longer.point_at(f64::from(i) / 4.0), 0.0).unwrap_or(false)) {
            *last = longer;
        }
    }
    segs
}

/// The feed of a light cut goes up by this much of the cutting feed at a time.
const LIGHT_STEP: f64 = 0.25;

/// How far inside floor already cut the tool's center is before it runs at the links' feed (mm,
/// .004 in): off the stock as it stands and the walls (Vera, 2026-12-22).
pub const FREE_GAP: f64 = 0.1016;

/// The feed along a pass by its bites: slowed where they are over `limit`, `idle` times the cutting
/// feed where there is none, and up to `light` times it where the bite is light, so the chip stays as
/// thick (as [`crate::adaptive::slow_stretches`] does it, in steps of [`LIGHT_STEP`]).
fn paced(bites: &[(f64, f64)], limit: f64, idle: f64, light: f64) -> Vec<(f64, f64, f64)> {
    let mut out: Vec<(f64, f64, f64)> = Vec::new();
    let (mut from, mut was) = (0.0, bites.first().map_or(0.0, |b| b.1));
    for &(to, bite) in bites {
        let worst = bite.max(was);
        let f = if worst > limit + slow_tolerance(limit) {
            slow_factor(limit, worst)
        } else if worst <= 1e-6 {
            idle
        } else {
            let full = limit.min(std::f64::consts::FRAC_PI_2).det_sin();
            let up = if worst < std::f64::consts::FRAC_PI_2 { full / worst.max(1e-3).det_sin() } else { 1.0 };
            ((up.min(light.min(FEED_UP_MAX)) / LIGHT_STEP + 1e-9).floor() * LIGHT_STEP).max(1.0)
        };
        if f != 1.0 {
            match out.last_mut() {
                Some(l) if l.2 == f && (l.1 - from).abs() <= TOL => l.1 = to,
                _ => out.push((from, to, f)),
            }
        }
        (from, was) = (to, bite);
    }
    out
}

/// `paced` stretches with the quick ones among them ending, and beginning, no nearer to an end of a
/// line or arc of `segs` than [`CRUMB`]: the feed changing there would leave a crumb of a move.
fn off_ends(paced: Vec<(f64, f64, f64)>, segs: &[Seg2]) -> Vec<(f64, f64, f64)> {
    let mut ends = vec![0.0];
    for s in segs {
        ends.push(ends.last().copied().unwrap_or(0.0) + s.length());
    }
    let mut out = Vec::with_capacity(paced.len());
    for (i, &(mut from, mut to, f)) in paced.iter().enumerate() {
        if f > 1.0 {
            let before = ends.partition_point(|e| *e <= from + TOL).checked_sub(1).and_then(|i| ends.get(i));
            if let Some(e) = before.filter(|e| from - **e > TOL) {
                from = from.max(e + CRUMB);
            }
            let after = ends.get(ends.partition_point(|e| *e < to - TOL));
            if let Some(e) = after.filter(|e| **e - to > TOL) {
                to = to.min(e - CRUMB);
            }
            if to - from < CRUMB {
                continue;
            }
        } else {
            // Slowed: out to that end instead, where the stretch beside it leaves room.
            let before = ends.partition_point(|e| *e <= from + TOL).checked_sub(1).and_then(|i| ends.get(i));
            if let Some(e) = before.filter(|e| from - **e < CRUMB && out.last().is_none_or(|l: &(f64, f64, f64)| l.1 <= **e)) {
                from = *e;
            }
            let after = ends.get(ends.partition_point(|e| *e < to - TOL));
            if let Some(e) = after.filter(|e| **e - to < CRUMB && paced.get(i + 1).is_none_or(|n| n.0 >= **e)) {
                to = *e;
            }
        }
        out.push((from, to, f));
    }
    out
}

/// The stretches of `segs` where the bite is over `limit`, those the feed is slowed on: the worst
/// place, its bite, how long the stretch is, and its bite on average.
fn overloads(segs: &[Seg2], bites: &[(f64, f64)], limit: f64) -> Vec<(Vec2, f64, f64, f64)> {
    let place = |mut along: f64| {
        for s in segs {
            if along <= s.length() {
                return s.point_at(along / s.length().max(TOL));
            }
            along -= s.length();
        }
        segs.last().map_or(Vec2::new(0.0, 0.0), |s| s.end())
    };
    let mut out: Vec<(Vec2, f64, f64, f64)> = Vec::new();
    let (mut before, mut on) = (0.0, false);
    for &(to, bite) in bites {
        let over = bite > limit + slow_tolerance(limit);
        if over {
            match out.last_mut() {
                Some(o) if on => {
                    o.3 = (o.3 * o.2 + bite * (to - before)) / (o.2 + to - before).max(f64::MIN_POSITIVE);
                    o.2 += to - before;
                    if bite > o.1 {
                        (o.0, o.1) = (place(to), bite);
                    }
                }
                _ => out.push((place(to), bite, to - before, bite)),
            }
        }
        (before, on) = (to, over);
    }
    out
}

/// What [`clear_level`] found on its way, for comparing.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Told {
    /// The worst bite on a link: 0 when every link is clear.
    pub link_bite: f64,
    pub passes: usize,
    pub links: usize,
    pub lifts: usize,
}

/// A level's passes with everything no height changes: levels with the same area, stock and air
/// share one.
pub struct Laid {
    cut: Vec<(Run, Vec<Seg2>)>,
    /// Per stretch of `cut`, where its feed differs.
    slowed: Vec<Vec<(f64, f64, f64)>>,
    /// The same with the links' feed worked out, where one is typed: what the ways are timed on.
    untyped: Option<Vec<Vec<(f64, f64, f64)>>>,
    /// At height 0.
    findings: Vec<Finding>,
    uncut: Vec<Region2>,
    /// How much of the stock (sq mm) is left standing.
    left: f64,
    told: Told,
    /// The ways down of `cut` at the plunge feed ([`Laid::wide`]).
    gently: Vec<usize>,
}

/// One level cleared: the tool's centre stays in `area`, `material` is the stock at `z` (which may
/// be more than really stands, never less), and `air` where the tool may come straight down.
#[allow(clippy::too_many_arguments)]
pub fn clear_level<K: Regions>(
    kernel: &K,
    area: &[Region2],
    material: &[Region2],
    cutter: Cutter,
    z: f64,
    ae: f64,
    feeds: &Feeds,
    entry: &Entry,
    stop: Stop,
    air: &[Region2],
) -> Result<(Cleared, Told), ToolpathError> {
    Ok(laid(kernel, area, material, cutter, ae, feeds, entry, stop, air, &|_| {})?.at(z, feeds, entry))
}

/// The passes of [`clear_level`], for any height: of `entry` only how it comes down into the stock
/// is read.
///
/// Going straight at it, a pocket open at one side is crossed with a way back for every pass. With a
/// slot opened down its middle first, each pass after that goes in along one side and out along the
/// other. A level is worked out each way, and the quickest kept. `progress` hears how much of the
/// first way is done, 0 to 1.
#[allow(clippy::too_many_arguments)]
pub fn laid<K: Regions>(
    kernel: &K,
    area: &[Region2],
    material: &[Region2],
    cutter: Cutter,
    ae: f64,
    feeds: &Feeds,
    entry: &Entry,
    stop: Stop,
    air: &[Region2],
    progress: &(dyn Fn(f64) + Sync),
) -> Result<Laid, ToolpathError> {
    // With no ramp the tool comes down where it stands clear of the stock, as over an open bore.
    let open = if air.is_empty() && entry.ramp_angle.is_none() { clear_of(kernel, area, material, cutter.radius, stop)? } else { Vec::new() };
    let air = if open.is_empty() { air } else { &open };
    // The progress is this one's: the others are only looked at on a small level, so it stands at its
    // end for no longer than they take beside it.
    let straight = || cleared(kernel, area, material, cutter, ae, feeds, entry, stop, air, (&[], false), progress);
    let r = cutter.radius;
    let good = [r, ae].iter().all(|v| v.is_finite() && *v > 0.0) && ae <= 2.0 * r;
    let fine = (ae / SQUARES_PER_LOAD).min(r / SQUARES_PER_RADIUS);
    // On a big level the slot saves little, and looking twice takes its time and memory.
    if !good || laid_out(area, r, ae).is_none_or(|(_, wide, _)| wide.x * wide.y > MOST_FOR_TWO * fine * fine) {
        return straight();
    }
    let middle = |one_pass: bool| -> Result<Option<Laid>, ToolpathError> {
        check_regions(area)?;
        check_regions(material)?;
        let (half, room) = if one_pass { (ONE_PASS * r, NARROW * r) } else { (SLOT * r, f64::INFINITY) };
        let slot = match middle_strip(kernel, area, material, r, half, room, stop) {
            Ok(s) if !s.is_empty() => s,
            Err(ToolpathError::Cancelled) => return Err(ToolpathError::Cancelled),
            // No middle to speak of, or none that can be worked out.
            _ => return Ok(None),
        };
        cleared(kernel, area, material, cutter, ae, feeds, entry, stop, air, (&slot, one_pass), &|_| {}).map(Some)
    };
    let mut ways = solidcraft_cam_par::map(3, |i| if i == 0 { straight().map(Some) } else { middle(i == 2) }).into_iter();
    let Some(mut best) = ways.next().transpose()?.flatten() else { return Err(ToolpathError::NoGeometry) };
    // The same whatever height asks: a lift goes up and down by twice the tool's diameter.
    let lift = Entry { from: ae, retract_height: 4.0 * cutter.radius, clearance_height: 4.0 * cutter.radius, ..*entry };
    // Timed as if no feed were typed for what doesn't cut: a typed one can look like a light cut's.
    let untyped = Feeds { link: None, ..*feeds };
    let took_by = |l: &Laid| time(&l.moves_at(0.0, &untyped, &lift, l.untyped.as_ref().unwrap_or(&l.slowed)), &untyped);
    let mut took = took_by(&best);
    for (way, worth) in ways.zip([WORTH_IT, WORTH_FULL_WIDTH]) {
        match way {
            Err(ToolpathError::Cancelled) => return Err(ToolpathError::Cancelled),
            // One that leaves more is none, however quick; one that leaves less is worth its time.
            Ok(Some(w)) if w.left <= best.left + ae * r && (w.uncut.len() <= best.uncut.len() || w.left + ae * r < best.left) => {
                let t = took_by(&w);
                if t < (1.0 - worth) * took || w.left + ae * r < best.left {
                    (best, took) = (w, t);
                }
            }
            _ => {}
        }
    }
    Ok(best)
}

/// Where in `area` the center of a tool of radius `r` stands clear of all of `material`, a little in from
/// its edge. Nothing where that can't be worked out.
fn clear_of<K: Regions>(kernel: &K, area: &[Region2], material: &[Region2], r: f64, stop: Stop) -> Result<Vec<Region2>, ToolpathError> {
    /// How far in, of the radius: no hair along the stock is a way down.
    const IN: f64 = 0.02;
    check_regions(area)?;
    check_regions(material)?;
    if !(r.is_finite() && r > 0.0) {
        return Ok(Vec::new());
    }
    let open = crate::adaptive::grow(kernel, material, r, stop).and_then(|g| crate::adaptive::cut(kernel, area, &g));
    match open.and_then(|o| if o.is_empty() { Ok(o) } else { crate::offset::offset_regions(kernel, &o, -IN * r) }) {
        Err(ToolpathError::Cancelled) => Err(ToolpathError::Cancelled),
        Err(_) => Ok(Vec::new()),
        Ok(o) => Ok(o),
    }
}

/// How long `moves` take against each other, for picking between ways: links, and what is run over
/// with no bite, always twice as fast as the cut, rapids five times. So the feeds typed on a
/// toolpath do not change which way is taken.
pub(crate) fn time(moves: &[Move], feeds: &Feeds) -> f64 {
    let mut from: Option<[f64; 3]> = None;
    let mut out = 0.0;
    let cutting = feeds.cutting;
    let idle = feeds.link_feed() / cutting;
    for m in moves {
        let feed = match m.feed / cutting {
            _ if m.kind == MoveKind::Rapid => 5.0,
            f if (f - idle).abs() < 1e-9 && f != 1.0 || m.role == MoveRole::Link => 2.0,
            f => f,
        };
        if let Some(from) = from
            && feed > 0.0
        {
            let (a, b) = (Vec2::new(from[0], from[1]), Vec2::new(m.to[0], m.to[1]));
            let flat = match m.kind {
                MoveKind::Rapid | MoveKind::Linear => a.dist(b),
                MoveKind::Arc { center, ccw, .. } => {
                    let c = Vec2::new(center[0], center[1]);
                    let turn = (b - c).angle() - (a - c).angle();
                    let turn = (if ccw { turn } else { -turn }).rem_euclid(TAU);
                    a.dist(c) * if turn < 1e-9 { TAU } else { turn }
                }
                _ => 0.0,
            };
            out += flat.det_hypot(m.to[2] - from[2]) / feed;
        }
        from = Some(m.to);
    }
    out
}

/// [`laid`] gone at one way: `first` is the part of the area cleared before the rest, if any,
/// and whether in one pass along it, however wide its bite.
#[allow(clippy::too_many_arguments)]
fn cleared<K: Regions>(
    kernel: &K,
    area: &[Region2],
    material: &[Region2],
    cutter: Cutter,
    ae: f64,
    feeds: &Feeds,
    entry: &Entry,
    stop: Stop,
    air: &[Region2],
    (first, one_pass): (&[Region2], bool),
    progress: &(dyn Fn(f64) + Sync),
) -> Result<Laid, ToolpathError> {
    let r = cutter.radius;
    if !(r.is_finite() && r > 0.0) {
        return Err(ToolpathError::Parameter { name: "tool radius", value: r });
    }
    if !(ae.is_finite() && ae > 0.0 && ae <= 2.0 * r) {
        return Err(ToolpathError::Parameter { name: "radial width of cut", value: ae });
    }
    check_regions(area)?;
    check_regions(material)?;
    check_regions(air)?;
    // Where the tool may come straight down nothing stands in its way: none of that is stock, though
    // the material given may hold it (a level cut after a deeper one).
    let gone = if air.is_empty() { Ok(Vec::new()) } else { crate::adaptive::grow(kernel, air, r, stop) };
    let less = gone.and_then(|g| crate::adaptive::cut(kernel, material, &g));
    let material = match &less {
        Ok(m) => m.as_slice(),
        Err(ToolpathError::Cancelled) => return Err(ToolpathError::Cancelled),
        Err(_) => material,
    };
    let mut level = Level::new(kernel, area, material, air, r, ae, FREE_GAP, stop)?;
    let size = level.sq.size;
    let whole = level.marks.0.iter().filter(|m| **m & LEFT != 0).count().max(1) as f64;
    // Never back, though the end of a pass may be taken back.
    let most = std::cell::Cell::new(0.0);
    let told = |taken: usize| {
        most.set((PASSES_SHARE * taken as f64 / whole).min(PASSES_SHARE).max(most.get()));
        progress(most.get());
    };
    level.refresh_all();
    if !first.is_empty() {
        level.keep_in(first, if one_pass { 3.0 * ONE_PASS * r } else { 0.0 });
    }
    let mut early = !first.is_empty();
    // Whether places farther along the stock are tried too, where a pass begins nowhere else.
    let mut elsewhere = false;
    let limit = side_cut_angle(ae, r);
    let holds = [
        // With more than half the tool in, under what the feed is slowed for and said; a little over it
        // only where no pass begins else.
        Hold { aim: limit, most: limit * if ae > r { 1.045 } else { 1.1 }, bend: BEND * r },
        Hold { aim: limit, most: limit * 1.1, bend: BEND * r },
        // Nowhere to begin under the load: a tight slot or a small hole. The feed is slowed there.
        Hold { aim: limit, most: std::f64::consts::PI, bend: 0.4 * BEND * r },
    ];
    // Every pass as lines and arcs, as soon as it is made: its steps are many.
    let mut cut: Vec<(Run, Vec<Seg2>)> = Vec::new();
    let mut at: Option<Vec2> = None;
    // Where no pass could begin, and how it was held.
    let mut vain: Vec<(usize, usize)> = Vec::new();
    // Where a pass took next to nothing, or the tool finds no way down to: tried again when nothing
    // else is left, if more than a crumb was taken since and more than a crumb stands there still.
    // What is left then is left for the slivers at the end.
    let mut idle_at: (Vec<usize>, usize) = (Vec::new(), 0);
    let mut begin: (Option<(usize, usize)>, Vec<(usize, Vec2)>) = (None, Vec::new());
    let mut hard = 0;
    let mut entered = vec![false; area.len()];
    // Whether the walls have been looked along since the last pass.
    let mut walls_done = false;
    // Whether the places tried in vain were asked again since the last pass.
    let mut asked_again = false;
    // The pieces with no room to get into, and where each was tried.
    let mut shut: Vec<(usize, Vec2, f64)> = Vec::new();
    let helix = entry.ramp_angle.and(entry.helix_diameter).map(|d| (d - 2.0 * r) / 2.0);
    let radii = crate::adaptive::helix_radii(helix, cutter, entry.ramp_angle.is_none());
    loop {
        stop.check()?;
        told(level.taken);
        // The same as long as no stock was taken: what was tried in vain is left out below.
        if begin.0 != Some((level.taken, level.looked)) {
            begin = (Some((level.taken, level.looked)), level.starts(None));
        }
        let tried = vain.iter().filter(|v| v.1 == hard).map(|v| &v.0);
        let tried: Vec<usize> = tried.chain(&idle_at.0).copied().collect();
        let mut starts = if elsewhere { level.starts(Some(&tried)) } else { begin.1.clone() };
        starts.retain(|(k, _)| !tried.iter().any(|v| level.sq.at(*v).dist(level.sq.at(*k)) < 2.5 * size));
        if early && one_pass {
            // Not back along the gap for what the pass left at its sides.
            starts.retain(|(k, _)| level.stock_by(*k) > 2);
        }
        if starts.is_empty() {
            if !idle_at.0.is_empty() && (level.taken - idle_at.1) as f64 * size * size > ae * r {
                idle_at.1 = level.taken;
                let before = idle_at.0.len();
                idle_at.0.retain(|k| !level.much_by(*k, 1.0));
                if idle_at.0.len() < before {
                    hard = 0;
                    continue;
                }
            }
            if hard + 1 < holds.len() && vain.iter().any(|v| v.1 == hard) {
                hard += 1;
                continue;
            }
            if early && !cut.is_empty() {
                early = false;
                idle_at.0.clear();
                level.keep_in(area, 0.0);
                vain.clear();
                hard = 0;
                continue;
            }
            if !elsewhere && !(vain.is_empty() && idle_at.0.is_empty()) {
                elsewhere = true;
                hard = 0;
                continue;
            }
            // Nowhere to begin from: down into the stock, once in each piece that has any left.
            let pieces = if early { first } else { area };
            // Any at all in one no pass has been in yet; what is left beside passes is looked at below.
            let fresh =
                |i: usize| !early && level.room.get(i).is_some_and(|g| !cut.iter().any(|c| c.1.first().is_some_and(|s| g.around(s.start()) != 0)));
            let has_stock = |i: usize| if fresh(i) { level.stands_in(i, 0.0, false) } else { level.stands_in(i, ae * ae, true) };
            let Some(g) = (0..pieces.len()).find(|i| (early || !entered[*i]) && has_stock(*i)) else {
                if early {
                    early = false;
                    level.keep_in(area, 0.0);
                    continue;
                }
                break;
            };
            if !early {
                entered[g] = true;
            }
            let (c, h) = match crate::adaptive::entry(&pieces[g], r, crate::adaptive::Ways::of(&radii), stop) {
                Ok(e) => e,
                Err(ToolpathError::Cancelled) => return Err(ToolpathError::Cancelled),
                Err(_) if early => {
                    early = false;
                    level.keep_in(area, 0.0);
                    continue;
                }
                Err(e) => {
                    if let ToolpathError::NoEntry { x, y, helix_diameter } = e {
                        shut.push((g, Vec2::new(x, y), helix_diameter));
                    }
                    continue;
                }
            };
            let round = |level: &mut Level<K>, c: Vec2, h: f64| {
                let n = (TAU * h / (STEP * r)).ceil().max(1.0) as usize;
                let points: Vec<Vec2> = (0..=n).map(|i| c + Vec2::from_angle(TAU * i as f64 / n as f64) * h).collect();
                for p in &points {
                    level.mark(*p);
                }
                level.refresh_along(&points);
                points
            };
            // With no ramp the tool comes down over an open bore it only just fits in, where a pass can go
            // on from there.
            let over = crate::adaptive::Ways { radii: &radii, standing: entry.ramp_angle.is_none().then_some(material) };
            let bore = match over.standing.map(|_| crate::adaptive::entry(&pieces[g], r, over, stop)) {
                Some(Err(ToolpathError::Cancelled)) => return Err(ToolpathError::Cancelled),
                Some(Ok(e)) if e != (c, h) => Some((e, round(&mut level, e.0, e.1))),
                _ => None,
            };
            // A slot first that comes down into the stock is no way where the whole area has a clear place.
            if early && bore.is_none() && over.standing.is_some() {
                for piece in area {
                    let usual = crate::adaptive::entry(piece, r, crate::adaptive::Ways::of(&radii), stop);
                    if let (Ok(a), Ok(b)) = (usual, crate::adaptive::entry(piece, r, over, stop))
                        && a != b
                    {
                        return Err(ToolpathError::NoGeometry);
                    }
                }
            }
            let ((c, h), points) = match bore {
                Some(b) if !level.starts(None).is_empty() => b,
                _ => ((c, h), round(&mut level, c, h)),
            };
            at = points.last().copied();
            let round = crate::geom2::split_full_circles(vec![Seg2::Arc { center: c, radius: h, start: 0.0, sweep: TAU }]);
            cut.push((Run { link: false, lifted: true, down: Some((c, h)), points: Vec::new(), open: Vec::new() }, round));
            vain.clear();
            hard = 0;
            continue;
        }
        // The nearest over cut floor, else with a lift.
        let most = 40.0 * r;
        let begins: std::collections::HashSet<usize> = starts.iter().map(|s| s.0).collect();
        let aims: Vec<Vec2> = starts.iter().map(|s| level.sq.at(s.0)).collect();
        let near = at.and_then(|p| level.way(p, most, (&aims, 0.0), &|_, k| begins.contains(&k)));
        // Before it lifts away, once more to the places tried in vain: the passes since may let it in there.
        if near.is_none() && at.is_some() && !vain.is_empty() && !std::mem::replace(&mut asked_again, true) {
            vain.clear();
            continue;
        }
        // Before it lifts away from here, along the walls it gets to staying down: it need not come back.
        if near.is_none() && at.is_some() && !early && !std::mem::replace(&mut walls_done, true) {
            let before = cut.len();
            along_walls(kernel, area, material, &mut level, (&mut cut, &mut at), Some(limit), stop)?;
            if cut.len() > before {
                level.refresh_all();
                continue;
            }
        }
        let away = |k: usize| at.map_or(0.0, |p| p.dist(level.sq.at(k)));
        let k = match near.as_ref().and_then(|w| w.last()) {
            Some(k) => *k,
            None => {
                let Some(s) = starts.iter().min_by(|a, b| away(a.0).total_cmp(&away(b.0)).then(a.0.cmp(&b.0))) else { break };
                s.0
            }
        };
        let Some(&(_, way)) = starts.iter().find(|s| s.0 == k) else { break };
        // In a tight place a pass across is shorter than its own bends, and one goes along it full width.
        // Not where stock stands to one side of it only, as over a vise's jaws: there passes at the load
        // run along it.
        let (found, tight) = (k, level.marks.has(k, TIGHT_THERE) && !(early && one_pass));
        let beside = if tight { level.beside_a_strip((k, way), holds[hard], stop)? } else { None };
        let along = tight && beside.is_none();
        let (k, way) = beside.unwrap_or((k, way));
        let near = if k == found { near } else { at.and_then(|p| level.way(p, most, (&[level.sq.at(k)], 0.0), &|_, n| n == k)) };
        let start = level.sq.at(k);
        let lifted = near.is_none();
        let link: Vec<Vec2> = if let Some(w) = near {
            at.into_iter().chain(w.into_iter().map(|k| level.sq.at(k))).collect()
        } else {
            let Some(w) = level.landing(start) else {
                idle_at.0.push(found);
                continue;
            };
            w
        };
        let link = level.pulled(&link)?;
        let link = level.linked(link, lifted);
        let before = level.taken;
        let hold =
            if along || early && one_pass { Hold { aim: std::f64::consts::PI, most: std::f64::consts::PI, bend: BEND * r } } else { holds[hard] };
        let points = level.pass(start, way, hold, stop, &told)?;
        // A hair along a wall is left for the pass along it at the end.
        let long = length(&points);
        let took = (level.taken - before) as f64 * size * size;
        let thin = took < long * (2.0 * size).min(0.5 * ae);
        let nothing = took < long * NEXT_TO_NOTHING * ae;
        // One that its most ended at once may get in held otherwise.
        let held_back = level.held_back && long < 0.5 * r && hard + 1 < holds.len();
        if nothing && !held_back {
            idle_at.0.push(found);
        }
        if points.len() < 3 || nothing || level.taken == before || thin && long < HAIR * r && level.marks.has(k, SIDE) {
            level.unmark(0);
            vain.push((found, hard));
            continue;
        }
        level.refresh_along(&points);
        at = points.last().copied();
        if link.0.points.len() > 1 || lifted {
            cut.push(link);
        }
        let segs = with_end_run_out(&level, fitted(&level, &points, stop)?);
        at = segs.last().map(|s| s.end()).or(at);
        cut.push((Run { link: false, lifted: false, down: None, points: Vec::new(), open: Vec::new() }, segs));
        // Farther off than the tool and its way in reach, all is as it was.
        let far = |k: usize| points.iter().step_by(4).chain(points.last()).all(|p| p.dist(level.sq.at(k)) > TRIED_AGAIN * r);
        vain.retain(|v| far(v.0));
        hard = 0;
        elsewhere = false;
        walls_done = false;
        asked_again = false;
    }
    if let (true, Some((_, p, helix_diameter))) = (cut.is_empty(), shut.first()) {
        return Err(ToolpathError::NoEntry { x: p.x, y: p.y, helix_diameter: *helix_diameter });
    }
    // Along the walls, where the passes left steps.
    let missed = along_walls(kernel, area, material, &mut level, (&mut cut, &mut at), None, stop)?;
    // What a link ran over at the area's edge is gone too.
    for (_, segs) in cut.iter().filter(|c| c.0.link) {
        level.mark_along(segs);
    }
    // Slivers and crumbs between passes: the tool goes out over each and no farther, or along it.
    level.look_for_slivers(stop)?;
    level.refresh_all();
    for long in [true, false] {
        for group in groups(&level) {
            stop.check()?;
            let found = if long { level.along_sliver(&group, at)? } else { level.over_sliver(&group, at)? };
            let Some((link, lifted, over)) = found else { continue };
            at = over.last().map(|s| s.end());
            cut.push(level.linked(link, lifted));
            level.mark_along(&over);
            cut.push((Run { link: false, lifted: false, down: None, points: Vec::new(), open: Vec::new() }, over));
        }
    }
    #[cfg(test)]
    tests::GONE.set((
        (0..level.marks.0.len()).filter(|k| level.marks.has(*k, CUT) && level.marks.has(*k, SOLID)).map(|k| level.sq.at(k)).collect(),
        level.been.all(),
    ));
    let on_floor = cut.len();
    level.refresh_all();
    let ridges = over_ridges(&level, area, material, air, cutter, ae, stop, (&mut cut, at))?;
    // The bites, measured on the lines and arcs, and the moves.
    // A line of no length goes nowhere.
    for (_, segs) in &mut cut {
        segs.retain(|s| s.length() > SHORTEST);
    }
    let idle = feeds.link_feed() / feeds.cutting;
    let worked_out = feeds.link.map(|_| Feeds { link: None, ..*feeds }.link_feed() / feeds.cutting);
    let mut untyped = worked_out.map(|_| Vec::with_capacity(cut.len()));
    let mut told = Told::default();
    let mut slowed: Vec<Vec<(f64, f64, f64)>> = Vec::with_capacity(cut.len());
    let mut findings = Vec::new();
    let mut full: Option<(Option<Vec2>, f64)> = None;
    let segs = || cut.iter().map(|c| &c.1);
    let runs = cut.iter().map(|c| (c.0.open.as_slice(), &c.1));
    Exact::new(kernel, material, r, FREE_GAP, segs()).along(runs, FREE_GAP, stop, |i, bites| {
        progress(PASSES_SHARE + (1.0 - PASSES_SHARE) * (i + 1) as f64 / cut.len() as f64);
        let (run, segs) = &cut[i];
        // What takes a ridge off the floor cuts, though nothing stands to its sides.
        let on_ridge = i >= on_floor && !run.link;
        let pace = |idle: f64| off_ends(paced(bites, limit, if on_ridge { 1.0 } else { idle }, feeds.light_cuts), segs);
        slowed.push(pace(idle));
        if let (Some(untyped), Some(idle)) = (&mut untyped, worked_out) {
            untyped.push(pace(idle));
        }
        if run.link {
            told.link_bite = bites.iter().fold(told.link_bite, |m, b| m.max(b.1));
        }
        if run.down.is_none() {
            // How long it is in stock all across.
            let (mut from, mut long) = (0.0, 0.0);
            for &(to, bite) in bites {
                if bite > FULL_WIDTH {
                    long += to - from;
                }
                from = to;
            }
            if long > 2.0 * r {
                let slowest = bites.iter().filter(|b| b.1 > FULL_WIDTH).map(|b| slow_factor(limit, b.1)).fold(1.0, f64::min);
                let (_, least) = full.get_or_insert((segs.get(segs.len() / 2).map(|s| s.point_at(0.5)), 1.0));
                *least = slowest.min(*least);
            }
            findings.extend(overloads(segs, bites, limit).into_iter().map(|(at, angle, length, mean)| Finding {
                at: v3(at, 0.0),
                kind: FindingKind::EngagementOverLimit { angle, limit, length, mean: Some(mean), load: Some(ae), spots: 1, longest: 0.0 },
            }));
        }
    })?;
    // Said once a level, at the first of them, with the slowest feed of all.
    if let Some((Some(at), slowest)) = full.filter(|f| f.1 < 1.0) {
        findings.push(Finding { at: v3(at, 0.0), kind: FindingKind::note(full_width_words(slowest), &[]) });
    }
    told.passes = cut.iter().filter(|c| !c.0.link && c.0.down.is_none()).count();
    told.links = cut.iter().filter(|c| c.0.link && !c.0.lifted && !c.0.points.is_empty()).count();
    told.lifts = cut.iter().filter(|c| c.0.down.is_some() || c.0.link && c.0.lifted && !c.0.points.is_empty()).count();
    let mut uncut = Vec::new();
    findings = crate::adaptive::grouped(findings);
    // Steps left on a wall because the tool finds no way to them.
    for segs in missed {
        let Some(s) = segs.get(segs.len() / 2) else { continue };
        findings.push(Finding { at: v3(s.point_at(0.5), 0.0), kind: FindingKind::Unreached });
        let round = segs
            .iter()
            .map(|s| s.bounds())
            .fold((s.start(), s.start()), |(a, b), c| (Vec2::new(a.x.min(c.min.x), a.y.min(c.min.y)), Vec2::new(b.x.max(c.max.x), b.y.max(c.max.y))));
        uncut.push(boxed(round.0 - Vec2::new(r, r), round.1 + Vec2::new(r, r)));
    }
    let mut told_shut = Vec::new();
    let mut left = 0.0;
    for group in groups(&level) {
        left += group.len() as f64 * size * size;
        let (mut lo, mut hi) = (level.sq.at(group[0]), level.sq.at(group[0]));
        for &k in &group {
            let p = level.sq.at(k);
            lo = Vec2::new(lo.x.min(p.x), lo.y.min(p.y));
            hi = Vec2::new(hi.x.max(p.x), hi.y.max(p.y));
        }
        let mid = level.sq.at(group[group.len() / 2]);
        // In a piece there is no way into: said of that piece, once.
        let of = |g: &Region2| {
            if Places::new(g).around(mid) != 0 {
                0.0
            } else {
                g.loops().flat_map(|l| &l.segs).map(|s| s.distance_to(mid)).fold(f64::INFINITY, f64::min)
            }
        };
        let piece = if shut.is_empty() { None } else { (0..area.len()).min_by(|a, b| of(&area[*a]).total_cmp(&of(&area[*b]))) };
        match shut.iter().position(|s| Some(s.0) == piece) {
            Some(i) => {
                if !told_shut.contains(&i) {
                    told_shut.push(i);
                    findings.push(Finding { at: v3(shut[i].1, 0.0), kind: FindingKind::NoEntry { helix_diameter: shut[i].2 } });
                }
            }
            None => findings.push(Finding { at: v3(mid, 0.0), kind: FindingKind::Unreached }),
        }
        uncut.push(boxed(lo - Vec2::new(r, r), hi + Vec2::new(r, r)));
    }
    findings.extend(ridges.into_iter().map(|p| Finding { at: v3(p, 0.0), kind: FindingKind::Unreached }));
    // Only where each begins is still asked for: held for the levels to come, the steps are many.
    for (run, _) in &mut cut {
        run.points.truncate(1);
        run.points.shrink_to_fit();
    }
    Ok(Laid { cut, slowed, untyped, findings, uncut, left, told, gently: Vec::new() })
}

impl Laid {
    /// With a shank or holder wider than the flutes, clear of what stands only in `air`: a later way down
    /// is fast there, or within the load `ae` of where the tool has been at this depth, and no other.
    pub(crate) fn wide(mut self, air: &[Region2], ae: f64) -> Laid {
        let air: Vec<Places<'_>> = air.iter().map(Places::new).collect();
        let been = |i: usize, p: Vec2| self.cut.iter().take(i).any(|(_, segs)| segs.iter().any(|s| s.distance_to(p) <= ae));
        let lands = |(i, (run, _)): (usize, &(Run, Vec<Seg2>))| {
            let at = *run.points.first().filter(|_| run.link && run.lifted)?;
            (air.iter().all(|a| a.around(at) == 0) && !been(i, at)).then_some(i)
        };
        self.gently = self.cut.iter().enumerate().filter_map(lands).collect();
        self
    }

    /// The moves at the height `z`, coming down into it as `entry` says.
    pub fn at(&self, z: f64, feeds: &Feeds, entry: &Entry) -> (Cleared, Told) {
        let findings = self.findings.iter().map(|f| Finding { at: [f.at[0], f.at[1], z], kind: f.kind.clone() }).collect();
        let moves = self.moves_at(z, feeds, entry, &self.slowed);
        (Cleared { moves, findings, unreached: self.uncut.clone(), uncut: self.uncut.clone() }, self.told.clone())
    }

    fn moves_at(&self, z: f64, feeds: &Feeds, entry: &Entry, slowed: &[Vec<(f64, f64, f64)>]) -> Vec<Move> {
        let link = feeds.link_feed();
        let mut path = Path::new(*feeds);
        for (i, ((run, segs), slowed)) in self.cut.iter().zip(slowed).enumerate() {
            if run.link {
                let Some(&from) = run.points.first() else { continue };
                if run.lifted && self.gently.contains(&i) {
                    path.retract_and_enter(from, z, entry.retract_height, entry.clearance_height);
                } else if run.lifted {
                    path.retract_and_land(from, z, entry.retract_height, entry.clearance_height, link);
                }
                path.tagged(MoveRole::Link, |p| p.segs_at_slowed(segs, z, slowed));
            } else if let Some((c, h)) = run.down {
                path.retract_and_enter(c + Vec2::new(h, 0.0), entry.from, entry.retract_height, entry.clearance_height);
                crate::adaptive::descend_on_loop(&mut path, segs, entry.from, z, entry.ramp_angle, feeds, &[]);
                if let Some(p) = path.pos() {
                    // The ramp ends anywhere on its circle: round to where the first pass goes on from.
                    let from = (Vec2::new(p[0], p[1]) - c).angle().rem_euclid(TAU);
                    if h > TOL && from > 1e-6 && from < TAU - 1e-6 {
                        path.segs_at(&[Seg2::Arc { center: c, radius: h, start: from, sweep: TAU - from }], z);
                    }
                }
            } else {
                path.segs_at_slowed(segs, z, slowed);
            }
        }
        path.finish(entry.clearance_height)
    }
}

/// A tool with a corner radius clears the floor only under its flat: where the last passes met, what
/// its whole width has cut still has a ridge. Those are run over too, added to `cut`; what no way
/// was found to is returned.
#[allow(clippy::too_many_arguments)]
fn over_ridges<K: Regions>(
    level: &Level<'_, K>,
    area: &[Region2],
    material: &[Region2],
    air: &[Region2],
    cutter: Cutter,
    ae: f64,
    stop: Stop,
    (cut, mut at): (&mut Vec<(Run, Vec<Seg2>)>, Option<Vec2>),
) -> Result<Vec<Vec2>, ToolpathError> {
    /// Side by side over a wide ridge, this many times at most.
    const TIMES: usize = 8;
    let reach = crate::adaptive::floor_reach(cutter.radius, cutter.corner);
    // Passes farther apart than the flat is wide leave ridges all over, as asked.
    if !(cutter.corner > 0.0 && reach >= crate::adaptive::HALF_LOAD * ae) || cut.is_empty() {
        return Ok(Vec::new());
    }
    let mut flat = Level::new(level.kernel, area, material, air, reach, ae.min(reach), level.gap, stop)?;
    for (_, segs) in cut.iter() {
        stop.check()?;
        flat.mark_along(segs);
    }
    for _ in 0..TIMES {
        flat.refresh_all();
        let before = cut.len();
        for long in [true, false] {
            for group in groups(&flat) {
                stop.check()?;
                let found = if long { flat.along_sliver(&group, at)? } else { flat.over_sliver(&group, at)? };
                // The way there is found for the flat alone: it has to be clear of what the tool is wide.
                let Some((link, lifted, over)) = found.filter(|(link, _, _)| link.iter().skip(1).all(|p| level.clear(level.sq.of(*p)))) else {
                    continue;
                };
                at = over.last().map(|s| s.end());
                flat.mark_along(&over);
                cut.push(level.linked(link, lifted));
                cut.push((Run { link: false, lifted: false, down: None, points: Vec::new(), open: Vec::new() }, over));
            }
        }
        if cut.len() == before {
            break;
        }
    }
    let least = (reach * reach / (flat.sq.size * flat.sq.size)) as usize;
    Ok(groups(&flat).into_iter().filter(|g| g.len() > least).map(|g| flat.sq.at(g[g.len() / 2])).collect())
}

/// What is said of a pass cut full width along a narrow gap; how far its feed is slowed follows.
pub const FULL_WIDTH_NOTE: &str = "The tool runs full width down a narrow gap here, with the feed slowed to as little as ";

/// What follows it where the feed is as slow as it is ever made: the bite may ask for less, so it
/// is not one of the sentences [`solidcraft_cam_model::level::QUIET_NOTES`] has.
const AT_THE_SLOWEST: &str = ", the slowest it is made. The cut may still be heavier there than asked: a smaller tool or stepdown makes it lighter";

/// [`FULL_WIDTH_NOTE`] with the least share of the cutting feed, `slowest`.
fn full_width_words(slowest: f64) -> String {
    let more = if slowest <= crate::adaptive::SLOW_MIN + 1e-9 { AT_THE_SLOWEST } else { "" };
    format!("{FULL_WIDTH_NOTE}{:.0}%{more}", 100.0 * slowest)
}

/// The part of `area` farthest from the walls stock stands along: up to `half` to either side of
/// its middle. Empty where no wall is, no middle that far from one, or one farther than `room`.
fn middle_strip<K: Regions>(
    kernel: &K,
    area: &[Region2],
    material: &[Region2],
    r: f64,
    half: f64,
    room: f64,
    stop: Stop,
) -> Result<Vec<Region2>, ToolpathError> {
    use crate::adaptive::{cut, grow};
    // Where the tool is in stock; and of that, where it may not stand.
    let near = grow(kernel, material, r, stop)?;
    let walls = cut(kernel, &near, area)?;
    if walls.is_empty() {
        return Ok(Vec::new());
    }
    let within = |d: f64| cut(kernel, area, &grow(kernel, &walls, d, stop)?);
    let in_stock = |g: &[Region2]| -> Result<bool, ToolpathError> {
        let clear = cut(kernel, g, &near)?;
        Ok(!g.is_empty() && (clear.is_empty() || !cut(kernel, g, &clear)?.is_empty()))
    };
    let (mut low, mut high) = (0.0, half);
    for _ in 0..40 {
        if !in_stock(&within(high)?)? {
            break;
        }
        (low, high) = (high, 2.0 * high);
        // Wider than is asked for already, and it only gets wider.
        if low > room {
            return Ok(Vec::new());
        }
    }
    while high - low > 0.02 * half {
        let m = 0.5 * (low + high);
        if in_stock(&within(m)?)? { low = m } else { high = m }
    }
    if low <= half || low > room { Ok(Vec::new()) } else { within(low - half) }
}

/// The squares still to cut, those that touch together.
fn groups<K>(level: &Level<'_, K>) -> Vec<Vec<usize>> {
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for k0 in 0..level.off.len() {
        if !level.marks.has(k0, LEFT) || !seen.insert(k0) {
            continue;
        }
        let mut run = vec![k0];
        let mut next = 0;
        while let Some(&k) = run.get(next) {
            next += 1;
            for n in level.sq.beside(k) {
                if level.marks.has(n, LEFT) && seen.insert(n) {
                    run.push(n);
                }
            }
        }
        out.push(run);
    }
    out
}

fn boxed(a: Vec2, b: Vec2) -> Region2 {
    let c = [a, Vec2::new(b.x, a.y), b, Vec2::new(a.x, b.y)];
    let segs = (0..4).map(|i| Seg2::Line { a: c[i], b: c[(i + 1) % 4] }).collect();
    Region2 { outer: cad_values::Loop2 { segs }, holes: Vec::new() }
}

#[cfg(test)]
mod tests {
    use cad_values::Loop2;
    use solidcraft_kernel::backend::Solidcore;

    use super::*;

    const IN: f64 = 25.4;

    thread_local! {
        /// The middles of the squares of stock that the last level cleared on this thread counts as
        /// cut, and the places it has the tool down as having been at.
        pub(super) static GONE: std::cell::RefCell<(Vec<Vec2>, Vec<Vec2>)> = const { std::cell::RefCell::new((Vec::new(), Vec::new())) };
    }

    fn block(w: f64, h: f64) -> Vec<Region2> {
        vec![boxed(Vec2::new(0.0, 0.0), Vec2::new(w, h))]
    }

    /// Two passes a 1.5 in tool takes side by side at a load of three quarters of it, `apart` more
    /// than its width: whether what stands between them is told.
    fn told_between(apart: f64) -> bool {
        let r = 0.75 * IN;
        let block = block(8.0 * IN, 6.0 * IN);
        let area = vec![boxed(Vec2::new(-2.0 * r, -2.0 * r), Vec2::new(8.0 * IN + 2.0 * r, 6.0 * IN + 2.0 * r))];
        let mut level = Level::new(&Solidcore, &area, &block, &[], r, 1.125 * IN, 0.0, Stop::NEVER).expect("a level");
        for y in [3.0 * IN - r - 0.5 * apart, 3.0 * IN + r + 0.5 * apart] {
            level.mark_along(&[Seg2::Line { a: Vec2::new(-1.5 * r, y), b: Vec2::new(8.0 * IN + 1.5 * r, y) }]);
        }
        level.look_for_slivers(Stop::NEVER).expect("looked for");
        // Between the two, away from what neither came near.
        groups(&level).iter().flatten().any(|k| {
            let p = level.sq.at(*k);
            (p.y - 3.0 * IN).abs() < 0.2 * IN && p.x > 0.0 && p.x < 8.0 * IN
        })
    }

    #[test]
    fn a_sliver_three_thousandths_wide_is_named_at_a_big_load() {
        assert!(told_between(0.003 * IN));
        assert!(told_between(0.001 * IN));
        // Two passes well over each other leave nothing, and nothing is said.
        assert!(!told_between(-0.05 * IN));
    }

    /// Asked tile by tile, and again where some of them are gone, each square is as far off as when
    /// every one of the others is asked.
    #[test]
    fn squares_asked_by_tiles_are_as_far_off_as_one_by_one() {
        let sq = Squares { size: 1.0, low: Vec2::new(0.0, 0.0), nx: 75, ny: 59 };
        let tiles = sq.nx.div_ceil(TILE) * sq.ny.div_ceil(TILE);
        // From the nearest square itself to about as far as the lot is wide.
        for least in [[1, 2, 5, 90], [130, 145, 146, 901], [1500, 1700, 1701, 4000]] {
            let mut was = vec![0u8; sq.nx * sq.ny];
            // Two lumps and a crumb, then less of them, then none.
            let mut stood = vec![false; sq.nx * sq.ny];
            for gone in 0..4 {
                let on = |k: usize| {
                    let (i, j) = (k % sq.nx, k / sq.nx);
                    let lump = (i + 2 * gone).pow(2) + j.pow(2) < 300 || i > 60 + 3 * gone && j > 40 && (i * j) % 7 != 0;
                    gone < 3 && (lump || gone == 0 && (i, j) == (40, 20))
                };
                // Told which tiles lost any, and asked of some tiles alone, it says the same.
                let mut went = vec![false; tiles];
                for (k, stood) in stood.iter_mut().enumerate() {
                    went[k / sq.nx / TILE * sq.nx.div_ceil(TILE) + k % sq.nx / TILE] |= *stood && !on(k);
                    *stood = on(k);
                }
                let ask = |by: &[bool], went: Option<&[bool]>| sq.steps_off(&on, by, &least, (&|k| was[k], &vec![None; tiles]), went);
                let found = ask(&vec![true; tiles], (gone > 0).then_some(&went));
                let some: Vec<bool> = (0..tiles).map(|t| t % 5 == 2 && t > 5).collect();
                assert_eq!(ask(&some, None), found.iter().filter(|f| some[f.0]).copied().collect::<Vec<_>>());
                for (t, now) in found {
                    let (x, y) = (t % sq.nx.div_ceil(TILE) * TILE, t / sq.nx.div_ceil(TILE) * TILE);
                    for (j, now) in (y..sq.ny).zip(&now) {
                        was[j * sq.nx + x..].iter_mut().take(sq.nx - x).zip(now).for_each(|(w, n)| *w = *n);
                    }
                }
                let held: Vec<usize> = (0..sq.nx * sq.ny).filter(|k| on(*k)).collect();
                for (k, told) in was.iter().enumerate() {
                    let off = |n: &usize| (n % sq.nx).abs_diff(k % sq.nx).pow(2) + (n / sq.nx).abs_diff(k / sq.nx).pow(2);
                    let nearest = held.iter().map(off).min().unwrap_or(usize::MAX);
                    assert_eq!(usize::from(*told), least.iter().filter(|l| nearest >= **l).count(), "square {k} of {least:?}, time {gone}");
                }
            }
        }
    }

    /// Stock is counted as cut only where the tool goes: a pass left out for what little it took had
    /// left some of it so, with no line there and nothing said.
    #[test]
    fn stock_counts_as_cut_only_where_the_tool_goes() {
        let feeds = Feeds {
            spindle_rpm: 8000.0,
            cutting: 100.0 * IN,
            plunge: 20.0 * IN,
            ramp: 50.0 * IN,
            coolant: solidcraft_cam_model::Coolant::Flood,
            feed_plane: None,
            light_cuts: 1.0,
            both_ways: false,
            link: None,
        };
        let entry = Entry { from: 1.0, ramp_angle: Some(0.05), helix_diameter: None, retract_height: 5.0, clearance_height: 10.0, radial_stock: 0.0 };
        let l = |w: f64, h: f64, x: f64, y: f64| {
            let p = [(0.0, 0.0), (w, 0.0), (w, y), (x, y), (x, h), (0.0, h)].map(|(x, y)| Vec2::new(x * IN, y * IN));
            vec![Region2 { outer: Loop2 { segs: (0..6).map(|i| Seg2::Line { a: p[i], b: p[(i + 1) % 6] }).collect() }, holes: Vec::new() }]
        };
        let mut wrong = Vec::new();
        for (name, floor) in [("pocket", block(1.3 * IN, IN)), ("long pocket", block(3.1 * IN, 1.2 * IN)), ("corner", l(2.6, 2.1, 1.1, 0.9))] {
            for (tool, load) in [(0.375, 0.4), (0.25, 0.3), (0.25, 0.05)] {
                let r = tool * IN;
                let area = crate::offset::offset_regions(&Solidcore, &floor, -r).expect("room for the tool");
                let cutter = Cutter { radius: r, centre_cutting: None, corner: 0.0 };
                let laid =
                    cleared(&Solidcore, &area, &floor, cutter, load * IN, &feeds, &entry, Stop::NEVER, &[], (&[], false), &|_| {}).expect("cleared");
                let mut lines = SegGrid::new(r);
                laid.cut.iter().flat_map(|c| &c.1).for_each(|s| lines.push(*s));
                let (cut, been) = GONE.take();
                assert!(cut.len() > 100, "{name}: {} squares", cut.len());
                let off = |places: &[Vec2], by: f64| places.iter().filter(|p| lines.near(**p, by).is_empty()).count();
                let (missed, never) = (off(&cut, r), off(&been, 0.02 * r));
                if missed + never > 0 {
                    wrong.push(format!("{name}, {tool} at {load}: {missed} squares of {}, {never} places of {}", cut.len(), been.len()));
                }
            }
        }
        assert!(wrong.is_empty(), "{wrong:?}");
    }

    /// The square with most stock by it, remembered from pass to pass, is the one found by asking all
    /// of them each time, also after stock is put back.
    #[test]
    fn the_place_with_most_stock_is_the_same_remembered_or_not() {
        let r = 0.125 * IN;
        let block = block(IN, IN);
        let area = vec![boxed(Vec2::new(-r, -r), Vec2::new(IN + r, IN + r))];
        let mut level = Level::new(&Solidcore, &area, &block, &[], r, 0.025 * IN, 0.1, Stop::NEVER).expect("a level");
        let run: Vec<usize> = (0..level.off.len()).step_by(37).collect();
        let mut remembered = 0;
        for i in 0..12 {
            // Passes here and there; every third time what they took is kept in mind, then put back.
            let y = 0.08 * IN * f64::from(i * 5 % 12);
            level.steps.clear();
            level.mark_along(&[Seg2::Line { a: Vec2::new(-r, y), b: Vec2::new(0.6 * IN, y) }]);
            if i % 3 == 2 {
                level.unmark(0);
                level.keep_in(&area, 0.0);
            }
            level.asked += 1;
            let most = level.most_stock(&run, 0);
            let kept = std::mem::take(&mut level.by);
            remembered += kept.values().filter(|b| b.1 < level.asked).count();
            let each: Vec<usize> = run.iter().map(|k| level.stock_by(*k)).collect();
            let first = (0..run.len()).reduce(|a, b| if each[b] > each[a] { b } else { a });
            assert_eq!(most, first, "time {i}");
            level.by = kept;
        }
        assert!(remembered > 0, "nothing was remembered");
    }

    /// Where the squares say that nothing stands near the tool, the lines it was cut along say so too.
    #[test]
    fn floor_told_open_has_nothing_to_bite() {
        let (r, gap) = (0.125 * IN, 0.1);
        let block = block(IN, IN);
        let area = vec![boxed(Vec2::new(-r, -r), Vec2::new(IN + r, IN + r))];
        let mut level = Level::new(&Solidcore, &area, &block, &[], r, 0.025 * IN, gap, Stop::NEVER).expect("a level");
        // Two rows of passes, and a sliver too thin for a square between the last two.
        let line = |y: f64| Seg2::Line { a: Vec2::new(-r, y), b: Vec2::new(0.7 * IN, y) };
        let mut cut: Vec<Seg2> = (0..30).map(|i| line(0.02 * IN * f64::from(i))).collect();
        cut.push(line(0.58 * IN + 2.0 * r + 0.02));
        level.mark_along(&cut);
        let exact = Exact::new(&Solidcore, &block, r, gap, std::iter::once(&cut));
        let (mut open, mut near) = (0, 0);
        for (i, j) in (0..=60).flat_map(|i| (0..=60).map(move |j| (i, j))) {
            let p = Vec2::new(f64::from(i), f64::from(j)) * (IN / 60.0);
            let bite = [1.0, -1.0].map(|x| exact.bite(r + gap, p, Vec2::new(x, 0.0), (cut.len(), None), None).expect("a bite"));
            if level.open(p, r + gap, false) {
                assert_eq!(bite, [0.0; 2], "at {p:?}");
                open += 1;
            } else if bite == [0.0; 2] {
                near += 1;
            }
            assert!(!level.open(p, r + gap, true) || level.open(p, r + gap, false), "at {p:?}");
        }
        assert!(open > 200, "{open}");
        // It says so nearly everywhere it is so: within the circle, where stock stands inside it, the
        // bite of its rim is nothing too.
        assert!(near < open, "{near} of {open}");
    }

    #[test]
    fn progress_goes_up_while_one_level_is_worked_out() {
        let r = 0.25 * IN;
        let (area, stock) = (vec![boxed(Vec2::new(-r, -r), Vec2::new(4.0 * IN + r, 3.0 * IN + r))], block(4.0 * IN, 3.0 * IN));
        let feeds = Feeds {
            spindle_rpm: 8000.0,
            cutting: 5080.0,
            plunge: 254.0,
            ramp: 254.0,
            coolant: solidcraft_cam_model::Coolant::Flood,
            feed_plane: None,
            both_ways: false,
            link: None,
            light_cuts: 1.0,
        };
        let entry = Entry { from: 0.0, ramp_angle: None, helix_diameter: None, retract_height: 5.0, clearance_height: 15.0, radial_stock: 0.0 };
        let cutter = Cutter { radius: r, centre_cutting: None, corner: 0.0 };
        let told = std::sync::Mutex::new(Vec::new());
        laid(&Solidcore, &area, &stock, cutter, 0.05 * IN, &feeds, &entry, Stop::NEVER, &[], &|f| told.lock().expect("one at a time").push(f))
            .expect("passes");
        let told = told.into_inner().expect("done");
        assert!(told.windows(2).all(|w| w[1] >= w[0]), "it goes back: {told:?}");
        assert_eq!(told.last(), Some(&1.0));
        assert!((1..10).all(|i| told.iter().any(|f| (f - 0.1 * f64::from(i)).abs() < 0.1)), "it jumps: {told:?}");
    }
}
