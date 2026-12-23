//! A design's machining program can hold imported toolpaths: an operation whose strategy is
//! `locked` (`manufacture.setups[].operations[].kind`, as `{"strategy": "locked", ...}` under
//! `three_axis`, `positional` or `multi_axis`), with the key, SHA-256, move count and bounds of a
//! stored move list, the imported model and its hash, the control-comp side, the spindle
//! direction, the key its part check passed under and the exporter's free text. Toolpath findings
//! can now be `locked_not_checked`, `locked_model_changed`, `locked_moves_missing` and
//! `locked_holder_unproved`. An older design has none and opens unchanged. The last release does
//! not know the strategy: it warns about the newer format, opens the design, and keeps
//! `manufacture` as it was read when it saves.
//! Each imported toolpath's moves are a stored item of their own, the JSON of its moves, kept as
//! plugin data under the reserved id `cam-locked` (`plugins/cam-locked/blobs/<sha256>.json` in the
//! container) and named by the operation's `moves`. A release that does not know them keeps them
//! as it keeps any plugin's data; a plain JSON design can't hold them.
