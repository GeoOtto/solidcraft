//! A 3D Adaptive operation can have `cover_undrilled` (its passes go over a hole the stock before it
//! still fills) and `cap_openings` (the widest opening in the part's top they ride over). Missing
//! means off. The last release does not know the fields: it warns about the newer format, opens the
//! design, and keeps `manufacture` as it was read when it saves.
