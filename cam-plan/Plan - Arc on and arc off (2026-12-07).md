# Plan - Arc on and arc off for 2.5D toolpaths (2026-12-07)

George (2026-12-07): "One thing I'm noticing that we're lacking in all toolpaths is arc on and arc off ... It's usually not something that you have to touch, so that should be in the fold." Every finishing-style pass should come onto the wall on a tangent arc and leave on one, on by default, with its settings in the closed More fold. Toolpath Theo builds it; Verify Vera checks the plan; the forms thread puts the fields in the fold.

## Where we are

| Strategy | Today | After |
|---|---|---|
| 2D contour | Quarter-arc lead in and out, `Passes.lead_radius` (0 = none), slid along a sharp inside corner | Lead from `Leads`: arc + straight run in and out, on by default |
| Pocket | Last ring runs on the wall, entered by its ramp/helix/plunge with no lead | Wall (last) ring: arc on from the cleared side, arc off |
| 2D adaptive | Finish ring on the wall, no lead | Same as pocket |
| 2D chamfer | Each loop entered straight down on the edge | Arc on and off at the chamfer's depth, on the free side |
| Trace | Open chains entered at their ends | Arc on and off at each open end, where there is room off the chain (on its free side) |
| Bore, thread mill | Own tangent lead arcs | Unchanged (their leads are part of the cycle) |
| Face, slot, drill, engrave | Enter from outside the stock / full-width / cycles | Unchanged: no wall to lead onto |

## Contract (integrator, cam-model PR)

`Passes.leads: Option<Leads>` (serde default: `None` reads as the old `lead_radius` behaviour, so saved files mean what they did).

```
Leads {
    radius: f64,     // arc radius, mm (0 = no arc)
    sweep: f64,      // arc sweep, radians, (0, pi]; default pi/2
    straight: f64,   // straight run before the arc on and after the arc off, mm (0 = none)
    lead_out: bool,  // also leave on an arc (the same shape mirrored); default true
}
```

New operations get `leads: Some(default)`. Defaults (our own choice): `radius = 0.25 x tool diameter`, `sweep = 90 deg`, `straight = 0.1 x tool diameter`, `lead_out = true`. The form fills them in from the tool when the op is made and keeps typed values. `doc` refuses `radius` or `straight` negative or not finite, and `sweep` outside (0, pi].

`Passes.lead_radius` stays and is read only when `leads` is `None`, so older files are unchanged. INTERFACES gets one line.

## Toolpath rules (all 2.5D strategies above)

1. **Shape.** Arc on: tangent to the pass at its start, on the free side (`CentreLoops.keep` for contours; the cleared area for pocket/adaptive; outside the chamfered region for chamfer; the side of the chain away from the part for trace). Before it, a straight run tangent to the arc's start. Arc off: the mirror at the pass's end. Everything at the cutting depth, cutting feed.
2. **Fit.** Each piece must stay in the free area, exactly (arc/segment against region loops, as `lead_at` does now). If it doesn't fit: halve the radius up to three times, then drop the straight run, then slide along the pass by one lead width (as the sharp-inside-corner rule does today). If still no fit: no lead, the old entry (ramp or plunge), and one Note per op ("No room for the arc on at ...").
3. **Pocket/adaptive.** Only the wall ring gets leads. Its arc lies inside the area the rings before it cleared (the area at that level less the wall ring's band), so it never cuts uncut stock. Ramps and helices for the first ring stay as they are.
4. **Fixtures.** Leads are checked against `K(z)` like every other move (`clip::clear_of`), with the same fallback as rule 2.
5. **Feeds.** Arc on and arc off at the cutting feed (no separate lead feed yet; an option later if George asks).
6. **Compensation.** With `Compensation::Control`/`Wear` the straight run is at least the comp lead minimum (Paul's rule), so the control can turn comp on there.

## Tests

- Contour square, defaults: arc on/off tangent at the pass ends, radius 0.25D, straight 0.1D, nothing cut inside the part.
- Pocket: the wall ring starts with an arc inside the cleared area. Coverage is unchanged (same removed area as before to 1e-6).
- Chamfer: arcs on the free side at depth. A hole too small for the arc drops the radius, then has no lead plus a Note.
- Trace open chain: arcs at both ends on the free side.
- Old file (`leads` missing, `lead_radius` 2): same moves as today.
- A fixture where the lead would go: the lead slides, or there's no lead plus a Note; no move in `K`.

## 3D

Parallel, steep&shallow and the rest live in `cam-surface` (3D thread). This plan's `Leads` contract is shared. The 3D thread decides how its passes use it (Fusion-style: leads on each pass's ends, linking stays down). Sent to "Build 3D milling toolpaths".

## Order

1. Contract PR (`cam-model-leads`), with Vera.
2. Contour + chamfer + trace (one PR).
3. Pocket + adaptive wall ring (one PR).
