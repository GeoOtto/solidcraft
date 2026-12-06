//! Smoothing: fitted lines and arcs stay within the tolerance of the original path both ways,
//! keep the arc limits, never cross a run's boundary, and leave a refused stretch exactly as it
//! was. Every expected shape is worked out by hand (circles, lines, zigzags).

use solidcraft_cam_model::{Move, MoveKind};
use solidcraft_cam_smooth::{Arc, Guard, MAX_ARC_RADIUS, MIN_ARC_RADIUS, P, SmoothError, smooth};

const Z: P = [0.0, 0.0, 1.0];

struct Yes;
impl Guard for Yes {
    fn line(&self, _: P, _: P) -> bool {
        true
    }
    fn arc(&self, _: P, _: &Arc) -> bool {
        true
    }
}

struct No;
impl Guard for No {
    fn line(&self, _: P, _: P) -> bool {
        false
    }
    fn arc(&self, _: P, _: &Arc) -> bool {
        false
    }
}

/// Refuses any fitted move that passes within `r` (in XY) of `at`.
struct Keep {
    at: [f64; 2],
    r: f64,
}
impl Keep {
    fn near(&self, pts: &[P]) -> bool {
        pts.iter().any(|p| ((p[0] - self.at[0]).powi(2) + (p[1] - self.at[1]).powi(2)).sqrt() < self.r)
    }
}
impl Guard for Keep {
    fn line(&self, a: P, b: P) -> bool {
        let pts: Vec<P> = (0..=1000).map(|k| lerp(a, b, k as f64 / 1000.0)).collect();
        !self.near(&pts)
    }
    fn arc(&self, a: P, arc: &Arc) -> bool {
        !self.near(&arc.points(a, 1.0e-4))
    }
}

fn lerp(a: P, b: P, t: f64) -> P {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t]
}
fn dist(a: P, b: P) -> f64 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}
fn to_segment(p: P, a: P, b: P) -> f64 {
    let d = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
    let l2 = d[0] * d[0] + d[1] * d[1] + d[2] * d[2];
    let t = if l2 > 0.0 { (((p[0] - a[0]) * d[0] + (p[1] - a[1]) * d[1] + (p[2] - a[2]) * d[2]) / l2).clamp(0.0, 1.0) } else { 0.0 };
    dist(p, lerp(a, b, t))
}
fn to_polyline(p: P, pts: &[P]) -> f64 {
    pts.windows(2).map(|w| to_segment(p, w[0], w[1])).fold(f64::INFINITY, f64::min)
}

fn feed(to: P) -> Move {
    Move { kind: MoveKind::Linear, to, axis: Z, feed: 1000.0 }
}
fn lines(pts: &[P]) -> Vec<Move> {
    pts[1..].iter().map(|p| feed(*p)).collect()
}
fn never() -> bool {
    false
}
fn apart_never(_: usize) -> bool {
    false
}

/// Points along each output move (dense), from `start`.
fn along(start: P, moves: &[Move]) -> Vec<P> {
    let mut out = vec![start];
    let mut at = start;
    for m in moves {
        match m.kind {
            MoveKind::Arc { center, normal, ccw } => {
                let arc = Arc { to: m.to, center, normal, ccw };
                // Every arc keeps its radius at both ends.
                assert!((arc.radius(at) - dist(m.to, center)).abs() <= 1.0e-6);
                let r = arc.radius(at);
                assert!((MIN_ARC_RADIUS..=MAX_ARC_RADIUS).contains(&r), "radius {r}");
                let s = arc.sweep(at).unwrap();
                assert!(s.abs() <= std::f64::consts::PI + 1.0e-12, "sweep {s}");
                out.extend(arc.points(at, 1.0e-7));
            }
            _ => {
                for k in 1..=200 {
                    out.push(lerp(at, m.to, k as f64 / 200.0));
                }
            }
        }
        at = m.to;
    }
    out
}

/// Both ways: every point of the smoothed path within `tol` of the original polyline and every
/// original point within `tol` of the smoothed path.
fn assert_within(orig: &[P], start: P, moves: &[Move], tol: f64) {
    let fitted = along(start, moves);
    for p in &fitted {
        let d = to_polyline(*p, orig);
        assert!(d <= tol + 1.0e-9, "fitted point {p:?} is {d} off the original");
    }
    for p in orig {
        let d = to_polyline(*p, &fitted);
        // The dense samples of an arc are chords sagging 1e-7.
        assert!(d <= tol + 1.0e-6, "original point {p:?} is {d} off the fitted path");
    }
    // Ends kept exactly.
    assert_eq!(moves.last().unwrap().to, *orig.last().unwrap());
}

fn circle(r: f64, z: f64, from: f64, to: f64, n: usize) -> Vec<P> {
    (0..=n)
        .map(|k| {
            let t = from + (to - from) * k as f64 / n as f64;
            [r * t.cos(), r * t.sin(), z]
        })
        .collect()
}

#[test]
fn a_sampled_circle_comes_back_as_a_few_arcs_within_the_tolerance() {
    let tol = 0.01;
    // A full turn, 720 chords sagging 10 (1 - cos(pi / 720)) = 1e-4.
    let pts = circle(10.0, -1.0, 0.0, std::f64::consts::TAU, 720);
    let s = smooth(&lines(&pts), Some(pts[0]), tol, &Yes, &apart_never, &never).unwrap();
    let arcs = s.moves.iter().filter(|m| matches!(m.kind, MoveKind::Arc { .. })).count();
    assert!(s.moves.len() <= 4 && arcs >= 2, "{} moves, {arcs} arcs", s.moves.len());
    assert_eq!(s.replaced, 720);
    assert_eq!(s.fitted, s.moves.len());
    for m in &s.moves {
        if let MoveKind::Arc { center, normal, ccw } = m.kind {
            assert!(dist(center, [0.0, 0.0, -1.0]) < 1.0e-6);
            assert_eq!(normal, [0.0, 0.0, 1.0]);
            assert!(ccw, "the circle runs counter-clockwise");
        }
    }
    assert_within(&pts, pts[0], &s.moves, tol);
    // Clockwise too.
    let back: Vec<P> = pts.iter().rev().copied().collect();
    let s = smooth(&lines(&back), Some(back[0]), tol, &Yes, &apart_never, &never).unwrap();
    assert!(s.moves.iter().all(|m| !matches!(m.kind, MoveKind::Arc { ccw: true, .. })));
    assert_within(&back, back[0], &s.moves, tol);
}

#[test]
fn a_sampled_straight_line_comes_back_as_one_line() {
    let pts: Vec<P> = (0..=100).map(|k| [k as f64 * 0.3, k as f64 * 0.1, -2.0 + k as f64 * 0.01]).collect();
    let s = smooth(&lines(&pts), Some(pts[0]), 0.005, &Yes, &apart_never, &never).unwrap();
    assert_eq!(s.moves, vec![feed(pts[100])]);
}

#[test]
fn a_zigzag_coarser_than_the_tolerance_stays_as_it_was() {
    let pts: Vec<P> = (0..=60).map(|k| [k as f64 * 0.2, if k % 2 == 0 { 0.0 } else { 0.1 }, 0.0]).collect();
    let moves = lines(&pts);
    let s = smooth(&moves, Some(pts[0]), 0.01, &Yes, &apart_never, &never).unwrap();
    assert_eq!(s.moves, moves);
    assert_eq!((s.replaced, s.fitted), (0, 0));
}

#[test]
fn a_noisy_curve_is_fitted_within_the_tolerance_both_ways() {
    // A wavy line with small deterministic noise, in XY at a fixed Z.
    let mut seed = 12345u64;
    let mut noise = || {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        ((seed >> 11) as f64 / (1u64 << 53) as f64 - 0.5) * 0.004
    };
    let pts: Vec<P> = (0..=400)
        .map(|k| {
            let x = k as f64 * 0.1;
            [x, 3.0 * (x / 6.0).sin() + noise(), -0.5]
        })
        .collect();
    let tol = 0.01;
    let s = smooth(&lines(&pts), Some(pts[0]), tol, &Yes, &apart_never, &never).unwrap();
    assert!(s.moves.len() < 100, "{} moves", s.moves.len());
    assert_within(&pts, pts[0], &s.moves, tol);
}

#[test]
fn a_pass_over_a_cylinder_gives_an_xz_arc() {
    // A finishing pass along X over a cylinder of radius 20 along Y: the points lie in Y = 5.
    let pts: Vec<P> = (0..=300)
        .map(|k| {
            let t = -1.0 + 2.0 * k as f64 / 300.0;
            [20.0 * t.sin(), 5.0, 20.0 * t.cos() - 20.0]
        })
        .collect();
    let s = smooth(&lines(&pts), Some(pts[0]), 0.005, &Yes, &apart_never, &never).unwrap();
    assert_eq!(s.moves.len(), 1, "{:?}", s.moves);
    let MoveKind::Arc { center, normal, ccw } = s.moves[0].kind else { panic!("not an arc") };
    assert_eq!(normal, [0.0, 1.0, 0.0]);
    assert!(dist(center, [0.0, 5.0, -20.0]) < 1.0e-6);
    // About +Y the plane's axes are (Z, X) (Z x X = Y). The pass runs over the top from -X to +X,
    // its angle atan2(X, Z + 20) going from -1 to 1: counter-clockwise about +Y.
    assert!(ccw);
    assert_within(&pts, pts[0], &s.moves, 0.005);
}

#[test]
fn a_guard_that_says_no_leaves_the_moves_exactly() {
    let pts = circle(10.0, 0.0, 0.0, 3.0, 300);
    let moves = lines(&pts);
    let s = smooth(&moves, Some(pts[0]), 0.01, &No, &apart_never, &never).unwrap();
    assert_eq!(s.moves, moves);
}

#[test]
fn a_refused_stretch_is_kept_exactly_and_the_rest_still_fits() {
    // A straight line 30 long; the guard refuses anything passing near x = 15.
    let pts: Vec<P> = (0..=300).map(|k| [k as f64 * 0.1, 0.0, 0.0]).collect();
    let moves = lines(&pts);
    let guard = Keep { at: [15.0, 0.0], r: 0.35 };
    let s = smooth(&moves, Some(pts[0]), 0.01, &guard, &apart_never, &never).unwrap();
    assert!(s.moves.len() < 60, "{} moves", s.moves.len());
    // Every output move touching the refused zone is an original move, unchanged.
    let mut at = pts[0];
    for m in &s.moves {
        let passes_near = (0..=100).any(|k| (lerp(at, m.to, k as f64 / 100.0)[0] - 15.0).abs() < 0.35);
        if passes_near {
            assert!(moves.contains(m) && (m.to[0] - at[0] - 0.1).abs() < 1.0e-9, "{m:?} from {at:?} was changed");
        }
        at = m.to;
    }
    assert_within(&pts, pts[0], &s.moves, 0.01);
}

#[test]
fn runs_end_at_feed_changes_plunges_rapids_sections_and_the_strategys_marks() {
    let mut moves = Vec::new();
    let line = |x: f64, z: f64| feed([x, 0.0, z]);
    moves.push(Move { kind: MoveKind::Rapid, to: [0.0, 0.0, 5.0], axis: Z, feed: 0.0 });
    moves.push(line(0.0, 0.0)); // along the axis: kept
    for k in 1..=10 {
        moves.push(line(k as f64, 0.0));
    }
    for k in 11..=20 {
        moves.push(Move { feed: 500.0, ..line(k as f64, 0.0) });
    }
    moves.push(Move { kind: MoveKind::Section { name: "finish".into(), finishing: true }, to: [0.0; 3], axis: Z, feed: 0.0 });
    for k in 21..=30 {
        moves.push(Move { feed: 500.0, ..line(k as f64, 0.0) });
    }
    for k in 31..=40 {
        moves.push(Move { feed: 500.0, ..line(k as f64, 0.0) });
    }
    let mark = moves.len() - 10;
    let s = smooth(&moves, None, 0.01, &Yes, &|k| k == mark, &never).unwrap();
    let kinds: Vec<String> = s
        .moves
        .iter()
        .map(|m| match m.kind {
            MoveKind::Rapid => "R".into(),
            MoveKind::Linear => format!("L{}@{}", m.to[0], m.feed),
            MoveKind::Section { .. } => "S".into(),
            _ => "?".into(),
        })
        .collect();
    assert_eq!(kinds, ["R", "L0@1000", "L10@1000", "L20@500", "S", "L30@500", "L40@500"]);
}

#[test]
fn arc_points_keep_the_sag_and_end_exactly() {
    let arc = Arc { to: [0.0, 10.0, 3.0], center: [0.0, 0.0, 3.0], normal: [0.0, 0.0, 1.0], ccw: true };
    let from = [10.0, 0.0, 3.0];
    assert!((arc.sweep(from).unwrap() - std::f64::consts::FRAC_PI_2).abs() < 1.0e-12);
    let pts = arc.points(from, 0.001);
    assert_eq!(*pts.last().unwrap(), arc.to);
    let mut at = from;
    for p in pts {
        let mid = lerp(at, p, 0.5);
        let sag = 10.0 - dist(mid, [0.0, 0.0, 3.0]);
        assert!((-1.0e-12..=0.001 + 1.0e-12).contains(&sag), "sag {sag}");
        at = p;
    }
    // The other way round is three quarters of a turn.
    let cw = Arc { ccw: false, ..arc };
    assert!((cw.sweep(from).unwrap() + 1.5 * std::f64::consts::PI).abs() < 1.0e-12);
    // Seen from -Z, counter-clockwise is clockwise from +Z.
    let flipped = Arc { normal: [0.0, 0.0, -1.0], ccw: true, ..arc };
    assert!((flipped.sweep(from).unwrap() + 1.5 * std::f64::consts::PI).abs() < 1.0e-12);
}

#[test]
fn hostile_values_never_panic_and_bad_tolerances_are_refused() {
    let pts = circle(10.0, 0.0, 0.0, 1.0, 50);
    let moves = lines(&pts);
    for tol in [0.0, -1.0, f64::NAN, f64::INFINITY, 6.0] {
        let r = smooth(&moves, Some(pts[0]), tol, &Yes, &apart_never, &never);
        assert!(matches!(r, Err(SmoothError::Tolerance(t)) if t.to_bits() == tol.to_bits()), "{tol}: {r:?}");
    }
    let mut bad = moves.clone();
    bad[20].to = [f64::NAN, 0.0, 0.0];
    bad[30].axis = [0.0; 3];
    bad[40].feed = f64::INFINITY;
    // An unknown start: the first move is kept, the rest smoothed from its end.
    let s = smooth(&bad, Some([f64::NAN; 3]), 0.01, &Yes, &apart_never, &never).unwrap();
    assert_eq!(s.moves[0], bad[0]);
    let s = smooth(&bad, Some(pts[0]), 0.01, &Yes, &apart_never, &never).unwrap();
    assert!(s.moves.iter().any(|m| m.to[0].is_nan()) && s.moves.contains(&bad[30]) && s.moves.contains(&bad[40]));
    assert!(smooth(&[], None, 0.01, &Yes, &apart_never, &never).unwrap().moves.is_empty());
}

#[test]
fn smoothing_stops_when_cancelled() {
    let pts = circle(10.0, 0.0, 0.0, 3.0, 300);
    let r = smooth(&lines(&pts), Some(pts[0]), 0.01, &Yes, &apart_never, &|| true);
    assert_eq!(r, Err(SmoothError::Cancelled));
}

/// A 4th-axis toolpath carries its tool axis per move with no work plane. Lines whose axes
/// differ are never fitted into one move, and a fitted run keeps its own axis: a sampled circle
/// cut with the tool along +X comes back with every move's axis +X, and where the axis turns
/// halfway the run is split there.
#[test]
fn a_tool_axis_per_move_is_kept_and_never_merged_across() {
    let x: P = [1.0, 0.0, 0.0];
    let y: P = [0.0, 1.0, 0.0];
    let pts = circle(20.0, 5.0, 0.0, std::f64::consts::PI, 360);
    let along = |axis: P, from: usize, to: usize| -> Vec<Move> {
        pts[from..=to].iter().skip(1).map(|p| Move { kind: MoveKind::Linear, to: *p, axis, feed: 1000.0 }).collect()
    };
    let same: Vec<Move> = along(x, 0, 360);
    let s = smooth(&same, Some(pts[0]), 0.01, &Yes, &apart_never, &never).unwrap();
    assert!(s.moves.len() < same.len() && s.moves.iter().all(|m| m.axis == x), "{:?}", s.moves.len());
    let mut turned = along(x, 0, 180);
    turned.extend(along(y, 180, 360));
    let s = smooth(&turned, Some(pts[0]), 0.01, &Yes, &apart_never, &never).unwrap();
    // The move that ends at the turn is the last with +X; every move after it is +Y.
    let k = s.moves.iter().position(|m| m.axis == y).unwrap();
    assert!(s.moves[..k].iter().all(|m| m.axis == x) && s.moves[k..].iter().all(|m| m.axis == y));
    assert!(dist(s.moves[k - 1].to, pts[180]) < 1e-9, "the run is split exactly at the turn");
}
