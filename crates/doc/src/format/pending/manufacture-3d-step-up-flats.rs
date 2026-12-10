//! A 3D Adaptive operation can have `fine_stepdown` (mm: after the levels, each space between two
//! levels is cut again from the bottom up in steps of at most this, where the part's slope left
//! steps; George, 2026-12-10: "Our 3d adaptive lacks the step up") and `flats` (true: a level is
//! added just above every flat face facing up; George: "I also want it to detect where flats
//! are"). Missing means off. The last release does not know the fields: it warns about the newer
//! format, opens the design, and keeps `manufacture` as it was read when it saves.
