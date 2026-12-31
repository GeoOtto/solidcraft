//! A drilling can save that its point and its break through go only past the holes open below
//! (`manufacture.setups[].operations[]` `strategy: "drill"`, key `through_only`, true or false). Left out
//! of the file when false. An older design has no such key: its drillings go past every hole, as they
//! did. The last release does not know the `manufacture` key: it warns about the newer format, opens the
//! design, and keeps `manufacture` as it was read when it saves.
