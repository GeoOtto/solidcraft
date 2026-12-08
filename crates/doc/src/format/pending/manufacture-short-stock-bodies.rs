//! A design can save the stock bodies made from simulated stock that may be smaller than the real
//! stock (`manufacture.short_stock_bodies`: each the `feature` that makes the body and how far it
//! may fall short, `short_by` in mm), so every setup that cuts from one carries a warning. An
//! older design has none and opens unchanged. The last release does not know the key: it warns
//! about the newer format, opens the design, and keeps `manufacture` as it was read when it saves.
