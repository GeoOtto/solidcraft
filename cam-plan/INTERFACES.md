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
