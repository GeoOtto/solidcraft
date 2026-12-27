//! A 3D operation's boundary can be a box round what is picked
//! (`manufacture.setups[].operations[].kind.boundary`: `{"boundary": "box", "around": {"what": "part"},
//! "offsets": [X-, X+, Y-, Y+]}`, `around` also `{"what": "faces", "faces": [...]}` or
//! `{"what": "bodies", "bodies": [...]}`). An older design opens unchanged. The last release does not
//! know the box: it warns about the newer format, opens the design, and keeps `manufacture` as it was
//! read when it saves.
