//! A Steep and Shallow 3D operation can have `spiral` (true: where one closed steep contour has
//! one closed contour below it, the tool goes down to it over one lap instead of stepping down).
//! It is written only when on; missing means off. The last release does not know the field: it
//! warns about the newer format, opens the design, and keeps `manufacture` as it was read when it
//! saves.
