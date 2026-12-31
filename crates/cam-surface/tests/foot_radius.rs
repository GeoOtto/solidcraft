//! The radius left at the foot of a wall drawn sharp.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use cad_geom::det::DetMath;
use solidcraft_cam_model::{Coolant, Tool, ToolKind};
use solidcraft_cam_surface::facets::Facets;
use solidcraft_cam_surface::foot_radius::{Filled, fill, steps};
use solidcraft_cam_surface::{Stack, Stop, search::Surface};

type T = [[f64; 3]; 3];
const BOUND: f64 = 0.01;

/// A grid of flat pieces at the heights `h` says, with the walls between them: a part made of steps.
/// `x` and `y` are the grid's lines.
fn stepped(x: &[f64], y: &[f64], h: impl Fn(f64, f64) -> f64) -> Vec<T> {
    let mut out = Vec::new();
    let mut quad = |a: [f64; 3], b: [f64; 3], c: [f64; 3], d: [f64; 3]| out.extend([[a, b, c], [a, c, d]]);
    let mid = |v: &[f64], i: usize| 0.5 * (v[i] + v[i + 1]);
    for i in 0..x.len() - 1 {
        for j in 0..y.len() - 1 {
            let z = h(mid(x, i), mid(y, j));
            let (x0, x1, y0, y1) = (x[i], x[i + 1], y[j], y[j + 1]);
            quad([x0, y0, z], [x1, y0, z], [x1, y1, z], [x0, y1, z]);
            if i + 2 < x.len() {
                let w = h(mid(x, i + 1), mid(y, j));
                if w != z {
                    quad([x1, y0, z], [x1, y1, z], [x1, y1, w], [x1, y0, w]);
                }
            }
            if j + 2 < y.len() {
                let w = h(mid(x, i), mid(y, j + 1));
                if w != z {
                    quad([x0, y1, z], [x1, y1, z], [x1, y1, w], [x0, y1, w]);
                }
            }
        }
    }
    out
}

fn with(part: &[T], more: &[T]) -> Facets {
    Facets::new(part.iter().chain(more).map(|t| (*t, 0)), 0.0).unwrap()
}

fn ball(radius: f64) -> Stack {
    Stack::of(&tool(ToolKind::BallEndMill, 2.0 * radius, radius), 0.0).unwrap()
}

fn tool(kind: ToolKind, d: f64, corner: f64) -> Tool {
    Tool {
        id: "t".into(),
        number: 1,
        length_offset: 1,
        diameter_offset: 1,
        kind,
        description: String::new(),
        vendor: None,
        product_id: None,
        diameter: d,
        corner_radius: corner,
        tip_angle: None,
        flute_length: 20.0,
        shoulder_length: 25.0,
        body_length: 40.0,
        overall_length: 75.0,
        shaft_diameter: d,
        neck_diameter: None,
        shaft: Vec::new(),
        taper_angle: None,
        flutes: 2,
        thread_pitch: None,
        thread_teeth: None,
        centre_cutting: None,
        profile_angle: None,
        tip_diameter: None,
        material: None,
        coolant: Coolant::Flood,
        manual_tool_change: false,
        holder: None,
        presets: vec![],
        extra: Default::default(),
        source: None,
    }
}

/// Every place on a grid over the part: the ball of the radius left still goes as low as it did (it
/// touches what is filled, and never more than the bound sooner), and what is filled is all of what
/// it can't reach within `reach` of `foot`.
fn just_what_the_ball_leaves(part: &[T], got: &Filled, radius: f64, places: impl Fn([f64; 2]) -> bool) {
    let (bare, filled) = (with(part, &[]), with(part, &got.facets));
    let ball = ball(radius);
    let (mut most, mut at) = (0.0f64, 0);
    for i in 0..60 {
        for j in 0..60 {
            let p = [-14.77 + 0.5 * f64::from(i), -14.71 + 0.5 * f64::from(j)];
            let low = |f: &Facets| f.drop(&ball, p[0], p[1], 0.001, Stop::NEVER).unwrap().z.unwrap_or(-99.0);
            let (was, now) = (low(&bare), low(&filled));
            if places(p) {
                most = most.max(now - was);
                at += 1;
            }
            assert!(now >= was - 1e-9, "a fill can't lower the tool");
        }
    }
    assert!(at > 100, "{at} places");
    assert!(most <= 3.0 * BOUND, "the ball stands {most} higher on the filled part");
}

/// A block by itself, `half` each way of the middle from `low` up to `high`, its bottom too.
fn block(half: f64, low: f64, high: f64) -> Vec<T> {
    let at = [[-half, -half], [half, -half], [half, half], [-half, half]];
    let mut out: Vec<T> = Vec::new();
    for k in 0..4 {
        let ([x0, y0], [x1, y1]) = (at[k], at[(k + 1) % 4]);
        out.extend([[[x0, y0, low], [x1, y1, low], [x1, y1, high]], [[x0, y0, low], [x1, y1, high], [x0, y0, high]]]);
    }
    for (z, turned) in [(high, false), (low, true)] {
        for [i, j, k] in [[0, 1, 2], [0, 2, 3]] {
            let p = |n: usize| [at[n][0], at[n][1], z];
            out.push(if turned { [p(k), p(j), p(i)] } else { [p(i), p(j), p(k)] });
        }
    }
    out
}

/// Drawn in one piece, as a body of its own standing on the plate (or a hair over or in it), and as one
/// let into it: a floor has no edge where another body stands on it.
#[test]
fn a_ball_rolled_round_a_boss_leaves_its_radius_at_the_foot() {
    let (r, grid) = (3.0, [-20.0, -5.0, 5.0, 20.0]);
    let whole = stepped(&grid, &grid, |x, y| if x.abs() < 5.0 && y.abs() < 5.0 { 8.0 } else { 0.0 });
    let on = |low: f64| stepped(&grid, &grid, |_, _| 0.0).into_iter().chain(block(5.0, low, 8.0)).collect::<Vec<T>>();
    for part in [whole, on(0.0), on(0.02), on(-0.02), on(-3.0)] {
        let got = fill(&part, r, 1e-4, BOUND).unwrap();
        assert_eq!(got.floors, vec![0.0]);
        just_what_the_ball_leaves(&part, &got, r, |_| true);
        let filled = with(&part, &got.facets);
        // Beside a wall, and off a corner of the boss, in every direction: the arc.
        for d in [0.05, 0.4, 1.0, 2.0, 2.7] {
            let want = r - (r * r - (r - d) * (r - d)).sqrt();
            for at in [[5.0 + d, 1.3], [-2.0, -5.0 - d], [5.0 + d * 0.6, 5.0 + d * 0.8], [-5.0 - d * 0.28, 5.0 + d * 0.96]] {
                let z = filled.top_at(at).unwrap();
                assert!(z >= want - 1e-6 && z <= want + 6.0 * BOUND, "{at:?} is {z} high, not {want}");
            }
        }
        assert_eq!(filled.top_at([9.0, 1.0]), Some(0.0));
    }
}

#[test]
fn a_pocket_has_the_radius_all_round_and_a_low_step_only_up_to_its_top() {
    let (r, x) = (2.0, [-20.0, -10.0, 4.0, 10.0, 20.0]);
    // A pocket 9 deep with a step 1 high along one side of its floor.
    let part = stepped(&x, &[-20.0, -10.0, 10.0, 20.0], |x, y| {
        if x.abs() > 10.0 || y.abs() > 10.0 {
            0.0
        } else if x > 4.0 {
            -8.0
        } else {
            -9.0
        }
    });
    let got = fill(&part, r, 1e-4, BOUND).unwrap();
    assert_eq!(got.floors, vec![-9.0, -8.0]);
    just_what_the_ball_leaves(&part, &got, r, |_| true);
    let filled = with(&part, &got.facets);
    // Beside the step no more than the step's own height stands.
    let beside = filled.top_at([3.99, 0.0]).unwrap();
    assert!((beside + 8.0).abs() < 0.05, "{beside}");
    for t in got.facets.iter().flatten().filter(|p| p[1].abs() < 7.0 && p[0] < 6.0 && p[0] > -6.0) {
        assert!(t[2] <= -8.0 + 1e-6, "over the step: {t:?}");
    }
}

#[test]
fn a_narrow_ledge_holds_the_radius_only_as_far_as_it_goes() {
    // A wall up to 10, a ledge 1 wide at 0, and a floor 6 lower.
    let part = stepped(&[-20.0, 0.0, 1.0, 20.0], &[-20.0, 20.0], |x, _| {
        if x < 0.0 {
            10.0
        } else if x < 1.0 {
            0.0
        } else {
            -6.0
        }
    });
    let got = fill(&part, 3.0, 1e-4, BOUND).unwrap();
    assert_eq!(got.floors, vec![-6.0, 0.0]);
    let over = got.facets.iter().flatten().filter(|p| p[2] > -1.0).map(|p| p[0]).fold(f64::MIN, f64::max);
    assert!(over <= 1.0 + 1e-6, "the ledge's radius hangs {over} out");
}

#[test]
fn a_corner_drawn_with_a_radius_keeps_it() {
    // A wall with a 1 mm radius at its foot, drawn as 12 flat sides.
    let mut part: Vec<T> = Vec::new();
    let mut strip = |a: [f64; 2], b: [f64; 2]| {
        let (p, q, r, s) = ([a[0], -10.0, a[1]], [b[0], -10.0, b[1]], [b[0], 10.0, b[1]], [a[0], 10.0, a[1]]);
        part.extend([[p, q, r], [p, r, s]]);
    };
    let arc: Vec<[f64; 2]> =
        (0..=12).map(|k| f64::from(k) * std::f64::consts::FRAC_PI_2 / 12.0).map(|a| [1.0 - a.det_cos(), 1.0 - a.det_sin()]).collect();
    strip([-10.0, 8.0], [0.0, 8.0]);
    strip([0.0, 8.0], arc[0]);
    arc.windows(2).for_each(|w| strip(w[0], w[1]));
    strip([1.0, 0.0], [15.0, 0.0]);
    assert_eq!(fill(&part, 3.0, 1e-4, BOUND).unwrap(), Filled::default());
}

#[test]
fn a_wall_that_leans_a_little_is_met_where_the_ball_meets_it() {
    // 15 degrees off upright.
    let back = 12.0 * 15f64.to_radians().det_tan();
    let (a, b, c) = ([0.0, 0.0], [-back, 12.0], [-back - 5.0, 12.0]);
    let mut part: Vec<T> = Vec::new();
    for (l, h) in [(c, b), (b, a), (a, [20.0, 0.0])] {
        let (p, q, r, s) = ([l[0], -20.0, l[1]], [h[0], -20.0, h[1]], [h[0], 20.0, h[1]], [l[0], 20.0, l[1]]);
        part.extend([[p, q, r], [p, r, s]]);
    }
    let got = fill(&part, 3.0, 1e-4, BOUND).unwrap();
    assert_eq!(got.floors, vec![0.0]);
    just_what_the_ball_leaves(&part, &got, 3.0, |p| p[0] > -3.0);
}

#[test]
fn the_heights_go_up_the_radius_with_no_tall_ridge_left() {
    // .125 asked, a .030 corner: .095 to step up.
    let (radius, corner, ridge) = (3.175, 0.762, 0.1);
    let up = steps(radius, corner, ridge);
    assert!((up.last().unwrap() - (radius - corner)).abs() < 1e-9 && up.len() < 12, "{up:?}");
    assert!(up.windows(2).all(|w| w[0] < w[1]) && up[0] > 0.0);
    // A sharp corner takes more of them, each leaving the same: the step between two, across it.
    let sharp = steps(2.0, 0.0, ridge);
    assert!(sharp.len() > steps(2.0, 0.762, ridge).len(), "{sharp:?}");
    let out = |h: f64| 2.0 - (4.0 - (2.0 - h) * (2.0 - h)).max(0.0).sqrt();
    let left = |low: f64, high: f64| {
        let (across, up) = (out(low) - out(high), high - low);
        across * up / across.det_hypot(up)
    };
    let most = sharp.windows(2).map(|w| left(w[0], w[1])).fold(left(0.0, sharp[0]), f64::max);
    assert!(most <= 1.05 * ridge, "{most} left between {sharp:?}");
    assert!(steps(0.762, 0.762, ridge).is_empty() && steps(0.5, 3.0, ridge).is_empty(), "the tool leaves that much by itself");
}

/// A box from `lo` to `hi`, closed.
fn boxed(lo: [f64; 3], hi: [f64; 3]) -> Vec<T> {
    let c = [0.5 * (lo[0] + hi[0]), 0.5 * (lo[1] + hi[1])];
    let (sx, sy) = (0.5 * (hi[0] - lo[0]), 0.5 * (hi[1] - lo[1]));
    block(1.0, lo[2], hi[2]).into_iter().map(|t| t.map(|p| [c[0] + p[0] * sx, c[1] + p[1] * sy, p[2]])).collect()
}

/// A round hub drawn as a body of its own on a plate, standing on it, let in, and through it.
#[test]
fn a_round_hub_of_its_own_has_the_radius_all_round() {
    let (r, grid) = (3.0, [-20.0, 0.3, 20.0]);
    for low in [0.0, -3.0, -10.0] {
        let n = 96;
        let at = |k: usize| {
            let (s, c) = (std::f64::consts::TAU * (k % n) as f64 / n as f64).det_sin_cos();
            [6.0 * c, 6.0 * s]
        };
        let mut part = stepped(&grid, &grid, |_, _| 0.0);
        for k in 0..n {
            let (p, q) = (at(k), at(k + 1));
            part.push([[p[0], p[1], low], [q[0], q[1], low], [q[0], q[1], 8.0]]);
            part.push([[p[0], p[1], low], [q[0], q[1], 8.0], [p[0], p[1], 8.0]]);
            part.push([[0.0, 0.0, 8.0], [p[0], p[1], 8.0], [q[0], q[1], 8.0]]);
            part.push([[0.0, 0.0, low], [q[0], q[1], low], [p[0], p[1], low]]);
        }
        let got = fill(&part, r, 1e-4, BOUND).unwrap();
        // Not where the ball only just touches the hub: a hair off to the side is much in height there.
        just_what_the_ball_leaves(&part, &got, r, |p| (p[0].hypot(p[1]) - 9.0).abs() > 0.02);
        let filled = with(&part, &got.facets);
        for d in [0.1, 0.4, 1.0, 2.0] {
            let want = r - (r * r - (r - d) * (r - d)).sqrt();
            for a in 0..200 {
                let (s, c) = (f64::from(a) * 0.0314).det_sin_cos();
                let z = filled.top_at([(6.0 + d) * c, (6.0 + d) * s]).unwrap();
                assert!(z >= want - 0.05 && z <= want + 0.08, "low {low}, {d} off at {a}: {z}, not {want}");
            }
        }
    }
}

/// A rib run through a hub, and one hanging past the plate: bodies of their own.
#[test]
fn a_rib_through_a_hub_and_one_past_the_plate_have_the_radius() {
    let (r, grid) = (3.0, [-20.0, 0.3, 20.0]);
    let plate = || stepped(&grid, &grid, |_, _| 0.0);
    let want = r - (r * r - 2.0 * 2.0f64).sqrt();
    let cross: Vec<T> = plate().into_iter().chain(block(5.0, 0.0, 8.0)).chain(boxed([-15.0, -1.5, 0.0], [15.0, 1.5, 6.0])).collect();
    let past: Vec<T> = plate().into_iter().chain(boxed([10.0, -1.5, 0.0], [60.0, 1.5, 6.0])).collect();
    for (name, part, at) in [("through a hub", cross, [10.0, 2.5]), ("past the plate", past, [14.0, 2.5])] {
        let got = fill(&part, r, 1e-4, BOUND).unwrap();
        let z = with(&part, &got.facets).top_at(at).unwrap();
        println!("{name}: {z}, wanted {want}");
        assert!((z - want).abs() < 0.1, "{name}: {z}, not {want}");
    }
}

/// A face mill goes as near a rounded foot as an end mill with the same corner, no nearer and no
/// farther: the stock is cut with that corner too.
#[test]
fn a_face_mill_stands_on_its_own_corner() {
    let grid = [-20.0, -5.0, 5.0, 20.0];
    let part = stepped(&grid, &grid, |x, y| if x.abs() < 5.0 && y.abs() < 5.0 { 8.0 } else { 0.0 });
    let foot = fill(&part, 3.0, 1e-4, BOUND).unwrap();
    let part = with(&part, &foot.facets);
    let of = |kind: ToolKind, corner: f64| Stack::of(&tool(kind, 20.0, corner), 0.0).unwrap();
    let (face, bull, sharp) = (of(ToolKind::FaceMill, 2.0), of(ToolKind::BullNoseEndMill, 2.0), of(ToolKind::FaceMill, 0.0));
    let low = |s: &Stack, x: f64| part.drop(s, x, 0.3, 0.001, Stop::NEVER).unwrap().z.unwrap();
    for x in [15.1, 15.5, 16.0, 17.0, 19.0] {
        assert_eq!(low(&face, x), low(&bull, x), "{x}");
        assert!(low(&sharp, x) >= low(&face, x), "{x}");
    }
    assert!(low(&sharp, 16.0) > low(&face, 16.0) + 0.1);
}
