//! A Parallel or Steep and Shallow operation can have `slope_from` and `slope_to`, and a 3D Contour
//! `slope_to`: only faces between those slopes (radians from flat) are finished. A Steep and Shallow
//! can have `shallow_passes`: `follow_edge` runs its shallow passes in from the edge. Each is written
//! only when it isn't the old way; missing means every slope, and straight rows. The last release does
//! not know the fields: it warns about the newer format, opens the design, and keeps `manufacture` as
//! it was read when it saves.
