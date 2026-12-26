# Feature list file: `solidcraft-feature-list`, version 1

One file per part and print. It lists every balloon on the customer's print (a dimension, a GD&T
frame, a thread, a surface finish, a note), so the ProShop side can turn it into inspection rows.
It is our own neutral format: nothing in it is ProShop's. Written by `crates/cam-sheet/src/features.rs`.

## Where it is and what it is called

- It goes at the root of the sheet folder (the `--sheet-folder` SolidCraft was opened with,
  `<part>\G-Code`), not inside `OP<n>`: one list covers every op.
- Name: `<part #>_REV<rev>.features.json` (`<part #>.features.json` with no revision). Characters
  Windows refuses become `-`.
- Callout pictures sit beside it: `<stem> F<number>.png`, PNG. A picture field is a plain file name
  (no folder, drive, `..`, `:` or control characters, at most 128 characters).

## Rules for readers

- Refuse a `format` other than `solidcraft-feature-list` and a `version` above 1. Within version 1,
  fields are only ever added: ignore a field you don't know.
- **Numbers are in the print's own units** (`units`: `in` or `mm`), as printed. `nominal_text`,
  `tolerance_text` and `drawing_spec` are verbatim; `places` is the decimal places as printed (.500 is 3),
  so write the number back as the print does.
- An unknown `kind`, `status` or `source` is read as "other". Never drop a row.
- A number that is not known is `null`. The writer leaves out anything that is not a finite number,
  with a line in `warnings`.
- **A row whose `source` is `scan` and whose `accepted_by_person` is false is not used as a
  dimension** (skip it). The writer never marks such a row `confirmed` and leaves its
  `in_tolerance` null; SolidCraft's own reader applies the same checks to any file it reads.
- Text is typed or read from a print. Escape it before putting it in HTML.

## Top level

| Field | Type | Meaning |
|---|---|---|
| `format` | string | `solidcraft-feature-list` |
| `version` | number | 1 |
| `generator` | string | The program that wrote it |
| `created` | string or null | When, UTC (RFC 3339) |
| `job` | object or null | The Work Order and part SolidCraft was opened for (as the setup sheet's `job`) |
| `units` | `in` or `mm` | The print's units: every number below is in them |
| `part` | object | `number`, `revision` (or null), `name` (or null) |
| `print` | object | `file` (the print's file name), `sha256` (or null), `pages` (or null) |
| `features` | array | One per balloon, below |
| `warnings` | array of strings | What the writer left out or changed, in plain words |

## A feature

| Field | Type | Meaning |
|---|---|---|
| `number` | number | The balloon number |
| `kind` | string | `diameter`, `linear`, `radius`, `angle`, `thread`, `gdt`, `finish`, `note` |
| `count` | number, optional | How many places it applies to (4 for "4X"). Left out when the print says TYP with no number and nobody has said how many: a reader never takes that as 1 (changed 2026-12-24) |
| `places_list` | list, optional | Each place of a callout with a `count` of 2 or more: `{sub, label, at, model_value}`. `label` is the balloon and sub-number (`24.1`, or in two digits from ten places on: `24.01`), `at` a point on it in the model's coordinates and `model_value` that place's own measured size (left out where it isn't measured), both in the print's units. ProShop keeps one reading a dim, so a reader writes one row a place, tagged with its `label`. When the model does not have exactly `count` of them the list is left out, a warning says so and the row is not `accepted_by_person`: a row with a `count` of 2 or more and no full `places_list` is never accepted, a distance printed `2X` included (added 2026-12-24 within version 1; proshop-project #50) |
| `nominal_text` | string | The callout as printed |
| `tolerance_text` | string or null | Its tolerance as printed, when it has its own |
| `tolerance_left` | string, optional | Another tolerance the print gives it that `upper`/`lower` don't hold (a frame, a second ±), as printed: for a person to check beside the limits, never in place of them (added 2026-12-25 within version 1) |
| `nominal` | number or null | The nominal value |
| `places` | number or null | Decimal places as printed |
| `upper`, `lower` | number or null | Signed deviations from the nominal (`lower` is usually negative or 0) |
| `default_applied` | bool | The title block's default tolerance applies (then `upper`/`lower` are null) |
| `angle`, `angle_upper`, `angle_lower` | number, optional | A `chamfer` row's angle in degrees as printed and its own signed tolerance when printed; never guessed (added 2026-12-10 within version 1) |
| `default_upper`, `default_lower` | number, optional | The title block's default limits that apply, signed deviations in the print's units; only when `default_applied` (added 2026-12-10 within version 1) |
| `gdt` | object or null | `characteristic` (words, e.g. `position`), `tolerance`, `modifier` (`MMC`, `LMC` or null), `datums` |
| `thread` | string or null | The thread's designation, e.g. `1/4-20 UNC-2B` |
| `drawing_spec` | string | The whole callout text |
| `print` | object or null | `page` (1 = first), `zone` (e.g. `C4`) or null, `box` [left, top, right, bottom] as parts of the page (0 to 1) or null |
| `model_value` | number or null | The model's measured value, in the print's units |
| `in_tolerance` | bool or null | Whether the model's value is inside the limits |
| `status` | string | `confirmed`, `needs_review`, `unmatched` (not matched to the model; still listed) |
| `source` | string | `text` (the print's text), `scan` (read from a picture), `step_pmi`, `typed` |
| `accepted_by_person` | bool | A person has seen and accepted it |
| `operation` | object or null | `setup_id`, `op_number` (the ProShop op: the setup's op number, as on the setup sheet) |
| `final_inspection` | bool, optional | Checked at final inspection, not on a machining op; `operation` is null then. Left out when false (added 2026-12-21 within version 1) |
| `picture` | string or null | The callout cropped from the print, beside this file |

**The tolerance a reader writes:** `upper`/`lower` when they are set; else `default_upper`/`default_lower` when `default_applied`; else none (never zero). Default limits on a row the default does not apply to, only one of the two, or with the lower above the upper, are left out with a warning; a missing side is never read as 0.

**Which op checks a row (added 2026-12-21 within version 1):** `operation` names the setup (the ProShop op) when a person picked one or SolidCraft suggested one; `final_inspection: true` with `operation` null means a person put it on final inspection; neither means no op is known, and the reader picks by its own rule (the ProShop side uses op 2000). A row with both keeps `operation` and drops `final_inspection` with a warning. A reader that does not know `final_inspection` sees a row with no op.

**Chamfers (added 2026-12-10 within version 1):** kind `chamfer` has its leg in `nominal` (with `upper`/`lower` or `default_*` as any row), its angle in `angle`, and the count in `count`. A reader that does not know `chamfer` reads it as `other` and keeps the row. An angle that is not a number or not above 0 and at most 90 degrees is left out with a warning, and so is any angle on a row that is not a chamfer; the angle's tolerance is kept only with an angle, with both sides and the lower not above the upper (a missing side is never read as 0).
