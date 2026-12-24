//! A setup's stock can be several of the design's bodies (`manufacture.setups[].stock.also`, on
//! `kind: "body"`): the names of the bodies that make up the stock with `body`. An older design has
//! none and opens unchanged. The last release does not know the key: it warns about the newer
//! format, opens the design with `body` alone as the stock, and keeps `manufacture` as it was read
//! when it saves.
