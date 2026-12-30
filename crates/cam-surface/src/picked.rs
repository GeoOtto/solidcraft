//! Finishing picked faces alone: the whole part still holds the tool off, but only the stretches
//! of a pass where the tool touches a picked face are cut.
//!
//! The picked faces' outline, a tool radius out, bounds the tool, and within it the passes went up
//! the walls round a floor and over the faces beside a bevel.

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
        Some(self.picked)
    }
}

/// Whether passes over `part` are cut on picked faces only.
pub(crate) fn only_some(part: &dyn Surface) -> bool {
    part.picked().is_some()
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

/// Whether the tool at `p` touches a face picked to finish; `true` where none was.
pub(crate) fn on_picked(part: &dyn Surface, stack: &Stack, p: [f64; 3], tolerance: f64, stop: Stop) -> Result<bool, SurfaceError> {
    part.picked().map_or(Ok(true), |faces| meets(faces, &grown(stack, tolerance), p, tolerance, stop))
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
    let Some(faces) = part.picked() else { return Ok(passes.into_iter().map(|p| vec![p]).collect()) };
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
    Ok(made)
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
/// floor lets them, sooner than not at all.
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
