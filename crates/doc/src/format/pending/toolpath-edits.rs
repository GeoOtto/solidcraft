//! A design's machining program can save hand edits on each operation (`manufacture.setups[].
//! operations[].edits`): an ordered list of changes to the generated toolpath (trim by a
//! boundary, delete passes or a stretch of one, split, reverse, move a pass, links, leads), each
//! with an `id`, an `on` switch and the pass or boundary it names. Toolpath findings can now be
//! `edit_skipped` and `edit_left_uncut`. An older design has no edits and opens unchanged. The
//! last release does not know the key: it warns about the newer format, opens the design, and
//! keeps `manufacture` as it was read when it saves.
