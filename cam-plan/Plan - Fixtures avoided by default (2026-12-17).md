# Plan: fixtures avoided by default, Fusion Surface Manager style (2026-12-17)

George, 2026-12-16 6:32 PM ET: "i want the fixture components to be avoided by default using avoid distances set in the setup", "and i would like those to be able to be tuned per toolpath as well", "i basicly want to adapt the fusion surface manager they switched to recently".

## What Fusion does now (Autodesk help, "Select surfaces to avoid/machine")

- Each operation's Geometry tab has a **Surface Manager**: a list of surface groups, each with an action: **Avoid**, **Machine**, **Ignore** or **Fixture**.
- Avoid and Fixture groups each carry their own **Radial clearance** and **Axial clearance**.
- Fixture bodies picked in the **Setup** appear in every operation's Surface Manager **by themselves**, as a Fixture group. The op can change that group's clearances or add more fixture faces.
- Ignore makes bodies count as absent, e.g. screws that are gone by this op.
- Groups can be saved as selection sets for reuse.

## What we have today

- 2.5D keep-out already runs whenever the setup has fixtures (vise jaws, clamps, plates, parallels, the design's fixture bodies). It covers Face, 2D Contour, Slot, Chamfer, Pocket, 2D Adaptive (rest too), Drill, Thread Mill, Bore and Trace, with holder and shank. The distance is fixed in code: `FIXTURE_CLEARANCE` = 1.0 mm (.039"), the same sideways and below.
- 3D ops have a per-op surface list (`SurfaceGroup`: Cut / Avoid {clearance} / Ride). Fixtures never appear in it, and **no 3D strategy keeps out of fixtures**. Today they get a red "does not keep out of fixtures yet" warning per fixture.
- Also with no keep-out: Engrave, Dovetail flanks, Scribe, Probe (probe warns per fixture).

## The design

1. **Setup** (contract, Vera): `Setup.fixture_avoid: Avoid { radial, axial }`, in mm, never negative.
   - Default .040" both ways (= today's 1.0 mm, so nothing changes for jobs already made). Missing in old files = default.
   - It covers every fixture in the setup, library vises and modelled fixture bodies alike.
2. **Operation** (contract, Vera): `Operation.fixture_avoid: Option<Avoid>`. Blank = the setup's value.
   - Plus `fixtures_ignored: Vec<fixture id>`: Fusion's Ignore, for a clamp or screw that is gone by this op. Ignored fixtures get one yellow note, so it is never silent.
   - We have no Fusion "Machine" for fixtures. Cutting into a fixture is never a default.
3. **Toolpaths**: `KeepOut` reads radial and axial from the op (else the setup) instead of the constant. The tip band starts `axial` below the floor; the side growth is `radial`. Same proofs, only the numbers move. Retract and clearance heights stay raised over the tallest fixture + axial.
4. **3D keep-out**, in order:
   - (a) **3D Adaptive**: it already goes through the 2D engine level by level, so each level gets the 2D keep-out region at its Z (the same `K(z)`). Cheap, and done first.
   - (b) **3D finishing** (Parallel, Scallop, Pencil, Contour, Steep & Shallow): the engine passes each fixture's faces as an extra Avoid group with the setup/op clearance, so the drop-cutter lifts over them, holder included. This needs the faces of library vises as a mesh-free exact body. Felix's fixture bodies already are one.
   - (c) Engrave, Dovetail flanks, Scribe: the clip-and-relink path the 2D path strategies use (`clip::runs`).
5. **Form** (Fern):
   - Setup form, Workholding fold: "Fixture clearance" with Sideways and Below boxes (.040 default), with a hover picture.
   - Op form: a "Fixtures" row at the top of the avoid/surfaces list, Fusion-style: "Fixtures from setup: keep .040 sideways, .040 below". Two boxes stay blank to use the setup's value, and each fixture gets an Ignore tick. On 2.5D ops (no surfaces list today) the same row sits in the Geometry fold.
6. **Findings**:
   - A stretch that can't be cut because of the clearance stays `FixtureBlocked` (as today).
   - An op override that is *smaller* than the setup's gets a yellow note ("closer to the fixtures than the setup's .040").

## Order and owners

1. Contract PR (Setup.fixture_avoid, Operation.fixture_avoid + fixtures_ignored, defaults, doc checks). Theo writes it, Vera reviews.
2. Toolpath + engine read-through (2.5D, numbers only). Theo; Bill runs the engine tests.
3. 3D Adaptive keep-out (4a). Theo.
4. Form rows (5). Fern.
5. 3D finishing via Avoid groups (4b). Theo with Sully's code when he is back.
6. Engrave/dovetail/scribe (4c).

## Questions for George

- Is .040" sideways and below the right shop default, or something else (e.g. .100" below for clamps)?
