# Plan: probing operations and their Haas output

Owner: Post Paul (stream B), with Toolpath Theo (C: the probe path), Workspace Wren and the forms thread (G: the operation form), Sim Simone (E) and Five-axis Finn (D, for probing on a tilted plane). Integrator Ida asked for it (2026-12-06). Gate: Verify Vera checks this plan, then each PR.

## Why
The shop survey (`fusion-cam-usage-survey.md`, section 4) found probing in 56 of 65 documents. It is the first operation in 115 of 198 setups, usually 2 or 3 probe operations per setup, 317 in all. SolidCraft has no probing.

## What the shop uses (survey, all 317 operations)
- **Types, by use:** single surface Z (110), rectangular boss XY (52), X web (38), Y web (30), X-plane angle (28), single surface X (19), single surface Y (12), bore (10), Y-plane angle (8), circular boss (4), X/Y channel (pocket, 4), rectangular hole (2).
- **Never used:** corners, PCD, partial circles, hole with island.
- **Settings, the same on all 317:**
  - updates the setup's own work offset;
  - overtravel 0.4 in, at 40 in/min;
  - no tolerance actions (out-of-position, size or askew) and no printed results;
  - targets from the model's geometry (97%; stock geometry on 10 operations).
- **Tools:** T24 (OMP40-2, 6 mm stylus) on 278 operations, T20 on 33, T50 on 6 (OMP60 6 mm x 100 mm).

## Sources
- *Inspection Plus software for Haas machining centres, programming manual* (Renishaw H-2000-6222, 2008, the copy Haas publishes at haascnc.com, service reference, probe). Called "the manual" below; every citation is its chapter-page number. The post's module doc and each test name the page its expected line comes from.
  - `G65 P9810 X Y Z [F M]` protected positioning: p. 5-2. A touch on the way stops it with alarm PATH OBSTRUCTED (p. 5-2). F must not exceed the fast feed set at installation (p. 5-3).
  - `G65 P9811 X|Y|Z [E F H M Q S T U V W]` single surface: p. 7-2. The probe starts "positioned with its tool offset active adjacent to the surface" (p. 7-2); the worked example (p. 7-4) protected-moves to about 10 mm off the surface first.
  - `G65 P9812 X|Y [Z] [... Q R S]` web or pocket: p. 7-5. Z given = web, "the absolute Z axis position when measuring a web feature" (p. 7-6); Z left out = pocket. The probe starts on the expected centre line at a suitable Z (p. 7-5). Two measuring moves.
  - `G65 P9814 D [Z] [... Q R S]` boss or bore: p. 7-9. Z given = boss (absolute Z, p. 7-10); left out = bore. Same start rule (p. 7-9), four measuring moves, clearance positions shown in Fig. 7.6.
  - `G65 P9832` / `G65 P9833` probe on and off: pp. 9-22, 9-23. The manual's example notes P9832 "includes M19".
- **S picks the work offset to update** (p. 3-2): S1-S6 = G54-G59, S110-S129 = G110-G129, S154.01-S154.99 = G154 P1-P99 (S0, the external offset, is not offered). The updated offset is the active offset plus the measured error.
- **Default overtravel Q** (p. 3-2, and p. 7-3): 4 mm (0.16 in) in Z, 10 mm (0.394 in) in X/Y. The shop always posts 0.4 in, so the post writes Q every time.
- **R clearance** (p. 3-3): the incremental radial clearance for external features (boss, web) before the Z move. Default 5 mm (0.200 in).
- **Spindle orient** ("Before you begin", p. 5): the manual's macro O9724 was changed to include M19, so P9832 orients the spindle. The post writes no M19 of its own. Whether the shop's O9724 still has it (the manual allows moving it into the main program) is asked on ProShop #18; if the shop says it was moved, the post writes `M19` before `G65 P9832`.
- **Not yet cited:** the angle cycle P9843's format. This plan does not post it until a page is cited.
- **The shop's own calls:** ProShop issue #18 asks for one posted program with probing. It confirms that the shop's control holds these macros under these numbers. It is not used as a fixture or an expected value.
- No Fusion post code or output is used.

## Contract (cam-model, its own PR)
- `Strategy::Probe { kind: ProbeKind, target: Vec<String>, overtravel: f64, feed: f64, clearance: f64, from_stock: bool }`.
  - `target` holds the picked faces or edges, as other strategies do.
  - `overtravel` and `feed` are mm and mm/min, defaulting to the shop's 10.16 mm (0.4 in) and 1016 mm/min (40 in/min).
  - `clearance` is the retract above the feature.
- `ProbeKind`: `SurfaceX | SurfaceY | SurfaceZ | WebX | WebY | PocketX | PocketY | RectBoss | RectPocket | Bore | Boss | AngleX | AngleY`. Each carries its own measured size where it has one: a web or pocket width, a diameter.
- `ToolKind::Probe` already exists. A probe tool has a stylus ball diameter (`Tool.diameter`).
- `ProbeCycle` holds its expanded path (below) as well as its inputs, so the toolpath check, sim and the #63 reader all check the same moves.
- New moves:
  - `MoveKind::ProbeMove`: a protected positioning move (P9810). It is a straight line, like `Linear`, that the control stops if the stylus touches.
  - `MoveKind::Probe { cycle: ProbeCycle }`: one measuring cycle at `to`, with `ProbeCycle` = `Surface { axis, target } | Web { axis, width, z } | Pocket { axis, width } | Bore { diameter } | Boss { diameter, z }`.
  - `RectBoss` and `RectPocket` are two cycles, X then Y.
- **Work offset:** the probe always updates the setup's own `Wcs.offset` (shop rule). The post writes the matching S word; nothing else is offered until someone asks.
- Every merged crate gets the new arms in the same PR. `compensation_spans` refuses a probe move while comp is on.

### The expanded cycle (what is checked)
A cycle is not one touch. One function in cam-model, `ProbeCycle::expanded(stylus_radius, q, r) -> Vec<Move>`, turns a cycle into the stylus centre's moves, and every checker uses it. Below, r is the stylus radius, Q the overtravel, R the clearance, c the feature's nominal centre, w its width or diameter, z the measuring height.
- **Surface X/Y/Z:** from the start point (next section), one move along the face normal to the nominal surface plus Q beyond it (manual p. 7-2: Q is how far past the expected surface the cycle runs before it alarms), and back.
- **Web X (Y the same on Y):** from the start above c: out to c - (w/2 + R + r) at the start height, down to z, in toward c to the nominal wall plus Q inside it (centre at c - w/2 - r + Q), back out, up, across to c + (w/2 + R + r), down, in to c + w/2 + r - Q, back out, up. That is "out past the feature by R, drop to Z, touch inward" from p. 3-3 (R) and pp. 7-5, 7-6 (Z). The manual does not list the order of these moves, so the checker takes the union of both sides and both directions: the order cannot hide a collision.
- **Boss:** the same as a web, on four sides (+X, -X, +Y, -Y), radius w/2 + R + r out (Fig. 7.6).
- **Pocket / bore:** from c at z (the probe is put there first by P9810): out to the wall plus Q, back, for 2 (pocket) or 4 (bore) directions. No Z move inside the cycle.
- The stylus ball (radius r) is swept along every one of these moves, and that swept shape is what is checked against stock, part, fixture and holder.

## Toolpath (stream C)
- From the picked geometry, the strategy computes:
  - the cycle's nominal point: for a surface, a point on the face; for a web, pocket, bore or boss, the feature's centre and size;
  - a clearance point above it;
  - the approach: a rapid at clearance height, then `ProbeMove` down to the measuring height.
- Measuring height: 1/2 stylus diameter + 1 mm below the face for X/Y walls; for Z, above the face by the overtravel. All are hand-derived in tests.
- **The wall must reach the measuring height.** For an X/Y cycle the picked face must run below the contact height (the ball's equator, at z) by at least 1 mm, over the width the ball touches. A wall that is too short is a finding and the cycle is left out; it never becomes a touch on the floor or a fillet.
- **Surface cycle start point.** The protected move leaves the stylus centre on the face normal at r + R off the face (R = the op's clearance, default 5 mm, the manual's own clearance for external features, p. 3-3; the manual's example p. 7-4 starts about 10 mm off, which the shop's 0.4 in overtravel also covers). The cycle then travels at most R + Q past that start, so a missed surface stops Q beyond where it should have been, never further. The start point and that whole travel must lie inside the machine's limits and clear of everything but the target.
- **Clearance check on the expanded path.** Every cycle is checked by its expanded path (contract section), not by "nominal plus overtravel". The common trap is a rectangular boss in a vise: the drop beside the block lands on a jaw.
- `from_stock: true` uses the setup's stock box instead of the model (10 operations in the survey).
- A target the probe cannot reach (no clear approach, a wall too short, a collision on the expanded path, or a feature narrower than the stylus plus 2 x overtravel) becomes a finding, and that cycle is left out (George's rule).
- **A left-out cycle is loud.** Later operations trust the offset the probe sets, so a left-out cycle also goes on the setup sheet, in its own line: "probe cycle not posted: <type> at <feature>". It is never only in `Toolpath.findings`. Stream F (setup sheet) gets this as a finding kind it must print, `Finding::ProbeCycleLeftOut { kind, feature }`.

## Post (stream B, Haas)
- **At the start of a probing toolpath**, after the tool change and G43 H:
  - the setup's work offset (`G55`, `G154 P3`, ...), written again even if it is already modal, before the first P9810, so "active offset + error" (p. 3-2) updates the offset this setup's operations then cut from, and every cycle's S names that same offset;
  - `G65 P9832` (probe on);
  - protected moves `G65 P9810 X Y Z F<feed>`.
- **Each cycle:**
  - Surface X/Y/Z: `G65 P9811 X|Y|Z<target> Q<overtravel> S<offset>`.
  - Web: `G65 P9812 X|Y<width> Z<z> Q R S`. Pocket: the same without Z.
  - Boss: `G65 P9814 D<dia> Z<z> Q R S`. Bore: the same without Z.
- **At the end:** `G65 P9810` back to clearance, then `G65 P9833` (probe off).
- **Coolant** is never on with the probe, and the spindle is never started. A probe toolpath with spindle speed or coolant is refused.
- **3+2:** probing a tilted plane under G254 is refused until Finn and Vera agree how the measured error lands in a G254 offset. Stage 1 is the setup's own plane.
- **Refused:**
  - a probe cycle with a tool that isn't `ToolKind::Probe`;
  - an angle cycle (until P9843 is cited);
  - a work offset outside S's range;
  - a `ProbeMove` or `Probe` under TCPC.

## Simulation (stream E) and the program reader
- `ProbeMove` is simulated as a feed move.
- A cycle is simulated as its touch moves to the nominal surface plus overtravel. If that path meets anything but the target (the part's wrong side, a fixture), it is a collision finding.
- The NC reader (machine simulation plan #63) reads P9810 as a protected linear move and P9811/9812/9814 as cycles, expanded the same way. Each one gets a finding saying it was checked at nominal size.

## Forms (stream G)
- One "Probe" operation with a type picker. It shows the 12 types the shop uses, in survey order.
- Defaults: overtravel 0.4 in, feed 40 in/min, from model.
- The form shows which work offset gets updated. It is the setup's own, not changeable.

## Tests (hand-derived)
- Post: one program per cycle type, with the exact G65 lines from the manual's formats, S for G54, G55 and G154 P3, metric and inch.
- Post refusals: spindle on, coolant on, a non-probe tool, an angle cycle, TCPC.
- Toolpath: the measuring points for a block's top face, X web, Y web, rectangular boss, bore and boss, from the geometry by hand.
- Sim and toolpath check: a rectangular boss held in a vise, probed across the jaws (the X drop lands on a jaw) is a finding with the cycle left out; the same block probed along the jaws is clear. A web, a bore and a surface cycle each have their expanded moves hand-derived.
- Toolpath: a wall shorter than r + 1 mm + 1 mm is a finding; a left-out cycle appears on the setup sheet line.
- Post: a G55 setup writes `G55` before the first `G65 P9810` and `S2` on every cycle; G154 P3 gives `S154.03`.
- Every expected G65 line in the tests names the manual page it comes from (pp. 5-2, 7-2, 7-5, 7-9, 9-22, 9-23, 3-2).

## Order
1. This plan goes to Vera.
2. The contract PR (Ida reviews the model change).
3. The post PR.
4. The strategy PR (C) and the form (G).
5. Sim and reader.
5a. The first posted probing program goes to George to prove out on the machine (single block, feed override down, no part or a scrap part) before anyone runs probing unattended, like every new post output.
6. Angle cycles once P9843 is cited.

## Open
- P9843 (angle) format: needs a cited page, or the shop's sample from issue #18.
- Whether the shop's O9724 still holds the M19 (issue #18).
- Whether the shop's macros are Renishaw Inspection Plus or Haas WIPS-style renumbered: issue #18.
- Probe calibration (stylus offset, P9801-P9804 in the manual) is done at the machine. No SolidCraft operation is planned for it.
