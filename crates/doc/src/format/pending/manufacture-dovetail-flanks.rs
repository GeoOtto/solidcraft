//! A design's machining program can hold a dovetail flanks operation: an operation whose
//! strategy is `dovetail_flanks` (`manufacture.setups[].operations[].kind`, as `{"strategy":
//! "dovetail_flanks", "tenon": {...}, "at": [x, y, z], "radial_stock", "axial_stock",
//! "radial_passes", "stepover", "direction", "passes": {...}}` under `three_axis` or
//! `positional`), the two flanks of a dovetail tenon cut in the pre-op that makes it. `tenon` is
//! the same object as a box stock's `tenon`; `at` is its root's middle in WCS mm. An older design
//! has none and opens unchanged. The last release does not know the strategy: it warns about the
//! newer format, opens the design, and keeps `manufacture` as it was read when it saves.
