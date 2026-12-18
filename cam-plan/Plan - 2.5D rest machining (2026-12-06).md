# Plan - 2.5D rest machining (2026-12-06)

Toolpath Theo, stream C. This is queue item 4 from the integrator: 2D adaptive and 2D pocket clear only what the operations before them left. Reviewers: Verify Vera (plan and contract), Bench Ben (build).

## What the shop gets

A 2D adaptive or 2D pocket with **Rest from previous** ticked cuts only where earlier operations in the setup left material, at each depth. That is the usual second roughing with a smaller tool, after a big one has cleared the open area and left the corners and narrow slots. It is the 2.5D counterpart of the 3D adaptive's `rest` (#100), and it reads the same in-process stock.

## Contract (a small cam-model PR, mine, after Vera's OK)

- `Strategy::Adaptive2d.rest: bool` and `Strategy::Pocket2d.rest: bool`. Both are serde default false, so saved files read as today. The form starts with rest OFF (unlike 3D adaptive, where it starts ON), because the usual 2D case is a first roughing. That is George's call if he wants it the other way.
- One INTERFACES line. Exhaustive matches are not touched, because these are new fields, not new variants.
- `generate_until` gains `remaining: Option<&dyn Remaining>`; `generate` passes `None`. The engine fills it from the in-process stock (`StockModel::Conservative`) with the same adapter the 3D thread built (`StockLeft`, in manufacture_surface.rs, once #48's stack lands). With `rest` on and no stock given, generate answers `Unsupported("rest machining needs the stock left by the operations before")` and never cuts the whole area silently.

## The strategy (cam-toolpath)

Per depth level `z`, with `z_above` the level above, or `max(passes.top, remaining.top())` for the first:

1. `section = section_of(remaining, z, z_above, tol)` is the material anywhere in the band, a superset. This is the band rule Vera set for 3D. `tol` is half the operation's tolerance; 2.5D ops carry none yet, so 0.01 mm.
2. `area = to_clear(kernel, tool_centre_region, section, r)` gives the tool-centre region minus everything farther than `r` from the material.
3. If `area` is empty, the level makes no moves.
4. **Adaptive:** `clear_level(Area::ToolCentre(area), material = Some(section), ...)`. The engagement and slow-down are measured against the real (superset) material, so a front through air is measured as air and nothing more.
5. **Pocket:** rings of `area` per level (pocket today plans rings once; with rest they are planned per level, because the area changes with depth).
6. **Unchanged rules:** never rapid or stay down because of `Remaining`; entries ramp or helix as today; stay-down links (#145) use only the op's own swept area at this level.

**Entry into a rest piece.** Rest pieces are often too small for the helix: a corner left by a larger tool, or a narrow slot.
- Today such a piece is left with a `NoEntry` finding. That is safe but leaves most corners uncut.
- **Question for Vera:** may a rest piece be entered from the side? The tool would come down at plunge feed at a point of the tool-centre region outside `section ⊕ (r + TOL_LINK)` (air in the whole band from the stock top down, by the superset; fixtures' sections cleared too), then feed in along the floor.
- This is the open-side entry `Adaptive2d.from_outside` was reserved for. It needs your answer because it makes a descent decision from `Remaining`. Until you answer, the build makes `NoEntry` findings, and the side entry comes as its own PR under whatever rules you set (the section 5 rules of #136 look like the right model).

## Tests (hand-worked)

- **40 × 40 square pocket, rest after a r 5 adaptive, with a r 2 tool:** the stock left is the four corner fillets of radius 5 (the r 5 tool's corners) minus the r 2 reach.
  - Rest cuts only within `r 2` of those fillets. Every cut point lies in `to_clear`.
  - Floor coverage after both equals the r 2 reach (the existing coverage check, on the union).
  - The corner pieces have no room for a r 2 helix (corner fillet r 5, piece ~3 mm), so 4 `NoEntry` findings per level until the side entry is built. That is said plainly in the PR.
- **Slot 12 wide after a r 5 tool, rest with r 2:** the r 5 tool cannot enter (`NoEntry` on its own op). Rest with r 2 clears the whole slot, which is the same as no rest, because the stock left is everything.
- **Nothing left** (`Nothing`): no moves at any level, and no error.
- **A ledge** left between two levels is cleared at the lower one, by the band rule.
- **Every case:** no cut point outside the tool-centre region (no gouge); `check_adaptive`-style coverage of `to_clear ⊕ r ∩ floor`.

## Order

Contract PR (rest flags), then the strategy in cam-toolpath (adaptive first, pocket second; one PR), then the engine wiring by the Generate thread (one dispatch line, like 3D). Side entry follows once Vera has answered.
