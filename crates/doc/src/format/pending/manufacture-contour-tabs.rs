//! A 2D contour operation can save holding tabs (`manufacture.setups[].operations[].strategy.tabs`,
//! on `strategy: "contour2d"`): a `placement` (`kind: "even"` with a `count`, or `kind: "at"` with
//! picked `points` in design coordinates), the tab `width` and `height` in mm, and `ramp` (ramp
//! over each tab rather than lift straight up). An older design has no tabs and opens unchanged.
//! The last release does not know the key: it warns about the newer format, opens the design, and
//! keeps `manufacture` as it was read when it saves.
