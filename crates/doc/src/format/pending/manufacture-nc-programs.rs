//! A design keeps its setups' NC programs (`manufacture.nc_programs[]`): `{"id", "setup"}`, and as
//! set `name`, `number`, `stage`, `machine`, `folder`, `operations` (the toolpaths ticked, by id)
//! and `last_post` (when and what was written last). The key is left out when there is none. An
//! older design has none and opens unchanged; one is made the first time a setup is posted. The
//! last release does not know the key: it warns about the newer format, opens the design, and
//! keeps `manufacture` as it was read when it saves.
