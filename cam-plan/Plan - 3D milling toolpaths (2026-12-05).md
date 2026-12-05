# Plan: 3D milling toolpaths (Stage 4), 2026-12-05

Builder: the thread "Build 3D milling toolpaths" (Toolpath Theo's role, stream C's Stage 4 work). Branch `cam-toolpath-3d`, PRs into `cam`. Written in Planner Polly's format (`.claude/agents/cam-planner.md`). Reviewer: Verify Vera. Integrator: owns the `cam-model` changes and the new crate's row.

## 1. What it is for, and what George sees

George asked for "the 3D toolpaths I use" (2026-12-05). The shop does mold work and a lot of 3+2 on the UMC-750/500. Which Fusion 3D strategies the shop uses is not counted yet (GeoOtto/proshop-project #6 waits on George picking a time; #11 asks the 3D question on its own). Until an answer comes, the plan builds a general core set in this order:

**George picked 3D adaptive roughing first (card, 2026-12-05 22:35 UTC).** So:

1. **3D adaptive** (roughing level by level with the 2D adaptive clearing, from the stock), on the exact drop-cutter core and its waterline levels.
2. **Rest machining** for 3D adaptive (start from the in-process stock).
3. **Parallel** (raster finishing at an angle, ball/bull/flat).
4. **Contour** (waterline finishing round steep walls; its level loops are already built for step 1).
5. **Steep and shallow** (contour on steep areas, parallel on shallow, by a slope angle).
6. **Scallop** (constant cusp height, offsets across the surface).
7. **Pencil** (along concave creases where the tool touches two faces).

When #11 answers, the order is re-sorted by use; nothing below depends on this order except that 1 builds the core everything else uses.

In SolidCraft, George sees each as a strategy in the Manufacture workspace's operation menu (form fields, generate, show, simulate, post), through the existing UI pieces (forms thread, toolpath display thread). Names are generic CAM words: "Parallel", "Contour", "Steep and shallow", "3D adaptive", "Scallop", "Pencil", "Rest machining" (checked: all are general machining terms, none a trademark).

**George's calls** (card text to the coordinator, my pick first):
- Q1. *Which 3D toolpath first, while the shop's count is pending?* (a) Parallel finishing first, then contour and steep-and-shallow, then 3D adaptive (pick: it builds the exact surface core every other strategy uses, and 3D adaptive needs the 2D adaptive finished first). (b) 3D adaptive roughing first (waits on 2D adaptive's wall fix). (c) Wait for the count.
- Q2 ANSWERED (George's card, 2026-12-05 22:35 UTC): default tolerance 0.0004 in (0.01016 mm) for finishing, 0.004 in (0.1016 mm) for roughing, changeable per toolpath. Was: *Default surface tolerance for 3D toolpaths?* (a) 0.0004 in (0.01 mm) for finishing, 0.004 in (0.1 mm) for roughing (pick: common practice for mold work; George's word makes it the default). (b) He gives his own numbers.

## 2. Read first

- Contracts: `cam-plan/INTERFACES.md` (findings rule, conventions, taper rule), `crates/cam-model` (`Strategy::{Adaptive3d, Parallel3d, Scallop3d, Pencil3d, Contour3d}` already exist as placeholders; `OperationKind::Positional` for 3+2), `cam-plan/ROLE-RULES.md`.
- Upstream: AGENTS.md hard rules (exact geometry for model decisions, `cargo xtask mesh-decisions` "never add a file", never crash, layers), skills `solidcraft-layers`, `solidcraft-kernel-rules`, `solidcraft-crash-safety`, `solidcraft-performance`.
- Kernel interface already there: `kernel-api::record` (`Brep`, `Face.surface` analytic or spline, `Face.nurbs` its NURBS form, pcurves, `Edge.curve`), `Queries` (`face_surface_closest`, `query_face_contains`, `query_face_uv`, `query_faces_at`, `query_ray`), `TrimmedFace` (`v_spans`, `sample`), `Probes::surface_net` (the control net).
- Public maths (no GPL-family CAM source read: OpenCAMLib, FreeCAD Path, PyCAM, BlenderCAM excluded): the drop-cutter idea (a cutter lowered along its axis until it touches; contact against facets, edges and vertices) is textbook CAM (Choi and Jerard, *Sculptured Surface Machining*, 1998; Chuang et al., "Integrated tool path generation", CAD 2002); B-spline convex hull and subdivision (Piegl and Tiller, *The NURBS Book*); constant-scallop stepover formula (Lin and Koren 1996, ball `s = 2 sqrt(h(2R - h))`).
- Tried and dropped: a triangle mesh with a chord bound for drop-cutter. It is simpler, but upstream forbids new mesh decisions (`xtask/mesh-decisions/README.md`: "Never add a file"), so every height below is computed on the exact faces.

## 3. The core, and the steps in order

### Step 0: the crate (integrator)
New crate `crates/cam-surface` (`solidcraft-cam-surface`), Layer 1, deps `cam-model`, `math`, `kernel-api`, `cad-values` (dev-dep `kernel` for tests, an INTRA_LAYER_ORDER pair like cam-toolpath's). Row in `xtask/src/layers.rs`. Kept apart from `crates/cam-toolpath` so the two threads never edit the same files; it calls `cam_toolpath::adaptive` and offsets through their public API for step 4. The integrator decides the name; `cam-surface` is my pick.

### Step 1: the exact drop-cutter (PR 1)
- **Cutter shapes** from `Tool`: flat (R, 0), ball (R, R), bull (R, r), as a revolved profile. Taper refused by name (INTERFACES rule), lollipop/dovetail/thread/drill kinds refused as "not a 3D finishing tool". Neck and shank and holder: each a flat cylinder at its height above the tip (`flute_length`, `shoulder_length`, `body_length`, holder segments), dropped too, so the whole tool stack is clear of the part by construction.
- **Part surfaces** read once per generate from the setup's part bodies' records, moved rigidly into the toolpath frame (WCS, or the 3+2 work plane): each face kept as its exact form (plane, cylinder, cone, sphere, torus) plus its NURBS form split into Bézier patches; each edge as its exact curve; a bounding-box tree over patches and edges (boxes from control hulls, so they truly contain the surface).
- **Drop**: `drop(x, y) -> z` = the lowest tool-tip height at which no point of the tool stack is inside the part's faces, edges or vertices, plus the stock to leave (offsetting the cutter by the stock to leave: R+s, r+s, which is exact for every shape here).
  - Closed forms for planes, cylinders, cones, spheres, tori against each cutter (the face's untrimmed contact, then kept only if the contact point lies inside the face, by `query_face_contains`; otherwise the face's edges answer).
  - NURBS patches by branch and bound: a patch's control hull bounds its points, so a cutter clear of the hull is clear of the patch; split until the best contact is found to within `tol`. The answer is **never lower than the true height** (no gouge) and at most `tol` higher.
  - Edges: lines and circles in closed form; other curves by the same hull subdivision. Vertices: closed form.
- **Moves (what makes a linear move gouge-free, not just its ends; Vera, 2026-12-05):** every part of the tool stack is convex (flat, ball and bull cutters, cylinder and cone neck/shank/holder segments), and a convex body swept along a straight line is exactly the convex hull of its two end placements. So a move A to B is clear exactly when, for each stack part, `conv(part at A ∪ part at B)` is clear of the part's faces, tested against the patches' control hulls (separating axis / GJK on hulls), subdividing patch and move until each pair is proved clear or a contact is found (then the move is split and both halves dropped again). Analytic faces go through their NURBS form, or closed form where easy. The widened-cutter drop at the midpoint (`z_w >= max drop along the move`; the move is accepted outright when `z_w <= min(z_a, z_b)`) is only a cheap first pass. This has no slope penalty (the widened bound alone would split to `tol/slope`).
- **The stack's drop** is the max of its parts' drops, so it is also never below the true height.
- **Cone holder segments** use their exact convex form (or a cylinder of the larger radius, which is safe), never the smaller radius.
- **Results** in `cam-surface`: `Part3d::read(kernel, bodies, frame)`, `Part3d::drop(cutter, xy)`, `Part3d::drop_segment(cutter, a, b)`, all taking `Stop`.

### Step 2: Parallel (PR 5, after 3D adaptive)
Lines at `angle` across the machining area (the stock outline in the frame, or a chosen boundary), `stepover` apart, each sampled by drop and refined by the segment bound until within `tol`; zigzag or one-way links that stay down only where the link is proved clear, else retract. Writes `Strategy::Parallel3d` toolpaths; stepover default from the tool's preset, else 10% of D (as 2D adaptive does). Findings: a stretch where the tool stack (shank or holder), not the flutes, set the height is left high and named (`HolderLimited`, new kind), never cut into.

### Step 3: Contour (waterline) and steep and shallow (PR 3, PR 4)
- Contour at each Z: the closed curves where the dropped height equals Z, found by bisection along a grid of drops and joined into loops, each loop point within `tol` and each move checked by the segment bound. Climb direction; ramps between levels down the surface; levels also at every flat found (so flats are not left with a full stepdown of stock).
- Steep and shallow: the slope at each contact (the contact normal's angle) splits the area; contour where steeper than the threshold, parallel (or scallop when built) where shallower, with an overlap.

### Step 4: 3D adaptive and rest machining (PR 3, PR 4: built first, George's pick)
Per level Z from the stock top down: the region to clear = (stock material at Z) minus (where the drop is above Z + axial stock), as a **tool-centre region** `Region2` built from the waterline loops: lines and arcs fitted within `tol` that lie **inside the allowed set `{drop <= Z}`** (the fit errs toward leaving material; a test checks `drop <= Z` at every fitted boundary point and dense points along it), kept to the kernel's limits (segments >= 0.05 mm, arcs >= 1e-3 rad, neighbours on one line or circle merged). Then **`cam_toolpath::adaptive::clear_level`** clears it (Theo's entry, no second adaptive). It must take the tool-centre region **as is, with no second offset** by the radius (Vera): offsetting again would leave a radius uncut, and clearing from a section would ignore the corner radius and the holder. The entry names this in its API. Stock at Z comes from the in-process stock (cam-sim's `InProcessStock`, PR #38) through cam-toolpath's `Remaining` trait (section, top) that the engine adapts, read in the toolpath's own frame. Only a superset of the **true** material is used (Vera has asked #38 for a conservative removal model; the dexel model's own superset is not enough, since the dexels can miss thin stock between columns). Until that lands, stock is `Setup.stock` (box, cylinder, tube, body). A feed move is never turned into a rapid because the stock model says air.

### Step 5: Scallop and Pencil (PR 7, PR 8)
- Scallop: passes offset from a boundary across the surface so the cusp between neighbours is the asked height (stepover from the local contact slope and the cutter shape), joined by the segment bound.
- Pencil: where the dropped cutter touches two faces at once (concave creases and fillets smaller than the cutter), traced as chains; optional parallel passes beside them.

### 3+2 in every step
`OperationKind::Positional` is honoured by every strategy: the part is read into the work plane's frame (rigid move, exact), the drop axis is the plane's Z, and the toolpath carries `work_plane` like the 2.5D ones (moves in the plane; sim and post handle the rest). A test cuts the same part tilted and untilted and checks the moves match under the transform. `MultiAxis` stays Stage 5.

### Shared model changes (PR to the integrator, before PR 2)
- `Strategy::Parallel3d` and friends gain the fields they need, with serde defaults: `tolerance`, `stock_to_leave` (radial/axial), heights (reuse `Passes` where it fits), `boundary` (faces or stock outline), `direction` (climb/conventional/both), slope angles for steep and shallow (new `SteepShallow3d`). I send the exact diff to the integrator; nothing here is decided in my crate alone.
- New `FindingKind::HolderLimited { lift }` (the tool stack, not the flutes, decided the height; the floor there is left `lift` mm high). Other findings reuse `Unreached`.
- A tool that cannot do 3D (taper, lollipop, drill) is an `Err` (INTERFACES: a tool it cannot model).

## 4. Budget

- Reference part: a 100 × 100 mm mold insert with a 60 mm spherical cavity, a toroidal fillet and a NURBS bump. Parallel at 0.5 mm stepover, `tol` 0.01 mm: about 200 lines × 400 accepted samples ≈ 80,000 drops plus segment bounds. Target: closed-form drops < 10 µs, NURBS drops < 200 µs, the whole toolpath under 10 s on one core; measured and written in the PR (as counts of drops and patch splits, never wall-clock in tests).
- Memory: patches and boxes, about 1 KB a patch; no meshes.
- Off the window thread (the workspace's generate already does this), with `Stop` checked between lines and inside long subdivisions. Lines are independent, so they can run on worker threads later; the wasm build runs them on one thread.

## 5. Failure modes

- Every input is hostile: NaN or negative tolerance, stepover, angle, a tool of zero size, an empty part, a face the kernel cannot evaluate → `Err` with a reason (invalid value) or a finding (that face is treated as unreadable: the drop **refuses to go near it**, the area above it is left uncut and named `Unreached`, never cut as if the face were not there).
- A patch subdivision that does not settle within its work budget answers the hull's upper bound (safe, high) and names the spot (`Unreached`), so the toolpath still generates (George's rule) and never gouges.
- No unwrap, expect, panic or unsafe; `hostile_params_never_panic`-style tests on every public function.

## 6. Tests (analytic, in the crate's own area files)

- Drop-cutter: ball, bull and flat on a plane, a tilted plane, a sphere (inside and outside), a cylinder lying along X, a cone, a torus, a vertex and an edge, each against the closed-form height (hand-derived in the test's comment); NURBS patches made to equal a sphere or cylinder exactly (rational form) must give the same heights within `tol`, and **never lower**.
- Segment bound: a move across a ridge whose ends are both low is split, and the dense check (drops every 0.001 mm) never finds a point above the accepted move.
- Strategies on reference parts: every move at or above the drop at dense samples (no gouge), inside the stock box, stepover as asked, the cusp height of parallel on the sphere within the formula, waterline loops at the right radius on a sphere, 3+2 tilt equivalence, holder lift on a deep narrow pocket named as `HolderLimited`.
- Independent check: cam-sim's `check_part` on the toolpaths over an `Obstacle` built from the same analytic parts (sim's own maths, not mine).
- Shop comparison with Fusion (cycle time, finish) is a shop acceptance check at the machine, outside the repository.

## 7. Release

PR 1 core (drop-cutter, segment bound, waterline loops at one Z; with the crate row, workspace member, WORKSTREAMS stream J and INTERFACES row, integrator's go 2026-12-05), PR 2 the `cam-model` diff (to the integrator first), PR 3 3D adaptive (calls the 2D adaptive thread's region entry; can land before its walls fix and improve with it), PR 4 rest machining (after in-process stock lands), PR 5 parallel, PR 6 contour, PR 7 steep and shallow, PR 8 scallop, PR 9 pencil. Each PR goes to Vera with its head sha, what changed, what was tested, what I'm unsure of. The forms and display threads add the form fields once PR 2 merges. The first cut of a 3D toolpath on a machine is George's call (single block, feed held, air first); nothing here reaches a machine without him.

## Review

Verify Vera checked the plan at 91fae516 (commit comment 213599372): approach OK; the move check, waterline side, tool-centre entry, true-material stock, cone holders and stack drop were changed above as she asked.

## Open questions for other threads

- Integrator: crate name and row; the `cam-model` field diff; `HolderLimited`.
- 2D adaptive thread: a public entry that clears a given `Region2` from a given stock region at one Z (no faces), so 3D adaptive calls it rather than copying it; and whether its regions accept arcs fitted to waterline loops.
- In-process stock thread: the stock read trait above (`material_top`, `section(z)`), in which crate it lives, and its accuracy bound (a stock model that is too low cuts air; one that is too high is unsafe for rapids, so I need to know which side it errs on).
- Simulation: `check_part` over a part read from a kernel body, for the independent check on real models (today it takes analytic obstacles).
