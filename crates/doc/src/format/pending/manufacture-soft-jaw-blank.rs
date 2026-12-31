//! The jaws a setup picked for a vise (`pair` in a jaw set of its own copy of the vise, see
//! `manufacture-jaw-pair`) can carry `blank`: two soft jaws, the fixed side's and the moving side's,
//! each `{thickness, height, width}` in mm, that go on in place of the vise's own. `own` in each is
//! the jaw it takes the place of, as read off the vise's model. Left out when there are none; an
//! older design has no such key and opens unchanged.
//! The last release does not know the key: it warns about the newer format, opens the design, and
//! keeps `manufacture` as it was read when it saves.
