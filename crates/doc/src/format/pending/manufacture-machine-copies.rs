//! A CAM setup can carry `copy_of`: the id of the setup it was copied from for another machine, and
//! each of its operations `copy_of`: the id of the operation it was copied from. Left out when
//! unset; an older design has none, and its setups are each an op of their own.
//! The last release does not know the keys: it warns about the newer format, opens the design with
//! the copy as a setup of the same name, and keeps `manufacture` as it was read when it saves.
