//! A vise's use in a CAM setup's `workholding` can carry `jaws`: `{component, made, opening}`, the
//! component of the design its soft jaws are, as cut to the part, a digest of its bodies as they
//! were cut, and how far the vise was open then, in mm. Left out when unset; an older design has
//! none, its jaws are cut from the library's blank ones as before, and opening it makes no component.
//! The last release does not know the key: it warns about the newer format, opens the design with
//! the component as any other, cuts the jaws from the blank ones, and keeps `manufacture` as it was
//! read when it saves.
