# Plan - 3D surface groups (2026-12-06)

Asked by George (2026-12-06): in 3D work he keeps the tool off some surfaces, and adds helper surfaces (caps over holes and pockets) for it to ride over. The settings are `SurfaceGroup { faces, role: Cut | Avoid | Ride }` on every 3D arm (`cam-model`, PR #48; INTERFACES, 2026-12-06). This plan says how the cam-surface core honours them. It is built as PR 3 of the 3D work, before the strategies ship, so every strategy gets it. Reviewer: Verify Vera.

## Meaning
- **Cut** `{ radial_stock_to_leave, axial_stock_to_leave }`: these faces are machined, with their own stock in place of `passes`'.
- **Avoid** `{ clearance }`: these faces are not machined. The whole tool, holder included, stays at least `clearance` off them, and they leave the target area (for example, a `Faces` boundary's silhouette).
- **Ride** `{ offset }`: helper faces from any design body that isn't one of the part bodies. The tool treats them as solid, `offset` above them, and never cuts them. A cap over a hole keeps the tool from dropping in.
- Part faces in no group follow `faces` and `passes`, as before.
- **Adding a group can only lift the tool, never lower it**: Avoid and Ride only add offset or obstacles. Cut with less stock than `passes` lowers the tool on those faces alone, which is what was asked.

## How the core does it
- `Part3d::read` takes the part bodies and the helper bodies, each face tagged with its group (an index into a small table of offsets). Helper faces are read the same way: exact patches and trims, unreadable means a safe box.
- One `Stack` per group offset. Today's `Stack::of(tool, stock)` already grows the flutes by a stock in every direction (exact for equal radial and axial). For radial ≠ axial, the flutes are widened by the radial value and lowered by the axial value. That shape contains the true offset shape, so the tool never leaves less than either value. On slopes it may leave up to the larger value, and the plan's tests measure that.
- `search::drop`, `fits` and `check_move` bound and test each patch with its own group's stack. The holder and shank pieces take the Avoid clearance too (they keep `clearance` off avoided faces), and otherwise as today.
- 3+2: groups are read through the same frame, so a tilted work plane changes nothing.
- Findings: a pass held up by a Ride face is not `Unreached` (it was asked for). A height set by a holder near an Avoid face is `HolderLimited`, as today.

## Proof (tests)
- A cap over a hole (Ride, offset 0): a ball over the hole stays at the cap's height, and without the cap it drops in.
- Avoid with clearance 1 on a flat face: the drop is 1 higher. Beside an avoided wall, the tool's side stays at least 1 off it, checked densely along a followed line.
- Cut with radial 0.5 and axial 0.2: 0.2 above a flat, the side 0.5 off a vertical wall, and on a 45° face never less than either.
- Never lower: on the sphere and the cavity, drops with Avoid or Ride groups are never below the drops without them (dense grids).
- 3+2: the cap test again in a 30° work plane.

## PR order (the 3D thread)
1 core (#44, approved), 2 settings (#48, with surface groups), **3 surface groups in the core**, 4 parallel finishing (built), 5 smoothing (plan approved), 6 3D adaptive (when the 2.5D thread's `clear_level` lands), then rest roughing, contour, steep and shallow, scallop, pencil.
