//! An operation's height reference (`passes.height_refs.*` of `manufacture.setups[].operations[]`)
//! can carry `"follows": true`: nobody typed that height, it was worked out. The height itself is
//! still `from` and `offset`, so a build from before this change only loses the mark. An older
//! design has none and opens unchanged, its heights as typed.
//!
//! On a bore's `bottom` the mark also says how deep each hole goes: to its own wall's end, and
//! `offset` is the deepest of them. A build from before that bores every hole to `offset`, as it
//! always did.
