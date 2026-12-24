//! A 3D operation's `boundary` can be `{"boundary": "part"}`: the tool's centre stays within the
//! part's outline seen along the tool axis, grown by the tool's diameter and the radial stock to
//! leave (George, 2026-12-08). A new operation starts with it; a saved operation keeps the
//! boundary it was saved with (one without the key still reads the stock). The last release does
//! not know the value: it warns about the newer format, opens the design, and keeps `manufacture`
//! as it was read when it saves.
