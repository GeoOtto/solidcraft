//! An Adaptive operation can cut its open passes climb and conventional in turn
//! (`manufacture.setups[].operations[].both_ways`: `true`); the key is left out when it is off, as
//! every operation saved before it was. An older design opens unchanged. The last release does not
//! know the key: it warns about the newer format, opens the design, and keeps `manufacture` as it
//! was read when it saves.
