//! Whether 3D roughing left a flat floor high: the part against the finished moves.
//!
//! A floor's last level was dropped three times in one week, each for another reason (a level
//! exactly on the floor, a hair over it, a picked floor missing from the list the levels are set
//! by), and nothing said so. This check does not ask why, and trusts no list of floors: it stands
//! the tool on the part itself, on a grid over the area it may work in, and looks for the pass
//! that went over that place at that depth (Iggy and Verify Vera, 2026-12-23).

use cad_values::{Region2, Vec2};
use solidcraft_cam_model::{Move, MoveKind};
use solidcraft_cam_surface::stack::{Part, Stack};
use solidcraft_cam_surface::{Stop, SurfaceError, search::Surface};
use solidcraft_kernel_api::regions::{RegionPlace, Regions};
use solidcraft_math::prelude::*;

use crate::remaining::Remaining;
use crate::rough3d::{FLAT_ABOVE, Rough3d, Rough3dError};

/// Most places looked at along the longer way.
const ACROSS: f64 = 64.0;
/// Heights (mm) no farther apart than this are one floor's.
const LEVEL: f64 = 0.01;
/// A place counts where the tool stands as high this share of its radius to every side: a floor
/// with room on it, not a slope, a ledge or a gap the tool just fits.
const ROOM: f64 = 0.5;
/// Most floor heights the stock is read over.
const MOST_FLOORS: usize = 64;
/// How many of the places left high the whole tool is stood on at once.
const ASKED_AT_ONCE: usize = 64;

/// A flat floor left high.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FloorLeft {
    /// Where, at the height the tool stands on the floor (its stock to leave on it).
    pub at: [f64; 3],
    /// How much is left over that height (mm).
    pub left: f64,
}

/// The flat floor `moves` (a 3D roughing by `s`) leave the most stock on, over the stock asked
/// for and what a level just off a floor leaves, among those the whole tool can stand on inside
/// `centres`, the area its centre may be in; `None` where every one was cut. `stock` is what stands
/// there before the operation. `flats`: every flat is meant to be cut; else one between two
/// levels keeps up to a stepdown, as asked.
#[allow(clippy::too_many_arguments)]
pub fn floor_left<K: Regions>(
    kernel: &K,
    part: &dyn Surface,
    stack: &Stack,
    radius: f64,
    centres: &[Region2],
    stock: &dyn Remaining,
    s: &Rough3d,
    flats: bool,
    moves: &[Move],
    stop: Stop<'_>,
) -> Result<Option<FloorLeft>, Rough3dError> {
    let Some((lo, hi)) = crate::rough3d::extent_of(centres) else { return Ok(None) };
    let step = ((hi[0] - lo[0]).max(hi[1] - lo[1]) / ACROSS).max(0.5 * radius);
    if !(step.is_finite() && step > 0.0) {
        return Ok(None);
    }
    let (nx, ny) = (((hi[0] - lo[0]) / step).ceil().max(1.0) as usize, ((hi[1] - lo[1]) / step).ceil().max(1.0) as usize);
    let inside = |p: Vec2| centres.iter().any(|r| matches!(crate::place::place_of(kernel, r, p), Ok(RegionPlace::Inside)));
    let near = |p: Vec2| {
        let d = ROOM * radius;
        [Vec2::new(p.x + d, p.y), Vec2::new(p.x - d, p.y), Vec2::new(p.x, p.y + d), Vec2::new(p.x, p.y - d)]
    };
    let flag = stop.flag();
    let halted = || flag.is_some_and(|f| f.load(std::sync::atomic::Ordering::Relaxed));
    // The height the tool stands at on a flat floor there, between the operation's heights.
    let stands = |p: Vec2| -> Result<Option<f64>, Rough3dError> {
        if !inside(p) {
            return Ok(None);
        }
        let quiet = flag.map_or(Stop::NEVER, Stop::on);
        let d = part.drop(stack, p.x, p.y, LEVEL, quiet)?;
        let Some(z) = d.z.filter(|z| z.is_finite() && *z < s.top && *z >= s.bottom - LEVEL && d.settled && d.by == Part::Flutes) else {
            return Ok(None);
        };
        for q in near(p) {
            if !inside(q) || part.drop(stack, q.x, q.y, LEVEL, quiet)?.z.is_none_or(|o| (o - z).abs() > LEVEL) {
                return Ok(None);
            }
        }
        Ok(Some(z))
    };
    // The same for the cutter alone, which stands at that height wherever the whole tool does, and no
    // higher to any side: standing a wide holder on a deep part costs many times that, so it is asked
    // only of the places found left high.
    let cutter = stack.only(Part::Flutes);
    let may_stand = |p: Vec2| -> Result<Option<f64>, Rough3dError> {
        if !inside(p) || !near(p).into_iter().all(inside) {
            return Ok(None);
        }
        let quiet = flag.map_or(Stop::NEVER, Stop::on);
        let d = part.drop(&cutter, p.x, p.y, LEVEL, quiet)?;
        let Some(z) = d.z.filter(|z| z.is_finite() && *z < s.top && *z >= s.bottom - LEVEL) else { return Ok(None) };
        for q in near(p) {
            if part.drop(&cutter, q.x, q.y, LEVEL, quiet)?.z.is_some_and(|o| o > z + LEVEL) {
                return Ok(None);
            }
        }
        Ok(Some(z))
    };
    // The highest a pass over a floor may be: a level just off it, one within a tolerance of
    // that standing in for it, and between two levels a stepdown more where flats are not asked for.
    let high = |z: f64| {
        let off = z + (FLAT_ABOVE + 1.0) * s.tolerance + LEVEL;
        if flats || z <= s.bottom + s.tolerance { off } else { off + s.stepdown }
    };
    // The stock standing over each floor's height, read once a height.
    let mut read: Vec<(f64, Option<Vec<Region2>>)> = Vec::new();
    let mut open: Vec<(Vec2, f64, f64)> = Vec::new();
    // Which of them each place of the grid is, so a move is held against those near it alone.
    let mut grid: Vec<Option<usize>> = vec![None; nx * ny];
    let place = |cell: usize| {
        let at = |i: usize, n: usize, a: f64, b: f64| a + (b - a) * (i as f64 + 0.5) / n as f64;
        Vec2::new(at(cell % nx, nx, lo[0], hi[0]), at(cell / nx, ny, lo[1], hi[1]))
    };
    let mut heights = solidcraft_cam_par::try_map(nx * ny, |cell| may_stand(place(cell)))?;
    let mut apart: Vec<f64> = Vec::new();
    for z in heights.iter().flatten() {
        if apart.len() <= MOST_FLOORS && apart.iter().all(|h| (h - z).abs() > LEVEL) {
            apart.push(*z);
        }
    }
    // More of them than are read: none that only the cutter alone can stand at takes a floor's place.
    if apart.len() > MOST_FLOORS {
        heights = solidcraft_cam_par::try_map(nx * ny, |cell| match heights.get(cell) {
            Some(Some(_)) => stands(place(cell)),
            _ => Ok(None),
        })?;
    }
    for (cell, z) in heights.into_iter().enumerate() {
        let Some(z) = z else { continue };
        let p = place(cell);
        let k = match read.iter().position(|(h, _)| (h - z).abs() <= LEVEL) {
            Some(k) => k,
            None if read.len() < MOST_FLOORS => {
                let low = high(z) + stock.floor_skin();
                let up = stock.top().unwrap_or(s.top).max(s.top);
                read.push((z, if low < up { stock.section(low, up, s.tolerance).ok() } else { Some(Vec::new()) }));
                read.len() - 1
            }
            None => continue,
        };
        // Stock that can't be read is taken as standing.
        let stock_at = |q: Vec2| match read.get(k) {
            Some((_, Some(section))) => section.iter().any(|r| !matches!(crate::place::place_of(kernel, r, q), Ok(RegionPlace::Outside))),
            _ => true,
        };
        if stock_at(p) && near(p).into_iter().all(stock_at) {
            if let Some(c) = grid.get_mut(cell) {
                *c = Some(open.len());
            }
            open.push((p, z, s.top.max(z)));
        }
    }
    let mut from = match moves.first() {
        Some(m) => m.to,
        None => return Ok(None),
    };
    for (i, m) in moves.iter().enumerate() {
        if i % 1024 == 0 && halted() {
            return Err(SurfaceError::Cancelled.into());
        }
        let (a, top) = (from, from[2].max(m.to[2]));
        from = m.to;
        if matches!(m.kind, MoveKind::Rapid) {
            continue;
        }
        let Some(way) = crate::uncut::from_above(a, m) else { continue };
        let reach = radius
            + match way {
                cad_values::Seg2::Arc { radius, .. } => 2.0 * radius,
                _ => 0.0,
            };
        let cells = |a: f64, b: f64, lo: f64, hi: f64, n: usize| {
            let at = |v: f64| ((v - lo) / (hi - lo).max(f64::MIN_POSITIVE) * n as f64).floor().clamp(0.0, (n - 1) as f64) as usize;
            at(a.min(b) - reach)..=at(a.max(b) + reach)
        };
        for j in cells(a[1], m.to[1], lo[1], hi[1], ny) {
            for i in cells(a[0], m.to[0], lo[0], hi[0], nx) {
                let Some((p, _, lowest)) = grid.get(j * nx + i).copied().flatten().and_then(|o| open.get_mut(o)) else { continue };
                if top < *lowest && way.distance_to(*p) <= radius {
                    *lowest = top;
                }
            }
        }
    }
    let mut left: Vec<FloorLeft> = open
        .into_iter()
        .filter(|(_, z, lowest)| *lowest > high(*z))
        .map(|(p, z, lowest)| FloorLeft { at: [p.x, p.y, z], left: lowest - z })
        .collect();
    // The most left first, the first found of two alike.
    left.sort_by(|a, b| b.left.total_cmp(&a.left));
    // Where the holder has no room none of them may be one, so they are asked some at a time on every core.
    for some in left.chunks(ASKED_AT_ONCE) {
        let found = solidcraft_cam_par::try_map(some.len(), |i| some.get(i).map_or(Ok(None), |f| stands(Vec2::new(f.at[0], f.at[1]))))?;
        if let Some((f, _)) = some.iter().zip(found).find(|(_, z)| z.is_some()) {
            return Ok(Some(*f));
        }
    }
    Ok(None)
}

/// A floor smaller than this share of the tool's own face isn't told of: the bottom of a small hole
/// is no place for it anyway.
const FLOOR_LEAST: f64 = 0.25;

/// The flat floors of the part in `centres` the tool fits on nowhere, with stock still over them and
/// none of `moves` going over them at their depth: how many, and a place in the middle of the widest, at its height with the stock to leave on it. The
/// levels stop over such a floor for want of room, and nothing else says so.
pub fn floors_with_no_room<K: Regions>(
    kernel: &K,
    part: &dyn Surface,
    stack: &Stack,
    radius: f64,
    centres: &[Region2],
    stock: &dyn Remaining,
    s: &Rough3d,
    moves: &[Move],
    stop: Stop<'_>,
) -> Result<Option<(usize, [f64; 3])>, Rough3dError> {
    let Some((lo, hi)) = crate::rough3d::extent_of(centres) else { return Ok(None) };
    let step = ((hi[0] - lo[0]).max(hi[1] - lo[1]) / (2.0 * ACROSS)).max(0.25 * radius);
    if !(step.is_finite() && step > 0.0) || s.floors.is_empty() {
        return Ok(None);
    }
    let (nx, ny) = (((hi[0] - lo[0]) / step).ceil().max(1.0) as usize, ((hi[1] - lo[1]) / step).ceil().max(1.0) as usize);
    let (dx, dy) = ((hi[0] - lo[0]) / nx as f64, (hi[1] - lo[1]) / ny as f64);
    let place = |cell: usize| Vec2::new(lo[0] + dx * ((cell % nx) as f64 + 0.5), lo[1] + dy * ((cell / nx) as f64 + 0.5));
    let flag = stop.flag();
    let needle = Stack { pieces: vec![solidcraft_cam_surface::Piece::cylinder(NEEDLE, 0.0, Part::Flutes)], groups: Vec::new() };
    let cutter = stack.only(Part::Flutes);
    let reach = cutter.reach();
    let inside = |p: Vec2| centres.iter().any(|r| matches!(crate::place::place_of(kernel, r, p), Ok(RegionPlace::Inside)));
    // The floor seen from above at each place, and whether the cutter stands on it there.
    let seen = solidcraft_cam_par::try_map(nx * ny, |cell| -> Result<Option<(usize, bool)>, Rough3dError> {
        let p = place(cell);
        if !inside(p) {
            return Ok(None);
        }
        let quiet = flag.map_or(Stop::NEVER, Stop::on);
        let Some(z) = part.drop(&needle, p.x, p.y, LEVEL, quiet)?.z else { return Ok(None) };
        let of = |f: &[f64; 2]| (f[0] - z).abs() <= 2.0 * LEVEL && f[1] < s.top && f[1] >= s.bottom - LEVEL;
        let Some((k, f)) = s.floors.iter().enumerate().find(|(_, f)| of(f)) else { return Ok(None) };
        let stands = part.drop(&cutter, p.x, p.y, LEVEL, quiet)?.z.is_some_and(|t| t <= f[1] + s.tolerance + LEVEL);
        Ok(Some((k, stands)))
    })?;
    // Each floor as one piece, from place to place beside it.
    let mut asked = vec![false; seen.len()];
    let mut none: Vec<(usize, Vec<usize>)> = Vec::new();
    for first in 0..seen.len() {
        let Some(Some((k, _))) = seen.get(first).copied() else { continue };
        if std::mem::replace(&mut asked[first], true) {
            continue;
        }
        let (mut cells, mut at, mut room) = (vec![first], 0, false);
        while let Some(&c) = cells.get(at) {
            at += 1;
            room |= matches!(seen.get(c), Some(Some((_, true))));
            let (i, j) = (c % nx, c / nx);
            let beside = [(i > 0).then(|| c - 1), (i + 1 < nx).then_some(c + 1), (j > 0).then(|| c - nx), (j + 1 < ny).then_some(c + nx)];
            for b in beside.into_iter().flatten() {
                if matches!(seen.get(b), Some(Some((o, _))) if *o == k) && !std::mem::replace(&mut asked[b], true) {
                    cells.push(b);
                }
            }
        }
        if !room && cells.len() as f64 * dx * dy >= FLOOR_LEAST * std::f64::consts::PI * radius * radius {
            none.push((k, cells));
        }
    }
    // The places are far apart on a big part, and the room in a slot the tool just fits is narrower: looked
    // for by stepping the tool off the walls, from places all over the floor.
    let mut tight = Vec::with_capacity(none.len());
    for (k, cells) in none {
        let Some(f) = s.floors.get(k) else { continue };
        let every = cells.len().div_ceil(MOST_TRIES);
        let from: Vec<usize> = cells.iter().copied().step_by(every).collect();
        let fits = solidcraft_cam_par::try_map(from.len(), |i| match from.get(i) {
            Some(c) => reaches(part, &cutter, reach, place(*c), f[1] + s.tolerance + LEVEL, &inside, flag.map_or(Stop::NEVER, Stop::on)),
            None => Ok(false),
        })?;
        if !fits.contains(&true) && !gone_over(moves, radius, f[1] + (FLAT_ABOVE + 1.0) * s.tolerance + LEVEL, &cells, &place) {
            tight.push((k, cells));
        }
    }
    let mut none = tight;
    // Only where stock stands over it: cut before by a smaller tool, it needs nothing.
    none.sort_by_key(|(_, cells)| std::cmp::Reverse(cells.len()));
    let mut found: (usize, Option<[f64; 3]>) = (0, None);
    for (k, cells) in none.iter().take(MOST_FLOORS) {
        if flag.is_some_and(|f| f.load(std::sync::atomic::Ordering::Relaxed)) {
            return Err(SurfaceError::Cancelled.into());
        }
        let Some(f) = s.floors.get(*k) else { continue };
        let low = f[1] + (FLAT_ABOVE + 1.0) * s.tolerance + LEVEL + stock.floor_skin();
        let up = stock.top().unwrap_or(s.top).max(s.top);
        if low >= up {
            continue;
        }
        // Stock that can't be read is taken as standing.
        let section = stock.section(low, up, s.tolerance).ok();
        let stands = |c: &usize| {
            section.as_ref().is_none_or(|on| on.iter().any(|r| matches!(crate::place::place_of(kernel, r, place(*c)), Ok(RegionPlace::Inside))))
        };
        let left: Vec<usize> = cells.iter().copied().filter(stands).collect();
        if 2 * left.len() < cells.len() {
            continue;
        }
        found.0 += 1;
        if found.1.is_none() {
            // The place on it nearest its middle: a ring round a boss has its middle on the boss.
            let n = left.len() as f64;
            let mid = left.iter().map(|c| place(*c)).fold(Vec2::new(0.0, 0.0), |m, p| m + p * (1.0 / n));
            let off = |p: Vec2| (p.x - mid.x).det_hypot(p.y - mid.y);
            let near = left.iter().map(|c| place(*c)).min_by(|a, b| off(*a).total_cmp(&off(*b)));
            found.1 = near.map(|p| [p.x, p.y, f[1]]);
        }
    }
    Ok(found.1.map(|at| (found.0, at)))
}

/// The radius (mm) of the needle a floor is seen with from above.
const NEEDLE: f64 = 1e-3;

/// Most places on a floor the tool is stepped off the walls from.
const MOST_TRIES: usize = 256;
/// Most steps off the walls from one place.
const MOST_STEPS: usize = 12;

/// Whether the cutter gets down to `high` or lower with some of itself over `from`: stood there, and
/// moved off whatever holds it up until nothing does.
fn reaches(
    part: &dyn Surface,
    cutter: &Stack,
    reach: f64,
    from: Vec2,
    high: f64,
    inside: &dyn Fn(Vec2) -> bool,
    stop: Stop<'_>,
) -> Result<bool, Rough3dError> {
    // Hollow by a hair, so what it stands on is the place of a flat top nearest the tool's middle.
    let feeler = Stack { pieces: vec![solidcraft_cam_surface::Piece::cone(0.0, reach, 0.0, LEVEL, Part::Flutes)], groups: Vec::new() };
    let mut p = from;
    for _ in 0..MOST_STEPS {
        if inside(p) && part.drop(cutter, p.x, p.y, LEVEL, stop)?.z.is_none_or(|z| z <= high) {
            return Ok(true);
        }
        let Some(q) = part.drop_touching(&feeler, p.x, p.y, LEVEL, stop)?.at else { return Ok(false) };
        let (x, y) = (p.x - q[0], p.y - q[1]);
        let d = x.det_hypot(y);
        if d <= 0.0 || d >= reach {
            return Ok(false);
        }
        let by = (reach + LEVEL) / d;
        p = Vec2::new(q[0] + by * x, q[1] + by * y);
        if (p.x - from.x).det_hypot(p.y - from.y) > reach {
            return Ok(false);
        }
    }
    Ok(false)
}

/// Whether one of `moves` takes a tool of `radius` over one of `cells` at `high` or lower.
fn gone_over(moves: &[Move], radius: f64, high: f64, cells: &[usize], place: &dyn Fn(usize) -> Vec2) -> bool {
    moves.windows(2).any(|w| {
        let [a, m] = w else { return false };
        a.to[2].max(m.to[2]) <= high
            && !matches!(m.kind, MoveKind::Rapid)
            && crate::uncut::from_above(a.to, m).is_some_and(|way| cells.iter().any(|c| way.distance_to(place(*c)) <= radius))
    })
}
