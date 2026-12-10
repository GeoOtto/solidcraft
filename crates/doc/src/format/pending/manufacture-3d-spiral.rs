//! A Steep and Shallow 3D operation can have `spiral` (true: where one closed steep contour has
//! one closed contour below it, the tool goes down to it over one lap instead of stepping down;
//! George, 2026-12-09: a spiral option for steep walls, for steel). Missing means off. The last
//! release does not know the field: it warns about the newer format, opens the design, and keeps
//! `manufacture` as it was read when it saves.
