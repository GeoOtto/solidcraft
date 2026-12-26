//! Whether a tool may rapid straight down beside the metal, outside all of it.
//!
//! The in-process stock says only where metal may still be, never that a place is empty: a bar is
//! sawn or rolled a little big and a casting comes lumpy. So a way down counts as open only outside
//! the box of the stock and the part together, by [`Metal::room`], read with the widest the tool is
//! at every height that ends up under that box's top; and clear of every fixture over the whole
//! column, the ones the toolpath ignores too.

use cad_values::{Region2, Vec2};
use solidcraft_math::prelude::*;

use crate::error::ToolpathError;
use crate::fixtures::{Band, FIXTURE_SECTION_TOL, Fixtures, avoid_of};
use crate::grow::winding;

/// How far (mm) off a sawn, rolled or already cut block a tool may rapid down: .100".
pub const BLOCK_ROOM: f64 = 2.54;
/// How far (mm) off a body picked as the stock, which may stand for a casting, a forging or a
/// weldment: .250".
pub const BODY_ROOM: f64 = 6.35;

/// The metal on the table, as boxes in the toolpath's frame.
#[derive(Clone, Debug, PartialEq)]
pub struct Metal {
    /// The box round the stock and the part together, then those of the pieces beside it.
    pub boxes: Vec<([f64; 3], [f64; 3])>,
    /// How far outside them the tool stays ([`BLOCK_ROOM`], [`BODY_ROOM`]).
    pub room: f64,
    /// Where else the same toolpath is run, from here: a table of vises, one part in each.
    pub also_at: Vec<[f64; 3]>,
}

impl Metal {
    /// Whether the tool with its tip at `z` over `at`, its `bands` as [`Column::of`] gives them,
    /// stands outside every box at each height of it that is under the box's top.
    ///
    /// [`Column::of`]: crate::fixtures::Column::of
    pub fn clear_of(&self, at: Vec2, z: f64, bands: &[Band]) -> bool {
        let usable = self.room.is_finite() && self.room >= 0.0 && at.x.is_finite() && at.y.is_finite() && z.is_finite();
        usable
            && !bands.is_empty()
            && !self.boxes.is_empty()
            && self.boxes.iter().all(|(low, high)| {
                let past = |v: f64, k: usize| (low[k] - v).max(v - high[k]).max(0.0);
                let off = Vec2::new(past(at.x, 0), past(at.y, 1)).length();
                low.iter().chain(high).all(|v| v.is_finite())
                    && bands.iter().filter(|b| z + b.low < high[2]).all(|b| off + 1e-9 >= b.radius + self.room)
            })
    }
}

/// Whether the tool may rapid straight down over `at` until its tip is just over `z`: outside the
/// `metal`, and its whole column from there up clear of `fixtures`, at every place the toolpath is
/// run. A setup that names no fixture at all is held by something nobody has said, and one that
/// could not be read may stand anywhere: neither is open.
///
/// # Errors
/// Fixtures that can't be sectioned.
pub fn open_beside(at: Vec2, z: f64, bands: &[Band], metal: &Metal, fixtures: &dyn Fixtures) -> Result<bool, ToolpathError> {
    let all: Vec<&dyn Fixtures> = [Some(fixtures), fixtures.ignored()].into_iter().flatten().collect();
    if all.iter().all(|f| f.names().is_empty()) || all.iter().any(|f| !f.unchecked().is_empty()) {
        return Ok(false);
    }
    for [x, y, up] in [[0.0; 3]].iter().chain(&metal.also_at) {
        let (at, z) = (at + Vec2::new(*x, *y), z + up);
        if !metal.clear_of(at, z, bands) {
            return Ok(false);
        }
        for f in &all {
            let (off, top) = (avoid_of(*f), f.top().unwrap_or(z));
            for b in bands {
                let low = z + b.low - off.axial;
                let near = f.section(low, top.max(low) + 1.0, FIXTURE_SECTION_TOL).map_err(ToolpathError::Fixtures)?;
                if near.iter().any(|(_, r)| reaches(r, at, b.radius + off.radial)) {
                    return Ok(false);
                }
            }
        }
    }
    Ok(true)
}

/// Whether a disc of `radius` round `p` touches `region`.
fn reaches(region: &Region2, p: Vec2, radius: f64) -> bool {
    let inside = winding(&region.outer, p) != 0 && region.holes.iter().all(|h| winding(h, p) == 0);
    inside || region.loops().flat_map(|l| &l.segs).any(|s| s.distance_to(p) < radius)
}

#[cfg(test)]
mod tests {
    use solidcraft_cam_model::{Move, MoveKind, MoveRole};

    use super::*;
    use crate::entry::{ClearEntry, ENTRY_GAP, rapids_down};
    use crate::{Loop2, Seg2, Stop};

    /// Boxes in the way, with others the toolpath ignores, and those that could not be read.
    #[derive(Default)]
    struct Held {
        boxes: Vec<([f64; 3], [f64; 3])>,
        ignored: Option<Box<Held>>,
        unread: bool,
    }

    impl Fixtures for Held {
        fn section(&self, low: f64, high: f64, tol: f64) -> Result<Vec<(String, Region2)>, String> {
            let square = |a: &[f64; 3], b: &[f64; 3]| {
                let at = [(a[0] - tol, a[1] - tol), (b[0] + tol, a[1] - tol), (b[0] + tol, b[1] + tol), (a[0] - tol, b[1] + tol)]
                    .map(|(x, y)| Vec2::new(x, y));
                Region2 { outer: Loop2 { segs: (0..4).map(|i| Seg2::Line { a: at[i], b: at[(i + 1) % 4] }).collect() }, holes: Vec::new() }
            };
            Ok(self.boxes.iter().filter(|(a, b)| a[2] <= high && b[2] >= low).map(|(a, b)| ("vise".to_string(), square(a, b))).collect())
        }
        fn top(&self) -> Option<f64> {
            self.boxes.iter().map(|(_, b)| b[2]).reduce(f64::max)
        }
        fn unchecked(&self) -> Vec<(String, String)> {
            if self.unread { vec![("clamp".into(), "its model is missing".into())] } else { Vec::new() }
        }
        fn names(&self) -> Vec<String> {
            if self.boxes.is_empty() { Vec::new() } else { vec!["vise".into()] }
        }
        fn ignored(&self) -> Option<&dyn Fixtures> {
            self.ignored.as_deref().map(|i| i as &dyn Fixtures)
        }
    }

    /// Jaws along the block's long sides, low on it.
    fn jaws() -> Held {
        Held { boxes: vec![([-10.0, -40.0, -90.0], [130.0, 0.0, -50.0]), ([-10.0, 60.0, -90.0], [130.0, 100.0, -50.0])], ..Held::default() }
    }

    /// A 10 mm end mill out 30 of a 50 mm holder.
    fn tool() -> Vec<Band> {
        let band = |low, high, radius| Band { low, high, radius };
        vec![band(0.0, 20.0, 5.0), band(20.0, 30.0, 5.0), band(30.0, 70.0, 25.0)]
    }

    /// A block 120 by 60, 70 deep, its top at 0.
    fn block(room: f64) -> Metal {
        Metal { boxes: vec![([0.0, 0.0, -70.0], [120.0, 60.0, 0.0])], room, also_at: Vec::new() }
    }

    fn open(x: f64, y: f64, z: f64, metal: &Metal, held: &Held) -> bool {
        open_beside(Vec2::new(x, y), z, &tool(), metal, held).unwrap()
    }

    #[test]
    fn a_way_down_is_open_a_tenth_off_the_block_and_no_nearer() {
        let (block_by, body_by) = (block(BLOCK_ROOM), block(BODY_ROOM));
        assert!(open(-5.0 - 2.54, 30.0, -20.0, &block_by, &jaws()));
        assert!(!open(-5.0 - 2.286, 30.0, -20.0, &block_by, &jaws()), ".090 in off");
        // A casting picked as the stock: .150 in off is too near, .250 is not.
        assert!(!open(-5.0 - 3.81, 30.0, -20.0, &body_by, &jaws()));
        assert!(open(-5.0 - 6.35, 30.0, -20.0, &body_by, &jaws()));
        // Off a corner it is the distance to the corner.
        assert!(!open(-5.0, -5.0, -20.0, &block_by, &jaws()));
        assert!(open(-5.4, -5.4, -20.0, &block_by, &jaws()));
        // Never over the metal, nor where nothing is known of it.
        assert!(!open(60.0, 30.0, -20.0, &block_by, &jaws()));
        assert!(!open(-200.0, 30.0, -20.0, &Metal { boxes: Vec::new(), ..block_by }, &jaws()));
    }

    #[test]
    fn a_holder_that_ends_up_under_the_top_needs_its_own_room() {
        // At -20 the holder is over the block; at -40 it is 10 under its top.
        assert!(open(-10.0, 30.0, -20.0, &block(BLOCK_ROOM), &jaws()));
        assert!(!open(-10.0, 30.0, -40.0, &block(BLOCK_ROOM), &jaws()));
        assert!(open(-25.0 - 2.54, 30.0, -40.0, &block(BLOCK_ROOM), &jaws()));
    }

    #[test]
    fn a_fixture_in_the_column_ignored_unread_or_not_there_at_all_is_fed_past() {
        let at = |held: &Held| open(-10.0, 30.0, -20.0, &block(BLOCK_ROOM), held);
        let clamp = || ([-30.0, 20.0, -10.0], [-6.0, 40.0, 25.0]);
        assert!(at(&jaws()));
        let mut held = jaws();
        held.boxes.push(clamp());
        assert!(!at(&held), "a clamp");
        let ignoring = |other: Held| Held { ignored: Some(Box::new(other)), ..jaws() };
        assert!(!at(&ignoring(Held { boxes: vec![clamp()], ..Held::default() })), "an ignored clamp");
        assert!(!at(&ignoring(Held { unread: true, ..Held::default() })), "an ignored clamp not read");
        assert!(!at(&Held { unread: true, ..jaws() }), "a clamp not read");
        assert!(!at(&Held::default()), "no fixture at all");
        // A jaw taller than the depth, beside the tool but inside the avoid distance.
        let mut held = jaws();
        held.boxes.push(([-20.0, 36.0, -90.0], [0.0, 60.0, -15.0]));
        assert!(!at(&held));
        assert!(open(-10.0, 25.0, -20.0, &block(BLOCK_ROOM), &held));
    }

    #[test]
    fn every_vise_of_the_table_is_asked_for() {
        // The same block in a second vise 160 over: between the two, and past the second one.
        let mut metal = block(BLOCK_ROOM);
        metal.boxes.push(([160.0, 0.0, -70.0], [280.0, 60.0, 0.0]));
        metal.also_at = vec![[160.0, 0.0, 0.0]];
        assert!(open(130.0, 30.0, -20.0, &metal, &jaws()));
        assert!(!open(154.0, 30.0, -20.0, &metal, &jaws()), "beside its own block, against the next one");
        // Something beside the second vise alone.
        let mut held = jaws();
        held.boxes.push(([285.0, 0.0, -90.0], [300.0, 60.0, 10.0]));
        assert!(!open(130.0, 30.0, -20.0, &metal, &held));
        assert!(open(130.0, 30.0, -20.0, &Metal { also_at: Vec::new(), ..metal }, &held));
    }

    #[test]
    fn a_way_down_beside_the_metal_is_rapid_to_just_over_the_depth_and_fed_from_there() {
        let entry = ClearEntry::of(&crate::fixtures::tests::end_mill(), Some(0.0), 0.0, 0.0, None).unwrap();
        let feeds = |x: f64, stops: &[f64]| {
            let mut moves = vec![
                Move::rapid([x, 30.0, 25.0]),
                Move::linear([x, 30.0, -20.0], 300.0, MoveRole::Plunge),
                Move::linear([130.0, 30.0, -20.0], 1000.0, MoveRole::Cut),
            ];
            moves.splice(1..1, stops.iter().map(|z| Move::linear([x, 30.0, *z], 300.0, MoveRole::Plunge)));
            let (metal, held) = (block(BLOCK_ROOM), jaws());
            let made = rapids_down(&moves, &entry, &|at, z| open_beside(at, z, &tool(), &metal, &held), Stop::NEVER).unwrap();
            let mut z = 25.0;
            let mut fed = 0.0;
            for m in &made {
                fed += if m.kind == MoveKind::Rapid { 0.0 } else { (z - m.to[2]).max(0.0) };
                z = m.to[2];
            }
            fed
        };
        for stops in [&[][..], &[0.0][..], &[4.0, -10.0][..]] {
            assert!((feeds(-8.0, stops) - ENTRY_GAP).abs() < 1e-9, "{stops:?}");
            // Too near: down to the stock's top at most.
            assert!(feeds(-7.0, stops) > 20.0, "{stops:?}");
        }
    }
}
