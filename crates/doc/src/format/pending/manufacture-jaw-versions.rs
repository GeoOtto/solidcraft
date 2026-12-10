//! A fixture copied into a setup (`manufacture.setups[].workholding[].def.jaw_sets[]`) can carry a
//! jaw version drawn in its own model file: `model` (`{"path", "sha256"}`, relative to the
//! fixture library folder), `frame` (where that file sits in the fixture model's frame) and
//! `replaces` (names of the fixture model's bodies the version stands in for), and a fixture's
//! configuration can say `plain_jaws: true` (fit no jaw set, pick none by itself). Each is written
//! only when set. An older design has none and opens unchanged. The last release does not know
//! the fields: it warns about the newer format, opens the design, and keeps `manufacture` as it
//! was read when it saves.
