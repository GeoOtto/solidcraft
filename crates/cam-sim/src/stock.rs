//! The in-process stock as Z dexels: a square grid of vertical columns over the stock's XY
//! extent, each column holding the Z intervals that are still material at its centre.
//!
//! This is the simulation's own model of what is left, not a mesh of an exact solid: a column is
//! exact along Z (cuts are intersected with it analytically), and the XY grid is the resolution
//! the caller chose. A tool with a vertical axis on a straight feed span is swept exactly per
//! column (the lowest point the flutes reach over the span is found by convex minimisation); any
//! other span is cut pose by pose at half a cell apart.

use std::sync::atomic::{AtomicBool, Ordering};

use serde::{Deserialize, Serialize};
use solidcraft_cam_model::Stock;
use solidcraft_math::{Rigid3, Vec3, Vec3Geom};

use crate::SimError;
use crate::cutter::{Cutter, Sweep, ToolPart};
use crate::head::{BlockSweep, Head};
use crate::motion::Span;
use crate::obstacle::Obstacle;
use crate::sim::least_radius;

/// How many columns of two stocks are held against each other at a time on one core.
const COMPARED: usize = 1 << 15;

/// The most columns a stock may have (a 2000 × 2000 grid).
pub const MAX_COLUMNS: usize = 4_000_000;

/// One column's material: its intervals, low to high. Most columns hold one, kept in place: a
/// stock is copied before and after every operation, and a list of its own for each of hundreds
/// of thousands of columns was most of what a small operation cost.
#[derive(Clone, Serialize, Deserialize)]
#[serde(from = "Vec<(f64, f64)>", into = "Vec<(f64, f64)>")]
enum Column {
    One([(f64, f64); 1]),
    /// None (nothing allocated) or several.
    Many(Vec<(f64, f64)>),
}

impl Column {
    /// The memory it holds besides its own size (its list with the allocator's share).
    fn held(&self) -> usize {
        match self {
            Column::Many(c) if c.capacity() > 0 => c.capacity() * size_of::<(f64, f64)>() + 16,
            _ => 0,
        }
    }
}

impl Default for Column {
    fn default() -> Self {
        Column::Many(Vec::new())
    }
}

impl From<Vec<(f64, f64)>> for Column {
    fn from(c: Vec<(f64, f64)>) -> Self {
        if let [one] = c[..] { Column::One([one]) } else { Column::Many(c) }
    }
}

impl From<Column> for Vec<(f64, f64)> {
    fn from(c: Column) -> Self {
        match c {
            Column::One(one) => one.to_vec(),
            Column::Many(c) => c,
        }
    }
}

impl std::ops::Deref for Column {
    type Target = [(f64, f64)];
    fn deref(&self) -> &Self::Target {
        match self {
            Column::One(one) => one,
            Column::Many(c) => c,
        }
    }
}

impl PartialEq for Column {
    fn eq(&self, other: &Self) -> bool {
        **self == **other
    }
}

impl std::fmt::Debug for Column {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        (**self).fmt(f)
    }
}

/// Material intervals per column of a square grid.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DexelStock {
    /// The centre of column (0, 0).
    x0: f64,
    y0: f64,
    cell: f64,
    nx: usize,
    ny: usize,
    columns: Vec<Column>,
    /// No material is above this height (an upper bound kept as cuts go on).
    top: f64,
}

impl DexelStock {
    /// The grid and every column's material, bit for bit, as one number.
    pub(crate) fn fingerprint(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::hash::DefaultHasher::new();
        for v in [self.x0, self.y0, self.cell, self.top] {
            v.to_bits().hash(&mut h);
        }
        (self.nx, self.ny).hash(&mut h);
        for column in &self.columns {
            column.len().hash(&mut h);
            for (lo, hi) in column.iter() {
                (lo.to_bits(), hi.to_bits()).hash(&mut h);
            }
        }
        h.finish()
    }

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
        Ok(DexelStock { x0, y0, cell, nx, ny, columns: vec![Column::default(); nx * ny], top: z_top })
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
            *c = Column::One([(min[2], max[2])]);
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
                let r = (x - center[0]).hypot(y - center[1]);
                if r <= radius + pad
                    && (inner <= 0.0 || r > inner - pad)
                    && let Some(c) = s.columns.get_mut(j * s.nx + i)
                {
                    *c = Column::One([(z_min, z_max)]);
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

    /// The memory it holds, in bytes (each column's list with the allocator's own share).
    #[must_use]
    pub fn bytes(&self) -> usize {
        self.columns.capacity() * size_of::<Column>() + self.columns.iter().map(Column::held).sum::<usize>()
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
        self.columns.get(j * self.nx + i).map_or(&[], |c| &**c)
    }

    /// A stock of `dims` columns `by` cells wide, its first centred `at` cells from this one's, each
    /// holding what this one's column `from` holds.
    pub(crate) fn sampled(&self, dims: (usize, usize), at: (f64, f64), by: usize, from: impl Fn(usize, usize) -> (usize, usize)) -> DexelStock {
        let (nx, ny) = dims;
        let column = |(i, j): (usize, usize)| self.columns.get(j * self.nx + i).cloned().unwrap_or_default();
        let columns = (0..ny).flat_map(|j| (0..nx).map(move |i| (i, j))).map(|(i, j)| column(from(i, j))).collect();
        let (x0, y0) = (self.x0 + at.0 * self.cell, self.y0 + at.1 * self.cell);
        DexelStock { x0, y0, cell: self.cell * by as f64, nx, ny, columns, top: self.top }
    }

    /// Rounds every height to a multiple of `step`, outward, so material is only added, and joins
    /// the pieces of a column with nothing left between them. A height within a millionth of a
    /// step of a multiple is that multiple.
    pub(crate) fn round_heights_out(&mut self, step: f64) {
        const NEAR: f64 = 1e-6;
        for kept_column in &mut self.columns {
            let mut column = Vec::from(std::mem::take(kept_column));
            for (lo, hi) in &mut column {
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
            *kept_column = Column::from(column);
        }
    }

    /// Leaves only the pieces of column (`i`, `j`) that `stays` answers for.
    pub(crate) fn keep_spans(&mut self, i: usize, j: usize, stays: impl Fn((f64, f64)) -> bool) {
        let Some(column) = self.columns.get_mut(j * self.nx + i) else { return };
        if !column.iter().all(|&span| stays(span)) {
            let kept: Vec<(f64, f64)> = column.iter().copied().filter(|&span| stays(span)).collect();
            *column = kept.into();
        }
    }

    /// Puts material into column (i, j) over `span`, joined with what it meets there or comes
    /// within a cell of: a thinner gap would be a hollow or a slit the material never had.
    pub(crate) fn fill(&mut self, i: usize, j: usize, span: (f64, f64)) {
        if i >= self.nx || span.0 >= span.1 {
            return;
        }
        let cell = self.cell;
        let Some(kept) = self.columns.get_mut(j * self.nx + i) else { return };
        let mut column = Vec::from(std::mem::take(kept));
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
        *kept = Column::from(column);
        self.top = self.top.max(hi);
    }

    /// The material's volume, mm³ (each column standing for its cell).
    #[must_use]
    pub fn volume(&self) -> f64 {
        self.columns.iter().flat_map(|c| c.iter()).map(|(a, b)| b - a).sum::<f64>() * self.cell * self.cell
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
        Strip { g: self.layout(), j0: 0, columns: &mut self.columns, tops: None, noted: None }
    }

    /// `f` on each strip of the stock (rows of columns, the same strips whatever the machine: the
    /// grid alone decides them), every strip on its own core at once; what each answered, in strip
    /// order. A strip changes only its own columns, so the stock afterwards is the same as going
    /// through the strips one after another. `poll` is called on this thread all the while.
    pub(crate) fn in_strips<R: Send>(&mut self, poll: &mut dyn FnMut(), f: impl Fn(&mut Strip<'_>) -> R + Sync) -> Vec<R> {
        self.in_strips_noting(None, poll, f)
    }

    /// [`DexelStock::in_strips`], adding to `was` every column it changes as it was.
    fn in_strips_noting<R: Send>(&mut self, was: Option<&mut Was>, poll: &mut dyn FnMut(), f: impl Fn(&mut Strip<'_>) -> R + Sync) -> Vec<R> {
        let g = self.layout();
        let rows = self.ny.div_ceil(STRIPS).max(MIN_STRIP_ROWS);
        let note = was.is_some();
        let done = solidcraft_cam_par::map_chunks_mut(&mut self.columns, rows * g.nx, poll, |k, columns| {
            let tops = Some(Tops::new(columns.len() / g.nx.max(1), g.nx));
            let noted = note.then(|| Noted { seen: vec![false; columns.len()], was: Vec::new() });
            let mut strip = Strip { g, j0: k * rows, columns, tops, noted };
            let answer = f(&mut strip);
            (answer, strip.noted.map(|n| n.was).unwrap_or_default())
        });
        let mut answers = Vec::with_capacity(done.len());
        let mut all = was;
        for (k, (answer, columns)) in done.into_iter().enumerate() {
            answers.push(answer);
            if let Some(all) = &mut all {
                all.0.extend(columns.into_iter().map(|(at, c)| (k * rows * g.nx + at, c)));
            }
        }
        answers
    }

    /// This stock with the columns of `was` put back.
    pub(crate) fn as_it_was(&self, was: &Was) -> DexelStock {
        let mut stock = self.clone();
        // A column noted by two cuts was first as the earlier one found it.
        for (at, column) in was.0.iter().rev() {
            if let Some(c) = stock.columns.get_mut(*at) {
                c.clone_from(column);
            }
        }
        stock
    }

    /// The columns in which `other`, on the same grid, is not as this stock: what
    /// [`DexelStock::as_it_was`] makes `other` of.
    pub(crate) fn apart_from(&self, other: &DexelStock) -> Was {
        let rows = self.columns.chunks(COMPARED).zip(other.columns.chunks(COMPARED)).collect::<Vec<_>>();
        let apart = solidcraft_cam_par::map(rows.len(), |k| {
            let (ours, theirs) = rows.get(k).copied().unwrap_or_default();
            let at = |(i, (a, b)): (usize, (&Column, &Column))| (a != b).then(|| (k * COMPARED + i, b.clone()));
            ours.iter().zip(theirs).enumerate().filter_map(at).collect::<Vec<_>>()
        });
        Was(apart.into_iter().flatten().collect())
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

    /// FOR DRAWING ONLY: a copy of this stock with the two wedges beside a dovetail tenon taken
    /// out, so a picture shows the undercut. `min` and `max` are the box the tenon is on and
    /// `tenon` its sizes ([`solidcraft_cam_model::Tenon`]), in this stock's frame; the tenon is
    /// centered across the box.
    ///
    /// The simulated stock keeps the wedges on purpose (more material is the safe side for every
    /// check), so nothing that decides anything may read this copy: no gouge or collision check,
    /// no rest machining, no stock handed to a later setup. A column is cut where its center is
    /// in a wedge, so the flank is drawn in steps one cell wide.
    #[must_use]
    pub fn drawn_with_tenon(&self, min: [f64; 3], max: [f64; 3], tenon: &solidcraft_cam_model::Tenon) -> DexelStock {
        let mut out = self.clone();
        let (half, height, tan) = (0.5 * tenon.width, tenon.height, tenon.angle.tan());
        let fits = [half, height, tan].iter().all(|v| v.is_finite()) && half > 0.0 && height > 0.0 && tan >= 0.0;
        let fits = fits && min.iter().chain(&max).all(|v| v.is_finite());
        if !fits {
            return out;
        }
        let across = match tenon.along {
            solidcraft_cam_model::StockAxis::X => 1,
            solidcraft_cam_model::StockAxis::Y => 0,
        };
        let middle = 0.5 * (min[across] + max[across]);
        let (bottom, top) = (min[2], min[2] + height);
        for j in 0..out.ny {
            for i in 0..out.nx {
                let (cx, cy) = out.center(i, j);
                let beside = (if across == 1 { cy } else { cx } - middle).abs() - half;
                if beside <= 0.0 {
                    continue;
                }
                // The flank widens downward: this far beside the tenon's top it is reached
                // `beside / tan` below the top. Under that there is tenon; above it, air.
                let from = if tan > 1e-12 { (top - beside / tan).max(bottom) } else { bottom };
                if let Some(col) = out.columns.get_mut(j * out.nx + i) {
                    subtract(col, &mut [(from, top)]);
                }
            }
        }
        out
    }

    /// Cuts `spans` (rapids are passed over) out of the stock in order, every strip of rows on
    /// its own core at once ([`DexelStock::in_strips`]); returns the volume removed, mm³. What a
    /// cut leaves in a column depends on that column and the spans in order alone, so the stock
    /// afterwards is the one [`DexelStock::cut_span`] over the spans one by one leaves. A strip
    /// stops early once `cancel` answers true (asked every [`CANCEL_SPANS`] spans it cuts); the
    /// stock is then part cut and should be dropped.
    pub fn cut_spans(&mut self, cutter: &Cutter, spans: &[Span], cancel: &(dyn Fn() -> bool + Sync)) -> f64 {
        self.cut_spans_noting(cutter, spans, cancel, None)
    }

    /// [`DexelStock::cut_spans`], adding to `was` every column it changes as it was.
    pub(crate) fn cut_spans_noting(&mut self, cutter: &Cutter, spans: &[Span], cancel: &(dyn Fn() -> bool + Sync), was: Option<&mut Was>) -> f64 {
        self.cut_spans_polled(cutter, spans, &mut || (), cancel, was)
    }

    /// That, with `poll` asked on the caller's own thread meanwhile.
    fn cut_spans_polled(
        &mut self,
        cutter: &Cutter,
        spans: &[Span],
        poll: &mut dyn FnMut(),
        cancel: &(dyn Fn() -> bool + Sync),
        was: Option<&mut Was>,
    ) -> f64 {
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
        let removed = self.in_strips_noting(was, poll, |strip| {
            let (y0, y1) = strip.y_extent();
            let mut removed = 0.0;
            let mut k = 0;
            let mut asked = 0;
            while let Some(span) = spans.get(k) {
                if k >= asked {
                    asked = k + CANCEL_SPANS;
                    if cancel() {
                        break;
                    }
                }
                let (lo, hi) = reach_y(span);
                if span.rapid || hi < y0 || lo > y1 {
                    k += 1;
                    continue;
                }
                match spans.get(k..).map(|s| s.split_at(Strip::level_run(cutter, s))) {
                    Some((run, _)) if run.len() > 1 => {
                        removed += strip.cut_level_run(cutter, run);
                        k += run.len();
                    }
                    _ => {
                        removed += strip.cut_span(cutter, span);
                        k += 1;
                    }
                }
            }
            removed
        });
        removed.into_iter().sum::<f64>() * cell * cell
    }

    /// [`DexelStock::cut_spans`] for a caller that can be asked to stop on its own thread alone:
    /// `None` when it was, the stock then cut part way.
    pub(crate) fn cut_all(&mut self, cutter: &Cutter, spans: &[Span], cancel: &dyn Fn() -> bool) -> Option<f64> {
        let stop = AtomicBool::new(false);
        let poll = &mut || {
            if !stop.load(Ordering::Relaxed) && cancel() {
                stop.store(true, Ordering::Relaxed);
            }
        };
        let removed = self.cut_spans_polled(cutter, spans, poll, &|| stop.load(Ordering::Relaxed), None);
        (!stop.load(Ordering::Relaxed)).then_some(removed)
    }

    /// Drops all the material but what stands within `radius` (each span's own) of one of `spans`,
    /// seen from above: for a look that asks about those alone, which reads no other column.
    pub(crate) fn keep_near(&mut self, spans: &[(Span, f64)]) {
        let hair = self.cell;
        self.in_strips(&mut || (), |strip| {
            let ((r0, r1), nx) = (strip.rows(), strip.g.nx);
            let mut near = Vec::new();
            for j in r0..r1 {
                let y = strip.g.center(0, j).1;
                let mut keep = vec![false; nx];
                for (s, radius) in spans {
                    rows_of(std::slice::from_ref(s), y, radius + hair, &mut near);
                    for &(a, b) in &near {
                        let at = |x: f64| ((x - strip.g.x0) / strip.g.cell).clamp(0.0, nx as f64);
                        keep.iter_mut().take(at(b).ceil() as usize + 1).skip(at(a).floor() as usize).for_each(|k| *k = true);
                    }
                }
                let row = strip.columns.get_mut((j - r0) * nx..(j - r0 + 1) * nx).unwrap_or_default();
                for (column, _) in row.iter_mut().zip(&keep).filter(|(_, keep)| !**keep) {
                    *column = Column::Many(Vec::new());
                }
            }
        });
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

    /// Takes out all the machine's head passes through on `spans`, for a picture; returns the
    /// volume removed, mm³. Every column it changes is added to `was` as it was.
    pub(crate) fn cut_by_head(&mut self, head: &Head, spans: &[Span], mut was: Option<&mut Was>) -> f64 {
        let cell = self.cell;
        let (known, turned): (Vec<Span>, Vec<Span>) = spans.iter().partition(|s| head.sweeps(s).is_some());
        let sweeps: Vec<BlockSweep<'_>> = known.iter().filter_map(|s| head.sweeps(s)).flatten().collect();
        let taken = self.in_strips_noting(was.as_deref_mut(), &mut || (), |strip| sweeps.iter().map(|s| strip.cut_by(s)).sum::<f64>());
        let round = head.round.as_struck(|_| true).filter(|_| !turned.is_empty());
        let rest = round.map_or(0.0, |c| self.cut_spans_noting(&c, &turned, &|| false, was));
        taken.into_iter().sum::<f64>() * cell * cell + rest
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

/// Whether any of `cut` overlaps any of the column's material: a cut that does not leaves it as
/// it is.
fn meets(col: &Column, cut: &[(f64, f64)]) -> bool {
    col.iter().any(|&(a, b)| cut.iter().any(|&(c0, c1)| c1 > a && c0 < b))
}

/// Takes `cut` (any intervals, possibly overlapping) out of a column; returns the length removed.
fn subtract(col: &mut Column, cut: &mut [(f64, f64)]) -> f64 {
    if col.is_empty() || cut.is_empty() {
        return 0.0;
    }
    // Most cuts miss a column's material altogether (a finishing pass over a column an earlier
    // pass took lower): the column stays as it is, with nothing made or dropped.
    if !meets(col, cut) {
        return 0.0;
    }
    // One piece shortened by one cut, by far the most common: nothing is made to hold it.
    if let (Column::One([(a, b)]), [(c0, c1)]) = (&mut *col, &*cut)
        && (*c0 <= *a) != (*c1 >= *b)
    {
        let before = *b - *a;
        if *c0 <= *a {
            *a = *c1
        } else {
            *b = *c0
        }
        return (before - (*b - *a)).max(0.0);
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
    *col = out.into();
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
    columns: &[Column],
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
    let out_of_reach = |x: f64, y: f64| axis.x == 0.0 && axis.y == 0.0 && (x - tip.x).powi(2) + (y - tip.y).powi(2) > band.radius * band.radius;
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
                let (away, left) = ((x - tip.x).powi(2) + (y - tip.y).powi(2), band.radius - *reach);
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
    columns: &'a mut [Column],
    /// The highest material of its tiles, for a strip that follows many moves.
    tops: Option<Tops>,
    /// The columns changed so far as they were, where that is asked for.
    noted: Option<Noted>,
}

/// Columns of a strip as they were before it changed them.
struct Noted {
    /// Which columns of the strip are in `was`.
    seen: Vec<bool>,
    was: Vec<(usize, Column)>,
}

/// Columns of a stock as they were at an earlier time, by their place in it. A few of them stand
/// for a copy of the whole stock where little of it changes.
#[derive(Clone, Debug, Default)]
pub(crate) struct Was(Vec<(usize, Column)>);

impl Was {
    /// Its size in memory, bytes.
    pub(crate) fn bytes(&self) -> usize {
        self.0.len() * size_of::<(usize, Column)>() + self.0.iter().map(|(_, c)| c.held()).sum::<usize>()
    }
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
    fn above(&mut self, columns: &[Column], (ti, tj): (usize, usize), low: f64, now: bool) -> bool {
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
    fn live(tops: &mut Option<&mut Tops>, columns: &[Column], tj: usize, (from, to): (usize, usize), low: f64, now: bool, out: &mut Vec<(usize, usize)>) {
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

/// How far under a column's top what stands on it may come and still only touch it, mm: well over
/// the rounding of a pose, well under what counts as an overlap. A holder raised until it just clears
/// ends exactly on the stock's top, and every column under it would be asked about at every move.
pub(crate) const TOUCH: f64 = 5e-11;

/// A strip's material as it stood at one moment (see [`Strip::copy`]).
pub(crate) struct StripCopy {
    g: Layout,
    j0: usize,
    columns: Vec<Column>,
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
    columns: Vec<Column>,
    tops: Option<Tops>,
}

impl Beside {
    /// These rows as a strip, to follow the cuts.
    pub(crate) fn follow(&mut self, cut: impl FnOnce(&mut Strip<'_>)) {
        let mut strip = Strip { g: self.g, j0: self.j0, columns: &mut self.columns, tops: self.tops.take(), noted: None };
        cut(&mut strip);
        self.tops = strip.tops.take();
    }

    fn column(&self, i: usize, j: usize) -> Option<&Column> {
        self.columns.get(j.checked_sub(self.j0)? * self.g.nx + i)
    }
}

/// The most spans of one [`Strip::level_run`], and how long it may be in the tool's radius: past
/// that most of its box is far from any one of its columns.
const RUN_SPANS: usize = 48;
const RUN_LENGTH: f64 = 3.0;

/// Where along the row at `y` a round of `radius` going along `run` comes, as stretches in X put in
/// `out`, those that meet made one.
fn rows_of(run: &[Span], y: f64, radius: f64, out: &mut Vec<(f64, f64)>) {
    out.clear();
    if !(radius > 0.0) {
        return;
    }
    for s in run {
        let (a, b) = (s.from, s.to);
        let mut stretch = (f64::INFINITY, f64::NEG_INFINITY);
        let mut reaches = |x: f64| stretch = (stretch.0.min(x), stretch.1.max(x));
        for p in [a, b] {
            let half = radius * radius - (y - p.y) * (y - p.y);
            if half >= 0.0 {
                reaches(p.x - half.sqrt());
                reaches(p.x + half.sqrt());
            }
        }
        // The two sides of the way between, `radius` off it.
        let (dx, dy) = (b.x - a.x, b.y - a.y);
        let long = dx.hypot(dy);
        if long > 0.0 && dy != 0.0 {
            for side in [radius, -radius] {
                let (nx, ny) = (-dy / long * side, dx / long * side);
                let t = (y - a.y - ny) / dy;
                if (0.0..=1.0).contains(&t) {
                    reaches(a.x + nx + t * dx);
                }
            }
        }
        if stretch.0 > stretch.1 {
            continue;
        }
        match out.last_mut() {
            Some(last) if stretch.0 <= last.1 && stretch.1 >= last.0 => *last = (last.0.min(stretch.0), last.1.max(stretch.1)),
            _ => out.push(stretch),
        }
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

    fn column(&self, i: usize, j: usize) -> Option<&Column> {
        self.columns.get((j.checked_sub(self.j0)?) * self.g.nx + i)
    }

    fn subtract(&mut self, i: usize, j: usize, cut: &mut [(f64, f64)]) -> f64 {
        let at = (j - self.j0) * self.g.nx + i;
        let Some(col) = self.columns.get_mut(at) else { return 0.0 };
        if let Some(noted) = &mut self.noted
            && meets(col, cut)
            && let Some(seen) = noted.seen.get_mut(at).filter(|seen| !**seen)
        {
            *seen = true;
            noted.was.push((at, col.clone()));
        }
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
        let (Some((lo_a, hi_a)), Some((lo_b, hi_b))) =
            (cutter.bounds(span.from, span.axis_from, part), cutter.bounds(span.to, span.axis_from, part))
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

    /// How many of `spans`, from the first on, [`Strip::cut_level_run`] takes in one go: feeds of a
    /// tool standing straight down, at one height, each short beside the tool, as the chords of an
    /// arc are. 0 or 1 where there is nothing to gain.
    pub(crate) fn level_run(cutter: &Cutter, spans: &[Span]) -> usize {
        let (Some(first), bottom) = (spans.first(), cutter.bottom()) else { return 0 };
        if !bottom.widen {
            return 0;
        }
        let mut left = RUN_LENGTH * bottom.radius;
        let mut at = first.from;
        let goes_on = |s: &&Span| {
            let long = (s.to - s.from).len();
            left -= long;
            let joined = s.from == at;
            at = s.to;
            joined
                && !s.rapid
                && s.axis_from == Vec3::Z
                && s.axis_to == Vec3::Z
                && s.from.z == first.from.z
                && s.to.z == first.from.z
                && long <= bottom.radius
                && left >= 0.0
        };
        spans.iter().take(RUN_SPANS).take_while(goes_on).count()
    }

    /// Cuts the flutes along a [`Strip::level_run`] out of the strip, each column once: the run's
    /// spans leave it as deep as the nearest of them does, the same heights to the last bit as one
    /// span after the other ([`Strip::cut_vertical`]). An arc's chords pass over a column many
    /// times, a wide tool's fifty times over.
    pub(crate) fn cut_level_run(&mut self, cutter: &Cutter, run: &[Span]) -> f64 {
        let crate::cutter::Bottom { radius, ref profile, lowest, .. } = *cutter.bottom();
        let (Some(first), Some(flat)) = (run.first(), profile.first().filter(|st| st.rise == crate::cutter::Rise::Flat).map(|st| st.to)) else {
            return run.iter().map(|s| self.cut_span(cutter, s)).sum();
        };
        let (z, flute) = (first.from.z, cutter.flute_length());
        let level = z + lowest;
        let (lo, hi) = run.iter().fold((first.from, first.from), |(lo, hi), s| (lo.min(s.to), hi.max(s.to)));
        let round = Vec3::new(radius, radius, 0.0);
        let Some((i0, i1, j0, j1)) = self.g.range(lo - round, hi + round, self.rows()) else { return 0.0 };
        // How low the flutes come over a column on one span, as `cut_vertical` works it out.
        let low = |s: &Span, x: f64, y: f64| -> Option<f64> {
            let (dx, dy) = (s.to.x - s.from.x, s.to.y - s.from.y);
            let (ex, ey) = (s.from.x - x, s.from.y - y);
            let l2 = dx * dx + dy * dy;
            let at = |t: f64| z + crate::cutter::bottom_in(profile, (ex + t * dx).hypot(ey + t * dy).min(radius)).unwrap_or(flute);
            if l2 < 1e-24 {
                return (ex * ex + ey * ey <= radius * radius).then(|| at(0.0));
            }
            let bq = ex * dx + ey * dy;
            let disc = bq * bq - l2 * (ex * ex + ey * ey - radius * radius);
            if disc < 0.0 {
                return None;
            }
            let root = disc.sqrt();
            let (t0, t1) = (((-bq - root) / l2).max(0.0), ((-bq + root) / l2).min(1.0));
            if t0 > t1 {
                return None;
            }
            let nearest = -bq / l2;
            let ends = at(t0).min(at(t1));
            Some(if nearest > t0 && nearest < t1 { ends.min(at(nearest)) } else { ends })
        };
        let mut live = Vec::new();
        let mut read = None;
        let (mut wide, mut full) = (Vec::new(), Vec::new());
        let mut cut = Vec::with_capacity(1);
        let mut removed = 0.0;
        for j in j0..=j1 {
            let tile_row = (j - self.j0) / TILE;
            if read != Some(tile_row) {
                read = Some(tile_row);
                Tops::live(&mut self.tops.as_mut(), self.columns, tile_row, (i0, i1), level, false, &mut live);
            }
            if live.is_empty() {
                continue;
            }
            let y = self.g.center(i0, j).1;
            // Along this row: where the run comes at all, and where its flat end surely goes.
            rows_of(run, y, radius + 1e-9, &mut wide);
            rows_of(run, y, flat - 1e-9, &mut full);
            for i in live.iter().flat_map(|&(a, b)| a..=b) {
                if self.column(i, j).and_then(|c| c.last()).is_none_or(|top| top.1 <= level) {
                    continue;
                }
                let x = self.g.center(i, j).0;
                let within = |rows: &[(f64, f64)]| rows.iter().any(|&(a, b)| a <= x && x <= b);
                let z_low = if within(&full) {
                    Some(level)
                } else if within(&wide) {
                    let off = |s: &Span| {
                        let (dx, dy, ex, ey) = (s.to.x - s.from.x, s.to.y - s.from.y, x - s.from.x, y - s.from.y);
                        let l2 = dx * dx + dy * dy;
                        let t = if l2 > 0.0 { ((ex * dx + ey * dy) / l2).clamp(0.0, 1.0) } else { 0.0 };
                        (ex - t * dx).powi(2) + (ey - t * dy).powi(2)
                    };
                    let nearest = run.iter().map(off).fold(f64::INFINITY, f64::min);
                    let near = nearest + 1e-6 * (1.0 + nearest);
                    run.iter().filter(|s| off(s) <= near).filter_map(|s| low(s, x, y)).reduce(f64::min)
                } else {
                    None
                };
                let Some(z_low) = z_low else { continue };
                cut.clear();
                cut.push((z_low, z + flute));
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
                let dist = |t: f64| (ex + t * dx).hypot(ey + t * dy);
                let low = |t: f64| a.z + (b.z - a.z) * t + crate::cutter::bottom_in(profile, dist(t).min(radius)).unwrap_or(flute);
                // Nothing to take from a column whose material is all below the lowest the flutes
                // could reach over it: no lower than the span's lower end plus the flutes' bottom
                // at the column's nearest distance (the profile widens, so its bottom only rises
                // with distance). The answer is then the same as cutting it: nothing is removed.
                let nearest = if l2 < 1e-24 { t0 } else { (-(ex * dx + ey * dy) / l2).clamp(t0, t1) };
                let floor = a.z.min(b.z) + crate::cutter::bottom_in(profile, dist(nearest).min(radius)).unwrap_or(flute);
                if top <= floor {
                    continue;
                }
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
                    crate::cutter::sweep_low_candidates(profile, px.hypot(py), (b.z - a.z) / length, &mut candidates);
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
        let low = low_a.min(low_b) + TOUCH;
        if low >= self.g.top {
            return true;
        }
        self.clear_round(a, b, cutter.max_radius(part), low)
    }

    /// Whether no column within `radius` of the way from `a` to `b` holds material above `low`.
    pub(crate) fn clear_round(&mut self, a: Vec3, b: Vec3, radius: f64, low: f64) -> bool {
        if low >= self.g.top {
            return true;
        }
        let radius = radius + 1e-5;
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
                if (ex - t * dx).powi(2) + (ey - t * dy).powi(2) <= radius * radius {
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
        let low = low_a.min(low_b) + TOUCH;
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
                if upright && (ex - t * dx).powi(2) + (ey - t * dy).powi(2) > radius * radius {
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
        // `band` is the skin and a cell, of which half a cell is slack. A dip straight down into
        // a floor by less than that still reads as its skin: accepted only because
        // [`crate::sure_hits`] catches it (Verify Vera, 2026-12-23).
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
        let Some(low) = cutter.lowest_z(tip, axis, part) else { return true };
        let (stands, radius) = (axis.x == 0.0 && axis.y == 0.0, cutter.max_radius(part));
        let mut cut = Vec::new();
        for j in ja..=jb {
            for i in i0..=i1 {
                let Some(col) = self.columns.get((j - r0) * nx + i) else { continue };
                // Passed over before solving for it, as in [`overlap_in`]: all of it below the
                // pieces or above them, or beside a tool that stands straight up or down.
                match (col.first(), col.last()) {
                    (Some(&(bottom, _)), Some(&(_, top))) if top > low && bottom < hi.z => {}
                    _ => continue,
                }
                let (x, y) = self.g.center(i, j);
                if stands && (x - tip.x).powi(2) + (y - tip.y).powi(2) > radius * radius {
                    continue;
                }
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

    /// Takes all a piece of the machine's head passes through out of the strip; returns the length
    /// removed, summed over its columns, mm.
    fn cut_by(&mut self, s: &BlockSweep<'_>) -> f64 {
        let mut removed = 0.0;
        self.under(s, 0.0, |strip, (i, j), swept, _| {
            removed += strip.subtract(i, j, &mut [swept]);
            0.0
        });
        removed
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

/// A solid against the stock it was made of ([`DexelStock::against`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Against {
    /// The longest piece of any of the stock's columns the solid leaves out, mm: 0 where it holds
    /// all of the stock.
    pub short: f64,
    /// The farthest any of the solid's own columns reaches from the stock's nearest, mm.
    pub off: f64,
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

/// The material of `solid` along Z at `at`, over `span`, or `None` once `stop` is set.
///
/// The signed distance changes no faster than the point moves, so a point `d` from the surface
/// proves the column `d` to either side of it: the span is taken from its middle, and what that
/// leaves on either side the same way, until no more than `eps` is left. A tall solid column
/// takes a handful of looks, where a walk up it starts again from `eps` past each surface. What is
/// left holds the surface, and is material where it touches some.
///
/// Where a boss stands on a plate a look can land on the face they share (distance 0, not
/// inside): runs no more than two `eps` apart are one, so the column is not split there. It only
/// ever adds material.
fn solid_column(
    solid: &dyn Obstacle,
    to_solid: &Rigid3,
    at: [f64; 2],
    span: (f64, f64),
    eps: f64,
    stop: &AtomicBool,
) -> Result<Option<Vec<(f64, f64)>>, SimError> {
    let mut col: Vec<(f64, f64)> = Vec::new();
    let mut add = |a: f64, b: f64| match col.last_mut() {
        Some(last) if a - last.1 <= 2.0 * eps => last.1 = b,
        _ => col.push((a, b)),
    };
    // Where the proved column ends so far, and whether it ended in material.
    let (mut done, mut inside) = (span.0, false);
    // What is still to look at, the lowest last; `Some` for a proved stretch and its side.
    let mut left: Vec<(f64, f64, Option<bool>)> = vec![(span.0, span.1, None)];
    let mut steps = 0usize;
    while let Some((a, b, side)) = left.pop() {
        if let Some(material) = side {
            // The gap below it, up to `eps` wide, holds the surface.
            if material {
                add(done, b);
            } else if inside {
                add(done, a);
            }
            (done, inside) = (b, material);
            continue;
        }
        if b - a <= eps {
            continue;
        }
        if stop.load(Ordering::Relaxed) {
            return Ok(None);
        }
        steps += 1;
        if steps > MAX_COLUMN_STEPS {
            return Err(SimError::TooMuchWork(format!("over {MAX_COLUMN_STEPS} steps in one column of the solid: use a larger cell")));
        }
        let z = a.midpoint(b);
        let d = solid.signed_distance(to_solid.point(Vec3::new(at[0], at[1], z)))?;
        if !d.is_finite() {
            return Err(SimError::Obstacle(crate::ObstacleError::Failed(format!("signed distance {d}"))));
        }
        let reach = d.abs().max(0.5 * eps);
        let (lo, hi) = ((z - reach).max(a), (z + reach).min(b));
        left.extend([(hi, b, None), (lo, hi, Some(d < 0.0)), (a, lo, None)]);
    }
    if inside && span.1 > done {
        add(done, span.1);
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
        let empty = DexelStock { columns: vec![Column::default(); self.columns.len()], ..self.clone() };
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
        self.columns = rows.into_iter().flatten().map(Column::from).collect();
        let top = self.columns.iter().filter_map(|c| c.last()).fold(f64::NEG_INFINITY, |t, &(_, b)| t.max(b));
        if !top.is_finite() {
            return Err(SimError::Stock("the solid has no material inside the stock's box".into()));
        }
        self.top = top;
        Ok(Some(self))
    }

    /// How a solid made of this stock compares with it, both read along this grid's columns, each
    /// over its whole length: a dent anywhere along a wall or in the middle of a face shows as
    /// long as it is a cell wide. `to_solid` takes the stock's frame into the solid's. `None` once
    /// `cancel` has answered.
    ///
    /// # Errors
    /// [`SimError::TooMuchWork`] for a solid so far off the stock that a grid over both is past
    /// [`MAX_COLUMNS`] twice over, and as [`DexelStock::from_solid`].
    pub fn against(&self, solid: &(dyn Obstacle + Sync), to_solid: &Rigid3, cancel: &dyn Fn() -> bool) -> Result<Option<Against>, SimError> {
        let (lo, hi) = crate::process::box_in(to_solid, solid);
        let cell = self.cell;
        // The same grid, wide enough for all of the solid.
        let far = [self.x0 - lo.x, self.y0 - lo.y, hi.x - self.center(self.nx, 0).0, hi.y - self.center(0, self.ny).1];
        let more = far.into_iter().fold(0.0, f64::max) / cell;
        let (wide, high) = (self.nx as f64 + 2.0 * more + 4.0, self.ny as f64 + 2.0 * more + 4.0);
        if !(wide * high <= 2.0 * MAX_COLUMNS as f64) {
            return Err(SimError::TooMuchWork(format!("{wide:.0} × {high:.0} columns to measure the solid by")));
        }
        let pad = more.ceil() as usize + 1;
        let (nx, ny) = (self.nx + 2 * pad, self.ny + 2 * pad);
        let grid = DexelStock {
            x0: self.x0 - pad as f64 * cell,
            y0: self.y0 - pad as f64 * cell,
            cell,
            nx,
            ny,
            columns: vec![Column::default(); nx * ny],
            top: hi.z + cell,
        };
        let Some(made) = grid.of_solid(solid, to_solid, (lo.z - cell, hi.z + cell), cancel)? else { return Ok(None) };
        let stop = AtomicBool::new(false);
        let rows = solidcraft_cam_par::try_map_polled(
            ny,
            |j| {
                let mut row = Against { short: 0.0, off: 0.0 };
                let mut bare = Vec::new();
                for i in 0..nx {
                    if stop.load(Ordering::Relaxed) {
                        return Ok(None);
                    }
                    // The stock's own column here, if it has one.
                    let own = match (i.checked_sub(pad), j.checked_sub(pad)) {
                        (Some(i), Some(j)) if i < self.nx => self.columns.get(j * self.nx + i),
                        _ => None,
                    };
                    let own: &[(f64, f64)] = own.map_or(&[], |c| c);
                    let theirs: &[(f64, f64)] = made.columns.get(j * nx + i).map_or(&[], |c| c);
                    for &iv in own {
                        uncovered(iv, theirs, &mut bare);
                        row.short = bare.iter().map(|(a, b)| b - a).fold(row.short, f64::max);
                    }
                    for &iv in theirs {
                        uncovered(iv, own, &mut bare);
                        for &(a, b) in &bare {
                            let n = ((b - a) / cell).ceil().clamp(1.0, MAX_COLUMN_STEPS as f64) as usize;
                            for k in 0..=n {
                                let z = a + (b - a) * k as f64 / n as f64;
                                row.off = row.off.max(self.nearest((i as f64 - pad as f64, j as f64 - pad as f64), z));
                            }
                        }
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
        Ok(Some(rows.into_iter().fold(Against { short: 0.0, off: 0.0 }, |a, r| Against { short: a.short.max(r.short), off: a.off.max(r.off) })))
    }

    /// How far the height `z` over the column `at` (counted from the first, on the grid or off
    /// it) is from the nearest material of any column's centre line.
    fn nearest(&self, at: (f64, f64), z: f64) -> f64 {
        let mut best = f64::INFINITY;
        let most = self.nx.max(self.ny) as f64 + at.0.abs().max(at.1.abs());
        let mut ring = 0.0;
        // Square rings outward: past one farther than the best there is nothing nearer.
        while ring <= most && ring * self.cell < best {
            let mut look = |di: f64, dj: f64| {
                let (i, j) = (at.0 + di, at.1 + dj);
                if !(i >= 0.0 && j >= 0.0 && i < self.nx as f64 && j < self.ny as f64) {
                    return;
                }
                for &(a, b) in self.column(i as usize, j as usize) {
                    let dz = (a - z).max(z - b).max(0.0);
                    best = best.min(((di * self.cell).powi(2) + (dj * self.cell).powi(2) + dz * dz).sqrt());
                }
            };
            let n = ring as i64;
            for k in -n..=n {
                look(k as f64, -ring);
                look(k as f64, ring);
                if k.abs() < n {
                    look(-ring, k as f64);
                    look(ring, k as f64);
                }
            }
            ring += 1.0;
        }
        best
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

/// [`subtract`] with no way round making a new list.
#[cfg(test)]
fn subtract_plain(col: &mut Column, cut: &mut [(f64, f64)]) -> f64 {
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
    *col = out.into();
    (before - after).max(0.0)
}

/// [`DexelStock::cut_span`] as it was before columns out of the flutes' reach were passed over
/// and cuts missing a column left it untouched: every column of the span's box cut in full. The
/// tests hold the two to the same stock, column for column.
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
                let dist = |t: f64| (ex + t * dx).hypot(ey + t * dy);
                let low = |t: f64| a.z + (b.z - a.z) * t + cutter.flute_bottom(dist(t).min(radius)).unwrap_or(flute);
                // The same bottom as the quick cut (the few exact points): this reference holds
                // the passing-over and the subtracting to it, not how the bottom is found.
                let mut z_low = low(t0).min(low(t1));
                if l2 >= 1e-24 {
                    let length = l2.sqrt();
                    let nearest = -(ex * dx + ey * dy) / l2;
                    let (px, py) = (ex + nearest * dx, ey + nearest * dy);
                    let mut candidates = Vec::new();
                    crate::cutter::sweep_low_candidates(&cutter.bottom_profile(), px.hypot(py), (b.z - a.z) / length, &mut candidates);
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
                    removed += subtract_plain(col, &mut [(z_low, z_high)]);
                }
            }
        }
        removed * self.cell * self.cell
    }
}

#[cfg(test)]
mod column_tests {
    use super::*;

    #[test]
    fn a_column_cut_in_place_is_the_column_made_again_bit_for_bit() {
        // A repeatable run of numbers on a coarse grid, so ends often meet.
        let mut seed = 20_261_223_u64;
        let mut next = |n: u64| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            (seed >> 33) % n
        };
        let mut seen = [0; 3];
        for _ in 0..20_000 {
            let mut col: Column = match next(4) {
                0 => vec![(0.1, 0.7), (0.9, 2.3)],
                1 => Vec::new(),
                _ => vec![(0.1 * next(5) as f64, 1.3 + 0.1 * next(9) as f64)],
            }
            .into();
            let mut plain = col.clone();
            for _ in 0..4 {
                let mut cut: Vec<(f64, f64)> = (0..next(3) + 1).map(|_| (0.1 * next(24) as f64, 0.1 * next(24) as f64)).filter(|(a, b)| a <= b).collect();
                let (a, b) = (subtract(&mut col, &mut cut.clone()), subtract_plain(&mut plain, &mut cut));
                assert_eq!(a.to_bits(), b.to_bits(), "{col:?} {plain:?}");
                let bits = |c: &Column| c.iter().map(|(a, b)| (a.to_bits(), b.to_bits())).collect::<Vec<_>>();
                assert_eq!(bits(&col), bits(&plain));
                seen[col.len().min(2)] += 1;
            }
        }
        assert!(seen.iter().all(|n| *n > 1000), "{seen:?}");
    }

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
                let mut strip = Strip { g, j0: 7, columns, tops, noted: None };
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
                            assert_eq!(quick.map(|(d, c)| (d.to_bits(), c)), every.map(|(d, c)| (d.to_bits(), c)), "{part:?} at {tip:?} along {axis:?}");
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
        let mut strip = Strip { g, j0: 7, columns, tops, noted: None };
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

    /// A holder raised until it just clears stands exactly on the stock's top, whatever numbers its
    /// height is added up from: that is told clear at once ([`Strip::clear_along`]), and a hair lower it isn't.
    #[test]
    fn a_holder_standing_on_the_stocks_top_is_clear_and_a_hair_lower_is_not() {
        let mut t = crate::tests::tool(solidcraft_cam_model::ToolKind::FlatEndMill, 12.7, 0.0, 25.4, 50.8, 12.7);
        t.holder = Some(solidcraft_cam_model::Holder {
            description: "h".into(),
            product_id: None,
            segments: vec![solidcraft_cam_model::HolderSegment { height: 20.0, lower_diameter: 40.0, upper_diameter: 50.0 }],
        });
        let cutter = Cutter::from_tool(&t).unwrap();
        for k in 1..60 {
            let top = 25.4 + 0.254 * f64::from(k);
            let mut stock = DexelStock::boxed([0.0; 3], [70.0, 45.0, top], 0.5).unwrap();
            let g = stock.layout();
            let tops = Some(Tops::new(stock.columns.len() / g.nx, g.nx));
            let mut strip = Strip { g, j0: 0, columns: &mut stock.columns, tops, noted: None };
            let holder = |q| q == ToolPart::Holder;
            let mut told = |down: f64| {
                let (a, b) = (Vec3::new(20.0, 20.0, top - 50.8 - down), Vec3::new(50.0, 22.0, top - 50.8 - down));
                let poses = strip.overlap(&cutter, a, Vec3::Z, holder, None, None).is_none();
                (strip.clear_along(&cutter, a, b, holder), strip.clear_swept(&cutter, a, b, Vec3::Z, holder), poses)
            };
            assert_eq!(told(0.0), (true, true, true), "on a top at {top}");
            assert_eq!(told(1e-8), (false, false, false), "under a top at {top}");
        }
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
        let mut strip = Strip { g, j0: 7, columns, tops, noted: None };
        let (s, c) = std::f64::consts::FRAC_PI_6.sin_cos();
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

    #[test]
    fn a_column_is_written_and_read_as_its_list() {
        for list in [vec![], vec![(1.0, 2.0)], vec![(1.0, 2.0), (3.0, 4.0)]] {
            let column = Column::from(list.clone());
            let text = serde_json::to_string(&column).unwrap();
            assert_eq!(text, serde_json::to_string(&list).unwrap());
            assert!(serde_json::from_str::<Column>(&text).unwrap() == column);
            assert_eq!(column.held() > 0, list.len() > 1, "one interval needs nothing more");
        }
    }
}
