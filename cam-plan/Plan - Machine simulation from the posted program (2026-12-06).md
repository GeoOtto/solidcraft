# Plan: machine simulation from the posted program (2026-12-06)

Stream E (Sim Simone), written in Planner Polly's format. Verify Vera checks it before any build. The reader is Post Paul's (stream B), the kinematics are Five-axis Finn's (stream D), the display is the "Wire up Simulate and Post buttons" thread's, and the workholding is stream I's (#34/#36). All contracts go through the integrator.

## 1. What it is for, and what George sees

George, 2026-12-06: Fusion runs machine simulation from the post and the machine definition, and he wants the same here. It also closes research gap #8, "verify the posted G-code". Today cam-sim checks the toolpath, which is what we meant to cut. This checks the NC program, which is what the machine will actually do.

What George sees, after pressing **Simulate** with "Machine" ticked:

- **The machine moving through the program.** The head, spindle, holder and tool move; on a UMC the trunnion tilts (B) and the platter turns (C), with the fixtures, stock and part riding on it. The stock is cut as it goes. A slider and play/step controls run through it, and the NC line being run is shown beside the view. Clicking a line jumps there.
- **The axis readout** (X Y Z B C, machine coordinates as the Haas shows them on its position page) with each axis's travel as a bar. A bar turns to a warning when an axis gets near its limit.
- **Findings, listed with their NC line numbers**:
  - an axis past its travel;
  - the head, spindle nose, holder or tool hitting the table, trunnion, platter, fixtures, stock or part;
  - a rapid through material;
  - a block the reader could not read;
  - **posted motion that does not follow the toolpath**: the tool tip more than the tolerance away from where the toolpath put it. This catches a post bug, a wrong work offset or a wrong DWO plane before the machine does.
- **Said plainly when something was not checked**: nominal pivots (MRZP not entered), a machine with no body models, nominal tool lengths, an engraving cycle (G47) checked from the toolpath rather than from the program.
- Per George's standing rule, the toolpaths and the post are never blocked by this. The findings are the answer. A 5-axis program does not leave the computer unchecked, though (cam-sim role rule): the setup sheet and the ProShop filing say whether machine simulation passed, failed or was not run.

George's calls (my pick first). Until he answers, the build goes ahead on the pick.

1. **Rapid moves.** How a Haas runs G00 decides what a rapid can hit. (a) Treat every rapid as the control might run it: each axis at its own rapid rate, so the tool can lead with any axis. The check covers every such path; it is conservative and may warn about a rapid that is in fact fine. (b) Treat rapids as straight lines, which is right only if the control is set to linear rapids. Pick (a), unless the ProShop project confirms the machines run linear rapids. I'll ask the ProShop project which Haas setting is on and what it's set to on each machine.
2. **Machine body models. DECIDED (George, 2026-12-06): his full STEP machine models.** He already uses full STEP models of the machines, and they carry things simple shapes would miss, such as the tool setter probe on the table. So each machine's bodies come from his STEP model, exported once into the shop library folder on K: (as the fixtures are), split into one body per thing that moves: fixed frame (with the probe and anything else bolted down), each linear axis, the trunnion, the platter. The checks are exact on the model's B-rep through the kernel (`PartSolid`), never on its mesh. Simple shapes from Haas's drawings stay as (i) a fast first pass around every STEP body, so the exact check runs only where two bodies come within the margin, and (ii) the fallback for a machine with no STEP model yet, said as a finding. George has STEP models for every one of his machines (2026-12-06). They live as designs in Fusion's machine library (George), so each is exported once as STEP; they are found read-only on his PC first, and George chose (card, 2026-12-06) his own Fusion machine-simulation models (UMC-750 reboot, UMC-500SS, VF-2, VM-3, VF-9 40, Mini Mill 2, and Haas's VM-6 model), exported as STEP with their components into a `Machines` folder at the root of K:. The files stay on K: for shop use and are never committed here (upstream-clean: a neutral STEP file is the only way they enter).
3. **Tool lengths.** (a) Use the tool record's length (stick-out plus holder) and say it is nominal. (b) Read the measured H offsets from the machine or ProShop. Pick (a) now. Being nominal is a finding of its own, like the pivots. (b) is a later Link Lou piece once the shop says where the measured lengths live.

## 2. Read first

- **Contracts:** `crates/cam-model` `Machine` (`head_axes`, `table_axes`, `models`, `pivot_measured`, `tcpc`, `dynamic_work_offset`), `Axis.model`, `Setup.machine`, `Setup.workholding` (#34). `cam-plan/INTERFACES.md`. The cycle contract (`to`, `depth`, `retract` as the absolute R plane).
- **cam-kinematics** (Finn): `TableTable` (`solve`, `joints`, `forward`, `body_transforms`, `table_pose`), `umc_750`, `umc_500`, `with_mrzp`, `pivot_is_nominal`, `WorkOffset`. There is no vertical mill builder yet.
- **cam-sim:**
  - `MachineKinematics`, `ThreeAxis`, `check_travel` (TravelReport), `EventKind::{OutOfTravel, Unreachable}`;
  - `Cutter` (tool, shank and holder pieces);
  - `check_part`'s branch and bound against an `Obstacle`;
  - `process::run` and `StockModel::Conservative`;
  - `PartSolid` (cam-part, #43).
- **cam-post** (Paul): the Haas NGC dialect we write (`haas.rs` module doc), including G00 G53 Z0. retracts, work offsets G54-G59/G110-G129/G154 P, G43 H, G187, G254 after rotaries, G234 H with tip positions, canned cycles with G98, G47, and the hand-load tool change comments.
- **Haas's own documentation** for every behaviour simulated: the G234, G254, G43, G00 and canned cycle pages on haascnc.com (already cited in `haas.rs`), and the machine layout drawings and spec pages for every size (as `umc.rs` cites them). No Fusion machine files, posts or simulation output, per the upstream-clean rule.
- **Upstream rules:**
  - `solidcraft-performance`: long work off the window thread, cancellable, wasm;
  - `solidcraft-crash-safety`;
  - mesh decisions: every collision and travel decision is made on exact shapes, and meshes are for display only. `xtask mesh-decisions` must not grow.

## 3. Steps in order

### Step 0: the contract PR (integrator; every reader reviews)

- **`cam-model` `MachineBody`**, the replacement for the free strings in `Machine.models`. Each has:
  - `id`, `name`, `source` (the drawing or page it was sized from, or George's word);
  - `on`: `Frame` (fixed to the machine) or `Axis(address)` (moves with that axis);
  - `role`: `Head` | `SpindleNose` | `Table` | `Trunnion` | `Platter` | `ToolSetter` | `Enclosure` | `Other`;
  - `shape`: `File { path, sha256, component }` (George's STEP model, the default; `component` names the part of the assembly this body is) or `Primitives(Vec<Primitive>)` (the fallback);
  - `envelope`: `Vec<Primitive>`, simple shapes that hold the whole body, for the fast first pass (made from the model's bounding boxes when the file is read, or sized by hand);
  - `Primitive`: `Box { min, max }` | `Cylinder { base, axis, radius, height }` | `Frustum { base, axis, r0, r1, height }`, each in the body's own frame.

  `Machine.models` stays readable through serde: an old string becomes a `File` with no hash. `Axis.model` then names a `MachineBody` id.
- **`Machine.rapid`**: `Linear` | `PerAxis` (George's call 1). The serde default is `PerAxis`, the conservative side.
- **`Machine.spindle_gauge`**: where the gauge line sits relative to the head bodies, so a tool's length places it. Haas Z is the gauge line, as `umc.rs` says.
- **`Tool`**: nothing new. The gauge length is the stick-out plus the holder segments, as `Cutter` builds it now. A `measured_length` is added only with George's call 3 (b).
- **INTERFACES rows**: `NcMotion` (below, produced by B, read by E), `MachineBody` (produced by D, read by E and G), and the findings kinds.

### Step 1: the reader contract (Paul builds it in cam-post; this plan fixes what it returns)

- **The call:** `read_back(text, machine, tools) -> NcReadBack { motions: Vec<NcMotion>, findings: Vec<NcFinding> }`. It reads only our own dialect. A block it doesn't know is an `NcFinding::Unread { line, text }` and is never skipped silently. Later blocks still read, with the modal state as it stood.
- **Each `NcMotion`** has:
  - `line` (the source line number) and `section` (the operation, from our own comments);
  - `kind`: `Rapid` | `Linear` | `Arc { centre, normal, clockwise }` | `Dwell` | `ToolChange { tool, by_hand }` | `SpindleStop` | `ProgramEnd`;
  - `target`: every axis value after the block, in program words (X Y Z B C);
  - `mode`: `Work { offset }` | `Machine` (G53) | `Dwo { offset }` (G254) | `Tcpc { offset, h }` (G234);
  - `h` (the active length offset number), `feed` (mm/min, or inverse time if we ever post it), `spindle`.
- **Canned cycles are expanded** into their rapids, feeds and dwells per the Haas cycle pages, with G98/G99 and R absolute. G83 and G73 pecks use Q, and G84 tapping becomes a feed down and a feed up at the pitch.
- **G47 (engraving)** is not expanded: its letter shapes are the control's own. It becomes `NcMotion::Engrave { line, depth, extent }` with a finding that says it was checked from the toolpath's engrave moves, which `cam-engrave` already holds, plus the box the text fills.
- **G187** is read and ignored for motion (smoothing stays within its corner tolerance). The tolerance comparison in step 6 allows for it.
- **Paul's answers (2026-12-06):**
  - The arc normal comes from G17/18/19, and the centre from incremental IJK.
  - The mode comes from G54-59 / G154 Pn, G53, G254 (cleared by G255) and G234 H (cleared by G49).
  - `ToolChange { by_hand }` is read from our LOAD Tn BY HAND comments; there is no M06.
  - Under TCPC our post writes a rapid as G01 at the machine's top feed, and the reader marks it as `Rapid` by that value. The replay runs it as a TCPC move (the tip straight in the part), not as a PerAxis G00.
  - `Dwell` appears only inside expanded G82/G89 (P in seconds).
  - `section` comes from the operation comment before each toolpath.
  - Modal words with no motion are read: G20/21, G17-19, G40, G80, G90, G94, G98, G187 E, M01, M03/M05, M08/M88/M83/M09, a T alone (prestage), M30. G53 Y0. at program end is a `Machine` motion.
  - Cutter comp: with Wear or InverseWear, the posted XY is the nominal centre and is read as is. With Control, the posted XY is the profile, so a finding says it was checked from the toolpath's centre path (like G47).
  - Not posted today: G10, G65, M97, G93, probing. Each gets a reader arm, or a refusal plus a finding, in the PR that adds it.
- **Paul's tests:** every program our post writes reads back to the motions it posted from. A round trip on every post test fixture.

### Step 2: the replay (cam-sim, new module `machine`)

`replay(read_back, machine, kinematics, setup, cancel) -> MachinePath`: the machine's joint values (head axes, then table axes) along the program, sampled finely enough to check.

- **What the control computes is what we compute**, per mode:
  The tool length L(H) is the active G43/G234 H value (the gauge line to the tip; nominal from the tool record until George's call 3 (b)), and is 0 with G49. Z is the spindle direction in machine coordinates.
  - `Machine` (G53): joints = words. G53 positions the gauge line, so H plays no part.
  - `Work`: joints = O + words + L(H)·Z, where O is the setup's work offset in machine coordinates. Rotaries are taken as given.
  - `Dwo` (Finn, 2026-12-06): the work offset O is probed at B0 C0. B's line is parallel to Y at X = S255, Z = S257; C's line is vertical at B0 through X = S255, Y = S256. Then O' = A_B(b)(A_C(c)(O)), and the words are machine-aligned from O': joints = O' + words + L(H)·Z. Finn adds `TableTable::dwo_joints(words, angles)`. The order is right (C turns on the platter, which rides the trunnion). The signs follow what George confirmed on the UMCs: B turns about direction (0, −1, 0), so B+90 faces the platter to −X; C turns about (0, 0, −1), so C+ is clockwise seen from above. The test is a point on the platter edge at B90 C90, checked against those two facts by hand, not against the code.
  - `Tcpc`: the words are the tool tip in the part. Finn adds `TableTable::tcpc_joints(words, angles)`: the tip placed through the table pose, then joints = that point + L(H)·Z, with B and C from the words.
  - The posted words never contain the pivot P; the simulated joints do. So one function per mode, and the replay calls it. Open for George on Monday: how Settings 255-257 show on the control (units, sign, measured from home); `with_mrzp` takes mm in machine coordinates.
- **How a move runs between blocks**, per mode, from Haas's G234 and G00 pages:
  - Under TCPC the tip runs straight in the part while B and C run linearly in angle.
  - G01/G02/G03 without TCPC run straight or round in the joints.
  - G00 follows George's call 1: `PerAxis` is checked as the whole family of paths (see step 5). Under G254 and G234 the rotaries move too. How the control moves B and C on a G00 in each mode is taken from Haas's G00, G234 and G254 pages and written into the module doc with each source. Until a page says otherwise, B and C are treated as free anywhere between their start and end values, independent of the linear axes. That is the joint box below, and it is the conservative reading.
- **Sampling** is never by wall-clock. A move is cut into steps so that no point of the tool, holder or a machine body travels more than `pose_step` (default 1 mm), using the lever arm of each body about each rotary. Arcs are cut to `chord_tol`.
- **Travel limits:** each joint is checked at every sample against its `Axis.limits`. A rotary under TCPC is unwound as the control does (C continuous on the UMC). A limit crossed between two samples is found exactly, since joints run linearly in each step. Each one gives `EventKind::OutOfTravel { axis, value }` with the line.
- A `Pose` per sample: the joints, the line, the time from the feed (as `time.rs`), and the tool tip and axis in the WCS by forward kinematics, for step 6.

### Step 3: the kinematics side (Finn, through the integrator)

- An adapter `impl MachineKinematics for TableTable`, the one memory already lists. Then `body_transforms(joints)` gives one rigid pose per axis, local to machine, which places every `MachineBody` with `on: Axis(address)`.
- **A vertical mill builder** (Finn, 2026-12-06): `haas_vertical(VerticalSpec { id, name, travel, table, nose_to_table: (min, max), max_rpm, rapid, cut })`, a source per number, values in mm, plus named `vf_2ss()`, `vm_3_2013()`, `vm_3_2017()`, `vf_9()`, `vm_6()`, `smm2ss()`. On a Haas VF/VM the head carries Z, the saddle Y and the table X: `head_axes [Z]`, `table_axes [Y, X]`.
- **New `Cartesian` kinematics in cam-kinematics** (Finn): joints in the Machine's order, Haas machine coordinates; a table-carried linear axis moves its body by −j·d. Same `joints` / `forward` / `body_transforms` / `limit_violations` as `TableTable`. cam-sim's `ThreeAxis` is wrong for real machines (it zips X,Y,Z against Z,Y,X in `check_travel`, and moves every body with the head), so it becomes test-only, and `check_travel` goes through the adapter. Both `MachineKinematics` adapters stay in cam-sim.
- **Machine bodies per machine:** from George's STEP model where he has one (decision 2), split by what moves. Where there is none, Finn's primitives from Haas's drawings. Haas's drawings don't give the head housing, so those primitives are conservative (a false alarm, never a miss); Finn asks the ProShop project for the spindle nose diameter, the head width at the nose and the UMC cradle cheeks. Finn owns the numbers and the split; this plan owns how they are checked.
- **Splitting a STEP model** is an explicit mapping per machine in the library file: each STEP component is named and assigned to `Frame` or to an axis address. A component left unmapped never defaults to the fixed frame, because a moving part checked as fixed would miss its collisions. Any unmapped component refuses that machine's bodies, with the finding "machine bodies not checked: component <name> not assigned". Nothing is guessed.

### Step 4: what moves, and what it can hit

At each sample, everything is placed in machine coordinates:

- **Tool, shank and holder:** `Cutter` at the spindle gauge line, placed by the head's pose.
- **Head bodies** (`Head`, `SpindleNose`) by the head axes' poses.
- **Table bodies** (`Table`, `Trunnion`, `Platter`) by the table axes' poses.
- **Fixed to the machine frame:** whatever George's model has bolted down there, the tool setter probe first among them (decision 2). Checked against the tool, holder and head like any machine body.
- **Riding on the table** (moved with the platter on a UMC):
  - the fixtures, as stream I's `place(&setup.workholding, &setup.stock, stock_box)` puts them: a pure function per setup, every frame and box in that setup's WCS (fixtures, bodies by model body name with the model→WCS frame, parallels as WCS boxes from stream I's next PR). `stock_box` is needed only for Body / FromSetup stock. On a UMC all workholding rides the platter, so WCS→machine through the C pose ∘ work offset moves all of it (an off-platter fixture would need a new model flag; not needed today). The engine wrapper is `cam.setup.placement` (PR #62); kernel-backed obstacles per fixture body come after it;
  - the in-process stock (`process::run` with `StockModel::Conservative`, so a holder is never let through stock that is really there);
  - the part (`PartSolid`).

The pairs checked:

| Moving | Against | Finding |
|---|---|---|
| Flutes, on a feed | part (grown by stock to leave) | `Gouge` (as cam-sim today) |
| Flutes, on a rapid; shank and holder, always | stock, part, fixtures | `RapidIntoStock`, `StockCollision`, `PartCollision`, `FixtureCollision` |
| Tool, holder | table, trunnion, platter, tool setter and other frame bodies | new `MachineCollision { part, body }` |
| Head, spindle nose | table, trunnion, platter, tool setter, fixtures, stock, part | new `MachineCollision { part: Head, body }` |
| Trunnion and platter swinging (B) | head bodies, fixed frame bodies | `MachineCollision` |

### Step 5: how a pair is checked (the same conservative rules as cam-sim)

- **Never a mesh.** Machine bodies are exact `PartSolid`s from George's STEP model (decision 2), or exact primitives where there is no model. Tool pieces are `Cutter`'s exact pieces. Stock is the dexel model's boxes, from the conservative copy.
- **Speed with full models (two passes).** A pair is first checked against the bodies' `envelope` primitives, which is cheap. Only where the envelopes come within the margin does the exact check on the B-rep run, and there `PartSolid` already skips faces by their boxes.
  - **An envelope must provably hold its body.** One made from the kernel's loose face boxes is a true superset. A hand-sized one is checked on load against the body's exact box. A body that pokes out of its envelope is refused for the fast pass: it gets the exact check everywhere, and a finding says so. A whole machine model has thousands of faces, and nearly every sample is decided by the first pass. The budget in section 4 is held by a test that counts exact solves on a full program, not by the clock.
- **At a sample**, a convex-pair distance for primitive pairs (box, cylinder or frustum against box, cylinder or frustum; exact, a GJK-type distance with a certified gap). Where one side is an `Obstacle` (part, fixtures, stock), cam-sim's branch and bound over the other side's surface, as `check_part` does now.
- **Between samples (relative motion, summed over both bodies).** A step is certified clear only when g₀ > d_A + d_B + margin.
  - g₀ is the gap at the start of the step, and it must be a certified LOWER bound: the exact primitive distance, or `PartSolid`'s certified bound. Never a sampled or mesh distance.
  - d_A and d_B are each body's largest point displacement over the step. For each rotary the body rides, that is |Δθ| × the largest distance from that rotary's axis to any point of the body's envelope. Add the length of the linear moves, and sum along the chain of axes carrying it.

  Otherwise the step is halved, down to `resolution`. So a contact between samples is never missed, and the work grows only where things come close.
- **PerAxis rapids** (decision 1 (a)): the joints may be anywhere in the box spanned by their start and end values. Each body pair is checked against the region swept over that whole box: in its frame, the union of poses over the box of joint values, bounded through the same d_A + d_B measure, with each rotary's lever arm taken over its whole range in the box. A rapid that only clears on its straight line is reported as `RapidPathDepends { line }`, a warning naming the rapid. It is not a crash.
- **Tolerances:** `clearance_margin` (default 1 mm to machine bodies, 0 to the part and fixtures as cam-sim), `tolerance` and `resolution` as `PartCheckOptions`, `pose_step` 1 mm.

### Step 6: posted motion against the toolpath (research gap #8)

For each operation, compare the posted tool tip and axis (from step 2's forward kinematics) with the toolpath it was posted from (`Toolpath.moves` in its work plane, as cam-sim reads it):

- **Both directions, within `post_tol`** (default 0.01 mm plus G187's corner tolerance where it is on, plus the post's arc tolerance):
  - every posted feed sample lies within it of the toolpath's polyline;
  - every toolpath feed sample lies within it of the posted path.

  This catches a dropped, added or misplaced move, and a wrong plane or offset.
- **The tool axis** within `axis_tol` (0.05°) on 5-axis moves.
- **Rapids are compared only at their ends**: the same safe heights and the same plunge points.
- **Feeds** compared per move, within rounding of the posted words.
- **Spindle speed and the active work offset** compared per operation: the posted S word against the operation's speed, and the posted G54-G59 / G110-G129 / G154 P against the setup's work offset. A wrong offset is exactly the post bug this is meant to catch. Findings `PostSpindle { line }` and `PostWorkOffset { line, posted, setup }`.
- **Findings:** `PostDeviation { line, distance, at }` and `PostAxisDeviation { line, angle }`. A missing or extra operation is named.

### Step 7: the display (the "Wire up Simulate and Post buttons" thread)

What the Simulate thread needs to draw from (their answer, 2026-12-06), all as plain data:

1. **`MachinePath`** has the total duration. For any time it gives the NC line index (into the posted program text they hold) and every axis value. It also has a line → start time map, for click-to-jump.
2. **Each axis** carries its limits and a near-limit margin (`Axis.limits`, plus `near_limit` per axis, default 5% of travel or 10° on a rotary), so the readout bars can warn.
3. **Findings** carry the NC line, the time and the bodies involved (body ids and names) as plain data. That thread words them for George.
4. **`MachineScene::at(time)`** gives each body's transform by body id. Display meshes are made once per body (from its STEP file or primitives), uploaded once, and are for display only. The cut stock at that time is given if cheap; otherwise `process::run`'s mesh at operation boundaries, and the thread draws that.
5. **The build is cancellable** (`&dyn Fn() -> bool`) with progress (fraction of program time replayed), runs off the window thread as a command (`cam.simulate` with `machine: true`), and `at(time)` is cheap enough to call every frame while scrubbing (a binary search on sample times plus one forward-kinematics call, no geometry).

The panel, line list, readout and slider are that thread's to draw.

## 4. Budget

- **cam-model contract PR:** small.
- **Paul's reader:** a few hundred lines plus round-trip tests.
- **Finn:** the adapter, the vertical builder and body numbers.
- **cam-sim `machine`:**
  - replay and limits: one PR;
  - the pair checks and swept certification: one PR;
  - PerAxis rapids: one PR;
  - the posted-vs-toolpath comparison: one PR.
- **The display:** the Simulate thread.

The work is bounded by `pose_step` and `resolution`, never by time. A typical 30-minute program runs well under a minute.

## 5. Failure modes (what George sees; hostile input never panics)

- **An unreadable block:** a finding with the line, and the replay carries on from the modal state. If an axis word is unknown, the machine position after it is unknown too, so everything after it is marked "not checked" up to the next full position (`G00 G53 Z0.` or a full XYZBC block). Every sample inside a not-checked stretch is excluded from any "passed" summary. If a program has any such stretch, the setup sheet and the ProShop filing say "machine simulation: incomplete (lines a–b not checked)", never "passed".
- **No machine set on the setup, or a machine with no bodies:** travel and the stock/part/fixture checks still run. A finding says that machine bodies were not checked.
- **Nominal pivots, or nominal tool lengths:** a finding on every 5-axis run. Clearances to machine bodies are reported with "nominal" beside them.
- **A pose with no joint values** (TCPC outside reach): `Unreachable` with the line.
- **Cancel:** the path so far is kept and the run is marked incomplete.
- **Too much work** (a pair that never certifies clear within `resolution`): reported as a contact at that depth, the safe side. Never a silent pass.

## 6. Tests (hand-made, analytic; Haas behaviour from Haas's pages)

- **Reader round trip (Paul):** every post fixture reads back to its motions. Each unsupported word gives exactly one finding.
- **Replay:**
  - a 3-axis program on a vertical: the joints equal the words plus the work offset;
  - a G43 H move on a vertical: the Z joint equals offset + word + L(H), against hand arithmetic;
  - a point on the platter edge at B90 C90 lands where George's confirmed directions put it (B+90 faces −X, C+ clockwise from above);
  - a 3+2 program under G254: the tool tip in the WCS equals the toolpath's tip at every block, to 1e-9;
  - a TCPC program: the tip stays on the straight line between blocks while B and C turn linearly;
  - a travel limit crossed mid-move is found at the analytic crossing.
- **Pairs:**
  - box/cylinder distances against closed form;
  - a head nose passing a platter at a set gap is clear above the margin and reported below it;
  - a trunnion swing at B = 90 into a primitive head is reported at the analytic angle.
- **Sweeps:** a body moving fast past a thin plate between two samples is still reported (built to trip a sampled check). A body on the platter far from the C axis, turning a small angle into a wall, is reported (built to trip a check that leaves out the lever arm).
- **Envelopes and mapping:** a hand-sized envelope one millimetre too small is refused for the fast pass, and the collision it hides is still found. A STEP model with one unmapped component gives "machine bodies not checked".
- **Incomplete runs:** a program with an unreadable axis word is never summed up as "passed". A PerAxis rapid that clears on its diagonal but not Z-first gives `RapidPathDepends`.
- **Posted against toolpath:** a program with one X word altered by 0.05 gives one `PostDeviation` at that line. A plane rotated by 1° gives deviations through the whole section. G55 posted where the setup says G54 gives `PostWorkOffset`. Our post's own output gives none.
- **Every check has a test built to trip it** (role rule), and runs in wasm.

## 7. Release

- PRs into `cam` in the order of step 0 to step 7, each passing Vera's review.
- Before any machine sees a program checked this way, George sees a UMC program and a VF-2SS program run in the workspace with the findings. This is a shop acceptance check outside the repository's tests, as the upstream-clean rule asks.
- Until the pivots and tool lengths are measured, the setup sheet says "machine simulation: nominal".

Vera's plan check (d0de4e37, 2026-12-06): OK to build in the stated order, with her eight points written in above (H in every joint formula, DWO signs, relative-motion sweeps, envelopes proved, explicit STEP mapping, G00 rotaries, incomplete runs, spindle and work offset).

## 8. What is missing per machine

| Machine | Have | Missing |
|---|---|---|
| UMC-750 (5X-01) | travel, B/C limits and directions, nominal pivot, feeds, TCPC/DWO (`umc.rs`) | MRZP Settings 255-257 off the machine; George's STEP model of the machine (he has it; copy to K: on his OK); the control's rapid mode; `models` empty |
| UMC-500 (5X-02) | as the 750, platter 400 mm | the same, plus its own rapid and cutting feeds (the 750's are used); confirm it is the SS model (Fusion's Hub names it UMC-500SS, issue #5) |
| VF-2SS, VM-3 (2013, 2017), VF-9, VM-6, SMM2SS | the post (NGC dialect on all); Finn's `haas_vertical` builders (coming) | George's STEP model (he has one for every machine; copy to K: on his OK). The 2013 VM-3 is on the older control, and its G-code is the same as far as the post is concerned (George). |
| Mazak VC-Ez 16X | nothing | no post yet (issue #7), so it's out of scope until there is one |

The numbers come from Haas's published spec pages and layout drawings; Finn sources each one. The MRZP values and rapid mode come from the machines through the ProShop project (one issue per question, as before).

## 9. cam-model fields this plan needs

`MachineBody` (with `File { path, sha256, component }`, `envelope` and role `ToolSetter`) and `Primitive`, with `Machine.models` read into them; `Axis.near_limit`; `Machine.rapid`; `Machine.spindle_gauge`; the new `EventKind`s (`MachineCollision { part, body }`, `RapidPathDepends`, `PostDeviation`, `PostAxisDeviation`, `PostSpindle`, `PostWorkOffset`, `NotChecked { from_line, to_line, why }`). Later, with George's call 3 (b): `Tool.measured_length: Option<f64>` plus its date and source.

## Open questions for other threads (through the integrator)

- **Paul:** answered 2026-12-06 (step 1). Step 0 is being built on branch `cam-model-machine-bodies`. The new EventKinds stay in cam-sim.
- **Finn:** answered 2026-12-06 (steps 2 and 3).
- **Stream I:** answered 2026-12-06 (step 4).
- **Simulate thread:** answered 2026-12-06 (step 7).
- **George:** answered, he has STEP models for every machine. Still to do: find them read-only on his PC, then his OK to copy them to K:.
