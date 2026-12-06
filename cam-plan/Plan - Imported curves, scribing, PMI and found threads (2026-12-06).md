# Plan: imported curves, scribing, PMI and found threads

Written 2026-12-06 by the thread "Bring in PMI and scribe lines, and machine scribes". George's page:
https://claude.ai/artifact/8sP3NCvFwevvWPNCxZbTEN. Nothing here is built yet. Reviewer: Vera. Contract
points below were agreed with the integrator and the 2.5D thread on 2026-12-06.

## What George asked for

1. Customer scribe lines ("line files in the air": loose 3D curves, not edges of the solid) come in and show
   on the model. Customers send them every way: inside the part's STEP, as a separate IGES, as DXF or DWG.
2. A Scribe operation, 3-axis and 5-axis (tool square to the surface on the UMC B/C trunnions, TCPC and DWO).
3. PMI, annotations and GD&T from customer CAD, shown on the model and readable.
4. Threads recognised on imported STEP parts and used to pick the drill and set up tapping or thread milling.
   Customer models often carry a wrong hole size; the print has the real callout. Match loosely, rank
   candidates, never assume silently, quick confirm or override, remember overrides per customer.

## What the code does today (cam at 2026-12-06)

- `crates/kernel/src/step_in` with `solidcore-record`'s `step` module reads solids, surface models, colours,
  names, layers, assemblies and validation properties. A representation item that is not a body
  (`body_item`) is passed over, so a `GEOMETRIC_CURVE_SET`, a `GEOMETRICALLY_BOUNDED_WIREFRAME_SHAPE_REPRESENTATION`
  or a bare curve item is dropped without a warning. `solidcore-record`'s `Reader::curve` already reads every
  curve kind such a set holds (line, conics, B-spline, polyline, trimmed, composite pieces through edges).
- No PMI entity is read. `DRAUGHTING_MODEL` is only accepted as an unreferenced root by `step_validate`.
- `iges_in.rs` restates an IGES file as STEP; curves are read only as the trims of surfaces. Independent
  curve entities (100, 102, 104, 106, 110, 112, 126) with no owner are not restated.
- `crates/io/src/dxf` reads the ENTITIES section into 2D sketch geometry (`Geom2`); Z is not kept, and a
  3D polyline or a spline off the XY plane is flattened or left out.
- The design has 3D sketch curves, a drawing-side GD&T model (`crates/doc/src/drawing/gdt.rs`,
  `tolerance.rs`, `feature-drawing/src/gdt_leader.rs`), a thread service (`crates/doc/src/thread_forms.rs`,
  reached by CAM through kernel-api's `Threads` trait) and cosmetic thread records (`ThreadInfo`; the Import
  feature already carries `link_threads` for linked designs).
- `cam-model::Move` has a tool axis per move. `cam-surface` gives exact drop and projection on record faces.

## Pieces and pull requests

CAD-side work (A, B, E, F) is not CAM: each is its own branch off `cam`, with one design-format pending
file, reviewed by Vera like the rest. CAM reads the results only through refs.

### A. Imported curves (branch `cam-import-curves`)

- A1 kernel: `StepImport.curves: Vec<ImportedCurve>` { source item, name, colour, layer, product path and
  instance, placement applied, exact geometry as kernel-api record curves (line, circle/ellipse arc with
  trims, NURBS; a polyline stays a degree-1 spline), chain id }. Found from `GEOMETRIC_CURVE_SET` /
  `GEOMETRIC_SET` items, wireframe representations, and curve items placed directly in a shape
  representation; a `COMPOSITE_CURVE` gives one chain. Curves that are edges of a body are never repeated.
  Limits as for bodies (count, nesting, control points); a curve that cannot be read is a warning naming it,
  and the bodies still come in. Hostile input never panics.
- A2 kernel: IGES independent curve entities restated as a curve set (status flag "independent", not
  subordinate, not a parameter-space curve), with their colour, level and name.
- A3 io: a DXF read that keeps Z (LINE, ARC and CIRCLE with their extrusion direction, 3D POLYLINE, SPLINE,
  blocks expanded) into the same `ImportedCurve` list. DWG stays refused with the existing message (no open
  reader); George converts to DXF.
- A4 doc: the Import feature holds the curves (design-format pending file), rebuilt from the kept source on
  reopen as bodies are. Persistent names per curve: `<owner>::<curve name>` with owner the Import feature id
  (integrator's rule, same split at the last `::` as faces and edges; a bare name searches the setup's curve
  owners). Names are stable across reopen: source item id plus piece index.
- A5 engine: `file.insert_curves { path, onto?: import }` inserts a curves-only file (IGES, STEP or DXF)
  into an open design in file coordinates, with an optional move/rotate afterwards; schema'd command, no
  dialog when called programmatically.
- A6 display and picking: curves drawn as an overlay line pass in file colour, depth-tested with a small
  bias so a curve a few microns above a face is not swallowed; browser rows grouped by layer or set name
  with visibility; click = one curve, double click = chain. `curve.measure` reports each curve's least and
  greatest distance to the part's faces and whether its projection lands on the part (exact, through the
  kernel; no mesh).

### B. Scribe operation (branch `cam-scribe`)

Contract (integrator, 2026-12-06):
- `Strategy::Scribe { curves: Vec<String>, depth: f64, passes: Passes }`: fixed tool axis, 3-axis or 3+2
  under `OperationKind::Positional`.
- `MultiAxisStrategy::Scribe { curves, depth, lead, tilt }`: tool axis normal to the surface.
- `depth >= 0`, mm, measured along the tool axis below the surface point; angles in radians.
- New crate `crates/cam-scribe`, Layer 1, deps cam-model, math, kernel-api, cam-surface (needs an
  `INTRA_LAYER_ORDER` pair in `xtask/src/layers.rs`; row and pair added in the crate PR).

Method, fixed axis: sample each curve to the operation tolerance (chord error on the exact curve, never a
mesh); project each sample along the tool axis onto the part's record faces with cam-surface's exact drop
of a zero-radius point, then place the tool tip `depth` below it. For a ball or radiused tip the tip is
placed so the cutter's lowest contact is `depth` below the surface along the axis (cam-surface drop of the
actual cutter, minus depth), so a ball never cuts deeper than asked beside a wall. Lines and arcs that land
on a plane normal to the axis stay lines and arcs in the output.

Method, multi-axis: the surface point is the curve sample's closest point on the part (or the axis
projection; George's pick, asked), axis = outward face normal there, tilted by lead (about the cross
direction) and tilt (about the path direction). Axis smoothed along the path within an angular tolerance,
with the tip position re-solved after smoothing so depth stays exact. Reach checked with cam-kinematics
TableTable for the setup's machine; a stretch out of B or C travel is cut at the nearest reachable axis and
named in a finding.

Findings (George's rule: default to a toolpath): curve off the part, over a hole or gap (lifted over it),
farther from the surface than a limit (default asked of George), slope where a pointed tool would cut on
its flank (fixed axis), axis clamped by machine travel, across a sharp edge (lift and re-enter, or
continue; default lift). `Err` only for an invalid value or when no curve gives any cut.

Linking: retract to the op's retract height between chains, order by nearest neighbour from the last exit,
direction of each open chain chosen by the nearer end; closed chains start at the sample nearest the last
exit. Plunge at plunge feed along the tool axis.

Post and sim: fixed-axis output is plain G0/G1/G2/G3 and posts today. Multi-axis output needs the post
thread's TCPC arm (G234 with B/C per block) and the sim thread's swept-tool removal for a moving axis;
both are asked before PR B3. Nothing 5-axis leaves the computer before the machine simulation passes.

Form (forms thread owns the file): curves pick list, tool, depth, More fold with feeds, heights, the
distance limit and, for the multi-axis op, lead and tilt. Tips on every row.

PRs: B1 model arms (integrator's branch or mine, as it prefers) + every exhaustive match patched; B2
cam-scribe fixed axis with analytic tests (plane, cylinder, sphere, slope: tip depth exact, never below
depth, findings where expected); B3 multi-axis with reach checks.

Later, separate operations (George's simple-versus-advanced rule): multi-depth scribe, V-carve to a line
width, spring-loaded drag tool (no spindle, tangential lead).

### C. PMI (branch `cam-import-pmi`)

Sources: the public CAx-IF recommended practices for AP242 PMI (graphical presentation by polylines and by
tessellated geometry; semantic representation of dimensions and tolerances) and ISO 10303 entity
definitions. No third-party code.

- C1 graphical PMI: `ANNOTATION_CURVE_OCCURRENCE` / `ANNOTATION_FILL_AREA_OCCURRENCE` /
  `TESSELLATED_ANNOTATION_OCCURRENCE` items of a `DRAUGHTING_MODEL`, with their annotation plane, the
  `DRAUGHTING_CALLOUT` that groups them, their name and PMI kind, and saved views (`CAMERA_MODEL_D3` with
  the items each view shows). Stored on the Import as display-only polylines and filled areas (this is
  presentation data, not model geometry, so the mesh-decisions rule is not touched: nothing is decided from
  it). Shown as an overlay; browser list by saved view and by kind.
- C2 semantic PMI: `DIMENSIONAL_SIZE` / `DIMENSIONAL_LOCATION` with `PLUS_MINUS_TOLERANCE` or limits,
  `GEOMETRIC_TOLERANCE` subtypes with value, modifiers and datum references, `DATUM` / `DATUM_FEATURE` /
  `DATUM_TARGET`, surface texture, notes, each resolved through `SHAPE_ASPECT` and
  `GEOMETRIC_ITEM_SPECIFIC_USAGE` to the imported faces (`ImportedBody::face_origin` already maps STEP faces
  to kernel faces). Stored as records that reuse `doc::tolerance` and the drawing GD&T types where they fit.
- C3 links both ways (callout to faces, face to callouts), the tight-tolerance face colouring, and a list
  of anything not read, by entity name.

### D. Found threads (branch `cam-import-threads`)

Stored result: on the Import, per hole or boss, `ThreadInfo` as the app's own cosmetic threads use, whose
spec is the thread service's designation string with class and `-LH` as the service spells it, plus depth
and internal/external (agreed with the 2.5D thread, whose thread mill reads major, pitch, starts, hand and
class limits from it through kernel-api `Threads`). No second table.

Evidence, strongest first: (1) a semantic PMI thread callout tied to the face; (2) a text that the thread
service reads as a designation, in a PMI note, an entity name or a property near the face; (3) diameter
match; (4) context: counterbore or countersink above, cone bottom, depth, repeats in a pattern, face colour.

Loose matching (George's rule): a cylinder of diameter d is a candidate for a thread when d lies between
slightly under its tap drill and slightly over its major diameter, and also when d equals the nominal at a
rounded decimal or the nearest metric/inch cousin. Candidates carry a score and the reasons in words;
coarse series ranks above fine at equal evidence. Nothing is applied without George's confirmation: an
`import.threads.suggest` command returns groups of like holes with ranked candidates, `import.threads.set`
applies a designation to a group. A per-customer memory of his overrides (key: customer, modelled diameter,
hole kind; value: designation) is kept in a small shared file beside the tool library on K:, asked of
George before it is built.

CAM use: Drill takes the tap drill from the spec, not the modelled diameter; tapping and thread milling
defaults filled from it; the setup sheet lists threads. Hole recognition itself (cylinder walls, bottoms,
counterbores from exact faces) is shared with the "holes by type" item on the roadmap; whoever builds
first owns `recognise`, the other reads it. Ask the integrator before starting D.

## Order

A1, A2, A4, A6 (scribe lines visible) then B1, B2 (3-axis scribe on a real part) then A3, A5 (DXF, separate
file) then B3 (5-axis) then C1, C2, D, C3. C and D can go to a second thread if George wants them sooner.

## Open questions to George

Scribe tool and usual depth; drop along the tool or onto the nearest surface point; how far above the
surface a line may float and still count; his customers' CAD systems for PMI; thread face colours; sample
files (kept out of the repository and its tests, upstream's rule on commercial CAD data).
