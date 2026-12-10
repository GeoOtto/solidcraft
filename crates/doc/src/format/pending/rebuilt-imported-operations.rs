//! A machining operation can say it was rebuilt from another CAM program's job:
//! `manufacture.setups[].operations[].imported`, with the exporter's words for the source
//! operation (`source`), the id of the suppressed operation that keeps the source's own toolpath
//! (`original`, optional) and the lines of what did not carry over (`gaps`). Toolpath findings can
//! now be `import_gap`, `import_not_compared` and `import_original_active`. An older design has
//! none and opens unchanged. The last release does not know the field: it warns about the newer
//! format, opens the design, and keeps `manufacture` as it was read when it saves.
