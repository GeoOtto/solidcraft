//! An operation's clearance or retract reference (`passes.height_refs.clearance` and `.retract` of
//! `manufacture.setups[].operations[]`) can carry `"lost_over_top"`, a number of mm: what it is
//! measured from can't be found any more, it went up with the top, and this is how far over the
//! top it was before that. The height itself is still saved as a number, so a build from before
//! this change uses the same one and only loses the mark. An older design has none and opens
//! unchanged.
