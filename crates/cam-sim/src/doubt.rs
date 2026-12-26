//! Places where a solid cannot surely say on which side of it a point is.
//!
//! A part's body tells a point's side by a line cast through it, and on a body that does not
//! quite hold together that can be wrong. It has a second way to it, by the way the point lies
//! off the faces nearest it ([`Doubt`]). Where the two disagree a check must neither call the
//! place clear nor call it a gouge, and must say so.
//!
//! An [`Obstacle`](crate::Obstacle) answers one number, so which of the two readings that is
//! goes with who asks ([`Reading`]): the check first takes such a place as clear of the solid
//! and keeps count of them ([`read_as_clear`]), so a gouge it finds is one both ways agree on; then it
//! looks again at just those poses with the place taken as in the solid, and what it finds deeper
//! than before is what it could not tell ([`crate::PartReport::unsure`]).

use std::cell::Cell;

/// How much further than a check's tolerance a place may be in the solid by one of the two ways
/// before that one is believed, mm (.004 in): so far in, a gouge is a gouge.
pub const DEEP: f64 = 0.1016;

/// A place whose side the solid's two ways do not agree on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Doubt {
    /// How far it is from the solid's surface, on whichever side, mm.
    pub off: f64,
    /// Whether one of the two says it is in the solid. Where none does, one says it is not and
    /// the other cannot tell.
    pub in_solid: bool,
}

/// What a place in doubt is taken as.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Reading {
    /// As the solid itself tells it: in the solid if either way says so. Outside of a check.
    Either,
    /// Clear of the solid, unless one way says it is in it deeper than this, mm.
    Clear { unless: f64 },
    /// In the solid.
    In,
}

thread_local! {
    static READING: Cell<Reading> = const { Cell::new(Reading::Either) };
    static NOTED: Cell<u64> = const { Cell::new(0) };
}

/// Puts the reading back when it goes.
pub(crate) struct Kept(Reading);

impl Drop for Kept {
    fn drop(&mut self) {
        READING.set(self.0);
    }
}

/// Until what this returns is dropped, places in doubt asked on this thread are clear of the
/// solid, but for those that one way puts more than `tolerance` and [`DEEP`] in it.
pub(crate) fn taken_as_clear(tolerance: f64) -> Kept {
    Kept(READING.replace(Reading::Clear { unless: tolerance + DEEP }))
}

/// Until what this returns is dropped, places in doubt asked on this thread are in the solid.
pub(crate) fn taken_as_in() -> Kept {
    Kept(READING.replace(Reading::In))
}

/// How many places in doubt have been taken as clear on this thread.
#[must_use]
pub fn read_as_clear() -> u64 {
    NOTED.get()
}

/// The signed distance to give for a place in doubt, for the check asking on this thread: a solid
/// calls this on the thread it was asked on, not on ones it spreads the work over.
#[must_use]
pub fn read(doubt: Doubt) -> f64 {
    let in_solid = match READING.get() {
        Reading::Either => doubt.in_solid,
        Reading::Clear { unless } => doubt.in_solid && doubt.off > unless,
        Reading::In => return -doubt.off,
    };
    if in_solid {
        return -doubt.off;
    }
    NOTED.set(NOTED.get().wrapping_add(1));
    doubt.off
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_place_in_doubt_reads_as_the_one_asking_takes_it() {
        let (metal, air) = (Doubt { off: 0.05, in_solid: true }, Doubt { off: 0.05, in_solid: false });
        assert_eq!((read(metal), read(air)), (-0.05, 0.05));
        {
            let _clear = taken_as_clear(0.01);
            let before = read_as_clear();
            assert_eq!((read(metal), read(air), read_as_clear() - before), (0.05, 0.05, 2));
            // Deeper than the tolerance and .004 in by one of them it is in the solid, uncounted.
            assert_eq!((read(Doubt { off: 0.112, ..metal }), read(Doubt { off: 0.111, ..metal })), (-0.112, 0.111));
            assert_eq!(read_as_clear() - before, 3);
            {
                let _in = taken_as_in();
                assert_eq!((read(metal), read(air)), (-0.05, -0.05));
            }
            assert_eq!(read(metal), 0.05);
        }
        assert_eq!(read(metal), -0.05);
    }
}
