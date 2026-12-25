//! Floors with open sides. A picked floor beside a wall of the part, but running out to the
//! part's edge or over a lower floor, is cleared off those sides: read as closed walls, they
//! leave stock standing along the edge, and a floor narrower than the tool is not cut at all
//! (George's SurfCAM bar, 2026-12-22: a floor open on two sides was left whole).

use cad_geom::det::DetMath;
use cad_values::{Loop2, Region2, Seg2, Vec2};
use solidcraft_kernel_api::BoolOp;
use solidcraft_kernel_api::regions::{RegionPlace, Regions};
use solidcraft_math::prelude::*;

use crate::adaptive::split_at_points;
use crate::error::ToolpathError;
use crate::geom2::{TOL, seg_meets_seg, split_full_circles};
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

/// How far (mm) a strip starts inside the pick, so the two overlap rather than meet edge to edge.
const OVERLAP: f64 = 0.01;

/// What the open sides of picked floors run out over, and how far.
#[derive(Clone, Copy)]
pub(crate) struct RunOff<'a> {
    /// The part above the floor (never smaller than it is): what must not be cut.
    pub standing: &'a [Region2],
    /// The whole part, seen from above.
    pub whole: &'a [Region2],
    /// The stock with room round it for the tool; `None` where it isn't known.
    pub within: Option<&'a [Region2]>,
    /// How far to run out over a lower floor: enough for the tool to leave the pick.
    pub over_part: f64,
    /// How far to run out where the part ends: past the stock's edge.
    pub past_part: f64,
    /// The tool's radius: a lower ledge narrower than this counts as the part's end.
    pub radius: f64,
}

/// The areas to clear for `picked`, and whether any was run off its open sides. Each open side
/// is carried straight out ([`strips_of`]), so only what is beside the pick is added, never what
/// lies round the end of a wall; it is kept within the stock, and the part standing above the
/// floor is taken away. Its holes are cleared over the same way. An open pick the part stands on is left as picked: its floor is not at
/// the operation's depth. One cut into on purpose stands on nothing: the part under it goes.
pub(crate) fn run_off<K: Regions>(
    kernel: &K,
    picked: &[Region2],
    sides: &[FloorSides],
    off: &RunOff<'_>,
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
            let part = if side == FloorSides::CutInto && !off.standing.is_empty() {
                let left = boolean(off.standing, one, BoolOp::Cut)?;
                // Not worth the toolpath: a part the kernel can't trim this way stays as read.
                less = without_strips(kernel, pick, &left).unwrap_or(left);
                &less
            } else {
                off.standing
            };
            let inside = offset_regions(kernel, one, -CLEARLY)?;
            let stands_on = !inside.is_empty() && !part.is_empty() && !boolean(&inside, part, BoolOp::Intersect)?.is_empty();
            if !inside.is_empty() && !stands_on {
                let (near, far) = strips_of(kernel, &pick.outer, &RunOff { standing: part, ..*off })?;
                let union = |strips: Vec<Region2>| -> Result<Vec<Region2>, ToolpathError> {
                    let mut all: Vec<Region2> = Vec::new();
                    for s in strips {
                        all = if all.is_empty() { vec![s] } else { boolean(&all, &[s], BoolOp::Union)? };
                    }
                    Ok(all)
                };
                let (mut strips, mut far) = (union(near)?, union(far)?);
                for h in &pick.holes {
                    let over = over_hole(kernel, h, off.over_part)?;
                    strips = if strips.is_empty() { over } else { boolean(&strips, &over, BoolOp::Union)? };
                }
                if !far.is_empty() && !off.whole.is_empty() {
                    far = boolean(&far, off.whole, BoolOp::Cut)?;
                }
                if !far.is_empty() {
                    strips = if strips.is_empty() { far } else { boolean(&strips, &far, BoolOp::Union)? };
                }
                if let Some(within) = off.within
                    && !strips.is_empty()
                {
                    strips = boolean(&strips, within, BoolOp::Intersect)?;
                }
                if !part.is_empty() && !strips.is_empty() {
                    strips = boolean(&strips, part, BoolOp::Cut)?;
                }
                let grown = if strips.is_empty() { Vec::new() } else { boolean(one, &strips, BoolOp::Union)? };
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

/// The room out over the hole `h` of a pick, `reach` in from its edge all round: stock standing
/// over a hole or a lower floor there is cleared like that past an open side. What stands in it (a
/// boss) is taken away after.
fn over_hole<K: Regions>(kernel: &K, h: &Loop2, reach: f64) -> Result<Vec<Region2>, ToolpathError> {
    let hole = [counter_clockwise(h.clone())];
    let mut over = offset_regions(kernel, &hole, OVERLAP)?;
    let middle = offset_regions(kernel, &hole, -reach)?;
    if !middle.is_empty() {
        over = kernel.region_boolean(&over, &middle, BoolOp::Cut, BOOLEAN_TOLERANCE).map_err(ToolpathError::kernel)?;
    }
    Ok(over)
}

/// What is just past a stretch of a pick's edge.
#[derive(Clone, Copy, PartialEq)]
enum Past {
    /// The part, standing above the floor: closed.
    Wall,
    /// A lower floor of the part.
    LowerFloor,
    /// No part.
    Nothing,
}

/// The strips straight out from the open stretches of the outline `outer`, square to it, and the
/// corners between two that meet at an outside corner: those over a lower floor or as wide as one
/// (`over_part`), and those out to the stock's edge where the part ends (`past_part`).
fn strips_of<K: Regions>(kernel: &K, outer: &Loop2, off: &RunOff<'_>) -> Result<(Vec<Region2>, Vec<Region2>), ToolpathError> {
    // Counter-clockwise, so outward is on the right.
    let outer = if outer.signed_area() < 0.0 { outer.reversed() } else { outer.clone() };
    let lies_in = |regions: &[Region2], q: Vec2| -> Result<bool, ToolpathError> {
        for r in regions {
            if crate::place::place_of(kernel, r, q)? != RegionPlace::Outside {
                return Ok(true);
            }
        }
        Ok(false)
    };
    let mut stretches: Vec<(Seg2, Past)> = Vec::new();
    for s in split_full_circles(outer.segs.clone()) {
        let mut points: Vec<Vec2> = Vec::new();
        for (regions, by) in [(off.standing, CLEARLY), (off.whole, off.radius)] {
            let Some(moved) = moved_out(&s, by) else { continue };
            for k in regions.iter().flat_map(|r| r.loops()).flat_map(|lp| &lp.segs) {
                points.extend(seg_meets_seg(&moved, k).into_iter().map(|q| s.point_at(s.closest_param(q))));
            }
        }
        for piece in split_at_points(&s, &points) {
            let beside = |by: f64| moved_out(&piece, by).map(|m| m.mid());
            let past = match (beside(CLEARLY), beside(off.radius)) {
                (Some(q), _) if lies_in(off.standing, q)? => Past::Wall,
                (_, Some(q)) if !lies_in(off.whole, q)? => Past::Nothing,
                _ => Past::LowerFloor,
            };
            stretches.push((piece, past));
        }
    }
    let (mut near, mut far) = (Vec::new(), Vec::new());
    for (i, (s, past)) in stretches.iter().enumerate() {
        if *past == Past::Wall {
            continue;
        }
        near.extend(strip(s, off.over_part));
        if *past == Past::Nothing {
            far.extend(strip(s, off.past_part));
        }
        let Some((next, after)) = stretches.get((i + 1) % stretches.len()).filter(|(_, p)| *p != Past::Wall) else { continue };
        near.extend(corner(s, next, off.over_part));
        if (*past, *after) == (Past::Nothing, Past::Nothing) {
            far.extend(corner(s, next, off.past_part));
        }
    }
    Ok((near, far))
}

/// `s` moved `by` to its right; an arc turning right keeps at least half its radius. `None` for a
/// shape with no direction.
fn moved_out(s: &Seg2, by: f64) -> Option<Seg2> {
    match *s {
        Seg2::Line { a, b } => {
            let n = (b - a).normalized()?.perp() * -by;
            Some(Seg2::Line { a: a + n, b: b + n })
        }
        Seg2::Arc { center, radius, start, sweep } => {
            let radius = if sweep > 0.0 { radius + by } else { (radius - by).max(0.5 * radius) };
            Some(Seg2::Arc { center, radius, start, sweep })
        }
        _ => None,
    }
}

/// The area from `s` out to `reach` on its right, starting a hair on its left. An arc turning
/// right closes in on its own center and stops short of it.
fn strip(s: &Seg2, reach: f64) -> Option<Region2> {
    let (near, far) = match *s {
        Seg2::Line { .. } => (moved_out(s, -OVERLAP)?, moved_out(s, reach)?),
        Seg2::Arc { center, radius, start, sweep } => {
            let at = |radius: f64| Seg2::Arc { center, radius, start, sweep };
            match sweep > 0.0 {
                true => (at((radius - OVERLAP).max(0.5 * radius)), at(radius + reach)),
                false => (at(radius + OVERLAP), at((radius - reach).max(OVERLAP.min(0.5 * radius)))),
            }
        }
        _ => return None,
    };
    if s.length() <= TOL {
        return None;
    }
    let back = far.reversed();
    let segs = vec![near, Seg2::Line { a: near.end(), b: back.start() }, back, Seg2::Line { a: back.end(), b: near.start() }];
    Some(counter_clockwise(Loop2 { segs }))
}

/// The corner between the strips of `s` and of `next` after it, `reach` out, where the outline
/// turns left there: squared off up to a right angle, cut across past one.
fn corner(s: &Seg2, next: &Seg2, reach: f64) -> Option<Region2> {
    let p = next.start();
    let (d, e) = (s.end_tangent().normalized()?, next.start_tangent().normalized()?);
    let turn = d.cross(e).det_atan2(d.dot(e));
    if turn <= 1e-3 {
        return None;
    }
    let (n, m) = (d.perp() * -reach, e.perp() * -reach);
    // Starts a hair inside both strips.
    let back = (n + m).normalized().map_or(Vec2::new(0.0, 0.0), |u| u * -OVERLAP);
    let mut pts = vec![p + back, p + n - d * OVERLAP];
    let square = (0.5 * turn).det_tan();
    if square < 1.0 + 1e-6 {
        pts.push(p + n + d * (reach * square));
    } else {
        pts.extend([p + n + d * reach, p + m - e * reach]);
    }
    pts.push(p + m + e * OVERLAP);
    Some(counter_clockwise(Loop2::polygon(&pts)))
}

fn counter_clockwise(outer: Loop2) -> Region2 {
    Region2 { outer: if outer.signed_area() < 0.0 { outer.reversed() } else { outer }, holes: Vec::new() }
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
