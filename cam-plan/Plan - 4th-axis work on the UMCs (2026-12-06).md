# Plan: 4th-axis work on the UMCs, rotary-indexed and wrapped (2026-12-06)

Builder: Five-axis Finn (stream D), branch `cam-fourth-axis`, PRs into `cam`. Toolpath Theo's 2D strategies supply the flat toolpaths that get wrapped. Post Paul posts them. Sim Simone checks them. Reviewer: Verify Vera. The integrator owns the `cam-model` changes in step 0 and the new crate's row. Written in Planner Polly's format.

## 1. What it is for, and what George sees

George sometimes runs 4th-axis programs on the UMC-750 and UMC-500. B is held at one tilt, not always 90°, while C turns the part (integrator, 2026-12-06). Two kinds of job:

- **Rotary indexed.** The same 2.5D or 3D operation is repeated at several C positions, with B fixed at β. Examples: flats or holes at 0/90/180/270 around a round part, or a pattern of slots on a tilted face. Each position is a 3+2 position; only C changes between them.
- **Wrapped.** A flat 2D toolpath is wrapped around the C axis while C turns and B stays at β. Examples: a slot, text or a groove around a cylinder, or a cam track. At β = 90° the tool is square to the C axis and the wrap is onto a cylinder. At other tilts it is onto a cone, or onto a cylinder with the tool leaning by 90° − β.

In the Manufacture workspace George sees two new operation kinds beside 3-axis and 3+2, under the generic machining names **Rotary indexed** and **Wrapped**:
- **Rotary indexed** form: the B tilt; the C positions (a count and a start angle, or a list); the strategy to repeat (any existing 2.5D/3D strategy).
- **Wrapped** form: the B tilt; the face to wrap onto (a cylinder or cone face of the model, picked); the flat strategy (contour, slot, pocket, engrave or chamfer, from what the face's edges unwrap to); the wrap tolerance.

Generate, Show, Simulate and Post work as they do for every operation. The toolpath shows wrapped on the part, and the setup sheet names it as "4th axis, B fixed at β".

**George's calls** (card text for the coordinator; my pick first):
- **Q1. ANSWERED (George, 2026-12-06, through the integrator):** post under TCPC (G234), with B set once and C turning. Build only that; there is no classic G93 mode.
- **Q2. Built to the pick (integrator, 2026-12-06):** keep winding during the cut, then unwind with one rapid at the end. The UMCs' C rollover setting is confirmed through GeoOtto/proshop-project issue #23.
- **Q3. ANSWERED (George, 2026-12-06): "Both".** Cones and tapers (tilted wrapping) and tool clearance (a leaning tool) are both built in step 6. His Q4 part numbers decide which comes first.
- **Q4.** *Which real parts?* One or two part numbers for test pieces, sent through the ProShop project as an issue. We never use a vendor model or a posted program from Fusion as a test value; comparing with the shop's Fusion program is George's acceptance check at the shop.

## 2. Read first

- **Contracts.**
  - `crates/cam-model`: `OperationKind::{ThreeAxis, Positional, MultiAxis}`, `Toolpath.moves[].axis` (the tool axis per move), `Toolpath.work_plane`, `Finding`.
  - `crates/cam-kinematics`: `TableTable::{solve, rotary_solutions, tilted_plane, joints, limit_violations, pivot_is_nominal}`.
  - `cam-plan/INTERFACES.md`; `Plan - Machine simulation from the posted program (2026-12-06).md` (step 3, DWO/TCPC joints).
- **Upstream.** AGENTS.md hard rules (exact geometry for model decisions; never crash; layers). Skills: `solidcraft-layers`, `solidcraft-kernel-rules`, `solidcraft-crash-safety`, `solidcraft-commands`.
- **Kernel.** `kernel-api::record`: a cylinder or cone `Face.surface` is analytic, and its edges' pcurves are in the surface's (u, v). For a cylinder, (u·r, v) is the exact unwrapped plane. A cone is developable: its sector development is exact (u·r(v)/ℓ with ℓ the slant length).
- **Haas (public).** The G234 TCPC page (programmed point is the tip in the part frame; F is the tip feed), the G254 DWO page, the G93 inverse time page, the rotary axis settings for C (rollover, shortest path). Paul cites each section in the post PR.
- **Maths.** Chord error of a straight move on a circle: sagitta `r(1 − cos(Δθ/2))`. The C angle that turns a tool axis onto the spindle with B locked is Paden-Kahan subproblem 1, the same as `TableTable` uses.
- **Tried and dropped.** Treating a wrapped job as "3+2 at many C positions": it leaves facets and posts thousands of indexing moves. Wrapping as simultaneous C with a straight-chord check is the right model under TCPC.

## 3. Steps in order

### Step 0: the contract (integrator; every reader reviews)
- `OperationKind::RotaryIndexed { b: f64, c_positions: Vec<f64>, plane_x: Vec3, strategy: Strategy }`. Radians, in the setup's WCS at B0 C0. Each position runs `strategy` in the plane that `TableTable::index_plane(b, c)` gives (step 1).
- `OperationKind::Wrapped { b: f64, face: String, axis_point: Vec3, flat: Strategy, tolerance: f64 }`. `face` is a cylinder or cone face of the part. `axis_point` is a point on the C axis in the WCS, which `cam-multiaxis` checks against the face's axis. `flat` is a 2D strategy run on the unwrapped face. `tolerance` is the chord tolerance (default: the 3D finishing tolerance, 0.0004 in).
- `Toolpath.rotary_lock: Option<RotaryLock { address: char, angle: f64 }>` with serde default None. The post then holds B exactly at `angle` instead of re-solving it per move, which could drift by 1e-12.
- **Rotary indexed and `work_plane` (Vera's point 4).** `Toolpath.work_plane` is one plane per toolpath, and a rotary-indexed operation has one plane per C position. Decision: a rotary-indexed toolpath keeps `work_plane: None` and carries its moves in the setup's WCS, with each move's `axis` set to that position's plane Z. This is the meaning `Move.axis` already has. The post sees a section of constant non-Z axis and posts it as 3+2 under DWO, solving B/C from the axis. One toolpath per operation stays the contract, with no new plane kind and no per-section plane. Each reader must confirm, in the contract PR, that it honours a per-move axis with `work_plane: None`, or say what it needs:
  - cam-post (`haas.rs`)
  - cam-sim (`motion.rs`, `process.rs`)
  - cam-sheet (`motion.rs`)
  - cam-edit (`apply.rs`)
  - cam-smooth
  - the engine's `manufacture_toolpath`
  - ui-egui's toolpath display
- INTERFACES rows for the above; serde defaults so older files read.

### Step 1: kinematics (cam-kinematics, Finn; PR 1)
- **`TableTable::solve_locked(axis, lock: (index, angle), previous) -> Result<Vec<f64>, KinematicsError>`.** It checks the tool axis is reachable with that rotary at exactly `angle`: the axis must lie on the cone the other rotary sweeps, within `singular_tolerance`. It returns C from subproblem 1, unwound to `previous`, so B is exactly β.
  - A new error, `LockedAxisMismatch { needed }`, reports the angle the lock would have needed.
  - On the singular cone (β = 0) C stays free and keeps `previous`.
- **`TableTable::index_plane(b, c, plane_x) -> TiltedPlane`.** The 3+2 plane whose Z the table turns onto the spindle at (b, c), with X from `plane_x` projected. This is `tilted_plane` run backwards: from angles to plane.
- **`TableTable::tool_axis_at(angles) -> Vec3`.** The tool axis in the WCS for given rotaries (forward, axis only).
- Tests: analytic. At B = 90°, the planes for C = 0/90/180/270 have Z = +X, +Y, −X, −Y (by the directions George confirmed). Every `tool_axis_at(β, c)` makes angle β with the WCS Z. `solve_locked` round-trips through `tool_axis_at` over 500 cases and refuses an axis off the cone with the needed angle. Hostile input never panics.

### Step 2: the new crate `crates/cam-multiaxis` (Finn; integrator adds the row)
- Layer 1. Deps: `cam-model`, `cam-kinematics`, `math`, `kernel-api`, `cad-values`; dev-dep `kernel`, as cam-toolpath has it.
- It holds the geometry of tool-axis-varying work: the wrap now, and swarf and flow later (the next plan). It is separate from `cam-toolpath`, so the threads never edit the same files. It calls cam-toolpath's public API for the flat 2D path. The integrator decides the name.

### Step 3: rotary indexed (cam-multiaxis; PR 2)
- `indexed(operation, setup, kinematics) -> Toolpath`. For each C position it takes the plane from `index_plane` and runs the strategy, exactly as `Positional` does today: same strategy crates, same linking. The toolpaths are joined with a safe retract in between: up to the clearance height, an index move of C only, then down.
- Reach: β must be inside B's limits. Every position's joints are checked with `limit_violations`, and while `pivot_is_nominal()` each result is marked nominal.
- `rotary_lock = B at β`. Each position's moves are in the WCS with the position's plane Z as `axis` (step 0's decision), and each section is a `Section` move named `C=<deg>`.

### Step 4: the unwrap (cam-multiaxis; PR 3)
- From the picked face (kernel-api), read the surface type and its axis, and check it is coaxial with the C axis as the setup places it. If not, refuse, with the offset and angle measured.
- **Cylinder** of radius r: the flat plane is (s, v) = (r·u, v). The face's edges map through their pcurves, exactly (lines stay lines; a helix becomes a straight line).
- **Cone** (step 6): the exact sector development.
- The flat region (face boundary plus picked edges) goes to cam-toolpath's 2D strategy (contour, slot, pocket, chamfer) or to cam-engrave, giving a flat toolpath in (s, v, depth), **run with zero tool radius**. The wrap owns the side offset (step 5); a flat offset of R_t in s at the face radius gouges the walls below the face.

### Step 5: the wrap (cam-multiaxis; PR 3)
- Each flat move (s, v, d) maps to a tip and an axis in the WCS.
  - Angle θ = s / r. Point on the axis at height v. Radial direction n(θ).
  - For a cylinder with the tool radial (β = 90°): tip = axis_point + v·k + (r − d)·n(θ), axis = n(θ).
  - The depth d is measured along the tool axis into the face.
- **The side offset is the wrap's (Vera's point 1).** With a radial tool, the walls a wrapped contour, slot or pocket cuts are radial planes through the C axis. A point of the tool's axis at radius ρ, turned Δθ from a wall, is ρ·sin(Δθ) from it. The tool must clear the wall at every radius it reaches, and the least distance is at the floor radius ρ_f = r − d. So the wall side is offset in angle by Δθ = asin(R_t / ρ_f), not by R_t / r in s. If R_t ≥ ρ_f, the wall is refused, with the reason given.
  - The wall then stands proud of the radial plane by up to (r − ρ_f)·sin(Δθ) at the face. That is stock left, never a gouge. A finding gives the amount when it exceeds the tolerance.
  - The form says walls are radial, so a keyway with parallel walls is a Y-offset job (3+2 at C fixed, or the leaning tool of step 6), not a wrap.
- **Lean** (β ≠ 90° on a cylinder, from Q3 (b)): the axis tilts in the plane of k and n by (90° − β). For a ball cutter the tip is offset along the axis so the ball touches the same point; a flat or bull cutter with lean gives a finding for any floor it would scallop.
- **Densify, one-sided outward (Vera's point 2).** Under TCPC the control moves the tip straight in the part between blocks (Haas G234). A straight chord between two points on the floor radius ρ_f dips *into* the part by the sagitta ρ_f(1 − cos(Δθ/2)) at its middle, which would gouge the floor. So:
  - each flat move is split until the sagitta, and the flat path's own chord, are within `tolerance` (a flat arc is split the same way);
  - each posted vertex is then placed out from the axis by that move's sagitta, so the chord's deepest point sits on the floor and its vertices up to `tolerance` proud.

  The error is one-sided: stock left, never cut below the floor. The setup sheet and the form say the tolerance is "leave up to tol, never gouge".
- Every move's joints go through `solve_locked` (B = β) and `limit_violations`. A move that can't be reached becomes a `Finding` at its point; the rest is still cut (George's rule, INTERFACES).
- Feed: the flat toolpath's feed is the tip's feed on the surface. Under TCPC that is what F means (Haas G234).

### Step 6: cones and tools that lean (both, per Q3; order by Q4's parts)
- The cone development and wrap. The tool is normal to the cone when β = 90° − the half angle.
- The leaning tool on a cylinder for clearance.
- Each with its analytic tests.

### Step 7: post (Paul, cam-post; after PR 3)
- `rotary_lock` set: B is posted once, then C plus XYZ under G234 (Q1, George's pick; no G93 form).
- The C unwinding follows Q2 and the machine's rollover setting.
- Rotary indexed posts each position as 3+2 under DWO (G254), as `Positional` does, with only C changing between them.

### Step 8: simulation (Simone; before PR 3 posts, Vera's point 3)
The posted program replays through the machine-simulation plan. One thing is new:
- Under G234 the tool axis turns along each block, linearly in the joints (B and C), while the tip runs straight in the part.
- So cam-sim's `check_part` must sweep each move with a joint-linear axis, not a fixed one. Simone confirms how it does this, and a test proves a wrapped move's sweep against the analytic cylinder before PR 3 posts anything.
- The wrap's own analytic chord bound (step 5) stays as the generator's check.

## 4. Budget
- A wrap is linear in the number of moves after densifying. A 50 mm diameter, 100 mm long cylinder with a 1 mm-deep groove fully round, at 0.01 mm tolerance, gives a step of about 2.3° and about 160 moves per turn: well under 10 ms.
- `solve_locked` is a closed form: about 1 µs a move.
- Generation runs off the window thread like every strategy (skill `solidcraft-performance`), and is cancellable through the strategy's cancel token.
- No mesh anywhere: the unwrap is exact through the analytic surface and pcurves.

## 5. Failure modes (what George sees; hostile input never panics)
- **β outside B's limits:** the form refuses with the limits shown (−35° to +120°).
- **Face not coaxial with C:** refused, with the measured offset and angle, and a pointer to the setup's WCS.
- **Face not a cylinder or cone:** refused at pick time; only those faces are offered.
- **A tool axis needing a different B:** this can only be a bug, since the wrap keeps it on the cone. It gives a finding with the needed angle and no posted move.
- **Travel exceeded:** `OutOfTravel` findings per move, marked nominal while the pivot is.
- **C winding** past the rollover setting's range: a finding, with the post's choice from Q2.
- **NaN, zero radius or a zero tolerance:** errors, never a panic.

## 6. Tests (hand-made, analytic)
- **Kinematics:** the step 1 tests.
- **Rotary indexed:** a 40 mm square bar on the C axis, B = 90°, four positions, each a face op on one side. Each section's plane Z is ±X/±Y, and each section's moves sit at the bar's half-width.
- **Wrap, cylinder r = 25 mm:**
  - A flat straight slot along s of length 2πr wraps into a full circle at v = const. Every tip is at distance r − d from the axis, and every axis is radial.
  - A flat diagonal line wraps into a helix with lead = Δv per turn.
  - Every chord's sagitta is ≤ tolerance, and at every chord's deepest point (its middle) the tip is at or outside the floor radius ρ_f, never inside. Checked by the test, not trusted from the generator.
  - **Side at every radius:** for a wrapped slot of width w, the tool's distance from each wall plane, sampled from floor to face, is ≥ R_t everywhere and = R_t at the floor.
- **Unwrap:** a cylinder face with a helical edge unwraps to a straight line (pcurve exact).
- **Joints:** every move round-trips through `forward(joints)`. With B locked, B is exactly β (`==` equality on the posted value).
- **Hostile:** the crate's `hostile_params_never_panic` entry.
- **At the shop (outside the repository):** George compares with the Fusion program and does an air cut on the UMC with the pivot measured (Settings 255-257) before any real part. That is Finn's role rule: nothing on a real part before the model has been proved in simulation and an air cut.

## 7. Release
1. Step 0 contract PR (integrator), reviewed by Finn, Theo, Paul, Simone and Wren.
2. PR 1, cam-kinematics `solve_locked` / `index_plane` / `tool_axis_at` (Vera).
3. PR 2, cam-multiaxis with rotary indexed (Vera, with Simone's travel check).
4. PR 3, unwrap and wrap on cylinders (Vera).
5. Paul's post PR for `rotary_lock` (Vera against the Haas G234/G93 pages).
6. Step 6 (cones, and the leaning tool), in the order Q4's parts need.

Workspace forms are Wren's, after PR 2. The machine trial is an air cut on the UMC-750 with George's go, after Settings 255-257 are in.
