//! A 2D chamfer operation can cut a round instead of a chamfer and say how fine its steps are
//! (`manufacture.setups[].operations[]` `strategy: "chamfer2d"`, keys `profile` and `cusp`):
//! `profile` is `"radius"` for an edge round of radius `width` (left out of the file for a
//! chamfer), and `cusp` is the largest ridge in mm left between steps when the edge is cut in
//! steps (always written; a file without it reads as 0.0254 mm, 0.001 in). An older design opens
//! unchanged as a chamfer. The last release does not know the `manufacture` key: it warns about
//! the newer format, opens the design, and keeps `manufacture` as it was read when it saves.
