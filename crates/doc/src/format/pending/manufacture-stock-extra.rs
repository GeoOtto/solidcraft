//! A CAM setup's `stock_rule` of kind `relative_box` can carry `extra`: `[x, y]`, more stock on one
//! side of the part only (mm; above 0 on the plus side, below 0 on the minus side). Left out when
//! there is none; an older design has none and its stock is the same on both sides.
//! The last release does not know the key: it opens the design with the stock as saved, off center,
//! and centers it only when the stock is sized again there.
