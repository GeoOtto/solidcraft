//! A 2D Adaptive operation can have `corner_to_leave` (mm), as 3D Adaptive has: the radius left where the
//! walls meet the floor and the part is drawn sharp. Written only when set; missing means the tool's own
//! corner radius, as before. The last release does not know the field: it warns about the newer format,
//! opens the design, and keeps `manufacture` as it was read when it saves.
