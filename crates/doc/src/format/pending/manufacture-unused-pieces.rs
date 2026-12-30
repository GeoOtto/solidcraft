//! A vise, cut jaws or stock that a person changed in the design stays there when no setup uses it
//! any more, and the program keeps its component (`manufacture.unused_pieces`, a list of component
//! ids, left out when there is none), so an export or a parts list of the whole design goes on
//! leaving it out. An older design has no key and opens unchanged. The last release does not know
//! the key: it warns about the newer format, opens the design, and keeps `manufacture` as it was
//! read when it saves.
