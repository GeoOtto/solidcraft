# Plan: start a job from a machine template (2026-12-06)

Written by Wren (workspace) with the fixtures stream; Vera checks it before any build. Facts from the Fusion usage survey (project file fusion-cam-usage-survey.md, sections 3 to 5).

## Why

In Fusion every job starts from a per-machine template ("Template A" on the UMC-500 = R96 riser + V562M vise + stock component + one setup, often with probe ops loaded). The shop has about 40 of them: UMC-500 A-F, UMC-750 A-G, VF-2SS B-D (+ Kurt A), EZ16x A-E, SMM2 B-C, TECO vise, VM3, GT-10. In SolidCraft the same thing is a saved setup recipe, not a design: the part stays the customer's model, and the template fills the setup form.

## What a template is

One JSON file per template in the shop's shared library folder (the fixture library's folder, beside library.json, sub-folder `templates/`), so every PC sees the same list. Fields:

- `id`, `name` ("UMC-500 A: V562M on riser"), `machine` (machine id), `notes`.
- `workholding`: a list, because most templates are a stack (a vise on an R96 riser, two vises on a plate): `[{fixture: <fixture id in the library>, config: FixtureConfig}]`, in the setup's order. A vise on a riser is the vise's config with `on: {fixture: "<riser id>", station, turn}`; the riser is its own entry with a plain config. Parallels are asked per job (George), so a template's config leaves `parallels` out unless the template is a "parallels" variant, which then carries a height and thicknesses to start from. The config's `opening` stays `to_stock`, `grip` empty. Making the setup copies each named fixture's current FixtureDef from the library into `Setup.workholding` (as the setup form does), so later library edits don't move old setups. Checks: each id in the library (else the finding below), the stack places (`cam-fixture` `place()` on the template's stock, or a stand-in box for a stock-around rule); the fixture stream owns this field and its checks.
- `stock`: a StockRule (around the part: side/top/bottom/round_to; or fixed sizes; or dovetail box with its tenon at 0.080" / 45 deg and width typed per job), as the stock form sends it.
- `orientation`: z and x as two of the six directions, or "ask" (the template leaves it to the job).
- `origin`: the setup form's origin choice (stock box point, model box point, model origin), or "pick" (the job picks a point; 66% of setups do).
- `offset`: G54 by default; templates like "750 Master Pickup G55" carry G55.
- `operations`: optional operation templates with no geometry, for the probe ops that 115 setups start with (single surface Z, rectangular boss XY, web X/Y, angle X). Probing waits on the probing plan (survey section 4, one real posted probing program needed first); until then a template carries no operations.
- `version`: 1. Unknown fields kept on read, as the fixture library does.

## Where it shows

- SETUP group on the ribbon: New Setup's dropdown lists "From template..." (its own command, `cam.setup.from_template`, so George can bind a key). The list groups templates by machine, with the fixture's picture when the library has one.
- Picking one opens the ordinary setup form already filled in, in George's order (model, stock, fixture, orientation, origin, offset). Nothing is made until Save, so a template never hides a choice.
- "Save as template" in a setup's right-click menu writes the setup's current choices as a new template (asks for a name; refuses a name already used unless Replace is ticked).

## Engine

- `cam.setup.templates {}` -> the list (id, name, machine, fixture name), read-only.
- `cam.setup.from_template {template, setup params to override?}`: the same as cam.setup.create with the template's fields as defaults. A template naming a fixture or machine the library or program doesn't have still makes the setup and returns a finding ("fixture V562M not in the library: setup made without it"), following George's always-make rule.
- **The machine's default** (George's card, 2026-12-06: "Yes, per-machine setups"): a plain New Setup on a machine that has templates starts from that machine's first template (by name, so "A" comes first, as in Fusion); on a machine with none, with the library's `default_fixture` (the 6" Kurt, PR #65) and nothing under it. A template file may set `default: true` to be its machine's first instead of the alphabetical one.
- `cam.setup.save_template {setup, name, replace?}`: writes the file atomically, one file per template (two PCs never write one file).
- Hostile input: unknown ids, bad JSON in a template file (that one listed as unreadable, the rest still listed), names with path separators refused.

## Who builds what

- Wren (workspace): the commands above, the dropdown, Save as template, filling the setup form; template file reading/writing in a small pure module.
- Fixtures thread: the `fixture` field's contents and checks, and making the first templates once George exports the fixtures as STEP into the library folder.
- Integrator: no cam-model change needed (templates are a library file, not part of the design). An INTERFACES row for the template file format.

## First templates (George to confirm which matter most)

Fixtures stream: these need the vises and risers exported once from Fusion as STEP into the library folder (V562M, 5OL1540CM, V6105M, V75100X, RL96A-2715, RL96A-4816, RL96A-3915), each added with its seat (jaw floor, fixed jaw face, jaw height and width), slide and the riser's stations. I'll write the library entries and the templates from those files; nothing from Fusion goes in the repository.

The most used in his Fusion files: UMC-500 A (V562M on RL96A-2715), UMC-750 A (V562M on RL96A-4816), VF-2SS B (5OL1540CM vise), UMC-500 B and UMC-750 B (V75100X dovetail vise with DT stock), EZ16x C (V562M on RL96A-3915).

## Tests

Engine: a template makes the same setup as the form sending those fields; a missing fixture gives a finding and a setup; save then read gives the same template; hostile ids and names refused. UI: From template opens the form filled; Save as template round trip.

## Vera's points (review of #76, 2026-12-06), taken into the build

- A template naming a fixture the library doesn't have: the setup is made, and the finding also reaches the setup sheet and the simulation summary ("fixtures not checked"), not only the command's answer.
- Unknown fields are kept on write as well as on read (a newer build's template survives Save as template from an older one).
- Template ids are unique ignoring case (two PCs on Windows share the folder; "umc500-a" and "UMC500-A" would be one file).
- The fixture STEP files stay in the library folder on K:; templates only name them.
