//! A straight line across the part, followed by the tool at the lowest height it may go: a polyline
//! of tip points whose every move is proved clear of the part. The building block of the 3D
//! strategies (parallel passes, links, ramps).

use crate::search::{Drop, MoveCheck};
use crate::stack::{Part, Stack};
use crate::{search::Surface, Stop, SurfaceError};
use cad_geom::det::DetMath;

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
pub(crate) fn widened(stack: &Stack, d: f64) -> Stack {
    stack.map(|p| crate::stack::Piece { flat: p.flat + d, radius: p.radius + d, ..*p })
}

/// The tip heights along the straight line from `a` to `b` (XY), never below `floor`, at most
/// `tolerance` above the lowest the tool may go where settled. Every move of the result is proved
/// clear; a stretch that can't be proved by halving is bridged: up at its start, across at a height
/// proved above the whole stretch, down at its end.
pub fn follow(part: &dyn Surface, stack: &Stack, a: [f64; 2], b: [f64; 2], floor: f64, tolerance: f64, stop: Stop) -> Result<Followed, SurfaceError> {
    follow_known(part, stack, a, b, &Known::default(), floor, tolerance, stop)
}

/// What a caller of [`follow_known`] has already worked out.
#[derive(Clone, Copy, Debug, Default)]
pub struct Known {
    /// The point over `a` the last stretch ended at, proved: this one goes on from it.
    pub from: Option<[f64; 3]>,
    /// The drops at `a` and `b`, to half the tolerance.
    pub drops: Option<[Drop; 2]>,
}

/// [`follow`], with what is already known of its ends not worked out again: a pass followed chord
/// by chord then asks once for each point, not three times.
#[allow(clippy::too_many_arguments)]
pub fn follow_known(
    part: &dyn Surface,
    stack: &Stack,
    a: [f64; 2],
    b: [f64; 2],
    known: &Known,
    floor: f64,
    tolerance: f64,
    stop: Stop,
) -> Result<Followed, SurfaceError> {
    if !(tolerance.is_finite() && tolerance > 0.0) {
        return Err(SurfaceError::Parameter { name: "tolerance", value: tolerance });
    }
    if !floor.is_finite() {
        return Err(SurfaceError::Parameter { name: "floor", value: floor });
    }
    let half = 0.5 * tolerance;
    // The longest stretch left unsampled. A clear stretch is halved where its middle sags into a
    // hollow, but a hollow that misses the middle (a pocket off to one side of a long pass) would
    // be stepped over at the height of its ends: so no stretch over half the cutter's radius is
    // taken without a look at its middle. A hollow the tool reaches into over a shorter stretch
    // than that may still be passed over, never cut into.
    let flute_radius = stack.pieces.iter().filter(|p| p.part == Part::Flutes).map(|p| p.radius).fold(0.0, f64::max);
    let sample = (0.5 * flute_radius).max(tolerance);
    let mut out = Followed::default();
    let lifted = |x: f64, y: f64, d: Drop, out: &mut Followed| -> [f64; 3] {
        // Lifted by half the tolerance, so a move between neighbours has room to be proved.
        let z = d.z.map_or(floor, |z| (z + half).max(floor));
        let p = [x, y, z];
        if !d.settled {
            out.unsettled.push(p);
        }
        if d.by != Part::Flutes && d.z.is_some_and(|z| z + half >= floor) {
            out.held.push(p);
        }
        p
    };
    // The tip half way between two points, looked for about half way between their heights.
    let middle = |p: [f64; 3], q: [f64; 3], out: &mut Followed| -> Result<[f64; 3], SurfaceError> {
        let m = [0.5 * (p[0] + q[0]), 0.5 * (p[1] + q[1]), 0.5 * (p[2] + q[2])];
        Ok(lifted(m[0], m[1], part.drop_near(stack, m[0], m[1], m[2], half, stop)?, out))
    };
    // A point the last check could not prove (a placement within its quarter-tolerance of a steep
    // side, where the drop's half-tolerance lift does not move the tool's side off it) is lifted
    // until it is proved, a quarter of the tolerance at first and doubling, up to 8 times the
    // tolerance. Beside a vertical wall no lift helps: then it is dropped again with the tool
    // widened by half the tolerance and lifted by half. Every piece is open upward, so the tool
    // there, grown by a ball of that radius, lies inside the widened tool as dropped, and so does
    // the tool anywhere straight above it (George, 2026-12-06: never stuck).
    let room = half;
    let wide = widened(stack, room);
    let proved = |p: [f64; 3]| -> Result<[f64; 3], SurfaceError> {
        let mut lift = 0.0;
        while lift <= 8.0 * tolerance {
            let q = [p[0], p[1], p[2] + lift];
            if part.check_move(stack, q, q, half * 0.5, stop)? == MoveCheck::Clear {
                return Ok(q);
            }
            lift = if lift == 0.0 { 0.25 * tolerance } else { 2.0 * lift };
        }
        let d = part.drop(&wide, p[0], p[1], 0.25 * tolerance, stop)?;
        Ok([p[0], p[1], d.z.map_or(floor, |z| (z + room).max(floor)).max(p[2])])
    };
    let end = |c: [f64; 2], k: usize| -> Result<Drop, SurfaceError> {
        match known.drops {
            Some(d) => Ok(d[k]),
            None => part.drop(stack, c[0], c[1], half, stop),
        }
    };
    let pa = match known.from {
        Some(p) => p,
        None => proved(lifted(a[0], a[1], end(a, 0)?, &mut out))?,
    };
    let pb = lifted(b[0], b[1], end(b, 1)?, &mut out);
    out.points.push(pa);
    // Depth-first halving, keeping the order. `moved`: a point a bridge had to put higher, which
    // the next stretch starts from instead.
    let mut work = vec![(pa, pb, 0u32)];
    let mut moved: Option<([f64; 3], [f64; 3])> = None;
    while let Some((p, q, depth)) = work.pop() {
        stop.check()?;
        let p = match moved {
            Some((old, new)) if old == p => new,
            _ => p,
        };
        // A stretch longer than `sample` is halved whatever the check says (clear or not, its
        // middle is dropped and both halves followed, below), so it is not asked.
        if depth < MAX_SPLIT && (q[0] - p[0]).det_hypot(q[1] - p[1]) > sample {
            let m = middle(p, q, &mut out)?;
            work.push((m, q, depth + 1));
            work.push((p, m, depth + 1));
            continue;
        }
        match part.check_move(stack, p, q, half * 0.5, stop)? {
            // Clear, but in a hollow the chord can stand off the surface by more than the
            // tolerance between its ends (it sags away from a concave surface, into the air):
            // halve it too, so the path keeps the tolerance both ways.
            MoveCheck::Clear if depth < MAX_SPLIT && (q[0] - p[0]).det_hypot(q[1] - p[1]) > tolerance => {
                let mut seen = Followed::default();
                let m = middle(p, q, &mut seen)?;
                let long = (q[0] - p[0]).det_hypot(q[1] - p[1]) > sample;
                if long || 0.5 * (p[2] + q[2]) - m[2] > half {
                    out.unsettled.extend(seen.unsettled);
                    out.held.extend(seen.held);
                    work.push((m, q, depth + 1));
                    work.push((p, m, depth + 1));
                } else {
                    out.points.push(q);
                }
            }
            MoveCheck::Clear => out.points.push(q),
            // Halve, unless the stretch is already shorter than the tolerance across (a steep wall,
            // where lifting the tip by the tolerance doesn't move the tool's side off it).
            _ if depth < MAX_SPLIT && (q[0] - p[0]).det_hypot(q[1] - p[1]) > tolerance => {
                let m = middle(p, q, &mut out)?;
                work.push((m, q, depth + 1));
                work.push((p, m, depth + 1));
            }
            _ => {
                // Bridge: the widened tool's drop at the middle is above every placement along it.
                let len = ((q[0] - p[0]).det_powi(2) + (q[1] - p[1]).det_powi(2)).sqrt();
                let w = widened(stack, 0.5 * len + room);
                let d = part.drop(&w, 0.5 * (p[0] + q[0]), 0.5 * (p[1] + q[1]), half, stop)?;
                let landing = proved(q)?;
                if landing != q {
                    moved = Some((q, landing));
                }
                // Across at `top`, then straight to the landing, up or down: clear either way above it.
                let top = d.z.map_or(floor, |z| z + half).max(p[2]).max(q[2]);
                out.points.push([p[0], p[1], top]);
                out.points.push([q[0], q[1], top]);
                out.points.push(landing);
                if !d.settled {
                    out.unsettled.push([q[0], q[1], top]);
                }
            }
        }
    }
    out.points.dedup();
    Ok(out)
}
