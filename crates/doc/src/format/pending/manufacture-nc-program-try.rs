//! An NC program that holds a part of its setup says it is a try, and of what
//! (`manufacture.nc_programs[].try_as`: `"R"`, `"S"`, `"F"`, `"D"` or `"T"`). The key is left out of a
//! setup's own program. An older design has no key and opens unchanged. The last release does not know
//! the key: it warns about the newer format, opens the design, and keeps `manufacture` as it was
//! read when it saves. A Preview that knows the programs but not this key drops it on saving: the try is
//! then listed as the setup's program, with the toolpaths it had.
