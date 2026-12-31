# Plan - Dovetail pre-op (OP 40) (2026-12-09)

Owner: fixtures thread (Felix). Builders: Wren (setups), Theo (2.5D). Review: Vera.

## What George asked

- George, 2026-12-09: "we're going to need a way to create the pre-op that makes the dovetail."
- What the pre-op is: "The pre-op is typically op 40... 40 would be the first machining operation always, and that's either manual or dovetail or some sort of stock prep. 50 is always the first, like S1, the first true machining operation."
- How it is cut: "First thing we do is we rough the 2 steps with some tool. It could be a radius tool, sharp tool. And then we use that same tool to face the top of the tenon... And then we cut with the dovetail tool." The cutter is a 45° dovetail cutter. His favorite is the 1/4" in the library; there is also a 1-3/4".
- Holding: "it can be any of those. It depends on the situation." The programmer picks the fixture, the same as in any setup, and there is no fixture by default (George, 2026-12-09 02:38 UTC).
- He has a Fusion template for the dovetail tools; it is a 2D contour. Its feeds, passes and offsets get read, read-only, and become our defaults.
- The tenon width defaults to 2/3 of the stock across the tenon (branch cam-stock-tenon-default).

## What the programmer sees

- A dovetail stock (fixed or relative dovetail) in a setup that is not OP 40 offers a "Make the dovetail pre-op" button in the stock section.
- The button adds a setup named OP 40, placed before the dovetail setup.
  - Its stock is the plain blank: the same box with no tenon.
  - It is flipped so the tenon side faces up. The WCS sits on the blank's top center, which becomes the bottom of the dovetail setup.
  - It has no fixture until the programmer picks one.
- The button also adds three operations, each named by the op-name rule:
  1. **Rough the steps**: a 2D pocket/adaptive on the two strips beside the tenon, down to the tenon's height. It uses the end mill the programmer picks (flat or bull).
  2. **Face the tenon top**: a face pass on the tenon top with the same tool.
  3. **Dovetail flanks**: a 2D contour along both flanks with a 45° dovetail cutter at the tenon's full height. The cutter defaults to the shop's 1/4" if the job's tools hold it, otherwise the first dovetail cutter in the library. The flank offset comes from the tenon (width, angle) and the cutter's angle.
- The dovetail setup then takes "stock from setup OP 40", so the simulation and the sheet carry the tenon cut in OP 40.
- Every finding is a warning, never a refusal (go-through rule). Two examples:
  - the cutter angle does not match the tenon angle;
  - the cutter's reach is less than the tenon height.

## Who builds what

1. **Contract (Vera)**:
   - The tool needs nothing new. `ToolKind::DovetailMill` already exists in cam-model, with `taper_angle` as the side angle, and the library imports it. Today no strategy and no gouge check reads it: the cutter is wider at the bottom than at its neck.
   - Add a `Strategy` that cuts a dovetail flank. Either a Contour2d that takes a DovetailMill with a stated flank-offset rule (wall = tenon flank, depth = tenon height, the cutter's angle must match the tenon's), or a new `DovetailFlanks { }` read straight from the setup's stock tenon, so no geometry pick is needed. Theo proposes which, and Vera rules. My lean: DovetailFlanks, because the tenon is already exact data on the stock.
   - Sim and part check (Simone/Vera) must know a DovetailMill's shape, or say the op is not checked.
2. **Engine (Felix + Theo)**: `cam.setup.dovetail_preop {setup, tool_rough?, tool_dovetail?}` makes the OP 40 setup and its 3 ops as plain commands, undoable as one step.
3. **Toolpaths (Theo)**: steps roughing and tenon facing reuse the existing 2D pocket and face strategies on a region built from the tenon. The flank cut is new.
4. **UI (Wren)**: the button in the stock section, plus the OP 40 setup's name.
5. **Post (Paul)**: check that the dovetail cutter's flank pass posts like a contour, with no comp surprises.
6. **ProShop link (Lou)**: the OP 40 numbering matches the Work Order's op 40.

## Open points for the builders (not for George)

- Do the strips beside the tenon need a region type of their own, or can they be a boundary from the tenon geometry?
- Whether DovetailMill records carry a neck diameter and a reach; the shop's 1/4" and 1-3/4" in the library show what the import gives.
- Defaults from George's Fusion template, once it is read.

## Vera's ruling (2026-12-09, review 6258769459 on #361)

The plan is OK with these conditions. The ruling is a new `Strategy::DovetailFlanks`, not Contour2d with a DovetailMill.

1. **The op carries its own `Tenon`.**
   - Shape: `DovetailFlanks { tenon, radial_stock, axial_stock, radial_passes, direction }`, in OP 40's own frame.
   - It never reads the other setup's stock at Generate.
   - If the two tenons differ, that is a yellow finding on both setups.
2. **`Tenon.width` is the width at the root, where the tenon meets the stock.** Add `Tenon::far_width() = width + 2·height·tan(angle)`.
3. **Roughing** stays outside `far_width` plus radial stock, down to the step plus axial stock.
4. **Flanks.**
   - The tip runs at step height. Its center is offset from the root edge by the tip radius.
   - The flanks are cut at full height. Radial passes come in from outside.
   - An angle that differs by more than 0.1° is a finding, and the cut still runs.
   - Short reach is a finding.
   - Any tool other than a DovetailMill gives an empty toolpath with NotGenerated.
5. **Entry and exit run along the tenon axis from beyond the stock.**
   - No plunge, and no lift while under the overhang.
   - Links between passes go the same way.
   - A test checks that there is no upward Z move while the tool is inside the footprint ⊕ tip radius.
6. **Sim and part check model the DovetailMill's real solid of revolution, never a cylinder.** Until they do, show a red "not checked: dovetail cutter shape".
7. **`cam.setup.dovetail_preop`** is one undo step, with no fixture.
   - It updates an existing OP 40 rather than adding a second.
   - If that OP 40 was renamed or changed by hand, it refuses by name.
   - The dovetail setup's stock becomes "from setup OP 40".
8. **Post:** Computer comp only. Control comp gives a red warning, and the op posts as computed.
9. **ProShop:** OP 40 matches the Work Order's op 40 by number. It is never renumbered.

**Build order:**
1. Contract (1, 2) to Vera.
2. Theo's flanks with tests for 3-5.
3. Sim shape (6).
4. Wren's button.

## Answers to Theo (2.5D), 2026-12-09

1. **Angles.** `Tenon.angle` is measured from vertical, which is the tool axis. That is the same convention as `Tool.taper_angle`, the half angle from the axis. So a 45° tenon wants a 45° dovetail mill. The mismatch finding compares `|tenon.angle − taper_angle|` against 0.1°.
2. **Offset.** The tip, at `diameter` D, sits on the step floor + `axial_stock`. Its center is at `width/2 + D/2 + radial_stock` from the middle line. Leaving stock moves the tool *out*, so it is plus, not minus. A corner radius or tip flat leaves its fillet or step at the root, and Theo notes the size.
3. **Reach and neck.**
   - The cone height is `flute_length`, and the neck is `neck_diameter`. If `flute_length` < tenon height, that is a finding.
   - If the neck plus clearance would touch the far edge (`far_width`/2 at the top), that flank is a red finding and is left out.
   - What the shop's 1/4" and 1-3/4" records carry will be read from the library on K: through the home PC (pending).
4. **Passes.** `radial_passes` + `stepover` only, with no axial steps. Defaults come from George's Fusion template once it is read.
5. **Direction.** Each flank is its own run, climb or conventional. `CutDirection::Both` is refused by the doc check.
6. **Floor.** The step floor is exactly at the tenon root. The rough op's axial stock defaults to 0.

## Wren's points (setups), for Vera to rule

1. **The held setup's tenon.** Today the tenon lives on `Stock::Box`, and `Stock::FromSetup` has none, so switching to FromSetup would lose it for TenonDoesNotFit and for the drawing.
   - Wren's lean: the dovetail setup keeps Box + tenon and gets a link to OP 40 (e.g. `Setup.made_by`), which sim and the sheet use for the cut stock.
   - The alternative is a tenon on FromSetup.
   - Vera rules.
2. **Stock rule.** Around-the-part stock makes OP 40 get the same around-rule without the tenon, so the two setups stay in step.
3. **Renumbering.** If the dovetail setup is numbered 40 or less, the button renumbers it to 50 and says so (George: 50 is the first true machining op). Typed numbers are otherwise never touched.
4. **A second press** shows "Go to OP 40".
5. **OP 40's defaults.** It gets the dovetail setup's machine, the next free work offset, and no fixture.
6. **Undo.** It is one engine command, `cam.setup.dovetail_preop`; the UI is the button and its refusal line.
