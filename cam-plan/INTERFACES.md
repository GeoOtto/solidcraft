# SolidCraft CAM: shared interfaces

Owner: the CAM integrator thread ("Build Fusion-style CAM in SolidCraft for ProShop"). Every
workstream builds against these and changes them only by a pull request into `cam` that the
integrator merges. Roadmap: https://claude.ai/artifact/P8enKK6r651eznQwkAfk5V

## Branches
- `cam` is the integration branch on GeoOtto/solidcraft. Nobody pushes to it directly except the
  integrator; workstreams open pull requests from `cam-<stream>` into `cam`.
- Rebase on `cam` often. Keep each pull request to one topic.
- Upstream `main` is merged into `cam` by the integrator only.

## The model crate: `crates/cam-model` (`solidcraft-cam-model`)
Plain serde data, no geometry code, no dependencies but serde. The one language between streams.

| Type | Produced by | Read by |
| --- | --- | --- |
| `ToolLibrary`, `Tool`, `Holder`, `Preset` | A (tool library) | B, C, D, E, F, G |
| `Setup`, `Wcs`, `Stock` | G (workspace) | C, E, F |
| `Operation`, `OperationKind`, `Strategy` | G (workspace) | C |
| `Toolpath`, `Move`, `MoveKind`, `Finding`, `FindingKind` | C (strategies), J (3D strategies) | B, E, F, G |
| `Machine`, `Axis` | D (kinematics) | B, E |
| `FixtureDef`, `FixtureUse`, `FixtureConfig`, `Frame`, `Tenon`, `SetupFinding` | I (fixtures) | C, E, F, G |

Fixed conventions (from AGENTS.md and the crate docs): millimetres and radians internally, Z up,
right-handed, tool axis from tip to shank, toolpaths in their setup's WCS (or work plane for 3+2).

## Engraving (added 2026-12-05, thread "Add built-in engraving operation")
`Strategy::Engrave` is text on a flat face; its toolpath holds one `MoveKind::TextEngrave` move,
the same shape as a drilling `Cycle`: `to` at the start of the text on the face, `depth` positive
below it, `retract` the absolute Z of the R plane. Each reader:
- Posts (B): a control with a text engraving cycle emits it (Haas NGC: `G47`, P0 text, P1 serial
  number, then `G80`; `G187 E` around it when `sharp_corners`). Any other control posts the
  move's `strokes` (plain rapids and lines) and refuses a serial number, which only a control
  can count. `strokes` hold only Rapid and Linear moves, in the move's own frame.
- Setup sheet (F): counts `strokes` for distance, time and Z range; the control's own font
  differs a little, so the counted time is close, not exact.
- A date mode (a G47 P2 has been seen in the shop's Fusion add-in) is left out until a Haas
  manual page for it is cited (Vera, PR #7).
- Simulation (E) and the workspace preview (G) use `strokes`: SolidCraft's single-line font,
  close to a control's own font, not the same.
- The strategy and the font are `crates/cam-engrave` (stream H).

## Crate boundaries (AGENTS.md layers rule)
- Strategy maths: `crates/cam-toolpath` (stream C). Uses `crates/math`; reaches B-rep faces and
  edges only through `kernel-api`.
- Posts: `crates/cam-post` (stream B). Input `Toolpath` + `Tool` + `Machine` + `Setup`; output
  text. No kernel dependency.
- Kinematics: `crates/cam-kinematics` (stream D). Pure maths on `Machine`.
- Simulation: `crates/cam-sim` (stream E). Stock model + collision checks; meshes are allowed here
  only for display, decisions use exact checks where AGENTS.md requires.
- Library I/O: `crates/cam-library` (stream A).
- 3D milling: `crates/cam-surface` (stream J). Reads bodies as their records (`kernel-api::record`,
  plain data) into the toolpath frame; decides every height on the exact faces (no mesh): the tool
  stack lowered onto them never below the true height, moves proved clear by the convex sweep of
  each tool piece. Writes `Toolpath` for the 3D strategies (`Adaptive3d`, `Parallel3d`, ...).
- Fixture library files and workholding placement: `crates/cam-fixture` (stream I), pure maths on
  `cam-model` and `math`. The check that a part body reaches into the workholding needs the
  bodies, so it is the app's (kernel layer), never this crate's.
- Workspace UI and commands: the app crates (stream G). Every action is a command with an I/O
  schema, ids under `cam.*` (for example `cam.setup.create`, `cam.operation.generate`,
  `cam.post`).
- ProShop link: `crates/cam-sheet` for the setup sheet data, plus the ProShop-side changes, which
  live in GeoOtto/proshop-project and follow that project's rules (stream F).

## Independence (AGENTS.md ground rules, not negotiable)
- No code, file, fixture, expected value or format taken from Fusion or any commercial CAD/CAM.
  No Fusion posts (.cps), machine files (.mch), tool library files, setup-sheet layouts or posted
  G-code in this repository, ever.
- Machine behaviour and G-code come from the machine builder's public manuals (Haas NGC mill
  operator's and programming manuals) and general practice. Expected test values are analytic.
- The shop's own tool data reaches SolidCraft only as files in `cam-model` JSON, written by the
  shop's own exporter outside this repository.
- Comparing a SolidCraft program with the shop's current programs is acceptance testing done at
  the shop by George, never a committed test.

## Done means
`cargo xtask ci` passes for what the change touches, no unwrap/expect/panic outside tests, tests in
the crate's own area files, and the pull request says what was verified and how.

## Decisions

- 2026-12-05: `MoveKind::Cycle` - `to` is the hole top, `depth` a positive distance below it along the tool axis, `retract` the absolute Z of the R plane in the toolpath frame (not a distance). PR #3 already does this; PR #4 changes to it.
- 2026-12-05: a PR that changes `cam-model` fixes every crate already merged on `cam` that it breaks (for example a new `MoveKind` arm), so `cam` always builds. Crates still on unmerged branches add the arm when they rebase. When two PRs both add to an exhaustive match, the one that lands second adds the other's arm.
- 2026-12-05: `Wcs.offset` is a `WorkOffset` enum (`Standard { number: 54..=59 }`, `Extended { p: 1..=99 }` for Haas G154 Pn), not an encoded number. `Operation.compensation` (`Computer`, `Control`, `Wear`, `InverseWear`; default `Computer`) and `Tool.manual_tool_change` (default false) are added for the post and the setup sheet.
- 2026-12-05: `Operation.compensation` - until the strategy that made a toolpath honours it, every toolpath is offset by the computer, so the post posts `Computer` only and refuses `Control`, `Wear` and `InverseWear` with a message naming the operation. G41/G42 on a path that is already offset would cut a whole tool radius too much (Verify Vera).
- 2026-12-05: `Machine.pivot_measured` (default false) is true only once the rotary pivots are the machine's measured values (Haas Settings 255-257). While false, simulation and travel checks report themselves as nominal; nothing guesses from the machine id. `Axis.model` names the entry of `Machine.models` that the axis moves (Five-axis Finn).
- 2026-12-05: `Tool.neck_diameter` (mm) and `Tool.taper_angle` (half angle from the axis, radians), both `Option` with serde default; `Tool.presets` defaults to empty (Tooling Tess, PR #8).
- 2026-12-05: a crate that does not model `Tool.taper_angle` yet refuses a tool whose `taper_angle` is `Some(a)` with `a` not 0, naming the tool: a straight-tool gouge or collision check under-reports a tapered tool. A neck treated as full diameter only over-reports, so ignoring `neck_diameter` is allowed (Verify Vera, PR #14).
- 2026-12-05: `Tool.taper_angle` is never negative; `kind` gives the direction. `DovetailMill`: narrows from `diameter` at the tip toward the shank. Every other kind: widens from `diameter` at the tip toward the shank. A consumer that draws a taper reads `kind`, never a sign (Verify Vera, PR #8).
- 2026-12-05: `Passes.helix_diameter: Option<f64>` is the diameter of the hole the helix cuts (mm, the centre path's diameter plus the tool diameter). It is read only by strategies that enter on a helix, and only when `ramp_angle` is `Some`. A value that is not finite, or is at most the tool diameter, is refused. `None` means the strategy chooses. A piece with no room for any helix, or with no room for the set diameter, is left uncut and named as a finding rather than plunged; only an invalid value is an `Err`. `Strategy::Adaptive2d.from_outside: bool` means enter from outside `Setup.stock`. Both have serde defaults. The stock outline comes from `Setup.stock`, not from a new field. A strategy that doesn't honour one of these settings yet refuses it when it is set, and never ignores it (Toolpath Theo, Verify Vera, PR #21).
- 2026-12-05: **Toolpaths default to a toolpath** (George's standing rule). A strategy cuts everything it can cut safely and returns `Ok` with a `Toolpath.findings` entry for each problem spot. Examples: a corner over the engagement limit (cut, and checked against the straight-cut removal area); a hole or notch too small for the chamfer (left uncut and named); a piece with no room for the entry helix (left uncut and named, never plunged). Converting today's errors: adaptive `NoEntry` (including a set `helix_diameter` that doesn't fit) and `Unreached` (fronts stopped short of the wall: that floor is left uncut and named) become findings, and so does the chamfer's `TooNarrow` (#12). Wall engagement over the limit is cut and named, like the corners. Each finding names its place (`at`) and what is wrong, so the forms, the sheet and the workspace can show it. A strategy returns `Err` only when it can produce nothing at all: invalid parameters (not finite, a negative stepdown, a helix at or below the tool diameter), an empty selection, an unbuilt strategy or setting, or a tool it cannot model (a taper). Never trade safety for a toolpath: no gouge into the part, no plunge where the plan says ramp. The post's and the simulation's refusals stay as they are (hand-loaded tools, unknown cycles, uncompensated Control, duplicate T numbers). A consumer that doesn't know a finding's kind shows it; it never drops it.
- 2026-12-05: **`Toolpath.findings: Vec<Finding>`** (serde default), `Finding { at: Vec3, kind: FindingKind }` with the kind flattened beside the point in JSON (`{"at":[x,y,z],"kind":"corner_engagement","angle":...}`). `at` is in the toolpath's frame (a 3+2 operation's work plane), at the height of the deepest level the spot is cut or left at. Kinds (angles in radians, lengths in mm, areas in mm²): `CornerEngagement { angle, area, bound_area }`, `EngagementOverLimit { angle, limit, length }`, `NoEntry { helix_diameter }`, `Unreached`, `TooNarrow { needs }`, and `Other` (serde `other`), which a build reads for a kind it does not know, so an older reader keeps the finding (its point) instead of failing to read the toolpath. The sheet and the workspace show every finding with its operation; findings never change the moves. Whether a kind should stop a program instead of warning is a switch in the consumer (George chose warn and cut, 2026-12-05) (Toolpath Theo, PR for adaptive part 2).
- 2026-12-05: **The 2D adaptive corner rule** (Verify Vera, George's warn-and-cut pick). A corner is a turn of the tool-centre region's boundary sharper than `CORNER_TURN` = 1e-3 rad where the region is convex (an inside corner of the floor); a floor corner rounded with at least the tool radius is no corner. Engagement within `max(ae, 1 mm)` of a corner is the corner's: a tool that fills a corner of angle `a` engages at least `pi - a`, so the limit cannot hold there. Each such corner gets one `CornerEngagement` when its worst angle is over the limit or its most uncut area is over the bound: `area` is the exact floor inside the tool's disc at a sample, less what the fronts before this one cleared (so a straight side cut of width `ae` has exactly the bound), `bound_area = r² acos(1 - ae/r) - (r - ae) sqrt(2 r ae - ae²)`. Outside the zones, every stretch of one chain whose samples are over the limit is one `EngagementOverLimit` at its worst sample. Engagement is measured exactly on every front and the finish ring at `min(0.1 r, 0.5 mm)`, so nothing between the stretches is skipped.
- 2026-12-05: **Toolpath edits** (stream K, plan `cam-plan/Plan - Toolpath editing (2026-12-05).md`). `Operation.edits: Vec<ToolpathEdit>` (serde default, empty), `ToolpathEdit { id, on, kind }` with `EditKind` = `trim` (a `Boundary`: geometry refs read again at each generation, or drawn line/arc loops in the toolpath frame's XY; `keep` inside or outside; optional `z_min`/`z_max` band), `delete_passes`, `delete_span`, `split`, `reverse`, `move_pass`, `link` (`clearance`, `retract`, `height { z }`, `stay_down`), `lead` (`arc`, `line`, `none`). Rules every reader and writer keeps: (1) edits are stored on the operation and run again, in order, after every generation; a pass is named by a `PassRef` (its index plus an anchor: start, end, lowest Z, length at feed), the pass at `index` is taken only when its anchor matches, else the one pass whose anchor matches, and with none or several the edit is skipped as `EditSkipped { why: pass_not_found }`: an edit is never applied to another pass. (2) An edited toolpath is never trusted: every edit that adds motion (`link`, `move_pass`, `lead`, `reverse`, and any new link or entry a trim or delete makes) is checked against the part (gouge) and the stock and fixtures (collision) by `cam-sim` before the toolpath is used; a failure skips that edit as `EditSkipped { why: would_gouge }`, never a silent gouge. `link: stay_down` and `lead` are skipped as `not_editable_here` until the conservative (true-material superset) in-process stock lands, since they need a check of the part and of the stock left uncut at full depth. (3) Removing cutting (`trim`, `delete_*`) is safe for the part but leaves material: each stretch removed is named as `EditLeftUncut { edit, length }` at its middle, and the in-process stock is simulated from the edited toolpath, so later operations see what was left. (4) George's rule holds: the toolpath is still made and each problem edit is named. (5) Millimetres and radians in the toolpath's frame. Drawn boundary loops are closed (each piece ends where the next starts, the last where the first starts, within 1e-6 mm). An edit kind a build does not know reads as `EditKind::Other`, kept and skipped; `edits` is left out of the JSON when empty. `doc::manufacture::check_edits` refuses invalid edits (at most 200 per operation, 10,000 boundary pieces or pass refs per edit, finite values, unique ids). `MODEL_VERSION` stays 1: every new field has a serde default and an older reader keeps unknown finding kinds as `Other` (format note `crates/doc/src/format/pending/toolpath-edits.rs`).
- 2026-12-05: **Workholding** (fixtures stream I, plan `Plan - Fixture library (2026-12-05).md`, Vera's plan check at ce63e3c687). `Setup.workholding: Vec<FixtureUse>` (serde default) holds a copy of each fixture's `FixtureDef` and its `FixtureConfig`. The copy holds no geometry, only `ModelRef { path, sha256 }` into the fixture library folder; without the file, the setup carries `ModelMissing` and every simulation result of that setup says the fixtures were not checked, never treats them as absent. `workholding` decides placement and the setup sheet; `fixture_bodies` stay, as extra obstacles. **The design, part, stock and WCS never move for workholding**: fixtures are solved around the stock, so a new grip, opening, jaw set or turn changes only the fixture parts' frames. Frames are right-handed and unit with `y = z × x`; commands refuse skew or non-unit ones. mm and radians only; each `FixtureDef` names its `source`. `MODEL_VERSION` is not bumped: nothing reads it to refuse, and serde defaults keep older files readable.
- 2026-12-05: **Dovetail stock**: `Stock::Box.tenon: Option<Tenon { width, height, angle, along }>` (serde default), in the stock's own frame (the setup's WCS, as `min`/`max`). A reader may ignore a tenon only where that is conservative, because ignoring it only adds material (simulated stock, holder clearance, the box's outline from above). Anything that relies on material being absent beside the tenon honours it or refuses the stock.
- 2026-12-05: **Stock types** (George: stock type selection, like Fusion; integrator's shape notes). `Stock::Tube { center, outer_radius, inner_radius, z_min, z_max }` along the WCS Z like `Cylinder`, `0 < inner_radius < outer_radius`; a reader that only needs the outline or heights takes the outer cylinder (conservative: over the hole it only meets air). An axis for round stock along X or Y is a later contract change. **`Setup.stock` is authoritative.** `Setup.stock_rule: Option<StockRule>` (serde default, internally tagged `kind`) only records how the setup form made the stock: `RelativeBox { side, top, bottom, round_to }` and `RelativeCylinder { side, top, bottom, round_to }` (a tube's outer radius grows by `side`, its inner radius is kept), mm, offsets finite and at least 0, `round_to` above 0 when set. `None` is a fixed stock; a stock from a solid stays `Stock::Body`. Every reader ignores `stock_rule`; the stock is sized again only in the UI on an explicit "update stock", never silently when the part changes. (Workspace Wren, PR for stock types.)
- 2026-12-06: `Strategy::Adaptive2d.heavy_bite: HeavyBite` (serde default `slow_feed`). `SlowFeed` keeps the fast fronts and lowers the feed over spans past the engagement limit. `EvenBite` reshapes the fronts so the limit holds (longer cycles) and still slows any span left over. Both name every such spot as a finding. George chooses per operation; the form shows it as "Heavy-bite spots: Slow the feed / Even bite". No new format-pending file: `manufacture` is itself still pending (`manufacture-setups.rs`).
- 2026-12-06: `Machine.proshop_resources: Vec<String>` (serde default empty): the machine's ProShop resource names (e.g. `VM-05`, `5X-01`), entered per shop, never built into code. Before posting, the Work Order's planned resource is compared with them ignoring case and only up to the first `_`; a mismatch is a warning, not a refusal (Simulate and Post with the ProShop link).
- 2026-12-06: **Machine bodies** (Step 0 of `Plan - Machine simulation from the posted program (2026-12-06).md`, Vera OK at 680cc9be). `Machine.models: Vec<MachineBody>` replaces the free strings; an old string reads as a body with that id and name, `on` the axis whose old `Axis.model` named it, else `on: unassigned` (machine simulation refuses an unassigned body by name; `check_bodies` accepts it), role `other`, shape `File { path, sha256: None }`. `MachineBody { id, name, source, on: frame | axis{address} | unassigned (required: never defaults to the frame, since a moving body checked as fixed would miss its collisions), role: head|spindle_nose|table|trunnion|platter|tool_setter|enclosure|other, shape: file{path, sha256?, component?} | primitives{shapes}, envelope: Vec<Primitive> }`, `Primitive = box{min,max} | cylinder{base,axis,radius,height} | frustum{base,axis,r0,r1,height}`, each in machine coordinates with every joint at zero; the axis it is `on` (and every axis that axis rides on) carries it. `Axis.model` names a body id, and that body must be `on` that axis. `Axis.near_limit: Option<f64>` (mm or rad) is the warning band. `Machine.rapid: per_axis (default, conservative) | linear` is how G00 runs. `Machine.spindle_gauge: Vec3` (default 0, Haas Z is the gauge line) is where tool lengths are measured from, moving with the head axes. Machine numbers (body sizes, travels) are D's, one source each, conservative where the drawing is silent. `cam_model::check_bodies` is the one check every reader runs. The simulation's new event kinds stay in cam-sim (E's).
