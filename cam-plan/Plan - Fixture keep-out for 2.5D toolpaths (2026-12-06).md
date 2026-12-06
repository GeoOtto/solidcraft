# Plan: keep 2.5D toolpaths out of the fixtures (2026-12-06)

Owner: Toolpath Theo. Reviewer: Verify Vera. Asked by the integrator (queue of 2026-12-06 21:25 UTC). The 3D thread follows the same plan for its levels and drops.

## Why

Today a 2.5D toolpath knows the stock and the part, but not the vise jaws, clamps, plates or parallels. The simulation finds a collision after the fact. George's rule stands: a toolpath cuts what is safe and names every problem spot as a finding. It never refuses the whole operation because a fixture is in the way, and it never cuts into one.

## Input

1. **The setup's keep-out solids.** The engine already builds them:
   - `manufacture_fixture_solids::fixture_solids(setup, folder, stock_box, cancel)` gives the library workholding as solids in the WCS, plus the parallels and an `unchecked` list (a fixture whose model is missing, changed, or not read).
   - `add_design_fixtures` (PR #167) adds the design's own fixture bodies (`Setup.fixture_bodies`).
2. **What the engine hands the strategies.** A `Remaining`-shaped view, so one interface serves stock and fixtures:
   - `generate_with(.., fixtures: Option<&FixtureView>)`, where `FixtureView { sections: &dyn Remaining, unchecked: Vec<String>, names: ... }`.
   - `sections.section(low, high, tol)` is a **superset** of fixture material anywhere in the Z band, in the operation's frame (the WCS, or the work plane for 3+2). `top()` is the highest fixture point.
   - Each returned region carries the fixture id it came from (a parallel `Vec<String>`), so findings can name the fixture.
3. **First adapter (engine, Generate thread):** each body's exact bounding box in the operation's frame, cut to the band. This is a superset, and it is exact for jaws, parallels and plates, which are boxes. It uses exact geometry, not meshes (the mesh-decisions rule).
   - For a 3+2 operation, the box is taken in the work plane's frame. A jaw seen from the side is a box there only when it is square to that frame. Otherwise the box is larger than the jaw, but still a superset, so it is safe (Vera, point 5). The adapter's doc says so. If George finds it too cautious on round or angled fixtures, a later PR swaps in the kernel's planar section of the body over the band, with the same interface.
4. **Unchecked fixtures** count as unknown, never as clear. Every operation in the setup gets one finding per unchecked fixture ("fixture X not checked: its model is missing"), and cuts as if that fixture were absent.
   - This is acceptable only because Post already holds on an unchecked fixture. A `FixtureUnchecked` from a toolpath also goes on Post's "not fully checked" list, so that program is held and needs Post's own OK (Vera, point 4). The engine PR has a test for it. `fixtures: None` (the engine passed nothing) behaves the same with one finding when the setup has workholding. A setup with no workholding and no fixture bodies gets no finding: nothing is modelled, and nothing is claimed.

## Contract (integrator first, then Vera)

- `FindingKind::FixtureBlocked { fixture: String, length: f64 }`: cutting near `at` was left out because the tool would reach the fixture. `length` is the path left out at feed (mm), or 0 for a hole or a floor piece.
- `FindingKind::FixtureUnchecked { fixture: String, reason: String }`.
- Both are serde-tagged like the other kinds. An older build reads them as `Other` and keeps the point.
- `generate_with` gains the `fixtures` argument. `generate` and `generate_until` pass `None`.
- One INTERFACES line.

## The keep-out region at a level

At depth z, the tool occupies a column. Each tool part i (flutes of radius r, then shank, then holder, each with its own radius ρᵢ over its own height range [z + aᵢ, z + bᵢ]) is kept out of the fixtures over that range. This is Vera's rest side-entry rule 1.

`K_z = ⋃ᵢ section(z + aᵢ, z + bᵢ) ⊕ (ρᵢ + FIXTURE_CLEARANCE)`, a region the tool **centre** must not enter at that level.

`FIXTURE_CLEARANCE` defaults to 1.0 mm (about 0.04 in). Asking George for the shop's usual value is a machining question for later; the default is on the safe side.

## Per strategy

- **Area clearing (pocket, 2D adaptive, face, rest):** the tool-centre region becomes `C − K_z`. Each piece of `C` the subtraction removes or cuts off becomes one `FixtureBlocked` finding at a point in it, naming the fixture. The rest is cut as today.
- **Path following (contour, chamfer, slot, trace):** spans of the centre path that enter `K_z` are cut out. The tool lifts over them with a link (below), and each dropped span becomes one finding with its length.
- **Re-entry after a dropped span** (Vera, point 3). The path comes down at the span's far end by the operation's entry rules: a ramp or helix, or a plunge at feed onto a point proven already cleared (Conservative stock), counted as engagement. It never plunges into uncut material just because the contour resumes there. If no entry fits, the rest of that contour piece is dropped too, up to the next place an entry fits, and its length goes into the finding.
- **Holes (drill, bore, thread mill):** a hole whose tool column meets `K_z` at any of its depths is skipped with one finding. The cycle never runs partway. For bore and thread mill, the whole orbit and its lead arcs are tested against `K_z` at every depth, and the hole is skipped if any part touches (Vera, point 6).
- **Links, retracts and rapids** use the full keep-out rule, not the holder alone (Vera, point 1):
  - A move at height h has the whole tool above its tip: flutes, shank and holder, each over its own heights from h. Its path must stay out of `K_h`, built exactly as at a cutting level. A shank or flutes passing a jaw whose top is just above the retract height count, not only the holder.
  - A move whose path enters `K_h` is raised until its path is clear.
  - The clearance plane becomes the higher of the operation's value and the tallest fixture under any rapid plus the clearance.
  - Raising a move is safe and gives no finding; the setup sheet shows the clearance plane used.
- **Every descent is checked down the whole column** (Vera, point 2): plunges, ramps, helixes, the rapid down to the feed height, and the re-entry after a dropped span. The tool centre must lie outside `K_z` at every height it passes on the way down, not only at the bottom level. A helix circle must fit in `C − K_z` at every height it passes. A ramp that would run beside a jaw is moved to where it fits, or becomes a finding.
- **Stay-down links (#145):** `K_z` joins the obstacles the link router avoids. A link that cannot stay down lifts as above.
- **Feed height (`Feeds.feed_plane`, PR #184/#185; Vera on #185):** the rapid down stops at the higher of the feed plane and the top of every fixture section the tool column meets on the way down (the tool centre checked against `K_z` at every height from the clearance plane to the feed plane, as for any descent), plus the clearance. Below the feed plane the move is at feed and is checked the same way. With carried stock the feed plane already sits above the Conservative top under the tool (#185 boss test).
- **2D adaptive from outside (plan #159):** this is its fixture input. The air region is `A − K_z`, and the floor is cut by the same `K_z`.

## Tests

1. No fixtures and no workholding: the moves are identical to today's for every strategy (a regression check on the existing suite).
2. A vise: two jaws flush to the stock along ±Y, tops 5 mm below the stock top.
   - An outside contour at a depth below the jaw tops: the spans along ±Y are dropped with two findings naming the vise; the ±X sides are cut.
   - A pocket in the middle: unchanged.
3. A clamp standing above the retract height between two pockets: the link between them goes over the clamp's top plus the clearance, never through it.
4. A hole under a clamp: skipped with one finding; the other holes are drilled.
5. An unchecked fixture: one `FixtureUnchecked` finding; the moves are as with no fixture.
6. A 3+2 operation: the sections come in the work plane's frame (a jaw seen from the side).
7. Sampled check: no tool position at any level has its centre in `K_z` (with tolerance), across all the strategies above.
8. A link at retract height where the jaw top lies between the retract height and the shank top: the link is raised (Vera).
9. An entry ramp that would run next to a jaw: moved, or a finding (Vera).
10. A contour whose dropped span ends in uncut stock: it re-enters by a ramp or helix, or the drop grows and is named (Vera).
11. An unchecked fixture reaches Post's hold list (engine PR, Vera).
12. A bore orbit whose lead arc alone touches a clamp: the hole is skipped (Vera).

## Order

1. Contract PR (cam-model finding kinds, the `generate_with` argument, INTERFACES line), to the integrator, then Vera.
2. Engine adapter (Generate thread): `FixtureView` from `fixture_solids` + design fixtures.
3. Strategy PRs: area clearing first (pocket, adaptive, face), then links and rapids, then path following, then holes.
4. The 3D thread applies the same `K_z` to its levels and drops.

## Not in this plan

- Moving or re-placing fixtures to make room. Placement is the fixture thread's job.
- Collisions of the machine's body (spindle head, table) with fixtures. That is the machine simulation's job.
