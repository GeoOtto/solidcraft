# Plan - Simple picking: loops, faces and edges (2026-12-19)

Owner: Fern (op forms). Reviewers: Vera (engine helpers), Ben (UI). George's ask (12-19, via Iggy): selection must be simple, easy and clear.

## What George asked

1. Picking one wall gives the whole loop it belongs to.
2. A floor picked where the operation wants walls is ignored.
3. Faces of two slots give two loops.
4. Picks are lit clearly, and a pick can be added or taken out without redoing the rest.

## How it works today

- Each operation wants one kind of pick (`Geometry`): edges (contour, slot, 2D chamfer, trace), floors (pocket, 2D adaptive, face), holes (drill, bore, thread mill), one face (engrave), or any faces (3D).
- An edge click on an edge-wanting operation already takes the whole level loop round the face beside it (`manufacture_plane::edge_loop`). Alt-click, or the Single edges switch, takes one edge.
- A face click on an edge-wanting operation is turned down. This is the gap George hit.
- A click adds, and a click on something already picked takes it out. Clear empties the list. Picks are lit on the model while the form is open, and hovering a row lights that row only.
- Nothing shows what a click *will* pick before the click.

## The change

1. **Wall click = loop** (contour, 2D chamfer).
   - A click on a face that runs along the tool axis takes the closed level loop that face's edge belongs to:
     - Contour takes the edge on the floor side (the wall's lowest level edge).
     - 2D chamfer takes the edge on the top side (the wall's highest level edge).
     - That edge then goes through `edge_loop`.
   - A face counts as a wall when it is a plane square to the tool axis, or a cylinder or cone round it.
   - New engine helper `manufacture_plane::wall_loop(st, s, setup, plane, body, face, top) -> Option<Vec<usize>>`. It uses exact geometry: heights from the edges' exact points, levels via `edge_is_level`.
   - Trace and slot stay edge-only. Their edges are a line to follow, not the boundary of a wall.
2. **Floor where walls are wanted.**
   - A flat face the tool looks down on is left out on edge-wanting operations.
   - The note says "That's a floor: click a wall or an edge."
   - Floors still work as before on floor-wanting operations.
3. **Two slots = two loops.**
   - Each click adds its own loop, and a loop already in is taken out.
   - Faces picked together (window or colour) give one loop each, without repeats.
4. **Clear lighting.**
   - While the pointer is over the model, the form lights what a click there would add (the whole loop, the floor, the hole), on top of what is already picked.
   - Hovering a list row still lights that row only.
   - The preview is worked out once per hovered item and kept, not every frame.

## Rules kept

- Exact geometry for every decision; meshes only draw.
- No new command. Clicks still go through the session selection, and are cleared after each one.
- George's go-through rule: nothing refuses an operation. A pick that can't be used says why, in shop words.

## Proof

- UI tests on the test plate:
  - a wall click gives the 4-edge loop;
  - a pocket wall gives the pocket outline;
  - a floor click on a contour is left out with the floor note;
  - two pocket walls give two loops;
  - a second click on one takes it out;
  - the hover preview matches what the click then picks.
- Engine tests for `wall_loop`: a side wall, a hole wall (bottom circle), and a face that is not a wall (None).

## Also in this round (George's 12-17 rule: no blank defaults)

- Contour stepdown: the full depth, worked out from top and bottom, instead of blank.
- Bore pitch: 10% of the tool diameter, shown.
- Probe and drill optional rows: show what is used.
- Dovetail tenon width: the shop default from the stock.
