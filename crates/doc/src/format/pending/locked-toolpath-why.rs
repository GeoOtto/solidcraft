//! An imported toolpath (`{"strategy": "locked", ...}`) can say why it came in as moves only and
//! can't be edited (`why`, one line of text, at most 300 characters). It is left out when nobody
//! said, and an older design has none and opens unchanged. The last release does not know the
//! field: it warns about the newer format, opens the design, and keeps `manufacture` as it was
//! read when it saves.
