//! A drilling operation can save the flat face its holes are drilled down to (`strategy: "drill"`,
//! key `bottom_face`, a face reference). It is left out of the file when not picked; an older
//! design has none and drills each hole as it did. The last release does not know the `manufacture`
//! key: it warns about the newer format, opens the design, and keeps `manufacture` as it was read
//! when it saves.
