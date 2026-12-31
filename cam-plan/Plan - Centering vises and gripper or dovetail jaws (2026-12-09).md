# Plan: centering vises and gripper or dovetail jaws (2026-12-09)

Fixtures stream I (Fixture Felix). Status: proposed, for Verify Vera (contracts). The integrator agreed the shape on 2026-12-09.

## What George asked (Preview, 2026-12-09 02:23-02:27 UTC)

- The fixture list shows only the Kurt, the 5OL1540CM and the risers. He asked for the centering vises and the rest of the shop's workholding.
- "When using dovetail stock the jaws on the Teco and Kurt vise should be changed to the gripper/DT jaws." "And the stock needs to move so the jaws are actually holding the DT." "Or the square stock if set in gripper mode." "And that is the same for the self centering vises."

Confirmed earlier (2026-12-06): on the V562M family both jaws move (each D_V562M-5 jaw rides a D_V562M-2 carrier), so the vise centers itself. The V6105M and V75100X are the same kind.

## Today

- `Slide` has one moving side: the `MovingJaw` bodies move along `axis` and the `FixedJaw` bodies stay put. A centering vise can't be described.
- `JawSet { name, fixed_bodies, moving_bodies, seat }` exists, and `FixtureConfig.jaw_set: Option<String>` picks one by name. Nothing picks a set automatically.
- The dovetail grip is a whole-fixture kind (`FixtureKind::Dovetail` + `FixtureDef.dovetail: DovetailRule`). A vise with DT jaws can't say so.

## Contract change (cam-model `fixture.rs`; additive, serde defaults)

1. **`Slide.centering: bool`** (default false). When true, both jaws move, symmetric about the slide's center: the `FixedJaw` bodies (and a jaw set's `fixed_bodies`) move by `-(opening - model_opening)/2` along `axis`, and the `MovingJaw` bodies by `+(opening - model_opening)/2`. The `Seat` frame's origin is then on the center line between the jaw faces, and the stock is centered on it across the slide (not against a fixed face). `open_max` and `Opening` keep their meaning: the opening is the gap between the faces.
2. **`JawSet.grips: JawGrip`**, tagged `kind`: `plain` (default) | `gripper` | `dovetail { rule: DovetailRule }`. The set's own `seat` gives the bite: where the stock's bottom (gripper) or the tenon's floor (dovetail) sits. **The bite height comes only from the set's `Seat`. It is never guessed.** A `gripper` or `dovetail` set with no `seat` can't be used: see the findings below.
3. **`FixtureConfig.gripper: bool`** (default false): square stock held in the gripper jaws.
4. **Automatic jaw pick in `cam_fixture::place`.** A named `jaw_set` always wins. With `jaw_set: None`:
   - the stock has a dovetail tenon (`Stock::Box { tenon: Some(_) }`): use the fixture's `dovetail` set, checked with today's `tenon_fit` against its rule;
   - else `gripper` is true: use its `gripper` set;
   - else the plain jaws, exactly as today.
   
   The pick is written to `Placement.fixtures[].jaw_set: Option<String>` (the set actually used), so readers never pick again.
5. **Findings (warnings under the go-through rule, never a refusal):**
   - `SetupFinding::JawSetMissing { fixture, wanted: gripper | dovetail }`: no such set on the fixture, or it has no seat. The plain jaws are used. It shows red on the sheet and in the part check.
   - `SetupFinding::JawSetPicked { fixture, set }`: the set was picked automatically, not saved in the config. It is shown so the operator sees "gripper jaws" before cutting. It is cleared once the config names that set.

## Readers

- **Setup sheet** (cam-sheet): each fixture line names the jaws in use (`Placement.fixtures[].jaw_set`, else "plain jaws"), plus both findings in words.
- **Zero datums** (`FixtureDatum.moves_with_jaw`): on a centering vise a datum follows its own jaw. Datums on fixed-role bodies move with the fixed jaw, and datums on the center line (a new datum on the seat origin) don't move.
- **Fixture solids, keep-out, view**: they read the placed bodies, so the moved fixed jaw comes through without a change. A test covers it (below).
- **Setup form**: a "Gripper" switch beside the jaw-set choice (shown only when the fixture has a `gripper` set). The jaw-set choice gains "Automatic" (= `None`) as its first entry.

## Tests

- **Old files are unchanged:** a saved setup with `jaw_set: None`, `gripper: false` and no `centering` gives the exact same `Placement` as before. The setup JSON round-trips **byte for byte** (no new fields written at their defaults).
- **Centering vise at two openings:** both jaws move half the change each, the stock is centered, a `moves_with_jaw` datum on each jaw follows it, and `fixture_solids` boxes / keep-out boxes move with both jaws.
- **Dovetail stock** on a vise with a `dovetail` set: the set is picked and `JawSetPicked` is recorded, the tenon floor sits on the set's seat, and a tenon that doesn't fit gives `TenonDoesNotFit` as today.
- **Gripper** on square stock: the gripper set is picked and the stock's bottom sits on its seat.
- **Missing set or seat:** the plain jaws are used, with `JawSetMissing`.
- **A named set wins** over the automatic pick.

## Library work (after the contract lands)

- Enter the centering vises (V562M, V6105M, V75100X) with `centering: true`, then the other vises and risers already exported to `K:\Fixtures\models`, then the 21 customer plates. Each batch is written through the app on George's PC with his OK for that batch.
- Gripper and DT jaw models: if they aren't in the Dec 6 exports, pull them read-only from his Fusion library (his standing permission), then add the `gripper` / `dovetail` jaw sets to the Kurt, the Teco and the centering vises.

## Order

1. Contract PR: cam-model types + `place()` pick + findings + the tests above. Based on cam f19eae61.
2. Readers: sheet, datums, form.
3. Library entries, batch by batch.
