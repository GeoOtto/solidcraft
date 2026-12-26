//! A program can hold the short part name typed for a control that can't take the shop's whole
//! program name (`manufacture.short_part`, text: the Mazak's `12A3_OP50-1B`). The key is left out
//! when none was typed, and the end of the part number is used. An older design has no key and
//! opens unchanged. The last release does not know the key: it warns about the newer format, opens
//! the design, and keeps `manufacture` as it was read when it saves.
