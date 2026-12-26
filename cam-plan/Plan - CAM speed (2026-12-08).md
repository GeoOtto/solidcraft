# Plan - CAM speed (2026-12-08)

Owner: Sam (speed). Reviewer: Verify Vera.

## Why

George, 2026-12-08: "if it isn't extremely fast it isn't worth making our own CAM". The target is
seconds, not minutes, on his real plates. Before this work, the 3D finishing strategies asked the
exact faces about every tool position. Measured in the cloud on a 28-face stand-in plate:

- the exact search takes 144 us a drop, 87 us a fit check near contact, and 128 us a move check;
- Steep and Shallow on that plate took 63.6 s;
- on one of George's plates it took 218 s (T8).

## The decision

George chose this on a decision card on 2026-12-08 (22:49 UTC): **"Yes, facets within tolerance"**,
for roughing and finishing alike. The 3D strategies may answer their three questions (drop, fit,
move) on the part's faces turned into small flat triangles (facets). The facets stand within a
stated bound of the true faces, and that bound is a share of the operation's tolerance.

That is a model decision taken on a mesh, so `crates/engine/src/cmd/manufacture_surface.rs:facets_of`
is listed in `xtask/mesh-decisions/` with this plan as its reason. No other decision moves to a
mesh. Picks, names, depths and the part check stay exact.

## How it stays safe

- **Never below the true height.** Each tool piece is grown by a ball of the bound before it is
  asked anything (`crates/cam-surface/src/facets.rs`, module doc). A drop on the facets therefore
  never stands below the true height. A move called clear on the facets is clear of the true faces.
- **How much height is given up.** At most about twice the bound: once for facets lying inside a
  bulging face, once for the growth. Test: `facets_stand_between_the_tool_and_the_tool_grown_by_two_bounds`
  (tests/steep.rs) checks this against the exact search.
- **The bound.** `FACET_SHARE` (1/8) x the operation's tolerance, given to the mesher as its chord
  (`MeshTolerance::chord`, "the farthest a facet may stand off the surface").
  - **OPEN, for Vera.** On an imported STEP body, the body's own stated tolerance (0.01 mm on
    that plate) lets an edge's vertices stand that far off the neighbouring faces. The part check's
    facets (#396) add it to their slack. Here it is not added yet. Adding it would leave up to
    2 x 0.01 mm more stock on imported parts, which is more than the 0.01 mm finishing tolerance.
    The choice to make: add it, add it only near edges, or keep the chord alone.
- **A face the mesher can't turn into facets** stays exact beside the facets
  (`facets::Mixed`; the higher answer of the two wins). The toolpath says which faces were read the
  slow way, and why.
- **The same answer on any core count.** The answers depend only on the facets, the tool and the
  point.

## Speed (cloud, 4 cores unless said)

- Stand-in plate, Steep and Shallow: 63.6 s, then 3.2 s on facets, then 1.0 s with the per-piece
  reach skips. The stand-in uses a ball + shank + holder; holder skip `ee24df5e` took it from 72 s
  to 0.9 s.
- That plate's Steep and Shallow, on George's home PC: 218 s, then 87.4 s (the holder scanned a
  third of the plate), then 0.42 s (`ee24df5e`), confirmed by the 3D thread on 2026-12-09.
- Sully's edge-peak search (2026-12-20, `cam-preview-ss-speed`) made the same moves faster on the
  sample plate in the cloud: S&S 16.2 s to 5.4 s on his profiling CLI, about 10.3 s to 5.4 s on
  Sam's build.

## Steps

1. Facets, the `Surface` trait, the strategies asking a `Surface`, the engine reading the part
   as facets (this PR).
2. Level cells: a whole waterline level's allowed cells from the facets at once (Preview
   `cam-preview-level-cells`). This is a later PR.
3. Keep each setup's facets across operations and regenerations (one mesh per body, frame and bound).
