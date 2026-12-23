//! A probing operation can save whether each measuring cycle prints its result
//! (`manufacture.setups[].operations[].kind` probe strategy, key `print`: `next_feature` or
//! `next_component`, the Renishaw manual's W1 and W2). The key is written only when printing is
//! on, so an older design has none and opens unchanged, reading as off. The last release does not
//! know the key: it warns about the newer format, opens the design, and keeps `manufacture` as it
//! was read when it saves.
