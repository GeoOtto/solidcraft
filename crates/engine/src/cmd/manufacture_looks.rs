//! Which way a slanted face of a body looks along the tool axis, for the layers the 2.5D
//! toolpaths keep off ([`super::manufacture_toolpath`]): a face that looks one way all over is
//! held by the body's sections at a layer's ends, one that can't be told is taken at its box.

use cad_geom::det::DetMath;
use solidcraft_kernel::{Body, FaceSurface};

use super::manufacture_toolpath::{Frame, arr, dot};

/// How far from its center line (as a part of its radius) a round face may reach past the line
/// where it turns and still count as looking one way: sideways that is less than a millionth of
/// the radius.
const TURNS: f64 = 1e-3;

/// How far a face's normal may lean the other way and still count as looking one way: over an inch
/// of height the wall is off by less than `resolve::ON_PLANE`.
const LEANS: f64 = 1e-6;

/// The most a free-form face's pieces are halved each way to tell how it looks.
const HALVINGS: usize = 3;

/// The most products of a free-form face's control points that are worked out (some hundredths of a
/// second); a face past it is taken at its box.
const MOST_PRODUCTS: usize = 8_000_000;

/// Which way a slanted face looks along the tool axis, all over.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Looks {
    Up,
    Down,
    /// Neither: a wall along the tool axis.
    Upright,
    /// Both ways (a round face), or it can't be told.
    Either,
}

/// How `face` of `body`, lying on `surface` and between the corners `min` and `max` of its box in
/// `frame`, looks along the frame's Z.
pub(super) fn looks_of(body: &Body, face: usize, surface: Option<&FaceSurface>, frame: &Frame, min: [f64; 3], max: [f64; 3]) -> Looks {
    // A free-form face that is only nearly round has no side of its own to go by.
    let own = solidcraft_kernel::face_surface(body, face);
    let up = frame.z;
    let along = match surface {
        Some(FaceSurface::Plane { normal, .. }) => Some(dot(arr(normal.vec()), up)),
        // A cone's own normal leans back from the way it opens, all round by its half angle: one
        // way along `up` while its axis leans less than that.
        Some(FaceSurface::Cone { axis, half_angle, .. }) if own.is_some() => {
            let opens = dot(arr(axis.vec()), up);
            let steady = opens.abs() > half_angle.det_cos() + 1e-6;
            body.face_sense(face).filter(|_| steady).map(|out| if out { -opens } else { opens })
        }
        // A cylinder lying down, a ring lying flat or a ball turns at its middle height.
        Some(FaceSurface::Cylinder { origin, axis, radius }) if own.is_some() && dot(arr(axis.vec()), up).abs() < 1e-9 => {
            over_the_middle(frame.height(*origin), *radius, min, max, body.face_sense(face))
        }
        Some(FaceSurface::Torus { center, axis, minor, .. }) if own.is_some() && dot(arr(axis.vec()), up).abs() > 1.0 - 1e-9 => {
            over_the_middle(frame.height(*center), *minor, min, max, body.face_sense(face))
        }
        Some(FaceSurface::Sphere { center, radius }) if own.is_some() => {
            over_the_middle(frame.height(*center), *radius, min, max, body.face_sense(face))
        }
        _ if own.is_none() => return free_form(body, face, frame, min, max),
        _ => None,
    };
    match along {
        Some(a) if a > 1e-9 => Looks::Up,
        Some(a) if a < -1e-9 => Looks::Down,
        _ => Looks::Either,
    }
}

/// 1 for a round face that looks up all over, -1 for down: its box lies on one side of the height
/// `middle` where it turns. `out` is whether it looks away from its center.
fn over_the_middle(middle: f64, radius: f64, min: [f64; 3], max: [f64; 3], out: Option<bool>) -> Option<f64> {
    let hair = TURNS * radius;
    let over = if min[2] >= middle - hair {
        1.0
    } else if max[2] <= middle + hair {
        -1.0
    } else {
        return None;
    };
    out.map(|out| if out { over } else { -over })
}

/// A control point in the frame: X, Y and Z times the weight, and the weight.
type Point = [f64; 4];

/// One Bezier piece of a surface: `count` control points along u and v, row by row.
struct Piece {
    count: [usize; 2],
    points: Vec<Point>,
}

/// How a free-form face looks, from its surface's control points: which way its normal leans along
/// the tool axis, piece by piece. The parts of the surface that lie outside
/// the face's own box are cut away, so they don't count.
fn free_form(body: &Body, face: usize, frame: &Frame, min: [f64; 3], max: [f64; 3]) -> Looks {
    let Ok(net) = crate::kernel::nets::face_net(body, face, crate::kernel::nets::MAX_NET_POINTS) else { return Looks::Either };
    let Some(same) = net.same_sense else { return Looks::Either };
    let middle = [0, 1, 2].map(|k| (min[k] + max[k]) * 0.5);
    let points: Vec<Point> = net
        .points
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let w = net.weights.as_ref().and_then(|w| w.get(i)).copied().unwrap_or(1.0);
            let p = frame.point_in(*p);
            [(p[0] - middle[0]) * w, (p[1] - middle[1]) * w, (p[2] - middle[2]) * w, w]
        })
        .collect();
    if points.iter().any(|p| p.iter().any(|x| !x.is_finite()) || p[3] <= 0.0) {
        return Looks::Either;
    }
    let half = [0, 1, 2].map(|k| (max[k] - min[k]) * 0.5 + 1e-6);
    let Some(pieces) = pieces_of(&points, net.count, net.degree, &net.knots) else { return Looks::Either };
    let mut left = MOST_PRODUCTS;
    let (mut up, mut down) = (true, true);
    for piece in &pieces {
        if up && !steady(piece, 1.0, half, HALVINGS, &mut left) {
            up = false;
        }
        if down && !steady(piece, -1.0, half, HALVINGS, &mut left) {
            down = false;
        }
        if !up && !down {
            return Looks::Either;
        }
    }
    match (up, down) {
        // Nothing of the surface was found inside the face's box, so nothing was told of it.
        _ if left == MOST_PRODUCTS => Looks::Either,
        (true, true) => Looks::Upright,
        (up, _) if up == same => Looks::Up,
        _ => Looks::Down,
    }
}

/// The Bezier pieces of the surface with these control points; `None` for knots that don't fit
/// them.
fn pieces_of(points: &[Point], count: [usize; 2], degree: [usize; 2], knots: &[Vec<f64>; 2]) -> Option<Vec<Piece>> {
    let [rows, cols] = count;
    let [p, q] = degree;
    if p == 0 || q == 0 || points.len() != rows.checked_mul(cols)? {
        return None;
    }
    let along_u = spans(&knots[0], p, rows)?;
    let along_v = spans(&knots[1], q, cols)?;
    let mut out = Vec::with_capacity(along_u.len() * along_v.len());
    for &s in &along_u {
        // The rows of this span first, each a curve along v.
        let mut strip: Vec<Vec<Point>> = vec![Vec::with_capacity(cols); p + 1];
        for col in 0..cols {
            let held: Vec<Point> = (s - p..=s).map(|i| points.get(i * cols + col).copied()).collect::<Option<_>>()?;
            for (row, at) in strip.iter_mut().zip(bezier(&held, &knots[0], p, s)?) {
                row.push(at);
            }
        }
        for &t in &along_v {
            let mut piece = Vec::with_capacity((p + 1) * (q + 1));
            for row in &strip {
                piece.extend(bezier(row.get(t - q..=t)?, &knots[1], q, t)?);
            }
            out.push(Piece { count: [p + 1, q + 1], points: piece });
        }
    }
    Some(out)
}

/// The knot spans that hold some of the curve: each by its lower knot's index.
fn spans(knots: &[f64], degree: usize, count: usize) -> Option<Vec<usize>> {
    if count <= degree || knots.len() != count + degree + 1 || knots.windows(2).any(|k| k[1] < k[0]) {
        return None;
    }
    let held: Vec<usize> = (degree..count).filter(|i| matches!((knots.get(*i), knots.get(*i + 1)), (Some(a), Some(b)) if b > a)).collect();
    (!held.is_empty()).then_some(held)
}

/// The Bezier control points over the knot span `s` of the B-spline whose control points there are
/// `held` (the last one at index `s`): de Boor's steps with the span's two ends as the parameter,
/// the second one once more for each point.
fn bezier(held: &[Point], knots: &[f64], degree: usize, s: usize) -> Option<Vec<Point>> {
    let (a, b) = (*knots.get(s)?, *knots.get(s + 1)?);
    (0..=degree)
        .map(|k| {
            let mut d = held.to_vec();
            for r in 1..=degree {
                let t = if r <= degree - k { a } else { b };
                for j in (r..=degree).rev() {
                    let i = s - degree + j;
                    let (lo, hi) = (*knots.get(i)?, *knots.get(i + degree + 1 - r)?);
                    let part = (t - lo) / (hi - lo);
                    let (before, here) = (*d.get(j - 1)?, *d.get(j)?);
                    *d.get_mut(j)? = mix(before, here, part);
                }
            }
            d.get(degree).copied()
        })
        .collect()
}

fn mix(a: Point, b: Point, t: f64) -> Point {
    [0, 1, 2, 3].map(|k| a[k] * (1.0 - t) + b[k] * t)
}

/// Whether the piece's natural normal leans to `way` (1 up, -1 down) or not at all, all over the
/// part of it inside the box from `-half` to `half`. It is halved up to `halvings` times each way
/// where its control points alone don't tell.
fn steady(piece: &Piece, way: f64, half: [f64; 3], halvings: usize, left: &mut usize) -> bool {
    // Every point of the piece lies between its control points.
    let outside = (0..3).any(|k| piece.points.iter().all(|p| p[k] > half[k] * p[3]) || piece.points.iter().all(|p| p[k] < -half[k] * p[3]));
    if outside {
        return true;
    }
    match leans_one_way(piece, way, left) {
        Some(true) => return true,
        None => return false,
        Some(false) if halvings == 0 => return false,
        Some(false) => {}
    }
    let Some(halves) = halved(piece, 0) else { return false };
    halves.iter().all(|h| halved(h, 1).is_some_and(|q| q.iter().all(|q| steady(q, way, half, halvings - 1, left))))
}

/// Whether the Z of the piece's normal goes `way` everywhere on it, told by the Bernstein
/// coefficients it is made of (it lies between the least and the most of them); `None` once `left`
/// is spent. With the control points as X, Y and weight, the normal's Z times the weight's third
/// power is the determinant of the surface, its change along u and its change along v: a sum of
/// products of a point, a side along u and a side along v.
fn leans_one_way(piece: &Piece, way: f64, left: &mut usize) -> Option<bool> {
    let [rows, cols] = piece.count;
    let at = |i: usize, j: usize| piece.points.get(i * cols + j).copied();
    let side = |a: Point, b: Point| [0, 1, 2, 3].map(|k| b[k] - a[k]);
    let (over_u, over_v) = (choices(rows - 1), choices(cols - 1));
    let (short_u, short_v) = (choices(rows - 2), choices(cols - 2));
    // Each with its place along u and v and how often it counts.
    let mut points: Vec<(usize, usize, f64, Point)> = Vec::with_capacity(rows * cols);
    let mut us = Vec::with_capacity(rows * cols);
    let mut vs = Vec::with_capacity(rows * cols);
    for i in 0..rows {
        for j in 0..cols {
            let a = at(i, j)?;
            points.push((i, j, over_u.get(i)? * over_v.get(j)?, a));
            if let Some(b) = at(i + 1, j) {
                us.push((i, j, short_u.get(i)? * over_v.get(j)?, side(a, b)));
            }
            if j + 1 < cols {
                vs.push((i, j, over_u.get(i)? * short_v.get(j)?, side(a, at(i, j + 1)?)));
            }
        }
    }
    // With one weight all over, the surface itself drops out of the determinant.
    if us.iter().chain(&vs).all(|(.., s)| s[3].abs() < 1e-12) {
        points = points.first().map(|(.., p)| (0, 0, 1.0, *p)).into_iter().collect();
    }
    *left = left.checked_sub(us.len() * vs.len() * points.len())?;
    let long = |all: &[(usize, usize, f64, Point)]| all.iter().map(|(.., s)| (s[0] * s[0] + s[1] * s[1] + s[2] * s[2]).sqrt()).fold(0.0, f64::max);
    let heavy = points.iter().map(|(.., p)| p[3]).fold(0.0, f64::max);
    let least = -LEANS * long(&us) * long(&vs) * heavy;
    let plain = points.len() == 1;
    let (high_u, high_v) = if plain { (2 * rows - 3, 2 * cols - 3) } else { (3 * rows - 4, 3 * cols - 4) };
    let mut sums = vec![0.0; (high_u + 1) * (high_v + 1)];
    for (ui, uj, un, u) in &us {
        for (vi, vj, vn, v) in &vs {
            let (xy, yw, xw) = (u[0] * v[1] - u[1] * v[0], u[1] * v[3] - u[3] * v[1], u[0] * v[3] - u[3] * v[0]);
            for (pi, pj, pn, p) in &points {
                *sums.get_mut((ui + vi + pi) * (high_v + 1) + uj + vj + pj)? += un * vn * pn * (p[0] * yw - p[1] * xw + p[3] * xy);
            }
        }
    }
    let (of_u, of_v) = (choices(high_u), choices(high_v));
    Some(of_u.iter().zip(sums.chunks(high_v + 1)).all(|(cu, row)| of_v.iter().zip(row).all(|(cv, sum)| way * sum >= least * cu * cv)))
}

/// How many ways there are to choose 0, 1, ... `n` out of `n`.
fn choices(n: usize) -> Vec<f64> {
    let mut out = vec![1.0];
    for k in 0..n {
        out.push(out.last().copied().unwrap_or(1.0) * (n - k) as f64 / (k + 1) as f64);
    }
    out
}

/// The two halves of a piece along u (`axis` 0) or v.
fn halved(piece: &Piece, axis: usize) -> Option<[Piece; 2]> {
    let [rows, cols] = piece.count;
    let (lines, long) = if axis == 0 { (cols, rows) } else { (rows, cols) };
    let index = |line: usize, k: usize| if axis == 0 { k * cols + line } else { line * cols + k };
    let mut low = piece.points.clone();
    let mut high = piece.points.clone();
    for line in 0..lines {
        let mut held: Vec<Point> = (0..long).map(|k| piece.points.get(index(line, k)).copied()).collect::<Option<_>>()?;
        for step in 0..long {
            *low.get_mut(index(line, step))? = *held.first()?;
            *high.get_mut(index(line, long - 1 - step))? = *held.last()?;
            held = held.windows(2).map(|w| mix(w[0], w[1], 0.5)).collect();
        }
    }
    Some([Piece { count: piece.count, points: low }, Piece { count: piece.count, points: high }])
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A curve swept by a quarter round of radius 5 that leaves a wall upright (at height 5) and
    /// ends flat (at height 0), its middle line waving in Y; weights as a true quarter circle has.
    fn fillet(wave: f64) -> Piece {
        let w = std::f64::consts::FRAC_1_SQRT_2;
        let mut points = Vec::new();
        for (x, y) in [(0.0, 0.0), (10.0, wave), (20.0, -wave), (30.0, 0.0)] {
            for (out, z, w) in [(0.0, 5.0, 1.0), (0.0, 0.0, w), (5.0, 0.0, 1.0)] {
                points.push([x * w, (y + out) * w, z * w, w]);
            }
        }
        Piece { count: [4, 3], points }
    }

    fn ways(piece: &Piece) -> [bool; 2] {
        [1.0, -1.0].map(|way| steady(piece, way, [100.0; 3], HALVINGS, &mut MOST_PRODUCTS.clone()))
    }

    #[test]
    fn a_wavy_fillet_looks_one_way_and_a_wavy_wall_neither() {
        assert_eq!(ways(&fillet(0.0)), [true, false]);
        assert_eq!(ways(&fillet(4.0)), [true, false]);
        // Its points in the other order: the same face with its normal turned over.
        let mut turned = fillet(4.0);
        turned.points = turned.points.chunks(3).rev().flatten().copied().collect();
        assert_eq!(ways(&turned), [false, true]);
        // An upright wall along the same line, and a wall that leans out at one end only.
        let wall = |lean: f64| {
            let rows = [(0.0, 0.0, lean), (10.0, 4.0, 0.0), (20.0, -4.0, 0.0), (30.0, 0.0, -lean)];
            Piece { count: [4, 2], points: rows.iter().flat_map(|(x, y, l)| [[*x, *y, 0.0, 1.0], [*x, y + l, 10.0, 1.0]]).collect() }
        };
        assert_eq!(ways(&wall(0.0)), [true, true]);
        assert_eq!(ways(&wall(0.01)), [false, false]);
    }

    #[test]
    fn a_round_ridge_looks_both_ways_unless_the_face_is_only_one_side_of_it() {
        // A half round over Y, from upright through level to upright again; the box holds all of it
        // or the first quarter alone.
        let ridge = Piece {
            count: [2, 5],
            points: [0.0, 20.0]
                .iter()
                .flat_map(|x| [(-5.0, -5.0), (-9.0, 0.0), (0.0, 7.0), (9.0, 0.0), (5.0, -5.0)].map(|(y, z)| [*x, y, z, 1.0]))
                .collect(),
        };
        let look = |half: [f64; 3]| [1.0, -1.0].map(|way| steady(&ridge, way, half, HALVINGS, &mut MOST_PRODUCTS.clone()));
        assert_eq!(look([100.0; 3]), [false, false]);
        assert_ne!(look([100.0, 2.0, 100.0]), [false, false]);
        // Out of products to look at: it can't be told.
        assert!(!steady(&fillet(0.0), 1.0, [100.0; 3], HALVINGS, &mut 10));
    }

    #[test]
    fn a_surface_of_several_spans_is_cut_into_pieces_on_it() {
        // A cubic along u with a knot in the middle, straight along v.
        let line = [(0.0, 0.0), (5.0, 3.0), (15.0, -3.0), (25.0, 3.0), (30.0, 0.0)];
        let points: Vec<Point> = line.iter().flat_map(|(x, y)| [[*x, *y, 0.0, 1.0], [*x, *y, 10.0, 1.0]]).collect();
        let knots = [vec![0.0, 0.0, 0.0, 0.0, 0.5, 1.0, 1.0, 1.0, 1.0], vec![0.0, 0.0, 1.0, 1.0]];
        let pieces = pieces_of(&points, [5, 2], [3, 1], &knots).unwrap();
        assert_eq!(pieces.iter().map(|p| p.count).collect::<Vec<_>>(), [[4, 2]; 2]);
        // They start and end where the line does, and meet at the middle knot.
        assert_eq!(pieces[0].points[..2], points[..2]);
        assert_eq!(pieces[1].points[6..], points[8..]);
        assert_eq!(pieces[0].points[6..], pieces[1].points[..2]);
        assert_eq!(pieces[0].points[6], [15.0, 0.0, 0.0, 1.0]);
        // Knots that don't fit the points.
        assert!(pieces_of(&points, [5, 2], [3, 1], &[vec![0.0; 9], vec![0.0, 0.0, 1.0, 1.0]]).is_none());
        assert!(pieces_of(&points, [5, 2], [2, 1], &knots).is_none());
    }
}
