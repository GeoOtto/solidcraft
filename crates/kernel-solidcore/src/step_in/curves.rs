//! Points along an imported curve ([`ImportedCurve`]), for drawing it and for measuring to it.

use solidcore_record::brep::Curve;
use solidcraft_kernel_services::brep::eval::CurveEval;

use super::ImportedCurve;

/// Most points one curve is drawn with.
const MAX_POINTS: usize = 4096;
/// How many times a span is halved before it is taken as it is.
const MAX_DEPTH: u32 = 10;

/// Drawing and measuring an imported curve ([`ImportedCurve`], kernel-api's value): solidcore
/// evaluates it.
pub trait ImportedCurvePoints {
    /// The point at parameter `t` of the curve, placed in the import (`None`: the curve has no
    /// point there, or the point is not finite).
    fn point(&self, t: f64) -> Option<[f64; 3]>;
    /// The parameters the curve runs between, in the direction the file runs it.
    fn span(&self) -> [f64; 2];
    /// Points along the curve from its start to its end as the file runs it, placed in the
    /// import, no chord further than `chord` (mm) from the curve where the curve allows it.
    fn points(&self, chord: f64) -> Vec<[f64; 3]>;
    /// `p` placed by the curve's transform.
    fn place(&self, p: [f64; 3]) -> [f64; 3];
}

impl ImportedCurvePoints for ImportedCurve {
    /// The point at parameter `t` of the curve, placed in the import (`None`: the curve has no
    /// point there, or the point is not finite).
    fn point(&self, t: f64) -> Option<[f64; 3]> {
        let p = CurveEval::new(&self.curve).ok()?.point(t)?;
        let p = self.place([p.x, p.y, p.z]);
        p.iter().all(|c| c.is_finite()).then_some(p)
    }

    /// The parameters the curve runs between, in the direction the file runs it.
    fn span(&self) -> [f64; 2] {
        let [a, b] = self.interval;
        if self.forward { [a, b] } else { [b, a] }
    }

    /// Points along the curve from its start to its end as the file runs it, placed in the
    /// import, near enough that no chord is further than `chord` (millimetres) from the curve
    /// where the curve allows it. A straight line is its two ends. Empty when the curve cannot
    /// be evaluated. For display and for seeding exact work, never the curve itself.
    fn points(&self, chord: f64) -> Vec<[f64; 3]> {
        let Ok(eval) = CurveEval::new(&self.curve) else { return Vec::new() };
        let at = |t: f64| eval.point(t).map(|p| self.place([p.x, p.y, p.z])).filter(|p| p.iter().all(|c| c.is_finite()));
        let [from, to] = self.span();
        if !from.is_finite() || !to.is_finite() {
            return Vec::new();
        }
        let chord = if chord.is_finite() { chord.max(1e-6) } else { 1e-2 };
        // The parameters every drawing passes through: a polyline's corners, else an even split
        // fine enough that no turn or inflection hides between two samples.
        let mut stops: Vec<f64> = match &self.curve {
            Curve::Line { .. } => vec![from, to],
            Curve::Polyline { points } => {
                let (lo, hi) = (from.min(to), from.max(to));
                let mut inner: Vec<f64> = (0..points.len().min(MAX_POINTS)).map(|k| k as f64).filter(|k| *k > lo && *k < hi).collect();
                if to < from {
                    inner.reverse();
                }
                let mut all = vec![from];
                all.append(&mut inner);
                all.push(to);
                return all.into_iter().filter_map(at).collect();
            }
            Curve::Spline { points, .. } => even(from, to, (2 * points.len()).clamp(8, 512)),
            Curve::RationalSpline { homogeneous, .. } => even(from, to, (2 * homogeneous.len()).clamp(8, 512)),
            _ => even(from, to, 16),
        };
        stops.dedup();
        let mut out: Vec<[f64; 3]> = Vec::new();
        let mut previous: Option<(f64, [f64; 3])> = None;
        for t in stops {
            let Some(p) = at(t) else { return Vec::new() };
            if let Some((t0, p0)) = previous {
                refine(&at, (t0, p0), (t, p), chord, 0, &mut out);
            } else {
                out.push(p);
            }
            previous = Some((t, p));
        }
        out
    }

    fn place(&self, p: [f64; 3]) -> [f64; 3] {
        let m = &self.transform;
        [0, 1, 2].map(|r| m[0][r] * p[0] + m[1][r] * p[1] + m[2][r] * p[2] + m[3][r])
    }
}

fn even(from: f64, to: f64, n: usize) -> Vec<f64> {
    (0..=n).map(|k| if k == n { to } else { from + (to - from) * k as f64 / n as f64 }).collect()
}

/// Push the points after `a` up to and including `b`, halving while the middle of the span is
/// further than `chord` from the chord.
fn refine(at: &impl Fn(f64) -> Option<[f64; 3]>, a: (f64, [f64; 3]), b: (f64, [f64; 3]), chord: f64, depth: u32, out: &mut Vec<[f64; 3]>) {
    let tm = 0.5 * (a.0 + b.0);
    let mid = at(tm);
    let off = mid.map_or(0.0, |m| distance_to_chord(m, a.1, b.1));
    match mid {
        Some(m) if off > chord && depth < MAX_DEPTH && out.len() < MAX_POINTS => {
            refine(at, a, (tm, m), chord, depth + 1, out);
            refine(at, (tm, m), b, chord, depth + 1, out);
        }
        _ => out.push(b.1),
    }
}

fn distance_to_chord(p: [f64; 3], a: [f64; 3], b: [f64; 3]) -> f64 {
    let sub = |x: [f64; 3], y: [f64; 3]| [x[0] - y[0], x[1] - y[1], x[2] - y[2]];
    let dot = |x: [f64; 3], y: [f64; 3]| x[0] * y[0] + x[1] * y[1] + x[2] * y[2];
    let (ab, ap) = (sub(b, a), sub(p, a));
    let len2 = dot(ab, ab);
    let s = if len2 > 0.0 { (dot(ap, ab) / len2).clamp(0.0, 1.0) } else { 0.0 };
    let d = sub(ap, [ab[0] * s, ab[1] * s, ab[2] * s]);
    dot(d, d).sqrt()
}
