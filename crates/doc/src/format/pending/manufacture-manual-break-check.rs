//! A Manual NC entry's `action` can now be `break_check { tool, tolerance }`: a tool break check
//! on the machine's tool setter. `tool` is a tool id, or left out for the tool of the operation
//! before the entry; `tolerance` is mm. Toolpath moves can carry it as `manual { action }` with
//! the tool filled in. An older design has none and opens unchanged. The last release does not
//! know the action: it warns about the newer format, opens the design, and keeps `manufacture`
//! as it was read when it saves.
