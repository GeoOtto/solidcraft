//! A setup's zero pick (`manufacture.setups[].zero_from`) can be on the design's own reference
//! geometry: `{"on": "construction", "feature": <id>, "name": ...}` is a construction point, axis
//! or plane by its feature id, and `{"on": "sketch", "sketch": <id>, "id": ...}` a sketch point or
//! the center of a sketch circle or arc. Both can sit inside an `axes` pick. An older design has
//! neither and opens unchanged. A build from before this change reads either as `unknown`: the
//! zero stays where `wcs.origin` put it and is shown as not checked.
