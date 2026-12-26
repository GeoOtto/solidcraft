//! A setup's findings (`manufacture.setups[].findings[]`) can hold `{"kind": "piece_not_copied",
//! "fixture", "jaws": bool, "from", "component"}`: the setup was made as the next part of `from`'s op,
//! and its own copy of a plate or soft jaws (`component`, null until it is made) came without what a
//! person had changed on the first one by hand. An older design has none and opens unchanged; a build
//! from before this change reads it as a finding it does not know and still says there is a warning.
