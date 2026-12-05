# Plan: 2D adaptive clearing (2026-12-05)

Stream C, Toolpath Theo. Written in Planner Polly's format (there is no separate planner thread; the coordinator asked the builder to write it). Checked by Verify Vera before the main build.

## 1. What it is for

Roughing a pocket or the stock around a boss with a light, steady side cut at full or deep depth, instead of the offset pocket's stepover rings, whose cut swells to a full slot at inside corners and on every link. A steady cut lets the shop run solid carbide at full flute length and high feed with less wear, which is how the shop roughs today in its current CAM.

What George sees, in the Manufacture workspace (stream G draws it with SolidCraft's own UI pieces): a strategy in the operation list beside 2D pocket, with the usual tool, heights and passes, plus:

- **Radial width of cut** (the `optimal_load` of `Strategy::Adaptive2d`, read as the radial engagement in mm).
- **Entry**: helix diameter and ramp angle (from `Passes.ramp_angle`), or "from outside the stock" when the region is open to the stock edge.
- The toolpath preview shows cutting moves and the stay-down links in different theme colours (G's call how).

Questions for George (sent to the coordinator as card text, my pick first):

1. *What should this strategy be called in the menu?* "Constant-engagement clearing" (my pick: a generic description, no other product's name), "2D adaptive" (what the shared model calls it), or "Dynamic clearing".
2. *What default radial width of cut?* 10% of the tool diameter (my pick; a common starting point in tool makers' high-efficiency milling guidance, to be checked against the shop's own tool catalogue values), or a value per tool from its preset (`Preset.stepover`) when the preset has one.

## 2. Read first

- Contracts: `crates/cam-model` (`Strategy::Adaptive2d`, `Passes`, `Toolpath`, `MoveKind`), `cam-plan/INTERFACES.md`; `crates/cam-toolpath` as merged (exact offsets, `Stop`, `MIN_ARC_CHORD`, depth levels, the pocket's coverage proof).
- Upstream skills: `solidcraft-layers` (maths in the strategy crate, region booleans through `kernel-api`), `solidcraft-crash-safety`, `solidcraft-performance` (runs off the window thread, cancellable), `solidcraft-tests`.
- Public sources for the method (no GPL-family CAM source: not OpenCAMLib, FreeCAD Path, PyCAM, BlenderCAM, LinuxCNC):
  - the engagement angle of a round tool against a straight wall, `phi = acos(1 - ae / r)` (any machining text);
  - Stori and Wright, *Constant engagement tool path generation for convex geometries*, Journal of Manufacturing Systems 19(3), 2000: why offset fronts of the cleared region hold engagement steady on convex stock and where they fail;
  - Elber, Cohen and Drake, *MATHSM: medial axis transform toward high speed machining of pockets*, Computer-Aided Design 37(2), 2005: spiral fronts from the medial axis, and the corner engagement spikes they avoid;
  - Ibaraki et al., *Contour-parallel tool path generation for high-speed machining with constant cutting load*, 2004 (corner engagement measured on the cleared region).
- Tried and dropped already in this crate: deciding containment by sampling (replaced by exact checks after review); spacing rings by asked stepover without a coverage proof (replaced by the proof and an exact leftover check).

## 3. Steps in order (all in `crates/cam-toolpath`, new module `adaptive`, no contract change)

1. **Engagement, exact** (`engagement.rs`, the groundwork). For a tool of radius `r` at centre `p` and the uncut material `M` (a set of regions): the arcs of the tool circle inside `M`, from the circle's crossings with every line and arc of `M`'s loops (exact circle-line and circle-circle maths, as `geom2::arc_meets_seg`), each arc's middle placed with `region_place`. The engagement angle is the total angle of those arcs on the cutting side (ahead of the direction of travel). Tests: straight wall at width `ae` gives `acos(1 - ae/r)`, a slot gives pi, an inside 90° corner gives the analytic value, no material gives 0.
2. **Fronts.** The cleared region `C` starts as the entry (a helix bore disk, or the area outside the stock). The tool-centre region is `L0` (region shrunk by `r` + radial stock, as in pocket). Each next front is the boundary of `(C grown by ae) ∩ L0`, i.e. the tool runs round the cleared region at a constant offset. Every boolean exact.
3. **Engagement limit.** Along each front, the engagement at spacing `min(0.1 r, 0.5 mm)` is checked against the angle for `ae`. Where it is over (front meets a corner of uncut material, or two fronts meet), that stretch is cut as small loops (trochoidal: circles of radius `>= r` advancing by less than `ae`) instead; the check is re-run on the replacement until none is over or the loop count limit refuses.
4. **Order and links.** Fronts in order of growth; links between them inside `C` (stay down, cutting feed, never through uncut material: a link is accepted only when its tool sweep lies inside `C`, exact segment checks against `C`'s loops plus a placement, as the pocket's `link_inside`), otherwise lift to retract.
5. **Entry.** With an open side, start outside the stock. Otherwise a helix of the entry diameter at `Passes.ramp_angle` in the largest-clearance spot of `L0` (the point farthest from `L0`'s boundary found from the medial axis approximation: the centre of the largest inscribed circle via `Region2Geom::inradius` probe; refused when the helix doesn't fit).
6. **Depths.** Each depth level as a full pass from the entry; levels from `depth_levels`.
7. **Dispatch.** `generate` maps `Strategy::Adaptive2d` to it.
8. **Finish.** Leftover floor (the pocket's exact leftover check) is cleared by a final ring at the wall offset, so the floor is covered as the pocket's is.

## 4. Budget

- A 100 x 50 mm pocket, 10 mm tool, `ae = 1 mm`: about 25 fronts, each one boolean of `C` with a band and one intersection with `L0`; engagement checks at 0.5 mm along about 3 m of path, each a circle against `C`'s loops: well under a second on one core (the pocket case runs in about 0.1 s per ring today). Measured on that part before the PR and written in it.
- Memory: the cleared region's loops, linear in the fronts.
- Runs off the window thread (the workspace calls `generate_until` in a worker), checks `Stop` between fronts and between engagement batches.

## 5. Failure modes (all `ToolpathError`, never a panic)

- Tool does not fit (`L0` empty): `ToolDoesNotFit`.
- No room for the entry helix and no open side: refused naming the helix diameter that would be needed.
- Width of cut not positive, or more than the tool radius: `Parameter`.
- Engagement can't be brought under the limit within the loop budget: refused naming where (`TooNarrow`-style point), never a toolpath that overloads the tool.
- A free-form boundary: `FreeForm`, as today.
- Too many fronts or loops (`MAX_LEVELS`): `TooManyPasses`. Cancelled: `Cancelled`.

## 6. Tests (`crates/cam-toolpath/tests/strategies.rs`, analytic parts)

- Engagement unit cases above, by hand.
- Square pocket 40 x 40, round pocket r 20, pocket with a round island, an L-shaped pocket (inside corner), a boss in open stock: at every 0.2 mm along every cutting move the exact engagement is at most the asked angle plus 2° (rounding), except the marked entry helix.
- No gouge: every tool centre inside `L0` (exact placement), as the pocket test does.
- Floor covered: the pocket's coverage test (0.5 mm grid, within `r` of a cut).
- Links: no stay-down link crosses uncut material (its sweep inside `C`).
- Entry: no descent into material steeper than the ramp angle (the pocket's `assert_no_plunge_below`).
- Hostile values for the width, entry diameter and passes in `hostile_params_never_panic`.
- Simulation: when stream E's `check_gouges` and a stock-removal engagement report are merged, run them on these parts as a second check.
- Shop comparison with a Fusion adaptive (cycle time, path length) is an acceptance check at the shop, outside this repository.

## 7. Release

1. PR A: engagement (step 1) with its tests, so Vera and stream E can check the measure on its own.
2. PR B: fronts, links, entry, depths, dispatch (steps 2, 4 to 7) with the containment, coverage and link tests, and engagement checked but not yet limited (the PR says which parts exceed the limit, by how much).
3. PR C: engagement limiting (step 3) and the finish ring (step 8); the full engagement test on every reference part.

Each PR goes to Vera with its head sha. No machine trial is part of this plan: the first cut on a machine is George's call after the workspace, post and simulation can carry a program, run as he decides (single block, feed held, cutting air).
