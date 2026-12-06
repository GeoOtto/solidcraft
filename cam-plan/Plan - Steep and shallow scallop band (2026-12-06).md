# Plan: a scallop band before the parallel passes in steep and shallow (2026-12-06)

Owner: Build 3D milling toolpaths thread. Reviewer: Verify Vera. Crates: `crates/cam-model` (one field), `crates/doc` (its check), `crates/cam-surface` (`steep.rs` shallow side, a new `band.rs`), `crates/engine` (`manufacture_surface.rs` arm). Builds on the steep-and-shallow plan (`Plan - 3D steep and shallow (2026-12-06).md`) and its settings PR #141.

## Why (George, 2026-12-06)

> "I use scallop for the shallow only because in corners it does better when you're using a tool that's a little bit too big for the corner, because it'll do multiple passes around, where if you're using a parallel it'll make little step marks. I would like for the first few passes in radiuses when you're using a shallow with a parallel to do a scallop, and then finish the main surface with a parallel, because I think a parallel looks better."

Parallel passes cross a fillet or an inside corner at whatever angle the pass direction gives. Where the tool is a little too big for the radius, every pass dips and climbs there, and the dips leave step marks. Passes that follow the edge of the shallow area wrap round the radius instead. So: the first few passes follow the edge (a scallop band), then parallel passes finish the middle.

## The setting (George, 2026-12-06, after the first draft)

> "I think it should be determined by the environment it's in, not like a set number of passes ... Should it be a percentage of the tool size? Probably. For some reason, 30% sticks out to me, but we would have to test that."
> "I think we should prioritize fillets, chamfers, and walls. and I would like it to keep away from doing tiny little micro moves with a parallel. you will get on outside fillets sometimes."
> "if we just took the blend type toolpath with Fusion and kind of put it into the steep and shallow, like a checkbox blend, and it would do this, that would do most of the toolpath stuff that we do."

- `SteepShallow3d.edge_band: f64`, serde default 0 (saved operations: all parallel, as today), from 0 to `MAX_EDGE_BAND` 2. The band's width is `edge_band × tool diameter`; the passes in it are as many as the stepover needs to fill it (`ceil(width / (w − 2δ))`), so a bigger tool or a finer stepover sets it, not a count.
- **Form:** a "Blend" checkbox on the shallow side, off for saved operations and ON for a new one. Ticked, it sets the band to 30% of the tool; the width (as %) sits under the advanced settings. Hover text: "Finish a band along fillets, chamfers and walls with passes that follow them, then the rest with parallel passes. The band is a share of the tool's diameter."
- **30% is a starting value to test** (George's words): the band is tried at 15, 30 and 50% on the test parts below and George sees pictures before the default is fixed.
- **Blend morphing vs. edge offsets.** Fusion's Blend morphs passes between two boundary curves. That needs two curves picked and paired, and between unlike curves its passes bunch on one side and spread on the other. Passes at a constant distance from the edge (the scallop offsets here) keep an even stepover, wrap every fillet and wall the same way, and need nothing picked. The band is offset-based; it is shown to George as "Blend" because that is what he asked for in shop terms.
- One `f64`, no new type; it rides in #141.

## How the band is made

The shallow side today:
- `split` marks each grid cell shallow or steep from the exact drops.
- The shallow area `T` is the shallow cells, grown by the overlap and clipped to the boundary.
- The parallel lines are clipped to `T` and followed over the part (`path::follow`: exact drop at every point, every move proved).

The scallop band adds loops before those lines.

**1. Distance from the edge.** For each grid corner inside `T`, compute `d` = the flat (XY, tool-centre) distance to the nearest steep cell: the fillets, chamfers and walls (George: those first).
- The outer boundary of the machined area does not start a band: next to it, parallel passes run to the boundary as today.
- It is computed exactly against the outline of the steep cells only (segments along cell sides). The outer boundary does not start a band. It is not an estimate from a coarse grid, so `d` has no error of its own.
- Cost: an exact two-pass distance transform over the cells, with each candidate distance measured to a true segment. This is about the same cost as `split`, and it is spread over the cores the way #140 does.

**2. Loops.** Pass `k` (k = 0 … n−1) is the level set `d = e + k·w`, read by marching squares with linear interpolation along cell edges.
- `w` is the shallow stepover, the same as the parallel passes: the typed value, or `s·cos(slope)` from the cusp.
- `e` is a small start distance, half a cell, so the first loop does not run on the staircase of the cell outline.
- Interpolation error: `d` is 1-Lipschitz, so linear interpolation on a cell edge of length `c` misplaces the level set by at most `c/2` across.
- Points along a marching-squares segment inside a cell can drift up to about `c·√2/2` further, and the fit (below) adds up to `tol/2`. So with `δ = c/2 + c·√2/2 + tol/2`, each loop is drawn `w − 2δ` apart, not `w`; the true distance between neighbouring loops is then at most `w` (Verify Vera).
- The loops are then fitted with lines and arcs (take-in and leave-out both at most `tol/2`). That takes out the cell staircase, which would itself leave marks.
- Each loop is clipped to `T` (Verify Vera): since the boundary does not start a band, a level set can run across the outer boundary. A loop cut by the boundary becomes open runs, and each run is linked like a parallel piece (retract to `link_z`, plunge at the next run's start, every link move proved).
  - The one-sided fit MOVES (Verify Vera), it is not copied: to the lowest crate both cam-surface and cam-toolpath may depend on (checked against `xtask/src/layers.rs`; a small pure crate if neither reaches the other), re-exported from `cam_toolpath::outline`, with one set of tests.

**3. Parallel region (not by level, Verify Vera).** `P = T` minus the drawn loops grown by `w/2`: a second exact distance transform, against the kept loops' segments, marks every point of `T` farther than `w/2` from every loop.
- The parallel lines are clipped to `P` grown by the overlap `o` (and to `T`). Where the band ends early (a strip whose middle lies between two loop levels, or narrower than the band), the leftover middle gets parallel passes down it, never a gap.

**3b. No micro moves (George).** After clipping, parallel pieces shorter than `MIN_RUN = max(D/2, 2w)` are taken out one at a time, shortest first, but only where the coverage check (the exact distance transform against every kept pass) shows every point of `T` within `w/2` of a kept pass without them. A piece that is the only cover for some spot stays. A piece of `P` whose every parallel run is short (an outside-fillet sliver) is filled instead with more edge loops, continuing the band's levels inside it until the distance-to-loops test leaves nothing; the coverage argument is unchanged, since it rests on the distance to drawn passes.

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
- The band only measures from steep cells, so `P` (below) also holds the shallow ground along the outer boundary, which the parallel lines cover as today.
- **`p` not in `P`:** by the definition of `P`, `p` is within `w/2` of a drawn loop. No argument along gradients is needed, so it holds where the band ends early or at the medial axis.
- **`p` in `P`:** `p` is within `w/2` of a parallel line. The lines are `w` apart and clipped to `P ⊕ o`, which holds all of `P`.
- The loop spacing (step 2) keeps neighbouring loops within `w` so the band itself has no ridge taller than asked; it is no longer what coverage rests on.

So every point of `T` is within `w/2` (flat) of a pass, which is the same promise as all-parallel today.

**Check after the fact (safety net):** sample the shallow cells' centres and confirm each is within `w/2 + tol` of a kept pass. A miss is an `Unreached` finding at that point and is never silent. Thin parts of `T` hold fewer than `n` loops; there the band simply ends early.

## Tests

1. **Plate with a boss and corner fillets** (ball 10 mm, fillet R4 so the tool is too big for it), band 30%:
   - the first shallow passes are closed loops that wrap round the boss's base fillet, staying a fixed flat distance off it within `c + tol`;
   - one fillet meets the outer boundary: its loops are clipped to `T` into open runs, each linked like a parallel piece, nothing cut past the boundary;
   - the rest are straight parallel lines;
   - the coverage check finds no gap;
   - no move is closer than the asked stock (exact distance check, as the parallel tests do).
2. **Band 0** gives the same moves as today.
3. **Narrow shallow strip** narrower than `n·w`, with its middle between two loop levels (Vera's example, ridge at `L_k + 0.9w`): fewer loops, parallel passes down the leftover middle, the coverage check finds no gap.
4. **Tilted 30°** (3+2), loops in the work plane.
5. **Bad values:** a band below 0, above 2 or not a number is refused by `doc`.
7. **No micro moves:** an outside fillet that leaves short parallel pieces: none shorter than `MIN_RUN` is kept unless it is the only cover, and the coverage check passes.
8. **Pictures for George:** the boss-and-fillet part and a mould-style cavity at 15, 30 and 50%.
6. **Direction:** climb has the uncut side on the right on an outer loop (clockwise) and on an island loop (counter-clockwise).

## Answered by George (2026-12-06)

- No fixed pass count: the band is a share of the tool diameter, 30% to start, to be tested.
- Fillets, chamfers and walls first; the outer boundary does not start a band.
- No tiny parallel moves.
- Shown as a "Blend" checkbox in steep and shallow.
