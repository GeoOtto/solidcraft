# Setup form in George's order (plan, 2026-12-06)

George (2026-12-06): "select the model, then the stock, then the fixture, then the orientation, and then the origin" ... "and then the work offset". He also asked to pick which way X (or Y) points.

Survey facts (Fusion usage survey, section 3): the WCS origin is a selected point 66% of the time; G54 71%, G55 23%. Second setups mostly start from the first one's result (FromSetup is now the default on a later setup, PR #56).

## The form, top to bottom

Name and OP number stay on top (one line each). Then six numbered sections, each one closed fold with a one-line summary when it already has a value, so the form stays short:

1. **Model**: the part bodies, one tick box per body (default: the visible bodies that are not fixtures, as the engine does now). Sends `part_bodies`.
2. **Stock**: the stock section as built in #49 (box / cylinder / tube / body / from setup; around the part or fixed size; dovetail).
3. **Fixture**: the fixtures thread's `workholding_section` (branch cam-fixture-app, not on cam yet). Until it lands, the slot is not drawn. One call from `setup_form`, nothing else of theirs in my file.
4. **Orientation**: "Tool axis (Z) points along" and "X points along": each a list of the six model directions (+X, -X, +Y, -Y, +Z, -Z); X lists only the four square to Z. Default +Z / +X (today's behaviour). Later, once #60 (cam.work_plane) is on cam: "From a flat face" for Z and "Along a straight edge" for X, reusing that thread's picks. Sends `wcs.z_axis`, `wcs.x_axis`.
5. **Origin**: one list:
   - Stock box point: a 3x3 grid of buttons for X/Y (left, centre, right by front, centre, back) plus Top / Centre / Bottom for Z. Which point a new setup starts on is George's call (asked on a card 2026-12-06); until he answers, top of stock, front-left corner.
   - Model box point: the same grid on the part bodies' exact box.
   - Selected point: click an edge near the corner wanted, or a round edge for its centre, then "Use selected edge".
   - Model origin: the design's 0,0,0.
   Sends `wcs.origin_at` (new, below).
6. **Work offset**: G54 by default (71% of setups); typed G55 or G154 P1-P99 still work.

## Engine (cam.setup.create / update, my file crates/engine/src/cmd/manufacture.rs)

New optional `wcs.origin_at`, resolved after the axes and the stock are known, and stored as the plain `wcs.origin` (the model's authoritative value, as Setup.stock is):

- `{"at": "stock"|"model", "x": "min"|"mid"|"max", "y": ..., "z": ...}`: the point of the box in the new WCS axes. Stock box: Box min/max, Cylinder/Tube their bounding box, Body the body's exact bounds, FromSetup the earlier setup's stock box carried through its own WCS (depth limited, refused with a reason on a loop). Model box: part_bounds. After the origin moves, the stock (in WCS coordinates) is shifted by the same amount so it stays where it was in the design.
- `{"at": "point", "geometry": "<body>::<vertex or edge name>", "near"?: [x,y,z]}`: a vertex; a round edge's centre; or a straight edge's end nearer `near` (where it was clicked: the selection has no vertices, so a corner is picked by clicking an edge near it). Through naming::vertex_names / edge_names and exact geometry only (no mesh).
- `{"at": "design"}`: the design origin.
- Bad or unknown value: a refusal naming the field, never a crash (hostile_params test).

When the stock is sized around the part (stock_rule), Update Stock keeps the origin rule only if it is saved: that needs a descriptive field (`Wcs.origin_rule`, like `Setup.stock_rule`) in cam-model, which is the integrator's. Until then an edit shows "Origin: as set" and Update Stock moves the stock but not the origin; the form says so. Ask Ida for the field in a small PR like #42.

## Tests

- engine: each origin_at form lands the origin where expected on a 40x30x20 box (stock top front-left = known point), axes -Z/+Y, the stock shifted so its design position is unchanged; FromSetup through two setups; a vertex ref; hostile values refused.
- UI: the form draws the sections in order; a tick removed from Model sends part_bodies without it; Orientation's X list never offers a direction parallel to Z; the origin grid sends origin_at; a later setup's offset defaults to the next free one.

## Machine template plan (integrator's ask)

Separate file, cam-plan/machine-templates.md, written with the fixtures thread after this lands: per machine (UMC-500 A-F, UMC-750 A-G, VF-2SS B-D, EZ16x, SMM2) a saved setup recipe = machine, stock rule, fixture, orientation, origin rule, offset, plus probe ops; "New setup from template" fills this same form.

## Vera's points (review of #76, 2026-12-06), taken into the build

- A stock point on a stock from an earlier setup is refused by name ("no box to put zero on yet") until simulation hands on the in-process stock: OP1 may have faced the top off, so that box's top is air. The form puts zero on the part's box at the same corner instead, which is also what a later setup gets by default.
- Changing a setup's axes (or origin) keeps its stock where it is in the design: a box is re-expressed (its tenon keeps its direction), a cylinder or tube only while its axis stays along Z, otherwise refused with "size the stock again".
- Work offset default: G54 (one choice, not the next free one).
