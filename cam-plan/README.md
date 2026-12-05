# SolidCraft CAM: start here

This branch (`cam` on GeoOtto/solidcraft, George's fork of tangency-labs/solidcraft) is where machining CAM is built for Millennium Mold & Tool, so it works with the shop's ProShop tools. Upstream's `AGENTS.md` and its skills still rule every line of code here. This folder adds what the CAM work needs on top.

Read in this order: upstream `AGENTS.md`, then this file, then `cam-plan/ROLE-RULES.md`, then `cam-plan/INTERFACES.md` and your stream's brief in `cam-plan/WORKSTREAMS.md`, then your own role file in `.claude/agents/`. The shared types live in `crates/cam-model`.

## What is being built

The roadmap (stages, what George sees at each gate, his open decisions) is the Claude Doc "SolidCraft CAM for ProShop: roadmap": https://claude.ai/artifact/P8enKK6r651eznQwkAfk5V. Its owner is the integrator thread, "Build Fusion-style CAM in SolidCraft for ProShop". In short: a Manufacture workspace, the shop's tool libraries, 2.5D milling, 3+2, 3D surfacing, simultaneous 5-axis, simulation, a Haas NGC post, and a link to ProShop Work Orders.

## The shop (measured or George's word, 2026-12-05)

- Haas UMC-750 (5X-01) and UMC-500 (5X-02), both 2020, B/C trunnion, TCPC (G234) and DWO (G254) on. Six Haas verticals: VM-3 2013, VM-3 2017, VF-9 2016, VM-6 2018, VF-2SS 2021, SMM2SS 2022. A Mazak VC-Ez 16X (SmoothEz5). A lathe and a manual mill.
- One Haas NGC post serves every Haas (only the 2013 VM-3 has the older control, and NGC output runs on it). First machine planned: the VF-2SS.
- Today the shop programs in Fusion (Hub tool libraries under Millennium) and SurfCAM 2014. Neither is replaced until a SolidCraft stage has proved itself on real parts.

## Workstreams and their roles

Each workstream runs in its own thread, in parallel. A role file says what it owns and how it proves its work.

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
