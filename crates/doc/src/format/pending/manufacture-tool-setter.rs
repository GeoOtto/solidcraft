//! A design's machines can say whether they have a tool setter on the table: `tool_setter` on a
//! machine (`manufacture.machines[]`), true or false, written only when known. An older design has
//! none and opens unchanged (not known, so a tool break check posts with a warning). The last
//! release does not know the field: it warns about the newer format, opens the design, and keeps
//! `manufacture` as it was read when it saves.
