# Plan: editing toolpaths after they are generated (2026-12-05)

Stream K, thread "Add toolpath editing and trimming", branch `cam-toolpath-edit`. Written in Planner
Polly's format. George's ask (2026-12-05): "Editing toolpaths is also very important, trimming and
adjusting them after generation is good."

## 1. What it is for, and what George sees

After a toolpath is made, the programmer changes it by hand without changing the strategy: cut
away the part of it outside (or inside) a boundary, delete passes or a stretch of a pass, put
passes in another order, run a pass the other way, split a pass in two, and change how passes
link (retract height, stay down) and how they enter and leave (leads). Then simulate and post as
usual.

What he sees and presses (SolidCraft's own UI pieces, skill `solidcraft-ui`):
- In the Manufacture window, an operation with a toolpath gets **Edit toolpath**. It opens an
  **Edits** panel under the operation: a list, oldest first, like a small timeline. Each row
  names the edit ("Trim: keep inside boundary 1", "Delete 3 passes", "Reverse pass at X1.25
  Y0.40", ...), with a tick to turn it off, a delete button, and a warning mark when it no
  longer applies. The panel's buttons: Trim, Delete, Split, Reverse, Move earlier / later, Link,
  Lead.
- **Picking passes**: clicking a toolpath in the viewport highlights the whole pass under the
  cursor (Shift adds, Ctrl removes). Trim's boundary is picked faces or a sketch profile (same
  picking as the operation forms), or a rectangle dragged on the setup's XY plane.
- The operation's row in the tree shows an **edited** mark (a small pencil) beside the findings
  badge. The setup sheet and the posted program say the toolpath was edited by hand.
- **Regenerating keeps the edits.** They are stored on the operation and run again, in order,
  on the new toolpath. One that no longer fits (its pass is gone, its boundary misses
  everything) is skipped, and the toolpath still comes out, with a warning naming the edit
  (George's rule: always make a toolpath, name the problem).
- Undo and redo work on edits like any other change to the design.

His calls (card text for the coordinator, my pick first):
1. **When a trim cuts off a pass's own entry, how does the kept piece go in?** (a) Ramp down
   along the kept piece from the level above, at the operation's ramp angle; plunge only where
   the operation itself plunges (pick: never plunges where the strategy ramped). (b) Plunge at
   the plunge feed everywhere, faster to program, harder on the tool.
2. **A reversed pass** turns climb into conventional milling. (a) Allow it and say so in the
   edit's row (pick). (b) Allow it only on finishing passes.

## 2. Read first

- `cam-plan/INTERFACES.md`: the findings contract and George's "always a toolpath" rule; the
  `MoveKind` meanings (helix arcs with `to.z` different from `center.z`, `Cycle`,
  `TextEngrave`).
- `crates/cam-model` `Toolpath`, `Move`, `Operation`, `Passes`.
- `crates/cam-toolpath/src/build.rs`: today's linking (`retract_and_enter`: up to retract,
  rapid over, feed down at plunge feed) and ramps (`ramp_open`); new links and entries made by
  edits follow the same rules so they are no less safe than generated ones.
- Engine `cmd/manufacture_toolpath.rs` (PR #32): `toolpath_of` is the one place every reader
  (viewport, simulate, post, in-process stock, sheet) gets an operation's toolpath, and the
  cache key already hashes the whole `Operation`, so edits stored on it invalidate the cache.
- `cam-sim` `check_part` (exact gouge check through `Obstacle`) and `simulate` (rapids in
  stock, shank and holder).
- Upstream skills: commands (every edit a command with a schema), file-formats (a new field
  in the design needs a format-pending file), crash-safety, shared-controls (picking, Esc,
  Delete, undo), ui, ui-text.
- Independence: the edit set is the general one any CAM program offers; no names, text, icons
  or behaviour taken from Fusion beyond the feature list George named.

## 3. Steps in order

**Step 1, contract (integrator's PR into `cam-model`, which I draft for Ida).**
- `Operation.edits: Vec<ToolpathEdit>` (serde default, empty).
- `ToolpathEdit { id: String, on: bool, kind: EditKind }`.
- `EditKind` (tagged, snake_case):
  - `Trim { boundary: Boundary, keep: Keep /* inside | outside */, z_min: Option<f64>, z_max: Option<f64> }`
    (the heights limit which moves the trim touches; `None` = all).
  - `DeletePasses { passes: Vec<PassRef> }`
  - `DeleteSpan { pass: PassRef, from: Vec3, to: Vec3 }` (the stretch of one pass between two
    points on it).
  - `Split { pass: PassRef, at: Vec3 }`
  - `Reverse { pass: PassRef }`
  - `MovePass { pass: PassRef, before: Option<PassRef> }` (`None` = last).
  - `Link { after: PassRef, link: LinkKind /* clearance | retract | height{z} | stay_down */ }`
  - `Lead { pass: PassRef, lead_in: Option<Lead>, lead_out: Option<Lead> }`,
    `Lead = arc { radius, sweep } | line { length } | none`.
- `Boundary = geometry { refs: Vec<String> }` (faces or a sketch profile, the forms' geometry
  ref format, read again on every generate, so a boundary follows the model) `| drawn { loops:
  Vec<Vec<BoundarySeg>> }` with `BoundarySeg = line { a, b } | arc { center, radius, start,
  sweep }` in the toolpath's frame XY (cam-model keeps only serde; no `cad_values` there).
- `PassRef { index: u32, start: Vec3, end: Vec3, length: f64 }`: the pass's place in the
  toolpath plus its signature, so a regenerated toolpath can find "the same" pass.
- New `FindingKind`s: `EditSkipped { edit: String, why: SkipReason }` (`pass_not_found`,
  `left_nothing`, `would_gouge`, `not_editable_here`) and `EditLeftUncut { edit: String, length: f64 }`.
  Old readers read them as `Other` and still show them.
- Every crate's exhaustive `FindingKind` match gets the arms in the same PR (INTERFACES rule).
- `doc` `check_operation` validates edits: caps (200 edits, 10,000 boundary segments, 10,000
  pass refs), finite numbers, radius > 0, `z_min <= z_max`, ids unique. Format-pending file
  `crates/doc/src/format/pending/toolpath-edits.rs`.

**Step 2, the maths: new crate `crates/cam-edit`** (`solidcraft-cam-edit`, deps `cam-model` and
`math` only, no kernel; a row in `xtask/src/layers.rs`, the integrator's OK first).
- `passes(&Toolpath) -> Vec<Pass>`: a pass is the run of moves from the feed move after a
  rapid to the last feed move before the next rapid (`Section` moves ride along; a `Cycle` or a
  `TextEngrave` is a pass of its own). Each pass knows its entry (the leading moves that go
  down), its body and its exit (the trailing moves that go up).
- `find(&[Pass], &PassRef) -> Option<usize>`: the same index with start and end within 0.01 mm
  and length within 0.1 %; else the one pass anywhere whose signature is within those limits;
  else none (two candidates also count as none: never guess).
- `apply(&Toolpath, &[ToolpathEdit], &Context) -> (Toolpath, Vec<Finding>)`, `Context` = the
  operation's heights (clearance, retract, top, stepdown, ramp angle, feeds) and the resolved
  boundary loops. Edits run in order on the passes; the moves are rebuilt once at the end.
- **Trim** is exact on lines, arcs and helices: each move is cut at its crossings with the
  boundary's lines and arcs (line-line, line-arc, arc-arc in closed form; a helix is split by
  angle, its Z linear in angle, so the pieces are still helices). Inside or outside by winding
  number at each piece's middle. Kept pieces of one pass become separate passes. A piece
  shorter than 0.05 mm is dropped. `Cycle` and `TextEngrave` are kept or dropped whole by
  their point (a G47 text cannot be cut in half; partly inside = kept, named in a finding).
- **Delete, Split, Reverse, Move** work on the pass list. Reverse runs the body backwards (arcs
  swap ends and turn the other way; helices go up instead of down, so a reversed pass's entry
  is rebuilt, never reversed into a climb out of the cut).
- **Rebuilding links and entries** (the safety core). A link between two passes that were
  neighbours before and are untouched is kept move for move. Every other link is rebuilt as
  `build.rs` does it: straight up to the clearance height, rapid over, rapid down to the retract
  height, then the entry. A pass whose own entry was cut off gets a new entry by George's pick
  (default: ramp down along the kept piece from the level above at the operation's ramp angle,
  back and forth along it if it is shorter than the ramp; the material above that level was
  cut by the passes above, which the same 2D trim kept over the same XY). With no ramp angle
  the operation plunged anyway, and the new entry plunges at the plunge feed.
- **Link** and **Lead** edits add moves outside what the strategy checked, so they go through
  the gouge check in step 3 before they are kept.
- Anything an edit cannot do becomes `EditSkipped` at the pass's start (or the boundary's
  centre) and the edit is passed over; the rest still apply. `apply` never fails and never
  panics: hostile edits (NaN, huge counts, zero radii) were refused by `check_operation`, and
  `apply` checks again and skips.
- Deleting or trimming cut from a clearing operation (face, pocket, adaptive, slot) puts one
  `EditLeftUncut` at the middle of each stretch removed: later passes and later operations will
  meet that material at more than the planned width. The simulation shows where (step 6).

**Step 3, engine (my files: `cmd/manufacture_toolpath_edit.rs`, its schema and tests).**
- One hook in `toolpath_of` (PR #32's file, asked of "Generate and show CAM toolpaths"): after
  the strategy, resolve each Trim's geometry boundary (silhouette of the picked faces, or the
  sketch profile, through `cam-toolpath`'s `resolve`) and call `cam_edit::apply`; the result is
  what is cached and what every reader gets. `Generated` gains `edited: bool` and the edit
  findings join the strategy's findings.
- Gouge check on added moves: the moves a Link or Lead edit added are run through
  `cam_sim::check_part` against the setup's part bodies (the kernel-backed `Obstacle` the
  Simulate thread provides); a gouge skips that edit with `EditSkipped { why: would_gouge }`.
  Only the added moves are checked, so it costs milliseconds.
- Commands (each with an I/O schema, none opens a dialog): `cam.toolpath.passes` (the passes of
  an operation's current toolpath with their `PassRef`s, for picking),
  `cam.toolpath.edit.add`, `cam.toolpath.edit.update` (turn on or off, change values),
  `cam.toolpath.edit.delete`, `cam.toolpath.edit.move` (reorder the edit list),
  `cam.toolpath.edit.clear`.

**Step 4, UI (my files: `ui-egui/src/manufacture_toolpath_edit.rs` + tests, locale
`assets/locales/pending/manufacture-toolpath-edit.json`).** The Edits panel; pass picking and
highlight through an API asked of the toolpath view (pick a drawn toolpath under the cursor ->
operation and move index; highlight a set of move ranges); the boundary rectangle through
`wcs_ray_on_plane`; the edited mark through `tree_row`; one hook line in
`manufacture_window.rs` (Wren's file, asked).

**Step 5, readers.** Setup sheet (Lou): "Toolpath edited by hand (n edits)" under the operation,
with its edit findings. Post (Paul): one comment line `(TOOLPATH EDITED BY HAND)` in the
operation's header. In-process stock and Simulate get the edited toolpath through
`toolpath_of` with no change.

**Step 6, follow-up asked of Sim Simone.** An "over-engaged" event in `simulate`: a feed move
whose tool removes more than the operation's stepover across, or more than its stepdown deep,
read from the dexel stock. It is what turns `EditLeftUncut` into a measured place on screen.
Not needed for steps 1-5.

## 4. Budget

Splitting is O(moves x boundary segments) with a bounding-box grid on the boundary: a
1,000,000-move toolpath against a 200-segment boundary is under 0.5 s; a typical 2.5D toolpath
(10,000 moves) is a few milliseconds. Pass building and relinking are linear. Memory: one copy
of the moves. It runs inside generation, wherever generation runs (off the window thread once
PR #32's generate is), never on a repaint.

## 5. Failure modes

- An edit that no longer fits: skipped, named, toolpath still made, warning mark on the edit
  row and in the findings list (which zooms to its point).
- A trim that would leave nothing (a `keep inside` boundary that misses the toolpath) is
  skipped as `EditSkipped { why: left_nothing }`: the toolpath stays as it was and the edit row
  says why, rather than an empty operation.
- An added link or lead that would gouge: skipped and named.
- 3+2: edits work in the work plane's frame, like the moves. Simultaneous multi-axis: only
  delete, move and split apply; trim, reverse, link and lead are skipped with
  `not_editable_here` until a 5-axis plan covers tool-axis entry and retract.
- Engraving: delete and move only (one `TextEngrave` move).
- Hostile input never panics: `check_operation` refuses it, `apply` re-checks, and a
  `hostile_params_never_panic`-style test feeds random edits to `apply`.

## 6. Tests (analytic expectations; crate `cam-edit` area files, engine and UI tests)

- Trim a 40 x 40 square contour (r 5 corners) by the half plane x < 0: kept length is exactly
  half; every cut point on x = 0; arcs split at their exact angle.
- Trim a circle r 10 by a square of side 10 centred on it: four arcs of 10·(pi/2 - 2 asin(...))
  each, analytic.
- Trim a helix: Z at the cut equals the linear-in-angle value.
- Trim keeps inside / outside: the two results' cut lengths add to the original.
- Drill: holes kept or dropped whole by their point; a G47 straddling the boundary kept and
  named.
- Delete, split, reverse, move: pass counts, total cut length unchanged by reverse/split/move,
  reversed arcs' `ccw` flipped, every rebuilt link rises to the clearance height before any
  rapid across.
- New entry after a trim: ramp angle and start height as planned; no plunge where the
  operation ramps.
- Survives regeneration: generate a pocket, delete pass 3, change the stepover slightly, and the
  edit finds the same pass by signature; change it a lot, and the edit is skipped with
  `EditSkipped` while the toolpath is still made.
- Simulation: every edited reference toolpath through `cam_sim::simulate` and `check_part`
  against its reference part: no gouge, no rapid in stock.
- A Lead edit whose arc would cut the wall is skipped as `would_gouge`.
- UI scenario: pick a pass, delete it, see the edited mark, undo, mark gone.

No Fusion comparison is committed; if George wants one, it is a shop acceptance check.

## 7. Release (PRs into `cam`, each to Verify Vera with its head sha)

1. Integrator PR: `cam-model` edits contract + new finding kinds + `doc` checks +
   format-pending file (I draft, Ida owns).
2. `cam-edit` crate: passes, matching, trim, delete, split, reverse, move, relinking, entries,
   with its tests. (Can start now against hand-made `cam-model` values.)
3. Engine: the hook in `toolpath_of`, gouge check on added moves, `cam.toolpath.*` commands.
   After #32 lands.
4. UI: Edits panel, pass picking, edited mark. After #32 and the forms PR land.
5. Link and Lead edits (they need the gouge check of 3).
6. Sheet and post lines (Lou's and Paul's files, small PRs by them or me with their OK).

No machine trial is new here: an edited toolpath is posted like any other, and its first cut
on a real machine is George's call as always.
