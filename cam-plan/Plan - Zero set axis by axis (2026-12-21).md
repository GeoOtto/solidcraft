# Plan: set the setup's zero one axis at a time

Owner: Workspace Wren (stream G). Gate: Verify Vera checks this plan and then each PR. It extends "Plan - Zero from picks on part, stock and fixture (2026-12-07)" (PR #276, with Vera's rulings in review 6230655016) and its contract (#277, merged). Every ruling there still holds unless this plan says otherwise.

## Why (George, 2026-12-21)
> "something i would like to be able to do when selecting the origin is to click somewhere for x and y to be and then set z to bottom of stock or model or whatever i need. i could also see it being useful to click for just one axis and select front and bottom for the other two."

The setup form can do each of these alone, but not mixed:
- A stock-box point or a part-box point (`Origin::Stock([x,y,z])` / `Origin::Model([x,y,z])`). Each axis already has its own low, middle or high, but all three come from the same box.
- One clicked corner or round edge (`Origin::Picked`), which sets all three axes.
- The pick list (#302, not merged yet). It can mix planes, lines and points, but a corner or hole centre always sets all three axes. Nothing in it means "the bottom of the stock".

## What George gets
The Zero part of the setup form shows three rows, one per setup axis, each saying in words where that axis's zero comes from:

| Row | Choices |
|---|---|
| X | Stock: left / center / right · Part: left / center / right · Clicked spot · Picked face or edge |
| Y | Stock: front / center / back · Part: front / center / back · Clicked spot · Picked face or edge |
| Z | Stock: bottom / middle / top · Part: bottom / middle / top · Clicked spot · Picked face or edge |

- **Click a spot**: a button, ticked for X and Y by default. The axes can be ticked or unticked. The next click sets every ticked axis from that one spot. It snaps the way the origin pick snaps now: a corner, the center of a round edge (a hole or boss), the end of an edge; failing those, the point clicked on a face. For example: "X, Y: center of the hole on Part 1", then Z from the dropdown, "Z: bottom of stock".
- **Click a face or edge for one axis**: a flat face or straight edge square to one setup axis (within 0.5°) sets that axis. For example, "Y: front face of the part" and "Z: bottom face of the part". A face that is square to no axis is refused, in words.
- The zero marker moves as each row changes. A new setup starts as today: Stock left, front, top.
- The library-fixture picks and the "Zero on this vise" datums from the earlier plan fit into the same rows. A vise's fixed jaw face is just a face pick for Y.

## Contract (cam-model, Vera)
Everything is stored as zero picks (`Setup.zero_from`). `Wcs.origin` stays the stored truth, and the rulings on moved picks, Post and keys stay as they are.

1. `ZeroPick` gains `axes: Option<Vec<SetupAxis>>` (serde default `None` = the pick pins everything its geometry can). With `axes`, the pick pins only those setup axes:
   - a point pins each listed axis: one plane per axis, through the point, square to that setup axis;
   - a plane must be square to the listed axis (0.5°, as ruling 3), else the pick is refused;
   - a line square to the listed axis pins it as a plane through the line; a line along the axis is refused.
2. New pick sources, each pinning one axis:
   - `ZeroPick::StockBox { axis, side: Min|Mid|Max }`: the stock's exact box in the setup axes. It follows ruling 4: refused on a carried in-process stock, unless Vera rules that the Conservative box may be used for Z bottom/top. That is question A.
   - `ZeroPick::PartBox { axis, side }`: the exact box of the part bodies (the same box `Origin::Model` uses now).
3. `ZeroGeometry::OnFace { name, at }`: a spot clicked on a face with no corner or center to snap to. `at` is the design point. On a re-solve it must still lie on the face (within the length tolerance), or the pick is unresolved and gives `ZeroPicksMoved`.
4. The solver is unchanged: every pick becomes `ZeroRule`s (planes here). It solves in list order, so the earliest picks decide; later ones are checked, never averaged. Each axis must be pinned exactly once. Two rows setting the same axis can't be made from the form. When they come from the API they are checked like any other extra pick (agree or clash).
5. Box picks name a setup axis, so they depend on the setup's orientation. Turning the setup's axes re-solves them. A changed point raises `ZeroPicksMoved`, the same as any other moved pick; a box pick never moves the zero silently.

## Engine (stream G)
- `manufacture_zero.rs` resolves the new picks: the stock box from the setup's exact stock, the part box from `Origin::Model`'s existing exact box, and `OnFace` via the face's exact point test.
- `cam.setup.create/update` keep taking `origin_at: picks`. `Origin::Stock`/`Model` are still sent as they are today (they are three box picks in one), so saved setups and the API don't change.
- The words for each row come from the engine (`lines`), so the sheet and the form say the same thing.

## UI (stream G, Ben)
- `manufacture_setup.rs`: an `AxisFrom` per row (`StockBox(side)`, `PartBox(side)`, `Pick(ZeroPick)`) and the click-a-spot button with its axis ticks. The form sends `picks` when any row is a pick, and `Stock`/`Model` when all three rows come from the same box.
- The zero pick list (#302) becomes these three rows, plus any extra picks.
- Hover: shows the spot or face that would be taken, and which axes it would set.
- Tests: UI scenario "click a hole for X/Y, Z = stock bottom" gives the hole center's X, Y and the stock's bottom Z. An engine test does the same with a turned setup. A solver test covers a point limited to [X, Y] plus a Z box pick.

## Order of work
1. This plan (Vera).
2. Sync the zero-pick UI (#275 setup fold, #302 pick list, #315 template zero) onto cam-upstream-0.67. They predate it.
3. Contract PR: `axes`, `StockBox`, `PartBox`, `OnFace`, and solver tests (Vera).
4. Engine PR: resolve, words, re-solve on a turned setup (Vera; Bill runs the engine tests).
5. UI PR: axis rows and click-a-spot (Ben/Vera), with an inch Preview for George.

## Questions
- A (Vera): Z from "stock bottom" on a setup whose stock is carried from an earlier one. Refuse (ruling 4), or use the Conservative box? Bottom is the side the superset rule never trusts, so I lean towards refusing, with words: "pick the part's bottom face instead".
- B (George, only if Vera wants it): should "stock bottom" on a vise job mean the stock's bottom, or the top of the parallels it sits on? They are the same place, so I'm assuming no question is needed.
