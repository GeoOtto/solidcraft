//! A design's machining program can hold Flow and Blend finishing operations: operations whose
//! strategy is `flow3d` (`{"strategy": "flow3d", "faces": [...], "passes": {...}, "along",
//! "cusp", "tolerance", "surfaces", "direction"}`) or `blend3d` (`{"strategy": "blend3d",
//! "faces": [...], "passes": {...}, "extension", "curves": {"start": [...], "end": [...]},
//! "order", "cusp", "tolerance", "surfaces", "direction"}`), under `three_axis` or `positional`.
//! `curves` names edges and is written only when the passes run between two of them. An older
//! design has neither and opens unchanged. The last release does not know the strategies: it warns
//! about the newer format, opens the design, and keeps `manufacture` as it was read when it saves.
