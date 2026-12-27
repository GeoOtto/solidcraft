//! The material an operation finds left by the operations before it (rest machining).
//!
//! A strategy that cuts only where material is left reads it through [`Remaining`]; the engine
//! adapts the simulation's in-process stock to it, so this crate does not depend on the
//! simulation. Agreed with the 2.5D, 3D and simulation threads (2026-12-06).
//!
//! The rule (Verify Vera, 2026-12-05): what [`Remaining`] gives is a SUPERSET of the true
//! material, read from the simulation's conservative stock model (`StockModel::Conservative`:
//! each tool shrunk before it removes anything) and never from its centre model. A strategy may
//! use it only to narrow the area it clears ([`to_clear`]) and to measure engagement (and so slow
//! the feed). Nothing may turn a feed move into a rapid, or stay down instead of lifting, because
//! of it: a superset says where material may be, never where it surely is not along a link.

use solidcraft_kernel_api::BoolOp;
use solidcraft_kernel_api::regions::Regions;

use crate::{Loop2, Region2, Seg2, Stop, ToolpathError};

/// The material left before an operation, in the operation's frame (the setup's WCS, or the work
/// plane for 3+2).
pub trait Remaining: Sync {
    /// The material in the band of heights `low..=high`, seen along the frame's Z: regions in
    /// the frame's XY plane holding every point of the true material at any height in the band,
    /// widened by `tol` (a superset; it may hold air too). Outside it, the whole band is air.
    /// An empty list: no material in the band. A strategy that cuts at one level reads the band
    /// from that level up to the level above it (or to [`Remaining::top`] for the first), so
    /// material left between two levels is cleared, and measured, at the lower one (Verify Vera,
    /// 2026-12-06).
    fn section(&self, low: f64, high: f64, tol: f64) -> Result<Vec<Region2>, String>;
    /// A height at or above the highest point of the material, if any is left.
    fn top(&self) -> Option<f64>;
    /// How far above a floor an earlier tool cut flat a section may still show material where
    /// none is left (mm, not negative): the reader's own excess over the true material on a cut
    /// floor. Rest roughing at a level reads its band from this far above the level, so a floor
    /// the operation before cut at the same height is not cleared again in the air; what it may
    /// leave is a layer no thicker than this, for the finishing that follows. 0, the default,
    /// reads the band from the level itself.
    fn floor_skin(&self) -> f64 {
        0.0
    }
    /// How far out from a wall an earlier tool cut a section may still show material where none
    /// is left (mm, not negative): the reader's own excess beside a cut wall, as
    /// [`Remaining::floor_skin`] is above a cut floor. Rest roughing counts the cutter as
    /// reaching material only where it overlaps a section by more than this, so a wall the
    /// operation before finished is not gone round again in the air; what it may leave on a wall
    /// is a layer no thicker than this. 0, the default: any touch counts.
    /// The reader's own skin only: what its sections add on top is [`Remaining::section_spread`].
    fn wall_skin(&self) -> f64 {
        0.0
    }
    /// How much farther out than [`Remaining::wall_skin`] a section asked at `tol` may show
    /// material (mm, not negative): a reader whose section takes each sample square of `tol`
    /// whole where it touches material says how far that reaches. 0, the default: nothing more.
    fn section_spread(&self, tol: f64) -> f64 {
        let _ = tol;
        0.0
    }
    /// The same material read closer, where this reading shows a cut wall thicker than rest
    /// roughing may leave ([`crate::rough3d::wall_skin_allowed`]). It only says what there is to
    /// cut: rapids, links, the holder and the engagement go by this one. `None`, the default:
    /// this one says that too.
    fn closer(&self) -> Option<&dyn Remaining> {
        None
    }
}

/// No material left: every section is empty.
#[derive(Clone, Copy, Debug, Default)]
pub struct Nothing;

impl Remaining for Nothing {
    fn section(&self, _low: f64, _high: f64, _tol: f64) -> Result<Vec<Region2>, String> {
        Ok(Vec::new())
    }
    fn top(&self) -> Option<f64> {
        None
    }
}

/// The part of `area` (tool-centre regions) where a cutter of radius `radius` standing there
/// could touch `section`, the material left in a band of heights ([`Remaining::section`]):
/// `area` ∩ (`section` ⊕ `radius`). Everything outside it is air for that band by
/// [`Remaining`]'s promise, so the strategy need not clear it there.
///
/// # Errors
/// A radius not finite or below zero, or the kernel refused a region operation.
pub fn to_clear<K: Regions>(kernel: &K, area: &[Region2], section: &[Region2], radius: f64) -> Result<Vec<Region2>, ToolpathError> {
    if !(radius.is_finite() && radius >= 0.0) {
        return Err(ToolpathError::Parameter { name: "radius", value: radius });
    }
    if section.is_empty() || area.is_empty() {
        return Ok(Vec::new());
    }
    let reach = grown(kernel, section, radius)?;
    if reach.is_empty() {
        return Ok(Vec::new());
    }
    meet(kernel, area, &reach)
}

/// How far apart the boundaries of two sets of regions must stay for [`meet_apart`] to answer:
/// well over the fineness loops are read at to tell inside from outside (a thousandth).
const MEET_CLEAR: f64 = 0.01;

/// What `a` and `b` share (`a` ∩ `b`), without the kernel where it can be read off: where no
/// boundary of one comes near a boundary of the other ([`meet_apart`]), each region of one is
/// wholly inside or wholly outside each of the other. A rest level asks this three or four
/// times, mostly of a level's outline that the material left lies clear of, or wholly inside;
/// the kernel's answer took a few hundredths of a second each time whatever the shapes.
/// Anywhere the boundaries cross or run close, the kernel's boolean, as before.
///
/// # Errors
/// The kernel refused the region operation.
pub fn meet<K: Regions>(kernel: &K, a: &[Region2], b: &[Region2]) -> Result<Vec<Region2>, ToolpathError> {
    if let Some(shared) = meet_apart(a, b) {
        return Ok(shared);
    }
    combine(kernel, a, b, BoolOp::Intersect)
}

/// `a` and `b` combined (shared, joined, or `a` less `b`): without the kernel where
/// [`crate::dilate::combine`] is sure of its answer, by the kernel's boolean wherever it is not.
///
/// # Errors
/// The kernel refused the region operation.
pub fn combine<K: Regions>(kernel: &K, a: &[Region2], b: &[Region2], op: BoolOp) -> Result<Vec<Region2>, ToolpathError> {
    if let Some(quick) = crate::dilate::combine(a, b, op) {
        return Ok(quick);
    }
    kernel.region_boolean(a, b, op, crate::offset::BOOLEAN_TOLERANCE).map_err(ToolpathError::kernel)
}

/// Whether two of the closed `loops` of straight lines come within `by` of each other at a corner of one
/// of them: two picked loops along the same edge do, all along it.
#[must_use]
pub fn loops_share_an_edge(loops: &[Vec<[f64; 2]>], by: f64) -> bool {
    use solidcraft_math::prelude::*;
    let near = |a: &[[f64; 2]], b: &Loop2| a.iter().any(|p| b.segs.iter().any(|s| s.distance_to(solidcraft_math::Vec2::new(p[0], p[1])) <= by));
    let made: Vec<Loop2> = loops.iter().map(|l| straight(l)).collect();
    (0..loops.len()).any(|i| (0..loops.len()).any(|j| i != j && near(&loops[i], &made[j])))
}

/// A closed loop of straight lines through `points`, counter-clockwise, with no line of no length.
fn straight(points: &[[f64; 2]]) -> Loop2 {
    let mut p: Vec<solidcraft_math::Vec2> = points.iter().map(|p| solidcraft_math::Vec2::new(p[0], p[1])).collect();
    p.dedup();
    while p.len() > 1 && p.first() == p.last() {
        p.pop();
    }
    let area: f64 = (0..p.len()).map(|k| (p[k], p[(k + 1) % p.len()])).map(|(a, b)| a.x * b.y - b.x * a.y).sum();
    if area < 0.0 {
        p.reverse();
    }
    Loop2 { segs: (0..p.len()).map(|k| Seg2::Line { a: p[k], b: p[(k + 1) % p.len()] }).collect() }
}

/// The space in closed `loops` of straight lines that don't touch or cross, whichever way round each
/// runs: a loop inside another is kept out of, and one inside that is an area again.
#[must_use]
pub fn nested_loops(loops: &[Vec<[f64; 2]>]) -> Vec<Region2> {
    use solidcraft_math::prelude::*;
    let made: Vec<Loop2> = loops.iter().map(|l| straight(l)).filter(|l| l.segs.len() > 2).collect();
    let inside = |i: usize| -> Vec<usize> {
        let Some(at) = made[i].segs.first().map(|s| s.start()) else { return Vec::new() };
        (0..made.len()).filter(|&j| j != i && made[j].contains(at)).collect()
    };
    let around: Vec<Vec<usize>> = (0..made.len()).map(inside).collect();
    let mut out: Vec<Region2> = Vec::new();
    for i in (0..made.len()).filter(|&i| around[i].len().is_multiple_of(2)) {
        let holes = (0..made.len()).filter(|&j| around[j].len() == around[i].len() + 1 && around[j].contains(&i));
        out.push(Region2 { outer: made[i].clone(), holes: holes.map(|j| made[j].reversed()).collect() });
    }
    out
}

/// The space between closed `loops` of straight lines that may share edges: what lies in an odd number of
/// them, whichever way round each runs. A loop inside another along one of its edges leaves the space
/// between the two; two side by side are one.
///
/// # Errors
/// The kernel refused the region operation.
pub fn between_loops<K: Regions>(kernel: &K, loops: &[Vec<[f64; 2]>]) -> Result<Vec<Region2>, ToolpathError> {
    let mut space: Vec<Region2> = Vec::new();
    for l in loops {
        let one = [Region2 { outer: straight(l), holes: Vec::new() }];
        if space.is_empty() {
            space = one.to_vec();
            continue;
        }
        let (kept, added) = (combine(kernel, &space, &one, BoolOp::Cut)?, combine(kernel, &one, &space, BoolOp::Cut)?);
        space = match (kept.is_empty(), added.is_empty()) {
            (_, true) => kept,
            (true, _) => added,
            _ => combine(kernel, &kept, &added, BoolOp::Union)?,
        };
    }
    Ok(space)
}

/// `a` ∩ `b` where every boundary of `a` stays more than [`MEET_CLEAR`] from every boundary of
/// `b`; `None` where one comes nearer, where a region is not lines and arcs, and where the
/// answer is not one of the regions as it stands or with the other's holes in it (a hole of
/// one around a hole of the other).
///
/// With the boundaries apart, two regions' outlines are side by side or one is inside the
/// other, and the same holds for every hole, so a point of each boundary tells which. For an
/// outline inside the other region's outline: inside one of its holes, nothing is shared;
/// otherwise the inner region is shared, less the outer one's holes that lie in its material.
pub fn meet_apart(a: &[Region2], b: &[Region2]) -> Option<Vec<Region2>> {
    use solidcraft_math::prelude::*;
    if a.is_empty() || b.is_empty() {
        return Some(Vec::new());
    }
    if crate::geom2::check_regions(a).is_err() || crate::geom2::check_regions(b).is_err() {
        return None;
    }
    let plain = |r: &Region2| r.loops().all(|l| !l.segs.is_empty() && l.segs.iter().all(|s| matches!(s, Seg2::Line { .. } | Seg2::Arc { .. })));
    if !a.iter().chain(b).all(plain) {
        return None;
    }
    // Boundaries apart: every piece of one against every piece of the other whose boxes come
    // near each other.
    let boxes = |rs: &[Region2]| -> Vec<(Seg2, solidcraft_math::Aabb2)> {
        rs.iter().flat_map(|r| r.loops()).flat_map(|l| l.segs.iter()).map(|s| (*s, s.bounds())).collect()
    };
    let (sa, sb) = (boxes(a), boxes(b));
    for (s, sbox) in &sa {
        for (t, tbox) in &sb {
            let far = tbox.min.x > sbox.max.x + MEET_CLEAR
                || sbox.min.x > tbox.max.x + MEET_CLEAR
                || tbox.min.y > sbox.max.y + MEET_CLEAR
                || sbox.min.y > tbox.max.y + MEET_CLEAR;
            if !far && !(crate::grow::seg_gap(s, t) > MEET_CLEAR) {
                return None;
            }
        }
    }
    let at = |l: &Loop2| l.segs.first().map(|s| s.start());
    // The inner region `x` inside the outline of `y`: what they share, `None` when unsure.
    let inner = |x: &Region2, y: &Region2| -> Option<Option<Region2>> {
        let px = at(&x.outer)?;
        let mut holes = x.holes.clone();
        for h in &y.holes {
            if h.contains(px) {
                return Some(None);
            }
            let ph = at(h)?;
            if !x.outer.contains(ph) || x.holes.iter().any(|g| g.contains(ph)) {
                continue;
            }
            // In the inner region's material: a hole of the answer, unless it holds a hole of
            // the inner region (then the two would have to be joined).
            for g in &x.holes {
                if h.contains(at(g)?) {
                    return None;
                }
            }
            holes.push(h.clone());
        }
        Some(Some(Region2 { outer: x.outer.clone(), holes }))
    };
    let mut shared = Vec::new();
    for x in a {
        for y in b {
            let (px, py) = (at(&x.outer)?, at(&y.outer)?);
            match (y.outer.contains(px), x.outer.contains(py)) {
                (false, false) => {}
                (true, false) => shared.extend(inner(x, y)?),
                (false, true) => shared.extend(inner(y, x)?),
                (true, true) => return None,
            }
        }
    }
    Some(shared)
}

/// `regions` grown by `distance` (> 0): the points within `distance` of them, the region
/// [`crate::offset::offset_regions`] gives, made much faster for a section with many sides. That
/// one unites a band for every side through the kernel, a boolean per side; a section of the
/// material left has hundreds of sides, and growing it took most of a rest operation's time. Here
/// the sides are moved outward and cut where they cross, without booleans ([`crate::grow`] where
/// nothing meets as it grows, [`crate::dilate`] where pieces meet and holes close); the bands
/// are still the way wherever neither is sure of its answer. A round corner turning under a
/// thousandth of a radian is its chord there: inside the bands' answer by under a millionth of
/// the distance.
///
/// # Errors
/// A distance not finite, or the kernel refused a region operation.
pub fn grown<K: Regions>(kernel: &K, regions: &[Region2], distance: f64) -> Result<Vec<Region2>, ToolpathError> {
    if distance.is_finite() && distance > 0.0 && crate::geom2::check_regions(regions).is_ok() {
        if let Some(g) = crate::grow::grow_exactly(regions, distance) {
            return Ok(g);
        }
        if let Some(g) = crate::dilate::grow_any(regions, distance, Stop::NEVER) {
            return Ok(g);
        }
    }
    crate::offset::offset_regions(kernel, regions, distance)
}

/// [`grown`] only where it needs no booleans; `None` where it would.
pub fn grown_quick(regions: &[Region2], distance: f64) -> Option<Vec<Region2>> {
    if !(distance.is_finite() && distance > 0.0) || crate::geom2::check_regions(regions).is_err() {
        return None;
    }
    crate::grow::grow_exactly(regions, distance).or_else(|| crate::dilate::grow_any(regions, distance, Stop::NEVER))
}

/// [`Remaining::section`] for the band `low..=high`, its refusal as a [`ToolpathError`] that
/// names it (never "nothing left"), and heights or a tolerance that are not usable refused by
/// name.
///
/// # Errors
/// As above.
pub fn section_of(remaining: &dyn Remaining, low: f64, high: f64, tol: f64) -> Result<Vec<Region2>, ToolpathError> {
    for (name, v) in [("band bottom", low), ("band top", high)] {
        if !v.is_finite() {
            return Err(ToolpathError::Parameter { name, value: v });
        }
    }
    if low > high {
        return Err(ToolpathError::Parameter { name: "band bottom (above its top)", value: low });
    }
    if !(tol.is_finite() && tol > 0.0) {
        return Err(ToolpathError::Parameter { name: "tolerance", value: tol });
    }
    remaining.section(low, high, tol).map_err(ToolpathError::Remaining)
}
