//! A stock as a picture: the closed mesh of [`crate::solid`] shaded and outlined as the piece of
//! material it stands for, not as the columns it is made of.
//!
//! DISPLAY ONLY. A curved or sloping surface is a staircase of columns. Drawn as it is, every
//! step has an edge of its own, and they pile up into a dark mass over whatever is underneath
//! (George, 2026-12-23). Here each corner of the staircase is put on the surface the steps run
//! along, at most a cell from where it was, and shaded by that surface's direction; lines are
//! drawn only where the material has a real edge:
//! - round a flat (at least [`FLAT`] columns wide) with a wall at least [`LEDGE`] high beside it;
//! - round a flat with a lower wall beside it, down to [`FINE`], where the material is flat on the
//!   wall's other side too (a small step between two floors) or the same flat goes on across a
//!   narrow groove or rib (engraving): a slope's steps have neither;
//! - up a corner between two walls that each run straight for [`LEG`] columns.
//!
//! An edge between sloping faces (a 45° chamfer's) shows by its shading, not by a line.

use std::collections::HashMap;

use solidcraft_math::{Rigid3, Vec3};

use crate::{ClosedMesh, DexelStock, RoundWall, SimError};

/// A flat is this many columns wide each way, or more.
const FLAT: i64 = 3;
/// The lowest wall whose rim is drawn, mm (0.02 in).
const LEDGE: f64 = 0.508;
/// The lowest step or groove between flats that is drawn, mm (0.001 in).
const FINE: f64 = 0.0254;
/// A groove or rib in a flat is this many columns wide, or less.
const GROOVE: i64 = 8;
/// How far both walls of a corner run straight, columns.
const LEG: i64 = 4;
/// A wall straight for this many columns is a flat wall; a shorter one may be a step of a curve.
const STRAIGHT: i64 = 16;
/// How far from a round wall a step's corner can be, columns: it stands between a column on each
/// side of the wall, at most half a column's diagonal from both.
const OFF_ROUND: f64 = 0.75;
/// How near a round wall a column's middle may be on either side of it, mm: past what the short
/// lines an arc is cut in are off it.
const ROUND_FIT: f64 = 0.02;
/// How far round a corner of the staircase its surface is taken from, columns.
const REACH: i64 = 3;

/// Mesh corners, triangles or lines worked out together on one core.
const TOGETHER: usize = 2048;

/// `f` of every item, in order, spread over the cores.
fn each<T: Sync, R: Send>(items: &[T], f: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let part = |k: usize| items.iter().skip(k * TOGETHER).take(TOGETHER).map(&f).collect::<Vec<R>>();
    solidcraft_cam_par::map(items.len().div_ceil(TOGETHER), part).into_iter().flatten().collect()
}

/// A stock ready to draw.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StockPicture {
    pub positions: Vec<[f64; 3]>,
    /// Three corners each, counter-clockwise seen from outside.
    pub triangles: Vec<[u32; 3]>,
    /// The direction each triangle's corners are shaded by, unit vectors.
    pub normals: Vec<[[f32; 3]; 3]>,
    /// The material's edges.
    pub lines: Vec<[[f64; 3]; 2]>,
}

/// What left a face of a drawn stock.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Struck {
    /// The flutes, or nothing: it is as it should be.
    #[default]
    No,
    /// A shank rubbing on a feed.
    Rubbed,
    /// A holder, the machine's spindle, a shank driven in, or any of the tool on a rapid.
    Hit,
}

/// How far inside material a point counts as in it, mm: past what two heights of one cut differ by.
const IN_MATERIAL: f64 = 1e-3;

impl StockPicture {
    /// Which of the triangles (still in the stock's own frame, [`DexelStock::picture`]) face where
    /// `untouched` has material and `stock`, the one drawn, has none: the faces something that ran
    /// into the stock left. One is such a face when a point just in front of it, at its middle or
    /// near one of its corners, is in that material.
    #[must_use]
    pub fn facing(&self, stock: &DexelStock, untouched: &DexelStock) -> Vec<bool> {
        let cell = untouched.cell();
        let inside = |s: &DexelStock, p: [f64; 3]| {
            let (cell, (x0, y0)) = (s.cell(), s.center(0, 0));
            let (i, j) = (((p[0] - x0) / cell).round(), ((p[1] - y0) / cell).round());
            let on = i >= 0.0 && j >= 0.0;
            on && s.column(i as usize, j as usize).iter().any(|&(a, b)| p[2] > a + IN_MATERIAL && p[2] < b - IN_MATERIAL)
        };
        each(&self.triangles, |t| {
            let p = t.map(|k| self.positions.get(k as usize).copied().unwrap_or_default());
            let (axis, sign) = facing(p);
            let middle: [f64; 3] = std::array::from_fn(|k| (p[0][k] + p[1][k] + p[2][k]) / 3.0);
            let in_front = |c: [f64; 3]| {
                // A fifth of the way in from a corner, so it isn't on the edge to the next face.
                let p: [f64; 3] = std::array::from_fn(|k| c[k] + (middle[k] - c[k]) * 0.2);
                // Close by too: what was taken off the top can be thin.
                [cell / 2.0, cell / 20.0].into_iter().any(|off| {
                    let mut q = p;
                    q[axis] += sign * off;
                    inside(untouched, q) && !inside(stock, q)
                })
            };
            in_front(middle) || p.into_iter().any(in_front)
        })
    }

    /// What left each of the triangles (still in the stock's own frame) of the played `stock`: none
    /// but the flutes on nearly all of them.
    #[must_use]
    pub fn struck(&self, stock: &DexelStock, untouched: &DexelStock, rubbed: Option<&DexelStock>) -> Vec<Struck> {
        let mut out: Vec<Struck> = self.facing(stock, untouched).into_iter().map(|s| if s { Struck::Rubbed } else { Struck::No }).collect();
        if let Some(rubbed) = rubbed {
            for (o, _) in out.iter_mut().zip(self.facing(stock, rubbed)).filter(|(_, hit)| *hit) {
                *o = Struck::Hit;
            }
        }
        out
    }

    /// The picture moved by `frame`.
    #[must_use]
    pub fn moved(mut self, frame: &Rigid3) -> StockPicture {
        let point = |p: &mut [f64; 3]| {
            let q = frame.point(Vec3::new(p[0], p[1], p[2]));
            *p = [q.x, q.y, q.z];
        };
        self.positions.iter_mut().for_each(point);
        self.lines.iter_mut().flatten().for_each(point);
        for n in self.normals.iter_mut().flatten() {
            let q = frame.vector(Vec3::new(f64::from(n[0]), f64::from(n[1]), f64::from(n[2])));
            *n = [q.x as f32, q.y as f32, q.z as f32];
        }
        self
    }
}

impl DexelStock {
    /// The material as a picture in the stock's own frame ([`crate::picture`]).
    ///
    /// # Errors
    /// As [`DexelStock::solid_mesh`].
    pub fn picture(&self, max_triangles: usize) -> Result<StockPicture, SimError> {
        self.round_picture(max_triangles, &[])
    }

    /// [`DexelStock::picture`] with the walls its toolpaths left round ([`crate::round`]) drawn
    /// round.
    ///
    /// # Errors
    /// As [`DexelStock::solid_mesh`].
    pub fn round_picture(&self, max_triangles: usize, walls: &[RoundWall]) -> Result<StockPicture, SimError> {
        let mut columns = Columns::of(self);
        columns.find_rounds(walls);
        let (nx, corners) = (columns.nx, &columns.round);
        // The columns with a corner on one.
        let mut apart = std::collections::HashSet::new();
        for &(i, j) in corners.keys() {
            apart.extend([(i - 1, j - 1), (i, j - 1), (i - 1, j), (i, j)].map(|(x, y)| y * nx + x));
        }
        // Refused before anything is built: a stock cut in 3D is often far over, and would be put
        // together twice for nothing.
        let mesh = match self.solid_mesh_apart(max_triangles, &|i, j| apart.contains(&(i64::from(j) * nx + i64::from(i))), true) {
            // Hundreds of holes: with their faces in one piece where they can be, the longer steps
            // of a round wall are drawn as one flat.
            Err(SimError::TooMuchWork(_)) if !apart.is_empty() => self.mesh_to_show(max_triangles)?,
            made => made?,
        };
        Ok(columns.picture(mesh))
    }

    /// The stock on a grid `by` times as coarse (an odd number, or the next one), for a picture
    /// only: each column stands for the `by` by `by` round it. Where the grid doesn't divide, the
    /// outer columns reach past the stock by less than half of one.
    #[must_use]
    pub fn thinned(&self, by: usize) -> DexelStock {
        let by = by | 1;
        let along = |n: usize| {
            let columns = n.div_ceil(by);
            // How far the first column starts before the grid, so what is over is on both sides.
            let before = columns.saturating_mul(by).saturating_sub(n) / 2;
            let at = move |i: usize| (i.saturating_mul(by) + by / 2).saturating_sub(before).min(n.saturating_sub(1));
            (columns, by as f64 / 2.0 - 0.5 - before as f64, at)
        };
        let (nx, ny) = self.dims();
        let ((columns, x, from_x), (rows, y, from_y)) = (along(nx), along(ny));
        self.sampled((columns, rows), (x, y), by, |i, j| (from_x(i), from_y(j)))
    }
}

/// The surface round one corner of the staircase.
#[derive(Clone, Copy)]
struct Local {
    normal: [f64; 3],
    /// Where the corner is drawn.
    at: [f64; 3],
}

/// A face of a stepped surface: a column's end at one height or a wall between two, and which
/// way along its axis it faces (+1 or -1).
#[derive(Clone, Copy)]
struct Step {
    z0: f64,
    z1: f64,
    sign: f64,
}

/// The steps by grid cell, those of cell k at `start[k]..start[k + 1]`.
#[derive(Default)]
struct Steps {
    start: Vec<usize>,
    steps: Vec<Step>,
}

impl Steps {
    fn at(&self, cell: usize) -> &[Step] {
        self.start.get(cell).zip(self.start.get(cell + 1)).and_then(|(&a, &b)| self.steps.get(a..b)).unwrap_or(&[])
    }
}

struct Columns<'a> {
    stock: &'a DexelStock,
    nx: i64,
    ny: i64,
    cell: f64,
    /// The grid's corner (0, 0).
    origin: [f64; 2],
    /// The box round the material: nothing is drawn outside it.
    bounds: [(f64, f64); 3],
    /// By column: which ends of its intervals are part of a flat, bit 2k for interval k's bottom
    /// and 2k + 1 for its top (the first 32 intervals; the rest count as no flat).
    flats: Vec<u64>,
    /// The steps of the surfaces that are no flat and no straight wall: the columns' ends, the
    /// walls across X (on their column's low side) and the walls across Y.
    steps: [Steps; 3],
    /// The round walls that pass a grid corner between columns that differ.
    round: HashMap<(i64, i64), Vec<RoundWall>>,
}

/// A grid corner put on the round wall it is a step of.
#[derive(Clone, Copy)]
struct OnRound {
    at: [f64; 2],
    /// The way out of the material there.
    out: [f64; 2],
}

impl<'a> Columns<'a> {
    fn of(stock: &'a DexelStock) -> Columns<'a> {
        let (nx, ny) = stock.dims();
        let (cell, (x, y)) = (stock.cell(), stock.center(0, 0));
        let bounds = stock.bounds().map_or([(0.0, 0.0); 3], |(lo, hi)| [(lo.x, hi.x), (lo.y, hi.y), (lo.z, hi.z)]);
        let mut c = Columns {
            stock,
            nx: nx as i64,
            ny: ny as i64,
            cell,
            origin: [x - cell / 2.0, y - cell / 2.0],
            bounds,
            flats: vec![0; nx * ny],
            steps: Default::default(),
            round: HashMap::new(),
        };
        c.find_flats();
        c.steps = [c.steps(|i, j| c.ends(i, j)), c.steps(|i, j| c.walls(true, i, j)), c.steps(|i, j| c.walls(false, j, i))];
        c
    }

    /// Finds the grid corners `walls` pass.
    fn find_rounds(&mut self, walls: &[RoundWall]) {
        let found = |k: usize| walls.get(k).map(|w| self.passed(w)).unwrap_or_default();
        for (wall, corners) in walls.iter().zip(solidcraft_cam_par::map(walls.len(), found)) {
            for at in corners {
                self.round.entry(at).or_default().push(*wall);
            }
        }
    }

    /// The grid corners within [`OFF_ROUND`] of `wall`, between columns that differ.
    fn passed(&self, wall: &RoundWall) -> Vec<(i64, i64)> {
        // In columns, from the grid's corner.
        let center = [0, 1].map(|k| (wall.center[k] - self.origin[k]) / self.cell);
        let (outer, inner) = (wall.radius / self.cell + OFF_ROUND, (wall.radius / self.cell - OFF_ROUND).max(0.0));
        let mut out = Vec::new();
        let rows = ((center[1] - outer).ceil().max(0.0) as i64)..=((center[1] + outer).floor().min(self.ny as f64) as i64);
        for j in rows {
            let up = j as f64 - center[1];
            let reach = (outer * outer - up * up).max(0.0).sqrt();
            let hollow = if up.abs() < inner { (inner * inner - up * up).sqrt() } else { 0.0 };
            let across = |lo: f64, hi: f64| (lo.ceil().max(0.0) as i64)..=(hi.floor().min(self.nx as f64) as i64);
            let (left, right) = (across(center[0] - reach, center[0] - hollow), across(center[0] + hollow, center[0] + reach));
            let seen = *left.end();
            for i in left.chain(right.skip_while(|&i| hollow == 0.0 && i <= seen)) {
                let first = self.col(i - 1, j - 1);
                let differ = [(i, j - 1), (i - 1, j), (i, j)].iter().any(|&(x, y)| self.col(x, y) != first);
                if differ && wall.runs_past(i as f64 - center[0], up) {
                    out.push((i, j));
                }
            }
        }
        out
    }

    /// The round wall the grid corner (i, j) at `z` is a step of: the nearest with every column
    /// round the corner on the side of it that its material says, just above `z` or just below.
    fn on_round(&self, i: i64, j: i64, z: f64) -> Option<OnRound> {
        let walls = self.round.get(&(i, j))?;
        let [x, y] = self.place(i, j);
        let agree = |w: &RoundWall, z: f64| {
            let (mut inside, mut outside) = (false, false);
            let fits = [(-1, -1), (0, -1), (-1, 0), (0, 0)].iter().all(|&(di, dj)| {
                let at = [x + (di as f64 + 0.5) * self.cell, y + (dj as f64 + 0.5) * self.cell];
                let past = (at[0] - w.center[0]).hypot(at[1] - w.center[1]) - w.radius;
                inside |= past < 0.0;
                outside |= past > 0.0;
                past.abs() < ROUND_FIT || (past > 0.0) == (self.solid(i + di, j + dj, z) == w.hole)
            });
            fits && inside && outside && w.z.0 < z && z < w.z.1
        };
        let away = |w: &RoundWall| ((x - w.center[0]).hypot(y - w.center[1]) - w.radius).abs();
        let on = walls.iter().filter(|w| agree(w, z - IN_MATERIAL) || agree(w, z + IN_MATERIAL)).min_by(|a, b| away(a).total_cmp(&away(b)))?;
        let (dx, dy) = (x - on.center[0], y - on.center[1]);
        let far = dx.hypot(dy);
        if far < 1e-9 {
            return None;
        }
        let (ux, uy) = (dx / far, dy / far);
        let out = if on.hole { [-ux, -uy] } else { [ux, uy] };
        Some(OnRound { at: [on.center[0] + ux * on.radius, on.center[1] + uy * on.radius], out })
    }

    /// The steps at every cell, and past the last column and row for the walls there.
    fn steps(&self, at: impl Fn(i64, i64) -> Vec<Step> + Sync) -> Steps {
        let row = |j: usize| (0..=self.nx).map(|i| at(i, j as i64)).collect::<Vec<_>>();
        let mut out = Steps { start: vec![0], steps: Vec::new() };
        for steps in solidcraft_cam_par::map(self.ny as usize + 1, row).into_iter().flatten() {
            out.steps.extend(steps);
            out.start.push(out.steps.len());
        }
        out
    }

    /// The ends of column (i, j) that are no part of a flat.
    fn ends(&self, i: i64, j: i64) -> Vec<Step> {
        let ends = self.col(i, j).iter().enumerate().flat_map(|(k, &(a, b))| [(k, false, a), (k, true, b)]);
        ends.filter(|&(k, top, _)| !self.is_flat(i, j, k, top)).map(|(_, top, z)| Step { z0: z, z1: z, sign: if top { 1.0 } else { -1.0 } }).collect()
    }

    /// The walls on grid line `line` beside `at` that don't run straight.
    fn walls(&self, across_x: bool, line: i64, at: i64) -> Vec<Step> {
        let [p, q] = Self::sides(across_x, line, at).map(|(i, j)| self.col(i, j));
        if p == q {
            return Vec::new();
        }
        let all = only_in(p, q).map(|w| (w, 1.0)).chain(only_in(q, p).map(|w| (w, -1.0)));
        all.filter(|((z0, z1), _)| !self.straight(across_x, line, at, (z0 + z1) / 2.0, STRAIGHT))
            .map(|((z0, z1), sign)| Step { z0, z1, sign })
            .collect()
    }

    fn col(&self, i: i64, j: i64) -> &[(f64, f64)] {
        if i < 0 || j < 0 || i >= self.nx || j >= self.ny { &[] } else { self.stock.column(i as usize, j as usize) }
    }

    fn slot(&self, i: i64, j: i64) -> usize {
        (j * self.nx + i) as usize
    }

    /// Whether column (i, j) holds material at height `z`.
    fn solid(&self, i: i64, j: i64, z: f64) -> bool {
        self.col(i, j).iter().any(|&(a, b)| a < z && z < b)
    }

    /// The interval of column (i, j) with its `top` (or bottom) at `z`.
    fn ending(&self, i: i64, j: i64, z: f64, top: bool) -> Option<usize> {
        self.col(i, j).iter().position(|&(a, b)| (if top { b } else { a }).to_bits() == z.to_bits())
    }

    /// Marks every end that lies in a square of [`FLAT`] columns ending at one height.
    fn find_flats(&mut self) {
        let row = |j: usize| {
            let mut found = Vec::new();
            for i in 0..=self.nx - FLAT {
                for (k, &(a, b)) in self.col(i, j as i64).iter().enumerate().take(32) {
                    for (top, z) in [(false, a), (true, b)] {
                        let mut ends = [(0, 0u32); (FLAT * FLAT) as usize];
                        let whole = ends.iter_mut().enumerate().all(|(n, end)| {
                            let (x, y) = (i + n as i64 % FLAT, j as i64 + n as i64 / FLAT);
                            let interval = if n == 0 { Some(k) } else { self.ending(x, y, z, top) };
                            *end = (self.slot(x, y), 2 * interval.unwrap_or(0) as u32 + u32::from(top));
                            interval.is_some_and(|k| k < 32)
                        });
                        if whole {
                            found.extend(ends);
                        }
                    }
                }
            }
            found
        };
        for (slot, end) in solidcraft_cam_par::map((self.ny - FLAT + 1).max(0) as usize, row).into_iter().flatten() {
            if let Some(f) = self.flats.get_mut(slot) {
                *f |= 1 << end;
            }
        }
    }

    fn is_flat(&self, i: i64, j: i64, interval: usize, top: bool) -> bool {
        interval < 32 && self.flats.get(self.slot(i, j)).is_some_and(|f| f >> (2 * interval + usize::from(top)) & 1 == 1)
    }

    /// Whether the end of a column at `z` is part of a flat.
    fn flat_at(&self, i: i64, j: i64, z: f64, top: bool) -> bool {
        self.ending(i, j, z, top).is_some_and(|k| self.is_flat(i, j, k, top))
    }

    /// Whether a flat at `z` reaches the grid corner (i, j).
    fn on_flat(&self, i: i64, j: i64, z: f64) -> bool {
        [(i - 1, j - 1), (i, j - 1), (i - 1, j), (i, j)].iter().any(|&(x, y)| self.flat_at(x, y, z, true) || self.flat_at(x, y, z, false))
    }

    /// The columns either side of a wall segment: on grid line `line`, beside row (or column) `at`.
    fn sides(across_x: bool, line: i64, at: i64) -> [(i64, i64); 2] {
        if across_x { [(line - 1, at), (line, at)] } else { [(at, line - 1), (at, line)] }
    }

    /// Which way the wall at height `z` faces: +1 up the axis, -1 down it, 0 for no wall.
    fn wall(&self, across_x: bool, line: i64, at: i64, z: f64) -> i8 {
        let [a, b] = Self::sides(across_x, line, at).map(|(i, j)| self.solid(i, j, z));
        i8::from(a) - i8::from(b)
    }

    /// Whether the wall at height `z` runs straight for `most` columns through `at`.
    fn straight(&self, across_x: bool, line: i64, at: i64, z: f64, most: i64) -> bool {
        let facing = self.wall(across_x, line, at, z);
        let mut run = 1;
        for step in [1, -1] {
            let mut k = at + step;
            while run < most && self.wall(across_x, line, k, z) == facing {
                run += 1;
                k += step;
            }
        }
        run >= most
    }

    /// The surface the steps round the grid corner (i, j) at `z` run along; `None` where there
    /// are only flats and straight walls, whose corners stay where they are.
    fn local(&self, i: i64, j: i64, z: f64) -> Option<Local> {
        let (c, half) = (self.cell, REACH as f64 * self.cell);
        let (lo, hi) = (z - half, z + half);
        let (mut sum, mut mid, mut area) = ([0.0f64; 3], [0.0f64; 3], 0.0);
        let mut add = |axis: usize, sign: f64, a: f64, p: [f64; 3]| {
            area += a;
            sum[axis] += sign * a;
            for k in 0..3 {
                mid[k] += p[k] * a;
            }
        };
        let near = |k: usize, di: i64, dj: i64| {
            let (x, y) = (i + di, j + dj);
            let inside = x >= 0 && y >= 0 && x <= self.nx && y <= self.ny;
            self.steps.get(k).filter(|_| inside).map_or(&[][..], |s| s.at((y * (self.nx + 1) + x) as usize))
        };
        for dj in -REACH..REACH {
            for di in -REACH..REACH {
                let (x, y) = (di as f64 * c, dj as f64 * c);
                for e in near(0, di, dj).iter().filter(|e| lo < e.z0 && e.z0 < hi) {
                    add(2, e.sign, c * c, [x + c / 2.0, y + c / 2.0, e.z0 - z]);
                }
                for (axis, line, p) in [(0, di, [x, y + c / 2.0]), (1, dj, [x + c / 2.0, y])] {
                    // The walls on the far sides are left out as those on the near ones are.
                    if line == -REACH {
                        continue;
                    }
                    for w in near(1 + axis, di, dj) {
                        let (z0, z1) = (w.z0.max(lo), w.z1.min(hi));
                        if z0 < z1 {
                            add(axis, w.sign, c * (z1 - z0), [p[0], p[1], (z0 + z1) / 2.0 - z]);
                        }
                    }
                }
            }
        }
        let len = (sum[0] * sum[0] + sum[1] * sum[1] + sum[2] * sum[2]).sqrt();
        // Faces that mostly cancel (a thin rib's two sides) are no one surface.
        if area <= 0.0 || len < 0.4 * area {
            return None;
        }
        let normal = sum.map(|v| v / len);
        let off = (0..3).map(|k| normal[k] * mid[k] / area).sum::<f64>().clamp(-c, c);
        let [x, y] = self.place(i, j);
        let mut at = [x + normal[0] * off, y + normal[1] * off, z + normal[2] * off];
        for (v, (lo, hi)) in at.iter_mut().zip(self.bounds) {
            *v = v.max(lo).min(hi);
        }
        Some(Local { normal, at })
    }

    fn place(&self, i: i64, j: i64) -> [f64; 2] {
        [self.origin[0] + i as f64 * self.cell, self.origin[1] + j as f64 * self.cell]
    }

    /// The grid corner a mesh point stands on; `None` for the middle point of a rectangle that
    /// falls between columns.
    fn corner(&self, p: [f64; 3]) -> Option<(i64, i64)> {
        let at = [0, 1].map(|k| (p[k] - self.origin[k]) / self.cell);
        let near = at.map(f64::round);
        (at.iter().zip(near).all(|(a, n)| (a - n).abs() < 1e-3)).then_some((near[0] as i64, near[1] as i64))
    }

    fn picture(&self, mesh: ClosedMesh) -> StockPicture {
        let local: Vec<Option<Local>> = each(&mesh.positions, |&p| self.corner(p).and_then(|(i, j)| self.local(i, j, p[2])));
        let mut round: Vec<Option<OnRound>> =
            each(&mesh.positions, |&p| self.corner(p).filter(|_| !self.round.is_empty()).and_then(|(i, j)| self.on_round(i, j, p[2])));
        self.round_middles(&mesh, &mut round);
        let at = |k: u32| mesh.positions.get(k as usize).copied().unwrap_or_default();
        let normals = each(&mesh.triangles, |t| {
            let p = t.map(at);
            let (axis, sign) = facing(p);
            let mut own = [0.0f32; 3];
            own[axis] = sign as f32;
            let flat = self.flat_face(p, axis, sign);
            t.map(|k| match local.get(k as usize) {
                _ if axis < 2
                    && let Some(Some(r)) = round.get(k as usize)
                    && r.out[axis] * sign > -0.5 =>
                {
                    [r.out[0] as f32, r.out[1] as f32, 0.0]
                }
                _ if flat => own,
                // Never turned past edge-on: a face toward the eye is lit as one.
                Some(Some(l)) if l.normal[axis] * sign > 0.0 => l.normal.map(|v| v as f32),
                _ => own,
            })
        });
        // A flat's own corners stay: moved along it, its long thin rectangles would fold over
        // each other. Its rim is a line of its own.
        let stays = |p: [f64; 3]| self.corner(p).is_none_or(|(i, j)| self.on_flat(i, j, p[2]));
        let drawn = |((&p, l), r): ((&[f64; 3], &Option<Local>), &Option<OnRound>)| match r {
            Some(r) => [r.at[0], r.at[1], p[2]],
            None => l.filter(|_| !stays(p)).map_or(p, |l| l.at),
        };
        let positions = mesh.positions.iter().zip(&local).zip(&round).map(drawn).collect();
        StockPicture { positions, triangles: mesh.triangles, normals, lines: self.lines() }
    }

    /// Puts the middle point of every wall between two corners on a round one between where they
    /// are drawn, so the wall stays one plane.
    fn round_middles(&self, mesh: &ClosedMesh, round: &mut [Option<OnRound>]) {
        let mut middles: HashMap<u32, Vec<u32>> = HashMap::new();
        for t in &mesh.triangles {
            // A middle point comes first in its triangles, and stands between columns.
            let first = mesh.positions.get(t[0] as usize).copied().unwrap_or_default();
            if self.corner(first).is_none() && t.iter().any(|&k| round.get(k as usize).is_some_and(Option::is_some)) {
                middles.entry(t[0]).or_default().extend([t[1], t[2]]);
            }
        }
        for (middle, ring) in middles {
            let at = |k: u32| mesh.positions.get(k as usize).copied().unwrap_or_default();
            let on = |k: u32| round.get(k as usize).copied().flatten();
            let m = at(middle);
            // The two sides of the wall: a floor's or a top's middle stays where it is.
            let side = |sign: f64| {
                let past = |k: u32| (at(k)[0] - m[0] + at(k)[1] - m[1]) * sign;
                ring.iter().copied().filter(|&k| past(k) > 1e-9 && on(k).is_some()).max_by(|&a, &b| past(a).total_cmp(&past(b)))
            };
            let level = ring.iter().all(|&k| at(k)[2].to_bits() == m[2].to_bits());
            let (Some(a), Some(b)) = (side(-1.0).and_then(on), side(1.0).and_then(on)) else { continue };
            if level {
                continue;
            }
            let out = [a.out[0] + b.out[0], a.out[1] + b.out[1]];
            let len = out[0].hypot(out[1]).max(1e-9);
            if let Some(r) = round.get_mut(middle as usize) {
                *r = Some(OnRound { at: [(a.at[0] + b.at[0]) / 2.0, (a.at[1] + b.at[1]) / 2.0], out: out.map(|v| v / len) });
            }
        }
    }

    /// Whether a triangle of the mesh lies on a flat or a straight wall.
    fn flat_face(&self, p: [[f64; 3]; 3], axis: usize, sign: f64) -> bool {
        let mid = [0, 1, 2].map(|k| (p[0][k] + p[1][k] + p[2][k]) / 3.0);
        let grid = |k: usize| (mid[k] - self.origin[k]) / self.cell;
        match axis {
            2 => self.flat_at(grid(0).floor() as i64, grid(1).floor() as i64, p[0][2], sign > 0.0),
            0 => self.straight(true, grid(0).round() as i64, grid(1).floor() as i64, mid[2], STRAIGHT),
            _ => self.straight(false, grid(1).round() as i64, grid(0).floor() as i64, mid[2], STRAIGHT),
        }
    }

    /// The material's edges, each run of one straight line as one segment.
    fn lines(&self) -> Vec<[[f64; 3]; 2]> {
        let grid: Vec<(bool, i64)> = (0..=self.nx).map(|k| (true, k)).chain((0..=self.ny).map(|k| (false, k))).collect();
        let rims = |k: usize| grid.get(k).map(|&(across_x, line)| self.rims(across_x, line)).unwrap_or_default();
        let mut out = solidcraft_cam_par::map(grid.len(), rims).concat();
        let upright = |j: usize| {
            let mut out = Vec::new();
            (0..=self.nx).for_each(|i| self.corner_lines(i, j as i64, &mut out));
            out
        };
        out.extend(solidcraft_cam_par::map(self.ny as usize + 1, upright).concat());
        // The same lines in the same order every time, so a redraw never flickers.
        out.sort_by(|x, y| x.partial_cmp(y).unwrap_or(std::cmp::Ordering::Equal));
        out
    }

    /// The rims of flats along one grid line.
    fn rims(&self, across_x: bool, line: i64) -> Vec<[[f64; 3]; 2]> {
        // By height: the cells a rim runs by.
        let mut rims: HashMap<u64, Vec<i64>> = HashMap::new();
        for at in 0..if across_x { self.ny } else { self.nx } {
            let [p, q] = Self::sides(across_x, line, at);
            let (a, b) = (self.col(p.0, p.1), self.col(q.0, q.1));
            if a == b {
                continue;
            }
            for (from, to, own, other) in [(a, b, p, q), (b, a, q, p)] {
                for (z0, z1) in only_in(from, to) {
                    // The wall's top ends at its own top or at the other side's ceiling, its foot
                    // at the other side's floor or its own underside.
                    let flat = |z: f64, own_top: bool| self.flat_at(own.0, own.1, z, own_top) || self.flat_at(other.0, other.1, z, !own_top);
                    let step = z1 - z0 >= FINE && flat(z1, true) && flat(z0, false);
                    for (z, up) in [(z1, 1.0), (z0, -1.0)] {
                        let rim = |flat: (i64, i64), away: (i64, i64), top: bool| {
                            // A small step is one line, not two on top of each other.
                            let edge = z1 - z0 >= LEDGE || (step && up > 0.0) || self.falls_away(flat, away, z, up, top);
                            (edge && self.flat_at(flat.0, flat.1, z, top)) || self.goes_on(flat, away, z, up, top)
                        };
                        if rim(own, other, up > 0.0) || rim(other, own, up < 0.0) {
                            rims.entry(z.to_bits()).or_default().push(at);
                        }
                    }
                }
            }
        }
        let mut out = Vec::new();
        for (z, mut cells) in rims {
            cells.dedup();
            let z = f64::from_bits(z);
            let end = |k: i64| if across_x { self.drawn(line, k, z) } else { self.drawn(k, line, z) };
            // One line for each step of a round wall, and one for all of a straight one.
            let round = |k: i64| if across_x { self.on_round(line, k, z) } else { self.on_round(k, line, z) }.is_some();
            for run in cells.chunk_by(|a, b| a + 1 == *b && !round(*b)) {
                if let (Some(&first), Some(&last)) = (run.first(), run.last()) {
                    out.push([end(first), end(last + 1)]);
                }
            }
        }
        out
    }

    /// Whether the steps beside the edge of a flat at `z` go on as a steep slope, such as a
    /// chamfer: [`LEDGE`] and half a column a column or more within [`LEG`] columns. `up` is +1
    /// where the wall ends at `z`, -1 where it starts there; `top` is the flat's side.
    fn falls_away(&self, flat: (i64, i64), away: (i64, i64), z: f64, up: f64, top: bool) -> bool {
        let (dx, dy) = (away.0 - flat.0, away.1 - flat.1);
        let depth = LEDGE.max(LEG as f64 * self.cell / 2.0);
        self.solid(flat.0, flat.1, z - up * depth) == (top == (up > 0.0))
            && (0..LEG).any(|k| self.left((away.0 + dx * k, away.1 + dy * k), z, up, top, depth))
    }

    /// Whether column `flat`, ending at `z`, is beside a groove or a rib in a flat at that height:
    /// from `away` the flat is there again within [`GROOVE`] columns, across the groove or on
    /// both sides of its end, with the material between [`FINE`] lower or higher. `flat` itself
    /// may be too narrow for a flat, as inside an engraved 8.
    fn goes_on(&self, flat: (i64, i64), away: (i64, i64), z: f64, up: f64, top: bool) -> bool {
        if self.ending(flat.0, flat.1, z, top).is_none() || self.ending(away.0, away.1, z, top).is_some() {
            return false;
        }
        let there = |dx: i64, dy: i64| {
            let at = |k: i64| (away.0 + dx * k, away.1 + dy * k);
            let back = (1..=GROOVE).find(|&k| self.flat_at(at(k).0, at(k).1, z, top));
            back.is_some_and(|back| (0..back).any(|k| self.left(at(k), z, up, top, FINE)))
        };
        let (dx, dy) = (away.0 - flat.0, away.1 - flat.1);
        there(dx, dy) || there(dx + dy, dy + dx) || there(dx - dy, dy - dx) || (there(dy, dx) && there(-dy, -dx))
    }

    /// Whether column `at` has left the surface of a flat at `z` by `depth`: beside a top's edge
    /// the material has gone there, beside a floor's it has come.
    fn left(&self, at: (i64, i64), z: f64, up: f64, top: bool, depth: f64) -> bool {
        self.solid(at.0, at.1, z - up * depth) != (top == (up > 0.0))
    }

    /// Where a grid corner at `z` is drawn.
    fn drawn(&self, i: i64, j: i64, z: f64) -> [f64; 3] {
        let [x, y] = self.place(i, j);
        if let Some(r) = self.on_round(i, j, z) {
            return [r.at[0], r.at[1], z];
        }
        self.local(i, j, z).map_or([x, y, z], |l| l.at)
    }

    /// The upright edges at a grid corner.
    fn corner_lines(&self, i: i64, j: i64, out: &mut Vec<[[f64; 3]; 2]>) {
        let round = [(i - 1, j - 1), (i, j - 1), (i - 1, j), (i, j)];
        let first = self.col(i - 1, j - 1);
        if round.iter().all(|&(x, y)| self.col(x, y) == first) {
            return;
        }
        let mut heights: Vec<f64> = round.iter().flat_map(|&(x, y)| self.col(x, y).iter().flat_map(|&(a, b)| [a, b])).collect();
        heights.sort_by(f64::total_cmp);
        heights.dedup();
        let mut open: Option<(f64, f64)> = None;
        for w in heights.windows(2) {
            let (z0, z1) = (w[0], w[1]);
            if self.is_corner(i, j, (z0 + z1) / 2.0) {
                open = Some(open.map_or((z0, z1), |(a, _)| (a, z1)));
                continue;
            }
            self.upright(i, j, open.take(), out);
        }
        self.upright(i, j, open, out);
    }

    fn upright(&self, i: i64, j: i64, span: Option<(f64, f64)>, out: &mut Vec<[[f64; 3]; 2]>) {
        if let Some((z0, z1)) = span.filter(|(z0, z1)| z1 - z0 >= LEDGE) {
            let [x, y] = self.place(i, j);
            out.push([[x, y, z0], [x, y, z1]]);
        }
    }

    /// Whether two walls meet at a grid corner at height `z`, each straight for [`LEG`] columns.
    fn is_corner(&self, i: i64, j: i64, z: f64) -> bool {
        let filled = [(i - 1, j - 1), (i, j - 1), (i - 1, j), (i, j)].iter().filter(|&&(x, y)| self.solid(x, y, z)).count();
        if (filled != 1 && filled != 3) || self.on_round(i, j, z).is_some() {
            return false;
        }
        [(true, i, j), (false, j, i)].iter().all(|&(across_x, line, at)| {
            let up = self.wall(across_x, line, at, z);
            let (start, step, facing) = if up == 0 { (at - 1, -1, self.wall(across_x, line, at - 1, z)) } else { (at, 1, up) };
            facing != 0 && (1..LEG).all(|k| self.wall(across_x, line, start + step * k, z) == facing)
        })
    }
}

/// The axis a triangle of the mesh faces along, and which way.
fn facing(p: [[f64; 3]; 3]) -> (usize, f64) {
    let (u, v) = ([0, 1, 2].map(|k| p[1][k] - p[0][k]), [0, 1, 2].map(|k| p[2][k] - p[0][k]));
    let n = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]];
    let axis = if n[2].abs() >= n[0].abs() && n[2].abs() >= n[1].abs() { 2 } else { usize::from(n[1].abs() > n[0].abs()) };
    (axis, if n[axis] < 0.0 { -1.0 } else { 1.0 })
}

/// The parts of `from`'s intervals that `to` does not hold: each interval cut into the gap
/// before each of `to`'s and the one after the last.
fn only_in<'a>(from: &'a [(f64, f64)], to: &'a [(f64, f64)]) -> impl Iterator<Item = (f64, f64)> + 'a {
    from.iter().flat_map(move |&(a, b)| {
        let ends = to.iter().map(|&(_, d)| d);
        let starts = to.iter().map(|&(c, _)| c);
        std::iter::once(a).chain(ends).zip(starts.chain(std::iter::once(b))).map(move |(z0, z1)| (z0.max(a), z1.min(b))).filter(|(z0, z1)| z0 < z1)
    })
}
