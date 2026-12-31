//! A design can save, with each customer print put on its model (`manufacture.prints[].aside`), the
//! print's texts that call out nothing on the part: each one's words, what it belongs to
//! (`title_block`, `table`, `revision`, `label`), its page and its box there. They have no balloon.
//! A design without it lists none until its print is read again. The last release does not know the
//! print records at all: it warns about the newer format, opens the design and keeps `manufacture` as
//! it was read when it saves.
