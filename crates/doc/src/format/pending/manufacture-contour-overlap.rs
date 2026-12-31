//! A 2D contour can save how far a closed pass runs on past where it started
//! (`manufacture.setups[].operations[]` `strategy: "contour2d"`, key `passes.overlap`, mm). Left out of
//! the file when 0. An older design has no such key: its passes come off where they started, as they
//! did. The last release does not know the `manufacture` key: it warns about the newer format, opens the
//! design, and keeps `manufacture` as it was read when it saves.
