//! The 3D guard for toolpath smoothing (plan `cam-plan/Plan - Toolpath smoothing (2026-12-06).md`):
//! a fitted move replaces the points under it only when it is proved clear here, of the same
//! faces, with the same whole tool and the same groups' offsets the strategy used, and, when it
//! cuts, inside the same boundary.
//!
//! A line is checked as any move is ([`search::check_move`]). An arc is covered by chords: every
//! arc point lies within the chord's sag `d` of its chord, in every direction, so each chord is
//! checked with the tool grown by `d` - widened by `d` across its axis and the chord lowered by
//! `d` (every piece is open upward, so that holds the tool swept by a ball of radius `d`).

use solidcraft_cam_smooth::{Arc, Guard, P};

use crate::path::widened;
use crate::search::MoveCheck;
use crate::{search::Surface, Stack, Stop, SurfaceError};

/// The proof a 3D strategy hands the fitter.
pub struct SurfaceGuard<'a> {
    pub part: &'a dyn Surface,
    pub stack: &'a Stack,
    /// The loops a cutting move's tool centre must stay in, if any.
    pub region: Option<&'a [Vec<[f64; 2]>]>,
    /// The strategy's tolerance (the moves are checked to a quarter of it, as the last check does).
    pub tolerance: f64,
    pub stop: Stop<'a>,
}

impl Guard for SurfaceGuard<'_> {
    fn line(&self, from: P, to: P) -> bool {
        line_clear(self.part, self.stack, self.region, from, to, self.tolerance, self.stop).unwrap_or(false)
    }
    fn arc(&self, from: P, arc: &Arc) -> bool {
        arc_clear(self.part, self.stack, self.region, from, arc, self.tolerance, self.stop).unwrap_or(false)
    }
}

/// [`SurfaceGuard`] for fitting on several cores at once: the stop flag alone, no progress report.
pub(crate) struct SharedGuard<'a> {
    pub part: &'a dyn Surface,
    pub stack: &'a Stack,
    pub region: Option<&'a [Vec<[f64; 2]>]>,
    pub tolerance: f64,
    pub flag: Option<&'a std::sync::atomic::AtomicBool>,
}

impl Guard for SharedGuard<'_> {
    fn line(&self, from: P, to: P) -> bool {
        line_clear(self.part, self.stack, self.region, from, to, self.tolerance, Stop::quiet(self.flag)).unwrap_or(false)
    }
    fn arc(&self, from: P, arc: &Arc) -> bool {
        arc_clear(self.part, self.stack, self.region, from, arc, self.tolerance, Stop::quiet(self.flag)).unwrap_or(false)
    }
}

/// Whether a cutting line is proved clear and inside `region`.
pub(crate) fn line_clear(
    part: &dyn Surface,
    stack: &Stack,
    region: Option<&[Vec<[f64; 2]>]>,
    a: P,
    b: P,
    tol: f64,
    stop: Stop,
) -> Result<bool, SurfaceError> {
    if let Some(r) = region
        && !crate::region::holds(r, [a[0], a[1]], [b[0], b[1]], 1e-9 * (1.0 + b[0].abs().max(b[1].abs())))
    {
        return Ok(false);
    }
    Ok(part.check_move(stack, a, b, 0.25 * tol, stop)? == MoveCheck::Clear)
}

/// The share of the tolerance an arc's chords may sag from it (the proof widens and lowers the
/// tool by that sag).
pub(crate) const SAG_SHARE: f64 = 0.25;

/// Whether a cutting arc is proved clear and inside `region`.
pub(crate) fn arc_clear(
    part: &dyn Surface,
    stack: &Stack,
    region: Option<&[Vec<[f64; 2]>]>,
    from: P,
    arc: &Arc,
    tol: f64,
    stop: Stop,
) -> Result<bool, SurfaceError> {
    let r = arc.radius(from);
    let Some(sweep) = arc.sweep(from) else { return Ok(false) };
    if !(r.is_finite() && r > 0.0 && sweep.is_finite() && from.iter().chain(&arc.to).chain(&arc.center).all(|v| v.is_finite())) {
        return Ok(false);
    }
    if let Some(loops) = region
        && !arc_in_region(loops, from, arc, r, sweep)
    {
        return Ok(false);
    }
    // Chords sagging at most a quarter of the tolerance, at least 1e-6 mm.
    let sag = (SAG_SHARE * tol).max(1.0e-6);
    let grown = widened(stack, sag);
    // Where the widened tool, lowered by the sag, already sits in the part at the arc's start, no
    // arc from there can be proved clear: the chords' proof below would refuse it too, only
    // slower (a fitter tries several arcs from one point after a refusal).
    if starts_in_part(part, &grown, [from[0], from[1], from[2] - sag], 0.25 * tol, stop)? {
        return Ok(false);
    }
    // A helix (its ends at different heights along the plane's normal) climbs evenly with the
    // angle, as its chords do between their ends: the chords sag from it only in the plane.
    let c = (0..3).find(|&c| arc.normal[c].abs() == 1.0).unwrap_or(2);
    let pts = arc.points(from, sag);
    let n = pts.len();
    let mut at = from;
    for (k, mut p) in pts.into_iter().enumerate() {
        stop.check()?;
        p[c] = if k + 1 == n { arc.to[c] } else { from[c] + (arc.to[c] - from[c]) * (k + 1) as f64 / n as f64 };
        let low = |q: P| [q[0], q[1], q[2] - sag];
        if part.check_move(&grown, low(at), low(p), 0.25 * tol, stop)? != MoveCheck::Clear {
            return Ok(false);
        }
        at = p;
    }
    Ok(true)
}

/// Whether `stack` with its tip standing at `p` is found in the part: a move from `p` then
/// can't be proved clear either, since its sweep holds that placement. Only a hit counts (an
/// unsure answer says nothing). The last answer is kept per thread, so a fitter asking again from
/// the same point pays once (a kept answer could only ever refuse an arc, never let one through
/// unproved: the chords below still prove every arc this lets go on).
fn starts_in_part(part: &dyn Surface, stack: &Stack, p: P, resolve: f64, stop: Stop) -> Result<bool, SurfaceError> {
    type Key = (usize, [u64; 3], u64, Stack);
    thread_local! {
        static LAST: std::cell::RefCell<Option<(Key, bool)>> = const { std::cell::RefCell::new(None) };
    }
    let key: Key = ((part as *const dyn Surface).cast::<()>() as usize, p.map(f64::to_bits), resolve.to_bits(), stack.clone());
    if let Some(hit) = LAST.with(|l| l.borrow().as_ref().filter(|(k, _)| *k == key).map(|(_, inside)| *inside)) {
        return Ok(hit);
    }
    let inside = part.check_move(stack, p, p, resolve, stop)? == MoveCheck::Hit;
    LAST.with(|l| *l.borrow_mut() = Some((key, inside)));
    Ok(inside)
}

/// Whether the arc's tool-centre footprint lies in the loops. An arc in XZ or YZ stands over a
/// straight stretch, from its least to its greatest X (or Y), checked exactly. An arc in XY is
/// covered by chords sagging at most 1e-4 mm, each with a band of that half-width inside.
fn arc_in_region(loops: &[Vec<[f64; 2]>], from: P, arc: &Arc, r: f64, sweep: f64) -> bool {
    let c = match (0..3).find(|&c| arc.normal[c].abs() == 1.0) {
        Some(c) => c,
        None => return false,
    };
    if c == 2 {
        let sag = 1.0e-4;
        let mut at = from;
        for p in arc.points(from, sag) {
            if !crate::region::holds_band(loops, [at[0], at[1]], [p[0], p[1]], sag) {
                return false;
            }
            at = p;
        }
        return true;
    }
    // The plane's axes (u, v) with u x v = +out, as the fitter uses them.
    let (u, v) = if c == 0 { (1, 2) } else { (2, 0) };
    let a0 = (from[v] - arc.center[v]).atan2(from[u] - arc.center[u]);
    let along = if c == 0 { 1 } else { 0 }; // the XY coordinate that moves: Y for YZ, X for XZ
    let mut lo = from[along].min(arc.to[along]);
    let mut hi = from[along].max(arc.to[along]);
    // Extremes of the moving coordinate inside the sweep, at multiples of a quarter turn.
    let (s0, s1) = if sweep >= 0.0 { (a0, a0 + sweep) } else { (a0 + sweep, a0) };
    let quarter = std::f64::consts::FRAC_PI_2;
    let mut k = (s0 / quarter).ceil();
    while k * quarter <= s1 {
        let t = k * quarter;
        let mut p = from;
        p[u] = arc.center[u] + r * t.cos();
        p[v] = arc.center[v] + r * t.sin();
        lo = lo.min(p[along]);
        hi = hi.max(p[along]);
        k += 1.0;
    }
    let fixed = from[1 - along];
    let (a, b) = if along == 0 { ([lo, fixed], [hi, fixed]) } else { ([fixed, lo], [fixed, hi]) };
    crate::region::holds(loops, a, b, 1e-9 * (1.0 + lo.abs().max(hi.abs()).max(fixed.abs())))
}
