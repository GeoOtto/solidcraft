//! Where a finishing toolpath cuts stock no roughing took: a small tool buried deep breaks, and
//! the program looks like any other.
//!
//! The stock is the stock before the operation, so what the operation's own earlier passes took is
//! counted off: a 3D contour stepping down an unroughed wall takes one step at a time, and is as
//! deep as that step.

use solidcraft_cam_model::{Move, MoveKind, MoveRole};
use solidcraft_math::{Vec3, prelude::*};
use std::collections::{HashMap, VecDeque};

/// The places read together on one core.
const TOGETHER: usize = 256;

/// The closest (mm) two places along a pass are read.
const CLOSEST: f64 = 0.5;

/// The deepest stock a finishing toolpath cuts that no roughing took.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Unroughed {
    /// The tip where it is deepest.
    pub at: [f64; 3],
    /// How far the stock stands over the tip there (mm).
    pub depth: f64,
    /// How long the tool cuts that kind of stock without a break there (mm).
    pub length: f64,
}

/// A place on a pass.
struct Spot {
    at: [f64; 3],
    /// How far along the whole toolpath's cutting it is.
    along: f64,
    /// Which unbroken stretch of cutting it is on.
    stretch: usize,
    /// Whether the stock is read here (the others only say where the tool has been).
    read: bool,
}

/// The deepest place where cutting moves meet stock standing more than `deep` over the tip for
/// longer than the tool's diameter without a break, or `None`. `top(x, y)` is the stock's top
/// before the operation under the middle of a tool of `radius`, `None` where there is none. Only
/// cutting counts: leads, links and ways down do not.
///
/// # Errors
/// What `top` said, where the stock could not be read.
pub fn unroughed<E: Send>(
    moves: &[Move],
    radius: f64,
    deep: f64,
    top: impl Fn(f64, f64) -> Result<Option<f64>, E> + Sync,
) -> Result<Option<Unroughed>, E> {
    if !(radius > 0.0 && radius.is_finite()) {
        return Ok(None);
    }
    let spots = spots(moves, radius);
    let read: Vec<&Spot> = spots.iter().filter(|s| s.read).collect();
    let tops: Vec<Option<f64>> = solidcraft_cam_par::try_map(read.len().div_ceil(TOGETHER), |i| {
        read.iter().skip(i * TOGETHER).take(TOGETHER).map(|s| top(s.at[0], s.at[1])).collect::<Result<Vec<_>, E>>()
    })?
    .concat();

    let side = 0.25 * radius;
    let cell = |p: [f64; 3]| ((p[0] / side).floor() as i64, (p[1] / side).floor() as i64);
    // The lowest the tool has been, and the places it only just came through: those are not yet
    // counted, or every place would be cut already by the move that comes to it.
    let mut been: HashMap<(i64, i64), f64> = HashMap::new();
    let mut just: VecDeque<&Spot> = VecDeque::new();
    let mut tops = tops.into_iter();
    let mut worst: Option<Unroughed> = None;
    // The run of deep stock the tool is in: where it began, and its deepest place.
    let mut run: Option<(f64, usize, Unroughed)> = None;
    for s in &spots {
        while let Some(p) = just.front().copied().filter(|p| p.stretch != s.stretch || s.along - p.along > 2.0 * radius) {
            let low = been.entry(cell(p.at)).or_insert(f64::INFINITY);
            *low = low.min(p.at[2]);
            just.pop_front();
        }
        just.push_back(s);
        if !s.read {
            continue;
        }
        let (i, j) = cell(s.at);
        let own = (-1..=1).flat_map(|a| (-1..=1).map(move |b| (i + a, j + b))).filter_map(|c| been.get(&c).copied()).fold(f64::INFINITY, f64::min);
        let depth = tops.next().flatten().map_or(0.0, |t| t.min(own) - s.at[2]);
        if depth <= deep {
            run = None;
            continue;
        }
        let here = Unroughed { at: s.at, depth, length: 0.0 };
        let (from, stretch, most) = run.filter(|(_, stretch, _)| *stretch == s.stretch).unwrap_or((s.along, s.stretch, here));
        let most = Unroughed { length: s.along - from, ..if depth > most.depth { here } else { most } };
        run = Some((from, stretch, most));
        if most.length > 2.0 * radius && worst.is_none_or(|w| (most.depth, most.length) > (w.depth, w.length)) {
            worst = Some(most);
        }
    }
    Ok(worst)
}

/// The places on `moves`' cutting, close enough together to know where the tool has been.
fn spots(moves: &[Move], radius: f64) -> Vec<Spot> {
    let (step, every) = ((0.25 * radius).max(0.25 * CLOSEST), radius.max(CLOSEST));
    let mut out: Vec<Spot> = Vec::new();
    let (mut along, mut last_read, mut stretch) = (0.0, f64::NEG_INFINITY, 0);
    let mut cutting = false;
    let mut from: Option<[f64; 3]> = None;
    for m in moves.iter().filter(|m| !m.kind.is_marker()) {
        let Some(p) = from.replace(m.to) else { continue };
        let flat = (m.to[0] - p[0]).hypot(m.to[1] - p[1]);
        let cuts = match m.kind {
            MoveKind::Linear => flat > 1e-9,
            MoveKind::Arc { .. } => true,
            _ => false,
        } && matches!(m.role, MoveRole::Cut | MoveRole::Auto);
        if !cuts {
            cutting = false;
            continue;
        }
        if !cutting {
            cutting = true;
            stretch += 1;
            last_read = f64::NEG_INFINITY;
        }
        let (length, place) = way(p, m);
        let n = ((length / step).ceil() as usize).max(1);
        for k in 0..=n {
            let t = k as f64 / n as f64;
            let here = along + t * length;
            // The end of a move is the start of the next.
            if k == 0 && out.last().is_some_and(|s| s.stretch == stretch) {
                continue;
            }
            let read = here - last_read >= every - 1e-9;
            if read {
                last_read = here;
            }
            out.push(Spot { at: place(t), along: here, stretch, read });
        }
        along += length;
    }
    out
}

/// The length of the feed move `m` from `p`, and where it is at each part (0 to 1) of the way.
fn way(p: [f64; 3], m: &Move) -> (f64, Box<dyn Fn(f64) -> [f64; 3]>) {
    let (a, b) = (Vec3::new(p[0], p[1], p[2]), Vec3::new(m.to[0], m.to[1], m.to[2]));
    if let MoveKind::Arc { center, normal, ccw } = m.kind {
        let (c, n) = (Vec3::new(center[0], center[1], center[2]), Vec3::new(normal[0], normal[1], normal[2]));
        let n = n * (if ccw { 1.0 } else { -1.0 } / n.len());
        let (ha, hb) = ((a - c).dot(n), (b - c).dot(n));
        let (u, v) = (a - c - n * ha, b - c - n * hb);
        let mut sweep = u.cross(v).dot(n).atan2(u.dot(v));
        if sweep <= 1e-12 {
            sweep += std::f64::consts::TAU;
        }
        if sweep.is_finite() {
            let w = n.cross(u);
            let place = move |t: f64| {
                let (s, k) = (sweep * t).sin_cos();
                let q = c + u * k + w * s + n * (ha + (hb - ha) * t);
                [q.x, q.y, q.z]
            };
            return ((sweep * u.len()).hypot(hb - ha), Box::new(place));
        }
    }
    let place = move |t: f64| {
        let q = a + (b - a) * t;
        [q.x, q.y, q.z]
    };
    ((b - a).len(), Box::new(place))
}

#[cfg(test)]
mod tests {
    use super::*;

    const INCH: f64 = 25.4;
    /// A .25 ball.
    const R: f64 = 0.125 * INCH;

    fn go(kind: MoveKind, role: MoveRole, to: [f64; 3]) -> Move {
        Move { kind, role, to: to.map(|v| v * INCH), ..Move::arc([0.0; 3], [0.0; 3], [0.0, 0.0, 1.0], true, 500.0, role) }
    }
    fn cut(to: [f64; 3]) -> Move {
        go(MoveKind::Linear, MoveRole::Cut, to)
    }
    /// Passes along X from 0 to `long`, `over` apart, at `z`, each come down to at a rapid.
    fn passes(n: usize, long: f64, over: f64, z: f64) -> Vec<Move> {
        (0..n)
            .flat_map(|i| {
                let y = i as f64 * over;
                [go(MoveKind::Rapid, MoveRole::Link, [0.0, y, 1.0]), go(MoveKind::Linear, MoveRole::Plunge, [0.0, y, z]), cut([long, y, z])]
            })
            .collect()
    }
    fn block(top: f64) -> impl Fn(f64, f64) -> Result<Option<f64>, String> + Sync {
        move |_, _| Ok(Some(top * INCH))
    }

    #[test]
    fn a_floor_no_roughing_reached_is_named_with_its_depth_and_length() {
        let found = unroughed(&passes(20, 2.0, 0.01, -0.5), R, R, block(0.0)).unwrap().unwrap();
        assert!((found.depth - 0.5 * INCH).abs() < 1e-9, "{found:?}");
        // To within the distance between two places read.
        assert!((found.length - 2.0 * INCH).abs() <= R + 1e-9, "{found:?}");
        // The first pass is the buried one: the others only take a step over.
        assert_eq!(found.at[1], 0.0, "{found:?}");
    }

    #[test]
    fn a_roughed_floor_or_no_stock_says_nothing() {
        let moves = passes(20, 2.0, 0.01, -0.5);
        assert_eq!(unroughed(&moves, R, R, block(-0.48)).unwrap(), None);
        assert_eq!(unroughed(&moves, R, R, |_, _| Ok::<_, String>(None)).unwrap(), None);
    }

    #[test]
    fn a_short_piece_of_deep_stock_says_nothing_and_leads_and_ways_down_never_count() {
        // Corner stock .2 long at every level.
        let corner = |x: f64, _| Ok::<_, String>(Some(if (0.9 * INCH..1.1 * INCH).contains(&x) { 0.0 } else { -2.0 * INCH }));
        let levels: Vec<Move> = (1..20).flat_map(|k| passes(1, 2.0, 0.0, -0.05 * f64::from(k))).collect();
        assert_eq!(unroughed(&levels, R, R, corner).unwrap(), None);
        for role in [MoveRole::LeadIn, MoveRole::LeadOut, MoveRole::Link, MoveRole::Ramp, MoveRole::Plunge] {
            let moves = [go(MoveKind::Rapid, MoveRole::Link, [0.0, 0.0, -0.5]), go(MoveKind::Linear, role, [2.0, 0.0, -0.5])];
            assert_eq!(unroughed(&moves, R, R, block(0.0)).unwrap(), None, "{role:?}");
        }
    }

    #[test]
    fn stepping_down_a_wall_is_as_deep_as_one_step() {
        // The whole way round a boss at each level, .02 down each time, then .2.
        let round = |step: f64, n: usize| -> Vec<Move> {
            let mut out = Vec::new();
            for k in 1..=n {
                let z = -step * k as f64;
                out.push(go(MoveKind::Rapid, MoveRole::Link, [1.0, 0.0, z]));
                let kind = MoveKind::Arc { center: [0.0, 0.0, z * INCH], normal: [0.0, 0.0, 1.0], ccw: true };
                out.push(go(kind, MoveRole::Cut, [1.0, 0.0, z]));
            }
            out
        };
        assert_eq!(unroughed(&round(0.02, 25), R, R, block(0.0)).unwrap(), None);
        let found = unroughed(&round(0.2, 3), R, R, block(0.0)).unwrap().unwrap();
        assert!((found.depth - 0.2 * INCH).abs() < 1e-9, "{found:?}");
        assert!((found.length - std::f64::consts::TAU * INCH).abs() <= R + 1e-9, "{found:?}");
    }

    #[test]
    fn stock_that_can_t_be_read_is_an_error_and_the_answer_is_the_same_on_any_number_of_cores() {
        let moves = passes(200, 6.0, 0.01, -0.5);
        let bad = |x: f64, _: f64| if x > 5.0 * INCH { Err("no".to_string()) } else { Ok(None) };
        assert_eq!(unroughed(&moves, R, R, bad).unwrap_err(), "no");
        let one = solidcraft_cam_par::with_threads(1, || unroughed(&moves, R, R, block(0.0)).unwrap());
        assert_eq!(one, solidcraft_cam_par::with_threads(4, || unroughed(&moves, R, R, block(0.0)).unwrap()));
        assert!(one.is_some());
    }
}
