//! How low the part itself comes at a place: what a finish stops at, or a distance under, where
//! the part ends higher on one side than on the other.

use crate::facets::Facets;
use crate::{Stop, SurfaceError};
use solidcraft_math::prelude::*;

/// A finish held to the part's own lower edge at each place, and `past` under it.
#[derive(Clone, Copy, Debug)]
pub struct PastPart<'a> {
    pub part: &'a Facets,
    /// How far under the part's lower edge the tool's tip may go (mm).
    pub past: f64,
    /// The stock left on walls: how far off them a pass that cuts one stands (mm).
    pub off: f64,
}

impl PastPart<'_> {
    /// Whether a tool `reach` wide to each side stands with its tip at `p` no lower than asked:
    /// `false` beside the part altogether, where there is nothing of it to cut.
    pub(crate) fn allows(&self, p: [f64; 3], reach: f64, slack: f64) -> bool {
        lowest_within(self.part, [p[0], p[1]], reach + self.off.max(0.0)).is_some_and(|z| p[2] >= z - self.past - slack)
    }
}

impl PastPart<'_> {
    /// Where the tool's center may go with its tip at `z`: the outline, seen from above, of what of
    /// the part comes that low (or no more than `past` higher), `grow` and the stock on its walls out.
    pub fn outline_at(&self, z: f64, grow: f64, stop: Stop) -> Result<Vec<Vec<[f64; 2]>>, SurfaceError> {
        let Some(low) = self.part.under(z + self.past)? else { return Ok(Vec::new()) };
        crate::silhouette::outline(&low, grow + self.off.max(0.0), stop)
    }

    /// Whether all of the part comes as low as `z` (or no more than `past` higher) as far as a tool of
    /// `radius` beside it can tell: a cut that deep goes past none of it. A chamfer under the part's
    /// edge, or a pocket in its underside, is no side of it that ends higher.
    pub fn all_as_low(&self, z: f64, radius: f64, stop: Stop) -> Result<bool, SurfaceError> {
        let low = self.outline_at(z, radius, stop)?;
        let whole = crate::silhouette::outline(self.part, 0.0, stop)?;
        // Its holes are filled, so what goes round the outline goes round all inside it. Looked at
        // every half radius along it, where the low part's outline can't have come and gone.
        let step = (0.5 * radius).max(LEVEL);
        Ok(whole.iter().all(|lp| {
            lp.iter().zip(lp.iter().cycle().skip(1)).all(|(a, b)| {
                let n = ((b[0] - a[0]).det_hypot(b[1] - a[1]) / step).ceil().max(1.0);
                (0..n as usize).all(|k| {
                    let f = k as f64 / n;
                    let at = [a[0] + f * (b[0] - a[0]), a[1] + f * (b[1] - a[1])];
                    low.iter().any(|lp| crate::outline::inside(lp, at))
                })
            })
        }))
    }

    /// The heights the part's level undersides ask the passes to stop at: where a cut held to the part
    /// ends beside them.
    pub fn stops(&self, stop: Stop) -> Result<Vec<f64>, SurfaceError> {
        let mut out: Vec<f64> = Vec::new();
        let Some(b) = self.part.bounds() else { return Ok(out) };
        self.part.each_near([b.min[0], b.min[1]], [b.max[0], b.max[1]], |t| {
            // A casting has a great many level faces, each looked at against the part over it.
            if stop.check().is_err() {
                return;
            }
            let z = t[0][2];
            if (t[1][2] - z).abs() > LEVEL || (t[2][2] - z).abs() > LEVEL || out.iter().any(|o| (o + self.past - z).abs() <= LEVEL) {
                return;
            }
            let middle = [(t[0][0] + t[1][0] + t[2][0]) / 3.0, (t[0][1] + t[1][1] + t[2][1]) / 3.0];
            if lowest_within(self.part, middle, 0.0).is_some_and(|low| (low - z).abs() <= LEVEL) {
                out.push(z - self.past);
            }
        });
        stop.check()?;
        out.sort_by(f64::total_cmp);
        Ok(out)
    }
}

/// Corners this near in height (mm) stand level.
const LEVEL: f64 = 1e-6;

/// The lowest `part` comes inside the circle of `radius` round `at`, seen from above; `None` with
/// none of it there.
#[must_use]
pub fn lowest_within(part: &Facets, at: [f64; 2], radius: f64) -> Option<f64> {
    let mut low: Option<f64> = None;
    let (lo, hi) = ([at[0] - radius, at[1] - radius], [at[0] + radius, at[1] + radius]);
    part.each_near(lo, hi, |t| {
        let under = t.iter().map(|p| p[2]).fold(f64::INFINITY, f64::min);
        if low.is_none_or(|z| under < z)
            && let Some(z) = lowest_of(t, at, radius)
        {
            low = Some(low.map_or(z, |o| o.min(z)));
        }
    });
    low
}

/// The lowest point of the triangle `t` inside the upright cylinder of `radius` round `at`.
fn lowest_of(t: &[[f64; 3]; 3], at: [f64; 2], radius: f64) -> Option<f64> {
    let mut low: Option<f64> = None;
    let mut take = |z: f64| low = Some(low.map_or(z, |o: f64| o.min(z)));
    // On its edges, each cut to the circle. The height along one runs straight, so its lowest is at
    // an end.
    for k in 0..3 {
        let (p, q) = (t[k], t[(k + 1) % 3]);
        let (d, f) = ([q[0] - p[0], q[1] - p[1]], [p[0] - at[0], p[1] - at[1]]);
        let (a, half, c) = (d[0] * d[0] + d[1] * d[1], f[0] * d[0] + f[1] * d[1], f[0] * f[0] + f[1] * f[1] - radius * radius);
        let (from, to) = if a <= f64::MIN_POSITIVE {
            if c > 0.0 {
                continue;
            }
            (0.0, 1.0)
        } else {
            let under = half * half - a * c;
            if under < 0.0 {
                continue;
            }
            let root = under.sqrt();
            (((-half - root) / a).max(0.0), ((-half + root) / a).min(1.0))
        };
        if from <= to {
            take(p[2] + from * (q[2] - p[2]));
            take(p[2] + to * (q[2] - p[2]));
        }
    }
    // Inside it: straight down its slope from the circle's middle, as far as the circle goes. On a
    // level one the middle itself does.
    let (u, v) = ([t[1][0] - t[0][0], t[1][1] - t[0][1], t[1][2] - t[0][2]], [t[2][0] - t[0][0], t[2][1] - t[0][1], t[2][2] - t[0][2]]);
    let n = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]];
    let across = n[0].det_hypot(n[1]);
    if n[2] != 0.0 {
        let out = if across > 0.0 { radius * n[2].signum() / across } else { 0.0 };
        // The surface rises against the flat part of an upward normal, so it falls along it.
        if let Some(z) = crate::caps::height_at(t, [at[0] + out * n[0], at[1] + out * n[1]]) {
            take(z);
        }
    }
    low
}
