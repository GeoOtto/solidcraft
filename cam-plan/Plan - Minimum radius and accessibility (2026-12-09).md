# Plan - Minimum radius and accessibility in Manufacture (2026-12-09)

George's ask (2026-12-09): "I'd like to add minimum radius analysis and accessibility analysis",
then "I want the minimum radius to just tell me the size the minimum is" and "Fusion makes you
type numbers in to see if it is smaller or bigger". So: no threshold box. The answer is a number.

## What upstream already has (cam branch 62eca5c6)

- `inspect.accessibility` (Inspect tab): a view analysis, GPU depth map seen from a direction
  (`ui-egui/src/access.rs`), faces coloured reachable / blocked, legend, a direction picker in
  the view status. Near-instant. Default direction world +Z.
- `inspect.curvature_map`: colours by curvature against a typed radius (the thing George does
  not want for this).
- `inspect.machinability`: exact inside rounds (concave cylinders along a setup only), sharp
  inside corners (planar pairs), undercuts. No UI.
- `Body::face_principal_curvatures_at(face, point)`: exact principal curvatures, signed by the
  outward normal (negative = concave, the cutter's side).

## What we add

Both live on the MANUFACTURE ribbon, new group **INSPECT** (after DRILLING, before MANAGE),
each its own command so it can take a shortcut.

### 1. Min Radius (`cam.inspect.min_radius`, read-only, no undo step)

- Bodies: the active setup's part bodies; with no setup, the visible solid bodies.
- For every non-plane face, the smallest concave radius of curvature, from the exact surface:
  cylinders and spheres at one point (constant), every other face (cone, torus, B-spline/NURBS,
  blends) at its display-mesh positions, each evaluated exactly with
  `face_principal_curvatures_at` (the precedent is `inspect.thickness`: mesh positions only
  choose where to measure; the value is exact). Planes have none.
- A concave cylinder or cone that closes round its axis (a seam: a drilled or bored hole) is
  reported on its own line, "Smallest hole", and is not the minimum: a drill or boring bar
  makes it, not a corner of the end mill. (Our pick; easy to flip if George wants holes in.)
- Sharp inside corners along the setup's tool axis (radius 0, no end mill cuts them) are
  counted on their own line from `inspect.machinability`'s corners, run with the setup's Z only.
- Result card (where op forms open): the minimum in the shop unit, big, as a radius and as
  the largest end mill diameter that fits (2 x R); "on N faces" with **Show** (selects them in
  the view); then the next few sizes (radius, face count, Show each); smallest hole; sharp
  corners with Show. No boxes to type in. Re-runs when the part changes while the card is open.
- Output schema: `{ bodies, minimum: {radius_mm, faces:[{body, face}]}|null, sizes:[...],
  smallest_hole: {...}|null, sharp_corners: [{body, edge, at}], unchecked: [{body, face, why}] }`.
- Speed: closed forms for the common faces; a NURBS face costs one exact evaluation per mesh
  position (microseconds each). Target under 0.2 s on George's 3D plates; measured and written
  in the PR.

### 2. Accessibility (`cam.inspect.accessibility`)

- Turns on upstream's Accessibility analysis with the direction = the active setup's tool axis
  (its WCS Z, in design coordinates); no setup: +Z. Same GPU map, same legend, same status
  direction picker, Esc/the button again turns it off. Nothing new to compute.
- The button shows pressed while it is on (like the Inspect tab's).
- Later, only if George wants it: "reachable with this tool" (the depth map grown by a tool
  radius and holder) as a second, advanced button.

## Who touches what

- Engine: new `crates/engine/src/cmd/manufacture_inspect.rs` (+ `_tests.rs`), schema file,
  registered beside the other `cam.*` commands. No new crate.
- UI: new `crates/ui-egui/src/manufacture_inspect.rs` (the result card). One `Section` line in
  `workspace.rs` (Wren's file) and RIBBON_LABELS entries; icons of our own in `assets/` with
  ATTRIBUTION rows.
- Text in `assets/locales/pending/cam-inspect-analysis.json`, US spelling, hover help on both
  buttons and every row of the card.

## Tests (analytic expectations)

- Block with a pocket: corner radius 3 mm, floor fillet 1 mm -> minimum 1 mm on the fillet
  faces; next size 3 mm (the pocket's vertical corners).
- Same block with a 2 mm drilled hole -> smallest hole 1 mm, minimum unchanged.
- Plain box -> no minimum ("No inside radii").
- A concave sphere (ball pocket R5) -> 5 mm. Torus fillet R20 r2 -> 2 mm.
- Accessibility: command sets `SurfaceAnalysis::Access { dir }` to the setup's WCS Z (a setup
  tilted to -X reads [-1,0,0]); no setup -> +Z.
- Hostile params (unknown setup id, hidden bodies) never panic.
