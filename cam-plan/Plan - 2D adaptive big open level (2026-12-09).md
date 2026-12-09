# Plan: one big open level of adaptive clearing, fast (2026-12-09)

Owner: Toolpath Theo. Asked by the speed thread ("Make toolpath generation much faster") for George's
102936 plate: 3D Adaptive takes 169 s on 12 cores, 6 levels, each level mostly one piece, so running
levels or pieces at once tops out at 6 lanes. This plan is about the time inside one big piece.

## 1. What one big level costs today (measured)

Test `big_open_level_breakdown` (scratch, cam-toolpath tests; kernel calls timed through a wrapper
`Regions`): a 254 x 203 mm (10 x 8 in) open floor with a 40 mm round island and a 38 x 81 mm
square island, tool 12.7 mm, ae 1.27 mm (10%), Sharp fronts, one level, one thread, debug build
with dependencies at opt 2 (the usual test build). 233 fronts, 421 chains, 34 segments a front.

| Part | Time | Note |
|---|---|---|
| Fronts (plan) | 42 s | kernel booleans 41 s of it |
| - fronts grown the quick exact way (`grow_exactly`) | ~3 s | about 45% of the fronts, 4-40 ms each |
| - fronts grown by the bands fallback | ~39 s | about 55% of the fronts, 0.1-1.9 s each: ~7,900 small unions |
| Engagement sampling (`measure`) | 2.9 s | 115,000 samples, closed form; 0.9 s of it point-in-region |
| Linking, findings, slow-down feeds | under 1 s | |
| Whole `clear_level` | 45 s | |

The 80 x 60 mm version of the same plate: 5.3 s, of which the fallback fronts are 5.0 s.

So the cost is not the booleans per front as such (one intersect with the piece, ~10-40 ms), and not
engagement or linking: it is the **fallback** that about half the fronts take, each one uniting
dozens of segment bands.

## 2. Why fronts fall back (found)

Logging every front with the reason `grow_exactly` gave up:

1. **The pinch.** Where the fronts closing round an island meet each other, the grown loop crosses
   itself (it is about to split into an outer loop and a new hole). The quick growth refuses a loop
   that is not simple. This happens once per island side (3 times on the plate), 0.5-1.7 s each.
2. **The seam, after the pinch (the big one).** From then on the fronts meet along a seam behind
   the island: a sharp right turn between two short arcs. Grown by ae, those two arcs' moved images
   no longer reach each other; the true grown boundary cuts across, swallowing a few short arcs on
   each side. `grow_loop` only looks for a crossing between the two neighbours at a right turn, so
   it gives up at every front for the rest of the level (114 fronts in a row on the plate). The
   fallback then keeps adding short arcs along the seam, so the loops get longer and each fallback
   slower.

## 3. The plan, in order of value

### Step 1: exact growth across a seam (built as a trial, measured)

In `grow::grow_loop`, at a right turn whose neighbours' moved images do not cross, look for the
nearest pair a few segments apart (up to 8 segments swallowed) whose moved images do cross, cut
there, and leave out the moved segments and round corners between. Then **check** that every piece
left out lies inside the new loop (its middle inside, and it crosses the loop nowhere but at its
ends); if not, give up as today. The loops of the result must still pass the existing `simple`
check.

Why the result is the same region: region grown by d is bounded by pieces of the moved segments and
round corners (the offset curve). The new loop is a simple loop made of such pieces, oriented the
same way, and every piece of the offset curve left out lies inside it, so no point within d of the
region is outside the loop, and every point of the loop is exactly d from the region. Vera, please
check this argument; it is the one the code relies on.

Trial (branch to come, `cam-toolpath-adaptive-seams`, off `cam-toolpath-adaptive-pieces`):

| Plate | Before | After | Same result? |
|---|---|---|---|
| 80 x 60 | 5.3 s | 2.7 s | last front's area equal to 1e-3 mm², same 5 findings |
| 254 x 203 | 45.4 s | 13.6 s | last front's area equal (38,952.653 mm²), same 5 findings, path 2% shorter |

The path changes a little (the fallback's fronts carry extra short arcs along the seam; the exact
ones do not), so it is not the same toolpath, but the same front regions. Tests to add: a square
with a round island (seam), the seam check rejecting a crafted bad case, and the plate's cleared
area unchanged.

### Step 2: the pinch without the fallback

When the grown outer loop crosses itself, split it at its crossings into simple loops and keep each
by winding (counter-clockwise = outer, clockwise = new hole), then the same `simple` check. Saves
the 3 slow builds (~3 s on the plate) and the 12 fronts still refused next to a pinch. If the
split is not clean, the fallback stays as today.

### Step 3: skip the wall trim where the front is clear of the walls

Every front is intersected with the piece by the kernel (~10-40 ms, now the largest single cost:
5.2 s of the 13.6 s). Where the grown loop crosses no wall and lies inside the piece (checked
exactly: no crossing with the piece's loops, one point inside), the front is the grown loop as it
is, with no boolean. Early fronts and fronts away from walls take this path. Later, the same clip
could be done along the walls with our own exact line/arc clip (`clip.rs` from the fixture work),
the kernel kept as the fallback.

Expected after steps 1-3: the plate's level ~6-8 s on one thread (to be measured, not promised).

### Step 4: strips, for more cores on one piece (after 1-3, only if still needed)

Cut a big piece into strips and clear each strip as its own piece on its own thread. Rule that
keeps the toolpath the same on any core count (the speed thread's point 1): **the strips come from
the level's geometry only**, never from the number of cores: strip width a fixed number of tool
diameters (say 8 D), lines across the piece's longer side starting from its bounding box's low
edge, in mm, rounded to the job's tolerance. Each strip gets its own entry, and the strip edges are
shared walls, so each strip's fronts finish against the line and the next strip's material starts
there. Cost to George: more entries (one helix per strip), a ring along each strip line, and
different-looking paths. That is a visible change to how adaptive cuts, so it would go to George
with pictures before it is the default.

### Step 5: a roughing-tolerance front (not planned yet)

The speed thread suggested fronts on a grid or on fitted polygons at a share of the roughing
tolerance, the final moves still checked. After step 1 the booleans are no longer the bulk, so this
is held back until steps 1-3 are measured; it would trade the exact coverage proof for a checked
one, which Vera would need to agree to first.

## 4. What does not change

- Fronts stay between the last front and the last front grown by ae (the coverage proof).
- George's rules: never refuse (a refused growth falls back as today), Sharp fronts default.
- `clear_level_spread`'s per-piece threads (PR after #299) and the levels-at-once in rough3d.

## 5. Order and who

1. Step 1 as a PR on the adaptive speed stack, with tests; Vera (geometry argument), Ben (2.5D).
2. Step 2 and step 3 as one PR after.
3. Timings to the speed thread after each, on the plate test and on George's 102936 Preview run.
4. Step 4 only if a level is still over a few seconds, and George sees pictures first.
