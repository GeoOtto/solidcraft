# Plan: 2D adaptive from outside the stock (2026-12-06)

Toolpath Theo, stream C. Gap 1 from the big plate's match with Fusion (the integrator's order: next after rest). Reviewers: Verify Vera (plan: it makes a descent decision), Bench Ben (build).

## What the shop gets

The most used roughing on plates: a 2D adaptive round the outside of the part, entered from outside the stock at full depth. Today `Adaptive2d.from_outside = true` is refused as Unsupported (the contract field exists since #21).

## What `from_outside` means (the semantics the build fixes)

- **Area cleared.** With `from_outside`, the picked regions are the **part** (what stays), as Fusion's stock-contour adaptive reads its selection. The floor cleared at each level is
  `F = (S ⊕ (r + c)) − P`, where:
  - S is the stock outline at that level;
  - P is the picked regions, holes and all, so a pocket inside the part is not cut by this operation;
  - c = `RUN_OUT` (2 mm, as face), so the tool clears past the stock edge.
- **Stock outline S.**
  - Box or cylinder stock: `face::stock_outline` / its exact circle, in the op's frame.
  - Carried stock (`FromSetup` or `Body`): `section(z, stock_top)` of the Conservative in-process stock (`generate_with`'s `remaining`).
  - No stock available: Unsupported, as today.
- **Without `from_outside`,** nothing changes: the regions are the floor and the entry is a helix.

## Entry (the descent decision, Vera's rest side-entry rules applied to the outside)

Per piece of the tool-centre region `C = (F ⊖ (r + radial stock)) ∩ (F's own pieces)` at level z:

1. **Air.** `A = C − (S_band ⊕ (r + TOL_LINK)) − ⋃ (X_band ⊕ (ρ + TOL_LINK))`, where:
   - `S_band` is the stock over the whole column from z up to the stock top: the box or cylinder outline, or `section(z, stock_top)` for carried stock.
   - `X_band` is each fixture's section over [z, stock top], and ρ is each tool part's own radius over its height range (flutes r, shank, holder; Vera's rest side-entry rule 1). The engine passes them as `generate_with(.., fixtures: Option<&dyn Remaining>)`, built from the setup's fixture and workholding bodies.
   - **The same fixture sections clip the floor too:** `F = (S ⊕ (r + c)) − P − ⋃ (X_band ⊕ (r + TOL_LINK))`. Vise jaws sit flush against the stock, so without this the floor would run the tool into the jaws (Vera, #159).
   - **Fallback (Vera):** with no fixture sections given, or no workholding in the setup, `from_outside` cuts today's helix-entry adaptive on the floor as picked, with one finding: "from outside needs the setup's fixtures; entered by helix". It never enters beside the stock unchecked. An "enter from outside with nothing modelled" box ticked per operation would be George's call, and is not part of this plan.
2. **No air in a piece** (an inside pocket of the outside area, or no room past the stock): use the helix exactly as today. If there is no room for a helix either: NoEntry.
3. **Moves.**
   - Rapid to clearance.
   - Rapid to the retract height above the entry point E (E in A, the point of A nearest the piece's material).
   - Plunge feed down to z. This is in air by step 1, and never a rapid below the retract height.
4. **Fronts.**
   - `F0 = A` (the air the tool is in), instead of the helix disc.
   - `F(k+1) = (Fk ⊕ ae) ∩ piece`, the same growth, width control, slow-down and finish ring as today.
   - The coverage argument is unchanged, because F0 is only a different seed inside the piece.
   - The first front's engagement is measured against the material (`S ∩ F` grown back), like every front, and slowed where over the limit.
5. **Stay-down links (#145)** use only swept fronts, as now. Links never cross A to save a lift: that would be a decision over air, and Vera's rules for it belong to the later "links over air" PR.

## Tests (cam-toolpath)

- **40 × 30 part in a 60 × 50 box, r 5:**
  - one entry per level, outside the box ⊕ (r + TOL_LINK);
  - no helix;
  - every cut point inside `F ⊖ r`, with no gouge on the part;
  - the box's footprint minus the part reached (floor coverage, the existing check);
  - engagement at or under the limit plus the slow-down tolerance.
- **The same part with a pocket inside P:** not cut.
- **Part touching the stock edge on one side** (no air there): the entry is on the other sides.
- **Stock ≡ part outline** (nothing to rough): no moves.
- **Carried stock:** a `Remaining` block narrower than the box gives an entry beside the block, not the box.
- **Vise on two sides** (fixture sections along ±Y flush to the stock): the entry comes from an open side (±X), and no floor point lies within r + TOL_LINK of a jaw.
- **A clamp blocking the open side** as well: no air anywhere, so the helix is used and the finding is given.
- **No fixture sections given:** the helix is used and the finding is given.
- **Ledge above E** (carried stock wider at the top than at z): the entry moves out past it (the column rule), or NoEntry.
- **`from_outside` with no stock available:** Unsupported.

## Order

Plan (this) to Vera, then the build in cam-toolpath (adaptive.rs: a seed region instead of the helix disc; generate maps `from_outside`). The engine passes the stock as it does for rest/face (#153/#158). No contract change: the field exists.
