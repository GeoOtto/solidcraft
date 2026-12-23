# Fixture saved to the library: the record for the ProShop side

When a fixture modelled or changed in a design is saved back to the fixture library
(`cam.fixtures.save_from_design`), Millmold leaves one small JSON file per save in the library
folder's `proshop-pending/` folder. Millmold never writes to ProShop: the ProShop project's own
tools read these files and attach the new model to the fixture's ProShop record (George's rule,
proshop-project issue #26: every fixture links to its ProShop record page). The types in
`src/saved.rs` are the definition; this page is for readers outside Rust.

## Name

`proshop-pending/<UTC time without colons> <fixture id>.json`, for example
`proshop-pending/2026-12-21T140509Z kurt-dx6.json`. In the id, anything but letters, digits, `-`
and `_` is written `_`. Two saves of one fixture in the same second (or from two PCs) are written
`<name> 2.json`, `<name> 3.json` and so on, so no save is lost. A file is written whole (a
temporary file whose name starts with `.` and ends `.tmp` is put into place), and never over
another one: skip files whose name starts with `.`.

## Fields

| Field | Type | Meaning |
|---|---|---|
| `format` | string | Always `"millmold-fixture-saved"`. Refuse any other. |
| `version` | number | `1`. Refuse a higher one; ignore fields you don't know. |
| `fixture` | string | The library entry's id. |
| `name` | string | The library entry's name, typed by people: escape it before showing it in HTML. |
| `proshop` | string or null | The fixture's ProShop record page, `https://` only, as typed in the fixture library (ProShop's `proshopUrl`). `null` when the entry has none: there is no record to attach the model to, so show it as "not linked" and attach nothing. |
| `model` | string | The model file written, relative to the library folder, `/` between folders, never `..` or a drive. |
| `sha256` | string | SHA-256 of the model file's bytes, 64 lower-case hex digits, so it compares as text. Check it before attaching; a file that differs was changed or replaced since. |
| `replaced` | boolean | True when the save replaced the entry's model (a new version of the same fixture), false for a new entry. |
| `saved` | string | When it was saved, UTC, ISO 8601 (`2026-12-21T14:05:09Z`). |
| `built` | boolean, left out when false | The fixture is built from other fixtures. `model` is then its recipe, `built/<id>.json`: nothing to attach. Millmold writes no such record until the ProShop side says its reader knows this field (proshop-project issue #45): an older reader would attach the recipe. |
| `number` | object, left out when nothing is asked | The ProShop fixture number this save asks for, see below. |
| `pieces` | list, left out when empty | The fixtures it is made of, one level down: `fixture` (library id), `name`, `count` (1 or more) and `proshop` (the piece's own record page, left out when it has none). Written one per line in the record's Notes. |

`number` is one of:

- `{"ask": "new_record", "description": "Two vises on a riser [millmold plate-7 2026-12-22T14:05:09Z]"}`: make a new Fixture
  record with that description. ProShop gives the number. The description ends with a mark
  in brackets, the library id and the time of the save that first asked: look for a record holding
  that whole mark first, so a run stopped halfway never makes two. Match the whole mark, never the
  id alone: an id is used again when a fixture is deleted and another saved under its name.
- `{"ask": "existing", "fixture_number": "48"}`: use the record that has this number, as the person
  typed it. Nothing new is made; a number ProShop doesn't have is answered with a `problem`.

Millmold asks only when the person ticked it on that save.

## The answer (ProShop side writes, Millmold reads)

`proshop-answers/<the record's own file name>` in the library folder, written whole (a temporary name
starting with `.`, then renamed):

| Field | Type | Meaning |
|---|---|---|
| `format`, `version` | string, number | `"millmold-fixture-answer"`, `1`. |
| `fixture` | string | The library id, as the record had it. |
| `record` | string | The file name of the record it answers, the same as this file's own. Millmold takes an answer only for a save the fixture itself made. |
| `fixture_number`, `proshop` | strings | The number and its `https://` record page. Both, or neither with a `problem`. |
| `problem` | string | Why there is no number, in plain words for the person. |
| `answered` | string | UTC to the second, exactly like `2026-12-22T14:05:09Z`; any other form is reported and not used. The later answer to a fixture's saves wins. |

Millmold links the library fixture to that page. A later `problem` never takes away a link the
fixture already has. Millmold never removes an answer; the ProShop side may
clear old ones away.

## What the reader does with it (ProShop side)

Its own rules apply: lock sweep before the write, the shop's OK, nothing done by itself on page
load. A file stays in `proshop-pending/` until the ProShop side moves it (for example into
`proshop-done/`); Millmold only ever adds files there.
