//! A design's machining program can save where each machine's table is and how big it is
//! (`manufacture.machines[].table`: the `middle` of its top in machine coordinates, its `size`,
//! `round`, whether it was `measured`, and the `source` of the numbers). An older design has none:
//! its machines read as "table not known", nothing is filled in for them, and it opens unchanged.
//! The last release does not know the key: it warns about the newer format, opens the design, and
//! keeps `manufacture` as it was read when it saves.
