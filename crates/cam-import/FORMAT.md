# `solidcraft-cam-job/1`: the imported job folder

This is for exporter authors: the shop's SurfCAM and Fusion exporters live outside this repository, and this file is what they write to. The reader is `cam_import::read` in this crate. Any difference between this file and the code is a bug in this file. The engine's `cam.job.import` brings a folder into a design. Plans: `cam-plan/Plan - Imported jobs and locked toolpaths (2026-12-07).md`, `Plan - Rebuilt SurfCAM operations (2026-12-09).md` and `Plan - Fusion migration (2026-12-10).md`.

The reader treats every folder as hostile.
- A problem with the whole job refuses the job. That includes:
  - a bad `format` or `units`, a setup that can't be read, or a limit passed;
  - `source` over 2000 chars;
  - any `bodies` or `programs` entry that can't be read or breaks its limits;
  - a setup's `part_bodies`, `fixture_bodies`, fixture `body` or stock `body` naming a body that is not in the job's `bodies`;
  - a `preceding_setup` stock that doesn't name an earlier setup.
- After the job reads, the design is checked against it: a listed body the *design* doesn't have, or a machine that is neither the design's nor the shop's, becomes a note, not a refusal.
- A problem with one operation leaves that operation out, names why in the report, and the rest of the job still imports.
- A `rebuild` block that can't be read leaves its operation locked only.
- Nothing the job says is trusted as checked. Every imported toolpath is red until Millmold's own part check passes.

## The folder

```
job.json            the job (this file's format)
moves/<op>.json     one moves file per operation that has moves (any relative path; job.json names it)
model.step          the part's model, optional (any relative path; job.json names it)
```

Paths are relative to the folder, with `/` separators. A path is refused when it is empty or over 1024 bytes, starts with `/`, holds a `\` or any `:` (so no drive letter), starts with `./`, or has a `..` part. Caps:
- `job.json`: 16 MiB.
- Each moves file: 64 MiB. The cap applies to Millmold's stored copy of the moves too.
- All moves files together: 512 MiB. This counts each file read **and** Millmold's stored copy, so keep the raw moves to roughly half of it.

**Opening an export.** `cam.job.open` (File > Open Fusion Export..., or starting the app with `--cam-job "<folder>"`) makes a new, unsaved design from the export: its model first, then the job. It needs `model`. The design that is open is never touched, and nothing is written to the export.

- The folder may be the export itself, a folder of exports, or a part's folder: the newest export in `<part>/CAM_Data/Fusion export/` is opened then.
- Write an export as `<name>.partial` and rename it last. A folder ending in `.partial` is never opened.
- An export inside `<part>/CAM_Data/Fusion export/` belongs to that part: the design's programs go to that part's `G-Code` folder, unless the app was started for a job.
- The answer lists the toolpaths that can be edited, the locked ones, and those left out with the reason.

**Unknown keys** are refused, so a misspelled key is caught, never silently dropped. In an operation or its `work_plane`, that operation is left out, named with the key. In a setup, its stock, a body, a program or a fixture, the whole job is refused. Only the top level of `job.json` ignores unknown keys. Spell keys exactly as written here.

## `job.json`

| Key | Type | Required | Meaning |
|---|---|---|---|
| `format` | string | yes | Exactly `"solidcraft-cam-job/1"`. |
| `units` | `"inch"` or `"mm"` | yes | Every length, point and feed in `job.json`, `rebuild` blocks and moves files, except `tools` (see below). Feeds are per minute in these units. There is no default. |
| `source` | string, ≤ 2000 chars | no | Free text naming the exporter and the source file. Shown, never parsed. |
| `model` | string (path) | no | The part's model file, for example `"model.step"`. |
| `setups` | list, ≤ 200 | yes | See *Setups*. |
| `tools` | list, ≤ 5000 | yes | Each tool exactly as a `solidcraft-tool-library/1` file holds it, in **millimetres and radians** whatever `units` says. That is the same converter as the K: tool library export (proshop-project #13). Each tool has a unique `id`. Give the **document's own tool**: its stick-out, holder and lengths. A library match is only a link, and a difference becomes a finding. A chamfer mill's point goes in `tip_angle`, the angle across the point (a 45 degree a side tool is π/2). A per-side `taper_angle`, as Fusion states it, is also read: alone it gives the point, and beside a `tip_angle` that disagrees, `tip_angle` is used and the import says both numbers. A tool that fails the library checks is left out, with every operation that uses it. |
| `operations` | list, ≤ 500 | yes | In program order. See *Operations*. |
| `bodies` | list, ≤ 5000 | no | The model's bodies, `{ "name", "role", "source" }`. `name` is unique, at most 200 chars, as the model file names the body. `role` is `"part"`, `"stock"`, `"fixture"` or `"other"`. `source` is free text, shown only. A setup's `part_bodies`, `fixture_bodies` and `body` stock may name only these. |
| `programs` | list, ≤ 500 | no | The source's NC programs, `{ "name", "number", "comment", "operations": [op ids] }`. `number` is optional, 1-99999 (0 is not a program). These are shown and kept for the sheet only: Millmold's own O-number rule decides the posted programs. An id that wasn't imported becomes a note. |
| `mmt` | object | no | The exporter's own block. Only `skipped_operations` in it is read: a list of `{ "id", "name", "why" }`, one for each toolpath the exporter left out. The import names each with its reason (one line, cut at 300 chars). |

## Setups

| Key | Type | Required | Meaning |
|---|---|---|---|
| `id` | string | yes | Unique in the job. Operations name it. |
| `name` | string, ≤ 200 chars | yes | As the programmer named it, for example `"OP50"`. |
| `origin` | [x, y, z] | yes | The WCS zero, in model coordinates. |
| `x_axis`, `z_axis` | [x, y, z] | yes | Directions in model coordinates, at right angles. They need not be unit length. |
| `work_offset` | string | yes | `"G54"` to `"G59"`, `"G154 P1"` to `"G154 P99"` (`"G54.1 P1"` is accepted too). |
| `stock` | object | no | See *Stock*. Left out: Millmold sizes a box around the part and says so. |
| `op_number` | integer 1-9999 | no | The ProShop op number, for example 50. |
| `machine` | string | no | A **Millmold machine id**, mapped by the exporter through an exact table and never guessed. One of the shop's machines the design doesn't have yet is added to it. Any other id becomes a note, and no machine is set. |
| `part_bodies`, `fixture_bodies` | [body names] | no | Names from `bodies`. A name the design doesn't have becomes a note. A STEP file keeps a solid once however often it is placed, so one name stands for every placement: in `fixture_bodies` all of them become fixtures, with a note; in `part_bodies` it is one of them, the first unless `part_placement` says which. |
| `part_placement` | whole number from 1 | no | Which placement of the setup's part body this setup cuts, counted in the model file's order: down the assembly tree, each sub-assembly to its end before what comes after it. Only with exactly one name in `part_bodies`; leave it out for the first; when there are several, a note then says that only the first is the setup's part. |
| `fixtures` | list, ≤ 200 | no | `{ "library": "<Millmold fixture library id>", "body": "<body name>"? }`. The id comes through an exact table. These aren't placed yet: the setup notes them, and the listed `body`, if any, is what the part check sees. |

### Stock

These are all in the setup's WCS, in the job's units. One of:

- `{ "min": [..], "max": [..] }`: a box (the older form, still read).
- `{ "kind": "box", "min", "max" }`: a box.
- `{ "kind": "relative_box", "min", "max", "rule": "<text>" }`: the box the source computed, with its rule (for example "0.1 in on sides, 0.05 in on top") kept as a note. It is never worked out again.
- `{ "kind": "cylinder", "center": [..], "radius", "z_min", "z_max" }`.
- `{ "kind": "body", "body": "<name from bodies>" }`. If the design lacks the body, the setup gets a box around the part and a note. A body whose role isn't `stock` or `part` gets a note.
- `{ "kind": "preceding_setup", "setup": "<id of an EARLIER setup>" }`: Millmold uses that setup's in-process stock, never a box.

## Operations

| Key | Type | Required | Meaning |
|---|---|---|---|
| `id` | string | yes | Unique in the job. |
| `name` | string, ≤ 200 chars | yes | |
| `setup` | string | yes | A setup `id`. |
| `tool` | string | yes | A tool `id` from `tools`. |
| `spindle_rpm` | number | yes | Above 0. |
| `cutting_feed`, `plunge_feed` | number | yes | Per minute, in the job's units. 0 or more, under 1,000,000 mm/min after conversion (about 39,370 in/min). |
| `coolant` | string | yes | `"off"`, `"flood"`, `"mist"`, `"through_tool"`, `"air"` or `"air_through_tool"`. |
| `compensation` | string | yes | `"computer"`, `"control"`, `"wear"` or `"inverse_wear"`. Under control, wear or inverse wear, the moves are a nominal path. |
| `comp_side` | `"outside"` / `"inside"` / null | when comp is in the control | Set exactly when `compensation` is control, wear or inverse wear (`"on"` is refused there). Null or left out under computer. A wrong pairing leaves the operation out. |
| `spindle` | `"cw"` or `"ccw"` | yes | No default. |
| `point` | `"tip"` or `"centre"` | yes | Whether the moves place the tool's bottom centre (`tip`) or the centre of its corner radius (`centre`). Fusion posts the tip. No default. |
| `work_plane` | `{ "origin", "x_axis", "z_axis" }` | no | A 3+2 work plane in the setup's WCS. The op's moves are then in this plane's frame. |
| `multi_axis` | bool | no | Simultaneous moves, each with its own `axis`. Not allowed together with `work_plane`. |
| `moves` | string (path) | yes, unless out of date | The moves file. See *Moves*. |
| `toolpath` | `"current"` or `"out_of_date"` | no (current) | Out of date: leave `moves` out and give a `rebuild` block. Millmold makes the rebuilt op only, red "nothing to compare". The exporter must check validity, and never posts or regenerates a stale op. |
| `suppressed` | bool | no | Kept. A suppressed op never posts. |
| `optional`, `protected` | bool | no | Shown as notes. |
| `source` | string, ≤ 2000 chars | no | The exporter's words for the op. Shown, never parsed. |
| `settings` | object | no | The source's settings as shown values (stock to leave goes here as text). Shown read-only; they never decide anything. `locked_reason` (string, one line in shop words, cut at 300 chars) says why the op has no `rebuild` block, and shows as a note on its toolpath, on the screen only. With neither it nor a `rebuild` block, Millmold says the export has the op's moves but no settings to make it again from. Builds from before it was added take it and don't show it. |
| `rebuild` | object | no | See *Rebuild block*. |

## Moves

A moves file is a JSON list. The first move is a rapid. Each move is:

```json
{ "kind": { "kind": "rapid" },  "to": [x, y, z], "axis": [0, 0, 1], "feed": 0 }
{ "kind": { "kind": "linear" }, "to": [x, y, z], "axis": [0, 0, 1], "feed": 40 }
{ "kind": { "kind": "arc", "center": [x, y, z], "normal": [0, 0, 1], "ccw": true }, "to": [x, y, z], "axis": [0, 0, 1], "feed": 40 }
{ "kind": { "kind": "cycle", "cycle": { "cycle": "peck", "peck": 0.1 }, "depth": 0.5, "retract": 0.1 }, "to": [x, y, z], "axis": [0, 0, 1], "feed": 8 }
```

- **Frame**: the setup's WCS, or the op's `work_plane` when it has one (3+2 moves un-rotated into that plane). Lengths are in the job's units.
- **Feed**: per minute, ignored on rapids. On a linear, arc or cycle move it must be above 0 and under 1,000,000 mm/min after conversion.
- **Axis**: the tool axis, within 1e-6 of unit length. It must be exactly (0, 0, 1) unless `multi_axis`.
- **Point**: with `point: "centre"`, every move is lowered to the tip by the corner radius along the axis (a ball end mill: by max(corner radius, diameter / 2)).
- **Arc**: in the plane normal to `normal` (one of the six main directions, G17/18/19, unless `multi_axis`), `ccw` seen from +normal. The start and end radii from `center` agree within 0.001 mm, and the radius is over 0.001 mm.
- **Cycle**: one hole. `to` is the hole's top on its axis, `depth` is how far the tip goes below `to` (positive), and `retract` is the R plane in the frame (at or above `to`). `cycle` is one of:
  - `{"cycle":"drill","dwell_s":0}`
  - `{"cycle":"peck","peck":..}`
  - `{"cycle":"chip_break","peck":..}`
  - `{"cycle":"tap","rigid":true}`
  - `{"cycle":"bore","dwell_s":0}`
- A cycle is refused in a `multi_axis` operation, and when `point` is `"centre"` on a tool with a corner radius (give cycles at the tip). `peck` is above 0, and `dwell_s` is not negative.
- Any other kind (probe, engrave, manual) leaves the operation out, by name. At most 2,000,000 moves per operation.

## Rebuild block

This is the source operation in Millmold's own terms, mapped by the exporter. Only `kind` is required. A missing field takes Millmold's default, and the op names that.

| Key | Type | Meaning |
|---|---|---|
| `kind` | `"face"`, `"contour2d"`, `"pocket2d"`, `"adaptive2d"`, `"flow3d"`, `"blend3d"`, `"parallel3d"`, `"steep_shallow3d"`, `"contour3d"`, `"adaptive3d"`, `"drill"`, `"chamfer2d"` or `"trace"` | More kinds are added one small PR at a time, in the plan's order (bore, slot, thread mill, probe, manual NC). |
| `source_type` | string | The source's operation type name. Shown only. |
| `top`, `bottom`, `clearance`, `retract`, `feed_height` | number | Heights along the op's tool axis, in its frame (the same frame as its moves), in the job's units. `bottom` ≤ `top`. `feed_height` is not negative. An out-of-date op **needs** `top` and `bottom`. |
| `heights_from` | object | Where `top`, `bottom`, `clearance` and `retract` each come from, so the height follows a changed part or stock: `{"bottom": {"from": "stock_top", "offset": -0.5}}`. `from` is `stock_top`, `stock_bottom`, `model_top`, `model_bottom`, `contour`, `hole_top`, `hole_bottom`, `top`, `bottom`, `clearance`, `retract`, `origin` or `pick`; `offset` is signed (left out: 0). A `pick`, and only a `pick`, also gives `face` (`{"samples": [...]}`, as in `picks.faces`) or `point`. Still send the finished number beside it, not rounded: Millmold takes the reference only when it gives that number here too (within 0.0005 in), and otherwise keeps the number and says so. `contour`, `hole_top`, `hole_bottom` and a picked point always keep the number. Not read by `drill` and `chamfer2d`. |
| `stepdown`, `stepover` | number | Above 0. |
| `stepover_at` | `"tip"` or `"face"` | `blend3d` only: `stepover` is measured between the tool's tips, or on the faces. Millmold measures on the faces: one at the tip becomes the one there that takes as many passes, read from the moves. Left out: `"face"`, named. |
| `optimal_load` | number | `adaptive2d` and `adaptive3d`: how wide its cut is held, above 0. Left out: Millmold's default, named. |
| `rest` | true or false | `adaptive2d` and `adaptive3d`: it cuts only what the toolpaths before it left. Left out: false. |
| `wall_stock`, `floor_stock` | number | May be negative. |
| `ramp_angle` | number, degrees from flat | Above 0 and at most 90. To plunge, **leave it out**: 0 refuses the block. |
| `roughing_passes`, `finish_passes`, `finish_stepover` | whole numbers, 1 to 50 and 0 to 50; number | `contour2d` only: passes toward the wall, `stepover` apart, then finishing passes `finish_stepover` apart (above 0; needed for more than one) at the last depth. Left out: one pass and none. |
| `repeat_finish` | true or false | `contour2d` only: the last finishing pass is run a second time at the same size (with no finishing pass, the last roughing pass). Left out: false. |
| `take_stock` | true or false | `contour2d` with more than one roughing pass: true when they were cut only where stock stood, false when every pass ran its whole length. Left out: false, named. |
| `extensions` | list, ≤ 10,000 | `contour2d` and `chamfer2d`: `{"at": [x, y, z], "by": number}` for each end of an open chain that was made longer (minus: shorter). Checked and no more: Millmold runs an open contour on until it is out of the stock, and says where that is further than the moves went. |
| `same_diameter` | true or false | `drill` only: true when the source took every hole of a picked one's diameter. Millmold picks each hole by itself and says so. |
| `side` | `"outside"`, `"inside"` or `"on"` | Contour side. Millmold reads each loop's own side from the moves, and uses this one where they don't show it. For an open chain `outside` is the air's side; `inside`, the metal's, is taken only where the moves show it over a flat beside the edge. With no moves and no side, the op is left out, never guessed. |
| `cycle` | as in *Moves* | Drill cycle. Here `dwell_s` is 0 to 60. |
| `chamfer_width` | number | `chamfer2d` only, and **required** there: the chamfer's width on the top face, above 0. |
| `tip_offset` | number | `chamfer2d` only: how far the tool's point runs below the chamfer's lower edge, 0 or more. Left out: Millmold's default (0.5 mm), named. |
| `cusp`, `extension`, `tolerance` | number | `flow3d` and `blend3d`: the scallop height to leave (above 0, in place of `stepover`), and how far each pass carries on past the faces' edges (0 or more). `flow3d` and `adaptive3d`: how far the path may stand from the exact one (above 0). |
| `fine_stepdown`, `flats` | number; true or false | `adaptive3d` only: the finer steps it goes back up in between its levels (above 0; left out: none), and whether it adds a level at each flat (left out: false). |
| `slope_from`, `slope_to` | number, degrees from flat | Every 3D kind, 0 to 90, `slope_from` under `slope_to`: the slopes the source held it to. `parallel3d`, `steep_shallow3d` and `contour3d` keep them. Millmold has no such limits for `flow3d`, `blend3d` and `adaptive3d` yet, so anything tighter than 0 to 90 keeps those locked, with that reason. |
| `steep_angle` | number, degrees from flat | `steep_shallow3d` only, 0 to 90: where it changes from levels to rows. Left out: Millmold's default, named. |
| `angle` | number, degrees from X, -360 to 360 | `parallel3d` and the rows of `steep_shallow3d`, anticlockwise in the op's frame. Left out: read from the moves of a `parallel3d`. |
| `direction` | `"climb"`, `"conventional"` or `"both"` | Every milling kind but `face`, `trace` and `chamfer2d`: which way its passes are cut. An adaptive with `both` cuts both ways here too. A `contour2d` with `both` along open chains takes its roughing passes both ways here too, and one round a closed loop stays locked, with that reason; where it doesn't say, it is read from the moves. The rest climb here, and one that didn't says so. The 3D finishes keep all three. Left out: Millmold's default, named. |
| `spiral` | true or false | `steep_shallow3d` and `contour3d`: one spiral down in place of levels where they close round. Left out: false. |
| `layers` | true or false | Every 3D kind: the source stepped down to the faces in several layers. True keeps the op locked, with that reason. |
| `own_model` | object | Any kind: the source made this op on a model of its own. `{"mode":"add","bodies":["name", ...]}`: `add` when that model came beside the setup's part, `replace` when it stood in for it; `bodies` names its bodies as the design does (may be left out). The op stays locked, with that reason, since Millmold can't give one op its own model yet: on the setup's part it would cut away a fillet only that model has, or drop into a hole that model leaves out. A build from before it was added keeps the op locked too. For an op made on the setup's part alone, leave it out and give `"own_model": "none"` in the op's `settings` instead, which every build takes. When a job says neither for an op that comes in editable, the import says so once, with how many. |
| `gaps` | [string], ≤ 200 | The exporter's own lines on what it could not map, in shop words. No empty lines, each ≤ 2000 chars. |
| `source_settings` | object | The source's setting names and values. Shown only. At most 200 entries and 32,000 chars as JSON. |
| `picks.edges` | list, ≤ 10,000 | Model coordinates. Each is `{"kind":"line","from","to"}` (longer than 0.001 mm) or `{"kind":"arc","from","to","center","normal"}` (anticlockwise about the unit `normal` from `from` to `to`; both ends on one circle within 0.001 mm, in the plane square to `normal`), or, for any other curve, `{"kind":"points","points":[[x,y,z], ...]}`: 2 to 1,000 points along it, no two in a row the same, so close that a straight line from each to the next is within 0.0001 in of the curve. |
| `picks.faces` | list, ≤ 10,000 | `{"samples": [[x,y,z], ...]}`: 1 to 1,000 points (empty is refused) the exporter sampled inside each picked face's trim, in model coordinates. |
| `picks.holes` | list, ≤ 10,000 | `{"at", "axis", "depth", "diameter"?}`: `at` is where the cycle starts on the hole's axis, `axis` is a unit vector pointing out of the hole, and `depth` (above 0) is drilled below `at`, to the point of the tool. Model coordinates. |
| `picks.hole_faces` | list, ≤ 10,000 | `drill` only: the hole walls picked, as `picks.faces`. Checked and no more: `picks.holes` says which holes are drilled, and how deep. |
| `picks.boundary` | object | What the source held the op within: `chains`, each the curves of one closed loop in order, as in `picks.edges`, a loop inside another being a hole in it (loops may share an edge: the space between them is meant); `tool`: `"inside"` (the whole tool stays within them), `"center"` (left out: this one) or `"outside"` (it goes just past them); `offset`: how far **out** the boundary was moved before that, minus for in (left out: 0); `contact`: true when it limits where the tool touches the part, not where the tool is. Model coordinates. |
| `picks.surfaces` | list, ≤ 200 | Faces the source treats their own way: `mode` (`"avoid"`, `"machine"` or `"fixtures"`), and either `whole_model: true` (every face in no other group) or `faces` (as `picks.faces`); `wall_clearance` and `floor_clearance`, 0 or more. |

Each kind reads these fields and picks:

| Kind | Picks | Fields it reads |
|---|---|---|
| `face` | none (the setup's stock top), or `faces` and `edges` of the part whose outline it was held to. They are used where the moves face all of that outline and not all of the stock | `top`, `bottom`, heights, `stepdown`, `stepover`, `floor_stock` |
| `contour2d` | `edges`, the chains cut, closed or open. One open chain makes an open contour of the op: each run of edges is cut from the side that is air, down the line where the moves run on it, or over the flat beside it where they do | as `face`, plus `side`, `wall_stock`, `ramp_angle`, `roughing_passes`, `finish_passes`, `finish_stepover`, `repeat_finish`, `take_stock` |
| `pocket2d` | `faces`, the floors; or, with no `faces`, `edges`, the closed loops cleared inside | as `face`, plus `wall_stock`, `ramp_angle` |
| `adaptive2d` | `faces`, the floors; or, with no `faces`, `edges`: closed loops cleared inside, or the part's outline with the stock round it cleared. Which one is read from the moves; an out-of-date op needs `side` (`"inside"` or `"outside"`) | as `pocket2d`, with `optimal_load` in place of `stepover`, plus `rest`. With `rest`, one that cut only part of its area comes in switched off, as `flow3d` does |
| `flow3d` | `faces`, the faces followed, curved ones too: give each at least one sample inside it | `top`, `bottom`, heights, `stepover` or `cusp`, `wall_stock`, `floor_stock`, `extension`, `tolerance`. Which way the passes run is read from the moves. It comes in switched off with its original on: a compare of the two that matches switches them round, and a person can at any time. |
| `blend3d` | `faces`, as `flow3d`; `curves`, two runs of the faces' edges its passes go between, the first one cut first. With no `curves` Millmold goes from one edge of the faces to the opposite one, and says so. With more than two the op stays locked | as `flow3d`, plus `stepover_at`. It comes in switched off, as `flow3d` does. |
| `parallel3d`, `steep_shallow3d`, `contour3d` | `boundary` and `surfaces`, as `adaptive3d`; here a `contact` boundary holds where the tool touches, as the source's did | `top`, `bottom`, heights, `stepover` (`parallel3d`), `stepdown` (`contour3d`), both or `cusp` (`steep_shallow3d`), `wall_stock`, `floor_stock`, `tolerance`, `slope_from`, `slope_to`, `direction`; `angle`; `steep_angle`; `spiral`. They come in switched off, as `flow3d` does. |
| `adaptive3d` | `boundary`; `surfaces` | as `adaptive2d`, plus `fine_stepdown`, `flats`, `tolerance`. With `machine` faces only those are cut, the rest of the part kept clear of; `avoid` faces are kept off by the larger of their clearances. With no `boundary` it is held to the stock. `contact` is not in Millmold yet: the tool's center may then go a radius past the boundary, and the op says so. It comes in switched off, as `flow3d` does. |
| `trace` | `edges`, the lines the tool's tip runs along, edges of the part or not (a sketch's lines, a text's outlines), all at one height | `top`, `bottom`, heights, `stepdown`. The lines that are no edge of the part come in as a sketch named after the op. One whose moves ran beside its lines stays locked. |
| `drill` | `holes` | `cycle`. Each hole's `depth` sets how deep: what it goes past the floor of the model's hole becomes the drill's point and break-through. A pointed tool (spot drill, countersink, chamfer mill) that stops above the floor comes in as the chamfer it leaves on the hole's top edge: send its holes with the depth it ran, like any other. The op stays locked, with the reason, when its holes go past their floors by different amounts, stop short of them with no chamfer, or are chamfered to different sizes. |
| `chamfer2d` | `edges`, the top edges chamfered | `chamfer_width`, `tip_offset`. The depth follows from them and the tool's tip angle, so the heights and step-downs don't apply. The tool must have a tip angle (chamfer mill, spot drill, countersink): with any other tool the op stays locked, and the report says why. |

An example `chamfer2d` block, in inches: a 0.008 in edge break round the top of a 14 by 13.75 by 0.75 in plate (only the first of the four top edges is shown):

```json
{ "kind": "chamfer2d", "source_type": "2D Chamfer", "chamfer_width": 0.008, "tip_offset": 0.03,
  "picks": { "edges": [ { "kind": "line", "from": [-7, -6.875, 0.75], "to": [7, -6.875, 0.75] } ] } }
```

The block, `picks`, and each curve, face and hole refuse unknown keys, so a misspelled key is caught rather than ignored. A block that fails any of these rules leaves its operation locked only. An out-of-date operation has no locked moves to fall back on, so it is left out entirely.

**A rebuilt operation is held against its own moves.** When the block would cut deeper than the moves do, or where they never go, the operation stays locked with its moves, and the note says why. That is how an area picked for a face, a trimmed contour or chamfer, a tapered wall, or a partly cleared pocket floor is caught, whether or not `gaps` names it. Picks name every copy of a pattern, each where it lies on the model: moves well away from all of them keep the operation locked too. A face also stays locked when the part or a fixture stands above its bottom anywhere over the stock (a strap reaching in from beside it, too), a floor too big for its cutter to be looked at all over stays locked and says so, and a hole the moves never drilled as deep is left out of a drill, by name. A block that stops short of the moves is rebuilt, with a red line saying by how much. An out-of-date operation has no moves to hold it against, so a red line says to look at where it cuts.

## Checks an exporter can run on its own

- Every number is finite and no length passes 100,000 mm. Feeds stay under 1,000,000 mm/min after conversion.
- Names are non-empty and at most 200 characters. Ids are unique per list.
- An inch job that holds a known 1.000 in dimension reads as 25.4 mm everywhere: picks, heights, stock, moves. Tools are already in mm.
