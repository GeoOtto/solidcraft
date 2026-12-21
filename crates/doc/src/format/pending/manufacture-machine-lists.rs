//! A design's machining can remember what it last saw in each machine's tool library:
//! `manufacture.machine_lists`, a list of `{"library", "at", "pockets": [{"number", "tool"}]}`
//! (the library's name, when it was read in RFC 3339 UTC, and each loaded pocket's T number with
//! the library tool's stable id), written only when not empty. Making a job's tools a machine's
//! tool list at Post changes only pockets that still hold what the job saw. An older design has
//! none and opens unchanged. The last release does not know the field: it warns about the newer
//! format, opens the design, and keeps `manufacture` as it was read when it saves.
