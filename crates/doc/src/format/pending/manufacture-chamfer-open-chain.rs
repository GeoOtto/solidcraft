//! A 2D chamfer operation can chamfer only its picked edges as open chains
//! (`manufacture.setups[].operations[]` `strategy: "chamfer2d"`, key `open_chain: true`) instead
//! of the whole loop each picked edge lies on, as a 2D contour can. Left out of the file when
//! false; an older design has none and opens unchanged. The last release does not know the
//! `manufacture` key: it warns about the newer format, opens the design, and keeps `manufacture`
//! as it was read when it saves.
