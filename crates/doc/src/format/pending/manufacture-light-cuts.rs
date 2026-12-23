//! An operation can hold its light cuts to the typed feed
//! (`manufacture.setups[].operations[].speed_up_light_cuts`: `false`); the key is left out when it
//! is on, as every operation saved before it was. An older design opens unchanged. The last
//! release does not know the key: it warns about the newer format, opens the design, and keeps
//! `manufacture` as it was read when it saves.
