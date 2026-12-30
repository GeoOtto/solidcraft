//! A setup can run in more vises than the one holding its stock (`setups[].run_on`, a list of
//! `{"use_id": "vise-2", "offset_place": {...}}`, the offset place left out when unknown) and says
//! in which order they are cut (`setups[].run_order`: `"by_tool"`, the default, left out, or
//! `"by_part"`): the same part cut in two or three vises of a VF-2SS table in one program. Both
//! keys are left out when the setup runs once, so an older design opens and saves unchanged. The
//! last release does not know the keys: it warns about the newer format, opens the design, and
//! keeps `manufacture` as it was read when it saves.
