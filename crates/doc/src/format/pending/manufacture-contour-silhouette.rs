//! A 2D contour can save what it goes round the whole outline of
//! (`manufacture.setups[].operations[]` `strategy: "contour2d"`, key `silhouette`: the part, named
//! bodies or named faces). It is left out of the file when edges are picked; an older design has
//! none and cuts its picked edges as it did. The last release does not know the `manufacture` key:
//! it warns about the newer format, opens the design, and keeps `manufacture` as it was read when
//! it saves.
