# Plan: the ProShop commands George has in Fusion, in SolidCraft (2026-12-07)

Stream F (Link Lou), branch `cam-proshop-commands`. Plan check by Verify Vera at d945b776 (2026-12-07): OK, with notes for the build PRs written in below (Vera 1-4). George, 2026-12-07: "We're still implementing the open part, open work order, and all that into SolidCraft, right? Just like I have in Fusion."

## What he has in Fusion today (read from the ProShop project's MMTProShopAddin and Fusion Part Status)

| In Fusion | What it does |
|---|---|
| Open in Fusion (banner on a Work Order or Part in ProShop) | Opens the part's Fusion design, or its model when there is no design yet |
| Open Work Order (Manufacture > Manage) | Opens this part's active Work Order in the browser |
| Name Setups | Names the setups from the part's ProShop ops: `<part>_OP<op>-1A`, OP40 for a dovetail op |
| Try Setup Sheet | Makes a setup sheet to look at or print, without putting it in ProShop |
| Add G-code to ProShop | Posts and files the program in the part's `G-Code\OP<n>` folder, archiving the old one |
| Add Setup Sheet to ProShop | Puts the op's setup sheet into the Work Order op's Written Description |
| Engrave Text (G47) | Places Haas G47 engraved text |

## The SolidCraft side of each

Upstream-clean (George's pick, 2026-12-05): SolidCraft holds no ProShop addresses, page names or formats. It gets what it needs from the job ProShop opened it with, or from a folder or helper address set once in Preferences. The ProShop side stays in the ProShop project (5176 helper and userscripts), asked through its issues.

1. **Open in SolidCraft** (ProShop button). SolidCraft's job options are built: `--work-order`, `--part`, `--rev`, `--op`, `--machine`, `--sheet-folder` (#4, #10, #58). The ProShop button is planned on proshop-project issue #8.
   - It opens the newest `.sc` in the part's `CAM_Data`, or else the part's model.
   - It is built there once SolidCraft posts real programs. That is a ProShop-side rule set earlier, so nothing goes live before it can be tried end to end.
2. **Open Work Order** (new, in Manufacture's ribbon and the job line at the top of the setup tree):
   - A new job option `--job-link <url>` is passed by the ProShop button. It is the Work Order's own page, kept in `JobContext.link`.
   - The command opens that link in the browser and nothing else. SolidCraft never builds a ProShop address.
   - Vera 1: only `http`/`https`, no control characters or whitespace, capped in length. It opens only when the person presses the command, never by itself. The button's hover shows the link's host, so a wrong link is seen before it opens. The link lives only in the job context and is never saved in the design, so a shared `.sc` can't carry a link to open.
   - Opened without a job, the button is greyed with the reason: "Open this part from ProShop's Open in SolidCraft to link its Work Order."
3. **Open a part by number** (new, File > Open job...):
   - Type a part number. SolidCraft looks in the jobs folder set once in Preferences (on George's PCs, `K:\Current Projects`) for that part's folder. It uses the same rule as ProShop's G-code filer and Fusion Drive Mirror: the folder whose name is the part number, or starts with it followed by a space, taking the longest match. The folder is found by listing, never built from a formula.
   - Vera 2: the typed number is hostile input. It is only compared with listed folder names, never joined into a path, and separators, `..`, drive letters and control characters are refused. When two folders match equally (for example the same part under two customers), they are listed for the person to pick; nothing is guessed.
   - It opens the newest design in `CAM_Data` and says which file and its date, or the model when there is none, and sets the sheet folder to `<part>\G-Code`.
   - A Work Order number needs ProShop to look it up. That waits for a lookup on the ProShop side (5176, asked on issue #8). Until then, open by Work Order from ProShop's button.
4. **Name Setups** (new, right-click on Setups):
   - The ProShop button already passes the job's ops with their machines (`--machine OP50=VM-05`). Name Setups uses those op numbers and the shop standard names from `cam-sheet::filing` (PR #118): `<part>_OP<op>-1A`, in setup order, never touching a setup that already has an op or a fixture setup, shown for OK first.
   - Vera 3: shown for OK first, and a setup already named from an op is never renamed. The `--op 40=DT` text is checked, capped and refused by name, like `--machine`.
   - The dovetail rule (OP40 for a DT op) needs the op's description too. That means adding `--op 40=DT` style text to the job options.
5. **Try Setup Sheet** (later): it writes the sheet and its pictures to a scratch folder and opens it in the ProShop helper's sheet page, the same one that renders it for ProShop. It is built after the 5176 reader exists (issue #8).
6. **Add G-code to ProShop**: Post files into `G-Code\OP<n>`, by the shop standard name, with the old file archived. The rules are PR #118 and the command is the Simulate/Post thread's `cam.post`. The first real filing on K: waits for George's go (Vera).
7. **Add Setup Sheet to ProShop**: the 5176 reader of our `.sheet.json` (issue #8, built after real programs) renders it into the op's Written Description, as Generate Setup Sheet does for Fusion. There is nothing to build on the SolidCraft side.
8. **Engrave Text (G47)**: built (#7, #9).

## Order

Built now, on the SolidCraft side:
- `--job-link` and the Open Work Order command;
- Open job by part number;
- Name Setups.

Each is its own small PR with Vera. Waiting on real posted programs (the Post button, PR #24):
- the ProShop button;
- Add Setup Sheet;
- Try Setup Sheet;
- the Work Order lookup.

## Proof

- Job option tests (hostile links refused: only `http`/`https`, no control characters, length cap).
- Folder matching tests mirroring the 5176 rule: "2-12783-04" vs "2-12783-04 A", "TP-1000 (ProShop Import)" is TP-1000 and not TP-100.
- Name Setups tests with the shop standard's examples.
- George tries each on his PC through the "SolidCraft CAM" desktop icon.
