//! A facing toolpath can save the faces or edges it stays inside of
//! (`manufacture.setups[].operations[]` `strategy: "face"`, key `outline`: a list of names). Left
//! out of the file when empty, which is what an older design means: the whole stock is faced. The
//! last release does not know the `manufacture` key: it warns about the newer format, opens the
//! design, and keeps `manufacture` as it was read when it saves.
