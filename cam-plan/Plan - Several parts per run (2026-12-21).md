# Plan: one program that cuts the same setup in 2 or 3 vises (2026-12-21)

Owner: Post Paul. Reviewer: Verify Vera. Contract pieces are co-owned with Fixture Felix (vises) and Workspace Wren (setup form). Simulation is Sim Simone's, and the sheet is Link Lou's / cam-sheet.

## What is asked

- **Roadmap item "several parts per run"**, on the VF-2SS's three vises (George 2026-12-07: one vise per G54, G55 and G56; every part probed in the program).
- **One program runs the same setup's operations in 2 or 3 vises**, in one of two orders:
  - **By tool:** each tool goes across every vise before the next tool change. Integrator: this is the shop's usual for short jobs.
  - **By part:** the whole setup runs in vise 1, then vise 2, then vise 3.
- **Probing per vise:** each vise's part is probed into that vise's own work offset before anything cuts in it.
- **Background, George 2026-12-07 card:** "Both, depending on the job". Per-vise setups come first; the same setup repeated across G54/G55/G56 follows. He also said that a file usually needs one vise, and that the three vises exist so that three different parts can run at once. That is a different case, "several setups in one program", and it is step 8 below, after this plan.

## What is already there (build on it, not beside it)

- **#489 (Felix, open, base #424):**
  - `FixtureUse.offset: Option<WorkOffset>` (the offset a vise's parts run in);
  - doc `check_workholding` refuses a missing offset or the same offset twice in one setup;
  - `cam_model::holding_use`, `Setup::follow_holding_offset`, and `SetupFinding::OffsetDiffersFromFixture` (not red).
- **#536 (Felix, open, base #489):** the three-vise template stands the two extra vises idle on the table beside the holder, in G55 and G56.
- **On cam:**
  - `Setup.offset_place` (#433/#445: one work offset's machine place, for the posted-program replay);
  - the move-on link (#538, approved: same tool, same tilt, same setup);
  - the post's left-out and warning rules (go-through).
- **Nothing on cam or in review says "this vise holds a copy of the setup's part".** That is the new contract.

## Shop habit (Bill's read of four real programs, 2026-12-21, read-only)

The .nc files are not copied yet: that waits on George. The post PR cites them by file once they are.

- **A, VF-2SS, G54 + G55, 5 tools: by tool.**
  - All the probing is at the top, with T24.
  - Each offset gets its own routine: P9832 on, P9810, P9812, P9810, P9833 off. G54 goes first, then G55, then `M1`.
  - Each tool cuts both parts. The offset order alternates from tool to tool (T1 G55 then G54; T21 G54 then G55; and so on), so one tool's last part is the next tool's first.
- **B, UMC-500, G59 + G55:** one part, plus one feature cut on a second setup. The probing is at the top (G59 P9811, G55 P9843, G55 P9812). T18 cuts in G55, and is then called again for G59.
- **C, VF-9, G55 to G58, 8 tools:** by tool, with no probing in the program. The offsets run in a snake order, and not every tool cuts every part.
- **D, VF-9, G55 to G57:** by tool, with no probing. Each tool starts on the part where the last one ended.
- **The pattern:**
  - Always by tool, never by part.
  - Probing is one block at the top: the probe goes across every offset, with one routine per offset, before anything is cut.
  - The offset order reverses between tools, to save travel.
- **What this plan takes from it:**
  - **ByTool is the default.**
  - **The probe operation is the first tool and goes across every run** (the probe-first ruling holds by construction).
  - **Snake order:** each operation runs its runs in the reverse order of the operation before it, so the tool change happens where the last cut ended. A tool that cuts only some parts is step 8 (different setups); here every operation cuts every run.
  - **ByPart stays in the contract** for a job the shop wants that way, but its post step is moved after ByTool.

## Contract (cam-model)

1. **`Setup.run_on: Vec<RunOn { use_id: String, offset_place: Option<OffsetPlace> }>`**, serde default empty, left out when empty. This is the setup-level list Wren's "Run on" rows edit; no `FixtureUse` field changes.
   - Each entry names a vise of the setup's `workholding` by use id. That vise holds its own copy of the setup's stock and part, cut by the same operations, in that vise's own `FixtureUse.offset` (#489).
   - The holding vise (`holding_use`) always runs first and is never listed. A listed vise must have an `offset` different from the setup's `wcs.offset`, a seat (no `config.on`), a place (`at`), and the same fixture definition and config as the holder. Otherwise doc refuses the setup, naming the vise.
   - **Translation only (Vera):** a copy's vise must face the same way as the holder's. A turned vise is refused by name.
2. **`Setup.run_order: RunOrder { ByTool, ByPart }`**, serde default `ByTool` (the shop's habit), used only when `run_on` is not empty.
3. **Derived, never stored:** `Setup::runs() -> Vec<Run { use_id, offset }>`. It lists the holder first (`wcs.offset`), then `run_on` in order. With an empty `run_on`, it is one run, exactly today's setup.
4. **Per-run machine place (`Setup.offset_place`):**
   - it stays the holder's;
   - copies get `RunOn.offset_place` (same form) for the posted-program replay;
   - no place means the replay's fit windows, as today.
5. **INTERFACES row** and a pending format file.

## Post (Haas NGC; mine)

**The toolpaths are generated once,** in the setup's WCS, which is the holder's. A copy posts the same moves under its own offset. Under DWO/TCPC (a UMC) or a turned 3+2 plane, a copy is left out with a warning until a UMC multi-part job is asked for.

- **ByTool:** for each operation in order, the post writes the operation once per run, with the run's offset. The runs go in snake order: forward for the first operation, then reversed for each one after it (shop habit above).
  - The tool change, `M01`, spindle start and pre-stage happen once per operation, as today.
  - **Between runs:**
    - retract to the operation's clearance height (the move-on height rule from #538, which keeps the same tool and setup);
    - write the next offset code, then the rapid to the next start XY at that height;
    - then go down as usual.
  - **No G53 Z0. between vises** unless the shop's files show one (above).
  - The coolant and spindle stay on.
- **ByPart:** the whole operation list runs per run, in run order. It is today's program written once per offset, with `M01` before each tool change as usual. The pre-stage names the next tool in the whole program, so it stages T1 for vise 2 at the end of vise 1.
- **Probing:**
  - **By tool:** the probe operation is just the first "tool". It goes across every vise, each cycle with its own run's S word (`probe_offset_word(run.offset)`, so S1. G54, S2. G55, S3. G56; tested end to end on G55 and G57 on 2026-12-21).
  - **By part:** each vise's probing runs before its cuts.
  - **Protected moves (P9810)** between vises go up to the clearance height and across, inside one P9832/P9833 pair.
- **Angle probing (G68)** under ByTool needs one variable per vise (`#520`, `#521`, `#522`) and `G69` before each offset change. The program then rotates each vise by its own angle when it cuts there. The variables and the per-vise G68 lines are this plan's post step 5. Until then, a setup with copies and an angle `Rotate` probe leaves the copies out with a warning.
- **Tool list ZMIN:** one value per offset is already written (#432 `ZMIN=-0.5 G54, -0.35 G55`).
- **Warnings (go-through):** a copy whose offset is not in the control's offset table, or the same offset as another run, is left out by name, and the rest posts.
- **Mazak:** the same two orders with its offset codes. The post PR cites the Mazak's offset words, or leaves the copies out with a warning until it does.

## Simulate and checks (Simone)

- **Simulate runs each copy:**
  - the stock and part moved by `use.at - holder.at`;
  - the same toolpaths in each copy's frame;
  - one In-process stock per vise.
- **Playback** shows the tool moving between vises, in the posted order.
- **The fixture keep-out and the part check** are proved once on the holder. They hold for a copy only because the copy's vise and jaws match the holder's (contract rule 1). A copy standing near another fixture is checked by the whole-table fixture check against that copy's moves.
- **The rapid across between vises** is checked like any link. It runs at the clearance height of the higher of the two runs' stocks (same parts, same height).

## Sheet (cam-sheet / Lou)

- **The setup line** says "Runs 3 parts: G54, G55, G56 (by tool)". Each vise gets its own offset line, with the same zero words.
- **Cycle time** is the sum over runs, plus the moves between vises. Part count per cycle: 3.
- **The ProShop link** sends parts-per-cycle for the work order's time per part.

## Form (Wren, 2026-12-21)

- **Setup form:** a "Run on" list under the work offset, one row per vise:
  - the vise, picked from the setup's fixture uses;
  - its offset, defaulting to the next free G54/G55/G56;
  - its origin in words.
- **Setup form:** "Order: by tool / by part", shown only with more than one row.
- **Tree:** the setup row reads "OP50 x3 (G54, G55, G56)".
- Wren builds the form on the contract sha.

## Steps (each its own PR)

1. **This plan.** Then Bill's sample programs, folded into the shop-habit section with citations.
2. **Contract:** `Setup.run_on`, `Setup.run_order`, `Setup::runs`, the doc checks and INTERFACES. Built on #489. Felix or me, per his answer.
3. **Haas post:** ByTool in snake order, with the moves between vises and probing per run (the shop's habit).
4. **Haas post:** ByPart.
5. **Haas post:** angle probing (G68) per run.
6. **Simulate and part check:** copies (Simone).
7. **Sheet** (Lou/cam-sheet) and **form rows** (Wren).
8. **Later, its own plan:** different setups in different vises in one program, ByTool across setups that share tools. That is George's "three different parts at once".

**Nothing runs on a machine before:** George's OK and a first program single-blocked on the VF-2SS, with each offset's probe result read on the offsets page before the first cut in that vise.

## Tests (inch)

- A stand-in plate in an inch document, three vises, G54/G55/G56:
  - ByTool: one `T M06` per tool, three offset codes in each operation, probe S1./S2./S3.;
  - ByPart: the program three times with offsets switched.
- One copy left out (its offset is in use twice): the others still post, with a warning.

## Vera's rulings (2026-12-21, review 6443336506)

- **Contract shape: OK.** Rule 1 adds the same orientation (translation only; a turned vise is refused by name).
- **ByTool:**
  1. The move across between vises goes at clearance height only when the whole-table fixture check clears it. Otherwise it is `G53 Z0.`. This is never a guess, and the shop's files do not override it.
  2. Write `G80`/`G40` before the offset change, then rapid XY, then Z. Pre-stage only on an operation's last run.
  3. Travel is checked per run. A run that goes `OutOfTravel` is left out.
  4. Manual NC runs once, in place, under ByTool, and once per run under ByPart. Typed lines that name an offset get a warning. The tool-break check runs after the last run.
  5. A warning when a vise is cut before its probe has run (probe first, per vise). Protected moves follow rule 1.
  6. Leaving out is the same across runs: an operation left out in one run is left out in every run.

## Open questions

- **Shop habit,** from Bill's files (the list above).
- **ByPart:** should all the probing be done up front? A probe tool change per vise costs time.
