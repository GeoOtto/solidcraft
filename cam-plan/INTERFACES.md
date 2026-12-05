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
| `Toolpath`, `Move`, `MoveKind` | C (strategies) | B, E, F |
| `Machine`, `Axis` | D (kinematics) | B, E |

Fixed conventions (from AGENTS.md and the crate docs): millimetres and radians internally, Z up,
right-handed, tool axis from tip to shank, toolpaths in their setup's WCS (or work plane for 3+2).

## Crate boundaries (AGENTS.md layers rule)
- Strategy maths: `crates/cam-toolpath` (stream C). Uses `crates/math`; reaches B-rep faces and
  edges only through `kernel-api`.
- Posts: `crates/cam-post` (stream B). Input `Toolpath` + `Tool` + `Machine` + `Setup`; output
  text. No kernel dependency.
- Kinematics: `crates/cam-kinematics` (stream D). Pure maths on `Machine`.
- Simulation: `crates/cam-sim` (stream E). Stock model + collision checks; meshes are allowed here
  only for display, decisions use exact checks where AGENTS.md requires.
- Library I/O: `crates/cam-library` (stream A).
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
