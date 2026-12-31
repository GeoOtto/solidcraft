# Plan: fixtures built from fixtures

George, 2026-12-22: "i want to be able to build fixtures quickly during the setup from my library pcs, like pick and choose what jaws go on each vise and where to put my vises on risers or to create a new fixture plate with the pull stud template in the bottom. add a clamp here or whatever I need to do and to be able to save that as a fixture number in proshop. so fixtures can be made with other fixtures."

George on the first sketch, 2026-12-22 22:24 UTC: "i dont like the terminology of spot 1 and 2. I dont think we need to number what goes where, it just has positions you can click like joints. all fixtures will have joint points and we can define a new one in position if we need to."

The form's picture and the plain-words version are in the Claude Doc "Build a fixture in the setup: plan" (https://claude.ai/artifact/3P9ujuiAvxa6aSWutb9DmE). Owner: Felix (fixtures). Contract review: Vera. Form review: Ben.

## What exists

- A setup's `workholding` is a flat list of `FixtureUse`. A use can stand on another's station (`FixtureConfig.on`) and pick its jaws (`jaw_set`).
- `place()` starts at the vise that holds the stock and works DOWN: what it stands on follows from it. Nothing places a vise UP from the riser it stands on. So two vises on one riser fail today: the second counts as holding the stock too (`StockHeldTwice`), unless somebody types its place on the table.
- `cam.fixtures.save_from_design` (#632) saves one fixture from design bodies. Setup templates keep uses, but per machine, with no ProShop number, and not inside one another.

## The rule: a built fixture is a recipe, and the setup holds its pieces

A built fixture is a list of pieces with their places and jaws. Picking one in a setup puts its pieces in `workholding` as ordinary uses. Everything that reads workholding (placement, solids, keep-out, simulation, part check, sheet, Post, design view) keeps working on the same flat list, and a design opens without the library.

### Contract, `cam-model`

1. `FixtureUse.idle: bool` (default false, left out when false). It holds no stock. `holding_use` becomes: has a seat, no `at`, not `idle`. A use with `at` stays idle as now, so old designs mean the same.
2. **Joint points.** `FixtureDef.stations` are the fixture's joint points, on every kind of fixture, vises too. The number stays inside the files; no screen, finding or sheet shows it. A new one made in position is added to the end of the use's own `def.stations` and, unless George unticks it, to the library fixture, so it is there next time.
3. `Mount.at: Option<Frame>`: a place in the parent's frame, used in place of the station: a piece dragged off its joint point, or one standing loose on the table. `station` is ignored when it is given.
4. `FixtureUse.group: Option<FixtureGroup { id, assembly, name, proshop }>`: which built fixture the use came from. `id` is the pick's own id within the setup, so one built fixture can stand in a setup twice. Only the form, the sheet and Save read it; no geometry does.
5. `BuiltFixture { id, name, proshop, pieces: Vec<Piece> }`, `Piece { id, of: Fixture(id) | Built(id), config, joint }`, in `cam-fixture` (`built.rs`), not `cam-model`: only the library reads it. The first piece is the bottom one; every other has `config.on`, naming a piece by its id. A piece standing loose on the table is saved with a `Mount.at` on the first. `joint` is the joint point's frame when it was saved: when the library's has moved since, the library's is used and a yellow finding says so.

### Placement, `cam-fixture`

- Step 2 of `place()` also works upward: an unplaced use whose parent is placed, stands on the parent. This runs in the same loop, so riser on riser on table settles whichever end is known.
- An idle use's jaws open as typed, else as the model is drawn (step 1b's rule).
- With no use holding stock, the group stands where its root's `at` says.
- With no use holding stock and nothing standing on it, a plate or riser picked first stands with its first joint point (its own origin when it has none) under the middle of the stock's bottom, so it shows before a vise is on it.
- `agree()` still refuses a use placed two different ways.

### Files

- One file per built fixture, `built/<id>.json` in the fixture library folder, written new-then-rename with the usual dated backup. Not inside `library.json`: a build from before this would drop the list on its next library save, and two PCs saving different fixtures would meet in one file.
- Pieces are named by library id, so a corrected vise reaches every built fixture. A setup keeps its own copies, as today.
- Nesting is flattened on pick, with use ids `<group>/<piece>/<piece>`. A loop or a missing piece is refused by name on SAVE. On PICK a missing piece is left out with a red finding and the rest comes in. Depth is limited to 8 and pieces to 50, the most a setup holds, since the file is hostile input.
- The design format gets one new file in `crates/doc/src/format/pending/`.

### Commands, `engine`

- `cam.fixtures.built {folder}`: list, with problems named.
- `cam.fixtures.built.save {setup, uses, name, id?, proshop?, as: new|replace, was?}`: from uses in a setup. Uses that came from one group and were not changed are saved as that built fixture (fixtures made of fixtures); changed ones as single pieces, said in the reply.
- `cam.fixtures.built.expand {folder, id, group}`: the uses for the setup form. The form then writes them with `cam.setup.update`, as one undo step.

## Pieces of work

1. **Contract and placement**: items 1 to 5, the upward step, tests. Two vises on one riser with different jaws; the holder changed from one to the other leaves the riser where it is on the table (`hold_stock_in`).
2. **Files and commands.**
3. **Form**: the Build a fixture view in the setup's Fixture section. Joint points are drawn on every piece; one is clicked, then the piece for it is picked and snaps on. **New joint point** makes one from a face, edge or hole of any piece (`cam.fixtures.pick` already reads these for the library editor), then dragged or typed. **Add a piece** sits at the top, always showing, with icons: Vise, Riser, Clamp, New plate, Saved fixture, From this design (`save_from_design`), From a file (STEP). It works both ways: piece then joint point, or joint point then piece (George, 2026-12-22 22:26 UTC: "where is to add a new fixture piece"). The list shows only what stands on what, with no empty rows and no numbers. The jaw picture cards already exist (#386).
4. **Clamps**: a new joint point on any piece. The library has one clamp model so far, the 8 in center slot clamp.
5. **New plate**: length, width, thickness and the shop's pull stud pattern, made as a Design component, then `save_from_design`. The template is not among the exported files. The nearest, FX 16, has 4 holes on a 3.780 in square: 0.630 in counterbore 0.250 deep, 0.336 in hole to 0.750. The template itself is measured before any size is built in.
6. **ProShop number**: Lou. `addFixture` exists and takes no number; the route from Millmold is his call.

Pieces 1 to 3 are the first thing George can use.

7. **Place on the machine**, below. After pieces 1 to 3 are in a Preview.
8. **Soft jaws cut to the part**, below. After pieces 1 to 3.

## Soft jaws

George, 2026-12-22 22:30 UTC: "we should also have soft jaws in that we can use and boolean from the setup". Asked how much clearance around the part, he said "no clearance".

- **Blanks are jaw versions** (`JawSet` with its own model) and are picked like any other jaws. The library already has three: the V562M's stepped soft jaws, and the 5OL1540CM's B-3 and large B-4. The two for the 5OL1540CM have no seat yet; each needs its floor and grip height before stock can stand in them.
- **The recipe is kept, never a model** (changed while building, 2026-12-22): `FixtureConfig.cut: Option<JawCut { into, clearance, to }>`, a "Cut the jaws to the part" tick on the vise holding the stock. The jaws are cut again from the part as it is now each time they are drawn or checked, so there is no saved cut model to go out of date and no file beside the library's. `into` is how far the part goes into each jaw and takes the place of `grip_inset`; the grip depth is the vise's own; `clearance` starts at **0**, an exact cut.
- **Cut straight down.** The pocket is what the jaw reaches of the held shape, carried up out of the jaw's top (the kernel's exact `swept_volume`), then an exact boolean. An undercut, chamfer or radius below the widest place never leaves metal over the part, so the part always lifts out. Where the kernel can't carry the shape up, the part's own shape is cut and a yellow finding says why.
- **What is held**: the stock when it is a body of the design, else the part bodies with a yellow finding (`FinishedPart`), since a first side holds a blank.
- **The real jaws don't follow the part.** `to: Option<HeldShape { volume, min, max, faces }>` is what the jaws were set to when the setup was saved. When the part no longer matches, a yellow finding says it has changed since these jaws were set and to check the real jaws. Saving the setup's fixtures sets it again.
- **Contact is not a collision, a real overlap is.** At clearance 0 pocket and part share faces with no common volume. The held-zone check skips a cut fixture; what the part still shares with any of its bodies (the vise's base, a jaw below the cut) is a `PartInWorkholding` finding.
- **Red findings**: a part set deeper than half a jaw's width (`TooFarIn`), less than 1/8 in of metal behind the pocket (`ThinBehind`), a jaw the part doesn't reach (`NotReached`).
- **Toolpaths** keep out of the whole blank jaw, as of any vise, so none enters the pocket over the part, and what that takes away is named by the finding every fixture gives (`FixtureBlocked`). Cutting closer than the blank is a later piece.
- **In a saved fixture** the tick and its numbers are kept and `to` is not. Picked in another job, the jaws are cut to that job's part and the reply says so.
- **Programming the jaws** themselves is a later piece: the cut jaws brought in as bodies of a Design component, so an ordinary setup machines them.

## Where a fixture sits on the machine

George, 2026-12-22 22:27 UTC: "when using a machine in the setup i would like to be able to select where it a fixture is on the machine. and maybe we can save machine configurations, or maybe they should just be fixtures". He then took the simple version ("okay i like it, build it and I will test it", 22:28 UTC): they are just fixtures.

- **The machine's table is a piece with joint points.** `Machine.table_joints: Vec<Frame>`, on the table (a UMC: the platter) with every rotary at zero, in machine coordinates. Drawn when the setup has a machine; the bottom piece snaps onto one, or is dragged or typed. No joint points are invented: a machine without any is placed by dragging or typing.
- **Setup**: `FixtureUse.on_machine: Option<Frame>` on a bottom piece, its mount on the table in the same coordinates. It moves nothing in the WCS. From it the setup's `offset_place` is worked out (`OffsetFrom::Fixture`, already in the contract, Wren's #433), which the travel check and the machine simulation read. A typed `offset_place` still wins.
- **Saved**: `BuiltFixture.places: Vec<{ machine, at }>`, at most one per machine. Picked in a setup on that machine, it comes up there.
- **One way to save it.** A setup template keeps what is not a fixture (stock, zero, operations) and names a built fixture by id in place of its pieces. The three vises on the VF-2SS are then one built fixture; templates that already list vises keep working.
- **Two bottom pieces** (three vises straight on the table): the recipe's first piece is the bottom one and the others stand loose against it (`Mount.at`), so the whole set moves together on the table.

Open with Finn: which table models and coordinates each machine record has, and the rotary zero on the UMCs. Open with Wren: templates naming a built fixture.

## Findings

Two pieces that overlap get a yellow finding naming both; nothing is refused (go-through). Joint points a neighbor covers stay clickable.

## Questions for Vera

1. `idle` as a flag, or the holder named once on the setup? The flag keeps old files readable and matches `at`.
2. `Mount.at` beside a required `station`: an older build reads the clamp as standing on that station, in the wrong place without a word. Should the design format version stop an older build from opening it?
3. A setup moved to another vise of the group: is keeping the root's place on the table the right rule for the zero as well?
