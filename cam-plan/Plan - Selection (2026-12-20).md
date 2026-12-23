# Plan - Selection: simple, easy and clear (2026-12-20)

Owner: Fern (op forms). Reviewers: Verify Vera (engine helpers, contracts), Bench Ben (UI). George's focus for the usability phase (12-19 and 12-20, via Iggy): picking what to cut must be simple, easy and clear. Rule kept throughout: no form box opens blank (George, 2026-12-17).

This plan follows `Plan - Simple picking (2026-12-19).md` (branch cam-plan-picking, Vera OK with 8 points). That round is built: #501 (why a click was not taken) and #551 (wall click = loop, floor left out, hover preview, blank defaults).

## What George sees when it is done

1. **One click on a wall picks its whole loop**, all the way round, through tangent walls and rounds. A contour follows the wall's bottom edge; a chamfer, or a wall that overhangs, follows its top edge. *(Built, #551.)*
2. **A floor clicked where walls are wanted is left out**, and the form says so in shop words: "That's a floor: click a wall or an edge of what to cut." Undersides, steep slopes and walls that sit on two loops each get their own line. *(Built, #501 + #551.)*
3. **Two slots clicked give two loops**, one per slot, never one merged loop, never a loop twice. *(Built, #551.)*
4. **An edge click follows the chain.** On an open profile (a slot open at the part's side, a boss that runs into a wall, a trace along a fillet), one click takes every edge that joins smoothly to the clicked one, up to a sharp corner, a fork or the end. Closed loops stay as today. Alt-click (or the Single edges switch) still takes one edge. *(Step 1.)*
5. **Pick by color works on every operation.** Clicking a color swatch on a contour or chamfer picks the loops of that color's walls, the same as clicking each wall; on a pocket, its floors; on a drill, its holes. Click the swatch again to take them out. *(Step 2.)*
6. **The "what's picked" list reads like the shop talks.** One row per thing picked, with where it is:
   - "Loop 1: 6 edges at Z -.250", "Chain 2: 3 edges", "Floor 1 at Z -.500", "Hole 1: Ø.250", "Hole 1 (top edge)".
   - A line on top counts them: "3 loops, 2 holes".
   - Each row has its X to take it out; hovering a row lights only that row on the model; Clear empties the list. *(Rows, X, hover and Clear exist; the Z words and the count line are Step 3.)*
7. **Hover shows what a click will do before the click.** What a click would add lights in the pick color; what a click would take out (it is already picked) lights dimmed, so "click again to take it out" is visible. *(Add-preview built, #551; the take-out look is Step 3.)*

## Steps

### Step 1. Edge chains (engine + form)
- Engine `manufacture_plane::edge_chain(st, s, setup, plane, body, edge, level: bool) -> Vec<usize>`:
  - From the clicked edge, walk both ways through shared vertices. Take the next edge when exactly one other edge of the part meets there **smoothly**: its tangent at the vertex within `CHAIN_TANGENT` (0.5°) of the current edge's, read from the exact curves (kernel tangents at the edge ends), never from mesh points.
  - Stop at a sharp corner, a fork (two smooth ways on) or a free end, or on coming back round to the first edge (a closed chain).
  - With `level` (contour, slot, 2D chamfer), every edge taken must be level in the op's frame (`edge_is_level`); a non-level neighbor ends the chain there.
  - Trace walks without `level`: its chains may climb.
- `edge_loop` keeps priority: when the clicked edge lies on a whole level face loop, that loop is taken (today's behaviour). Otherwise `edge_chain`.
- Vera's follow-up from #551, in the same step: `wall_click` reads each edge's height range exactly (from the exact curve, not sampled points), and gives `EdgeNotLevel` when a non-level edge reaches below the lowest level edge (above the highest, for the top). A side edge that only touches that height at its end is not counted.
- Form: chain rows "Chain {n} ({count} edges)"; the hover preview shows the chain.
- Tests (engine): an open slot's floor-side edges chain from one click and stop at the part's outline corners; a fillet between two walls chains across; a fork stops the chain; a trace chain climbs a ramp. (UI): one click on an open slot edge gives the chain row; a second click takes it out.

### Step 2. Color picks on every operation (form only)
- `pick_colour` runs each face of the color through the same `expand_click` as a click: walls give loops (deduped by edge set), floors give floors, hole walls give holes. Faces the operation can't use are left out and counted in the note ("4 faces of that color are floors: left out").
- Tests: a colored pocket's walls give one loop on a contour; the same color on a pocket gives its floor; a second swatch click takes all of them out.

### Step 3. The list and the hover, in shop words (form only)
- Rows gain where they are: a level loop or floor gives its Z in the op's frame (the height of its edges or face, exact); holes keep Ø. Count line on top of the list.
- Hover: what is already picked shows dimmed under the pointer, so a click that would take it out reads as such.
- Tests: row words for a loop, a floor and a hole; the count line; the hover marks an already-picked loop as "would take out".

## Rules kept
- Exact geometry for every decision (walls, levels, tangency, heights); meshes only draw.
- No new command and no model change: clicks still go through the session selection and are cleared after each; the saved picks are the same edge/face/hole references as today.
- George's go-through rule: nothing refuses an operation; a pick that can't be used says why, in shop words, US spelling, all 8 languages.
- No blank boxes: any new box opens with the value it stands for.

## Delivery
Each step is one PR into `cam` (stacked while the one below waits for review) with a Preview copy on staging for George to try. Engine tests run on Bill's PC (the cloud engine test build is too long).
