//! A 3D Adaptive, Parallel or Steep and Shallow operation can have `cap_openings` (mm, the widest opening
//! in the part's top it rides over) and `cover_undrilled` (it passes over round holes the stock before it
//! still fills). Missing means none and off, so a saved toolpath keeps what it cut. The last release does
//! not know the fields: it warns about the newer format, opens the design, and keeps `manufacture` as it
//! was read when it saves.
