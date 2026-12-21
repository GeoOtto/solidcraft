# Plan - Library fixtures linked into Design (2026-12-21)

Owner: Felix (fixtures, stream I). Reviewer: Vera (contract, doc format), Ben (UI). Nothing gets built until Vera rules.

## What George asked (2026-12-21, project chat and card)

- "I want adding the fixture in the setup to add an actual model to the document. How much would that impact speed?"
- "Sometimes I like to measure off of it and modify things in design, but I want the speed of grabbing the fixture from the library."
- "This would be a way to keep a living version of the fixtures that we have in ProShop."
- "Faster to access but editable like we have in Fusion."
- Card pick (01:45 UTC): **Linked; copy when edited**. A fixture picked from the library shows up and can be measured in Design right away, while the file stays small. The first edit makes it the job's own copy inside the file, and that copy can be saved back to the library.

This replaces the 12-05 card's "fixtures with the CAM setup only, never in design" for *display and editing*. What stays from that card: a fixture never counts in the part's bill of materials, exports, mass properties or drawings of the part.

## Measured cost (ShopPC-04, read-only, report C:\Users\Public\millmold-fixture-sizes-2026-12-21.md)

| Fixture | STEP | Faces | Read | Display mesh | Triangles |
|---|---|---|---|---|---|
| 4" Haas 05-0023 | 4.74 MB | 992 | 0.90 s | 0.16 s | 173,949 |
| 6" Kurt DX6 | 2.93 MB | 960 | 0.48 s | 0.06 s | 52,904 |
| Biggest customer plate (FX41 OP50) | 0.58 MB | 386 | 0.38 s | 0.03 s | 15,102 |
| Median customer plate | 0.03 MB | 18 | - | - | - |

The times come from the SolidCraft 0.44 command line (same kernel, older build), one run each. The view, Generate and Simulate already read these same models today (fixture view, keep-out boxes, part check), so they cost nothing new. Two real costs remain: the one-time read when the fixture is picked, and file size if the STEP text were stored in the design. The link avoids the file-size cost.

## Design

### 1. A Fixtures component in the design (doc)

- Picking a library fixture in a setup adds, in one undo step, one **Import feature per fixture use**. Each lives in a component named "Fixtures" (one per design), with `BomType::Reference`, so no bill of materials counts it. Exports (STEP, STL, 3MF), mass properties and part drawings leave out a reference component's bodies. Vera: confirm each export path honours Reference, or add the check.
- The Import feature gains `library: Option<LibraryRef { path, sha256 }>`, a path relative to the fixture library folder, as in `ModelRef`. While it is set and the feature is not "own", saving writes `step: ""` and the ref. Opening reads the STEP from the library folder and checks the sha. File growth per linked fixture is a few hundred bytes.
- Missing or changed library file at open: the import builds no bodies and says so in shop words ("The fixture model 'Kurt DX6' isn't on K: (or changed): the fixture shows as unchecked"). This mirrors today's ModelMissing/ModelChanged. A missing fixture body is never an error that stops the rest of the design. Features that come after and use its faces fail the usual way, named.
- Pending format file `format/pending/import-library-link.rs`: an older build reads an empty `step` and must refuse it plainly, never crash. The design's format number goes up, as the rule says.
- One read per distinct sha per session: the existing `StepImport` cache (128 MB) serves three 05-0023s on the VF-2SS. Identical bodies share one display mesh (half a million triangles becomes ~174k).

### 2. The setup drives where the linked bodies sit

- Each placed body (`PlacedBody`: frame per body, jaws at the stock's opening, jaw versions fitted) becomes the body's transform in the Fixtures component. When the setup's placement changes (stock, opening, jaw version, table place, offset), the engine updates those transforms in the same command. So the linked copy always matches what Generate and Simulate check.
- Replaced jaw plates (jaw versions) are left out of the linked import with the `skip` list the Import feature already has. The version's own jaw file is a second linked import in the same use.
- Measure, zero picks (`ZeroPick::Fixture`) and selection in Design work on these bodies with exact geometry. That's the point, since today the fixture is only an overlay.

### 3. First edit makes it the job's own copy

- Any design feature that changes a linked fixture body makes that fixture use **own**: a cut, a fillet, a move by hand, deleting a body, editing in Design. The import's STEP text is then stored in the design (its file grows by the STEP size, as with any import), and `FixtureUse` gains `design: Option<String>`, the Fixtures component's occurrence for this use.
- An own use is checked from the design bodies. Keep-out, part check and Simulate read the edited bodies through the existing `add_design_fixtures` path (`Setup.fixture_bodies`) instead of the library model. The library entry stays the source of the seat, jaws and slide, so placing the stock still works. Edited bodies keep their names, so the jaws still open and close. A body whose name no longer matches the library's jaw bodies stays where the user put it and gets a yellow finding: "Fixture 'Kurt DX6' was changed in Design: its jaws no longer follow the opening".
- "Back to the library's fixture" on the use undoes own: it drops the edits and links again, after a confirm in the setup form.

### 4. Save back to the library (the living version)

- Command `cam.fixtures.save_from_design {setup, use, as: new|replace}` writes the own bodies to a new STEP in the library folder (`models/<id> <UTC stamp>.step`). It updates or adds the library entry, carrying over seat, jaw parts, jaw versions and datums by body name, and keeps a timestamped backup of `library.json`, as the library editor already does. With `replace`, other jobs that link the old sha see ModelChanged until they choose "Use the library's copy" (existing button).
- Button in the setup form beside the use: "Save to library". It shows only on an own use.
- ProShop (later, with Lou; proshop-project issue #26): the library entry's ProShop fixture record gets the new STEP attached and a note line. That's a ProShop write, so it goes through the ProShop project's own lock-sweep rules and George's OK. Not in the first build.

### 5. Speed rules

- Linked fixture bodies are drawn in the model scene once, never in `build_sketch_scene` (the frame-rate rule from 12-09 and 12-17). The fixture overlay (`manufacture_fixture_view`) stops drawing a use once its bodies are in the design, so nothing is drawn twice. The see-through slider applies to the Fixtures component in Manufacture.
- The STEP read happens off the window thread. The setup form says "Reading the fixture model" until it lands (0.5 to 1 s for a vise).
- Generate and Simulate keys hash the library sha (linked) or the own bodies (own), as now.

## Pieces (each its own PR)

1. Contract + doc: `Import.library`, save/open by ref, Reference component rules, format pending file, `FixtureUse.design`. Vera.
2. Engine: placement writes the transforms, own detection, own use read through `add_design_fixtures`, findings, keys. Vera.
3. UI: setup form rows (linked/own state, "Back to the library's fixture", "Save to library"), overlay hand-off, reading note. Ben.
4. `cam.fixtures.save_from_design`. Vera.
5. Later: ProShop record update (Lou).

## Open questions for Vera

- Is a link-only Import (STEP not in the file) acceptable for the design format, given that the fixture library is the shop's shared folder? The other way is to always store the text and compress or dedupe it on save.
- Should an own use keep the library's jaw slide when the jaw bodies were edited but kept their names?
- May the setup command write design transforms (cross-workspace) in one undo step, or must Design own a "fixtures follow setup" feature that reads the placement?
