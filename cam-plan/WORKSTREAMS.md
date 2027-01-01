# SolidCraft CAM: parallel workstreams

> **Checked 2027-01-01.** Names, branches and owners below are from December 2026. Who does what now, and which rules changed, is in `cam-plan/README.md`, *Where this stands*. Where the two differ, that page is right.

Each brief below is self-contained. Every stream first reads `AGENTS.md`, `cam-plan/INTERFACES.md`
and `crates/cam-model`, works on its own branch off `cam` (named `cam-<stream>`: git cannot hold `cam/<stream>` beside `cam`), and opens pull requests into `cam`.
The integrator thread owns `crates/cam-model`, this folder and the roadmap
(https://claude.ai/artifact/P8enKK6r651eznQwkAfk5V). Role files for these streams are written by a
separate thread on `cam`; where they differ from this file, raise it with the integrator.

Shop facts every stream may need: Haas mills VM-3 (2013, Classic control), VM-3 (2017), VF-9,
VM-6, VF-2SS, SMM2SS, all others on the Haas Next Generation Control (NGC); Haas UMC-750 and
UMC-500 (2020), B/C trunnion, NGC with TCPC (G234) and DWO (G254) on; a Mazak VC-Ez 16X
(SmoothEz). The shop programs in inches. One Haas NGC post serves every Haas, the 2013 VM-3
included (George, 2026-12-05).

## A. Tool libraries (`cam-tool-library`, crate `crates/cam-library`)
Read and write `cam-model` `ToolLibrary` JSON files; a library panel lists tools by number with
their geometry, holder and presets; a re-import compares by tool id and shows added, changed and
removed tools before replacing anything. Units: store mm, show the design's units. Hand-made test
libraries only (inch and metric tools, every `ToolKind`, holders with several segments).
Out of scope here: how the shop exports its existing libraries; that is an add-in in the ProShop
project writing this JSON, requested through its question inbox by the integrator.
Interfaces: `ToolLibrary`/`Tool` as defined; propose any field change to the integrator.

## B. Posts and G-code (`cam-post-haas`, crate `crates/cam-post`)
A post framework (Toolpath + Tool + Machine + Setup in, program text out) and the Haas NGC mill
post, from Haas's public programming documentation: program header, tool change with T/M06,
G43 H, spindle and coolant, G54-G59 and G154 P offsets, G0/G1/G2/G3 with arcs split at quadrants
where needed, canned cycles G81/G82/G83/G73/G84/G85, G187 smoothing, inch output (G20) with
correct rounding, 3+2 through DWO G254 or G68.2-style tilted planes as Haas documents them, and
simultaneous 5-axis through TCPC G234 for the UMC B/C machines. Then a Mazak SmoothEz post.
Tests: analytic toolpaths in, expected text out, written by hand from the manual.
Interfaces: reads `Toolpath`, `Tool`, `Machine`, `Setup`; needs D's inverse kinematics for B/C
values (agree a function signature with D: tool axis in WCS -> (B, C) solutions within limits).

## C. Toolpath strategies (`cam-toolpath-2d`, crate `crates/cam-toolpath`)
Stage 2 strategies on planar regions read through `kernel-api`: face, 2D contour (inside, outside,
on, with lead-ins and ramps), 2D pocket, slot, 2D chamfer, drill point lists, then 2D adaptive
(constant engagement). Exact offsets of lines and arcs (no meshes for decisions), multiple depths,
stock to leave, linking with retract/clearance heights. Output `Toolpath`. Tests: analytic parts
(rectangles, circles, slots, islands) with expected lengths, engagement and gouge-free checks.
Later streams take 3D surfacing (Stage 4) and multi-axis (Stage 5) once this lands.
Interfaces: reads `Operation`, `Setup`, `Tool`; writes `Toolpath`. Coordinates the gouge checks it
needs with E.

## D. Machines and 5-axis kinematics (`cam-kinematics-5x`, crate `crates/cam-kinematics`)
Machine definitions in `cam-model` `Machine` for the UMC-750 and UMC-500 from Haas's published
specifications (travels, B tilt range, continuous C, pivot geometry); forward and inverse
kinematics for table-table B/C; choosing between the two inverse solutions, unwinding C, avoiding
the singularity at B = 0; 3+2 frame maths (tilted plane -> B, C and the rotated WCS); limit checks.
Tests: analytic round trips (forward of inverse is identity), known angles.
Interfaces: `Machine` as defined; exports the inverse-kinematics function B uses and the transform
E uses to move the machine model.

## E. Simulation and verification (`cam-simulation`, crate `crates/cam-sim`)
Stock removal from `Toolpath` + `Tool` + `Stock` (dexel or similar; display mesh allowed),
gouge check against the part, holder and shank collision against part, stock and fixtures, then
machine-level collision from D's kinematics. Reports per move: first gouge, first collision, out
of travel. Cycle-time estimate from feeds and the machine's rapid rate.
Interfaces: reads `Toolpath`, `Tool`, `Holder`, `Stock`, `Machine`; uses D's transforms.

## F. Setup sheet and ProShop link (`cam-proshop-link`, crate `crates/cam-sheet`)
SolidCraft side: a `cam.post` command that writes the program and a setup-sheet data file
(our own JSON: program, setups with OP number, WCS, stock, tools with number/H/D/type/diameter/
corner radius/stick-out/holder, min Z, cycle time) beside the model in a folder the caller gives;
a command-line way to open a design or STEP at a given part and Work Order
(`solidcraft --open <file> --work-order <n>`). ProShop side (lives in GeoOtto/proshop-project,
follows its rules, Bugs review): an "Open in SolidCraft" button beside Open in Fusion, and the
Setup Sheets helper (port 5176) rendering our JSON into the shop's sheet and filing it. The
ProShop-side work is asked for through that project's question inbox (issue #1), never pushed to
its `main`.
Interfaces: reads `Toolpath`, `Setup`, `Tool`; the sheet JSON schema is versioned in
`crates/cam-sheet` and agreed with the ProShop project.

## G. Manufacture workspace (`cam-workspace-ui`, app crates)
A Manufacture workspace beside Design: setups and operations tree, create/edit dialogs for setups
and each Stage 2 strategy, generate and show toolpaths, simulate (E) and post (B). CAM data saved
in the design file through a new format-pending entry. Every action a `cam.*` command with I/O
schemas, UI strings in `assets/locales/pending/`, theme colours only, original icons only.
Interfaces: owns persistence of `Setup`/`Operation`; calls C, E, B through their crate APIs.

## I. Fixtures and workholding (`cam-fixtures`, crate `crates/cam-fixture`)
A shop fixture library (vises, base plates, dovetail fixtures, fixtures made for one part) picked
in the setup instead of inserted in the design (George, 2026-12-05), each set up by values: jaw set,
opening to the stock, grip, quarter turn, on a plate's station; saved configurations; dovetail
stock (`Stock::Box.tenon`). The library is a folder (`solidcraft-fixture-library/1` JSON plus STEP
or SolidCraft model files) set in Preferences; the shop's own models stay in that folder, never in
the repository. The crate reads and checks library files and places the workholding around the
fixed stock (pure maths); the app reads the models through `kernel-api`, gives simulation an exact
obstacle, and owns the part-in-workholding check. Plan: `cam-plan/Plan - Fixture library (2026-12-05).md`.
Interfaces: produces `FixtureDef`, `FixtureUse`, `Tenon`, `SetupFinding`; the setup form's
Workholding section is agreed with G, simulation use with E, the sheet with F.

## J. 3D milling toolpaths (`cam-toolpath-3d`, crate `crates/cam-surface`)
Stage 4: 3D adaptive roughing first (George's pick, 2026-12-05), then rest machining, parallel,
contour, steep and shallow, scallop and pencil, for ball, bull and flat end mills, every one also on
a 3+2 work plane. Built on an exact core with no meshes: the whole tool stack (flutes widened by the
stock to leave, shank, holder) lowered onto a body's faces read from its record as rational Bézier
patches with their trims, never below the true height; every move proved clear from the convex
sweep of each tool piece. 3D adaptive clears each level through `cam_toolpath::adaptive`'s
`clear_level` (stream C) and reads stock through cam-toolpath's `Remaining` (in-process stock, E).
Plan: `cam-plan/Plan - 3D milling toolpaths (2026-12-05).md`. Thread "Build 3D milling toolpaths".

## K. Toolpath editing (`cam-toolpath-edit`, crate `crates/cam-edit`)
Hand edits of a generated toolpath (George, 2026-12-05: "Editing toolpaths is also very important,
trimming and adjusting them after generation is good"): trim by a boundary (keep inside or
outside), delete passes or a stretch of one, split, reverse, move a pass, links, then leads. Edits
live on `Operation.edits`, run again after every generation, and one that no longer fits is
skipped and named (`EditSkipped`). Every motion an edit adds is checked by `cam-sim` before use.
Plan: `cam-plan/Plan - Toolpath editing (2026-12-05).md`. Thread "Add toolpath editing and
trimming". Interfaces: reads and writes `Toolpath`; the engine hook sits in the toolpaths UI's
`toolpath_of`; the Edits panel in the Manufacture window.

## Order and dependencies
- Start now, independently: A, B (with stub toolpaths), C, D, E (with hand-made toolpaths), G
  (with stub generate), F (sheet JSON and CLI open).
- First integration point: G generates a C toolpath, E simulates it, B posts it, F files it.
- Stage 4 (3D surfacing) and Stage 5 (simultaneous 5-axis strategies) are later streams.
