# Plan: steep and shallow finishing (2026-12-06)

Owner: Build 3D milling toolpaths thread. Reviewer: Verify Vera. Crates: `crates/cam-surface` (new `steep.rs`, `contour.rs`), `crates/engine` (`cmd/manufacture_surface.rs`, the `SteepShallow3d` arm).

## Why

The Fusion survey puts Steep and Shallow as the shop's main 3D finisher:
- 276 operations in 21 documents (32% of documents).
- 83% tilted (3+2).
- Cusp-height stepover on 83%, contact-only on 92%.
- Tolerance 0.0004 in on 97%.
- Stock to leave 0.004/0.004 in on about half (semi-finish), then a zero pass.
- Full retraction on 80%.

The contract (`Strategy::SteepShallow3d`, PR #48) holds `slope` (radians from flat), `passes.stepdown` for the steep passes, `passes.stepover` for the shallow ones, tolerance, boundary, surface groups and direction.

## What is built

**1. Splitting the area into steep and shallow.** The split only decides which kind of pass goes where. Every move is still proved clear by the existing checks, so a wrong split costs finish quality, never safety.
- The slope is read from the tip-height function `D(x, y)` (the exact drop). For a ball and a bull the slope of `D` at a point equals the face's slope at the contact.
- The boundary area is cut into a quadtree of square cells, as `waterline::level` already does. Each cell's slope comes from the exact drops at its corners: the largest `|D(a) − D(b)| / |a − b|` over its edges and diagonals.
- A cell is **shallow** when that slope is at most `tan(slope)`. Cells are halved down to the cell size where corners disagree.
- `S` = the shallow cells' outline (lines along the cells, then the existing `outline::fit_band` arc fit).
- `T` = boundary minus `S`, taken by a kernel region boolean.
- `S ∪ T` is the whole boundary by construction, whatever the slopes read. **That is the coverage argument.**
- Each side is grown by the overlap `o` (default `max(stepover, 2 cells)`) and clipped to the boundary, so the passes of the two kinds meet with overlap.

**2. Steep passes: exact contours.** At each height `z` from the top of `T` down to its bottom, `stepdown` apart:
- **Rough loop.** `waterline::level` gives loops inside `{D ≤ z}` (within a cell's diagonal of the true edge).
- **Refine.** Each loop point is pushed outward along the loop's normal by bisection on `search::fits(x, y, z)` until it is clear at `p` and not clear at `p + tol·n`. Each point is then within `tol` of the exact contour and never into the part.
- **Prove each move.** Every move between neighbours is proved with `check_move` at constant `z`. A move that fails gets its midpoint refined and is tried again, down to a depth limit. A stretch that still can't be proved is bridged up and over as `path::follow` does, with an `Unreached` finding there.
- **Clip.** The loop is cut to `T ⊕ o`. The pieces are kept in order, open or closed.
- **Contact only (the shop's 92%).** A contour point touches the part by construction. A stretch where the drop is set by the floor or the stock edge, not a face, is left out.
- **Direction.**
  - Climb: material on the right of travel, the rule `parallel.rs` already documents.
  - Conventional: the reverse.
  - Both: alternate.
- **Stepdown from cusp height.** When a cusp height `h` is given (the contract question below), the flat spacing for a corner radius `rc` is `s = 2 sqrt(h (2 rc − h))`. The stepdown is `s · sin(slope)`, the worst case at the threshold.
  - A flat end mill (`rc = 0`) is refused for cusp height. It takes the typed stepdown.

**3. Shallow passes: the existing parallel.** `parallel::parallel` runs over `S ⊕ o` with the stepover.
- With a cusp height, the stepover is `s · cos(slope)`, so the cusp on the steepest shallow surface is still at most `h`.
- Contact only: stretches where the tip sits on the floor or nothing is under the tool are left out. The follow already knows this point by point.
- The angle is a setting (default 45°, as Fusion's parallel).

**4. Order and links.**
- Steep contours go top-down, each level nearest-first. The shallow passes follow.
- Links do a full retract to the link height above the whole part, which is what the shop uses 80% of the time. A straight lift is always clear, because the tool pieces open upward.
- Staying down between pieces is offered only where `check_move` proves the move clear. It is off by default.

**5. Stock to leave and smoothing.**
- Radial and axial stock go through `Stack` offsets, as in parallel.
- Smoothing defaults on at half the tolerance (George's pick for 3D), through `smooth::SurfaceGuard`. The strategy runs at the operation's tolerance minus the smoothing tolerance.

**6. Checks and findings.**
- Every section is verified before it is kept, as rough3d now does. A section that fails is dropped and named `Unreached`; the toolpath is never an `Err`.
- Unsettled drops are named `Unreached`.
- A holder or shank setting the height is named `HolderLimited`.
- Avoid and helper groups go through the existing region checks.
- Generation is cancellable through `Stop`.

## Contract questions (to the integrator, own PR before the engine arm)

1. `cusp: Option<f64>` on `SteepShallow3d`: when set, stepover and stepdown come from it, as the shop does 83% of the time.
2. `overlap: Option<f64>`.
3. `shallow_angle` (the parallel passes' direction, default 45°).
4. `slope` has no default yet. The threshold angle the shop usually types is not in the survey: ask the Fusion-habits thread to read it from the shop's documents before George is asked.

## Proof it is right

1. **Coverage.** On a hemisphere (R 20 on a plate), a cylinder boss and a NURBS saddle: area(`S ∪ T`) equals area(boundary) by kernel booleans, and the overlap is present along every split edge.
2. **Exact contours.** On the cylinder boss (vertical wall, ball 6), each contour point lies at `R + r` from the axis, within `tol`, and never inside it. On the hemisphere each point lies at `sqrt((R + r)² − (z + r)²)` within `tol`.
3. **Never into the part.** `verify::verify` passes on the whole toolpath for every test part and tool (ball, bull, flat). An avoided boss is kept its clearance.
4. **Cusp.** Run the toolpath through cam-sim on a 0.05 mm grid over the hemisphere. The material left above the exact sphere is at most `h + tol + cell` everywhere the tool can reach. Corners narrower than the tool are named, not counted.
5. **Contact only.** No pass stretch runs with the tip on the floor or in the air.
6. **Refusals.** A slope outside (0, π/2), a stepdown or stepover that is not positive, a cusp height with a flat end mill, and cancellation each give their named error.
7. **Time.** A release build at 0.01 mm on the hemisphere with a 6 mm ball: the time and the drop count go in the PR, targeting well under a minute after the plane bound.

## Out of scope (later PRs)

Scallop shallow passes (offset along the surface), a smooth fade between the steep and shallow passes, staying down between levels by ramping along the contour, rest-only finishing, and simultaneous 5-axis.

## Review notes (Verify Vera, 2026-12-06, OK to build)

1. Corner-sampled slopes can underestimate a ridge inside a cell. The cusp claim holds only where the cell's slope is read right, so cusp test 4 keeps its `+ cell`. `∇D` equals the face slope for any rigid tool at a smooth contact; edge contacts are excluded.
2. During contour bisection, a `fits` answer that is unsure counts as not clear. A refined point is clear by construction. "Within tol of the contour" is claimed only along that point's normal.
3. Cusp height with a flat end mill: chosen behaviour is the typed stepdown/stepover with a finding naming it, under George's rule to default to a toolpath. Tested.
4. Links cross above the setup ceiling (stock and fixtures), not just the part. Tested with a fixture taller than the part.
5. One test in a tilted work plane (hemisphere at 30°), with verify passing there.
