//! A face's trim in its (u, v): its loops as rational Bézier pieces, each run the way its loop goes
//! (outer loops counter-clockwise, holes clockwise, seen from the surface's natural normal). Which
//! side of the trim a (u, v) point or rectangle is on is decided on the pieces' control hulls, so
//! an answer is never a guess: a rectangle a trim may cross is reported as crossed.

use crate::bezier::{H, eval, split};

/// One Bézier piece of a trim curve, in (u, v), homogeneous `[u w, v w, w, 0]`.
#[derive(Clone, Debug, PartialEq)]
pub struct TrimPiece {
    pub pts: Vec<H>,
    /// Its control hull's box: `[u_min, v_min, u_max, v_max]`.
    pub hull: [f64; 4],
}

/// Deepest split of a trim piece when deciding a point or a rectangle.
const MAX_SPLIT: u32 = 48;

impl TrimPiece {
    /// The piece with control points `pts` (`None` if a weight is not positive).
    pub fn new(pts: Vec<H>) -> Option<TrimPiece> {
        let mut hull = [f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY];
        for h in &pts {
            if !(h[2] > 0.0) {
                return None;
            }
            let (u, v) = (h[0] / h[2], h[1] / h[2]);
            if !(u.is_finite() && v.is_finite()) {
                return None;
            }
            hull = [hull[0].min(u), hull[1].min(v), hull[2].max(u), hull[3].max(v)];
        }
        (pts.len() >= 2).then_some(TrimPiece { pts, hull })
    }

    fn halves(&self) -> Option<(TrimPiece, TrimPiece)> {
        let (a, b) = split(&self.pts, 0.5);
        Some((TrimPiece::new(a)?, TrimPiece::new(b)?))
    }

    fn end(&self, last: bool) -> [f64; 2] {
        let h = if last { self.pts[self.pts.len() - 1] } else { self.pts[0] };
        [h[0] / h[2], h[1] / h[2]]
    }

    /// The piece reversed.
    pub fn reversed(&self) -> TrimPiece {
        let mut pts = self.pts.clone();
        pts.reverse();
        TrimPiece { pts, hull: self.hull }
    }
}

/// Which side of the trim a rectangle of (u, v) is on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Inside,
    Outside,
    /// A trim may cross it.
    Crossed,
}

fn overlaps(h: &[f64; 4], r: &[f64; 4]) -> bool {
    h[0] <= r[2] && h[2] >= r[0] && h[1] <= r[3] && h[3] >= r[1]
}

/// The pieces of `active` that may meet the rectangle `r` (`[u_min, v_min, u_max, v_max]`), split
/// until each is no larger than the rectangle, so a child rectangle starts from few, small pieces.
pub fn near(active: &[TrimPiece], r: &[f64; 4]) -> Vec<TrimPiece> {
    let size = (r[2] - r[0]).max(r[3] - r[1]);
    let mut out = Vec::new();
    let mut work: Vec<(TrimPiece, u32)> = active.iter().filter(|p| overlaps(&p.hull, r)).map(|p| (p.clone(), 0)).collect();
    while let Some((p, depth)) = work.pop() {
        let ps = (p.hull[2] - p.hull[0]).max(p.hull[3] - p.hull[1]);
        if ps <= size || depth >= MAX_SPLIT {
            out.push(p);
            continue;
        }
        match p.halves() {
            Some((a, b)) => {
                for q in [a, b] {
                    if overlaps(&q.hull, r) {
                        work.push((q, depth + 1));
                    }
                }
            }
            None => out.push(p),
        }
    }
    out
}

/// The winding number of the trim (`pieces`, every loop's pieces in order) round `(u, v)`, or `None`
/// when a piece passes too close to the point to tell.
pub fn winding(pieces: &[TrimPiece], u: f64, v: f64) -> Option<i32> {
    let mut w = 0i32;
    let mut work: Vec<(TrimPiece, u32)> = pieces.iter().map(|p| (p.clone(), 0)).collect();
    while let Some((p, depth)) = work.pop() {
        // A piece wholly above, below or left of the point adds nothing to the ray going right
        // (above or below, both its ends are on one side of the ray's line).
        if p.hull[1] > v || p.hull[3] < v || p.hull[2] < u {
            continue;
        }
        if p.hull[0] > u {
            // Wholly right of the point: its signed crossings of the ray are its ends' sides.
            let above = |q: [f64; 2]| i32::from(q[1] >= v);
            w += above(p.end(true)) - above(p.end(false));
            continue;
        }
        if depth >= MAX_SPLIT {
            return None;
        }
        let (a, b) = p.halves()?;
        work.push((a, depth + 1));
        work.push((b, depth + 1));
    }
    Some(w)
}

/// Where the trim crosses the line at `c` across (v = c, or u = c where not `along_u`): the other
/// parameter at each crossing, in no order, a piece lying on the line giving both its ends.
pub fn crossings(pieces: &[TrimPiece], along_u: bool, c: f64) -> Vec<f64> {
    let (along, across) = if along_u { (0, 1) } else { (1, 0) };
    let mut out = Vec::new();
    let mut work: Vec<(TrimPiece, u32)> = pieces.iter().map(|p| (p.clone(), 0)).collect();
    while let Some((p, depth)) = work.pop() {
        let h = &p.hull;
        if h[across] > c || h[across + 2] < c {
            continue;
        }
        let fine = 1e-13 * (1.0 + c.abs());
        let halves = if depth >= MAX_SPLIT || h[across + 2] - h[across] <= fine || h[along + 2] - h[along] <= fine { None } else { p.halves() };
        match halves {
            Some((a, b)) => work.extend([(a, depth + 1), (b, depth + 1)]),
            None => out.extend([h[along], h[along + 2]]),
        }
    }
    out
}

/// The (u, v) box the trim reaches, `[u_min, v_min, u_max, v_max]`, read at points of it (so never
/// past it).
pub fn reach(pieces: &[TrimPiece]) -> Option<[f64; 4]> {
    const POINTS: usize = 256;
    let mut b = [f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY];
    for p in pieces {
        for k in 0..=POINTS {
            let h = eval(&p.pts, k as f64 / POINTS as f64);
            let (u, v) = (h[0] / h[2], h[1] / h[2]);
            b = [b[0].min(u), b[1].min(v), b[2].max(u), b[3].max(v)];
        }
    }
    b.iter().all(|x| x.is_finite()).then_some(b)
}

/// Which side of the trim the rectangle `r` is on, given the pieces near it ([`near`]) and all
/// the trim's pieces (for the winding at its centre).
pub fn side(near_r: &[TrimPiece], all: &[TrimPiece], r: &[f64; 4]) -> Side {
    if near_r.iter().any(|p| overlaps(&p.hull, r)) {
        return Side::Crossed;
    }
    match winding(all, 0.5 * (r[0] + r[2]), 0.5 * (r[1] + r[3])) {
        Some(0) => Side::Outside,
        Some(_) => Side::Inside,
        None => Side::Crossed,
    }
}
