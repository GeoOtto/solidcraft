//! An operation can name bodies it machines besides its setup's part, or in place of it
//! (`manufacture.setups[].operations[].model`: `{"bodies": [...]}`, with `"in_place": true` for in
//! place); the key is left out when it machines the part, as every operation saved before it does. An
//! older design opens unchanged. The last release does not know the key: it warns about the newer
//! format, opens the design, and keeps `manufacture` as it was read when it saves.
