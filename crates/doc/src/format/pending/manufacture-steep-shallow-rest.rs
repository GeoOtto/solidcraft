//! A steep and shallow operation in a design's machining program can save `rest: true`
//! (`manufacture.setups[].operations[].kind.strategy` with `"strategy":"steep_shallow3d"`): rest
//! finishing, which cuts only where the finishing operations before it could not have finished
//! the part. The key is left out of the file when it is false, so a design that does not use it
//! saves as before. An older design has no key and opens with rest finishing off, cutting the
//! whole part as it did. The last release does not know the key: it warns about the newer
//! format, opens the design, and keeps `manufacture` as it was read when it saves.
