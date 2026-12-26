//! A 2D contour can save that its roughing passes run their whole length
//! (`manufacture.setups[].operations[]` `strategy: "contour2d"`, key `full_passes: true`). Left out
//! of the file when false: two or more roughing passes are then cut only where stock stands. An
//! older design has no such key; its contours of picked edges, whose passes all ran whole, are cut to
//! the stock the next time they are generated, as its whole loops already were. The last release does
//! not know the `manufacture` key: it warns about the newer format, opens the design, and keeps
//! `manufacture` as it was read when it saves.
