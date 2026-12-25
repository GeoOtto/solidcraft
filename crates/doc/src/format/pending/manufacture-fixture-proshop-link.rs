//! A setup's fixture can save the link to its ProShop record page
//! (`manufacture.setups[].workholding[].def.proshop`, an `https://` address), copied from the
//! fixture library with the rest of the fixture. An older design has no link and opens unchanged.
//! The last release does not know the key: it warns about the newer format, opens the design, and
//! keeps `manufacture` as it was read when it saves.
