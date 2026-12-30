//! A jaw set in a setup's own copy of a vise (`workholding[].def.jaw_sets[]`) can carry `pair`:
//! `{fixed?, moving?, moving_model?, moving_frame?}`, two different jaws picked one by one. `fixed`
//! and `moving` name the jaw sets they are from (none: the jaw the vise's own model shows), and
//! `moving_model` and `moving_frame` say where the moving jaw is drawn, as the set's `model` and
//! `frame` then say it for the fixed one. The set's other fields hold what the two come to together.
//! Left out on every other set; an older design has none and its jaws stand as before. A setup's
//! `findings` can say `jaws_mixed`. A fixture library never holds such a set.
//! The last release does not know the key: it warns about the newer format, opens the design,
//! looks for both jaws in the fixed one's file, and keeps `manufacture` as it was read when it
//! saves.
