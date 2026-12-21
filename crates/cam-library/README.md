# solidcraft-cam-library

SolidCraft CAM's tool library files: read one, check every tool, write one, and compare a
re-import with the library in use, by tool id, before anything is replaced.

The file is SolidCraft's own format: a `ToolLibrary` from `solidcraft-cam-model` as JSON with a
format tag. SolidCraft reads no other CAM product's library format. A shop's existing tools reach
SolidCraft through the shop's own exporter writing this file (`cam-plan/INTERFACES.md`).

The format is open on purpose: anything may read it (a shop's own tool page, a crib or ERP
tool), and this README is its description. A shared library is one file per library in a shared
folder that every seat reads; two people's saves meet in `merge`.

## API

| Item | What it does |
|---|---|
| `read(bytes)` | A file's library, with each tool that didn't read or check left out and listed in `problems`; refuses only a file that isn't a tool library, is too large, or has a damaged tool list |
| `write_keeping(&library, &unknown)` | `write`, putting back the file's top-level fields this build doesn't read (`Imported::unknown`) |
| `write(&library)` | Pretty JSON with the format tag; refuses a library holding a tool with an error, so a saved file always opens |
| `check(&library)`, `check_tool(index, &tool)` | Every problem: errors (the tool can't be used) and warnings (it is kept, but looks wrong) |
| `compare(&old, &new)` | Added, removed and changed tools (with the fields that differ) and how many are unchanged, matched by `id` |
| `replace(&old, &new, keep_removed)` | The library after a re-import, keeping the tools the new one dropped if asked |
| `merge(&base, &mine, &theirs)` | A save merged with what someone else saved since the file was opened, tool by tool by `id`: each side's changes, additions and removals kept; a tool both changed differently is a `Conflict` (the file's version kept until `Merged::resolve` picks a side) |
| `FAMILY` | The file family (`solidcraft-format`): its tag and versions |

## The file, for exporter authors

```json
{
  "format": "solidcraft-tool-library/1",
  "name": "Mill tools",
  "source": "where it came from, free text",
  "tools": [ { ...one Tool... } ],
  "set_by": { "job": "2-10865 OP50.solidcraft", "at": "2026-12-21T19:04:00Z", "changes": ["T5: loaded EM .5"] }
}
```

`set_by` is optional: on a machine's library, the job whose Post last made its tools the
machine's current list, when (RFC 3339 UTC) and one line per pocket it changed. An exporter
leaves it out. One that doesn't read is named and kept as it was. A write from SolidCraft keeps
every top-level field it doesn't know (`write_keeping` with `Imported::unknown`), so an older
build never drops what a newer one stored. Unknown fields inside a *tool* entry are not kept,
so every change to the tool record's fields must bump the library `format` (a newer format is
refused, never rewritten).

A file with no `format` reads as format 1 (a bare `ToolLibrary`); an exporter should still write
the tag.

Units are always SolidCraft's, whatever units the tools were made in: **lengths in millimetres, angles in
radians, feeds in mm/min, speeds in rpm**. An inch tool is converted by the exporter
(0.5 in is `12.7`; 90 in/min is `2286`; 118° is `2.0594885173533086`; a 1/4-20 tap's
`thread_pitch` is `1.27`).

A tool's fields are `solidcraft_cam_model::Tool`'s (`crates/cam-model/src/tool.rs`). Required:
`id`, `number`, `length_offset`, `diameter_offset`, `kind`, `description`, `diameter`,
`corner_radius`, `flute_length`, `shoulder_length`, `body_length`, `overall_length`,
`shaft_diameter`, `flutes` and `coolant`. Optional, left out or
`null` when the tool has none: `vendor`, `product_id`, `tip_angle`, `thread_pitch`, `material`,
`neck_diameter`, `taper_angle`, `thread_teeth`, `profile_angle`, `tip_diameter`, `centre_cutting`,
`manual_tool_change` (false), `shaft` (empty), `holder`, `presets` (empty), `extra`.

- `id` is the exporter's stable id for the tool. A re-import matches tools by it, so it must not
  change when the tool is renumbered or edited, and it must be unique in the library.
- `kind` is one of `flat_end_mill`, `ball_end_mill`, `bull_nose_end_mill`, `chamfer_mill`,
  `face_mill`, `slot_mill`, `lollipop_mill`, `tapered_mill`, `dovetail_mill`, `thread_mill`,
  `drill`, `spot_drill`, `center_drill`, `counter_sink`, `counter_bore`, `reamer`, `boring_bar`,
  `tap`, `probe`, `other`.
- `coolant` (on the tool and on each preset) is one of `off`, `flood`, `mist`, `through_tool`,
  `air`, `air_through_tool` (air blown out through the tool).
- `taper_angle` is the side taper's half angle from the tool's axis; `tip_angle` is the included
  angle of a point. A chamfer mill's, countersink's, spot drill's, centre drill's or drill's
  angle is its `tip_angle` (a 90 degree chamfer mill is `tip_angle` π/2), never `taper_angle`.
- `body_length` is the stick-out from the holder face, the length machining reads.
  `overall_length` is informational (the setup sheet); 0 means not known, and a tool is never
  called different from the library's for its overall length alone.
- `tip_diameter` (mm) is the flat at the point of a chamfer mill, countersink or engraving
  point; 0 or left out is a sharp point on a spot drill or drill, and not known on other kinds.
  It must be less than `diameter`.
- `thread_teeth` (rows of teeth) and `profile_angle` (included angle of the tooth profile,
  radians) are read only on a `thread_mill`.
- `centre_cutting` is `true` when the end cuts to the centre (the tool may plunge or ramp
  straight into solid), `false` when it does not; left out when the library does not say.
- `manual_tool_change` marks a tool the operator loads by hand; the post stops for it.
- `shaft` is the body above the neck where it is not a plain cylinder (a flare up to the
  shank, a step, a second neck): segments from `shoulder_length` up, bottom segment first, each
  `{ "height", "lower_diameter", "upper_diameter" }`. The shank at `shaft_diameter` carries on
  above the last one. Export every section the library has: a collision check draws the tool
  from them.
- `holder.segments` run from the gauge line down, bottom segment first, each
  `{ "height", "lower_diameter", "upper_diameter" }`.
- `extra` is text to text: anything the exporter wants back on a round trip that the model does
  not hold yet.

## What is checked

Errors leave the tool out of a read library and stop a library being written: a number that is
not finite, a negative length or feed, a diameter or thread pitch of 0, a corner radius over half
the diameter, a tip angle outside (0, π], a taper angle outside [0, π/2), a taper angle other than 0 on a pointed tool (chamfer mill, countersink, spot drill, centre drill, drill), a neck diameter of 0, an empty id, an id used twice (the first use is kept),
text over 4096 bytes, more than 1000 presets, 256 holder segments or 256 `extra` fields.

Warnings are shown and the tool is kept: number 0, a number used twice, a ball end mill whose
corner radius isn't half its diameter, a flat end mill with a corner radius, a pointed tool with
no tip angle, a tap or thread mill with no pitch, a tapered mill with no taper angle, a neck wider than the cutting diameter, flutes longer than the body, a body longer than
the tool, no flutes, a preset at 0 rpm.

A file is at most 64 MiB and 20,000 tools.

## Tests

`tests/libraries/inch.json` and `metric.json` are hand-made: an inch shop's tools converted to
millimetres and metric tools, every `ToolKind` between them, holders of three and four segments.
No file, number or name in them comes from another product.
