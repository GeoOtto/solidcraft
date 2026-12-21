//! A setup can save the picks its zero was made from (`manufacture.setups[].zero_from`: faces,
//! edges, axes and corners on the part, the stock or a fixture, each `{"on": ...}`), and a setup's
//! copy of a library fixture can carry named datums (`workholding[].def.datums`) and its own id
//! within the setup (`workholding[].id`, left out when it has none). The zero itself
//! stays in `wcs.origin` as before. An older design has neither key and opens unchanged. The last
//! release does not know the keys: it warns about the newer format, opens the design, and keeps
//! `manufacture` as it was read when it saves.
