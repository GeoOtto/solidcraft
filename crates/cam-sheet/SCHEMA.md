# SolidCraft setup sheet file, version 1

`cam.post` writes this file into a `Setup sheet` folder beside the posted program, named like the
program: `123456-5007-0010_OP50.sheet.json` (the shop's program name, proshop-project #14),
or `OP50 26-1177.sheet.json` when the part is not known. It is data, not a layout: a shop's own
tooling turns it into the sheet it prints or files. This page is for readers outside Rust; the types in `src/lib.rs`
are the definition.

## Rules for readers

- `format` is always `"solidcraft-setup-sheet"`. Refuse any other.
- `version` is `1`. A reader refuses a higher version. Fields may be added within a version, so
  ignore fields you do not know.
- Every number is in fixed units, whatever the design shows: **millimetres**, **degrees**,
  **seconds**, **mm/min**, **rpm**. `display_units` (`"mm"` or `"in"`) says which units the
  printed sheet should use; converting is the reader's job (25.4 mm to the inch).
- `dual_units` true (or missing) means the printed sheet says every dimension in both units,
  `display_units` first and the other in brackets: `0.4724" [12.000 mm]`, 4 places in inches and
  3 in millimetres. That is lengths, diameters, stock and part sizes, depths and stick-outs.
  Positions in a finding's text (`X0.5000`), feeds and speeds stay in `display_units` alone, as
  the control shows them. The text in `findings`, `warnings` and `before_loading` is already
  written that way: print it as it is.
- A value that is not known is `null`, never a guess. Every coordinate (stock, part, fixtures,
  Z values) is in that setup's work coordinate system; Z values of tools are the tool tip.
- Text (names, descriptions, warnings) is typed by people. Escape it before putting it in HTML.
- A picture field is a plain file name in the sheet's folder (no folder, drive, `..` or control
  characters, at most 128 characters); the writer leaves out any other name, and any measured
  box, face, round or fixture with a non-finite number, with a warning.
- Pictures are PNG with a transparent background; the stock in a setup picture is drawn
  see-through (partly transparent pixels). Keep them as PNG: a JPEG has no transparency. The
  names SolidCraft writes are `<stem> setup.png` (3D view, the work offset zero marked by X/Y/Z
  arrows), `<stem> top.png` (straight down the WCS Z) and `<stem> T<n>.png` (a tool from the
  side, with its holder), where `<stem>` is this file's name without `.sheet.json`. A picture
  that could not be drawn is `null`, with a line in `warnings`.

## Top level

| Field | Type | Meaning |
| --- | --- | --- |
| `format` | string | `"solidcraft-setup-sheet"` |
| `version` | integer | `1` |
| `generator` | string | What wrote it, such as `"SolidCraft 0.56.0"` |
| `display_units` | `"mm"` or `"in"` | Units to print in |
| `dual_units` | boolean | Print each dimension in both units (rule above); missing in an older file: true |
| `job` | object | The job the design was opened for (below); fields `null` when opened by hand |
| `created` | string or null | When it was written, ISO 8601 UTC (`2026-12-05T16:00:00Z`) |
| `design` | string or null | The design file's name, no folder |
| `program` | object or null | `number` (O number), `file` (the program file's name; it is in the folder above this one, the `OP<n>` folder), `post` (such as `"haas-ngc"`), `comment` (the program's comment: its whole name), `try_mark` (such as `"R2"`, only while the program is being proven: a sheet that has it is a try's, and must not be used for production) |
| `setups` | array | One entry per setup, in order (below) |
| `warnings` | array of strings | Things to show the programmer: an operation with no toolpath, a missing tool, no cycle time |

### `job`

`work_order`, `part_number`, `revision` (strings or null), `op_number` (integer or null),
`sheet_folder` (string or null: where the caller asked for the files).
`machines` (array, may be empty): the machine the Work Order plans, each `{"op": 50, "resource":
"VF-2SS"}` for one op or `{"op": null, "resource": "VF-2SS"}` for every op. `cam.post` warns when
a setup's machine is not the planned one.

## `setups[]`

| Field | Type | Meaning |
| --- | --- | --- |
| `id`, `name` | string | The setup's id and name in the design |
| `index` | integer | Its place among all the design's setups, from 0 |
| `first` | boolean | True for the design's first setup (its zero is described against the stock; later setups' against the part) |
| `op_number` | integer or null | The shop's op: the setup's own, else the `OP<n>` in its name (`OP50`, `Op 50`, `op-50`, `OP050`; not `Top 10`) |
| `machine` | string or null | The machine's name |
| `work_offset` | object | The offset register: `{"kind":"standard","number":54}` for G54, `{"kind":"extended","p":1}` for G154 P1 |
| `work_offset_code` | string or null | `"G54"` to `"G59"`, or `"G154 P1"` to `"G154 P99"`; null for a register no control has |
| `stock` | object | `{"kind":"box","min":[x,y,z],"max":[x,y,z]}`, `{"kind":"cylinder","center":[x,y,z],"radius":r,"z_min":a,"z_max":b}`, `{"kind":"body","body":id}` or `{"kind":"from_setup","setup":id}` |
| `stock_size` | `[x, y, z]` or null | The stock's size along the WCS axes |
| `stock_box` | `{"min":[x,y,z],"max":[x,y,z]}` or null | The stock's bounding box in the WCS, for every stock kind (a `body` or `from_setup` stock's comes from the model) |
| `part` | object or null | The part in the WCS: `bounds` (a box), `flats` (`point`, unit outward `normal`), `rounds` (`center`, unit `axis`, `diameter`, `internal`: hole or boss) |
| `fixtures` | array | Fixture bodies in the WCS: `name`, `bounds` (a box), `top_faces` (Z of each face pointing up the WCS Z) |
| `workholding` | array, left out when empty | The fixtures in the setup's order, as fitted: `id` (in the setup), `name` (the library's), `jaws` (the jaw set fitted, e.g. `"gripper"` or `"dovetail"`; left out for the plain jaws), `offset` (its work offset, e.g. `"G55"`, when it has one), `proshop` (its ProShop fixture record page, `https://` only, left out when the library entry has none: open it as a link, never fetch it). A set picked for the stock also has a `jaw_set_picked` finding |
| `min_z`, `max_z` | number or null | Lowest and highest tool tip over the setup |
| `cutting_distance`, `rapid_distance` | number | mm |
| `feed_time` | number | Seconds at the programmed feeds (dwells included) |
| `rapid_time` | number or null | Seconds at the machine's rapid rate; null when no machine is set |
| `cycle_time` | number or null | Seconds. The posted program's time on the machine (`program_time`'s total: tool changes, dwells and moves between operations included), else `feed_time + rapid_time`. Never the whole time: show `cycle_time_leaves_out` with it |
| `cycle_time_leaves_out` | array of strings | What `cycle_time` does not count, in plain words to follow "Does not count": `"speeding up and slowing down"`, `"3 spindle starts"`. Never empty |
| `program_time` | object, left out when there is none | The posted program's time: `total` and, per operation in program order, `sections[]` (`name`: the comment in the program, or null before the first; `operation`: its id in `operations[]`; `parts`), each with `feed_s`, `rapid_s`, `rotary_s`, `tool_change_s`, `dwell_s`; `tool_changes` (the first tool's load counted); `not_timed[]` (`kind`, `count`) |
| `tool_changes` | integer | Tool changes inside the setup (the first tool's load not counted) |
| `picture` | string or null | A picture of the setup written beside this file, by name |
| `plan_picture` | string or null | A second picture straight down the WCS Z |
| `tools` | array | The tools in order of first use (below) |
| `operations` | array | The operations in machining order, suppressed ones left out (below) |

### `tools[]`

`id`, `number` (T), `length_offset` (H), `diameter_offset` (D), `kind` (`flat_end_mill`,
`ball_end_mill`, `bull_nose_end_mill`, `chamfer_mill`, `face_mill`, `slot_mill`, `lollipop_mill`,
`tapered_mill`, `dovetail_mill`, `thread_mill`, `drill`, `spot_drill`, `center_drill`,
`counter_sink`, `counter_bore`, `reamer`, `boring_bar`, `tap`, `probe`, `other`), `description`,
`vendor`, `product_id`, `diameter`, `corner_radius`, `tip_angle` (degrees), `flutes`,
`flute_length`, `stick_out` (the length from the holder face to the tip: the "body length" a
setup sheet shows), `overall_length`, `holder`,
`holder_product_id`, `manual_tool_change` (true: loaded by hand), `picture` (a file beside this one), `min_z` (lowest tip in this setup), `max_spindle_rpm`, `max_feed`,
`cutting_distance`, `rapid_distance`, `operations` (names of the operations that use it).

### `operations[]`

`id`, `name`, `strategy` (plain words: `Face`, `2D contour`, `2D pocket`, `2D adaptive`, `Slot`,
`2D chamfer`, `Drill`, `Drill (peck)`, `Drill (chip break)`, `Tap`, `Bore`, `Thread mill`,
`3D adaptive`, `Parallel`, `Scallop`, `Pencil`, `3D contour`, `Swarf`, `Multi-axis contour`,
`Flow`), `orientation` (`3-axis`, `3+2`, `simultaneous`), `tool_number`, `tool_id`,
`compensation` (`computer`, `control`, `wear`, `inverse_wear`), `spindle_rpm`, `cutting_feed`, `coolant` (`off`, `flood`, `mist`, `through_tool`, `air`, `air_through_tool`; shown as "Air through tool"),
`min_z`, `max_z`, `cutting_distance`, `rapid_distance`, `feed_time`, `rapid_time`, `generated`
(false: no toolpath yet, numbers are zero).

`note`: what the programmer typed for the person at the machine, such as `Check the bore here`; it
may hold several lines. Left out when there is none. Print it whole, under its operation.

`finding_count` and `findings`: every problem spot the strategy reported about its toolpath (a
toolpath is always made, and its problem spots must reach the person). Each finding is `kind`
(`corner_engagement`, `engagement_over_limit`, `no_entry`, `unreached`, `too_narrow`, or `other`
for a kind this build does not know), `at` (`[x, y, z]` in the setup's WCS, mm, or null when not
known) and `text`, ready to print in the display units, such as
`Heavier bite in corner at X12.700 Y3.175 Z-6.350 (94°)`,
`Not cut: no room to helix in at X5.000 Y6.000 Z-3.000 (needs a 12.000 mm hole)` or
`Warning at X0.000 Y4.000 Z13.000`. Print every one under its operation; never drop one.

`tabs` (left out when there are none): a 2D contour's holding tabs, ready to print in the display
units, such as `4 tabs on each loop, 0.2500" wide, 0.0400" tall, ramped over at 45°` or
`2 tabs at picked spots, 6.350 mm wide, 1.016 mm tall, square (straight up and down)`. Print it
under the operation: the operator needs to know the part is still held after the cut.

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
solidcraft --work-order 26-1177 --part ACME-1234 --rev B --op 50 --machine OP50=VF-2SS --machine OP60=UMC-750 --sheet-folder "<folder>" "<part.step or design.sc>"
```

`cam.post` writes each op's program into `OP<n>` inside `--sheet-folder` (the part's G-Code
folder), on its own, and this file and its pictures into `OP<n>\Setup sheet\` (George,
2026-12-22).

Names (shop standard, CNC program names rev F): the program is `<name>.nc` (`.eia` for the
Mazak), where `<name>` is `<part>_OP<op><stage><rev>`, for example `1234-501.a_OP50-2B`: the part
is the name of the folder above G-Code, and the stage and revision are the setup name's own, else
`-1A` (`-0A` for a setup that only probes); this
file is `<name>.sheet.json`, and its pictures `<name> setup.png`, `<name> top.png`,
`<name> T5.png`. The program number is O + op x 100 + stage (`O05002`), and for ops 90 to 99,
which would land among the control's macros, 8000 + op x 10 + stage (`OP98-1` is `O08981`). No two
programs of a job share a number: a later one takes the next free number and the post says so. Posting over a file of the
same name moves the old one into the G-Code folder's `Archive G-code` as
`OP<n> <old name> (replaced YYYY-MM-DD HHMM).<ext>` first, as ProShop's own G-code filer does.
The replaced program's sheet and pictures go into a folder beside it there, `<archived name> setup sheet`,
under their own names.

Tries (`cam.post`'s `post_as`; George, 2026-12-23): while a program is being proven it is posted as
`<part>_OP50R1`, then `R2` (R rough, S semi-finish, F finish, D drill, T anything else), each with
its own sheet, whose first warning starts with `TRY R2`. The try of the same kind and the
same toolpaths before it goes to the archive; one of other toolpaths stays, since it may be running.
Posted as proven it is `<part>_OP50` and its tries go to the archive; once A is there, a try is for B.

The Mazak takes 16 characters in a program's name, so its files are `<short part>_OP50.eia`: the
short part name typed for the design (`11D6`), else the end of the part number (`7-0010_OP50R1`).
The whole name is in the program's first comment line and in `program.comment`.

Stage 1 and revision A are left off a name and implied (George, 2026-12-27): `OP50` and `OP50-1A` are the
same program, and one that is filed already keeps the name its file has.

Only when there is no program name does the sheet fall back to `<OPn> <part> <WO>.sheet.json`.

`--machine` may be given once per op (`OP50=VF-2SS` or `50=VF-2SS`) and once for every op (a
plain name, used for any op with no entry of its own); the name is ProShop's resource or work
center as the Work Order shows it.

`--op-name OP40=DT Dovetail` gives an op's description from the Work Order (once per op, at most
128 characters); Name Setups gives a dovetail op its setup. `--job-link https://...` is the Work
Order's own page for the Open Work Order command: only `http`/`https`, no spaces or user name before the host, at most 2048
characters, opened only when the person presses the command, and never written into the sheet
or the design.

Each option is optional and also accepted as `--name=value`. Values are checked: no control
characters, at most 64 characters in a Work Order, part number or revision (1024 for
the folder). A bad value stops the start with a message naming the option.
