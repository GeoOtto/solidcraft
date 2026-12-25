# Plan: the job file the shop's Open in SolidCraft hands us (2026-12-09)

This is stream F's plan (Link Lou), on branch `cam-plan-job-file`, written in Planner Polly's format. It waits for Verify Vera's plan check before any build.

## 1. What it is for

George, 2026-12-06 (relayed on proshop-project #27): when Open in SolidCraft starts us from a Work Order, "it should grab the material and all that information from ProShop".

Today the button can pass only short flags: `--work-order`, `--part`, `--rev`, `--op`, `--sheet-folder`, `--machine`, `--op-name` and `--job-link`. Those don't fit material rows, stock sizes, planned minutes or fixtures. The ProShop side offered to read the Work Order at the press and write all of it into one file. SolidCraft then never needs a ProShop sign-in or network access, and every ProShop read stays under that side's request limits. We accepted on #27 (comment 7535710977) and promised this plan before they write anything.

What George sees once it is built:

- **Setup.** The setup's material starts as the Work Order's material, matched to the shop's materials file by name or alias (`cam-library` `Material.aliases`). When nothing matches, the material is kept as written (`Setup.material_text`) and a finding says so.
- **Stock.** A new setup's stock box starts at the Work Order's rough stock size. A round bar becomes a cylinder. Either can still be changed.
- **Name Setups.** Names come from the Work Order's ops, with their descriptions and machines, instead of the `--machine` and `--op-name` flags.
- **Post.** Post warns when a setup's machine isn't the one the op is planned on. This already works from `--machine`.
- **Setup sheet.** The sheet shows the Work Order's quantity and due date.
- **Fixtures.** Fixtures named on the Work Order are offered first when choosing workholding, each linked to its ProShop record page.
- **Open Work Order.** It uses the file's page link.

## 2. Upstream-clean

The file is **our own format**: `"format": "solidcraft-job"`, `"version": 1`. Its keys are general shop words (work order, part, stock, ops, fixtures, folders), never ProShop's field names, so any shop system could write it. The ProShop side maps its fields onto ours. SolidCraft never reads ProShop pages, its API, or its formats. The only shop-specific text is values, such as a resource name or a record link, kept as plain strings.

## 3. The file

One UTF-8 JSON file, at most 1 MiB. Unknown keys are ignored, so a later v1 writer can add keys. Every key except `format` and `version` may be left out, and a missing key means "not known". Lengths are decimal numbers in the unit named once by `length_unit` (`"in"` or `"mm"`; inches at this shop). Dates are ISO `YYYY-MM-DD`. Minutes are decimal.

```json
{
  "format": "solidcraft-job",
  "version": 1,
  "length_unit": "in",
  "work_order": {
    "number": "26-1238",
    "quantity": 40,
    "due": "2026-12-18",
    "leave_by": "2026-12-16",
    "status": "Active",
    "link": "https://<the shop's own server>/..."
  },
  "part": { "number": "7501-201", "rev": "A", "name": "Cover plate" },
  "stock": [
    {
      "material": "Aluminum",
      "grade": "6061-T6",
      "shape": "plate",
      "size": { "x": 4.25, "y": 2.5, "z": 0.75 },
      "diameter": null,
      "length": null,
      "inventory_id": "MAT-45",
      "note": "saw cut 4.25"
    }
  ],
  "ops": [
    {
      "op": 50,
      "description": "Mill top",
      "kind": "CNC",
      "resource": "VM-05",
      "setup_minutes": 30.0,
      "run_minutes": 4.5
    }
  ],
  "fixtures": [
    { "id": "FX-0123", "ops": [50, 60], "link": "https://<the shop's own server>/..." }
  ],
  "folders": {
    "part": "K:\\Current Projects\\<customer>\\7501-201",
    "designs": "K:\\...\\CAM_Data",
    "programs": "K:\\...\\G-Code"
  }
}
```

Meaning of each key:

- **`work_order`**
  - `number` is `JobContext.work_order`.
  - `quantity` is a whole number of at least 1.
  - `due` and `leave_by` are dates. They go on the setup sheet only.
  - `status` is shown as written.
  - `link` is `JobContext.link`. It gets the same checks as `--job-link`: http/https only, no user name, length cap. It is opened only on a press.
- **`part`**: `number` and `rev` become `JobContext.part_number` and `revision`. `name` is shown on the job line. There is **no customer name** (the ProShop side would rather leave it out, and we don't need it).
- **`stock`**: one row per rough stock line.
  - `shape` is one of `plate`, `bar_round`, `bar_square`, `tube`, `other`. An unknown word reads as `other`.
  - `size` is for block shapes. `diameter` and `length` are for round bar; tube adds `wall`.
  - `material` and `grade` are matched to the materials file by name or alias, the grade first.
  - `inventory_id` and `note` are shown as written.
- **`ops`**: the Work Order's ops in order.
  - `op` is the shop's OP number.
  - `kind` is shown, and a word with "outside" or "inspect" in it keeps that op out of Name Setups.
  - `resource` is the planned machine. It replaces `--machine`.
  - `description` replaces `--op-name`, and the dovetail rule reads it.
  - `setup_minutes` and `run_minutes` are shown beside Simulate's cycle time for comparison.
- **`fixtures`**: `id` is matched to the fixture library's own record id (proshop-project #26). `ops` lists the OP numbers it is used in. `link` is its record page, opened only on a press.
- **`folders`**: `programs` replaces `--sheet-folder`. `designs` is where Open Job looks for the newest `.sc`. `part` is shown.

## 4. How it is read

- **New option `--job <path>`** in `take_job_args` (one more entry in `JOB_OPTIONS`). It is read once at launch. The job lives in the window's session (`Session.cam_job`) and is never saved in the design, the same as the flags.
- **It adds to the flags.** A flag that names something the file also gives (Work Order, part, rev, sheet folder) must agree with it, or the whole job is refused and the window opens the file without a job. The red status line says which value disagreed. Nothing is guessed.
- **Hostile input.** The file is checked the way the setup sheet's `from_json` checks:
  - The format and version are checked. A file over 1 MiB, or with another version, is refused.
  - Every string is checked like a flag value: no control characters, and a length cap per key.
  - Numbers must be finite and positive where a size is meant. A bad row is dropped with a warning, and the rest of the job still loads.
  - There are caps on rows: 64 stock rows, 200 ops and 200 fixtures.
- **Where the file lives.** The ProShop side writes it fresh at each press to a per-PC folder (for example `%LOCALAPPDATA%\ProShop Helpers\solidcraft-jobs\<work order>.json`), **not** into `CAM_Data`. Dates, quantities and status change, and a file kept beside the `.sc` would be read as current later when it isn't. We read it once and don't hold it open or write it.
- **The design opened.** The button still passes the file to open: the newest `.sc` in `CAM_Data`, else the model. Choosing it stays on the ProShop side, as now.

## 5. Steps in order

1. **`cam-sheet` `job_file.rs`** (layer 1, pure): the types, `from_json` with the checks above, and `merge_into(&mut JobContext, &JobFile) -> Result<Vec<warning>>`, which holds the agreement rule.
   - `JobContext` gets new fields: `quantity`, `due`, `leave_by`, `part_name`, `stock: Vec<StockRow>`, `ops: Vec<PlannedOp>` (today's `op_names` widened with resource, kind and minutes) and `fixtures`. All are serde-defaulted, with `--machine` and `--op-name` filling the same `ops`.
   - Tests:
     - a full file, an empty file, and a wrong version;
     - hostile strings, NaN and negative sizes;
     - over-long lists, and a 2 MiB file;
     - a flag that disagrees, and one that agrees;
     - an unknown `shape` word.
2. **SCHEMA-style doc** `crates/cam-sheet/JOB-FILE.md`, written for whoever writes the file. ProShop links to it on #27.
3. **The uses, one small PR each, after step 1 merges:**
   - setup material and stock from the job (the workspace thread's setup form, through a command `cam.setup.from_job` that it calls);
   - Name Setups reading `ops`;
   - the sheet's quantity and due date (a v1 addition: `SheetJob.quantity`, `due`);
   - fixtures offered first (the fixture thread).
4. **ProShop side** (their build, on #27, after step 2 merges): write the file at the press and pass `--job`.

## 6. Proof

- Unit tests in step 1, with hand-written files.
- A file written by the ProShop side for the test Work Order (26-1177, the throwaway part) opens on George's PC. The job line shows the Work Order, part and rev; a new setup gets the material and stock size; Name Setups shows the ops. This is checked by Vera on the PC.
- Nothing writes to K: or to ProShop from SolidCraft at any step.

## 7. Open questions for George (machining, not code)

None now. The material matching uses the shop's own materials file aliases. If a Work Order's material isn't in that file, the setup says so and keeps the words. George can add an alias there later.
