//! A 3D operation's boundary can be worked out from the design
//! (`manufacture.setups[].operations[].kind.boundary`):
//! `{"boundary": "box", "around": {"what": "part"}, "offsets": [X-, X+, Y-, Y+]}` or
//! `{"boundary": "circle", "around": ..., "offset": mm}`, `around` also `{"what": "faces", "faces":
//! [...]}` or `{"what": "bodies", "bodies": [...]}`; `{"boundary": "chain", "edges": [...], "offset":
//! mm}`; `{"boundary": "sketch", "sketch_curves": [{"sketch": id, "curves": [...]}], "offset": mm}`. An
//! older design opens unchanged. The last release knows none of them: it warns about the newer format,
//! opens the design, and keeps `manufacture` as it was read when it saves.
