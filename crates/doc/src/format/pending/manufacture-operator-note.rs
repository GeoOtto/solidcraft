//! An operation can carry a note to the person at the machine
//! (`manufacture.setups[].operations[].note`: text); the key is left out when there is none, as in
//! every operation saved before it was. An older design opens unchanged. The last release does not
//! know the key: it warns about the newer format, opens the design, and keeps `manufacture` as it
//! was read when it saves.
