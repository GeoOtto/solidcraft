//! A Steep and Shallow, 3D Contour or 3D Adaptive operation can have `past_part` (mm): how far the tool's tip goes
//! past the part's own lower edge at each place, never lower than the bottom height. Written only when
//! set; missing means down to the bottom height everywhere, as before. The last release does not know
//! the field: it warns about the newer format, opens the design, and keeps `manufacture` as it was read
//! when it saves.
