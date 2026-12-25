//! A fixture's `opening` of kind `to_stock` in a CAM setup can carry `on_part: true`: the jaws
//! close on the part an earlier setup cut, not on the box of the bar it came from. Left out when
//! false; an older design has none and its vises close as before. A setup's `findings[]` can hold
//! `{"kind": "jaws_on_part_sides", "fixture", "by": mm}`.
//! The last release passes over the key and draws the jaws on the bar; it reads the finding as one
//! it does not know.
