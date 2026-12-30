//! An operation can say its holes are every one of some diameters
//! (`manufacture.setups[].operations[].same_size`: `sizes` in mm and `left_out`, the holes taken out by
//! hand); the key is left out when there is none, as in every operation saved before it was. The picks
//! stay where they were, all of them named. An older design opens unchanged. The last release does not
//! know the key: it warns about the newer format, opens the design, cuts the same holes, and keeps
//! `manufacture` as it was read when it saves.
