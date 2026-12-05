# Plan: fixture library in the Manufacture workspace (2026-12-05)

Stream I (fixtures), branch `cam-fixtures`. Written in Planner Polly's format by the fixtures thread ("Build a fixture library into CAM setups"). Plan check by Verify Vera at ce63e3c687 (2026-12-05): approved to start PR 1 with her seven points, which are written in below and marked (Vera 1-7).

## 1. What it is for

George, 2026-12-05: "In fusion I have several files with the vises and base plates and different per part fixtures and I put them into the design workspace and then use them in the cam one. I would like the fixture selection to have these for me to select and manipulate between the different configurations I use the vises in." And: "we should have a dovetail stock config."

Today, in Fusion, each job means inserting the vise, plate or fixture files into the design by hand, moving the jaws to the stock, and then telling CAM which bodies are fixtures. The goal: workholding is picked in the setup, from a shop library, and set up by values, not by dragging bodies.

What George sees, in SolidCraft's own UI pieces (stream G draws them; this plan owns what they mean):

- **The setup form gets a Workholding section** under Stock. A list picks from the shop's fixture library: vises, base plates, dovetail fixtures, per-part fixtures (soft jaws, plates made for one part). Each pick shows its options:
  - a vise: **jaw set** (from the jaw sets saved with that vise: hard, soft, step, machinable), **opening** ("to the stock", the default, or a typed value), **grip depth** (how far the stock sits in the jaws, from parallels or a step), **turned** 0° / 90° / 180° / 270°, **on** a base plate and its station (or straight on the table);
  - a base plate: where it sits on the machine table (centred on the C table for the UMCs);
  - a dovetail fixture: the **tenon** it grips (width, height, angle from the fixture's own rule), turned, on a plate or the table;
  - a per-part fixture: placed by its own seat, nothing to set.
- **Saved configurations.** A vise set up the way George uses it often ("6 in vise, soft jaws, on the plate, station 2, turned 90°") is saved under a name in the library and picked in one click.
- **The stock follows the workholding.** With "opening to the stock", the moving jaw closes on the stock's width; the stock sits on the seat (parallels, the step of a jaw, the dovetail's floor) against the fixed jaw; the WCS can be put on the stock as today. Change the stock and the jaws move with it.
- **Dovetail stock**: in the Stock section, a **dovetail tenon** option on a box stock (width, height, angle; the fixture's own sizes as the default). The tenon shows on the stock, the simulation starts from it, and the setup sheet says what to prep.
- **The 3D view in Manufacture shows the workholding** (in the theme's fixture colour, see-through on demand), and the simulation checks the tool and holder against it.
- **Warnings, never silent:** a grip shallower than the fixture's minimum, a stock wider than the vise opens, a part body that reaches into the jaws or the tenon, a fixture model file that can't be found. Per George's rule these are warnings on the setup; the toolpaths are still made. The simulation's collision checks stay refusals as they are.
- **Library window** (Manufacture tab, beside the tool library): the fixtures, their pictures, configurations, and an **Add fixture** that makes a library entry from a STEP file or a SolidCraft design: pick the bodies that are the base, the fixed jaw and the moving jaw, the jaw faces, the slide direction and the seat.

George's calls (my pick first; Vera agrees with a, a, a; George picked 3 (a) on a card, 2026-12-05 21:13 UTC: "Keep them with the CAM setup only"; 1 and 2 going ahead on (a) unless he says otherwise):

1. **Where the shop's fixture library lives.** (In the app: a fixture library folder set in Preferences, Vera 7.) (a) One shared folder on the shop's Google Drive, found on each PC the way his other tools find their folders: every PC sees the same vises; editing is one person at a time. (b) Each PC keeps its own: no sharing, each PC set up by hand. Pick (a).
2. **Opening by default.** (a) The jaws close on the stock by themselves, and a typed opening is the exception. (b) Opening is always typed. Pick (a): it is what "jaw opening set to the stock" means and keeps the jaws right when the stock changes.
3. **Fixture bodies in the design.** (a) Workholding lives with the machining program only and never appears in the Design workspace's parts or bill of materials. (b) It is inserted into the design as parts, the way it is in Fusion today. Pick (a): the design stays the part; the bill of materials and STEP exports don't pick up the vise.

## 2. Read first

- Contracts: `crates/cam-model` `Setup` (`fixture_bodies`, `stock`, `wcs`), `Stock`, `Machine.models`; `cam-plan/INTERFACES.md`; `crates/cam-library` (the pattern for a versioned library file: `Family`, a damaged entry left out and reported, `compare`/`replace` on re-import); `crates/cam-sim` `Obstacle`, `check_part(…, fixtures: Option<&dyn Obstacle>)`, `EventKind::FixtureCollision`; `crates/cam-sheet` `FixtureGeometry`, `SetupExtras.fixtures`; `crates/doc/src/manufacture.rs` and `cam.setup.*` on `cam-workspace-ui` (PR #13).
- Upstream: `.agents/skills/solidcraft-file-formats` (a new saved field is one file in `crates/doc/src/format/pending/`), `solidcraft-commands` (every action a command with a schema, no dialog from a programmatic call), `solidcraft-layers` (placement maths in a feature crate on `crates/math`, bodies only through `kernel-api`), `solidcraft-ground-rules` (no vendor models in the repository), `solidcraft-crash-safety`, `solidcraft-mechanisms` (`component.insert_design` and linked designs: considered for the geometry and not used, see step 4).
- Public sources: vise and dovetail geometry is general practice (a fixed jaw, a moving jaw on one slide axis, a seat; a dovetail as a tenon of given width, height and flank angle, gripped by two angled jaws). Each fixture's numbers (jaw width, max opening, tenon sizes, minimum grip) come from its maker's published data sheet or the shop's measurement, and live only in the shop's library, not in the repository.
- Already in place and kept: `Setup.fixture_bodies` (design bodies used as fixtures) keeps working for a fixture modelled in the design itself; the library is a second way, not a replacement.
- Not used: copying a fixture's bodies into the design as linked components (`component.insert_design`). It would reuse link and relink, but every vise would appear in the bill of materials, the STEP export and the Design browser (decision 3).

## 3. Steps in order

1. **The model types** (`crates/cam-model`, new `fixture.rs`; a PR the integrator merges, every reader reviews). Plain serde data:
   - `FixtureDef { id, name, kind: FixtureKind (Vise, Plate, Dovetail, Custom), model: ModelRef, parts: Vec<FixturePart>, slide: Option<Slide>, jaw_sets: Vec<JawSet>, seat: Seat, mounts: Vec<Frame>, stations: Vec<Frame>, min_grip: Option<f64>, dovetail: Option<DovetailRule>, configs: Vec<FixtureConfig> }`.
   - `ModelRef { path, sha256 }`: a STEP or SolidCraft design file, relative to the library folder; the hash tells a changed file from the one the setup was made with. **The copy in a setup holds no geometry**, only this reference (Vera 1).
   - `FixturePart { name, bodies: Vec<String>, role: Base | FixedJaw | MovingJaw | Jaw { set } }`: which bodies of the model move together.
   - `Slide { axis: Vec3, closed: f64, open_max: f64 }`: the moving jaw's direction and range, in the fixture's own frame (mm).
   - `JawSet { name, bodies, seat_offset }`: jaw plates swapped as one; soft jaws for one part are a jaw set or a Custom fixture.
   - `Seat { frame: Frame, against: Option<Vec3> }`: where the stock's bottom sits and the fixed-jaw face it is pushed against.
   - `DovetailRule { angle, width_min, width_max, height }`: the tenon the fixture grips.
   - `Frame { origin: Vec3, x_axis: Vec3, z_axis: Vec3 }`.
   - `FixtureConfig { name, jaw_set: Option<String>, opening: Opening (ToStock | Value(mm)), grip: Option<f64>, turn: QuarterTurn, on: Option<Mount { fixture, station }> }`.
   - In `Setup`, with serde defaults so older files read unchanged: `workholding: Vec<FixtureUse>` where `FixtureUse { def: FixtureDef (a copy, as tools are copied into the program), config: FixtureConfig, at: Option<Frame> (for a fixture on the table) }`. The copy keeps a design openable on a PC without the library; re-reading the library compares by id and hash, like the tool library's re-import.
   - `Stock::Box` gets `tenon: Option<Tenon { width, height, angle, along: X | Y }>` (serde default): the bottom `height` of the box, narrowed to `width` at the top of the tenon with flanks at `angle`. Its frame is the stock's own: the setup's WCS, the same frame `Stock::Box` `min`/`max` are in, so `along` is the WCS X or Y (Vera 2a). `Stock::Cylinder` gets none in this plan.
   - **Who may ignore a tenon** (INTERFACES, Vera 2c): ignoring it only adds material, so a reader may ignore it only where that is conservative (simulated stock, holder clearance). Anything that would cut in the wedges beside the tenon, or count their floor as material (a facing or roughing strategy, an "air cut" skip), honours the tenon or refuses the stock.
   - **What stays fixed** (Vera 3): the design, the part, the stock and the WCS never move because of workholding. The workholding is solved around the stock and placed relative to it: the seat goes under the stock's bottom (or the tenon's), the fixed jaw against its face, the moving jaw at the opening, then the vise, the plate station and the table follow from that. A new grip, opening, jaw set or turn changes only the fixture parts' frames.
   - Integrator's shape notes (2026-12-05): `fixture_bodies` stays; when both are set, `workholding` is authoritative for placement and the sheet, and `fixture_bodies` are extra obstacles. Every length mm, every angle radians, no inch fields (display units stay in the UI and the sheet). Each `FixtureDef` carries `source` (maker's catalogue page or George's word), per ROLE-RULES' defaults rule. `MODEL_VERSION` is bumped only if a reader checks it; serde defaults already keep old files readable.
   - The same PR (opened by this stream after Vera's plan check, as a contract PR): updates every merged crate's `Setup` and `Stock::Box` literals (toolpath, sheet, sim, post, engrave, library; the workspace once #13 lands) and runs their tests on the merged state; adds the INTERFACES row (`FixtureDef`, `FixtureUse`: produced by stream I, read by C, E, F, G), the WORKSTREAMS entry for stream I and the `xtask/src/layers.rs` row for `cam-fixture` (layer 1).
2. **Library files and placement maths** (new crate `crates/cam-fixture`, layer 1 on `cam-model` and `math`, a row in `xtask/src/layers.rs`):
   - read, check and write `solidcraft-fixture-library/1` (a folder: `library.json` plus the model files it names), with `cam-library`'s rules: a damaged entry is left out and reported, the rest loads; size limits; hostile input never panics.
   - `place(use, stock, machine) -> Placement { parts: Vec<(name, Frame)>, findings: Vec<SetupFinding> }`: the rigid transform of every fixture part in the setup's WCS, solved outward from the fixed stock (Vera 3): stock → seat and fixed jaw → vise body → plate station → table; the moving jaw slid along the slide axis to the opening. The stock frame is an input, never an output. Pure maths, exact, no meshes.
   - Frames (Vera 4): right-handed, unit, `y = z × x`, as `Wcs` and cam-sim use; a skew or non-unit frame is refused by the commands with the field named. A quarter turn of a vise is about its own seat frame's Z through the seat origin (so the stock stays put and the vise turns under it); a quarter turn of a vise on a plate picks which station frame orientation it is mounted in, about the station's origin.
   - "opening to the stock": the stock's extent along the slide axis at the jaw, measured after the turn (for a tenon, the tenon's width at the grip line), clamped to the range with a finding when it doesn't fit; the jaws are then drawn at their limit.
   - Findings (a new `SetupFinding` list, shown like toolpath findings): `GripTooShallow { grip, min }`, `OpeningOutOfRange { needed, max }`, `TenonDoesNotFit` (width, height, angle, and `along` matching the fixture's slide axis after the turn, Vera 2d), `ModelMissing { path }`, `ModelChanged { path }`.
3. **Commands** (engine, with schemas; stream G's files, written with the workspace thread or by it):
   - `cam.fixtures.library {path?}` lists the library; `cam.fixtures.add {path, def}` adds a definition (the Add fixture form calls it); `cam.fixtures.config.save {fixture, config}`.
   - `cam.setup.create/update` gain `workholding?: [ {fixture, config | config_name, at?} ]` and the stock's `tenon?`.
   - `cam.setup.placement {setup}` answers the placed parts, the stock frame and the findings (read-only; the view and the sheet use it).
4. **Fixture geometry in the app** (app crates, through `kernel-api` and `crates/io`'s existing STEP and design readers): a fixture's model is read once per path and hash into bodies held by the Manufacture program, never put in the design's model tree (decision 3). Placed bodies are shown in the Manufacture view, and an exact kernel-backed `Obstacle` (the one cam-sim already expects for design bodies) answers for them. A model missing on this PC: the setup shows `ModelMissing`, and **every** simulation result of every toolpath in that setup carries a "fixtures not checked" finding, in the result, on screen and on the sheet; it never treats them as absent (Vera 1).
   - **Upstream-clean** (Vera 7): the app knows only "a fixture library folder", set in Preferences. Where that folder is at the shop (George's shared Drive folder) is his setup, never SolidCraft code or text.
5. **The setup form and the library window** (stream G owns the setup form; this stream supplies the Workholding section as its own file, agreed with Wren the way the operation forms were split). Add fixture: pick bodies per role, faces for the seat and the fixed jaw, the slide axis from an edge or face normal, ranges typed.
6. **Simulation** (stream E): the placed fixture bodies are the `fixtures` obstacle of `check_part`; the stock starts as the box minus what the tenon prep removed. In stage 3 machine simulation the workholding rides on the table's last axis (the C table on the UMCs), so tilts check the holder against the jaws. A second check for dovetail work: a part body reaching below the tenon's top or into a jaw's swept space is a `PartInWorkholding` finding. It needs the part bodies, so it is **not** in `cam-fixture`: it lives in the app's kernel layer, beside the kernel-backed obstacle (Vera 5). It is exact: a kernel boolean of each part body against the grip zone (the jaws' box over the grip depth) and the tenon zone, reported when the common volume is over 1e-3 mm³, never from a mesh (mesh-decisions rule).
7. **Setup sheet** (stream F, `cam-sheet`): each fixture with its name, configuration in words (jaw set, opening, grip, turned, station), its box and top faces (`FixtureGeometry` already has those); for dovetail stock the tenon size and "dovetail prep" so the operator knows the blank needs it.
8. **The dovetail prep** itself: the tenon is cut in an earlier setup or bought prepped. This plan only describes the tenon on the stock; cutting it is a 2D contour with a `DovetailMill` (tool kind already in the model), which stream C can offer as a ready "dovetail tenon" operation later. Out of this plan's build.

## 4. Budget

- Placement is a few frame products per fixture: microseconds.
- Reading a vise STEP of a few MB into the kernel: measured on the first real model before PR 3 and written there; done once per file and hash, off the window thread, cached for the session.
- Fixture collision checks use cam-sim's existing branch and bound; a vise adds a handful of bodies. Measured on a reference vise (boxes) in PR 4.
- Memory: the fixture bodies once per model, shared by every setup using it.

## 5. Failure modes (what George sees; hostile input never panics)

- Library folder not found on this PC: the list says so and how to set it; setups already saved still open from their copies.
- Damaged library entry: left out and named; the rest load.
- Model file missing or changed: a warning on the setup; simulation says fixtures weren't checked. Changed: offer to update the setup's copy.
- Stock too wide for the vise, grip too shallow, tenon doesn't match the fixture: warnings on the setup, the jaws drawn at their limit; toolpaths are still made.
- Any value not finite, a zero axis, an opening below closed: refused by the command with the field named.

## 6. Tests (hand-made, analytic; no vendor models in the repository)

- A reference vise built from boxes in the test (base, fixed jaw, moving jaw, two jaw sets) and a reference plate with four stations: placement of the moving jaw for stock widths inside, at and past the range; turned 90° and on station 3: every part's frame by hand.
- Grip and seat: stock on 1 in parallels in a 2 in jaw gives a 1 in grip and every fixture frame by hand.
- What stays fixed (Vera 3): changing the grip, opening, jaw set or turn changes only the fixture parts' frames; the stock and the WCS are bit-for-bit unchanged.
- Composition (Vera 6): stock turned 90° in the vise (the opening is the stock's other side, measured along the slide after the turn); a vise on a plate at 270°; an out-of-range slide gives `OpeningOutOfRange` with the jaws at their limit.
- A tenon along the wrong axis for the fixture's slide gives `TenonDoesNotFit`.
- Dovetail: a tenon of width w, height h, angle a in a fixture with the matching rule: fit; a tenon too wide or of another angle: `TenonDoesNotFit`. Stock removal starts from the box minus the two flank wedges: the removed volume equals `2 · ½ · h · (h · tan a) · L` by hand and the exact kernel boolean volume (Vera 6).
- Simulation: a rapid through the fixed jaw of the placed reference vise is a `FixtureCollision` at the hand-computed point; a tool cutting the stock above the jaws is none.
- Library files: round trip; a damaged entry left out; hostile values in `hostile_params_never_panic`; older design files with no `workholding` read unchanged.
- At the shop, outside the repository: George's own vises read from his exported files and checked against his Fusion setups by eye.

## 7. Release

1. PR 1, `cam-model` types (step 1), to the integrator and every reading stream.
2. PR 2, `crates/cam-fixture` (step 2) with the tests above.
3. PR 3, commands and fixture geometry in the app (steps 3, 4), after the workspace PR #13 is merged.
4. PR 4, the Workholding section and the library window (step 5), with screenshots of my own.
5. Simulation and sheet wiring (steps 6, 7) as small PRs in streams E and F, or here by their agreement.

## 8. George's existing vise and plate models

- His Fusion files are Autodesk's format and are never read by SolidCraft or put in the repository. The path in: each model is exported from Fusion as STEP (by hand, or by a small script in the ProShop project, which already drives Fusion), into the shop's fixture library folder. Add fixture then makes the entry from the STEP once: pick base, jaws, seat, slide. The shop's library and its STEP files stay on the shop's Drive, read at run time.
- Asked of the ProShop project (issue on GeoOtto/proshop-project): which vises, plates, dovetail fixtures and per-part fixtures the shop has, maker and size, where their files are and in what format, and how each is usually set up.
