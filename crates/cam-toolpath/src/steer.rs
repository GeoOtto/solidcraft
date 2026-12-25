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
//! No strategy uses it yet: it is here to be compared with [`crate::adaptive`].

use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::f64::consts::{FRAC_PI_2, TAU};

use cad_values::{Region2, Seg2, Vec2};
use solidcraft_cam_model::{Finding, FindingKind, MoveRole};
use solidcraft_cam_smooth::{Arc, Fitted, Guard, fit_run};
use solidcraft_kernel_api::regions::{RegionPlace, Regions};
use solidcraft_math::prelude::*;

use crate::adaptive::{Cleared, Entry, sample_spacing, slow_factor, slow_tolerance};
use crate::build::{Path, v3};
use crate::engagement::{SegGrid, engagement_by_spans, side_cut_angle};
use crate::geom2::{TOL, check_regions};
use crate::place::Places;
use crate::{Cutter, Feeds, Stop, ToolpathError};

/// A step of the tool along a pass, as a share of its radius.
const STEP: f64 = 0.05;
/// The tightest bend of a pass off the walls, as a share of the tool's radius.
const BEND: f64 = 0.25;
/// Squares to the load, and to the tool's radius at the least.
const SQUARES_PER_LOAD: f64 = 6.0;
const SQUARES_PER_RADIUS: f64 = 10.0;
/// The most squares a level is laid out in; a bigger one is laid out coarser.
const MOST_SQUARES: f64 = 4.0e6;
/// How far (mm) a pass keeps inside the area, so that its fitted arcs do not leave it.
const KEEP_IN: f64 = 0.006;
/// How far (mm) the fitted lines and arcs may lie from the steps.
const FIT: f64 = 0.004;
/// A bite under this (radians) is none.
const NO_BITE: f64 = 0.02;
/// What a place with no bite, but nearer than a link's gap to stock, is told as (radians).
const BESIDE: f64 = 2e-6;
/// How near under the load a step is steered, as a share of it.
const AIM_WITHIN: f64 = 0.01;
/// Stock this thick (mm, .001 in) left on a wall is cut along it at the end.
const WALL_STEP: f64 = 0.0254;
/// Rays a bite is looked at by, over the front half of the tool.
const RAYS: usize = 36;
/// How much (radians) a pass may turn into the stock as it starts, from along the stock's edge.
const TURN_IN: f64 = 1.45;

/// Where the area is no wider than this share of the tool's radius to either side of its middle, a
/// pass across it would be shorter than its own bends: the tool goes along it, full width, slowed.
const TIGHT: f64 = 0.12;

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
        let i = ((p.x - self.low.x) / self.size).round().clamp(0.0, (self.nx - 1) as f64) as usize;
        let j = ((p.y - self.low.y) / self.size).round().clamp(0.0, (self.ny - 1) as f64) as usize;
        j * self.nx + i
    }

    fn beside(&self, k: usize) -> impl Iterator<Item = usize> + '_ {
        const ROUND: [(i64, i64); 8] = [(1, 0), (1, 1), (0, 1), (-1, 1), (-1, 0), (-1, -1), (0, -1), (1, -1)];
        let (i, j) = ((k % self.nx) as i64, (k / self.nx) as i64);
        ROUND.into_iter().filter_map(move |(a, b)| {
            let (x, y) = (i + a, j + b);
            (x >= 0 && y >= 0 && x < self.nx as i64 && y < self.ny as i64).then_some(y as usize * self.nx + x as usize)
        })
    }

    /// Columns and rows (from, to, both in) that hold everything within `d` of `lo`..`hi`.
    fn window(&self, lo: Vec2, hi: Vec2, d: f64) -> [usize; 4] {
        let c = |v: f64, l: f64, n: usize, up: bool| {
            let t = (v - l) / self.size;
            (if up { t.ceil() } else { t.floor() }).clamp(0.0, (n - 1) as f64) as usize
        };
        [
            c(lo.x - d, self.low.x, self.nx, false),
            c(lo.y - d, self.low.y, self.ny, false),
            c(hi.x + d, self.low.x, self.nx, true),
            c(hi.y + d, self.low.y, self.ny, true),
        ]
    }

    /// Which squares' middles lie in `regions`, row by row.
    fn filled(&self, regions: &[Region2]) -> Vec<bool> {
        let mut out = vec![false; self.nx * self.ny];
        for region in regions {
            for j in 0..self.ny {
                // A hair off the row, so that no corner lies on it.
                let y = self.low.y + j as f64 * self.size + 1.234e-7;
                let mut xs: Vec<f64> = Vec::new();
                for s in region.loops().flat_map(|l| &l.segs) {
                    crossings_at(s, y, &mut xs);
                }
                xs.sort_by(f64::total_cmp);
                for pair in xs.chunks_exact(2) {
                    let a = ((pair[0] - self.low.x) / self.size).ceil().max(0.0) as usize;
                    let b = ((pair[1] - self.low.x) / self.size).floor();
                    if b < 0.0 {
                        continue;
                    }
                    for i in a..=(b as usize).min(self.nx - 1) {
                        out[j * self.nx + i] = true;
                    }
                }
            }
        }
        out
    }

    /// The squares within `d` of a side of `regions`.
    fn near_sides(&self, regions: &[Region2], d: f64) -> Vec<bool> {
        let mut out = vec![false; self.nx * self.ny];
        for s in regions.iter().flat_map(|g| g.loops()).flat_map(|l| &l.segs) {
            let n = (s.length() / (0.5 * self.size)).ceil().max(1.0) as usize;
            for t in 0..=n {
                let p = s.point_at(t as f64 / n as f64);
                let [i0, j0, i1, j1] = self.window(p, p, d + 0.5 * self.size);
                for j in j0..=j1 {
                    for i in i0..=i1 {
                        out[j * self.nx + i] = true;
                    }
                }
            }
        }
        out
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

/// How far each square of the window `w` is from the nearest one of `on`, mm, exactly (between
/// middles): two passes of the lower envelope of parabolas.
fn distances(on: &dyn Fn(usize, usize) -> bool, w: [usize; 4], size: f64) -> Vec<f64> {
    const FAR: f64 = 1e12;
    let (nx, ny) = (w[2] - w[0] + 1, w[3] - w[1] + 1);
    let mut f = vec![FAR; nx * ny];
    for j in 0..ny {
        for i in 0..nx {
            if on(i + w[0], j + w[1]) {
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

/// Where the tool's centre has been, a point a step.
struct Been {
    size: f64,
    low: Vec2,
    nx: usize,
    ny: usize,
    held: Vec<Vec<Vec2>>,
}

impl Been {
    fn new(low: Vec2, high: Vec2, size: f64) -> Been {
        let n = |a: f64, b: f64| ((b - a) / size).ceil().max(1.0) as usize + 1;
        let (nx, ny) = (n(low.x, high.x), n(low.y, high.y));
        Been { size, low, nx, ny, held: vec![Vec::new(); nx * ny] }
    }

    fn cell(&self, p: Vec2) -> (i64, i64) {
        (((p.x - self.low.x) / self.size).floor() as i64, ((p.y - self.low.y) / self.size).floor() as i64)
    }

    fn add(&mut self, p: Vec2) {
        let (i, j) = self.cell(p);
        if i >= 0 && j >= 0 && (i as usize) < self.nx && (j as usize) < self.ny {
            self.held[j as usize * self.nx + i as usize].push(p);
        }
    }

    fn within(&self, p: Vec2, r: f64) -> bool {
        let (i, j) = self.cell(p);
        let n = (r / self.size).ceil() as i64;
        let r2 = r * r;
        let inside = |x: i64, y: i64| x >= 0 && y >= 0 && (x as usize) < self.nx && (y as usize) < self.ny;
        for y in j - n..=j + n {
            for x in i - n..=i + n {
                if !inside(x, y) {
                    continue;
                }
                let held = &self.held[y as usize * self.nx + x as usize];
                if held.is_empty() {
                    continue;
                }
                // The bucket's near and far sides from `p`.
                let near = |v: f64, k: i64| (k as f64 * self.size - v).max(v - (k + 1) as f64 * self.size).max(0.0);
                let far = |v: f64, k: i64| (v - k as f64 * self.size).max((k + 1) as f64 * self.size - v);
                let q = p - self.low;
                let (nx, ny, fx, fy) = (near(q.x, x), near(q.y, y), far(q.x, x), far(q.y, y));
                if nx * nx + ny * ny >= r2 {
                    continue;
                }
                if fx * fx + fy * fy < r2 || held.iter().any(|q| (*q - p).dot(*q - p) < r2) {
                    return true;
                }
            }
        }
        false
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
    /// Per square: the tool's centre may stand there; well inside; stock there; near its outline.
    may: Vec<bool>,
    deep: Vec<bool>,
    solid: Vec<bool>,
    edge: Vec<bool>,
    /// Per square: wholly cut; touched by the tool at all; still to cut (its middle).
    cut: Vec<bool>,
    touched: Vec<bool>,
    left: Vec<bool>,
    /// The area is too narrow there for passes across it.
    tight: Vec<bool>,
    /// How far the nearest square still to cut is, up to `far`.
    off: Vec<f64>,
    /// How many squares have been cut.
    taken: usize,
    far: f64,
    been: Been,
    /// For [`Level::way`]: how far each square is and the one before it, endless between askings.
    way_back: Vec<(f64, u32)>,
    /// The squares passes can begin from, with the way along the stock and whether it is an end.
    front: std::collections::BTreeMap<usize, Option<(Vec2, bool)>>,
}

/// How a pass is held: the bite it aims at, the most it may take, and its tightest bend.
#[derive(Clone, Copy)]
struct Hold {
    aim: f64,
    most: f64,
    bend: f64,
}

impl<K: Regions> Level<'_, K> {
    /// Whether the tool's centre may stand at `p`, `keep` inside the area's sides.
    fn may_stand(&self, p: Vec2, keep: f64) -> Result<bool, ToolpathError> {
        if self.deep[self.sq.of(p)] {
            return Ok(true);
        }
        let mut inside = false;
        for g in &self.room {
            inside |= g.place(self.kernel, p)? != RegionPlace::Outside;
        }
        Ok(inside && (keep <= 0.0 || self.room_sides.near(p, keep).is_empty()))
    }

    /// Whether stock is left to cut under the area's piece `i`.
    fn stands_in(&self, i: usize) -> bool {
        (0..self.left.len()).any(|k| self.may[k] && self.off[k] < self.r && self.room.get(i).is_some_and(|g| g.around(self.sq.at(k)) != 0))
    }

    fn stands(&self, p: Vec2) -> Result<bool, ToolpathError> {
        let k = self.sq.of(p);
        if self.cut[k] || (!self.edge[k] && !self.solid[k]) {
            return Ok(false);
        }
        if self.edge[k] {
            let mut inside = false;
            for g in &self.stock {
                inside |= g.place(self.kernel, p)? == RegionPlace::Inside;
            }
            if !inside {
                return Ok(false);
            }
        }
        Ok(!self.touched[k] || !self.been.within(p, self.r))
    }

    /// How much of the front half of the tool's edge is in stock at `at`, going along `way`.
    fn bite(&self, at: Vec2, way: Vec2) -> Result<f64, ToolpathError> {
        let step = std::f64::consts::PI / RAYS as f64;
        let (sin, cos) = step.det_sin_cos();
        // A hair inside, so that an edge the tool runs along is not counted.
        let r = self.r * 0.9999;
        let mut ray = Vec2::new(way.y, -way.x);
        let mut was = self.stands(at + ray * r)?;
        let mut sum = 0.0;
        for _ in 0..RAYS {
            let next = Vec2::new(ray.x * cos - ray.y * sin, ray.x * sin + ray.y * cos);
            let now = self.stands(at + next * r)?;
            if was && now {
                sum += step;
            } else if was != now {
                let (mut a, mut b) = (0.0, 1.0);
                for _ in 0..8 {
                    let m = 0.5 * (a + b);
                    let u = ray * (1.0 - m) + next * m;
                    if self.stands(at + u * (r / u.length()))? == was { a = m } else { b = m }
                }
                sum += step * if was { a } else { 1.0 - b };
            }
            (ray, was) = (next, now);
        }
        Ok(sum)
    }

    /// The tool has been at `c`.
    fn mark(&mut self, c: Vec2) {
        self.been.add(c);
        let near = 0.75 * self.sq.size;
        let [i0, j0, i1, j1] = self.sq.window(c, c, self.r + near);
        for j in j0..=j1 {
            for i in i0..=i1 {
                let k = j * self.sq.nx + i;
                let d = self.sq.at(k).dist(c);
                if d <= self.r + near {
                    self.touched[k] = true;
                    self.cut[k] |= d <= self.r - near;
                    if self.left[k] && d <= self.r {
                        self.left[k] = false;
                        self.taken += 1;
                    }
                }
            }
        }
    }

    /// Brings [`Level::off`] up to date round `lo`..`hi`, where the tool's centre has been.
    fn refresh(&mut self, lo: Vec2, hi: Vec2) {
        let w = self.sq.window(lo, hi, self.r + 2.0 * self.far);
        let to = self.sq.window(lo, hi, self.r + self.far);
        let nx = self.sq.nx;
        let d = distances(&|i, j| self.left[j * nx + i], w, self.sq.size);
        let wide = w[2] - w[0] + 1;
        for j in to[1]..=to[3] {
            for i in to[0]..=to[2] {
                self.off[j * nx + i] = d[(j - w[1]) * wide + i - w[0]].min(self.far);
            }
        }
        self.front_in(to);
    }

    /// Whether the tool stands clear of stock in square `k`.
    fn clear(&self, k: usize) -> bool {
        self.may[k] && self.off[k] >= self.r
    }

    /// The next step of a pass standing at `at` and going along `heading`: where to, the heading
    /// there and its bite. It turns right, into the stock, by at most `right` and as far as the
    /// load allows, or left, off it, as tightly as a pass may, or tighter where the area's edge
    /// does. `None` where the area lets it nowhere.
    fn next(&self, at: Vec2, heading: f64, right: f64, hold: Hold) -> Result<Option<(Vec2, f64, f64)>, ToolpathError> {
        let s = STEP * self.r;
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
        let bite = |h: f64| self.bite(to(h), Vec2::from_angle(h));
        let mut over = bite(a)?;
        if over <= hold.aim {
            return Ok(Some((to(a), a, over)));
        }
        let mut took = bite(b)?;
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
            for i in 0..steps {
                let right = if i == 0 { (TURN_IN * share).max(bend) } else { bend };
                let Some((to, h, took)) = self.next(at, heading, right, hold)? else { break };
                if took > hold.most {
                    continue 'turn;
                }
                (at, heading) = (to, h);
            }
            return Ok(Some(TURN_IN * share));
        }
        Ok(None)
    }

    /// A pass from `from`, going along `way` to begin with, stock on its right.
    fn pass(&mut self, from: Vec2, way: Vec2, hold: Hold, stop: Stop) -> Result<Vec<Vec2>, ToolpathError> {
        let s = STEP * self.r;
        let bend = s / hold.bend;
        let Some(turn) = self.turn_in(from, way, hold)? else { return Ok(Vec::new()) };
        let mut right = turn.max(bend);
        let (mut at, mut heading) = (from, way.angle());
        let mut out = vec![from];
        let mut kept = 1;
        let mut idle = 0.0;
        loop {
            if out.len() % 64 == 0 {
                stop.check()?;
            }
            let Some((to, h, took)) = self.next(at, heading, right, hold)? else { break };
            right = bend;
            if took > hold.most || !self.may_stand(to, 0.0)? {
                break;
            }
            (at, heading) = (to, h);
            self.mark(at);
            out.push(at);
            if took < NO_BITE {
                idle += s;
                if idle > 0.6 * self.r {
                    break;
                }
            } else {
                idle = 0.0;
                kept = out.len();
            }
        }
        out.truncate(kept);
        Ok(out)
    }

    /// Looks again at the squares of `w` for the front: floor the tool stands clear on beside stock.
    fn front_in(&mut self, w: [usize; 4]) {
        let sq = &self.sq;
        let ahead = |n: usize| self.may[n] && !self.clear(n);
        let mut now = Vec::new();
        for j in w[1]..=w[3] {
            for i in w[0]..=w[2] {
                let k = j * sq.nx + i;
                now.push((k, self.clear(k) && sq.beside(k).any(ahead)));
            }
        }
        for (k, on) in now {
            if on {
                self.front.insert(k, None);
            } else {
                self.front.remove(&k);
            }
        }
        // Which way the stock runs there, it lying to the right, and whether any front is behind.
        let sq = &self.sq;
        let ahead = |n: usize| self.may[n] && !self.clear(n);
        let mut found = Vec::new();
        let reach = 5;
        for j in w[1].saturating_sub(reach)..=(w[3] + reach).min(sq.ny - 1) {
            for (&k, _) in self.front.range(j * sq.nx + w[0].saturating_sub(reach)..=j * sq.nx + (w[2] + reach).min(sq.nx - 1)) {
                let p = sq.at(k);
                let mut to = Vec2::new(0.0, 0.0);
                let [i0, j0, i1, j1] = sq.window(p, p, 3.0 * sq.size);
                for n in (j0..=j1).flat_map(|j| (i0..=i1).map(move |i| (i, j))).map(|(i, j)| j * sq.nx + i).filter(|n| ahead(*n)) {
                    to = to + (sq.at(n) - p);
                }
                let Some(way) = to.normalized().map(|u| Vec2::new(-u.y, u.x)) else { continue };
                let [i0, j0, i1, j1] = sq.window(p, p, 4.0 * sq.size);
                let behind = (j0..=j1).flat_map(|j| (i0..=i1).map(move |i| (i, j))).map(|(i, j)| j * sq.nx + i).any(|n| {
                    let d = sq.at(n) - p;
                    n != k && d.dot(way) < -0.5 * d.length() && self.front.contains_key(&n)
                });
                found.push((k, (way, !behind)));
            }
        }
        for (k, f) in found {
            self.front.insert(k, Some(f));
        }
    }

    /// Where passes can begin: per stretch of the front, its end the stock lies ahead of on the
    /// right, and the way along the stock there. All the way round an island or a hole: anywhere.
    fn starts(&self) -> Vec<(usize, Vec2)> {
        let mut seen = std::collections::HashSet::new();
        let mut out = Vec::new();
        for &k0 in self.front.keys() {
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
            let found = |k: &usize| self.front.get(k).copied().flatten().map(|(way, first)| (*k, way, first));
            let before = out.len();
            out.extend(run.iter().filter_map(found).filter(|f| f.2).map(|f| (f.0, f.1)));
            if out.len() == before {
                out.extend(run.iter().find_map(found).map(|f| (f.0, f.1)));
            }
        }
        out
    }

    /// The shortest way over floor the tool stands clear on, from `from` to the nearest square that
    /// `there` takes, up to `most` off: the squares in turn, that one last.
    fn way(&mut self, from: Vec2, most: f64, there: &dyn Fn(&Squares, usize) -> bool) -> Option<Vec<usize>> {
        let sq = &self.sq;
        let mut open = BinaryHeap::new();
        let micro = |d: f64| (d * 1e6) as u64;
        let first = sq.of(from);
        let mut seen = vec![first];
        let mut end = None;
        self.way_back[first] = (0.0, u32::MAX);
        open.push((Reverse(0), first));
        while let Some((Reverse(w), k)) = open.pop() {
            let d = self.way_back[k].0;
            if w > micro(d) {
                continue;
            }
            if d > most {
                break;
            }
            if there(sq, k) {
                end = Some(k);
                break;
            }
            for n in sq.beside(k).filter(|n| self.may[*n] && self.off[*n] >= self.r) {
                // Beside the stock a link runs at the cutting feed: a little farther off is quicker.
                let slow = if self.off[n] < self.r + self.gap + sq.size { 2.0 } else { 1.0 };
                let to = d + slow * sq.at(n).dist(sq.at(k));
                if to + 1e-9 < self.way_back[n].0 {
                    self.way_back[n] = (to, k as u32);
                    seen.push(n);
                    open.push((Reverse(micro(to)), n));
                }
            }
        }
        let mut out = Vec::new();
        while let Some(k) = end {
            out.push(k);
            let back = self.way_back[k].1;
            end = (back != u32::MAX).then_some(back as usize);
        }
        for k in seen {
            self.way_back[k] = (f64::INFINITY, u32::MAX);
        }
        out.reverse();
        (!out.is_empty()).then_some(out)
    }

    /// Whether the tool goes straight from `a` to `b` without touching stock or leaving the area.
    fn straight(&self, a: Vec2, b: Vec2) -> Result<bool, ToolpathError> {
        let Some(way) = (b - a).normalized() else { return Ok(true) };
        let n = (a.dist(b) / self.sq.size).ceil().max(1.0) as usize;
        for i in 1..=n {
            let p = a + (b - a) * (i as f64 / n as f64);
            if !self.may_stand(p, 0.0)? || self.bite(p, way)? > 0.0 {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// The squares `way` goes through as few straight legs.
    fn pulled(&self, way: &[Vec2]) -> Result<Vec<Vec2>, ToolpathError> {
        let mut out: Vec<Vec2> = way.first().copied().into_iter().collect();
        let mut i = 0;
        while i + 1 < way.len() {
            let (mut good, mut hop) = (i + 1, 2);
            while i + hop < way.len() && self.straight(way[i], way[i + hop])? {
                good = i + hop;
                hop *= 2;
            }
            let mut bad = (i + hop).min(way.len());
            while bad - good > 1 {
                let m = (good + bad) / 2;
                if self.straight(way[i], way[m])? { good = m } else { bad = m }
            }
            out.push(way[good]);
            i = good;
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
        arc.points(from, 0.01).iter().all(|p| self.0.may_stand(Vec2::new(p[0], p[1]), 0.0).unwrap_or(false))
    }
}

/// `points` as lines and arcs within [`FIT`].
fn fitted<K: Regions>(level: &Level<'_, K>, points: &[Vec2], stop: Stop) -> Result<Vec<Seg2>, ToolpathError> {
    let flat: Vec<[f64; 3]> = points.iter().map(|p| [p.x, p.y, 0.0]).collect();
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
    Ok(out)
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
    /// `count` segments and `last` have been cut.
    fn bite(&self, radius: f64, at: Vec2, way: Vec2, count: usize, last: Option<Seg2>) -> Result<f64, ToolpathError> {
        engagement_by_spans(self.kernel, &self.places, &self.walls, (&self.swept, count, last), at, [radius, self.r], way)
    }

    fn at(&self, s: &Sample, gap: f64) -> Result<(f64, f64), ToolpathError> {
        let Some(seg) = self.swept.segs.get(s.seg) else { return Ok((s.done, 0.0)) };
        let len = seg.length();
        let behind = s.t - (1e-3 / len.max(TOL)).min(s.t);
        let last = (behind * len > 1e-4).then(|| seg.part(0.0, behind));
        let (at, way) = (seg.point_at(s.t), seg.derivative(s.t));
        let mut bite = self.bite(self.r, at, way, s.seg, last)?;
        if bite <= 1e-6 {
            let near = self.bite(self.r + gap, at, way, s.seg, last)? + self.bite(self.r + gap, at, way * -1.0, s.seg, last)?;
            bite = if near > 1e-6 { BESIDE } else { 0.0 };
        }
        Ok((s.done, bite))
    }

    /// `(how far along, bite)` every so often along each of `runs`, those it was made with, on all
    /// cores. A bite of nothing is told as 0 only where the tool is `gap` off everything too, else
    /// as a hair over it.
    fn along<'s>(&self, runs: impl Iterator<Item = &'s Vec<Seg2>>, gap: f64, stop: Stop) -> Result<Vec<Vec<(f64, f64)>>, ToolpathError> {
        let spacing = sample_spacing(self.r);
        let mut samples = Vec::new();
        let (mut seg, mut count) = (0, 0);
        for (run, segs) in runs.enumerate() {
            let mut before = 0.0;
            for s in segs {
                let len = s.length();
                let n = (len / spacing).ceil().max(1.0) as usize;
                for j in 1..=n {
                    let t = j as f64 / n as f64;
                    samples.push(Sample { run, done: before + t * len, seg, t });
                }
                before += len;
                seg += 1;
            }
            count = run + 1;
        }
        let chunks: Vec<&[Sample]> = samples.chunks(64).collect();
        let bites = solidcraft_cam_par::try_map(chunks.len(), |i| {
            stop.check()?;
            chunks.get(i).into_iter().flat_map(|c| c.iter()).map(|s| self.at(s, gap)).collect::<Result<Vec<_>, _>>()
        })?;
        let mut out = vec![Vec::new(); count];
        for (s, b) in samples.iter().zip(bites.into_iter().flatten()) {
            if let Some(o) = out.get_mut(s.run) {
                o.push(b);
            }
        }
        Ok(out)
    }
}

/// Whether the squares `a` and `b` lie side by side, or are the same.
fn beside(sq: &Squares, a: usize, b: usize) -> bool {
    a == b || sq.beside(b).any(|n| n == a)
}

/// The stretches of `area`'s edges along which more than [`WALL_STEP`] of stock is left once `cut`
/// has run: where one pass began or ended beside the next. Each is a pass along the wall, climb.
fn steps_on_walls<K: Regions>(
    kernel: &K,
    area: &[Region2],
    material: &[Region2],
    cut: &[(Run, Vec<Seg2>)],
    r: f64,
    stop: Stop,
) -> Result<Vec<Vec<Seg2>>, ToolpathError> {
    let exact = Exact::new(kernel, material, r, 0.0, cut.iter().map(|c| &c.1));
    let least = side_cut_angle(WALL_STEP.min(r), r);
    let mut out = Vec::new();
    for l in area.iter().flat_map(|g| g.loops()) {
        // Pieces a little longer than a step is wide, and which of them have stock ahead.
        let mut parts: Vec<Seg2> = Vec::new();
        for s in &l.segs {
            let n = (s.length() / (0.15 * r)).ceil().max(1.0) as usize;
            parts.extend((0..n).map(|i| s.part(i as f64 / n as f64, (i + 1) as f64 / n as f64)));
        }
        let on = solidcraft_cam_par::try_map(parts.len(), |i| {
            stop.check()?;
            let Some(part) = parts.get(i) else { return Ok(false) };
            for t in [0.0, 0.5] {
                if exact.bite(r, part.point_at(t), part.derivative(t), usize::MAX, None)? > least {
                    return Ok(true);
                }
            }
            Ok(false)
        })?;
        let pieces: Vec<(Seg2, bool)> = parts.into_iter().zip(on).collect();
        // From a piece with nothing, so that no stretch is cut in two at the loop's joint.
        let n = pieces.len();
        let first = pieces.iter().position(|p| !p.1).unwrap_or(0);
        let on = |i: usize| pieces[(first + i) % n].1;
        let mut run: Vec<Seg2> = Vec::new();
        for i in 0..n {
            // The piece before a stretch leads into it, the one after out, and short gaps are run over.
            if on(i) || (1..=3).any(|d| i + d < n && on(i + d)) && (!run.is_empty() || i + 1 < n && on(i + 1)) || (i > 0 && on(i - 1)) {
                run.push(pieces[(first + i) % n].0);
            } else if !run.is_empty() {
                out.push(crate::adaptive::merge_runs(&std::mem::take(&mut run), false));
            }
        }
        if !run.is_empty() {
            out.push(crate::adaptive::merge_runs(&run, false));
        }
    }
    Ok(out)
}

/// The feed along a pass by its bites: slowed where they are over `limit`, `idle` times the cutting
/// feed where there is none.
fn paced(bites: &[(f64, f64)], limit: f64, idle: f64) -> Vec<(f64, f64, f64)> {
    let mut out: Vec<(f64, f64, f64)> = Vec::new();
    let (mut from, mut was) = (0.0, bites.first().map_or(0.0, |b| b.1));
    for &(to, bite) in bites {
        let worst = bite.max(was);
        let f = if worst > limit + slow_tolerance(limit) {
            slow_factor(limit, worst)
        } else if worst <= 1e-6 {
            idle
        } else {
            1.0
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

/// What [`clear_level`] found on its way, for comparing.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Told {
    /// `(length, bite)` along the passes, mm and radians.
    pub bites: Vec<(f64, f64)>,
    /// The worst bite on a link: 0 when every link is clear.
    pub link_bite: f64,
    pub passes: usize,
    pub links: usize,
    pub lifts: usize,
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
    let mut bounds = area.iter().flat_map(|g| &g.outer.segs).map(|s| s.bounds());
    let Some(first) = bounds.next() else { return Err(ToolpathError::NoGeometry) };
    let (low, high) = bounds
        .fold((first.min, first.max), |(a, b), c| (Vec2::new(a.x.min(c.min.x), a.y.min(c.min.y)), Vec2::new(b.x.max(c.max.x), b.y.max(c.max.y))));
    let rim = Vec2::new(r + 1.0, r + 1.0);
    let (low, high) = (low - rim, high + rim);
    let wide = high - low;
    let size = (ae / SQUARES_PER_LOAD).min(r / SQUARES_PER_RADIUS).max((wide.x * wide.y / MOST_SQUARES).sqrt());
    let sq = Squares { size, low, nx: (wide.x / size) as usize + 2, ny: (wide.y / size) as usize + 2 };
    stop.check()?;
    let may = sq.filled(area);
    let near = sq.near_sides(area, KEEP_IN + size);
    let solid = sq.filled(material);
    let edge = sq.near_sides(material, size);
    // Stock no tool can get at is none of its work.
    let whole = [0, 0, sq.nx - 1, sq.ny - 1];
    let reach = distances(&|i, j| may[j * sq.nx + i], whole, size);
    let left: Vec<bool> = solid.iter().zip(&reach).map(|(s, d)| *s && *d <= r - size).collect();
    // Open the area by a disc: what no disc reaches is tight.
    let inner = distances(&|i, j| !may[j * sq.nx + i], whole, size);
    let roomy = distances(&|i, j| inner[j * sq.nx + i] > TIGHT * r + 0.5 * size, whole, size);
    let tight: Vec<bool> = may.iter().zip(&roomy).map(|(m, d)| *m && *d > TIGHT * r + BEND * r).collect();
    let mut room_sides = SegGrid::new(r);
    for s in area.iter().flat_map(|g| g.loops()).flat_map(|l| &l.segs) {
        room_sides.push(*s);
    }
    let n = sq.nx * sq.ny;
    let far = r + feeds.link_gap + 3.0 * size;
    let off = distances(&|i, j| left[j * sq.nx + i], whole, size).into_iter().map(|d| d.min(far)).collect();
    let mut level = Level {
        kernel,
        room: area.iter().map(Places::new).collect(),
        room_sides,
        stock: material.iter().map(Places::new).collect(),
        r,
        gap: feeds.link_gap,
        deep: may.iter().zip(&near).map(|(m, e)| *m && !*e).collect(),
        may,
        solid,
        edge,
        cut: vec![false; n],
        touched: vec![false; n],
        left,
        tight,
        off,
        taken: 0,
        far,
        been: Been::new(low, high, r / 5.0),
        way_back: vec![(f64::INFINITY, u32::MAX); n],
        front: Default::default(),
        sq,
    };
    level.front_in(whole);
    let in_air = level.sq.filled(air);
    let limit = side_cut_angle(ae, r);
    let holds = [
        Hold { aim: limit, most: limit * 1.1, bend: BEND * r },
        // Nowhere to begin under the load: a tight slot or a small hole. The feed is slowed there.
        Hold { aim: limit, most: std::f64::consts::PI, bend: 0.4 * BEND * r },
    ];
    let mut runs: Vec<Run> = Vec::new();
    let mut at: Option<Vec2> = None;
    let mut vain: Vec<usize> = Vec::new();
    let mut hard = 0;
    let mut entered = vec![false; area.len()];
    let helix = entry.ramp_angle.and(entry.helix_diameter).map(|d| (d - 2.0 * r) / 2.0);
    let radii = crate::adaptive::helix_radii(helix, cutter, entry.ramp_angle.is_none());
    let drop = entry.retract_height - z;
    loop {
        stop.check()?;
        let mut starts = level.starts();
        starts.retain(|(k, _)| !vain.iter().any(|v| level.sq.at(*v).dist(level.sq.at(*k)) < 2.5 * size));
        if starts.is_empty() {
            if hard + 1 < holds.len() && !vain.is_empty() {
                hard += 1;
                vain.clear();
                continue;
            }
            // Nowhere to begin from: down into the stock, once in each piece that has any left.
            let Some(g) = area.iter().enumerate().position(|(i, _)| !entered[i] && level.stands_in(i)) else { break };
            entered[g] = true;
            let Ok((c, h)) = crate::adaptive::entry(&area[g], r, &radii, stop) else { continue };
            let n = (TAU * h / (STEP * r)).ceil().max(1.0) as usize;
            let points: Vec<Vec2> = (0..=n).map(|i| c + Vec2::from_angle(TAU * i as f64 / n as f64) * h).collect();
            for p in &points {
                level.mark(*p);
            }
            level.refresh(c - Vec2::new(h, h), c + Vec2::new(h, h));
            at = points.last().copied();
            runs.push(Run { link: false, lifted: true, down: Some((c, h)), points });
            vain.clear();
            hard = 0;
            continue;
        }
        // The nearest over cut floor, else with a lift.
        let most = crate::link::stay_down_budget(drop, feeds.link, feeds.plunge).max(20.0 * r).min(40.0 * r);
        let begins: std::collections::HashSet<usize> = starts.iter().map(|s| s.0).collect();
        let near = at.and_then(|p| level.way(p, most, &|_, k| begins.contains(&k)));
        let away = |k: usize| at.map_or(0.0, |p| p.dist(level.sq.at(k)));
        let k = match near.as_ref().and_then(|w| w.last()) {
            Some(k) => *k,
            None => {
                let Some(s) = starts.iter().min_by(|a, b| away(a.0).total_cmp(&away(b.0)).then(a.0.cmp(&b.0))) else { break };
                s.0
            }
        };
        let Some(&(_, way)) = starts.iter().find(|s| s.0 == k) else { break };
        let start = level.sq.at(k);
        let lifted = near.is_none();
        let link: Vec<Vec2> = if let Some(w) = near {
            at.into_iter().chain(w.into_iter().map(|k| level.sq.at(k))).collect()
        } else {
            // Down where the tool stands well clear, on floor it has cut or in the air.
            let lands: Vec<bool> = (0..n).map(|k| level.off[k] >= r + size && (in_air[k] || level.cut[k])).collect();
            let Some(mut w) = level.way(start, 6.0 * r, &|_, k| lands[k]) else {
                vain.push(k);
                continue;
            };
            w.reverse();
            w.into_iter().map(|k| level.sq.at(k)).collect()
        };
        let link = level.pulled(&link)?;
        let before = level.taken;
        let hold = if level.tight[k] { Hold { aim: std::f64::consts::PI, most: std::f64::consts::PI, bend: BEND * r } } else { holds[hard] };
        let points = level.pass(start, way, hold, stop)?;
        if points.len() < 3 || level.taken == before {
            vain.push(k);
            continue;
        }
        let (mut lo, mut hi) = (points[0], points[0]);
        for p in &points {
            lo = Vec2::new(lo.x.min(p.x), lo.y.min(p.y));
            hi = Vec2::new(hi.x.max(p.x), hi.y.max(p.y));
        }
        level.refresh(lo, hi);
        at = points.last().copied();
        if link.len() > 1 || lifted {
            runs.push(Run { link: true, lifted, down: None, points: link });
        }
        runs.push(Run { link: false, lifted: false, down: None, points });
        vain.clear();
        hard = 0;
    }
    // Every pass as lines and arcs; then along the walls, where the passes left steps.
    let mut cut: Vec<(Run, Vec<Seg2>)> = Vec::new();
    for run in runs {
        let segs = match run.down {
            Some((c, h)) => crate::geom2::split_full_circles(vec![Seg2::Arc { center: c, radius: h, start: 0.0, sweep: TAU }]),
            None if run.link => run.points.windows(2).map(|w| Seg2::Line { a: w[0], b: w[1] }).collect(),
            None => fitted(&level, &run.points, stop)?,
        };
        cut.push((run, segs));
    }
    let mut steps = steps_on_walls(kernel, area, material, &cut, r, stop)?;
    let begin = |s: &[Seg2]| s.first().map(|s| s.start());
    while !steps.is_empty() {
        stop.check()?;
        let far = |s: &[Seg2]| begin(s).zip(at).map_or(0.0, |(a, b)| a.dist(b));
        let Some(i) = (0..steps.len()).min_by(|a, b| far(&steps[*a]).total_cmp(&far(&steps[*b])).then(a.cmp(b))) else { break };
        let segs = steps.remove(i);
        let Some(from) = begin(&segs) else { continue };
        let k = level.sq.of(from);
        // Over cut floor to a square beside it, and in from there.
        let way = at.and_then(|p| level.way(p, 40.0 * r, &|sq, n| beside(sq, n, k)));
        let mut link: Vec<Vec2> = match (&way, at) {
            (Some(w), Some(p)) => std::iter::once(p).chain(w.iter().skip(1).map(|k| level.sq.at(*k))).collect(),
            _ => continue,
        };
        link = level.pulled(&link)?;
        link.push(from);
        at = segs.last().map(|s| s.end());
        let line = link.windows(2).map(|w| Seg2::Line { a: w[0], b: w[1] }).collect();
        cut.push((Run { link: true, lifted: false, down: None, points: link }, line));
        cut.push((Run { link: false, lifted: false, down: None, points: Vec::new() }, segs));
    }
    // The bites, measured on the lines and arcs, and the moves.
    let bites = Exact::new(kernel, material, r, feeds.link_gap, cut.iter().map(|c| &c.1)).along(cut.iter().map(|c| &c.1), feeds.link_gap, stop)?;
    let mut path = Path::new(*feeds);
    let mut told = Told::default();
    let idle = feeds.link / feeds.cutting;
    for ((run, segs), bites) in cut.iter().zip(&bites) {
        if run.link {
            let Some(&from) = run.points.first() else { continue };
            if run.lifted {
                told.lifts += 1;
                path.retract_and_land(from, z, entry.retract_height, entry.clearance_height, feeds.link);
            } else {
                told.links += 1;
            }
            told.link_bite = bites.iter().fold(told.link_bite, |m, b| m.max(b.1));
            path.tagged(MoveRole::Link, |p| p.segs_at_slowed(segs, z, &paced(bites, limit, idle)));
        } else if let Some((c, h)) = run.down {
            told.lifts += 1;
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
            told.passes += 1;
            let mut before = 0.0;
            for &(to, bite) in bites {
                told.bites.push((to - before, bite));
                before = to;
            }
            path.segs_at_slowed(segs, z, &paced(bites, limit, idle));
        }
    }
    let mut findings = Vec::new();
    let mut uncut = Vec::new();
    for group in groups(&level) {
        let (mut lo, mut hi) = (level.sq.at(group[0]), level.sq.at(group[0]));
        for &k in &group {
            let p = level.sq.at(k);
            lo = Vec2::new(lo.x.min(p.x), lo.y.min(p.y));
            hi = Vec2::new(hi.x.max(p.x), hi.y.max(p.y));
        }
        let mid = level.sq.at(group[group.len() / 2]);
        findings.push(Finding { at: v3(mid, z), kind: FindingKind::Unreached });
        uncut.push(boxed(lo - Vec2::new(r, r), hi + Vec2::new(r, r)));
    }
    Ok((Cleared { moves: path.finish(entry.clearance_height), findings, unreached: uncut.clone(), uncut }, told))
}

/// The squares still to cut, those that touch together.
fn groups<K>(level: &Level<'_, K>) -> Vec<Vec<usize>> {
    let mut seen = vec![false; level.left.len()];
    let mut out = Vec::new();
    for k0 in 0..level.left.len() {
        if !level.left[k0] || seen[k0] {
            continue;
        }
        seen[k0] = true;
        let mut run = vec![k0];
        let mut next = 0;
        while let Some(&k) = run.get(next) {
            next += 1;
            for n in level.sq.beside(k) {
                if level.left[n] && !seen[n] {
                    seen[n] = true;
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
