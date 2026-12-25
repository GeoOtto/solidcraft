# Plan: 3D Blend finishing (Sam, 2026-12-22)

**Ask (George, 12-22):** "I think the blend toolpath is actually better, especially if it generates faster than fusions"; "I like to use the surface offset settings"; "adding the tanget extension in there on blend would be fantastic". On the card he picked Fusion's *Offset Passes Using: Surface Boundary*.
**Mark:** generates faster than Fusion's Blend on the same faces (times come from the match thread).
**Name:** the operation is **Blend** (3D panel). The Steep and Shallow setting stays "Blend band"; Blend's hover says they are not the same thing.

## What it does

Pick faces. Passes follow the faces' outline and step in from it, evenly spaced measured on the surface, until they meet in the middle. Second choice: pick two edge chains, and the passes change evenly from the first to the last.

## The form (all in plain view, inches, hover on each)

| Field | Choices / default |
|---|---|
| Faces | picked; passes stay on them |
| Offset passes from | **Surface boundary** / Two curves (then: First curve, Last curve) |
| Stepover | distance on the surface, or cusp height (as Flow) |
| Tangent extension | length past the faces' edges, in line with the surface; 0 = off. Beside "Offset passes from" |
| Order | Outside in / Inside out |
| Direction | Both ways / Climb / Conventional (as Flow) |
| Tolerance, stock to leave, heights, smoothing | as Flow |

Defaults sit in the shop defaults file. No ramp. Entry/exit passes and intermediate curves: not in the first version.

## Contract

As built: `Strategy::Blend3d { faces, passes, extension, curves: Option<BlendCurves { start, end }>, order, cusp, tolerance, surfaces, direction }`; no `curves` means from the surface boundary. Made with `cam.operation.create`; its own command comes with the form. `MultiAxisStrategy::Flow` and Flow3d untouched.

## How

1. **Distance field on the picked faces.** The faces' own facets (already within tolerance), joined along shared edges and split until no edge is longer than a set length. The outline is every edge used by only one picked face, holes included. Distance from the outline is marched over the mesh (fast marching; an obtuse corner is unfolded). Two curves: a field from each, `u = d1 / (d1 + d2)`.
2. **Passes** are lines of equal distance at `k x stepover`. Two curves: enough values of `u` that the widest place is no more than a stepover.
3. **Proof of spacing.** The marched distance is close, not exact, so spacing is measured on the lines themselves (each point to the next line, on the surface). Where it is over the stepover the count is tightened. Never trusted from the field alone.
4. **Tangent extension.** At each outline point, straight on in the surface's tangent, square to the edge. Outside corners go round, inside corners are trimmed where the lines cross. One pass every stepover, the last exactly at the typed length. The extension is only a guide: the part and drop still decide every height.
5. **Tool centre and height, the same code as Flow:** offset along the face normal, cut into runs where another face holds the tool off (with the note), one drop per point, each move proved, `verify` at the end, links as Parallel.
6. **Same answer on 1 or 4 cores:** ties in the marching break on the vertex number.

## Limits said in plain words, never silent

Faces that don't touch: each group is its own set of loops, nearest first. Undercut: Flow's note. Too many passes: Flow's cap and note. Extension over another face: held off, with the note. Two curves that don't lie on the picked faces' edges: "pick edges of the faces".

## Tests

- Flat square: loops exactly a stepover apart, corners and centre reached.
- Two faces meeting at a fillet: spacing across the seam is no more than a stepover; no pass starts or stops at the seam.
- Dome (sphere cap): spacing on the surface, cusp by the sphere test.
- Face with a hole: loops round the hole and the outside meet, nothing left uncut.
- Extension: flat, 45 degree slope and fillet edge; the last pass stands at the typed length in line with the surface; none goes into a neighbouring wall.
- Two curves: straight to arc; first and last passes lie on the curves; gap no more than a stepover.
- Every place on the picked faces that faces up is within a stepover of a pass (as Flow's twist test).
- 1 and 4 cores identical; part check clean at a quarter of the tolerance.
- Inch bench on the same made-up part as Flow, then the Fusion comparison.

## Questions for Vera

1. Spacing measured on the finished lines and tightened (3), rather than an error bound on the marching: enough?
2. The extension is a guide outside the picked faces, so the coverage test leaves it out. Agreed?
3. First version without entry/exit passes and intermediate curves. Agreed?

## Order of work

Surface boundary, then extension, form and Preview; two curves next; then the cam PR.
