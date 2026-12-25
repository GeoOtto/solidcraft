//! A probing operation can save how deep it measures
//! (`manufacture.setups[].operations[].kind` probe strategy, key `depth`: how far the ball's tip
//! goes below the top of the walls measured, mm). The key is written only when a depth is typed,
//! so an older design has none and opens unchanged: its depth is worked out as before. The last
//! release does not know the key: it warns about the newer format, opens the design, and keeps
//! `manufacture` as it was read when it saves.
