//! An operation can save which of its speeds, feeds and steps the shop's speeds-and-feeds table
//! filled in, and where each came from (`manufacture.setups[].operations[].feeds_filled`: a list of
//! `{field, from}`). An older design has none: nothing in it was filled, and it opens unchanged.
//! The last release does not know the key: it warns about the newer format, opens the design, and
//! keeps `manufacture` as it was read when it saves.
