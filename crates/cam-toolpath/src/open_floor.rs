//! Floors with open sides. A picked floor beside a wall of the part, but running out to the
//! part's edge or over a lower floor, is cleared off those sides: read as closed walls, they
//! leave stock standing along the edge, and a floor narrower than the tool is not cut at all
//! (George's SurfCAM bar, 2026-12-22: a floor open on two sides was left whole).

use cad_geom::det::DetMath;
use cad_values::{Loop2, Region2, Seg2, Vec2};
use solidcraft_kernel_api::BoolOp;
use solidcraft_kernel_api::regions::Regions;
use solidcraft_math::Seg2Geom;

use crate::error::ToolpathError;
use crate::geom2::split_full_circles;
use crate::offset::{BOOLEAN_TOLERANCE, offset_regions};

/// What a picked floor stands beside, for each of `Geometry::regions`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FloorSides {
    /// No wall of the part beside it (a top), or not read: the pick as it is.
    #[default]
    Outline,
    /// Walls all round.
    Closed,
    /// Walls beside it, and sides where the floor runs out: cleared off those.
    Open,
    /// As [`Self::Open`], with the bottom set below the floor on purpose: the part under the pick
    /// is cut away, so it is not in the tool's way.
    CutInto,
}

impl FloorSides {
    /// Whether the floor is cleared off sides it runs out on.
    pub fn run_off(self) -> bool {
        matches!(self, Self::Open | Self::CutInto)
    }
}

/// How far (mm) an area must pass a pick to count as run off it, and how far inside the pick the
/// part must stand to be in its way: past a wall's own reading error.
const CLEARLY: f64 = 0.05;

/// The areas to clear for `picked`, and whether any was run off its open sides. Each open one is
/// grown by `reach`, kept `within` (the stock with room round it), and the part standing above
/// the floor (`part`, never smaller than it is) is taken away; the piece the pick lies on is what
/// is cleared, up to the part's walls and no farther. An open pick the part stands on is left as
/// picked: its floor is not at the operation's depth. One cut into on purpose stands on nothing: the
/// part under it goes.
pub(crate) fn run_off<K: Regions>(
    kernel: &K,
    picked: &[Region2],
    sides: &[FloorSides],
    part: &[Region2],
    reach: f64,
    within: Option<&[Region2]>,
) -> Result<(Vec<Region2>, bool), ToolpathError> {
    let boolean = |a: &[Region2], b: &[Region2], op: BoolOp| kernel.region_boolean(a, b, op, BOOLEAN_TOLERANCE).map_err(ToolpathError::kernel);
    let mut out: Vec<Region2> = Vec::new();
    let mut ran_off = false;
    for (i, pick) in picked.iter().enumerate() {
        let one = std::slice::from_ref(pick);
        let mut area = vec![pick.clone()];
        let side = sides.get(i).copied().unwrap_or_default();
        if side.run_off() {
            let less;
            let part = if side == FloorSides::CutInto && !part.is_empty() {
                let left = boolean(part, one, BoolOp::Cut)?;
                // Not worth the toolpath: a part the kernel can't trim this way stays as read.
                less = without_strips(kernel, pick, &left).unwrap_or(left);
                &less
            } else {
                part
            };
            let inside = offset_regions(kernel, one, -CLEARLY)?;
            let stands_on = !inside.is_empty() && !part.is_empty() && !boolean(&inside, part, BoolOp::Intersect)?.is_empty();
            if !inside.is_empty() && !stands_on {
                let mut grown = offset_regions(kernel, one, reach)?;
                if let Some(within) = within {
                    grown = boolean(&grown, within, BoolOp::Intersect)?;
                }
                if !part.is_empty() {
                    grown = boolean(&grown, part, BoolOp::Cut)?;
                }
                let mut kept = Vec::new();
                for piece in grown {
                    if !boolean(std::slice::from_ref(&piece), &inside, BoolOp::Intersect)?.is_empty() {
                        kept.push(piece);
                    }
                }
                let past = offset_regions(kernel, &[Region2 { outer: pick.outer.clone(), holes: Vec::new() }], CLEARLY)?;
                if !kept.is_empty() && !boolean(&kept, &past, BoolOp::Cut)?.is_empty() {
                    area = kept;
                    ran_off = true;
                }
            }
        }
        // Areas run off beside each other overlap; picks left as they are stay as they were.
        out = if ran_off && !out.is_empty() { boolean(&out, &area, BoolOp::Union)? } else { out.into_iter().chain(area).collect() };
    }
    Ok((out, ran_off))
}

/// `part` (what is left of it beside `pick`) less the strips thinner than [`CLEARLY`] along the
/// pick's own edge. The part is read never smaller than it is, so past a round or slanted open
/// edge a hair of it can stand beyond the pick, and that is no wall. Only what lies within
/// `CLEARLY` of the pick goes.
fn without_strips<K: Regions>(kernel: &K, pick: &Region2, part: &[Region2]) -> Result<Vec<Region2>, ToolpathError> {
    let boolean = |a: &[Region2], b: &[Region2], op: BoolOp| kernel.region_boolean(a, b, op, BOOLEAN_TOLERANCE).map_err(ToolpathError::kernel);
    // Only the band of the part along the pick is looked at, so a big part costs nothing.
    let band = boolean(part, &offset_regions(kernel, std::slice::from_ref(pick), 4.0 * CLEARLY)?, BoolOp::Intersect)?;
    if band.is_empty() {
        return Ok(part.to_vec());
    }
    // What a disc `CLEARLY` across fits into stands; it is given back a little past its size, so a
    // wall keeps its square corners.
    let walls = offset_regions(kernel, &offset_regions(kernel, &band, -0.5 * CLEARLY)?, 0.75 * CLEARLY)?;
    let thin = if walls.is_empty() { band } else { boolean(&band, &walls, BoolOp::Cut)? };
    if thin.is_empty() {
        return Ok(part.to_vec());
    }
    // Side by side with one edge of the pick at a time: past a wall's end that is not over the wall
    // itself, and the tip of its sharp corner, which the disc doesn't fit into either, is short.
    let mut part = part.to_vec();
    // A circle all the way round is one edge: it goes as its two halves.
    for along in split_full_circles(pick.outer.segs.clone()).iter().filter_map(just_outside) {
        for strip in boolean(&thin, std::slice::from_ref(&along), BoolOp::Intersect)? {
            let points = || strip.outer.segs.iter().map(|s| s.start());
            if points().any(|a| points().any(|b| (a.x - b.x).det_hypot(a.y - b.y) > 4.0 * CLEARLY)) {
                part = boolean(&part, &[strip], BoolOp::Cut)?;
            }
        }
    }
    Ok(part)
}

/// The area up to [`CLEARLY`] outside `side`, a line or an arc of an outline that goes
/// counter-clockwise, square off its two ends.
fn just_outside(side: &Seg2) -> Option<Region2> {
    let segs = match *side {
        Seg2::Line { a, b } => {
            let (x, y) = (b.x - a.x, b.y - a.y);
            let k = CLEARLY / x.det_hypot(y);
            if !k.is_finite() {
                return None;
            }
            let off = |p: Vec2| Vec2::new(p.x + y * k, p.y - x * k);
            Loop2::polygon(&[a, off(a), off(b), b]).segs
        }
        Seg2::Arc { center, radius, start, sweep } => {
            // Out is away from the center where the outline bulges, toward it where it is hollow.
            let far = Seg2::Arc { center, radius: if sweep > 0.0 { radius + CLEARLY } else { radius - CLEARLY }, start, sweep };
            if radius <= 2.0 * CLEARLY || sweep.abs() >= std::f64::consts::TAU - 1e-6 {
                return None;
            }
            let back = Seg2::Arc { center, radius, start: start + sweep, sweep: -sweep };
            vec![Seg2::Line { a: side.start(), b: far.start() }, far, Seg2::Line { a: far.end(), b: side.end() }, back]
        }
        _ => return None,
    };
    Some(Region2 { outer: Loop2 { segs }, holes: Vec::new() })
}

/// How far the stock `outline` stands past the part's own box, on the side where it stands
/// farthest: what a floor at the part's edge is grown by to reach the stock's.
pub(crate) fn stock_past(outline: crate::face::Rect, part: &[Region2]) -> f64 {
    let points = || part.iter().flat_map(|r| r.outer.segs.iter()).map(|s| s.start());
    let edge = |of: fn(Vec2) -> f64, pick: fn(f64, f64) -> f64| points().map(of).reduce(pick);
    let ([x0, y0], [x1, y1]) = outline;
    let (Some(a), Some(b), Some(c), Some(d)) = (edge(|p| p.x, f64::min), edge(|p| p.y, f64::min), edge(|p| p.x, f64::max), edge(|p| p.y, f64::max))
    else {
        return 0.0;
    };
    [a - x0, b - y0, x1 - c, y1 - d].into_iter().fold(0.0, f64::max)
}
