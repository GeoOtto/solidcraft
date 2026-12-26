//! A Face can save which way its passes run (`manufacture.setups[].operations[]` `strategy: "face"`,
//! key `direction`: `along_y` or `automatic`). Left out of the file when along X, as in an older
//! design, which has no such key and is cut as before. The last release does not know the
//! `manufacture` key: it warns about the newer format, opens the design, and keeps `manufacture` as
//! it was read when it saves.
