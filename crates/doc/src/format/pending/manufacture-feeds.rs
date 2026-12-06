//! A design's machining program can save where each operation's speeds and feeds came from
//! (`manufacture.setups[].operations[].feeds_source`: `typed`, `preset` or `calculated`), each
//! setup's work material (`manufacture.setups[].material`, the id of a material in the shop's
//! materials file, and `material_text`, the job's own words for it) and each machine's tool
//! library name (`manufacture.machines[].tool_library`). An older design has none of them: its
//! operations read as `typed`, its setups have no material and its machines no library, and it
//! opens unchanged. The last release does not know the keys: it warns about the newer format,
//! opens the design, and keeps `manufacture` as it was read when it saves.
