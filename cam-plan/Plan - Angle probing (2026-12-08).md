# Plan: angle probing and the rotation it corrects (2026-12-08)

Owner: Post Paul. Reviewer: Verify Vera. Follows step 6 of `Plan - Probing (2026-12-06).md`.

## What George asked

- He asked: "for probing, do we have angle probing working?" Today the answer is no. `ProbeKind::AngleX`/`AngleY` can be picked, but the toolpath leaves the cycle out (`ProbeLeftOut::NotSupported`).
- His answer to "check only, or correct?" (2026-12-08): **"rotation or turning c"**.
  - On the Haas verticals, the measured angle turns the program with G68.
  - On the UMCs, it turns C.
- The shop's Fusion survey counts 36 angle probes: X-plane 28 and Y-plane 8. That makes it the fifth most-used probing type.

## Sources (nothing posted until each is cited)

1. **Renishaw Inspection Plus manual H-2000-6222, section "Angle measurement in the X or Y plane - macro O9843", p. 9-38.**
   - It is cut off when read from here.
   - The variable chart (p. 4-2) appears to give `#189` = angle and `#194` = angle error for P9843. It must be read on 9-38 itself.
   - Asked on proshop-project #38, together with any shop program that already uses P9843 and the UMC C method.
2. **Haas mill operator's manual pages:**
   - G68/G69 rotation: the R word, the centre taken from X Y on the G68 line, and what G68 refuses (G254 DWO, G234 TCPC, G47?).
   - How a macro writes a work offset's C value (G10 L2 P.. C.., or the #5xxx variable).
   - Cited the same way as the earlier Haas pages; the WebFetch copy of the workbook is the first try.

## Contract (cam-model)

- **The cycle:**
  - Add `ProbeCycle::Angle { axis: ProbeAxis, spacing: f64, nominal: f64 }`.
  - `axis` is the direction the probe moves to touch the face: X for an X-plane angle, Y for a Y-plane one.
  - `spacing` is the distance between the two touches along the face. It is read from the picked face's length, less a margin at each end.
  - `nominal` is the face's designed angle in degrees, normally 0.
  - `expanded_touches` gives the two touches. Simulation and the collision checks run them like any other probe move, with the part at nominal.
- **What happens with the angle:** add `Operation.probe.angle_use: AngleUse { Rotate, TurnC, CheckOnly }`, with serde default `CheckOnly` for files saved before this.
  - `Rotate`: the post turns every following operation of that setup with G68, about the setup's WCS origin.
  - `TurnC`: the post adds the measured error to the work offset's C. This needs a machine whose table turns about Z (C). The post leaves the cycle out with a warning on any other machine.
  - `CheckOnly`: alarm only, when the error passes the tolerance (manual's tolerance word).
- **Default for a new angle probe:** `TurnC` on a machine with a C table (UMC-750, UMC-500), `Rotate` on every other Haas (George's answer).
- **The tolerance:** a number in the op, default 0.5 deg, until the shop gives its number. The machine alarms past it rather than cutting a part that badly turned.

## Post (Haas NGC)

- **The cycle:** `G65 P9843` with the words from p. 9-38. The cycle follows the other probe cycles' rules: protected move to the start, P9832 on before and P9833 off after.
- **Rotate (verticals), after the probe's last cycle in that setup:**
  - Write `G68 X<origin x> Y<origin y> R#<angle var>`. The centre is the WCS origin, normally `X0. Y0.`, and the sign comes from p. 9-38.
  - `G69` is written before the next setup's work offset, before any probe cycle (the probe must measure unrotated), and at the end of the program.
  - An operation in a rotated span that needs DWO (G254) or TCPC (G234), or any other code the Haas page says G68 refuses, is left out under the go-through rule ("<op>: G68 rotation is active, and the control can't run <code> under it").
  - A drilling cycle and G47 engraving run under G68 only if the Haas page says so. Otherwise they are left out the same way.
- **TurnC (UMCs):**
  - Write the work offset's C, `C + measured error`, with the cited method. The program then re-reads that offset (`G54`, or `G154 P..`).
  - Every rotary move after it is posted as usual. The control turns them by the new C zero.
  - DWO and TCPC already compute the part frame from the offset, so no second correction is written. Vera to check this against the Haas page before it is built.
  - The work offset's XY must sit on the C axis's centre for a turn of C to leave the part's origin in place. If the setup's origin is off the C centre, the post leaves the cycle out and warns, until the shop says how it handles that case.
- **TurnC as built (2026-12-19, George's card: "Yes, C offset works with G254", his tilted G254 programs cut square with the angle in the offset's C):**
  - Before P9843: `IF[#520NE#0]#3000=3(OFFSET C STILL TURNED BY LAST RUN)`. After it: `#520=[#189-A]`, `IF[ABS[#520]GT<B>]#3000=2(ANGLE OUT OF TOLERANCE)`, `G10 L2 P<1-6> G91 C#520` (`L20 P<n>` for G154), then `G90`. C+ turns the platter clockwise from above, so a part turned counterclockwise by e gets +e.
  - After the setup's last operation in its last program: `G10 L2 P<n> G91 C-#520`, `G90`, `#520=#0` (Verify Vera on #548). Every run starts from the shop's own C, so #520 and its tolerance check are that part's own angle. A hand-loaded tool's later program carries it (`Carry.turned_c`), checks `IF[#520EQ#0]#3000=1`, and takes it back off at the setup's end. A run stopped between the G10 and the restore stops the next run at the probe: subtract #520 from the offset's C, set #520 vacant.
  - The turned C is kept in `#521` now, not `#520`: `#520` stays with an angle that rotates the program (`G68`), and one program can have both.
  - Only where C is along Z with every rotary at 0 (the probe always runs there; a probe on a tilted plane is left out). Otherwise it measures and checks only, with a warning.
  - The table turns when the next operation states its C (every operation states it again). No G68.
  - Instead of judging "off the C centre" against MRZP: the turn moves the part's zero about the C centre, so X and Y must be probed after it. A work-offset probe in the same operation after the angle warns (it measures before the turn), and a setup where X and Y are not both probed in a later operation warns on the angle probe.
  - A machine with no C table (or an offset G10 can't write) measures and checks only, with a warning.
  - The read-back names the `G10` (NotFollowed, up to B degrees) and reads the moves after it with C as written.
  - The first UMC program with it runs single-block, with George's OK.
- **CheckOnly:** nothing more than the cycle with its tolerance word.
- **Mazak:** P9843 is a Renishaw macro, and it is not cited for the Mazak control. The cycle is left out with a warning, the same as the other probe cycles there.

## Simulation and sheet

- **Simulation:** it runs the nominal part, angle 0, as it does for every probe cycle.
- **Rotated spans:** the sheet and Post list them in plain words: "Ops 3-7 turn with the part's measured angle (G68)", or "C zero is corrected by the measured angle".

## Toolpath (cam-toolpath, mine)

- Replace the `NotSupported` step with the two touches on the picked face.
- `spacing` is the face length less twice the stylus radius plus 1 mm.
- The face must be straight and vertical. A face too short for two touches is left out with `ProbeLeftOut::TooNarrow`.

## Steps (each its own PR)

1. **This plan.** Then the citations, from #38 and the Haas manual.
2. **Contract:** `ProbeCycle::Angle`, `AngleUse` and the tolerance, plus every exhaustive arm.
3. **Toolpath:** the two touches.
4. **Haas post:** P9843 and CheckOnly.
5. **Haas post:** Rotate (G68/G69 spans, left-out rules).
6. **Haas post:** TurnC on the UMCs.
7. **Form:** the "use the angle" choice (forms thread) and the sheet line.

**Nothing runs on a machine before:** George's OK, and a first program single-blocked with the rotation read back on the control's offsets page.

## Open questions

- p. 9-38: the angle's sign and its variable, the input words, and whether the cycle itself can write a rotation.
- On the UMCs: the C-offset method, and how the shop treats a setup origin that is off the C centre.
- The shop's angle tolerance.

## Conditions from review (Verify Vera on #330, 2026-12-08)

- **The angle's own variable.** Right after P9843, copy the angle from #189 (or as cited) into one #500-range variable that no Renishaw macro writes. It survives a reset and the hand-loaded program split, and the sheet names it. Every `G68 ... R#` and every C write reads that copy.
- **Angle first.** The angle is measured, and C corrected, before any XY or Z probe sets the origin.
  - The toolpath and form put the angle probe first in its setup.
  - A plan where it is not first gets a red warning.
- **Rotate spans re-open.** G69 goes before every later probe cycle, and G68 is written again after that cycle for the ops that follow in the same setup.
  - Test: angle, op A, a bore-check probe, op B. A and B run under G68; the probe does not.
- **G68 centre and sign.**
  - The centre is X0 Y0 of the active WCS, written only once the WCS is final.
  - The sign comes from p. 9-38.
  - Test: a part turned +1 deg cuts with R as cited.
- **The tolerance alarms in every mode.** Rotate and TurnC alarm past it too, not only CheckOnly. The tolerance shows on the op form and on the setup sheet.
- **TurnC.**
  - DWO/TCPC taking the work C must be cited before step 6.
  - "Off the C centre" is judged against MRZP (255/256), with a stated tolerance, and the cycle is left out with a red warning past it.
  - The C write is incremental (`G10 G91 L2 P.. C#`, or add to the #5xxx variable), so a second part corrects from where the first left it.
  - The sign is tested from cam-kinematics (C+ turns the table clockwise from above), not worked out by hand.
- **Left out under G68:** G254, G234, G47 and uncited cycles are red left-out warnings named by op, through #327's left-out path.
