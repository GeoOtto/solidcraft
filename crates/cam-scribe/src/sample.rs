//! Points along an exact curve, near enough that no chord strays from the curve by more than a
//! tolerance: where the scribe follows. The curve is evaluated by the kernel, never drawn first.

use solidcraft_kernel_api::Curves;
use solidcraft_kernel_api::record::brep::Curve;

use crate::ScribeCurve;

/// Most points one curve is followed through.
const MAX_POINTS: usize = 20_000;
/// How many times every span may be halved.
const MAX_DEPTH: u32 = 14;
/// Spans a curved piece starts with.
const FIRST_SPANS: usize = 8;

fn placed(m: &[[f64; 4]; 4], p: [f64; 3]) -> Option<[f64; 3]> {
    let [a, b, c, t] = m;
    let out = [0usize, 1, 2].map(|r| {
        let at = |col: &[f64; 4]| col.get(r).copied().unwrap_or(f64::NAN);
        at(a) * p[0] + at(b) * p[1] + at(c) * p[2] + at(t)
    });
    out.iter().all(|v| v.is_finite()).then_some(out)
}

/// The points of `curve` at `ts`, placed; `None` when any cannot be had.
fn eval<K: Curves>(kernel: &K, c: &ScribeCurve, ts: &[f64]) -> Option<Vec<[f64; 3]>> {
    let found = kernel.curve_points(&c.curve, ts)?;
    if found.len() != ts.len() {
        return None;
    }
    found.into_iter().map(|p| placed(&c.placement, p?)).collect()
}

/// How far `p` is from the segment `a`-`b`.
fn from_segment(p: [f64; 3], a: [f64; 3], b: [f64; 3]) -> f64 {
    let sub = |x: [f64; 3], y: [f64; 3]| [x[0] - y[0], x[1] - y[1], x[2] - y[2]];
    let dot = |x: [f64; 3], y: [f64; 3]| x[0] * y[0] + x[1] * y[1] + x[2] * y[2];
    let (ab, ap) = (sub(b, a), sub(p, a));
    let len2 = dot(ab, ab);
    let s = if len2 > 0.0 { (dot(ap, ab) / len2).clamp(0.0, 1.0) } else { 0.0 };
    let d = sub(ap, [ab[0] * s, ab[1] * s, ab[2] * s]);
    dot(d, d).sqrt()
}

/// Points along `c` from its start to its end as the file runs it, in the toolpath's frame, no
/// chord further than `chord` (mm) from the curve as far as halving can tell (each span is
/// tested at its quarter, middle and three-quarter points). `None` for a curve the kernel cannot
/// evaluate, a span that is not finite and rising, or a placement that gives no finite point.
pub(crate) fn points<K: Curves>(kernel: &K, c: &ScribeCurve, chord: f64) -> Option<Vec<[f64; 3]>> {
    let [lo, hi] = c.interval;
    if !(lo.is_finite() && hi.is_finite() && lo < hi) {
        return None;
    }
    let even = |n: usize| (0..=n).map(|k| if k == n { hi } else { lo + (hi - lo) * k as f64 / n as f64 }).collect::<Vec<f64>>();
    let (mut ts, straight) = match &c.curve {
        Curve::Line { .. } => (vec![lo, hi], true),
        // A polyline's corners are at the whole numbers of its parameter.
        Curve::Polyline { points } if points.len() <= MAX_POINTS => {
            let mut ts = vec![lo];
            let mut k = lo.floor() + 1.0;
            while k < hi && ts.len() <= MAX_POINTS {
                ts.push(k);
                k += 1.0;
            }
            ts.push(hi);
            (ts, true)
        }
        Curve::Polyline { .. } => return None,
        _ => (even(FIRST_SPANS), false),
    };
    let mut ps = eval(kernel, c, &ts)?;
    if !straight {
        for _ in 0..MAX_DEPTH {
            // Three trial points a span: a span whose middle happens to sit on the chord (an S)
            // is still caught by its quarters.
            let trial: Vec<f64> = ts.windows(2).flat_map(|w| [0.25, 0.5, 0.75].map(|f| w[0] + (w[1] - w[0]) * f)).collect();
            let tried = eval(kernel, c, &trial)?;
            let (mut next_ts, mut next_ps) = (Vec::with_capacity(ts.len() * 2), Vec::with_capacity(ps.len() * 2));
            let mut split = false;
            for (((t, p), q), (trial_t, trial_p)) in ts.iter().zip(&ps).zip(ps.iter().skip(1)).zip(trial.chunks(3).zip(tried.chunks(3))) {
                next_ts.push(*t);
                next_ps.push(*p);
                if trial_p.iter().any(|m| from_segment(*m, *p, *q) > chord)
                    && let (Some(mid_t), Some(mid_p)) = (trial_t.get(1), trial_p.get(1))
                {
                    next_ts.push(*mid_t);
                    next_ps.push(*mid_p);
                    split = true;
                }
            }
            next_ts.extend(ts.last().copied());
            next_ps.extend(ps.last().copied());
            (ts, ps) = (next_ts, next_ps);
            if !split || ts.len() > MAX_POINTS {
                break;
            }
        }
    }
    if !c.forward {
        ps.reverse();
    }
    Some(ps)
}
