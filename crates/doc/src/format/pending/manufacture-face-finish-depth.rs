//! A Face can save how deep its last pass is (`manufacture.setups[].operations[]` `strategy: "face"`,
//! key `finish_depth`, mm). Left out of the file when 0, the default: every depth is then as deep as
//! the others, as in an older design, which has no such key and is cut as before. The last release
//! does not know the `manufacture` key: it warns about the newer format, opens the design, and keeps
//! `manufacture` as it was read when it saves.
