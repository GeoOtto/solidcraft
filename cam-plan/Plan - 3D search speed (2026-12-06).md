# Plan: tighter bounds for the 3D search (2026-12-06)

Owner: Build 3D milling toolpaths thread. Reviewer: Verify Vera. Crate: `crates/cam-surface` (search.rs, boxes.rs).

## Why

Finishing is too slow for real parts. Measured on `cam-adaptive-3d` at 31693e13, in a release build:

- One parallel pass across a 20 mm sphere with a 10 mm ball takes 1.73 s for 111 points (437 questions).
- Each height question (`drop`) opens about 3,200 patch pieces, and each move check opens about 3,350.
- Allocation-free splitting saved 25%. A kept split tree saved nothing, because the work is the deep pieces near the contact, which differ from one question to the next. It was tried and dropped.

**Cause.** A piece's bound is its box: the box's top at its nearest XY point, less the tool's profile there. The box overstates the height by about its size times the surface slope, so the bound tightens only linearly as pieces are halved.

Near the contact the height falls off quadratically. So every piece within about `sqrt(tol R)` of the contact has to be halved down to about `tol` before it can be dropped. That is on the order of `R / tol` pieces: thousands at finishing tolerance. A real part (say 200 passes of 1,000 points) would take most of an hour.

## What changes

Give each piece a second upper bound that tightens quadratically, and use the smaller of the two. Every answer stays certified: never below the true height, and `Clear` only with a proof. The box bound is kept, so no bound gets worse.

**1. A plane bound per piece.**
- Fit the plane `z = L(x, y) = a x + b y + c` through the piece's corner control points.
- `e = max over control points of (z_i − L(x_i, y_i))`.
- `z − L(x, y)` is affine in the point, so over the control hull its maximum is at a control point. Every point of the piece (positive weights, the convex hull property already relied on) therefore satisfies `z ≤ L(x, y) + e`.
- On a smooth face `e` shrinks like size squared.
- A piece whose corners can't give a plane (degenerate, or `|∇L|` above a cap such as 20 for near-vertical walls) keeps the box bound only.

**2. Drop of a tool piece onto `{(x', y') in the box's XY rectangle, z ≤ L + e}`.**
- The height is the maximum of `L(x', y') + e − h(|(x', y') − (x, y)|)` over the rectangle, within the piece's radius.
- That is an affine function minus a convex, non-decreasing radial profile, so it is concave over a convex set.
- Unconstrained, the maximum sits at distance `d*` along `∇L`, where `h'(d*) = |∇L|`. This has a closed form per profile:
  - flat: any `d ≤ flat`;
  - corner `c`: `e* = c s / sqrt(1 + s²)`;
  - cone: the rim or the flat edge.
- If that point lies outside the rectangle or past the radius, the maximum is on the boundary. Each edge is a 1-D concave maximum, bounded from above by the tangent bisection `sweep_reach` already uses.
- `ub = min(box drop, plane drop)`.

**3. The same for move checks.**
- The worst `plane drop(p(t)) − z(t)` along a move is concave in `t`: partial maximisation of a jointly concave function, minus an affine one.
- It is bounded by the same tangent bisection. The derivative comes from the optimiser (envelope theorem), certified the same way as `sweep_reach`.
- `reach = min(box reach, plane reach)`.

**4. Holders and shanks.** Every piece of a stack (cone holders included) has a `height` and a `rate`, so the same code serves all of them. Surface groups only change which stack a face uses.

## What stays

- The search order, the stopping rules (`n.ub − lo ≤ tol`, a box size at most `tol / 4`, `MAX_NODES`), the true-contact lower bound (the piece's centre on the face), the trims and the unread faces are all unchanged.
- No meshes.
- With the box bound always in the minimum, an answer can only be the same or tighter, and always above the truth.

## Proof it is right

1. **Property tests.** A brute-force reference: dense face samples, each with the exact profile, give a true lower envelope. For random pieces of a sphere, a torus and a NURBS saddle, and random tool points:
   - `plane drop ≥ true drop over the piece`;
   - `plane reach ≥ true reach`.
2. **Unchanged suite.** The existing cam-surface suite passes unchanged: never below, within tolerance, walls, groups, verify.
3. **Exact references.** The sphere and cylinder references with known exact heights give the same results within tolerance.
4. **Counts and times.** Pieces opened per question before and after, and the release time of the sphere pass. The target is at least 10 times fewer pieces at finishing tolerance. The numbers go in the PR.

## Out of scope

- Caching between questions: tried, no gain.
- Parallel threads: later, and separate. The search is `Sync` already.
