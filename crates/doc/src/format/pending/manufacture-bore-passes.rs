//! A bore can save how many passes it makes, counted in from the wall
//! (`manufacture.setups[].operations[]` `strategy: "bore"`, key `radial_passes`). Left out of the
//! file when not set; an older design has none and its bores clear the whole hole as before. The
//! last release does not know the `manufacture` key: it warns about the newer format, opens the
//! design, and keeps `manufacture` as it was read when it saves.
