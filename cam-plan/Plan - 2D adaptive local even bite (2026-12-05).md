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

## 7. As built (2026-12-06): the reshaping fell short, the feed is slowed instead

**The repairs, measured.** Built two ways, neither reached the target, so neither is in the PR:

- Fillet by a local opening (booleans): worst outside the corner zones 50.4° on the square, 100x50 and L (target 38.7°), cycle +15% to +52%, 12 to 233 s to plan, and the island ended in a kernel error.
- Fillet by loop editing (exact, no booleans; a fillet may reach past up to four short segments): 0.4 to 3 s to plan, but worst 77° (square), 89° (100x50), 83° (island), and the L in a kernel error.

The cause, read off the samples: the over-limit stretch is not the corner itself but the run along the wall before it. The tool runs down the wall into the wedge the previous front left where it met the wall, and the bite rises with the wedge's width. A fillet on one front pushes the wedge to the next. Holding the bite there needs the previous front's meeting with the wall shaped too, which is the rounded fronts' core (`FrontStyle::Rounded`), with its cycle time.

**Built: the feed slowed only where the bite is over.** The fronts stay the fast `Sharp` ones. Each pass is measured with the closed form already used for the findings (no booleans), and where a sample's engagement is over the limit by more than the tolerance (max(0.5°, 5%)), the cut through it runs at `limit / angle` of the cutting feed, rounded down to 5% steps and never below 20% (`SLOW_MIN`). A stretch runs from the sample before to the one after, so the rise between samples is inside it. The engaged arc times the feed is what the tool removes and bears per unit time, so this holds it near a straight cut's. Findings are unchanged: every over-limit stretch is still listed (now cut slower). Corner zones are slowed the same way.

Same four pockets and cycle rules as #37 (one 10 mm level, 1000 mm/min, rapids 25.4 m/min):

| Pocket | Sharp | Sharp, slowed | Rounded |
|---|---|---|---|
| Square 40 | 3.3 min | 3.4 min (+2%) | 5.8 min |
| 100 x 50 | 9.1 min | 9.4 min (+3%) | 13.9 min |
| L | 4.6 min | 4.9 min (+8%) | 9.3 min |
| Island | 5.9 min | 6.4 min (+9%) | 15.8 min |

The geometry and the worst angles are `Sharp`'s (78.7°, 102.4°, 121°, 153°); the load is what changes. Booleans per front: none added. George's card (2026-12-06) asks which way to go; `Rounded` stays the option for parts where the even bite itself matters.
