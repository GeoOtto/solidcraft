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
use solidcraft_math::Seg2Geom;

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
