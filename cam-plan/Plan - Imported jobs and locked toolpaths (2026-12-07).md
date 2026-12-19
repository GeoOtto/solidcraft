# Plan - Imported jobs and locked toolpaths (2026-12-07)

Owner: thread "Import SurfCAM jobs into SolidCraft". Contract owner: the integrator (cam-model). Gate: Verify Vera checks this plan, then the contract PR, then the reader PR.

## The ask

George (2026-12-07): "I would also like this to be able to read surfcam files and get the operations converted from those." The roadmap already holds "full Fusion migration" (George, 2026-12-06). The integrator (2026-12-07) put both on one neutral imported-job reader, after 2D can post a full real job; plan and contract work start now, rebuilt strategies come last.

The shop's plan for George, with options and effort: https://claude.ai/artifact/1DHjD1NDkxHmkUjKQcNyBW

## Independence (ground rules)

SolidCraft never opens, drives, scripts or reads a commercial CAM product or its files. Each source has an **exporter outside this repository** (SurfCAM: an add-in in GeoOtto/proshop-project, built by the shop's SurfCAM role; Fusion: the shop's Fusion add-in, as the tool-library export, proshop-project #13). Each exporter writes the **neutral job bundle** below. `crates/cam-import` reads only that bundle. Nothing in this repository names a source product's ids, op names or parameter names; the bundle's `source` block is free text shown to the user and never decides anything. Test bundles are hand-written from analytic shapes, never produced with a commercial product.

## Three steps

1. **Locked toolpaths (this plan's contract).** Each source operation becomes a SolidCraft operation of a new strategy, `Strategy::Locked`: the source's moves, tool, feeds and frame, never regenerated. It is shown, simulated, checked and posted like any operation.
2. **The reader** (`crates/cam-import`, its own PR): bundle → `Manufacture` additions (setups, tools, operations), plus a `file.import` of the bundle's model.
3. **Rebuilt operations (later, own plan).** A locked op is turned into a live strategy (drill, contour, pocket, …) with geometry picks recovered by matching its moves to the model; the locked original stays beside it, suppressed, until someone deletes it. Needs the source's settings, which depend on what the exporter can read (proshop-project #33).

## The contract: `Strategy::Locked`

```rust
/// A toolpath brought in from another program and never regenerated. `moves` is the source's
/// own motion in the operation's frame; `source` is shown to people and decides nothing.
Locked {
    /// Key of the stored move list in the design's CAM store (see "Where the moves live").
    moves: String,
    /// Number of moves and the bounding box of every `to` (mm, op frame): read by the doc
    /// check and the tree without loading the moves.
    move_count: u32,
    bounds: [Vec3; 2],
    /// The model the moves were checked against when imported: the import feature id and
    /// its stored file's hash. A model edit after import makes the check stale.
    model: Option<LockedModel>,
    /// Free text from the exporter ("SurfCAM 2014 Z Rough, OP50"), shown in the tree and on the
    /// setup sheet. Never parsed.
    source: String,
}
```

It sits in `OperationKind::ThreeAxis(Strategy::Locked{..})` for 3-axis moves, in `Positional{..}` when the source said the op runs in a tilted plane, and a new `MultiAxisStrategy::Locked{..}` (same fields) when the moves carry a changing tool axis.

The rules the integrator set, and how each is met:

- **Never trusted.** A locked toolpath goes through the same part-gouge, fixture and conservative-stock checks as a generated one (`cam-sim`, the part check). Post holds on anything unchecked, as for every op. Reading a bundle never marks anything checked.
- **Frame and units are explicit.** The bundle states its units (`inch` or `mm`) and each setup's WCS as origin plus X and Z axes in the model's coordinates, and its work offset (G54…, G54.1 Pn). The reader converts to millimetres once; the stored moves are millimetres in the op's frame, like every toolpath.
- **The tool is a full definition.** Each operation names a tool of the bundle given as a full `cam_model::Tool` (kind, diameter, corner radius, flute and stick-out lengths, holder when known). The reader matches it to the shop library by `cam-library`'s existing rule (number + kind + sizes) and uses the library tool when they agree; a disagreement is a `Note` finding naming both, and the bundle's tool is kept, never silently swapped.
- **Never regenerated.** Generate returns the stored moves plus findings. When the model's stored file hash differs from `model`, Generate adds a new finding kind, `FindingKind::LockedModelChanged { import }` ("imported, not checked against this model"), which **holds Post** (`holds_post` true) until the operation is checked again with the new model; nothing is ever kept silently.
- **Moves held outside the main JSON** (next section), with bounds the doc check can see.

New finding kinds, both listed in `holds_post` without a catch-all: `LockedModelChanged { import: String }` (holds), and `LockedNotChecked` (holds; a locked op that has never been through the part check, so a freshly imported job cannot post until checked once).

### Where the moves live

The operation stores a key, not the moves. The moves are a separate stored item in the design, compressed JSON of `Vec<Move>`, written beside the design the way an Import feature stores its file's text (the build PR reuses that store; a design-format note goes in `crates/doc/src/format/pending/locked-toolpaths.rs`). The doc check bounds it:

- `move_count` ≤ `MAX_LOCKED_MOVES` = 2,000,000 per operation, and the stored item ≤ 64 MB uncompressed; over either, the import refuses that operation by name and imports the rest.
- `bounds` finite and inside `MAX_LENGTH`; the stored item's own count and bounds are checked against the op's when it is read (a mismatch is a refusal to load, never a guess).
- Only `Rapid`, `Linear`, `Arc` and `Cycle` moves; `TextEngrave` and section markers are refused in a locked list. Every value finite, every `axis` unit length.
- A missing stored item, or one whose hash, count or bounds differ, reads as an operation with no moves and the holding `LockedMovesMissing`, never a crash or a guess.

`MODEL_VERSION` stays 1: `Locked` is a new strategy tag; an older reader meets an unknown strategy as it does today (the build PR says which path that is and adds a test).

## The bundle (`solidcraft-cam-job/1`)

A folder: `job.json`, one moves file per operation (`moves/<op>.json`, the same `Vec<Move>` JSON as `cam_model::Move` saves it, `{"kind": {"kind": "linear"}, "to": [...], "axis": [...], "feed": ...}`, in the bundle's units), and the model (`model.step` or `model.igs`). `job.json`:

```json
{ "format": "solidcraft-cam-job/1", "units": "inch",
  "source": "free text: program, version, file",
  "model": "model.step",
  "setups": [ { "id": "s1", "name": "OP50", "origin": [0,0,0], "x_axis": [1,0,0], "z_axis": [0,0,1],
                "work_offset": "G54", "stock": null } ],
  "tools": [ { "id": "t5", "number": 5, "...": "a tool exactly as a solidcraft-tool-library/1 file holds it (mm, radians)" } ],
  "operations": [ { "id": "o1", "name": "EM .5 Contour", "setup": "s1", "tool": "t5",
                    "spindle_rpm": 6000, "cutting_feed": 40, "plunge_feed": 10, "coolant": "flood",
                    "work_plane": null, "moves": "moves/o1.json", "point": "tip",
                    "compensation": "computer", "comp_side": null, "spindle": "cw", "source": "Z Rough",
                    "settings": {} } ] }
```

`settings` is an open map the exporter fills with what the source states (step-down, stock to leave, …), kept as free text for step 3 and shown read-only; step 3's plan defines which keys it reads. Limits match `doc::manufacture` (setups, operations, tools, name lengths) plus the move limits above; the reader is hostile-input safe (no unwrap/panic, every number finite, paths inside the bundle folder only).

## The reader and command

`crates/cam-import` (layer: cam-model, depends on `cam-model`, `cam-library` and `serde_json` only; row in `xtask/src/layers.rs`). Pure: `read_bundle(dir) -> Result<ImportedJob, Refusal>` and `apply(&mut Manufacture, ImportedJob, model_import_id) -> ImportReport`. The command `cam.job.import { path }` (schema in the engine, no dialog when called programmatically) imports the model through the existing `file.import`, then applies the job, and answers the report: setups, tools matched or kept, operations imported or refused with the reason.

## Tests

Hand-written bundles: a plate with a contour, a drilled pattern (`Cycle`), a 3+2 op and an arc-heavy path; inch and mm; bad bundles (path outside the folder, NaN, over the move limit, unknown move kind, tool disagreeing with the library). Post a locked op and compare with the moves; simulate one that gouges the part and see the gouge; edit the model and see `LockedModelChanged` hold Post.

## Vera's conditions (review of #248, 2026-12-07), written into the contract

1. **Tip or centre.** Each bundle op states `"point": "tip" | "centre"`, no default; missing is refused. The reader converts a centre to the tip by the tool's corner radius along the tool axis. Test: a ball end given both ways reads to the same tip moves.
2. **Comp.** Each op states `compensation` (`computer`, `control`, `wear`, `inverse_wear`) and, under the control's comp, `comp_side` (`outside` or `inside`); `check_locked_comp` refuses anything else. Those moves are a nominal path and post only through the existing comp rules; a side or lead-in that can't be shown holds.
3. **Check key.** `LockedToolpath.checked: Option<LockedCheckKey>` holds the hashes of the moves item, model, tool (holder and the stick-out the sheet prints), WCS and work offset, stock and fixtures. Any difference means `LockedNotChecked`. `moves_hash` is stored on the op; a mismatch on load is `LockedMovesMissing`. Only the part check writes `checked`.
4. **Holder and stick-out.** No holder, or a library stick-out that differs from the source's, gives the holding `LockedHolderUnproved { reason }`, unless the library holder is used and named on the sheet. The stick-out checked is the one the sheet prints.
5. **Moves.** Arcs: radius consistent at start and end, `normal` unit, G17/18/19 only on 3-axis. Cycles: R at or above the top, depth > 0, one of our cycle kinds; an unknown cycle is refused. Per-move feeds kept and converted from ipm. rpm or feeds over the machine's maxima hold at Post. Spindle direction stated per op (`"spindle": "cw" | "ccw"`, kept as `spindle_ccw`).
6. **Whole-design cap.** `MAX_LOCKED_TOTAL_BYTES` = 512 MiB uncompressed across all locked items, beside 64 MiB per item; decompression streams and stops at the cap before any count is trusted.
7. **No stock** (`stock: null`) leaves the setup without conservative stock, so Post holds by the existing rule; the import report says to set stock before the check.
8. **Edits.** A `cam-edit` trim or delete on a locked op writes a new item and hash and re-holds; suppress or delete never touches another op's item.

## Not in this plan

Rebuilding strategies (step 3), batch import of many jobs, the exporters (proshop-project), and any change to how generated operations work.

## Change, 2026-12-08: imported toolpaths post with warnings

George (2026-12-08): "Like I said I want things to go through by default, the programmer takes all responsibility for what gets sent out. Same goes for generating toolpaths." So the four locked kinds (`LockedNotChecked`, `LockedModelChanged`, `LockedMovesMissing`, `LockedHolderUnproved`) no longer stop Post: they stay in `holds_post`'s true arm, which under the go-through rule means shown red at the top, and the program posts with each one named. Everything above that says an imported operation "holds" Post now means it carries that warning. The checks themselves are unchanged: the part check still runs on every locked operation at every Post (a stored `checked` key still never skips it), and its result is shown.
