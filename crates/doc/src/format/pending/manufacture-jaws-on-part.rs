//! A fixture's `opening` of kind `to_stock` in a CAM setup can carry `on_part: true`: the jaws
//! close on the part an earlier setup cut, not on the box of the bar it came from. Left out when
//! false; an older design has none and its vises close as before. A setup's `findings[]` can hold
//! `{"kind": "jaws_on_part_sides", "fixture", "by": mm}` and
//! `{"kind": "stock_left_where_held", "fixture", "on_bed": bool, "by": mm or null}`. A `value`
//! opening with `on_part: true` is typed round the part; without it, round the bar as before.
//! Beside `on_part: true` a `to_stock` opening can carry `past: [x, y, x, y]`, mm: how far the stock
//! that setup left stands past the part's -X, -Y, +X and +Y sides, for jaws closed on it. A build
//! that knows only `on_part` closes them on the part. Findings also:
//! `{"kind": "jaws_not_on_stock_left", "fixture"}`.
//! The last release passes over the key and draws the jaws on the bar; it reads the findings as ones
//! it does not know.
