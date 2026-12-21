# Plan: the numbered feature list from the model, for ProShop's inspection dims (2026-12-21)

Owner: Priya (print reading). Asked by Iggy, from George's print-reading ask (proshop-project issue #20: "That could also tie in with proshop for the inspection dim tagging").

## What it is for

The customer's print is read in the app: Read print, then the print card, then Accept. The person who checked it has also decided, row by row, what the part must meet. Today that decision stays in the design. `print.features` and the CLI's `--features-out` write a feature list straight from a PDF reading, and that list has `accepted_by_person: false` and `operation: null` on every row.

This piece writes the same `solidcraft-feature-list` v1 file (INTERFACES 2026-12-06, `cam-sheet::features`) from the model's print record. The file carries:
- what the person accepted,
- the model's measured value,
- and **which op checks each feature** (George, #20: the shop does not tag dims yet, so the list needs an Op column; suggest the op whose toolpaths cut the face).

The ProShop side reads the file and makes one In Process Check row per feature on that op of the Part. That write is the ProShop project's, behind George's go, and is filed there as its own issue.

Nothing here writes to ProShop, and nothing reads a customer print in the repo or its tests.

## The file (no new version)

`<part #>_REV<rev>.features.json` at the root of the job's sheet folder, by `cam_sheet::features::file_name`. Callout pictures for scan rows go beside it as `picture_name`. Everything is version 1 as written today. The only new things are values in fields that already exist:

- `accepted_by_person`: true for a row accepted on the print card (`PrintRow.accepted`), false otherwise. A scan row stays false until a person accepts it. The ProShop side skips scan rows that are not accepted (Vera's rule, unchanged).
- `status`:
  - `confirmed` when accepted, or matched inside its limits.
  - `needs_review` when outside, several, typed, or left waiting.
  - `unmatched` when nothing fits.
  - A row the person left off is **not written**, and a warning names its balloon: "F7 left off on the print card".
- `model_value` / `in_tolerance`: from the row's picked candidate (`pick`), else its first candidate. Given in the print's units.
- `operation {setup_id, op_number}`: see below. Null when no op is found, with a warning per row: "F4: no operation cuts it: pick one on the print card".
- `nominal`, `upper`, `lower`, `default_*`, `places`, `kind`, `count`, `thread`, `gdt`, `drawing_spec`, `print.box`: as `print.features` already writes them, taken from the row's stored callout.

**Read at save time.** `model_value` and the op are read when the file is saved. The file's existing `created` (UTC) is that time. The design's file name and modified time go into the save's status line, and the card's replace question gives both ("Replace the feature list saved at 3:40 PM from design X, changed since?"). A ProShop reviewer can then tell a stale list. No new field is needed.

Numbering is the card's balloon numbers (F1..Fn). They are the same numbers on the model's notes and dimensions, so the ballooned print, the model and ProShop's `dimTagNumber` all agree.

## Which op checks a feature

The op is a ProShop op, so it is a **setup** (`FeatureOp::of(setup)`, the setup sheet's own op number rule). It is chosen in this order:

1. **Picked on the card.** Each row on the print card gets a small op box (the setups' `OP<n>` names, plus "Final inspection (2000)" and "none"). A pick is stored on the row as `PrintRow.check_op: Option<CheckOp>`, a serde-default field with a format-pending file. `CheckOp` is `Setup { id }` or `FinalInspection`. A pick always wins.
   - A pick that no longer points anywhere (its setup was deleted) reads as no pick. The rule's suggestion is shown, and the row and the save's warnings say so: "F4: its op OP60 is gone; suggested OP50". It never vanishes silently and never errors. `print.check_op` refuses an unknown setup id plainly.
2. **The op whose toolpaths cut it, the last one to cut any of its faces** (Vera on #600). The rule looks at every face of the row's picked candidate (else its first one): both ends of a hole-to-face or face-to-face dimension, and every hole of a pattern or bolt circle. Those faces are turned into persistent face names (`PrintFace {body, index}` to the same `body::name` that op geometry refs use). The **latest** setup in order whose operations name any of them is taken, because a hole drilled in OP50 and measured from a face finished in OP60 can only be checked in OP60.
   - Faces, holes and floors count for every row.
   - **Edge refs count only for edge rows** (chamfer, edge break, radius). An edge belongs to two faces, so a chamfer or deburr op on a hole's top edge must not take the hole's diameter or position away from the drill's setup.
   - A drill cycle on a hole counts for that hole.
3. **The setup that holds the part, when only one does.** If no op names the faces, but exactly one setup's `part_bodies` holds the body, that setup is suggested, and the row's status line says "suggested: OP50 holds the part".
4. **Otherwise none.** A thread, finish or note row with no face, or a part with several setups and no op naming the face, gets `operation: null`. The ProShop side then puts it on final inspection (op 2000) by its own rule.

"Final inspection" is written as `operation: null` plus a new feature field `final_inspection: true` (serde default false, left out when false). This is a pure addition within v1. `FeatureOp.setup_id` stays a required string: making it optional would make an existing reader refuse the whole file on a null. A reader that doesn't know the field sees a row with no op, which is what it would have put on op 2000 anyway. It needs an INTERFACES line and a SCHEMA note. Op 30 (raw stock prep) is never suggested. Its existing W/H/L rows in ProShop are left alone (proshop #20 answers).

## Commands and screen

- `print.features.save {plane, folder?, overwrite?}` writes the file for one print and returns `{path, rows, written, left_off, without_op, warnings}`.
  - The folder defaults to the job's sheet folder (`JobContext`, the same rule `cam.post` uses), else the design's folder.
  - It never overwrites unless `overwrite`. The card asks first: "Replace the feature list saved at 3:40 PM?".
  - It is not an edit, so it takes no undo step.
- `print.rows` gains `check_op` and `suggested_op` per row.
- `print.check_op {plane, row, op}` stores a pick (`op` is a setup id, `"final"` or null). One undo step.
- On the print card:
  - The op box shows on each row, prefilled with the suggestion in grey.
  - A **Save feature list** button sits beside Accept all, with a tip saying what ProShop does with the file.
  - After saving, a status line gives the path and "n rows, m without an op". All text is in US spelling and the design's units.

## Tests (synthetic prints only, never a customer print)

- Engine, on `drilled_block` with one setup and a contour, a drill and a face op:
  - Accept two rows. Save, read the file back with `cam_sheet::features::from_json`.
  - Accepted rows are `accepted_by_person` true. The drilled hole's op is the drill's setup. A left-off row is absent and warned about.
  - A second save refuses unless `overwrite`. A card pick wins over the cut rule.
  - `FinalInspection` writes no op with `final_inspection` true.
- Two setups cutting the same face: the later one is taken.
- A hole drilled in OP50 and measured from a face finished in OP60 goes to OP60.
- A chamfer op in a later setup on the hole's edge leaves the hole's diameter on the drill's setup.
- A pick whose setup was deleted reads as no pick, with the "gone; suggested" warning.
- A scan row (spans file, as the scan test) stays `accepted_by_person` false until accepted.
- Hostile params: an unknown plane, row or setup, and a folder that is a file. All are refused plainly.
- UI: the save button writes through the command, and the op box stores a pick (`manufacture_print_rows`).
- A screenshot from the real app, on the synthetic TEST-PRINT-01 only.

## The ProShop half (proshop-project issue #43, not built here)

The reader in George's ProShop project:
- Reads the file from the job's sheet folder.
- Refuses a higher version.
- Skips unaccepted scan rows.
- Shows a review table before any write.
- Writes `updatePart` `operations[opNumber].inProcessCheck[dimTagNumber]` rows, with a lock sweep and display-text words (their measured answers on #20: tolerance text like `+.002-.003`, specUnit words, unique tags per op, delete by `delete: true`).
- Puts an op-less row on op 2000.
- Never touches op 30's raw stock rows.

George's go comes before the first real write. Field mapping, tolerance text and pick-list words live there only.

## Order

1. This plan to Vera.
2. The contract PR: `PrintRow.check_op` (doc + format pending), `Feature.final_inspection`, and the INTERFACES line.
3. The engine save and op rule, with tests.
4. The card's op box and Save button.
5. The proshop-project issue (#43), filed 2026-12-21 so their side can plan in parallel.

All of this builds off `cam` after the print stack (#572..#593) and `cam-upstream-0.67` land there. Until then it stacks on #593.
