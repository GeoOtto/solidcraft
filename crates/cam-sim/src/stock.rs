//! The in-process stock as Z dexels: a square grid of vertical columns over the stock's XY
//! extent, each column holding the Z intervals that are still material at its centre.
//!
//! This is the simulation's own model of what is left, not a mesh of an exact solid: a column is
//! exact along Z (cuts are intersected with it analytically), and the XY grid is the resolution
//! the caller chose. A tool with a vertical axis on a straight feed span is swept exactly per
//! column (the lowest point the flutes reach over the span is found by convex minimisation); any
//! other span is cut pose by pose at half a cell apart.

use std::sync::atomic::{AtomicBool, Ordering};

use cad_geom::det::DetMath;
use serde::{Deserialize, Serialize};
use solidcraft_cam_model::Stock;
use solidcraft_math::{Rigid3, Vec3, Vec3Geom};

use crate::SimError;
use crate::cutter::{Cutter, Sweep, ToolPart};
use crate::head::BlockSweep;
use crate::motion::Span;
use crate::obstacle::Obstacle;
use crate::sim::least_radius;

/// The most columns a stock may have (a 2000 × 2000 grid).
pub const MAX_COLUMNS: usize = 4_000_000;

/// Material intervals per column of a square grid.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DexelStock {
    /// The centre of column (0, 0).
    x0: f64,
    y0: f64,
    cell: f64,
    nx: usize,
    ny: usize,
    columns: Vec<Vec<(f64, f64)>>,
    /// No material is above this height (an upper bound kept as cuts go on).
    top: f64,
}

impl DexelStock {
    /// The stock of a setup at a grid of `cell` mm.
    ///
    /// # Errors
    /// [`SimError::Stock`] for a body or an earlier setup's result (they need the design and the
    /// earlier simulation: pass a [`DexelStock`] made from them instead), or an empty stock;
    /// [`SimError::TooMuchWork`] for a grid past [`MAX_COLUMNS`] (a larger cell fits).
    pub fn from_stock(stock: &Stock, cell: f64) -> Result<DexelStock, SimError> {
        match stock {
            // A dovetail tenon is not cut away here: the wedges beside it stay material, which only
            // over-reports contact (the conservative side, `cam_model::Tenon`).
            // This whole box is also what keeps a held setup's stock a superset of the tenon its
            // dovetail pre-op leaves (tenon + that op's stock to leave): see `cam_model::pre_op`.
            Stock::Box { min, max, .. } => DexelStock::boxed(*min, *max, cell),
            Stock::Cylinder { center, radius, z_min, z_max } => DexelStock::cylinder(*center, *radius, *z_min, *z_max, cell),
            Stock::Tube { center, outer_radius, inner_radius, z_min, z_max } => {
                DexelStock::tube(*center, *outer_radius, *inner_radius, *z_min, *z_max, cell)
            }
            Stock::Body { body, .. } => {
                Err(SimError::Stock(format!("stock from body {body} is not supported yet: build the dexel stock from the body's exact sections")))
            }
            Stock::FromSetup { setup, .. } => Err(SimError::Stock(format!("stock from setup {setup}: pass that setup's simulated stock"))),
        }
    }

    fn grid(min: [f64; 2], max: [f64; 2], cell: f64, z_top: f64) -> Result<DexelStock, SimError> {
        let cell = crate::positive("cell", cell)?;
        let w = max[0] - min[0];
        let h = max[1] - min[1];
        if !(w > 0.0 && h > 0.0 && w.is_finite() && h.is_finite()) {
            return Err(SimError::Stock(format!("an empty or unbounded stock ({w} × {h} mm)")));
        }
        let (fx, fy) = ((w / cell).ceil(), (h / cell).ceil());
        if !(fx * fy <= MAX_COLUMNS as f64) {
            return Err(SimError::TooMuchWork(format!("{fx} × {fy} columns is more than {MAX_COLUMNS}: use a larger cell")));
        }
        let (nx, ny) = ((fx as usize).max(1), (fy as usize).max(1));
        // The grid is centred on the stock, so a stock a whole number of cells wide is covered
        // exactly.
        let x0 = min[0] + (w - (nx as f64 - 1.0) * cell) / 2.0;
        let y0 = min[1] + (h - (ny as f64 - 1.0) * cell) / 2.0;
        Ok(DexelStock { x0, y0, cell, nx, ny, columns: vec![Vec::new(); nx * ny], top: z_top })
    }

    /// A box of material.
    ///
    /// # Errors
    /// As [`DexelStock::from_stock`].
    pub fn boxed(min: [f64; 3], max: [f64; 3], cell: f64) -> Result<DexelStock, SimError> {
        if !(min[2].is_finite() && max[2].is_finite() && max[2] > min[2]) {
            return Err(SimError::Stock(format!("the box's Z extent {} to {} is empty", min[2], max[2])));
        }
        let mut s = DexelStock::grid([min[0], min[1]], [max[0], max[1]], cell, max[2])?;
        for c in &mut s.columns {
            c.push((min[2], max[2]));
        }
        Ok(s)
    }

    /// A cylinder of material along Z; a column is material when its centre is inside the circle.
    ///
    /// # Errors
    /// As [`DexelStock::from_stock`].
    pub fn cylinder(center: [f64; 3], radius: f64, z_min: f64, z_max: f64, cell: f64) -> Result<DexelStock, SimError> {
        DexelStock::round(center, radius, 0.0, z_min, z_max, cell, 0.0)
    }

    /// A tube of material along Z; a column is material when its centre is inside the outer
    /// circle and outside the inner one.
    ///
    /// # Errors
    /// As [`DexelStock::from_stock`], and an inner radius that is not above 0 and below the outer.
    pub fn tube(center: [f64; 3], outer_radius: f64, inner_radius: f64, z_min: f64, z_max: f64, cell: f64) -> Result<DexelStock, SimError> {
        let inner = crate::positive("inner radius", inner_radius)?;
        if !(inner < outer_radius) {
            return Err(SimError::Stock(format!("a tube's inner radius {inner} must be below its outer radius {outer_radius}")));
        }
        DexelStock::round(center, outer_radius, inner, z_min, z_max, cell, 0.0)
    }

    /// A round stock (`inner` 0 for a cylinder). With `pad` 0 a column is material when its centre
    /// is in the ring; with `pad` the cell's half diagonal (cell/√2), when any point of its cell
    /// may be (its centre within `pad` of the ring), so the columns hold all the material.
    pub(crate) fn round(center: [f64; 3], radius: f64, inner: f64, z_min: f64, z_max: f64, cell: f64, pad: f64) -> Result<DexelStock, SimError> {
        DexelStock::round_in(center, radius, inner, z_min, z_max, cell, pad, None)
    }

    /// [`DexelStock::round`], of the piece of it between two corners across X and Y alone.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn round_in(
        center: [f64; 3],
        radius: f64,
        inner: f64,
        z_min: f64,
        z_max: f64,
        cell: f64,
        pad: f64,
        window: Option<([f64; 2], [f64; 2])>,
    ) -> Result<DexelStock, SimError> {
        let radius = crate::positive("radius", radius)?;
        if !(z_min.is_finite() && z_max.is_finite() && z_max > z_min) {
            return Err(SimError::Stock(format!("the round stock's Z extent {z_min} to {z_max} is empty")));
        }
        let (mut min, mut max) = ([center[0] - radius, center[1] - radius], [center[0] + radius, center[1] + radius]);
        if let Some((lo, hi)) = window {
            min = [min[0].max(lo[0]), min[1].max(lo[1])];
            max = [max[0].min(hi[0]), max[1].min(hi[1])];
        }
        let mut s = DexelStock::grid(min, max, cell, z_max)?;
        for j in 0..s.ny {
            for i in 0..s.nx {
                let (x, y) = s.center(i, j);
                let r = (x - center[0]).det_hypot(y - center[1]);
                if r <= radius + pad
                    && (inner <= 0.0 || r > inner - pad)
                    && let Some(c) = s.columns.get_mut(j * s.nx + i)
                {
                    c.push((z_min, z_max));
                }
            }
        }
        Ok(s)
    }

    /// The grid size, mm.
    #[must_use]
    pub fn cell(&self) -> f64 {
        self.cell
    }

    /// Columns along X and Y.
    #[must_use]
    pub fn dims(&self) -> (usize, usize) {
        (self.nx, self.ny)
    }

    /// The box the material fills: the cells of the columns that hold any, by the lowest and
    /// highest Z they hold; `None` when nothing is left.
    #[must_use]
    pub fn bounds(&self) -> Option<(Vec3, Vec3)> {
        let mut out: Option<(Vec3, Vec3)> = None;
        let half = self.cell / 2.0;
        for (k, c) in self.columns.iter().enumerate() {
            let (Some(first), Some(last)) = (c.first(), c.last()) else { continue };
            let (i, j) = (k % self.nx.max(1), k / self.nx.max(1));
            let (x, y) = (self.x0 + i as f64 * self.cell, self.y0 + j as f64 * self.cell);
            let lo = Vec3::new(x - half, y - half, first.0);
            let hi = Vec3::new(x + half, y + half, last.1);
            out = Some(match out {
                None => (lo, hi),
                Some((a, b)) => (Vec3::new(a.x.min(lo.x), a.y.min(lo.y), a.z.min(lo.z)), Vec3::new(b.x.max(hi.x), b.y.max(hi.y), b.z.max(hi.z))),
            });
        }
        out
    }

    /// The centre of column `(i, j)`.
    #[must_use]
    pub fn center(&self, i: usize, j: usize) -> (f64, f64) {
        (self.x0 + i as f64 * self.cell, self.y0 + j as f64 * self.cell)
    }

    /// The material intervals of column `(i, j)`, low to high.
    #[must_use]
    pub fn column(&self, i: usize, j: usize) -> &[(f64, f64)] {
        if i >= self.nx {
            return &[];
        }
        self.columns.get(j * self.nx + i).map_or(&[], |c| c.as_slice())
    }

    /// Rounds every height to a multiple of `step`, outward, so material is only added, and joins
    /// the pieces of a column with nothing left between them. A height within a millionth of a
    /// step of a multiple is that multiple.
    pub(crate) fn round_heights_out(&mut self, step: f64) {
        const NEAR: f64 = 1e-6;
        for column in &mut self.columns {
            for (lo, hi) in column.iter_mut() {
                (*lo, *hi) = ((*lo / step + NEAR).floor() * step, (*hi / step - NEAR).ceil() * step);
            }
            column.dedup_by(|next, kept| {
                let meet = next.0 <= kept.1;
                if meet {
                    kept.1 = kept.1.max(next.1);
                }
                meet
            });
            column.retain(|(lo, hi)| lo < hi);
            if let Some((_, hi)) = column.last() {
                self.top = self.top.max(*hi);
            }
        }
    }

    /// Puts material into column (i, j) over `span`, joined with what it meets there or comes
    /// within a cell of: a thinner gap would be a hollow or a slit the material never had.
    pub(crate) fn fill(&mut self, i: usize, j: usize, span: (f64, f64)) {
        if i >= self.nx || span.0 >= span.1 {
            return;
        }
        let cell = self.cell;
        let Some(column) = self.columns.get_mut(j * self.nx + i) else { return };
        let (mut lo, mut hi) = span;
        column.retain(|&(a, b)| {
            let apart = b + cell < lo || a > hi + cell;
            if !apart {
                (lo, hi) = (lo.min(a), hi.max(b));
            }
            apart
        });
        let at = column.partition_point(|c| c.0 < lo);
        column.insert(at, (lo, hi));
        self.top = self.top.max(hi);
    }

    /// The material's volume, mm³ (each column standing for its cell).
    #[must_use]
    pub fn volume(&self) -> f64 {
        self.columns.iter().flatten().map(|(a, b)| b - a).sum::<f64>() * self.cell * self.cell
    }

    /// The top of the material in each column (`None` where there is none), row by row along X:
    /// what a display draws as a height field.
    #[must_use]
    pub fn heights(&self) -> Vec<Option<f64>> {
        self.columns.iter().map(|c| c.last().map(|iv| iv.1)).collect()
    }

    /// No material is higher than this.
    #[must_use]
    pub fn top(&self) -> f64 {
        self.top
    }

    /// Whether `other` stands on the same grid (its columns are this one's, one for one).
    pub(crate) fn same_grid(&self, other: &DexelStock) -> bool {
        self.nx == other.nx && self.ny == other.ny && self.cell == other.cell && self.x0 == other.x0 && self.y0 == other.y0
    }

    fn layout(&self) -> Layout {
        Layout { x0: self.x0, y0: self.y0, cell: self.cell, nx: self.nx, top: self.top }
    }

    /// The whole stock as one strip.
    fn whole(&mut self) -> Strip<'_> {
        Strip { g: self.layout(), j0: 0, columns: &mut self.columns, tops: None }
    }

    /// `f` on each strip of the stock (rows of columns, the same strips whatever the machine: the
    /// grid alone decides them), every strip on its own core at once; what each answered, in strip
    /// order. A strip changes only its own columns, so the stock afterwards is the same as going
    /// through the strips one after another. `poll` is called on this thread all the while.
    pub(crate) fn in_strips<R: Send>(&mut self, poll: &mut dyn FnMut(), f: impl Fn(&mut Strip<'_>) -> R + Sync) -> Vec<R> {
        let g = self.layout();
        let rows = self.ny.div_ceil(STRIPS).max(MIN_STRIP_ROWS);
        solidcraft_cam_par::map_chunks_mut(&mut self.columns, rows * g.nx, poll, |k, columns| {
            let tops = Some(Tops::new(columns.len() / g.nx.max(1), g.nx));
            f(&mut Strip { g, j0: k * rows, columns, tops })
        })
    }

    /// A saw cut made by hand: takes away the material on the `normal` side of the plane through
    /// `point` (both in this stock's coordinates); returns the volume removed, mm³. A column keeps
    /// whatever any point of its cell keeps, so a slanted cut never takes material that is still
    /// there (the stock left is a superset of the real one, which is the safe side for rest
    /// machining and collision checks).
    ///
    /// # Errors
    /// [`SimError::Stock`] for a point that is not finite or a normal that is zero.
    pub fn saw_cut(&mut self, point: Vec3, normal: Vec3) -> Result<f64, SimError> {
        let len = normal.length();
        if !(point.x.is_finite() && point.y.is_finite() && point.z.is_finite() && len.is_finite() && len > 1e-12) {
            return Err(SimError::Stock("a saw cut needs a point and a direction".to_owned()));
        }
        let n = normal / len;
        let h = 0.5 * self.cell;
        let mut removed = 0.0;
        for j in 0..self.ny {
            for i in 0..self.nx {
                let (cx, cy) = self.center(i, j);
                // The plane's value n·(q − point) at height z is a + n.z·z; `a` at its least
                // over the cell, so material is taken only where the whole cell is beyond it.
                let a = n.x * (cx - point.x) + n.y * (cy - point.y) - (n.x.abs() + n.y.abs()) * h - n.z * point.z;
                let mut cut = if n.z.abs() < 1e-12 {
                    if a > -1e-9 { vec![(f64::MIN, f64::MAX)] } else { continue }
                } else if n.z > 0.0 {
                    vec![(-a / n.z, f64::MAX)]
                } else {
                    vec![(f64::MIN, -a / n.z)]
                };
                if let Some(col) = self.columns.get_mut(j * self.nx + i) {
                    removed += subtract(col, &mut cut);
                }
            }
        }
        Ok(removed * self.cell * self.cell)
    }

    /// Cuts `spans` (rapids are passed over) out of the stock in order, every strip of rows on
    /// its own core at once ([`DexelStock::in_strips`]); returns the volume removed, mm³. What a
    /// cut leaves in a column depends on that column and the spans in order alone, so the stock
    /// afterwards is the one [`DexelStock::cut_span`] over the spans one by one leaves. A strip
    /// stops early once `cancel` answers true (asked every [`CANCEL_SPANS`] spans it cuts); the
    /// stock is then part cut and should be dropped.
    pub fn cut_spans(&mut self, cutter: &Cutter, spans: &[Span], cancel: &(dyn Fn() -> bool + Sync)) -> f64 {
        let cell = self.cell;
        let reach = cutter.length();
        let wide = cutter.max_radius(|_| true) + 1e-6;
        // How far each span reaches in Y, so a strip passes over the spans nowhere near it (as the
        // simulation's walk does): within the largest radius across a vertical axis, within the
        // length and that radius whichever way the tool leans.
        let reach_y = |s: &Span| {
            let r = if s.fixed_axis() && (s.axis_from - Vec3::Z).len2() < 1e-18 { wide } else { reach + wide };
            (s.from.y.min(s.to.y) - r, s.from.y.max(s.to.y) + r)
        };
        let removed = self.in_strips(&mut || (), |strip| {
            let (y0, y1) = strip.y_extent();
            let mut removed = 0.0;
            for (k, span) in spans.iter().enumerate() {
                if k % CANCEL_SPANS == 0 && cancel() {
                    break;
                }
                let (lo, hi) = reach_y(span);
                if span.rapid || hi < y0 || lo > y1 {
                    continue;
                }
                removed += strip.cut_span(cutter, span);
            }
            removed
        });
        removed.into_iter().sum::<f64>() * cell * cell
    }

    /// Takes away everything the whole tool passes on `spans`, rapids too, shank and holder too:
    /// what is left has been met by none of them. For telling what is certainly still there
    /// ([`crate::sure_hits`]). `false` when a span turns the tool, which is not cut exactly:
    /// nothing is taken then.
    pub(crate) fn take_all(&mut self, cutter: &Cutter, spans: &[Span]) -> bool {
        if spans.iter().any(|s| !s.fixed_axis()) {
            return false;
        }
        self.in_strips(&mut || (), |strip| {
            for span in spans {
                // The flutes as they are cut elsewhere, then all of the tool.
                strip.cut_span(cutter, span);
                strip.cut_straight(cutter, span, |_| true);
            }
        });
        true
    }

    /// About how much work [`DexelStock::take_all`] is for `spans`, one move's after another's, as
    /// a count of columns passed over: the same on every computer. A move is worth
    /// [`MOVE_WORK`] of them before its first. One that climbs, falls or stands tilted can pass
    /// over a column again and again and find something to work out every time, where a level one
    /// leaves nothing above it, so its columns count [`SLOPED_WORK`] times.
    pub(crate) fn work_of(&self, cutter: &Cutter, spans: &[Span]) -> f64 {
        let g = self.layout();
        let columns = |s: &Span| {
            let ((lo_a, hi_a), (lo_b, hi_b)) = cutter.bounds(s.from, s.axis_from, |_| true).zip(cutter.bounds(s.to, s.axis_from, |_| true))?;
            let (i0, i1, j0, j1) = g.range(lo_a.min(lo_b), hi_a.max(hi_b), (0, self.ny))?;
            Some(((i1 - i0 + 1) * (j1 - j0 + 1)) as f64)
        };
        let level = |s: &Span| s.from.z == s.to.z && s.axis_from.x == 0.0 && s.axis_from.y == 0.0;
        spans.iter().map(|s| MOVE_WORK + columns(s).unwrap_or(0.0) * if level(s) { 1.0 } else { SLOPED_WORK }).sum()
    }

    /// Cuts the flutes at one pose out of the stock; returns the volume removed, mm³.
    pub fn cut_pose(&mut self, cutter: &Cutter, tip: Vec3, axis: Vec3) -> f64 {
        let cell = self.cell;
        self.whole().cut_pose(cutter, tip, axis) * cell * cell
    }

    /// Cuts the flutes swept along a feed span; returns the volume removed, mm³.
    pub fn cut_span(&mut self, cutter: &Cutter, span: &Span) -> f64 {
        let cell = self.cell;
        self.whole().cut_span(cutter, span) * cell * cell
    }

    /// How deep the pieces `part` accepts overlap the material at a pose: the longest overlap of
    /// any column, mm, or `None` when they are clear.
    #[must_use]
    pub fn overlap(&self, cutter: &Cutter, tip: Vec3, axis: Vec3, part: impl Fn(ToolPart) -> bool + Copy) -> Option<f64> {
        overlap_in(&self.layout(), 0, &self.columns, cutter, tip, axis, part, None, None, None, None).map(|(depth, _)| depth)
    }
}

/// What a move and a column of a sloped one cost beside a column of a level one
/// ([`DexelStock::work_of`]), as measured.
const MOVE_WORK: f64 = 500.0;
const SLOPED_WORK: f64 = 16.0;

/// How many spans a strip of [`DexelStock::cut_spans`] cuts between asking to stop.
pub const CANCEL_SPANS: usize = 256;

/// The stock is cut in at most about this many strips of rows.
const STRIPS: usize = 64;
/// A strip is at least this many rows.
const MIN_STRIP_ROWS: usize = 4;

/// Where a stock's columns stand.
#[derive(Clone, Copy)]
struct Layout {
    x0: f64,
    y0: f64,
    cell: f64,
    nx: usize,
    top: f64,
}

impl Layout {
    fn center(&self, i: usize, j: usize) -> (f64, f64) {
        (self.x0 + i as f64 * self.cell, self.y0 + j as f64 * self.cell)
    }

    /// The column range covering `lo..hi` in XY within the rows `rows.0 .. rows.1`, or `None` when
    /// it misses them.
    fn range(&self, lo: Vec3, hi: Vec3, rows: (usize, usize)) -> Option<(usize, usize, usize, usize)> {
        let half = self.cell / 2.0;
        let fi = |v: f64, o: f64| (v - o) / self.cell;
        let (i0, i1) = (fi(lo.x - half, self.x0).ceil().max(0.0), fi(hi.x + half, self.x0).floor().min(self.nx as f64 - 1.0));
        let (j0, j1) = (fi(lo.y - half, self.y0).ceil().max(rows.0 as f64), fi(hi.y + half, self.y0).floor().min(rows.1 as f64 - 1.0));
        if !(i0 <= i1 && j0 <= j1) {
            return None;
        }
        Some((i0 as usize, i1 as usize, j0 as usize, j1 as usize))
    }
}

/// The band of the XY plane a leaning tool stands over: every point of the tool is within its
/// radius of the vertical plane through its axis. The box around a tool leaning across both X and
/// Y is mostly empty, so its columns are taken from this band instead.
struct Band {
    tip: Vec3,
    /// The way the axis leans in XY (unit), or `None` for one square to it (the box is exact).
    lean: Option<(f64, f64)>,
    radius: f64,
}

impl Band {
    fn new(tip: Vec3, axis: Vec3, radius: f64) -> Band {
        let across = (axis.x * axis.x + axis.y * axis.y).sqrt();
        let lean = (across > 1e-6).then(|| (axis.x / across, axis.y / across));
        // The slack keeps a column exactly on the edge, which the cut itself then decides.
        Band { tip, lean, radius: radius + 1e-6 }
    }

    /// The columns of row `j` within `i0..=i1` that the band crosses, or `None` for none.
    fn row(&self, g: &Layout, j: usize, i0: usize, i1: usize) -> Option<(usize, usize)> {
        let Some((lx, ly)) = self.lean else { return Some((i0, i1)) };
        let (_, y) = g.center(0, j);
        // Distance from the plane, `(y - tip.y)·lx - (x - tip.x)·ly`, between -radius and radius.
        let along = (y - self.tip.y) * lx;
        if ly.abs() < 1e-6 {
            return Some((i0, i1));
        }
        let (a, b) = ((along - self.radius) / ly, (along + self.radius) / ly);
        let at = |v: f64| (self.tip.x + v - g.x0) / g.cell;
        let from = at(a.min(b)).ceil().max(i0 as f64);
        let to = at(a.max(b)).floor().min(i1 as f64);
        (from <= to).then_some((from as usize, to as usize))
    }
}

/// Takes `cut` (any intervals, possibly overlapping) out of a column; returns the length removed.
fn subtract(col: &mut Vec<(f64, f64)>, cut: &mut [(f64, f64)]) -> f64 {
    if col.is_empty() || cut.is_empty() {
        return 0.0;
    }
    cut.sort_by(|a, b| a.0.total_cmp(&b.0));
    let before: f64 = col.iter().map(|(a, b)| b - a).sum();
    let mut out: Vec<(f64, f64)> = Vec::with_capacity(col.len() + 1);
    for &(a, b) in col.iter() {
        let mut lo = a;
        for &(c0, c1) in cut.iter() {
            if c1 <= lo || c0 >= b {
                continue;
            }
            if c0 > lo {
                out.push((lo, c0));
            }
            lo = lo.max(c1);
            if lo >= b {
                break;
            }
        }
        if lo < b {
            out.push((lo, b));
        }
    }
    let after: f64 = out.iter().map(|(a, b)| b - a).sum();
    *col = out;
    (before - after).max(0.0)
}

/// A tool's pieces along one line, each joined to the one it meets: a drill's point and its body
/// (or a ball and its shank side) are one length of tool there, not two.
fn joined(cut: &mut Vec<(f64, f64)>) {
    if cut.len() < 2 {
        return;
    }
    cut.sort_by(|a, b| a.0.total_cmp(&b.0));
    cut.dedup_by(|next, kept| {
        // Pieces that meet can be a rounding apart on a leaning tool.
        let meets = next.0 <= kept.1 + 1e-6;
        if meets {
            kept.1 = kept.1.max(next.1);
        }
        meets
    });
}

/// The longest overlap of any of `cut` with any of a column's material, when over 1e-9 mm.
fn longest(cut: &[(f64, f64)], col: &[(f64, f64)]) -> Option<f64> {
    let mut deepest: Option<f64> = None;
    for &(c0, c1) in cut {
        for &(m0, m1) in col {
            let o = c1.min(m1) - c0.max(m0);
            if o > 1e-9 {
                deepest = Some(deepest.map_or(o, |d| d.max(o)));
            }
        }
    }
    deepest
}

/// The heights from the lowest to the highest where any of `cut` overlaps a column's material by
/// more than 1e-9 mm.
fn met(cut: &[(f64, f64)], col: &[(f64, f64)]) -> Option<(f64, f64)> {
    let mut out: Option<(f64, f64)> = None;
    for &(c0, c1) in cut {
        for &(m0, m1) in col {
            let (a, b) = (c0.max(m0), c1.min(m1));
            if b - a > 1e-9 {
                out = Some(out.map_or((a, b), |(lo, hi)| (lo.min(a), hi.max(b))));
            }
        }
    }
    out
}

/// The overlap of the pieces `part` accepts with the material in `columns` (rows from `j0` on) at
/// a pose: the longest overlap of any column, and whether `inner` (a smaller tool at the same
/// pose) is clear of the material in every column the tool overlaps (`true` without one). `tops`,
/// those columns' own, passes over the tiles that lie below the pieces. Material `first` says was
/// never there does not count for `inner`. `reach`, for a tool standing straight up, is raised to
/// how far in from its side the material comes ([`Cutter::reach_in`]).
#[allow(clippy::too_many_arguments)]
fn overlap_in(
    g: &Layout,
    j0: usize,
    columns: &[Vec<(f64, f64)>],
    cutter: &Cutter,
    tip: Vec3,
    axis: Vec3,
    part: impl Fn(ToolPart) -> bool + Copy,
    inner: Option<&Cutter>,
    first: Option<First<'_>>,
    mut tops: Option<&mut Tops>,
    mut reach: Option<&mut f64>,
) -> Option<(f64, bool)> {
    let low = cutter.lowest_z(tip, axis, part)?;
    if low >= g.top {
        return None;
    }
    let (lo, hi) = cutter.bounds(tip, axis, part)?;
    let (i0, i1, ja, jb) = g.range(lo, hi, (j0, j0 + columns.len() / g.nx.max(1)))?;
    let range = (i0, i1);
    let mut cut = Vec::new();
    let mut cut_inner = Vec::new();
    let mut deepest: Option<f64> = None;
    let mut inner_clear = true;
    let band = Band::new(tip, axis, cutter.max_radius(part));
    // A tool standing straight up or down meets nothing beyond its radius.
    let out_of_reach =
        |x: f64, y: f64| axis.x == 0.0 && axis.y == 0.0 && (x - tip.x).det_powi(2) + (y - tip.y).det_powi(2) > band.radius * band.radius;
    let mut live = Vec::new();
    let mut read = None;
    for j in ja..=jb {
        let Some((i0, i1)) = band.row(g, j, i0, i1) else { continue };
        let tile_row = (j - j0) / TILE;
        if read != Some(tile_row) {
            read = Some(tile_row);
            Tops::live(&mut tops, columns, tile_row, (range.0, range.1), low, true, &mut live);
        }
        for i in live.iter().flat_map(|&(a, b)| a.max(i0)..=b.min(i1)) {
            let Some(col) = columns.get((j - j0) * g.nx + i) else { continue };
            // A column whose material all lies at or below the lowest the pieces reach meets
            // nothing (an overlap counts past 1e-9), nor does one that all lies at or above the
            // highest (a tool coming from below): passed over before solving for it.
            match (col.first(), col.last()) {
                (Some(&(bottom, _)), Some(&(_, top))) if top > low && bottom < hi.z => {}
                _ => continue,
            }
            let (x, y) = g.center(i, j);
            if out_of_reach(x, y) {
                continue;
            }
            cutter.line_intervals(tip, axis, Vec3::new(x, y, 0.0), Vec3::Z, part, &mut cut);
            joined(&mut cut);
            let Some(o) = longest(&cut, col) else { continue };
            deepest = Some(deepest.map_or(o, |d| d.max(o)));
            if let Some(reach) = reach.as_deref_mut() {
                // Only a column nearer the axis than the furthest in so far can be further in.
                let (away, left) = ((x - tip.x).det_powi(2) + (y - tip.y).det_powi(2), band.radius - *reach);
                if left > 0.0 && away < left * left {
                    *reach = reach.max(cutter.reach_in(away.sqrt(), least_radius(g.cell), tip.z, col, part));
                }
            }
            if inner_clear && let Some(c) = inner {
                c.line_intervals(tip, axis, Vec3::new(x, y, 0.0), Vec3::Z, part, &mut cut_inner);
                if let Some(top) = first.and_then(|f| f.real_top(i, j)) {
                    cut_inner.iter_mut().for_each(|(_, b)| *b = b.min(top));
                }
                inner_clear = longest(&cut_inner, col).is_none();
            }
        }
    }
    deepest.map(|d| (d, inner_clear))
}

/// A setup's stock before any toolpath cut it, and how much higher than the real one it was made
/// ([`crate::process::padding`]).
#[derive(Clone, Copy)]
pub(crate) struct First<'a> {
    pub stock: &'a DexelStock,
    pub padded: f64,
    /// For a setup whose stock comes from another: what was certainly material of the first of
    /// them, on the same grid ([`crate::process::first_certain`]). A stock that is its own
    /// `certain` is asked more strictly in [`Strip::in_cut_skin`].
    pub certain: Option<&'a DexelStock>,
    /// Whether the stock may have pockets and undercuts no cut made: it is a body, or comes from a
    /// setup whose stock is one.
    /// The stock itself is still the padded one: a cut that took only the padding beside a cast wall
    /// (under .72 of a cell) can count as the cut that left it, which picks a gray note over a
    /// "may touch" line and proves nothing; a certain rub is [`crate::sure_hits`]'s to find.
    pub shaped: bool,
}

impl First<'_> {
    /// How high real material can stand at the centre of a column of a padded stock: a cut that
    /// ends at the real top leaves the padding above it as a thin cap (Verify Vera, 2026-12-24:
    /// the shank passing it on the next level read as rubbing material). `None` for no such stock.
    fn real_top(&self, i: usize, j: usize) -> Option<f64> {
        let (_, top) = *self.stock.columns.get(j * self.stock.nx + i)?.last()?;
        // The stock's top was found by steps, not exactly.
        (self.padded > 0.0).then(|| top - self.padded - self.stock.cell / 100.0)
    }
}

/// Some rows of a stock, cut on their own: what a cut does to a column depends on nothing but that
/// column, so each strip of a stock can follow a whole toolpath apart from the others.
pub(crate) struct Strip<'a> {
    g: Layout,
    /// The strip's first row.
    j0: usize,
    columns: &'a mut [Vec<(f64, f64)>],
    /// The highest material of its tiles, for a strip that follows many moves.
    tops: Option<Tops>,
}

/// A tile of a strip is this many columns each way.
const TILE: usize = 16;
/// How many moves look at a tile that has been cut before its top is read again for them.
const LOOKS: u8 = 4;

/// The highest material in each tile of a strip's columns, for passing over a tile that lies
/// wholly below the tool: most of what a wide tool or its holder stands over has been cut well
/// below it. Material is only ever taken away, so a top read before a cut is still not below any
/// column's; it is read again once it is worth it.
struct Tops {
    /// Tiles along a row, and columns along a row.
    across: usize,
    nx: usize,
    /// Each tile's top, and how many looks it has had since a cut made it out of date (0: it is
    /// up to date).
    tiles: Vec<(f64, u8)>,
}

impl Tops {
    /// Not read yet: every tile out of date.
    fn new(rows: usize, nx: usize) -> Tops {
        let across = nx.div_ceil(TILE);
        Tops { across, nx, tiles: vec![(f64::INFINITY, 1); across * rows.div_ceil(TILE)] }
    }

    /// The tile of column `i` of the strip's own row `j` was cut.
    fn cut(&mut self, i: usize, j: usize) {
        if let Some(t) = self.tiles.get_mut(j / TILE * self.across + i / TILE) {
            t.1 = t.1.max(1);
        }
    }

    /// Whether tile `(ti, tj)` has material above `low`; `now` reads an out of date top at once,
    /// else it is read after a few looks. "Yes" may be wrong when it is not `now`, "no" never is.
    fn above(&mut self, columns: &[Vec<(f64, f64)>], (ti, tj): (usize, usize), low: f64, now: bool) -> bool {
        let Some(t) = self.tiles.get_mut(tj * self.across + ti) else { return true };
        if t.0 <= low {
            return false;
        }
        if t.1 == 0 {
            return true;
        }
        t.1 += 1;
        if !now && t.1 <= LOOKS {
            return true;
        }
        let mut top = f64::NEG_INFINITY;
        for row in columns.chunks(self.nx.max(1)).skip(tj * TILE).take(TILE) {
            for c in row.iter().skip(ti * TILE).take(TILE) {
                top = c.last().map_or(top, |iv| top.max(iv.1));
            }
        }
        *t = (top, 0);
        top > low
    }

    /// The columns of `from..=to` in tile row `tj` that may have material above `low`, as runs
    /// put in `out`: all of them without a `tops`.
    fn live(
        tops: &mut Option<&mut Tops>,
        columns: &[Vec<(f64, f64)>],
        tj: usize,
        (from, to): (usize, usize),
        low: f64,
        now: bool,
        out: &mut Vec<(usize, usize)>,
    ) {
        out.clear();
        let Some(tops) = tops else {
            out.push((from, to));
            return;
        };
        for ti in from / TILE..=to / TILE {
            if !tops.above(columns, (ti, tj), low, now) {
                continue;
            }
            let (a, b) = ((ti * TILE).max(from), (ti * TILE + TILE - 1).min(to));
            match out.last_mut() {
                Some(run) if run.1 + 1 == a => run.1 = b,
                _ => out.push((a, b)),
            }
        }
    }
}

/// A strip's material as it stood at one moment (see [`Strip::copy`]).
pub(crate) struct StripCopy {
    g: Layout,
    j0: usize,
    columns: Vec<Vec<(f64, f64)>>,
}

impl StripCopy {
    /// Whether, and how deep, the pieces `part` accepts overlapped this material at a pose: as
    /// [`Strip::overlap`].
    pub(crate) fn overlap(&self, cutter: &Cutter, tip: Vec3, axis: Vec3, part: impl Fn(ToolPart) -> bool + Copy) -> Option<f64> {
        overlap_in(&self.g, self.j0, &self.columns, cutter, tip, axis, part, None, None, None, None).map(|(depth, _)| depth)
    }
}

/// Rows just past a strip's edge, cut again for that strip alone ([`Strip::beside`]).
pub(crate) struct Beside {
    g: Layout,
    j0: usize,
    columns: Vec<Vec<(f64, f64)>>,
    tops: Option<Tops>,
}

impl Beside {
    /// These rows as a strip, to follow the cuts.
    pub(crate) fn follow(&mut self, cut: impl FnOnce(&mut Strip<'_>)) {
        let mut strip = Strip { g: self.g, j0: self.j0, columns: &mut self.columns, tops: self.tops.take() };
        cut(&mut strip);
        self.tops = strip.tops.take();
    }

    fn column(&self, i: usize, j: usize) -> Option<&Vec<(f64, f64)>> {
        self.columns.get(j.checked_sub(self.j0)? * self.g.nx + i)
    }
}

/// How many cells away a column may stand for [`Strip::in_cut_skin`] to look at it.
fn skin_cells(band: f64, cell: f64) -> usize {
    ((band + cell) / cell).ceil().min(64.0) as usize
}

impl Strip<'_> {
    /// The rows on either side of the strip that [`Strip::in_cut_skin`] looks at with `band`, as
    /// they stand in `from` (on this stock's grid).
    pub(crate) fn beside(&self, from: &DexelStock, band: f64) -> Vec<Beside> {
        let ((r0, r1), r, nx) = (self.rows(), skin_cells(band, self.g.cell), self.g.nx);
        [(r0.saturating_sub(r), r0), (r1, (r1 + r).min(from.ny))]
            .into_iter()
            .filter_map(|(a, b)| {
                let columns = from.columns.get(a * nx..b * nx).filter(|c| !c.is_empty())?.to_vec();
                Some(Beside { g: self.g, j0: a, columns, tops: Some(Tops::new(b - a, nx)) })
            })
            .collect()
    }

    /// The strip's material as it is now, kept apart from later cuts.
    pub(crate) fn copy(&self) -> StripCopy {
        StripCopy { g: self.g, j0: self.j0, columns: self.columns.to_vec() }
    }

    fn rows(&self) -> (usize, usize) {
        (self.j0, self.j0 + self.columns.len() / self.g.nx.max(1))
    }

    /// The grid size, mm.
    pub(crate) fn cell(&self) -> f64 {
        self.g.cell
    }

    /// The Y extent the strip's columns stand for (their centres and half a cell each way).
    pub(crate) fn y_extent(&self) -> (f64, f64) {
        let (a, b) = self.rows();
        let half = self.g.cell / 2.0;
        (self.g.y0 + a as f64 * self.g.cell - half, self.g.y0 + (b as f64 - 1.0) * self.g.cell + half)
    }

    fn column(&self, i: usize, j: usize) -> Option<&Vec<(f64, f64)>> {
        self.columns.get((j.checked_sub(self.j0)?) * self.g.nx + i)
    }

    fn subtract(&mut self, i: usize, j: usize, cut: &mut [(f64, f64)]) -> f64 {
        let Some(col) = self.columns.get_mut((j - self.j0) * self.g.nx + i) else { return 0.0 };
        let removed = subtract(col, cut);
        if removed > 0.0
            && let Some(tops) = &mut self.tops
        {
            tops.cut(i, j - self.j0);
        }
        removed
    }

    /// Cuts the flutes at one pose out of the strip; returns the length removed, summed over its
    /// columns, mm.
    pub(crate) fn cut_pose(&mut self, cutter: &Cutter, tip: Vec3, axis: Vec3) -> f64 {
        let flutes = |k: ToolPart| k == ToolPart::Flutes;
        let Some(low) = cutter.lowest_z(tip, axis, flutes) else { return 0.0 };
        if low >= self.g.top {
            return 0.0;
        }
        let Some((lo, hi)) = cutter.bounds(tip, axis, flutes) else { return 0.0 };
        let Some((i0, i1, j0, j1)) = self.g.range(lo, hi, self.rows()) else { return 0.0 };
        let band = Band::new(tip, axis, cutter.max_radius(flutes));
        let mut cut = Vec::new();
        let mut removed = 0.0;
        for j in j0..=j1 {
            let Some((i0, i1)) = band.row(&self.g, j, i0, i1) else { continue };
            for i in i0..=i1 {
                // Nothing there to cut: no material, or all of it below the tool.
                if self.columns.get((j - self.j0) * self.g.nx + i).and_then(|c| c.last()).is_none_or(|top| top.1 <= low) {
                    continue;
                }
                let (x, y) = self.g.center(i, j);
                cutter.line_intervals(tip, axis, Vec3::new(x, y, 0.0), Vec3::Z, flutes, &mut cut);
                removed += self.subtract(i, j, &mut cut);
            }
        }
        removed
    }

    /// Cuts the flutes swept along a feed span out of the strip; returns the length removed, summed
    /// over its columns, mm.
    pub(crate) fn cut_span(&mut self, cutter: &Cutter, span: &Span) -> f64 {
        if span.fixed_axis() && cutter.bottom().widen {
            if (span.axis_from - Vec3::Z).len2() < 1e-18 {
                return self.cut_vertical(cutter, span, false);
            }
            // A setup turned over cuts the stock from below: the same sweep, upside down.
            if (span.axis_from + Vec3::Z).len2() < 1e-18 {
                return self.cut_vertical(cutter, span, true);
            }
        }
        if span.fixed_axis() {
            return self.cut_straight(cutter, span, |k| k == ToolPart::Flutes);
        }
        let reach = cutter.flute_length();
        let n = crate::motion::span_samples(span, self.g.cell / 2.0, reach).unwrap_or(1);
        let mut removed = 0.0;
        for i in 0..=n {
            let p = span.at(i as f64 / n as f64);
            removed += self.cut_pose(cutter, p.tip, p.axis);
        }
        removed
    }

    /// The exact sweep of the pieces `part` accepts along a straight span of a tool that does not
    /// turn, at any tilt and of any shape ([`Sweep`]).
    fn cut_straight(&mut self, cutter: &Cutter, span: &Span, part: impl Fn(ToolPart) -> bool + Copy) -> f64 {
        let (Some((lo_a, hi_a)), Some((lo_b, hi_b))) = (cutter.bounds(span.from, span.axis_from, part), cutter.bounds(span.to, span.axis_from, part))
        else {
            return 0.0;
        };
        let (lo, hi) = (lo_a.min(lo_b), hi_a.max(hi_b));
        let Some((i0, i1, j0, j1)) = self.g.range(lo, hi, self.rows()) else { return 0.0 };
        let sweep = Sweep::new(cutter, span.from, span.to, span.axis_from, part);
        let mut cut = Vec::new();
        let mut removed = 0.0;
        for j in j0..=j1 {
            for i in i0..=i1 {
                // Nothing to take from a column wholly above or below the whole move.
                match self.column(i, j).and_then(|c| Some((c.first()?.0, c.last()?.1))) {
                    Some((bottom, top)) if top > lo.z && bottom < hi.z => {}
                    _ => continue,
                }
                let (x, y) = self.g.center(i, j);
                sweep.column(x, y, &mut cut);
                removed += self.subtract(i, j, &mut cut);
            }
        }
        removed
    }

    /// The exact sweep of a vertical tool along a straight span: the tool pointing down, or up
    /// from below with `from_below`. From below everything is worked out in a stock turned upside
    /// down (every height with its sign changed), where the tool points down.
    fn cut_vertical(&mut self, cutter: &Cutter, span: &Span, from_below: bool) -> f64 {
        let crate::cutter::Bottom { radius, ref profile, .. } = *cutter.bottom();
        let flute = cutter.flute_length();
        let turned = |v: Vec3| if from_below { Vec3::new(v.x, v.y, -v.z) } else { v };
        let (a, b) = (turned(span.from), turned(span.to));
        let lo = a.min(b) - Vec3::new(radius, radius, 0.0);
        let hi = a.max(b) + Vec3::new(radius, radius, 0.0);
        let Some((i0, i1, j0, j1)) = self.g.range(lo, hi, self.rows()) else { return 0.0 };
        let (dx, dy) = (b.x - a.x, b.y - a.y);
        let l2 = dx * dx + dy * dy;
        let mut cut = Vec::with_capacity(1);
        let mut candidates = Vec::with_capacity(16);
        let glide = crate::cutter::Glide::new(cutter.bottom(), a, b);
        // The move leaves alone all that lies no higher than its lowest, wherever it stands.
        let lowest = a.z.min(b.z) + cutter.bottom().lowest;
        let level = if a.z == b.z { lowest } else { lowest - 1e-9 };
        let mut live = Vec::new();
        let mut read = None;
        let mut removed = 0.0;
        for j in j0..=j1 {
            // From below, a tile's top is no help.
            let tile_row = (j - self.j0) / TILE;
            if read != Some(tile_row) {
                read = Some(tile_row);
                let mut tops = if from_below { None } else { self.tops.as_mut() };
                Tops::live(&mut tops, self.columns, tile_row, (i0, i1), level, false, &mut live);
            }
            for i in live.iter().flat_map(|&(a, b)| a..=b) {
                let Some(column) = self.column(i, j) else { continue };
                let top = if from_below { column.first().map(|iv| -iv.0) } else { column.last().map(|iv| iv.1) };
                let Some(top) = top.filter(|top| *top > level) else { continue };
                let (x, y) = self.g.center(i, j);
                let (ex, ey) = (a.x - x, a.y - y);
                // Most columns a finishing move passes over are already lower than it reaches:
                // told from a height it stays above, without finding its lowest.
                if glide.as_ref().is_some_and(|g| top <= g.floor((-ex, -ey))) {
                    continue;
                }
                // t where the column is within the flutes' reach: |e + t d|² ≤ R².
                let (t0, t1) = if l2 < 1e-24 {
                    if ex * ex + ey * ey > radius * radius {
                        continue;
                    }
                    (0.0, 1.0)
                } else {
                    let bq = ex * dx + ey * dy;
                    let cq = ex * ex + ey * ey - radius * radius;
                    let disc = bq * bq - l2 * cq;
                    if disc < 0.0 {
                        continue;
                    }
                    let s = disc.sqrt();
                    (((-bq - s) / l2).max(0.0), ((-bq + s) / l2).min(1.0))
                };
                if t0 > t1 {
                    continue;
                }
                let dist = |t: f64| (ex + t * dx).det_hypot(ey + t * dy);
                let low = |t: f64| a.z + (b.z - a.z) * t + crate::cutter::bottom_in(profile, dist(t).min(radius)).unwrap_or(flute);
                // f is convex on t0..t1 (a convex, widening profile of a convex distance plus a
                // linear height): its minimum is at an end or at one of the cutter's few candidate
                // points along the line (`sweep_low_candidates`), each a real height of
                // the sweep, so the lowest of them is the exact bottom of the cut.
                let mut z_low = low(t0).min(low(t1));
                if l2 >= 1e-24 {
                    let length = l2.sqrt();
                    let nearest = -(ex * dx + ey * dy) / l2;
                    let (px, py) = (ex + nearest * dx, ey + nearest * dy);
                    candidates.clear();
                    crate::cutter::sweep_low_candidates(profile, px.det_hypot(py), (b.z - a.z) / length, &mut candidates);
                    for &u in &candidates {
                        let t = nearest + u / length;
                        if t > t0 && t < t1 {
                            z_low = z_low.min(low(t));
                        }
                    }
                }
                // The flutes' top is highest at one end of the part of the span that passes over
                // this column.
                let z_high = (a.z + (b.z - a.z) * t0).max(a.z + (b.z - a.z) * t1) + flute;
                cut.clear();
                cut.push(if from_below { (-z_high, -z_low) } else { (z_low, z_high) });
                removed += self.subtract(i, j, &mut cut);
            }
        }
        removed
    }

    /// Whether the pieces `part` accepts, standing straight up on the tip anywhere from `a` to `b`,
    /// are surely clear of the strip's material: no column under their widest reach along the way
    /// holds any above the lowest they come. `false` says nothing: ask pose by pose
    /// ([`Strip::overlap`]), which never finds an overlap where this is `true`.
    pub(crate) fn clear_along(&mut self, cutter: &Cutter, a: Vec3, b: Vec3, part: impl Fn(ToolPart) -> bool + Copy) -> bool {
        let up = Vec3::Z;
        let (Some(low_a), Some(low_b)) = (cutter.lowest_z(a, up, part), cutter.lowest_z(b, up, part)) else { return true };
        // (A pose between the ends is worked out with rounding of its own.)
        let low = low_a.min(low_b) - 1e-6;
        if low >= self.g.top {
            return true;
        }
        let radius = cutter.max_radius(part) + 1e-5;
        let wide = Vec3::new(radius, radius, 0.0);
        let Some((i0, i1, j0, j1)) = self.g.range(a.min(b) - wide, a.max(b) + wide, self.rows()) else { return true };
        let (dx, dy) = (b.x - a.x, b.y - a.y);
        let l2 = dx * dx + dy * dy;
        let mut live = Vec::new();
        let mut read = None;
        for j in j0..=j1 {
            let tile_row = (j - self.j0) / TILE;
            if read != Some(tile_row) {
                read = Some(tile_row);
                Tops::live(&mut self.tops.as_mut(), self.columns, tile_row, (i0, i1), low, true, &mut live);
            }
            for i in live.iter().flat_map(|&(a, b)| a..=b) {
                if self.column(i, j).and_then(|c| c.last()).is_none_or(|top| top.1 <= low) {
                    continue;
                }
                let (x, y) = self.g.center(i, j);
                let (ex, ey) = (x - a.x, y - a.y);
                let t = if l2 > 1e-24 { ((ex * dx + ey * dy) / l2).clamp(0.0, 1.0) } else { 0.0 };
                if (ex - t * dx).det_powi(2) + (ey - t * dy).det_powi(2) <= radius * radius {
                    return false;
                }
            }
        }
        true
    }

    /// Whether the pieces `part` accepts, on the tip all along a straight span with the tool
    /// standing along `axis`, meet none of the strip's material: their exact sweep ([`Sweep`],
    /// at any tilt) against each column.
    /// It holds every pose between the ends, so where this is `true` [`Strip::overlap`] finds
    /// nothing at any of them; `false` where they do, or only just touch.
    pub(crate) fn clear_swept(&mut self, cutter: &Cutter, a: Vec3, b: Vec3, axis: Vec3, part: impl Fn(ToolPart) -> bool + Copy) -> bool {
        let upright = axis.x == 0.0 && axis.y == 0.0;
        let (Some(low_a), Some(low_b)) = (cutter.lowest_z(a, axis, part), cutter.lowest_z(b, axis, part)) else { return true };
        let (Some((lo_a, hi_a)), Some((lo_b, hi_b))) = (cutter.bounds(a, axis, part), cutter.bounds(b, axis, part)) else { return true };
        let low = low_a.min(low_b) - 1e-6;
        if low >= self.g.top {
            return true;
        }
        let radius = cutter.max_radius(part) + 1e-5;
        let hair = Vec3::new(1e-5, 1e-5, 1e-5);
        let Some((i0, i1, j0, j1)) = self.g.range(lo_a.min(lo_b) - hair, hi_a.max(hi_b) + hair, self.rows()) else { return true };
        let sweep = Sweep::new(cutter, a, b, axis, part);
        let (dx, dy) = (b.x - a.x, b.y - a.y);
        let l2 = dx * dx + dy * dy;
        let mut cut = Vec::new();
        let mut live = Vec::new();
        let mut read = None;
        for j in j0..=j1 {
            let tile_row = (j - self.j0) / TILE;
            if read != Some(tile_row) {
                read = Some(tile_row);
                Tops::live(&mut self.tops.as_mut(), self.columns, tile_row, (i0, i1), low, true, &mut live);
            }
            for i in live.iter().flat_map(|&(a, b)| a..=b) {
                let Some(column) = self.column(i, j).filter(|c| c.last().is_some_and(|top| top.1 > low)) else { continue };
                let (x, y) = self.g.center(i, j);
                let (ex, ey) = (x - a.x, y - a.y);
                let t = if l2 > 1e-24 { ((ex * dx + ey * dy) / l2).clamp(0.0, 1.0) } else { 0.0 };
                // A tool standing straight up or down meets nothing beyond its radius.
                if upright && (ex - t * dx).det_powi(2) + (ey - t * dy).det_powi(2) > radius * radius {
                    continue;
                }
                sweep.column(x, y, &mut cut);
                // Ten times finer than an overlap counts from: rounding never hides one.
                if cut.iter().any(|&(c0, c1)| column.iter().any(|&(m0, m1)| c1.min(m1) - c0.max(m0) > 1e-10)) {
                    return false;
                }
            }
        }
        true
    }

    /// Whether every column of the strip where the pieces `part` accepts meet material at a pose
    /// lies within `band` (and the cell's own width) of a column that a cut has lowered since
    /// `origin`, the setup's first stock: a column of this strip as it is now, one in `beside`
    /// (the rows next to it) as it is there, any other as it stood in `at_start` (when the run
    /// began). That cut must have gone down past where the
    /// pieces meet the column (less the skin): one that only faced the top left no skin 10 mm
    /// down (Verify Vera, 2026-12-23). `origin` and `at_start` stand on this stock's grid.
    /// `true` when the pieces meet nothing here.
    ///
    /// With `origin` its own `certain`, or [`First::shaped`], a cut counts only where it took
    /// material that was there all along the heights met (but for the skin at their ends): a
    /// casting's own pocket stays uncut stock though a cut faced the metal above it (Verify Vera,
    /// 2026-12-24).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn in_cut_skin(
        &self,
        cutter: &Cutter,
        tip: Vec3,
        axis: Vec3,
        part: impl Fn(ToolPart) -> bool + Copy,
        band: f64,
        origin: First<'_>,
        at_start: &DexelStock,
        beside: &[Beside],
    ) -> bool {
        let Some((lo, hi)) = cutter.bounds(tip, axis, part) else { return true };
        let (r0, r1) = self.rows();
        let Some((i0, i1, ja, jb)) = self.g.range(lo, hi, (r0, r1)) else { return true };
        let (nx, ny, cell) = (self.g.nx, origin.stock.ny, self.g.cell);
        if !(band.is_finite() && band >= 0.0 && cell > 0.0) {
            return false;
        }
        let reach = band + cell;
        let r = skin_cells(band, cell);
        // Lowered, and clear of material over the heights `z0..z1` but for the skin on a floor:
        // `band` is the skin and a cell, of which half a cell is slack.
        let floor = band - cell / 2.0;
        let all_along = origin.shaped || origin.certain.is_some_and(|c| std::ptr::eq(c, origin.stock));
        let lowered = |i: usize, j: usize, (z0, z1): (f64, f64)| -> bool {
            let Some(first) = origin.stock.columns.get(j * nx + i) else { return false };
            if all_along && !first.iter().any(|&(a, b)| a <= z0 + floor && b >= z1 - floor) {
                return false;
            }
            let real = origin.real_top(i, j).unwrap_or(f64::INFINITY);
            let now = if (r0..r1).contains(&j) {
                self.columns.get((j - r0) * nx + i)
            } else {
                beside.iter().find_map(|b| b.column(i, j)).or_else(|| at_start.columns.get(j * nx + i))
            };
            now.is_some_and(|c| c != first && !c.iter().map(|&(a, b)| (a, b.min(real))).any(|(a, b)| a < b && a < z1 && b > z0 + floor))
        };
        let mut cut = Vec::new();
        for j in ja..=jb {
            for i in i0..=i1 {
                let Some(col) = self.columns.get((j - r0) * nx + i) else { continue };
                if col.is_empty() {
                    continue;
                }
                let (x, y) = self.g.center(i, j);
                cutter.line_intervals(tip, axis, Vec3::new(x, y, 0.0), Vec3::Z, part, &mut cut);
                let Some(met) = met(&cut, col) else { continue };
                let near = (j.saturating_sub(r)..=(j + r).min(ny.saturating_sub(1))).any(|jj| {
                    (i.saturating_sub(r)..=(i + r).min(nx.saturating_sub(1))).any(|ii| {
                        let (di, dj) = (ii.abs_diff(i) as f64 * cell, jj.abs_diff(j) as f64 * cell);
                        di * di + dj * dj <= reach * reach && lowered(ii, jj, met)
                    })
                });
                if !near {
                    return false;
                }
            }
        }
        true
    }

    /// Runs `f` on each column of the strip a piece of the machine's head passes over where the
    /// piece may come more than `deeper` into material (`f` answers how deep it is by then), with
    /// the heights the piece sweeps there, as the stock stands, and where on the move it is lowest.
    fn under(&mut self, s: &BlockSweep<'_>, mut deeper: f64, mut f: impl FnMut(&mut Self, (usize, usize), (f64, f64), f64) -> f64) {
        let (lo, hi) = s.bounds();
        let Some((i0, i1, j0, j1)) = self.g.range(lo, hi, self.rows()) else { return };
        let lowest = s.lowest();
        let mut live = Vec::new();
        let mut read = None;
        for j in j0..=j1 {
            let tile_row = (j - self.j0) / TILE;
            if read != Some(tile_row) {
                read = Some(tile_row);
                // From below, a tile's top is no help.
                let mut tops = self.tops.as_mut().filter(|_| s.up > 0.0);
                Tops::live(&mut tops, self.columns, tile_row, (i0, i1), lowest + deeper, true, &mut live);
            }
            for i in live.iter().flat_map(|&(a, b)| a..=b) {
                let Some(column) = self.column(i, j) else { continue };
                let end = if s.up > 0.0 { column.last().map(|m| m.1) } else { column.first().map(|m| -m.0) };
                if end.is_none_or(|end| end <= lowest + deeper) {
                    continue;
                }
                let (x, y) = self.g.center(i, j);
                let Some((low, high, t)) = s.column(x, y) else { continue };
                let swept = if s.up > 0.0 { (low, high) } else { (-high, -low) };
                deeper = f(self, (i, j), swept, t);
            }
        }
    }

    /// How deep a piece of the machine's head comes into the strip's material along a move (the
    /// longest overlap of any of its columns, mm), and where on the move, from 0 to 1. `None` where
    /// it is no deeper than `deeper`.
    pub(crate) fn met_by(&mut self, s: &BlockSweep<'_>, deeper: f64) -> Option<(f64, f64)> {
        let mut best = (deeper.max(1e-9), None);
        self.under(s, best.0, |strip, (i, j), (z0, z1), t| {
            for &(m0, m1) in strip.column(i, j).map_or(&[][..], |c| c) {
                let depth = z1.min(m1) - z0.max(m0);
                if depth > best.0 {
                    best = (depth, Some(t));
                }
            }
            best.0
        });
        best.1.map(|t| (best.0, t))
    }

    /// How deep the pieces `part` accepts overlap the strip's material at a pose (the longest
    /// overlap of any of its columns, mm; `None` when they are clear), and whether `inner`, a
    /// smaller tool at the same pose, is clear of the material in every column the tool overlaps
    /// (that of a stock padded over the real one, `first`, not counted).
    pub(crate) fn overlap(
        &mut self,
        cutter: &Cutter,
        tip: Vec3,
        axis: Vec3,
        part: impl Fn(ToolPart) -> bool + Copy,
        inner: Option<&Cutter>,
        first: Option<First<'_>>,
    ) -> Option<(f64, bool)> {
        overlap_in(&self.g, self.j0, self.columns, cutter, tip, axis, part, inner, first, self.tops.as_mut(), None)
    }

    /// [`Strip::overlap`], and how far in from its side ([`Cutter::reach_in`]) the material comes into
    /// `part` of the upright `cutter` at `tip`: found on the columns looked at anyway.
    pub(crate) fn overlap_and_reach(
        &mut self,
        cutter: &Cutter,
        tip: Vec3,
        part: ToolPart,
        inner: Option<&Cutter>,
        first: Option<First<'_>>,
    ) -> Option<(f64, bool, f64)> {
        let mut reach = 0.0;
        let met = overlap_in(&self.g, self.j0, self.columns, cutter, tip, Vec3::Z, |q| q == part, inner, first, self.tops.as_mut(), Some(&mut reach));
        met.map(|(depth, clear)| (depth, clear, reach))
    }
}

/// A triangle mesh for display: positions and per-vertex normals in one frame, triangles
/// counter-clockwise seen from outside. Never used to decide anything about the part.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct StockMesh {
    pub positions: Vec<[f64; 3]>,
    pub normals: Vec<[f64; 3]>,
    pub triangles: Vec<[u32; 3]>,
}

impl StockMesh {
    /// Adds a quad `a b c d` (counter-clockwise seen from outside) facing `n`.
    fn quad(&mut self, q: [[f64; 3]; 4], n: [f64; 3]) {
        let Ok(base) = u32::try_from(self.positions.len()) else { return };
        self.positions.extend_from_slice(&q);
        self.normals.extend_from_slice(&[n; 4]);
        self.triangles.push([base, base + 1, base + 2]);
        self.triangles.push([base, base + 2, base + 3]);
    }

    /// The mesh moved by `frame`.
    #[must_use]
    pub fn moved(mut self, frame: &Rigid3) -> StockMesh {
        for p in &mut self.positions {
            let q = frame.point(Vec3::new(p[0], p[1], p[2]));
            *p = [q.x, q.y, q.z];
        }
        for n in &mut self.normals {
            let q = frame.vector(Vec3::new(n[0], n[1], n[2]));
            *n = [q.x, q.y, q.z];
        }
        self
    }
}

/// The parts of `iv` not covered by any interval of `cover` (both sorted, disjoint).
fn uncovered(iv: (f64, f64), cover: &[(f64, f64)], out: &mut Vec<(f64, f64)>) {
    out.clear();
    let mut lo = iv.0;
    for &(c0, c1) in cover {
        if c1 <= lo || c0 >= iv.1 {
            continue;
        }
        if c0 > lo {
            out.push((lo, c0));
        }
        lo = lo.max(c1);
        if lo >= iv.1 {
            return;
        }
    }
    if lo < iv.1 {
        out.push((lo, iv.1));
    }
}

/// The most steps one column may take when a solid is sampled into a stock.
const MAX_COLUMN_STEPS: usize = 100_000;

/// `lengths` of a column (lowest first) within `span`, as one where no more than two `eps` apart,
/// as [`solid_column`] has them.
fn off_facets(lengths: &[(f64, f64)], span: (f64, f64), eps: f64) -> Vec<(f64, f64)> {
    let mut col: Vec<(f64, f64)> = Vec::with_capacity(lengths.len());
    for (a, b) in lengths.iter().map(|&(a, b)| (a.max(span.0), b.min(span.1))).filter(|(a, b)| b > a) {
        match col.last_mut() {
            Some(last) if a - last.1 <= 2.0 * eps => last.1 = last.1.max(b),
            _ => col.push((a, b)),
        }
    }
    col
}

/// The solid's material up one column at `at`, between the heights `span` of the stock's frame:
/// the signed distance stepped, never by less than `eps`. `None` once `stop` is set.
///
/// Where a boss stands on a plate the walk can land on the face they share (distance 0, not
/// inside) and leave the material for one step: runs no more than two steps apart are one, so
/// the column is not split there. It only ever adds material.
fn solid_column(
    solid: &dyn Obstacle,
    to_solid: &Rigid3,
    at: [f64; 2],
    span: (f64, f64),
    eps: f64,
    stop: &AtomicBool,
) -> Result<Option<Vec<(f64, f64)>>, SimError> {
    let sd = |z: f64| solid.signed_distance(to_solid.point(Vec3::new(at[0], at[1], z)));
    let (mut z, end) = span;
    let mut col: Vec<(f64, f64)> = Vec::new();
    let add = |col: &mut Vec<(f64, f64)>, a: f64, b: f64| match col.last_mut() {
        Some(last) if a - last.1 <= 2.0 * eps => last.1 = b,
        _ => col.push((a, b)),
    };
    let mut d = sd(z)?;
    let mut start = (d < 0.0).then_some(z);
    let mut steps = 0usize;
    while z < end {
        if stop.load(Ordering::Relaxed) {
            return Ok(None);
        }
        steps += 1;
        if steps > MAX_COLUMN_STEPS {
            return Err(SimError::TooMuchWork(format!("over {MAX_COLUMN_STEPS} steps in one column of the solid: use a larger cell")));
        }
        if !d.is_finite() {
            return Err(SimError::Obstacle(crate::ObstacleError::Failed(format!("signed distance {d}"))));
        }
        z = (z + d.abs().max(eps)).min(end);
        d = sd(z)?;
        match (start, d < 0.0) {
            (None, true) => start = Some(z),
            (Some(a), false) => {
                add(&mut col, a, z);
                start = None;
            }
            _ => {}
        }
    }
    if let Some(a) = start
        && end > a
    {
        add(&mut col, a, end);
    }
    Ok(Some(col))
}

impl DexelStock {
    /// The stock of a solid (a casting, a body of the design): each column's material where the
    /// solid's signed distance is negative along it, found by stepping the distance (exact in
    /// sign and 1-Lipschitz, so no step crosses the surface by more than `cell / 100`). The grid
    /// covers `min..max` in the stock's own frame, which `to_solid` takes into the solid's.
    ///
    /// The rows are sampled on every core, the same answer on any number of them. `cancel` is
    /// asked on this thread every few milliseconds and stops every row; `None` once it has.
    ///
    /// # Errors
    /// As [`DexelStock::from_stock`], an empty result, or a solid that cannot answer.
    pub fn from_solid(
        solid: &(dyn Obstacle + Sync),
        to_solid: &Rigid3,
        min: [f64; 3],
        max: [f64; 3],
        cell: f64,
        cancel: &dyn Fn() -> bool,
    ) -> Result<Option<DexelStock>, SimError> {
        if !(min[2].is_finite() && max[2].is_finite() && max[2] > min[2]) {
            return Err(SimError::Stock(format!("the solid's Z extent {} to {} is empty", min[2], max[2])));
        }
        DexelStock::grid([min[0], min[1]], [max[0], max[1]], cell, max[2])?.of_solid(solid, to_solid, (min[2], max[2]), cancel)
    }

    /// `solid`'s own material on this stock's grid, as [`DexelStock::from_solid`] (`None` when
    /// `cancel` answered).
    pub(crate) fn regrown(
        &self,
        solid: &(dyn Obstacle + Sync),
        to_solid: &Rigid3,
        cancel: &dyn Fn() -> bool,
    ) -> Result<Option<DexelStock>, SimError> {
        let (lo, hi) = crate::process::box_in(to_solid, solid);
        let empty = DexelStock { columns: vec![Vec::new(); self.columns.len()], ..self.clone() };
        empty.of_solid(solid, to_solid, (lo.z - self.cell, hi.z + self.cell), cancel)
    }

    /// This grid holding `solid`'s material between the heights `span` ([`DexelStock::from_solid`]).
    fn of_solid(
        mut self,
        solid: &(dyn Obstacle + Sync),
        to_solid: &Rigid3,
        span: (f64, f64),
        cancel: &dyn Fn() -> bool,
    ) -> Result<Option<DexelStock>, SimError> {
        let s = &self;
        let stop = AtomicBool::new(false);
        let grid = crate::facet_columns::Grid { first: [s.x0, s.y0], cell: s.cell, count: [s.nx, s.ny] };
        let facets = solid.closed_facets().and_then(|b| crate::facet_columns::FacetRows::new(&b, to_solid, grid));
        if cancel() {
            return Ok(None);
        }
        let rows = solidcraft_cam_par::try_map_polled(
            s.ny,
            |j| {
                if stop.load(Ordering::Relaxed) {
                    return Ok(None);
                }
                let read = facets.as_ref().map(|f| f.row(j)).unwrap_or_default();
                let mut row = Vec::with_capacity(s.nx);
                for i in 0..s.nx {
                    if let Some(Some(lengths)) = read.get(i) {
                        row.push(off_facets(lengths, span, s.cell / 100.0));
                        continue;
                    }
                    let (x, y) = s.center(i, j);
                    match solid_column(solid, to_solid, [x, y], span, s.cell / 100.0, &stop)? {
                        Some(col) => row.push(col),
                        None => return Ok(None),
                    }
                }
                Ok::<_, SimError>(Some(row))
            },
            &mut || {
                if cancel() {
                    stop.store(true, Ordering::Relaxed);
                }
            },
        )?;
        let Some(rows) = rows.into_iter().collect::<Option<Vec<_>>>() else { return Ok(None) };
        self.columns = rows.into_iter().flatten().collect();
        let top = self.columns.iter().filter_map(|c| c.last()).fold(f64::NEG_INFINITY, |t, &(_, b)| t.max(b));
        if !top.is_finite() {
            return Err(SimError::Stock("the solid has no material inside the stock's box".into()));
        }
        self.top = top;
        Ok(Some(self))
    }

    /// The column holding `(x, y)`, or `None` outside the grid.
    fn index_at(&self, x: f64, y: f64) -> Option<(usize, usize)> {
        let fi = ((x - self.x0) / self.cell + 0.5).floor();
        let fj = ((y - self.y0) / self.cell + 0.5).floor();
        (fi >= 0.0 && fj >= 0.0 && fi < self.nx as f64 && fj < self.ny as f64).then_some((fi as usize, fj as usize))
    }

    /// Whether `p` is material (in its column's cell, within one of its intervals).
    #[must_use]
    pub fn contains(&self, p: Vec3) -> bool {
        self.index_at(p.x, p.y).is_some_and(|(i, j)| self.column(i, j).iter().any(|&(a, b)| a <= p.z && p.z <= b))
    }

    /// A box (min, max) holding all the material, or `None` when none is left.
    #[must_use]
    pub fn material_bounds(&self) -> Option<(Vec3, Vec3)> {
        let h = self.cell / 2.0;
        let mut out: Option<(Vec3, Vec3)> = None;
        for j in 0..self.ny {
            for i in 0..self.nx {
                let col = self.column(i, j);
                let (Some(first), Some(last)) = (col.first(), col.last()) else { continue };
                let (x, y) = self.center(i, j);
                let (lo, hi) = (Vec3::new(x - h, y - h, first.0), Vec3::new(x + h, y + h, last.1));
                out = Some(out.map_or((lo, hi), |(a, b)| (a.min(lo), b.max(hi))));
            }
        }
        out
    }

    /// The material along the line `o + t·d`: the `t` intervals, low to high, where the line is
    /// inside a column's cell and one of its intervals. Exact for this model (a column is its
    /// square cell times its intervals). `d` need not be a unit vector.
    #[must_use]
    pub fn line(&self, o: Vec3, d: Vec3) -> Vec<(f64, f64)> {
        let mut out: Vec<(f64, f64)> = Vec::new();
        if !(o.is_finite() && d.is_finite()) || d.len2() < 1e-300 {
            return out;
        }
        let h = self.cell / 2.0;
        let (gx0, gx1) = (self.x0 - h, self.x0 + (self.nx as f64 - 0.5) * self.cell);
        let (gy0, gy1) = (self.y0 - h, self.y0 + (self.ny as f64 - 0.5) * self.cell);
        // Where the line is over the grid (a vertical line: everywhere over one cell).
        let slab = |o: f64, d: f64, lo: f64, hi: f64| -> Option<(f64, f64)> {
            if d.abs() < 1e-300 {
                (lo <= o && o <= hi).then_some((f64::NEG_INFINITY, f64::INFINITY))
            } else {
                let (a, b) = ((lo - o) / d, (hi - o) / d);
                Some((a.min(b), a.max(b)))
            }
        };
        let (Some(sx), Some(sy)) = (slab(o.x, d.x, gx0, gx1), slab(o.y, d.y, gy0, gy1)) else { return out };
        let (t_in, t_out) = (sx.0.max(sy.0), sx.1.min(sy.1));
        if t_in > t_out {
            return out;
        }
        let mut push = |a: f64, b: f64, out: &mut Vec<(f64, f64)>| {
            if b < a {
                return;
            }
            match out.last_mut() {
                Some(last) if a <= last.1 + 1e-12 => last.1 = last.1.max(b),
                _ => out.push((a, b)),
            }
        };
        // The material of one column over the line's stretch t0..t1 inside its cell.
        let column = |i: usize, j: usize, t0: f64, t1: f64, out: &mut Vec<(f64, f64)>, push: &mut dyn FnMut(f64, f64, &mut Vec<(f64, f64)>)| {
            for &(a, b) in self.column(i, j) {
                let (lo, hi) = if d.z.abs() < 1e-300 {
                    if a <= o.z && o.z <= b { (t0, t1) } else { continue }
                } else {
                    let (u, v) = ((a - o.z) / d.z, (b - o.z) / d.z);
                    (u.min(v).max(t0), u.max(v).min(t1))
                };
                push(lo, hi, out);
            }
        };
        if !t_in.is_finite() || !t_out.is_finite() {
            // Vertical: one column, the whole line.
            if let Some((i, j)) = self.index_at(o.x, o.y) {
                let mut parts = Vec::new();
                column(i, j, f64::NEG_INFINITY, f64::INFINITY, &mut parts, &mut push);
                parts.sort_by(|a, b| a.0.total_cmp(&b.0));
                for (a, b) in parts {
                    push(a, b, &mut out);
                }
            }
            return out;
        }
        // Walk the cells the line's XY shadow crosses (Amanatides and Woo).
        let start = o + d * t_in;
        let clampi = |v: f64, n: usize| ((v).floor().max(0.0) as usize).min(n.saturating_sub(1));
        let mut i = clampi((start.x - gx0) / self.cell, self.nx);
        let mut j = clampi((start.y - gy0) / self.cell, self.ny);
        let step = |dv: f64| {
            if dv > 0.0 {
                1i64
            } else if dv < 0.0 {
                -1
            } else {
                0
            }
        };
        let (si, sj) = (step(d.x), step(d.y));
        let next = |k: usize, s: i64, g0: f64, o: f64, dv: f64| -> f64 {
            if s == 0 {
                return f64::INFINITY;
            }
            let edge = g0 + (k as f64 + if s > 0 { 1.0 } else { 0.0 }) * self.cell;
            (edge - o) / dv
        };
        let mut t = t_in;
        let mut guard = 0usize;
        while t < t_out && guard <= self.nx + self.ny + 2 {
            guard += 1;
            let tx = next(i, si, gx0, o.x, d.x);
            let ty = next(j, sj, gy0, o.y, d.y);
            let t_next = tx.min(ty).min(t_out);
            column(i, j, t, t_next, &mut out, &mut push);
            t = t_next;
            if tx <= ty {
                let ni = i as i64 + si;
                if ni < 0 || ni >= self.nx as i64 {
                    break;
                }
                i = ni as usize;
            } else {
                let nj = j as i64 + sj;
                if nj < 0 || nj >= self.ny as i64 {
                    break;
                }
                j = nj as usize;
            }
        }
        out
    }

    /// A display mesh of the material, in the stock's own frame: each column's intervals as
    /// boxes, with only the faces material does not cover (tops, bottoms and the sides a
    /// neighbouring column leaves open).
    #[must_use]
    pub fn mesh(&self) -> StockMesh {
        let mut m = StockMesh::default();
        let h = self.cell / 2.0;
        let mut open = Vec::new();
        for j in 0..self.ny {
            for i in 0..self.nx {
                let (x, y) = self.center(i, j);
                let (x0, x1, y0, y1) = (x - h, x + h, y - h, y + h);
                for &(a, b) in self.column(i, j) {
                    // Tops and bottoms run along X over columns holding the same interval: one
                    // quad from the run's first column.
                    let same = |k: usize| self.column(k, j).contains(&(a, b));
                    if i == 0 || !same(i - 1) {
                        let mut end = i;
                        while end + 1 < self.nx && same(end + 1) {
                            end += 1;
                        }
                        let xe = self.center(end, j).0 + h;
                        m.quad([[x0, y0, b], [xe, y0, b], [xe, y1, b], [x0, y1, b]], [0.0, 0.0, 1.0]);
                        m.quad([[x0, y0, a], [x0, y1, a], [xe, y1, a], [xe, y0, a]], [0.0, 0.0, -1.0]);
                    }
                    // The four sides, each against its neighbour (none past the grid's edge).
                    let sides: [(Option<(usize, usize)>, [f64; 3]); 4] = [
                        ((i + 1 < self.nx).then(|| (i + 1, j)), [1.0, 0.0, 0.0]),
                        (i.checked_sub(1).map(|k| (k, j)), [-1.0, 0.0, 0.0]),
                        ((j + 1 < self.ny).then(|| (i, j + 1)), [0.0, 1.0, 0.0]),
                        (j.checked_sub(1).map(|k| (i, k)), [0.0, -1.0, 0.0]),
                    ];
                    for (nb, n) in sides {
                        let cover = nb.map_or(&[][..], |(a, b)| self.column(a, b));
                        uncovered((a, b), cover, &mut open);
                        for &(z0, z1) in &open {
                            let q = match n {
                                [1.0, _, _] => [[x1, y0, z0], [x1, y1, z0], [x1, y1, z1], [x1, y0, z1]],
                                [-1.0, _, _] => [[x0, y0, z0], [x0, y0, z1], [x0, y1, z1], [x0, y1, z0]],
                                [_, 1.0, _] => [[x0, y1, z0], [x0, y1, z1], [x1, y1, z1], [x1, y1, z0]],
                                _ => [[x0, y0, z0], [x1, y0, z0], [x1, y0, z1], [x0, y0, z1]],
                            };
                            m.quad(q, n);
                        }
                    }
                }
            }
        }
        m
    }
}

/// [`DexelStock::cut_span`] as it was before columns out of the flutes' reach were passed over:
/// every column of the span's box cut in full. The tests hold the two to the same stock, column
/// for column.
#[cfg(test)]
impl DexelStock {
    pub(crate) fn cut_span_plain(&mut self, cutter: &Cutter, span: &Span) -> f64 {
        let vertical = span.fixed_axis() && (span.axis_from - Vec3::Z).len2() < 1e-18 && cutter.flutes_widen();
        if !vertical {
            return self.cut_span(cutter, span);
        }
        let g = self.layout();
        let radius = cutter.max_radius(|k| k == ToolPart::Flutes);
        let flute = cutter.flute_length();
        let (a, b) = (span.from, span.to);
        let lo = a.min(b) - Vec3::new(radius, radius, 0.0);
        let hi = a.max(b) + Vec3::new(radius, radius, 0.0);
        let Some((i0, i1, j0, j1)) = g.range(lo, hi, (0, self.ny)) else { return 0.0 };
        let (dx, dy) = (b.x - a.x, b.y - a.y);
        let l2 = dx * dx + dy * dy;
        let mut removed = 0.0;
        for j in j0..=j1 {
            for i in i0..=i1 {
                let (x, y) = g.center(i, j);
                let (ex, ey) = (a.x - x, a.y - y);
                let (t0, t1) = if l2 < 1e-24 {
                    if ex * ex + ey * ey > radius * radius {
                        continue;
                    }
                    (0.0, 1.0)
                } else {
                    let bq = ex * dx + ey * dy;
                    let cq = ex * ex + ey * ey - radius * radius;
                    let disc = bq * bq - l2 * cq;
                    if disc < 0.0 {
                        continue;
                    }
                    let s = disc.sqrt();
                    (((-bq - s) / l2).max(0.0), ((-bq + s) / l2).min(1.0))
                };
                if t0 > t1 {
                    continue;
                }
                let dist = |t: f64| (ex + t * dx).det_hypot(ey + t * dy);
                let low = |t: f64| a.z + (b.z - a.z) * t + cutter.flute_bottom(dist(t).min(radius)).unwrap_or(flute);
                // The same bottom as the quick cut (the few exact points): this reference holds
                // the passing-over and the subtracting to it, not how the bottom is found.
                let mut z_low = low(t0).min(low(t1));
                if l2 >= 1e-24 {
                    let length = l2.sqrt();
                    let nearest = -(ex * dx + ey * dy) / l2;
                    let (px, py) = (ex + nearest * dx, ey + nearest * dy);
                    let mut candidates = Vec::new();
                    crate::cutter::sweep_low_candidates(&cutter.bottom_profile(), px.det_hypot(py), (b.z - a.z) / length, &mut candidates);
                    for &u in &candidates {
                        let t = nearest + u / length;
                        if t > t0 && t < t1 {
                            z_low = z_low.min(low(t));
                        }
                    }
                }
                // The flutes' top over this column, as the quick cut has it.
                let z_high = (a.z + (b.z - a.z) * t0).max(a.z + (b.z - a.z) * t1) + flute;
                if let Some(col) = self.columns.get_mut(j * self.nx + i) {
                    removed += subtract(col, &mut [(z_low, z_high)]);
                }
            }
        }
        removed * self.cell * self.cell
    }
}

#[cfg(test)]
mod tile_tests {
    use super::*;

    /// The tiles' tops ([`Tops`]) only pass over what holds nothing for the tool: along random
    /// moves cut into a strip's stock (upright, leaning, from below), every touch looked for
    /// with them is the one found by looking at every column, to the last bit, for each part of
    /// the tool and with a smaller tool inside. No tile's top is ever below a column of it.
    #[test]
    fn a_tile_passed_over_holds_nothing_the_tool_touches() {
        use solidcraft_cam_model::{Holder, HolderSegment, ToolKind};
        let mut seed = 1_223_u64;
        let mut next = |a: f64, b: f64| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            a + (b - a) * ((seed >> 11) as f64 / (1_u64 << 53) as f64)
        };
        let made = |kind, diameter, corner, flute, stick, shaft| {
            let mut t = crate::tests::tool(kind, diameter, corner, flute, stick, shaft);
            t.holder = Some(Holder {
                description: "h".into(),
                product_id: None,
                segments: vec![HolderSegment { height: 20.0, lower_diameter: 22.0, upper_diameter: 30.0 }],
            });
            Cutter::from_tool(&t).unwrap()
        };
        let tools = [
            made(ToolKind::BullNoseEndMill, 25.4, 1.524, 4.0, 9.0, 20.0),
            made(ToolKind::BallEndMill, 6.35, 3.175, 6.0, 12.0, 6.35),
            made(ToolKind::FlatEndMill, 12.7, 0.0, 5.0, 11.0, 12.7),
        ];
        let (mut met, mut clear, mut sides) = (0, 0, 0);
        for cutter in &tools {
            let inner = cutter.shrunk(0.3, |k| k != ToolPart::Holder).unwrap();
            for axis in [Vec3::Z, Vec3::new(0.3, 0.2, 1.0).normalized().unwrap(), Vec3::new(1e-8, 0.0, 1.0), -Vec3::Z] {
                let mut stock = DexelStock::boxed([0.0; 3], [70.0, 45.0, 20.0], 0.5).unwrap();
                let (g, columns) = (stock.layout(), &mut stock.columns);
                // Rows 7 to 61: a strip that is not a whole number of tiles, nor starts the stock.
                let columns = &mut columns[7 * g.nx..61 * g.nx];
                let tops = Some(Tops::new(columns.len() / g.nx, g.nx));
                let mut strip = Strip { g, j0: 7, columns, tops };
                let z = |v: f64| if axis.z < 0.0 { 20.0 - v } else { v };
                let mut at = Vec3::new(35.0, 20.0, z(18.0));
                for k in 0..220 {
                    let to = match k % 3 {
                        0 => Vec3::new(next(-5.0, 75.0), next(-5.0, 50.0), at.z),
                        1 => Vec3::new(at.x + next(-4.0, 4.0), at.y + next(-4.0, 4.0), z(next(6.0, 19.0))),
                        _ => Vec3::new(next(-5.0, 75.0), next(-5.0, 50.0), z(next(9.0, 19.0))),
                    };
                    let span = Span { move_index: k, from: at, to, axis_from: axis, axis_to: axis, rapid: false, feed: 1000.0 };
                    strip.cut_span(cutter, &span);
                    at = to;
                    for tip in [to, Vec3::new(next(0.0, 70.0), next(0.0, 45.0), z(next(4.0, 21.0)))] {
                        for part in [ToolPart::Flutes, ToolPart::Shank, ToolPart::Holder] {
                            let every = overlap_in(&g, 7, strip.columns, cutter, tip, axis, |q| q == part, Some(&inner), None, None, None);
                            let quick = strip.overlap(cutter, tip, axis, |q| q == part, Some(&inner), None);
                            assert_eq!(
                                quick.map(|(d, c)| (d.to_bits(), c)),
                                every.map(|(d, c)| (d.to_bits(), c)),
                                "{part:?} at {tip:?} along {axis:?}"
                            );
                            // How far in its side is, read off the same look: a part less by a hair
                            // under that still meets some of the stock, by a hair over it none.
                            if part != ToolPart::Flutes && axis == Vec3::Z && cutter.straight_sided(part) {
                                let look = strip.overlap_and_reach(cutter, tip, part, Some(&inner), None);
                                assert_eq!(look.map(|(d, c, _)| (d.to_bits(), c)), every.map(|(d, c)| (d.to_bits(), c)), "{part:?} at {tip:?}");
                                let mut meets = |by: f64| {
                                    let less = cutter.part_narrowed(part, by);
                                    less.is_some_and(|c| strip.overlap(&c, tip, axis, |_| true, None, None).is_some())
                                };
                                // Less by more than its narrow end is wide, a cone's slope is not its own.
                                if let Some((_, _, by)) = look.filter(|l| l.2 < 9.0) {
                                    assert!((by < 1e-6 || meets(by - 1e-6)) && !meets(by + 1e-6), "{by} in, {part:?} at {tip:?}");
                                    sides += 1;
                                }
                            }
                            if every.is_some() { met += 1 } else { clear += 1 }
                        }
                    }
                    let tops = strip.tops.as_ref().unwrap();
                    for (n, col) in strip.columns.iter().enumerate() {
                        let (tile, _) = tops.tiles[n / g.nx / TILE * tops.across + n % g.nx / TILE];
                        assert!(col.last().is_none_or(|iv| iv.1 <= tile), "a tile's top is below column {n}");
                    }
                }
            }
        }
        assert!(met > 500 && clear > 500 && sides > 100, "{met} touched, {clear} clear, {sides} with a side");
    }

    /// A stretch passed over whole ([`Strip::clear_along`]) holds no pose that touches: along
    /// random moves cut into a strip's stock, every pose looked at by itself is clear wherever
    /// the stretch was. And most stretches that are clear are told so.
    #[test]
    fn a_stretch_passed_over_has_no_pose_that_touches() {
        let mut seed = 2_312_u64;
        let mut next = |a: f64, b: f64| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            a + (b - a) * ((seed >> 11) as f64 / (1_u64 << 53) as f64)
        };
        let mut t = crate::tests::tool(solidcraft_cam_model::ToolKind::BullNoseEndMill, 12.7, 1.524, 4.0, 9.0, 10.0);
        t.holder = Some(solidcraft_cam_model::Holder {
            description: "h".into(),
            product_id: None,
            segments: vec![solidcraft_cam_model::HolderSegment { height: 20.0, lower_diameter: 11.0, upper_diameter: 16.0 }],
        });
        let cutter = Cutter::from_tool(&t).unwrap();
        let mut stock = DexelStock::boxed([0.0; 3], [70.0, 45.0, 20.0], 0.5).unwrap();
        let (g, columns) = (stock.layout(), &mut stock.columns);
        let columns = &mut columns[7 * g.nx..61 * g.nx];
        let tops = Some(Tops::new(columns.len() / g.nx, g.nx));
        let mut strip = Strip { g, j0: 7, columns, tops };
        let (mut told, mut clear, mut touched) = (0, 0, 0);
        let mut at = Vec3::new(35.0, 20.0, 18.0);
        for k in 0..600 {
            let z = 19.0 - k as f64 * 0.02;
            let to = match k % 3 {
                0 => Vec3::new(next(-5.0, 75.0), next(-5.0, 50.0), at.z),
                1 => Vec3::new(at.x, at.y, z),
                _ => Vec3::new(at.x + next(-9.0, 9.0), at.y + next(-9.0, 9.0), z + next(0.0, 3.0)),
            };
            let span = Span { move_index: k, from: at, to, axis_from: Vec3::Z, axis_to: Vec3::Z, rapid: false, feed: 1000.0 };
            strip.cut_span(&cutter, &span);
            at = to;
            // The move just cut, and one across the strip that nothing cut.
            let z = next(3.0, 21.0);
            let other = Span { from: Vec3::new(next(0.0, 70.0), next(0.0, 45.0), z), to: Vec3::new(next(0.0, 70.0), next(0.0, 45.0), z), ..span };
            for (span, part) in [&span, &other].into_iter().flat_map(|s| [ToolPart::Flutes, ToolPart::Shank, ToolPart::Holder].map(|p| (s, p))) {
                let n = 40;
                let touches = (0..=n).any(|i| {
                    let pose = span.at(i as f64 / n as f64);
                    strip.overlap(&cutter, pose.tip, pose.axis, |q| q == part, None, None).is_some()
                });
                let passed = strip.clear_along(&cutter, span.from, span.to, |q| q == part);
                assert!(!(passed && touches), "{part:?} touches on move {k}");
                told += usize::from(passed);
                clear += usize::from(!touches);
                touched += usize::from(touches);
            }
        }
        assert!(touched > 200 && told > 200 && 2 * told > clear, "{told} of {clear} clear told, {touched} touched");
    }

    /// A whole tilted move told clear ([`Strip::clear_swept`]) holds no pose that touches, at 90,
    /// 180, 30 degrees both ways and any tilt; and where no pose touches it is mostly told so.
    #[test]
    fn a_tilted_move_told_clear_has_no_pose_that_touches() {
        let mut seed = 977_u64;
        let mut next = |a: f64, b: f64| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            a + (b - a) * ((seed >> 11) as f64 / (1_u64 << 53) as f64)
        };
        let mut t = crate::tests::tool(solidcraft_cam_model::ToolKind::BullNoseEndMill, 12.7, 1.524, 9.0, 20.0, 10.0);
        t.holder = Some(solidcraft_cam_model::Holder {
            description: "h".into(),
            product_id: None,
            segments: vec![solidcraft_cam_model::HolderSegment { height: 20.0, lower_diameter: 16.0, upper_diameter: 22.0 }],
        });
        let cutter = Cutter::from_tool(&t).unwrap();
        let mut stock = DexelStock::boxed([0.0; 3], [70.0, 45.0, 20.0], 0.5).unwrap();
        let (g, columns) = (stock.layout(), &mut stock.columns);
        let columns = &mut columns[7 * g.nx..61 * g.nx];
        let tops = Some(Tops::new(columns.len() / g.nx, g.nx));
        let mut strip = Strip { g, j0: 7, columns, tops };
        let (s, c) = std::f64::consts::FRAC_PI_6.det_sin_cos();
        let (mut told, mut clear, mut touched) = (0, 0, 0);
        for k in 0..400 {
            let axis = match k % 6 {
                0 => Vec3::X,
                1 => Vec3::new(0.0, 0.0, -1.0),
                2 => Vec3::new(0.0, s, c),
                3 => Vec3::new(0.0, -s, c),
                4 => Vec3::Z,
                _ => Vec3::new(next(-1.0, 1.0), next(-1.0, 1.0), next(-1.0, 1.0)).normalized().unwrap(),
            };
            let from = Vec3::new(next(-10.0, 80.0), next(-10.0, 55.0), next(-10.0, 30.0));
            let to = from + Vec3::new(next(-25.0, 25.0), next(-25.0, 25.0), next(-9.0, 9.0));
            let span = Span { move_index: k, from, to, axis_from: axis, axis_to: axis, rapid: false, feed: 1000.0 };
            if k % 3 == 0 {
                strip.cut_span(&cutter, &span);
            }
            for part in [ToolPart::Flutes, ToolPart::Shank, ToolPart::Holder] {
                let n = 60;
                let touches = (0..=n).any(|i| {
                    let pose = span.at(i as f64 / n as f64);
                    strip.overlap(&cutter, pose.tip, pose.axis, |q| q == part, None, None).is_some()
                });
                let passed = strip.clear_swept(&cutter, from, to, axis, |q| q == part);
                assert!(!(passed && touches), "{part:?} touches on move {k} along {axis:?}");
                told += usize::from(passed);
                clear += usize::from(!touches);
                touched += usize::from(touches);
            }
        }
        assert!(touched > 200 && told > 200 && 10 * told > 9 * clear, "{told} of {clear} clear told, {touched} touched");
    }
}
