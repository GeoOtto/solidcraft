//! A drilling can save where every hole starts (`manufacture.setups[].operations[]` `strategy: "drill"`,
//! key `top`: `z` in mm and, where it is measured from something, `from`). Left out of the file when each
//! hole starts from its own top, as in every older design. The last release does not know the
//! `manufacture` key: it warns about the newer format, opens the design, and keeps `manufacture` as it was
//! read when it saves.
