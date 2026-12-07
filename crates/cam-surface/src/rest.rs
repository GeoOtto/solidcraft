//! 3D rest finishing (plan `cam-plan/Plan - Contact boundary and 3D rest finishing
//! (2026-12-07).md`, part B; Verify Vera's notes). George, 2026-12-07: rest machining should be
//! "actually useful for 3d finishing"; elsewhere it takes too long, leaves lines, digs in.
//!
//! **What is left.** A finishing pass of the small tool touches the part at a point `q` with the
//! face's normal `n` there (an exact drop, [`search::drop_touching`]). An earlier finishing tool
//! `T` has finished `q` when `T` can touch it: `T`'s corner arc centre put at `q + corner·n` (and
//! the tool's axis the flat's radius in from it), `T` lowered at that axis comes to rest within
//! the tolerance of that placement, so nothing else holds it up. The same exact drop as every
//! other pass, in the earlier operation's own frame (another tilt reads the same way).
//!
//! **Never short.** Anything not proved finished is left: no touch, a drop that did not settle,
//! a point outside the earlier operation's boundary, a face turned away from its axis, more stock
//! left by it than this operation leaves, an earlier operation that was cut short. So the rest
//! passes are a superset of what is really left.
//!
//! **Where the passes go.** The small tool's own passes (steep contours, Blend loops, parallel),
//! each kept only along the stretches that touch left ground, grown along the pass by the
//! stepover so the rest blends in. Every kept stretch is a piece of a pass already followed and
//! proved, so a rest pass can never gouge.

use crate::part::{Frame, Part3d};
use crate::search;
use crate::stack::{Part, Stack};
use crate::{Stop, SurfaceError};

/// An earlier finishing operation in the rest chain.
#[derive(Clone, Debug)]
pub struct Earlier<'a> {
    /// The part as that operation read it, in its own frame.
    pub part: &'a Part3d,
    /// Its tool.
    pub stack: &'a Stack,
    /// Its frame (where its tool's axis is Z).
    pub frame: Frame,
    /// Its boundary, in its frame's XY; ground outside it was not cut by it.
    pub region: Vec<Vec<[f64; 2]>>,
    /// The stock it left on the part (mm).
    pub stock: f64,
    /// False when it was cut short (a gap, a held piece, a failed run): then everything is left,
    /// and a finding says so.
    pub complete: bool,
}

/// What the rest operation reads: the earlier operations, and its own frame and stock.
#[derive(Clone, Debug)]
pub struct Rest<'a> {
    pub earlier: Vec<Earlier<'a>>,
    /// This operation's frame.
    pub frame: Frame,
    /// The stock this operation leaves (mm).
    pub stock: f64,
}

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// A point (`w = 1`) or direction (`w = 0`) from frame `from` into frame `to`.
fn between(from: &Frame, to: &Frame, p: [f64; 3], w: f64) -> [f64; 3] {
    let body = [
        from.origin[0] * w + from.x[0] * p[0] + from.y[0] * p[1] + from.z[0] * p[2],
        from.origin[1] * w + from.x[1] * p[0] + from.y[1] * p[1] + from.z[1] * p[2],
        from.origin[2] * w + from.x[2] * p[0] + from.y[2] * p[1] + from.z[2] * p[2],
    ];
    let h = to.map([body[0], body[1], body[2], w]);
    [h[0], h[1], h[2]]
}

impl Rest<'_> {
    /// Whether any earlier operation could not have left this operation's stock everywhere:
    /// then everything is left.
    pub(crate) fn all_left(&self, tolerance: f64) -> bool {
        self.earlier.is_empty() || self.earlier.iter().any(|e| !e.complete || e.stock > self.stock + tolerance)
    }

    /// Whether the small tool (`stack`) standing over `(x, y)` touches ground no earlier tool
    /// has finished. Unsure answers say yes.
    pub(crate) fn left_at(&self, part: &Part3d, stack: &Stack, x: f64, y: f64, tolerance: f64, stop: Stop) -> Result<bool, SurfaceError> {
        if self.all_left(tolerance) {
            return Ok(true);
        }
        let Some(flutes) = stack.pieces.iter().find(|p| p.part == Part::Flutes) else { return Ok(true) };
        let t = search::drop_touching(part, stack, x, y, tolerance / 16.0, stop)?;
        let (Some(z), Some(q), Some(n)) = (t.drop.z, t.at, t.normal) else { return Ok(true) };
        if !t.drop.settled || t.drop.by != Part::Flutes {
            return Ok(true);
        }
        // The face's normal, turned to the tool (towards the small tool's corner arc centre).
        let (dx, dy) = (q[0] - x, q[1] - y);
        let h = dx.hypot(dy);
        let c = if h > flutes.flat && h > 0.0 { [x + flutes.flat * dx / h, y + flutes.flat * dy / h] } else { [x, y] };
        let towards = [c[0] - q[0], c[1] - q[1], z + flutes.lift + flutes.corner - q[2]];
        let len = dot(n, n).sqrt();
        if !(len > 0.0) {
            return Ok(true);
        }
        let sign = if dot(n, towards) < 0.0 { -1.0 } else { 1.0 };
        let n = [sign * n[0] / len, sign * n[1] / len, sign * n[2] / len];
        for e in &self.earlier {
            if self.finished_by(e, q, n, tolerance, stop)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Whether `e`'s tool can touch the point `q` (normal `n`, both in this frame).
    fn finished_by(&self, e: &Earlier, q: [f64; 3], n: [f64; 3], tolerance: f64, stop: Stop) -> Result<bool, SurfaceError> {
        let Some(t) = e.stack.pieces.iter().find(|p| p.part == Part::Flutes) else { return Ok(false) };
        let q = between(&self.frame, &e.frame, q, 1.0);
        let n = between(&self.frame, &e.frame, n, 0.0);
        // A face turned away from (or square to) the earlier tool's axis: it cannot touch it with
        // its end. (An upright wall is a steep contour's, whose side touch reads below.)
        if n[2] < -1e-9 {
            return Ok(false);
        }
        let c = [q[0] + t.corner * n[0], q[1] + t.corner * n[1], q[2] + t.corner * n[2]];
        let hn = n[0].hypot(n[1]);
        let axis = if hn > 1e-12 { [c[0] - t.flat * n[0] / hn, c[1] - t.flat * n[1] / hn] } else { [c[0], c[1]] };
        if t.corner <= 0.0 && hn > 1e-9 {
            // A flat end touches only flat ground with its end.
            return Ok(false);
        }
        if !e.region.is_empty() && !crate::parallel::inside(&e.region, axis, axis) {
            return Ok(false);
        }
        let tip = c[2] - t.corner - t.lift;
        let d = search::drop(e.part, e.stack, axis[0], axis[1], tolerance / 4.0, stop)?;
        Ok(matches!(d.z, Some(z) if d.settled && z <= tip + tolerance))
    }
}

/// The stretches of a pass (points of proved straight moves) that touch left ground, grown along
/// the pass by `grow`. The pass is sampled every `step` along its moves (the samples lie on the
/// moves, so every stretch kept is still proved). `closed`: the pass is a loop (first point =
/// last); a loop left whole comes back whole. `sure` says where ground is known to be left
/// (deep in the area found first), so those samples are not asked.
#[allow(clippy::too_many_arguments)]
pub(crate) fn left_stretches(
    rest: &Rest,
    part: &Part3d,
    stack: &Stack,
    points: &[[f64; 3]],
    step: f64,
    grow: f64,
    tolerance: f64,
    sure: &dyn Fn([f64; 2]) -> bool,
    stop: Stop,
) -> Result<Vec<Vec<[f64; 3]>>, SurfaceError> {
    if points.len() < 2 {
        return Ok(Vec::new());
    }
    if rest.all_left(tolerance) {
        return Ok(vec![points.to_vec()]);
    }
    // Samples along the pass: every original point, and between them every `step`.
    let mut samples: Vec<[f64; 3]> = vec![points[0]];
    for w in points.windows(2) {
        let (a, b) = (w[0], w[1]);
        let len = (b[0] - a[0]).hypot(b[1] - a[1]);
        let k = (len / step).ceil().max(1.0) as usize;
        for i in 1..=k {
            let t = i as f64 / k as f64;
            samples.push([a[0] + t * (b[0] - a[0]), a[1] + t * (b[1] - a[1]), a[2] + t * (b[2] - a[2])]);
        }
    }
    let mut along = vec![0.0; samples.len()];
    for i in 1..samples.len() {
        along[i] = along[i - 1] + (samples[i][0] - samples[i - 1][0]).hypot(samples[i][1] - samples[i - 1][1]);
    }
    // Asked only every `step` along the pass (a fitted contour carries many close points; the
    // ones between are covered by the growth, which is at least `step`), and at the ends.
    // Those not known already are asked on every core (each answer stands alone).
    let mut left = vec![false; samples.len()];
    let mut ask = Vec::new();
    let mut asked_at = f64::NEG_INFINITY;
    let last = samples.len() - 1;
    for (i, p) in samples.iter().enumerate() {
        if i != last && along[i] - asked_at < step * 0.999 {
            continue;
        }
        asked_at = along[i];
        if sure([p[0], p[1]]) {
            left[i] = true;
        } else {
            ask.push(i);
        }
    }
    let flag = stop.flag();
    let answers = solidcraft_cam_par::try_map(ask.len(), |k| {
        let p = samples[ask[k]];
        rest.left_at(part, stack, p[0], p[1], tolerance, Stop::quiet(flag))
    })?;
    for (k, a) in answers.into_iter().enumerate() {
        left[ask[k]] = a;
    }
    stop.check()?;
    if !left.iter().any(|&l| l) {
        return Ok(Vec::new());
    }
    // Grown along the pass (both ways), and round a loop's join.
    let closed = points.len() > 2 && points.first() == points.last();
    let total = along.last().copied().unwrap_or(0.0);
    // Each sample's distance along the pass to the nearest marked one, both ways (linear).
    let n = samples.len();
    let mut near = vec![f64::INFINITY; n];
    let mut prev = f64::NEG_INFINITY;
    for i in 0..n {
        if left[i] {
            prev = along[i];
        }
        near[i] = along[i] - prev;
    }
    let mut next = f64::INFINITY;
    for i in (0..n).rev() {
        if left[i] {
            next = along[i];
        }
        near[i] = near[i].min(next - along[i]);
    }
    // Round a loop's join: the first and last marks reach across it.
    let (first_mark, last_mark) = (
        (0..n).find(|&i| left[i]).map(|i| along[i]).unwrap_or(f64::INFINITY),
        (0..n).rev().find(|&i| left[i]).map(|i| along[i]).unwrap_or(f64::NEG_INFINITY),
    );
    let keep: Vec<bool> = (0..n)
        .map(|i| {
            near[i] <= grow
                || (closed && (total - along[i] + first_mark <= grow || along[i] + total - last_mark <= grow))
        })
        .collect();
    if keep.iter().all(|&k| k) {
        return Ok(vec![points.to_vec()]);
    }
    let mut out: Vec<Vec<[f64; 3]>> = Vec::new();
    let mut run: Vec<[f64; 3]> = Vec::new();
    for (i, &k) in keep.iter().enumerate() {
        if k {
            run.push(samples[i]);
        } else if !run.is_empty() {
            out.push(std::mem::take(&mut run));
        }
    }
    if !run.is_empty() {
        // A loop's last stretch runs on into its first.
        if closed && keep[0] && !out.is_empty() {
            let first = out.remove(0);
            run.extend(first.into_iter().skip(1));
        }
        out.push(run);
    }
    Ok(out.into_iter().filter(|r| r.len() >= 2).collect())
}
