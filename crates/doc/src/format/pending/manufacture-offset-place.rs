//! A setup can say where its work offset sits on the machine (`manufacture.setups[].offset_place`:
//! `at`, the register's machine X Y Z in mm with every rotary at zero and Z at the spindle gauge
//! line, and `from`, `{"kind": "typed"}` or `{"kind": "fixture", "use_id", "mount"}`). The key is
//! left out when the place is not known, which is the default. An older design has no key and
//! opens unchanged. A value that is not finite or is past 10 000 mm is cleared when the design
//! opens, and said. The last release does not know the key: it warns about the newer format,
//! opens the design, and keeps `manufacture` as it was read when it saves.
