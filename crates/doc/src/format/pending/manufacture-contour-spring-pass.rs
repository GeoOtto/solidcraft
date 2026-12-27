//! A 2D contour can save that its last finishing pass is run a second time
//! (`manufacture.setups[].operations[]` `strategy: "contour2d"`, key `spring_pass: true`). Left out
//! of the file when false, which is what an older design means. The last release does not know the
//! `manufacture` key: it warns about the newer format, opens the design, and keeps `manufacture` as
//! it was read when it saves.
