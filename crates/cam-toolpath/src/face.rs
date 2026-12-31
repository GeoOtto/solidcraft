//! Facing: zig-zag rows across a rectangle at each depth, each row running past the stock
//! ([`FaceEnds`]) so the cutter leaves the material fully at both ends, and each depth come down
//! onto and gone up off on an upright arc out there. One row alone runs down the middle.
//! Zig-zag means every other row is conventional rather than climb milling, the usual trade for
//! facing (no return rapids).

use cad_values::{Region2, Seg2};
use solidcraft_cam_model::{FaceEnds, Finding, FindingKind, Move, MoveKind, Passes, Stock};
use solidcraft_math::Aabb2;
use solidcraft_math::prelude::*;

use crate::build::Path;
use crate::{Cutter, Feeds, MAX_LEVELS, ToolpathError, check_passes, depth_levels};

/// How far past the stock the tool's edge goes where a pass only has to be clear of it (mm). A
/// facing pass's own ends are [`FaceEnds::for_tool`].
pub const RUN_OUT: f64 = 2.0;

/// An axis-aligned rectangle in the frame's XY plane: `(min, max)`.
pub type Rect = ([f64; 2], [f64; 2]);

/// A 3+2 work plane: origin, X and Z axes in WCS coordinates (`OperationKind::Positional`).
pub type WorkPlane = ([f64; 3], [f64; 3], [f64; 3]);

/// The stock's outline seen from +Z of the toolpath's frame: the WCS, or `plane` for a 3+2
/// operation (the stock's extent in the plane's X and Y).
pub fn stock_outline(stock: &Stock, plane: Option<&WorkPlane>) -> Result<Rect, ToolpathError> {
    match stock {
        Stock::Body { .. } | Stock::FromSetup { .. } => Err(ToolpathError::Unsupported("facing stock given as a body; give the face area")),
        _ => {
            let (lo, hi) = stock_extent(stock, plane)?;
            Ok(([lo[0], lo[1]], [hi[0], hi[1]]))
        }
    }
}

/// The outline (bounding rectangle) of what `remaining` holds from `bottom` up to its top, read
/// with [`crate::rest::SECTION_TOL`]: the area a face of stock carried from another setup covers.
/// `None` when it holds nothing there (nothing to face).
///
/// # Errors
/// A section `remaining` refuses ([`ToolpathError::Remaining`]).
pub fn carried_outline(remaining: &dyn crate::remaining::Remaining, bottom: f64) -> Result<Option<Rect>, ToolpathError> {
    let Some(top) = remaining.top() else { return Ok(None) };
    // Stock whose top is at or below the face's bottom holds nothing to face (Ben, #158).
    if top <= bottom {
        return Ok(None);
    }
    let section = crate::remaining::section_of(remaining, bottom, top, crate::rest::SECTION_TOL)?;
    if section.is_empty() {
        return Ok(None);
    }
    regions_bounds(&section).map(Some)
}

/// The Z of the stock's top in the toolpath's frame: the WCS, or `plane` for a 3+2 operation
/// (the stock's highest point along the plane's Z).
pub fn stock_top(stock: &Stock, plane: Option<&WorkPlane>) -> Result<f64, ToolpathError> {
    match stock {
        Stock::Body { .. } | Stock::FromSetup { .. } => Err(ToolpathError::Unsupported("heights from stock given as a body")),
        _ => Ok(stock_extent(stock, plane)?.1[2]),
    }
}

/// The stock's extent (lowest and highest X, Y, Z) in the toolpath's frame, exactly: a box's
/// corners, or a cylinder's (or tube's outer cylinder's) extremes along each axis of the frame.
pub fn stock_extent(stock: &Stock, plane: Option<&WorkPlane>) -> Result<([f64; 3], [f64; 3]), ToolpathError> {
    let axes = match plane {
        None => [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
        Some((_, x, z)) => plane_axes(*x, *z)?,
    };
    let origin = plane.map(|p| p.0).unwrap_or([0.0; 3]);
    let dot = |a: [f64; 3], b: [f64; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let rel = |p: [f64; 3]| [p[0] - origin[0], p[1] - origin[1], p[2] - origin[2]];
    let mut lo = [f64::INFINITY; 3];
    let mut hi = [f64::NEG_INFINITY; 3];
    match *stock {
        // A dovetail tenon is the bottom of the box, narrowed inside it (its foot fits across the
        // box, `check_stock`), so the box's corners bound the stock.
        Stock::Box { min, max, .. } => {
            for i in 0..8 {
                let corner =
                    [if i & 1 == 0 { min[0] } else { max[0] }, if i & 2 == 0 { min[1] } else { max[1] }, if i & 4 == 0 { min[2] } else { max[2] }];
                for (k, u) in axes.iter().enumerate() {
                    let t = dot(rel(corner), *u);
                    lo[k] = lo[k].min(t);
                    hi[k] = hi[k].max(t);
                }
            }
        }
        // A tube reaches as far as its outer cylinder; facing over its hole cuts air.
        Stock::Cylinder { center, radius, z_min, z_max } | Stock::Tube { center, outer_radius: radius, z_min, z_max, .. } => {
            if !(radius.is_finite() && radius >= 0.0) {
                return Err(ToolpathError::Parameter { name: "stock radius", value: radius });
            }
            // Along a frame axis u, the cylinder (axis WCS Z) reaches its centre line's ends
            // projected, plus or minus the radius times the part of u across the axis.
            for (k, u) in axes.iter().enumerate() {
                let across = radius * (1.0 - u[2] * u[2]).max(0.0).sqrt();
                for z in [z_min, z_max] {
                    let t = dot(rel([center[0], center[1], z]), *u);
                    lo[k] = lo[k].min(t - across);
                    hi[k] = hi[k].max(t + across);
                }
            }
        }
        Stock::Body { .. } | Stock::FromSetup { .. } => return Err(ToolpathError::Unsupported("stock given as a body")),
    }
    if !lo.iter().chain(hi.iter()).all(|v| v.is_finite()) {
        return Err(ToolpathError::Parameter { name: "stock extent", value: f64::NAN });
    }
    Ok((lo, hi))
}

/// The unit X, Y and Z of a work plane from its X and Z axes (Y = Z × X). Refuses axes that
/// are not finite, nearly zero, or not at right angles.
pub fn plane_axes(x: [f64; 3], z: [f64; 3]) -> Result<[[f64; 3]; 3], ToolpathError> {
    let norm = |a: [f64; 3]| (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt();
    let (nx, nz) = (norm(x), norm(z));
    if !(nx.is_finite() && nz.is_finite() && nx > 1e-9 && nz > 1e-9) {
        return Err(ToolpathError::Parameter { name: "work plane axis", value: nx.min(nz) });
    }
    let x = [x[0] / nx, x[1] / nx, x[2] / nx];
    let z = [z[0] / nz, z[1] / nz, z[2] / nz];
    let d = x[0] * z[0] + x[1] * z[1] + x[2] * z[2];
    if d.abs() > 1e-6 {
        return Err(ToolpathError::Parameter { name: "work plane axes (not at right angles)", value: d });
    }
    let y = [z[1] * x[2] - z[2] * x[1], z[2] * x[0] - z[0] * x[2], z[0] * x[1] - z[1] * x[0]];
    Ok([x, y, z])
}

/// The bounding rectangle of `regions`.
pub fn regions_bounds(regions: &[Region2]) -> Result<Rect, ToolpathError> {
    crate::geom2::check_regions(regions)?;
    let mut b = Aabb2::EMPTY;
    for r in regions {
        for s in &r.outer.segs {
            let sb = s.bounds();
            b.add(sb.min);
            b.add(sb.max);
        }
    }
    if b.is_empty() {
        return Err(ToolpathError::NoGeometry);
    }
    Ok(([b.min.x, b.min.y], [b.max.x, b.max.y]))
}

/// The rows [`face`] runs over `area`: the first row's centre Y, how many rows `s` apart, and
/// the X every row's centre runs between (past the area by the ends' extension).
struct Rows {
    first: f64,
    rows: usize,
    xa: f64,
    xb: f64,
}

impl Rows {
    /// Whether the cutter is clear of `stock` at the rows' low end and at their high one.
    fn off(&self, stock: Option<Rect>, cutter: Cutter) -> [bool; 2] {
        let clear = cutter.radius - crate::geom2::TOL;
        stock.map_or([false; 2], |([x0, _], [x1, _])| [x0 - self.xa >= clear, self.xb - x1 >= clear])
    }
}

/// `ends` checked: finite, not negative.
fn checked(ends: FaceEnds) -> Result<FaceEnds, ToolpathError> {
    for (name, value) in [("pass extension", ends.extension), ("arc radius", ends.arc_radius)] {
        if !(value.is_finite() && value >= 0.0) {
            return Err(ToolpathError::Parameter { name, value });
        }
    }
    Ok(ends)
}

/// How far the last of several rows reaches past the area's far edge at least, as a share of the
/// cutter's diameter. The first row's cut is wider than the stepover by no more than this.
const FAR_EDGE_OVERLAP: f64 = 0.02;

/// The least flat a cutter's end has, as a share of its radius, for a Face to go by it: under that it
/// is a ball or as good as one, which leaves ridges at any stepover.
const FLAT_ENOUGH: f64 = 0.1;

/// How far from its middle the cutter leaves the floor flat: its radius less its corner's. All of the
/// radius for a round end, which has no flat to go by.
fn flat_of(cutter: Cutter) -> f64 {
    let flat = cutter.radius - cutter.corner.max(0.0);
    if flat >= FLAT_ENOUGH * cutter.radius { flat } else { cutter.radius }
}

/// The stepover a new Face starts at, as a share of the cutter's diameter.
pub const USUAL_STEPOVER: f64 = 0.7;

/// What a Face says when it steps over by less than the stepover somebody gave it. One still at
/// [`USUAL_STEPOVER`] was filled in, before the tool had its corner radius: that one just follows.
pub const CLOSER: &str = "Stepped over by {}, the flat of the tool: its corner radius would leave strips standing at the stepover given";

/// The stepover a Face runs at when `s` is asked for: no wider than the flat of the cutter's end, a
/// little less, or the corner radius would leave a strip standing between two rows.
#[must_use]
pub fn stepover_for(cutter: Cutter, s: f64) -> f64 {
    let flat = flat_of(cutter);
    if flat < cutter.radius { s.min(2.0 * flat * (1.0 - FAR_EDGE_OVERLAP)) } else { s }
}

fn rows(area: Rect, cutter: Cutter, s: f64, ends: FaceEnds) -> Result<Rows, ToolpathError> {
    let ([x0, y0], [x1, y1]) = area;
    let r = cutter.radius;
    if !(s.is_finite() && s > 0.0 && s <= 2.0 * r) {
        return Err(ToolpathError::Parameter { name: "stepover", value: s });
    }
    // Row centres: the first row's cutter reaches `s` into the area, the flat of the last one's covers
    // y1.
    let flat = flat_of(cutter);
    let first = y0 - r + s;
    let rows = if y1 - y0 <= s + 1e-9 * s { 0.0 } else { ((y1 - flat - first) / s - 1e-9).ceil().max(1.0) };
    if rows + 1.0 > MAX_LEVELS as f64 {
        return Err(ToolpathError::TooManyPasses);
    }
    // One row covers it all: down the middle, the same overhang on both sides, instead of a
    // cutter hanging over one side with its other edge on the stock's.
    // Several rows whose last one would end right on the far edge (a width of a whole number of
    // stepovers) move over by a little of what hangs over the near side: stock a hair over size
    // must not keep a thin fin there.
    let first = if rows < 1.0 {
        0.5 * (y0 + y1)
    } else {
        let far = first + rows * s + flat - y1;
        let near = r + flat - s;
        first + (FAR_EDGE_OVERLAP * 2.0 * r - far).min(0.5 * (near - far)).max(0.0)
    };
    let past = checked(ends)?.extension;
    Ok(Rows { first, rows: rows as usize + 1, xa: x0 - past, xb: x1 + past })
}

/// The rectangle every tool centre of [`face`] over `area` lies in, entries, arcs and run-outs
/// included: `([xa, first row], [xb, last row])`. A fixture check of a face must use this, not
/// the area (Verify Vera, #209: the rows run past the stock).
///
/// # Errors
/// As [`face`] for the stepover and the number of rows.
pub fn swept(area: Rect, cutter: Cutter, stepover: f64, ends: FaceEnds) -> Result<Rect, ToolpathError> {
    let Rows { first, rows, xa, xb } = rows(area, cutter, stepover, ends)?;
    // The turns between rows bulge half a stepover past the rows' ends ([`end_turn`]).
    let turn = if rows > 1 { stepover / 2.0 } else { 0.0 }.max(ends.arc_radius);
    Ok(([xa - turn, first], [xb + turn, first + stepover * (rows - 1) as f64]))
}

/// The half circle from a row's end at `(x, y0)` to the next row's start at `(x, y1)`, bulging
/// out past the row ends: away from the area, to `+X` when `outward_plus` (the rows' high end),
/// else to `-X`. Its radius is half the stepover, so it reaches `|y1 - y0| / 2` past the end.
pub(crate) fn end_turn(x: f64, y0: f64, y1: f64, outward_plus: bool) -> Seg2 {
    let up = y1 > y0;
    let start = if up { -std::f64::consts::FRAC_PI_2 } else { std::f64::consts::FRAC_PI_2 };
    let sweep = std::f64::consts::PI * if outward_plus == up { 1.0 } else { -1.0 };
    Seg2::Arc { center: cad_values::Vec2::new(x, (y0 + y1) / 2.0), radius: (y1 - y0).abs() / 2.0, start, sweep }
}

/// Facing moves over `area`: rows along X spaced by the stepover, the first one taking a full
/// stepover of the area's low-Y edge and the last one's cutter reaching a little past its high-Y
/// edge (one row alone runs down its middle). The first depth is come down onto and the last gone up
/// off on an arc past the rows' ends. Where the cutter is off `area`, the stock, at the rows' end,
/// it feeds straight down to the next depth and runs back; elsewhere the arcs are at every depth, so
/// the tool never goes straight down onto stock.
///
/// # Errors
/// Passes, a stepover or `ends` that can't be used, and too many rows or depths.
pub fn face(area: Rect, cutter: Cutter, passes: &Passes, ends: FaceEnds, feeds: &Feeds) -> Result<Vec<Move>, ToolpathError> {
    face_in(area, Some(area), cutter, passes, &depth_levels(passes)?, ends, feeds)
}

/// The depths of a face whose last pass takes `finish` (mm; 0: none of its own): the ones above it
/// as [`depth_levels`] has them. A finish as deep as the whole cut is the one pass there is.
///
/// # Errors
/// As [`depth_levels`], and for a `finish` that is no depth.
pub(crate) fn levels(passes: &Passes, finish: f64) -> Result<Vec<f64>, ToolpathError> {
    if !(finish.is_finite() && finish >= 0.0) {
        return Err(ToolpathError::Parameter { name: "finish depth", value: finish });
    }
    let mut even = depth_levels(passes)?;
    let Some(&last) = even.last() else { return Ok(even) };
    if finish > solidcraft_math::EPS {
        let above = Passes { bottom: passes.bottom + finish, ..passes.clone() };
        even = if passes.top - last > finish + solidcraft_math::EPS { depth_levels(&above)? } else { Vec::new() };
        even.push(last);
    }
    Ok(even)
}

/// [`face`] at the depths `levels` over an area in `stock`, the outline of all the metal there is; `None`: not known, and
/// every depth has its arcs.
pub(crate) fn face_in(
    area: Rect,
    stock: Option<Rect>,
    cutter: Cutter,
    passes: &Passes,
    levels: &[f64],
    ends: FaceEnds,
    feeds: &Feeds,
) -> Result<Vec<Move>, ToolpathError> {
    check_passes(passes)?;
    let ([x0, y0], [x1, y1]) = area;
    if ![x0, y0, x1, y1].iter().all(|v| v.is_finite()) || x1 < x0 || y1 < y0 {
        return Err(ToolpathError::NoGeometry);
    }
    let rows = rows(area, cutter, passes.stepover, ends)?;
    let off = rows.off(stock, cutter);
    cut_rows(rows, passes.stepover, passes, levels, ends, off, feeds)
}

/// A rapid's rate (mm/min) where two ways to face are weighed: an ordinary machine's, as nothing
/// here knows which one it is.
const RAPID_RATE: f64 = 15_000.0;

/// Whether a face's rows along Y are better than those along X: they leave less undone, then they
/// don't come down on the stock, then they take less time. Not where the two are alike.
pub(crate) fn along_y_is_better(x: &(Vec<Move>, Vec<Finding>), y: &(Vec<Move>, Vec<Finding>)) -> bool {
    let faults = |found: &[Finding]| {
        let of = |is: fn(&FindingKind) -> bool| found.iter().filter(|f| is(&f.kind)).count();
        let on_stock = |k: &FindingKind| matches!(k, FindingKind::Note { text, .. } if crate::DOWN_ON_STOCK.contains(&text.as_str()));
        (of(|k| matches!(k, FindingKind::LeftUncut { .. } | FindingKind::FixtureBlocked { .. })), of(on_stock))
    };
    // An arc by its chord: both ways have as many of them, all small.
    let minutes = |moves: &[Move]| -> f64 {
        let way = |w: &[Move]| match w {
            [a, b] => {
                let d = [0, 1, 2].map(|k| b.to[k] - a.to[k]);
                let long = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
                long / if b.kind == MoveKind::Rapid || b.feed <= 0.0 { RAPID_RATE } else { b.feed }
            }
            _ => 0.0,
        };
        moves.windows(2).map(way).sum()
    };
    let order = |w: &(Vec<Move>, Vec<Finding>)| (w.0.is_empty(), faults(&w.1));
    match order(y).cmp(&order(x)) {
        std::cmp::Ordering::Less => true,
        // A hair quicker is no reason to turn it.
        std::cmp::Ordering::Equal => minutes(&y.0) < 0.999 * minutes(&x.0),
        std::cmp::Ordering::Greater => false,
    }
}

/// The Y of the first and of the last row's centre in [`face`] over `area`.
///
/// # Errors
/// As [`swept`].
pub(crate) fn first_and_last(area: Rect, cutter: Cutter, stepover: f64) -> Result<[f64; 2], ToolpathError> {
    let Rows { first, rows, .. } = rows(area, cutter, stepover, FaceEnds { extension: 0.0, arc_radius: 0.0 })?;
    Ok([first, first + stepover * (rows - 1) as f64])
}

/// The Y of every row's centre in [`face`] over `area`, lowest first.
///
/// # Errors
/// As [`swept`].
pub(crate) fn row_centres(area: Rect, cutter: Cutter, stepover: f64) -> Result<Vec<f64>, ToolpathError> {
    let Rows { first, rows, .. } = rows(area, cutter, stepover, FaceEnds { extension: 0.0, arc_radius: 0.0 })?;
    Ok((0..rows).map(|k| first + stepover * k as f64).collect())
}

/// [`face`] over `area` with its rows' centres from the Y `start` to the Y `end` only (either way
/// round), the first and the last right on them: what stands beside the area is in the way of the
/// others.
///
/// # Errors
/// As [`face`].
pub(crate) fn face_between(
    area: Rect,
    stock: Option<Rect>,
    [start, end]: [f64; 2],
    cutter: Cutter,
    passes: &Passes,
    levels: &[f64],
    ends: FaceEnds,
    feeds: &Feeds,
) -> Result<Vec<Move>, ToolpathError> {
    check_passes(passes)?;
    let s = passes.stepover;
    if !(start.is_finite() && end.is_finite() && s.is_finite() && s > 0.0) {
        return Err(ToolpathError::NoGeometry);
    }
    let gaps = ((end - start).abs() / s - 1e-9).ceil().max(0.0);
    if gaps + 1.0 > MAX_LEVELS as f64 {
        return Err(ToolpathError::TooManyPasses);
    }
    let past = checked(ends)?.extension;
    let rows = Rows { first: start, rows: gaps as usize + 1, xa: area.0[0] - past, xb: area.1[0] + past };
    let off = rows.off(stock, cutter);
    cut_rows(rows, (end - start) / gaps.max(1.0), passes, levels, ends, off, feeds)
}

/// The moves of [`face`] along `rows`, `s` apart (less than nothing: each lower in Y than the last).
/// `off`: whether the cutter is clear of the stock at the rows' low end and at their high one.
fn cut_rows(
    Rows { first, rows, xa, xb }: Rows,
    s: f64,
    passes: &Passes,
    levels: &[f64],
    ends: FaceEnds,
    off: [bool; 2],
    feeds: &Feeds,
) -> Result<Vec<Move>, ToolpathError> {
    // The rows of one level, zigzag: (from x, to x, y).
    let mut order: Vec<(f64, f64, f64)> =
        (0..rows).map(|k| (first + s * k as f64, k % 2 == 0)).map(|(y, ahead)| if ahead { (xa, xb, y) } else { (xb, xa, y) }).collect();
    let mut path = Path::new(*feeds);
    // Which way is out past the rows' ends at `x`.
    let out = |x: f64| if (x - xb).abs() < 1e-9 { 1.0 } else { -1.0 };
    let straight_down = |x: f64| off[usize::from(out(x) > 0.0)];
    for (i, &z) in levels.iter().enumerate() {
        path.section(&format!("depth {}", i + 1), i + 1 == levels.len());
        // The arc never starts above the retract height, which the tool comes down from.
        let radius = ends.arc_radius.min(passes.retract_height - z).max(0.0);
        let radius = if radius >= crate::MIN_ARC_CHORD { radius } else { 0.0 };
        if let Some(&(x, _, y)) = order.first() {
            let above = [x + out(x) * radius, y, z + radius];
            // Each level after the first steps down where the last one ended, past the area's
            // end, and runs back the other way (a look-alike of the trial part: the
            // shop's facing zigzags down at one Y instead of rapiding back each step).
            if i > 0 && straight_down(x) {
                path.line([x, y, z], feeds.cutting);
            } else if i > 0 {
                path.line(above, feeds.plunge);
            } else {
                path.retract_and_enter(cad_values::Vec2::new(above[0], y), above[2], passes.retract_height, passes.clearance_height);
            }
            if radius > 0.0 && !(i > 0 && straight_down(x)) {
                path.upright_arc([x, y, z], out(x), radius, true, feeds.cutting);
            }
        }
        let mut last: Option<(f64, f64)> = None;
        for &(from, to, y) in &order {
            match last {
                // From one row's end to the next row's start: a half circle out past the end, so
                // the tool rolls round instead of stopping at a square corner (George, 2026-12-22:
                // "machines don't like taking sharp corners"; Fusion's face turns the same way).
                Some((x, y0)) if (x - from).abs() < 1e-9 => path.seg(&end_turn(x, y0, y, (x - xb).abs() < 1e-9), z, z, feeds.cutting),
                _ => path.line([from, y, z], feeds.cutting),
            }
            path.line([to, y, z], feeds.cutting);
            last = Some((to, y));
        }
        if let Some((x, y)) = last
            && radius > 0.0
            && (i + 1 == levels.len() || !straight_down(x))
        {
            path.upright_arc([x, y, z], out(x), radius, false, feeds.cutting);
        }
        order = order.iter().rev().map(|&(from, to, y)| (to, from, y)).collect();
    }
    Ok(path.finish(passes.clearance_height))
}
