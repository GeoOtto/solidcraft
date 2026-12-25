//! A setup's zero picks (`manufacture.setups[].zero_from`) can put one axis a typed distance from
//! another pick: `{"on": "away", "axis": "z", "by": <mm>, "pick": {...}}`, along that setup axis,
//! toward its plus side. The inner pick is a side of a box on the same axis or any pick an `axes`
//! pick takes, never an `axes` or another `away` pick. An older design has none and opens
//! unchanged. A build from before this change reads it as `unknown`: zero stays where `wcs.origin`
//! put it and is shown as not checked.
