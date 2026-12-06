# Plan - Toolpath smoothing (2026-12-06)

Asked by George (2026-12-06, "And are we folding in smoothing?"). Owner: the 3D thread (stream J), with the 2.5D thread (C) for its guard, the post thread (B) for arc output, and the integrator for the one model field. Reviewer: Verify Vera, before any build.

## What it is
A pass that runs after a strategy has made its moves. It replaces runs of short feed lines with fewer lines and circular arcs that stay within a **smoothing tolerance** of the original path. The Haas gets fewer blocks and moves more smoothly, and the program is shorter. It is one shared pass for every strategy, 2.5D and 3D.

It never changes a rapid, a plunge, a canned cycle, engraving, a feed change or a move along the tool axis. Each run's first and last points stay exactly where they are.

## The rule that matters: smoothing never cuts the part
Fitting moves the path by up to the smoothing tolerance, sideways or down, so a fitted move could reach into the part where the original did not. So every fitted move must be **proved** before it replaces the points under it, by the strategy that made the path. If a move can't be proved, the original points stay. The one shared fitter takes a guard:

- `trait Guard { fn line(&self, from, to) -> bool; fn arc(&self, from, arc) -> bool }`. It answers true only when the move is proved clear.
- 3D (cam-surface): a line uses `search::check_move`. An arc is covered by chords. Every point of the arc lies within the chord's sag `d` of its chord in every direction, and an XZ or YZ arc sags BELOW its chord. So each chord is checked with the tool grown by `d` in every direction (the Minkowski sum with a ball of radius `d`), using a solid that contains it: the tool widened by `d` across its axis (`path::widened`, flat and radius + d), with the chord lowered by `d`. Every piece is open upward, so that covers growth up, sideways and down. (Vera, 2026-12-06: widening alone would not reach `d` lower.)
- The guard checks what the strategy checked: the whole tool stack, holder included, against the same obstacles the strategy avoided (the part, and fixtures and stock wherever the strategy used them), never the part alone.
- 2.5D (Toolpath Theo, 2026-12-06): every 2.5D strategy, adaptive included, already writes exact lines and arcs from kernel regions, so there are no point runs to fit. **The first smoothing PR leaves 2.5D alone.** If corner rounding is ever added, it must keep to all of these: stay inside the tool-centre region; for adaptive, stay inside its own front F(k+1) and within about 0.01 mm of the original, because the next front assumes this one was cut to its edge; on contour, pocket and slot walls, stay on the wall offset; and never merge across a feed change (#46 slows over-limit bites).
- Unknown or out of work means no: keep the points.

**Tolerance budget (Vera, 2026-12-06):** when smoothing is on, the strategy runs at the operation's tolerance minus the smoothing tolerance (half of it at George's default), so the smoothed path stays within the operation's tolerance, which is George's number. The form shows one tolerance. Every move stays proved clear.

## Fitting
- Greedy, along each run: the longest stretch that one line, or one arc, holds within the smoothing tolerance of every original point and of every original chord (checked densely) wins.
- Arcs only lie in the toolpath frame's XY, XZ or YZ planes. The post already writes those as G17, G18 or G19 after the DWO turn, and writes lines when a plane isn't principal (cam-post `haas.rs`, `max_arc_sweep`). A 3+2 path is fitted in its work plane, before any turn into the WCS (the same rule the simulation follows).
- Never merge across a feed change, a move kind change, or a boundary the strategy marks: a section, depth level or pass, a lead, a link. The fitter takes the runs the strategy hands it, and the strategy cuts its runs at those marks.
- No arc with a radius under 0.25 mm or over 5000 mm (a longer line is used instead), and no arc sweeping more than 180° per move. Its ends are original points, and its centre is solved to be the same distance from both, so the two end radii agree to within 1e-6 mm, far under the Haas arc check (the post rounds to the control's 0.0001 in / 0.001 mm and already checks the arc again). The kernel-safe rules the 2.5D thread uses apply too: lines of at least 0.05 mm and arc sweeps of at least 1e-3 rad.

## Settings (a model change, the integrator's)
- `Operation.smoothing: Smoothing { Off, On { tolerance } }` with a serde default, so saved files read the same as before.
- Default for new operations (George's card, 2026-12-06): **on for 3D** at half the operation's tolerance (0.0002 in finishing, 0.002 in roughing), **off for 2.5D**.

## Where it goes
A small new crate `crates/cam-smooth` (Layer 1, deps `cam-model` and `math` only), with the fitter and the `Guard` trait. cam-surface and cam-toolpath each give it their guard, so neither depends on the other, and the engine calls the strategy, then the smoothing.

## Proof (tests)
- Fitting alone: a sampled circle comes back as arcs within the tolerance, a sampled straight line as one line, and a zigzag finer than the tolerance stays as it was.
- 3D: on the kernel sphere and the cavity, smoothed parallel passes are never below the true surface anywhere, checked every 0.002 mm along every move (the same check as the core's tests), and they have fewer moves than before.
- Guard refusal: a guard that says no leaves the original moves exactly. A guard that refuses one move in the middle of a run: the rest of the run still fits, and the refused stretch is byte-identical to the input.
- An XZ arc that sags below its chord over a surface: the guard refuses it where the sag would reach the surface, and accepts it once it is lifted clear (proving the downward growth).
- 3+2: a path in a 30° work plane is fitted in the plane, and its arcs stay in the plane's principal planes.
- The post: smoothed arcs post as G02/G03 with the right plane code; a test made to trip it shows a fitted arc outside the principal planes posted as lines.

## Not in this pass
- Feed optimisation (slowing in tight arcs and inside corners). It is a separate pass later, with its own plan.

## PR order (the 3D thread)
1 core (#44), 2 model settings, 3 3D adaptive, 4 parallel finishing (being built while 3D adaptive waits for the 2.5D thread's level clearing), **5 smoothing** (cam-smooth + the 3D guard; no 2.5D guard), then rest roughing, contour, steep and shallow, scallop, pencil.
