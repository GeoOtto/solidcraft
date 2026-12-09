//! A design's machining program can hold Manual NC entries: an operation whose strategy is
//! `manual_nc` (`manufacture.setups[].operations[].kind`, as `{"strategy": "manual_nc", "action":
//! ...}` under `three_axis`), with `action` one of `comment { text }`, `stop { text }`,
//! `optional_stop`, `dwell { seconds }` or `pass_through { lines }`, and no tool, speeds, feeds,
//! coolant, compensation or edits. Toolpath moves can now be `manual { action }` and findings
//! `manual_pass_through { lines, moves }`. An older design has none and opens unchanged. The last
//! release does not know the strategy: it warns about the newer format, opens the design, and
//! keeps `manufacture` as it was read when it saves.
