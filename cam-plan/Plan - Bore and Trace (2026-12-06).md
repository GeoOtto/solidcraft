# Plan: Bore (helical) and Trace (2026-12-06)

Owner: Toolpath Theo (stream C). Reviewer: Verify Vera. Contract fields: the integrator.

## Why

The Fusion survey (`/mnt/project-files/fusion-cam-usage-survey.md`) shows two 2D operations the shop uses that SolidCraft does not yet have:
- **Bore**: used in 51% of jobs (88 ops). Wear compensation is used on 19% of those.
- **Trace**: used in 37% of jobs.

The integrator's order puts both after thread milling and before compensation leads.

## 1. Bore: helical milling of round holes and bosses

**What it cuts.** A cylinder picked by face: the same-diameter selection the drill and thread mill already use (`Geometry.holes` / cylinder faces). It can be inside a hole or outside a boss. The tool goes from the hole top down to the bottom on a helix, then makes one flat circle at the bottom to clean up the helix's last turn. The finish radius is the hole radius, minus the radial stock to leave, minus the tool radius.

**Settings.** One new strategy arm. Every field has a serde default.
```
Strategy::Bore {
    holes: Vec<String>,            // hole/boss faces, as Drill
    internal: bool,                // hole (true) or boss
    passes: Passes,                // top, bottom, stepover, radial/axial stock, heights, lead_radius
    pitch: Option<f64>,            // depth per turn, mm; None = 10% of the tool diameter (see 4)
    finishing_passes: u32,         // 1; extra turns at the full radius, spaced by Passes.stepover
    spring_pass: bool,             // a repeat at the full radius
    direction: CutDirection,       // Climb default; Conventional
}
```
- Roughing an oversize hole from a smaller drilled hole or from solid is done with radial rings. Each ring is a helix at a larger radius, `Passes.stepover` apart, up to the finish radius.
- From solid, the first ring is a helix at the smallest radius that keeps the tool clear of the centre. That is the same rule as the adaptive entry helix: radius r/2, then r/4.
- `Operation.compensation` is honoured. Under `Control`/`Wear`, the path carries the `Compensation{side}` markers from the comp-leads work (Paul's plan) and a lead arc of at least the minimum radius. Until that PR lands, generate refuses a non-Computer bore with a named error. It never silently ignores the setting.

**Path, per hole and per ring.**
1. Rapid to clearance, then to retract over the hole centre (inside) or beside the boss (outside, at boss radius + tool radius + 0.5 mm, as thread milling does).
2. Feed down to the top plus the clearance. Lead arc in, a quarter turn of radius `min(lead_radius, (finish_r)/2)` inside, tangent to the ring. This uses the same construction as thread mill's lead arcs, flat here.
3. Helix down at `pitch` per turn to `bottom` (plus axial stock), then one full flat circle at `bottom`.
4. Lead arc out, then back to the centre (inside) or beside the boss (outside), and up to retract.

The helix and circle are emitted as arcs of at most a half turn, as thread milling does now, so the post makes G02/G03 with Z.

**Findings, by George's always-make rule.**
- `TooNarrow{needs}`: the tool doesn't fit in the hole. That hole is skipped.
- `Unreached`: the holder or shank can't reach `bottom`. The same check as thread milling (neck/body length).
- `EngagementOverLimit`: a ring's radial width is above the tool's limit, which happens when the stepover is larger than the tool radius on a ring from solid.

**Errors.** Pitch ≤ 0 or non-finite, bottom ≥ top, and a tool that is not a mill.

## 2. Trace: the tool centre along chosen edges or curves

**What it cuts.** Edges or sketch curves in the work plane, as `Contour2d.edges`, with the tool centre on the curve and no side offset. Uses are engraving-like grooves, chamfers along open edges with a chamfer mill, and deburr. The 2D form comes first. A 3D trace (following a curve's own Z) is a later step, kept out of this PR.

**Settings.**
```
Strategy::Trace {
    curves: Vec<String>,           // edges / sketch curves
    passes: Passes,                // top, bottom, stepdown (multiple depths), axial stock, heights
    axial_offset: f64,             // 0; extra Z down (negative = up), as Fusion's "axial offset"
    chamfer: Option<TraceChamfer>, // None; Some{width, tip_offset} puts a chamfer mill's flank on the edge
}
```
- **Chains.** Picked curves are joined end to end within 0.01 mm into chains. Open and closed chains are both allowed.
- **Depth and passes.** Each chain is cut at each depth from top to bottom by `stepdown`. Open chains run there and back (zigzag) so the tool doesn't lift between depths; closed chains run round.
- **Entry.** It enters with a ramp along the chain at `ramp_angle` when one is set, else a plunge at the plunge feed. A trace has no room for a helix.
- **Tool tip.** Corner radius and tip angle are respected for depth: with a chamfer mill, `chamfer` sets the Z so the flank meets the edge at the given width plus `tip_offset`. This uses the same formula as Chamfer2d, which is already proved.
- **Geometry.** Lines and arcs only. Splines are fitted through `cam_toolpath::outline` (the shared arc fit from the 3D thread) within half the operation tolerance, with the fit's one-sided bound kept on the curve. A trace has no side, so it is fitted symmetric at half tolerance.
- **Gouging.** A trace cuts where it is told, so it is gouge-free only against the curve. Sim's `check_gouges` is the 3D check, as for every strategy; Trace adds no finding of its own.

## 3. Proof (tests; the expected values are worked in each test's comment)

**Bore.**
- A 20 mm hole, 15 deep, with a 10 mm mill and 1 mm pitch: 15 turns plus the bottom circle, at radius 5 (finish radius 10 − 5). No point goes outside radius 5. The last Z is −15.
- The same hole with 0.1 mm radial stock: radius 4.9.
- A boss: the tool stays at least 0.5 mm off the boss until the lead arc.
- Rings from a 12 mm drilled hole to 30 mm with stepover 4: rings at the right radii, none with a width above the stepover.
- Each of the four direction cases (inside or outside, climb or conventional) checked against M03: climb is CCW inside and CW outside.
- A blind bottom: nothing below `bottom` plus axial stock.
- TooNarrow and Unreached reported; hostile values never panic.

**Trace.**
- An open L of two lines at depths 0, −1, −2 runs there and back, with no rapid between depths.
- A closed circle of radius 10 gives exactly 2 half-arc moves per depth.
- A chamfer mill (90°, tip 1 mm) at width 0.5 gives the Z worked from Chamfer2d's formula.
- Picked curves out of order and reversed still join into one chain.
- A spline is fitted within tolerance: every sample of the fitted path is within the tolerance of the curve.

## 4. Choices for George

The bore default pitch, when none is given, is 10% of the tool diameter per turn. Fusion's default is a fixed value; I'll show it in the form so it is easy to change. This is not asked now: George can change it once he sees the form.

## 5. Order

1. The contract PR, cam-model, by the integrator or by me as the integrator asks: the `Bore` and `Trace` arms, with serde defaults and doc checks.
2. The Bore strategy PR: `src/bore.rs` in cam-toolpath, plus tests.
3. The Trace strategy PR: `src/trace.rs`, plus tests.

Comp markers for Bore wait for the comp-leads PR. Until it lands, a bore with comp other than Computer is refused by name.

## 6. Vera's plan check (2026-12-06, OK at dcff1dcb), built in

1. **Ring coverage.** The ring step is clamped below the tool diameter minus the tolerance, so rings always overlap, and a test shows no band is left uncut. EngagementOverLimit compares the ring width with the tool's radial-width (ae) limit, not with its radius.
2. **Boss entry.** Going down beside a boss at R + r + 0.5 uses the plunge feed. The PR says the approach assumes the area round the boss is already cleared. Where the stock there is not known to be cleared, a finding says so; nothing is refused.
3. **Part cylinders.** A picked face that is not a full cylinder (a half hole, a slot end) is skipped with a named finding, never bored as if it were whole.
4. **Trace entry.** An open chain too short for the ramp gets the ramp zigzagged along it. A test covers a 3 mm chain.
5. **Trace and the Post gouge check.** A trace with the tool centre on a part edge shows as a gouge at Post every time (George's warn-and-post-anyway rule). The PR says so, so the integrator can tell George. An "intended contact" marker is later work.
6. **Units.** The default pitch (10% of D) is shown in the document's unit, inch for the shop.

Contract: I make the cam-model PR (integrator, 2026-12-06): every exhaustive Strategy match is fixed, generate answers Unsupported for the new arms until the strategy lands, there is an INTERFACES line, and Trace curves use Scribe's `<owner>::<name>` refs. `direction` uses #48's `CutDirection`, so the PR stacks on #48 until it merges.
