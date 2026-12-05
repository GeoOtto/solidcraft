//! The in-process stock as Z dexels: a square grid of vertical columns over the stock's XY
//! extent, each column holding the Z intervals that are still material at its centre.
//!
//! This is the simulation's own model of what is left, not a mesh of an exact solid: a column is
//! exact along Z (cuts are intersected with it analytically), and the XY grid is the resolution
//! the caller chose. A tool with a vertical axis on a straight feed span is swept exactly per
//! column (the lowest point the flutes reach over the span is found by convex minimisation); any
//! other span is cut pose by pose at half a cell apart.

use serde::{Deserialize, Serialize};
use solidcraft_cam_model::Stock;
use solidcraft_math::{Vec3, Vec3Geom};

use crate::SimError;
use crate::cutter::{Cutter, ToolPart};
use crate::motion::Span;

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
    /// earlier simulation: pass a [`DexelStock`] made from them instead), an empty stock, or a grid
    /// past [`MAX_COLUMNS`].
    pub fn from_stock(stock: &Stock, cell: f64) -> Result<DexelStock, SimError> {
        match stock {
            Stock::Box { min, max } => DexelStock::boxed(*min, *max, cell),
            Stock::Cylinder { center, radius, z_min, z_max } => DexelStock::cylinder(*center, *radius, *z_min, *z_max, cell),
            Stock::Tube { center, outer_radius, inner_radius, z_min, z_max } => {
                DexelStock::tube(*center, *outer_radius, *inner_radius, *z_min, *z_max, cell)
            }
            Stock::Body { body } => {
                Err(SimError::Stock(format!("stock from body {body} is not supported yet: build the dexel stock from the body's exact sections")))
            }
            Stock::FromSetup { setup } => Err(SimError::Stock(format!("stock from setup {setup}: pass that setup's simulated stock"))),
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
            return Err(SimError::Stock(format!("{fx} × {fy} columns is more than {MAX_COLUMNS}: use a larger cell")));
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
        DexelStock::round(center, radius, 0.0, z_min, z_max, cell)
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
        DexelStock::round(center, outer_radius, inner, z_min, z_max, cell)
    }

    /// A stock made column by column: `material(x, y)` gives the Z intervals of material on the
    /// vertical line through a column's centre (for a body, from its exact ray hits), over a grid
    /// covering `min` to `max` in X and Y. Intervals are sorted, overlapping ones joined, and empty
    /// or non-finite ones dropped.
    ///
    /// # Errors
    /// As [`DexelStock::from_stock`], and a stock with no material.
    pub fn from_columns(
        min: [f64; 2],
        max: [f64; 2],
        cell: f64,
        mut material: impl FnMut(f64, f64) -> Vec<(f64, f64)>,
    ) -> Result<DexelStock, SimError> {
        let mut s = DexelStock::grid(min, max, cell, f64::NEG_INFINITY)?;
        let mut top = f64::NEG_INFINITY;
        for j in 0..s.ny {
            for i in 0..s.nx {
                let (x, y) = s.center(i, j);
                let mut spans: Vec<(f64, f64)> = material(x, y).into_iter().filter(|(a, b)| a.is_finite() && b.is_finite() && b > a).collect();
                spans.sort_by(|a, b| a.0.total_cmp(&b.0));
                let mut joined: Vec<(f64, f64)> = Vec::with_capacity(spans.len());
                for (a, b) in spans {
                    match joined.last_mut() {
                        Some(last) if a <= last.1 => last.1 = last.1.max(b),
                        _ => joined.push((a, b)),
                    }
                }
                if let Some(last) = joined.last() {
                    top = top.max(last.1);
                }
                if let Some(c) = s.columns.get_mut(j * s.nx + i) {
                    *c = joined;
                }
            }
        }
        if !top.is_finite() {
            return Err(SimError::Stock("the stock has no material on any column".into()));
        }
        s.top = top;
        Ok(s)
    }

    fn round(center: [f64; 3], radius: f64, inner: f64, z_min: f64, z_max: f64, cell: f64) -> Result<DexelStock, SimError> {
        let radius = crate::positive("radius", radius)?;
        if !(z_min.is_finite() && z_max.is_finite() && z_max > z_min) {
            return Err(SimError::Stock(format!("the cylinder's Z extent {z_min} to {z_max} is empty")));
        }
        let mut s = DexelStock::grid([center[0] - radius, center[1] - radius], [center[0] + radius, center[1] + radius], cell, z_max)?;
        for j in 0..s.ny {
            for i in 0..s.nx {
                let (x, y) = s.center(i, j);
                let r = (x - center[0]).hypot(y - center[1]);
                if r <= radius
                    && (inner <= 0.0 || r > inner)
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

    /// The column range covering `lo..hi` in XY, or `None` when it misses the grid.
    fn range(&self, lo: Vec3, hi: Vec3) -> Option<(usize, usize, usize, usize)> {
        let half = self.cell / 2.0;
        let fi = |v: f64, o: f64| (v - o) / self.cell;
        let (i0, i1) = (fi(lo.x - half, self.x0).ceil().max(0.0), fi(hi.x + half, self.x0).floor().min(self.nx as f64 - 1.0));
        let (j0, j1) = (fi(lo.y - half, self.y0).ceil().max(0.0), fi(hi.y + half, self.y0).floor().min(self.ny as f64 - 1.0));
        if !(i0 <= i1 && j0 <= j1) {
            return None;
        }
        Some((i0 as usize, i1 as usize, j0 as usize, j1 as usize))
    }

    /// Takes `cut` (any intervals, possibly overlapping) out of column `k`; returns the length
    /// removed.
    fn subtract(&mut self, k: usize, cut: &mut [(f64, f64)]) -> f64 {
        let Some(col) = self.columns.get_mut(k) else { return 0.0 };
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

    /// Cuts the flutes at one pose out of the stock; returns the volume removed, mm³.
    pub fn cut_pose(&mut self, cutter: &Cutter, tip: Vec3, axis: Vec3) -> f64 {
        let flutes = |k: ToolPart| k == ToolPart::Flutes;
        let Some((lo, hi)) = cutter.bounds(tip, axis, flutes) else { return 0.0 };
        let Some((i0, i1, j0, j1)) = self.range(lo, hi) else { return 0.0 };
        let mut cut = Vec::new();
        let mut removed = 0.0;
        for j in j0..=j1 {
            for i in i0..=i1 {
                let (x, y) = self.center(i, j);
                cutter.line_intervals(tip, axis, Vec3::new(x, y, 0.0), Vec3::Z, flutes, &mut cut);
                removed += self.subtract(j * self.nx + i, &mut cut);
            }
        }
        removed * self.cell * self.cell
    }

    /// Cuts the flutes swept along a feed span; returns the volume removed, mm³.
    pub fn cut_span(&mut self, cutter: &Cutter, span: &Span) -> f64 {
        let vertical = span.fixed_axis() && (span.axis_from - Vec3::Z).len2() < 1e-18 && cutter.flutes_widen();
        if vertical {
            return self.cut_vertical(cutter, span);
        }
        let reach = cutter.flute_length();
        let n = crate::motion::span_samples(span, self.cell / 2.0, reach).unwrap_or(1);
        let mut removed = 0.0;
        for i in 0..=n {
            let p = span.at(i as f64 / n as f64);
            removed += self.cut_pose(cutter, p.tip, p.axis);
        }
        removed
    }

    /// The exact sweep of a vertical tool along a straight span.
    fn cut_vertical(&mut self, cutter: &Cutter, span: &Span) -> f64 {
        let radius = cutter.max_radius(|k| k == ToolPart::Flutes);
        let flute = cutter.flute_length();
        let (a, b) = (span.from, span.to);
        let lo = a.min(b) - Vec3::new(radius, radius, 0.0);
        let hi = a.max(b) + Vec3::new(radius, radius, 0.0);
        let Some((i0, i1, j0, j1)) = self.range(lo, hi) else { return 0.0 };
        let (dx, dy) = (b.x - a.x, b.y - a.y);
        let l2 = dx * dx + dy * dy;
        let mut cut = Vec::with_capacity(1);
        let mut removed = 0.0;
        for j in j0..=j1 {
            for i in i0..=i1 {
                let (x, y) = self.center(i, j);
                let (ex, ey) = (a.x - x, a.y - y);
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
                let low = |t: f64| a.z + (b.z - a.z) * t + cutter.flute_bottom(dist(t).min(radius)).unwrap_or(flute);
                // f is convex on t0..t1 (a convex, widening profile of a convex distance plus a
                // linear height); flat moves have their minimum at the nearest point.
                let t_best = if (b.z - a.z).abs() < 1e-12 {
                    if l2 < 1e-24 { t0 } else { (-(ex * dx + ey * dy) / l2).clamp(t0, t1) }
                } else {
                    golden_min(low, t0, t1)
                };
                let z_low = low(t_best).min(low(t0)).min(low(t1));
                let z_high = a.z.max(b.z) + flute;
                cut.clear();
                cut.push((z_low, z_high));
                removed += self.subtract(j * self.nx + i, &mut cut);
            }
        }
        removed * self.cell * self.cell
    }

    /// How deep the pieces `part` accepts overlap the material at a pose: the longest overlap of
    /// any column, mm, or `None` when they are clear.
    #[must_use]
    pub fn overlap(&self, cutter: &Cutter, tip: Vec3, axis: Vec3, part: impl Fn(ToolPart) -> bool + Copy) -> Option<f64> {
        let low = cutter.lowest_z(tip, axis, part)?;
        if low >= self.top {
            return None;
        }
        let (lo, hi) = cutter.bounds(tip, axis, part)?;
        let (i0, i1, j0, j1) = self.range(lo, hi)?;
        let mut cut = Vec::new();
        let mut deepest: Option<f64> = None;
        for j in j0..=j1 {
            for i in i0..=i1 {
                let col = self.column(i, j);
                if col.is_empty() {
                    continue;
                }
                let (x, y) = self.center(i, j);
                cutter.line_intervals(tip, axis, Vec3::new(x, y, 0.0), Vec3::Z, part, &mut cut);
                for &(c0, c1) in &cut {
                    for &(m0, m1) in col {
                        let o = c1.min(m1) - c0.max(m0);
                        if o > 1e-9 {
                            deepest = Some(deepest.map_or(o, |d| d.max(o)));
                        }
                    }
                }
            }
        }
        deepest
    }
}

/// The minimum of a convex function on `lo..=hi` by golden-section search.
fn golden_min(f: impl Fn(f64) -> f64, lo: f64, hi: f64) -> f64 {
    const G: f64 = 0.618_033_988_749_894_8;
    let (mut a, mut b) = (lo, hi);
    let mut c = b - G * (b - a);
    let mut d = a + G * (b - a);
    let (mut fc, mut fd) = (f(c), f(d));
    for _ in 0..60 {
        if (b - a).abs() < 1e-12 {
            break;
        }
        if fc < fd {
            b = d;
            d = c;
            fd = fc;
            c = b - G * (b - a);
            fc = f(c);
        } else {
            a = c;
            c = d;
            fc = fd;
            d = a + G * (b - a);
            fd = f(d);
        }
    }
    (a + b) / 2.0
}
