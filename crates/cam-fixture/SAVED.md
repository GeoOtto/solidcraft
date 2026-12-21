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

## What the reader does with it (ProShop side)

Its own rules apply: lock sweep before the write, the shop's OK, nothing done by itself on page
load. A file stays in `proshop-pending/` until the ProShop side moves it (for example into
`proshop-done/`); Millmold only ever adds files there.
