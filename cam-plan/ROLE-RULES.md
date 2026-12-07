# Role rules for the CAM work

Every CAM role thread follows these, on top of upstream's `AGENTS.md` and its skills. Modeled on the ProShop project's `Role rules.md`. Written 2026-12-05.

## Who does what

The table is in `cam-plan/README.md`. The **coordinator** (the project chat's Claude) starts and restarts threads, routes work between roles and carries questions to George. The **integrator thread** owns the roadmap and the `cam` branch. A role thread reaches another role through the coordinator, or directly when its work depends on that thread's work.

## George

- He owns the shop and is not a coder. Plain words, "you", what he will see and press. No code, file names, shas or ids in replies unless he must go there. Short replies, American spelling.
- His call: what the screen shows, which machine or job a trial uses, any shop rule, anything that reaches a real machine. Yours: how it is built and how it is proved.
- Every default is measured, from a published source (a Haas manual, a tool maker's catalogue), or his word. Say which.
- **Toolpaths default to a toolpath** (George, 2026-12-05: "As a rule of thumb I would always like the tool paths to default to create a toolpath"). A strategy makes the toolpath for everything it can cut safely, and names each problem spot as a finding on the result, for example a corner over the engagement limit, a hole too small for the chamfer, or a piece with no room to enter, which is left uncut. It refuses only when it can make nothing at all, or when a value is invalid. This does not relax the safety refusals in the post and simulation. Details are in INTERFACES.
- Roles do not post decision cards themselves unless their thread has the card tool. Otherwise send the card text to the coordinator: the question, two to four options each with one consequence, your pick first with its reason.

## Upstream's rules still hold

- Never crash: no unwrap, expect, panic or unsafe outside tests. Hostile input never panics.
- Layers: kernel operations in `solidcore/`, one feature's math in its own crate that reaches the kernel only through `kernel-api` (skill `.agents/skills/solidcraft-layers/SKILL.md`). The CAM crates are the ones `cam-plan/INTERFACES.md` lists; nobody adds another without the integrator.
- Everything is a command with an I/O schema; programmatic calls never open dialogs (skill `.agents/skills/solidcraft-commands/SKILL.md`).
- Model decisions use exact geometry. Where a CAM strategy honestly needs a mesh or a voxel/dexel stock (3D surfacing, simulation), the integrator writes down the rule first, so `cargo xtask mesh-decisions` is never fought.
- New UI text in `assets/locales/pending/`, sorted lists, theme colors, one camera path.
- **US spelling everywhere George reads** (George, 2026-12-07: "everything in solidcraft should be the us spelling"). Upstream agrees: English (`en`) is US spelling and only `en-GB` holds the UK spelling; this file used to say "UK English", which was wrong, so several CAM strings went in British. Words: center, color, gray, meter, millimeter, license, behavior, favorite, catalog, modeled, canceled, aluminum, -ize. It covers the `en` catalog values, the `en` block of pending files, hover text, findings, refusals, error messages and posted G-code comments. A pending file may still carry an `en-GB` block with UK spelling (that catalog is for UK users). Never rename an id, a catalog key used with `tr!`, a saved file key, a JSON field, a command or parameter name, or a material name saved in designs just to change its spelling: those stay as they are (`ui.cam.side_centre`, `centre_cutting`). Upstream's test `english_messages_are_in_us_spelling` (in `crates/ui-egui/src/i18n.rs`) fails on British words in English messages; it runs only in the heavy ui-egui build, so check new `en` text by eye too.
- Before every push: `cargo xtask ci`.

## Independence (applies to CAM in particular)

- No GPL, LGPL or AGPL code, not even reading it. For CAM that adds: FreeCAD's Path/CAM workbench, OpenCAMLib (LGPL), PyCAM, BlenderCAM/Fabex, LinuxCNC's code. Permissive sources are fine and noted in ATTRIBUTION.md; say which one and why in the PR.
- Never copy an Autodesk post (`.cps`), Fusion's help text, icons, tooltips or command ids. Haas G-code comes from Haas's own published manuals.
- Upstream forbids taking data from commercial CAD into SolidCraft (tests, expected values, files). George's pick (2026-12-05): keep the CAM code upstream-clean, so it can be offered to SolidCraft later. So the shop's Fusion data reaches SolidCraft only through a neutral file our own format defines, exported on the ProShop side; and any Fusion comparison (posted G-code, cycle times) is a shop acceptance check kept outside SolidCraft's tests and repository. Test expectations come from analytic geometry or hand-worked values.
- Strategy names are generic CAM words ("2D pocket", "adaptive clearing" only if it is a generic term; check), never another product's trademark.

## Branches and pull requests

- Never commit or push to `main` of GeoOtto/solidcraft, and never open a PR against tangency-labs/solidcraft without George's word.
- Work on your stream's branch (`cam-<stream>`, for example `cam-tool-library`; git cannot hold `cam/<stream>` beside a branch named `cam`), cut from the latest `cam` and rebased often; open a PR into `cam` on GeoOtto/solidcraft. Only the integrator pushes to `cam` itself or merges upstream into it. One topic per PR, a newcomer-readable title, screenshots of your own for any visible change (skill `.agents/skills/solidcraft-file-pr/SKILL.md`).
- Push with git; this environment's GitHub API cannot create branches.
- The integrator merges a PR into `cam` only after Verify Vera approves its exact head sha, and with George's go (asked once, as a card through the coordinator) until he gives standing approval; when he does, write it here with the date and his words.

- **Standing approval (George, 2026-12-05, decision card):** the integrator merges any PR into `cam` as soon as Verify Vera approves its exact head sha, without asking George each time. Anything that reaches a real machine still needs his word.

## Shared contracts

`cam-plan/INTERFACES.md` is the record: the types in `crates/cam-model`, which stream produces and reads each, the crate boundaries and the fixed conventions (mm and radians inside, Z up, toolpaths in their setup's WCS). The integrator owns `crates/cam-model` and that file; a change to a shared type is a PR into `cam` that the integrator and every stream that reads the type review. `cam-plan/WORKSTREAMS.md` holds each stream's brief, branch and crate. Where a role file and those two files disagree, raise it with the integrator rather than pick one.

Until a producer's work is merged, a consumer builds against hand-made values of the `cam-model` types in its own tests, never against another thread's unmerged branch.

## Proving work

- A toolpath is proved by tests on reference parts with analytic expectations: the tool stays in the stock, never gouges, stepovers and depths are as asked.
- A program is proved by simulation (stock removal, then holder and fixture, then the whole machine from Stage 3), and by reading the posted G-code against the Haas manual.
- Nothing goes to a real machine without George's word, and the first cut of each new kind of toolpath is run as he decides (single block, feed held, cutting air). A 5-axis program never leaves the computer without the machine simulation passing.

## Talking to the other roles

- Message the coordinator for finished work, a question for George, or a blocker. No progress lines.
- Finished work goes to Verify Vera with: the PR and head sha, what each change is for, what was tested and how, what you are unsure of. Leave those files alone until Vera says done.
- What you learn goes in the code's docs or `cam-plan/` (dated); your role file keeps only what the whole role needs.
- When the thread gets long: finish the step, rewrite your role file's *Open now* section (ten lines at most), and tell the coordinator "ready for restart".
