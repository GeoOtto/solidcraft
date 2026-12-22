//! A use in a CAM setup's `workholding`, and a library fixture's saved setups, can carry
//! `config.cut` (`{into, clearance}`: the jaws are cut to the part, which goes `into` mm into each
//! with `clearance` mm round it). Left out when the jaws are used as they are; an older design has
//! none and opens unchanged. The last release does not know the key: it warns about the newer
//! format, opens the design, and keeps `manufacture` as it was read when it saves.
