//! An operation's height reference (`passes.height_refs.clearance` and `.retract` of
//! `manufacture.setups[].operations[]`) can carry `"follows": true`: nobody typed that height, it
//! was set over the part, the stock and the fixtures, and is set again when the operation's form is
//! opened. The height itself is still `from` and `offset`, so a build from before this change cuts
//! at the same height and only loses the mark. An older design has none and opens unchanged, its
//! heights as typed.
