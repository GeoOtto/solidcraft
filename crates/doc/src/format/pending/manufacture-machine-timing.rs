//! A design's machines can carry their own times for the time estimate: `timing` on a machine
//! (`manufacture.machines[]`) with `tool_change_s`, `rotary_rate` (rad/s) and `block_s`, each
//! written only when known. An older design has none and opens unchanged. The last release does
//! not know the field: it warns about the newer format, opens the design, and keeps `manufacture`
//! as it was read when it saves.
