# Plan: contact boundary in steep and shallow, and 3D rest finishing (2026-12-07)

Stream J (3D toolpaths). For Verify Vera before building. Builds on the steep-and-shallow plan
(973a7b9f + notes) and the Blend band (plan 26de3243, branch cam-steep-settings).

## What George asked (2026-12-06, evening)

1. **Outside corners.** Where a flat top meets a wall at a sharp convex edge, the ball rolls over
   the edge: the tool swings round while it touches only the edge line. Today the shallow
   passes run on over the roll and the wall contours sit against the rim, and none of them cut
   anything new. "If you were to create two separate toolpaths with contact point boundary on
   it would avoid doing that." Each zone should cut only where the tool touches its own faces.
2. **Three zones.** Steep contours, Blend loops round fillets and transitions, parallel only
   where its passes run long. Short parallel pieces become loops.
3. **3D rest finishing that is actually useful.** In Fusion it is "too unreliable" and "takes
   way too long to generate": big steep-and-shallow ops with rest take about 1.5 h, and then
   are often wrong and have to be made again. It must never miss what the earlier tool left,
   must not recut finished ground, and must be fast.

Already built on cam-steep-settings (to review with the branch): the shallow and Blend passes
leave off their ends where the tip path is steeper than the steep slope + 10° (a climb up a
vertical wall was a staircase of tiny steps). The no-gap check reads the trimmed passes.

## Part A: contact boundary

### A1. The touch point from the exact search

- `search` already keeps the best contact (face, patch parameters) when it settles. Add
  `search::drop_touching(...) -> Touch { drop: Drop, at: Option<[f64; 3]>, face: usize, normal: Option<[f64; 3]> }`.
  - `at` is the face point that holds the tool. Faces with no point under the tool give `None`.
  - `normal` is the face's own unit normal at `at`, from the record surface's derivatives.
    It is `None` on a degenerate point.
  - `drop` keeps its current behaviour and gets no new fields.
- The tool's own normal at the touch: `t = (centre of the corner arc − at) / corner` for a ball or
  bull. A flat end touching with its bottom has `t = +Z`.
- **Rolling over an edge.** The touch is on an edge or a sharp point when the face's normal and
  the tool's normal differ by more than `ROLL_ANGLE` (proposed 2°, plus the angle that `tol`
  makes across the corner radius). On a smooth face they are equal, up to the tolerance.
  - A fillet of any size is a face, so it is never "rolling".
  - Only true creases are.

### A2. Which pass keeps which point

- The **shallow and Blend** passes keep a point when it is not rolling and its face normal is
  within `slope + overlap_angle` of vertical. The overlap angle is 10°, the same as built.
- The **steep contours** keep a point when it is not rolling and its face normal is
  `slope − overlap_angle` or more from vertical.
- **Rolling points are dropped from both.** The first and last point of a roll are kept: there
  the tool still touches its own face, and the edge line is cut from both sides. That is what a
  contact-point boundary on two toolpaths does.
- **Where the check runs.**
  - Along each followed pass, on the points `follow` already makes. `follow` returns the touch
    with each point, which costs no extra drop.
  - On the steep contours, after `fits` refinement, with one `drop_touching` per kept point.
  - A dropped stretch splits the pass. The pieces link as today (`keep` and link rules unchanged).
- **Vertical outside corners** (a contour going round the upright edge of a block) are also
  rolling. Dropping them splits each contour level into its faces' pieces, with a link between
  them.
  - **Question for Vera:** keep those roll-rounds as stay-down links (cutting nothing, but no
    retract), or lift? I propose to keep them as links at feed, marked as not cutting.
  - This is likely where the ~800 Unreached findings at a sharp vertical corner come from (seen
    while testing). I'll check it.

### A3. Coverage

- The no-gap net moves from tip XY to touch points. Samples are taken on the part's faces:
  - shallow faces: every face point whose normal is within `slope` of vertical, sampled at the
    split cells;
  - steep faces: points at each contour level.
- Each sample must be within `stepover/2 + tol` of a kept touch point of its zone. A miss
  becomes an Unreached finding, as today.
- Edges are the meeting of two covered faces, so they need no samples of their own.

### A4. Three zones (the Blend side)

- After A2, measure each piece of the parallel area by its width across the passes. A piece
  narrower than `min_run = max(D/2, 2w)` gets more Blend loops, at the band's step, out to its
  far side; parallel leaves it. This is plan 26de3243 step 3b, now built for real.
- The Blend % stays the minimum band width. There is no new setting.

## Part B: 3D rest finishing

### B1. What is left (exact, no mesh)

- The input is the earlier finishing operations in the rest chain (any setup or tilt), each with
  its tool and stock to leave.
  - Earlier roughing is read through the existing Remaining/StockLeft.
  - Finishing stock is too thin for that, hence this.
- A part point `x` (normal `n`) is **finished by tool T** when T can touch it:
  1. Put T's corner arc centre at `x + corner·n`, plus the flat offset for a bull.
  2. Drop T at that XY.
  3. The point is finished when the drop's tip lies within `tol` of that placement, i.e. nothing
     else holds the tool up.
  - This is the same exact drop as everywhere else.
- **Never missing.** Rest material is only possible:
  - at concave creases (B-rep edges whose faces meet at an inside angle), found from topology;
  - on faces whose smallest concave curvature radius is under T's corner radius, from the
    record surface's principal curvatures (closed forms, and Bézier bounds for NURBS);
  - in gaps narrower than T's diameter, which T's own drop reports as holder- or flank-held
    points.
- Candidates are taken from those exact sources, then sampled densely along creases and over
  the candidate faces. Ground away from every candidate is proved finished without sampling. So
  a miss would need a candidate source to be wrong, not a sample to fall in the wrong place.
- If the earlier operation was itself cut short (Unreached, held, a failed op), its whole area
  counts as left (superset), and the finding names it. This is the same rule as
  RestSkipped (#106).

### B2. Passes for the small tool

- The rest region is the touch points of B1 grown by the small tool's stepover. It is cut with
  the contact boundary of part A, so the small tool touches only rest ground plus the overlap.
- **Along creases:** pencil-style passes along each crease, then loops offset along the
  faces until the left height is under tolerance. The count comes from the left width, not a
  setting.
- **Steep rest:** contours. **Shallow rest:** the Blend loops of A4.
- Every pass goes through the same follow and keep checks as today, so a gouge is impossible by
  construction.

### B3. Speed

- **Work per face and per crease, on every core**, through cam-par with `Stop`. The drops use
  the plane-bound search (8545cdef: 0.15 s where it was 1.73 s).
- **Cached by hash** (op, tool, earlier ops, bodies), as Generate already does. Changing only
  the small tool's stepover reuses B1. Changing the earlier op redoes B1.
- **Benchmark:**
  - P-4142's 1/16 ball at 0.0004 in after its larger ball. The 1/16 ball at that tolerance is
    the slowest case.
  - Report generation time per op to George next to his "1.5 h then wrong" in Fusion.

## Tests

- A boss with a sharp top edge:
  - no kept point of any pass rolls over the edge;
  - the edge line is touched from both sides;
  - the no-gap net passes;
  - the move count drops compared with today.
- A filleted boss (fillet 0.2 mm under a 10 mm ball): the fillet is still cut (it is a face),
  with no Unreached.
- A block with sharp vertical corners: the contours split per face and link round; no Unreached
  spam.
- Rest:
  - a pocket with R2 corners after a 10 mm ball, then a 3 mm ball: rest passes only near the
    corners and the floor creases;
  - the stock after both (cam-sim) is within tol of the part everywhere;
  - nothing is recut more than `stepover` away from rest ground.
- Rest chain across tilts (3+2): the earlier op in another work plane gives the same rest region
  as in one plane.
- Speed: the rest op on the cavity under 10 s (release, cloud), timed in the test log.

## Order

A1 → A2 → A3 (with pictures for George), then A4, then B1 → B2 → B3. Part A ships on
cam-steep-settings after the Blend contract lands. Part B goes on its own branch,
cam-rest-finish.
