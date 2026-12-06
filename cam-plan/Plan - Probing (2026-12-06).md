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
- *Renishaw Inspection Plus programming manual* (2008, the copy Haas publishes at haascnc.com, service reference, probe). It gives the macro formats:
  - `G65 P9810 X Y Z F` protected positioning;
  - `G65 P9811 X|Y|Z [Q S ...]` single surface;
  - `G65 P9812 X|Y [Z] [Q R S ...]` web (with Z) or pocket;
  - `G65 P9814 D [Z] [Q R S ...]` boss (with Z) or bore;
  - `G65 P9832` / `G65 P9833` probe on and off.
- **S picks the work offset to update:** S1-S6 = G54-G59, S110-S129 = G110-G129, S154.01-S154.99 = G154 P1-P99. The updated offset is the active offset plus the measured error.
- **Default overtravel Q** is 4 mm in Z and 10 mm in X/Y.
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
- New moves:
  - `MoveKind::ProbeMove`: a protected positioning move (P9810). It is a straight line, like `Linear`, that the control stops if the stylus touches.
  - `MoveKind::Probe { cycle: ProbeCycle }`: one measuring cycle at `to`, with `ProbeCycle` = `Surface { axis, target } | Web { axis, width, z } | Pocket { axis, width } | Bore { diameter } | Boss { diameter, z }`.
  - `RectBoss` and `RectPocket` are two cycles, X then Y.
- **Work offset:** the probe always updates the setup's own `Wcs.offset` (shop rule). The post writes the matching S word; nothing else is offered until someone asks.
- Every merged crate gets the new arms in the same PR. `compensation_spans` refuses a probe move while comp is on.

## Toolpath (stream C)
- From the picked geometry, the strategy computes:
  - the cycle's nominal point: for a surface, a point on the face; for a web, pocket, bore or boss, the feature's centre and size;
  - a clearance point above it;
  - the approach: a rapid at clearance height, then `ProbeMove` down to the measuring height.
- Measuring height: 1/2 stylus diameter + 1 mm below the face for X/Y walls; for Z, above the face by the overtravel. All are hand-derived in tests.
- `from_stock: true` uses the setup's stock box instead of the model (10 operations in the survey).
- A target the probe cannot reach (no clear approach, or a feature narrower than the stylus plus 2 x overtravel) becomes a finding, and that cycle is left out (George's rule).

## Post (stream B, Haas)
- **At the start of a probing toolpath**, after the tool change and G43 H:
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
- Sim: a probe path that would touch a vise jaw is a finding.

## Order
1. This plan goes to Vera.
2. The contract PR (Ida reviews the model change).
3. The post PR.
4. The strategy PR (C) and the form (G).
5. Sim and reader.
6. Angle cycles once P9843 is cited.

## Open
- P9843 (angle) format: needs a cited page, or the shop's sample from issue #18.
- Whether the shop's macros are Renishaw Inspection Plus or Haas WIPS-style renumbered: issue #18.
- Probe calibration (stylus offset, P9801-P9804 in the manual) is done at the machine. No SolidCraft operation is planned for it.
