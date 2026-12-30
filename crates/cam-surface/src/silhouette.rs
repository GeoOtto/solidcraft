//! The part's outline seen along the tool axis, grown by a distance: the default boundary of a 3D
//! strategy (George, 2026-12-08: "the default should not be for it to cut the entire stock
//! profile. It should just be the profile of the part").
//!
//! Read with [`crate::waterline::level`]: a plain cylinder of the grown radius, its bottom below
//! every face, fits wherever no face lies within that radius across the axis, so the places it
//! does not fit are the outline grown by the radius. The level's cells are a square grid, so the
//! cylinder is widened by a cell to keep the whole grown outline inside, and the stair-stepped
//! loops are thinned to straight runs within a cell. The outline only says where the tool's
//! centre may go; every point of the toolpath is still proved clear of the part by the drops and
//! checks, so a cell too much or too little here is never a gouge.

use crate::stack::{Part, Piece, Stack};
use crate::{Stop, SurfaceError, search::Surface};
use cad_geom::det::DetMath;

/// Most cells along the longer side of the part's box.
const CELLS: f64 = 400.0;
/// The finest cell, mm.
const MIN_CELL: f64 = 0.1;

/// The outer loops (counter-clockwise, straight runs, the first point not repeated) of the part's
/// outline seen from above, grown by `grow` (mm, at least 0). Through-holes are left in (the tool
/// centre may cross them: nothing under the tool is ever cut). Empty when the part has no faces.
pub fn outline(part: &dyn Surface, grow: f64, stop: Stop) -> Result<Vec<Vec<[f64; 2]>>, SurfaceError> {
    let mut loops = loops_round(part, grow, 1.0, stop)?;
    loops.retain(|lp| area(lp) > 0.0);
    Ok(loops)
}

/// The outline of faces picked on their own, grown by `grow` or a little more, never less: short of
/// it at a wall, the tool's center could not go where it touches the wall, and one end face of a bar
/// would not be cut. With `holes`, those in it are kept, clockwise: what a ring of picked faces goes
/// round is another surface, not to be cut. Without, a loop inside another is left out: the outer one
/// takes in what it holds.
pub fn outline_of_picked(part: &dyn Surface, grow: f64, holes: bool, stop: Stop) -> Result<Vec<Vec<[f64; 2]>>, SurfaceError> {
    // One cell more for the thinning, whose straight runs may cut a cell inside the loop.
    let mut loops = loops_round(part, grow, 2.0, stop)?;
    if !holes {
        loops.retain(|lp| area(lp) > 0.0);
        let holds = |j: usize, q: [f64; 2]| loops.get(j).is_some_and(|lp| crate::outline::inside(lp, q));
        let nested = |k: usize| loops.get(k).and_then(|lp| lp.first()).is_some_and(|&q| (0..k).any(|j| holds(j, q)));
        let keep: Vec<bool> = (0..loops.len()).map(|k| !nested(k)).collect();
        loops = loops.into_iter().zip(keep).filter_map(|(lp, k)| k.then_some(lp)).collect();
    }
    Ok(loops)
}

/// Every loop round what is within `grow` and `spare` cells of the part seen from above, the largest
/// first: counter-clockwise round the outside, clockwise round a hole.
fn loops_round(part: &dyn Surface, grow: f64, spare: f64, stop: Stop) -> Result<Vec<Vec<[f64; 2]>>, SurfaceError> {
    if !(grow.is_finite() && grow >= 0.0) {
        return Err(SurfaceError::Parameter { name: "boundary offset", value: grow });
    }
    let Some(b) = part.bounds() else { return Ok(Vec::new()) };
    let side = (b.max[0] - b.min[0]).max(b.max[1] - b.min[1]).max(0.0);
    let cell = (side / CELLS).max(MIN_CELL);
    let radius = grow + spare * cell;
    let stack = Stack { pieces: vec![Piece::cylinder(radius, 0.0, Part::Flutes)], groups: Vec::new() };
    let pad = radius + 2.0 * cell;
    let (min, max) = ([b.min[0] - pad, b.min[1] - pad], [b.max[0] + pad, b.max[1] + pad]);
    let z = b.min[2] - cell;
    let level = crate::waterline::level(part, &stack, z, min, max, cell, 0.25 * cell, stop)?;
    // The allowed region is around the part, so its loops round the part run clockwise (the
    // part on their right), and counter-clockwise inside a hole. The box's own edge, if the level
    // gives it, runs counter-clockwise too, round everything, and is left out.
    let edge = |lp: &[[f64; 2]]| lp.iter().any(|q| q[0] <= min[0] + 0.5 * cell || q[1] <= min[1] + 0.5 * cell);
    let mut loops: Vec<Vec<[f64; 2]>> = level
        .loops
        .into_iter()
        .filter(|lp| lp.len() >= 3 && !(area(lp) > 0.0 && edge(lp)))
        .map(|mut lp| {
            lp.reverse();
            thin(&lp, cell)
        })
        .filter(|lp| lp.len() >= 3)
        .collect();
    // Unsettled cells are left out of the allowed region, so they are already inside the outline.
    loops.sort_by(|a, b| area(b).abs().total_cmp(&area(a).abs()));
    Ok(loops)
}

/// The region inside `loops` (even-odd, straight sides), grown by `grow` (mm, at least 0) or up to
/// four cells more all round: outer loops counter-clockwise, holes clockwise. Where a tool's center
/// may have to go to touch the part inside a drawn boundary.
pub fn grown(loops: &[Vec<[f64; 2]>], grow: f64, stop: Stop) -> Result<Vec<Vec<[f64; 2]>>, SurfaceError> {
    // Walls stood on the loops, read as a part: what is within `grow` of them is a band along each.
    let walls = loops.iter().flat_map(|lp| lp.iter().zip(lp.iter().cycle().skip(1))).flat_map(|(a, b)| {
        let [p, q, r, s] = [[a[0], a[1], 0.0], [b[0], b[1], 0.0], [b[0], b[1], 1.0], [a[0], a[1], 1.0]];
        [([p, q, r], 0), ([p, r, s], 0)]
    });
    let part = crate::facets::Facets::new(walls, 0.0)?;
    let mut bands = loops_round(&part, grow, 2.0, stop)?;
    // A band's edge on the region's own side bounds nothing: no point of it is near a loop, so any
    // one of them tells the side.
    bands.retain(|lp| lp.first().is_some_and(|&q| loops.iter().filter(|l| crate::outline::inside(l, q)).count() % 2 == 0));
    Ok(bands)
}

/// Twice the signed area (counter-clockwise positive).
fn area(lp: &[[f64; 2]]) -> f64 {
    (0..lp.len())
        .map(|k| {
            let (a, b) = (lp[k], lp[(k + 1) % lp.len()]);
            a[0] * b[1] - b[0] * a[1]
        })
        .sum()
}

/// The closed loop with every point within `tol` of the straight run kept dropped (Douglas and
/// Peucker's halving, on the loop cut at its two farthest-apart points).
fn thin(lp: &[[f64; 2]], tol: f64) -> Vec<[f64; 2]> {
    let n = lp.len();
    if n < 4 {
        return lp.to_vec();
    }
    // Cut the loop at its first point and the point farthest from it.
    let far = (1..n).map(|i| (i, (lp[i][0] - lp[0][0]).det_hypot(lp[i][1] - lp[0][1]))).fold((1, -1.0), |acc, x| if x.1 > acc.1 { x } else { acc }).0;
    let mut keep = vec![false; n];
    keep[0] = true;
    keep[far] = true;
    let mut work = vec![(0, far), (far, n)];
    while let Some((a, b)) = work.pop() {
        if b <= a + 1 {
            continue;
        }
        let (p, q) = (lp[a], lp[b % n]);
        let (dx, dy) = (q[0] - p[0], q[1] - p[1]);
        let len = dx.det_hypot(dy);
        let mut best = (a, 0.0);
        for (i, r) in lp.iter().enumerate().take(b).skip(a + 1) {
            let d = if len > 0.0 { ((r[0] - p[0]) * dy - (r[1] - p[1]) * dx).abs() / len } else { (r[0] - p[0]).det_hypot(r[1] - p[1]) };
            if d > best.1 {
                best = (i, d);
            }
        }
        if best.1 > tol {
            keep[best.0] = true;
            work.push((a, best.0));
            work.push((best.0, b));
        }
    }
    lp.iter().zip(keep).filter_map(|(p, k)| k.then_some(*p)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thinning_a_stair_stepped_square_keeps_its_corners() {
        let mut lp = Vec::new();
        for i in 0..10 {
            lp.push([i as f64, 0.0]);
        }
        for i in 0..10 {
            lp.push([10.0, i as f64]);
        }
        for i in 0..10 {
            lp.push([10.0 - i as f64, 10.0]);
        }
        for i in 0..10 {
            lp.push([0.0, 10.0 - i as f64]);
        }
        let t = thin(&lp, 0.1);
        assert_eq!(t.len(), 4, "{t:?}");
        assert!(area(&t) > 199.0);
    }
}
