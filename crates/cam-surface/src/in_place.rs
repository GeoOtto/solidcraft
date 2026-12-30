//! A toolpath made on bodies that stand in for the part (`Operation::model`, in place of it). The
//! cutter goes by those alone. The machine still holds the real part, so what never cuts, the shank,
//! the holder and the spindle, is kept off that too, and so is every move that isn't a cut
//! ([`ways_off`]).

use solidcraft_cam_model::{Move, MoveKind, MoveRole};
use solidcraft_math::prelude::*;

use crate::search::{Drop, Fit, MoveCheck, Surface, Touching};
use crate::stack::Part;
use crate::{Box3, Part3d, Stack, Stop, SurfaceError};

/// The bodies machined, and the real part they stand in for.
#[derive(Clone, Copy, Debug)]
pub struct InPlace<'a> {
    pub model: &'a dyn Surface,
    pub part: &'a dyn Surface,
}

/// What of the tool never cuts; `None` where it was asked for the flutes alone.
fn over_flutes(stack: &Stack) -> Option<Stack> {
    let over = stack.without(Part::Flutes);
    (!over.pieces.is_empty()).then_some(over)
}

impl InPlace<'_> {
    /// `on_model`, or the place the tool over its flutes rests on the real part where that is higher.
    fn higher(&self, on_model: Drop, stack: &Stack, x: f64, y: f64, tolerance: f64, stop: Stop) -> Result<Drop, SurfaceError> {
        let Some(over) = over_flutes(stack) else { return Ok(on_model) };
        let on_part = self.part.drop(&over, x, y, tolerance, stop)?;
        let settled = on_model.settled && on_part.settled;
        Ok(match (on_model.z, on_part.z) {
            (Some(a), Some(b)) if b > a => Drop { settled, ..on_part },
            (None, Some(_)) => Drop { settled, ..on_part },
            _ => Drop { settled, ..on_model },
        })
    }
}

impl Surface for InPlace<'_> {
    fn drop(&self, stack: &Stack, x: f64, y: f64, tolerance: f64, stop: Stop) -> Result<Drop, SurfaceError> {
        self.higher(self.model.drop(stack, x, y, tolerance, stop)?, stack, x, y, tolerance, stop)
    }
    fn drop_near(&self, stack: &Stack, x: f64, y: f64, near: f64, tolerance: f64, stop: Stop) -> Result<Drop, SurfaceError> {
        self.higher(self.model.drop_near(stack, x, y, near, tolerance, stop)?, stack, x, y, tolerance, stop)
    }
    fn fits(&self, stack: &Stack, x: f64, y: f64, z: f64, tolerance: f64, stop: Stop) -> Result<Fit, SurfaceError> {
        match (self.model.fits(stack, x, y, z, tolerance, stop)?, over_flutes(stack)) {
            (Fit::Proved, Some(over)) => self.part.fits(&over, x, y, z, tolerance, stop),
            (fit, _) => Ok(fit),
        }
    }
    fn check_move(&self, stack: &Stack, a: [f64; 3], b: [f64; 3], resolve: f64, stop: Stop) -> Result<MoveCheck, SurfaceError> {
        match (self.model.check_move(stack, a, b, resolve, stop)?, over_flutes(stack)) {
            (MoveCheck::Clear, Some(over)) => self.part.check_move(&over, a, b, resolve, stop),
            (check, _) => Ok(check),
        }
    }
    /// The machined bodies': the heights and the outline are read off them.
    fn bounds(&self) -> Option<Box3> {
        self.model.bounds()
    }
    /// Where the tool over its flutes holds it up, nothing of the model is touched.
    fn drop_touching(&self, stack: &Stack, x: f64, y: f64, tolerance: f64, stop: Stop) -> Result<Touching, SurfaceError> {
        let on_model = self.model.drop_touching(stack, x, y, tolerance, stop)?;
        let Some(over) = over_flutes(stack) else { return Ok(on_model) };
        let on_part = self.part.drop_touching(&over, x, y, tolerance, stop)?;
        Ok(if on_part.drop.z.is_some_and(|b| on_model.drop.z.is_none_or(|a| b > a)) { on_part } else { on_model })
    }
    fn level_cells(&self, stack: &Stack, z: f64, origin: [f64; 2], cell: f64, n: usize, m: usize) -> Option<Vec<bool>> {
        let on_model = self.model.level_cells(stack, z, origin, cell, n, m)?;
        let Some(over) = over_flutes(stack) else { return Some(on_model) };
        let on_part = self.part.level_cells(&over, z, origin, cell, n, m)?;
        Some(on_model.into_iter().zip(on_part).map(|(a, b)| a && b).collect())
    }
    fn picked(&self) -> Option<&Part3d> {
        self.model.picked()
    }
    fn touched_within(&self) -> Option<&[Vec<[f64; 2]>]> {
        self.model.touched_within()
    }
    fn touched_slopes(&self) -> Option<[f64; 2]> {
        self.model.touched_slopes()
    }
    fn past_part(&self) -> Option<crate::past::PastPart<'_>> {
        self.model.past_part()
    }
}

/// How the moves [`ways_off`] changes go.
#[derive(Clone, Copy, Debug)]
pub struct Over {
    /// Clear over everything in the setup.
    pub link_z: f64,
    /// How far over the part a way down starts to be fed (mm).
    pub from: f64,
    pub feed: f64,
    pub plunge_feed: f64,
    pub tolerance: f64,
}

/// `moves` with no way from cut to cut through the real `part`, which the cutter may have gone into.
/// `tool`: with no stock to leave. Up and down, the stretch below where the tool rests on the part is
/// fed; across, a rapid or a link that isn't clear of it goes over everything instead. A cut along
/// the part's own wall leaves the tool within the tolerance of it, so that much is let be.
///
/// What a cut before took of the part isn't known here: a link over floor cut inside it goes over too.
///
/// # Errors
/// [`SurfaceError::Cancelled`] once `stop` is set, or a question the part can't answer.
pub fn ways_off(part: &dyn Surface, tool: &Stack, moves: Vec<Move>, s: &Over, stop: Stop) -> Result<Vec<Move>, SurfaceError> {
    let near = 2.0 * s.tolerance;
    let slim = tool.map(|p| {
        let corner = if p.corner > near { p.corner - near } else { 0.0 };
        let in_by = near - (p.corner - corner);
        let flat = (p.flat - in_by).max(0.0);
        let radius = if p.slope > 0.0 { (p.radius - near).max(flat) } else { flat + corner };
        crate::stack::Piece { lift: p.lift + near, flat, corner, radius, ..*p }
    });
    let rests = |p: [f64; 3]| -> Result<f64, SurfaceError> { Ok(part.drop(&slim, p[0], p[1], s.tolerance, stop)?.z.unwrap_or(f64::NEG_INFINITY)) };
    // Straight up or down to `to`, the rapid `m` where that is over the part. `onto` a cut's own
    // height, the last of the way down is fed whatever the part is: stock may stand there.
    let upright = |out: &mut Vec<Move>, m: &Move, from: Option<f64>, to: [f64; 3], onto: bool| -> Result<(), SurfaceError> {
        let low = from.map_or(to[2], |z| z.min(to[2]));
        let rest = rests([to[0], to[1], low])?;
        let over = if onto { rest.max(to[2]) } else { rest };
        if low >= over && !onto {
            out.push(Move { to, ..m.clone() });
            return Ok(());
        }
        let turn = [to[0], to[1], over + s.from];
        let fed = |to: [f64; 3], feed: f64, role: MoveRole| Move { kind: MoveKind::Linear, to, feed, role, ..m.clone() };
        if from.is_some_and(|z| z < to[2]) {
            if turn[2] >= to[2] {
                out.push(fed(to, s.feed, MoveRole::Retract));
            } else {
                out.push(fed(turn, s.feed, MoveRole::Retract));
                out.push(Move { to, ..m.clone() });
            }
        } else {
            if from.is_none_or(|z| z > turn[2]) {
                out.push(Move { to: turn, ..m.clone() });
            }
            out.push(fed(to, s.plunge_feed, MoveRole::Plunge));
        }
        Ok(())
    };
    let mut out: Vec<Move> = Vec::with_capacity(moves.len());
    // Up from `p`, across over everything and down onto `to`, in place of `m`. One that was fed ends
    // on a cut, so its way down does too.
    let round = |out: &mut Vec<Move>, m: &Move, p: [f64; 3], to: [f64; 3]| -> Result<(), SurfaceError> {
        let onto = m.kind != MoveKind::Rapid;
        let m = Move { kind: MoveKind::Rapid, feed: 0.0, role: MoveRole::default(), ..m.clone() };
        let high = s.link_z.max(p[2]).max(to[2]);
        if high > p[2] {
            upright(out, &m, Some(p[2]), [p[0], p[1], high], false)?;
        }
        out.push(Move { to: [to[0], to[1], high], ..m.clone() });
        if to[2] < high { upright(out, &m, Some(high), to, onto) } else { Ok(()) }
    };
    let mut at: Option<[f64; 3]> = None;
    let mut left = moves.into_iter().peekable();
    // A link that stays down, in as many moves as it takes.
    let link = |m: &Move| m.role == MoveRole::Link && !m.kind.is_marker() && m.kind != MoveKind::Rapid;
    while let Some(m) = left.next() {
        stop.check()?;
        if m.kind.is_marker() {
            out.push(m);
            continue;
        }
        let from = at;
        if let Some(p) = from.filter(|_| link(&m)) {
            let mut run = vec![m];
            while let Some(m) = left.next_if(link) {
                run.push(m);
            }
            let to = run.last().map_or(p, |m| m.to);
            at = Some(to);
            match crate::verify::verify(part, &slim, None, &run, Some(p), s.tolerance, stop) {
                Ok(()) => out.append(&mut run),
                Err(SurfaceError::Cancelled) => return Err(SurfaceError::Cancelled),
                // In the part's way, or not proved clear of it.
                Err(_) => {
                    if let Some(m) = run.first() {
                        round(&mut out, m, p, to)?;
                    }
                }
            }
            continue;
        }
        at = Some(m.to);
        let to = m.to;
        if m.kind != MoveKind::Rapid {
            out.push(m);
            continue;
        }
        match from {
            Some(p) if (to[0] - p[0]).det_hypot(to[1] - p[1]) > 1e-9 => {
                if part.check_move(&slim, p, to, 0.25 * s.tolerance, stop)? == MoveCheck::Clear {
                    out.push(m);
                    continue;
                }
                round(&mut out, &m, p, to)?;
            }
            _ => upright(&mut out, &m, from.map(|p| p[2]), to, false)?,
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::facets::Facets;
    use crate::stack::Piece;

    /// A box as facets, its top at `hi[2]`.
    fn block(lo: [f64; 3], hi: [f64; 3]) -> Facets {
        let p = |k: usize| [if k & 1 == 0 { lo[0] } else { hi[0] }, if k & 2 == 0 { lo[1] } else { hi[1] }, if k & 4 == 0 { lo[2] } else { hi[2] }];
        let quads = [[0, 2, 3, 1], [4, 5, 7, 6], [0, 1, 5, 4], [2, 6, 7, 3], [0, 4, 6, 2], [1, 3, 7, 5]];
        let tris: Vec<_> = quads.iter().flat_map(|q| [[q[0], q[1], q[2]], [q[0], q[2], q[3]]]).map(|t| (t.map(p), 0usize)).collect();
        Facets::new(tris, 0.001).unwrap()
    }

    /// A 10 flat with 20 of flute under a 30 wide holder, 40 out.
    fn tool() -> Stack {
        Stack { pieces: vec![Piece::cutter(5.0, 0.0, 0.0, Part::Flutes), Piece::cylinder(15.0, 40.0, Part::Holder)], groups: Vec::new() }
    }

    #[test]
    fn the_cutter_goes_by_the_model_and_the_holder_by_the_part_too() {
        // The model is a low slab; the real part stands 30 over it on one side.
        let (model, part) = (block([-50.0, -50.0, -5.0], [50.0, 50.0, 0.0]), block([0.0, -50.0, -5.0], [50.0, 50.0, 30.0]));
        let both = InPlace { model: &model, part: &part };
        let z = |x: f64| both.drop(&tool(), x, 0.0, 0.01, Stop::NEVER).unwrap();
        // 40 out clears 30: the cutter goes down to the model, inside the real part.
        assert!(z(20.0).z.is_some_and(|z| z.abs() < 0.01) && z(20.0).by == Part::Flutes);
        assert_eq!(both.fits(&tool(), 20.0, 0.0, 0.01, 0.01, Stop::NEVER).unwrap(), Fit::Proved);
        // Over a part 60 higher the holder holds it 20 up, and beside it out to the holder's radius.
        let tall = block([0.0, -50.0, -5.0], [50.0, 50.0, 60.0]);
        let both = InPlace { model: &model, part: &tall };
        for (x, by, high) in [(20.0, Part::Holder, 20.0), (-14.0, Part::Holder, 20.0), (-16.0, Part::Flutes, 0.0)] {
            let d = both.drop(&tool(), x, 0.0, 0.01, Stop::NEVER).unwrap();
            assert!(d.by == by && d.z.is_some_and(|z| (z - high).abs() < 0.01), "at {x}: {d:?}");
            assert_ne!(both.fits(&tool(), x, 0.0, high - 0.1, 0.01, Stop::NEVER).unwrap(), Fit::Proved);
        }
        let across = |z: f64| both.check_move(&tool(), [-40.0, 0.0, z], [20.0, 0.0, z], 0.01, Stop::NEVER).unwrap();
        assert_eq!([across(21.0), across(5.0)].map(|c| c == MoveCheck::Clear), [true, false]);
        // The flutes alone are asked of the model.
        let flutes = tool().only(Part::Flutes);
        assert!(both.drop(&flutes, 20.0, 0.0, 0.01, Stop::NEVER).unwrap().z.is_some_and(|z| z.abs() < 0.01));
    }

    #[test]
    fn no_way_from_cut_to_cut_goes_through_the_part() {
        // Two pockets with the real part standing between them, 10 high from 0 to 20 in X.
        let part = block([0.0, -50.0, -5.0], [20.0, 50.0, 10.0]);
        let s = Over { link_z: 25.0, from: 1.0, feed: 500.0, plunge_feed: 100.0, tolerance: 0.01 };
        let go = |kind: MoveKind, to: [f64; 3]| Move { kind, to, axis: [0.0, 0.0, 1.0], feed: 500.0, role: MoveRole::default() };
        let rapid = |to| go(MoveKind::Rapid, to);
        let cut = |to| go(MoveKind::Linear, to);
        let ends = |m: &[Move]| m.iter().map(|m| (m.kind == MoveKind::Rapid, m.to)).collect::<Vec<_>>();
        let off = |moves: Vec<Move>| ways_off(&part, &tool(), moves, &s, Stop::NEVER).unwrap();

        // A low hop over where the part really stands goes over everything; one beside it stays.
        let hop = [rapid([-20.0, 0.0, 25.0]), rapid([-20.0, 0.0, 1.0]), cut([-20.0, 0.0, 0.0]), rapid([-20.0, 0.0, 2.0])];
        let beside: Vec<Move> = hop.iter().cloned().chain([rapid([-10.0, 9.0, 2.0])]).collect();
        assert_eq!(off(beside.clone()), beside);
        let over: Vec<Move> = hop.iter().cloned().chain([rapid([40.0, 0.0, 2.0])]).collect();
        let want = [(true, [-20.0, 0.0, 25.0]), (true, [40.0, 0.0, 25.0]), (true, [40.0, 0.0, 2.0])];
        assert_eq!(ends(&off(over)[4..]), want);

        // So does a link that stays down, all its moves as one. It ended on a cut: its last bit is fed.
        let link = |to| Move { role: MoveRole::Link, ..cut(to) };
        let stay = |ends: &[f64]| hop[..3].iter().cloned().chain(ends.iter().map(|x| link([*x, 0.0, 0.0]))).collect::<Vec<_>>();
        assert_eq!(off(stay(&[-15.0, -10.0])), stay(&[-15.0, -10.0]));
        let want = [(true, [-20.0, 0.0, 25.0]), (true, [40.0, 0.0, 25.0]), (true, [40.0, 0.0, 1.0]), (false, [40.0, 0.0, 0.0])];
        let round = off(stay(&[-10.0, 10.0, 40.0]));
        assert_eq!(ends(&round[3..]), want);
        assert!(round[6].feed == 100.0 && round[6].role == MoveRole::Plunge, "{:?}", round[6]);
        // Onto a cut inside the part it is fed from over the part, not from over the cut.
        let inside = off(stay(&[-10.0, 10.0]));
        assert!((inside[5].to[2] - 11.0).abs() < 0.05 && inside[6].to == [10.0, 0.0, 0.0] && inside[6].feed == 100.0, "{inside:?}");

        // Down into the part and up out of it: fed as far as the part stands.
        let into = vec![rapid([10.0, 0.0, 25.0]), rapid([10.0, 0.0, 1.0]), cut([10.0, 0.0, 0.0]), rapid([10.0, 0.0, 25.0])];
        let got = off(into);
        assert_eq!(got.iter().map(|m| m.kind == MoveKind::Rapid).collect::<Vec<_>>(), [true, true, false, false, false, true], "{got:?}");
        assert!((got[1].to[2] - 11.0).abs() < 0.05 && got[2].feed == 100.0 && (got[4].to[2] - 11.0).abs() < 0.05, "{got:?}");
        // Along the part's wall the tool stands within the tolerance of it: up and down as asked.
        let along = vec![rapid([-4.995, 0.0, 25.0]), rapid([-4.995, 0.0, 1.0]), cut([-4.995, 0.0, 0.0]), rapid([-4.995, 0.0, 25.0])];
        assert_eq!(off(along.clone()), along);
    }
}
