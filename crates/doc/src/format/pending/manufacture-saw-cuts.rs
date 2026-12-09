//! A setup whose stock comes from an earlier setup can save the saw cuts made by hand between the
//! two (`manufacture.setups[].stock.cuts`, on `kind: "from_setup"`): each a `point` and `normal`
//! in design coordinates, the offcut on the normal's side, and an optional `note` for the
//! machinist. An older design has no cuts and opens unchanged. The last release does not know the
//! key: it warns about the newer format, opens the design, and keeps `manufacture` as it was read
//! when it saves.
