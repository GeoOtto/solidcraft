//! A Face operation can say how its passes end (`strategy: "face"`, `ends`: `extension`, how far
//! the tool's center runs past the stock, and `arc_radius`, the upright arc down onto each depth
//! and up off it; both mm). The key is left out when nobody chose: the ends are then worked out
//! from the tool, so an older design has no key, opens unchanged, and its next generate comes
//! down on the arcs. A value that is not finite or outside 0 to 1000 mm is refused as any other
//! bad operation value is. The last release does not know the key: it warns about the newer
//! format, opens the design, and keeps `manufacture` as it was read when it saves.
