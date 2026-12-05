# Plan: 2D adaptive, fast fronts with the even bite only where needed (2026-12-05)

Owner: Toolpath Theo (stream C). Reviewer: Verify Vera. Follows `Plan - 2D adaptive rounded fronts` (built in PR #37).

## 1. George's pick

The rounded fronts kept the walls within the engagement limit (37.3 to 37.7° on the four reference pockets, limit 36.87°) but cut 55 to 155% longer at the same feed. George, 2026-12-05: "Can we just adjust those areas that need to be?" So the fast (sharp) fronts are the default again (`FrontStyle::Sharp` in #37, rounded kept as `FrontStyle::Rounded`), and the even bite is to be applied locally, only where a front would go over the limit.

## 2. The front

For each front, with `w` the front's width as today (`front_width`, at most `ae`):

1. `G = (Fk ⊕ w) ∩ piece`, the fast front (exact growth, `grow.rs`).
2. Measure the engagement along `G`'s new chains, in closed form (`engagement_after`, no booleans), at the plan's spacing.
3. Where a span is over the limit plus a margin, and outside the corner zones, repair it locally (section 3), then measure again. At most `REPAIRS` rounds (3) per front; what is still over is reported, as today.
4. `F(k+1) = repaired G ∪ Fk`, its chains as today.

Every repair only takes area away from `G`, never adds outside it. So `Fk ⊆ F(k+1) ⊆ (Fk ⊕ ae) ∩ piece` holds, the new boundary is cut by its chains, and the floor-coverage lemma is unchanged. If a repair leaves a front with no new chain, that front is the fast `G` (progress is never lost; the span is reported).

## 3. The two repairs

The measurements in #37 found two causes, and each gets its own repair, applied only to the component of `G \ Fk` that holds the span over the limit:

- **A sharp left turn** (a front meeting a wall, measured as the limit plus the turn): fillet that corner with radius `ρ`. The removed piece is the part of that component not in `open_ρ(G)`, which at a convex corner is the curvilinear triangle between the two edges and the arc tangent to both. Built exactly by trimming the loop, as `grow.rs` does (no boolean), or by one `Cut` where the loop edit doesn't apply. `ρ` starts at `2 r` and is halved (down to the corner zone) while the corner's component is too small to hold it.
- **An arc the next front runs round too tightly** (the old fillet seen from the next front, which `concave_width` describes): narrow the front locally to `concave_width(ρ)` along that arc only. Take `G` minus the part of `(Fk ⊕ w) \ (Fk ⊕ w_c)` within the arc's angular sector, then fillet the two small steps this leaves at the sector's ends (they are sharp left turns, so the first repair applies).

## 4. What to expect, and how it is checked

Away from walls the fronts are today's fast ones, full width, one closed chain each, so path and links stay close to `Sharp`. Only the fronts that touch walls get fillets and short narrowed spans. Target, to be measured on the same four pockets and the same cycle-time rules as #37: worst outside the corner zones within `limit + max(0.5°, 5%)`, nothing unreached, cycle time within 15% of `Sharp`.

Tests, as in #37: walls within tolerance on the four pockets; every front holds the last and lies within its width (booleans, distance where the kernel refuses); the repaired spans are named in a debug count per front so the PR can say how much of the path was repaired. If the target isn't met I report the numbers and stop before making it the default.

## 5. Vera's conditions (review of #37, 2026-12-05)

1. A repair the kernel refuses leaves the front as the unrepaired `G` and its span is reported, never an `Err`.
2. The PR states the boolean count per repaired front.
3. The narrowing's sector is about the old arc's centre, and the repaired chains are measured again with the same closed form against `Fk`, which repairs never change.

## 6. Not in this plan

Linking that stays down inside the cleared area (next PR). In-process stock (`Remaining`) and `adaptive::clear_level` for 3D adaptive (after linking, agreed with the integrator).
