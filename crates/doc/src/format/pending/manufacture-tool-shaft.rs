//! A design's machining tools can describe the body above the neck: `shaft` on a tool
//! (`manufacture.tools[]`), a list of `{"height", "lower_diameter", "upper_diameter"}` in mm from
//! the top of the shoulder up, bottom segment first, written only when not empty. An older design
//! has none and opens unchanged (the body is the neck, then the shank). The last release does not
//! know the field: it warns about the newer format, opens the design, and keeps `manufacture` as
//! it was read when it saves.
