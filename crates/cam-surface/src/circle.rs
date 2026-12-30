//! The smallest circle round points.

/// Points this much outside a circle, for its size, still count as on it.
const ON: f64 = 1e-12;

type P2 = [f64; 2];

fn far(a: P2, b: P2) -> f64 {
    let (x, y) = (a[0] - b[0], a[1] - b[1]);
    (x * x + y * y).sqrt()
}

fn on_two(a: P2, b: P2) -> (P2, f64) {
    let c = [0.5 * (a[0] + b[0]), 0.5 * (a[1] + b[1])];
    (c, far(c, a).max(far(c, b)))
}

/// The circle through three points; `None` when they lie in a line.
fn on_three(a: P2, b: P2, c: P2) -> Option<(P2, f64)> {
    let (u, v) = ([b[0] - a[0], b[1] - a[1]], [c[0] - a[0], c[1] - a[1]]);
    let d = 2.0 * (u[0] * v[1] - u[1] * v[0]);
    let (uu, vv) = (u[0] * u[0] + u[1] * u[1], v[0] * v[0] + v[1] * v[1]);
    let at = [a[0] + (v[1] * uu - u[1] * vv) / d, a[1] + (u[0] * vv - v[0] * uu) / d];
    let r = far(at, a).max(far(at, b)).max(far(at, c));
    (d != 0.0 && r.is_finite()).then_some((at, r))
}

/// The smallest circle holding every one of `points`: its center and radius. `None` for no points, or
/// one that is not a number.
#[must_use]
pub fn smallest_circle(points: &[P2]) -> Option<(P2, f64)> {
    if points.iter().flatten().any(|v| !v.is_finite()) {
        return None;
    }
    let first = *points.first()?;
    // Each point outside the circle so far lies on the new one. Taking the farthest one next, and
    // starting again from the few the circle rests on, needs few rounds for any number of points.
    let mut rests: Vec<P2> = vec![first];
    let mut circle = (first, 0.0);
    // Each round's circle is larger than the last, so this ends; the limit is for rounding alone.
    for _ in 0..1000 {
        let next = points.iter().copied().map(|p| (far(p, circle.0), p)).fold((0.0, first), |a, b| if b.0 > a.0 { b } else { a });
        if next.0 <= circle.1 + ON * (circle.1 + 1.0) {
            break;
        }
        rests.push(next.1);
        let (found, on) = of_few(&rests)?;
        if found.1 <= circle.1 {
            break;
        }
        (circle, rests) = (found, on);
    }
    // Whatever rounding left out is held too.
    let r = points.iter().map(|p| far(*p, circle.0)).fold(circle.1, f64::max);
    Some((circle.0, r))
}

/// The smallest circle round at most a handful of points, and those it rests on.
fn of_few(points: &[P2]) -> Option<((P2, f64), Vec<P2>)> {
    let mut best: Option<((P2, f64), Vec<P2>)> = None;
    let mut offer = |c: (P2, f64), on: Vec<P2>| {
        let holds = points.iter().all(|p| far(*p, c.0) <= c.1 + 1e-9 * (c.1 + 1.0));
        if holds && best.as_ref().is_none_or(|b| c.1 < b.0.1) {
            best = Some((c, on));
        }
    };
    for (i, &a) in points.iter().enumerate() {
        for (j, &b) in points.iter().enumerate().skip(i + 1) {
            offer(on_two(a, b), vec![a, b]);
            for &c in points.iter().skip(j + 1) {
                if let Some(round) = on_three(a, b, c) {
                    offer(round, vec![a, b, c]);
                }
            }
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_smallest_circle_rests_on_two_points_or_three_and_holds_every_one() {
        let near = |got: Option<(P2, f64)>, c: P2, r: f64| {
            let (at, radius) = got.unwrap();
            assert!(far(at, c) < 1e-9 && (radius - r).abs() < 1e-9, "{at:?} {radius}, not {c:?} {r}");
        };
        near(smallest_circle(&[[3.0, 4.0]]), [3.0, 4.0], 0.0);
        near(smallest_circle(&[[0.0, 0.0], [4.0, 0.0], [2.0, 1.0], [2.0, 1.0]]), [2.0, 0.0], 2.0);
        near(smallest_circle(&[[0.0, 0.0], [30.0, 0.0], [30.0, 40.0], [0.0, 40.0]]), [15.0, 20.0], 25.0);
        // In a line, and a triangle with a wide corner: the longest side's own circle.
        near(smallest_circle(&[[0.0, 0.0], [1.0, 1.0], [6.0, 6.0]]), [3.0, 3.0], 18f64.sqrt());
        near(smallest_circle(&[[0.0, 0.0], [10.0, 0.0], [4.0, 1.0]]), [5.0, 0.0], 5.0);
        assert!(smallest_circle(&[]).is_none() && smallest_circle(&[[f64::NAN, 0.0]]).is_none());
        // Scattered ones: held, and never larger than what some two or three of them need.
        let mut seed = 7u64;
        let mut some = || {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            (seed >> 40) as f64 * 1e-5
        };
        for n in 3..40 {
            let points: Vec<P2> = (0..n).map(|_| [some(), some()]).collect();
            let (c, r) = smallest_circle(&points).unwrap();
            assert!(points.iter().all(|p| far(*p, c) <= r));
            let on: Vec<P2> = points.iter().copied().filter(|p| far(*p, c) > r - 1e-7).collect();
            assert!(on.len() >= 2 && (of_few(&on).unwrap().0.1 - r).abs() < 1e-7, "{n}: {on:?} {r}");
        }
    }
}
