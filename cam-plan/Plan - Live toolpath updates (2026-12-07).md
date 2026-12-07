# Plan: Toolpaths that update as you edit

2026-12-07. Owner: the "Generate and show CAM toolpaths" thread. Reviewer: Verify Vera. Builds on #146 (Generate on a worker, Stop, progress) and on the keying plan `/mnt/project-files/cam-workspace/generate-incremental-plan.md`.

## George's ask (2026-12-07)

"Is there a reason we should wait until we go and press a generate button to generate toolpaths? Can we have generation happen real time?"

There is no good reason to wait. Toolpaths can remake themselves in the background whenever something they depend on changes.

## How it works for the machinist

- **Edit, and the toolpath follows.** Change a field on an operation's form, pick another face, change the tool, the stock or the model, and every operation that depends on the change is remade in the background. Nothing else is touched.
- **Fast operations look instant.** Face, contour, pocket, drill and the other 2D operations usually finish in a fraction of a second, so the new path just appears.
- **Slow operations show the old path until the new one is ready.** The old path stays drawn but faded and marked out of date, and the row shows "Updating 40%". When the new path is ready it replaces the old one. A path that no longer matches the design is never shown as current.
- **A new edit restarts the work.** If you change something again while an update runs, that update stops at once (the Stop from #146) and starts over from your latest values. Toolpaths already finished in that run that your new edit didn't touch are kept.
- **Generate stays.** The button still remakes anything out of date right now, and a per-operation Regenerate forces a fresh one when something looks wrong. Stop still stops everything.
- **An on/off switch.** "Live toolpath updates" sits beside Generate. With it off, everything works as it does today. It is on by default, and the choice is remembered per user (George's call; he can say otherwise).
- **Failures don't nag.** If a live update fails (a face that can't be cut, a tool too big), the row says why, in red, without a pop-up. The same failure isn't retried until something it depends on changes. Generate retries it at once.
- **Simulate and Post never use a stale path.** While an operation is out of date or updating, Simulate and Post wait for it or tell you which operation is still updating (`making(app, op)` from #146 already exists for this).

## How it is built

1. **Trigger.** After each change to the design (each document revision), the window waits a short pause (about 0.3 s after the last keystroke or drag) and then asks the engine which operations are out of date. The existing per-operation key and body check answer this cheaply, with no strategy run. The pause keeps typing "0.25" from starting three runs.
2. **What runs.** Every operation that is not suppressed and whose toolpath is missing or out of date. Order: the operation whose form is open first, then the rest in program order. An operation that depends on another (rest machining reads the stock the earlier ones leave) runs after it, as #146's `dependent_operations` already works out.
3. **Restart.** A new edit trips the running job's Stop flag and starts a new job once the pause passes. Results finish only into the shared store when the inputs they were made from are still current (#146's edit-while-making rule, already tested), so a stale result can never be kept as current.
4. **All cores.** Operations that don't depend on each other run at the same time (the plan agreed with the "Make CAM engines use all CPU cores" thread: group by rest dependencies, kernel `map_on_threads`, results stored in program order). One core is left free so the window stays smooth.
5. **The design is never written in the background.** A live update only makes toolpaths. Saved heights from height references (#197) are written by Generate and before Post, never by a live update, so the undo list holds only what the machinist did.
6. **Failures remembered by key.** The window keeps, per operation, the key of the inputs a live update failed on, and doesn't start that operation again while the key is unchanged. Nothing about a failure goes in the toolpath store (as today).
7. **What the key covers matters more now.** Today any change to a setup (its name, its notes) or to a part body anywhere remakes every operation on it. With live updates that would mean needless work on every edit, so part A of the keying plan (each toolpath keyed on exactly what it reads: the picked floor, loop or hole, the setup fields the strategy reads, the tool's cutting shape and holder) is built right after the live trigger.

## Proof

UI scenario tests (window harness, as in #146):

- An edit to a field starts a job after the pause, and only for that operation and its dependents.
- Typing several keystrokes within the pause starts one job, not several.
- A second edit while a job runs stops it and the toolpath shown matches the latest values.
- A slow operation shows the old path marked out of date and its progress, then the new path.
- A failing operation shows its reason, isn't retried until its inputs change, and Generate retries it.
- With the switch off, no edit starts anything.
- Live updates never add an undo step.

Engine tests (keying, part A): rename the setup or change its notes and nothing is remade; change the stock top or the WCS and that setup's operations are remade; change a tool's description and it is reused, its diameter and it is remade; fillet an edge far from a picked pocket floor and the pocket is reused.

## Order

1. Live trigger, restart, out-of-date display and the switch, stacked on #146 (this thread).
2. Keying on exactly what each operation reads, 2.5D first (this thread); 3D faces near the tool stack with the 3D thread's `faces_near`.
3. Independent operations on all cores (this thread, with the multicore thread's rules).

## Verify Vera's conditions (2026-12-07, OK to build with these)

1. **Stale rule.** A result lands only if its full input key still equals the current key, re-checked, never "the edit didn't touch it". A dependent's key includes its sources' toolpath keys (rest, Conservative stock, links), so remaking a source invalidates the dependents' old results. The same goes for results kept from a stopped batch.
2. **Keying part A over-includes.** A missed input shows a stale path as current, which is the one unsafe failure here. The key holds everything the strategy reads: height-ref levels (whole-body spans, picked faces), Conservative carried stock, fixture sections (#173), the machine, the tool's cutting shape and holder. The part, gouge and fixture checks keep their own key over the WHOLE part, stock and fixtures. Test: a far edit reuses the path and re-runs the part check.
3. **Heights.** Key on the resolved heights, not the saved absolutes, so #197's write from Generate or Post doesn't make every operation stale. Otherwise Post would wait on itself.
4. **Post and Simulate.** At the press, snapshot the revision, wait on `making()` for every operation in the program, then check each operation's key against that revision. Only that set is posted or simulated. If the design changes mid-run, discard or hold the output. "Post anyway" never covers staleness, an unchecked operation or a failed one. A failed operation with an old faded path counts as having no current toolpath.
5. **No background writes.** The live path never writes the doc, including `Setup.findings` and `clear_settled_findings`. Test: the undo list and the revision are unchanged after a live run.
6. **Stale numbers say so.** A faded stale path says "out of date" wherever its numbers show: click-inspect, the sheet preview and cycle time.
