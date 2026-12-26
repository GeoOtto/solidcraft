//! An operation's height reference (`passes.height_refs.top`, `.bottom`, `.clearance` and `.retract` of
//! `manufacture.setups[].operations[]`) can carry `"follows": true`: nobody typed that height, it
//! was set from the picks, the part, the stock and the fixtures, and is set again when the operation's form is
//! opened. The height itself is still `from` and `offset`, so a build from before this change cuts
//! at the same height and only loses the mark. An older design has none and opens unchanged, its
//! heights as typed.
//!
//! On a bore's `bottom` the mark also says how deep each hole goes: to its own wall's end, and
//! `offset` is the deepest of them. A build from before that bores every hole to `offset`, as it
//! always did.
