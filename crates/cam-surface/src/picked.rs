//! Finishing picked faces alone: the whole part still holds the tool off, but only the stretches
//! of a pass where the tool touches a picked face are cut.
//!
//! The picked faces' outline, a tool radius out, bounds the tool, and within it the passes went up
//! the walls round a floor and over the faces beside a bevel (Parallel on one flat floor: 206 in
//! and 101 lifts where Fusion takes 76 and 1; on two bevels 8,304 in; 2026-12-22).

use crate::search::{Drop, Fit, MoveCheck, Surface, Touching};
use crate::{Box3, Part3d, Stack, Stop, SurfaceError};
use solidcraft_math::prelude::*;

/// The whole part, and the faces of it picked to finish.
#[derive(Clone, Copy, Debug)]
pub struct Picked<'a> {
    pub whole: &'a dyn Surface,
    pub picked: &'a Part3d,
}

impl Surface for Picked<'_> {
    fn drop(&self, stack: &Stack, x: f64, y: f64, tolerance: f64, stop: Stop) -> Result<Drop, SurfaceError> {
        self.whole.drop(stack, x, y, tolerance, stop)
    }
    fn fits(&self, stack: &Stack, x: f64, y: f64, z: f64, tolerance: f64, stop: Stop) -> Result<Fit, SurfaceError> {
        self.whole.fits(stack, x, y, z, tolerance, stop)
    }
    fn check_move(&self, stack: &Stack, a: [f64; 3], b: [f64; 3], resolve: f64, stop: Stop) -> Result<MoveCheck, SurfaceError> {
        self.whole.check_move(stack, a, b, resolve, stop)
    }
    fn bounds(&self) -> Option<Box3> {
        self.whole.bounds()
    }
    fn drop_touching(&self, stack: &Stack, x: f64, y: f64, tolerance: f64, stop: Stop) -> Result<Touching, SurfaceError> {
        self.whole.drop_touching(stack, x, y, tolerance, stop)
    }
    fn level_cells(&self, stack: &Stack, z: f64, origin: [f64; 2], cell: f64, n: usize, m: usize) -> Option<Vec<bool>> {
        self.whole.level_cells(stack, z, origin, cell, n, m)
    }
    fn picked(&self) -> Option<&Part3d> {
        Some(self.picked)
    }
}

/// The part, finished only where the tool touches it inside `region` and on faces of `slopes`.
#[derive(Clone, Copy, Debug)]
pub struct TouchedWithin<'a> {
    pub whole: &'a dyn Surface,
    /// A boundary by the contact point (straight-sided loops seen from above, holes too). The
    /// strategy's own region, for the tool's center, must reach the tool's radius past it.
    pub region: Option<&'a [Vec<[f64; 2]>]>,
    /// The flattest and the steepest surface to finish, both included: radians from flat, an upright
    /// wall a right angle.
    pub slopes: Option<[f64; 2]>,
    /// No lower than the part's own lower edge at each place, or a distance under it.
    pub past: Option<crate::past::PastPart<'a>>,
}

impl Surface for TouchedWithin<'_> {
    fn drop(&self, stack: &Stack, x: f64, y: f64, tolerance: f64, stop: Stop) -> Result<Drop, SurfaceError> {
        self.whole.drop(stack, x, y, tolerance, stop)
    }
    fn drop_near(&self, stack: &Stack, x: f64, y: f64, near: f64, tolerance: f64, stop: Stop) -> Result<Drop, SurfaceError> {
        self.whole.drop_near(stack, x, y, near, tolerance, stop)
    }
    fn fits(&self, stack: &Stack, x: f64, y: f64, z: f64, tolerance: f64, stop: Stop) -> Result<Fit, SurfaceError> {
        self.whole.fits(stack, x, y, z, tolerance, stop)
    }
    fn check_move(&self, stack: &Stack, a: [f64; 3], b: [f64; 3], resolve: f64, stop: Stop) -> Result<MoveCheck, SurfaceError> {
        self.whole.check_move(stack, a, b, resolve, stop)
    }
    fn bounds(&self) -> Option<Box3> {
        self.whole.bounds()
    }
    fn drop_touching(&self, stack: &Stack, x: f64, y: f64, tolerance: f64, stop: Stop) -> Result<Touching, SurfaceError> {
        self.whole.drop_touching(stack, x, y, tolerance, stop)
    }
    fn level_cells(&self, stack: &Stack, z: f64, origin: [f64; 2], cell: f64, n: usize, m: usize) -> Option<Vec<bool>> {
        self.whole.level_cells(stack, z, origin, cell, n, m)
    }
    fn picked(&self) -> Option<&Part3d> {
        self.whole.picked()
    }
    fn touched_within(&self) -> Option<&[Vec<[f64; 2]>]> {
        self.region.or_else(|| self.whole.touched_within())
    }
    fn touched_slopes(&self) -> Option<[f64; 2]> {
        self.slopes.or_else(|| self.whole.touched_slopes())
    }
    fn past_part(&self) -> Option<crate::past::PastPart<'_>> {
        self.past.or_else(|| self.whole.past_part())
    }
}

/// Whether passes over `part` are cut only in places, by the face or by where the tool touches.
pub(crate) fn only_some(part: &dyn Surface) -> bool {
    part.picked().is_some() || some_touches(part)
}

/// Whether passes over `part` are cut only where the tool touches a place, a slope or a height asked for.
fn some_touches(part: &dyn Surface) -> bool {
    part.touched_within().is_some() || part.touched_slopes().is_some() || part.past_part().is_some()
}

/// Within this many tolerances of where the tool would rest, it touches what it would rest on: a
/// contour stands a little off its slope, and the steeper that is the lower the tool would rest.
const RESTS: f64 = 12.0;

/// Ways looked for the wall beside a tool that doesn't rest on anything.
const WAYS: usize = 16;

/// This far (radians) past the ends of the slopes asked for still counts: a face at the very angle
/// typed is read a hair off it.
const SLOPE_SLACK: f64 = 0.2 * std::f64::consts::PI / 180.0;

/// A tool standing this much (radians) steeper on what it touches than the face there is on the
/// face's edge, rolling over it.
const ON_AN_EDGE: f64 = 5.0 * std::f64::consts::PI / 180.0;

/// Where and on what slope the tool touches the part.
struct Touch {
    /// Seen from above; the tool's center where it touches nothing (over the bottom height's
    /// floor), and on a level face, which a flat touches all over.
    at: [f64; 2],
    /// Radians from flat; `None` where it touches nothing.
    slope: Option<f64>,
}

/// Where the tool with its tip at `p` touches the part: on what it rests on, or the wall its side
/// runs along.
fn touch(part: &dyn Surface, stack: &Stack, p: [f64; 3], tolerance: f64, stop: Stop) -> Result<Touch, SurfaceError> {
    let center = [p[0], p[1]];
    let t = part.drop_touching(stack, p[0], p[1], 0.25 * tolerance, stop)?;
    let rests = t.drop.z.is_some_and(|rest| (p[2] - rest).abs() <= RESTS * tolerance);
    let slope = t.normal.map(|n| n[0].det_hypot(n[1]).det_atan2(n[2].abs()));
    if rests {
        let level = t.normal.is_some_and(|n| n[2].abs() > 0.9995);
        return Ok(match t.at {
            Some(q) if t.drop.by == crate::Part::Flutes => {
                let slope = slope.map(|s| tool_slope(stack, [q[0] - p[0], q[1] - p[1]]).filter(|&on| on > s + ON_AN_EDGE).unwrap_or(s));
                Touch { at: if level { center } else { [q[0], q[1]] }, slope }
            }
            _ => Touch { at: center, slope },
        });
    }
    // Beside a wall: toward where it can't be moved a little farther.
    let flutes = stack.only(crate::Part::Flutes);
    let radius = flutes.pieces.iter().map(|q| q.radius).fold(0.0, f64::max);
    let (mut to, off) = ([0.0, 0.0], 2.0 * TOUCH * tolerance);
    let mut stopped = false;
    for k in 0..WAYS {
        let (sin, cos) = (std::f64::consts::TAU * k as f64 / WAYS as f64).det_sin_cos();
        if part.fits(&flutes, p[0] + off * cos, p[1] + off * sin, p[2], tolerance, stop)? != Fit::Proved {
            to = [to[0] + cos, to[1] + sin];
            stopped = true;
        }
    }
    let long = to[0].det_hypot(to[1]);
    let at = if long > 0.5 { [p[0] + radius * to[0] / long, p[1] + radius * to[1] / long] } else { center };
    Ok(Touch { at, slope: stopped.then_some(std::f64::consts::FRAC_PI_2) })
}

/// The slope (radians from flat) a ball or corner radius stands on where it touches `off` from the
/// tool's middle; `None` for a tool with neither.
fn tool_slope(stack: &Stack, off: [f64; 2]) -> Option<f64> {
    let tool = stack.pieces.iter().filter(|p| p.part == crate::Part::Flutes && p.corner > 0.0).max_by(|a, b| a.radius.total_cmp(&b.radius))?;
    let out = ((off[0].det_hypot(off[1]) - (tool.radius - tool.corner)) / tool.corner).clamp(0.0, 1.0);
    Some(out.det_atan2((1.0 - out * out).max(0.0).sqrt()))
}

/// Whether the tool with its tip at `p` touches the part inside the loops it must touch in, on a
/// slope to be finished, and stands no lower than it may beside the part.
fn touches_asked(part: &dyn Surface, stack: &Stack, p: [f64; 3], tolerance: f64, stop: Stop) -> Result<bool, SurfaceError> {
    if let Some(past) = part.past_part() {
        let radius = stack.pieces.iter().filter(|q| q.part == crate::Part::Flutes).map(|q| q.radius).fold(0.0, f64::max);
        if !past.allows(p, radius + 2.0 * TOUCH * tolerance, tolerance) {
            return Ok(false);
        }
    }
    if part.touched_within().is_none() && part.touched_slopes().is_none() {
        return Ok(true);
    }
    let t = touch(part, stack, p, tolerance, stop)?;
    let inside = part.touched_within().is_none_or(|region| region.iter().filter(|lp| crate::outline::inside(lp, t.at)).count() % 2 == 1);
    let slope = part.touched_slopes().is_none_or(|[from, to]| t.slope.is_some_and(|s| s >= from - SLOPE_SLACK && s <= to + SLOPE_SLACK));
    Ok(inside && slope)
}

/// The stretches of `passes` cut where the tool touches inside the loops it must touch in and on the
/// slopes asked for, and no lower than asked, where any were ([`Surface::touched_within`],
/// [`Surface::touched_slopes`], [`Surface::past_part`]).
fn within(
    part: &dyn Surface,
    stack: &Stack,
    passes: Vec<Vec<Vec<[f64; 3]>>>,
    tolerance: f64,
    stop: Stop,
) -> Result<Vec<Vec<Vec<[f64; 3]>>>, SurfaceError> {
    if !some_touches(part) {
        return Ok(passes);
    }
    let radius = stack.pieces.iter().filter(|p| p.part == crate::Part::Flutes).map(|p| p.radius).fold(0.0, f64::max);
    let flag = stop.flag();
    let made = solidcraft_cam_par::try_map(passes.len(), |k| {
        let stop = Stop::quiet(flag);
        let mut out = Vec::new();
        for pass in passes.get(k).into_iter().flatten() {
            let touches = |p| touches_asked(part, stack, p, tolerance, stop);
            out.extend(stretches(pass, (0.25 * radius).max(tolerance), 0.0, tolerance, &touches)?);
        }
        Ok(out)
    })?;
    stop.check()?;
    Ok(made)
}

/// How far a pass may stand off the face it cuts, in tolerances: the pass within one of the
/// height followed, a contour's push, and as much again for the answer's own tolerance.
const TOUCH: f64 = 3.0;

/// The tool's flutes, grown to meet a face they touch.
fn grown(stack: &Stack, tolerance: f64) -> Stack {
    stack.only(crate::Part::Flutes).widened(TOUCH * tolerance)
}

/// Whether the tool with its tip at `p` touches one of `faces`: `near`, the tool [`grown`],
/// lowered by as much, meets it.
fn meets(faces: &Part3d, near: &Stack, p: [f64; 3], tolerance: f64, stop: Stop) -> Result<bool, SurfaceError> {
    Ok(crate::search::fits(faces, near, p[0], p[1], p[2] - TOUCH * tolerance, tolerance, stop)? != Fit::Proved)
}

/// Whether the tool at `p` touches a face picked to finish, inside the loops it must touch in
/// and on a slope asked for; `true` where none of them was.
pub(crate) fn on_picked(part: &dyn Surface, stack: &Stack, p: [f64; 3], tolerance: f64, stop: Stop) -> Result<bool, SurfaceError> {
    let on = match part.picked() {
        Some(faces) => meets(faces, &grown(stack, tolerance), p, tolerance, stop)?,
        None => true,
    };
    Ok(on && (!some_touches(part) || touches_asked(part, stack, p, tolerance, stop)?))
}

/// For each of `passes` (each a run of points joined by straight moves), its stretches where the
/// tool touches a face picked to finish, in order: the pass as it is when none were
/// ([`Surface::picked`]). A stretch off the picked faces no longer than the tool's radius (a
/// groove, a small boss) is kept, sooner than a lift over it. A closed pass cut open starts at the
/// first place that touches.
pub(crate) fn only_picked(
    part: &dyn Surface,
    stack: &Stack,
    passes: Vec<Vec<[f64; 3]>>,
    tolerance: f64,
    stop: Stop,
) -> Result<Vec<Vec<Vec<[f64; 3]>>>, SurfaceError> {
    let Some(faces) = part.picked() else { return within(part, stack, passes.into_iter().map(|p| vec![p]).collect(), tolerance, stop) };
    let near = grown(stack, tolerance);
    let radius = stack.pieces.iter().filter(|p| p.part == crate::Part::Flutes).map(|p| p.radius).fold(0.0, f64::max);
    let flag = stop.flag();
    let made = solidcraft_cam_par::try_map(passes.len(), |k| {
        let stop = Stop::quiet(flag);
        let Some(pass) = passes.get(k) else { return Ok(Vec::new()) };
        let touches = |p| meets(faces, &near, p, tolerance, stop);
        stretches(pass, (0.25 * radius).max(tolerance), radius, tolerance, &touches)
    })?;
    stop.check()?;
    within(part, stack, made, tolerance, stop)
}

/// Where the bottom height held the tool up off the picked faces: the place it stands highest over
/// where it would touch, and the tip's height there touching.
#[derive(Clone, Copy, Debug)]
pub(crate) struct HeldUp {
    pub(crate) at: [f64; 3],
    pub(crate) lowest: f64,
}

/// [`only_picked`] for passes that ride along `floor` where the part is lower. A ball or corner
/// radius touches a sloped face above its tip, so a floor that lies below the face can still hold
/// the tool off it: the stretches where it does, by no more than that radius, are cut as low as the
/// floor lets them, sooner than not at all (SurfCAM row 236, 2026-12-24: two bevels came out empty).
/// With them the worst such place (`across` is from one pass to the next), when the picked faces all
/// lie above the floor: a floor through them is one set to stop there. Its height is the lowest the
/// tool goes on the faces, up to the few degrees over their edge [`crate::steep::Roll`] allows, so a
/// bottom set there finishes them.
#[expect(clippy::type_complexity, reason = "the stretches of each pass, as only_picked gives them")]
pub(crate) fn only_picked_over(
    part: &dyn Surface,
    stack: &Stack,
    passes: Vec<Vec<[f64; 3]>>,
    across: [f64; 2],
    floor: f64,
    tolerance: f64,
    stop: Stop,
) -> Result<(Vec<Vec<Vec<[f64; 3]>>>, Option<HeldUp>), SurfaceError> {
    let corner = stack.pieces.iter().filter(|p| p.part == crate::Part::Flutes).map(|p| p.corner).fold(0.0, f64::max);
    let (Some(faces), true) = (part.picked(), corner > 0.0) else {
        return Ok((only_picked(part, stack, passes, tolerance, stop)?, None));
    };
    let roll = crate::steep::Roll::of(stack, tolerance);
    let near = grown(stack, tolerance);
    let radius = stack.pieces.iter().filter(|p| p.part == crate::Part::Flutes).map(|p| p.radius).fold(0.0, f64::max);
    // The tip's height at `at` resting on a picked face, where that is under the floor. Rolling
    // over the face's sharp edge finishes nothing of it.
    let rests = |at: [f64; 2], stop: Stop| -> Result<Option<f64>, SurfaceError> {
        let Some(z) = part.drop(stack, at[0], at[1], 0.5 * tolerance, stop)?.z.filter(|z| *z <= floor - tolerance) else { return Ok(None) };
        let down = [at[0], at[1], z];
        let off = !meets(faces, &near, down, tolerance, stop)? || roll.map_or(Ok(false), |r| r.rolls(part, stack, down, stop))?;
        Ok(if off { None } else { Some(z) })
    };
    let flag = stop.flag();
    let made = solidcraft_cam_par::try_map(passes.len(), |k| {
        let stop = Stop::quiet(flag);
        let Some(pass) = passes.get(k) else { return Ok((Vec::new(), None)) };
        let worst: std::cell::Cell<Option<HeldUp>> = std::cell::Cell::new(None);
        let touches = |p: [f64; 3]| -> Result<bool, SurfaceError> {
            if meets(faces, &near, p, tolerance, stop)? {
                return Ok(true);
            }
            if p[2] > floor + tolerance {
                return Ok(false);
            }
            let Some(z) = rests([p[0], p[1]], stop)?.filter(|z| *z >= floor - corner - tolerance) else { return Ok(false) };
            if worst.get().is_none_or(|w| z < w.lowest) {
                worst.set(Some(HeldUp { at: p, lowest: z }));
            }
            Ok(true)
        };
        let runs = stretches(pass, (0.25 * radius).max(tolerance), radius, tolerance, &touches)?;
        Ok((runs, worst.get()))
    })?;
    stop.check()?;
    let mut held: Option<HeldUp> = None;
    let mut out = Vec::with_capacity(made.len());
    for (runs, worst) in made {
        if let Some(w) = worst.filter(|w| !runs.is_empty() && held.is_none_or(|h| w.lowest < h.lowest)) {
            held = Some(w);
        }
        out.push(runs);
    }
    let out = within(part, stack, out, tolerance, stop)?;
    if !faces.bounds().is_some_and(|b| b.min[2] >= floor - tolerance) {
        return Ok((out, None));
    }
    // The face's end lies between that pass and the next: how low it goes there.
    if let Some(h) = &mut held {
        for way in [1.0, -1.0] {
            let (mut on, mut off) = (0.0, 1.0);
            for _ in 0..12 {
                let t = 0.5 * (on + off);
                match rests([h.at[0] + way * t * across[0], h.at[1] + way * t * across[1]], stop)? {
                    Some(z) => (on, h.lowest) = (t, h.lowest.min(z)),
                    None => off = t,
                }
            }
        }
    }
    Ok((out, held))
}

/// The stretches of `pass` whose points `touch`, looked at every `step` along it, their ends found
/// within `tolerance`; one apart from the next by no more than `bridge` goes on over it.
fn stretches<E>(
    pass: &[[f64; 3]],
    step: f64,
    bridge: f64,
    tolerance: f64,
    touches: &dyn Fn([f64; 3]) -> Result<bool, E>,
) -> Result<Vec<Vec<[f64; 3]>>, E> {
    let dist = |a: [f64; 3], b: [f64; 3]| (b[0] - a[0]).det_hypot(b[1] - a[1]).det_hypot(b[2] - a[2]);
    let mid = |a: [f64; 3], b: [f64; 3], t: f64| [a[0] + t * (b[0] - a[0]), a[1] + t * (b[1] - a[1]), a[2] + t * (b[2] - a[2])];
    let Some(&first) = pass.first() else { return Ok(Vec::new()) };
    // Runs of points, on and off the faces in turn.
    let mut on = touches(first)?;
    let mut runs: Vec<(bool, Vec<[f64; 3]>)> = vec![(on, vec![first])];
    let mut put = |p: [f64; 3], turn: Option<bool>| {
        if let Some((_, run)) = runs.last_mut()
            && run.last() != Some(&p)
        {
            run.push(p);
        }
        if let Some(on) = turn {
            runs.push((on, vec![p]));
        }
    };
    for w in pass.windows(2) {
        let (a, b) = (w[0], w[1]);
        let n = (dist(a, b) / step).ceil().clamp(1.0, 1e6) as usize;
        let mut from = 0.0;
        for k in 1..=n {
            let t = k as f64 / n as f64;
            let now = touches(mid(a, b, t))?;
            if now != on {
                let (mut lo, mut hi) = (from, t);
                while (hi - lo) * dist(a, b) > tolerance {
                    let m = 0.5 * (lo + hi);
                    if touches(mid(a, b, m))? == on { lo = m } else { hi = m }
                }
                // Cut to the end of what touches.
                put(mid(a, b, if on { hi } else { lo }), Some(now));
                on = now;
            }
            from = t;
        }
        put(b, None);
    }
    // Round a closed pass the last run goes on into the first.
    let closed = pass.len() > 3 && pass.last().is_some_and(|l| dist(*l, first) < 1e-9);
    if closed
        && runs.len() > 1
        && runs.first().map(|r| r.0) == runs.last().map(|r| r.0)
        && let Some((_, last)) = runs.pop()
        && let Some((_, start)) = runs.first_mut()
    {
        let mut joined = last;
        joined.extend(start.iter().skip(1).copied());
        *start = joined;
    }
    let length = |run: &[[f64; 3]]| run.windows(2).map(|w| dist(w[0], w[1])).sum::<f64>();
    let mut out: Vec<Vec<[f64; 3]>> = Vec::new();
    let mut gap: Option<Vec<[f64; 3]>> = None;
    for (on, run) in runs {
        if !on {
            gap = Some(run);
            continue;
        }
        match (gap.take(), out.last_mut()) {
            (Some(over), Some(before)) if length(&over) <= bridge => {
                before.extend(over.into_iter().skip(1));
                before.extend(run.into_iter().skip(1));
            }
            _ => out.push(run),
        }
    }
    out.retain(|r| r.len() >= 2 && length(r) > tolerance);
    Ok(out)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn on(pass: &[[f64; 3]], touch: impl Fn(f64) -> bool) -> Vec<Vec<[f64; 3]>> {
        stretches::<()>(pass, 0.5, 1.0, 0.01, &|p| Ok(touch(p[0]))).unwrap()
    }

    #[test]
    fn a_pass_is_cut_where_it_touches_and_goes_on_over_a_small_gap() {
        let pass = [[0.0, 0.0, 0.0], [10.0, 0.0, 0.0], [20.0, 0.0, 0.0]];
        assert_eq!(on(&pass, |_| true), [pass.to_vec()]);
        assert!(on(&pass, |_| false).is_empty());
        let got = on(&pass, |x| (3.0..6.0).contains(&x) || x > 6.8 && x < 12.0 || x > 15.0);
        assert_eq!(got.len(), 2, "{got:?}");
        let ends = |r: &[[f64; 3]]| (r.first().unwrap()[0], r.last().unwrap()[0]);
        assert!((ends(&got[0]).0 - 3.0).abs() < 0.02 && (ends(&got[0]).1 - 12.0).abs() < 0.02, "{got:?}");
        assert!((ends(&got[1]).0 - 15.0).abs() < 0.02 && ends(&got[1]).1 == 20.0, "{got:?}");
    }

    #[test]
    fn a_closed_pass_cut_open_is_one_run_through_its_start() {
        let ring = [[5.0, 0.0, 0.0], [0.0, 5.0, 0.0], [-5.0, 0.0, 0.0], [0.0, -5.0, 0.0], [5.0, 0.0, 0.0]];
        assert_eq!(on(&ring, |_| true), [ring.to_vec()]);
        let got = on(&ring, |x| x > 0.0);
        assert_eq!(got.len(), 1, "{got:?}");
        assert!(got[0].first().unwrap()[1] < -4.9 && got[0].last().unwrap()[1] > 4.9 && got[0].contains(&[5.0, 0.0, 0.0]), "{got:?}");
    }
}
