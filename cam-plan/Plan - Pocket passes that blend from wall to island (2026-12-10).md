# Plan - Pocket passes that blend from wall to island (2026-12-10)

Owner: Toolpath Theo. Reviewer: Verify Vera (geometry), Bench Ben (2.5D read).

## What George asked

George, 2026-12-10, with a picture of a plate pocket around a round boss: "this should blend from the outside to the inside profiles". Today `pocket::rings` erodes the tool-centre region `L` one stepover at a time. With an island, every erosion has two loops: the outer wall's offset and the island's offset. So the square rings step in from the wall until they run into the boss's growing circle and get bitten off there, and the boss gets its own rings. George wants each pass to be one loop that changes shape smoothly from the outer wall (first pass) to the island (last pass), the way Fusion's and SurfCAM's morphed pocket passes do.

## Where it applies

`pocket::rings` and everything built on it: `pocket::pocket` (2D Pocket), `rest::pocket_levels` (rest pockets, and faced rings round fixtures). Only a piece of `L` that has islands (holes) changes. A piece with no island keeps today's erosion rings, byte for byte. No new setting: a pocket with an island blends. If Vera or George wants the old rings kept as a choice, that is one enum on `Pocket2d` later, serde default Blend.

## The passes

For a piece `P` of `L`, with outer loop `O` and island loops `I` (its holes):

- `dO(p)` is the exact distance from `p` to `O`, and `dI(p)` the exact distance to the nearest island loop. Both are closed form on lines and arcs (`Seg2::distance_to`).
- `f(p) = dO / (dO + dI)` is 0 on the outer wall, 1 on every island, and continuous inside `P`.
- Pass `k` (k = 1..n-1) is the level set `f = k/n`. Pass 0 is `O` itself and pass n is `I` itself, both exact (no fitting), so the wall and island finish rings are exactly as today.
- `n = ceil(W / s)`, where `W` is the largest `dO + dI` found on the sample grid (the widest gap from wall to island) and `s` is the stepover. Where the island comes close to the wall, the passes bunch up: the stepover there is smaller, never larger.

Level sets are found on a grid (cell = s/4, at most MAX_CELLS; when coarser, a finding states the cell). Each crossing on a cell edge is refined by bisection on the exact `f` to 1e-6 mm, the marching-squares loops are joined, and the loops are fitted with lines and arcs (`outline::fit_band`, within FIT_TOL = 0.25 x the op's 2D tolerance). A level set can split into several loops: one round each island when t is near 1, or loops round an inner low point of `f` between islands. Every loop is cut.

## Safety and cover, proved exactly afterwards (not taken from the grid)

1. Inside: every pass loop must lie inside `L` (kernel: loop region minus `L` is empty, with BOOLEAN_TOLERANCE). The fitted passes 1..n-1 sit at least about s/2 off the walls, so this holds unless the fit misbehaves. A loop that fails is dropped, and cover (2) then decides.
2. Cover: the existing exact check, `leftover(kernel, rings, r)`: the floor the tool reaches minus the radius-r bands round every pass must be empty. If anything is left, `n` is doubled once and the passes are made again. If floor is still left, the piece falls back to today's erosion rings, with a Note ("Pocket passes could not be blended round the islands here: cut in offset rings"). The toolpath is never refused for it (go-through rule).
3. Engagement: every pass is at most `s` from the one cut before it, measured across the band, as cover is checked at `s` (2). Where passes bunch up the bite is smaller. The engagement finding (if any) is measured as today.

## Order and links

Islands first (pass n, then n-1 ... out to the wall, pass 0): the same "innermost first, out to the wall" order the pocket uses now, starting next to the boss.

The regions the links use stay the real ones. Ring k's bounded region is `{p in P : f(p) >= k/n}` with the islands as holes. So `link_inside`, stay-down's "inside it everything but one stepover band is cut" and Ben's #145 rule read exactly as they do for erosions. These regions nest like erosions do (`f >= t` shrinks as t grows), which is all the stay-down proof uses.

The cut loops are kept apart from the bounded regions. Today's ring regions double as the loops to cut, and here an island's loop is not cut again on every ring. `Rings` gains `loops: Vec<Vec<Loop2>>` per ring. For an erosion ring it is that region's loops, unchanged.

Entry per level is unchanged: ramp on the first loop if set, else a plunge.

## Tests

- `a_pocket_round_a_boss_blends_from_the_wall_to_the_boss`: a 100 x 60 rectangle with a round island of 20 mm off centre. Every pass is one loop round the island; pass 0 equals the wall's offset loop and pass n the island's; cover is checked exactly; and there is no Note.
- `two_islands`: the passes split into one loop round each island near them.
- `an_island_close_to_the_wall`: the passes bunch on the near side, and the stepover there is <= s.
- `no_island_is_unchanged`: the moves are byte-identical to today on the pocket test parts.
- A fallback test: a forced-coarse grid that can't cover. It gets erosion rings plus the Note.
- Speed: the engine's pocket timing on the trial part look-alike before and after (target under 0.5 s).

## Not in this plan

Open-sided pockets (from outside the stock) keep their own entry. 2D Adaptive keeps its fronts. 3D is Sully's.
