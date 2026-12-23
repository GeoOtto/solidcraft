//! A use in a CAM setup's `workholding` can carry `idle` (it holds no stock and stands on what its
//! `config.on` names: the second vise on a riser) and `group` (`{id, assembly, name, proshop?}`: the
//! built fixture it came in with). `config.on` can carry `at`, a free place on the other fixture
//! used in place of its station. Each is left out when unset; an older design has none of them and
//! opens unchanged.
//! The last release does not know the keys: it warns about the newer format, opens the design, and
//! keeps `manufacture` as it was read when it saves.
