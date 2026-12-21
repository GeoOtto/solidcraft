//! A setup's zero picks (`manufacture.setups[].zero_from`) can set only some of the setup's axes:
//! `{"on": "axes", "axes": ["x", "y"], "pick": {...}}` wraps another pick, `{"on": "side", "of":
//! "stock" | "part", "axis": "z", "side": "min" | "mid" | "max"}` takes one axis from a side of
//! the stock's or the part's box, and a face pick can name a clicked spot on it (`{"kind":
//! "on_face", "name": ..., "at": [x, y, z]}`). An older design has none of these and opens
//! unchanged. The last release reads such a pick as one it does not know: the zero stays where
//! `wcs.origin` put it and is shown as not checked.
