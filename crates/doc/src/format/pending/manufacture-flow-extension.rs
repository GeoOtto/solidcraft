//! A Flow operation can have `extension` (mm: how far each pass carries on past the edges of the
//! picked faces, straight on in line with them; George, 2026-12-25: "can we get tangential
//! exetention in flow?"). Missing means 0, passes that stop at the edges. The last release does not
//! know the field: it warns about the newer format, opens the design, and keeps `manufacture` as it
//! was read when it saves.
