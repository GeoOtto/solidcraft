//! A Parallel or Steep and Shallow 3D operation can have `cap_openings`: the widest opening in the
//! part's top (mm) its passes ride over on a cap that follows the surface, instead of dropping in
//! (George, 2026-12-09: "avoid holes if i want"). Missing means none. The last release does not
//! know the field: it warns about the newer format, opens the design, and keeps `manufacture` as
//! it was read when it saves.
