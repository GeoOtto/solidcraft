# Plan: 2D adaptive clearing (2026-12-05)

Stream C, Toolpath Theo. Written in Planner Polly's format (there is no separate planner thread; the coordinator asked the builder to write it). Checked by Verify Vera before the main build (plan check 2026-12-05 at 0e257e9c: fronts fixed to the centre region, exact engagement at turns, exact entry acceptance per piece, test tolerances, `optimal_load` in mm; all folded in below).

## 1. What it is for

Roughing a pocket or the stock around a boss with a light, steady side cut at full or deep depth, instead of the offset pocket's stepover rings, whose cut swells to a full slot at inside corners and on every link. A steady cut lets the shop run solid carbide at full flute length and high feed with less wear, which is how the shop roughs today in its current CAM.

What George sees, in the Manufacture workspace (stream G draws it with SolidCraft's own UI pieces): a strategy in the operation list beside 2D pocket, with the usual tool, heights and passes, plus:

- **Radial width of cut** (the `optimal_load` of `Strategy::Adaptive2d`, read as the radial engagement in mm).
- **Entry**: helix diameter and ramp angle (from `Passes.ramp_angle`), or "from outside the stock" when the region is open to the stock edge.
- The toolpath preview shows cutting moves and the stay-down links in different theme colours (G's call how).

Decided (coordinator, 2026-12-05, going with these picks; George told and can change either):

1. The menu name is **"2D adaptive"**, as the shared model calls it.
2. The default radial width of cut is the tool preset's stepover (`Preset.stepover`) when it has one, otherwise 10% of the tool diameter.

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
2. **Fronts.** One meaning throughout (Vera's plan check, 2026-12-05): `S` is the **centre region**, the set where the tool's centre has been. The cleared material is `S grown by r`. `S` starts as the entry (the helix's centre path disk, or the open side's centres). The tool-centre region is `L0` (the region shrunk by `r` + radial stock, as in pocket). Each next front is the boundary of `(S grown by ae) ∩ L0`: a centre there is `ae` beyond the centres before it, so the tool cuts a side width of `ae`. After a front is cut, `S` becomes `S ∪ (the front's sweep)`. Every boolean is exact. (The first draft wrote "cleared region grown by ae", which is one tool radius off: a full slot.) PR B's first test is the straight-wall one: along a straight front the measured engagement is `acos(1 - ae/r)`.
3. **Engagement limit.** *Changed by PR C (2026-12-05): see "Where it stands" below. Front widths are solved per front so concave fronts hold the limit; corners and walls are cut and named as findings, not looped; the loop budget and its refusal are gone (George's rule: a toolpath by default, problems as findings).* Original text: The engagement at a point of a front is measured against the uncut material at that moment: the material before this front (`L0`-region minus `S grown by r`) minus the tool's sweep so far along this front, with the front half of the circle. Both are exact booleans, so the measure stays exact at turns of the front (concave turns keep material behind the perpendicular uncut; convex turns have material ahead already gone). It is checked at spacing `min(0.1 r, 0.5 mm)`. Where it is over (a front meets a corner of uncut material, or two fronts meet), that stretch is cut as small loops instead (trochoidal: circles of radius at least `r` advancing by less than `ae`), and the check is run again on the replacement until nothing is over, or the loop budget refuses.
4. **Order and links.** Fronts in order of growth. A link between them stays down (cutting feed) only when its centre segment lies inside `S`, so its tool sweep is inside the cleared material: exact segment checks against `S`'s loops plus a placement, as the pocket's `link_inside`. Otherwise the tool lifts to the retract height.
5. **Entry.** `L0` can come in several pieces (an island near a wall cuts it in two); each piece gets its own entry, or a refusal naming the piece. Finding a spot may be approximate; accepting it is exact:
   - **Open side**: a descent point whose tool disc lies outside the uncut material at that level (the disc's region minus the material is the whole disc, by exact boolean), and whose centre is in `L0` or reaches it along a straight move inside the free area.
   - **Helix**: centre `c`, helix path radius `h = (D_helix - D_tool) / 2`, at `Passes.ramp_angle`. Accepted when `c` is inside `L0 shrunk by h` (exact placement), so the helix's path plus the tool lies in the pocket. The candidate `c` is the probe point of greatest clearance (approximate search). When no candidate is accepted, the piece is refused, naming the helix diameter needed.
6. **Depths.** Each depth level as a full pass from the entry; levels from `depth_levels`.
7. **Dispatch.** `generate` maps `Strategy::Adaptive2d` to it. `optimal_load` is always the radial width of cut in **mm**, never a fraction of the diameter (a value of 0.1 is a 0.1 mm cut). The workspace shows and stores it in mm, filling the default (preset stepover, else 10% of D) in mm when the operation is made. A value that isn't positive, or is more than the tool radius, is refused.
8. **Finish.** Leftover floor (the pocket's exact leftover check) is cleared by a final ring at the wall offset, so the floor is covered as the pocket's is.

## 4. Budget

- A 100 x 50 mm pocket, 10 mm tool, `ae = 1 mm`: about 25 fronts, each one boolean of `C` with a band and one intersection with `L0`; engagement checks at 0.5 mm along about 3 m of path, each a circle against `C`'s loops: well under a second on one core (the pocket case runs in about 0.1 s per ring today). Measured on that part before the PR and written in it.
- Measured in PR B (2026-12-05): a region boolean with arcs costs about 3 ms on this kernel, so the first build (a union of bands per front) took 6-9 s on the 100 x 50 part. A convex piece now takes the exact shortcut `Fk = (F0 grown by k ae) ∩ piece` (every point is reached from the helix disk in a straight line): 0.3 s for the 100 x 50 part, one level. Non-convex pieces band only the last front's chains, joined into runs with the redundant joint disks left out.
- Engagement in PR B, measured with `adaptive::measure` at 0.5 mm, tool r 5, ae 1 (limit 36.9°): square 40 worst 95.9° (87% of samples over limit + 5%), round r 20 worst 57.1° (81%), round island worst 153.3° (63%), L worst 123.7° (70%). Most of the excess is not corners: a front grown from the helix is concave towards the material (a bore being opened), where the arc in material is longer than on a straight wall (by hand: centre at 10 from the middle, cleared to 14, tool r 5: 45°). So PR C's limiter must also vary the spacing of fronts (solve each front's width so the concave cut meets the limit), not only add loops at corners.
- Memory: the cleared region's loops, linear in the fronts.
- Runs off the window thread (the workspace calls `generate_until` in a worker), checks `Stop` between fronts and between engagement batches.

## 5. Failure modes (all `ToolpathError`, never a panic)

- Tool does not fit (`L0` empty): `ToolDoesNotFit`.
- A tapered tool (`taper_angle` not 0): refused naming it, crate-wide (INTERFACES 2026-12-05; done in this PR).
- No room for the entry helix and no open side: refused naming the helix diameter that would be needed.
- Width of cut not positive, or more than the tool radius: `Parameter`.
- Engagement over the limit: cut, and named as a finding (`CornerEngagement` at corners, `EngagementOverLimit` elsewhere), per George's rule (2026-12-05). (The first draft refused here.)
- No room for the entry helix in a piece, or floor the fronts did not reach: that piece or floor is left uncut and named (`NoEntry`, `Unreached` findings); refused only when no piece can be entered.
- A free-form boundary: `FreeForm`, as today.
- Too many fronts or loops (`MAX_LEVELS`): `TooManyPasses`. Cancelled: `Cancelled`.

## 6. Tests (`crates/cam-toolpath/tests/strategies.rs`, analytic parts)

- Engagement unit cases above, by hand.
- First: a straight front along a straight wall has engagement `acos(1 - ae/r)` (catches the one-radius error).
- Square pocket 40 x 40, round pocket r 20, pocket with a round island, an L-shaped pocket (inside corner), a boss in open stock, two pockets an island splits: except the marked entry helix, the exact engagement is at most the limit + 1e-6 at the limiter's own check points, and at most the limit + max(0.5°, 5% of the limit) at 0.2 mm samples between them (Vera: 2° absolute is 8% at ae = 0.1 r).
- An L-shaped front worked by hand: the engagement measured at its turn equals the hand value (the exact measure against the sweep so far).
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

## 8. Where it stands (PR C, 2026-12-05)

**2D adaptive does not yet hold the engagement limit where fronts meet walls.** Fronts grow as arcs from the helix, and where an arc meets a straight wall at a shallow angle the tool cuts a thin wedge with a long arc of its edge in material. Measured exactly (`adaptive::findings`, every front at 0.5 mm, checked against a 0.2 mm measure), square pocket 40 x 40, tool r 5, ae 1 (limit 36.9°): **78.7° worst anywhere more than 1 mm from a corner, still 68.9° more than 5 mm from one; 94.5° in the inside corners** (the corner theorem's floor is 90°). At ae 0.5 (limit 25.8°): 67.6° beyond 1 mm of a corner, 57.9° beyond 5 mm. The round pocket holds the limit everywhere (36.87°). Every such stretch is cut and named as a finding, with its worst angle, so the person sees each one; the square gives 4 corner findings and 52 stretches.

The fix is a separate, planned PR: wall-parallel fronts (fronts that turn to run along a wall before they meet it at a shallow angle). Its plan and coverage argument go to Verify Vera before it is built: every front must still satisfy `Fk ⊆ F(k+1) ⊆ (Fk ⊕ ae) ∩ piece` and the exact end check stays (Vera, 2026-12-05). Loops at corners are not built: a corner's engagement has the theorem's floor whatever the path, and the area bound is reported instead.

Built in PR C: per-front widths (concave fronts at the limit, PR #25); the exact end check; the finish ring (step 8: each fully reached piece's loops once round after the last front, linked inside the piece or landed on its cleared floor; skipped where floor was left unreached, since there it would be a full-width cut); findings (corner rule in `INTERFACES.md`); the closed-form engagement and uncut area (`engagement_after`, `uncut_area`: no region booleans per sample, matching the boolean measure to 1e-6 rad; the whole square measures in about 1 s).
