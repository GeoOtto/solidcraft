//! A rebuilt operation (`manufacture.setups[].operations[].imported`) can now say that it came in
//! switched off and waits for a compare with its original (`waits`, true or left out). An older
//! design has none and opens unchanged: its rebuilt operations wait for nothing. The last release
//! does not know the field: it warns about the newer format, opens the design, and keeps
//! `manufacture` as it was read when it saves.
