//! A setup's zero picks (`manufacture.setups[].zero_from`) can set only some of the setup's axes:
//! `{"on": "axes", "axes": ["x", "y"], "pick": {...}}` wraps another pick, `{"on": "side", "of":
//! "stock" | "part", "axis": "z", "side": "min" | "mid" | "max"}` takes one axis from a side of
//! the stock's or the part's box, and a face pick can name a clicked spot on it (`{"kind":
//! "on_face", "name": ..., "at": [x, y, z]}`). An older design has none of these and opens
//! unchanged. The last release warns about the newer format, opens the design, and keeps
//! `manufacture` (so the whole `zero_from`) as it was read when it saves; a build that reads the
//! picks takes a kind it does not know as unresolved, keeps zero where `wcs.origin` put it and
//! shows it as not checked.
