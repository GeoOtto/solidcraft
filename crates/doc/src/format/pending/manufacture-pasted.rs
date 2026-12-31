//! A pasted toolpath can say what of it has to be looked at in the setup it was pasted into
//! (`manufacture.setups[].operations[].pasted`), until a person saves it there; the key is left out
//! otherwise, as every operation saved before it was. An older design opens unchanged. The last
//! release does not know the key: it warns about the newer format, opens the design, and keeps
//! `manufacture` as it was read when it saves.
