# Millmold CAM: start here

This branch (`cam` on GeoOtto/solidcraft, George's fork of tangency-labs/solidcraft) is where machining CAM is built for Millennium Mold & Tool, so it works with the shop's ProShop tools. Upstream's `AGENTS.md` and its skills still rule every line of code here. This folder adds what the CAM work needs on top.

Read in this order: upstream `AGENTS.md`, then this file, then `cam-plan/ROLE-RULES.md`, then `cam-plan/INTERFACES.md` and your stream's brief in `cam-plan/WORKSTREAMS.md`, then your own role file in `.claude/agents/`. The shared types live in `crates/cam-model`.

## Where this stands (2027-01-01)

- The program is called **Millmold** in every shop build (`--features shop-build`, or `preview` for a Preview). A plain build still calls itself SolidCraft and must not be handed out.
- Built: the Manufacture workspace, setups, tool libraries, 2D and 3D toolpaths, drilling and threads, 3+2, in-process stock, Simulate with part, holder and fixture checks, Haas and Mazak posts, setup sheets, fixtures, probing and print reading. Not built: simultaneous 5-axis.
- **Two lines of code.** `cam` is the main version. The Previews come from `cam-preview-next-small-*`, which left `cam` on 2026-12-18 and is ahead of it. Much of the same work is in both under different commits, so don't merge one into the other: version 1.0 joins them by taking the Preview line's content plus what only `cam` has.
- No program from Millmold has been cut on a machine yet. The first one waits for George's word and runs single block.

### Rules that changed since these pages were written

| Was | Now |
|---|---|
| The post and the simulation refuse what isn't safe | Generate, Simulate and Post always go through, with warnings that name the spot (2026-12-08). Only an invalid value, or nothing at all to cut, stops them |
| UK English in the app | US spelling in everything a person reads (2026-12-07) |
| Ramps and lead-ins as the strategy likes | No ramp unless one is set (2026-12-08). Exception: 2D Pocket, 2D Adaptive and 3D Adaptive ramp at 2 degrees into a closed pocket, with a gray note (2026-12-31) |
| "Operation" on screen | "Toolpath" (2026-12-23). Saved files and command ids keep their names |
| Every finding shown as a warning | Red for a hit, a broken tool or a ruined part; orange for a shank rub; yellow for what needs a look; gray notes for what is expected (2026-12-31) |

## What is being built

The roadmap (stages, what George sees at each gate, his open decisions) is the Claude Doc "SolidCraft CAM for ProShop: roadmap": https://claude.ai/artifact/P8enKK6r651eznQwkAfk5V. Its owner is the integrator thread, "Build Fusion-style CAM in SolidCraft for ProShop". In short: a Manufacture workspace, the shop's tool libraries, 2.5D milling, 3+2, 3D surfacing, simultaneous 5-axis, simulation, a Haas NGC post, and a link to ProShop Work Orders.

## The shop (measured or George's word, 2026-12-05)

- Haas UMC-750 (5X-01) and UMC-500 (5X-02), both 2020, B/C trunnion, TCPC (G234) and DWO (G254) on. Six Haas verticals: VM-3 2013, VM-3 2017, VF-9 2016, VM-6 2018, VF-2SS 2021, SMM2SS 2022. A Mazak VC-Ez 16X (SmoothEz5). A lathe and a manual mill.
- One Haas NGC post serves every Haas (only the 2013 VM-3 has the older control, and NGC output runs on it). First machine planned: the VF-2SS.
- Today the shop programs in Fusion (Hub tool libraries under Millennium) and SurfCAM 2014. Neither is replaced until a SolidCraft stage has proved itself on real parts.

## Workstreams and their roles

The roles are jobs, not people or a particular tool: a programmer, or any AI assistant that reads files, can take one. One rule holds for all: whoever makes a change doesn't review it.

Jobs with open work on 2027-01-01: joining and versions (Iggy, who took over from Ida), review (Vera), 2D toolpaths and holes (Theo), 3D toolpaths (Sully), stock, Simulate and the checks (Simone), posts, probing, setup sheets and the ProShop link (Paul), toolpath forms, tool lists and print reading (Fern), setups, vises and fixtures (Felix). Wren's, Tess's and Lou's jobs went to them, the builder now writes the plan, and nobody holds machines and 5-axis (Finn). The table below is the first split.

| Role | Stream | File | Owns |
|---|---|---|---|
| Integrator Ida | - | `.claude/agents/cam-integrator.md` | Roadmap, the shared contracts, crate layout, merges into `cam`, upstream sync |
| Planner Polly | - | `.claude/agents/cam-planner.md` | A written plan before each real build |
| Verify Vera | - | `.claude/agents/cam-review.md` | Review of every PR into `cam`, the proof of every toolpath and program |
| Workspace Wren | G | `.claude/agents/cam-workspace.md` | The Manufacture workspace, setups, stock, WCS, operation dialogs |
| Tooling Tess | A | `.claude/agents/cam-tools.md` | Tool and holder records, tool libraries, the import of the shop's libraries |
| Toolpath Theo | C | `.claude/agents/cam-toolpath.md` | The toolpath strategies: 2.5D, drilling, adaptive, 3D |
| Post Paul | B | `.claude/agents/cam-post.md` | The NC program and the posts (Haas NGC first) |
| Five-axis Finn | D | `.claude/agents/cam-fiveaxis.md` | Machine models and kinematics, 3+2, simultaneous 5-axis |
| Sim Simone | E | `.claude/agents/cam-sim.md` | Stock removal, gouge and collision checks, machine simulation |
| Link Lou | F | `.claude/agents/cam-proshop-link.md` | The link to ProShop: open from a Work Order, file programs and setup sheets back |

## Asking the ProShop project

George's ProShop Claude project knows the machines, posts, tool libraries and ProShop. Ask it by opening an issue on GeoOtto/proshop-project titled `SolidCraft: <question>` with the label `question`; issue #1 there is the read-me. Answers come back as comments (checked hourly at :41, 7am-7pm Eastern). Files you attach go on that repo's branch `solidcraft-cam-questions`, never its `main` (a nightly snapshot of the shop's Drive overwrites it).
