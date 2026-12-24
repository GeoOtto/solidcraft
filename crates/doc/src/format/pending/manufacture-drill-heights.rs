//! A drilling operation can save its feed height (`strategy: "drill"`, key `feed_height`, mm above
//! each hole's top: the cycle's R plane) and that through holes go on to the bottom of the stock
//! (`to_stock_bottom`). Both are left out of the file when not set; an older design has neither,
//! starts feeding 2.5 mm above each hole and drills to the hole's own depth, as it did. The last
//! release does not know the `manufacture` key: it warns about the newer format, opens the design,
//! and keeps `manufacture` as it was read when it saves.
