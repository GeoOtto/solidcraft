//! A straight line across the part, followed by the tool at the lowest height it may go: a polyline
//! of tip points whose every move is proved clear of the part. The building block of the 3D
//! strategies (parallel passes, links, ramps).

use cad_geom::det::DetMath;
use crate::search::{self, MoveCheck};
use crate::stack::{Part, Stack};
use crate::{Part3d, Stop, SurfaceError};

/// Halvings of one line before a stretch is bridged over the top instead.
const MAX_SPLIT: u32 = 20;

/// A followed line.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Followed {
    /// Tip points in order; every move between neighbours is clear of the part.
    pub points: Vec<[f64; 3]>,
    /// Points whose height could not be settled within the tolerance (still never below).
    pub unsettled: Vec<[f64; 3]>,
    /// Points whose height the shank or holder set, not the flutes: the floor there is left higher.
    pub held: Vec<[f64; 3]>,
}

/// The tool widened by `d` across its axis: every placement of the tool within `d` of a point, in
/// XY, lies inside it. Its drop at a move's middle is at least the drop anywhere along a move of
/// length `2 d` (a ball widened by `d` is a bull with a flat of `d`).
fn widened(stack: &Stack, d: f64) -> Stack {
    Stack { pieces: stack.pieces.iter().map(|p| crate::stack::Piece { flat: p.flat + d, radius: p.radius + d, ..*p }).collect() }
}

/// The tip heights along the straight line from `a` to `b` (XY), never below `floor`, at most
/// `tolerance` above the lowest the tool may go where settled. Every move of the result is proved
/// clear; a stretch that can't be proved by halving is bridged: up at its start, across at a height
/// proved above the whole stretch, down at its end.
pub fn follow(part: &Part3d, stack: &Stack, a: [f64; 2], b: [f64; 2], floor: f64, tolerance: f64, stop: Stop) -> Result<Followed, SurfaceError> {
    if !(tolerance.is_finite() && tolerance > 0.0) {
        return Err(SurfaceError::Parameter { name: "tolerance", value: tolerance });
    }
    if !floor.is_finite() {
        return Err(SurfaceError::Parameter { name: "floor", value: floor });
    }
    let half = 0.5 * tolerance;
    let mut out = Followed::default();
    let tip = |x: f64, y: f64, out: &mut Followed| -> Result<[f64; 3], SurfaceError> {
        let d = search::drop(part, stack, x, y, half, stop)?;
        // Lifted by half the tolerance, so a move between neighbours has room to be proved.
        let z = d.z.map_or(floor, |z| (z + half).max(floor));
        let p = [x, y, z];
        if !d.settled {
            out.unsettled.push(p);
        }
        if d.by != Part::Flutes && d.z.is_some_and(|z| z + half >= floor) {
            out.held.push(p);
        }
        Ok(p)
    };
    let pa = tip(a[0], a[1], &mut out)?;
    let pb = tip(b[0], b[1], &mut out)?;
    out.points.push(pa);
    // Depth-first halving, keeping the order.
    let mut work = vec![(pa, pb, 0u32)];
    while let Some((p, q, depth)) = work.pop() {
        stop.check()?;
        match search::check_move(part, stack, p, q, half * 0.5, stop)? {
            MoveCheck::Clear => out.points.push(q),
            // Halve, unless the stretch is already shorter than the tolerance across (a steep wall,
            // where lifting the tip by the tolerance doesn't move the tool's side off it).
            _ if depth < MAX_SPLIT && (q[0] - p[0]).det_hypot(q[1] - p[1]) > tolerance => {
                let m = tip(0.5 * (p[0] + q[0]), 0.5 * (p[1] + q[1]), &mut out)?;
                work.push((m, q, depth + 1));
                work.push((p, m, depth + 1));
            }
            _ => {
                // Bridge: the widened tool's drop at the middle is above every placement along it.
                let len = ((q[0] - p[0]).det_powi(2) + (q[1] - p[1]).det_powi(2)).sqrt();
                let w = widened(stack, 0.5 * len);
                let d = search::drop(part, &w, 0.5 * (p[0] + q[0]), 0.5 * (p[1] + q[1]), half, stop)?;
                let top = d.z.map_or(floor, |z| z + half).max(p[2]).max(q[2]);
                out.points.push([p[0], p[1], top]);
                out.points.push([q[0], q[1], top]);
                out.points.push(q);
                if !d.settled {
                    out.unsettled.push([q[0], q[1], top]);
                }
            }
        }
    }
    Ok(out)
}
