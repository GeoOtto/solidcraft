//! A CAM setup can carry `stock_piece`: `{component, made}`, the component of the design that is its
//! typed stock and the digest of the shape it was made with. Left out when unset; an older design has
//! none, and opening it makes none.
//! Once a person changes that component, `stock` is its body, and `stock_typed`: `{stock, added?}`
//! keeps the stock as it was typed and whether metal was added to it. A `stock` that is a body can
//! carry the `tenon` its typed one has. Both are left out when unset. `stock` stays the one every
//! reader of shape reads.
//! The last release does not know them: it warns about the newer format, opens the design with the
//! component as any other, hidden, reads a changed stock as a picked body, and keeps `manufacture` as
//! it was read when it saves.
