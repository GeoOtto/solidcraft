//! A trace can save the sketch lines and texts it follows beside its picked edges
//! (`manufacture.setups[].operations[]` `strategy: "trace"`, key `sketch_curves`: a list of
//! `{sketch: <feature id>, curves: [<curve or text link id>, ...]}`, an empty `curves` for the whole
//! sketch). Left out of the file when empty, which is what an older design means. The last release
//! does not know the `manufacture` key: it warns about the newer format, opens the design, and keeps
//! `manufacture` as it was read when it saves.
