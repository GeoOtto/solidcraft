# Plan - Stock to a solid body (2026-12-06)

Owner: Sim Simone (stream E). Gate: Verify Vera checks this plan, then the PR.

## The ask

George (2026-12-06): "I'd also like to be able to turn stock into a step or solid model, which is not something you can do in Fusion. You can only turn it into an STL, which you can kind of make work, but it also comes in at a weird size and everything."

So: the in-process stock after any operation or setup becomes a real solid body in the design. The design's own STEP export (`file.export`, `bodies`) then writes it at the right size, in the design's units and in the right place.

## What already exists

- cam-sim `process::run` gives the stock before and after every operation (a Z-dexel grid in its setup's frame, `ProcessStock`). `DexelStock::mesh()` is a display mesh only: boxes per column, with T-junctions, not closed and not shared.
- The design already turns a closed mesh into a solid: `mesh.convert`. With `method: reconstruct` it paints the mesh into faces and fits each a plane, cylinder, cone, sphere or torus, and leaves the rest as facets. `mesh.reduce` thins a mesh over the triangle limit.
- `file.export` with `format: step, bodies: [...]` writes chosen bodies.

So the new work is a **closed, watertight mesh of the dexel stock in design coordinates**, plus one command that puts it in the design as a mesh body and converts it with the existing `mesh.convert`. No new kernel code. This also meets the mesh-decisions rule: the stock's shape comes from the simulation and becomes a body through the same sanctioned conversion as any imported STL. It is a snapshot for export and reference, so nothing in CAM decides anything from it.

## From dexels to a closed mesh

`DexelStock::solid_mesh(&self) -> Result<StockMesh, SimError>`, in the stock's frame. `process` maps it to design coordinates, as `mesh()` already is.

- Build on a lattice: one vertex per corner of each cell at each Z where an interval starts or ends. Each column's intervals become prisms over its cell, and faces shared with a neighbour column of the same height are dropped.
- Side walls between neighbours of different heights are split at every Z the neighbour uses, so there are no T-junctions: a closed 2-manifold, every edge used by exactly two triangles.
- Coplanar runs are merged before triangulating (whole flat floors and tops become a few big polygons), so a faced plate is a handful of faces, not a million.
- Tests check that it is closed and manifold (every edge twice, consistent orientation), that the volume equals `volume()` exactly, and that the bounds equal the stock's.

## Accuracy, said plainly on the command

- **Tops and floors: exact.** A dexel stores each Z exactly; a flat tool's floor is exact to the cut.
- **Walls: within half a cell across**, because columns are sampled at cell centres. At the display cell (default 0.25 mm) the walls are stair-stepped.
- For export the command re-runs the stock at a **finer cell, 0.05 mm by default** (the `cell` option, refused below 0.01 mm). `mesh.convert` reconstruct then fits straight walls and round bores as true planes and cylinders through the steps. A least-squares fit through ±0.025 mm steps lands well inside that. Steps it cannot fit (3D surfaces, scallops) stay as small flat facets: the shape of the stock, a little faceted.
- The work is bounded: `MAX_COLUMNS` (4 M columns) and the mesh-convert triangle limit. Over either, the command refuses by name and says which cell would fit (for example, "this stock at 0.05 mm is 9 M columns; 0.08 mm fits"). Runs are cancellable and off the window thread.
- Triangle budget: `mesh.convert` reconstruct takes up to the kernel's mesh limit, but fitting time grows with the count. The command caps the stock mesh at 500 k triangles (a constant, to be set from a timing on a real plate during the build) and refuses above it with the coarser cell that fits.
- Building it watertight while merging: every face is an axis-aligned rectangle (greedy-merged runs of tops, bottoms and walls). Each one is triangulated as a fan from its centre over its corners plus every other face's vertex lying on its edges, so neighbours share their edges exactly. A solid that touches itself along an edge (two blocks meeting diagonally) gives an edge of four triangles; the command then converts with `repair: true`, which leaves such edges with two.
- Undercuts left after a flip (several intervals in one column) are handled the same way, because each interval is its own prism.
- Slanted walls on a tilted (3+2) setup are stair-stepped in that setup's own frame. They come out faceted, still within half a cell.

## The command

`cam.stock.to_body { setup, operation?, cell?, name? }`:
- the stock after `operation`, or after the whole setup when it is left out;
- `name` defaults to "Stock after OP10 Pocket1" (or "Stock after OP10").

It adds the mesh body and its `mesh.convert` (reconstruct, tolerance = cell) as timeline features in the active component, so the result is an ordinary solid body. It is a **snapshot**: it does not follow later toolpath edits. Running it again makes a new one, and its hover help says so. The body is in design coordinates, so it sits on the part, and its units are the design's (inch for the shop). STEP export then writes the right size.

Screens (workspace thread, after this lands):
- right-click a setup or an operation, then **Stock to solid body**;
- the same menu has **Export stock as STEP…**, which runs the command and then `file.export` of that body (step, bodies) to a chosen file.
- Hover help in plain words: "Makes the material left after this operation into a solid you can export as STEP. Floors and tops are exact; walls are within 0.03 mm."

## Tests (each built to trip)

- A faced and pocketed plate. The body's volume matches the dexel volume within the conversion tolerance. A 10 mm round pocket comes back as one cylinder of radius 5 ± 0.03, and the floor as a plane at its exact Z.
- STEP round trip: export the body, read it back with the design's own STEP import, and the bounding box equals the stock's in the design's units (inch). This catches the "weird size" George saw with Fusion's STL.
- A stock left with an undercut after a flipped setup gives a closed body, and its volume matches.
- A too-fine cell over the limit is refused with the cell that fits. Cancel stops it.

## Not in this plan

- Exact walls from tri-dexels or from boolean sweeps of 2.5D toolpaths. That is a later option if the 0.05 mm walls are not good enough. Ask George once he has used it.

## Vera's conditions (OK TO BUILD at dcf3222c)

### 1. The body is never smaller than the real stock (her option a)

A fitted wall can sit up to half a cell inside the real material, and if someone later picks the body as a stock, a fixture's shape or a part, a stock that is too small means a rapid into material. So the body is made from a **Conservative** stock run with its own erosion, sized so the converted body provably contains the true material:

- Erosion `e = √2·cell/2 + t + 1e-6`, with `t` the conversion tolerance (= cell).
  - A true-material point p lies in a cell whose column centre is at most `√2·cell/2` from p across, and its Z is exact.
  - The Conservative tool is shrunk by `e`, so it leaves every point within `e` of material it did not reach in the true run. So p's column holds p's Z, and the stair mesh holds the true material grown by `e − √2·cell/2 = t + 1e-6`.
  - `mesh.convert` keeps fitted faces within `t` of the mesh, so the fitted body still holds the true material.
  - The build checks the "within `t`" claim against `mesh.convert`'s code and states it in the doc. If the fitter's bound is looser, `e` takes that bound.
- Test: sample points on the true stock's surface (the analytic stock a known toolpath leaves), each moved 1e-4 inward, and check every one classifies inside the converted body. The same test fails with `e` set to 0.
- What it costs: walls stand up to about `e + cell/2 + t` outside the real material, about 0.16 mm at the 0.05 mm export cell. Tops and floors are as exact as before on flat tools. Under the Conservative erosion a floor cut by a flat tool sits up to `e` high, never low.
- Hover: "Makes the material left after this operation into a solid you can export as STEP. It is never smaller than the real stock, and at most about 0.2 mm bigger."

### 2. Frame tests

- A stock from a tilted 3+2 setup lands in design coordinates. Its body's bounds equal the stock's own corners mapped through the setup frame (Conservative growth allowed, one-sided).
- The same for a FromSetup chain with a saw cut (#148): the body ends at the cut, on the kept side, in design coordinates.

### 3. Size, refused before building

- Before any mesh is built, estimate the triangle count from the surface columns: count each column top or bottom that differs from a neighbour's (each one gives at least one rectangle edge), plus the merged runs.
- Over the cap: refuse, naming the cell that fits (the estimate scales with 1/cell for walls and 1/cell² for 3D-finished areas, so solve the cell from the estimate).
- Cap: 200 k triangles (lowered from 500 k so the saved file stays reasonable). A mesh body is stored at about 50 bytes a triangle, so at most about 10 MB in the design.
- During the build, look for a way to keep only the converted solid: a feature that holds a B-rep on its own, like an imported STEP body. If there is one, the mesh is not saved at all. The PR says plainly which was done and how much the saved file grows on the test plate.
