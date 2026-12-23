//! A 2D contour operation can cut only its picked edges as open chains
//! (`manufacture.setups[].operations[]` `strategy: "contour2d"`, key `open_chain: true`) instead
//! of the whole face loop each picked edge lies on. Left out of the file when false; an older
//! design has none and opens unchanged (one picked edge still cuts its whole loop). The last
//! release does not know the `manufacture` key: it warns about the newer format, opens the
//! design, and keeps `manufacture` as it was read when it saves.
