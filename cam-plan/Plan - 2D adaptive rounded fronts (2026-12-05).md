# Plan: 2D adaptive, rounded fronts at walls (2026-12-05)

Stream C, Toolpath Theo. Follows `Plan - 2D adaptive clearing (2026-12-05).md` section 8. That section said fronts would turn to run along a wall. This plan does that by rounding every front. For Verify Vera's check before building (her condition 4 on #29: the plan and the coverage argument first).

## 1. Why the cut runs heavy at walls (measured)

Each front is `F(k+1) = (Fk ⊕ w) ∩ piece`. Where the front's arc meets a wall, the region has a sharp corner. The path follows the wall from the previous contact point, then turns left onto the arc. The material is on the right, so a left turn of `t` adds about `t` to the engagement:

| Square 40, r 5, ae 1 (limit 36.87°) | front 21 | front 26 |
|---|---|---|
| Turn at the wall join | 21.5° | 41.8° |
| Measured worst (at the join) | 58.4° | 78.7° |
| Limit + turn | 58.4° | 78.7° |

No width of cut fixes this. Even as the width goes to 0, the engagement only falls to the turn itself, and the turn grows as the circle's meeting angle with the wall flattens. So the fronts must have no sharp left turns.

## 2. The change: open every front with a radius ρ

`open_ρ(X) = (X ⊖ ρ) ⊕ ρ`, the union of the radius-ρ discs inside X. Its boundary has no convex corner. Every left turn is an arc of radius at least ρ.

**Fronts**

- `F(k+1) = open_ρk((Fk ⊕ w) ∩ piece) ∪ Fk`.
- The width is `w = max(0.1 ae, min(front_width(previous chains), concave_width(ρk)))`, which is the PR #25 solve applied to the tightest left arc the front can have.

**The radius schedule ρk**

1. **Disc phase.** While the front is still the helix disc grown (one closed chain of arcs about the helix centre), `ρ = min(ρmax, reach)`. A disc of radius `reach` is open for any ρ up to `reach`. ρmax is a fixed multiple of r; the prototype tried 1, 2 and 3 r.
2. **Wall phase.** Once the front leaves the disc phase, ρ is held. The fronts slide along the walls with tangent blends of radius ρ.
3. **Corner phase.** When a front at ρ adds nothing (no chains), set `ρ ← max(ρmin, ρ − 2.4 w)`. The corner blends then shrink toward the corner, still tangent to both walls. 2.4 is about `1 / (√2 − 1)`: at a 90° corner, the blend's middle then moves about w. ρmin is the corner zone `max(ae, 1 mm)`, so the cusp left at a 90° corner fits inside the zone.
4. **Last phase.** When a front at ρmin adds nothing, set ρ to 0. Today's rule then runs until no chains are left, and the exact end check (PR #25) follows.

**Convex pieces keep a shortcut.** `(A ∩ B) ⊖ ρ = (A ⊖ ρ) ∩ (B ⊖ ρ)` exactly, so with A the disc and B the piece, `open_ρ(disc(R) ∩ P) = (disc(R − ρ) ∩ (P ⊖ ρ)) ⊕ ρ`. `P ⊖ ρ` is cached per ρ. That is one intersection and one offset per front, not two offsets of the whole front.

## 3. Coverage (the lemma still applies)

The lemma needs, for every front, `Fk ⊆ F(k+1) ⊆ (Fk ⊕ ae) ∩ piece`, with the new boundary of `F(k+1)` cut:

- `Fk ⊆ F(k+1)` holds because of the `∪ Fk`. Fk does not need to be ρ-open, so changing ρ in either direction is safe.
- `F(k+1) ⊆ (Fk ⊕ w) ∩ piece` holds because opening only shrinks (`open(X) ⊆ X`), and `Fk ⊆ (Fk ⊕ w) ∩ piece` since `Fk ⊆ piece`. With `w ≤ ae`, this gives the bound.
- The new boundary is cut as today: `new_chains(F(k+1), Fk)`, in cutting order.
- The end check is unchanged: the last phase is today's rule, then `piece − F_last` is computed exactly, and anything wider than `MIN_FRONT_WIDTH` becomes an `Unreached` finding. The finish ring and the findings are unchanged.

So floor coverage stands on the same argument as #25 and #29. Opening only decides how much of each allowed step is taken.

## 4. Engagement (measured, not proved)

`concave_width(ρ)` holds the limit on a left arc of radius ρ when the previous cut boundary is concentric. That is the worst case in the round pocket test, but it is not proved for a blend that moves sideways along a wall. The measured result decides the outcome, and the findings still name anything over the limit.

**Prototype**, all r 5, ae 1, one level, limit 36.87°. The numbers are the worst outside the corner zones, the number of findings, and the plan time:

| Part | Today | ρmax = 1 r | ρmax = 2 r |
|---|---|---|---|
| Square 40 | 78.7°, 52 stretches, 0.3 s | **39.3°**, 44, 12.6 s | **39.1°**, 40, 15.6 s |
| Rectangle 100 x 50 | 102.4°, 140, 0.3 s | **39.3°**, 122, 37 s | **39.1°**, 104, 33 s |
| L | 121.0°, 141, 7.7 s | 55.2°, 117, 50 s, **1 unreached** | kernel refusal |
| Round island | 153.3°, 183, 22 s | kernel refusal | 38.2°, 33, 35 s, **1 unreached** |

Path length grows by 35 to 40% (square 1393 to 1826 mm; rectangle 4665 to 6538 mm). Corners stay at about 95°, which is the corner theorem's floor.

## 5. Build steps (PR D)

1. Opening with exact offsets, with the same retry ladder as fronts: a refused opening retries at ρ(1 − 1e-3), 0.97ρ, 0.9ρ. A front whose opening still fails takes `ρ = 0` for that step. That is still inside the lemma, and the turn gets reported.
2. The ρ schedule and the width rule above. ρmax is a constant (2 r unless the measurements say otherwise), not a setting George sees.
3. The convex shortcut for opened fronts.
4. Speed. The target is the 100 x 50 rectangle under 5 s for one level, measured and written in the PR. Two first moves: the shortcut, and opening only the part of the grown region within ρ of the piece's wall, since away from walls the front is already smooth.
5. No `Unreached` on any reference part. The L's leftover and the island's are to be found and fixed, not reported away.

## 6. Tests

- On every reference part (square, round, island, L, rectangle, two pockets), the worst engagement outside the corner zones is at most the limit plus `max(0.5°, 5% of the limit)`. Measured exactly at the plan's spacing and at 0.2 mm, as in the plan's step 6.
- Coverage, gouge, descents and tiny arcs as today (`check_adaptive`).
- Every front satisfies `Fk ⊆ F(k+1)` and `F(k+1) ⊆ (Fk ⊕ ae) ∩ piece`, checked exactly with region booleans on the square and the L.
- No `Unreached` and no `NoEntry` on the reference parts. The round pocket's results do not change: it stays in the disc phase throughout.
- Path length and plan time are reported per part in the PR.

## 7. Not in this PR

Variable width along a front (narrow only near the blends) to win back path length; that is a later plan if the 35 to 40% matters at the shop. Loops at corners remain out: the corner theorem's floor applies whatever the path.

## 8. As built (PR D)

What changed from the plan while building, and why:

- **Fronts are built as `core ⊕ ρ`, not by opening.** The core grows by `g` inside the room `piece ⊖ ρ`; the front is the new core grown by `ρ`, united with the last front. That is the plan's `open_ρ((Fk ⊕ w) ∩ piece) ∪ Fk` without an opening per front, and it needs three booleans a front.
- **An exact growth without booleans** (`src/grow.rs`): each loop's segments moved out, a round corner at each left turn, the moved segments cut where they cross at each right turn, then a check that no loop crosses another or itself. Anything unusual (two pieces meeting, a hole closing, a swallowed segment) goes back to the booleans. Tested against the booleans' offset on 674 fronts of the L and island (no area differs) and in its own unit test. This took the 100 x 50 from 26 s to 2 s.
- **The rounding can rise again.** Growing by `a` then `b` is growing by `a + b`, so the rounding can change between fronts at no cost away from the walls (`g = w − (ρ' − ρ)`). It shrinks where the core cannot advance (an inside corner, or a channel narrower than 2ρ) and rises once the core is free. Without this the island, after its 4 mm channels, cut its whole far side at ρ = 1.7 and w = 0.29.
- **Shrink step 1.5 widths, not 2.4**, and **90% of the blend width while the rounding is below its largest**: 2.4 measured up to 39.1° at the shrink fronts, and blends meeting the island's round wall up to 39.3°.
- **The kernel refusing ends the fronts with the rest reported `Unreached`**, never an error, unless no front was made (George's rule).

Measured (r 5, ae 1, limit 36.87°, tolerance 38.71°):

| Part | Worst outside corners, before | After | Plan time after |
|---|---|---|---|
| Square 40 | 78.7° | 37.3° | 0.9 s |
| 100 x 50 | 102.4° | 37.3° | 2.1 s |
| L | 121.0° | 37.7° | 2.5 s |
| Island | 153.3° | 37.6° | 22 s |

No `Unreached` on any of them. Cycle time, one 10 mm level, every move at 1000 mm/min, rapids 25.4 m/min (the same feed both ways, so it shows path, not the faster feed a bounded engagement allows):

| Part | Before | After |
|---|---|---|
| Square 40 | 3.3 min | 5.8 min |
| 100 x 50 | 9.0 min | 13.9 min |
| L | 4.6 min | 9.3 min |
| Island | 6.2 min | 15.8 min |

Where the time goes: the blend width (0.6 ae at ρ = 2 r) makes every rounded front narrower, the fronts split into one chain per wall stretch so links and retracts double (square: rapids 903 to 2218 mm), and the island's channels take ρ below 2 mm, where the width is 0.3 ae. Next, in this order: linking that stays down inside the cleared region between a front's chains; width varying along a front (full away from the blends).
