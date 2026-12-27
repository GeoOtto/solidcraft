//! Between two passes at one depth: down at depth over the floor cut so far, or up, across and
//! down again where that is quicker ([`solidcraft_cam_model::BetweenPasses`]).
//!
//! The passes and the ways between them are worked out to stay down. Here, with every move in its
//! order, a way that runs over cut floor alone is swapped for a lift where the lift takes less time
//! and the whole tool is proved clear on its way down again.

use solidcraft_cam_model::{Move, MoveKind, MoveRole};
use solidcraft_cam_surface::hop::{LIFT_RAPID, move_time};
use solidcraft_math::prelude::*;

use crate::Stop;
use crate::build::LANDING;
use crate::error::ToolpathError;
use crate::landing::{Column, Fed, feed_along};

/// Heights closer than this (mm) are one, and feeds closer than this (mm/min).
const SAME: f64 = 1e-6;

/// Swaps each stretch between two passes fed at `link` or faster, all of it over cut floor, for a
/// rapid up to `retract`, one across and one down to [`LANDING`] over the floor, with the plunge
/// feed from there, where that is quicker and `column` proves the way down. What a link takes of
/// the stock goes slower than `link` and stays. It must run before a step that keeps the moves off
/// the fixtures, which looks at the lifts too.
///
/// # Errors
/// Stopped.
pub(crate) fn lift_where_quicker(
    moves: &mut Vec<Move>,
    column: &Column<'_>,
    retract: f64,
    plunge: f64,
    link: f64,
    stop: Stop,
) -> Result<(), ToolpathError> {
    if !(plunge > 0.0 && link > 0.0) {
        return Ok(());
    }
    let mut out: Vec<Move> = Vec::with_capacity(moves.len());
    let mut cut: Vec<Fed> = Vec::new();
    let mut at: Option<[f64; 3]> = None;
    let old = std::mem::take(moves);
    let mut k = 0;
    while let Some(m) = old.get(k) {
        let over_floor = |m: &Move, z: f64| {
            m.role == MoveRole::Link && !m.kind.is_marker() && m.kind != MoveKind::Rapid && m.feed >= link - SAME && (m.to[2] - z).abs() < SAME
        };
        if let Some(from) = at
            && over_floor(m, from[2])
        {
            let run = old[k..].iter().take_while(|m| over_floor(m, from[2])).count();
            let (mut p, mut minutes, mut to) = (from, 0.0, from);
            for m in &old[k..k + run] {
                minutes += length(&m.kind, p, m.to, column.radius) / m.feed;
                (p, to) = (m.to, m.to);
            }
            let above = from[2] + LANDING;
            let across = (to[0] - from[0]).det_hypot(to[1] - from[1]);
            let lifted =
                move_time(retract - from[2], LIFT_RAPID) + move_time(across, LIFT_RAPID) + move_time(retract - above, LIFT_RAPID) + LANDING / plunge;
            if retract > above && lifted < minutes {
                stop.check()?;
                if column.clear(&cut, to, true) {
                    let rapid = |to: [f64; 3]| Move { kind: MoveKind::Rapid, to, feed: 0.0, role: MoveRole::Auto, ..m.clone() };
                    out.push(rapid([from[0], from[1], retract]));
                    out.push(rapid([to[0], to[1], retract]));
                    out.push(rapid([to[0], to[1], above]));
                    out.push(Move { kind: MoveKind::Linear, to, feed: plunge, role: MoveRole::Plunge, ..m.clone() });
                    at = Some(to);
                    k += run;
                    continue;
                }
            }
            for m in &old[k..k + run] {
                out.push(m.clone());
            }
            at = Some(to);
            k += run;
            continue;
        }
        if !m.kind.is_marker()
            && let Some(p) = at.replace(m.to)
        {
            feed_along(&m.kind, p, m.to, column.radius, &mut cut);
        }
        out.push(m.clone());
        k += 1;
    }
    *moves = out;
    Ok(())
}

/// How long (mm) the feed move of `kind` from `p` to `to` is, an arc in the chords it is read in.
fn length(kind: &MoveKind, p: [f64; 3], to: [f64; 3], radius: f64) -> f64 {
    let mut way = Vec::new();
    feed_along(kind, p, to, radius, &mut way);
    way.iter().map(|(a, b, _)| (b[0] - a[0]).det_hypot(b[1] - a[1])).sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mv(kind: MoveKind, to: [f64; 3], feed: f64, role: MoveRole) -> Move {
        Move { kind, to, axis: [0.0, 0.0, 1.0], feed, role }
    }

    /// Two passes `long` mm long 4 mm apart at -5 with a 10 mm tool, and back along the first to where it
    /// began at the link feed, the last 1 mm as a cut; lifts to 2 where that is quicker.
    fn passes(long: f64, holder: f64) -> Vec<Move> {
        let mut moves = vec![
            mv(MoveKind::Rapid, [0.0, 0.0, 2.0], 0.0, MoveRole::Auto),
            mv(MoveKind::Linear, [0.0, 0.0, -5.0], 100.0, MoveRole::Plunge),
            mv(MoveKind::Linear, [long, 0.0, -5.0], 500.0, MoveRole::Cut),
            mv(MoveKind::Linear, [0.0, 0.0, -5.0], 1500.0, MoveRole::Link),
            mv(MoveKind::Linear, [0.0, 1.0, -5.0], 500.0, MoveRole::Link),
            mv(MoveKind::Linear, [0.0, 4.0, -5.0], 500.0, MoveRole::Cut),
            mv(MoveKind::Linear, [long, 4.0, -5.0], 500.0, MoveRole::Cut),
        ];
        let column = Column::new(5.0, 0.0, vec![(holder, 30.0)], 0.0, &|_| None);
        lift_where_quicker(&mut moves, &column, 2.0, 100.0, 1500.0, Stop::NEVER).unwrap();
        moves
    }

    #[test]
    fn a_long_way_back_is_lifted_over_and_a_short_one_stays_down() {
        let made = passes(200.0, 20.0);
        let way: Vec<_> = made[3..7].iter().map(|m| (m.kind.clone(), m.to, m.feed)).collect();
        let above = -5.0 + LANDING;
        assert_eq!(
            way,
            [
                (MoveKind::Rapid, [200.0, 0.0, 2.0], 0.0),
                (MoveKind::Rapid, [0.0, 0.0, 2.0], 0.0),
                (MoveKind::Rapid, [0.0, 0.0, above], 0.0),
                (MoveKind::Linear, [0.0, 0.0, -5.0], 100.0),
            ]
        );
        // Into the next pass as before, at the cutting feed.
        assert!(made.len() == 10 && made[7].role == MoveRole::Link && made[7].feed == 500.0, "{made:?}");
        assert_eq!(passes(20.0, 20.0).len(), 7, "staying down is quicker");
        assert_eq!(passes(200.0, 4.0).len(), 7, "the holder would go down through what stands");
    }
}
