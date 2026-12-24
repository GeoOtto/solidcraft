//! A Drill operation can save `tip_through` (drill the point's own length deeper so the full
//! diameter goes through) and `break_through` (a non-negative length drilled further still) in
//! `manufacture.setups[].operations[].strategy` when it is a drill. An older design has neither key
//! and reads as off and 0, so it opens and drills unchanged. The last release does not know the
//! keys: it warns about the newer format, opens the design, and keeps `manufacture` as it was read
//! when it saves.
