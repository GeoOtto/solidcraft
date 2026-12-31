# Plan - Jaw versions of a vise (2026-12-09)

Fixtures stream I (Felix). Builds on the centering-vise contract (#342: `JawSet`, `JawGrip`, `FixtureConfig.jaw_set`, the automatic pick) and its readers (#347).

## What George asked

> "there should be an easy way to choose between one vise's configurations, like the version with the soft jaws or with the DT jaws" (2026-12-09 14:22 UTC)

The shop has one vise with several jaw versions: soft jaws, dovetail (DT) jaws, gripper jaws, and step jaws. Fusion keeps these as separate designs ("Chick Vise Soft jaw", "Gripper jaws for 4" vise", and others), and the home PC is surveying and exporting them now (report `millmold-fixtures-report-2026-12-09e.md`). In Millmold, each one should be a version of the one vise. It is picked in the setup from a short list with pictures, not entered as a separate vise in the Add list.

## What exists

- `FixtureDef.jaw_sets: Vec<JawSet>` names bodies of the vise's own model. `JawSet.seat` and `JawSet.grips` exist, and `place()` picks a gripper or DT set by itself for the stock.
- The setup form already has a **Jaws** list (`cam_fix_jaws`), but only when `jaw_sets` is not empty, and no library entry has any. So George has never seen it.
- What it lacks: a jaw version usually lives in **its own model file** (the jaw plates alone, or a whole vise design with other jaws), and the list shows words only.

## Contract change (cam-model, serde default, old files unchanged)

`JawSet` gains:
- `model: Option<ModelRef>`: the jaw plates' own file (path + sha256, as `FixtureDef.model`). When it is set, `fixed_bodies` and `moving_bodies` name bodies in **that** file. The file is drawn in the vise model's own frame with the vise at its drawn opening, the same rule the vise model follows. Moving bodies slide with the opening, as the vise's moving jaw bodies do today.
- `replaces: Vec<String>`: bodies of the vise's own model that this set takes the place of (its plain jaw plates). They are left out of solids, the view, the keep-out and the part check while this set is fitted. Each name must exist in the vise model; the library check refuses unknown names.
- No stored picture: the picker renders a small picture of the vise with that set fitted, using the parts library's thumbnail renderer (`engine thumbnail.rs`), cached by model sha.

`check_fixture`: a set's `model` must exist under the library folder with a matching sha, exactly as `FixtureDef.model` (missing gives the existing "fixtures not checked" path, never a refusal).

## Readers (engine)

- `fixture_solids` / `shown_fixtures`: with `PlacedFixture.jaw_set` naming a set that has `model`, read that file through the same cache (`(file, sha256)`). Drop the `replaces` bodies, add the set's bodies, and place them as the vise's own jaw bodies are placed.
- Keep-out, part check, sim obstacles and the zero datums (`on_fixed_jaw`) all read the solids above, so they follow without their own change. A datum on the fixed jaw takes the fitted set's fixed bodies.
- Sheet: the fixture line already names the jaws (#347).

## Setup form (with Wren)

- The **Jaws** row becomes a row of small picture cards: "Automatic" first (the DT/gripper pick for the stock, as today), then each version by name. A click fits it, and the view and placement refresh live.
- It shows on every vise that has at least one version. With none, nothing shows, as today.
- The fixture editor (#291) gets a "Jaw versions" section: add a version from a STEP file in the library folder, name it, pick its fixed/moving bodies and the vise bodies it replaces, and, for DT/gripper, its grip kind and seat (same fields as the vise's seat).

## Library (home PC, George's OK per batch, backup first)

From the survey: one `jaw_sets` entry per version on its vise, model under `K:\Fixtures\models\jaws\`, with the seat measured from the model for DT and gripper sets. The DT rule (angle, height, width range) comes from the model. George's standing rules hold: no questions to him about openings or placements.

## Order

1. Contract PR on #342 (it needs `JawSet` from there): `model`, `replaces`, check, format note, INTERFACES line.
2. Engine readers PR (solids/view cache) on #347.
3. UI picture picker + editor section (Ben reviews).
4. Library entries on K: once 1 and 2 are merged into the Preview.

## Open for Vera

- Is the vise model's frame the right frame for a separate jaw file, or should a set carry its own `Frame` offset? Fusion's jaw designs may be modelled at their own origin. The survey will show which, and an optional `frame` can be added if needed.
- Should `replaces` be required when `model` is set? Without it, a set's plates would overlap the plain jaws.
