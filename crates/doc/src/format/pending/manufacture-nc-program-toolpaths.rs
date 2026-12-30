//! What was last posted of an NC program says which toolpaths were in it
//! (`manufacture.nc_programs[].last_post.toolpaths`, their ids). The key is left out when there is
//! none. An older design has no key and opens unchanged: a new try of its program then leaves the
//! earlier one where it is. The last release does not know the key: it warns about the newer
//! format, opens the design, and keeps `manufacture` as it was read when it saves.
