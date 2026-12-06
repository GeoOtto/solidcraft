# Plan - Stay-down linking (2026-12-06)

Toolpath Theo, stream C. This is queue item 3 from the integrator ("stay-down linking in cleared area"). Reviewers: Bench Ben (2.5D) for the build; Verify Vera for the one rule question in section 5.

## What happens today (measured from the code on `cam` 5bd5482a)

- **Pocket.** The link from one ring to the next stays down only when the *straight* segment stays inside the tool-centre region. Otherwise the tool goes up to the retract height, rapids across, and comes down at plunge feed (or ramps).
- **2D adaptive** (and `clear_level`, which 3D adaptive roughing uses for every slice).
  - A link between two chains of a front stays down only when the straight segment lies inside the front region `F(k+1)`.
  - Otherwise an open chain is reached by a full retract, a rapid across, and a feed down at plunge feed from the retract height to the floor.
  - A closed chain is reached by a full retract and a ramp down from the floor above.
  - The finish ring and the helix of each level link the same way, straight or retract.
- In a concave piece (an L, round an island, between two fronts that wrap a corner), the straight segment leaves the region. So the tool makes many full retracts, each with a slow plunge-feed descent of `retract - z`. On deep levels that descent is the long part.

## The change

1. **Route the link inside a region known to be cleared,** instead of trying only the straight segment.
   - **Tool-centre terms (Vera).** Every region named here is a region of tool centres. The route must lie in (cleared material ⊖ r), so the whole tool disc stays in cut material. A tool-centre region the tool has swept completely is such a region, because each of its points has had the tool over it, so the disc round it lies in the swept region ⊕ r, which is cut.
   - **Adaptive:** the region is `Fk`, the tool-centre region of the front before (`fronts[k-1].region`, or the helix disc for the first front, or the piece for the finish ring). Every centre in it has been swept, and nothing more is assumed. That is zero engagement, so a routed link never meets uncut material. The straight link inside `F(k+1)` stays as it is.
   - **Pocket:** the region is the area enclosed by the ring just cut, which is cleared because inner rings go first. The route ends at the point of that ring nearest the next ring's start. Its last leg crosses the one stepover band straight, as today's link does, and only when that leg is inside the tool-centre region. The whole tool-centre region is NOT used, because a route hugging the outer wall would slot through uncut rings.
   - **Router:** shortest path in a polygon `P` that lies inside the region by construction.
     - A line of the region's boundary stays a line.
     - An arc bulging away from the region (the region on its concave side) is replaced by chords with sagitta ≤ `TOL_LINK` (0.01 mm).
     - An arc bulging into the region (a hole's or a concave corner's arc) is replaced by tangent lines outside it, so `P` never crosses it.
     - Then `P` is shrunk by `TOL_LINK`. The search is a visibility graph plus Dijkstra over `P`'s vertices.
     - Each leg of the answer is checked again against the true region with the existing exact `link_inside` before it is used.
     - A region whose `P` has more than `MAX_LINK_VERTICES` (2000) vertices is not routed: the tool lifts, as today. That keeps the time bounded.
2. **Stay down only when it is not slower than lifting.**
   - Lifting costs at least `(retract - z) / plunge_feed` for the descent alone. Rapids count as free here, so the estimate is conservative toward lifting.
   - Staying down costs `route_length / cutting_feed`.
   - So the tool stays down when `route_length / cutting ≤ (retract - z) / plunge`, which needs no new setting and never makes a cycle longer.
   - A "maximum stay-down distance" field like Fusion's can come later if George wants one. The plan does not add it.
3. **Feeds.** Routed links run at the cutting feed, the same as today's straight links. Raising them to a high feed or rapid in cleared area is a later step, and only on the operation's own exact clearing.
4. **Unchanged.** Contour, slot, trace, bore, thread mill and drill are not touched: none of them has a cleared area of its own to route through. The entry rules are unchanged too: a ramp or helix into material, and an open chain landing on cut floor.

## 5. Links over area `Remaining` says is air (separate PR, after this one)

`remaining.rs` says nothing may stay down because of `Remaining`, and this plan uses only each operation's own exact clearing. Vera's answer (2026-12-06) is that a later PR may also route a link across area the conservative stock says is air, under these rules:
1. Only from `StockModel::Conservative`.
2. Use the whole band from the link's height up to the stock top: `section(z, top)`.
3. The route stays outside `section ⊕ (r + TOL_LINK)`, with arcs handled the same conservative way as above.
4. Fixtures are not in `Remaining`, so the route must also clear the sections of the setup's fixture bodies in that band.
5. Feed follows the #53 rule: the link still runs at cutting feed, never rapid, even with the whole tool clear of the conservative stock. A rapid upgrade needs its own proof.
6. Tests: a link that must route round a leftover boss, and a link that must lift because the band above holds material.

The `remaining.rs` doc comment changes in that PR, not this one.

## Tests (hand-worked, in `tests/strategies.rs`)

- **Square, L, square with an island, two pockets** (the adaptive reference parts), for adaptive and pocket:
  - the number of retracts, before and after (in the PR text);
  - every stay-down link polyline passes `link_inside` against the cleared region;
  - for adaptive, the engagement measure along every routed link is 0;
  - no link comes within `r` of a wall (the tool-centre region);
  - the cycle estimate (feed lengths / feeds + plunge descents / plunge feed) is not worse for any part.
- **An L-shaped region**, router only: the route from one leg to the other goes round the inside corner at the shrunk polygon's vertex. Its length is worked out by hand.
- **Existing tests:** all pass unchanged. That includes the engagement, coverage and corner findings, because links never change what a front cuts.

## Order

Router plus tests, then pocket, then adaptive and `clear_level`, all in one PR on branch `cam-toolpath-stay-down`. After that comes queue item 4 (2.5D rest on `Remaining`).
