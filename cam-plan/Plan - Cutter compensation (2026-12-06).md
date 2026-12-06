# Plan: cutter compensation (G41/G42) in the Haas post

Owner: Post Paul (stream B), with Toolpath Theo (C), Sim Simone (E), the toolpath editing thread, and the forms thread. Contract OK in principle from Integrator Ida (2026-12-06). Gate: Verify Vera reviews this plan, then each PR.

## Why
George asked whether SolidCraft can use tool wear (2026-12-06). Today the post refuses any `Operation.compensation` other than Computer. George's card: finishing contours and pockets **default to Computer**; Wear, Inverse wear and Control are choices per operation.

## Sources
- Haas mill programming manual, G-codes: G40 (cutter comp cancel), G41 (2D cutter comp left), G42 (2D cutter comp right), and the "Cutter Compensation" section: comp starts and ends on a linear move in the comp plane; D selects the offset; Setting 58 picks FANUC or YASNAC behaviour; Setting 40 says whether D holds a radius or a diameter.
- Shop practice: ProShop issue #16 (the comp type Fusion operations use, the D geometry column, Settings 40 and 58). Until it is answered, Wear is offered but the default stays Computer.
- No other CAM product's output is used.

## Contract (cam-model, its own small PR)
- `MoveKind::Compensation { side: Option<CompSide> }`, `CompSide { Left, Right }`, a marker like `Section`. `Some(side)`: the next `Linear` move is the comp-on lead-in. `None`: the next `Linear` move is the G40 lead-out. Side is the tool's side seen along the motion. Derivation: with M03 the spindle turns clockwise seen from above. With the tool on the left of the motion, the material is on its right. Each edge then runs front, right, back: it enters the uncut stock ahead at full chip thickness and leaves the chip thin at the finished wall. That is climb milling. So climb is G41 (Left) on both an outside contour (clockwise around the part) and an inside pocket wall (counter-clockwise around the pocket); conventional is G42. Tests cover a CW and a CCW loop and an inside wall (Vera, plan check).
- The marker gets no new `Tool` field: D is the existing `Tool.diameter_offset` (Haas D1 to D200; the post refuses others).
- The marker is validated wherever a toolpath is read, starting in this PR and before stream C emits it, so a hand-edited file can't smuggle a span in. doc (on load) and the sim refuse unpaired markers, a marker not followed by a `Linear`, and anything the post's span rules refuse.
- Every merged crate gets the new arm in the same PR: post, sim, sheet, toolpath, engrave, surface, edit, engine, and the ui-egui display. engine and ui-egui are built on the merged state before the sha goes to Vera.

## What each mode means
| Mode | Path the strategy makes | Post | Operator |
| --- | --- | --- | --- |
| Computer (default) | Tool centre at nominal size, no markers | no G41/G42 (as today) | resizes by reposting |
| Wear | Tool centre at nominal size, markers | `G41`/`G42` (by side) with `D<n>` | D geometry 0, wear in D wear |
| Inverse wear | same as Wear | opposite code to Wear | as Wear, sign reversed |
| Control | `moves`: nominal centre path (checked); `control_profile`: the part profile plus radial stock, posted | as Wear | D holds the full tool size |

## Post rules (stream B)
- On `Compensation { Some(side) }`: the next move must be `Linear`, in the XY plane of the posted frame, no Z change. It is posted `G01 G41|G42 D<n> X Y`. Its length must be at least `R + comp_lead_min` for Control (before comp turns on, the tool centre is on the profile point, so a lead of only R would already overlap material by R minus the lead) and at least `PostOptions.comp_lead_min` (default 2.54 mm, 0.1 in) for Wear and Inverse wear. The same holds at the lead-out end (Vera, plan check).
- On `Compensation { None }`: the next move must be a `Linear` move in XY, posted `G01 G40 X Y`, of the same minimum length; anything else after it is refused.
- Refused while comp is on, naming the operation: a `Cycle`, a `TextEngrave`, an `Arc` not in XY, a tilted tool axis, TCPC, a rapid, a second comp-on, and a toolpath that ends with comp on. Also refused: an arc in a Control span whose radius is under the tool radius on its inside.
- Z-only moves inside a span are refused (each depth enters and leaves comp on its own leads), so the control's look-ahead never sees two blocks with no XY.
- 3+2 under DWO: the posted frame's XY is machine-aligned and the tool axis is Z, so G41/G42 is allowed.
- The refusal of everything but Computer stays until stream C emits markers. It is lifted per mode in the post PR.

## Toolpaths (stream C), from the 2.5D thread and Ida, 2026-12-06
- Today contour leads in on a quarter arc of `passes.lead_radius` at the middle of the loop's longest segment (radius 0 = no lead), and pocket's finishing ring has no leads.
- With compensation not Computer, contour puts a straight **perpendicular** `Linear` lead at the middle of the longest straight segment. Its length is `tool radius + set minimum` for Control and the set minimum for Wear and Inverse wear. The way out is the same. A marker goes before each lead, and lead arcs are off while comp is on.
- A loop with no room for a lead runs **uncompensated with a finding** (George's rule: toolpaths default to a toolpath, never `Err`).
- Wear and Inverse wear keep today's nominal centre path. Control does too, in `moves`, and adds the posted path in `control_profile`, which **skips the tool-radius offset but keeps radial stock to leave**: the profile plus stock. The post writes only the D number; the radius lives in the control's offset table, set by the operator. Nothing posts a D value.
- `generate` refuses compensation other than Computer as an unbuilt setting on adaptive, 3D, chamfer and every strategy that doesn't emit markers yet. Only contour takes it, and pocket's finishing ring once it has leads. The post's refusal stays as the second line of defence.
- **Control loops must be offsettable by R** (Vera, plan check). In Control, stream C still computes each loop's exact nominal-radius offset. Where that offset drops a feature or changes the loop's topology (for example a slot narrower than 2R, or a concave corner or arc tighter than R), that loop runs uncompensated, with a finding. This is not left to the post's arc check. Test: a slot 1.5R wide.
- Built after thread milling.

## Simulation and checks (stream E): decision
- Wear and Inverse wear paths are tool-centre paths at nominal size, so they simulate as today. The markers are ignored.
- Control paths are checked like Computer (George): `moves` is the nominal tool-centre path, and the posted profile rides beside it in `control_profile` (see below). Nothing simulates a profile as the tool centre.

## Toolpath editing (cam-edit): decision
- Edits on a toolpath with a `control_profile` are **refused** for now (Ida's choice). Applying every edit to both lists in step can come later.
- An edit that would leave a comp-on marker without its off marker, or that cuts, trims or deletes the lead-in or lead-out move, is **refused** with its reason.
- Deleting a whole span from the comp-on marker through the lead-out is allowed. Trimming moves strictly between the lead-in and the lead-out is allowed.

## Setup sheet (stream F)
For every operation using Wear or Inverse wear, the sheet states which way a **positive** D wear value moves the wall in that mode. For example, with Wear on an outside contour, +D leaves the part bigger; with Inverse wear, the opposite. That way the operator does not double the sign (Vera, plan check).

## What Post does with a Control operation (George, 2026-12-06: "it should check as if it is using computer")
A Control program is checked exactly as if it were Computer comp: on the tool-centre path the control will make with the nominal tool radius. Then it posts.
- A Control toolpath's `moves` are that **nominal tool-centre path**, the same path Computer would make, so simulation, gouge checks, the setup sheet and previews read it unchanged and check it fully.
- The profile the post writes for Control comes in `Toolpath.control_profile: Option<Vec<Move>>` (serde default): the same moves, markers and leads one for one, with each compensated move's `to` (and an arc's centre) on the part profile plus radial stock. Stream C makes both from the exact offset it already computes for the offsettable check. Every reader except the post ignores it.
- The post, for Control, checks that `control_profile` matches `moves` move for move (same kinds and markers; the point before the lead-in and the lead-out's end are the same point in both, since comp is off there; every point from the lead-in's end to the lead-out's start is exactly R from its centre-path point, on the side away from the marked side), then posts `control_profile`. A mismatch is refused. That way the program that runs is the one that was checked.
- Sim and gouge checks no longer refuse Control.
- Rules (Ida, Vera): `control_profile` is `Some` only when the operation's compensation is Control. It then has exactly the count, kinds and markers of `moves`, one for one, and the post refuses a mismatch, naming the operation. doc checks the same on load. Every `Toolpath` literal in the merged crates gets the field in the contract PR.

## Forms (stream G)
"Compensation: Computer / Wear / Inverse wear / Control" on contour and pocket finishing forms only. Computer is the default (George). A choice the post can't yet post is shown greyed out with its reason.

## Tests (hand-derived)
- Post: a square outside contour with Wear, which posts `G01 G41 D1 X Y` on the lead-in and `G01 G40` on the lead-out. Inverse wear gives G42. Control gives the profile path. There is one test for each refusal above. Metric output and DWO side-face cases are also covered.
- Sim: Wear and Control toolpaths give the same result as Computer (their `moves` are the centre path).
- Post: a Control `control_profile` that doesn't match its `moves` is refused.
- Edit: a trim that would split a span is refused, and deleting a whole span works.

## Order
1. This plan goes to Vera.
2. The cam-model contract PR, with the arm in every merged crate.
3. The post PR (B), which lifts the refusals.
4. The strategy PR (C) and the sim/edit refusals (E and the editing thread).
5. The form choice (G) is enabled once the post and the strategy both land.

## Open
- Setting 58 (FANUC/YASNAC) and Setting 40 (radius/diameter) per machine: ProShop issue #16. The post assumes FANUC behaviour, and D in the units Setting 40 says. Neither changes the program text, only what the operator types into D.
- Mazak: comp follows when the Mazak post is built.
