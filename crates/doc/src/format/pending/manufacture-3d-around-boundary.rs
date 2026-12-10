//! A 3D operation's `boundary` can be `{"boundary": "around"}`: the tool's centre may go all the
//! way round the part and the stock, within one box round both grown so the tool's edge passes
//! outside them (George, 2026-12-09). The last release does not know the value: it warns about
//! the newer format, opens the design, and keeps `manufacture` as it was read when it saves.
