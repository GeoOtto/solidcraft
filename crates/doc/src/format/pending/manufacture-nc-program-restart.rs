//! An NC program that goes on with the part a stopped program left on the machine says so
//! (`manufacture.nc_programs[].restart`: `true`). The key is left out of every other program. An older
//! design has no key and opens unchanged. The last release does not know the key: it warns about the
//! newer format, opens the design, and keeps `manufacture` as it was read when it saves. A Preview that
//! knows the programs but not this key drops it on saving: the program is then listed as a try of a
//! part of the setup, with the toolpaths it had and without the stop at its start.
