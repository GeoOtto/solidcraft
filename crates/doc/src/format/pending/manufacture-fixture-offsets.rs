//! A setup's fixture can carry the work offset its parts run in (`workholding[].offset`, tagged
//! like `wcs.offset`: `{"kind": "standard", "number": 55}` or `{"kind": "extended", "p": 3}`), left
//! out when it has none: three vises on a table, one per G54, G55 and G56. An older design has no
//! such key and opens unchanged. The last release does not know the key: it warns about the newer
//! format, opens the design, and keeps `manufacture` as it was read when it saves.
