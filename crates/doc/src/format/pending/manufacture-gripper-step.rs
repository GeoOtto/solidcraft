//! `pair` of a jaw set in a setup's own copy of a vise (`workholding[].def.jaw_sets[]`, see
//! `manufacture-jaw-pair`) can carry `step`: `{deep, back}` in mm, a gripper step cut in the vise's
//! own two jaws, its floor `deep` under their top and its edge `back` behind their face,
//! undercut at 45 degrees. The set then names no bodies. Left out when nothing is cut; an older
//! design has none and its jaws stand as before. A fixture library never holds such a set.
//! The last release does not know the key: it warns about the newer format, opens the design,
//! draws and checks the jaws uncut, with the stock a step's `back` inside them, and keeps
//! `manufacture` as it was read when it saves.
