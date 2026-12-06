# Plan: a scallop band before the parallel passes in steep and shallow (2026-12-06)

Owner: Build 3D milling toolpaths thread. Reviewer: Verify Vera. Crates: `crates/cam-model` (one field), `crates/doc` (its check), `crates/cam-surface` (`steep.rs` shallow side, a new `band.rs`), `crates/engine` (`manufacture_surface.rs` arm). Builds on the steep-and-shallow plan (`Plan - 3D steep and shallow (2026-12-06).md`) and its settings PR #141.

## Why (George, 2026-12-06)

> "I use scallop for the shallow only because in corners it does better when you're using a tool that's a little bit too big for the corner, because it'll do multiple passes around, where if you're using a parallel it'll make little step marks. I would like for the first few passes in radiuses when you're using a shallow with a parallel to do a scallop, and then finish the main surface with a parallel, because I think a parallel looks better."

Parallel passes cross a fillet or an inside corner at whatever angle the pass direction gives. Where the tool is a little too big for the radius, every pass dips and climbs there, and the dips leave step marks. Passes that follow the edge of the shallow area wrap round the radius instead. So: the first few passes follow the edge (a scallop band), then parallel passes finish the middle.

## The setting

- `SteepShallow3d.scallop_passes: u32`, serde default 0. Saved operations read 0, which is today's toolpath: all parallel.
- `doc` refuses more than `MAX_SCALLOP_PASSES` (50).
- **Form:** one field on the shallow side, "Passes round the edges first" (George's words to be checked). Hover text: "Number of passes that follow the edge of each shallow area, wrapping round fillets and corners, before the parallel passes finish the middle. 0 = parallel only."
- **Default for a new operation:** 3, until George says his usual number. It is not in "advanced": he asked for it as the normal way.
- One `u32`, no new type. It rides in the same contract PR as #141's fields if #141 has not merged yet, else its own small PR.

## How the band is made

The shallow side today:
- `split` marks each grid cell shallow or steep from the exact drops.
- The shallow area `T` is the shallow cells, grown by the overlap and clipped to the boundary.
- The parallel lines are clipped to `T` and followed over the part (`path::follow`: exact drop at every point, every move proved).

The scallop band adds loops before those lines.

**1. Distance from the edge.** For each grid corner inside `T`, compute `d` = the flat (XY, tool-centre) distance to the nearest point outside `T`.
- Outside `T` means a steep cell, a cell outside the boundary, or the boundary loops themselves.
- It is computed exactly against the outline of the cells outside `T` (segments along cell sides) and the boundary loops' segments. It is not an estimate from a coarse grid, so `d` has no error of its own.
- Cost: an exact two-pass distance transform over the cells, with each candidate distance measured to a true segment. This is about the same cost as `split`, and it is spread over the cores the way #140 does.

**2. Loops.** Pass `k` (k = 0 … n−1) is the level set `d = e + k·w`, read by marching squares with linear interpolation along cell edges.
- `w` is the shallow stepover, the same as the parallel passes: the typed value, or `s·cos(slope)` from the cusp.
- `e` is a small start distance, half a cell, so the first loop does not run on the staircase of the cell outline.
- Interpolation error: `d` is 1-Lipschitz, so linear interpolation on a cell edge of length `c` misplaces the level set by at most `c/2` across.
- Points along a marching-squares segment inside a cell can drift up to about `c·√2/2` further, and the fit (below) adds up to `tol/2`. So with `δ = c/2 + c·√2/2 + tol/2`, each loop is drawn `w − 2δ` apart, not `w`; the true distance between neighbouring loops is then at most `w` (Verify Vera).
- The loops are then fitted with lines and arcs (take-in and leave-out both at most `tol/2`). That takes out the cell staircase, which would itself leave marks.
  - The one-sided fit MOVES (Verify Vera), it is not copied: to the lowest crate both cam-surface and cam-toolpath may depend on (checked against `xtask/src/layers.rs`; a small pure crate if neither reaches the other), re-exported from `cam_toolpath::outline`, with one set of tests.

**3. Parallel region (not by level, Verify Vera).** `P = T` minus the drawn loops grown by `w/2`: a second exact distance transform, against the kept loops' segments, marks every point of `T` farther than `w/2` from every loop.
- The parallel lines are clipped to `P` grown by the overlap `o` (and to `T`). Where the band ends early (a strip whose middle lies between two loop levels, or narrower than the band), the leftover middle gets parallel passes down it, never a gap.

**4. Order and direction.**
- In each shallow piece the loops run from the outer edge inwards, then the parallel passes.
- Climb means the uncut side (inwards, towards `P`) is on the tool's RIGHT, the rule `parallel.rs` documents (the cutter climbs with the material on its right). An outer loop then runs clockwise and a loop round an island counter-clockwise. Conventional is the reverse; Both alternates.
- Each loop is closed. It starts at the point nearest the previous pass's end and is entered as a parallel pass is: plunge feed from `plunge_from` above.

**5. Every move proved.** Every loop is followed with `path::follow`, the same as the parallel lines:
- exact drop at every point
- `check_move` on every move
- an unprovable stretch is bridged over with an `Unreached` finding
- links at `link_z`, which is above the setup ceiling (#125)

Smoothing is then the same guarded smoothing at half the tolerance. Nothing here decides height from the grid: the grid only places the passes in XY. A badly placed loop can cost finish quality, but it can never gouge.

## Coverage (no gap between band and parallel)

Take a point `p` in `T` at true distance `D` from the edge. Flat spacing is the measure, exactly as for the parallel passes, and `w` already keeps the surface spacing within the asked cusp on shallow ground (θ ≤ slope).
- **`D < e`:** `p` is in the overlap strip shared with the steep side. The steep contours cover it, as today.
- **`p` not in `P`:** by the definition of `P`, `p` is within `w/2` of a drawn loop. No argument along gradients is needed, so it holds where the band ends early or at the medial axis.
- **`p` in `P`:** `p` is within `w/2` of a parallel line. The lines are `w` apart and clipped to `P ⊕ o`, which holds all of `P`.
- The loop spacing (step 2) keeps neighbouring loops within `w` so the band itself has no ridge taller than asked; it is no longer what coverage rests on.

So every point of `T` is within `w/2` (flat) of a pass, which is the same promise as all-parallel today.

**Check after the fact (safety net):** sample the shallow cells' centres and confirm each is within `w/2 + tol` of a kept pass. A miss is an `Unreached` finding at that point and is never silent. Thin parts of `T` hold fewer than `n` loops; there the band simply ends early.

## Tests

1. **Plate with a boss and corner fillets** (ball 10 mm, fillet R4 so the tool is too big for it), `scallop_passes` 3:
   - the first three shallow passes are closed loops that wrap round the boss's base fillet, staying a fixed flat distance off it within `c + tol`;
   - the rest are straight parallel lines;
   - the coverage check finds no gap;
   - no move is closer than the asked stock (exact distance check, as the parallel tests do).
2. **`scallop_passes` 0** gives the same moves as today.
3. **Narrow shallow strip** narrower than `n·w`, with its middle between two loop levels (Vera's example, ridge at `L_k + 0.9w`): fewer loops, parallel passes down the leftover middle, the coverage check finds no gap.
4. **Tilted 30°** (3+2), loops in the work plane.
5. **Bad values:** more than 50 is refused by `doc`.
6. **Direction:** climb has the uncut side on the right on an outer loop (clockwise) and on an island loop (counter-clockwise).

## Open for George (machining words only)

- His usual number of passes round the edges. 3 until he says.
- Whether the band should also run along the outer boundary of the machined area (Fusion's scallop does), or only round fillets and steep walls. The plan does both, because the edge of `T` is both. Leaving the outer boundary out is a later option if he wants it.
