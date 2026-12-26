# Plan - Fusion migration (2026-12-10)

Owner: Link Lou (stream F). The exporter half is built in GeoOtto/proshop-project by the shop's Fusion role (Fusion Fred). Gate: Verify Vera checks this plan, then one PR per step.

## The ask

George, 2026-12-06 (roadmap stage "Shop rollout"): when the shop switches, bulk-download every part from Fusion's cloud. Then convert the models, setups, tools and every toolpath and its settings into Millmold ops, with a per-job list of what couldn't be mapped. The integrator (2026-12-10) put it next on the roadmap, with three rules: a plan PR first; it says what Fusion can export read-only, the order of steps, and what can't carry over; and nothing is written in Fusion.

## What is already built that this reuses

- **The neutral job bundle** `solidcraft-cam-job/1`, its reader `crates/cam-import`, locked toolpaths (`Strategy::Locked`, #252, #253) and `cam.job.import` (#311).
- **The `rebuild` block** (#343): the exporter states each op in Millmold's own terms (strategy, heights, step-downs, stock to leave, cycle) with its picks in model coordinates. Live ops are made from it with exact face, edge and hole matching (#345), and compared with the original's moves (#350). The SurfCAM plan (`Plan - Rebuilt SurfCAM operations (2026-12-09).md`) built these for SurfCAM. Fusion is a second exporter writing the same bundle.
- **Tools:** the shop's Fusion add-in already exports the hub libraries to K: as `solidcraft-tool-library/1` (proshop-project #13). A job's tools match those library tools by `cam-library`'s rule.
- **Setup sheet and job file** (#4, #346): program names and numbers, the Work Order link.

So this plan adds little Millmold code. Most of the work is the exporter, plus the setup-level pieces the bundle doesn't carry yet (step 3).

## Ground rules

- **Upstream-clean (George's pick, 2026-12-05).** Millmold never opens, drives or reads Fusion or its files. The exporter lives in proshop-project and writes our neutral bundle; `crates/cam-import` reads only that. No Fusion type, strategy or parameter name decides anything in this repository: `source_type` and `source_settings` are shown, never parsed. Test bundles are hand-written from analytic shapes.
- **Nothing written in Fusion or its cloud** (integrator, 2026-12-10). The exporter:
  - opens each design read-only and in the background (`documents.open(dataFile, visible=False)`);
  - reads it, then closes it **without saving**;
  - never saves, uploads, moves, renames, makes a new version, or changes a tool library;
  - writes only local files (STEP, the bundle, an archive copy).
- **Shop traps it must respect** (proshop-project's Tool Library and Fusion add-in readmes):
  - Read a tool only through `toJson()`, never through its parameters. Touching a library or document tool's parameters drops its expressions record.
  - Never call `DocumentToolLibrary.add()`: it crashed Fusion twice.
  - Never read every hub library in one call: it hung Fusion for about 3 minutes.
  - One design opened per step. Fusion crashed opening one design during the usage survey (one design with CAM in it), so a crash must skip that design and carry on.
- **George's go-through rule (2026-12-08).** Import never refuses a job for what it couldn't map. Each gap is a named red finding on the op or setup, and the programmer decides.

## What Fusion's API can export, read-only

To confirm on George's Fusion version, read-only, before the exporter is built (step 1). The usage survey (`/mnt/project-files/fusion-cam-usage-survey.md`, 2026-12-05) already read most of these from 65 documents through Fusion's MCP server, without saving.

| What | How (Fusion API, read-only) | Into the bundle as |
|---|---|---|
| Every design, with its folder | Data API: hub → projects (Customers, Ongoing Jobs, Done Jobs, Templates, Library) → folders → data files, with version number and modified date | The inventory (step 0), matched to K: parts by Fusion Drive Mirror's part-number grouping |
| A local copy of the design | `exportManager` Fusion archive (`.f3d`) | Kept on K: as a backup, never read by Millmold |
| The model | `exportManager` STEP of the root, one body per occurrence, with component names | `model.step`, plus a body list naming which bodies are part, stock or fixture |
| Setups | `cam.setups`: type, WCS (origin and axes), work offset, program number and comment, stock mode and its size or solids, fixture bodies, machine | `setups[]` (origin, `x_axis`, `z_axis`, work offset), plus the step-3 additions |
| Operations | `setup.allOperations`: strategy, suppressed/protected/optional, tool, and every parameter (value plus expression text) | `operations[]`: name, tool, rpm, feeds, coolant, comp, spindle direction, `source_type`, `source_settings` (every parameter as shown text) |
| Picks | Each op's geometry parameters: contour chains (edges), selected faces, hole faces, boundaries | `rebuild.picks`: edges as lines and arcs, faces as sampled points, holes as point + axis + depth + diameter, all in model coordinates, mm |
| Tool orientation (3+2) | The op's tool orientation (Z and X axes) | `work_plane` |
| Tools | `documentToolLibrary`, each through `toJson()` | `tools[]` in `solidcraft-tool-library/1` terms (the #13 converter), matched to the K: library |
| Toolpath moves | Post the op with **the shop's own neutral post**, a new `.cps` written in proshop-project. It writes our moves JSON from the post's motion callbacks: rapid, linear, arc, cycle point, tool axis. It writes only a local file. | `moves/<op>.json` |
| NC programs | `cam.ncPrograms`: which ops each holds, name, number, comment, post properties | Program grouping and options (step 3) |
| Probe ops, Manual NC | Probe type and settings; pass-through text | Millmold probe ops (Paul's types) and Manual NC (#312) |

Toolpaths that are out of date in Fusion can't be posted without regenerating, and regenerating changes the open document. **George, 2026-12-10 (card): bring it over flagged.** The exporter never regenerates. Such an op comes over rebuilt from its settings only, with no original moves to compare against, and a red "Fusion's toolpath was out of date: not compared".

## What can't carry over

Each of these is named in the job's "couldn't map" list, never dropped silently.

- **The design's history.** Sketches, the timeline, features and user parameters (the templates' `dtwidth`, `gripper_z` and the like) don't come over. The model comes over as solid bodies (STEP). A Millmold design can be edited from there, but not by the Fusion features.
- **Linked components** (vises, risers, `_Fixture` assemblies from Templates and Library) come over as bodies. Where the component's source design maps to a fixture in our library through an explicit, exact name table (Felix's library holds the same Library workholding), the setup gets that library fixture. Anything else stays a fixture body.
- **Toolpath edits.** Toolpath Trim (167 uses in the survey) and Delete Passes (94) don't come over: a rebuilt op regenerates whole. When an op has edits, its Fusion moves are kept as the suppressed locked original, with a red finding "Fusion's toolpath was trimmed: the rebuilt op is not". Mapping Fusion's trim boundaries to `cam-edit` trims is a later step, if George wants it.
- **Strategies Millmold doesn't have yet.** These come in as locked ops (Fusion's moves, posted as they are), with a red finding saying so:
  - Steep and Shallow until it lands. Flow until it lands.
  - Blend, Ramp, Rotary, Project, Flat, Pocket Clearing, Morph and the rest of the long tail.
  - Each turns into a rebuilt op as its strategy lands, by exporting the job again.
- **Settings with no Millmold field.** Examples: feed optimization, smoothing details, Fusion's expressions (a step-over typed as `tool_diameter * 0.4` comes over as its value), and probe actions on out-of-position. These go into the op's gap list.
- **Expressions on tools and feeds.** Values only.
- **Patterns** (8 in the survey). Each instance comes over as its own op, or locked when it can't be rebuilt.
- **Fusion's cloud features.** Versions other than the latest, comments, shares, and Fusion's own setup sheets.
- **NC program post properties with no Millmold post option.** These are named per program.

## Order of work

0. **Inventory (exporter, read-only, about 1 day).**
   - List every design in the hub, with its project and folder, version and modified date.
   - Match each to a ProShop part through K: and the Fusion Drive Mirror folder names.
   - Mark which have CAM. This needs the document opened, so it is done in step 4's batch, which records "no CAM" and moves on.
   - Output is one CSV on K:. George sees the counts before anything else runs.
1. **Exporter, one design (proshop-project, about 1 week).**
   - The bundle writer (model STEP, setups, tools, ops with `source_settings`, the neutral post for moves, the archive copy) and the read-only rules above.
   - Proved on 3 to 5 designs George names. The head-to-head jobs are the natural pick.
   - Checked by the shop's bug reviewer (Bugs) on the ProShop side, and by this thread with `cam_import::read_bundle` (every bundle reads with no refusal).
2. **The `rebuild` mapping, for Fusion (exporter, about 1 week).** Fusion's types and parameters are mapped to the neutral block in the exporter, in this order (by use in the survey):
   - 2D Contour, Drill (all cycles), 2D Chamfer, Face, Bore, 2D Adaptive, Trace, 2D Pocket, Slot, Thread mill.
   - Then 3D Adaptive and Parallel.
   - Then Probe and Manual NC.
   - `RebuildKind` grows here (Millmold side, one small PR each, as #343 did): Chamfer2d, Bore, Adaptive2d, Trace, Slot, ThreadMill, Adaptive3d, Parallel3d, Probe, ManualNc.
3. **Setup-level additions to the bundle (Millmold, about 1 week, contract first).** These are additive in v1. Each comes in as Millmold already has it, or as a named gap:
   - stock from a solid, from the preceding setup, or as a fixed or relative box;
   - fixture bodies and library fixtures;
   - the machine, through an explicit table, never a guess;
   - NC program grouping, number and comment;
   - the per-op suppressed, optional and protected marks.
4. **Batch (exporter, runs overnight).**
   - One design per step, resumable from a ledger. A crash or a timeout marks that design "skipped: Fusion stopped" and the batch goes on.
   - Paced so George's Fusion stays usable.
   - About 1,150 designs at roughly a minute each is about 20 hours, so a few nights.
   - Bundles go to a staging folder on K: (`K:\Millmold Migration\<customer>\<part>\<design> v<n>\`), never into the part's own folders.
5. **Convert (Millmold, batch).**
   - `cam.job.import` on each bundle, then Generate, then compare (#350).
   - Writes the Millmold design beside its bundle in staging.
   - Writes a per-job report: ops rebuilt, rebuilt with gaps, or locked, each with its reasons, plus the compare results.
   - One summary page lists every job, worst first.
6. **File into the part folders.** Copying a converted design into `<part>\CAM_Data\` needs George's go. It never overwrites, is the same visible step as program filing (#118), and is done per job or in one batch as he chooses.

Each step is its own PR (Millmold) or its own Bugs-reviewed change (proshop-project). Steps 1 and 3 can run in parallel.

## Checks (Vera)

- Every bundle reads through `read_bundle` under the existing hostile-input rules. The exporter is not trusted.
- Every rebuilt op is red ("not yet compared") until compared with Fusion's moves. A rebuilt op that cuts deeper than Fusion's is red.
- Frames: a 3+2 op's moves, a G55 setup and an inch design each round-trip on hand-written bundles before any Fusion export is read.
- Stock from the preceding setup is never trusted as a box. It is the previous setup's conservative stock, as Millmold already does, or a gap.
- Nothing posts to a machine from a migrated job until a programmer has opened it, regenerated it and posted it under the usual rules.

## Questions for George

Defaults until he says otherwise (told 2026-12-10): every design with CAM, counts shown first; converted jobs to the staging folder.

1. **Which designs:** every design in Fusion, or only jobs with programs in them? Or only Ongoing Jobs plus the last N years of Done Jobs?
2. ~~Toolpaths that are out of date in Fusion~~: answered 2026-12-10, bring them over flagged, never recalculated.
3. **Where converted jobs go:** a separate migration folder on K: until a programmer checks each one, or straight into each part's `CAM_Data` folder?

## Not in this plan

Changing anything in Fusion. Reading `.f3d` files in Millmold. Templates (111 designs) and the Library project as jobs: the templates come over as bodies through the fixture library's own plan, not as jobs. SurfCAM, which has its own plan.

## Vera's points (plan check, review 6272146389, 2026-12-10), each step's PR is held to them

1. **Units at the API.** Fusion's API gives lengths in cm and angles in radians; expression text is in the document's unit. The exporter writes mm and says so; the reader keeps refusing a bundle without its unit. Step 1's proof includes an inch design with a known dimension (1.000 in reads as 25.4 mm in picks, heights, stock to leave, tool sizes and moves).
2. **Moves from the neutral post follow the Locked rules (#248).** The frame is stated (model coordinates, or the setup WCS with its transform; 3+2 moves un-rotated into the model). Tip or centre is stated (Fusion posts the tip). Comp is stated: a control or wear comp op is a nominal path and comes over marked so. Cycles are expanded or canned as stated, with the arc plane. Feeds in mm/min with rpm and spindle direction. The `.cps` is written from scratch from Fusion's documented post API, never adapted from Autodesk's sample posts.
3. **A locked op keeps the document's own tool.** Its moves were made with that stick-out, holder and length. The bundle carries the document tool's geometry for the part, holder and fixture checks; the library match is the link only, and a difference is a finding naming it. A library tool never silently replaces it.
4. **Out-of-date toolpaths:** settings only, red, not compared (George's answer). The exporter checks each op's toolpath is valid before posting it, and never posts a stale op's moves.
5. **Suppressed ops** come over suppressed and never post. Optional and protected marks are kept as shown attributes. Program numbers follow George's O-number rule; a Fusion number that differs is shown with a note.
6. **Stock:** from the preceding setup = Conservative stock or a gap. A relative box comes over as the computed box with its rule as a note, never re-derived from Fusion's offsets.
7. **Checks:** the hand-written round-trip set adds an inch design and a comp-in-control op. A locked op is part-checked against the bundle's tool geometry before it can post.
