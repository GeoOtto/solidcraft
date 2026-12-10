//! A 3D Contour operation can have `slope` (radians from flat: only walls steeper than this are
//! contoured; missing means 30°), `cusp` (a scallop height to space the levels by; missing uses
//! the stepdown) and `spiral` (missing means off). 3D Contour now makes a toolpath: Steep and
//! Shallow's steep side alone. The last release does not know the fields: it warns about the newer
//! format, opens the design, and keeps `manufacture` as it was read when it saves.
