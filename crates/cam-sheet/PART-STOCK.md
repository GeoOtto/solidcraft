# The part stock file

A small JSON file the shop's ProShop tools leave on the shop's drive, so that a new setup's fixed size stock fills in with the size ProShop has. SolidCraft only reads it. With no file, or one it can't use, a setup works as it does without (`src/part_stock.rs`).

**Where.** In the part's own folder, always by the same name: with the customers folder `K:\Jobs` (Preferences > Manufacture > Customers folder), the part at `K:\Jobs\<customer folder>\<part folder>` has `K:\Jobs\<customer folder>\<part folder>\Part Information\Part Stock.json`. The part's folder comes from the job's sheet folder, or from where the open design or model is. With no customers folder set nothing is looked for. Write the file whole: a temporary file, then a rename.

```json
{
  "format": "millmold-part-stock",
  "version": 1,
  "read_at": "2026-12-23T09:40:00-05:00",
  "part": "TEST-1",
  "part_stock": [
    { "shape": "box", "unit": "in", "height": 0.75, "width": 5.625, "length": 8.0, "sure": true, "notes": [],
      "typed": "0.75 x 5.625 x 8.0", "stock_type": "Rectangular Bar", "material": "Steel", "grade": "1018", "spec": "",
      "parts_per_length": "", "row_note": "Item A" }
  ],
  "work_order": { "number": "99-0001", "stock": [] }
}
```

| Field | Meaning |
|---|---|
| `part` | ProShop's part number, as given in `--part`. A design opened for another part gets nothing from the file, and a file without it is not used |
| `format`, `version` | As above. A newer version is refused |
| `read_at` | When it was read from ProShop, ISO 8601 with its offset |
| `part_stock` | The Part's rows, in ProShop's order, at most 64 |
| `work_order` | The Work Order it was written for, and its own rows. These count for a design opened for that Work Order, else the Part's do. One file serves every Work Order of the part, so the last one opened is the one in it. Left out when there is none |

A row:

| Field | Meaning |
|---|---|
| `shape` | `box` (`height`, `width`, `length`), `round` (`diameter`, `length`), `tube` (`diameter`, `wall`, `length`), or anything else, read as `other` with no sizes |
| `unit` | `in` or `mm`, for every size in the row. Without it the sizes are left out: they are never taken as inches |
| sizes | Numbers above 0, as planned, bought or sawn, normally for one part. Leave out what isn't known: never 0, never a guess |
| `sure`, `notes` | False when the row could not be read for certain, and why |
| `typed` | The sizes as the planner typed them |
| `parts_per_length` | Text: how many parts one length makes, when the planner said |
| `kind` | With shape `other`: what it is (hex, angle, rectangular tube). Not read yet |
| `stock_type`, `material`, `grade`, `spec`, `row_note` | ProShop's own words, shown as written |

A field of the wrong kind, or one not listed here, is left out and never refuses the file.
