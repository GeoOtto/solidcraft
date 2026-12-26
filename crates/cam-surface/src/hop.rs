//! Going from one pass to the next without lifting over the whole part: a low hop goes up just over
//! what lies between, across and down.
//!
//! A finishing strategy proves the hop clear of the part ([`low_hop`]) and tags its moves
//! [`MoveRole::Link`]. What it can't see, the stock left and the fixtures, is looked at afterwards:
//! [`settle`] finds each hop again and takes it higher, or up to the link height, in one lift.
//!
//! The way across stays a straight line only at a feed: most Haas controls run each axis of a rapid
//! at its own full speed (setting 335 off), so the tool goes at 45 degrees first and then along one
//! axis, not along the line that was checked. [`feed_across`] makes it one.

use cad_geom::det::DetMath;
use solidcraft_cam_model::{Move, MoveKind, MoveRole};

use crate::search::{MoveCheck, Surface};
use crate::{Stack, Stop, SurfaceError};

/// The rapid rate a lift is timed at against a link (mm/min): 1000 in/min, a rate every mill has.
pub const LIFT_RAPID: f64 = 25_400.0;

/// How many times the cutting feed a link in the clear runs.
pub const LINK_FEED_TIMES: f64 = 3.0;

/// The fastest link feed (mm/min): 200 in/min.
pub const LINK_FEED_MOST: f64 = 5080.0;

/// How hard an axis is taken to speed up and slow down, mm/min per min: 0.2 g, a guess on the low
/// side of a vertical mill's. Only used to choose the quicker of two ways.
const SPEED_UP: f64 = 0.2 * 9806.65 * 3600.0;

/// How far over the higher end a low hop goes across (mm): the first of these clear of the part all
/// the way.
const RISES: [f64; 5] = [1.0, 2.0, 4.0, 8.0, 16.0];

/// How far (mm) over the part a low hop stays all the way across: 0.02 in.
pub const PART_CLEAR: f64 = 0.508;

/// The feed of a link in the clear for a cutting feed `cutting`: [`LINK_FEED_TIMES`] as fast, at
/// most [`LINK_FEED_MOST`], never slower than the cut.
pub fn link_feed(cutting: f64) -> f64 {
    (cutting * LINK_FEED_TIMES).min(LINK_FEED_MOST).max(cutting)
}

/// About how long (min) a straight move of `length` mm at `feed` takes from a stop to a stop. A
/// short lift never gets near the rapid rate.
fn move_time(length: f64, feed: f64) -> f64 {
    if !(length > 0.0 && feed > 0.0) {
        return 0.0;
    }
    if length < feed * feed / SPEED_UP { 2.0 * (length / SPEED_UP).sqrt() } else { length / feed + feed / SPEED_UP }
}

/// Whether crossing from `from` to `to` at the height `low` at the link feed is quicker than going
/// up to `high` and across at a rapid, for a cutting feed `cutting`.
pub fn low_is_quicker(from: [f64; 3], to: [f64; 3], low: f64, high: f64, cutting: f64) -> bool {
    let flat = (to[0] - from[0]).det_hypot(to[1] - from[1]);
    let way = |h: f64, feed: f64| move_time(h - from[2], LIFT_RAPID) + move_time(flat, feed) + move_time(h - to[2], LIFT_RAPID);
    way(low, link_feed(cutting)) < way(high, LIFT_RAPID)
}

/// The height under `link_z` a tool at `end` may cross at to over `to`: the lowest of [`RISES`] over
/// the higher of the two proved [`PART_CLEAR`] clear of the part. `None` where none is proved (a
/// face that can't be read is never proved clear), or where going up is quicker.
///
/// # Errors
/// [`SurfaceError::Cancelled`] once `stop` is set, or a check that can't be made.
#[allow(clippy::too_many_arguments)]
pub(crate) fn low_hop(
    part: &dyn Surface,
    stack: &Stack,
    end: [f64; 3],
    to: [f64; 3],
    link_z: f64,
    feed: f64,
    tolerance: f64,
    stop: Stop,
) -> Result<Option<f64>, SurfaceError> {
    for rise in RISES {
        stop.check()?;
        let h = end[2].max(to[2]) + rise;
        if h >= link_z || !low_is_quicker(end, to, h, link_z, feed) {
            return Ok(None);
        }
        // Clear from a little lower: a hop never skims the part.
        let low = h - PART_CLEAR;
        if part.check_move(stack, [end[0], end[1], low], [to[0], to[1], low], 0.25 * tolerance, stop)? == MoveCheck::Clear {
            return Ok(Some(h));
        }
    }
    Ok(None)
}

/// The way from `from` up to `h`, across and down over `to` (the start of a pass) to `plunge_from`
/// over it, in rapids; the pass's own plunge does the rest.
pub(crate) fn way(from: [f64; 3], to: [f64; 3], h: f64, plunge_from: f64, role: MoveRole) -> impl Iterator<Item = Move> {
    let up = (from[2] < h).then_some([from[0], from[1], h]);
    let over = to[2] + plunge_from;
    let down = (over < h).then_some([to[0], to[1], over]);
    up.into_iter().chain([[to[0], to[1], h]]).chain(down).map(move |p| Move { role, ..Move::rapid(p) })
}

/// A low hop: up from the end of a cut, across at `low` and down over the next pass's start.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hop {
    pub from: [f64; 3],
    pub to: [f64; 3],
    pub low: f64,
}

/// `moves` with each low hop crossing at the height `at` gives for it, or up at `high` (then plain
/// rapids, the way every link went before there were low hops) where it gives none. Either way it
/// is one lift. `plunge_from`: how far over a pass's start the rapid down stops.
///
/// # Errors
/// The first `at` answers with.
pub fn settle<E>(moves: Vec<Move>, high: f64, plunge_from: f64, mut at: impl FnMut(&Hop) -> Result<Option<f64>, E>) -> Result<Vec<Move>, E> {
    let hops = |m: &Move| matches!(m.kind, MoveKind::Rapid) && m.role == MoveRole::Link;
    let mut out: Vec<Move> = Vec::with_capacity(moves.len());
    let mut from: Option<[f64; 3]> = None;
    let mut left = moves.into_iter().peekable();
    while let Some(m) = left.next() {
        let start = from;
        if !matches!(m.kind, MoveKind::Section { .. }) {
            from = Some(m.to);
        }
        let Some(p) = start.filter(|_| hops(&m)) else {
            out.push(m);
            continue;
        };
        let (mut low, mut last) = (m.to[2], m.to);
        while let Some(m) = left.next_if(hops) {
            low = low.max(m.to[2]);
            last = m.to;
        }
        from = Some(last);
        // The plunge after it ends where the pass starts.
        let to = left.peek().map_or(last, |m| if m.to[0] == last[0] && m.to[1] == last[1] && m.to[2] < last[2] { m.to } else { last });
        match at(&Hop { from: p, to, low })? {
            Some(h) if h < high => out.extend(way(p, to, h, plunge_from, MoveRole::Link)),
            _ => out.extend(way(p, to, high, plunge_from, MoveRole::Auto)),
        }
    }
    Ok(out)
}

/// Makes the way across of each low hop in `moves` a feed at `feed`; up and down stay rapids.
pub fn feed_across(moves: &mut [Move], feed: f64) {
    let mut at: Option<[f64; 3]> = None;
    for m in moves.iter_mut().filter(|m| !matches!(m.kind, MoveKind::Section { .. })) {
        let across = at.is_some_and(|p| p[0] != m.to[0] || p[1] != m.to[1]);
        at = Some(m.to);
        if across && m.role == MoveRole::Link && matches!(m.kind, MoveKind::Rapid) {
            (m.kind, m.feed) = (MoveKind::Linear, feed);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_short_way_across_stays_low_and_a_long_one_goes_up() {
        // Up .25 in for 1/8 in across, at 45 in/min (135 across): down is quicker; 4 in across: up.
        let at = |x: f64| [x * 25.4, 0.0, 0.0];
        assert!(low_is_quicker(at(0.0), at(0.125), 1.0, 0.25 * 25.4, 45.0 * 25.4));
        assert!(!low_is_quicker(at(0.0), at(4.0), 1.0, 0.25 * 25.4, 45.0 * 25.4));
        // Out of a pocket 3 in deep it takes a longer way across.
        assert!(low_is_quicker(at(0.0), at(1.0), 1.0, 3.0 * 25.4, 45.0 * 25.4));
    }

    #[test]
    fn a_move_takes_its_length_at_the_feed_and_the_time_to_get_there() {
        assert_eq!(move_time(0.0, 1000.0), 0.0);
        let long = move_time(10_000.0, 1000.0);
        assert!(long > 10.0 && long < 10.01, "{long}");
        // Too short to reach the rapid rate: far longer than its length at that rate.
        assert!(move_time(5.0, LIFT_RAPID) > 5.0 * 5.0 / LIFT_RAPID);
        // The two ways of timing meet where the feed is just reached.
        let d = LIFT_RAPID * LIFT_RAPID / SPEED_UP;
        assert!((move_time(d * (1.0 - 1e-9), LIFT_RAPID) - move_time(d * (1.0 + 1e-9), LIFT_RAPID)).abs() < 1e-9);
    }

    /// Two passes at z 0 joined at z 4, the second starting at z 1: settled at 4, at 6 and up at 30.
    #[test]
    fn a_hop_is_settled_in_one_lift_at_any_height() {
        let link = |to: [f64; 3]| Move { role: MoveRole::Link, ..Move::rapid(to) };
        let cut = |to: [f64; 3], role| Move::linear(to, 900.0, role);
        let hop = [link([10.0, 0.0, 4.0]), link([10.0, 5.0, 4.0]), link([10.0, 5.0, 3.5])];
        let before = [Move::rapid([0.0, 0.0, 30.0]), cut([10.0, 0.0, 0.0], MoveRole::Cut)];
        let after = [cut([10.0, 5.0, 1.0], MoveRole::Plunge), cut([0.0, 5.0, 1.0], MoveRole::Cut), Move::rapid([0.0, 5.0, 30.0])];
        let moves: Vec<Move> = before.iter().chain(&hop).chain(&after).cloned().collect();
        let settled = |h: Option<f64>| {
            let mut seen = Vec::new();
            let got = settle(moves.clone(), 30.0, 2.5, |hop| {
                seen.push(*hop);
                Ok::<_, ()>(h)
            })
            .unwrap();
            assert_eq!(seen, [Hop { from: [10.0, 0.0, 0.0], to: [10.0, 5.0, 1.0], low: 4.0 }]);
            assert_eq!((&got[..2], &got[5..]), (&before[..], &after[..]));
            got[2..5].iter().map(|m| (m.to, m.role)).collect::<Vec<_>>()
        };
        assert_eq!(settle(moves.clone(), 30.0, 2.5, |h| Ok::<_, ()>(Some(h.low))).unwrap(), moves);
        let (l, a) = (MoveRole::Link, MoveRole::Auto);
        assert_eq!(settled(Some(6.0)), [([10.0, 0.0, 6.0], l), ([10.0, 5.0, 6.0], l), ([10.0, 5.0, 3.5], l)]);
        assert_eq!(settled(None), [([10.0, 0.0, 30.0], a), ([10.0, 5.0, 30.0], a), ([10.0, 5.0, 3.5], a)]);
        // Only the way across is fed.
        let mut fed = moves.clone();
        feed_across(&mut fed, 2700.0);
        let changed: Vec<usize> = (0..fed.len()).filter(|&i| fed[i] != moves[i]).collect();
        assert_eq!((changed, fed[3].kind.clone(), fed[3].feed), (vec![3], MoveKind::Linear, 2700.0));
    }
}
