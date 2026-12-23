//! A Parallel or Steep and Shallow 3D operation can have `cover_undrilled`: its passes go over a hole
//! the stock before it still fills, and into it once it is drilled. Missing means off. The last
//! release does not know the field: it warns about the newer format, opens the design, and keeps
//! `manufacture` as it was read when it saves.
