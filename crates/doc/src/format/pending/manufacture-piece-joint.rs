//! A use in a CAM setup's `workholding` can carry `joint`: `{own, target, to?, offset?, angle?, flip?}`,
//! where the point `own` of the fixture (a frame of its model) meets `target`, their directions
//! facing each other. Without `to`, `target` is a frame of the model of the fixture `config.on`
//! names; with `to: {to, facing, near?, along, out}` it is a place of the part or stock, last read
//! in the setup's WCS. The place it gives is also written in `config.on.at` or `at`. Left out when
//! unset; an older design has none and its fixtures stand as before. A setup's `findings` can say
//! `joint_tilts_table`.
//! The last release does not know the key: it warns about the newer format, opens the design,
//! stands the fixture where the joint last put it, and keeps `manufacture` as it was read when it
//! saves.
