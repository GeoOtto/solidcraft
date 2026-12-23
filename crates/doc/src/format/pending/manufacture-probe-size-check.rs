//! A probing operation can save a size check instead of an update
//! (`manufacture.setups[].operations[].kind` probe strategy, `update: {"set": "check_size",
//! "tolerance": <mm>}`), the stock still on the measured walls (`stock_left`, mm, written only
//! when above 0), and the most a tool correction may be (`update.limit`, mm, beside
//! `{"set": "tool_offset"}`). An older design has none of these: it opens unchanged, with no
//! stock left, and a tool correction saved without a limit reads as 0.254 mm (0.010 in). The last
//! release does not know the values: it warns about the newer format, opens the design, and keeps
//! `manufacture` as it was read when it saves.
