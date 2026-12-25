# SolidCraft job file, version 1

A shop's own system (its "Open in SolidCraft" button on a Work Order) writes this file and starts
SolidCraft with `--job <path>`. It tells SolidCraft what the Work Order knows: quantity, dates,
part, rough stock, the ops as planned, fixtures and folders. SolidCraft only reads it: it never
writes it, never keeps it, and never reaches the shop's system itself. This page is for whoever
writes the file; the types in `src/job_file.rs` are the definition.

## Where and when to write it

- Write it **fresh at every press**, then start SolidCraft. The values (dates, quantity, status)
  change, so an old file must never be read as current.
- Write it to a **per-computer folder**, such as `%LOCALAPPDATA%\<your tools>\solidcraft-jobs\`,
  never into the part's design folder, where it would be found later and look current.
- Write `written` (below). A file written more than **10 minutes** before SolidCraft reads it, or
  with no `written`, still loads, but a red line says it may be out of date.
- Write the whole file at once (to a temporary name, then rename), so a half-written file is never
  read.

## Rules for writers

- UTF-8 JSON, one object, at most **1 MiB** (a larger file is refused while it is read). It must
  be a plain file: not a folder, pipe or device.
- `format` is `"solidcraft-job"` and `version` is `1`. Any other is refused.
- Every other key may be left out or `null`: missing means "not known". Keys this page does not
  list are ignored, so a later writer may add some within version 1.
- **Lengths** are decimal numbers in the one unit `length_unit` names: `"in"` or `"mm"`. It is
  required whenever any length is given; without it, or with another word, every length is
  left out (with a red line) and never taken as inches.
- **Dates** are `YYYY-MM-DD` and must be real calendar dates. **Times** are ISO 8601 with
  their UTC offset: `2026-12-09T08:15:00-05:00` or `2026-12-09T13:15:00Z`.
- **Minutes** are decimal numbers, at least 0.
- **Text** must hold no control characters (no line breaks). Work Order, part number, revision,
  resource, fixture id and inventory id: at most 64 characters. An op's description: at most
  128. Other text: at most 256.
- **Links** are `https://` or `http://` with a host, no spaces, no user name before the host,
  at most 2048 characters. SolidCraft opens one only when the person presses its button.
- Lists hold at most **64** stock rows, **200** ops and **200** fixtures; the rest are dropped.

What a bad value does:

- A bad **Work Order number, part number, revision or folder** refuses the whole job, the same as
  a bad command-line option: the design still opens, without the job, and a red line says why.
- Any other bad value or row is **left out**, a red line under the job says which, and the rest
  loads.

## The command line and the file must agree

The file adds to the command-line options (`--work-order`, `--part`, `--rev`, `--op`,
`--sheet-folder`, `--machine`, `--op-name`, `--job-link`). When both give the same thing, they
must agree, or the **whole job is refused** and the red line names both values:

| The file's | The option's | Compared |
| --- | --- | --- |
| `work_order.number` | `--work-order` | trimmed, ignoring case |
| `part.number`, `part.rev` | `--part`, `--rev` | trimmed, ignoring case |
| `folders.programs` | `--sheet-folder` | as folders: ignoring case and a trailing `\`, `/` and `\` the same |
| `work_order.link` | `--job-link` | exactly |
| an op's `resource` | `--machine OP<n>=...` | trimmed, ignoring case |
| an op's `description` | `--op-name OP<n>=...` | trimmed, ignoring case |

The simplest writer passes only `--job` and puts everything in the file.

## Example

```json
{
  "format": "solidcraft-job",
  "version": 1,
  "written": "2026-12-09T08:15:00-05:00",
  "length_unit": "in",
  "work_order": {
    "number": "26-1238",
    "quantity": 40,
    "due": "2026-12-18",
    "leave_by": "2026-12-16",
    "status": "Active",
    "link": "https://erp.example.com/workorders/26-1238"
  },
  "part": { "number": "1234-501", "rev": "A", "name": "Cover plate" },
  "stock": [
    {
      "material": "Aluminum",
      "grade": "6061-T6",
      "shape": "plate",
      "size": { "x": 4.25, "y": 2.5, "z": 0.75 },
      "inventory_id": "MAT-45",
      "note": "saw cut 4.25",
      "ops": [50, 60]
    }
  ],
  "ops": [
    { "op": 50, "description": "Mill top", "kind": "CNC", "machining": true, "resource": "VM-05", "setup_minutes": 30, "run_minutes": 4.5 }
  ],
  "fixtures": [
    { "id": "FX-0123", "ops": [50], "link": "https://erp.example.com/fixtures/FX-0123" }
  ],
  "folders": {
    "part": "K:\\Current Projects\\ACME\\1234-501",
    "designs": "K:\\Current Projects\\ACME\\1234-501\\CAM_Data",
    "programs": "K:\\Current Projects\\ACME\\1234-501\\G-Code"
  }
}
```

## Keys

### Top level

| Key | Type | Meaning |
| --- | --- | --- |
| `format` | string | `"solidcraft-job"` (required) |
| `version` | integer | `1` (required) |
| `written` | string | When this file was written, with its UTC offset |
| `length_unit` | `"in"` or `"mm"` | The unit of every length in the file |
| `work_order` | object | Below |
| `part` | object | Below |
| `stock` | list | Rough stock rows, below |
| `ops` | list | The Work Order's ops in order, below |
| `fixtures` | list | Fixtures the Work Order names, below |
| `folders` | object | Below |

### `work_order`

| Key | Type | Meaning |
| --- | --- | --- |
| `number` | string | The Work Order number |
| `quantity` | number | Parts ordered: a whole number, at least 1 (`40.0` reads as 40; `40.5` is left out) |
| `due` | date | Due date |
| `leave_by` | date | Must leave by |
| `status` | string | Shown as written |
| `link` | string | The Work Order's own page, for the Open Work Order button |

### `part`

| Key | Type | Meaning |
| --- | --- | --- |
| `number` | string | The part number |
| `rev` | string | Its revision |
| `name` | string | Its name or description, shown beside the job |

There is no customer name: SolidCraft does not need one.

### `stock` rows

| Key | Type | Meaning |
| --- | --- | --- |
| `material` | string | Such as `"Aluminum"` |
| `grade` | string | Such as `"6061-T6"`; matched before `material` |
| `shape` | string | `plate`, `bar_round`, `bar_square`, `tube` or `other`; another word reads as `other` |
| `size` | object | A block's `x`, `y`, `z` (lengths). SolidCraft fits them to the part's sides itself |
| `diameter` | number | A round bar's or tube's outside diameter |
| `length` | number | A bar's or tube's length |
| `wall` | number | A tube's wall |
| `inventory_id` | string | The stock's own id in your inventory, shown as written |
| `note` | string | Shown as written |
| `ops` | list of integers | The OP numbers this stock is for (whole numbers only). When several rows could serve an op, SolidCraft presets none of them and says so, so give `ops` whenever you have it |

Sizes are a starting value for the setup's stock, not a measurement.

### `ops` rows

| Key | Type | Meaning |
| --- | --- | --- |
| `op` | integer or string | The shop's OP number (required; a row without one is left out): `50`, `"50"`, or `"50.a"` for an op with one to four letters after a point. `50` and `"50.a"` are two ops. An op with a letter is a separate piece of the part: its setup's name has the letter on the part, in lower case (`7501-201.a_OP50-1A`), and its programs go in `G-Code\OP50.a`, spelled as given here |
| `machining` | true or false | Whether the op is cut on a machine. `true` names a setup even with no `resource` yet. `false` keeps its `resource` from naming a setup, so give it on every op that has a `resource`. A dovetail op (`DT` or "dovetail" in its description) names a setup either way, because the shop may cut it on the saw |
| `description` | string | What the op is (`"DT Dovetail"`); the same as `--op-name` |
| `kind` | string | Its type, as written. It decides nothing: `machining` does |
| `resource` | string | The machine or work center it is planned on; the same as `--machine`. SolidCraft maps it to one of its machines only through an exact table, never by part of a name |
| `setup_minutes` | number | Planned setup time |
| `run_minutes` | number | Planned run time per part |

An op listed twice keeps its first row.

### `fixtures` rows

| Key | Type | Meaning |
| --- | --- | --- |
| `id` | string | The fixture's id, matched exactly (ignoring case) to SolidCraft's fixture library (required) |
| `ops` | list of integers | The OP numbers it is used in (whole numbers only) |
| `link` | string | Its record page, opened only on a press |

### `folders`

| Key | Type | Meaning |
| --- | --- | --- |
| `part` | string | The part's own folder |
| `designs` | string | Where its SolidCraft designs are kept |
| `programs` | string | Its programs folder; `cam.post` files each op's program, setup sheet and pictures in `OP<n>` inside it. The same as `--sheet-folder` |
