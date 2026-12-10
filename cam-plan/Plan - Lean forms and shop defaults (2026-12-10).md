# Plan - Lean forms and shop defaults (2026-12-10)

Owner: Workspace Wren (stream G), with Fern (op forms) copied. Gate: Verify Vera checks this plan, then each PR. Ben reviews the UI.

## The ask

George (2026-12-09, roadmap): "strip settings back, moving rarely used ones into Preferences (keep forms lean)". This continues his standing rules for forms: "keep forms lean with advanced settings tucked away" (12-05), "simple toolpaths do one thing simply" (12-05), and "speeds/feeds always visible, never behind the fold" (12-07).

## Three places a setting can live

1. **On the form.** Things that change on nearly every operation or setup.
2. **In the More fold.** Things changed now and then on a single operation. The fold stays closed by default, as it is today.
3. **In Preferences > Manufacture** (a new page). These are shop habits: the same on every job, changed perhaps once a year.

The rules that keep this safe:

- **A Preference is only the starting value.** A new operation or setup copies the shop default into itself when it is made. Generate, Post and Simulate never read Preferences, so a saved job means the same thing on every PC, and an old job keeps its numbers when a default changes later. Nothing about how an operation is stored changes, and no format change is needed.
- **Nothing is ever hidden from an operation that uses it.** If an operation's saved value differs from today's shop default (imported, made on another PC, or older), its row shows in the More fold with a small "not the shop default" note. That fold opens by itself on that operation. So a rare value can always be seen and changed where it applies.
- **Every row stays available in the More fold for one-off changes.** Preferences only sets the value a new operation starts with. It never takes a control off an operation.
- **Shop defaults show in the shop's unit** (Design > units for new designs, as the Manufacture forms already do). They are stored in mm.
- **One file for the whole shop** (Vera, Iggy): the defaults live in `shop-defaults.json` in the shop's CAM library folder (the tool library folder on K:), beside `materials.json`. They are read and written with the same folder rules as the libraries. Every programming PC starts new operations the same way, and the "not the shop default" note means the same on each PC. With no library folder chosen, the built-in values apply and the page says where to choose one. Restore Defaults writes the built-in values back.

## Operation form: what goes where

Today (forms train top, #308 73f71819) the form shows name, strategy, tool, orientation, picks, strategy rows, heights, stepdown, stepover, stock to leave, then speeds and feeds. The More fold holds clearance, retract, ramp, lead radius, heavy bite, thread-mill extras, 3D extras and engrave extras.

| Setting | Ops | Now | Plan |
|---|---|---|---|
| Name, strategy, tool | all | form | form |
| Picks (edges/floors/faces/holes), colour swatches, hole range | all | form | form |
| Single edges (pick one edge, not the chain) | 2D edge ops | form | form (Fern: the only way to pick one edge on the shop PCs, whose window manager swallows Alt) |
| Pick only this color | face ops | form, only beside a color | form (it shows only when used) |
| Orientation (top / face), plane face, X edge | all | form | form when the setup's machine has rotary axes or the op is already on a face; **fold** on 3-axis machines |
| Side, rough passes, finish passes | Contour | form | form |
| Finish stepover | Contour | form when finish passes > 0 | form; default **Preferences** (0.010 in) |
| Chamfer width | Chamfer, Trace | form | form |
| Tip offset | Chamfer | form | **fold**; default **Preferences** (0.020 in) |
| Cycle, peck | Drill | form | form |
| Dwell | Drill (plain cycles) | form | **fold**; default **Preferences** (0) |
| Rigid tap | Drill tap | form | **fold**; default **Preferences** (on) |
| Hole chamfer, by, size | Drill | form | form |
| Holes or bosses, direction | Bore | form | form |
| Pitch (blank = 10% D), finish turns, spring pass | Bore | form | **fold**; defaults **Preferences** (10% D, 1 turn, spring pass off) |
| Axial offset, chamfer | Trace | form | form |
| Angle | Parallel | form | form |
| Steep angle | Steep/Shallow | form | form; default **Preferences** (30 deg, George 12-06) |
| Compensation (read-only "Computer") | Contour, Pocket | form | **fold**: a read-only line, never changed today |
| Top, bottom, stepdown, stepover / optimal load, cusp | passes | form | form |
| Stock to leave radial / axial | passes | form | form |
| Speeds, feeds, coolant | all | form | form (George: never fold) |
| Clearance, retract | passes | fold | fold; defaults **Preferences** (0.4 in / 0.2 in above the top; 10 / 5 mm) |
| Ramp, ramp angle | passes | fold, off | fold, off (George 12-08); angle default **Preferences** (3 deg) |
| Lead radius | passes | fold | fold; default **Preferences** |
| Heavy bite (slow feed / even bite) | 2D adaptive | fold | fold; default **Preferences** (slow feed) |
| 2D adaptive rest | 2D adaptive | contract default off (George 12-06) | fold (unchanged), default stays off |
| Tolerance, direction, boundary, surface groups | 3D | fold | fold; tolerance default **Preferences** |
| Blend band % | Steep/Shallow | fold | fold; default **Preferences** (15% D, George 12-06) |
| Thread: hand, starts, radial passes, teeth per step, spring pass | Thread mill | fold | fold; radial passes and spring pass defaults **Preferences** |
| Probe kind, offset, update | Probe | form | form |
| Probe clearance | Probe | fold | fold; default **Preferences** |
| Engrave text / serial / digits / part number, letter height, depth, start | Engrave | form | form; letter height and depth defaults **Preferences** (0.125 in, 0.005 in, George's add-in) |
| Engrave R plane, sharp corners | Engrave | fold | fold; R plane default **Preferences** (0.1 in) |
| Engrave feed / plunge | Engrave | feeds | feeds; defaults **Preferences** (F15 / E10 in/min) |

Net effect on a plain 3-axis Contour: the visible rows go from 17 to 15 (orientation and compensation move into the fold). On Drill, the rows go from 10 to 8 (dwell and rigid tap move). On Bore, from 11 to 8.

## Setup form: what goes where

The setup form's sections already fold (PR #275) and show a one-line summary. Inside them:

| Setting | Now | Plan |
|---|---|---|
| Name, OP number, machine, work offset | form | form |
| Stock type and sizes, from body / previous setup, saw cuts | form | form |
| Stock "round to" | form | form; default **Preferences** (none) |
| Dovetail tenon width (2/3 of the root, George 12-09) and added height (0.080 in, George 12-09) | form | form; defaults **Preferences** |
| Fixture list, jaws, opening, parallels | form | form (George: no default vise) |
| Parallels height | form | form; default **Preferences** |
| Orientation, origin, zero picks | form | form |
| Show stock, color by feed | panel toggles | unchanged (view, not settings) |

## Preferences > Manufacture (new page)

These are grouped as the page shows them. Each row has a hover explanation, the same as the forms.

- **Libraries:** tool and material library folder (`cam_tool_library`), fixture library folder (`cam_fixture_library`). These exist today with no page, set only by the forms' Choose buttons. Both buttons stay.
- **Heights:** clearance above the top, retract above the top.
- **Entry:** ramp angle (when ticked), lead radius.
- **Contour and drilling:** finish stepover, chamfer tip offset, drill dwell, rigid tap.
- **Bore and thread:** bore pitch (% of diameter), bore finish turns, spring pass (bore and thread mill), thread-mill radial passes.
- **Adaptive:** heavy bite.
- **3D:** tolerance, steep angle, blend band %.
- **Probing:** probe clearance.
- **Engraving:** letter height, depth, R plane, feed, plunge.
- **Stock:** round-to, dovetail tenon share and added height, parallels height.
- **Restore defaults** resets this page only, as every Preferences page does.

The page edits `shop-defaults.json` (see above). Only the library folder paths stay in `Prefs`, as they are today. The form's constants (`CLEARANCE_ABOVE_INCH`, `ENGRAVE_*`, `FINISH_STEPOVER` and the rest) become the built-in values. The form's `new()` reads the file's values once (cached by the folder and the file's content) and nothing else does.

## How it is built (three PRs)

1. **Preferences > Manufacture page** (PR #416: ui-egui `prefs/manufacture.rs`, `manufacture_defaults.rs`). It shows the two library folders and edits `shop-defaults.json`. No visible form change yet. Strings go in `assets/locales/pending/manufacture-preferences.json`. Tests: the limits below; a bad file reads as the built-ins; and Vera's rule 4 (generate and post a saved job, change every default, then generate and post again: the toolpaths and G-code are byte-identical).
2. **Op form rows moved** per the table above. Fern asked me to make the moves, stacked on the forms train top (#308). `OperationForm::new()` seeds from the shop defaults; `OperationForm::edit()` reads the saved values only. The cusp-height rows stay under the 3D stepover/stepdown, and the "Pick on the model" rows stay under Top/Bottom. The "not the shop default" note and fold auto-open come with it, compared in the shown unit at the field's display precision. Tests: a 3-axis setup hides orientation; a rotary setup shows it; a saved op with a non-default dwell opens its fold and shows the row.
3. **Setup form defaults** (stock round-to, dovetail, parallels). This is small, on cam.

Nothing here changes the cam-model contract, the engine, Post or Simulate. The engine and doc never see Preferences.

## Not in this plan

- Per-machine defaults (such as a different clearance on the UMCs). Preferences are shop-wide for now. If George wants it, a machine record can carry an override later.
- Moving speeds and feeds anywhere: they stay on the form.
- Any change to what an operation saves or posts.

## Vera's rulings (PLAN OK at 292139ae, review 6272128729)

1. **A shop default seeds concrete values only. It never changes what a blank (`None`) field means.** Where the contract stores `None` = "auto" (bore pitch blank = 10% D, tolerance Options, lead radius), Generate keeps the contract's meaning. A default either writes a concrete number into the op, or leaves the field blank and the page shows the contract's value read-only. No "% of D" default is ever what Generate resolves a blank against. (This plan has none: bore pitch stays blank = 10% D, and no shop default for it.)
2. **Ops made outside the form get the same start.** Engine commands (`cam.operation.*` over CLI or MCP), templates and imports never read the shop defaults. The UI passes the seeded values to the command as explicit parameters. Test: an op made by the command with the form's parameters equals the form's op.
3. **The shop defaults hold the same limits as the fields they seed.** These are: finite values; clearance > 0 above the top; retract ≤ clearance; probe clearance > 0; engraving R plane > 0 and depth > 0; feeds > 0; ramp angle in (0, 90]; steep angle in (0, 90). A bad stored value (a hand edit, an older build) falls back to the built-in value with a note on the page, and is never seeded. A 0 clearance seeding every new op is the one way this plan could reach a machine.
4. **Test in PR 1:** generate and post a saved job, change every shop default, then generate and post again. The toolpaths and G-code must be identical.
- The "not the shop default" note is the only signal, with no finding (findings are for the cut). It compares in the shown unit at the field's display precision, so an mm/inch round trip never lights it.
- Defaults are shop-wide (the K: file above), not per PC.
- Orientation folds on 3-axis machines only because "already on a face" keeps it on the form; that has a test. Speeds and feeds stay visible. Ramp stays off.
