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
2. **Machine body models.** (a) Build each machine's moving and fixed bodies from simple exact shapes (boxes, cylinders, cones) sized from Haas's published layout drawings and spec pages: the head and spindle nose, the trunnion, the platter, the table, the travel envelope. Clearances are reported to those shapes, a little larger than the real metal. (b) Use full 3D models of the machines, from STEP files George or Haas supplies. Pick (a) first. It is exact, fast and buildable now. (b) is welcome on top, wherever a model exists (step 4).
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
  - `role`: `Head` | `SpindleNose` | `Table` | `Trunnion` | `Platter` | `Enclosure` | `Other`;
  - `shape`: `Primitives(Vec<Primitive>)` or `File { path, sha256 }`;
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
- **Paul's tests:** every program our post writes reads back to the motions it posted from. A round trip on every post test fixture.

### Step 2: the replay (cam-sim, new module `machine`)

`replay(read_back, machine, kinematics, setup, cancel) -> MachinePath`: the machine's joint values (head axes, then table axes) along the program, sampled finely enough to check.

- **What the control computes is what we compute**, per mode:
  - `Machine`: the program words are the joints.
  - `Work`: the joints are the work offset plus the words. Rotaries are taken as given; the offset is the setup's WCS through the machine's work offset.
  - `Dwo`: Haas moves the plane with the rotaries. The joints come from the words through `TableTable::table_rotate` with the pivot.
  - `Tcpc`: the words are the tool tip in the part. The joints come from `TableTable::joints` with the H length, B and C from the words.
- **How a move runs between blocks**, per mode, from Haas's G234 and G00 pages:
  - Under TCPC the tip runs straight in the part while B and C run linearly in angle.
  - G01/G02/G03 without TCPC run straight or round in the joints.
  - G00 follows George's call 1: `PerAxis` is checked as the whole family of paths (see step 5).
- **Sampling** is never by wall-clock. A move is cut into steps so that no point of the tool, holder or a machine body travels more than `pose_step` (default 1 mm), using the lever arm of each body about each rotary. Arcs are cut to `chord_tol`.
- **Travel limits:** each joint is checked at every sample against its `Axis.limits`. A rotary under TCPC is unwound as the control does (C continuous on the UMC). A limit crossed between two samples is found exactly, since joints run linearly in each step. Each one gives `EventKind::OutOfTravel { axis, value }` with the line.
- A `Pose` per sample: the joints, the line, the time from the feed (as `time.rs`), and the tool tip and axis in the WCS by forward kinematics, for step 6.

### Step 3: the kinematics side (Finn, through the integrator)

- An adapter `impl MachineKinematics for TableTable`, the one memory already lists. Then `body_transforms(joints)` gives one rigid pose per axis, local to machine, which places every `MachineBody` with `on: Axis(address)`.
- **A vertical mill builder** beside `umc_750`/`umc_500`: `haas_vertical(name, travel, table, nose_to_table)` for the VF-2SS, the VM-3s, VF-9, VM-6 and SMM2SS. It uses three linear axes on the head with the table fixed (on a Haas VF the table carries X and Y; the builder says which, from Haas's drawings) and `ThreeAxis` kinematics. Numbers come from Haas's spec pages, with sources per number, as `umc.rs` does.
- **Machine bodies per machine** (Primitives, from layout drawings):
  - the spindle nose and head housing (as far up as the travel can bring them near the work);
  - the table, or the UMC trunnion cradle and platter;
  - the travel envelope as a finding rather than a body.

  Finn owns the numbers; this plan owns how they are checked.

### Step 4: what moves, and what it can hit

At each sample, everything is placed in machine coordinates:

- **Tool, shank and holder:** `Cutter` at the spindle gauge line, placed by the head's pose.
- **Head bodies** (`Head`, `SpindleNose`) by the head axes' poses.
- **Table bodies** (`Table`, `Trunnion`, `Platter`) by the table axes' poses.
- **Riding on the table** (moved with the platter on a UMC):
  - the fixtures, as stream I's `place` puts them in the WCS;
  - the in-process stock (`process::run` with `StockModel::Conservative`, so a holder is never let through stock that is really there);
  - the part (`PartSolid`).

The pairs checked:

| Moving | Against | Finding |
|---|---|---|
| Flutes, on a feed | part (grown by stock to leave) | `Gouge` (as cam-sim today) |
| Flutes, on a rapid; shank and holder, always | stock, part, fixtures | `RapidIntoStock`, `StockCollision`, `PartCollision`, `FixtureCollision` |
| Tool, holder | table, trunnion, platter | new `MachineCollision { part, body }` |
| Head, spindle nose | table, trunnion, platter, fixtures, stock, part | new `MachineCollision { part: Head, body }` |
| Trunnion and platter swinging (B) | head bodies, fixed frame bodies | `MachineCollision` |

### Step 5: how a pair is checked (the same conservative rules as cam-sim)

- **Never a mesh.** Machine bodies are exact primitives, or exact `PartSolid`s from a STEP model (decision 2 (b)). Tool pieces are `Cutter`'s exact pieces. Stock is the dexel model's boxes, from the conservative copy.
- **At a sample**, a convex-pair distance for primitive pairs (box, cylinder or frustum against box, cylinder or frustum; exact, a GJK-type distance with a certified gap). Where one side is an `Obstacle` (part, fixtures, stock), cam-sim's branch and bound over the other side's surface, as `check_part` does now.
- **Between samples**, a sweep is certified clear when the gap at the start exceeds the farthest any point of either body moves in the step, plus the clearance margin. Otherwise the step is halved, down to `resolution`. So a contact between samples is never missed, and the work grows only where things come close (like `pose_step` today, but proved, not sampled).
- **PerAxis rapids** (decision 1 (a)): the joints may be anywhere in the box spanned by their start and end values. Each body pair is checked against the region swept over that whole box: in its frame, the union of poses over the box of joint values, bounded through the same "farthest any point moves" measure. A rapid that only clears on its straight line is reported as `RapidPathDepends { line }`, a warning naming the rapid. It is not a crash.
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
- **Findings:** `PostDeviation { line, distance, at }` and `PostAxisDeviation { line, angle }`. A missing or extra operation is named.

### Step 7: the display (the "Wire up Simulate and Post buttons" thread)

`MachinePath` carries the samples (joints, line, time, tool tip) and the findings with lines. `MachineScene::at(time)` gives each body's pose and a display mesh per body. Meshes are made once per body from its primitives or file, and are for display only. The stock is shown as `process::run`'s mesh at operation boundaries, cut further on screen from the samples. The panel, line list, readout and slider are that thread's to draw. The run is a command (`cam.simulate` with `machine: true`), off the window thread, and cancellable.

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

- **An unreadable block:** a finding with the line, and the replay carries on from the modal state. If an axis word is unknown, the machine position after it is unknown too, so everything after it is marked "not checked" up to the next full position (`G00 G53 Z0.` or a full XYZBC block).
- **No machine set on the setup, or a machine with no bodies:** travel and the stock/part/fixture checks still run. A finding says that machine bodies were not checked.
- **Nominal pivots, or nominal tool lengths:** a finding on every 5-axis run. Clearances to machine bodies are reported with "nominal" beside them.
- **A pose with no joint values** (TCPC outside reach): `Unreachable` with the line.
- **Cancel:** the path so far is kept and the run is marked incomplete.
- **Too much work** (a pair that never certifies clear within `resolution`): reported as a contact at that depth, the safe side. Never a silent pass.

## 6. Tests (hand-made, analytic; Haas behaviour from Haas's pages)

- **Reader round trip (Paul):** every post fixture reads back to its motions. Each unsupported word gives exactly one finding.
- **Replay:**
  - a 3-axis program on a vertical: the joints equal the words plus the work offset;
  - a 3+2 program under G254: the tool tip in the WCS equals the toolpath's tip at every block, to 1e-9;
  - a TCPC program: the tip stays on the straight line between blocks while B and C turn linearly;
  - a travel limit crossed mid-move is found at the analytic crossing.
- **Pairs:**
  - box/cylinder distances against closed form;
  - a head nose passing a platter at a set gap is clear above the margin and reported below it;
  - a trunnion swing at B = 90 into a primitive head is reported at the analytic angle.
- **Sweeps:** a body moving fast past a thin plate between two samples is still reported (built to trip a sampled check). A PerAxis rapid that clears on its diagonal but not Z-first gives `RapidPathDepends`.
- **Posted against toolpath:** a program with one X word altered by 0.05 gives one `PostDeviation` at that line. A plane rotated by 1° gives deviations through the whole section. Our post's own output gives none.
- **Every check has a test built to trip it** (role rule), and runs in wasm.

## 7. Release

- PRs into `cam` in the order of step 0 to step 7, each passing Vera's review.
- Before any machine sees a program checked this way, George sees a UMC program and a VF-2SS program run in the workspace with the findings. This is a shop acceptance check outside the repository's tests, as the upstream-clean rule asks.
- Until the pivots and tool lengths are measured, the setup sheet says "machine simulation: nominal".

## 8. What is missing per machine

| Machine | Have | Missing |
|---|---|---|
| UMC-750 (5X-01) | travel, B/C limits and directions, nominal pivot, feeds, TCPC/DWO (`umc.rs`) | MRZP Settings 255-257 off the machine; head and spindle nose shape; trunnion cradle and platter shape (500 mm, T-slots); the control's rapid mode; `models` empty |
| UMC-500 (5X-02) | as the 750, platter 400 mm | the same, plus its own rapid and cutting feeds (the 750's are used); confirm it is the SS model (Fusion's Hub names it UMC-500SS, issue #5) |
| VF-2SS, VM-3 (2013, 2017), VF-9, VM-6, SMM2SS | the post (NGC dialect on all) | a `Machine` each: travel, table size and T-slots, spindle nose to table range, rapid and cutting feeds, which axes the table carries, head shape. The 2013 VM-3 is on the older control, and its G-code is the same as far as the post is concerned (George). |
| Mazak VC-Ez 16X | nothing | no post yet (issue #7), so it's out of scope until there is one |

The numbers come from Haas's published spec pages and layout drawings; Finn sources each one. The MRZP values and rapid mode come from the machines through the ProShop project (one issue per question, as before).

## 9. cam-model fields this plan needs

`MachineBody` and `Primitive`, with `Machine.models` read into them; `Machine.rapid`; `Machine.spindle_gauge`; the new `EventKind`s (`MachineCollision { part, body }`, `RapidPathDepends`, `PostDeviation`, `PostAxisDeviation`, `NotChecked { from_line, to_line, why }`). Later, with George's call 3 (b): `Tool.measured_length: Option<f64>` plus its date and source.

## Open questions for other threads (through the integrator)

- **Paul:** is `NcMotion` as above what the reader can give? Do we post anything I haven't listed (G10, G65 macros, M97 subprograms)?
- **Finn:** the vertical builder's shape, who owns the `MachineBody` numbers, and the exact control math for G254 with a measured MRZP. The posted DWO program must not depend on it, but the sim does.
- **Stream I:** is `place` callable per setup with the workholding in the WCS, and does the platter carry it on a UMC (yes, unless a fixture sits off the platter)?
- **Simulate thread:** is `MachinePath` + `MachineScene::at(time)` enough to draw from?
