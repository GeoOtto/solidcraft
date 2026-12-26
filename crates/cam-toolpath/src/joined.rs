//! Runs of very short moves made fewer. A pass takes a corner arc for every side of the pass before
//! it, so one laid over a finely sided outline comes out as thousands of arcs of a degree each, and
//! each change of its feed cuts them up again: on a shop job half the cuts of a level were under .0005 in
//! long (2026-12-26). A control reads only so many moves a second, and stutters
//! where they are too short for the feed.

use cad_values::{Region2, Seg2, Vec2};
use solidcraft_cam_model::{Move, MoveKind, MoveRole};
use solidcraft_cam_smooth::{Arc, Fitted, Guard, fit_run};
use solidcraft_cam_surface::SurfaceError;
use solidcraft_kernel_api::regions::{RegionPlace, Regions};
use solidcraft_math::prelude::*;

use crate::engagement::SegGrid;
use crate::geom2::TOL;
use crate::place::Places;
use crate::{Stop, ToolpathError};

/// A cut this long (mm; .020 in) is long enough as it is.
const SHORT: f64 = 0.508;

/// A feed is held for at least this long (mm; .010 in).
const HELD: f64 = 0.254;

/// How far a joined pass may stray, of the load: over the pass before it, the bite changes by no
/// more than twice that.
const LOAD_SHARE: f64 = 0.03;

/// The same, of the toolpath's tolerance.
const TOLERANCE_SHARE: f64 = 0.125;

/// Part of the straying that goes to reading an arc as chords.
const CHORD_SHARE: f64 = 0.1;

/// How far (mm) passes at a load of `ae` may stray where they are joined.
pub(crate) fn straying(tolerance: f64, ae: f64) -> f64 {
    (TOLERANCE_SHARE * tolerance).min(LOAD_SHARE * ae)
}

/// `moves` with each run of cuts shorter than [`SHORT`] at one height made of as few lines and arcs as
/// stay within `off` of it, both ways. Each feed is held for [`HELD`] at least, at the
/// slowest of what it covers. The tool's center stays in `area`: a
/// stretch that can't be joined without leaving it is left as it is. Every other move is as it was,
/// and so are the ends of a run.
///
/// # Errors
/// Stopped.
pub(crate) fn joined<K: Regions + Sync>(kernel: &K, moves: Vec<Move>, area: &[Region2], off: f64, stop: Stop) -> Result<Vec<Move>, ToolpathError> {
    if !(off > TOL && off < LOOK) {
        return Ok(moves);
    }
    let mut edges = SegGrid::new(LOOK);
    area.iter().flat_map(Region2::loops).flat_map(|l| &l.segs).for_each(|s| edges.push(*s));
    let inside = Inside { kernel, places: area.iter().map(Places::new).collect(), edges };
    // Each run: its first move, and the way through it.
    let mut runs: Vec<(usize, Vec<Seg2>)> = Vec::new();
    let mut at: Option<[f64; 3]> = None;
    let mut open = false;
    for (i, m) in moves.iter().enumerate() {
        if m.kind.is_marker() {
            open = false;
            continue;
        }
        let from = at.replace(m.to);
        let short = from.and_then(|p| cut_of(p, m)).filter(|s| s.length() < SHORT);
        match (short, runs.last_mut()) {
            (Some(s), Some((_, run))) if open && moves[i - 1].axis == m.axis => run.push(s),
            (Some(s), _) => runs.push((i, vec![s])),
            _ => {}
        }
        open = short.is_some();
    }
    runs.retain(|(_, run)| run.len() > 1);
    let made = solidcraft_cam_par::try_map(runs.len(), |k| {
        let (first, run) = &runs[k];
        one_run(&moves[*first..first + run.len()], run, &Within(&inside, off), stop)
    })?;
    let mut out = Vec::with_capacity(moves.len());
    let mut next = 0;
    for ((first, run), made) in runs.iter().zip(made) {
        out.extend_from_slice(&moves[next..*first]);
        out.extend(made);
        next = first + run.len();
    }
    out.extend_from_slice(&moves[next..]);
    Ok(out)
}

/// The `joined` moves of the level at `z` where `prove` holds for them, else those they were joined
/// from: a joined pass a hair over a wall costs no level.
///
/// # Errors
/// Neither is proved, or the proof failed for another reason.
pub(crate) fn proved(
    joined: Vec<Move>,
    as_made: Vec<Move>,
    z: f64,
    prove: impl Fn(&[Move]) -> Result<(), SurfaceError>,
) -> Result<Vec<Move>, SurfaceError> {
    match prove(&joined) {
        Ok(()) => Ok(joined),
        Err(SurfaceError::Unsafe { x, y, .. }) if joined != as_made => {
            log::warn!("joined short cuts not proved at height {z:.4} mm, near {x:.3}, {y:.3}: the level is kept as it was before");
            prove(&as_made).map(|()| as_made)
        }
        Err(e) => Err(e),
    }
}

/// The level cut `m` makes from `p`, a line or an arc about the tool's axis.
fn cut_of(p: [f64; 3], m: &Move) -> Option<Seg2> {
    if m.role != MoveRole::Cut || p[2] != m.to[2] || m.axis != [0.0, 0.0, 1.0] {
        return None;
    }
    let (a, b) = (Vec2::new(p[0], p[1]), Vec2::new(m.to[0], m.to[1]));
    match m.kind {
        MoveKind::Linear => Some(Seg2::Line { a, b }),
        MoveKind::Arc { center, normal, ccw } if normal[0] == 0.0 && normal[1] == 0.0 => arc_of(p, &Arc { to: m.to, center, normal, ccw }),
        _ => None,
    }
}

/// `arc` from `p`, seen down the tool's axis.
fn arc_of(p: [f64; 3], arc: &Arc) -> Option<Seg2> {
    let (a, center) = (Vec2::new(p[0], p[1]), Vec2::new(arc.center[0], arc.center[1]));
    Some(Seg2::Arc { center, radius: a.dist(center), start: (a - center).angle(), sweep: arc.sweep(p)? })
}

/// The run `moves` make along `segs`, joined.
fn one_run<K: Regions>(moves: &[Move], segs: &[Seg2], guard: &Within<'_, K>, stop: Stop) -> Result<Vec<Move>, ToolpathError> {
    let off = guard.1;
    let feeds = steady(moves, segs);
    let mut out = Vec::with_capacity(moves.len());
    let mut i = 0;
    while i < moves.len() {
        stop.check()?;
        let mut n = i + 1;
        while n < moves.len() && feeds[n] == feeds[i] {
            n += 1;
        }
        let z = moves[i].to[2];
        // The way as points.
        let start = segs[i].start();
        let mut way = vec![[start.x, start.y, z]];
        for (k, s) in segs.iter().enumerate().take(n).skip(i) {
            let steps = chords(s, CHORD_SHARE * off);
            for j in 1..steps {
                let p = s.point_at(j as f64 / steps as f64);
                way.push([p.x, p.y, z]);
            }
            way.push(moves[k].to);
        }
        let fitted = fit_run(&way, (1.0 - CHORD_SHARE) * off, guard, &|| stop.check().is_err()).map_err(|_| ToolpathError::Cancelled)?;
        let mut made = Vec::with_capacity(fitted.len());
        // A chord kept of an arc may leave the area where the arc does not.
        let mut holds = true;
        let mut from = way[0];
        for f in fitted {
            let (kind, to) = match f {
                Fitted::Kept(p) => {
                    holds &= guard.line(from, way[p]);
                    (MoveKind::Linear, way[p])
                }
                Fitted::Line(to) => (MoveKind::Linear, to),
                Fitted::Arc(a) => (MoveKind::Arc { center: a.center, normal: a.normal, ccw: a.ccw }, a.to),
            };
            from = to;
            made.push(Move { kind, to, feed: feeds[i], ..moves[i].clone() });
        }
        // Where nothing is gained the pass is left as it was made.
        if holds && made.len() < n - i {
            out.extend(made);
        } else {
            out.extend((i..n).map(|k| Move { feed: feeds[k], ..moves[k].clone() }));
        }
        i = n;
    }
    Ok(out)
}

/// How many chords an arc is read as, each within `sag` of it.
fn chords(s: &Seg2, sag: f64) -> usize {
    match *s {
        Seg2::Arc { radius, sweep, .. } if radius > sag => (sweep.abs() / (8.0 * sag / radius).sqrt()).ceil().clamp(1.0, 4096.0) as usize,
        _ => 1,
    }
}

/// The feeds of a run's `moves`: each held for [`HELD`] at least, at the slowest of what it covers.
/// The run's last may be shorter.
fn steady(moves: &[Move], segs: &[Seg2]) -> Vec<f64> {
    let mut feeds: Vec<f64> = moves.iter().map(|m| m.feed).collect();
    let mut i = 0;
    while i < feeds.len() {
        let (mut n, mut long, mut least) = (i, 0.0, feeds[i]);
        while n < feeds.len() && (long < HELD || feeds[n] == least) {
            least = least.min(feeds[n]);
            long += segs[n].length();
            n += 1;
        }
        feeds[i..n].fill(least);
        i = n;
    }
    feeds
}

/// Where the tool's center may be, asked of each fit: all along it, no place is outside.
struct Inside<'a, K> {
    kernel: &'a K,
    places: Vec<Places<'a>>,
    edges: SegGrid,
}

impl<K: Regions> Inside<'_, K> {
    fn way(&self, s: &Seg2, off: f64) -> bool {
        let long = s.length();
        let mut along = 0.0;
        loop {
            let p = s.point_at(if long > 0.0 { (along / long).min(1.0) } else { 1.0 });
            // Its two ends are the pass's own.
            let room = self.room(p);
            if along > 0.0 && along < long && room < off && !self.holds(p, room) {
                return false;
            }
            if along >= long {
                return true;
            }
            along += room.max(0.25 * off);
        }
    }

    /// How far `p` is from the edge, up to [`LOOK`].
    fn room(&self, p: Vec2) -> f64 {
        self.edges.near(p, LOOK).iter().map(|e| e.distance_to(p)).fold(LOOK, f64::min)
    }

    fn holds(&self, p: Vec2, room: f64) -> bool {
        room <= TOL || self.places.iter().any(|g| matches!(g.place(self.kernel, p), Ok(RegionPlace::Inside | RegionPlace::Boundary)))
    }
}

/// [`Inside`], for passes that may stray by `off`.
struct Within<'a, K>(&'a Inside<'a, K>, f64);

impl<K: Regions> Guard for Within<'_, K> {
    fn line(&self, from: [f64; 3], to: [f64; 3]) -> bool {
        self.0.way(&Seg2::Line { a: Vec2::new(from[0], from[1]), b: Vec2::new(to[0], to[1]) }, self.1)
    }

    fn arc(&self, from: [f64; 3], arc: &Arc) -> bool {
        arc_of(from, arc).is_some_and(|s| self.0.way(&s, self.1))
    }
}

/// How far (mm) round a place the edge is looked for at once.
const LOOK: f64 = 1.0;

#[cfg(test)]
mod tests {
    use cad_values::Loop2;
    use solidcraft_kernel::backend::Solidcore;

    use super::*;

    const OFF: f64 = 0.005;

    /// A pass out from the center in arcs of a degree, its feed slowed every 40th of them, from a
    /// radius of `r` mm to `2.0 / 360.0` mm more a degree.
    fn degrees(r: f64, n: usize) -> Vec<Move> {
        let at = |i: usize| {
            let a = (i as f64).to_radians();
            Vec2::new(a.det_cos(), a.det_sin()) * (r + i as f64 * 2.0 / 360.0)
        };
        let first = at(0);
        let mut moves =
            vec![Move { kind: MoveKind::Linear, to: [first.x, first.y, -3.0], axis: [0.0, 0.0, 1.0], feed: 300.0, role: MoveRole::Plunge }];
        for i in 1..=n {
            let to = at(i);
            let kind = MoveKind::Linear;
            moves.push(Move {
                kind,
                to: [to.x, to.y, -3.0],
                axis: [0.0, 0.0, 1.0],
                feed: if i % 40 == 0 { 600.0 } else { 1500.0 },
                role: MoveRole::Cut,
            });
        }
        moves
    }

    fn unsafe_there() -> SurfaceError {
        SurfaceError::Unsafe { x: 0.0, y: 0.0, z: -3.0, why: "a wall" }
    }

    fn cuts(moves: &[Move]) -> Vec<Seg2> {
        moves.windows(2).filter_map(|w| cut_of(w[0].to, &w[1])).collect()
    }

    /// The farthest a place on `a` is from every side of `b`.
    fn astray(a: &[Seg2], b: &[Seg2]) -> f64 {
        let places = a.iter().flat_map(|s| (0..=8).map(|k| s.point_at(f64::from(k) / 8.0)));
        places.map(|p| b.iter().map(|s| s.distance_to(p)).fold(f64::INFINITY, f64::min)).fold(0.0, f64::max)
    }

    #[test]
    fn a_pass_of_very_short_cuts_comes_out_as_few_that_stay_by_it() {
        let moves = degrees(5.0, 720);
        let area = [Region2 { outer: Loop2::circle(Vec2::ZERO, 30.0), holes: Vec::new() }];
        let made = joined(&Solidcore, moves.clone(), &area, OFF, Stop::NEVER).expect("joined");
        assert!(made.len() * 4 < moves.len(), "{} of {}", made.len(), moves.len());
        assert_eq!((made[0].to, made[made.len() - 1].to), (moves[0].to, moves[moves.len() - 1].to));
        let (was, is) = (cuts(&moves), cuts(&made));
        assert_eq!(is.len(), made.len() - 1, "every move but the plunge is a cut");
        assert!(astray(&is, &was) <= OFF + TOL && astray(&was, &is) <= OFF + TOL, "{} {}", astray(&is, &was), astray(&was, &is));
        // No place is cut quicker than it was, and a feed lasts.
        for (m, s) in made[1..].iter().zip(&is) {
            let p = s.point_at(0.5);
            let slowest =
                moves[1..].iter().zip(&was).filter(|(_, w)| w.distance_to(p) < 2.0 * OFF).map(|(w, _)| w.feed).fold(f64::INFINITY, f64::min);
            assert!(m.feed <= 1500.0 && (m.feed <= slowest || slowest == f64::INFINITY), "F{} where it was F{slowest}", m.feed);
        }
        let mut held = 0.0;
        for (w, s) in made[1..].windows(2).zip(&is) {
            held += s.length();
            if w[0].feed != w[1].feed {
                assert!(held >= HELD, "a feed held {held} mm");
                held = 0.0;
            }
        }
    }

    /// Along the edge of where the tool's center may be, nothing cuts across it.
    #[test]
    fn a_pass_on_the_edge_of_its_area_stays_in_it() {
        let moves = degrees(5.0, 340);
        let mut edge: Vec<Vec2> = moves.iter().map(|m| Vec2::new(m.to[0], m.to[1])).collect();
        edge.push(Vec2::ZERO);
        let area = [Region2 { outer: Loop2::polygon(&edge), holes: Vec::new() }];
        let made = joined(&Solidcore, moves.clone(), &area, OFF, Stop::NEVER).expect("joined");
        let places = Places::new(&area[0]);
        for s in cuts(&made) {
            for k in 0..=16 {
                let p = s.point_at(f64::from(k) / 16.0);
                let out = places.place(&Solidcore, p).expect("told") == RegionPlace::Outside;
                let by = area[0].outer.segs.iter().map(|e| e.distance_to(p)).fold(f64::INFINITY, f64::min);
                assert!(!out || by <= OFF / 50.0, "{p:?} is {by} mm out");
            }
        }
    }

    /// Where the joined pass isn't proved, the pass as it was made is asked next; anything but an
    /// unsafe move is no reason to ask again.
    #[test]
    fn a_level_whose_joined_cuts_are_not_proved_keeps_them_as_they_were() {
        let moves = degrees(5.0, 720);
        let area = [Region2 { outer: Loop2::circle(Vec2::ZERO, 30.0), holes: Vec::new() }];
        let made = joined(&Solidcore, moves.clone(), &area, OFF, Stop::NEVER).expect("joined");
        assert_ne!(made, moves);
        // A wall right on the pass as it was made: nothing may stray off it.
        let was = cuts(&moves);
        let asked = std::cell::Cell::new(0);
        let wall = |m: &[Move]| {
            asked.set(asked.get() + 1);
            if astray(&cuts(m), &was) > TOL { Err(unsafe_there()) } else { Ok(()) }
        };
        assert_eq!(proved(made.clone(), moves.clone(), -3.0, wall).expect("as it was made"), moves);
        assert_eq!(asked.get(), 2);
        assert_eq!(proved(made.clone(), moves.clone(), -3.0, |_| Ok(())).expect("joined"), made);
        assert!(matches!(proved(made.clone(), moves.clone(), -3.0, |_| Err(unsafe_there())), Err(SurfaceError::Unsafe { .. })));
        let asked = std::cell::Cell::new(0);
        let stopped = |_: &[Move]| {
            asked.set(asked.get() + 1);
            Err(SurfaceError::Cancelled)
        };
        assert!(matches!(proved(made, moves, -3.0, stopped), Err(SurfaceError::Cancelled)));
        assert_eq!(asked.get(), 1);
    }

    #[test]
    fn what_is_not_a_short_cut_is_left_alone() {
        let mut moves = degrees(5.0, 3);
        for m in &mut moves[1..] {
            m.role = MoveRole::Link;
        }
        let area = [Region2 { outer: Loop2::circle(Vec2::ZERO, 30.0), holes: Vec::new() }];
        assert_eq!(joined(&Solidcore, moves.clone(), &area, OFF, Stop::NEVER).expect("joined"), moves);
        let long = [degrees(5.0, 0), degrees(9.0, 0), degrees(14.0, 0)].concat();
        assert_eq!(joined(&Solidcore, long.clone(), &area, OFF, Stop::NEVER).expect("joined"), long);
    }
}
