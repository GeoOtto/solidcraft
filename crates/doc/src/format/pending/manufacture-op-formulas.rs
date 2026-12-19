//! A design's machining operations can keep what was typed into a length box: `formulas` on an
//! operation (`manufacture.setups[].operations[]`), a list of `{"field", "text", "unit"}` (`unit`
//! `"mm"` or `"inch"`), written only when not empty, beside the numbers saved as before. An older
//! design has none and opens unchanged (every box holds its number). The last release does not
//! know the field: it warns about the newer format, opens the design, and keeps `manufacture` as
//! it was read when it saves.
