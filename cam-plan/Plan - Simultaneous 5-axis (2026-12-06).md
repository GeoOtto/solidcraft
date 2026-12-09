# Plan: simultaneous 5-axis, swarf, multi-axis contour and flow (2026-12-06)

Builder: Five-axis Finn (stream D) in `crates/cam-multiaxis`, which `Plan - 4th-axis work on the UMCs (2026-12-06).md` creates. Branch `cam-multiaxis-5x`, PRs into `cam`. Partners:
- Toolpath Theo: `cam-surface`, the exact 3D core this plan uses and extends with a tilted-tool check.
- Post Paul: G234 output.
- Sim Simone: machine replay.

Reviewer: Verify Vera. The integrator owns the `cam-model` contract in step 0. Written in Planner Polly's format.

**Role rule that governs the release (cam-fiveaxis.md):** simultaneous 5-axis is built only on a machine model that has run 3+2 jobs on real parts. So the code below may be written and proved in tests and simulation now. It reaches a UMC only after (1) Settings 255-257 are in, (2) 3+2 jobs have run on real parts, and (3) George has agreed to an air cut.

## 1. What it is for, and what George sees

George does a lot of 5-axis work. The shop programs it in Fusion today. The integrator calls simultaneous 5-axis the biggest gap after 4th axis (2026-12-06). This plan builds the three strategies `cam-model` already names, plus the tool-axis control they share:

- **Swarf.** The side of the flute cuts a ruled wall in one pass, or a few: drafted mold walls, tapered ribs, chamfers on curved edges, turbine-like blades. The tool axis follows the wall's rulings.
- **Multi-axis contour.** The tool follows an edge chain over 3D faces, tilted from the face normal by a lead and a tilt. Uses: trimming, deburring and chamfering edges that are not flat.
- **Flow** (along the surface). Passes follow a face's own (u, v) directions across it, the tool tilted from the normal. Uses: finishing one complex face with an even scallop and a short tool.

**Tool-axis control** is shared, and later also applies to the 3D finishing strategies (parallel, scallop) as "tilt 3D":
- normal to the surface with lead and tilt;
- towards or away from a point or line;
- a fixed vector;
- interpolated between axes George sets.

It always comes with a maximum tilt, the UMC's B limits, a keep-out cone around B = 0 (the singularity), and automatic tilt-away when the holder would hit.

In the Manufacture workspace, under **Multi-axis**, George sees: **Swarf**, **Multi-axis contour**, **Flow**. Each form has the geometry pick (walls, edges or face), the passes, and a **Tool axis** section (mode, lead, tilt, maximum tilt, avoid holder collisions). Generate shows the toolpath with the tool axis drawn at intervals. Simulate replays it on the machine. Post writes G234.

**George's calls** (card text for the coordinator; my pick first):
- **Q1.** *Which simultaneous strategy first?*
  - (a) Swarf: drafted walls and chamfers, common in mold work, and the simplest proof of the core (my pick).
  - (b) Tilt 3D finishing: short tools in deep cavities.
  - (c) Multi-axis contour.
  - (d) Flow.
- **Q2.** *Default keep-out around B = 0 for simultaneous cuts?*
  - (a) 2°: the tool axis is pushed at least 2° off the C axis, so C never spins (my pick).
  - (b) 0°: no keep-out, with a finding wherever C would turn faster than the machine can.
  - (c) His own number.
- **Q3.** *Which part numbers?* Two or three real 5-axis parts as test pieces, sent through the ProShop project as one issue. Shop programs stay out of the repository. Comparing with Fusion is George's acceptance check at the shop.

## 2. Read first

- **Contracts.**
  - `crates/cam-model`: `MultiAxisStrategy::{Swarf, MultiAxisContour, Flow}` (placeholders today), `Move.axis`, `Finding`, `Passes`.
  - `crates/cam-kinematics`: `TableTable::{solve, rotary_solutions, joints, limit_violations}`, and from the 4th-axis plan `solve_locked` and `tool_axis_at`.
  - `crates/cam-surface`: `Stack`, `Part3d`, `search::check_move`, `Stop`.
  - `cam-plan/INTERFACES.md` (findings rule: cut what can be cut safely and name the rest).
- **Upstream.** AGENTS.md hard rules: exact geometry for every decision, no new mesh decisions (`xtask/mesh-decisions`), never crash, layers. Skills: `solidcraft-kernel-rules`, `solidcraft-crash-safety`, `solidcraft-performance`.
- **Kernel.** `kernel-api::record` (`Face.surface` analytic or NURBS, `Face.nurbs`, pcurves, `Edge.curve`) and `Queries::{face_surface_closest, query_face_uv}`, for normals and rulings on the exact faces.
- **Public maths and sources.** No GPL-family CAM code is read.
  - Ruled surfaces and rulings: do Carmo, *Differential Geometry of Curves and Surfaces*.
  - Flank milling with the tool touching the ruling at two points: Redonnet, Rubio and Dessein, "Side milling of ruled surfaces", Int J Adv Manuf Tech 1998. Also Bedi et al., "Flank milling with flat end milling cutters", CAD 1997.
  - Lead and tilt in the contact frame (feed direction, normal, side): Choi and Jerard, *Sculptured Surface Machining*, 1998.
  - Torus-to-surface contact for a bull nose: the same book.
  - Bézier subdivision and convex hulls: Piegl and Tiller, *The NURBS Book*.
  - Haas: G234 (tip in the part frame, rotaries interpolated so the tip runs straight, F is the tip feed); the UMC-750's published rotary rates (B and C 50°/s max speed, Haas's UMC-750 specification page, haascnc.com machines / universal machine / UMC-750; cited in `umc.rs` when the rate is added there). The UMC-500's rates are not published on its page and stay unconfirmed until read off the machine; until then it uses the UMC-750's, marked unconfirmed.
- **Tried and dropped.**
  - A mesh for gouge checks: forbidden upstream.
  - Choosing B/C per pose without continuity: C flips by 180° near B = 0. `solve` with `previous` and the keep-out cone replace it.
  - Densifying by a fixed step: it can't bound the error. The chord and axis error bounds in step 6 replace it.

## 3. Steps in order

### Step 0: the contract (integrator; every reader reviews)
- **`ToolAxis`**, one of:
  - `Normal { lead, tilt }`
  - `TowardsPoint(Vec3)` / `AwayFromPoint(Vec3)`
  - `TowardsLine { point, dir }` / `AwayFromLine { point, dir }`
  - `Fixed(Vec3)`
  - `Interpolated { keys: Vec<(param, Vec3)> }`
- **`AxisLimits`** (`max_tilt`, `keep_out_from_c: f64`, `max_axis_change_per_mm`, `avoid_holder: bool`), with serde defaults: 2° keep-out pending Q2, holder avoidance on.
- **The three variants filled in:**
  - `Swarf { walls: Vec<String>, floor: Option<String>, passes, axial_passes: u32, axis_shift: f64, limits }`
  - `MultiAxisContour { edges, faces, depth, axis: ToolAxis, limits }`
  - `Flow { face, direction: U | V, stepover | scallop, axis: ToolAxis, limits }`
- Old files: the placeholders' fields stay readable through serde defaults.
- INTERFACES rows.

### Step 1: the contact frame and tool placement (cam-multiaxis; PR 1)
- At a contact point p on a face: normal n (exact, from the face), feed direction f (the path's tangent, projected into the tangent plane), side s = n × f.
- `ToolAxis::Normal { lead, tilt }` turns n about s by the lead, then about f by the tilt. The other modes are closed forms.
- Tip from contact, per cutter (`Stack`'s pieces), with the axis a:
  - **ball** of radius R: tip = p + R·n − R·a;
  - **flat** of radius R: the contact is on the rim, so tip = p + R·unit(n⊥a), where n⊥a is n projected square to a (the lowest rim point is tip − R·unit(n⊥a)). Check: plane z = 0, n = (0,0,1), a = (sin θ, 0, cos θ): n⊥a = (−sin θ cos θ, 0, sin²θ), so unit(n⊥a) = (−cos θ, 0, sin θ), and the tip sits R·sin θ above the plane and the rim's lowest point is on it. A minus sign here puts the tip 2R·sin θ too low, a gouge (Verify Vera);
  - **bull** (R, corner r): the torus contact, closed form.
- Tests:
  - On a plane or a sphere, the closed forms put the cutter tangent to the surface, with the distance checked exactly.
  - Lead and tilt are recovered from the placed axis.
  - Flat end mill on the plane z = 0 at tilts 0°, 10°, 45° and 80°: the lowest rim point is at z = 0 within 1e-9 and no point of the end face is below it (the sign check above).

### Step 2: the exact pose check (cam-surface extension, with Theo; PR 2)
- `search::check_pose(part, stack, tip, axis) -> Clear { gap } | Touch { piece, at, depth }`: the tool's pieces at any orientation against the part's Bézier patches. `gap` is a certified lower bound on the distance from the tool to the part, which `check_sweep` needs.
- **When a touch is a gouge** (named rule). The intended contact also comes back as a Touch, so the strategies read it this way: the flutes, grown by the stock to leave, going into any face by more than the tolerance is a gouge; any penetration at all by the shank, neck or holder is a gouge. Everything else is the intended contact. This check runs again after *every* change to the axis: the keep-out push, the holder tilt-away and the smoothing blend (step 6), not only after blends.
- The tool's convex pieces go into the part's frame, never the part into the tool's, so `Part3d` is built once per setup.
- It uses the same certified branch and bound over patch hulls as `check_move`.
- `check_sweep(pose0, pose1)` proves a move clear when the certified gap exceeds the farthest any point of the tool moves between the poses: the straight tip plus the axis turn times the piece's reach, the same rule as the machine-simulation plan's step 5. **The turn is bounded from the motion the machine makes, not from a slerp.** Under G234 the tip moves straight and B and C move linearly in angle, so the bound is |ΔB| + |ΔC| (radians) from the move's two joint sets. When a move is halved, its midpoint pose is the joint-linear one: B and C at their means, the axis from `tool_axis_at`, the tip at the chord's midpoint. Otherwise it halves the move.
- Theo owns `cam-surface`. This plan asks for two functions, and the PR goes through him.

### Step 3: swarf (cam-multiaxis; PR 3; first if Q1 is a)
- **Rulings.** A wall face is ruled when it is a plane, cylinder or cone, or a NURBS of degree 1 in one parameter. The ruling direction comes from the surface itself; no fit is involved.
- **The pass.** It runs along the wall's bottom edge (or the floor's boundary).
  - At each station the tool axis is the ruling, shifted by `axis_shift` if asked.
  - The flank touches the wall at two points of the ruling (the Redonnet two-point placement).
  - The tip sits on the floor, or `passes.bottom` above it.
- **Twisted walls** (non-developable ruled faces) can't be cut exactly by a cylinder flank. The deviation along each ruling is computed with a certified bound by Bézier subdivision. **It is made one-sided, so the flank never goes into the wall:** where the two-point placement would cut into the wall by more than the tolerance, the flank is shifted out along the wall normal until the deepest point is within the tolerance. The error is then material left only. A `Finding` gives the most material left and where, and the pass is still made (the standing rule: cut what is safe and name the rest; it never allows a gouge).
- **Axial passes** split a tall wall into bands along the ruling, deepest last.
- **Linking.** Lead-in and lead-out are tangent arcs in the floor plane. A retract is a move along the axis, then a clearance move.
- **Rotary repositioning rule** (named, tested). On a trunnion the part, fixture and table swing, not the tool, so a tool clear of the part at clearance height does not prove a B/C change clear. Any rotary change larger than `SMALL_REPOSITION` (2°, the swing within which the tool's own clearance bounds the part's motion, proved by the |ΔB| + |ΔC| times the farthest part/fixture point from the pivot) first retracts to machine Z home (G53 Z0, the shop's full-retract habit), then turns B/C, then comes back down. The only other way past this rule is a clean sweep of the part, fixture and table against the tool and head through Simone's machine model; until that exists, the full retract is always used.

### Step 4: multi-axis contour (cam-multiaxis; PR 4)
- The edge chain comes from kernel-api `Edge.curve`, exactly. The contact face for the normal is the one named in `faces`, else the face adjacent to the edge.
- Stations go along the chain. The axis comes from `ToolAxis` in that face's contact frame. The depth is taken along the axis, as a chamfer or trim needs.

### Step 5: flow (cam-multiaxis; PR 5)
- Passes run along the u or v isoparameter lines of the face's exact surface, trimmed by its pcurves.
- Spacing comes from the cross-direction length, so that the scallop height h holds. For a ball that is `s = 2√(h(2R − h))` at the local curvature (Lin and Koren). Where the isolines bunch together (a degenerate pole), passes are thinned so the stepover holds, and a `Finding` is given where it can't.
- The axis comes from `ToolAxis`.

### Step 6: the axis field made machinable (cam-multiaxis + cam-kinematics; with every strategy)
- **Holder avoidance** (when `avoid_holder` is on). A station whose `check_pose` touches with the shank or holder is tilted away, in the direction that most increases the gap, within `max_tilt`. If no tilt clears it, the station is skipped, with a `Finding`, and the toolpath links around it.
- **Keep-out around B = 0.** Each axis is solved with `solve(previous)`. If the axis falls inside the keep-out cone of the C axis (in the WCS at C0, which is the WCS Z when the work offset is not rotated), it is pushed out to the cone's edge, in the direction of travel. The tilt this adds is recorded on the move. The tip is re-placed for the new axis, the same contact point kept.
- **Smoothing.** The axis field is limited to `max_axis_change_per_mm`; across a fast change, stations are added and the axis is blended (slerp) by arc length.
- **Re-check.** Every pose whose axis was changed here (keep-out push, holder tilt-away, blend) goes through `check_pose` again under the gouge rule of step 2. A pose that fails is moved back toward its original axis, or skipped with a finding; it is never kept.
- **Rotary rate.** The UMC-750's B and C are 50°/s (Haas's UMC-750 specification page; the UMC-500 uses the same until confirmed). A move whose rotary change at the programmed tip feed would exceed that becomes a finding saying the machine will slow there, and the cycle-time estimate uses the slower rate.
- **Densify for TCPC.** Under G234 the tip runs straight in the part, and B and C run linearly in angle between blocks. Two errors are bounded per move, and a move is split until both are within tolerance:
  - the tip chord against the intended path (for a curved path, its sagitta);
  - the axis error, between the axis that linear-in-(B, C) interpolation gives and the slerp of the two axes, measured as an angle times the flute length (how far the cutting edge strays).
- **Every pose** goes through `TableTable::joints(previous)` and `limit_violations`. B outside −35°/+120° or a linear joint out of travel becomes a `Finding` per move, marked nominal while `pivot_is_nominal()`.

### Step 7: post (Paul, cam-post)
- Moves with a varying `axis` post under G234: B and C from `TableTable::solve(previous)`, XYZ the tip in the part frame, F the tip feed (Haas G234 page). Paul cites the section.
- C winding and rollover follow the 4th-axis plan's Q2 and the setting from ProShop-project issue #23.

### Step 8: simulation (Simone)
The posted program is replayed through the machine-simulation plan: tool, holder and head against stock, part, fixtures, trunnion and platter, with travel at every sample. Nothing reaches a machine until the replay is clean on that machine's model with the measured pivot.

## 4. Budget
- **Reference part:** a 100 × 100 × 60 mm block with four 5°-drafted walls, swarf, 10 mm flute length, 0.01 mm tolerance. About 400 stations a wall, each with one `check_pose` (branch and bound over about 50 patches) and one `solve` (about 1 µs). Target under 1 s on one core, run off the window thread and cancellable (`Stop`).
- **Flow on a 50 × 50 mm free-form face** at 0.005 mm scallop: about 100 passes × 500 stations = 50,000 poses. Target under 10 s, parallel across passes (rayon is already in the workspace), cancellable.
- **Memory:** `Part3d` is built once per setup; poses are streamed into the toolpath.
- No mesh at any step.

## 5. Failure modes (what George sees; hostile input never panics)
- **A wall that isn't ruled:** refused at pick time with the reason ("this face is curved both ways; use Flow").
- **Twisted wall beyond tolerance:** findings along the wall with the deviation in mm (inch on screen). The pass is still made.
- **A station no tilt can clear:** skipped, with a finding, and linked around.
- **Tool axis needing B beyond −35°/+120°:** a finding per move. The rest of the toolpath is kept.
- **Near B = 0:** the keep-out cone pushes the axis out. Where the keep-out is 0, a rotary-rate finding is given.
- **Nominal pivot:** every travel finding and the simulation say "nominal".
- **NaN, zero tolerance, empty picks:** errors, never a panic.

## 6. Tests (hand-made, analytic; no vendor models or posted programs in the repository)
- **Contact frame:** a plane and a sphere with ball, flat and bull. Placed tools are tangent (exact distance 0 within 1e-9), and lead and tilt are recovered.
- **Swarf, plane wall with 5° draft:** the axis equals the ruling at every station, and the deviation is exactly 0.
- **Swarf, cylinder wall:** the flank touches along the whole ruling, so the deviation is 0.
- **Swarf, hyperbolic paraboloid z = xy over [0,1]²** (ruled, twisted): the two-point deviation matches the closed form from Redonnet 1998 for this surface, within 1e-6.
- **Multi-axis contour:** a circular edge on top of a cylinder, with the axis normal plus a 45° tilt. Every tip is at the expected radius and height.
- **Flow on a sphere of radius 50 with a ball of radius 5:** every tip is at distance 55 − 5 from the centre along the axis line, and the measured scallop is within h.
- **Keep-out:** a path crossing straight over the C axis never puts an axis inside the cone, and B never changes sign mid-path.
- **Densify:** for random pose pairs, both error bounds hold after splitting, checked by the test from the joints, not trusted from the generator.
- **Swarf never gouges a twisted wall:** on z = xy, no point of the shifted flank is inside the surface by more than the tolerance (sampled densely and checked by the exact distance), and the finding's material-left amount matches the shift.
- **Gouge rule:** a flute touching at the contact passes; the flutes 2 × tolerance into a face, the shank touching, and the holder touching each fail. A keep-out-pushed, tilted-away and blended pose that would gouge is not kept.
- **check_sweep bounds the real motion:** for random joint pairs, every joint-linear intermediate pose's tool points lie within the bound used, and a halved move's midpoint equals the joint-linear midpoint.
- **Rotary repositioning:** a B change of 30° between passes is preceded by a retract to machine Z home in the toolpath; a 1° change is not.
- **Kinematic round trip:** `forward(joints)` gives back every pose.
- **Hostile:** each new strategy has a `hostile_params_never_panic` entry.
- **At the shop (outside the repository):** George compares with Fusion's program on Q3's parts, then runs an air cut on the UMC-750 with Settings 255-257 in and his go, after 3+2 jobs have run on real parts (role rule).

## 7. Release
1. Step 0 contract PR (integrator), reviewed by Finn, Theo, Paul, Simone and Wren.
2. PR 1, contact frame and placement (Vera).
3. PR 2, `check_pose` / `check_sweep` in cam-surface (Theo reviews, then Vera).
4. PR 3, swarf with step 6 (Vera, with Simone replaying a posted swarf program).
5. Paul's G234 post PR for varying axes.
6. PRs 4 and 5: multi-axis contour and flow, in Q1's order.
7. Tilt 3D for the existing 3D finishing strategies: a later plan, once step 6 has proved itself.

Workspace forms are Wren's, after PR 3.
