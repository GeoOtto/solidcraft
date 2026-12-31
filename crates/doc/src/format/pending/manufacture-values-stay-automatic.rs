//! A toolpath can save which of its numbers nobody typed (`manufacture.setups[].operations[].auto`: a
//! list of names such as `stepover`), so they go on following the tool, the stock and the picks. Left
//! out of the file when there is none. An older design has no such key: its numbers stay as saved. The
//! last release does not know the `manufacture` key: it warns about the newer format, opens the design,
//! and keeps `manufacture` as it was read when it saves.
