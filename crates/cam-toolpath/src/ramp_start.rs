//! Where a ramp or helix starts: just over the stock that really stands there. The strategies ramp
//! down from the operation's own top, a plane over all of it; where the stock under the tool is
//! lower (a step in the part, or a toolpath before it took it down) the turns up there cut air.
//! Here, on the finished moves, they are left out: the tool comes down over the place where the
//! ramp meets the stock, fast to [`LANDING`] over it and fed from there.

use solidcraft_cam_model::{Move, MoveKind, MoveRole};
use solidcraft_math::prelude::*;

use crate::Stop;
use crate::build::LANDING;
use crate::error::ToolpathError;

/// How far (mm) over the stock a ramp starts at least: .02 in.
pub const START_OVER: f64 = 0.508;

/// Two places this close (mm) are one.
const SAME: f64 = 1e-6;

/// The most places looked at in one ramp.
const MOST: usize = 20_000;

/// Whether the tool may stand with its tip at a place, coming there from above: nothing is under or
/// beside it from that height up. The moves are those before the ramp; the last number is how far
/// (mm) all round that place it has to hold. `false` where it isn't known.
pub type Open<'a> = dyn Fn(&[Move], [f64; 3], f64) -> bool + 'a;

/// Leaves out the part of every ramp and helix in `moves` that runs over the stock, for a tool of
/// `radius` fed down at `plunge`. A ramp nothing is known about, or that already starts at the
/// stock, stays as it is; so does one the tool isn't brought to from straight above (its lead or
/// link would no longer meet it).
///
/// # Errors
/// [`ToolpathError::Cancelled`] once `stop` is set.
pub fn ramps_from_stock(moves: &mut Vec<Move>, radius: f64, plunge: f64, open: &Open<'_>, stop: Stop) -> Result<(), ToolpathError> {
    if !(radius.is_finite() && radius > 0.0) || !moves.iter().any(|m| m.role == MoveRole::Ramp) {
        return Ok(());
    }
    let mut out: Vec<Move> = Vec::with_capacity(moves.len());
    let mut k = 0;
    while let Some(m) = moves.get(k) {
        let first = m.role == MoveRole::Ramp && !k.checked_sub(1).and_then(|b| moves.get(b)).is_some_and(|b| b.role == MoveRole::Ramp);
        if first && let Some(over) = above(&out) {
            stop.check()?;
            let ramp = moves.get(k..).unwrap_or_default();
            let ramp = ramp.iter().position(|m| m.role != MoveRole::Ramp).and_then(|n| ramp.get(..n)).unwrap_or(ramp);
            let from = out.last().map_or(m.to, |b| b.to);
            if let Some((left_out, q)) = meets(ramp, from, radius, &|at, beside| open(&out, at, beside)) {
                let way_down = out.get(over).cloned();
                out.truncate(over + 1);
                if let Some(high) = way_down {
                    let rapid = |to: [f64; 3]| Move { to, ..high.clone() };
                    if apart(high.to, q) > SAME {
                        out.push(rapid([q[0], q[1], high.to[2]]));
                    }
                    if high.to[2] > q[2] + LANDING + SAME {
                        out.push(rapid([q[0], q[1], q[2] + LANDING]));
                    }
                    out.push(Move { kind: MoveKind::Linear, to: q, feed: plunge, role: MoveRole::Auto, ..high.clone() });
                }
                k += left_out;
                // The move it starts within goes on from there to its own end.
                while moves.get(k).is_some_and(|m| m.role == MoveRole::Ramp) {
                    out.extend(moves.get(k).cloned());
                    k += 1;
                }
                continue;
            }
        }
        out.push(m.clone());
        k += 1;
    }
    *moves = out;
    Ok(())
}

/// The rapid at the end of `before` that brought the tool over the place it then went straight down
/// to: the first of those over that place. `None` when it didn't come down there from a rapid.
fn above(before: &[Move]) -> Option<usize> {
    let end = before.last()?.to;
    let mut found = None;
    for (i, m) in before.iter().enumerate().rev() {
        let next = before.get(i + 1).map_or(end[2], |n| n.to[2]);
        let straight = matches!(m.kind, MoveKind::Rapid | MoveKind::Linear) && apart(m.to, end) <= SAME && m.to[2] >= next - SAME;
        if !straight {
            break;
        }
        if m.kind == MoveKind::Rapid {
            found = Some(i);
        }
    }
    found
}

/// The last place of `ramp` (from `from`) to which all of it runs clear of the stock and that the tool
/// can be brought over: how many of its moves are left out whole, and the place. `None` when it meets the
/// stock as it starts.
fn meets(ramp: &[Move], from: [f64; 3], radius: f64, open: &dyn Fn([f64; 3], f64) -> bool) -> Option<(usize, [f64; 3])> {
    let step = 0.25 * radius;
    let clear = |p: [f64; 3]| open([p[0], p[1], p[2] - START_OVER], 0.5 * step);
    if !clear(from) {
        return None;
    }
    let mut best = None;
    let mut at = from;
    let mut looked = 0;
    let mut brought = Brought::Anywhere;
    for (i, m) in ramp.iter().enumerate() {
        let way = Way::of(at, m)?;
        brought = brought.with(&way, from, radius);
        let n = (way.length / step).ceil().max(1.0) as usize;
        for j in 1..=n {
            looked += 1;
            let p = if j == n { m.to } else { way.at(j as f64 / n as f64) };
            if looked > MOST || !clear(p) {
                return best;
            }
            // Never at the ramp's foot: the pass there is to be met on the slope.
            let foot = j == n && i + 1 == ramp.len();
            if !foot && from[2] - p[2] > SAME && (brought != Brought::Back || apart(p, from) <= SAME) {
                best = Some((if j == n { i + 1 } else { i }, p));
            }
        }
        at = m.to;
    }
    best
}

/// Where along a ramp the tool can be brought straight across from its start, high up, over nothing the
/// ramp itself didn't go under: a tool higher up is nowhere wider than one lower down.
#[derive(Clone, Copy, PartialEq)]
enum Brought {
    Anywhere,
    /// So far it ran to and fro on one line, in this direction.
    Line([f64; 2]),
    /// Round this center with no core left standing: across it is over what the tool went over.
    Round([f64; 2]),
    /// Only over its start again.
    Back,
}

impl Brought {
    fn with(self, way: &Way, from: [f64; 3], radius: f64) -> Brought {
        match (self, &way.round) {
            (Brought::Anywhere, None) => match way.along() {
                Some(d) => Brought::Line(d),
                None => Brought::Anywhere,
            },
            (Brought::Line(d), None) => {
                let e = [way.to[0] - from[0], way.to[1] - from[1]];
                if (d[0] * e[1] - d[1] * e[0]).abs() <= SAME.max(1e-9 * way.length) { self } else { Brought::Back }
            }
            (Brought::Anywhere, Some(r)) if r.radius <= radius => Brought::Round(r.center),
            (Brought::Round(c), Some(r)) if r.radius <= radius && (c[0] - r.center[0]).abs().max((c[1] - r.center[1]).abs()) <= 1e-4 => self,
            _ => Brought::Back,
        }
    }
}

struct Round {
    center: [f64; 2],
    radius: f64,
    /// The angle it starts at and how far it turns, ccw positive.
    from: f64,
    sweep: f64,
}

/// One move of a ramp, seen from above, falling evenly.
struct Way {
    from: [f64; 3],
    to: [f64; 3],
    length: f64,
    round: Option<Round>,
}

impl Way {
    fn of(from: [f64; 3], m: &Move) -> Option<Way> {
        let to = m.to;
        match &m.kind {
            MoveKind::Linear => Some(Way { from, to, length: apart(from, to), round: None }),
            MoveKind::Arc { center, normal, ccw } if normal[0] == 0.0 && normal[1] == 0.0 => {
                let center = [center[0], center[1]];
                let out = |p: [f64; 3]| [p[0] - center[0], p[1] - center[1]];
                let (a, b) = (out(from), out(to));
                let radius = a[0].det_hypot(a[1]);
                let start = a[1].det_atan2(a[0]);
                let way = if *ccw == (normal[2] > 0.0) { 1.0 } else { -1.0 };
                let mut sweep = (way * (b[1].det_atan2(b[0]) - start)).rem_euclid(std::f64::consts::TAU);
                if sweep < 1e-9 {
                    sweep = std::f64::consts::TAU;
                }
                Some(Way { from, to, length: sweep * radius, round: Some(Round { center, radius, from: start, sweep: way * sweep }) })
            }
            _ => None,
        }
    }

    fn at(&self, t: f64) -> [f64; 3] {
        let on = |k: usize| self.from[k] + (self.to[k] - self.from[k]) * t;
        match &self.round {
            Some(r) => {
                let a = r.from + r.sweep * t;
                [r.center[0] + r.radius * a.det_cos(), r.center[1] + r.radius * a.det_sin(), on(2)]
            }
            None => [on(0), on(1), on(2)],
        }
    }

    /// The direction of a line, unless it goes straight down.
    fn along(&self) -> Option<[f64; 2]> {
        (self.length > SAME).then(|| [(self.to[0] - self.from[0]) / self.length, (self.to[1] - self.from[1]) / self.length])
    }
}

/// How far apart two places are, seen from above.
fn apart(a: [f64; 3], b: [f64; 3]) -> f64 {
    (a[0] - b[0]).det_hypot(a[1] - b[1])
}

#[cfg(test)]
mod tests {
    use super::*;

    const RADIUS: f64 = 6.0;

    fn mv(kind: MoveKind, to: [f64; 3], feed: f64, role: MoveRole) -> Move {
        Move { kind, to, axis: [0.0, 0.0, 1.0], feed, role }
    }

    /// Down over (`r`, 0) to Z 20, then a helix of radius `r` round the zero to Z -5 in half turns that
    /// fall .5 each, and one pass there.
    fn helix(r: f64) -> Vec<Move> {
        let half = |x: f64, z: f64, role| mv(MoveKind::Arc { center: [0.0, 0.0, z], normal: [0.0, 0.0, 1.0], ccw: true }, [x, 0.0, z], 300.0, role);
        let mut moves = vec![
            mv(MoveKind::Rapid, [r, 0.0, 40.0], 0.0, MoveRole::Auto),
            mv(MoveKind::Rapid, [r, 0.0, 30.0], 0.0, MoveRole::Auto),
            mv(MoveKind::Linear, [r, 0.0, 20.0], 100.0, MoveRole::Auto),
        ];
        moves.extend((1..=50).map(|k| half(if k % 2 == 1 { -r } else { r }, 20.0 - 0.5 * f64::from(k), MoveRole::Ramp)));
        moves.push(half(-r, -5.0, MoveRole::Cut));
        moves
    }

    fn over(top: f64) -> impl Fn(&[Move], [f64; 3], f64) -> bool {
        move |_, at, _| at[2] >= top
    }

    #[test]
    fn a_helix_starts_just_over_the_stock_and_keeps_the_rest_of_its_way() {
        let whole = helix(4.0);
        let mut moves = whole.clone();
        ramps_from_stock(&mut moves, RADIUS, 100.0, &over(3.0), Stop::NEVER).unwrap();
        let k = moves.iter().position(|m| m.role == MoveRole::Ramp).unwrap();
        let start = moves[k - 1].to;
        // As low as the .02 in over the stock allows, less the way between two places looked at.
        assert!(start[2] >= 3.0 + START_OVER && start[2] < 3.0 + START_OVER + 0.1, "{start:?}");
        assert!((start[0].hypot(start[1]) - 4.0).abs() < 1e-9, "on the helix: {start:?}");
        // Fast to a tenth of an inch over it, straight down, fed from there.
        let (fast, fed) = (&moves[k - 2], &moves[k - 1]);
        assert_eq!((&fast.kind, fast.to), (&MoveKind::Rapid, [start[0], start[1], start[2] + LANDING]));
        assert_eq!((&fed.kind, fed.feed), (&MoveKind::Linear, 100.0));
        assert_eq!(moves[0], whole[0], "it still comes over at the clearance");
        // From there on, move for move the same.
        let n = moves.len() - k;
        assert_eq!(moves[k..], whole[whole.len() - n..]);
    }

    #[test]
    fn a_ramp_that_starts_at_the_stock_or_over_what_nobody_knows_stays_as_it_is() {
        for open in [over(20.0), over(f64::INFINITY)] {
            let mut moves = helix(4.0);
            ramps_from_stock(&mut moves, RADIUS, 100.0, &open, Stop::NEVER).unwrap();
            assert_eq!(moves, helix(4.0));
        }
        // Nor one a lead comes onto: it would no longer meet the ramp.
        let mut led = helix(4.0);
        led.insert(3, mv(MoveKind::Linear, [4.0, 0.0, 20.0], 300.0, MoveRole::LeadIn));
        led[0].to[1] = -3.0;
        led[1].to[1] = -3.0;
        led[2].to[1] = -3.0;
        let was = led.clone();
        ramps_from_stock(&mut led, RADIUS, 100.0, &over(3.0), Stop::NEVER).unwrap();
        assert_eq!(led, was);
    }

    #[test]
    fn round_a_core_the_tool_only_comes_down_where_it_did() {
        // A ring wider than the tool: straight across it could be over a post nobody asked about.
        let mut moves = helix(9.0);
        ramps_from_stock(&mut moves, RADIUS, 100.0, &over(3.0), Stop::NEVER).unwrap();
        let k = moves.iter().position(|m| m.role == MoveRole::Ramp).unwrap();
        assert!(moves[..k].iter().all(|m| (m.to[0] - 9.0).abs() < 1e-9 && m.to[1].abs() < 1e-9), "{:?}", &moves[..k]);
        assert!(moves[k - 1].to[2] >= 3.0 + START_OVER && moves[k - 1].to[2] < 3.0 + START_OVER + 1.0, "{:?}", moves[k - 1]);
    }

    #[test]
    fn stock_standing_anywhere_on_the_way_ends_what_is_left_out() {
        // A lump up to Z 12 on the far side of the helix only.
        let open = |_: &[Move], at: [f64; 3], _: f64| at[2] >= if at[0] < 0.0 { 12.0 } else { 3.0 };
        let mut moves = helix(4.0);
        ramps_from_stock(&mut moves, RADIUS, 100.0, &open, Stop::NEVER).unwrap();
        let k = moves.iter().position(|m| m.role == MoveRole::Ramp).unwrap();
        assert!(moves[k - 1].to[2] >= 12.0, "{:?}", moves[k - 1]);
    }
}
