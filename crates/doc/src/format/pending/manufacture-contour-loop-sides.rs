//! A 2D contour can save loops that are cut on another side than its own
//! (`manufacture.setups[].operations[]` `strategy: "contour2d"`, key
//! `sides: [{"edge": <pick>, "side": "outside" | "inside" | "on"}]`), each named by one of the picks
//! on it. Left out of the file when empty; an older design has none and opens unchanged (every loop
//! on `side`). The last release does not know the `manufacture` key: it warns about the newer
//! format, opens the design, and keeps `manufacture` as it was read when it saves.
