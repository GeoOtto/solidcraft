//! An operation's height reference (`passes.height_refs.top`, `.bottom`, `.clearance` and
//! `.retract` of `manufacture.setups[].operations[]`) can be measured from `{"kind":
//! "fixture_top"}`: the highest point of what holds the part in its setup, or from `{"kind":
//! "fixture_face", "fixture", "body", "face"}`: a flat face of a library fixture there. The height as it was
//! last worked out is still saved beside it (`passes.top` and the others). An older design has none
//! and opens unchanged. The last release does not know the kind: it warns about the newer format,
//! opens the design, and keeps `manufacture` as it was read when it saves.
