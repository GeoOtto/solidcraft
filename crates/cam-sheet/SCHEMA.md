# SolidCraft setup sheet file, version 1

`cam.post` writes this file beside the posted program, named like
`OP50 ACME-1234 26-1177.sheet.json`. It is data, not a layout: a shop's own tooling turns it into
the sheet it prints or files. This page is for readers outside Rust; the types in `src/lib.rs`
are the definition.

## Rules for readers

- `format` is always `"solidcraft-setup-sheet"`. Refuse any other.
- `version` is `1`. A reader refuses a higher version. Fields may be added within a version, so
  ignore fields you do not know.
- Every number is in fixed units, whatever the design shows: **millimetres**, **degrees**,
  **seconds**, **mm/min**, **rpm**. `display_units` (`"mm"` or `"in"`) says which units the
  printed sheet should use; converting is the reader's job (25.4 mm to the inch).
- A value that is not known is `null`, never a guess. Z values are the tool tip in that setup's
  work coordinate system.
- Text (names, descriptions, warnings) is typed by people. Escape it before putting it in HTML.

## Top level

| Field | Type | Meaning |
| --- | --- | --- |
| `format` | string | `"solidcraft-setup-sheet"` |
| `version` | integer | `1` |
| `generator` | string | What wrote it, such as `"SolidCraft 0.56.0"` |
| `display_units` | `"mm"` or `"in"` | Units to print in |
| `job` | object | The job the design was opened for (below); fields `null` when opened by hand |
| `design` | string or null | The design file's name, no folder |
| `program` | object or null | `number` (O number), `file` (program file name beside this one), `post` (such as `"haas-ngc"`) |
| `setups` | array | One entry per setup, in order (below) |
| `warnings` | array of strings | Things to show the programmer: an operation with no toolpath, a missing tool, no cycle time |

### `job`

`work_order`, `part_number`, `revision` (strings or null), `op_number` (integer or null),
`sheet_folder` (string or null: where the caller asked for the files).

## `setups[]`

| Field | Type | Meaning |
| --- | --- | --- |
| `id`, `name` | string | The setup's id and name in the design |
| `op_number` | integer or null | The shop's op: the setup's own, else the `OP<n>` in its name (`OP50`, `Op 50`, `op-50`, `OP050`; not `Top 10`) |
| `machine` | string or null | The machine's name |
| `work_offset` | object | The offset register: `{"kind":"standard","number":54}` for G54, `{"kind":"extended","p":1}` for G154 P1 |
| `work_offset_code` | string or null | `"G54"` to `"G59"`, or `"G154 P1"` to `"G154 P99"`; null for a register no control has |
| `stock` | object | `{"kind":"box","min":[x,y,z],"max":[x,y,z]}`, `{"kind":"cylinder","center":[x,y,z],"radius":r,"z_min":a,"z_max":b}`, `{"kind":"body","body":id}` or `{"kind":"from_setup","setup":id}` |
| `stock_size` | `[x, y, z]` or null | Box or cylinder size along the WCS axes |
| `min_z`, `max_z` | number or null | Lowest and highest tool tip over the setup |
| `cutting_distance`, `rapid_distance` | number | mm |
| `feed_time` | number | Seconds at the programmed feeds (dwells included) |
| `rapid_time` | number or null | Seconds at the machine's rapid rate; null when no machine is set |
| `cycle_time` | number or null | `feed_time + rapid_time`; tool changes not counted |
| `tool_changes` | integer | Tool changes inside the setup (the first tool's load not counted) |
| `picture` | string or null | A picture of the setup written beside this file, by name |
| `tools` | array | The tools in order of first use (below) |
| `operations` | array | The operations in machining order, suppressed ones left out (below) |

### `tools[]`

`id`, `number` (T), `length_offset` (H), `diameter_offset` (D), `kind` (`flat_end_mill`,
`ball_end_mill`, `bull_nose_end_mill`, `chamfer_mill`, `face_mill`, `slot_mill`, `lollipop_mill`,
`tapered_mill`, `dovetail_mill`, `thread_mill`, `drill`, `spot_drill`, `center_drill`,
`counter_sink`, `counter_bore`, `reamer`, `boring_bar`, `tap`, `probe`, `other`), `description`,
`vendor`, `product_id`, `diameter`, `corner_radius`, `tip_angle` (degrees), `flutes`,
`flute_length`, `stick_out` (from the holder face), `overall_length`, `holder`,
`holder_product_id`, `min_z` (lowest tip in this setup), `max_spindle_rpm`, `max_feed`,
`cutting_distance`, `rapid_distance`, `operations` (names of the operations that use it).

### `operations[]`

`id`, `name`, `strategy` (plain words: `Face`, `2D contour`, `2D pocket`, `2D adaptive`, `Slot`,
`2D chamfer`, `Drill`, `Drill (peck)`, `Drill (chip break)`, `Tap`, `Bore`, `Thread mill`,
`3D adaptive`, `Parallel`, `Scallop`, `Pencil`, `3D contour`, `Swarf`, `Multi-axis contour`,
`Flow`), `orientation` (`3-axis`, `3+2`, `simultaneous`), `tool_number`, `tool_id`,
`spindle_rpm`, `cutting_feed`, `coolant` (`off`, `flood`, `mist`, `through_tool`, `air`),
`min_z`, `max_z`, `cutting_distance`, `rapid_distance`, `feed_time`, `rapid_time`, `generated`
(false: no toolpath yet, numbers are zero).

## How the numbers are worked out

- Lines by length, arcs and helices by their true length (`hypot(r × sweep, rise)`), never by
  chords. The lowest and highest Z of an arc in any plane are found exactly.
- A toolpath's first move only places the tool and adds no distance; how the tool gets there
  after a tool change is the post's.
- A canned cycle at a hole, the way a Haas control runs it (mill programming manual, canned
  cycles): in at rapid to the R plane, feed from R to the bottom; out to R at rapid for a drill
  (G81/G82) or at feed for a tap (G84) or bore (G85/G89); a peck (G83) also goes out to R and
  back down to the depth reached between pecks. A chip break's small back-offs are not counted.
- Rapid time is rapid distance at the machine's rapid rate along the straight line, which is a
  lower bound when the control moves the axes one after another.

## Opening SolidCraft for a job

Whatever opens SolidCraft for a Work Order passes the job on its command line, and the sheet's
`job` carries it. (The options are parsed by `take_job_args` in this crate; wiring them into the
app's start and into `cam.post` comes with the Manufacture workspace's commands.)

```text
solidcraft --work-order 26-1177 --part ACME-1234 --rev B --op 50 --sheet-folder "<folder>" "<part.step or design.sc>"
```

Each option is optional and also accepted as `--name=value`. Values are checked: no control
characters, at most 64 characters in a Work Order, part number or revision (1024 for
the folder). A bad value stops the start with a message naming the option.
