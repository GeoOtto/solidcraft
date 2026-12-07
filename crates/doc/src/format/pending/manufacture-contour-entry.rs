//! A 2D contour operation can save where its loops start (`manufacture.setups[].operations[]`
//! `strategy: "contour2d"`, key `entry`): a point picked on the part, in design coordinates (mm),
//! each loop starting at its point nearest it. Left out of the file when not set; an older design
//! has none and opens unchanged. The last release does not know the `manufacture` key: it warns
//! about the newer format, opens the design, and keeps `manufacture` as it was read when it saves.
