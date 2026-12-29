//! An operation can keep the math typed for its numbers
//! (`manufacture.setups[].operations[].formulas`: a list of `field`, `text` and `unit`); the key is
//! left out when there is none, as in every operation saved before it was. The numbers stay where
//! they were. An older design opens unchanged. The last release does not know the key: it warns
//! about the newer format, opens the design, and keeps `manufacture` as it was read when it saves.
