//! A vise's jaw set in a setup's workholding can carry `grip_inset` (mm): how far its grip faces
//! (gripper lips cut into the jaws) stand back from the jaw faces the opening is measured at;
//! below 0 they stand forward of them (stepped soft jaws). Left out when it has none. An older
//! design has no such key and opens unchanged.
//! The last release does not know the key: it warns about the newer format, opens the design, and
//! keeps `manufacture` as it was read when it saves.
