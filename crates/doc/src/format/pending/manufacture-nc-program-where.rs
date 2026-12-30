//! An NC program says which folders it goes to (`manufacture.nc_programs[].try_to` and `proven_to`:
//! `"machine"`, `"part"` or `"both"`), and its last post which of its files are in a machine's folder
//! (`last_post.at_machine`). Left out until picked, or while there are none. An older design has no
//! key and opens unchanged: a program posted before goes on into the part's folder. The last release
//! does not know the keys: it warns about the newer format, opens the design, and keeps `manufacture`
//! as it was read when it saves. A Preview that knows the programs but not these keys drops them on
//! saving, and posts into the part's folder.
