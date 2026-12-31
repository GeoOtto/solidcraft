//! An NC program's last post says what it was made from, thing by thing
//! (`manufacture.nc_programs[].last_post.from`: a list of `{what, id, print}`), so that a design
//! opened again tells what was changed since. An older design has no key and opens unchanged: such a
//! program says it was not checked. The last release does not know the key: it warns about the newer
//! format, opens the design, and keeps `manufacture` as it was read when it saves. A Preview that
//! knows the programs but not this key drops it on saving, and the program is not checked again.
