# Plan: zero from any combination of picks, on the part, the stock or the fixture

Owner: Workspace Wren (stream G), with the fixture thread (stream I: fixture datums and picking a library fixture) and Verify Vera (the contract, and everything that moves a zero). Gate: Vera checks this plan, then each PR. Nothing is built before that.

## Why (George, 2026-12-07)
- "sometimes a part of the fixture is the zero"
- "it would be nice to be able to select the origin as 3 planes or 2 axis or whatever combo"
- "on the vf2ss we have 3 vises setup and the zero is the fixed jaw face the vise surface and the center, and we probe each part in the program"; "they are 54 55 and 56"

Today the setup's zero is one of: a point of the stock box, a point of the part's box, one picked corner or round edge on the part, or the design's 0,0,0 (`ui-egui manufacture_setup::Origin`). A fixture can not be picked, and a zero can not be built from more than one pick.

## What George gets
1. In the setup form's Zero part, a short list of picks. Each line says in words what it pins: "Y: Kurt fixed jaw face", "Z: Kurt bed", "X: middle of the Kurt's jaws". Click a line's X to remove it, click in the view to add one.
2. A pick can be on the part, the stock, a library fixture or a design body used as a fixture, mixed freely.
3. The zero marker in the view moves as picks are added. While the picks do not yet pin a point, the form says what is still free in shop words ("Zero can still slide along X: pick one more face or edge") and Save is refused with that reason.
4. On a library vise, three one-click datums: fixed jaw face, bed, center. "Zero on this vise" takes all three at once.
5. On the VF-2SS, a new setup starts from the machine's template: three vises, each with its zero and its work offset (G54, G55, G56). Picking the vise the job sits in sets fixture, zero and offset together.

## How a zero is worked out
Each pick is a rule the zero must obey, taken from exact geometry (never the display mesh):

| Pick | Exact source | Pins |
|---|---|---|
| Flat face | the face's plane | 1 direction (the plane's normal) |
| Middle of two parallel flat faces | the plane half-way between them | 1 direction |
| Straight edge, or the axis of a bore, boss or dowel (a cylinder or cone face, a round edge) | a line | 2 directions (everything square to the line) |
| Corner (vertex), centre of a round edge, centre of a sphere | a point | 3 directions |

- The zero is the one point that obeys every rule. It is solved as a small least-squares system in design coordinates; the rank (with a stated angle tolerance, the same `1e-9`-scale tolerance the setup's axis picks use) says whether a point is pinned.
- **Too few:** rank below 3. The free direction(s) are named against the setup's own X, Y, Z when they line up with one, otherwise "along the picked edge". Save refuses.
- **Too many or clashing:** more rules than needed are accepted only when they agree within a stated length tolerance (two faces of the same plane, a point on a picked plane). Otherwise the form names the two picks that disagree and by how much, and Save refuses. It never quietly averages.
- The words for each pick come from what it pins in the setup's axes after solving ("Y:", "X/Y:", "Z:"), plus the body and a plain name for the face (a fixture datum's name, or "flat face", "bore axis", "corner").
- Orientation stays the setup's Orientation part. Zero picks never turn the axes. (A bore axis that is not parallel to a setup axis still pins two directions; the words then say "square to the bore".)

## Contract (cam-model, its own PR, Vera)
- `Setup.zero_from: Option<Vec<ZeroPick>>` (serde default `None`: saved designs keep their zero exactly as stored).
- `ZeroPick { on: ZeroOn, geometry: ZeroGeometry }`.
  - `ZeroOn`: `Part { body }`, `Stock`, `Fixture { use_index, body }` (a library fixture in `Setup.workholding`, body by the model's own occurrence path, not its bare name, since bare names repeat: see cam-fixtures notes), `DesignFixture { body }`, `FixtureDatum { use_index, datum }`.
  - `ZeroGeometry`: `Face(ref)`, `MidFaces(ref, ref)`, `Edge(ref)`, `Axis(ref)`, `Point(ref)`, with the same persistent-name references the forms already use (`"<body>::<name>"`). Stock picks are the stock box's six faces, twelve edges and eight corners by name (`"stock::+x"` ...), measured on the Conservative box for a carried stock.
- `FixtureDef.datums: Vec<FixtureDatum>` (serde default empty): `{ id, name, kind: Plane|Axis|Point, frame }` in the fixture's own model frame. A datum that rides the moving jaw says so (`moves_with: Jaw`), so it follows the opening.
- `Wcs.origin` stays the stored truth every other crate reads (post, sim, toolpaths): **nothing downstream changes**. `zero_from` only records how it was made.
- The pure solver lives in `crates/cam-fixture` (it already places fixtures) or a small `cam-model::zero` module: planes, lines and points in, a point or a worded reason out. Unit-tested without the kernel.

## When geometry changes (the safety rule, for Vera)
- `Wcs.origin` is only ever changed by a command the person ran: saving the setup form, or a "Re-pin zero" action. A regenerate, a fixture library re-read or a design edit **never moves a zero by itself**, because a zero that moves silently puts the same program somewhere else on the table.
- Instead, on regenerate and at Post, the picks are solved again and compared with the stored origin:
  - same within tolerance: nothing shown;
  - different, or a pick no longer resolves: a finding on the setup, `ZeroPicksMoved` (names the pick, and the distance when there is one). Proposed: it **holds Post** like the other unchecked findings (`holds_post`), cleared by Re-pin zero (takes the new point, shifts typed heights through the existing `Setup::follow_moved_zero`, marks toolpaths stale) or by removing the picks (keeps the stored point). Vera to rule on hold vs warn.
- A zero on a fixture is the nominal place of that fixture. The posted program is unchanged by this plan: the work offset on the control is still set by the operator or the probing cycles (the shop probes each part in the program).

## Engine (stream G, after the contract)
- `cmd/manufacture_zero.rs`: `cam.setup.zero.preview { setup | draft setup params, picks }` gives `{ point | free: [...] | clash: {...}, lines: [words] }`; `cam.setup.create/update` take `zero_from` and refuse an unpinned or clashing set with the same words.
- Resolving a pick to exact geometry:
  - part and design-fixture bodies: `Body::face` / `edge_exact`, as `manufacture_pick.rs` does now (straight edges and planes only; a spline edge or a curved face is refused in words);
  - library fixtures: the fixture thread exposes `manufacture_fixture_solids::fixture_geometry(setup, use_index, body, ref)` from the kept STEP import, already placed in the design frame by `cam_fixture::place`, so jaw opening, turn and station are honoured.
- Hostile input: every ref and index checked, no panics; in `hostile_params_never_panic`.

## Picking in the view (stream G + fixture thread)
- Part, stock outline and design fixtures: the existing selection path (`take_setup_click`).
- Library fixtures are drawn from display meshes (`shown_fixtures`). A click on one is turned into a ray; the fixture thread adds an exact ray test against the kept import's faces and edges (`fixture_pick(ray) -> (use_index, body, ref)`), so the face that is picked is decided on exact geometry (the mesh-decisions rule). The mesh is used only to draw the hover highlight.
- Hover shows what would be picked and what it would pin, before the click.

## Fixture datums and the three-vise template (fixture thread + templates)
- Library entries for the Kurt DX6 and the 5OL1540CM gain datums: fixed jaw face, bed (see question 1), center between the jaw ends. The fixture thread writes them into `library.json` from the exported models; each is checked against a measured face of the model in a test.
- A machine template's workholding entries gain `offset: Option<WorkOffset>` and `zero_datums: Vec<datum id>`. The VF-2SS template "A": three Kurt vises at their table places with G54, G55, G56.
- A new setup on a machine with such a template shows "Vise 1 (G54) / Vise 2 (G55) / Vise 3 (G56)"; the pick fills fixture, zero picks and work offset. The table places of the three vises come from George (question 3).

## Order of work
1. This plan (Vera).
2. Contract PR: `zero_from`, `ZeroPick`, `FixtureDatum`, the solver and its tests (Vera).
3. Engine PR: preview, create/update, the finding and Post rule (Vera).
4. Fixture thread PR: `fixture_geometry`, `fixture_pick`, datums on the two vises (Vera).
5. UI PR: the Zero part's pick list, words, hover, marker (Ben).
6. Template PR: station offsets and zero datums; the VF-2SS three-vise template (Ben, Vera for the model fields).

## Tests that prove it
- Solver: three square planes; plane + bore axis; two crossing axes; two parallel planes (refused, names the free direction); a point plus an agreeing plane (accepted); a point plus a plane 0.5 mm off (refused, names both and the 0.5).
- Engine: a vise opened wider moves a moving-jaw datum and leaves the fixed-jaw zero alone; a re-read library with the vise moved raises `ZeroPicksMoved` and leaves `Wcs.origin` untouched; Re-pin shifts typed heights and marks toolpaths stale.
- UI scenario: the three clicks on a Kurt give "Y: fixed jaw face", "Z: bed", "X: center" and a pinned zero; removing one says which way zero can slide.

## Questions for George
1. "The vise surface" for Z: is that the bed the parallels sit on, or the top of the jaws?
2. With three vises on G54, G55, G56: is that usually one program running the same operations at all three vises, or a separate setup and program per vise?
3. Where do the three vises sit on the VF-2SS table (from the Fusion machine template, or measured)?

## Not in this plan
- Running one set of operations at several work offsets in one program (it depends on question 2 and needs its own plan with Post Paul).
- Probing cycles that set the offset (Plan - Probing).

## Vera's rulings (review 6230655016, 2026-12-07): these override the text above where they differ
- **(a)** `Wcs.origin` stays the stored truth. Every other command that sets or moves the zero (a typed origin, the `origin_at` modes, the zero move, carrying an operation to another setup) either clears `zero_from` and says so, or is refused while picks exist. A stored origin and a pick list that disagree are never saved together. `zero_from` and the solved point go into the toolpath, check and Post keys.
- **(b)** `ZeroPicksMoved` **holds Post**: a pick that solves to a different point (more than `1e-6` mm), a pick that no longer resolves, or a removed fixture use. In `FindingKind::holds_post()` and `finding_holds`, with a test at Post. Cleared only by Re-pin zero (shifts typed heights, marks every toolpath of the setup stale, reruns the fixture check) or by removing the picks (keeps the stored point, says so). "Post anyway" names the pick and the distance.
- **(c)** Library fixtures are picked by an exact ray test. Hover and click may use the kept import; a **saved** pick and every re-solve for Post read the hash-checked model (`fixture_solids`). Missing or changed model = unresolved = hold. Nearest exact hit; within tolerance the face wins; never a guess between two bodies.
- **Conditions on the contract and solver:**
  1. A fixture is named by a stable id (`FixtureUse.def.id`, used once per setup), never by its place in the list. A removed use makes the pick unresolved.
  2. Deterministic solve, no averaging: the earliest picks in list order that pin the point decide it; every later pick is checked against that point within the stated length tolerance.
  3. Directions within 0.5° count as the same direction (agree in position or clash). A badly conditioned pair is refused: "these two faces are nearly parallel: pick a face square to them".
  4. Stock picks only on an exactly defined stock; refused on a carried in-process stock ("pick the part or the fixture").
  5. A moving-jaw datum says so at pick time, and its `ZeroPicksMoved` names the opening as the cause.
  6. Datums are validated library data (finite, unit axes, capped count, unique ids); a datum edit changes the fixture's hash.
  7. Pick count capped, every ref checked, no panics.
- **Template:** the offset comes from the vise picked. Table places come from George; until then the template carries the three vises without table positions and says so.
