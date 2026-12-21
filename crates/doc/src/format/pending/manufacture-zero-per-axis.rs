//! A setup's zero picks (`manufacture.setups[].zero_from`) can set only some of the setup's axes:
//! `{"on": "axes", "axes": ["x", "y"], "pick": {...}}` wraps another pick, `{"on": "side", "of":
//! "stock" | "part", "axis": "z", "side": "min" | "mid" | "max"}` takes one axis from a side of
//! the stock's or the part's box, `{"on": "setup", "setup": <id>}` takes an earlier setup's zero
//! point (a setup that followed one carries a `{"kind": "zero_followed", "from", "by"}` finding), and a face pick can name a clicked spot on it (`{"kind":
//! "on_face", "name": ..., "at": [x, y, z]}`). An older design has none of these and opens
//! unchanged. A build from before this change sees a newer format: a pick or a geometry kind it
//! does not know (such as `on_face` inside a `part` pick) fails typed reading of `manufacture`, so
//! that section is left out whole, named in the newer-file warning, and put back as it came when
//! the design is saved (`crate::newer_file`). A build with this change reads a later pick or
//! geometry kind as `unknown`: unresolved, zero stays where `wcs.origin` put it and is shown as not
//! checked.
